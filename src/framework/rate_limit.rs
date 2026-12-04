//! Rate limiting 필터와 로그인 시도 제한 (F-18).
//!
//! 저장소는 캐시 추상화(`Cache`, F-21)를 쓴다. 메모리 드라이버는 프로세스 단위,
//! Redis 드라이버는 다중 인스턴스 공유다. 고정 윈도우 방식이며 `Cache::incr`가
//! 키 생성 시에만 TTL을 걸어 주므로 윈도우 경과 후 자동 복구된다.
//!
//! 캐시 오류 시에는 서비스 가용성을 우선해 요청을 통과시키고(fail-open) 경고 로그만 남긴다.

use crate::framework::{
    cache::Cache,
    config::AppConfig,
    core::{AppSession, BoxedFilter, Filter},
};
use async_trait::async_trait;
use axum::{
    extract::{ConnectInfo, OriginalUri, Request},
    http::{header, Extensions, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// 클라이언트 식별 불가 시 쓰는 키
const UNKNOWN_IP: &str = "unknown";
/// `unknown` 폴백 오류 로그를 프로세스당 1회만 남기기 위한 표식
static UNKNOWN_IP_LOGGED: AtomicBool = AtomicBool::new(false);
/// 로그인 계정 키 최대 길이 (긴 입력으로 캐시 키가 비대해지는 것 방지)
const MAX_ACCOUNT_LEN: usize = 100;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// 클라이언트 IP. `trust_proxy`가 true일 때만 `X-Forwarded-For`를 신뢰한다
/// (리버스 프록시 뒤가 아니면 헤더 위조로 제한을 우회할 수 있으므로 기본은 소켓 주소).
///
/// 신뢰하는 프록시 1단이 덧붙인 **가장 오른쪽 값**을 쓴다. 왼쪽 값은 클라이언트가 임의로 보낼 수 있다.
/// IP 형식이 아니면 소켓 주소로 폴백한다.
pub fn client_ip(headers: &HeaderMap, extensions: &Extensions, trust_proxy: bool) -> String {
    if trust_proxy {
        let forwarded = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .map(str::trim)
            .and_then(|v| v.parse::<IpAddr>().ok());
        if let Some(ip) = forwarded {
            return ip.to_string();
        }
    }
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_else(|| {
            // 운영 서버는 항상 ConnectInfo를 제공한다. 없으면 모든 요청이 한 버킷으로 묶이므로 설정 오류다
            if !UNKNOWN_IP_LOGGED.swap(true, Ordering::Relaxed) {
                tracing::error!(
                    "ConnectInfo 없음 → 클라이언트 IP를 식별할 수 없어 'unknown' 버킷으로 처리"
                );
            }
            UNKNOWN_IP.to_string()
        })
}

/// 429 응답 + `Retry-After`. API(`/api` 하위)는 `api_fail`과 같은 JSON 포맷.
pub fn too_many_requests(is_api: bool, message: &str, retry_after: u64) -> Response {
    let retry_after = retry_after.max(1);
    let mut res = if is_api {
        let body = json!({
            "status": 429,
            "error": "Too Many Requests",
            "message": message,
        });
        (StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response()
    } else {
        (StatusCode::TOO_MANY_REQUESTS, message.to_string()).into_response()
    };
    if let Ok(value) = retry_after.to_string().parse() {
        res.headers_mut().insert(header::RETRY_AFTER, value);
    }
    res
}

// ───────────────────────────── RateLimitFilter ─────────────────────────────

/// IP 기준 요청 횟수 제한 필터. 라우트 그룹/전역에 바인딩한다.
///
/// `Filter::boxed()`(Default) 대신 캐시를 보유하므로 `RateLimitFilter::build(..)` /
/// `RateLimitFilter::from_config(..)`로 만든다. `scope`가 다르면 카운터가 분리된다.
pub struct RateLimitFilter {
    cache: Cache,
    scope: String,
    max: u32,
    window_secs: u64,
    trust_proxy: bool,
    /// 캐시 오류 시 요청을 통과시킬지(true) 차단할지(false)
    fail_open: bool,
}

impl RateLimitFilter {
    pub fn build(
        cache: Cache,
        scope: &str,
        max: u32,
        window_secs: u64,
        trust_proxy: bool,
        fail_open: bool,
    ) -> BoxedFilter {
        Arc::new(Self {
            cache,
            scope: scope.to_string(),
            max,
            window_secs: window_secs.max(1),
            trust_proxy,
            fail_open,
        })
    }

    /// `RATE_LIMIT_MAX` / `RATE_LIMIT_WINDOW_SECS` / `TRUST_PROXY` 설정으로 만든다.
    /// `RATE_LIMIT_ENABLED=false`면 항상 통과하는 필터가 된다.
    pub fn from_config(cache: Cache, scope: &str) -> BoxedFilter {
        let cfg = AppConfig::get();
        let max = if cfg.rate_limit_enabled {
            cfg.rate_limit_max
        } else {
            u32::MAX
        };
        Self::build(
            cache,
            scope,
            max,
            cfg.rate_limit_window_secs,
            cfg.trust_proxy,
            cfg.rate_limit_fail_open,
        )
    }

    /// 카운트를 올리고, 한도 초과면 `Some(재시도까지 남은 초)`를 돌려준다.
    async fn hit(&self, ip: &str) -> Option<u64> {
        let key = format!("rl:{}:{ip}", self.scope);
        let start_key = format!("{key}:t");
        let count = match self.cache.incr(&key, 1, self.window_secs).await {
            Ok(n) => n,
            Err(e) => {
                if self.fail_open {
                    tracing::warn!(error = %e, "rate limit 캐시 오류 → 통과(fail-open)");
                    return None;
                }
                tracing::error!(error = %e, "rate limit 캐시 오류 → 차단(fail-closed)");
                return Some(self.window_secs);
            }
        };
        let now = now_secs();
        if count == 1 {
            // 윈도우 시작 시각(Retry-After 계산용). 카운터와 같은 TTL
            let _ = self.cache.set(&start_key, &now, self.window_secs).await;
        }
        if count <= i64::from(self.max) {
            return None;
        }
        let start = self
            .cache
            .get::<u64>(&start_key)
            .await
            .ok()
            .flatten()
            .unwrap_or(now);
        Some((start + self.window_secs).saturating_sub(now).max(1))
    }
}

#[async_trait]
impl Filter for RateLimitFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        // 그룹 필터는 nest로 접두사가 제거된 경로를 보므로 원본 경로로 API 여부를 판단한다
        let path = req
            .extensions()
            .get::<OriginalUri>()
            .map(|u| u.0.path().to_string())
            .unwrap_or_else(|| req.uri().path().to_string());
        // 정적 파일은 페이지당 다수 요청이라 제한 대상에서 제외한다
        if path.starts_with("/public/") {
            return Ok(());
        }
        let ip = client_ip(req.headers(), req.extensions(), self.trust_proxy);

        match self.hit(&ip).await {
            None => Ok(()),
            Some(retry_after) => {
                tracing::warn!(scope = %self.scope, ip = %ip, "rate limit 초과");
                Err(too_many_requests(
                    is_api_path(&path),
                    "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.",
                    retry_after,
                ))
            }
        }
    }
}

// ───────────────────────────── 로그인 시도 제한 ─────────────────────────────

/// 로그인 시도 횟수 제한. 계정+IP 조합 기준이라 타인이 남의 계정을 잠가 버리는 것을 막는다.
///
/// 컨트롤러에서 `LoginThrottle::from_config(&ctx.cache)`로 만들어 쓴다.
/// 흐름: 인증 전에 `attempt`(시도 1회를 원자적으로 센다) → 성공 시 `clear`.
/// 한도(`max_attempts`)를 넘으면 윈도우가 끝날 때까지 거부한다.
///
/// 카운터 증가가 곧 검사이므로 캐시가 읽기·쓰기 어느 쪽이든 고장 나면 시도를 거부한다(fail-closed).
/// 계정 존재 여부가 드러나지 않도록 없는 계정도 똑같이 센다.
pub struct LoginThrottle {
    cache: Cache,
    max_attempts: u32,
    window_secs: u64,
}

impl LoginThrottle {
    pub fn new(cache: Cache, max_attempts: u32, window_secs: u64) -> Self {
        Self {
            cache,
            max_attempts,
            window_secs: window_secs.max(1),
        }
    }

    /// `LOGIN_MAX_ATTEMPTS` / `LOGIN_ATTEMPT_WINDOW_SECS` 설정으로 만든다.
    pub fn from_config(cache: &Cache) -> Self {
        let cfg = AppConfig::get();
        Self::new(
            cache.clone(),
            cfg.login_max_attempts,
            cfg.login_attempt_window_secs,
        )
    }

    fn id(account: &str, ip: &str) -> String {
        let account: String = account
            .trim()
            .to_lowercase()
            .chars()
            .take(MAX_ACCOUNT_LEN)
            .collect();
        format!("{account}:{ip}")
    }

    /// 로그인 시도 1회를 센다. 허용이면 `Ok(())`, 한도 초과나 캐시 오류면 `Err(대기 초)`.
    pub async fn attempt(&self, account: &str, ip: &str) -> Result<(), u64> {
        let key = format!("login:try:{}", Self::id(account, ip));
        let start_key = format!("{key}:t");
        let count = match self.cache.incr(&key, 1, self.window_secs).await {
            Ok(n) => n,
            Err(e) => {
                tracing::error!(error = %e, "로그인 시도 카운터 오류 → 시도 거부(fail-closed)");
                return Err(self.window_secs);
            }
        };
        let now = now_secs();
        if count == 1 {
            // 윈도우 시작 시각(남은 시간 계산용). 실패해도 대기 시간이 최대값으로 보일 뿐이다
            let _ = self.cache.set(&start_key, &now, self.window_secs).await;
        }
        if count <= i64::from(self.max_attempts) {
            return Ok(());
        }
        let start = self
            .cache
            .get::<u64>(&start_key)
            .await
            .ok()
            .flatten()
            .unwrap_or(now);
        tracing::warn!(ip = %ip, "로그인 시도 초과 → 일시 거부");
        Err((start + self.window_secs).saturating_sub(now).max(1))
    }

    /// 로그인 성공 시 시도 카운터를 지운다.
    pub async fn clear(&self, account: &str, ip: &str) {
        let key = format!("login:try:{}", Self::id(account, ip));
        let _ = self.cache.forget(&key).await;
        let _ = self.cache.forget(&format!("{key}:t")).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn headers_with_xff(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", v.parse().unwrap());
        h
    }

    #[test]
    fn client_ip_ignores_xff_unless_trusted() {
        let mut ext = Extensions::new();
        ext.insert(ConnectInfo("10.0.0.7:5555".parse::<SocketAddr>().unwrap()));
        let h = headers_with_xff("1.2.3.4, 9.9.9.9");
        assert_eq!(client_ip(&h, &ext, false), "10.0.0.7");
        assert_eq!(client_ip(&h, &ext, true), "9.9.9.9");
        // 위조 값만 있거나 IP 형식이 아니면 소켓 주소로 폴백
        let junk = headers_with_xff("not-an-ip");
        assert_eq!(client_ip(&junk, &ext, true), "10.0.0.7");
        assert_eq!(
            client_ip(&HeaderMap::new(), &Extensions::new(), true),
            "unknown"
        );
    }

    #[tokio::test]
    async fn login_throttle_blocks_after_max_and_clears() {
        let t = LoginThrottle::new(Cache::memory(), 3, 60);
        for _ in 0..3 {
            assert_eq!(t.attempt("A@x.com", "1.1.1.1").await, Ok(()));
        }
        // 4번째는 거부(대소문자·공백 무시), 남은 시간은 윈도우 이내
        let wait = t.attempt("a@x.com ", "1.1.1.1").await.unwrap_err();
        assert!((1..=60).contains(&wait));
        // 다른 IP·다른 계정은 영향 없음
        assert_eq!(t.attempt("a@x.com", "2.2.2.2").await, Ok(()));
        assert_eq!(t.attempt("b@x.com", "1.1.1.1").await, Ok(()));
        // 성공 로그인으로 해제
        t.clear("a@x.com", "1.1.1.1").await;
        assert_eq!(t.attempt("a@x.com", "1.1.1.1").await, Ok(()));
    }

    #[tokio::test]
    async fn login_throttle_recovers_after_window() {
        let t = LoginThrottle::new(Cache::memory(), 1, 1);
        assert_eq!(t.attempt("a", "ip").await, Ok(()));
        assert!(t.attempt("a", "ip").await.is_err());
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(t.attempt("a", "ip").await, Ok(()));
    }

    #[tokio::test]
    async fn filter_hit_blocks_over_limit_then_recovers() {
        let cache = Cache::memory();
        let f = RateLimitFilter {
            cache,
            scope: "t".into(),
            max: 2,
            window_secs: 1,
            trust_proxy: false,
            fail_open: true,
        };
        assert_eq!(f.hit("ip").await, None);
        assert_eq!(f.hit("ip").await, None);
        let retry = f.hit("ip").await.expect("3번째는 차단");
        assert_eq!(retry, 1);
        assert_eq!(f.hit("other").await, None);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(f.hit("ip").await, None);
    }

    #[test]
    fn too_many_requests_api_is_json_with_retry_after() {
        let res = too_many_requests(true, "x", 7);
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers()[header::RETRY_AFTER], "7");
        assert!(res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json"));
        let web = too_many_requests(false, "x", 0);
        assert_eq!(web.headers()[header::RETRY_AFTER], "1");
    }

    async fn limited_app(max: u32) -> crate::framework::testing::TestClient {
        use crate::framework::core::{App, AppResult, Ctx};
        use sqlx::mysql::MySqlPoolOptions;

        async fn ok(ctx: Ctx) -> AppResult {
            ctx.api_ok(serde_json::json!({}), "ok")
        }
        async fn page(_ctx: Ctx) -> AppResult {
            Ok("page".into_response())
        }
        // DB를 쓰지 않으므로 연결하지 않는 lazy 풀로 충분하다
        let pool = MySqlPoolOptions::new()
            .connect_lazy("mysql://u:p@127.0.0.1:1/none")
            .unwrap();
        let app = App::with_pool(AppConfig::get(), pool);
        let filter = RateLimitFilter::build(app.cache_handle(), "t", max, 1, false, true);
        let app = app
            .global_filter(filter)
            .get("/page", page)
            .get("/api/v1/ping", ok);
        crate::framework::testing::TestClient::new(app.into_router())
    }

    #[tokio::test]
    async fn router_returns_429_with_retry_after_and_api_json() {
        let mut c = limited_app(2).await;
        c.peer("10.0.0.1:1000");
        assert_eq!(c.get("/page").await.status, StatusCode::OK);
        assert_eq!(c.get("/api/v1/ping").await.status, StatusCode::OK);

        let web = c.get("/page").await;
        assert_eq!(web.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(web.header(header::RETRY_AFTER).is_some());

        let api = c.get("/api/v1/ping").await;
        assert_eq!(api.status, StatusCode::TOO_MANY_REQUESTS);
        let body = api.json();
        assert_eq!(body["status"], 429);
        assert_eq!(body["error"], "Too Many Requests");
        assert!(api.header(header::RETRY_AFTER).is_some());

        // 다른 IP는 영향 없음
        c.peer("10.0.0.2:1000");
        assert_eq!(c.get("/page").await.status, StatusCode::OK);

        // 윈도우 경과 후 복구
        c.peer("10.0.0.1:1000");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(c.get("/page").await.status, StatusCode::OK);
    }

    /// 모든 호출이 실패하는 캐시(장애 상황 재현)
    struct BrokenStore;

    #[async_trait]
    impl crate::framework::cache::CacheStore for BrokenStore {
        async fn get(
            &self,
            _: &str,
        ) -> Result<Option<String>, crate::framework::cache::CacheError> {
            Err(crate::framework::cache::CacheError("down".into()))
        }
        async fn set(
            &self,
            _: &str,
            _: &str,
            _: Option<Duration>,
        ) -> Result<(), crate::framework::cache::CacheError> {
            Err(crate::framework::cache::CacheError("down".into()))
        }
        async fn forget(&self, _: &str) -> Result<bool, crate::framework::cache::CacheError> {
            Err(crate::framework::cache::CacheError("down".into()))
        }
        async fn incr(
            &self,
            _: &str,
            _: i64,
            _: Option<Duration>,
        ) -> Result<i64, crate::framework::cache::CacheError> {
            Err(crate::framework::cache::CacheError("down".into()))
        }
    }

    /// 읽기는 성공하고 쓰기만 실패하는 캐시(부분 장애)
    struct WriteOnlyBrokenStore;

    #[async_trait]
    impl crate::framework::cache::CacheStore for WriteOnlyBrokenStore {
        async fn get(
            &self,
            _: &str,
        ) -> Result<Option<String>, crate::framework::cache::CacheError> {
            Ok(None)
        }
        async fn set(
            &self,
            _: &str,
            _: &str,
            _: Option<Duration>,
        ) -> Result<(), crate::framework::cache::CacheError> {
            Err(crate::framework::cache::CacheError("read-only".into()))
        }
        async fn forget(&self, _: &str) -> Result<bool, crate::framework::cache::CacheError> {
            Ok(false)
        }
        async fn incr(
            &self,
            _: &str,
            _: i64,
            _: Option<Duration>,
        ) -> Result<i64, crate::framework::cache::CacheError> {
            Err(crate::framework::cache::CacheError("read-only".into()))
        }
    }

    #[tokio::test]
    async fn login_attempt_fails_closed_when_cache_is_down() {
        let t = LoginThrottle::new(Cache::new(BrokenStore), 3, 60);
        assert_eq!(t.attempt("a", "ip").await, Err(60));
    }

    #[tokio::test]
    async fn login_attempt_fails_closed_when_only_writes_fail() {
        // 읽기는 성공해도 쓰기(카운터 증가)가 실패하면 시도를 거부한다
        let t = LoginThrottle::new(Cache::new(WriteOnlyBrokenStore), 3, 60);
        assert_eq!(t.attempt("a", "ip").await, Err(60));
    }

    #[tokio::test]
    async fn rate_limit_fail_open_flag_controls_cache_outage() {
        let make = |fail_open| RateLimitFilter {
            cache: Cache::new(BrokenStore),
            scope: "t".into(),
            max: 2,
            window_secs: 5,
            trust_proxy: false,
            fail_open,
        };
        assert_eq!(make(true).hit("ip").await, None);
        assert_eq!(make(false).hit("ip").await, Some(5));
    }
}
