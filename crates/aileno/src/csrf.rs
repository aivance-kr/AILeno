use crate::core::{full_path, is_api_path, AppSession, Filter};
use async_trait::async_trait;
use axum::{
    extract::Request,
    http::{header::CONTENT_TYPE, Method, StatusCode},
    response::{IntoResponse, Response},
};
use uuid::Uuid;

pub const CSRF_SESSION_KEY: &str = "_csrf_token";
pub(crate) const CSRF_FIELD_NAME: &str = "_csrf_token";
pub(crate) const CSRF_HEADER_NAME: &str = "x-csrf-token";

/// 폼 본문(urlencoded/multipart) 검증이 필요한 요청에 붙는 표식.
/// 본문은 `Ctx` 추출 단계에서 파싱되므로 실제 비교는 거기서 수행한다.
#[derive(Clone, Debug)]
pub(crate) struct CsrfPending(pub String);

pub(crate) async fn get_or_create_csrf_token(session: &AppSession) -> String {
    if let Some(token) = session.get::<String>(CSRF_SESSION_KEY).await {
        return token;
    }
    let token = Uuid::new_v4().to_string();
    let _ = session.set(CSRF_SESSION_KEY, &token).await;
    token
}

/// 세션 기반 CSRF 보호 필터. `/api` 하위(JWT 무상태 API)는 검사하지 않는다.
#[derive(Default)]
pub struct CsrfFilter;

#[async_trait]
impl Filter for CsrfFilter {
    async fn before(&self, req: &mut Request, session: &AppSession) -> Result<(), Response> {
        if is_api_path(&full_path(req.extensions(), req.uri())) {
            return Ok(());
        }
        if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
            let _ = get_or_create_csrf_token(session).await;
            return Ok(());
        }

        let Some(expected) = session.get::<String>(CSRF_SESSION_KEY).await else {
            return Err((
                StatusCode::FORBIDDEN,
                "CSRF 세션 토큰이 없거나 만료되었습니다.",
            )
                .into_response());
        };

        // 1) 헤더(X-CSRF-TOKEN): HTMX / fetch
        if let Some(h) = req
            .headers()
            .get(CSRF_HEADER_NAME)
            .and_then(|v| v.to_str().ok())
        {
            if h == expected {
                return Ok(());
            }
            return Err((StatusCode::FORBIDDEN, "유효하지 않은 CSRF 토큰입니다.").into_response());
        }

        // 2) 폼 본문(_csrf_token): Ctx 추출 시 검증
        let ct = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if ct.starts_with("application/x-www-form-urlencoded")
            || ct.starts_with("multipart/form-data")
        {
            req.extensions_mut().insert(CsrfPending(expected));
            return Ok(());
        }

        Err((StatusCode::FORBIDDEN, "CSRF 토큰 검증에 실패했습니다.").into_response())
    }
}
