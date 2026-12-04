//! http 요청을 https로 되돌리는 리다이렉트 (`FORCE_HTTPS=true`).
//!
//! 앱이 직접 TLS를 끝내지 않고 프록시/로드밸런서가 끝내는 구성을 전제로 하므로
//! `TRUST_PROXY=true`일 때만 켤 수 있다(설정 검증). 판단은 `X-Forwarded-Proto`의 가장 오른쪽 값
//! (우리 프록시가 붙인 값)만 신뢰한다. 헤더가 없으면 스킴을 알 수 없으므로 통과시켜
//! 프록시가 헤더를 안 붙이는 구성에서 무한 리다이렉트가 나지 않게 한다.
//! 헬스체크(`/healthz`, `/readyz`)는 로드밸런서가 http로 찌르므로 제외한다.

use axum::{
    extract::Request,
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

/// 리다이렉트가 필요하면 이동할 `https://...` 주소를 돌려준다.
pub fn https_redirect_target(headers: &HeaderMap, path_and_query: &str) -> Option<String> {
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|v| v.trim().to_ascii_lowercase())?;
    if proto == "https" {
        return None;
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok())?;
    if !is_safe_host(host) {
        return None;
    }
    Some(format!("https://{host}{path_and_query}"))
}

/// Host 헤더로 만든 리다이렉트가 다른 곳으로 새지 않도록 호스트로 쓸 수 있는 문자만 허용한다.
fn is_safe_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
}

fn is_probe(path: &str) -> bool {
    matches!(path, "/healthz" | "/readyz")
}

pub async fn force_https(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if !is_probe(path) {
        let pq = req
            .uri()
            .path_and_query()
            .map(|v| v.as_str())
            .unwrap_or("/");
        if let Some(target) = https_redirect_target(req.headers(), pq) {
            // 308: 메서드와 본문을 바꾸지 않는다
            return (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, target)]).into_response();
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest, middleware, routing::get, Router};
    use tower::ServiceExt;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        h
    }

    #[test]
    fn redirects_http_and_passes_https() {
        let http = headers(&[("host", "example.com"), ("x-forwarded-proto", "http")]);
        assert_eq!(
            https_redirect_target(&http, "/a?b=1").as_deref(),
            Some("https://example.com/a?b=1")
        );
        let https = headers(&[("host", "example.com"), ("x-forwarded-proto", "https")]);
        assert_eq!(https_redirect_target(&https, "/"), None);
    }

    #[test]
    fn trusts_only_rightmost_forwarded_proto() {
        // 클라이언트가 앞에 https를 끼워 넣어도 프록시가 붙인 오른쪽 값(http)이 기준
        let h = headers(&[
            ("host", "example.com"),
            ("x-forwarded-proto", "https, http"),
        ]);
        assert!(https_redirect_target(&h, "/").is_some());
        let h = headers(&[
            ("host", "example.com"),
            ("x-forwarded-proto", "http, https"),
        ]);
        assert_eq!(https_redirect_target(&h, "/"), None);
    }

    #[test]
    fn missing_header_or_unsafe_host_does_not_redirect() {
        assert_eq!(
            https_redirect_target(&headers(&[("host", "example.com")]), "/"),
            None
        );
        let evil = headers(&[("host", "evil.com/x@y"), ("x-forwarded-proto", "http")]);
        assert_eq!(https_redirect_target(&evil, "/"), None);
    }

    fn app() -> Router {
        Router::new()
            .route("/x", get(|| async { "ok" }))
            .route("/healthz", get(|| async { "ok" }))
            .layer(middleware::from_fn(force_https))
    }

    async fn call(path: &str, proto: &str) -> Response {
        app()
            .oneshot(
                HttpRequest::builder()
                    .uri(path)
                    .header("host", "example.com")
                    .header("x-forwarded-proto", proto)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn middleware_redirects_with_308_but_skips_probes() {
        let res = call("/x?a=1", "http").await;
        assert_eq!(res.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(res.headers()[header::LOCATION], "https://example.com/x?a=1");

        assert_eq!(call("/healthz", "http").await.status(), StatusCode::OK);
        assert_eq!(call("/x", "https").await.status(), StatusCode::OK);
    }
}
