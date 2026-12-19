//! 플러그인 실행: 상한과 실패 정책 (docs/trd.md 4.3장).

use crate::{HostState, HttpFilterKind, Loaded, PluginKind, Plugins, WafRuleKind, filter, waf};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use wasmtime::{Engine, Store, StoreLimits, StoreLimitsBuilder};

/// 실패(트랩, 상한 초과, 인스턴스화 실패)했을 때의 동작 (F-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnError {
    /// 그 플러그인을 건너뛴다.
    Open,
    /// 요청을 막는다.
    Closed,
}

/// [`OnError::Closed`] 에서 플러그인이 실패함. 사용처는 요청을 통과시키면 안 된다.
#[derive(Debug)]
pub struct Rejected {
    pub plugin: String,
    pub cause: wasmtime::Error,
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: 플러그인 실행 실패: {:#}", self.plugin, self.cause)
    }
}

impl std::error::Error for Rejected {}

/// [`crate::Options`] 상한의 권장 초기값. 근거는 docs/trd.md 4.3장의 측정값이다.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(5);
pub const DEFAULT_FUEL: u64 = 50_000_000;
pub const DEFAULT_MAX_MEMORY: usize = 16 << 20;

/// 메모리를 여러 개 두거나 테이블을 키워 상한을 피하지 못하게 한다.
const MAX_MEMORIES: usize = 1;
const MAX_TABLE_ELEMENTS: usize = 100_000;

/// 시간 상한을 몇 번의 epoch 로 나눌지와 가장 짧은 간격.
const TICKS_PER_TIMEOUT: u32 = 5;
const MIN_TICK: Duration = Duration::from_millis(1);

pub(crate) fn limits(max_memory: usize) -> StoreLimits {
    StoreLimitsBuilder::new()
        .memory_size(max_memory)
        .memories(MAX_MEMORIES)
        .table_elements(MAX_TABLE_ELEMENTS)
        .trap_on_grow_failure(true)
        .build()
}

fn tick(timeout: Duration) -> Duration {
    (timeout / TICKS_PER_TIMEOUT).max(MIN_TICK)
}

/// 엔진의 epoch 를 올리는 스레드. 엔진이 모두 버려지면 끝난다.
pub(crate) fn start_epoch_ticker(engine: &Engine, timeout: Duration) -> std::io::Result<()> {
    let engine = engine.weak();
    let tick = tick(timeout);
    std::thread::Builder::new()
        .name("ainex-epoch".into())
        .spawn(move || {
            loop {
                std::thread::sleep(tick);
                let Some(engine) = engine.upgrade() else {
                    break;
                };
                engine.increment_epoch();
            }
        })?;
    Ok(())
}

impl<K: PluginKind> Plugins<K> {
    /// 실행 하나에 쓸 새 스토어. 상태가 요청 사이, 플러그인 사이에 새지 않는다.
    fn store(&self, plugin: &str) -> wasmtime::Result<Store<HostState>> {
        let state = HostState::new(
            plugin,
            Arc::clone(&self.options.store),
            self.options.max_memory,
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(self.options.fuel)?;
        let timeout = self.options.timeout;
        let ticks = timeout.as_nanos().div_ceil(tick(timeout).as_nanos());
        // 첫 epoch 는 바로 올 수 있으므로 하나 더 준다.
        store.set_epoch_deadline(u64::try_from(ticks).unwrap_or(u64::MAX - 1) + 1);
        Ok(store)
    }

    /// 시간 상한을 걸고 실행한 뒤 실패를 정책대로 바꾼다.
    ///
    /// 계산만 하는 게스트는 epoch 가 끊는다. 호스트 함수 안에서 기다리는 게스트(sleep 등)는
    /// epoch 가 보지 못하므로 타임아웃으로 future 를 버린다.
    async fn guard<T>(
        &self,
        plugin: &str,
        execution: impl Future<Output = wasmtime::Result<T>>,
    ) -> Result<Option<T>, Rejected> {
        let cause = match tokio::time::timeout(self.options.timeout, execution).await {
            Ok(Ok(value)) => return Ok(Some(value)),
            Ok(Err(cause)) => cause,
            Err(_) => wasmtime::format_err!("실행 시간 상한 초과: {:?}", self.options.timeout),
        };
        let on_error = self.options.on_error;
        tracing::warn!(
            plugin,
            error = %format_args!("{cause:#}"),
            ?on_error,
            "플러그인 실행 실패"
        );
        match on_error {
            OnError::Open => Ok(None),
            OnError::Closed => Err(Rejected {
                plugin: plugin.to_owned(),
                cause,
            }),
        }
    }
}

impl Plugins<WafRuleKind> {
    /// 룰 하나를 실행한다. `Ok(None)` 은 실패했지만 [`OnError::Open`] 이라 건너뛴다는 뜻이다.
    /// 시간 드라이버를 켠 tokio 런타임 안에서 호출한다.
    pub async fn inspect(
        &self,
        plugin: &Loaded<waf::WafRulePre<HostState>>,
        request: &waf::Request,
    ) -> Result<Option<waf::Verdict>, Rejected> {
        self.guard(&plugin.name, async {
            let mut store = self.store(&plugin.name)?;
            let rule = plugin.pre.instantiate_async(&mut store).await?;
            rule.call_inspect(&mut store, request).await
        })
        .await
    }
}

impl Plugins<HttpFilterKind> {
    /// 필터 하나를 실행한다. 반환값과 호출 조건은 `inspect` 와 같다.
    pub async fn before(
        &self,
        plugin: &Loaded<filter::HttpFilterPre<HostState>>,
        request: &waf::Request,
    ) -> Result<Option<filter::FilterResult>, Rejected> {
        self.guard(&plugin.name, async {
            let mut store = self.store(&plugin.name)?;
            let filter = plugin.pre.instantiate_async(&mut store).await?;
            filter.call_before(&mut store, request).await
        })
        .await
    }
}
