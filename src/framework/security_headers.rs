//! 전역 보안 응답 헤더. 핸들러가 이미 같은 헤더를 넣었으면 덮어쓰지 않는다
//! (예: 정적·업로드 파일의 sandbox CSP).
//!
//! 기본 헤더: `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`.
//! `Strict-Transport-Security`는 production + `SESSION_SECURE=true`일 때만 기본 켜진다.
//! CSP는 `SECURITY_CSP`를 지정했을 때만 붙고, 기본은 Report-Only(위반을 차단하지 않고 보고만)이다.

use axum::{
    extract::Request,
    http::{header::HeaderName, HeaderValue},
    middleware::Next,
    response::Response,
};
use std::sync::Arc;

/// 헤더 구성 입력값. 테스트에서 `AppConfig`(OnceLock) 없이 직접 만든다.
#[derive(Debug, Clone)]
pub struct SecurityHeadersSettings {
    pub enabled: bool,
    /// `DENY` | `SAMEORIGIN`
    pub frame_options: String,
    /// 0이면 HSTS 미전송
    pub hsts_max_age_secs: u64,
    /// 비어 있으면 CSP 미전송
    pub csp: String,
    pub csp_report_only: bool,
}

/// 응답마다 같은 헤더 목록을 재사용한다.
#[derive(Debug, Clone)]
pub struct SecurityHeaders(Arc<Vec<(HeaderName, HeaderValue)>>);

impl SecurityHeaders {
    /// 설정을 검증해 헤더 목록을 만든다. 값이 헤더로 쓸 수 없으면 `Err`.
    pub fn build(s: &SecurityHeadersSettings) -> Result<Self, String> {
        let mut list: Vec<(HeaderName, HeaderValue)> = Vec::new();
        if !s.enabled {
            return Ok(Self(Arc::new(list)));
        }

        let frame = s.frame_options.trim().to_ascii_uppercase();
        if frame != "DENY" && frame != "SAMEORIGIN" {
            return Err(format!(
                "SECURITY_FRAME_OPTIONS='{}' 는 지원하지 않습니다. (DENY | SAMEORIGIN)",
                s.frame_options
            ));
        }

        let mut push = |name: &'static str, value: &str| -> Result<(), String> {
            let v = HeaderValue::from_str(value)
                .map_err(|_| format!("{name} 헤더 값이 올바르지 않습니다: '{value}'"))?;
            list.push((HeaderName::from_static(name), v));
            Ok(())
        };

        push("x-content-type-options", "nosniff")?;
        push("x-frame-options", &frame)?;
        push("referrer-policy", "strict-origin-when-cross-origin")?;
        push(
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), payment=()",
        )?;
        if s.hsts_max_age_secs > 0 {
            push(
                "strict-transport-security",
                &format!("max-age={}; includeSubDomains", s.hsts_max_age_secs),
            )?;
        }
        let csp = s.csp.trim();
        if !csp.is_empty() {
            let name = if s.csp_report_only {
                "content-security-policy-report-only"
            } else {
                "content-security-policy"
            };
            push(name, csp)?;
        }

        Ok(Self(Arc::new(list)))
    }

    /// 헤더를 하나도 붙이지 않는 인스턴스
    pub fn disabled() -> Self {
        Self(Arc::new(Vec::new()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 응답에 없는 헤더만 채운다.
    pub async fn apply(self, req: Request, next: Next) -> Response {
        let mut res = next.run(req).await;
        let headers = res.headers_mut();
        for (name, value) in self.0.iter() {
            if !headers.contains_key(name) {
                headers.insert(name.clone(), value.clone());
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Request as HttpRequest},
        middleware,
        routing::get,
        Router,
    };
    use tower::ServiceExt;

    fn settings() -> SecurityHeadersSettings {
        SecurityHeadersSettings {
            enabled: true,
            frame_options: "DENY".into(),
            hsts_max_age_secs: 0,
            csp: String::new(),
            csp_report_only: true,
        }
    }

    async fn get_headers(s: SecurityHeadersSettings) -> axum::http::HeaderMap {
        let sh = SecurityHeaders::build(&s).unwrap();
        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .route(
                "/own",
                get(|| async { ([(header::X_CONTENT_TYPE_OPTIONS, "custom")], "ok") }),
            )
            .layer(middleware::from_fn(move |req, next| {
                sh.clone().apply(req, next)
            }));
        let res = app
            .oneshot(HttpRequest::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        res.headers().clone()
    }

    #[tokio::test]
    async fn adds_default_headers() {
        let h = get_headers(settings()).await;
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h["x-frame-options"], "DENY");
        assert_eq!(h["referrer-policy"], "strict-origin-when-cross-origin");
        assert!(h.contains_key("permissions-policy"));
        assert!(!h.contains_key("strict-transport-security"));
        assert!(!h.contains_key("content-security-policy"));
        assert!(!h.contains_key("content-security-policy-report-only"));
    }

    #[tokio::test]
    async fn hsts_only_when_max_age_set() {
        let mut s = settings();
        s.hsts_max_age_secs = 31_536_000;
        let h = get_headers(s).await;
        assert_eq!(
            h["strict-transport-security"],
            "max-age=31536000; includeSubDomains"
        );
    }

    #[tokio::test]
    async fn csp_defaults_to_report_only() {
        let mut s = settings();
        s.csp = "default-src 'self'".into();
        let h = get_headers(s.clone()).await;
        assert_eq!(
            h["content-security-policy-report-only"],
            "default-src 'self'"
        );
        assert!(!h.contains_key("content-security-policy"));

        s.csp_report_only = false;
        let h = get_headers(s).await;
        assert_eq!(h["content-security-policy"], "default-src 'self'");
    }

    #[tokio::test]
    async fn disabled_adds_nothing() {
        let mut s = settings();
        s.enabled = false;
        assert!(SecurityHeaders::build(&s).unwrap().is_empty());
        let h = get_headers(s).await;
        assert!(!h.contains_key("x-frame-options"));
    }

    #[tokio::test]
    async fn handler_header_is_not_overwritten() {
        let sh = SecurityHeaders::build(&settings()).unwrap();
        let app = Router::new()
            .route(
                "/own",
                get(|| async { ([(header::X_CONTENT_TYPE_OPTIONS, "custom")], "ok") }),
            )
            .layer(middleware::from_fn(move |req, next| {
                sh.clone().apply(req, next)
            }));
        let res = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/own")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.headers()["x-content-type-options"], "custom");
    }

    #[test]
    fn rejects_bad_frame_options_and_header_values() {
        let mut s = settings();
        s.frame_options = "ALLOW-FROM x".into();
        assert!(SecurityHeaders::build(&s).is_err());

        let mut s = settings();
        s.csp = "bad\nvalue".into();
        assert!(SecurityHeaders::build(&s).is_err());
    }

    #[test]
    fn frame_options_is_case_insensitive() {
        let mut s = settings();
        s.frame_options = "sameorigin".into();
        assert!(SecurityHeaders::build(&s).is_ok());
    }
}
