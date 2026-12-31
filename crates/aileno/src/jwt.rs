use crate::{
    cache::{Cache, CacheError},
    config::AppConfig,
    core::{AppError, AppSession, BoxedFilter, Filter},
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
    /// 토큰 고유 ID. 폐기(로그아웃·탈취 대응)에 쓴다. 이 필드가 없는 예전 토큰은 빈 문자열이며 폐기할 수 없다.
    #[serde(default)]
    pub jti: String,
}

const REVOKED_PREFIX: &str = "jwt:revoked:";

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
        jti: uuid::Uuid::new_v4().to_string(),
    };
    Ok(encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(cfg.jwt_secret.as_bytes())?,
    )?)
}

/// JWT 검증: 서명 + 만료 + 알고리즘(HS256 고정)
pub(crate) fn verify_jwt(token: &str) -> Result<Claims, String> {
    let cfg = AppConfig::get();
    // jsonwebtoken 12 부터 빈 시크릿은 키 생성 단계에서 거부된다.
    let key = DecodingKey::from_secret(cfg.jwt_secret.as_bytes())
        .map_err(|_| "유효하지 않거나 만료된 토큰입니다.".to_string())?;
    decode::<Claims>(token, &key, &Validation::new(Algorithm::HS256))
        .map(|d| d.claims)
        .map_err(|_| "유효하지 않거나 만료된 토큰입니다.".to_string())
}

/// 토큰을 만료 시각까지 폐기한다. 폐기 표시는 토큰 잔여 수명만큼만 캐시에 남는다.
/// `jti`가 없는 예전 토큰은 폐기할 수 없으므로, 성공으로 착각하지 않도록 오류를 돌려준다.
pub async fn revoke_jwt(cache: &Cache, claims: &Claims) -> Result<(), CacheError> {
    if claims.jti.is_empty() {
        return Err(CacheError(
            "jti가 없는 토큰은 폐기할 수 없습니다. 다시 로그인해 새 토큰을 발급받으세요.".into(),
        ));
    }
    let remaining = (claims.exp as i64 - Utc::now().timestamp()).max(1) as u64;
    cache
        .set(&format!("{REVOKED_PREFIX}{}", claims.jti), &true, remaining)
        .await
}

/// 폐기된 토큰인지 확인한다.
pub(crate) async fn is_jwt_revoked(cache: &Cache, jti: &str) -> Result<bool, CacheError> {
    if jti.is_empty() {
        return Ok(false);
    }
    Ok(cache
        .get::<bool>(&format!("{REVOKED_PREFIX}{jti}"))
        .await?
        .unwrap_or(false))
}

fn unauthorized(msg: &str) -> Response {
    let body = Json(json!({ "status": 401, "error": "Unauthorized", "message": msg }));
    (StatusCode::UNAUTHORIZED, body).into_response()
}

/// `Authorization: Bearer <token>` 검증 필터. 성공 시 Claims를 확장에 담아 `ctx.auth_id()`로 조회 가능.
///
/// `JwtAuthFilter::boxed()`는 서명·만료만 검사한다. 로그아웃 등으로 폐기된 토큰까지 막으려면
/// `JwtAuthFilter::with_revocation(app.cache_handle())`를 쓴다(운영은 `CACHE_DRIVER=redis` 권장:
/// 메모리 캐시는 상한 초과 시 폐기 표시가 퇴출될 수 있다).
#[derive(Default)]
pub struct JwtAuthFilter {
    revocation: Option<Revocation>,
}

struct Revocation {
    cache: Cache,
    /// 폐기 목록을 읽지 못할 때 통과시킬지 여부. false면 인증을 거부한다(fail-closed).
    fail_open: bool,
}

impl JwtAuthFilter {
    /// 폐기 목록을 확인하는 필터. `JWT_REVOCATION_FAIL_OPEN`(기본: 개발 환경만 true)을 따른다.
    pub fn with_revocation(cache: Cache) -> BoxedFilter {
        Self::with_revocation_policy(cache, AppConfig::get().jwt_revocation_fail_open)
    }

    pub fn with_revocation_policy(cache: Cache, fail_open: bool) -> BoxedFilter {
        let cfg = AppConfig::get();
        if cfg.cache_driver == crate::config::CacheDriver::Memory && !cfg.is_dev() {
            tracing::warn!(
                "JWT 폐기 목록이 메모리 캐시에 저장됩니다: 재시작 시 사라지고 인스턴스 간 공유되지 않으며 상한 초과 시 퇴출될 수 있습니다. 운영에서는 CACHE_DRIVER=redis를 쓰세요."
            );
        }
        std::sync::Arc::new(Self {
            revocation: Some(Revocation { cache, fail_open }),
        })
    }
}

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
                if let Some(rev) = &self.revocation {
                    // 폐기할 수 없는 토큰(jti 없음)은 폐기 기능을 켠 이상 신뢰하지 않는다
                    if claims.jti.is_empty() {
                        return Err(unauthorized("재로그인이 필요합니다."));
                    }
                    match is_jwt_revoked(&rev.cache, &claims.jti).await {
                        Ok(false) => {}
                        Ok(true) => return Err(unauthorized("폐기된 토큰입니다.")),
                        Err(e) if rev.fail_open => {
                            tracing::warn!(error = %e, "JWT 폐기 목록 조회 실패 → 통과(fail-open)");
                        }
                        Err(e) => {
                            tracing::error!(error = %e, "JWT 폐기 목록 조회 실패 → 거부(fail-closed)");
                            return Err(unauthorized("인증 상태를 확인할 수 없습니다."));
                        }
                    }
                }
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
            jti: "test-jti".to_string(),
        }
    }

    fn sign(alg: Algorithm, claims: &Claims) -> String {
        let secret = AppConfig::get().jwt_secret.clone();
        encode(
            &Header::new(alg),
            claims,
            &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
        )
        .expect("서명")
    }

    #[test]
    fn issued_token_roundtrips() {
        let token = create_jwt(7, "a@b.co").expect("발급");
        let c = verify_jwt(&token).expect("검증");
        assert_eq!((c.sub, c.email.as_str()), (7, "a@b.co"));
    }

    /// jsonwebtoken 12 는 빈 HMAC 키를 키 생성 단계에서 거부한다(빈 시크릿으로 서명·검증 불가).
    #[test]
    fn empty_hmac_secret_is_rejected() {
        assert!(EncodingKey::from_secret(b"").is_err());
        assert!(DecodingKey::from_secret(b"").is_err());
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
            &EncodingKey::from_secret(b"another-secret").unwrap(),
        )
        .expect("서명");
        assert!(verify_jwt(&forged).is_err());
    }

    #[test]
    fn issued_tokens_have_unique_jti() {
        let a = verify_jwt(&create_jwt(1, "a@b.co").unwrap()).unwrap();
        let b = verify_jwt(&create_jwt(1, "a@b.co").unwrap()).unwrap();
        assert!(!a.jti.is_empty());
        assert_ne!(a.jti, b.jti);
    }

    #[test]
    fn legacy_token_without_jti_still_verifies() {
        let secret = AppConfig::get().jwt_secret.clone();
        let legacy = serde_json::json!({
            "sub": 1, "email": "a@b.co", "exp": Utc::now().timestamp() + 3600
        });
        let token = encode(
            &Header::new(Algorithm::HS256),
            &legacy,
            &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(verify_jwt(&token).unwrap().jti, "");
    }

    #[tokio::test]
    async fn revoked_token_is_detected_until_expiry() {
        let cache = Cache::memory();
        let c = claims(3600);
        assert!(!is_jwt_revoked(&cache, &c.jti).await.unwrap());
        revoke_jwt(&cache, &c).await.unwrap();
        assert!(is_jwt_revoked(&cache, &c.jti).await.unwrap());
        assert!(!is_jwt_revoked(&cache, "other").await.unwrap());
    }

    #[tokio::test]
    async fn legacy_token_without_jti_cannot_be_revoked() {
        let cache = Cache::memory();
        let mut c = claims(3600);
        c.jti = String::new();
        assert!(revoke_jwt(&cache, &c).await.is_err());
    }

    #[tokio::test]
    async fn filter_with_revocation_rejects_token_without_jti() {
        use axum::http::header::AUTHORIZATION;
        let secret = AppConfig::get().jwt_secret.clone();
        let legacy = serde_json::json!({
            "sub": 1, "email": "a@b.co", "exp": Utc::now().timestamp() + 3600
        });
        let token = encode(
            &Header::new(Algorithm::HS256),
            &legacy,
            &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
        )
        .unwrap();
        let mut req = axum::http::Request::builder()
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let session = AppSession::for_test();

        let strict = JwtAuthFilter::with_revocation_policy(Cache::memory(), false);
        assert!(strict.before(&mut req, &session).await.is_err());
        // 폐기 기능을 안 쓰는 기본 필터는 예전 토큰도 만료까지 허용
        assert!(JwtAuthFilter::boxed()
            .before(&mut req, &session)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn filter_rejects_revoked_and_allows_others() {
        use axum::http::header::AUTHORIZATION;

        let cache = Cache::memory();
        let filter = JwtAuthFilter::with_revocation_policy(cache.clone(), false);
        let session = AppSession::for_test();
        let token = create_jwt(5, "a@b.co").unwrap();
        let claims = verify_jwt(&token).unwrap();
        let make_req = || {
            axum::http::Request::builder()
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .body(axum::body::Body::empty())
                .unwrap()
        };

        assert!(filter.before(&mut make_req(), &session).await.is_ok());
        revoke_jwt(&cache, &claims).await.unwrap();
        let res = filter.before(&mut make_req(), &session).await;
        assert_eq!(res.unwrap_err().status(), StatusCode::UNAUTHORIZED);
    }
}
