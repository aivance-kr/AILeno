use crate::framework::core::AppError;
use sqlx::MySqlPool;

// [MODULES]

// 스캐폴딩(make:seeder)이 [MATCHES] 마커에 분기를 추가하므로 단일 match를 유지한다.
#[allow(clippy::match_single_binding)]
pub async fn run_seeder(name: &str, db: &MySqlPool) -> Result<(), AppError> {
    let _ = db;
    match name {
        // [MATCHES]
        _ => Err(AppError::msg(format!("존재하지 않는 시더입니다: {name}"))),
    }
}
