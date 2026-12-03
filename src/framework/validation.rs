use std::collections::HashMap;

/// CI4 스타일 파이프(`|`) 폼 검증기.
/// 지원 규칙: `required`, `min_length[N]`, `max_length[N]`, `valid_email`, `numeric`, `matches[field]`
pub struct Validator;

impl Validator {
    pub fn validate(
        data: &HashMap<String, String>,
        rules: &[(&str, &str)],
    ) -> Result<(), HashMap<String, String>> {
        let mut errors = HashMap::new();

        for (field, rule_str) in rules {
            let val = data.get(*field).map(|s| s.trim()).unwrap_or("");
            for rule in rule_str.split('|') {
                if let Some(msg) = Self::check_rule(field, val, rule, data) {
                    errors.insert(field.to_string(), msg);
                    break;
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn check_rule(
        field: &str,
        val: &str,
        rule: &str,
        all_data: &HashMap<String, String>,
    ) -> Option<String> {
        if rule == "required" {
            return val
                .is_empty()
                .then(|| format!("{field} 필드는 필수 입력 항목입니다."));
        }
        // required가 아닌 규칙은 빈 값이면 통과(선택 입력)
        if val.is_empty() {
            return None;
        }

        if let Some(arg) = Self::extract_arg(rule, "min_length") {
            let min = arg.parse::<usize>().ok()?;
            if val.chars().count() < min {
                return Some(format!("{field} 필드는 최소 {min}자 이상이어야 합니다."));
            }
        } else if let Some(arg) = Self::extract_arg(rule, "max_length") {
            let max = arg.parse::<usize>().ok()?;
            if val.chars().count() > max {
                return Some(format!("{field} 필드는 최대 {max}자까지 입력 가능합니다."));
            }
        } else if rule == "valid_email" {
            let parts: Vec<&str> = val.split('@').collect();
            if parts.len() != 2 || parts[0].is_empty() || !parts[1].contains('.') {
                return Some(format!("{field} 필드는 올바른 이메일 형식이 아닙니다."));
            }
        } else if rule == "numeric" {
            if val.parse::<f64>().is_err() {
                return Some(format!("{field} 필드는 숫자만 입력할 수 있습니다."));
            }
        } else if let Some(target) = Self::extract_arg(rule, "matches") {
            let target_val = all_data.get(target).map(|s| s.trim()).unwrap_or("");
            if val != target_val {
                return Some(format!("{field} 필드가 {target} 필드와 일치하지 않습니다."));
            }
        }
        None
    }

    fn extract_arg<'a>(rule: &'a str, name: &str) -> Option<&'a str> {
        rule.strip_prefix(name)?
            .strip_prefix('[')?
            .strip_suffix(']')
    }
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
}
