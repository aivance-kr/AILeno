//! 컨트롤러가 매번 쓰는 항목 모음: `use crate::framework::prelude::*;`
//!
//! 이름 충돌을 피하려고 범위를 일부러 좁게 유지한다. 필터·큐·검증 등은 각 모듈에서 가져온다.

pub use crate::core::{App, AppError, AppResult, Ctx};
pub use crate::db::Model;
