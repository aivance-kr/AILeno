//! Redis 기반 세션 저장소 (`tower-sessions` `SessionStore` 구현)
//!
//! - 키는 `session:{CACHE_PREFIX}{id}`. 캐시 키는 `{CACHE_PREFIX}`로 시작하므로 겹치지 않는다.
//! - 만료는 Redis TTL이 처리한다. 메모리 퇴출 정책이 켜져 있으면 세션이 먼저 지워질 수 있다.

use async_trait::async_trait;
use redis::aio::ConnectionManager;
use time::OffsetDateTime;
use tower_sessions::{
    session::{Id, Record},
    session_store::{Error, Result},
    SessionStore,
};

#[derive(Clone)]
pub struct RedisSessionStore {
    conn: ConnectionManager,
    prefix: String,
}

impl std::fmt::Debug for RedisSessionStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisSessionStore")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

fn backend(e: redis::RedisError) -> Error {
    Error::Backend(e.to_string())
}

/// 남은 수명(ms). 이미 만료됐으면 `None`
fn ttl_millis(expiry: OffsetDateTime) -> Option<u64> {
    let millis = (expiry - OffsetDateTime::now_utc()).whole_milliseconds();
    u64::try_from(millis).ok().filter(|ms| *ms > 0)
}

fn encode(record: &Record) -> Result<Vec<u8>> {
    serde_json::to_vec(record).map_err(|e| Error::Encode(e.to_string()))
}

impl RedisSessionStore {
    pub async fn connect(url: &str, prefix: &str) -> std::result::Result<Self, redis::RedisError> {
        let conn = ConnectionManager::new(redis::Client::open(url)?).await?;
        Ok(Self {
            conn,
            prefix: prefix.to_string(),
        })
    }

    fn key(&self, id: &Id) -> String {
        format!("session:{}{}", self.prefix, id.0)
    }
}

#[async_trait]
impl SessionStore for RedisSessionStore {
    /// `SET NX`로 만들고, ID가 겹치면 새 ID로 재시도한다.
    async fn create(&self, record: &mut Record) -> Result<()> {
        let Some(ttl) = ttl_millis(record.expiry_date) else {
            return Ok(());
        };
        let mut conn = self.conn.clone();
        loop {
            let created: Option<String> = redis::cmd("SET")
                .arg(self.key(&record.id))
                .arg(encode(record)?)
                .arg("NX")
                .arg("PX")
                .arg(ttl)
                .query_async(&mut conn)
                .await
                .map_err(backend)?;
            if created.is_some() {
                return Ok(());
            }
            record.id = Id::default();
        }
    }

    async fn save(&self, record: &Record) -> Result<()> {
        let Some(ttl) = ttl_millis(record.expiry_date) else {
            return self.delete(&record.id).await;
        };
        let mut conn = self.conn.clone();
        redis::cmd("SET")
            .arg(self.key(&record.id))
            .arg(encode(record)?)
            .arg("PX")
            .arg(ttl)
            .query_async::<()>(&mut conn)
            .await
            .map_err(backend)
    }

    async fn load(&self, session_id: &Id) -> Result<Option<Record>> {
        let mut conn = self.conn.clone();
        let raw: Option<Vec<u8>> = redis::cmd("GET")
            .arg(self.key(session_id))
            .query_async(&mut conn)
            .await
            .map_err(backend)?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let record: Record =
            serde_json::from_slice(&raw).map_err(|e| Error::Decode(e.to_string()))?;
        Ok(Some(record).filter(|r| r.expiry_date > OffsetDateTime::now_utc()))
    }

    async fn delete(&self, session_id: &Id) -> Result<()> {
        let mut conn = self.conn.clone();
        redis::cmd("DEL")
            .arg(self.key(session_id))
            .query_async::<()>(&mut conn)
            .await
            .map_err(backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::session_store::contract::{assert_session_store, record};
    use time::Duration;

    /// `TEST_REDIS_URL`이 없으면 건너뛰고, CI에서는 실패로 처리한다.
    async fn test_store(prefix: &str) -> Option<(RedisSessionStore, String)> {
        let Ok(url) = std::env::var("TEST_REDIS_URL") else {
            assert!(
                std::env::var("CI").is_err(),
                "CI에서는 TEST_REDIS_URL이 필요합니다."
            );
            eprintln!("⏭️  TEST_REDIS_URL 미설정 → Redis 세션 테스트 건너뜀");
            return None;
        };
        let store = RedisSessionStore::connect(&url, prefix).await.unwrap();
        Some((store, url))
    }

    #[tokio::test]
    async fn redis_session_store_contract() {
        let Some((store, _)) = test_store("aileno_test:").await else {
            return;
        };
        assert_session_store(&store).await;
    }

    #[tokio::test]
    async fn key_is_namespaced_apart_from_cache_keys_and_has_ttl() {
        let Some((store, url)) = test_store("aileno_test:").await else {
            return;
        };
        let mut rec = record(Duration::hours(1));
        store.create(&mut rec).await.unwrap();

        let mut conn = redis::Client::open(url)
            .unwrap()
            .get_multiplexed_async_connection()
            .await
            .unwrap();
        let key = format!("session:aileno_test:{}", rec.id.0);
        let ttl: i64 = redis::cmd("PTTL")
            .arg(&key)
            .query_async(&mut conn)
            .await
            .unwrap();
        assert!(ttl > 3_500_000 && ttl <= 3_600_000, "ttl={ttl}");

        // 만료된 레코드를 저장하면 키를 남기지 않는다
        rec.expiry_date = time::OffsetDateTime::now_utc() - Duration::seconds(1);
        store.save(&rec).await.unwrap();
        let exists: bool = redis::cmd("EXISTS")
            .arg(&key)
            .query_async(&mut conn)
            .await
            .unwrap();
        assert!(!exists);
    }
}
