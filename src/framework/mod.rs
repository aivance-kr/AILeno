//! 프레임워크 코어 모듈. 수정 지양 — 비즈니스 로직은 `src/app/`에 작성한다.
//! 프레임워크 API는 전부 노출용이므로 사용하지 않는 항목의 dead_code 경고는 허용한다.
#![allow(dead_code)]

pub mod assets;
pub mod config;
pub mod core;
pub mod csrf;
pub mod db;
pub mod jwt;
pub mod realtime;
pub mod upload;
pub mod validation;
pub mod worker;
