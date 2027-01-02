//! `cargo spark ...` CLI — 코드 생성기, 마이그레이션, 시더, 개발 서버.
//! 생성 템플릿은 `stubs/` 폴더에 있으며 컴파일 시 바이너리에 포함된다.

use crate::db::DbPool;
use crate::{
    config::AppConfig,
    core::{App, RouteInfo},
    db::rollback_latest,
    resources,
};
use chrono::Local;
use clap::{Parser, Subcommand};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const STUB_CONTROLLER: &str = include_str!("../stubs/controller.rs.stub");
const STUB_VIEW_INDEX: &str = include_str!("../stubs/view_index.html.stub");
const STUB_MODEL: &str = include_str!("../stubs/model.rs.stub");
const STUB_FILTER: &str = include_str!("../stubs/filter.rs.stub");
const STUB_JOB: &str = include_str!("../stubs/job.rs.stub");
const STUB_SEEDER: &str = include_str!("../stubs/seeder.rs.stub");
#[cfg(feature = "mysql")]
const STUB_MIGRATION_UP: &str = include_str!("../stubs/migration.up.sql.stub");
#[cfg(feature = "postgres")]
const STUB_MIGRATION_UP: &str = include_str!("../stubs/postgres/migration.up.sql.stub");
#[cfg(feature = "sqlite")]
const STUB_MIGRATION_UP: &str = include_str!("../stubs/sqlite/migration.up.sql.stub");
const STUB_MIGRATION_DOWN: &str = include_str!("../stubs/migration.down.sql.stub");
#[cfg(feature = "mysql")]
pub(crate) const STUB_USERS_UP: &str = include_str!("../stubs/auth/users.up.sql.stub");
#[cfg(feature = "postgres")]
pub(crate) const STUB_USERS_UP: &str = include_str!("../stubs/postgres/auth/users.up.sql.stub");
#[cfg(feature = "sqlite")]
pub(crate) const STUB_USERS_UP: &str = include_str!("../stubs/sqlite/auth/users.up.sql.stub");
const STUB_USERS_DOWN: &str = include_str!("../stubs/auth/users.down.sql.stub");
const STUB_USER_MODEL: &str = include_str!("../stubs/auth/user_model.rs.stub");
const STUB_AUTH_FILTER: &str = include_str!("../stubs/auth/auth_filter.rs.stub");
const STUB_AUTH_CONTROLLER: &str = include_str!("../stubs/auth/auth_controller.rs.stub");
const STUB_LOGIN_VIEW: &str = include_str!("../stubs/auth/login.html.stub");
const STUB_REGISTER_VIEW: &str = include_str!("../stubs/auth/register.html.stub");

#[cfg(feature = "mysql")]
const STUB_RESOURCE_UP: &str = include_str!("../stubs/resource/up.sql.stub");
#[cfg(feature = "postgres")]
const STUB_RESOURCE_UP: &str = include_str!("../stubs/postgres/resource/up.sql.stub");
#[cfg(feature = "sqlite")]
const STUB_RESOURCE_UP: &str = include_str!("../stubs/sqlite/resource/up.sql.stub");
const STUB_RESOURCE_MODEL: &str = include_str!("../stubs/resource/model.rs.stub");
const STUB_RESOURCE_CONTROLLER: &str = include_str!("../stubs/resource/controller.rs.stub");
const STUB_RESOURCE_INDEX: &str = include_str!("../stubs/resource/index.html.stub");
const STUB_RESOURCE_SHOW: &str = include_str!("../stubs/resource/show.html.stub");
const STUB_RESOURCE_CREATE: &str = include_str!("../stubs/resource/create.html.stub");
const STUB_RESOURCE_EDIT: &str = include_str!("../stubs/resource/edit.html.stub");

/// 모듈·타입 이름으로 쓰면 생성 코드가 컴파일되지 않는 이름
const RESERVED_NAMES: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
    "become",
    "box",
    "break",
    "const",
    "continue",
    "crate",
    "do",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "final",
    "fn",
    "for",
    "gen",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "macro",
    "match",
    "mod",
    "move",
    "mut",
    "override",
    "priv",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "unsized",
    "use",
    "virtual",
    "where",
    "while",
    "yield",
    // 생성 코드가 가져오는 타입 이름
    "AppError",
    "AppResult",
    "Ctx",
    "DateTime",
    "FromRow",
    "Model",
    "Option",
    "Result",
    "Self",
    "Serialize",
    "StatusCode",
    "String",
    "Utc",
];

#[derive(Parser)]
#[command(
    name = "spark",
    about = "AILeno — CI4 감성의 Rust 경량 웹 프레임워크 CLI"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// 웹 서버 실행 (기본값)
    Serve {
        /// .rs 변경 시 자동 재시작 (cargo-watch 필요)
        #[arg(long, default_value_t = false)]
        watch: bool,
    },
    /// 새 컨트롤러 생성 (예: make:controller Post)
    #[command(name = "make:controller")]
    MakeController { name: String },
    /// 새 모델 생성 (예: make:model Post --table posts)
    #[command(name = "make:model")]
    MakeModel {
        name: String,
        #[arg(long)]
        table: Option<String>,
    },
    /// 새 필터(미들웨어) 생성 (예: make:filter AdminAuth)
    #[command(name = "make:filter")]
    MakeFilter { name: String },
    /// 새 백그라운드 작업(Job) 생성 (예: make:job SendEmail)
    #[command(name = "make:job")]
    MakeJob { name: String },
    /// 새 마이그레이션 SQL 쌍(.up.sql/.down.sql) 생성
    #[command(name = "make:migration")]
    MakeMigration { name: String },
    /// 새 시더 생성 (예: make:seeder PostSeeder)
    #[command(name = "make:seeder")]
    MakeSeeder { name: String },
    /// CRUD 일괄 스캐폴딩: 모델·컨트롤러·뷰·마이그레이션 (예: make:resource Post)
    #[command(name = "make:resource")]
    MakeResource { name: String },
    /// 등록된 라우트와 필터 목록 출력
    Routes,
    /// 로그인/회원가입/인증필터/뷰/마이그레이션 일괄 스캐폴딩
    #[command(name = "make:auth")]
    MakeAuth,
    /// 대기 중인 모든 마이그레이션 실행
    Migrate,
    /// 가장 최근 마이그레이션 1단계 롤백
    #[command(name = "migrate:rollback")]
    MigrateRollback,
    /// 시더 실행 (예: db:seed PostSeeder)
    #[command(name = "db:seed")]
    DbSeed { name: String },
}

pub async fn handle_cli<F, Fut>(build_routes: fn(App, &AppConfig) -> App, start_server: F)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    match Cli::parse().command {
        None | Some(Commands::Serve { watch: false }) => start_server().await,
        Some(Commands::Serve { watch: true }) => serve_watch(),
        Some(Commands::MakeController { name }) => generate_controller(&name),
        Some(Commands::MakeModel { name, table }) => generate_model(&name, table),
        Some(Commands::MakeFilter { name }) => generate_filter(&name),
        Some(Commands::MakeJob { name }) => generate_job(&name),
        Some(Commands::MakeMigration { name }) => {
            generate_migration(&name);
        }
        Some(Commands::MakeSeeder { name }) => generate_seeder(&name),
        Some(Commands::MakeResource { name }) => generate_resource(&name),
        Some(Commands::Routes) => print_routes(build_routes),
        Some(Commands::MakeAuth) => generate_auth_scaffold(),
        Some(Commands::Migrate) => run_migrate().await,
        Some(Commands::MigrateRollback) => run_migrate_rollback().await,
        Some(Commands::DbSeed { name }) => run_db_seed(&name).await,
    }
}

// ───────────────────────────── 유틸 ─────────────────────────────

/// 이 빌드의 DB 전용 마이그레이션 폴더. 없으면 공용 `migrations` 를 쓴다.
#[cfg(feature = "mysql")]
const BACKEND_MIGRATIONS_DIR: &str = "migrations-mysql";
#[cfg(feature = "postgres")]
const BACKEND_MIGRATIONS_DIR: &str = "migrations-postgres";
#[cfg(feature = "sqlite")]
const BACKEND_MIGRATIONS_DIR: &str = "migrations-sqlite";

/// 생성기가 마이그레이션을 쓸 폴더 이름. 여러 DB 를 지원하는 앱은 DB 별 폴더를 따로 두므로
/// (`migrations-postgres` 등) 그 폴더가 있으면 앱이 실제로 읽는 곳에 만든다.
fn migrations_dir(root: &Path) -> &'static str {
    if root.join(BACKEND_MIGRATIONS_DIR).is_dir() {
        BACKEND_MIGRATIONS_DIR
    } else {
        "migrations"
    }
}

/// "UserProfile" → "user_profile"
fn to_snake_case(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else if ch == '-' || ch == ' ' {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    out
}

/// "user_profile" → "UserProfile"
fn to_pascal_case(s: &str) -> String {
    to_snake_case(s)
        .split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect()
}

/// Rust 식별자/파일명으로 안전한 이름인지 검사
fn validate_name(name: &str) -> bool {
    let ok = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if !ok {
        eprintln!("❌ 이름은 영문/숫자/밑줄만 사용할 수 있고 숫자로 시작할 수 없습니다: {name}");
    }
    ok
}

/// 프로젝트 루트에서 실행했는지 확인
fn ensure_project_root() -> bool {
    let ok = Path::new("src/app").is_dir() && Path::new("Cargo.toml").is_file();
    if !ok {
        eprintln!("❌ 프로젝트 루트(Cargo.toml, src/app 존재)에서 실행해주세요.");
    }
    ok
}

fn render(stub: &str, name: &str, snake: &str, table: &str) -> String {
    stub.replace("__NAME__", name)
        .replace("__SNAKE__", snake)
        .replace("__TABLE__", table)
}

/// 새 파일 작성(이미 있으면 거절). 성공 시 true.
fn write_new(path: &str, content: &str) -> bool {
    if Path::new(path).exists() {
        eprintln!("❌ 이미 존재합니다: {path}");
        return false;
    }
    if let Some(parent) = Path::new(path).parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("❌ 폴더 생성 실패 ({}): {e}", parent.display());
            return false;
        }
    }
    match fs::write(path, content) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("❌ 파일 쓰기 실패 ({path}): {e}");
            false
        }
    }
}

/// `mod.rs`에 `pub mod xxx;` 자동 등록
fn register_mod(dir: impl AsRef<Path>, mod_name: &str) {
    let dir = dir.as_ref().display();
    let mod_file = format!("{dir}/mod.rs");
    let decl = format!("pub mod {mod_name};\n");
    let existing = fs::read_to_string(&mod_file).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == decl.trim()) {
        return;
    }
    match OpenOptions::new().create(true).append(true).open(&mod_file) {
        Ok(mut f) => {
            if !existing.is_empty() && !existing.ends_with('\n') {
                let _ = f.write_all(b"\n");
            }
            if let Err(e) = f.write_all(decl.as_bytes()) {
                eprintln!("❌ {mod_file} 쓰기 실패: {e}");
            }
        }
        Err(e) => eprintln!("❌ {mod_file} 열기 실패: {e}"),
    }
}

// ───────────────────────────── 서버 ─────────────────────────────

fn serve_watch() {
    println!("👀 핫 리로드 개발 서버 시작 (src/, Cargo.toml 감시)...");
    let status = Command::new("cargo")
        .args([
            "watch",
            "-w",
            "src",
            "-w",
            "Cargo.toml",
            "-x",
            "run -- serve",
        ])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    if status.is_err() {
        eprintln!("⚠️ 'cargo-watch'가 설치되어 있지 않습니다. 먼저 설치하세요:");
        eprintln!("   cargo install cargo-watch");
    }
}

// ───────────────────────────── 생성기 ─────────────────────────────

fn generate_controller(name: &str) {
    if !validate_name(name) || !ensure_project_root() {
        return;
    }
    let (pascal, snake) = (to_pascal_case(name), to_snake_case(name));
    let path = format!("src/app/controllers/{snake}.rs");
    if !write_new(&path, &render(STUB_CONTROLLER, &pascal, &snake, &snake)) {
        return;
    }
    register_mod("src/app/controllers", &snake);
    println!("✅ 컨트롤러 생성: {path}");

    let view = format!("views/{snake}/index.html");
    if !Path::new(&view).exists() && write_new(&view, STUB_VIEW_INDEX) {
        println!("✅ 뷰 생성: {view}");
    }
    println!("👉 src/main.rs 에 라우트를 등록하세요: .get(\"/{snake}\", app::controllers::{snake}::index)");
}

fn generate_model(name: &str, table: Option<String>) {
    if !validate_name(name) || !ensure_project_root() {
        return;
    }
    let (pascal, snake) = (to_pascal_case(name), to_snake_case(name));
    let table = table.unwrap_or_else(|| format!("{snake}s"));
    if !validate_name(&table) {
        return;
    }
    let path = format!("src/app/models/{snake}.rs");
    if !write_new(&path, &render(STUB_MODEL, &pascal, &snake, &table)) {
        return;
    }
    register_mod("src/app/models", &snake);
    println!("✅ 모델 생성: {path} (테이블: {table})");
}

fn generate_filter(name: &str) {
    if !validate_name(name) || !ensure_project_root() {
        return;
    }
    let (pascal, snake) = (to_pascal_case(name), to_snake_case(name));
    let path = format!("src/app/filters/{snake}.rs");
    if !write_new(&path, &render(STUB_FILTER, &pascal, &snake, &snake)) {
        return;
    }
    register_mod("src/app/filters", &snake);
    println!("✅ 필터 생성: {path}  (바인딩: {pascal}Filter::boxed())");
}

fn generate_job(name: &str) {
    if !validate_name(name) || !ensure_project_root() {
        return;
    }
    let (pascal, snake) = (to_pascal_case(name), to_snake_case(name));
    let path = format!("src/app/jobs/{snake}.rs");
    if !write_new(&path, &render(STUB_JOB, &pascal, &snake, &snake)) {
        return;
    }
    register_mod("src/app/jobs", &snake);
    println!("✅ 작업 생성: {path}  (사용: ctx.dispatch({pascal}Job {{ .. }}).await)");
}

/// 마이그레이션 쌍 생성. 성공 시 (up, down) 경로 반환.
fn generate_migration(name: &str) -> Option<(String, String)> {
    if !validate_name(name) || !ensure_project_root() {
        return None;
    }
    let snake = to_snake_case(name);
    let ts = Local::now().format("%Y%m%d%H%M%S");
    let dir = migrations_dir(Path::new("."));
    let up = format!("{dir}/{ts}_{snake}.up.sql");
    let down = format!("{dir}/{ts}_{snake}.down.sql");
    // `create_posts` → 테이블 `posts` 생성 스텁, 그 외 이름은 빈 SQL 파일(직접 작성)
    let (up_sql, down_sql) = match snake.strip_prefix("create_") {
        Some(table) if !table.is_empty() => (
            render(STUB_MIGRATION_UP, &snake, table, table),
            render(STUB_MIGRATION_DOWN, &snake, table, table),
        ),
        _ => (
            format!("-- Migration UP: {snake}\n"),
            format!("-- Migration DOWN: {snake}\n"),
        ),
    };
    if !write_new(&up, &up_sql) || !write_new(&down, &down_sql) {
        return None;
    }
    println!("✅ 마이그레이션 생성:\n   📄 {up}\n   📄 {down}");
    Some((up, down))
}

fn generate_seeder(name: &str) {
    if !validate_name(name) || !ensure_project_root() {
        return;
    }
    let (pascal, snake) = (to_pascal_case(name), to_snake_case(name));
    let dir = "src/app/database/seeds";
    let path = format!("{dir}/{snake}.rs");
    if !write_new(&path, &render(STUB_SEEDER, &pascal, &snake, &snake)) {
        return;
    }
    // seeds/mod.rs 의 마커에 모듈 선언과 이름 매칭을 자동 삽입 (Pascal/snake 이름 모두 인식)
    let mod_file = format!("{dir}/mod.rs");
    let Ok(existing) = fs::read_to_string(&mod_file) else {
        eprintln!("❌ {mod_file} 을 읽을 수 없습니다.");
        return;
    };
    let pattern = if pascal == snake {
        format!("\"{snake}\"")
    } else {
        format!("\"{pascal}\" | \"{snake}\"")
    };
    let updated = existing
        .replace("// [MODULES]", &format!("pub mod {snake};\n// [MODULES]"))
        .replace(
            "// [MATCHES]",
            &format!("{pattern} => {snake}::run(db).await,\n        // [MATCHES]"),
        );
    if let Err(e) = fs::write(&mod_file, updated) {
        eprintln!("❌ {mod_file} 갱신 실패: {e}");
        return;
    }
    println!("✅ 시더 생성: {path}  (실행: cargo spark db:seed {pascal})");
}

/// `root` 아래에 CRUD 파일 일괄 생성. 성공 시 만든 파일의 상대 경로 목록.
/// 하나라도 이미 있으면 아무것도 만들지 않는다(덮어쓰기·부분 생성 방지).
fn scaffold_resource(root: &Path, name: &str, ts: &str) -> Result<Vec<String>, String> {
    let (pascal, snake) = (to_pascal_case(name), to_snake_case(name));
    if !validate_name(name)
        || !pascal.starts_with(|c: char| c.is_ascii_alphabetic())
        || RESERVED_NAMES.contains(&snake.as_str())
        || RESERVED_NAMES.contains(&pascal.as_str())
    {
        return Err(format!("리소스 이름으로 쓸 수 없습니다: {name:?}"));
    }
    let table = format!("{snake}s");

    // 같은 테이블을 만드는 마이그레이션이 이미 있으면(타임스탬프 무관) 중단
    let dir = migrations_dir(root);
    let suffix = format!("_create_{table}.up.sql");
    if let Ok(entries) = fs::read_dir(root.join(dir)) {
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if file.ends_with(&suffix) {
                return Err(format!("이미 존재합니다: {dir}/{file}"));
            }
        }
    }

    let migration = format!("{dir}/{ts}_create_{table}");
    let files = [
        (format!("{migration}.up.sql"), STUB_RESOURCE_UP),
        (format!("{migration}.down.sql"), STUB_MIGRATION_DOWN),
        (format!("src/app/models/{snake}.rs"), STUB_RESOURCE_MODEL),
        (
            format!("src/app/controllers/{snake}.rs"),
            STUB_RESOURCE_CONTROLLER,
        ),
        (format!("views/{snake}/index.html"), STUB_RESOURCE_INDEX),
        (format!("views/{snake}/show.html"), STUB_RESOURCE_SHOW),
        (format!("views/{snake}/create.html"), STUB_RESOURCE_CREATE),
        (format!("views/{snake}/edit.html"), STUB_RESOURCE_EDIT),
    ];
    if let Some((existing, _)) = files.iter().find(|(p, _)| root.join(p).exists()) {
        return Err(format!("이미 존재합니다: {existing}"));
    }

    let mut created = Vec::new();
    for (path, stub) in files {
        // down 스텁은 __SNAKE__ 자리에 테이블명을 쓴다
        let sql_name = if path.ends_with(".sql") {
            &table
        } else {
            &snake
        };
        let content = render(stub, &pascal, sql_name, &table);
        if !write_new(&root.join(&path).to_string_lossy(), &content) {
            return Err(format!("파일 생성 실패: {path}"));
        }
        created.push(path);
    }
    register_mod(root.join("src/app/models"), &snake);
    register_mod(root.join("src/app/controllers"), &snake);
    Ok(created)
}

/// `src/main.rs`의 `routes()`에 붙여 넣을 라우트 코드.
/// 읽기(index·show)는 공개, 쓰기는 `AuthFilter` 그룹. `AuthFilter`가 없으면
/// 컴파일이 실패하므로 쓰기 라우트가 모르는 사이에 공개되지 않는다.
fn resource_routes(snake: &str, table: &str) -> String {
    let action = |name: &str| format!("app::controllers::{snake}::{name}");
    let mut out = format!(
        "            .get(\"/{table}\", {})\n            .get(\"/{table}/{{id}}\", {})\n",
        action("index"),
        action("show"),
    );
    out.push_str(&format!(
        "            .group(\"/{table}\", &[app::filters::auth::AuthFilter::boxed()], |g| {{\n                g"
    ));
    let writes = [
        ("get", "/create", "create"),
        ("post", "/store", "store"),
        ("get", "/{id}/edit", "edit"),
        ("post", "/{id}/update", "update"),
        ("post", "/{id}/delete", "delete"),
    ]
    .map(|(method, path, name)| format!(".{method}(\"{path}\", {})", action(name)));
    out.push_str(&writes.join("\n                    "));
    out.push_str("\n            })\n");
    out
}

fn generate_resource(name: &str) {
    if !ensure_project_root() {
        return;
    }
    let ts = Local::now().format("%Y%m%d%H%M%S").to_string();
    let created = match scaffold_resource(Path::new("."), name, &ts) {
        Ok(created) => created,
        Err(e) => {
            eprintln!("❌ {e}");
            return;
        }
    };
    let snake = to_snake_case(name);
    println!("✅ 리소스 생성:");
    for path in created {
        println!("   📄 {path}");
    }
    println!("\n👉 다음 단계:");
    println!("   1. cargo spark migrate");
    println!("   2. src/main.rs 의 routes() 에 라우트 등록:\n");
    println!("{}", resource_routes(&snake, &format!("{snake}s")));
    println!("   🔒 쓰기 라우트(create·store·edit·update·delete)는 로그인이 필요합니다.");
    println!("      수정·삭제는 작성자(user_id)만 가능합니다.");
    if !Path::new("src/app/filters/auth.rs").exists() {
        println!("   ⚠️ AuthFilter 가 없습니다. `cargo spark make:auth` 를 먼저 실행하고");
        println!("      로그인 라우트까지 등록해야 위 코드가 컴파일·동작합니다.");
    }
}

/// 로그아웃은 POST 로만 받으므로 링크 대신 뷰에 넣을 폼을 안내한다.
const LOGOUT_FORM: &str = r#"<form method="POST" action="/logout">{{ csrf_field() | safe }}<button type="submit">로그아웃</button></form>"#;

fn generate_auth_scaffold() {
    if !ensure_project_root() {
        return;
    }
    println!("🔐 인증(Auth) 스타터 킷을 생성합니다...\n");
    let ts = Local::now().format("%Y%m%d%H%M%S");
    let dir = migrations_dir(Path::new("."));
    let up = format!("{dir}/{ts}_create_users.up.sql");
    let down = format!("{dir}/{ts}_create_users.down.sql");

    let files: [(&str, &str); 7] = [
        (&up, STUB_USERS_UP),
        (&down, STUB_USERS_DOWN),
        ("src/app/models/user.rs", STUB_USER_MODEL),
        ("src/app/filters/auth.rs", STUB_AUTH_FILTER),
        ("src/app/controllers/auth.rs", STUB_AUTH_CONTROLLER),
        ("views/auth/login.html", STUB_LOGIN_VIEW),
        ("views/auth/register.html", STUB_REGISTER_VIEW),
    ];
    // 하나라도 이미 있으면 아무것도 만들지 않는다(부분 생성 방지)
    if let Some((existing, _)) = files.iter().find(|(p, _)| Path::new(p).exists()) {
        eprintln!("❌ 이미 존재하는 파일이 있어 중단합니다: {existing}");
        return;
    }
    for (path, content) in files {
        if !write_new(path, content) {
            return;
        }
        println!("   📄 {path}");
    }
    register_mod("src/app/models", "user");
    register_mod("src/app/filters", "auth");
    register_mod("src/app/controllers", "auth");

    println!("\n👉 다음 단계:");
    println!("   1. cargo spark migrate");
    println!("   2. src/main.rs 에 라우트 등록:");
    println!("      .get(\"/login\", app::controllers::auth::login_form)");
    println!("      .post(\"/login\", app::controllers::auth::login_process)");
    println!("      .get(\"/register\", app::controllers::auth::register_form)");
    println!("      .post(\"/register\", app::controllers::auth::register_process)");
    println!("      .post(\"/logout\", app::controllers::auth::logout)");
    println!("   3. 보호할 라우트: .group(\"/admin\", &[AuthFilter::boxed()], |g| ...)");
    println!("   4. 뷰에 로그아웃 버튼 추가:");
    println!("      {LOGOUT_FORM}");
}

// ───────────────────────────── 라우트 목록 ─────────────────────────────

fn format_routes(routes: &[RouteInfo]) -> String {
    let width = |header: &str, len: fn(&RouteInfo) -> usize| {
        routes.iter().map(len).fold(header.len(), usize::max)
    };
    let method = width("METHOD", |r| r.method.len());
    let path = width("PATH", |r| r.path.len());
    let mut out = format!("{:method$}  {:path$}  FILTERS\n", "METHOD", "PATH");
    for r in routes {
        let filters = if r.filters.is_empty() {
            "-".to_string()
        } else {
            r.filters.join(", ")
        };
        out.push_str(&format!(
            "{:method$}  {:path$}  {filters}\n",
            r.method, r.path
        ));
    }
    out
}

/// 서버와 같은 `routes()`로 앱을 구성해 목록만 출력한다. DB에는 접속하지 않는다.
fn print_routes(build_routes: fn(App, &AppConfig) -> App) {
    let config = AppConfig::init();
    match DbPool::connect_lazy(&crate::dialect::dummy_url("routes_listing_only")) {
        Ok(db) => {
            let app = build_routes(App::with_pool(config, db), config);
            print!("{}", format_routes(&app.route_list()));
        }
        Err(e) => eprintln!("❌ 라우트 목록 구성 실패: {e}"),
    }
}

// ───────────────────────────── DB 명령 ─────────────────────────────

/// CLI 명령은 한 번에 하나씩 실행하므로 연결이 많이 필요하지 않다.
const DB_COMMAND_CONNECTIONS: u32 = 2;

async fn connect_db() -> Option<DbPool> {
    let url = AppConfig::init().require_database_url();
    match crate::db::connect(url, DB_COMMAND_CONNECTIONS).await {
        Ok(pool) => Some(pool),
        Err(e) => {
            eprintln!("❌ DB 연결 실패: {e}");
            // 스크립트(배포·설치)가 실패를 알 수 있도록 비정상 종료한다
            std::process::exit(1);
        }
    }
}

async fn run_migrate() {
    let Some(db) = connect_db().await else { return };
    println!("🔄 마이그레이션 실행 중...");
    match resources::migrator().run(&db).await {
        Ok(()) => println!("✅ 모든 마이그레이션이 최신 상태입니다."),
        Err(e) => {
            eprintln!("❌ 마이그레이션 실패: {e}");
            std::process::exit(1);
        }
    }
}

/// 가장 최근 적용된 마이그레이션 1개만 되돌린다.
async fn run_migrate_rollback() {
    let Some(db) = connect_db().await else { return };
    match rollback_latest(&db, resources::migrator()).await {
        Ok(Some(latest)) => println!("✅ 마이그레이션 {latest} 롤백 완료."),
        Ok(None) => println!("ℹ️ 롤백할 마이그레이션이 없습니다."),
        Err(e) => eprintln!("❌ 롤백 실패 (먼저 migrate 실행 필요): {e}"),
    }
}

async fn run_db_seed(name: &str) {
    let Some(db) = connect_db().await else { return };
    println!("🌱 시더 실행 중: {name}...");
    let Some(seeder) = resources::seeder() else {
        eprintln!("❌ 시더가 등록되지 않았습니다 (resources::register 의 seeder).");
        std::process::exit(1);
    };
    match seeder(name, &db).await {
        Ok(()) => println!("✅ 시딩 완료!"),
        Err(e) => {
            eprintln!("❌ 시딩 실패: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_conversion() {
        assert_eq!(to_snake_case("UserProfile"), "user_profile");
        assert_eq!(to_snake_case("PostSeeder"), "post_seeder");
        assert_eq!(to_pascal_case("post_seeder"), "PostSeeder");
        assert_eq!(to_pascal_case("Post"), "Post");
    }

    #[test]
    fn name_validation() {
        assert!(validate_name("Post"));
        assert!(!validate_name("../etc"));
        assert!(!validate_name("1abc"));
    }

    /// 생성기가 요구하는 최소 프로젝트 뼈대
    fn fake_project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["src/app/models", "src/app/controllers", "migrations"] {
            fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        dir
    }

    fn read(root: &Path, path: &str) -> String {
        fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    const TS: &str = "20260101000000";

    #[test]
    fn resource_scaffold_creates_every_file() {
        let dir = fake_project();
        let root = dir.path();
        let created = scaffold_resource(root, "BlogPost", TS).unwrap();
        let expected = [
            "migrations/20260101000000_create_blog_posts.up.sql",
            "migrations/20260101000000_create_blog_posts.down.sql",
            "src/app/models/blog_post.rs",
            "src/app/controllers/blog_post.rs",
            "views/blog_post/index.html",
            "views/blog_post/show.html",
            "views/blog_post/create.html",
            "views/blog_post/edit.html",
        ];
        assert_eq!(created, expected);
        for path in expected {
            let body = read(root, path);
            for marker in ["__NAME__", "__SNAKE__", "__TABLE__"] {
                assert!(!body.contains(marker), "{path}: 치환 안 된 {marker}");
            }
        }
        assert_eq!(read(root, "src/app/models/mod.rs"), "pub mod blog_post;\n");
        assert_eq!(
            read(root, "src/app/controllers/mod.rs"),
            "pub mod blog_post;\n"
        );

        let controller = read(root, "src/app/controllers/blog_post.rs");
        for action in [
            "index", "show", "create", "store", "edit", "update", "delete",
        ] {
            assert!(
                controller.contains(&format!("pub async fn {action}(ctx: Ctx)")),
                "{action}"
            );
        }
        for form in [
            "views/blog_post/create.html",
            "views/blog_post/edit.html",
            "views/blog_post/show.html",
        ] {
            assert!(
                read(root, form).contains("{{ csrf_field() | safe }}"),
                "{form}"
            );
        }
        assert!(read(root, expected[0]).contains("CREATE TABLE IF NOT EXISTS blog_posts"));
    }

    #[test]
    fn resource_scaffold_restricts_writes_to_the_owner() {
        let dir = fake_project();
        let root = dir.path();
        scaffold_resource(root, "Post", TS).unwrap();

        let up = read(root, "migrations/20260101000000_create_posts.up.sql");
        assert!(up.contains("user_id BIGINT NOT NULL"), "{up}");
        assert!(read(root, "src/app/models/post.rs").contains("pub user_id: i64"));

        let controller = read(root, "src/app/controllers/post.rs");
        let body = |action: &str| {
            let start = controller
                .find(&format!("pub async fn {action}(ctx: Ctx)"))
                .unwrap_or_else(|| panic!("{action}"));
            let rest = &controller[start..];
            &rest[..rest.find("\n}\n").unwrap()]
        };
        for action in ["edit", "update", "delete"] {
            assert!(body(action).contains("owned_item(&ctx)"), "{action}");
        }
        assert!(body("store").contains(r#"("user_id", &user_id)"#));
        assert!(read(root, "views/post/show.html").contains("{% if is_owner %}"));
    }

    #[test]
    fn resource_scaffold_never_overwrites() {
        for existing in [
            "src/app/models/post.rs",
            "src/app/controllers/post.rs",
            "views/post/edit.html",
            "migrations/20250101000000_create_posts.up.sql",
        ] {
            let dir = fake_project();
            let path = dir.path().join(existing);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "keep").unwrap();

            let err = scaffold_resource(dir.path(), "Post", TS).unwrap_err();
            assert!(err.contains(existing), "{err}");
            assert_eq!(read(dir.path(), existing), "keep");
            // 부분 생성도 없어야 한다
            assert!(
                !dir.path().join("src/app/models/mod.rs").exists(),
                "{existing}"
            );
            assert!(
                !dir.path().join("views/post/index.html").exists(),
                "{existing}"
            );
        }
    }

    #[test]
    fn resource_scaffold_rejects_names_that_would_not_compile() {
        let dir = fake_project();
        for bad in [
            "", "../x", "1a", "_", "_1", "type", "Self", "match", "mod", "Ctx", "Model",
        ] {
            assert!(scaffold_resource(dir.path(), bad, TS).is_err(), "{bad:?}");
        }
        assert_eq!(
            fs::read_dir(dir.path().join("migrations")).unwrap().count(),
            0
        );
    }

    #[test]
    fn route_snippet_protects_write_actions() {
        let snippet = resource_routes("post", "posts");
        let (public, protected) = snippet
            .split_once(r#".group("/posts", &[app::filters::auth::AuthFilter::boxed()], |g| {"#)
            .expect("AuthFilter 그룹");
        for line in [
            r#".get("/posts", app::controllers::post::index)"#,
            r#".get("/posts/{id}", app::controllers::post::show)"#,
        ] {
            assert!(public.contains(line), "{line}");
        }
        for line in [
            r#".get("/create", app::controllers::post::create)"#,
            r#".post("/store", app::controllers::post::store)"#,
            r#".get("/{id}/edit", app::controllers::post::edit)"#,
            r#".post("/{id}/update", app::controllers::post::update)"#,
            r#".post("/{id}/delete", app::controllers::post::delete)"#,
        ] {
            assert!(protected.contains(line), "{line}");
            assert!(!public.contains(line), "{line}");
        }
    }

    /// 경로 문법이 틀리면 컴파일은 되고 부팅 때 panic 하므로 실제 라우터에 등록해 본다.
    #[tokio::test]
    async fn route_snippet_paths_register_and_match() {
        use axum::{routing::any, Router};
        use tower::ServiceExt;

        let snippet = resource_routes("post", "posts");
        let (public, group) = snippet.split_once(".group(").expect("그룹");
        let router = |code: &str| {
            code.lines()
                .filter(|l| l.contains("app::controllers::"))
                .map(|l| l.split('"').nth(1).expect("경로"))
                .fold(Router::new(), |r, path| r.route(path, any(|| async {})))
        };
        let app = router(public).nest("/posts", router(group));
        for uri in [
            "/posts",
            "/posts/7",
            "/posts/create",
            "/posts/store",
            "/posts/7/edit",
            "/posts/7/update",
            "/posts/7/delete",
        ] {
            let req = axum::http::Request::get(uri)
                .body(axum::body::Body::empty())
                .unwrap();
            let status = app.clone().oneshot(req).await.unwrap().status();
            assert_eq!(status, axum::http::StatusCode::OK, "{uri}");
        }
    }

    #[test]
    fn route_table_is_aligned() {
        let routes = [
            RouteInfo {
                method: "GET",
                path: "/".into(),
                filters: vec![],
            },
            RouteInfo {
                method: "DELETE",
                path: "/posts/{id}".into(),
                filters: vec!["A", "B"],
            },
        ];
        assert_eq!(
            format_routes(&routes),
            "METHOD  PATH         FILTERS\nGET     /            -\nDELETE  /posts/{id}  A, B\n"
        );
    }

    #[test]
    fn migrations_go_to_the_backend_folder_when_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(migrations_dir(dir.path()), "migrations");
        fs::create_dir(dir.path().join(BACKEND_MIGRATIONS_DIR)).unwrap();
        assert_eq!(migrations_dir(dir.path()), BACKEND_MIGRATIONS_DIR);
    }
}
