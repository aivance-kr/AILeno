//! 모든 뷰에 주입되는 전역 값. 앱이 `set` 으로 등록하면 `Ctx::view` 가 `app_name` 기본값 직후에 넣는다.
//! 프로세스 전역이므로 다중 인스턴스에서는 앱이 DB 등을 기준으로 직접 동기화해야 한다.
//! 프레임워크 값(`errors`·`flash`·`csrf_*`·`old`)은 전역 값으로 덮을 수 없고,
//! 컨트롤러가 `ctx.view` 에 넘긴 데이터는 전역 값보다 우선한다.

use minijinja::Value;
use std::{collections::BTreeMap, sync::RwLock};

static GLOBALS: RwLock<BTreeMap<String, Value>> = RwLock::new(BTreeMap::new());

/// 전역 값을 등록하거나 교체한다.
pub fn set(name: &str, value: Value) {
    GLOBALS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(name.to_string(), value);
}

/// 등록한 전역 값을 지운다. 없으면 아무 일도 없다.
pub fn remove(name: &str) {
    GLOBALS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(name);
}

/// 등록된 전역 값 전체(이름 순).
pub fn all() -> Vec<(String, Value)> {
    GLOBALS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
