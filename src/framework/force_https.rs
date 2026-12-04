//! http 요청을 https로 되돌리는 리다이렉트 (`FORCE_HTTPS=true`).
//!
//! 앱이 직접 TLS를 끝내지 않고 프록시/로드밸런서가 끝내는 구성을 전제로 하므로
//! `TRUST_PROXY=true`일 때만 켤 수 있다(설정 검증). 판단은 `X-Forwarded-Proto`의 가장 오른쪽 값
//! (우리 프록시가 붙인 값)만 신뢰한다. 헤더가 없으면 스킴을 알 수 없으므로 통과시켜
//! 프록시가 헤더를 안 붙이는 구성에서 무한 리다이렉트가 나지 않게 한다.
//! 헬스체크(`/healthz`, `/readyz`)는 로드밸런서가 http로 찌르므로 제외한다.
//!
//! 이동할 호스트는 요청의 `Host` 헤더가 아니라 설정한 허용 목록(`FORCE_HTTPS_HOSTS`)에서만 고른다.
//! 목록에 없는 호스트는 400으로 거부해 Host 헤더 조작으로 임의 주소로 보내는 것을 막는다.

use axum::{
    extract::Request,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::sync::Arc;

#[derive(Debug, PartialEq, Eq)]
pub enum HttpsDecision {
    /// 그대로 처리
    Pass,
    /// 이 주소(`https://...`)로 보낸다
    Redirect(String),
    /// http인데 허용 목록에 없는 호스트
    BadHost,
}

/// `Host` 값에서 포트를 떼고 소문자로 만든다. (`[::1]:80` 형식도 처리)
fn host_without_port(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    if h.starts_with('[') {
        return match h.find(']') {
            Some(end) => h[..=end].to_string(),
            None => h,
        };
    }
    h.rsplit_once(':')
        .map(|(name, _)| name.to_string())
        .unwrap_or(h)
}

pub fn decide(
    headers: &HeaderMap,
    path_and_query: &str,
    allowed_hosts: &[String],
) -> HttpsDecision {
    let Some(proto) = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|v| v.trim().to_ascii_lowercase())
    else {
        return HttpsDecision::Pass;
    };
    if proto == "https" {
        return HttpsDecision::Pass;
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(host_without_port)
        .unwrap_or_default();
    match allowed_hosts.iter().find(|h| **h == host) {
        Some(h) => HttpsDecision::Redirect(format!("https://{h}{path_and_query}")),
        None => HttpsDecision::BadHost,
    }
}

fn is_probe(path: &str) -> bool {
    matches!(path, "/healthz" | "/readyz")
}

/// `FORCE_HTTPS_HOSTS`를 소문자 호스트 목록으로 바꾼다.
pub fn parse_hosts(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 허용 호스트는 도메인/IP 문자만 쓴다(리다이렉트 주소를 구성하므로 엄격히 검사).
pub fn validate_hosts(hosts: &[String]) -> Result<(), String> {
    if hosts.is_empty() {
        return Err(
            "FORCE_HTTPS=true 에는 FORCE_HTTPS_HOSTS(허용 호스트, 쉼표 구분)가 필요합니다.".into(),
        );
    }
    for h in hosts {
        let ok = !h.is_empty()
            && h.len() <= 255
            && h.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':')
            });
        if !ok {
            return Err(format!("FORCE_HTTPS_HOSTS 값이 올바르지 않습니다: '{h}'"));
        }
    }
    Ok(())
}

pub async fn force_https(hosts: Arc<Vec<String>>, req: Request, next: Next) -> Response {
    if !is_probe(req.uri().path()) {
        let pq = req
            .uri()
            .path_and_query()
            .map(|v| v.as_str())
            .unwrap_or("/");
        match decide(req.headers(), pq, &hosts) {
            HttpsDecision::Pass => {}
            HttpsDecision::BadHost => {
                return (StatusCode::BAD_REQUEST, "invalid host").into_response();
            }
            HttpsDecision::Redirect(target) => {
                // 307: 메서드·본문을 유지하면서 브라우저가 영구 캐시하지 않게 한다
                let mut res =
                    (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, target)]).into_response();
                res.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                res.headers_mut().insert(
                    header::VARY,
                    HeaderValue::from_static("X-Forwarded-Proto, Host"),
                );
                return res;
            }
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest, middleware, routing::get, Router};
    use tower::ServiceExt;

    fn hosts() -> Vec<String> {
        vec!["example.com".to_string()]
    }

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
    fn redirects_http_to_allowed_host_and_passes_https() {
        let http = headers(&[("host", "Example.com:80"), ("x-forwarded-proto", "http")]);
        assert_eq!(
            decide(&http, "/a?b=1", &hosts()),
            HttpsDecision::Redirect("https://example.com/a?b=1".into())
        );
        let https = headers(&[("host", "example.com"), ("x-forwarded-proto", "https")]);
        assert_eq!(decide(&https, "/", &hosts()), HttpsDecision::Pass);
    }

    #[test]
    fn trusts_only_rightmost_forwarded_proto() {
        let h = headers(&[
            ("host", "example.com"),
            ("x-forwarded-proto", "https, http"),
        ]);
        assert!(matches!(
            decide(&h, "/", &hosts()),
            HttpsDecision::Redirect(_)
        ));
        let h = headers(&[
            ("host", "example.com"),
            ("x-forwarded-proto", "http, https"),
        ]);
        assert_eq!(decide(&h, "/", &hosts()), HttpsDecision::Pass);
    }

    #[test]
    fn missing_proto_header_passes() {
        assert_eq!(
            decide(&headers(&[("host", "example.com")]), "/", &hosts()),
            HttpsDecision::Pass
        );
    }

    #[test]
    fn unlisted_or_malicious_host_is_bad_host() {
        for host in ["evil.com", "example.com.evil.com", "evil.com/x@example.com"] {
            let h = headers(&[("host", host), ("x-forwarded-proto", "http")]);
            assert_eq!(decide(&h, "/", &hosts()), HttpsDecision::BadHost, "{host}");
        }
        let no_host = headers(&[("x-forwarded-proto", "http")]);
        assert_eq!(decide(&no_host, "/", &hosts()), HttpsDecision::BadHost);
    }

    #[test]
    fn host_config_is_validated() {
        assert!(validate_hosts(&[]).is_err());
        assert!(validate_hosts(&["a b".to_string()]).is_err());
        assert!(validate_hosts(&parse_hosts(" Example.com , api.example.com ")).is_ok());
        assert_eq!(parse_hosts("A.com,,b.com"), vec!["a.com", "b.com"]);
    }

    fn app() -> Router {
        let hosts = Arc::new(hosts());
        Router::new()
            .route("/x", get(|| async { "ok" }))
            .route("/healthz", get(|| async { "ok" }))
            .layer(middleware::from_fn(move |req, next| {
                force_https(hosts.clone(), req, next)
            }))
    }

    async fn call(path: &str, proto: &str, host: &str) -> Response {
        app()
            .oneshot(
                HttpRequest::builder()
                    .uri(path)
                    .header("host", host)
                    .header("x-forwarded-proto", proto)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn middleware_redirects_with_307_no_store_and_skips_probes() {
        let res = call("/x?a=1", "http", "example.com").await;
        assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(res.headers()[header::LOCATION], "https://example.com/x?a=1");
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(res.headers()[header::VARY], "X-Forwarded-Proto, Host");

        assert_eq!(
            call("/x", "http", "evil.com").await.status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            call("/healthz", "http", "evil.com").await.status(),
            StatusCode::OK
        );
        assert_eq!(
            call("/x", "https", "example.com").await.status(),
            StatusCode::OK
        );
    }
}
