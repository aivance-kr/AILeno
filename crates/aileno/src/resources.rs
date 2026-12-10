//! 앱이 주입하는 리소스: 내장 뷰·정적 파일·마이그레이션·시더.
//! `views/`, `public/`, `migrations/` 는 앱 crate 의 폴더이므로 프레임워크 crate 가 직접 임베딩하지 않고,
//! 앱이 `main` 시작에서 `resources::register` 로 넘겨준다. 등록하지 않으면 내장 리소스가 없는 상태로 동작한다.

use crate::core::AppError;
use crate::db::DbPool;
use sqlx::migrate::Migrator;
use std::{borrow::Cow, future::Future, pin::Pin, sync::OnceLock};

/// 시더 실행 함수 (`cargo spark db:seed <이름>`).
pub type SeederFn =
    for<'a> fn(&'a str, &'a DbPool) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + 'a>>;

/// 앱이 프레임워크에 넘기는 리소스 묶음.
pub struct Resources {
    /// 내장 뷰 조회 (릴리즈 빌드). 예: `|p| EmbeddedViews::get(p).map(|f| f.data)`
    pub view: fn(&str) -> Option<Cow<'static, [u8]>>,
    /// 내장 정적 파일 조회 (릴리즈 빌드)
    pub public: fn(&str) -> Option<Cow<'static, [u8]>>,
    /// 내장 마이그레이션. 예: `sqlx::migrate!("./migrations")`
    pub migrator: &'static Migrator,
    /// 시더. 없으면 `db:seed` 가 "존재하지 않는 시더" 로 끝난다.
    pub seeder: Option<SeederFn>,
}

static RESOURCES: OnceLock<Resources> = OnceLock::new();

/// 앱 리소스를 등록한다. `main` 시작에서 한 번만 호출한다(두 번째 호출은 무시).
pub fn register(resources: Resources) {
    let _ = RESOURCES.set(resources);
}

pub(crate) fn view(name: &str) -> Option<Cow<'static, [u8]>> {
    RESOURCES.get().and_then(|r| (r.view)(name))
}

pub(crate) fn public(path: &str) -> Option<Cow<'static, [u8]>> {
    RESOURCES.get().and_then(|r| (r.public)(path))
}

/// 등록된 마이그레이션. 등록 전이면 비어 있는 마이그레이터.
pub fn migrator() -> &'static Migrator {
    RESOURCES
        .get()
        .map(|r| r.migrator)
        .unwrap_or(&Migrator::DEFAULT)
}

pub(crate) fn seeder() -> Option<SeederFn> {
    RESOURCES.get().and_then(|r| r.seeder)
}
