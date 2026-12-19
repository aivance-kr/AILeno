//! ai-Nex 런타임 코어. HTTP 서버와 프레임워크를 모른다 (docs/trd.md 1장).

mod exec;
mod host;
mod kind;
mod plugins;
mod store;
mod watch;

pub use exec::{DEFAULT_FUEL, DEFAULT_MAX_MEMORY, DEFAULT_TIMEOUT, OnError, Rejected};
pub use host::HostState;
pub use kind::{HttpFilterKind, PluginKind, WafRuleKind, filter, waf};
pub use plugins::{Loaded, Options, Plugins};
pub use store::{HostStore, MemoryStore, Values};
pub use watch::Watch;

use wasmtime::{Config, Engine, Result};

/// 상한(F-04)에 필요한 fuel 과 epoch interruption 을 켠 엔진을 만든다.
pub fn engine() -> Result<Engine> {
    let mut config = Config::new();
    config.consume_fuel(true).epoch_interruption(true);
    Engine::new(&config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::Store;
    use wasmtime::component::{Component, Linker};

    /// 빈 컴포넌트의 바이너리 헤더.
    const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\x00\x01\x00";

    #[test]
    fn engine_loads_component() {
        let engine = engine().unwrap();
        let component = Component::new(&engine, EMPTY_COMPONENT).unwrap();
        let linker: Linker<()> = Linker::new(&engine);
        let mut store = Store::new(&engine, ());
        store.set_fuel(1).unwrap();
        store.set_epoch_deadline(1);

        linker.instantiate(&mut store, &component).unwrap();
    }

    #[test]
    fn engine_meters_fuel() {
        let engine = engine().unwrap();
        let mut store = Store::new(&engine, ());

        store.set_fuel(100).unwrap();

        assert_eq!(store.get_fuel().unwrap(), 100);
    }
}
