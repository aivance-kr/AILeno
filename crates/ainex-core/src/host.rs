//! 게스트가 쓰는 호스트 상태. 사용처마다 두지 않고 코어가 정의한다 (docs/trd.md 4.1장).

use crate::HostStore;
use crate::waf::ainex::plugin::{host, types};
use std::sync::Arc;
use wasmtime::StoreLimits;
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxView, WasiView};

/// 요청·플러그인마다 새로 만든다.
pub struct HostState {
    wasi: WasiCtx,
    table: ResourceTable,
    pub(crate) limits: StoreLimits,
    /// 파일명. `lookup`·`hit` 의 네임스페이스이고 로그에 남는다.
    plugin: String,
    store: Arc<dyn HostStore>,
}

impl HostState {
    /// 파일·소켓·환경변수 권한이 없는 WASI 컨텍스트로 만든다.
    pub(crate) fn new(plugin: &str, store: Arc<dyn HostStore>, max_memory: usize) -> Self {
        Self {
            wasi: WasiCtx::builder().build(),
            table: ResourceTable::new(),
            limits: crate::exec::limits(max_memory),
            plugin: plugin.to_owned(),
            store,
        }
    }
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl types::Host for HostState {}

/// 호스트 API (F-06, docs/trd.md 4.4장).
impl host::Host for HostState {
    fn log(&mut self, level: host::Level, message: String) {
        let plugin = self.plugin.as_str();
        let message = sanitize(&message);
        match level {
            host::Level::Debug => tracing::debug!(plugin, "{message}"),
            host::Level::Info => tracing::info!(plugin, "{message}"),
            host::Level::Warn => tracing::warn!(plugin, "{message}"),
            host::Level::Error => tracing::error!(plugin, "{message}"),
        }
    }

    fn lookup(&mut self, key: String) -> Option<String> {
        self.store.lookup(&self.plugin, &key)
    }

    fn hit(&mut self, key: String, window_secs: u32) -> u64 {
        self.store.hit(&self.plugin, &key, window_secs)
    }
}

/// 게스트 로그 한 줄의 최대 글자 수.
const MAX_LOG_CHARS: usize = 1024;

/// 게스트는 요청에서 온 값을 그대로 넘길 수 있다. 가짜 로그 줄이나 터미널 제어 문자가
/// 남지 않게 줄바꿈·제어·방향 전환 문자를 공백으로 바꾸고 길이를 자른다.
fn sanitize(message: &str) -> String {
    message
        .chars()
        .take(MAX_LOG_CHARS)
        .map(|c| match c {
            '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_line_breaks_and_control_characters() {
        assert_eq!(
            sanitize("a\r\nb\tc\u{1b}[31md\u{2028}e\u{2029}f\u{85}g\u{202e}h"),
            "a  b c [31md e f g h"
        );
        assert_eq!(sanitize("한글 ok"), "한글 ok");
    }

    #[test]
    fn truncates_long_messages_on_a_character_boundary() {
        let long = "가".repeat(MAX_LOG_CHARS + 1);

        assert_eq!(sanitize(&long), "가".repeat(MAX_LOG_CHARS));
    }
}
