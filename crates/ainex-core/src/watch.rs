//! 플러그인 디렉터리 감시 (docs/trd.md 4.2장).

use crate::{PluginKind, Plugins};
use anyhow::{Context, Result};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const DEBOUNCE: Duration = Duration::from_millis(200);

/// 감시 핸들. 버리면 감시를 멈춘다.
#[must_use = "버리면 감시가 바로 멈춘다"]
pub struct Watch {
    _watcher: RecommendedWatcher,
    task: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl<K: PluginKind> Plugins<K> {
    /// 디렉터리를 감시해 바뀔 때마다 [`Plugins::reload`] 한다. tokio 런타임 안에서 호출한다.
    /// 디렉터리 자체를 지우거나 바꿔치기하면 감시가 끊긴다.
    pub fn watch(self: &Arc<Self>) -> Result<Watch> {
        let runtime = Handle::try_current().context("tokio 런타임 밖에서 호출함")?;
        // 알림이 몰려도 한 칸이면 충분하다. 다시 읽을 때 디렉터리 전체를 본다.
        let (changed, mut changes) = mpsc::channel(1);
        let notify_changed = changed.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            // 로드하면서 파일을 읽는 것도 Access 이벤트라 걸러야 무한 반복이 없다.
            let access = matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_)));
            if let Err(error) = &event {
                tracing::warn!(%error, "플러그인 디렉터리 감시 에러");
            }
            if !access {
                let _ = notify_changed.try_send(());
            }
        })?;
        watcher.watch(&self.options.dir, RecursiveMode::NonRecursive)?;
        // 처음 로드한 뒤 감시를 시작하기 전에 바뀐 것을 놓치지 않는다.
        let _ = changed.try_send(());

        let plugins = Arc::clone(self);
        let task = runtime.spawn(async move {
            while changes.recv().await.is_some() {
                tokio::time::sleep(DEBOUNCE).await;
                let _ = changes.try_recv();
                let plugins = Arc::clone(&plugins);
                // 실패는 reload 가 기록하고 이전 집합을 유지한다.
                if let Err(error) = tokio::task::spawn_blocking(move || plugins.reload()).await {
                    tracing::error!(%error, "플러그인 로드 작업이 중단됨");
                }
            }
        });

        Ok(Watch {
            _watcher: watcher,
            task,
        })
    }
}
