//! ai-Nex Wasm 필터 (`wasm` feature). 인증·접근 정책을 `.wasm` 플러그인으로 실행하고,
//! 파일을 바꾸면 재시작 없이 반영한다.
//!
//! ```ignore
//! let auth = WasmFilter::new(WasmFilter::options("plugins"), config.trust_proxy, &["x-user-id"])?;
//! app.group("/api", &[Arc::new(auth)], |g| g.get("/me", me));
//! ```
//!
//! 플러그인 디렉터리에 쓸 수 있으면 인증을 우회할 수 있으므로 배포 계정만 쓰게 한다.
//! 디렉터리가 비어 있으면 모든 요청이 통과한다. 반드시 있어야 하는 파일은 `Options::required` 에 적는다.

use crate::{
    core::{AppSession, Filter},
    rate_limit::client_ip,
};
use ainex_core::{
    filter::FilterResult, waf, HttpFilterKind, MemoryStore, OnError, Plugins, Watch, DEFAULT_FUEL,
    DEFAULT_MAX_MEMORY, DEFAULT_TIMEOUT,
};
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use std::{path::PathBuf, sync::Arc};

pub use ainex_core::Options;

/// `http-filter` world 플러그인을 파일명 순으로 실행하는 필터.
pub struct WasmFilter {
    plugins: Arc<Plugins<HttpFilterKind>>,
    /// 버리면 감시가 멈추므로 필터와 수명을 같이한다
    _watch: Watch,
    trust_proxy: bool,
    trusted_headers: Vec<HeaderName>,
}

impl WasmFilter {
    /// 기본 설정. 플러그인 실행에 실패하면 요청을 막는다(503).
    /// `lookup` 값이 필요하면 `store` 를 `MemoryStore::new(values)` 로 바꾼다.
    pub fn options(dir: impl Into<PathBuf>) -> Options {
        Options {
            dir: dir.into(),
            required: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            fuel: DEFAULT_FUEL,
            max_memory: DEFAULT_MAX_MEMORY,
            on_error: OnError::Closed,
            store: Arc::new(MemoryStore::default()),
        }
    }

    /// 플러그인을 로드하고 디렉터리 감시를 시작한다. tokio 런타임 안에서 호출한다.
    ///
    /// `trusted_headers` 는 플러그인만 설정할 수 있는 헤더다. 클라이언트가 보낸 값은 먼저 제거한다.
    /// 플러그인이 설정하고 핸들러가 믿는 헤더는 모두 여기에 적어야 한다.
    pub fn new(
        options: Options,
        trust_proxy: bool,
        trusted_headers: &[&str],
    ) -> anyhow::Result<Self> {
        let trusted_headers = trusted_headers
            .iter()
            .map(|name| name.parse::<HeaderName>())
            .collect::<Result<Vec<_>, _>>()?;
        let plugins = Arc::new(Plugins::new(options)?);
        let watch = plugins.watch()?;
        Ok(Self {
            plugins,
            _watch: watch,
            trust_proxy,
            trusted_headers,
        })
    }

    /// 플러그인에 넘길 요청. 본문은 핸들러가 읽어야 하므로 넘기지 않는다.
    fn plugin_request(&self, req: &Request) -> waf::Request {
        // 중첩 라우터에서는 req.uri() 의 접두사가 잘려 있다
        let uri = req
            .extensions()
            .get::<OriginalUri>()
            .map_or_else(|| req.uri(), |original| &original.0);
        let host = req
            .headers()
            .get(header::HOST)
            .map(lossy)
            .or_else(|| uri.authority().map(ToString::to_string))
            .unwrap_or_default();
        waf::Request {
            method: req.method().to_string(),
            host,
            path: uri.path().to_string(),
            query: uri.query().map(str::to_string),
            client_ip: client_ip(req.headers(), req.extensions(), self.trust_proxy),
            headers: header_list(req.headers()),
        }
    }
}

#[async_trait]
impl Filter for WasmFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        for name in &self.trusted_headers {
            req.headers_mut().remove(name);
        }

        // 요청 도중 교체되어도 같은 집합을 끝까지 쓴다
        let plugins = self.plugins.snapshot();
        if plugins.is_empty() {
            return Ok(());
        }
        let mut input = self.plugin_request(req);

        for plugin in plugins.iter() {
            match self.plugins.before(plugin, &input).await {
                // 실패했지만 OnError::Open
                Ok(None) => {}
                Ok(Some(FilterResult::Next(set))) => {
                    if set.is_empty() {
                        continue;
                    }
                    for (name, value) in set {
                        let (name, value) = parse_header(&plugin.name, &name, &value)?;
                        req.headers_mut().insert(name, value);
                    }
                    input.headers = header_list(req.headers());
                }
                Ok(Some(FilterResult::Respond(res))) => {
                    return Err(plugin_response(&plugin.name, res))
                }
                // 원인은 코어가 로그에 남긴다
                Err(_) => {
                    return Err(
                        (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable").into_response()
                    )
                }
            }
        }
        Ok(())
    }
}

/// 위젯 한 번의 출력 상한. 넘으면 버린다(홈 렌더가 플러그인 때문에 커지지 않게).
pub const WIDGET_MAX_BYTES: usize = 64 * 1024;

/// `http-filter` world 플러그인을 요청 필터가 아니라 화면 조각(위젯) 렌더러로 쓴다.
/// 호출 규약: 가상 요청 `GET /_widget/<slot>` 을 넘기고, `respond` 200 의 본문을 HTML 조각으로 읽는다.
/// 필터와 같은 디렉터리를 쓰지 않는다. 위젯은 요청을 막을 수 없고 실패하면 그 조각만 빠진다.
/// 본문은 신뢰할 수 없는 값이므로 호출자가 반드시 sanitize 한다.
pub struct WasmWidgets {
    plugins: Arc<Plugins<HttpFilterKind>>,
    _watch: Watch,
}

impl WasmWidgets {
    /// 실패하면 그 위젯만 건너뛰도록 `OnError::Open` 으로 연다.
    pub fn options(dir: impl Into<PathBuf>) -> Options {
        let mut options = WasmFilter::options(dir);
        options.on_error = OnError::Open;
        options
    }

    /// 플러그인을 로드하고 디렉터리 감시를 시작한다. tokio 런타임 안에서 호출한다.
    pub fn new(options: Options) -> anyhow::Result<Self> {
        let plugins = Arc::new(Plugins::new(options)?);
        let watch = plugins.watch()?;
        Ok(Self {
            plugins,
            _watch: watch,
        })
    }

    /// `file` 이름의 위젯을 실행한다. 로드된 파일의 해시가 `hash`(SHA-256 hex)와 다르면
    /// (교체·변조) 실행하지 않는다. 실패·상한 초과·비정상 응답은 `None`.
    pub async fn render(&self, file: &str, hash: &str, slot: &str) -> Option<String> {
        let snapshot = self.plugins.snapshot();
        let plugin = snapshot.iter().find(|p| p.name == file)?;
        if !plugin.hash.eq_ignore_ascii_case(hash) {
            tracing::warn!(plugin = %file, "위젯 해시 불일치: 실행하지 않음");
            return None;
        }
        let input = waf::Request {
            method: "GET".into(),
            host: "widget.local".into(),
            path: format!("/_widget/{slot}"),
            query: None,
            client_ip: "127.0.0.1".into(),
            headers: Vec::new(),
        };
        match self.plugins.before(plugin, &input).await {
            Ok(Some(FilterResult::Respond(res))) if res.status == 200 => {
                if res.body.len() > WIDGET_MAX_BYTES {
                    tracing::warn!(plugin = %file, "위젯 출력이 상한을 넘음");
                    return None;
                }
                Some(String::from_utf8_lossy(&res.body).into_owned())
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(plugin = %file, error = %e, "위젯 실행 실패");
                None
            }
        }
    }
}

/// UTF-8 이 아닌 값도 빼지 않는다. 빼면 중복 헤더가 플러그인에게만 하나로 보인다.
fn lossy(value: &HeaderValue) -> String {
    String::from_utf8_lossy(value.as_bytes()).into_owned()
}

fn header_list(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| (name.to_string(), lossy(value)))
        .collect()
}

fn invalid_output(plugin: &str, what: &str) -> Response {
    // 값은 비밀일 수 있어 남기지 않는다
    tracing::error!(plugin, what, "플러그인이 잘못된 값을 반환");
    (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response()
}

fn parse_header(
    plugin: &str,
    name: &str,
    value: &str,
) -> Result<(HeaderName, HeaderValue), Response> {
    match (name.parse(), HeaderValue::from_str(value)) {
        (Ok(name), Ok(value)) => Ok((name, value)),
        _ => Err(invalid_output(plugin, "header")),
    }
}

fn plugin_response(plugin: &str, res: waf::ainex::plugin::types::Response) -> Response {
    // 1xx 는 최종 응답이 될 수 없다
    let status = match StatusCode::from_u16(res.status) {
        Ok(status) if !status.is_informational() => status,
        _ => return invalid_output(plugin, "status"),
    };
    let mut headers = HeaderMap::new();
    for (name, value) in &res.headers {
        match parse_header(plugin, name, value) {
            Ok((name, value)) => headers.append(name, value),
            Err(error) => return error,
        };
    }
    (status, headers, res.body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::AppConfig,
        core::{App, AppResult, Ctx, Filter},
    };
    use ainex_core::{MemoryStore, OnError, Values};
    use axum::{
        body::{to_bytes, Body},
        extract::ConnectInfo,
        http::{header, HeaderMap, HeaderValue, Request, StatusCode},
        response::IntoResponse,
        Router,
    };
    use sqlx::pool::PoolOptions;
    use std::{
        collections::HashMap,
        net::SocketAddr,
        path::{Path, PathBuf},
        process::Command,
        sync::{Arc, OnceLock},
        time::Duration,
    };
    use tempfile::TempDir;
    use tower::ServiceExt;

    /// 테스트 플러그인을 한 번만 빌드한다. 바깥 cargo 와 잠금이 겹치지 않게 target 을 따로 둔다.
    fn guest() -> &'static [u8] {
        static WASM: OnceLock<Vec<u8>> = OnceLock::new();
        WASM.get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let target: PathBuf = root.join("target/wasm-guests");
            let status = Command::new(env!("CARGO"))
                .args(["build", "--locked", "--release"])
                .args(["--target", "wasm32-wasip2"])
                .arg("--manifest-path")
                .arg(root.join("tests/guests/ainex-filter/Cargo.toml"))
                .arg("--target-dir")
                .arg(&target)
                .status()
                .expect("cargo 실행");
            assert!(
                status.success(),
                "플러그인 빌드 실패 (rustup target add wasm32-wasip2)"
            );
            std::fs::read(target.join("wasm32-wasip2/release/ainex_filter.wasm")).unwrap()
        })
    }

    /// 운영 배포와 같이 임시 파일을 쓴 뒤 rename 한다.
    fn deploy(dir: &TempDir, name: &str) {
        let temp = dir.path().join(format!(".{name}.tmp"));
        std::fs::write(&temp, guest()).unwrap();
        std::fs::rename(temp, dir.path().join(name)).unwrap();
    }

    /// 플러그인 파일명별 `lookup("user")` 값: `10_a` → alpha, `20_b` → beta
    fn options(dir: &TempDir) -> Options {
        let user = |v: &str| HashMap::from([("user".to_string(), v.to_string())]);
        let mut options = WasmFilter::options(dir.path());
        // 상한을 시험하는 곳이 아니므로 느린 CI 에 걸리지 않게 넉넉히 둔다
        options.timeout = Duration::from_secs(5);
        options.store = Arc::new(MemoryStore::new(Values::from([
            ("10_a.wasm".to_string(), user("alpha")),
            ("20_b.wasm".to_string(), user("beta")),
        ])));
        options
    }

    fn filter(options: Options) -> Arc<WasmFilter> {
        Arc::new(WasmFilter::new(options, false, &["x-user-id"]).unwrap())
    }

    fn dir_with(names: &[&str]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for name in names {
            deploy(&dir, name);
        }
        dir
    }

    async fn show(ctx: Ctx) -> AppResult {
        Ok(format!(
            "user={} chain={}",
            ctx.header("x-user-id").unwrap_or("-"),
            ctx.header("x-chain").unwrap_or("-")
        )
        .into_response())
    }

    fn router(filter: Arc<WasmFilter>) -> Router {
        // DB를 쓰지 않으므로 연결하지 않는 lazy 풀로 충분하다
        let pool = PoolOptions::<crate::db::Db>::new()
            .connect_lazy(
                &crate::dialect::dummy_url("none").replace("localhost", "u:p@127.0.0.1:1"),
            )
            .unwrap();
        App::with_pool(AppConfig::get(), pool)
            .group("/api", &[filter], |g| g.get("/me", show))
            .into_router()
    }

    async fn call(router: &Router, headers: &[(&str, &str)]) -> (StatusCode, HeaderMap, String) {
        let mut builder = Request::builder().uri("/api/me?q=1");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let mut req = builder.body(Body::empty()).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo("10.0.0.7:5555".parse::<SocketAddr>().unwrap()));
        let res = router.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        (
            parts.status,
            parts.headers,
            String::from_utf8_lossy(&body).into_owned(),
        )
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[tokio::test]
    async fn widget_renders_html_fragment_for_matching_hash_only() {
        let dir = dir_with(&["w.wasm"]);
        let mut options = WasmWidgets::options(dir.path());
        options.timeout = Duration::from_secs(5);
        assert_eq!(options.on_error, OnError::Open);
        let widgets = WasmWidgets::new(options).unwrap();
        let hash = sha256_hex(guest());
        let html = widgets.render("w.wasm", &hash, "home_main").await.unwrap();
        assert!(html.starts_with("<p>slot=home_main</p>"), "{html}");
        // 해시가 다르거나 없는 파일은 실행하지 않는다
        assert!(widgets
            .render("w.wasm", &"0".repeat(64), "home_main")
            .await
            .is_none());
        assert!(widgets
            .render("none.wasm", &hash, "home_main")
            .await
            .is_none());
    }

    #[test]
    fn default_policy_is_closed() {
        assert_eq!(WasmFilter::options("x").on_error, OnError::Closed);
    }

    #[tokio::test]
    async fn next_sets_headers_for_the_handler() {
        let dir = dir_with(&["10_a.wasm"]);
        let app = router(filter(options(&dir)));

        let (status, _, body) = call(&app, &[]).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "user=alpha chain=-");
    }

    #[tokio::test]
    async fn forged_trusted_header_never_reaches_plugin_or_handler() {
        // lookup 값이 없는 이름이라 플러그인은 아무것도 설정하지 않는다
        let dir = dir_with(&["30_none.wasm"]);
        let app = router(filter(options(&dir)));
        let forged = [("x-user-id", "1"), ("X-User-Id", "2")];

        let (_, _, body) = call(&app, &forged).await;
        assert_eq!(body, "user=- chain=-");

        let (_, _, echo) = call(&app, &[forged[0], ("x-act", "echo")]).await;
        assert!(echo.ends_with('|'), "플러그인이 위조 값을 받음: {echo}");
    }

    #[tokio::test]
    async fn forged_trusted_header_is_removed_even_without_plugins() {
        let dir = dir_with(&[]);
        let app = router(filter(options(&dir)));

        let (_, _, body) = call(&app, &[("x-user-id", "1")]).await;

        assert_eq!(body, "user=- chain=-");
    }

    #[tokio::test]
    async fn request_carries_original_path_and_client_ip() {
        let dir = dir_with(&["10_a.wasm"]);
        let app = router(filter(options(&dir)));
        let headers = [
            ("x-act", "echo"),
            ("host", "example.com"),
            ("x-forwarded-for", "9.9.9.9"),
        ];

        let (_, _, body) = call(&app, &headers).await;
        // 중첩 라우터에서도 잘리지 않은 경로. trust_proxy=false 면 XFF 를 믿지 않는다
        assert_eq!(body, "GET|example.com|/api/me|q=1|10.0.0.7|");

        let trusting = WasmFilter::new(options(&dir), true, &[]).unwrap();
        let (_, _, body) = call(&router(Arc::new(trusting)), &headers).await;
        assert_eq!(body, "GET|example.com|/api/me|q=1|9.9.9.9|");
    }

    #[tokio::test]
    async fn respond_ends_the_request_with_the_plugin_response() {
        let dir = dir_with(&["10_a.wasm"]);
        let app = router(filter(options(&dir)));

        let (status, headers, body) = call(&app, &[("x-act", "deny")]).await;

        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, "denied");
        let cookies: Vec<_> = headers.get_all(header::SET_COOKIE).iter().collect();
        assert!(cookies.contains(&&HeaderValue::from_static("a=1")));
        assert!(cookies.contains(&&HeaderValue::from_static("b=2")));
    }

    #[tokio::test]
    async fn invalid_plugin_output_is_500() {
        let dir = dir_with(&["10_a.wasm"]);
        let app = router(filter(options(&dir)));

        for act in ["bad-status", "bad-response-header", "bad-next-header"] {
            let (status, _, _) = call(&app, &[("x-act", act)]).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{act}");
        }
    }

    #[tokio::test]
    async fn plugins_run_in_name_order_and_see_earlier_headers() {
        let dir = dir_with(&["20_b.wasm", "10_a.wasm"]);
        let app = router(filter(options(&dir)));

        let (_, _, body) = call(&app, &[("x-act", "chain")]).await;

        assert_eq!(body, "user=- chain=alphabeta");
    }

    #[tokio::test]
    async fn failure_is_503_by_default_and_skipped_when_open() {
        let dir = dir_with(&["10_a.wasm"]);

        let closed = router(filter(options(&dir)));
        let (status, _, _) = call(&closed, &[("x-act", "trap")]).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

        let mut open = options(&dir);
        open.on_error = OnError::Open;
        let open = router(filter(open));
        let (status, _, body) = call(&open, &[("x-act", "trap"), ("x-user-id", "1")]).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "user=- chain=-"));
    }

    #[tokio::test]
    async fn replaced_plugin_applies_without_restart() {
        let dir = dir_with(&["10_a.wasm"]);
        let app = router(filter(options(&dir)));
        assert_eq!(call(&app, &[]).await.2, "user=alpha chain=-");

        std::fs::rename(dir.path().join("10_a.wasm"), dir.path().join("20_b.wasm")).unwrap();

        // 감시 디바운스(200ms) + 컴파일 시간
        for _ in 0..200 {
            if call(&app, &[]).await.2 == "user=beta chain=-" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("교체가 반영되지 않음");
    }

    #[tokio::test]
    async fn invalid_trusted_header_name_is_an_error() {
        let dir = dir_with(&[]);

        assert!(WasmFilter::new(options(&dir), false, &["bad name"]).is_err());
    }

    #[tokio::test]
    async fn non_utf8_header_values_are_not_hidden_from_plugins() {
        let dir = dir_with(&["10_a.wasm"]);
        let filter = Arc::new(WasmFilter::new(options(&dir), false, &[]).unwrap());
        let mut req = Request::builder()
            .uri("/")
            .header("x-act", "echo")
            .header("x-user-id", HeaderValue::from_bytes(b"a\xff").unwrap())
            .body(Body::empty())
            .unwrap();

        let res = filter
            .before(&mut req, &crate::core::AppSession::for_test())
            .await
            .unwrap_err();
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();

        assert!(String::from_utf8_lossy(&body).ends_with("|a\u{fffd}"));
    }
}
