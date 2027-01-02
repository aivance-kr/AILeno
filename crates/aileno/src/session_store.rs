//! DB(MySQL·MariaDB·PostgreSQL·SQLite) 기반 영속 세션 저장소 (`tower-sessions` `SessionStore` 구현)
//!
//! - 테이블 `sessions`는 부팅 시 `ensure_table()`이 멱등하게 생성한다(별도 마이그레이션 불필요).
//! - 만료 세션은 `load`에서 즉시 무시하고, `delete_expired()`가 주기적으로 물리 삭제한다.

use crate::db::DbPool;
use crate::dialect;
use crate::pool_exhausted;
use async_trait::async_trait;
use time::OffsetDateTime;
use tower_sessions::{
    session::{Id, Record},
    session_store::{Error, Result},
    SessionStore,
};

/// 방언별 DDL. PostgreSQL 은 준비된 구문 하나에 명령 여러 개를 넣을 수 없어 문장을 나눈다.
#[cfg(feature = "mysql")]
const CREATE_TABLE_SQL: &[&str] = &["CREATE TABLE IF NOT EXISTS sessions (
    id VARCHAR(40) NOT NULL PRIMARY KEY,
    data LONGBLOB NOT NULL,
    expiry_date BIGINT NOT NULL,
    INDEX idx_sessions_expiry_date (expiry_date)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"];
#[cfg(feature = "postgres")]
const CREATE_TABLE_SQL: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS sessions (
    id VARCHAR(40) NOT NULL PRIMARY KEY,
    data BYTEA NOT NULL,
    expiry_date BIGINT NOT NULL
)",
    "CREATE INDEX IF NOT EXISTS idx_sessions_expiry_date ON sessions (expiry_date)",
];
#[cfg(feature = "sqlite")]
const CREATE_TABLE_SQL: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS sessions (
    id TEXT NOT NULL PRIMARY KEY,
    data BLOB NOT NULL,
    expiry_date INTEGER NOT NULL
)",
    "CREATE INDEX IF NOT EXISTS idx_sessions_expiry_date ON sessions (expiry_date)",
];

#[cfg(feature = "mysql")]
const UPSERT_SQL: &str = "INSERT INTO sessions (id, data, expiry_date) VALUES (?, ?, ?)
             ON DUPLICATE KEY UPDATE data = VALUES(data), expiry_date = VALUES(expiry_date)";
#[cfg(not(feature = "mysql"))]
const UPSERT_SQL: &str = "INSERT INTO sessions (id, data, expiry_date) VALUES (?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET data = EXCLUDED.data, expiry_date = EXCLUDED.expiry_date";

#[derive(Debug, Clone)]
pub struct DbSessionStore {
    pool: DbPool,
}

/// 세션 ID → 키 컬럼 문자열 (i128 10진수)
fn id_key(id: &Id) -> String {
    id.0.to_string()
}

/// 만료 시각 → 유닉스 초 (UTC)
fn expiry_to_ts(expiry: OffsetDateTime) -> i64 {
    expiry.unix_timestamp()
}

fn ts_to_expiry(ts: i64) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(ts).map_err(|e| Error::Decode(e.to_string()))
}

fn backend(e: sqlx::Error) -> Error {
    if matches!(e, sqlx::Error::PoolTimedOut) {
        pool_exhausted::mark_session_unavailable();
    }
    Error::Backend(e.to_string())
}

/// 같은 요청에서 이미 연결을 얻지 못했으면 다시 기다리지 않는다.
fn check_available() -> Result<()> {
    if pool_exhausted::session_unavailable() {
        return Err(Error::Backend(sqlx::Error::PoolTimedOut.to_string()));
    }
    Ok(())
}

impl DbSessionStore {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// `sessions` 테이블이 없으면 생성한다.
    ///
    /// PostgreSQL 은 `CREATE TABLE IF NOT EXISTS` 동시 실행 시 `pg_type` 유니크 위반(23505)이
    /// 날 수 있어(다중 인스턴스 동시 부팅), 트랜잭션 수준 advisory 락으로 DDL 을 직렬화한다.
    pub async fn ensure_table(&self) -> std::result::Result<(), sqlx::Error> {
        let mut tx = dialect::begin_write(&self.pool).await?;
        #[cfg(feature = "postgres")]
        sqlx::query("SELECT pg_advisory_xact_lock(7_351_022_002)")
            .execute(&mut *tx)
            .await?;
        for stmt in CREATE_TABLE_SQL {
            sqlx::query(*stmt).execute(&mut *tx).await?;
        }
        tx.commit().await
    }

    /// 만료된 세션 물리 삭제. 삭제 건수를 반환한다.
    pub async fn delete_expired(&self) -> std::result::Result<u64, sqlx::Error> {
        let res = dialect::query("DELETE FROM sessions WHERE expiry_date < ?")
            .bind(OffsetDateTime::now_utc().unix_timestamp())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    async fn upsert(&self, record: &Record) -> Result<()> {
        check_available()?;
        let data = serde_json::to_vec(&record.data).map_err(|e| Error::Encode(e.to_string()))?;
        dialect::query(UPSERT_SQL)
            .bind(id_key(&record.id))
            .bind(data)
            .bind(expiry_to_ts(record.expiry_date))
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }
}

#[async_trait]
impl SessionStore for DbSessionStore {
    /// ID 충돌 시 새 ID로 재시도한다 (INSERT가 중복 키로 실패하면 ID 재발급).
    async fn create(&self, record: &mut Record) -> Result<()> {
        check_available()?;
        let data = serde_json::to_vec(&record.data).map_err(|e| Error::Encode(e.to_string()))?;
        loop {
            let insert = dialect::insert_ignore("sessions", "id, data, expiry_date", "?, ?, ?");
            // 테이블·컬럼명은 상수다(값은 bind).
            let res = dialect::query(sqlx::AssertSqlSafe(insert))
                .bind(id_key(&record.id))
                .bind(&data)
                .bind(expiry_to_ts(record.expiry_date))
                .execute(&self.pool)
                .await
                .map_err(backend)?;
            if res.rows_affected() == 1 {
                return Ok(());
            }
            record.id = Id::default();
        }
    }

    async fn save(&self, record: &Record) -> Result<()> {
        self.upsert(record).await
    }

    async fn load(&self, session_id: &Id) -> Result<Option<Record>> {
        check_available()?;
        let row: Option<(Vec<u8>, i64)> = dialect::query_as(
            "SELECT data, expiry_date FROM sessions WHERE id = ? AND expiry_date >= ?",
        )
        .bind(id_key(session_id))
        .bind(OffsetDateTime::now_utc().unix_timestamp())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        let Some((data, ts)) = row else {
            return Ok(None);
        };
        Ok(Some(Record {
            id: *session_id,
            data: serde_json::from_slice(&data).map_err(|e| Error::Decode(e.to_string()))?,
            expiry_date: ts_to_expiry(ts)?,
        }))
    }

    async fn delete(&self, session_id: &Id) -> Result<()> {
        check_available()?;
        dialect::query("DELETE FROM sessions WHERE id = ?")
            .bind(id_key(session_id))
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }
}

/// 모든 세션 저장소가 지켜야 하는 동작 (저장소별 테스트가 공유한다)
#[cfg(test)]
pub(crate) mod contract {
    use super::*;
    use std::collections::HashMap;
    use time::Duration;

    pub(crate) fn record(ttl: Duration) -> Record {
        let mut data = HashMap::new();
        data.insert("user_id".to_string(), serde_json::json!(7));
        Record {
            id: Id(i128::from_le_bytes(*uuid::Uuid::new_v4().as_bytes())),
            data,
            expiry_date: OffsetDateTime::now_utc() + ttl,
        }
    }

    pub(crate) async fn assert_session_store(store: &impl SessionStore) {
        let mut rec = record(Duration::hours(1));
        store.create(&mut rec).await.unwrap();
        let loaded = store.load(&rec.id).await.unwrap().expect("저장된 세션");
        assert_eq!(loaded.data["user_id"], 7);

        rec.data.insert("user_id".into(), serde_json::json!(8));
        store.save(&rec).await.unwrap();
        let loaded = store.load(&rec.id).await.unwrap().unwrap();
        assert_eq!(loaded.data["user_id"], 8);

        // 같은 ID로 create 하면 기존 세션을 덮지 않고 새 ID를 받는다
        let mut other = record(Duration::hours(1));
        other.id = rec.id;
        store.create(&mut other).await.unwrap();
        assert_ne!(other.id, rec.id);
        let loaded = store.load(&rec.id).await.unwrap().unwrap();
        assert_eq!(loaded.data["user_id"], 8);

        store.delete(&rec.id).await.unwrap();
        store.delete(&rec.id).await.unwrap(); // 없는 세션 삭제는 성공
        assert!(store.load(&rec.id).await.unwrap().is_none());
        store.delete(&other.id).await.unwrap();

        let mut expired = record(Duration::seconds(-10));
        store.create(&mut expired).await.unwrap();
        assert!(store.load(&expired.id).await.unwrap().is_none());
        store.delete(&expired.id).await.unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use time::Duration;

    #[test]
    fn expiry_roundtrip_keeps_unix_seconds() {
        let now = OffsetDateTime::now_utc();
        let back = ts_to_expiry(expiry_to_ts(now)).unwrap();
        assert_eq!(back.unix_timestamp(), now.unix_timestamp());
    }

    #[test]
    fn id_key_is_decimal_and_unique_per_id() {
        let (a, b) = (Id::default(), Id::default());
        assert_ne!(id_key(&a), id_key(&b));
        assert!(id_key(&a).len() <= 40);
    }

    /// DB 테스트: `TEST_DATABASE_URL`이 있을 때만 실행 (없으면 건너뜀)
    async fn test_store() -> Option<DbSessionStore> {
        let url = std::env::var("TEST_DATABASE_URL").ok()?;
        let pool = DbPool::connect(&url).await.expect("테스트 DB 연결 실패");
        let store = DbSessionStore::new(pool);
        store.ensure_table().await.unwrap();
        Some(store)
    }

    fn record(ttl: Duration) -> Record {
        let mut data = HashMap::new();
        data.insert("user_id".to_string(), serde_json::json!(7));
        Record {
            id: Id::default(),
            data,
            expiry_date: OffsetDateTime::now_utc() + ttl,
        }
    }

    #[tokio::test]
    async fn create_load_save_delete_roundtrip() {
        let Some(store) = test_store().await else {
            return;
        };
        let mut rec = record(Duration::hours(1));
        store.create(&mut rec).await.unwrap();

        let loaded = store.load(&rec.id).await.unwrap().expect("저장된 세션");
        assert_eq!(loaded.data["user_id"], 7);

        rec.data.insert("user_id".into(), serde_json::json!(8));
        store.save(&rec).await.unwrap();
        assert_eq!(
            store.load(&rec.id).await.unwrap().unwrap().data["user_id"],
            8
        );

        store.delete(&rec.id).await.unwrap();
        assert!(store.load(&rec.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn expired_session_is_not_loaded_and_is_purged() {
        let Some(store) = test_store().await else {
            return;
        };
        let mut rec = record(Duration::seconds(-10));
        store.create(&mut rec).await.unwrap();
        assert!(store.load(&rec.id).await.unwrap().is_none());
        assert!(store.delete_expired().await.unwrap() >= 1);
    }
}
