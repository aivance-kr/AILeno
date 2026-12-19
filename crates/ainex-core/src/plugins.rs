//! 플러그인 집합의 로드와 원자적 교체 (docs/trd.md 4.2장).

use crate::{HostState, HostStore, OnError, PluginKind, engine, exec};
use anyhow::{Context, Result, ensure};
use arc_swap::ArcSwap;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use wasmtime::Engine;
use wasmtime::component::{Component, Linker};

pub struct Options {
    pub dir: PathBuf,
    /// 없으면 안 되는 파일명 (F-07).
    pub required: Vec<String>,
    /// 플러그인 한 번 실행의 시간 상한 (F-04).
    pub timeout: Duration,
    /// 인스턴스 하나가 쓸 수 있는 연산량.
    pub fuel: u64,
    /// 인스턴스 하나의 선형 메모리 상한(바이트).
    pub max_memory: usize,
    /// 실행에 실패했을 때의 동작 (F-05).
    pub on_error: OnError,
    /// 호스트 API `lookup`·`hit` 의 저장소 (F-06).
    pub store: Arc<dyn HostStore>,
}

/// 로드를 마친 플러그인 하나.
pub struct Loaded<P> {
    /// 파일명.
    pub name: String,
    /// 컴파일한 바이트의 SHA-256 (16진수).
    pub hash: String,
    pub pre: P,
}

pub struct Plugins<K: PluginKind> {
    pub(crate) engine: Engine,
    linker: Linker<HostState>,
    pub(crate) options: Options,
    current: ArcSwap<Vec<Loaded<K::Pre>>>,
    /// 늦게 끝난 옛 로드가 새 집합을 덮지 않게 교체를 직렬화한다.
    reloading: Mutex<()>,
}

struct Source {
    name: String,
    hash: String,
    bytes: Vec<u8>,
}

impl<K: PluginKind> Plugins<K> {
    /// 처음 로드한다. 이전 집합이 없으므로 하나라도 실패하면 에러다.
    /// 컴파일하는 동안 호출 스레드를 막는다.
    pub fn new(options: Options) -> Result<Self> {
        let engine = engine()?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
        K::link(&mut linker)?;
        let plugins = Self {
            engine,
            linker,
            options,
            current: ArcSwap::from_pointee(Vec::new()),
            reloading: Mutex::new(()),
        };
        let sources = plugins.read_sources()?;
        plugins.swap(sources)?;
        exec::start_epoch_ticker(&plugins.engine, plugins.options.timeout)
            .context("epoch 스레드를 시작하지 못함")?;
        Ok(plugins)
    }

    /// 지금의 플러그인 집합. 요청 시작 시 한 번 잡아 끝까지 쓴다.
    pub fn snapshot(&self) -> Arc<Vec<Loaded<K::Pre>>> {
        self.current.load_full()
    }

    /// 디렉터리를 다시 읽어 바뀐 것이 있으면 교체한다. 실패하면 이전 집합을 유지한다.
    /// 컴파일하는 동안 호출 스레드를 막는다.
    pub fn reload(&self) -> Result<()> {
        let _guard = self
            .reloading
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let result = self.read_sources().and_then(|sources| {
            let current = self.current.load();
            let unchanged = current.len() == sources.len()
                && current
                    .iter()
                    .zip(&sources)
                    .all(|(old, new)| old.name == new.name && old.hash == new.hash);
            if unchanged {
                return Ok(());
            }
            self.swap(sources)
        });
        if let Err(error) = &result {
            tracing::error!(
                error = %format_args!("{error:#}"),
                kept = %describe(&self.current.load()),
                "플러그인 교체 실패, 이전 집합 유지"
            );
        }
        result
    }

    /// `*.wasm` 을 파일명 순으로 읽는다. `.` 으로 시작하는 파일은 뺀다.
    fn read_sources(&self) -> Result<Vec<Source>> {
        let dir = &self.options.dir;
        let context = || format!("플러그인 디렉터리를 읽지 못함: {}", dir.display());
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(dir).with_context(context)? {
            let path = entry.with_context(context)?.path();
            let Some(name) = path.file_name() else {
                continue;
            };
            let hidden = name.as_encoded_bytes().starts_with(b".");
            if !hidden && path.extension().is_some_and(|ext| ext == "wasm") {
                paths.push(path);
            }
        }
        paths.sort();

        paths
            .into_iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .with_context(|| format!("파일명이 UTF-8 이 아님: {}", path.display()))?
                    .to_owned();
                // 한 번 읽은 바이트로 해시와 컴파일을 해야 로그의 해시가 실제 코드와 같다.
                let bytes = std::fs::read(&path).with_context(|| format!("{name}: 읽기 실패"))?;
                let hash = Sha256::digest(&bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                Ok(Source { name, hash, bytes })
            })
            .collect()
    }

    /// 전부 컴파일·검사에 성공하고 필수 파일이 있을 때만 교체한다.
    fn swap(&self, sources: Vec<Source>) -> Result<()> {
        for required in &self.options.required {
            ensure!(
                sources.iter().any(|source| &source.name == required),
                "{required}: 필수 플러그인 파일이 없음"
            );
        }
        let loaded = sources
            .into_iter()
            .map(|Source { name, hash, bytes }| {
                let component = Component::from_binary(&self.engine, &bytes)
                    .map_err(anyhow::Error::from)
                    .with_context(|| format!("{name}: 컴파일 실패"))?;
                check_contract_version(&self.engine, &component)
                    .with_context(|| format!("{name}: 계약 버전 불일치"))?;
                let pre = K::pre(&self.linker, &component)
                    .with_context(|| format!("{name}: world 검사 실패"))?;
                Ok(Loaded { name, hash, pre })
            })
            .collect::<Result<Vec<_>>>()?;
        tracing::info!(plugins = %describe(&loaded), "플러그인 집합 교체");
        self.current.store(Arc::new(loaded));
        Ok(())
    }
}

/// 받아들이는 계약 버전. `wit/ainex.wit` 의 패키지 버전과 같이 올린다.
const CONTRACT_VERSION: &str = "0.1.";

/// wasmtime 은 타입만 있는 인터페이스 import 의 버전을 검사하지 않으므로 직접 본다.
fn check_contract_version(engine: &Engine, component: &Component) -> Result<()> {
    for (import, _) in component.component_type().imports(engine) {
        let Some(interface) = import.strip_prefix("ainex:plugin/") else {
            continue;
        };
        ensure!(
            interface
                .split_once('@')
                .is_some_and(|(_, version)| version.starts_with(CONTRACT_VERSION)),
            "지원하지 않는 계약: {import}"
        );
    }
    Ok(())
}

/// 로그용 `이름@해시` 목록.
fn describe<P>(plugins: &[Loaded<P>]) -> String {
    plugins
        .iter()
        .map(|plugin| format!("{}@{}", plugin.name, plugin.hash))
        .collect::<Vec<_>>()
        .join(", ")
}
