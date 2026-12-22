//! CORS 레이어. `CORS_ORIGINS`가 비어 있으면(기본값) 레이어를 붙이지 않는다.
//!
//! 레이어는 전역 필터(CSRF·rate limit)와 세션 바깥에 붙으므로 preflight(`OPTIONS`)는
//! 필터에 막히지 않고 `CorsLayer`가 바로 응답한다.

use axum::http::{header, HeaderMap, HeaderValue, Method};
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

/// 쿠키 인증을 쓰는 WebSocket 연결을 받아도 되는 출처인지 판단한다.
///
/// 브라우저는 WebSocket 에 CORS 를 적용하지 않으므로 서버가 `Origin` 을 직접 확인해야 한다.
/// - `Origin` 이 없으면 허용: 브라우저는 항상 보내므로 브라우저가 아닌 클라이언트다.
/// - `Host` 와 호스트·포트가 같으면 허용. TLS 를 프록시가 끝내면 스킴을 알 수 없어 비교하지 않는다.
/// - `credentials` 가 켜져 있으면 `origins` 에 적힌 출처도 허용한다(`*` 는 해당 없음).
pub(crate) fn ws_origin_allowed(
    headers: &HeaderMap,
    origins: &[String],
    credentials: bool,
) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let same_host = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .zip(host)
        .is_some_and(|(origin, host)| origin.eq_ignore_ascii_case(host));
    same_host || (credentials && origins.iter().any(|o| o == origin))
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
    fn ws_origin_must_match_host_or_credentialed_cors_list() {
        let check = |origin: Option<&str>, list: &[&str], credentials: bool| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, "app.example:8080".parse().unwrap());
            if let Some(o) = origin {
                h.insert(header::ORIGIN, o.parse().unwrap());
            }
            ws_origin_allowed(&h, &origins(list), credentials)
        };
        assert!(check(None, &[], false));
        assert!(check(Some("https://app.example:8080"), &[], false));
        assert!(check(Some("http://APP.example:8080"), &[], false));

        assert!(!check(Some("null"), &[], false));
        assert!(!check(Some("https://app.example"), &[], false), "포트 다름");
        assert!(!check(
            Some("https://app.example:8080.evil.com"),
            &[],
            false
        ));

        let front = "https://front.example";
        assert!(check(Some(front), &[front], true));
        assert!(!check(Some(front), &[front], false), "자격 증명 꺼짐");
        assert!(!check(Some("https://evil.example"), &[front], true));
        assert!(!check(Some(front), &["*"], true));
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
