use crate::framework::core::AppError;
use sqlx::MySqlPool;

// [MODULES]

pub async fn run_seeder(name: &str, db: &MySqlPool) -> Result<(), AppError> {
    let _ = db;
    match name {
        // [MATCHES]
        _ => Err(AppError::msg(format!("존재하지 않는 시더입니다: {name}"))),
    }
}
