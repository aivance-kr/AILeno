use crate::framework::{
    config::AppConfig,
    core::{AppError, AppSession, Filter},
};
use async_trait::async_trait;
use axum::{
    extract::Request,
    http::{header::AUTHORIZATION, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Claims {
    pub sub: i64,
    pub email: String,
    pub exp: usize,
}

/// JWT 발급 (로그인 API 성공 시). 알고리즘은 HS256으로 고정한다.
pub fn create_jwt(user_id: i64, email: &str) -> Result<String, AppError> {
    let cfg = AppConfig::get();
    let exp = Utc::now()
        .checked_add_signed(Duration::hours(cfg.jwt_expire_hours))
        .ok_or_else(|| AppError::msg("JWT 만료 시간 계산 실패"))?
        .timestamp() as usize;
    let claims = Claims {
        sub: user_id,
        email: email.to_string(),
        exp,
    };
    Ok(encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(cfg.jwt_secret.as_bytes()),
    )?)
}

/// JWT 검증: 서명 + 만료 + 알고리즘(HS256 고정)
pub fn verify_jwt(token: &str) -> Result<Claims, String> {
    let cfg = AppConfig::get();
    decode::<Claims>(
        token,
        &DecodingKey::from_secret(cfg.jwt_secret.as_bytes()),
        &Validation::new(Algorithm::HS256),
    )
    .map(|d| d.claims)
    .map_err(|_| "유효하지 않거나 만료된 토큰입니다.".to_string())
}

fn unauthorized(msg: &str) -> Response {
    let body = Json(json!({ "status": 401, "error": "Unauthorized", "message": msg }));
    (StatusCode::UNAUTHORIZED, body).into_response()
}

/// `Authorization: Bearer <token>` 검증 필터. 성공 시 Claims를 확장에 담아 `ctx.auth_id()`로 조회 가능.
#[derive(Default)]
pub struct JwtAuthFilter;

#[async_trait]
impl Filter for JwtAuthFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        let header = req
            .headers()
            .get(AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let Some(token) = header.strip_prefix("Bearer ") else {
            return Err(unauthorized(
                "Authorization: Bearer <token> 헤더가 필요합니다.",
            ));
        };
        match verify_jwt(token) {
            Ok(claims) => {
                req.extensions_mut().insert(claims);
                Ok(())
            }
            Err(msg) => Err(unauthorized(&msg)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};

    fn claims(exp_offset_secs: i64) -> Claims {
        Claims {
            sub: 1,
            email: "a@b.co".to_string(),
            exp: (Utc::now().timestamp() + exp_offset_secs) as usize,
        }
    }

    fn sign(alg: Algorithm, claims: &Claims) -> String {
        let secret = AppConfig::get().jwt_secret.clone();
        encode(
            &Header::new(alg),
            claims,
            &EncodingKey::from_secret(secret.as_bytes()),
        )
        .expect("서명")
    }

    #[test]
    fn issued_token_roundtrips() {
        let token = create_jwt(7, "a@b.co").expect("발급");
        let c = verify_jwt(&token).expect("검증");
        assert_eq!((c.sub, c.email.as_str()), (7, "a@b.co"));
    }

    #[test]
    fn rejects_non_hs256_algorithms_signed_with_same_secret() {
        for alg in [Algorithm::HS384, Algorithm::HS512] {
            assert!(verify_jwt(&sign(alg, &claims(3600))).is_err(), "{alg:?}");
        }
    }

    #[test]
    fn rejects_alg_none_token() {
        // {"alg":"none","typ":"JWT"}.{"sub":1,"email":"a@b.co","exp":...}. (서명 없음)
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"none","typ":"JWT"}"#);
        let body = URL_SAFE_NO_PAD.encode(format!(
            r#"{{"sub":1,"email":"a@b.co","exp":{}}}"#,
            Utc::now().timestamp() + 3600
        ));
        assert!(verify_jwt(&format!("{header}.{body}.")).is_err());
    }

    #[test]
    fn rejects_expired_and_tampered_tokens() {
        assert!(verify_jwt(&sign(Algorithm::HS256, &claims(-3600))).is_err());
        let mut token = create_jwt(1, "a@b.co").expect("발급");
        token.push('x');
        assert!(verify_jwt(&token).is_err());
        assert!(verify_jwt("garbage").is_err());
    }

    #[test]
    fn rejects_token_signed_with_other_secret() {
        let forged = encode(
            &Header::new(Algorithm::HS256),
            &claims(3600),
            &EncodingKey::from_secret(b"another-secret"),
        )
        .expect("서명");
        assert!(verify_jwt(&forged).is_err());
    }
}
