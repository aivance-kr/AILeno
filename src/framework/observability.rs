//! 운영 관측성: tracing 로깅 초기화, 요청 ID·요청 로그 미들웨어, 헬스체크 엔드포인트.
//!
//! - 로그 필터: `RUST_LOG` > `LOG_LEVEL` > `info`
//! - 로그 포맷: `LOG_FORMAT=pretty|json` (기본: production은 json, 그 외 pretty)
//! - 요청 로그에는 메서드·경로(쿼리스트링 제외)·상태·지연시간·요청 ID만 남긴다.
//!   헤더(쿠키·Authorization)와 본문은 절대 기록하지 않는다.

use crate::framework::{
    config::{env, AppConfig},
    core::AppState,
};
use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::time::Instant;
use tracing::Instrument;
use tracing_subscriber::EnvFilter;

pub const REQUEST_ID_HEADER: &str = "x-request-id";
const MAX_REQUEST_ID_LEN: usize = 64;

/// 요청 확장에 담기는 요청 ID (핸들러에서 `req.extensions().get::<RequestId>()`로 조회)
#[derive(Debug, Clone)]
pub struct RequestId(pub String);

/// 로그 출력 형식
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,
    Json,
}

impl LogFormat {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pretty" => Some(Self::Pretty),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// 로그 필터 문자열 결정: `RUST_LOG` > `LOG_LEVEL` > `info`
fn resolve_filter(rust_log: &str, log_level: &str) -> String {
    [rust_log, log_level]
        .into_iter()
        .map(str::trim)
        .find(|v| !v.is_empty())
        .unwrap_or("info")
        .to_string()
}

/// tracing 구독자를 전역으로 등록한다. 이미 등록돼 있으면 무시한다(여러 번 호출 안전).
pub fn init_logging(config: &AppConfig) {
    let format = match LogFormat::parse(&env("LOG_FORMAT", "")) {
        Some(f) => f,
        None if config.is_dev() => LogFormat::Pretty,
        None => LogFormat::Json,
    };
    let directive = resolve_filter(&env("RUST_LOG", ""), &env("LOG_LEVEL", ""));
    let filter = EnvFilter::try_new(&directive).unwrap_or_else(|_| EnvFilter::new("info"));

    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    let _ = match format {
        LogFormat::Pretty => builder.try_init(),
        LogFormat::Json => builder.json().try_init(),
    };
}

/// 수신한 `X-Request-Id`가 안전하면 그대로 쓰고, 없거나 부적합하면 새로 만든다.
/// (길이 1~64, 영숫자·`-`·`_`·`.`만 허용 — 로그 인젝션 방지)
fn resolve_request_id(incoming: Option<&HeaderValue>) -> String {
    incoming
        .and_then(|v| v.to_str().ok())
        .filter(|v| {
            !v.is_empty()
                && v.len() <= MAX_REQUEST_ID_LEN
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

/// 요청 ID 부여 + 요청당 1줄 로그 + 응답 `X-Request-Id` 헤더. 가장 바깥 레이어로 적용한다.
pub async fn request_log(mut req: Request, next: Next) -> Response {
    let request_id = resolve_request_id(req.headers().get(REQUEST_ID_HEADER));
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    req.extensions_mut().insert(RequestId(request_id.clone()));

    let started = Instant::now();
    let span = tracing::info_span!("request", request_id = %request_id);
    let mut response = next.run(req).instrument(span).await;
    let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
    let status = response.status();

    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }

    // 헬스체크는 프로브가 잦아 debug로 낮춘다.
    let probe = path == "/healthz" || path == "/readyz";
    if probe {
        tracing::debug!(%request_id, %method, %path, status = status.as_u16(), latency_ms, "request");
    } else if status.is_server_error() {
        tracing::warn!(%request_id, %method, %path, status = status.as_u16(), latency_ms, "request");
    } else {
        tracing::info!(%request_id, %method, %path, status = status.as_u16(), latency_ms, "request");
    }
    response
}

/// `GET /healthz` — 프로세스 생존 확인(의존성 점검 없음)
pub async fn healthz() -> &'static str {
    "ok"
}

/// `GET /readyz` — DB 핑 포함 준비 상태. 실패 시 503(상세 원인은 로그에만 남긴다).
pub async fn readyz(State(state): State<AppState>) -> Response {
    match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => (StatusCode::OK, "ok").into_response(),
        Err(e) => {
            tracing::error!(error = %e, "readyz: DB 핑 실패");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::testing::TestClient;
    use axum::{middleware, routing::get, Router};
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    #[derive(Clone, Default)]
    struct LogBuf(Arc<Mutex<Vec<u8>>>);

    impl io::Write for LogBuf {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl LogBuf {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    /// 현재 스레드에만 적용되는 JSON 구독자를 설치하고 버퍼를 돌려준다.
    fn capture_logs() -> (LogBuf, tracing::subscriber::DefaultGuard) {
        let buf = LogBuf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish();
        (buf, tracing::subscriber::set_default(subscriber))
    }

    fn test_router() -> Router {
        Router::new()
            .route("/hello", get(|| async { "hi" }))
            .route(
                "/boom",
                get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "x") }),
            )
            .layer(middleware::from_fn(request_log))
    }

    #[test]
    fn log_format_parses_known_values() {
        assert_eq!(LogFormat::parse(" JSON "), Some(LogFormat::Json));
        assert_eq!(LogFormat::parse("pretty"), Some(LogFormat::Pretty));
        assert_eq!(LogFormat::parse("xml"), None);
    }

    #[test]
    fn filter_prefers_rust_log_then_log_level_then_info() {
        assert_eq!(resolve_filter("debug", "warn"), "debug");
        assert_eq!(resolve_filter("", "warn"), "warn");
        assert_eq!(resolve_filter("  ", ""), "info");
    }

    #[test]
    fn request_id_accepts_safe_incoming_value() {
        let v = HeaderValue::from_static("abc-123_X.y");
        assert_eq!(resolve_request_id(Some(&v)), "abc-123_X.y");
    }

    #[test]
    fn request_id_regenerates_when_missing_or_unsafe() {
        let too_long = HeaderValue::from_str(&"a".repeat(65)).unwrap();
        let spaced = HeaderValue::from_static("a b");
        let empty = HeaderValue::from_static("");
        for bad in [None, Some(&too_long), Some(&spaced), Some(&empty)] {
            let id = resolve_request_id(bad);
            assert_eq!(id.len(), 36, "uuid 형식으로 재생성돼야 한다: {id}");
        }
    }

    #[tokio::test]
    async fn response_carries_generated_request_id() {
        let mut client = TestClient::new(test_router());
        let res = client.get("/hello").await;
        let id = res.header("x-request-id".parse().unwrap()).unwrap();
        assert_eq!(id.len(), 36);
    }

    #[tokio::test]
    async fn response_echoes_incoming_request_id() {
        use axum::{body::Body, http::Request as HttpRequest};
        use tower::ServiceExt;
        let req = HttpRequest::builder()
            .uri("/hello")
            .header("x-request-id", "trace-42")
            .body(Body::empty())
            .unwrap();
        let res = test_router().oneshot(req).await.unwrap();
        assert_eq!(res.headers()["x-request-id"], "trace-42");
    }

    #[tokio::test]
    async fn logs_exactly_one_line_per_request_with_fields() {
        let (buf, _guard) = capture_logs();
        let mut client = TestClient::new(test_router());
        let res = client.get("/hello").await;
        let id = res
            .header("x-request-id".parse().unwrap())
            .unwrap()
            .to_string();

        let text = buf.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "요청 1건당 1줄이어야 한다: {text}");
        let v: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        let f = &v["fields"];
        assert_eq!(f["request_id"], id.as_str());
        assert_eq!(f["method"], "GET");
        assert_eq!(f["path"], "/hello");
        assert_eq!(f["status"], 200);
        assert!(f["latency_ms"].is_number());
    }

    #[tokio::test]
    async fn server_errors_log_at_warn() {
        let (buf, _guard) = capture_logs();
        let mut client = TestClient::new(test_router());
        client.get("/boom").await;
        let v: serde_json::Value =
            serde_json::from_str(buf.text().lines().next().unwrap()).unwrap();
        assert_eq!(v["level"], "WARN");
        assert_eq!(v["fields"]["status"], 500);
    }

    #[tokio::test]
    async fn log_never_contains_query_cookie_or_authorization() {
        use axum::{body::Body, http::Request as HttpRequest};
        use tower::ServiceExt;
        let (buf, _guard) = capture_logs();
        let req = HttpRequest::builder()
            .uri("/hello?token=SECRET_QUERY")
            .header("cookie", "id=SECRET_COOKIE")
            .header("authorization", "Bearer SECRET_BEARER")
            .body(Body::empty())
            .unwrap();
        test_router().oneshot(req).await.unwrap();
        let text = buf.text();
        assert!(!text.contains("SECRET"), "민감정보가 로그에 남음: {text}");
        assert!(text.contains("\"path\":\"/hello\""));
    }

    #[tokio::test]
    async fn probe_requests_log_below_info() {
        let (buf, _guard) = capture_logs();
        let router = Router::new()
            .route("/healthz", get(healthz))
            .layer(middleware::from_fn(request_log));
        let mut client = TestClient::new(router);
        let res = client.get("/healthz").await;
        assert_eq!(res.text(), "ok");
        let v: serde_json::Value =
            serde_json::from_str(buf.text().lines().next().unwrap()).unwrap();
        assert_eq!(v["level"], "DEBUG");
    }
}
