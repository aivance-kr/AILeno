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
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// 클라이언트 식별 불가 시 쓰는 키
const UNKNOWN_IP: &str = "unknown";
/// `unknown` 폴백 오류 로그를 프로세스당 1회만 남기기 위한 표식
static UNKNOWN_IP_LOGGED: AtomicBool = AtomicBool::new(false);
/// 캐시 장애 시 로그인 잠금을 유지하는 프로세스 로컬 폴백 (계정+IP → 상태).
/// 읽기만 살아 있는 부분 장애에서도 `check()`가 거부하도록 한다.
static FALLBACK_LOCKS: Mutex<Option<HashMap<String, FallbackEntry>>> = Mutex::new(None);
/// 폴백 항목 최대 개수 (공격자가 키를 늘려 메모리를 소진시키는 것 방지)
const MAX_FALLBACK_LOCKS: usize = 10_000;
/// 폴백 잠금 최대 지속 시간(초). 일시적 캐시 장애가 장시간 잠금으로 번지지 않게 한다
const FALLBACK_LOCK_CAP_SECS: u64 = 60;

#[derive(Default, Clone, Copy)]
struct FallbackEntry {
    fails: u32,
    window_until: u64,
    lock_until: u64,
}

/// 맵에 항목을 넣는다. 가득이면 만료분을 정리하고, 그래도 가득이면 잠기지 않은 카운터 중
/// 윈도우 만료가 가장 이른 것을 밀어낸다. **활성 잠금은 절대 밀어내지 않는다** — 밀어낼 수 있는
/// 항목이 없으면 새 항목을 버리고 error 로그를 남긴다(공격자가 키를 대량 생성해 잠금을 푸는 것 방지).
fn insert_bounded(
    map: &mut HashMap<String, FallbackEntry>,
    id: &str,
    entry: FallbackEntry,
    now: u64,
    max: usize,
) {
    if map.len() >= max && !map.contains_key(id) {
        map.retain(|_, e| e.lock_until > now || e.window_until > now);
        if map.len() >= max {
            let victim = map
                .iter()
                .filter(|(_, e)| e.lock_until <= now)
                .min_by_key(|(_, e)| e.window_until)
                .map(|(k, _)| k.clone());
            match victim {
                Some(key) => {
                    map.remove(&key);
                }
                None => {
                    tracing::error!("로그인 폴백 표가 활성 잠금으로 가득 차 새 항목을 버림");
                    return;
                }
            }
        }
    }
    map.insert(id.to_string(), entry);
}

/// 폴백 잠금 설치(임계치 도달이 확인된 경우). 지속 시간은 상한으로 제한한다.
fn fallback_lock(id: &str, lock_secs: u64) -> u64 {
    let now = now_secs();
    let secs = lock_secs.min(FALLBACK_LOCK_CAP_SECS);
    let mut guard = FALLBACK_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let mut entry = map.get(id).copied().unwrap_or_default();
    entry.lock_until = now + secs;
    insert_bounded(map, id, entry, now, MAX_FALLBACK_LOCKS);
    secs
}

/// 캐시에 실패를 기록하지 못할 때의 로컬 카운터. 한도에 도달해 잠기면 `Some(잠금 초)`.
fn fallback_record_failure(
    id: &str,
    max_attempts: u32,
    window_secs: u64,
    lock_secs: u64,
) -> Option<u64> {
    let now = now_secs();
    let mut guard = FALLBACK_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let mut entry = map.get(id).copied().unwrap_or_default();
    if entry.window_until <= now {
        entry.fails = 0;
        entry.window_until = now + window_secs;
    }
    entry.fails += 1;
    let locked = entry.fails >= max_attempts;
    let secs = lock_secs.min(FALLBACK_LOCK_CAP_SECS);
    if locked {
        entry.lock_until = now + secs;
    }
    insert_bounded(map, id, entry, now, MAX_FALLBACK_LOCKS);
    locked.then_some(secs)
}

/// 폴백 잠금이 걸려 있으면 남은 초
fn fallback_remaining(id: &str) -> Option<u64> {
    let guard = FALLBACK_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.as_ref()?.get(id)?;
    let remaining = entry.lock_until.saturating_sub(now_secs());
    (remaining > 0).then_some(remaining)
}

fn fallback_clear(id: &str) {
    let mut guard = FALLBACK_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        map.remove(id);
    }
}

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

/// 로그인 실패 횟수 제한. 계정+IP 조합 기준이라 타인이 남의 계정을 잠가 버리는 것을 막는다.
///
/// 컨트롤러에서 `LoginThrottle::from_config(&ctx.cache)`로 만들어 쓴다.
/// 흐름: `check` → (인증) → 실패 시 `record_failure`, 성공 시 `clear`.
/// 계정 존재 여부가 드러나지 않도록 "없는 계정"과 "비밀번호 불일치" 모두 `record_failure`를 호출한다.
pub struct LoginThrottle {
    cache: Cache,
    max_attempts: u32,
    window_secs: u64,
    lock_secs: u64,
}

impl LoginThrottle {
    pub fn new(cache: Cache, max_attempts: u32, window_secs: u64, lock_secs: u64) -> Self {
        Self {
            cache,
            max_attempts,
            window_secs: window_secs.max(1),
            lock_secs: lock_secs.max(1),
        }
    }

    /// `LOGIN_MAX_ATTEMPTS` / `LOGIN_ATTEMPT_WINDOW_SECS` / `LOGIN_LOCK_SECS` 설정으로 만든다.
    pub fn from_config(cache: &Cache) -> Self {
        let cfg = AppConfig::get();
        Self::new(
            cache.clone(),
            cfg.login_max_attempts,
            cfg.login_attempt_window_secs,
            cfg.login_lock_secs,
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

    /// 잠겨 있으면 `Some(남은 초)`. 캐시 오류로 확인할 수 없을 때도 `Some`(fail-closed).
    pub async fn check(&self, account: &str, ip: &str) -> Option<u64> {
        let id = Self::id(account, ip);
        if let Some(remaining) = fallback_remaining(&id) {
            return Some(remaining);
        }
        let key = format!("login:lock:{id}");
        match self.cache.get::<u64>(&key).await {
            Ok(Some(until)) => {
                let remaining = until.saturating_sub(now_secs());
                (remaining > 0).then_some(remaining)
            }
            Ok(None) => None,
            // 인증 보호 장치이므로 fail-closed: 잠금 상태를 확인할 수 없으면 시도를 거부한다
            Err(e) => {
                tracing::error!(error = %e, "로그인 잠금 조회 오류 → 시도 거부(fail-closed)");
                Some(self.lock_secs)
            }
        }
    }

    /// 실패를 기록한다. 이번 실패로 한도에 도달해 잠기면 `Some(잠금 초)`.
    /// 캐시 쓰기 오류 시에는 로컬 폴백 카운터가 한도에 도달했을 때만 잠근다(최대 60초).
    pub async fn record_failure(&self, account: &str, ip: &str) -> Option<u64> {
        let id = Self::id(account, ip);
        let count = match self
            .cache
            .incr(&format!("login:fail:{id}"), 1, self.window_secs)
            .await
        {
            Ok(n) => n,
            Err(e) => {
                // 쓰기 장애로 실패가 누적되지 않으면 잠금이 무력화되므로 로컬 카운터로 대신 센다.
                // IP를 알 수 없으면(모든 클라이언트가 한 키로 묶임) 오잠금을 막기 위해 적용하지 않는다
                tracing::error!(error = %e, "로그인 실패 기록 오류 → 로컬 폴백 카운터");
                if ip == UNKNOWN_IP {
                    return None;
                }
                return fallback_record_failure(
                    &id,
                    self.max_attempts,
                    self.window_secs,
                    self.lock_secs,
                );
            }
        };
        if count < i64::from(self.max_attempts) {
            return None;
        }
        let until = now_secs() + self.lock_secs;
        if let Err(e) = self
            .cache
            .set(&format!("login:lock:{id}"), &until, self.lock_secs)
            .await
        {
            tracing::error!(error = %e, "로그인 잠금 설정 오류 → 로컬 폴백 잠금");
            if ip == UNKNOWN_IP {
                return None;
            }
            return Some(fallback_lock(&id, self.lock_secs));
        }
        tracing::warn!(ip = %ip, "로그인 시도 초과 → 일시 잠금");
        Some(self.lock_secs)
    }

    /// 로그인 성공 시 실패 카운터와 잠금을 지운다.
    pub async fn clear(&self, account: &str, ip: &str) {
        let id = Self::id(account, ip);
        fallback_clear(&id);
        let _ = self.cache.forget(&format!("login:fail:{id}")).await;
        let _ = self.cache.forget(&format!("login:lock:{id}")).await;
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
    async fn login_throttle_locks_after_max_and_clears() {
        let t = LoginThrottle::new(Cache::memory(), 3, 60, 30);
        assert_eq!(t.check("A@x.com", "1.1.1.1").await, None);
        assert_eq!(t.record_failure("A@x.com", "1.1.1.1").await, None);
        assert_eq!(t.record_failure("a@x.com ", "1.1.1.1").await, None);
        assert_eq!(t.record_failure("a@x.com", "1.1.1.1").await, Some(30));
        let remaining = t.check("a@x.com", "1.1.1.1").await.unwrap();
        assert!((1..=30).contains(&remaining));
        // 다른 IP·다른 계정은 영향 없음
        assert_eq!(t.check("a@x.com", "2.2.2.2").await, None);
        assert_eq!(t.check("b@x.com", "1.1.1.1").await, None);
        // 성공 시 해제
        t.clear("a@x.com", "1.1.1.1").await;
        assert_eq!(t.check("a@x.com", "1.1.1.1").await, None);
    }

    #[tokio::test]
    async fn login_throttle_recovers_after_lock_expires() {
        let t = LoginThrottle::new(Cache::memory(), 1, 60, 1);
        assert_eq!(t.record_failure("a", "ip").await, Some(1));
        assert!(t.check("a", "ip").await.is_some());
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(t.check("a", "ip").await, None);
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

    #[tokio::test]
    async fn login_check_fails_closed_when_cache_is_down() {
        let t = LoginThrottle::new(Cache::new(BrokenStore), 3, 60, 30);
        // 폴백 잠금은 프로세스 전역이라 다른 테스트와 겹치지 않는 고유 키를 쓴다
        assert_eq!(t.check("broken@x.com", "9.9.0.1").await, Some(30));
        // 쓰기까지 장애여도 로컬 카운터가 한도(3회)에 도달하면 잠금
        for _ in 0..2 {
            assert_eq!(t.record_failure("broken@x.com", "9.9.0.1").await, None);
        }
        assert_eq!(t.record_failure("broken@x.com", "9.9.0.1").await, Some(30));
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
    async fn write_only_outage_locks_only_after_threshold_and_caps_duration() {
        let t = LoginThrottle::new(Cache::new(WriteOnlyBrokenStore), 3, 60, 900);
        let (acct, ip) = ("wo@x.com", "9.9.9.1");
        // 읽기는 성공하므로 장애 전에는 통과, 한도 전까지는 잠그지 않는다
        assert_eq!(t.check(acct, ip).await, None);
        assert_eq!(t.record_failure(acct, ip).await, None);
        assert_eq!(t.record_failure(acct, ip).await, None);
        assert_eq!(t.check(acct, ip).await, None);
        // 3번째 실패에서 폴백 잠금, 지속 시간은 60초 상한
        assert_eq!(t.record_failure(acct, ip).await, Some(60));
        let remaining = t.check(acct, ip).await.unwrap();
        assert!((1..=60).contains(&remaining));
        // 다른 계정·IP는 영향 없음
        assert_eq!(t.check("other@x.com", ip).await, None);
        assert_eq!(t.check(acct, "9.9.9.2").await, None);
        // 성공 로그인으로 해제
        t.clear(acct, ip).await;
        assert_eq!(t.check(acct, ip).await, None);
    }

    #[tokio::test]
    async fn write_outage_does_not_lock_unknown_ip() {
        let t = LoginThrottle::new(Cache::new(WriteOnlyBrokenStore), 1, 60, 30);
        assert_eq!(t.record_failure("u@x.com", UNKNOWN_IP).await, None);
        assert_eq!(t.check("u@x.com", UNKNOWN_IP).await, None);
    }

    #[test]
    fn insert_bounded_never_evicts_active_locks() {
        let now = 1_000;
        let locked = |lock_until| FallbackEntry {
            fails: 3,
            window_until: now + 100,
            lock_until,
        };
        let counter = |window_until| FallbackEntry {
            fails: 1,
            window_until,
            lock_until: 0,
        };
        // 잠기지 않은 카운터(윈도우 만료가 가장 이른 것)부터 밀려난다
        let mut map = HashMap::new();
        insert_bounded(&mut map, "lock", locked(now + 50), now, 3);
        insert_bounded(&mut map, "c1", counter(now + 30), now, 3);
        insert_bounded(&mut map, "c2", counter(now + 60), now, 3);
        insert_bounded(&mut map, "new", locked(now + 20), now, 3);
        assert!(map.contains_key("lock") && map.contains_key("new"));
        assert!(!map.contains_key("c1") && map.contains_key("c2"));

        // 전부 활성 잠금이면 기존 잠금을 지키고 새 항목을 버린다
        let mut map = HashMap::new();
        insert_bounded(&mut map, "a", locked(now + 10), now, 2);
        insert_bounded(&mut map, "b", locked(now + 50), now, 2);
        insert_bounded(&mut map, "c", locked(now + 30), now, 2);
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("a") && map.contains_key("b") && !map.contains_key("c"));
        // 이미 있는 키는 갱신된다
        insert_bounded(&mut map, "a", locked(now + 90), now, 2);
        assert_eq!(map["a"].lock_until, now + 90);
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
