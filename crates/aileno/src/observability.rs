//! 운영 관측성: tracing 로깅 초기화, 요청 ID·요청 로그 미들웨어, 헬스체크 엔드포인트.
//!
//! - 로그 필터: `RUST_LOG` > `LOG_LEVEL` > `info`
//! - 로그 포맷: `LOG_FORMAT=pretty|json` (기본: production은 json, 그 외 pretty)
//! - 요청 로그에는 메서드·경로·상태·지연시간·요청 ID만 남긴다. 경로는 원문이 아니라
//!   **등록된 라우트 패턴**(예: `/p/{token}`)으로 기록해 URL에 실린 비밀(토큰 등)이 로그에 남지 않게 한다.
//!   어떤 패턴과도 맞지 않는 경로(404 등)는 `/<unmatched>`로 기록한다. 쿼리스트링은 제외한다.
//!   헤더(쿠키·Authorization)와 본문은 절대 기록하지 않는다.

use crate::{
    config::{env, AppConfig},
    core::AppState,
};
use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{sync::Arc, time::Instant};
use tracing::Instrument;
use tracing_subscriber::EnvFilter;

pub(crate) const REQUEST_ID_HEADER: &str = "x-request-id";
const MAX_REQUEST_ID_LEN: usize = 64;

/// 요청 확장에 담기는 요청 ID (프레임워크 내부용)
#[derive(Debug, Clone)]
pub(crate) struct RequestId(pub String);

/// 로그 출력 형식
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogFormat {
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

/// 패턴과 맞지 않는 경로를 로그에 남길 때 쓰는 값(원문 경로는 기록하지 않는다)
pub(crate) const UNMATCHED_PATH: &str = "/<unmatched>";

/// 요청 경로를 로그용 라우트 패턴으로 바꾼다. 메서드는 보지 않는다(405도 마스킹).
///
/// 세그먼트 단위 매칭: 정적은 일치, `{param}`은 비어 있지 않은 1세그먼트, `{*wild}`는 나머지 1개 이상.
/// 여러 패턴이 맞으면 앞쪽 세그먼트부터 정적 > `{param}` > `{*wild}` 순으로 더 구체적인 패턴을 고른다.
/// 하나도 맞지 않으면 [`UNMATCHED_PATH`].
pub(crate) fn log_path(path: &str, patterns: &[String]) -> String {
    let segs: Vec<&str> = path.split('/').skip(1).collect();
    let mut best: Option<(Vec<u8>, &str)> = None;
    for pattern in patterns {
        let Some(score) = match_score(&segs, pattern) else {
            continue;
        };
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, pattern));
        }
    }
    best.map_or_else(|| UNMATCHED_PATH.to_string(), |(_, p)| p.to_string())
}

/// 패턴이 경로와 맞으면 세그먼트별 구체성 점수(정적 2, 파라미터 1, 와일드카드 0)를 돌려준다.
fn match_score(segs: &[&str], pattern: &str) -> Option<Vec<u8>> {
    let pat: Vec<&str> = pattern.split('/').skip(1).collect();
    let mut score = Vec::with_capacity(pat.len());
    for (i, p) in pat.iter().enumerate() {
        if p.starts_with("{*") {
            // 와일드카드는 마지막이어야 하고 나머지가 1개 이상(비어 있지 않음)이어야 한다
            let rest = segs.get(i..)?;
            if i + 1 != pat.len() || rest.is_empty() || rest.iter().all(|s| s.is_empty()) {
                return None;
            }
            score.push(0);
            return Some(score);
        }
        let seg = segs.get(i)?;
        if p.starts_with('{') {
            if seg.is_empty() {
                return None;
            }
            score.push(1);
        } else if p == seg {
            score.push(2);
        } else {
            return None;
        }
    }
    (pat.len() == segs.len()).then_some(score)
}

/// 요청 ID 부여 + 요청당 1줄 로그 + 응답 `X-Request-Id` 헤더. 가장 바깥 레이어로 적용한다.
/// `patterns`는 등록된 라우트 패턴 목록이며, 로그 `path`는 원문 대신 매칭된 패턴이다.
pub(crate) async fn request_log(
    patterns: Arc<Vec<String>>,
    mut req: Request,
    next: Next,
) -> Response {
    let request_id = resolve_request_id(req.headers().get(REQUEST_ID_HEADER));
    let method = req.method().clone();
    let raw_path = req.uri().path();
    // 프로브 판정은 마스킹 전 원문 기준
    let probe = raw_path == "/healthz" || raw_path == "/readyz";
    let path = log_path(raw_path, &patterns);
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
pub(crate) async fn healthz() -> &'static str {
    "ok"
}

/// `GET /readyz` — DB 핑 포함 준비 상태. 실패 시 503(상세 원인은 로그에만 남긴다).
pub(crate) async fn readyz(State(state): State<AppState>) -> Response {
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
    use crate::testing::TestClient;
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
        // 병렬 테스트에서 구독자 없는 스레드가 콜사이트 interest 를 "never" 로
        // 캐시해 캡처 테스트의 로그를 지우는 경합을 막기 위해, 프로세스 전역에
        // DEBUG 까지 받는 버리는 구독자를 한 번만 설치한다(스레드별 구독자가 우선).
        static GLOBAL_SINK: std::sync::Once = std::sync::Once::new();
        GLOBAL_SINK.call_once(|| {
            let sink = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_writer(io::sink)
                .finish();
            let _ = tracing::subscriber::set_global_default(sink);
        });
        let buf = LogBuf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish();
        (buf, tracing::subscriber::set_default(subscriber))
    }

    #[test]
    fn pool_exhaustion_is_logged_as_error_with_the_setting_to_check() {
        let (logs, _guard) = capture_logs();
        let _ = crate::core::AppError::from(sqlx::Error::PoolTimedOut);
        let text = logs.text();
        assert!(text.contains("\"level\":\"ERROR\""), "{text}");
        assert!(text.contains("DB_MAX_CONNECTIONS"), "{text}");
    }

    fn test_router() -> Router {
        Router::new()
            .route("/hello", get(|| async { "hi" }))
            .route(
                "/boom",
                get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "x") }),
            )
            .route("/p/{token}", get(|| async { "preview" }))
            .route("/b/new", get(|| async { "new" }))
            .route("/b/{slug}", get(|| async { "slug" }))
            .route("/b/{slug}/{id}", get(|| async { "item" }))
            .route("/public/{*path}", get(|| async { "file" }))
            .layer(log_layer())
    }

    fn log_layer() -> impl tower::Layer<
        axum::routing::Route,
        Service = impl tower::Service<
            Request,
            Response = Response,
            Error = std::convert::Infallible,
            Future = impl Send,
        > + Clone
                      + Send,
    > + Clone {
        let patterns = Arc::new(
            [
                "/hello",
                "/boom",
                "/healthz",
                "/p/{token}",
                "/b/new",
                "/b/{slug}",
                "/b/{slug}/{id}",
                "/public/{*path}",
            ]
            .map(String::from)
            .to_vec(),
        );
        middleware::from_fn(move |req, next| request_log(patterns.clone(), req, next))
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
            .layer(log_layer());
        let mut client = TestClient::new(router);
        let res = client.get("/healthz").await;
        assert_eq!(res.text(), "ok");
        let v: serde_json::Value =
            serde_json::from_str(buf.text().lines().next().unwrap()).unwrap();
        assert_eq!(v["level"], "DEBUG");
    }

    async fn logged_path(uri: &str) -> String {
        use axum::{body::Body, http::Request as HttpRequest};
        use tower::ServiceExt;
        let (buf, _guard) = capture_logs();
        let req = HttpRequest::builder().uri(uri).body(Body::empty()).unwrap();
        test_router().oneshot(req).await.unwrap();
        let text = buf.text();
        assert!(!text.contains("SECRETTOKEN"), "토큰이 로그에 남음: {text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["fields"]["path"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn token_path_is_logged_as_route_pattern() {
        assert_eq!(logged_path("/p/SECRETTOKEN123").await, "/p/{token}");
    }

    #[tokio::test]
    async fn multi_param_and_wildcard_log_patterns() {
        assert_eq!(logged_path("/b/SECRETTOKEN/42").await, "/b/{slug}/{id}");
        assert_eq!(
            logged_path("/public/css/SECRETTOKEN.css").await,
            "/public/{*path}"
        );
    }

    #[tokio::test]
    async fn static_route_wins_over_param() {
        assert_eq!(logged_path("/b/new").await, "/b/new");
        assert_eq!(logged_path("/b/other").await, "/b/{slug}");
    }

    #[tokio::test]
    async fn unmatched_paths_are_masked() {
        assert_eq!(logged_path("/p/SECRETTOKEN/extra").await, UNMATCHED_PATH);
        assert_eq!(logged_path("/p/SECRETTOKEN/").await, UNMATCHED_PATH);
        assert_eq!(logged_path("/SECRETTOKEN").await, UNMATCHED_PATH);
    }

    #[tokio::test]
    async fn method_mismatch_is_masked_too() {
        use axum::{body::Body, http::Request as HttpRequest};
        use tower::ServiceExt;
        let (buf, _guard) = capture_logs();
        let req = HttpRequest::builder()
            .method("POST")
            .uri("/p/SECRETTOKEN")
            .body(Body::empty())
            .unwrap();
        let res = test_router().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
        let text = buf.text();
        assert!(!text.contains("SECRETTOKEN"));
        assert!(text.contains("\"path\":\"/p/{token}\""));
    }

    #[test]
    fn log_path_handles_percent_encoding_and_empty_segments() {
        let pats = ["/p/{token}".to_string()];
        assert_eq!(log_path("/p/a%2Fb", &pats), "/p/{token}");
        assert_eq!(log_path("/p/", &pats), UNMATCHED_PATH);
        assert_eq!(log_path("/", &pats), UNMATCHED_PATH);
    }
}
