//! 소셜 제공자 프로필 응답 → 내부 프로필 매핑(순수 로직, #145).
#![allow(dead_code)] // 컨트롤러 연결(후속 태스크) 전까지 미사용. 연결 후 제거한다.

use super::email_verification as ev;
use super::social_config::Provider;
use argon2::password_hash::rand_core::{OsRng, RngCore};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialProfile {
    pub provider_user_id: String,
    pub email: String,
    pub nickname: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileError {
    NoEmail,
    EmailUnverified,
    Malformed,
}

pub fn parse_profile(p: Provider, body: &Value) -> Result<SocialProfile, ProfileError> {
    // (사용자 ID, 이메일, 검증 여부, 닉네임 후보)
    let (id, email, verified, nick) = match p {
        Provider::Google => (
            id_string(body.get("sub")),
            str_at(body, "/email"),
            body.get("email_verified").and_then(Value::as_bool) == Some(true),
            str_at(body, "/name"),
        ),
        Provider::Naver => {
            let r = body
                .get("response")
                .filter(|v| v.is_object())
                .ok_or(ProfileError::Malformed)?;
            // 네이버 이메일은 계정 기반이라 검증된 것으로 취급(spec 5.1)
            (
                id_string(r.get("id")),
                str_at(r, "/email"),
                true,
                str_at(r, "/nickname").or_else(|| str_at(r, "/name")),
            )
        }
        Provider::Kakao => {
            let acc = body.get("kakao_account").filter(|v| v.is_object());
            let flag = |k: &str| acc.and_then(|a| a.get(k)).and_then(Value::as_bool) == Some(true);
            (
                id_string(body.get("id")),
                acc.and_then(|a| str_at(a, "/email")),
                flag("is_email_valid") && flag("is_email_verified"),
                acc.and_then(|a| str_at(a, "/profile/nickname")),
            )
        }
    };
    let provider_user_id = id.ok_or(ProfileError::Malformed)?;
    let email = email
        .map(|e| ev::normalize_email(&e))
        .filter(|e| !e.is_empty());
    let email = email.ok_or(ProfileError::NoEmail)?;
    if !verified {
        return Err(ProfileError::EmailUnverified);
    }
    Ok(SocialProfile {
        provider_user_id,
        email,
        nickname: sanitize_nickname(nick.as_deref().unwrap_or("")),
    })
}

fn str_at(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr).and_then(Value::as_str).map(str::to_string)
}

/// 문자열 또는 정수 ID 를 문자열로 (Kakao 는 숫자). 빈 값은 None.
fn id_string(v: Option<&Value>) -> Option<String> {
    let s = match v? {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!s.is_empty()).then_some(s)
}

/// 제어문자 제거 + 앞뒤 공백 제거 + 20자 절단. 2자 미만이면 `회원`+난수 4자리 (spec 5.4).
pub fn sanitize_nickname(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let cut: String = cleaned.trim().chars().take(20).collect();
    let cut = cut.trim().to_string();
    if cut.chars().count() < 2 {
        return format!("회원{:04}", OsRng.next_u32() % 10_000);
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn is_fallback(s: &str) -> bool {
        s.strip_prefix("회원")
            .is_some_and(|d| d.len() == 4 && d.chars().all(|c| c.is_ascii_digit()))
    }

    #[test]
    fn google_ok() {
        let b = json!({"sub":"1","email":"A@X.com ","email_verified":true,"name":"홍길동"});
        let p = parse_profile(Provider::Google, &b).unwrap();
        assert_eq!(p.provider_user_id, "1");
        assert_eq!(p.email, "a@x.com");
        assert_eq!(p.nickname, "홍길동");
    }

    #[test]
    fn google_unverified_and_missing() {
        let b = json!({"sub":"1","email":"a@x.com","email_verified":false});
        assert_eq!(
            parse_profile(Provider::Google, &b),
            Err(ProfileError::EmailUnverified)
        );
        let b = json!({"sub":"1","email":"a@x.com"});
        assert_eq!(
            parse_profile(Provider::Google, &b),
            Err(ProfileError::EmailUnverified)
        );
        let b = json!({"sub":"1","email_verified":true});
        assert_eq!(
            parse_profile(Provider::Google, &b),
            Err(ProfileError::NoEmail)
        );
        let b = json!({"email":"a@x.com","email_verified":true});
        assert_eq!(
            parse_profile(Provider::Google, &b),
            Err(ProfileError::Malformed)
        );
    }

    #[test]
    fn naver_ok_and_malformed() {
        let b = json!({"resultcode":"00","response":{"id":"n1","email":"a@x.com","nickname":"닉"}});
        let p = parse_profile(Provider::Naver, &b).unwrap();
        assert_eq!(p.provider_user_id, "n1");
        assert_eq!(p.email, "a@x.com");
        assert!(is_fallback(&p.nickname)); // 1자 → 2자 미만이라 대체
        let b = json!({"resultcode":"00"});
        assert_eq!(
            parse_profile(Provider::Naver, &b),
            Err(ProfileError::Malformed)
        );
        let b = json!({"response":{"id":"n1"}});
        assert_eq!(
            parse_profile(Provider::Naver, &b),
            Err(ProfileError::NoEmail)
        );
    }

    #[test]
    fn kakao_ok_and_unverified() {
        let b = json!({"id":123,"kakao_account":{"email":"a@x.com","is_email_valid":true,"is_email_verified":true,"profile":{"nickname":"카카오님"}}});
        let p = parse_profile(Provider::Kakao, &b).unwrap();
        assert_eq!(p.provider_user_id, "123");
        assert_eq!(p.nickname, "카카오님");
        let b = json!({"id":123,"kakao_account":{"email":"a@x.com","is_email_valid":true,"is_email_verified":false}});
        assert_eq!(
            parse_profile(Provider::Kakao, &b),
            Err(ProfileError::EmailUnverified)
        );
        let b = json!({"id":123,"kakao_account":{"email":"a@x.com","is_email_valid":false,"is_email_verified":true}});
        assert_eq!(
            parse_profile(Provider::Kakao, &b),
            Err(ProfileError::EmailUnverified)
        );
        let b = json!({"id":123,"kakao_account":{"is_email_valid":true,"is_email_verified":true}});
        assert_eq!(
            parse_profile(Provider::Kakao, &b),
            Err(ProfileError::NoEmail)
        );
        let b = json!({"kakao_account":{}});
        assert_eq!(
            parse_profile(Provider::Kakao, &b),
            Err(ProfileError::Malformed)
        );
    }

    #[test]
    fn nickname_rules() {
        assert!(is_fallback(&sanitize_nickname("")));
        assert!(is_fallback(&sanitize_nickname("a")));
        assert!(is_fallback(&sanitize_nickname("  \u{7}  ")));
        assert_eq!(sanitize_nickname(&"가".repeat(25)).chars().count(), 20);
        assert_eq!(sanitize_nickname("  \u{0}홍\u{7}길동\n "), "홍길동");
        assert_eq!(sanitize_nickname("ab"), "ab");
    }
}
