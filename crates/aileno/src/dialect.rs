//! DB 방언 차이를 한곳에 모은다. 손으로 쓰는 SQL 은 `?` 자리표시자로 쓰고 [`sql`] 을 거친다.

use std::borrow::Cow;

/// 현재 시각(유닉스 초, UTC) SQL 식.
#[cfg(feature = "mysql")]
pub const EPOCH_NOW: &str = "UNIX_TIMESTAMP()";
#[cfg(feature = "postgres")]
pub const EPOCH_NOW: &str = "(EXTRACT(EPOCH FROM now())::bigint)";

/// 이 빌드가 받는 `DATABASE_URL` 스킴. MariaDB 는 `mysql://` 또는 `mariadb://` 를 쓴다.
#[cfg(feature = "mysql")]
pub const URL_SCHEMES: &[&str] = &["mysql", "mariadb"];
#[cfg(feature = "postgres")]
pub const URL_SCHEMES: &[&str] = &["postgres", "postgresql"];

/// 실제로 접속하지 않는 지연 풀용 더미 URL.
pub fn dummy_url(db_name: &str) -> String {
    format!("{}://localhost/{db_name}", URL_SCHEMES[0])
}

/// `DATABASE_URL` 스킴이 빌드한 DB 백엔드와 맞는지 확인한다. 어긋나면 사람이 알아볼 오류 문구를 돌려준다.
pub fn check_url_scheme(url: &str) -> Result<(), String> {
    let scheme = url.split("://").next().unwrap_or("");
    if url.contains("://") && URL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
        return Ok(());
    }
    Err(format!(
        "DATABASE_URL 스킴('{scheme}')이 이 빌드의 DB({})와 맞지 않습니다. 다른 DB 용으로 빌드하려면 cargo feature 를 바꾸세요.",
        URL_SCHEMES[0]
    ))
}

/// `?` 자리표시자를 이 빌드의 DB 형식으로 바꾼다. MySQL·MariaDB 는 그대로 둔다.
/// PostgreSQL 은 `$1, $2 …` 로 바꾸며 작은따옴표·큰따옴표 문자열 안의 `?` 는 건드리지 않는다.
#[cfg(feature = "mysql")]
pub fn sql(q: &str) -> Cow<'_, str> {
    Cow::Borrowed(q)
}

#[cfg(feature = "postgres")]
pub fn sql(q: &str) -> Cow<'_, str> {
    to_dollar_placeholders(q)
}

#[cfg_attr(feature = "mysql", allow(dead_code))]
fn to_dollar_placeholders(q: &str) -> Cow<'_, str> {
    if !q.contains('?') {
        return Cow::Borrowed(q);
    }
    let mut out = String::with_capacity(q.len() + 8);
    let mut n = 0u32;
    let mut quote: Option<char> = None;
    for c in q.chars() {
        match quote {
            Some(open) => {
                // 따옴표 안에서 같은 따옴표가 두 번 오면 이스케이프(`''`)이고, 상태 전환이 두 번 일어나 결과가 같다
                if c == open {
                    quote = None;
                }
                out.push(c);
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    out.push(c);
                }
                '?' => {
                    n += 1;
                    out.push('$');
                    out.push_str(&n.to_string());
                }
                _ => out.push(c),
            },
        }
    }
    Cow::Owned(out)
}

/// 식별자 인용. 호출 전에 `[A-Za-z0-9_]` 만 들어 있는지 검증해야 한다.
#[cfg(feature = "mysql")]
pub fn quote_ident(name: &str) -> String {
    format!("`{name}`")
}

#[cfg(feature = "postgres")]
pub fn quote_ident(name: &str) -> String {
    format!("\"{name}\"")
}

/// 값 일치 비교식(`col = ?`). MySQL 의 기본 콜레이션처럼 대소문자를 무시하도록
/// PostgreSQL 은 양쪽에 `lower()` 를 씌운다.
#[cfg(feature = "mysql")]
pub fn eq_ci(col: &str) -> String {
    format!("{col} = ?")
}

#[cfg(feature = "postgres")]
pub fn eq_ci(col: &str) -> String {
    format!("lower(CAST({col} AS TEXT)) = lower(?)")
}

/// 중복 키면 건너뛰는 삽입. `cols`·`values` 는 괄호 안 내용이다.
#[cfg(feature = "mysql")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT IGNORE INTO {table} ({cols}) VALUES ({values})")
}

#[cfg(feature = "postgres")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT INTO {table} ({cols}) VALUES ({values}) ON CONFLICT DO NOTHING")
}

#[cfg(test)]
mod tests {
    use super::to_dollar_placeholders as ph;

    #[test]
    fn placeholders_are_numbered_in_order() {
        assert_eq!(ph("a = ? AND b = ?"), "a = $1 AND b = $2");
    }

    #[test]
    fn question_marks_inside_literals_are_kept() {
        assert_eq!(ph("x = '?' AND y = ?"), "x = '?' AND y = $1");
        assert_eq!(ph("x = 'it''s ?' AND y = ?"), "x = 'it''s ?' AND y = $1");
        assert_eq!(ph("\"a?\" = ?"), "\"a?\" = $1");
    }

    #[test]
    fn url_scheme_must_match_backend() {
        use super::{check_url_scheme, URL_SCHEMES};
        assert!(check_url_scheme(&format!("{}://u:p@h/db", URL_SCHEMES[0])).is_ok());
        assert!(check_url_scheme("sqlite://x").is_err());
        assert!(check_url_scheme("no-scheme").is_err());
    }

    #[test]
    fn no_placeholder_borrows() {
        assert!(matches!(ph("SELECT 1"), std::borrow::Cow::Borrowed(_)));
    }
}
