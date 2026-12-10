//! 영속 작업 큐(MySQL)와 크론 스케줄러(분산 락).
//!
//! - 작업은 `queue_jobs` 테이블에 직렬화(JSON)되어 저장되므로 재시작·다중 인스턴스에서도 유실되지 않는다.
//!   워커는 `FOR UPDATE SKIP LOCKED`로 작업을 점유(클레임)하며, 점유 후 `JOB_LOCK_SECS` 안에 끝나지
//!   않은 작업(프로세스 크래시 등)은 다른 워커가 되찾아 재실행한다.
//! - 실패하면 지수 백오프로 재시도하고, 한도를 넘기면 `status = 'dead'`로 남긴다(삭제하지 않음).
//! - 크론은 `cron_locks`에 `(이름, 예정 시각)` 행을 `INSERT IGNORE`해 성공한 인스턴스만 실행한다.
//! - 테이블은 `ensure_tables()`가 멱등하게 만든다(별도 마이그레이션 불필요, 세션 저장소와 같은 방식).
//! - 시각 비교는 모두 DB의 `UNIX_TIMESTAMP()` 기준이라 인스턴스 간 시계 차이에 영향받지 않는다.

use crate::core::AppState;
use async_trait::async_trait;
use chrono::Local;
use cron::Schedule;
use futures_util::future::BoxFuture;
use serde::{de::DeserializeOwned, Serialize};
use sqlx::{MySqlPool, Row};
use std::{
    collections::HashMap,
    str::FromStr,
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::sync::{Notify, OnceCell, Semaphore};

/// 워커가 큐를 확인하는 주기(같은 인스턴스의 dispatch는 즉시 깨우므로 다른 인스턴스·재시도용).
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// 한 인스턴스에서 동시에 실행하는 최대 작업 수
const MAX_CONCURRENT_JOBS: usize = 8;
/// 점유 유효 시간(초). 이 시간 안에 끝나지 않은 `running` 작업은 죽은 워커의 것으로 보고 되찾는다.
const JOB_LOCK_SECS: i64 = 300;
/// 재시도 대기 상한(초)
const MAX_BACKOFF_SECS: i64 = 3600;
/// `last_error`에 저장하는 최대 글자 수
const MAX_ERROR_CHARS: usize = 2000;
/// 크론 락 행 보존 시간(초)
const CRON_LOCK_RETENTION_SECS: i64 = 86_400;

const CREATE_JOBS_SQL: &str = "CREATE TABLE IF NOT EXISTS queue_jobs (
    id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
    name VARCHAR(191) NOT NULL,
    payload LONGTEXT NOT NULL,
    status VARCHAR(10) NOT NULL DEFAULT 'pending',
    attempts INT UNSIGNED NOT NULL DEFAULT 0,
    max_retries INT UNSIGNED NOT NULL DEFAULT 2,
    available_at BIGINT NOT NULL,
    locked_until BIGINT NOT NULL DEFAULT 0,
    last_error TEXT NULL,
    created_at BIGINT NOT NULL,
    INDEX idx_queue_jobs_claim (status, available_at, locked_until)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4";

const CREATE_CRON_LOCKS_SQL: &str = "CREATE TABLE IF NOT EXISTS cron_locks (
    name VARCHAR(191) NOT NULL,
    fire_at BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (name, fire_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4";

/// 큐·크론 락 테이블이 없으면 만든다(멱등).
pub async fn ensure_tables(db: &MySqlPool) -> Result<(), sqlx::Error> {
    sqlx::query(CREATE_JOBS_SQL).execute(db).await?;
    sqlx::query(CREATE_CRON_LOCKS_SQL).execute(db).await?;
    Ok(())
}

/// 백그라운드 작업 인터페이스. 구현 후 `ctx.dispatch(job).await`로 큐에 투입한다.
///
/// 작업은 DB에 JSON으로 저장되므로 `Serialize + Deserialize`를 derive해야 하고,
/// 재시작 후에도 실행되려면 부팅 시 `app.register_job::<MyJob>()`으로 등록해야 한다.
#[async_trait]
pub trait Job: Send + Sync + 'static {
    /// 큐에 저장되는 작업 종류 이름(등록 키). 한 번 정하면 바꾸지 않는다.
    fn name() -> &'static str
    where
        Self: Sized;

    /// 실제 실행 로직 (DB, 메일, 외부 API 등)
    async fn handle(&self, state: &AppState) -> Result<(), String>;

    /// 실패 시 최대 재시도 횟수
    fn max_retries(&self) -> u32 {
        2
    }
}

type JobFactory = Arc<dyn Fn(&str) -> Result<Box<dyn Job>, String> + Send + Sync>;

/// 점유된 작업 한 건
struct ClaimedJob {
    id: u64,
    name: String,
    payload: String,
    /// 이번 실행을 포함한 시도 횟수
    attempts: u32,
    max_retries: u32,
}

/// 전역 작업 큐 (AppState에 내장). 복제본은 같은 레지스트리·깨움 신호를 공유한다.
#[derive(Clone)]
pub struct JobQueue {
    db: MySqlPool,
    registry: Arc<RwLock<HashMap<&'static str, JobFactory>>>,
    notify: Arc<Notify>,
    ready: Arc<OnceCell<()>>,
}

impl JobQueue {
    pub fn new(db: MySqlPool) -> Self {
        Self {
            db,
            registry: Arc::default(),
            notify: Arc::default(),
            ready: Arc::default(),
        }
    }

    /// 재시작 후에도 이 종류의 작업을 실행할 수 있도록 역직렬화기를 등록한다(멱등).
    pub fn register<J: Job + DeserializeOwned>(&self) {
        let factory: JobFactory = Arc::new(|payload| {
            serde_json::from_str::<J>(payload)
                .map(|job| Box::new(job) as Box<dyn Job>)
                .map_err(|e| format!("작업 페이로드 역직렬화 실패: {e}"))
        });
        if let Ok(mut registry) = self.registry.write() {
            registry.insert(J::name(), factory);
        }
    }

    async fn ensure_ready(&self) -> Result<(), sqlx::Error> {
        self.ready
            .get_or_try_init(|| async { ensure_tables(&self.db).await })
            .await
            .map(|_| ())
    }

    /// 작업을 큐에 저장하고 워커를 깨운다. 저장된 작업 id를 반환한다.
    pub async fn try_dispatch<J: Job + Serialize + DeserializeOwned>(
        &self,
        job: J,
    ) -> Result<u64, sqlx::Error> {
        self.register::<J>();
        self.ensure_ready().await?;
        let payload = serde_json::to_string(&job).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
        let res = sqlx::query(
            "INSERT INTO queue_jobs (name, payload, max_retries, available_at, created_at)
             VALUES (?, ?, ?, UNIX_TIMESTAMP(), UNIX_TIMESTAMP())",
        )
        .bind(J::name())
        .bind(payload)
        .bind(job.max_retries())
        .execute(&self.db)
        .await?;
        self.notify.notify_one();
        Ok(res.last_insert_id())
    }

    /// 작업을 큐에 투입한다. 저장 실패는 로그만 남긴다(호출 측 흐름을 막지 않음).
    pub async fn dispatch<J: Job + Serialize + DeserializeOwned>(&self, job: J) {
        if let Err(e) = self.try_dispatch(job).await {
            tracing::error!(job = J::name(), error = %e, "작업 큐 저장 실패");
        }
    }

    /// 실행 가능한 작업을 최대 `limit`건 점유한다(다른 워커가 잡은 행은 건너뜀).
    async fn claim(&self, limit: usize) -> Result<Vec<ClaimedJob>, sqlx::Error> {
        let mut tx = self.db.begin().await?;
        let rows = sqlx::query(
            "SELECT id, name, payload, attempts, max_retries FROM queue_jobs
             WHERE (status = 'pending' AND available_at <= UNIX_TIMESTAMP())
                OR (status = 'running' AND locked_until < UNIX_TIMESTAMP())
             ORDER BY id LIMIT ? FOR UPDATE SKIP LOCKED",
        )
        .bind(limit as u64)
        // 구문을 캐시하지 않는다: MySQL 8.0 은 재사용한 구문의 `UNIX_TIMESTAMP()` 비교값을 첫 실행
        // 시각으로 굳혀, 부팅 뒤 투입한 작업이 재시작 전까지 점유되지 않는다.
        .persistent(false)
        .fetch_all(&mut *tx)
        .await?;

        let mut claimed = Vec::with_capacity(rows.len());
        for row in rows {
            let id: u64 = row.try_get("id")?;
            let attempts: u32 = row.try_get("attempts")?;
            sqlx::query(
                "UPDATE queue_jobs SET status = 'running', attempts = attempts + 1,
                 locked_until = UNIX_TIMESTAMP() + ? WHERE id = ?",
            )
            .bind(JOB_LOCK_SECS)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            claimed.push(ClaimedJob {
                id,
                name: row.try_get("name")?,
                payload: row.try_get("payload")?,
                attempts: attempts + 1,
                max_retries: row.try_get("max_retries")?,
            });
        }
        tx.commit().await?;
        Ok(claimed)
    }

    fn build(&self, name: &str, payload: &str) -> Result<Box<dyn Job>, String> {
        let factory = self
            .registry
            .read()
            .ok()
            .and_then(|registry| registry.get(name).cloned())
            .ok_or_else(|| format!("등록되지 않은 작업 종류: {name} (register_job 필요)"))?;
        factory(payload)
    }

    async fn complete(&self, id: u64) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM queue_jobs WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn mark_dead(&self, id: u64, error: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE queue_jobs SET status = 'dead', last_error = ? WHERE id = ?")
            .bind(truncate(error))
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn schedule_retry(
        &self,
        id: u64,
        delay_secs: i64,
        error: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE queue_jobs SET status = 'pending', available_at = UNIX_TIMESTAMP() + ?,
             last_error = ? WHERE id = ?",
        )
        .bind(delay_secs)
        .bind(truncate(error))
        .bind(id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// 점유한 작업 한 건을 실행하고 결과(삭제/재시도/dead)를 DB에 반영한다.
    async fn run_claimed(&self, job: ClaimedJob, state: &AppState) {
        let ClaimedJob {
            id,
            name,
            payload,
            attempts,
            max_retries,
        } = job;

        // 크래시로 점유가 만료돼 되찾은 작업이 한도를 넘겼다면 실행하지 않고 dead 처리
        if attempts > max_retries + 1 {
            tracing::error!(job = %name, id, attempts, "Job 재시도 한도 초과 → dead");
            let _ = self.mark_dead(id, "워커 중단으로 재시도 한도 초과").await;
            return;
        }

        let outcome = match self.build(&name, &payload) {
            Ok(job) => job.handle(state).await,
            Err(e) => Err(e),
        };

        let result = match outcome {
            Ok(()) => {
                tracing::info!(job = %name, id, attempts, "Job 완료");
                self.complete(id).await
            }
            Err(err) if attempts > max_retries => {
                tracing::error!(job = %name, id, attempts, error = %err, "Job 최종 실패 → dead");
                self.mark_dead(id, &err).await
            }
            Err(err) => {
                let delay = backoff_secs(attempts);
                tracing::warn!(
                    job = %name, id, attempts,
                    max_attempts = max_retries + 1,
                    retry_in_secs = delay,
                    error = %err,
                    "Job 실패 → 재시도 예약"
                );
                self.schedule_retry(id, delay, &err).await
            }
        };
        if let Err(e) = result {
            tracing::error!(job = %name, id, error = %e, "Job 결과 기록 실패");
        }
    }
}

/// 1, 2, 4, … 초(상한 1시간) 지수 백오프
fn backoff_secs(attempts: u32) -> i64 {
    // 시프트 폭이 크면 음수/오버플로가 되므로 12회(4096초 > 상한) 이후는 바로 상한으로 고정
    if attempts > 12 {
        return MAX_BACKOFF_SECS;
    }
    (1i64 << attempts.saturating_sub(1)).min(MAX_BACKOFF_SECS)
}

fn truncate(error: &str) -> String {
    error.chars().take(MAX_ERROR_CHARS).collect()
}

/// 큐 워커 가동. DB를 폴링해 작업을 점유하고 독립 태스크로 실행한다.
pub fn spawn_worker(queue: JobQueue, state: AppState) {
    tokio::spawn(async move {
        tracing::info!("영속 작업 큐 워커 시작");
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_JOBS));
        loop {
            if let Err(e) = queue.ensure_ready().await {
                tracing::warn!(error = %e, "작업 큐 테이블 준비 실패(재시도)");
                tokio::time::sleep(POLL_INTERVAL * 5).await;
                continue;
            }

            let free = permits.available_permits();
            let claimed = if free == 0 {
                Vec::new()
            } else {
                match queue.claim(free).await {
                    Ok(jobs) => jobs,
                    Err(e) => {
                        tracing::warn!(error = %e, "작업 점유 실패");
                        Vec::new()
                    }
                }
            };

            if claimed.is_empty() {
                // 새 dispatch 신호 또는 폴링 주기까지 대기
                let _ = tokio::time::timeout(POLL_INTERVAL, queue.notify.notified()).await;
                continue;
            }

            for job in claimed {
                // 이 루프만 permit을 획득하므로 free 이하 개수는 즉시 얻는다
                let Ok(permit) = permits.clone().acquire_owned().await else {
                    return;
                };
                let queue = queue.clone();
                let state = state.clone();
                tokio::spawn(async move {
                    queue.run_claimed(job, &state).await;
                    drop(permit);
                });
            }
        }
    });
}

/// 크론 실행권 획득. 같은 `(name, fire_at)`에 대해 정확히 한 호출만 `true`를 받는다.
/// `fire_at`은 스케줄이 계산한 예정 시각(유닉스 초)이라 인스턴스마다 같은 값이다.
pub async fn acquire_cron_lock(
    db: &MySqlPool,
    name: &str,
    fire_at: i64,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "INSERT IGNORE INTO cron_locks (name, fire_at, created_at)
         VALUES (?, ?, UNIX_TIMESTAMP())",
    )
    .bind(name)
    .bind(fire_at)
    .execute(db)
    .await?;
    if res.rows_affected() == 1 {
        // 오래된 락 행 정리(실패해도 실행에는 영향 없음)
        let _ = sqlx::query("DELETE FROM cron_locks WHERE name = ? AND fire_at < ?")
            .bind(name)
            .bind(fire_at - CRON_LOCK_RETENTION_SECS)
            .execute(db)
            .await;
        Ok(true)
    } else {
        Ok(false)
    }
}

type CronTask = Arc<dyn Fn(AppState) -> BoxFuture<'static, ()> + Send + Sync>;

/// 코드 기반 크론 스케줄러 (crontab 불필요). 여러 인스턴스가 떠 있어도 DB 락으로 1회만 실행된다.
#[derive(Default)]
pub struct Scheduler {
    tasks: Vec<(String, Schedule, CronTask)>,
}

impl Scheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// 6~7자리(초 포함) 크론 표현식. 예: "0 0 * * * *"(매시 정각), "0 */10 * * * *"(10분마다)
    pub fn cron<F, Fut>(mut self, name: &str, expr: &str, task: F) -> Self
    where
        F: Fn(AppState) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let schedule = Schedule::from_str(expr)
            .unwrap_or_else(|e| panic!("잘못된 크론 표현식 '{name}' ({expr}): {e}"));
        self.tasks.push((
            name.to_string(),
            schedule,
            Arc::new(move |s| Box::pin(task(s))),
        ));
        self
    }

    pub fn start(self, state: AppState) {
        if self.tasks.is_empty() {
            return;
        }
        tracing::info!(tasks = self.tasks.len(), "크론 스케줄러 가동");
        for (name, schedule, task) in self.tasks {
            let state = state.clone();
            tokio::spawn(async move {
                if let Err(e) = ensure_tables(&state.db).await {
                    tracing::warn!(task = %name, error = %e, "크론 락 테이블 준비 실패");
                }
                while let Some(next) = schedule.upcoming(Local).next() {
                    let wait = (next - Local::now())
                        .to_std()
                        .unwrap_or(Duration::from_secs(1));
                    tokio::time::sleep(wait).await;

                    // 락을 못 얻거나 DB 오류면 이번 회차는 건너뛴다(중복 실행보다 누락이 안전)
                    match acquire_cron_lock(&state.db, &name, next.timestamp()).await {
                        Ok(true) => {
                            tracing::info!(task = %name, "Cron 실행");
                            task(state.clone()).await;
                        }
                        Ok(false) => {
                            tracing::debug!(task = %name, "Cron 다른 인스턴스가 실행 중 → 건너뜀");
                        }
                        Err(e) => {
                            tracing::warn!(task = %name, error = %e, "Cron 락 획득 실패 → 건너뜀");
                            // 테이블이 아직 없을 수 있으니 다음 회차를 위해 준비를 시도한다
                            let _ = ensure_tables(&state.db).await;
                        }
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::AppConfig,
        core::{App, AppResult, Ctx},
        testing::{test_db, TestClient},
    };
    use serde::Deserialize;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(backoff_secs(1), 1);
        assert_eq!(backoff_secs(2), 2);
        assert_eq!(backoff_secs(4), 8);
        assert_eq!(backoff_secs(100), MAX_BACKOFF_SECS);
        for attempts in [0, 13, 63, 64, 65, u32::MAX] {
            assert!((1..=MAX_BACKOFF_SECS).contains(&backoff_secs(attempts)));
        }
    }

    /// 조건이 참이 될 때까지 최대 15초 대기
    async fn wait_until<F, Fut>(mut cond: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        for _ in 0..150 {
            if cond().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("대기 시간 초과");
    }

    async fn count_rows(db: &MySqlPool, sql: &str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
    }

    static HTTP_RUNS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Serialize, Deserialize)]
    struct HttpJob {
        add: usize,
    }

    #[async_trait]
    impl Job for HttpJob {
        fn name() -> &'static str {
            "HttpJob"
        }
        async fn handle(&self, _state: &AppState) -> Result<(), String> {
            HTTP_RUNS.fetch_add(self.add, Ordering::SeqCst);
            Ok(())
        }
    }

    async fn enqueue(ctx: Ctx) -> AppResult {
        ctx.dispatch(HttpJob { add: 5 }).await;
        ctx.api_ok(serde_json::json!({}), "queued")
    }

    #[tokio::test]
    async fn ctx_dispatch_persists_runs_and_deletes_job() {
        let Some(db) = test_db().await else { return };
        let router = App::with_pool(AppConfig::get(), db.pool.clone())
            .get("/enqueue", enqueue)
            .into_router();
        let mut client = TestClient::new(router);

        assert_eq!(client.get("/enqueue").await.status.as_u16(), 200);

        wait_until(|| async { HTTP_RUNS.load(Ordering::SeqCst) == 5 }).await;
        wait_until(|| async { count_rows(&db.pool, "SELECT COUNT(*) FROM queue_jobs").await == 0 })
            .await;
    }

    static RESTART_RUNS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Serialize, Deserialize)]
    struct RestartJob {
        add: usize,
    }

    #[async_trait]
    impl Job for RestartJob {
        fn name() -> &'static str {
            "RestartJob"
        }
        async fn handle(&self, _state: &AppState) -> Result<(), String> {
            RESTART_RUNS.fetch_add(self.add, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn pending_job_survives_restart_and_resumes() {
        let Some(db) = test_db().await else { return };

        // 워커가 없는 큐에 투입 → 프로세스가 죽은 상황 재현
        let before = JobQueue::new(db.pool.clone());
        before.try_dispatch(RestartJob { add: 7 }).await.unwrap();
        assert_eq!(RESTART_RUNS.load(Ordering::SeqCst), 0);
        assert_eq!(
            count_rows(&db.pool, "SELECT COUNT(*) FROM queue_jobs").await,
            1
        );

        // 새 인스턴스(새 큐·새 레지스트리)가 부팅하며 등록 → 미처리 작업 재개
        let _router = App::with_pool(AppConfig::get(), db.pool.clone())
            .register_job::<RestartJob>()
            .into_router();

        wait_until(|| async { RESTART_RUNS.load(Ordering::SeqCst) == 7 }).await;
    }

    static LATE_RUNS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Serialize, Deserialize)]
    struct LateJob;

    #[async_trait]
    impl Job for LateJob {
        fn name() -> &'static str {
            "LateJob"
        }
        async fn handle(&self, _state: &AppState) -> Result<(), String> {
            LATE_RUNS.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// 워커가 이미 몇 번 폴링한 뒤에 투입한 작업도 실행돼야 한다.
    /// MySQL 8.0 은 캐시한 구문의 `UNIX_TIMESTAMP()` 비교값을 첫 실행 시각으로 굳힐 수 있다.
    #[tokio::test]
    async fn job_dispatched_after_worker_has_polled_still_runs() {
        let Some(db) = test_db().await else { return };
        let app = App::with_pool(AppConfig::get(), db.pool.clone());
        let queue = app.queue_handle();
        let _router = app.into_router();

        // 풀의 연결들이 점유 조회를 먼저 실행하고, 초(second)가 바뀌도록 기다린다
        tokio::time::sleep(Duration::from_secs(3)).await;
        queue.try_dispatch(LateJob).await.unwrap();

        wait_until(|| async { LATE_RUNS.load(Ordering::SeqCst) == 1 }).await;
    }

    static RETRY_RUNS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Serialize, Deserialize)]
    struct AlwaysFailJob;

    #[async_trait]
    impl Job for AlwaysFailJob {
        fn name() -> &'static str {
            "AlwaysFailJob"
        }
        async fn handle(&self, _state: &AppState) -> Result<(), String> {
            RETRY_RUNS.fetch_add(1, Ordering::SeqCst);
            Err("의도된 실패".into())
        }
        fn max_retries(&self) -> u32 {
            1
        }
    }

    #[tokio::test]
    async fn failing_job_retries_with_backoff_then_becomes_dead() {
        let Some(db) = test_db().await else { return };
        let app = App::with_pool(AppConfig::get(), db.pool.clone());
        let queue = app.queue_handle();
        let _router = app.into_router();

        queue.try_dispatch(AlwaysFailJob).await.unwrap();

        // max_retries=1 → 총 2회 실행(첫 시도 + 1초 백오프 후 재시도) 뒤 dead
        wait_until(|| async {
            count_rows(
                &db.pool,
                "SELECT COUNT(*) FROM queue_jobs WHERE status = 'dead'",
            )
            .await
                == 1
        })
        .await;
        assert_eq!(RETRY_RUNS.load(Ordering::SeqCst), 2);
        let (attempts, error): (u32, Option<String>) =
            sqlx::query_as("SELECT attempts, last_error FROM queue_jobs")
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(error.as_deref(), Some("의도된 실패"));
    }

    static MULTI_RUNS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Serialize, Deserialize)]
    struct MultiJob;

    #[async_trait]
    impl Job for MultiJob {
        fn name() -> &'static str {
            "MultiJob"
        }
        async fn handle(&self, _state: &AppState) -> Result<(), String> {
            MULTI_RUNS.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(())
        }
    }

    #[tokio::test]
    async fn same_job_runs_once_across_multiple_instances() {
        let Some(db) = test_db().await else { return };
        // 같은 DB를 보는 인스턴스 3개
        let apps: Vec<_> = (0..3)
            .map(|_| App::with_pool(AppConfig::get(), db.pool.clone()).register_job::<MultiJob>())
            .collect();
        let queue = apps[0].queue_handle();
        let _routers: Vec<_> = apps.into_iter().map(App::into_router).collect();

        for _ in 0..20 {
            queue.try_dispatch(MultiJob).await.unwrap();
        }

        wait_until(|| async { count_rows(&db.pool, "SELECT COUNT(*) FROM queue_jobs").await == 0 })
            .await;
        assert_eq!(MULTI_RUNS.load(Ordering::SeqCst), 20);
    }

    #[tokio::test]
    async fn cron_lock_is_granted_once_per_fire_time() {
        let Some(db) = test_db().await else { return };
        ensure_tables(&db.pool).await.unwrap();

        // 동시에 10개 인스턴스가 같은 회차 락을 시도해도 승자는 하나
        let attempts = (0..10).map(|_| {
            let pool = db.pool.clone();
            tokio::spawn(async move { acquire_cron_lock(&pool, "report", 1_000).await.unwrap() })
        });
        let mut winners = 0;
        for handle in attempts {
            if handle.await.unwrap() {
                winners += 1;
            }
        }
        assert_eq!(winners, 1);

        // 다른 회차·다른 이름은 별개의 락
        assert!(acquire_cron_lock(&db.pool, "report", 2_000).await.unwrap());
        assert!(acquire_cron_lock(&db.pool, "cleanup", 1_000).await.unwrap());
        assert!(!acquire_cron_lock(&db.pool, "report", 2_000).await.unwrap());
    }

    #[tokio::test]
    async fn expired_running_job_is_reclaimed_by_another_worker() {
        let Some(db) = test_db().await else { return };
        let queue = JobQueue::new(db.pool.clone());
        queue.try_dispatch(MultiJob).await.unwrap();

        // 점유 후 워커가 죽은 상황: 점유 중이면 다른 워커는 못 잡는다
        assert_eq!(queue.claim(5).await.unwrap().len(), 1);
        assert_eq!(queue.claim(5).await.unwrap().len(), 0);

        // 점유가 만료되면 되찾는다(시도 횟수는 누적)
        sqlx::query("UPDATE queue_jobs SET locked_until = UNIX_TIMESTAMP() - 1")
            .execute(&db.pool)
            .await
            .unwrap();
        let again = queue.claim(5).await.unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].attempts, 2);
    }
}
