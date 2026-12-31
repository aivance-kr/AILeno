//! 앱 통합 테스트 키트 (`testing` feature).
//!
//! - [`TestClient`]: 라우터를 메모리에서 직접 호출하는 HTTP 클라이언트. 쿠키 유지, CSRF 토큰 자동
//!   추출/전송, 폼·multipart·JSON 요청, 리다이렉트 추적 옵션을 제공한다.
//! - [`TestDb`]: 테스트마다 별도 스키마를 만들어 마이그레이션을 적용하고, 끝나면 삭제한다.
//!
//! 운영 바이너리에 들어가지 않도록 앱의 `[dev-dependencies]` 에서만 켠다.
//!
//! ```toml
//! [dev-dependencies]
//! aileno = { version = "0.4", default-features = false, features = ["testing"] }
//! ```
//!
//! # 예제
//!
//! 앱의 `routes()` 결과를 포트 없이 호출한다. 마이그레이션과 내장 뷰를 쓰려면 [`test_db`] 보다 먼저
//! 앱의 `resources::register()` 를 호출한다.
//!
//! ```no_run
//! use aileno::{
//!     config::AppConfig,
//!     core::{App, AppResult, Ctx, Filter},
//!     csrf::CsrfFilter,
//!     testing::{test_db, TestClient},
//! };
//!
//! # async fn login_form(ctx: Ctx) -> AppResult { ctx.redirect("/") }
//! # async fn login(ctx: Ctx) -> AppResult { ctx.redirect("/posts") }
//! # async fn store(ctx: Ctx) -> AppResult { ctx.redirect("/posts") }
//! // 앱의 src/main.rs 에 있는 함수
//! fn routes(app: App, _config: &AppConfig) -> App {
//!     app.global_filter(CsrfFilter::boxed())
//!         .get("/login", login_form)
//!         .post("/login", login)
//!         .post("/posts/store", store)
//! }
//!
//! // 실제 테스트에는 #[tokio::test] 를 붙인다
//! async fn login_then_write() {
//!     // TEST_DATABASE_URL 이 없으면 건너뛴다(SQLite 는 항상 실행)
//!     let Some(db) = test_db().await else { return };
//!     let config = AppConfig::get();
//!     let app = routes(App::with_pool(config, db.pool.clone()), config);
//!     // CSRF 토큰은 csrf_field() 를 렌더링하는 /login 에서 읽어 자동으로 붙인다
//!     let mut client = TestClient::new(app.into_router()).csrf_source("/login");
//!
//!     // 세션 쿠키는 다음 요청에도 유지된다
//!     let res = client.post_form("/login", &[("password", "secret123")]).await;
//!     assert_eq!(res.location(), Some("/posts"));
//!
//!     // 토큰이 없으면 403
//!     let res = client.post_form_no_csrf("/posts/store", &[("title", "글")]).await;
//!     assert_eq!(res.status.as_u16(), 403);
//!
//!     // 기본은 리다이렉트를 따라가지 않는다. 켜면 도착한 화면을 돌려준다
//!     client.follow_redirects(true);
//!     let res = client.post_form("/posts/store", &[("title", "글")]).await;
//!     assert_eq!(res.status.as_u16(), 200);
//! }
//! ```
//!
//! # 테스트 DB
//!
//! 테스트 DB는 `TEST_DATABASE_URL`로만 지정한다. 운영 DB 보호를 위해 DB 이름이 `_test`로 끝나지
//! 않으면 즉시 패닉하며, `DATABASE_URL`로는 절대 대체하지 않는다.
//! SQLite 빌드는 서버가 필요 없어 테스트마다 임시 폴더에 DB 파일을 만들고, 이 변수를 읽지 않는다.

use crate::db::DbPool;
use axum::{
    body::{to_bytes, Body, Bytes},
    http::{header, HeaderMap, HeaderName, Method, Request, StatusCode},
    Router,
};
#[cfg(feature = "mysql")]
use sqlx::mysql::MySqlConnectOptions as ConnectOptions;
#[cfg(feature = "postgres")]
use sqlx::postgres::PgConnectOptions as ConnectOptions;
use sqlx::AssertSqlSafe;
#[cfg(not(feature = "sqlite"))]
use std::str::FromStr;
use std::{cell::RefCell, collections::BTreeMap};
use tower::ServiceExt;
use uuid::Uuid;

const MAX_REDIRECTS: usize = 10;
const CSRF_INPUT_MARKER: &str = "name=\"_csrf_token\" value=\"";

// ───────────────────────────── 테스트 DB ─────────────────────────────

/// 격리된 테스트 스키마. `Drop` 은 삭제를 예약만 하고, 실제 삭제는 테스트 런타임이 사라진 뒤
/// (테스트 스레드가 끝날 때 또는 같은 스레드의 다음 [`test_db`] 호출 때) 실행한다.
/// 패닉으로 끝난 테스트도 정리된다.
///
/// 예약은 drop 한 스레드에 묶인다. 블로킹 풀이나 다른 스레드에서 drop 하면 그 스레드가 끝날
/// 때까지 스키마가 남으므로 테스트 스레드에서 drop 해야 한다.
pub struct TestDb {
    /// 임시 스키마에 연결된 풀. `App::with_pool` 에 복제해 넘긴다.
    pub pool: DbPool,
    #[cfg(not(feature = "sqlite"))]
    base_options: ConnectOptions,
    /// 스키마 이름. SQLite 는 DB 파일 경로.
    schema: String,
}

/// 테스트 DB를 쓸 수 없는 환경이면 `None`을 돌려준다.
/// `TEST_DATABASE_URL`이 없을 때 로컬에서는 건너뛰고, CI(`CI` 환경변수)에서는 실패로 처리한다.
/// SQLite 는 항상 `Some` 이다.
pub async fn test_db() -> Option<TestDb> {
    // `--test-threads=1` 처럼 한 스레드가 여러 테스트를 돌리면 앞 테스트의 예약이 남아 있다.
    flush_pending_drops().await;
    #[cfg(feature = "sqlite")]
    {
        Some(TestDb::create().await)
    }
    #[cfg(not(feature = "sqlite"))]
    server_test_db().await
}

#[cfg(not(feature = "sqlite"))]
async fn server_test_db() -> Option<TestDb> {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        assert!(
            std::env::var("CI").is_err(),
            "CI에서는 TEST_DATABASE_URL이 필요합니다."
        );
        eprintln!("⏭️  TEST_DATABASE_URL 미설정 → DB 통합 테스트 건너뜀");
        return None;
    };
    Some(TestDb::create(&url).await)
}

/// `TEST_DATABASE_URL`의 DB 이름이 `_test`로 끝나는지 확인한다(운영 DB 오사용 방지).
pub(crate) fn assert_test_database_name(db_name: &str) {
    assert!(
        db_name.ends_with("_test"),
        "TEST_DATABASE_URL의 DB 이름은 '_test'로 끝나야 합니다(운영 DB 보호): '{db_name}'"
    );
}

impl TestDb {
    #[cfg(feature = "sqlite")]
    async fn create() -> Self {
        let file = format!("aileno_test_{}.db", Uuid::new_v4().simple());
        let path = std::env::temp_dir().join(file);
        let schema = path.to_str().expect("임시 폴더 경로가 UTF-8 이 아닙니다");
        // 앱과 같은 연결 설정(WAL 등)으로 테스트한다
        let pool = crate::db::connect(&format!("sqlite://{schema}"), 10)
            .await
            .expect("테스트 DB 파일 생성 실패");
        crate::resources::migrator()
            .run(&pool)
            .await
            .expect("테스트 DB 마이그레이션 실패");
        Self {
            pool,
            schema: schema.to_string(),
        }
    }

    #[cfg(not(feature = "sqlite"))]
    async fn create(url: &str) -> Self {
        let options = ConnectOptions::from_str(url).expect("TEST_DATABASE_URL 형식 오류");
        let base_name = options
            .get_database()
            .expect("TEST_DATABASE_URL에 DB 이름이 필요합니다.")
            .to_string();
        assert_test_database_name(&base_name);

        let schema = format!("{base_name}_{}", &Uuid::new_v4().simple().to_string()[..12]);
        let admin = DbPool::connect_with(options.clone())
            .await
            .expect("테스트 DB 접속 실패");
        // 스키마명은 검증된 기본 이름 + UUID 로 만든다(테스트 전용).
        sqlx::query(AssertSqlSafe(create_database_sql(&schema)))
            .execute(&admin)
            .await
            .expect("테스트 스키마 생성 실패");
        admin.close().await;

        let pool = DbPool::connect_with(options.clone().database(&schema))
            .await
            .expect("테스트 스키마 접속 실패");
        crate::resources::migrator()
            .run(&pool)
            .await
            .expect("테스트 스키마 마이그레이션 실패");

        Self {
            pool,
            base_options: options,
            schema,
        }
    }

    pub(crate) fn schema(&self) -> &str {
        &self.schema
    }

    /// 세미콜론으로 구분된 DDL/DML을 순서대로 실행한다(테스트 전용 테이블 준비용).
    pub async fn exec_script(&self, sql: &str) {
        for stmt in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            // 테스트 코드가 직접 쓴 SQL 만 들어온다.
            sqlx::query(AssertSqlSafe(stmt))
                .execute(&self.pool)
                .await
                .unwrap_or_else(|e| panic!("테스트 SQL 실패: {e}\n{stmt}"));
        }
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let pending = PendingDrop {
            #[cfg(not(feature = "sqlite"))]
            options: self.base_options.clone(),
            schema: self.schema.clone(),
        };
        // 스레드 로컬이 이미 파괴 중이면 예약할 곳이 없다. 여기서 패닉하면 프로세스가 중단된다.
        if PENDING_DROPS
            .try_with(|drops| drops.borrow_mut().0.push(pending))
            .is_err()
        {
            eprintln!(
                "⚠️  테스트 스키마 '{}' 삭제를 예약하지 못했습니다",
                self.schema
            );
        }
    }
}

/// 삭제를 기다리는 임시 스키마.
struct PendingDrop {
    #[cfg(not(feature = "sqlite"))]
    options: ConnectOptions,
    schema: String,
}

/// 이 스레드에서 drop 된 [`TestDb`] 의 삭제 예약 목록. 스레드가 끝날 때 남은 스키마를 지운다.
///
/// drop 하는 자리에서 바로 지우면 테스트 런타임이 막혀, 백그라운드 태스크가 인증 도중이던 연결을
/// 닫지 못한다. PostgreSQL 의 `DROP DATABASE` 는 모든 백엔드의 응답을 기다리므로 그런 연결 하나가
/// 병렬로 도는 삭제를 전부 `authentication_timeout`(기본 60초)까지 막는다.
struct PendingDrops(Vec<PendingDrop>);

thread_local! {
    static PENDING_DROPS: RefCell<PendingDrops> = const { RefCell::new(PendingDrops(Vec::new())) };
}

impl Drop for PendingDrops {
    /// 스레드 로컬 소멸자에서 실행되므로 패닉하지 않아야 한다(패닉하면 프로세스가 중단된다).
    fn drop(&mut self) {
        let drops = std::mem::take(&mut self.0);
        if drops.is_empty() {
            return;
        }
        // 파괴 중인 스레드에서는 tokio 의 스레드 로컬을 쓸 수 없어 새 스레드·런타임에서 지운다.
        // 마지막 테스트의 삭제가 프로세스 종료와 경합하지 않도록 끝날 때까지 기다린다.
        let worker = std::thread::Builder::new().spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(drop_schemas(drops)),
                Err(e) => eprintln!("⚠️  테스트 스키마 삭제용 런타임 생성 실패: {e}"),
            }
        });
        match worker {
            Ok(handle) => {
                let _ = handle.join();
            }
            Err(e) => eprintln!("⚠️  테스트 스키마 삭제용 스레드 생성 실패: {e}"),
        }
    }
}

/// 이 스레드에 예약된 삭제를 지금 실행한다. 목록을 먼저 비워 같은 스키마를 두 번 지우지 않는다.
async fn flush_pending_drops() {
    let drops = PENDING_DROPS
        .try_with(|drops| std::mem::take(&mut drops.borrow_mut().0))
        .unwrap_or_default();
    drop_schemas(drops).await;
}

/// 예약된 DB 파일과 WAL 보조 파일을 지운다.
#[cfg(feature = "sqlite")]
async fn drop_schemas(drops: Vec<PendingDrop>) {
    for PendingDrop { schema } in drops {
        for suffix in ["", "-wal", "-shm"] {
            let file = format!("{schema}{suffix}");
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    eprintln!("⚠️  테스트 DB 파일 '{file}' 삭제 실패: {e}");
                }
                _ => {}
            }
        }
    }
}

/// 예약된 스키마를 차례로 지운다. 하나가 실패해도 나머지는 계속 지운다.
#[cfg(not(feature = "sqlite"))]
async fn drop_schemas(drops: Vec<PendingDrop>) {
    for PendingDrop { options, schema } in drops {
        match DbPool::connect_with(options).await {
            Ok(admin) => {
                drop_schema(&admin, &schema).await;
                admin.close().await;
            }
            Err(e) => eprintln!("⚠️  테스트 스키마 '{schema}' 삭제용 접속 실패: {e}"),
        }
    }
}

#[cfg(feature = "mysql")]
fn create_database_sql(schema: &str) -> String {
    format!("CREATE DATABASE `{schema}` CHARACTER SET utf8mb4")
}

#[cfg(feature = "postgres")]
fn create_database_sql(schema: &str) -> String {
    format!("CREATE DATABASE \"{schema}\"")
}

/// 임시 스키마를 삭제한다.
///
/// 보통은 테스트 런타임이 사라져 연결이 모두 닫힌 뒤에 호출된다. 그래도 남은 연결이 락을 쥐면
/// `DROP DATABASE`가 끝없이 기다리므로 안전망으로 먼저 서버에서 끊고, 그래도 막히면 스키마를
/// 남기고 포기한다.
#[cfg(feature = "mysql")]
async fn drop_schema(admin: &DbPool, schema: &str) {
    // 세션 변수와 DROP이 같은 연결에서 실행되어야 한다.
    let Ok(mut conn) = admin.acquire().await else {
        return;
    };
    let ids: Vec<u64> =
        sqlx::query_scalar("SELECT id FROM information_schema.processlist WHERE db = ?")
            .bind(schema)
            .fetch_all(&mut *conn)
            .await
            .unwrap_or_default();
    for id in ids {
        // 그 사이에 이미 끝난 연결이면 실패해도 된다.
        let _ = sqlx::query(AssertSqlSafe(format!("KILL {id}")))
            .execute(&mut *conn)
            .await;
    }
    let _ = sqlx::query("SET SESSION lock_wait_timeout = 5")
        .execute(&mut *conn)
        .await;
    if let Err(e) = sqlx::query(AssertSqlSafe(format!("DROP DATABASE IF EXISTS `{schema}`")))
        .execute(&mut *conn)
        .await
    {
        eprintln!("⚠️  테스트 스키마 '{schema}' 삭제 실패: {e}");
    }
}

#[cfg(feature = "postgres")]
async fn drop_schema(admin: &DbPool, schema: &str) {
    let Ok(mut conn) = admin.acquire().await else {
        return;
    };
    // 남은 연결을 서버에서 끊는다(자기 연결은 제외). 이미 끝난 연결이면 실패해도 된다.
    let _ = sqlx::query(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE datname = $1 AND pid <> pg_backend_pid()",
    )
    .bind(schema)
    .execute(&mut *conn)
    .await;
    if let Err(e) = sqlx::query(AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS \"{schema}\""
    )))
    .execute(&mut *conn)
    .await
    {
        eprintln!("⚠️  테스트 스키마 '{schema}' 삭제 실패: {e}");
    }
}

// ───────────────────────────── 응답 ─────────────────────────────

/// 본문까지 모두 읽은 응답.
#[derive(Debug)]
#[non_exhaustive]
pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl TestResponse {
    /// 본문 문자열(UTF-8 이 아닌 바이트는 대체 문자로 바꾼다)
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// JSON 본문. JSON 이 아니면 패닉한다.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("JSON 응답이 아닙니다: {e}\n{}", self.text()))
    }

    /// 응답 헤더 값(없거나 ASCII 문자열이 아니면 `None`)
    pub fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// `Location` 헤더(리다이렉트 대상)
    pub fn location(&self) -> Option<&str> {
        self.header(header::LOCATION)
    }

    /// 3xx 이고 `Location` 이 있으면 `true`
    pub fn is_redirect(&self) -> bool {
        self.status.is_redirection() && self.location().is_some()
    }
}

// ───────────────────────────── 클라이언트 ─────────────────────────────

/// 멀티파트 파일 파트
pub struct FilePart<'a> {
    pub field: &'a str,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

/// 라우터를 포트 없이 호출하는 클라이언트. 브라우저처럼 쿠키와 직전 페이지(Referer)를 유지한다.
pub struct TestClient {
    router: Router,
    cookies: BTreeMap<String, String>,
    follow_redirects: bool,
    csrf_source: String,
    bearer: Option<String>,
    last_get: Option<String>,
    peer: Option<std::net::SocketAddr>,
}

impl TestClient {
    /// `App::into_router()` 결과로 만든다.
    pub fn new(router: Router) -> Self {
        Self {
            router,
            cookies: BTreeMap::new(),
            follow_redirects: false,
            csrf_source: "/".to_string(),
            bearer: None,
            last_get: None,
            peer: None,
        }
    }

    /// 이후 요청의 소켓 주소(ConnectInfo)를 지정한다. IP 기반 제한 테스트용.
    pub fn peer(&mut self, addr: &str) -> &mut Self {
        self.peer = Some(addr.parse().expect("peer 주소 형식 오류"));
        self
    }

    /// 리다이렉트(3xx)를 자동으로 따라간다(최대 10회, 항상 GET). 기본은 꺼짐 → `Location` 검증 가능.
    pub fn follow_redirects(&mut self, follow: bool) -> &mut Self {
        self.follow_redirects = follow;
        self
    }

    /// CSRF 토큰을 읽어 올 GET 경로(`csrf_field()`가 렌더링되는 페이지). 기본 `/`.
    pub fn csrf_source(mut self, path: &str) -> Self {
        self.csrf_source = path.to_string();
        self
    }

    /// 이후 모든 요청에 `Authorization: Bearer <token>`을 붙인다.
    pub fn bearer(&mut self, token: &str) -> &mut Self {
        self.bearer = Some(token.to_string());
        self
    }

    /// [`TestClient::bearer`] 로 지정한 토큰을 지운다.
    pub fn clear_bearer(&mut self) -> &mut Self {
        self.bearer = None;
        self
    }

    /// 지금 가지고 있는 쿠키 값
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies.get(name).map(String::as_str)
    }

    // ── 요청 ──

    /// GET 요청
    pub async fn get(&mut self, path: &str) -> TestResponse {
        self.send(Method::GET, path, None, Vec::new()).await
    }

    /// CSRF 토큰을 자동으로 추출해 붙이는 폼 POST. `_csrf_token` 필드를 직접 넘기면 그 값을 그대로 쓴다.
    pub async fn post_form(&mut self, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        let mut pairs: Vec<(&str, String)> =
            fields.iter().map(|(k, v)| (*k, (*v).to_string())).collect();
        if !fields.iter().any(|(k, _)| *k == "_csrf_token") {
            let token = self.fetch_csrf().await;
            pairs.push(("_csrf_token", token));
        }
        self.post_form_raw_pairs(path, &pairs).await
    }

    /// CSRF 토큰을 붙이지 않는 폼 POST(토큰 누락 시나리오용)
    pub async fn post_form_no_csrf(&mut self, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        let pairs: Vec<(&str, String)> =
            fields.iter().map(|(k, v)| (*k, (*v).to_string())).collect();
        self.post_form_raw_pairs(path, &pairs).await
    }

    async fn post_form_raw_pairs(&mut self, path: &str, pairs: &[(&str, String)]) -> TestResponse {
        let body = serde_urlencoded::to_string(pairs).expect("폼 인코딩 실패");
        self.send(
            Method::POST,
            path,
            Some("application/x-www-form-urlencoded".to_string()),
            body.into_bytes(),
        )
        .await
    }

    /// multipart/form-data POST. 텍스트 필드 + 파일. CSRF 토큰은 `_csrf_token` 필드가 없으면 자동 추가.
    pub async fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[FilePart<'_>],
    ) -> TestResponse {
        let mut texts: Vec<(String, String)> = fields
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        if !fields.iter().any(|(k, _)| *k == "_csrf_token") {
            let token = self.fetch_csrf().await;
            texts.push(("_csrf_token".to_string(), token));
        }
        self.post_multipart_raw(path, &texts, files).await
    }

    /// CSRF 토큰을 붙이지 않는 multipart POST
    pub(crate) async fn post_multipart_raw(
        &mut self,
        path: &str,
        texts: &[(String, String)],
        files: &[FilePart<'_>],
    ) -> TestResponse {
        let boundary = format!("----aileno{}", Uuid::new_v4().simple());
        let mut body: Vec<u8> = Vec::new();
        for (name, value) in texts {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        }
        for f in files {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                    f.field, f.filename, f.content_type
                )
                .as_bytes(),
            );
            body.extend_from_slice(f.bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        self.send(
            Method::POST,
            path,
            Some(format!("multipart/form-data; boundary={boundary}")),
            body,
        )
        .await
    }

    /// JSON 본문 요청. 세션 CSRF를 쓰지 않는 `/api` 경로용이므로 토큰을 붙이지 않는다.
    pub async fn json(
        &mut self,
        method: Method,
        path: &str,
        body: &serde_json::Value,
    ) -> TestResponse {
        self.send(
            method,
            path,
            Some("application/json".to_string()),
            body.to_string().into_bytes(),
        )
        .await
    }

    /// 세션 토큰 헤더 방식(`X-CSRF-TOKEN`) JSON 요청 — HTMX/fetch 시나리오
    pub async fn json_with_csrf_header(
        &mut self,
        path: &str,
        body: &serde_json::Value,
        token: &str,
    ) -> TestResponse {
        self.dispatch(
            Method::POST,
            path,
            Some("application/json".to_string()),
            body.to_string().into_bytes(),
            Some(("x-csrf-token", token)),
        )
        .await
    }

    // ── CSRF ──

    /// `csrf_source` 페이지를 GET해 `csrf_field()`가 렌더링한 토큰을 읽는다.
    pub async fn fetch_csrf(&mut self) -> String {
        let source = self.csrf_source.clone();
        let prev_get = self.last_get.clone();
        let res = self.send(Method::GET, &source, None, Vec::new()).await;
        // 토큰 조회는 사용자의 "직전 페이지"를 바꾸지 않는다(Referer 기반 리다이렉트 검증 보호).
        self.last_get = prev_get;
        extract_csrf_token(&res.text()).unwrap_or_else(|| {
            panic!(
                "'{source}' 응답에서 CSRF 토큰을 찾지 못했습니다(status {}). csrf_field()를 렌더링하는 경로를 csrf_source()로 지정하세요.",
                res.status
            )
        })
    }

    // ── 내부 ──

    async fn send(
        &mut self,
        method: Method,
        path: &str,
        content_type: Option<String>,
        body: Vec<u8>,
    ) -> TestResponse {
        self.dispatch(method, path, content_type, body, None).await
    }

    async fn dispatch(
        &mut self,
        method: Method,
        path: &str,
        content_type: Option<String>,
        body: Vec<u8>,
        extra_header: Option<(&str, &str)>,
    ) -> TestResponse {
        let mut method = method;
        let mut path = path.to_string();
        let mut content_type = content_type;
        let mut body = body;
        let mut hops = 0;
        loop {
            if method == Method::GET {
                self.last_get = Some(path.clone());
            }
            let res = self
                .once(&method, &path, content_type.as_deref(), &body, extra_header)
                .await;
            if !self.follow_redirects || !res.is_redirect() {
                return res;
            }
            hops += 1;
            assert!(
                hops <= MAX_REDIRECTS,
                "리다이렉트가 {MAX_REDIRECTS}회를 넘었습니다."
            );
            path = local_path(res.location().unwrap_or("/"));
            method = Method::GET;
            content_type = None;
            body = Vec::new();
        }
    }

    async fn once(
        &mut self,
        method: &Method,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
        extra_header: Option<(&str, &str)>,
    ) -> TestResponse {
        let mut builder = Request::builder().method(method.clone()).uri(path);
        if let Some(ct) = content_type {
            builder = builder.header(header::CONTENT_TYPE, ct);
        }
        if !self.cookies.is_empty() {
            let cookie = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(header::COOKIE, cookie);
        }
        if let Some(token) = &self.bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some((name, value)) = extra_header {
            builder = builder.header(name, value);
        }
        if *method != Method::GET {
            // validate_or_back / redirect_back이 "직전 페이지"로 돌아가도록 브라우저처럼 Referer를 보낸다.
            if let Some(prev) = &self.last_get {
                builder = builder.header(header::REFERER, format!("http://localhost{prev}"));
            }
        }
        let mut req = builder
            .body(Body::from(body.to_vec()))
            .expect("테스트 요청 생성 실패");
        if let Some(addr) = self.peer {
            req.extensions_mut()
                .insert(axum::extract::ConnectInfo(addr));
        }

        let res = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("라우터 호출 실패");
        let (parts, res_body) = res.into_parts();
        self.store_cookies(&parts.headers);
        TestResponse {
            status: parts.status,
            headers: parts.headers,
            body: to_bytes(res_body, usize::MAX)
                .await
                .expect("응답 본문 읽기 실패"),
        }
    }

    fn store_cookies(&mut self, headers: &HeaderMap) {
        for value in headers.get_all(header::SET_COOKIE) {
            let Ok(raw) = value.to_str() else { continue };
            let mut parts = raw.split(';');
            let Some((name, val)) = parts.next().and_then(|nv| nv.split_once('=')) else {
                continue;
            };
            let expired =
                val.is_empty() || parts.any(|attr| attr.trim().eq_ignore_ascii_case("max-age=0"));
            if expired {
                self.cookies.remove(name.trim());
            } else {
                self.cookies
                    .insert(name.trim().to_string(), val.to_string());
            }
        }
    }
}

/// `Location`이 절대 URL이면 경로·쿼리만 남긴다.
fn local_path(location: &str) -> String {
    match location.split_once("://") {
        Some((_, rest)) => rest
            .find('/')
            .map_or_else(|| "/".to_string(), |i| rest[i..].to_string()),
        None => location.to_string(),
    }
}

/// HTML에서 `<input type="hidden" name="_csrf_token" value="…">`의 값을 꺼낸다.
pub(crate) fn extract_csrf_token(html: &str) -> Option<String> {
    let start = html.find(CSRF_INPUT_MARKER)? + CSRF_INPUT_MARKER.len();
    let end = html[start..].find('"')? + start;
    Some(html[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn extracts_csrf_token_from_html() {
        let html = r#"<form><input type="hidden" name="_csrf_token" value="abc-123"></form>"#;
        assert_eq!(extract_csrf_token(html).as_deref(), Some("abc-123"));
        assert_eq!(extract_csrf_token("<p>없음</p>"), None);
    }

    #[test]
    fn local_path_strips_origin() {
        assert_eq!(local_path("http://localhost/form?a=1"), "/form?a=1");
        assert_eq!(local_path("/login"), "/login");
        assert_eq!(local_path("http://localhost"), "/");
    }

    #[test]
    #[should_panic(expected = "_test")]
    fn rejects_non_test_database_name() {
        assert_test_database_name("aileno");
    }

    #[test]
    fn accepts_test_database_name() {
        assert_test_database_name("aileno_test");
    }

    /// 서버에 스키마가 남아 있는지 관리용 연결로 확인한다.
    #[cfg(not(feature = "sqlite"))]
    async fn schema_exists(options: ConnectOptions, schema: &str) -> bool {
        #[cfg(feature = "mysql")]
        const SQL: &str = "SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = ?";
        #[cfg(feature = "postgres")]
        const SQL: &str = "SELECT COUNT(*) FROM pg_database WHERE datname = $1";
        let admin = DbPool::connect_with(options).await.unwrap();
        let count: i64 = sqlx::query_scalar(SQL)
            .bind(schema)
            .fetch_one(&admin)
            .await
            .unwrap();
        admin.close().await;
        count > 0
    }

    #[tokio::test]
    async fn drop_does_not_hang_while_a_connection_holds_a_lock() {
        let Some(db) = test_db().await else { return };
        #[cfg(not(feature = "sqlite"))]
        let options = db.base_options.clone();
        let schema = db.schema().to_string();
        db.exec_script("CREATE TABLE held (id INT)").await;
        // 열린 트랜잭션이 메타데이터 락을 쥔 상태를 만든다
        let mut tx = db.pool.begin().await.unwrap();
        sqlx::query("SELECT * FROM held")
            .fetch_all(&mut *tx)
            .await
            .unwrap();

        // 예약은 drop 한 스레드에 묶이므로 테스트 스레드에서 직접 drop 한다.
        let started = Instant::now();
        drop(db);
        let elapsed = started.elapsed();
        tx.rollback().await.unwrap();
        assert!(
            elapsed < Duration::from_secs(5),
            "TestDb drop 이 메타데이터 락에 막혔습니다: {elapsed:?}"
        );

        tokio::time::timeout(Duration::from_secs(15), flush_pending_drops())
            .await
            .expect("임시 스키마 삭제가 끝나지 않았습니다");
        #[cfg(not(feature = "sqlite"))]
        assert!(!schema_exists(options, &schema).await);
        #[cfg(feature = "sqlite")]
        assert!(!std::path::Path::new(&schema).exists());
    }

    /// 인증 도중 멈춘 연결이 있으면 PostgreSQL 의 `DROP DATABASE` 는 `authentication_timeout`
    /// (기본 60초)까지 기다린다. drop 이 그 자리에서 삭제하면 테스트 런타임이 막혀 소켓도 닫지 못한다.
    ///
    /// trust 인증 서버에서는 연결이 바로 완성돼 이 상황이 재현되지 않는다(테스트는 통과한다).
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn drop_does_not_wait_for_a_connection_stuck_in_authentication() {
        use tokio::io::AsyncWriteExt;

        let Some(db) = test_db().await else { return };
        let options = db.base_options.clone();
        let schema = db.schema().to_string();
        if options.get_socket().is_some() {
            eprintln!("⏭️  유닉스 소켓 접속 → 인증 중단 테스트 건너뜀");
            return;
        }

        // StartupMessage: 길이(자기 자신 포함) + 프로토콜 3.0 + 이름/값 쌍
        let mut body = 196_608_i32.to_be_bytes().to_vec();
        for part in ["user", options.get_username(), "database", &schema] {
            body.extend_from_slice(part.as_bytes());
            body.push(0);
        }
        body.push(0);
        let mut message = i32::try_from(body.len() + 4)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        message.extend(body);

        let address = (options.get_host().to_string(), options.get_port());
        let (sent_tx, sent_rx) = tokio::sync::oneshot::channel();
        let stuck = tokio::spawn(async move {
            let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
            socket.write_all(&message).await.unwrap();
            // 인증 요청이 온 것만 확인하고 답하지 않은 채 소켓을 쥐고 있는다.
            socket.readable().await.unwrap();
            sent_tx.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        sent_rx.await.unwrap();

        let started = Instant::now();
        drop(db);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "TestDb drop 이 인증 중인 연결을 기다렸습니다: {elapsed:?}"
        );

        // 소켓이 닫힌 뒤에 삭제해야 한다(테스트 런타임이 사라진 상태와 같다).
        stuck.abort();
        let _ = stuck.await;
        tokio::time::timeout(Duration::from_secs(10), flush_pending_drops())
            .await
            .expect("임시 스키마 삭제가 끝나지 않았습니다");
        assert!(!schema_exists(options, &schema).await);
    }
}
