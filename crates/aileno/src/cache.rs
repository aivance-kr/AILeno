//! 캐시 추상화 (F-21). 메모리/Redis 구현을 `CACHE_DRIVER`로 선택한다.
//!
//! ```ignore
//! let posts: Vec<Post> = ctx.cache.remember("posts:list", 300, || async {
//!     Post::query().order_by("id", "DESC").get(&ctx.db).await
//! }).await?;
//! ctx.cache.forget("posts:list").await?; // 쓰기 시 무효화
//! ```
//!
//! 값은 문자열로 저장하고, 타입 값은 JSON으로 직렬화한다(메모리/Redis 동작 동일).
//! `incr`는 원자적이라 rate limit(F-18) 카운터로 재사용할 수 있다.

use crate::config::{AppConfig, CacheDriver};
use async_trait::async_trait;
use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug)]
#[non_exhaustive]
pub struct CacheError(pub String);

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "캐시 오류: {}", self.0)
    }
}

impl std::error::Error for CacheError {}

#[cfg(feature = "redis")]
impl From<redis::RedisError> for CacheError {
    fn from(e: redis::RedisError) -> Self {
        Self(e.to_string())
    }
}

/// 캐시 백엔드. 구현체는 키 단위 TTL을 지원해야 한다.
#[async_trait]
pub(crate) trait CacheStore: Send + Sync + 'static {
    async fn get(&self, key: &str) -> Result<Option<String>, CacheError>;
    /// `ttl`이 `None`이면 만료 없음
    async fn set(&self, key: &str, value: &str, ttl: Option<Duration>) -> Result<(), CacheError>;
    /// 키가 존재해 삭제했으면 `true`
    async fn forget(&self, key: &str) -> Result<bool, CacheError>;
    /// 원자적 증가. 키가 새로 만들어질 때만 `ttl`을 설정한다(고정 윈도우 카운터용).
    async fn incr(&self, key: &str, by: i64, ttl: Option<Duration>) -> Result<i64, CacheError>;
}

// ───────────────────────────── 메모리 ─────────────────────────────

/// 프로세스 내 캐시. 재시작 시 초기화되고 인스턴스 간 공유되지 않는다.
#[derive(Default)]
pub(crate) struct MemoryCache {
    entries: Mutex<Entries>,
}

/// 메모리 캐시 최대 항목 수. 넘으면 만료분을 먼저 비우고, 그래도 가득이면 만료가 가장 임박한 항목부터 쫓아낸다.
const MAX_ENTRIES: usize = 10_000;

type Entries = HashMap<String, (String, Option<Instant>)>;

/// 새 키를 넣기 전에 호출해 상한을 지킨다(`set`·`incr` 공통).
fn make_room(map: &mut Entries, key: &str, now: Instant) {
    if map.len() < MAX_ENTRIES || map.contains_key(key) {
        return;
    }
    map.retain(|_, (_, exp)| !expired(*exp, now));
    while map.len() >= MAX_ENTRIES {
        // 만료가 가장 빠른 항목, 만료 없는 항목은 마지막에 제거
        let victim = map
            .iter()
            .min_by_key(|(_, (_, exp))| exp.map_or((1, now), |t| (0, t)))
            .map(|(k, _)| k.clone());
        match victim {
            Some(k) => map.remove(&k),
            None => break,
        };
    }
}

impl MemoryCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        // 다른 스레드의 패닉으로 오염돼도 캐시 데이터는 계속 쓸 수 있다
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn expired(expires: Option<Instant>, now: Instant) -> bool {
    expires.is_some_and(|at| at <= now)
}

#[async_trait]
impl CacheStore for MemoryCache {
    async fn get(&self, key: &str) -> Result<Option<String>, CacheError> {
        let now = Instant::now();
        let mut map = self.lock();
        match map.get(key) {
            Some((_, exp)) if expired(*exp, now) => {
                map.remove(key);
                Ok(None)
            }
            Some((value, _)) => Ok(Some(value.clone())),
            None => Ok(None),
        }
    }

    async fn set(&self, key: &str, value: &str, ttl: Option<Duration>) -> Result<(), CacheError> {
        let now = Instant::now();
        let mut map = self.lock();
        make_room(&mut map, key, now);
        map.insert(key.to_string(), (value.to_string(), ttl.map(|t| now + t)));
        Ok(())
    }

    async fn forget(&self, key: &str) -> Result<bool, CacheError> {
        let now = Instant::now();
        Ok(self
            .lock()
            .remove(key)
            .is_some_and(|(_, exp)| !expired(exp, now)))
    }

    async fn incr(&self, key: &str, by: i64, ttl: Option<Duration>) -> Result<i64, CacheError> {
        let now = Instant::now();
        let mut map = self.lock();
        let current = match map.get(key) {
            Some((v, exp)) if !expired(*exp, now) => {
                let n: i64 = v
                    .parse()
                    .map_err(|_| CacheError(format!("'{key}' 값이 정수가 아닙니다.")))?;
                Some((n, *exp))
            }
            _ => None,
        };
        let (next, exp) = match current {
            Some((n, exp)) => (n + by, exp),
            None => (by, ttl.map(|t| now + t)),
        };
        make_room(&mut map, key, now);
        map.insert(key.to_string(), (next.to_string(), exp));
        Ok(next)
    }
}

// ───────────────────────────── Redis ─────────────────────────────

/// Redis 캐시. 다중 인스턴스 간 공유된다. 모든 키에 `prefix`를 붙인다.
#[cfg(feature = "redis")]
pub(crate) struct RedisCache {
    conn: redis::aio::ConnectionManager,
    prefix: String,
}

/// 키 생성 시에만 TTL을 거는 원자적 증가 스크립트
#[cfg(feature = "redis")]
const INCR_SCRIPT: &str = r"
local v = redis.call('INCRBY', KEYS[1], ARGV[1])
if tonumber(ARGV[2]) > 0 and redis.call('PTTL', KEYS[1]) < 0 then
  redis.call('PEXPIRE', KEYS[1], ARGV[2])
end
return v
";

#[cfg(feature = "redis")]
impl RedisCache {
    pub async fn connect(url: &str, prefix: &str) -> Result<Self, CacheError> {
        let client = redis::Client::open(url)?;
        let conn = redis::aio::ConnectionManager::new(client).await?;
        Ok(Self {
            conn,
            prefix: prefix.to_string(),
        })
    }

    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }
}

#[cfg(feature = "redis")]
fn millis(ttl: Duration) -> u64 {
    // 0ms는 즉시 만료로 취급해 최소 1ms로 올린다
    u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1)
}

#[cfg(feature = "redis")]
#[async_trait]
impl CacheStore for RedisCache {
    async fn get(&self, key: &str) -> Result<Option<String>, CacheError> {
        let mut conn = self.conn.clone();
        Ok(redis::cmd("GET")
            .arg(self.key(key))
            .query_async(&mut conn)
            .await?)
    }

    async fn set(&self, key: &str, value: &str, ttl: Option<Duration>) -> Result<(), CacheError> {
        let mut conn = self.conn.clone();
        let mut cmd = redis::cmd("SET");
        cmd.arg(self.key(key)).arg(value);
        if let Some(ttl) = ttl {
            cmd.arg("PX").arg(millis(ttl));
        }
        cmd.query_async::<()>(&mut conn).await?;
        Ok(())
    }

    async fn forget(&self, key: &str) -> Result<bool, CacheError> {
        let mut conn = self.conn.clone();
        let removed: i64 = redis::cmd("DEL")
            .arg(self.key(key))
            .query_async(&mut conn)
            .await?;
        Ok(removed > 0)
    }

    async fn incr(&self, key: &str, by: i64, ttl: Option<Duration>) -> Result<i64, CacheError> {
        let mut conn = self.conn.clone();
        Ok(redis::Script::new(INCR_SCRIPT)
            .key(self.key(key))
            .arg(by)
            .arg(ttl.map_or(0, millis))
            .invoke_async(&mut conn)
            .await?)
    }
}

// ───────────────────────────── 파사드 ─────────────────────────────

/// 컨트롤러에서 쓰는 캐시 핸들(`ctx.cache`). 복제는 저렴하다.
#[derive(Clone)]
pub struct Cache {
    store: Arc<dyn CacheStore>,
}

impl Cache {
    pub(crate) fn new(store: impl CacheStore) -> Self {
        Self {
            store: Arc::new(store),
        }
    }

    /// 기본 캐시(메모리)
    pub fn memory() -> Self {
        Self::new(MemoryCache::new())
    }

    /// 설정(`CACHE_DRIVER`)에 맞는 캐시를 만든다. Redis 연결 실패는 부팅 오류로 돌려준다.
    /// `redis` feature 없이 `CACHE_DRIVER=redis` 이면 메모리로 대체하지 않고 오류를 돌려준다.
    pub async fn from_config(config: &AppConfig) -> Result<Self, CacheError> {
        match config.cache_driver {
            CacheDriver::Memory => Ok(Self::memory()),
            #[cfg(not(feature = "redis"))]
            CacheDriver::Redis => Err(CacheError(format!(
                "CACHE_DRIVER=redis: {}",
                crate::config::REDIS_FEATURE_OFF
            ))),
            #[cfg(feature = "redis")]
            CacheDriver::Redis => {
                let store = RedisCache::connect(&config.redis_url, &config.cache_prefix).await?;
                Ok(Self::new(store))
            }
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, CacheError> {
        let Some(raw) = self.store.get(key).await? else {
            return Ok(None);
        };
        match serde_json::from_str(&raw) {
            Ok(value) => Ok(Some(value)),
            Err(e) => {
                // 타입이 바뀐 옛 값은 미스로 취급해 재계산되게 한다
                // 키에 식별자(사용자 ID 등)가 들어갈 수 있어 네임스페이스(첫 ':' 앞)만 남긴다
                let key_ns = key.split(':').next().unwrap_or("");
                tracing::warn!(key_ns, error = %e, "캐시 값 역직렬화 실패 → 미스 처리");
                Ok(None)
            }
        }
    }

    /// `ttl_secs`가 0이면 만료 없음
    pub async fn set<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        ttl_secs: u64,
    ) -> Result<(), CacheError> {
        let raw = serde_json::to_string(value).map_err(|e| CacheError(e.to_string()))?;
        self.store.set(key, &raw, ttl_of(ttl_secs)).await
    }

    pub async fn forget(&self, key: &str) -> Result<bool, CacheError> {
        self.store.forget(key).await
    }

    /// 캐시에 있으면 반환하고, 없으면 `compute`를 실행해 저장한 뒤 반환한다.
    /// `compute`가 실패하면 아무것도 저장하지 않는다.
    pub async fn remember<T, E, F, Fut>(&self, key: &str, ttl_secs: u64, compute: F) -> Result<T, E>
    where
        T: Serialize + DeserializeOwned,
        E: From<CacheError>,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        if let Some(hit) = self.get(key).await? {
            return Ok(hit);
        }
        let value = compute().await?;
        self.set(key, &value, ttl_secs).await?;
        Ok(value)
    }

    /// 원자적 증가. 키가 새로 생길 때만 `ttl_secs`(0=무기한)를 건다.
    pub async fn incr(&self, key: &str, by: i64, ttl_secs: u64) -> Result<i64, CacheError> {
        self.store.incr(key, by, ttl_of(ttl_secs)).await
    }
}

fn ttl_of(secs: u64) -> Option<Duration> {
    (secs > 0).then(|| Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 메모리/Redis에 같은 시나리오를 돌려 동작이 같음을 보장한다.
    async fn contract(cache: Cache, ns: &str) {
        let k = |s: &str| format!("{ns}:{s}");

        // set / get / 타입 라운드트립
        cache.set(&k("n"), &42_i64, 0).await.unwrap();
        assert_eq!(cache.get::<i64>(&k("n")).await.unwrap(), Some(42));
        assert_eq!(cache.get::<i64>(&k("none")).await.unwrap(), None);

        // forget
        assert!(cache.forget(&k("n")).await.unwrap());
        assert!(!cache.forget(&k("n")).await.unwrap());
        assert_eq!(cache.get::<i64>(&k("n")).await.unwrap(), None);

        // TTL 만료
        cache
            .store
            .set(&k("ttl"), "1", Some(Duration::from_millis(50)))
            .await
            .unwrap();
        assert!(cache.get::<i64>(&k("ttl")).await.unwrap().is_some());
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(cache.get::<i64>(&k("ttl")).await.unwrap(), None);

        // remember: 첫 호출만 계산, 이후 캐시
        let calls = std::sync::atomic::AtomicU32::new(0);
        for _ in 0..3 {
            let v: Result<String, CacheError> = cache
                .remember(&k("rem"), 60, || async {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok("값".to_string())
                })
                .await;
            assert_eq!(v.unwrap(), "값");
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        // remember: 계산 실패는 저장하지 않는다
        let failed: Result<i64, CacheError> = cache
            .remember(&k("fail"), 60, || async { Err(CacheError("boom".into())) })
            .await;
        assert!(failed.is_err());
        assert_eq!(cache.get::<i64>(&k("fail")).await.unwrap(), None);

        // incr: 누적, TTL은 최초 생성 시에만, 만료 후 재시작
        assert_eq!(cache.incr(&k("c"), 1, 1).await.unwrap(), 1);
        assert_eq!(cache.incr(&k("c"), 2, 1).await.unwrap(), 3);
        cache.store.set(&k("w"), "0", None).await.unwrap();
        cache.forget(&k("w")).await.unwrap();
        cache
            .store
            .incr(&k("w"), 1, Some(Duration::from_millis(50)))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            cache
                .store
                .incr(&k("w"), 1, Some(Duration::from_millis(50)))
                .await
                .unwrap(),
            1
        );

        // 타입 불일치 값은 미스
        cache.set(&k("t"), &"text", 0).await.unwrap();
        assert_eq!(cache.get::<i64>(&k("t")).await.unwrap(), None);

        for key in ["c", "w", "t", "rem"] {
            cache.forget(&k(key)).await.unwrap();
        }
    }

    #[tokio::test]
    async fn memory_cache_contract() {
        contract(Cache::memory(), "mem").await;
    }

    #[tokio::test]
    async fn memory_cache_is_bounded() {
        let store = MemoryCache::new();
        for i in 0..MAX_ENTRIES + 50 {
            store.set(&format!("k{i}"), "v", None).await.unwrap();
        }
        for i in 0..MAX_ENTRIES + 50 {
            store.incr(&format!("c{i}"), 1, None).await.unwrap();
        }
        assert!(store.lock().len() <= MAX_ENTRIES);
        // 기존 키 갱신은 쫓아내기를 일으키지 않는다
        store.set("k-extra", "v", None).await.unwrap();
        store.set("k-extra", "w", None).await.unwrap();
        assert_eq!(store.get("k-extra").await.unwrap().as_deref(), Some("w"));
    }

    #[tokio::test]
    async fn memory_incr_is_atomic_under_concurrency() {
        let cache = Cache::memory();
        let tasks: Vec<_> = (0..50)
            .map(|_| {
                let c = cache.clone();
                tokio::spawn(async move { c.incr("hits", 1, 0).await.unwrap() })
            })
            .collect();
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(cache.incr("hits", 0, 0).await.unwrap(), 50);
    }

    /// feature 없이 redis 를 고르면 메모리로 대체하지 않고 부팅 오류가 나야 한다.
    #[cfg(not(feature = "redis"))]
    #[tokio::test]
    async fn redis_driver_without_feature_is_refused() {
        let mut config = AppConfig::from_env();
        config.cache_driver = CacheDriver::Redis;
        let err = Cache::from_config(&config)
            .await
            .err()
            .expect("feature 없이 redis 캐시가 만들어지면 안 된다")
            .to_string();
        assert!(err.contains("CACHE_DRIVER=redis"), "{err}");
        assert!(err.contains(r#"features = ["redis"]"#), "{err}");
    }

    /// `TEST_REDIS_URL`이 없으면 건너뛰고, CI에서는 실패로 처리한다.
    #[cfg(feature = "redis")]
    #[tokio::test]
    async fn redis_cache_contract() {
        let Ok(url) = std::env::var("TEST_REDIS_URL") else {
            assert!(
                std::env::var("CI").is_err(),
                "CI에서는 TEST_REDIS_URL이 필요합니다."
            );
            eprintln!("⏭️  TEST_REDIS_URL 미설정 → Redis 캐시 테스트 건너뜀");
            return;
        };
        let ns = format!("t{}", uuid::Uuid::new_v4().simple());
        let store = RedisCache::connect(&url, "aileno_test:").await.unwrap();
        contract(Cache::new(store), &ns).await;
    }
}
