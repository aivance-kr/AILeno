use crate::db::DbPool;
use regex::RegexBuilder;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

/// 검증 메시지 로케일 (`APP_LOCALE=ko|en`, 기본 ko)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Locale {
    #[default]
    Ko,
    En,
}

impl Locale {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ko" | "ko-kr" => Some(Self::Ko),
            "en" | "en-us" => Some(Self::En),
            _ => None,
        }
    }

    /// `AppConfig`의 `APP_LOCALE` 값. 알 수 없는 값은 ko로 처리한다.
    pub fn from_config() -> Self {
        Self::parse(&crate::config::AppConfig::get().app_locale).unwrap_or_default()
    }
}

/// 커스텀 규칙 함수: `(값, 규칙 인자, 전체 입력) -> Ok | Err(메시지)`.
/// 메시지의 `{field}`는 필드 라벨로 치환된다.
pub type RuleFn =
    Arc<dyn Fn(&str, Option<&str>, &HashMap<String, String>) -> Result<(), String> + Send + Sync>;

fn registry() -> &'static RwLock<HashMap<String, RuleFn>> {
    static REGISTRY: OnceLock<RwLock<HashMap<String, RuleFn>>> = OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

/// 규칙 한 건의 평가 결과
enum Check {
    Pass,
    Fail(String),
    /// DB 조회가 필요한 `unique` 규칙 (async 경로에서만 실행)
    Unique {
        table: String,
        col: String,
        ignore_id: Option<String>,
    },
}

/// CI4 스타일 파이프(`|`) 폼 검증기.
///
/// 내장 규칙: `required`, `min_length[N]`, `max_length[N]`, `valid_email`, `numeric`,
/// `matches[field]`, `in_list[a,b]`, `regex_match[패턴]`(부분 일치 — 전체 일치는 `^...$`로 직접 앵커), `valid_url`, `unique[table.col(,무시할_id)]`.
/// 필드명에 `=`로 라벨을 붙이면 메시지의 `{field}`가 라벨로 바뀐다(`("email=이메일", "required")`, 에러 키는 `email`).
/// 규칙 문자열은 대괄호 밖의 `|`로만 나뉘므로 `regex_match[^(a|b)$]`처럼 패턴에 `|`를 쓸 수 있다.
pub struct Validator;

impl Validator {
    /// 커스텀 규칙을 등록한다(같은 이름은 덮어씀). 서버 가동 전에 호출할 것.
    pub fn register_rule<F>(name: &str, rule: F)
    where
        F: Fn(&str, Option<&str>, &HashMap<String, String>) -> Result<(), String>
            + Send
            + Sync
            + 'static,
    {
        if let Ok(mut map) = registry().write() {
            map.insert(name.to_string(), Arc::new(rule));
        }
    }

    /// 동기 검증(설정 로케일). `unique`는 DB가 필요하므로 이 경로에서는 실패 처리한다 — DB 규칙은 `validate_async`를 쓴다.
    pub fn validate(
        data: &HashMap<String, String>,
        rules: &[(&str, &str)],
    ) -> Result<(), HashMap<String, String>> {
        Self::validate_with(data, rules, Locale::from_config())
    }

    pub fn validate_with(
        data: &HashMap<String, String>,
        rules: &[(&str, &str)],
        locale: Locale,
    ) -> Result<(), HashMap<String, String>> {
        let mut errors = HashMap::new();
        for (spec, rule_str) in rules {
            let (field, label) = split_label(spec);
            let val = data.get(field).map(|s| s.trim()).unwrap_or("");
            for rule in split_rules(rule_str) {
                let failure = match Self::check_rule(field, label, val, rule, data, locale) {
                    Check::Pass => None,
                    Check::Fail(msg) => Some(msg),
                    // DB 규칙을 동기 경로에서 조용히 건너뛰면 중복 검사가 무력화된다 → 실패 처리
                    Check::Unique { .. } => match Self::bad_rule(field, rule, locale) {
                        Check::Fail(msg) => Some(msg),
                        _ => None,
                    },
                };
                if let Some(msg) = failure {
                    errors.insert(field.to_string(), msg);
                    break;
                }
            }
        }
        into_result(errors)
    }

    /// 비동기 검증(설정 로케일). `unique[...]` 규칙을 DB로 확인한다. DB 오류는 `Err`로 전달(fail-closed).
    pub async fn validate_async(
        data: &HashMap<String, String>,
        rules: &[(&str, &str)],
        pool: &DbPool,
    ) -> Result<Result<(), HashMap<String, String>>, sqlx::Error> {
        Self::validate_async_with(data, rules, pool, Locale::from_config()).await
    }

    pub async fn validate_async_with(
        data: &HashMap<String, String>,
        rules: &[(&str, &str)],
        pool: &DbPool,
        locale: Locale,
    ) -> Result<Result<(), HashMap<String, String>>, sqlx::Error> {
        let mut errors = HashMap::new();
        for (spec, rule_str) in rules {
            let (field, label) = split_label(spec);
            let val = data.get(field).map(|s| s.trim()).unwrap_or("");
            for rule in split_rules(rule_str) {
                let failure = match Self::check_rule(field, label, val, rule, data, locale) {
                    Check::Pass => None,
                    Check::Fail(msg) => Some(msg),
                    Check::Unique {
                        table,
                        col,
                        ignore_id,
                    } => {
                        let mut sql = format!(
                            "SELECT COUNT(*) FROM {} WHERE {}",
                            crate::dialect::quote_ident(&table),
                            crate::dialect::eq_ci(&crate::dialect::quote_ident(&col)),
                        );
                        if ignore_id.is_some() {
                            sql.push_str(&format!(
                                " AND {} <> ?",
                                crate::dialect::quote_ident("id")
                            ));
                        }
                        // table·col 은 is_ident 를 통과한 식별자만 오고, 값은 bind 한다.
                        let mut q = crate::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(sql))
                            .bind(val.to_string());
                        if let Some(id) = ignore_id {
                            // PostgreSQL 은 숫자 컬럼에 문자열 바인딩을 거부하고 SQLite 는 타입이 다르면 항상 다르다고
                            // 본다. 숫자가 아니면 DB 오류가 아니라
                            // 검증 실패로 둔다.
                            #[cfg(not(feature = "mysql"))]
                            let id = match id.parse::<i64>() {
                                Ok(n) => n,
                                Err(_) => {
                                    errors.insert(
                                        field.to_string(),
                                        msg(locale, "unique", &[("field", label)]),
                                    );
                                    break;
                                }
                            };
                            q = q.bind(id);
                        }
                        let count = q.fetch_one(pool).await?;
                        (count > 0).then(|| msg(locale, "unique", &[("field", label)]))
                    }
                };
                if let Some(m) = failure {
                    errors.insert(field.to_string(), m);
                    break;
                }
            }
        }
        Ok(into_result(errors))
    }

    fn check_rule(
        field: &str,
        label: &str,
        val: &str,
        rule: &str,
        all_data: &HashMap<String, String>,
        locale: Locale,
    ) -> Check {
        let fail = |key: &str, extra: &[(&str, &str)]| {
            let mut params = vec![("field", label)];
            params.extend_from_slice(extra);
            Check::Fail(msg(locale, key, &params))
        };

        if rule == "required" {
            return if val.is_empty() {
                fail("required", &[])
            } else {
                Check::Pass
            };
        }
        // required가 아닌 규칙은 빈 값이면 통과(선택 입력)
        if val.is_empty() {
            return Check::Pass;
        }

        if let Some(arg) = Self::extract_arg(rule, "min_length") {
            let Ok(min) = arg.parse::<usize>() else {
                return Self::bad_rule(field, rule, locale);
            };
            if val.chars().count() < min {
                return fail("min_length", &[("min", &min.to_string())]);
            }
        } else if let Some(arg) = Self::extract_arg(rule, "max_length") {
            let Ok(max) = arg.parse::<usize>() else {
                return Self::bad_rule(field, rule, locale);
            };
            if val.chars().count() > max {
                return fail("max_length", &[("max", &max.to_string())]);
            }
        } else if rule == "valid_email" {
            let parts: Vec<&str> = val.split('@').collect();
            if parts.len() != 2 || parts[0].is_empty() || !parts[1].contains('.') {
                return fail("valid_email", &[]);
            }
        } else if rule == "numeric" {
            if val.parse::<f64>().is_err() {
                return fail("numeric", &[]);
            }
        } else if let Some(target) = Self::extract_arg(rule, "matches") {
            let target_val = all_data.get(target).map(|s| s.trim()).unwrap_or("");
            if val != target_val {
                return fail("matches", &[("other", target)]);
            }
        } else if let Some(arg) = Self::extract_arg(rule, "in_list") {
            if !arg.split(',').any(|item| item.trim() == val) {
                return fail("in_list", &[("list", arg)]);
            }
        } else if let Some(pattern) = Self::extract_arg(rule, "regex_match") {
            match RegexBuilder::new(pattern).size_limit(1 << 20).build() {
                Ok(re) if re.is_match(val) => {}
                Ok(_) => return fail("regex_match", &[]),
                Err(_) => return Self::bad_rule(field, rule, locale),
            }
        } else if rule == "valid_url" {
            if !is_valid_url(val) {
                return fail("valid_url", &[]);
            }
        } else if let Some(arg) = Self::extract_arg(rule, "unique") {
            let mut parts = arg.splitn(2, ',');
            let target = parts.next().unwrap_or("");
            let ignore_id = parts
                .next()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            return match target.split_once('.') {
                Some((t, c)) if is_ident(t) && is_ident(c) => Check::Unique {
                    table: t.to_string(),
                    col: c.to_string(),
                    ignore_id,
                },
                _ => Self::bad_rule(field, rule, locale),
            };
        } else if let Some((name, arg)) = Self::find_custom(rule) {
            let rule_fn = registry().read().ok().and_then(|m| m.get(name).cloned());
            match rule_fn {
                Some(f) => {
                    if let Err(m) = f(val, arg, all_data) {
                        return Check::Fail(m.replace("{field}", label));
                    }
                }
                None => return Self::bad_rule(field, rule, locale),
            }
        } else {
            // 알 수 없는 규칙(오타·미등록)은 통과시키지 않고 실패 처리
            return Self::bad_rule(field, rule, locale);
        }
        Check::Pass
    }

    /// 인자 형식 오류·잘못된 패턴·식별자: 조용히 통과시키지 않고 로그를 남긴 뒤 실패 처리한다.
    fn bad_rule(field: &str, rule: &str, locale: Locale) -> Check {
        tracing::error!(field, rule, "잘못된 검증 규칙");
        Check::Fail(msg(locale, "bad_rule", &[("field", field)]))
    }

    /// `name` 또는 `name[arg]` 형태의 등록된 커스텀 규칙 이름·인자
    fn find_custom(rule: &str) -> Option<(&str, Option<&str>)> {
        let (name, arg) = match rule.split_once('[') {
            Some((n, rest)) => (n, Some(rest.strip_suffix(']')?)),
            None => (rule, None),
        };
        registry()
            .read()
            .ok()
            .is_some_and(|m| m.contains_key(name))
            .then_some((name, arg))
    }

    fn extract_arg<'a>(rule: &'a str, name: &str) -> Option<&'a str> {
        rule.strip_prefix(name)?
            .strip_prefix('[')?
            .strip_suffix(']')
    }
}

fn into_result(errors: HashMap<String, String>) -> Result<(), HashMap<String, String>> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// `"email=이메일"` → (`email`, `이메일`). 라벨이 없으면 필드명이 라벨이다.
fn split_label(spec: &str) -> (&str, &str) {
    match spec.split_once('=') {
        Some((f, l)) if !l.trim().is_empty() => (f.trim(), l.trim()),
        _ => (spec, spec),
    }
}

/// 대괄호 밖의 `|`로만 규칙을 나눈다(패턴 안의 `|` 허용)
fn split_rules(rule_str: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, c) in rule_str.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                out.push(&rule_str[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&rule_str[start..]);
    out.into_iter().filter(|r| !r.is_empty()).collect()
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// http/https 스킴 + 호스트가 있고 공백·제어문자가 없는 URL
fn is_valid_url(val: &str) -> bool {
    let Some(rest) = val
        .strip_prefix("http://")
        .or_else(|| val.strip_prefix("https://"))
    else {
        return false;
    };
    if val
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(h, p)| {
        if p.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    !host.is_empty()
        && !host.starts_with('.')
        && host.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '[' || c == ']' || c == ':'
        })
}

/// 로케일별 메시지 템플릿에 `{key}` 파라미터를 치환한다.
fn msg(locale: Locale, key: &str, params: &[(&str, &str)]) -> String {
    let template = match (locale, key) {
        (Locale::Ko, "required") => "{field} 필드는 필수 입력 항목입니다.",
        (Locale::En, "required") => "The {field} field is required.",
        (Locale::Ko, "min_length") => "{field} 필드는 최소 {min}자 이상이어야 합니다.",
        (Locale::En, "min_length") => "The {field} field must be at least {min} characters long.",
        (Locale::Ko, "max_length") => "{field} 필드는 최대 {max}자까지 입력 가능합니다.",
        (Locale::En, "max_length") => "The {field} field cannot exceed {max} characters.",
        (Locale::Ko, "valid_email") => "{field} 필드는 올바른 이메일 형식이 아닙니다.",
        (Locale::En, "valid_email") => "The {field} field must be a valid email address.",
        (Locale::Ko, "numeric") => "{field} 필드는 숫자만 입력할 수 있습니다.",
        (Locale::En, "numeric") => "The {field} field must be numeric.",
        (Locale::Ko, "matches") => "{field} 필드가 {other} 필드와 일치하지 않습니다.",
        (Locale::En, "matches") => "The {field} field does not match the {other} field.",
        (Locale::Ko, "in_list") => "{field} 필드는 다음 값 중 하나여야 합니다: {list}",
        (Locale::En, "in_list") => "The {field} field must be one of: {list}",
        (Locale::Ko, "regex_match") => "{field} 필드 형식이 올바르지 않습니다.",
        (Locale::En, "regex_match") => "The {field} field format is invalid.",
        (Locale::Ko, "valid_url") => "{field} 필드는 올바른 URL 형식이 아닙니다.",
        (Locale::En, "valid_url") => "The {field} field must be a valid URL.",
        (Locale::Ko, "unique") => "{field} 값은 이미 사용 중입니다.",
        (Locale::En, "unique") => "The {field} value is already in use.",
        (Locale::Ko, _) => "{field} 필드의 검증 규칙 설정이 잘못되었습니다.",
        (Locale::En, _) => "The validation rule for the {field} field is misconfigured.",
    };
    params.iter().fold(template.to_string(), |acc, (k, v)| {
        acc.replace(&format!("{{{k}}}"), v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn required_fails_on_empty() {
        let err = Validator::validate(&data(&[("a", "  ")]), &[("a", "required")]).unwrap_err();
        assert!(err.contains_key("a"));
    }

    #[test]
    fn optional_empty_passes() {
        assert!(Validator::validate(&data(&[]), &[("a", "min_length[3]")]).is_ok());
    }

    #[test]
    fn rules_chain_and_matches() {
        let d = data(&[("pw", "abcdef"), ("pw2", "abcdeg"), ("mail", "a@b.co")]);
        let rules = [
            ("pw", "required|min_length[6]"),
            ("pw2", "required|matches[pw]"),
            ("mail", "required|valid_email"),
        ];
        let err = Validator::validate(&d, &rules).unwrap_err();
        assert!(err.contains_key("pw2"));
        assert!(!err.contains_key("pw"));
        assert!(!err.contains_key("mail"));
    }

    fn run(pairs: &[(&str, &str)], rules: &[(&str, &str)], l: Locale) -> HashMap<String, String> {
        Validator::validate_with(&data(pairs), rules, l)
            .err()
            .unwrap_or_default()
    }

    #[test]
    fn locale_parse_and_messages() {
        assert_eq!(Locale::parse("EN"), Some(Locale::En));
        assert_eq!(Locale::parse("ko"), Some(Locale::Ko));
        assert_eq!(Locale::parse("fr"), None);
        let ko = run(&[], &[("name", "required")], Locale::Ko);
        assert_eq!(ko["name"], "name 필드는 필수 입력 항목입니다.");
        let en = run(&[], &[("name", "required")], Locale::En);
        assert_eq!(en["name"], "The name field is required.");
    }

    #[test]
    fn field_label_replaces_name_but_key_stays() {
        let e = run(
            &[("a", "x")],
            &[("a=Nickname", "min_length[3]")],
            Locale::En,
        );
        assert_eq!(
            e["a"],
            "The Nickname field must be at least 3 characters long."
        );
        let e = run(&[], &[("email=이메일", "required")], Locale::Ko);
        assert!(e["email"].starts_with("이메일 필드"));
    }

    #[test]
    fn in_list_rule() {
        let rules = [("s", "in_list[a, b,c]")];
        assert!(run(&[("s", "b")], &rules, Locale::Ko).is_empty());
        let e = run(&[("s", "z")], &rules, Locale::En);
        assert!(e["s"].contains("one of: a, b,c"));
    }

    #[test]
    fn regex_match_rule_with_pipe_and_bad_pattern() {
        let rules = [("c", "required|regex_match[^(red|blue)$]")];
        assert!(run(&[("c", "red")], &rules, Locale::Ko).is_empty());
        assert!(run(&[("c", "blue")], &rules, Locale::Ko).is_empty());
        assert!(run(&[("c", "green")], &rules, Locale::Ko).contains_key("c"));
        // 잘못된 패턴은 조용히 통과하지 않고 실패
        assert!(run(&[("c", "x")], &[("c", "regex_match[(]")], Locale::Ko).contains_key("c"));
    }

    #[test]
    fn valid_url_rule() {
        let rules = [("u", "valid_url")];
        for ok in [
            "http://a.com",
            "https://a.com/p?q=1#h",
            "https://localhost:8080/x",
            "https://u:p@a.com",
        ] {
            assert!(run(&[("u", ok)], &rules, Locale::Ko).is_empty(), "{ok}");
        }
        for bad in [
            "ftp://a.com",
            "a.com",
            "https://",
            "https:///x",
            "https://a b.com",
            "javascript:alert(1)",
        ] {
            assert!(
                run(&[("u", bad)], &rules, Locale::Ko).contains_key("u"),
                "{bad}"
            );
        }
    }

    #[test]
    fn numeric_and_max_length_messages_en() {
        let e = run(&[("n", "abc")], &[("n", "numeric")], Locale::En);
        assert_eq!(e["n"], "The n field must be numeric.");
        let e = run(&[("n", "abcd")], &[("n", "max_length[3]")], Locale::En);
        assert_eq!(e["n"], "The n field cannot exceed 3 characters.");
    }

    #[test]
    fn custom_rule_registration() {
        Validator::register_rule("t_even_len", |v, arg, _| {
            let _ = arg;
            if v.chars().count() % 2 == 0 {
                Ok(())
            } else {
                Err("{field} must have even length".into())
            }
        });
        Validator::register_rule("t_prefix", |v, arg, _| {
            if v.starts_with(arg.unwrap_or("")) {
                Ok(())
            } else {
                Err("{field} bad prefix".into())
            }
        });
        let rules = [("a=Code", "required|t_even_len|t_prefix[ab]")];
        assert!(run(&[("a", "abcd")], &rules, Locale::Ko).is_empty());
        assert_eq!(
            run(&[("a", "abc")], &rules, Locale::Ko)["a"],
            "Code must have even length"
        );
        assert_eq!(
            run(&[("a", "xxcd")], &rules, Locale::Ko)["a"],
            "Code bad prefix"
        );
    }

    #[test]
    fn unique_rule_fails_closed_in_sync_and_bad_ident_fails() {
        assert!(run(
            &[("e", "a@b.co")],
            &[("e", "unique[users.email]")],
            Locale::Ko
        )
        .contains_key("e"));
        // 알 수 없는 규칙·인자 깨진 규칙·URL 백슬래시도 실패
        assert!(run(&[("e", "x")], &[("e", "requird")], Locale::Ko).contains_key("e"));
        assert!(run(&[("e", "x")], &[("e", "min_length[abc]")], Locale::Ko).contains_key("e"));
        assert!(run(
            &[("e", "https://a.com\\@evil.com")],
            &[("e", "valid_url")],
            Locale::Ko
        )
        .contains_key("e"));
        assert!(run(
            &[("e", "x")],
            &[("e", "unique[users;drop.email]")],
            Locale::Ko
        )
        .contains_key("e"));
        assert!(run(&[("e", "x")], &[("e", "unique[nodot]")], Locale::Ko).contains_key("e"));
    }

    #[test]
    fn split_rules_respects_brackets() {
        assert_eq!(
            split_rules("required|regex_match[a|b]|numeric"),
            ["required", "regex_match[a|b]", "numeric"]
        );
    }

    async fn check(
        pool: &DbPool,
        email: &str,
        rules: &[(&str, &str)],
    ) -> Result<(), HashMap<String, String>> {
        Validator::validate_async_with(&data(&[("email", email)]), rules, pool, Locale::Ko)
            .await
            .expect("DB 조회")
    }

    #[tokio::test]
    async fn unique_rule_checks_db_and_ignores_own_id() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        db.exec_script(
            "CREATE TABLE v_users (id BIGINT PRIMARY KEY, email VARCHAR(100) NOT NULL); \
             INSERT INTO v_users (id, email) VALUES (1, 'a@b.co')",
        )
        .await;
        let rules = [("email=이메일", "required|unique[v_users.email]")];
        let err = check(&db.pool, "a@b.co", &rules).await.unwrap_err();
        assert_eq!(err["email"], "이메일 값은 이미 사용 중입니다.");
        assert!(check(&db.pool, "new@b.co", &rules).await.is_ok());
        // 자기 자신(id=1)은 제외
        let own = [("email", "unique[v_users.email,1]")];
        assert!(check(&db.pool, "a@b.co", &own).await.is_ok());
        let other = [("email", "unique[v_users.email,2]")];
        assert!(check(&db.pool, "a@b.co", &other).await.is_err());
    }
}
