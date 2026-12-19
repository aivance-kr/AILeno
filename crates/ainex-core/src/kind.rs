//! WIT world 별 바인딩 (docs/trd.md 3·4.1장).

use crate::host::HostState;
use wasmtime::component::{Component, HasSelf, Linker};

/// `waf-rule` world 바인딩.
pub mod waf {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "waf-rule",
        exports: { default: async },
    });
}

/// `http-filter` world 바인딩. 타입과 호스트 인터페이스는 [`waf`] 것을 같이 쓴다.
pub mod filter {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "http-filter",
        exports: { default: async },
        with: {
            "ainex:plugin/types": super::waf::ainex::plugin::types,
            "ainex:plugin/host": super::waf::ainex::plugin::host,
        },
    });
}

/// 플러그인 종류. 어떤 world 를 연결하고 검사할지 정한다.
pub trait PluginKind: Send + Sync + 'static {
    type Pre: Send + Sync + 'static;

    /// world 가 import 하는 호스트 인터페이스를 연결한다. WASI 는 코어가 연결한다.
    fn link(linker: &mut Linker<HostState>) -> anyhow::Result<()>;

    /// import 와 export 를 모두 검사한다. world 가 다르면 실패한다.
    fn pre(linker: &Linker<HostState>, component: &Component) -> anyhow::Result<Self::Pre>;
}

pub struct WafRuleKind;

impl PluginKind for WafRuleKind {
    type Pre = waf::WafRulePre<HostState>;

    fn link(linker: &mut Linker<HostState>) -> anyhow::Result<()> {
        waf::WafRule::add_to_linker::<_, HasSelf<_>>(linker, |state| state)?;
        Ok(())
    }

    fn pre(linker: &Linker<HostState>, component: &Component) -> anyhow::Result<Self::Pre> {
        Ok(waf::WafRulePre::new(linker.instantiate_pre(component)?)?)
    }
}

pub struct HttpFilterKind;

impl PluginKind for HttpFilterKind {
    type Pre = filter::HttpFilterPre<HostState>;

    fn link(linker: &mut Linker<HostState>) -> anyhow::Result<()> {
        filter::HttpFilter::add_to_linker::<_, HasSelf<_>>(linker, |state| state)?;
        Ok(())
    }

    fn pre(linker: &Linker<HostState>, component: &Component) -> anyhow::Result<Self::Pre> {
        Ok(filter::HttpFilterPre::new(
            linker.instantiate_pre(component)?,
        )?)
    }
}
