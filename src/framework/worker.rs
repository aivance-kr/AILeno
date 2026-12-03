use crate::framework::core::AppState;
use async_trait::async_trait;
use chrono::Local;
use cron::Schedule;
use futures_util::future::BoxFuture;
use std::{str::FromStr, sync::Arc, time::Duration};
use tokio::sync::mpsc;

/// 백그라운드 작업 인터페이스. 구현 후 `ctx.dispatch(job).await`로 큐에 투입한다.
#[async_trait]
pub trait Job: Send + Sync + 'static {
    /// 로깅용 작업 이름
    fn name(&self) -> &'static str;

    /// 실제 실행 로직 (DB, 메일, 외부 API 등)
    async fn handle(&self, state: &AppState) -> Result<(), String>;

    /// 실패 시 최대 재시도 횟수
    fn max_retries(&self) -> u32 {
        2
    }
}

/// 전역 작업 큐 (AppState에 내장)
#[derive(Clone)]
pub struct JobQueue {
    sender: mpsc::Sender<Box<dyn Job>>,
}

impl JobQueue {
    /// 큐 송신자와 수신자를 만든다. 워커는 AppState 완성 후 `spawn_worker`로 가동한다.
    pub fn channel(buffer_size: usize) -> (Self, mpsc::Receiver<Box<dyn Job>>) {
        let (sender, receiver) = mpsc::channel(buffer_size);
        (Self { sender }, receiver)
    }

    /// 작업을 큐에 투입 (논블로킹에 가까움: 버퍼가 가득 찰 때만 대기)
    pub async fn dispatch<J: Job>(&self, job: J) {
        if let Err(e) = self.sender.send(Box::new(job)).await {
            tracing::error!(error = %e, "작업 큐 전송 실패");
        }
    }
}

/// 큐 워커 가동. 각 작업은 독립 태스크로 실행되고 실패 시 지수 백오프로 재시도한다.
pub fn spawn_worker(mut receiver: mpsc::Receiver<Box<dyn Job>>, state: AppState) {
    tokio::spawn(async move {
        tracing::info!("백그라운드 작업 큐 워커 시작");
        while let Some(job) = receiver.recv().await {
            let job_state = state.clone();
            tokio::spawn(async move {
                let max_retries = job.max_retries();
                let mut attempts = 0u32;
                loop {
                    attempts += 1;
                    match job.handle(&job_state).await {
                        Ok(()) => {
                            tracing::info!(job = job.name(), attempts, "Job 완료");
                            break;
                        }
                        Err(err) => {
                            tracing::warn!(
                                job = job.name(),
                                attempts,
                                max_attempts = max_retries + 1,
                                error = %err,
                                "Job 실패"
                            );
                            if attempts > max_retries {
                                tracing::error!(job = job.name(), "Job 최종 포기");
                                break;
                            }
                            tokio::time::sleep(Duration::from_secs(1 << (attempts - 1))).await;
                        }
                    }
                }
            });
        }
    });
}

type CronTask = Arc<dyn Fn(AppState) -> BoxFuture<'static, ()> + Send + Sync>;

/// 코드 기반 크론 스케줄러 (crontab 불필요)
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
                while let Some(next) = schedule.upcoming(Local).next() {
                    let wait = (next - Local::now())
                        .to_std()
                        .unwrap_or(Duration::from_secs(1));
                    tokio::time::sleep(wait).await;
                    tracing::info!(task = %name, "Cron 실행");
                    task(state.clone()).await;
                }
            });
        }
    }
}
