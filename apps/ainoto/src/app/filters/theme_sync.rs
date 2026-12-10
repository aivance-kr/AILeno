use crate::app::services::theme::apply_active;
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use async_trait::async_trait;
use axum::{extract::Request, response::Response};
use sqlx::MySqlPool;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

/// 활성 테마를 DB 와 다시 맞추는 최소 간격(초). 다중 인스턴스에서 다른 인스턴스가 바꾼 테마를 따라가기 위함.
const SYNC_TTL_SECS: i64 = 5;

/// 마지막 동기화 시각(Unix 초). 0 이면 아직 동기화한 적 없음.
static LAST_SYNC: AtomicI64 = AtomicI64::new(0);

/// 마지막 동기화 후 TTL 이 지났으면 동기화해야 한다. 시계가 거꾸로 가도 한 번은 동기화한다.
fn should_sync(last: i64, now: i64) -> bool {
    now < last || now - last >= SYNC_TTL_SECS
}

/// 요청마다(최대 5초에 한 번) 활성 테마를 DB 에서 다시 읽어 오버레이에 반영하는 전역 필터.
/// 실패해도 요청을 막지 않고 경고만 남긴다.
pub struct ThemeSyncFilter {
    db: MySqlPool,
}

impl ThemeSyncFilter {
    /// `ThemeSyncFilter::with_db(app.db_handle())` 로 바인딩한다.
    pub fn with_db(db: MySqlPool) -> BoxedFilter {
        Arc::new(Self { db })
    }
}

#[async_trait]
impl Filter for ThemeSyncFilter {
    async fn before(&self, _req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        let now = chrono::Utc::now().timestamp();
        let last = LAST_SYNC.load(Ordering::Relaxed);
        // CAS 로 한 요청만 동기화를 맡는다(동시 요청이 중복 호출하지 않게)
        if should_sync(last, now)
            && LAST_SYNC
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            if let Err(e) = apply_active(&self.db).await {
                tracing::warn!(error = %e, "활성 테마 동기화 실패");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 처음에는_동기화한다() {
        assert!(should_sync(0, 1_000_000));
    }

    #[test]
    fn ttl_안에서는_건너뛴다() {
        assert!(!should_sync(100, 100));
        assert!(!should_sync(100, 104));
    }

    #[test]
    fn ttl_경과하면_동기화한다() {
        assert!(should_sync(100, 105));
        assert!(should_sync(100, 200));
    }

    #[test]
    fn 시계가_거꾸로_가면_동기화한다() {
        assert!(should_sync(200, 100));
    }
}
