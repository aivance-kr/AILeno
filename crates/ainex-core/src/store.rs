//! `lookup`·`hit` 의 저장소 (docs/trd.md 4.4장). 사용처가 바꿔 끼운다.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// 플러그인 이름(`plugin`)을 키와 따로 받는다. 구현은 플러그인 사이에 값이 섞이지 않게 해야 한다.
///
/// 호스트 함수 안에서 동기로 불리므로 오래 막으면 실행 시간 상한으로 끊지 못한다.
pub trait HostStore: Send + Sync + 'static {
    fn lookup(&self, plugin: &str, key: &str) -> Option<String>;

    /// 이번 호출을 포함해 현재 윈도우의 횟수를 돌려준다.
    fn hit(&self, plugin: &str, key: &str, window_secs: u32) -> u64;
}

/// 플러그인 이름 → 키 → 값.
pub type Values = HashMap<String, HashMap<String, String>>;

/// 플러그인 하나가 동시에 가질 수 있는 카운터 수의 기본값.
const DEFAULT_MAX_KEYS: usize = 10_000;

/// 가득 찼을 때 만료된 카운터를 훑는 최소 간격. 새 키를 쏟아부어도 매번 훑지 않는다.
const PURGE_INTERVAL: Duration = Duration::from_secs(1);

/// 프로세스 메모리에 두는 저장소. 재시작하면 카운터는 초기화된다.
///
/// 카운터는 고정 윈도우다. 같은 키라도 윈도우 길이가 다르면 따로 센다.
/// 플러그인의 카운터가 상한까지 살아 있으면 새 키는 저장하지 않고 1 을 돌려준다.
/// 기존 카운터를 밀어내면 새 키를 쏟아부어 자기 카운터를 지울 수 있기 때문이다.
pub struct MemoryStore {
    values: Values,
    max_keys: usize,
    counters: Mutex<HashMap<String, Counters>>,
}

/// 윈도우 길이와 키의 해시. 게스트가 긴 키를 넘겨도 메모리가 늘지 않는다.
type CounterId = (u32, [u8; 32]);

#[derive(Default)]
struct Counters {
    live: HashMap<CounterId, Counter>,
    purged: Option<Instant>,
}

struct Counter {
    expires: Instant,
    count: u64,
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new(Values::new())
    }
}

impl MemoryStore {
    /// `values` 는 만든 뒤 바꿀 수 없다. 설정 파일은 사용처가 읽는다.
    pub fn new(values: Values) -> Self {
        Self {
            values,
            max_keys: DEFAULT_MAX_KEYS,
            counters: Mutex::default(),
        }
    }

    /// 플러그인 하나의 카운터 수 상한.
    pub fn with_max_keys(mut self, max_keys: usize) -> Self {
        self.max_keys = max_keys;
        self
    }

    fn hit_at(&self, plugin: &str, key: &str, window_secs: u32, now: Instant) -> u64 {
        let id: CounterId = (window_secs, Sha256::digest(key).into());
        let expires = now + Duration::from_secs(window_secs.into());
        let mut all = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        let counters = all.entry(plugin.to_owned()).or_default();

        if let Some(counter) = counters.live.get_mut(&id) {
            if now >= counter.expires {
                *counter = Counter { expires, count: 0 };
            }
            counter.count = counter.count.saturating_add(1);
            return counter.count;
        }

        let purge_due = counters
            .purged
            .is_none_or(|last| now.saturating_duration_since(last) >= PURGE_INTERVAL);
        if counters.live.len() >= self.max_keys && purge_due {
            counters.live.retain(|_, counter| now < counter.expires);
            counters.purged = Some(now);
            if counters.live.len() >= self.max_keys {
                tracing::warn!(
                    plugin,
                    max_keys = self.max_keys,
                    "카운터가 가득 차 새 키를 세지 않음"
                );
            }
        }
        if counters.live.len() < self.max_keys {
            counters.live.insert(id, Counter { expires, count: 1 });
        }
        1
    }
}

impl HostStore for MemoryStore {
    fn lookup(&self, plugin: &str, key: &str) -> Option<String> {
        self.values.get(plugin)?.get(key).cloned()
    }

    fn hit(&self, plugin: &str, key: &str, window_secs: u32) -> u64 {
        self.hit_at(plugin, key, window_secs, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn lookup_is_namespaced_by_plugin() {
        let values = Values::from([("a".into(), HashMap::from([("k".into(), "v".into())]))]);
        let store = MemoryStore::new(values);

        assert_eq!(store.lookup("a", "k").as_deref(), Some("v"));
        assert_eq!(store.lookup("a", "other"), None);
        assert_eq!(store.lookup("b", "k"), None);
    }

    #[test]
    fn counts_within_a_fixed_window_and_resets_after_it() {
        let store = MemoryStore::default();
        let start = Instant::now();

        assert_eq!(store.hit_at("a", "k", 10, start), 1);
        assert_eq!(store.hit_at("a", "k", 10, start + secs(9)), 2);
        // 고정 윈도우라 두 번째 호출이 만료를 늦추지 않는다.
        assert_eq!(store.hit_at("a", "k", 10, start + secs(10)), 1);
    }

    #[test]
    fn counters_are_separate_by_plugin_key_and_window() {
        let store = MemoryStore::default();
        let now = Instant::now();
        store.hit_at("a", "k", 10, now);

        assert_eq!(store.hit_at("b", "k", 10, now), 1);
        assert_eq!(store.hit_at("a", "other", 10, now), 1);
        assert_eq!(store.hit_at("a", "k", 60, now), 1);
        assert_eq!(store.hit_at("a", "k", 10, now), 2);
    }

    #[test]
    fn full_store_keeps_live_counters_and_does_not_track_new_keys() {
        let store = MemoryStore::default().with_max_keys(2);
        let now = Instant::now();
        store.hit_at("a", "1", 10, now);
        store.hit_at("a", "2", 10, now);

        assert_eq!(store.hit_at("a", "3", 10, now), 1);
        assert_eq!(store.hit_at("a", "3", 10, now), 1);
        assert_eq!(store.hit_at("a", "1", 10, now), 2);
        // 다른 플러그인의 자리는 줄지 않는다.
        assert_eq!(store.hit_at("b", "3", 10, now), 1);
        assert_eq!(store.hit_at("b", "3", 10, now), 2);
    }

    #[test]
    fn expired_counters_make_room() {
        let store = MemoryStore::default().with_max_keys(1);
        let start = Instant::now();
        store.hit_at("a", "old", 10, start);

        assert_eq!(store.hit_at("a", "new", 10, start + secs(11)), 1);
        assert_eq!(store.hit_at("a", "new", 10, start + secs(12)), 2);
    }
}
