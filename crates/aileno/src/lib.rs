//! AILeno 프레임워크 crate. 수정 지양 — 비즈니스 로직은 각 앱 crate 의 `src/app/`에 작성한다.
//! 프레임워크 API는 전부 노출용이므로 사용하지 않는 항목의 dead_code 경고는 허용한다.
#![allow(dead_code)]

#[cfg(any(
    all(feature = "mysql", feature = "postgres"),
    all(feature = "mysql", feature = "sqlite"),
    all(feature = "postgres", feature = "sqlite")
))]
compile_error!(
    "feature `mysql`, `postgres`, `sqlite` 는 함께 켤 수 없습니다. DB 백엔드는 하나만 고르세요."
);
#[cfg(not(any(feature = "mysql", feature = "postgres", feature = "sqlite")))]
compile_error!("DB 백엔드 feature(`mysql`, `postgres`, `sqlite`)를 하나 켜세요.");

// 생성 코드(`stubs/`)가 쓰는 crate 를 재노출한다. 앱이 버전을 맞춰 직접 의존하지 않아도 된다.
pub use argon2;
pub use async_trait;
pub use axum;

mod assets;
pub mod cache;
pub mod cli;
pub mod config;
pub mod core;
mod cors;
pub mod csrf;
pub mod db;
pub mod db_value;
pub mod dialect;
mod force_https;
pub mod helpers;
#[cfg(feature = "jwt")]
pub mod jwt;
pub mod observability;
mod pool_exhausted;
pub mod prelude;
pub mod rate_limit;
pub mod realtime;
pub mod resources;
mod security_headers;
mod server;
mod session_file;
#[cfg(feature = "redis")]
mod session_redis;
mod session_store;
pub mod theme;
mod timeouts;
pub mod upload;
pub mod validation;
pub mod view_globals;
pub mod worker;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

// 템플릿이 디버그 빌드의 디스크 로더에 의존하므로 디버그 프로파일에서만 컴파일한다.
#[cfg(all(test, debug_assertions))]
mod integration_tests;
