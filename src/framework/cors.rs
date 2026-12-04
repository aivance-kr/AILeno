//! CORS 레이어. `CORS_ORIGINS`가 비어 있으면(기본값) 레이어를 붙이지 않는다.
//!
//! 레이어는 전역 필터(CSRF·rate limit)와 세션 바깥에 붙으므로 preflight(`OPTIONS`)는
//! 필터에 막히지 않고 `CorsLayer`가 바로 응답한다.

use axum::http::{HeaderValue, Method};
use std::time::Duration;
use tower_http::cors::{AllowHeaders, AllowOrigin, CorsLayer};

/// 설정값으로 CORS 레이어를 만든다.
///
/// - `origins`가 비어 있으면 `Ok(None)` (CORS 비활성)
/// - `"*"`는 모든 출처 허용이며 `credentials`와 함께 쓸 수 없다 (브라우저 규격 위반)
/// - 출처는 `https://app.example.com` 형식이어야 한다
pub fn build_cors_layer(
    origins: &[String],
    credentials: bool,
    max_age_secs: u64,
) -> Result<Option<CorsLayer>, String> {
    if origins.is_empty() {
        return Ok(None);
    }

    let allow_origin = if origins.iter().any(|o| o == "*") {
        if credentials {
            return Err(
                "CORS_ORIGINS='*' 는 CORS_CREDENTIALS=true 와 함께 쓸 수 없습니다.".to_string(),
            );
        }
        AllowOrigin::any()
    } else {
        let mut values = Vec::with_capacity(origins.len());
        for origin in origins {
            let value = HeaderValue::from_str(origin)
                .map_err(|_| format!("CORS_ORIGINS 값이 올바르지 않습니다: '{origin}'"))?;
            values.push(value);
        }
        AllowOrigin::list(values)
    };

    let layer = CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        // 요청이 물어본 헤더를 그대로 허용 (Authorization, X-CSRF-TOKEN, HX-* 등).
        // 허용 출처가 이미 제한돼 있으므로 헤더까지 좁힐 실익이 작다.
        .allow_headers(AllowHeaders::mirror_request())
        .allow_credentials(credentials)
        .max_age(Duration::from_secs(max_age_secs));

    Ok(Some(layer))
}

/// `CORS_ORIGINS` 원문(쉼표 구분)을 출처 목록으로 나눈다.
pub fn parse_origins(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
        routing::get,
        Router,
    };
    use tower::ServiceExt;

    fn origins(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn app(layer: CorsLayer) -> Router {
        Router::new()
            .route("/x", get(|| async { "ok" }))
            .layer(layer)
    }

    fn preflight(origin: &str) -> Request<Body> {
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/x")
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "x-csrf-token")
            .body(Body::empty())
            .unwrap()
    }

    #[test]
    fn parses_comma_separated_origins() {
        assert_eq!(
            parse_origins(" https://a.com , ,https://b.com "),
            vec!["https://a.com", "https://b.com"]
        );
        assert!(parse_origins("").is_empty());
    }

    #[test]
    fn empty_origins_disable_cors() {
        assert!(build_cors_layer(&[], false, 600).unwrap().is_none());
    }

    #[test]
    fn wildcard_with_credentials_is_rejected() {
        assert!(build_cors_layer(&origins(&["*"]), true, 600).is_err());
        assert!(build_cors_layer(&origins(&["*"]), false, 600).is_ok());
    }

    #[test]
    fn invalid_origin_is_rejected() {
        assert!(build_cors_layer(&origins(&["bad\nvalue"]), false, 600).is_err());
    }

    #[tokio::test]
    async fn preflight_allows_listed_origin() {
        let layer = build_cors_layer(&origins(&["https://app.example.com"]), true, 600)
            .unwrap()
            .unwrap();
        let res = app(layer)
            .oneshot(preflight("https://app.example.com"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let h = res.headers();
        assert_eq!(
            h[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "https://app.example.com"
        );
        assert_eq!(h[header::ACCESS_CONTROL_ALLOW_CREDENTIALS], "true");
        assert_eq!(h[header::ACCESS_CONTROL_ALLOW_HEADERS], "x-csrf-token");
        assert_eq!(h[header::ACCESS_CONTROL_MAX_AGE], "600");
    }

    #[tokio::test]
    async fn unlisted_origin_gets_no_allow_origin() {
        let layer = build_cors_layer(&origins(&["https://app.example.com"]), false, 600)
            .unwrap()
            .unwrap();
        let res = app(layer)
            .oneshot(preflight("https://evil.example.com"))
            .await
            .unwrap();
        assert!(res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());
    }

    #[tokio::test]
    async fn simple_request_carries_allow_origin() {
        let layer = build_cors_layer(&origins(&["*"]), false, 600)
            .unwrap()
            .unwrap();
        let req = Request::builder()
            .uri("/x")
            .header(header::ORIGIN, "https://any.example.com")
            .body(Body::empty())
            .unwrap();
        let res = app(layer).oneshot(req).await.unwrap();
        assert_eq!(res.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    }
}
