//! 핵심 경로 통합 테스트 (`TestClient` + 격리된 테스트 스키마).
//!
//! 실행: `TEST_DATABASE_URL=mysql://root:pw@127.0.0.1:3306/aileno_test cargo test`
//! (미설정이면 DB가 필요한 테스트는 건너뛰고, CI에서는 실패로 처리한다.)
//! 템플릿은 디버그 빌드의 디스크 로더를 쓰므로 이 모듈은 디버그 프로파일 전용이다.

use crate::{
    config::AppConfig,
    core::{App, AppError, AppResult, AppSession, Ctx, Filter},
    csrf::CsrfFilter,
    db::{rollback_latest, Model},
    db_value::DbValue,
    jwt::{create_jwt, JwtAuthFilter},
    rate_limit::LoginThrottle,
    testing::{test_db, FilePart, TestClient, TestDb},
};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use async_trait::async_trait;
use axum::{
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use minijinja::context;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::migrate::Migrator;
use std::{fs, path::PathBuf};

// ───────────────────────────── 픽스처 ─────────────────────────────

const USERS_SQL: &str = include_str!("../stubs/auth/users.up.sql.stub");
const ITEMS_SQL: &str = "CREATE TABLE items (\
    id BIGINT AUTO_INCREMENT PRIMARY KEY, \
    title VARCHAR(100) NOT NULL) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4";

const FORM_VIEW: &str = r#"<form method="POST" action="/form">{{ csrf_field() | safe }}
<input name="title" value="{{ old('title') }}">
{% if errors.title %}<small class="error">{{ errors.title }}</small>{% endif %}
{% if flash.success %}<p class="flash">{{ flash.success }}</p>{% endif %}
{% if flash.error %}<p class="flash-error">{{ flash.error }}</p>{% endif %}
</form>"#;
const ITEMS_VIEW: &str = r#"<ul>{% for it in items %}<li>{{ it.title }}</li>{% endfor %}</ul>{{ pager.links() | safe }}"#;

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
struct User {
    id: i64,
    name: String,
    email: String,
    password_hash: String,
}

impl Model for User {
    const TABLE: &'static str = "users";
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
struct Item {
    id: i64,
    title: String,
}

impl Model for Item {
    const TABLE: &'static str = "items";
}

/// `make:auth` 스캐폴딩과 같은 흐름을 따르는 세션 로그인 필수 필터
#[derive(Default)]
struct AuthFilter;

#[async_trait]
impl Filter for AuthFilter {
    async fn before(&self, _req: &mut Request, session: &AppSession) -> Result<(), Response> {
        if session.get::<i64>("user_id").await.is_none() {
            return Err(Redirect::to("/login").into_response());
        }
        Ok(())
    }
}

async fn form_page(ctx: Ctx) -> AppResult {
    ctx.view("form.html", context! {})
}

async fn form_submit(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[("title", "required|min_length[3]")])
        .await?;
    ctx.session
        .set_flashdata("success", "저장되었습니다.")
        .await?;
    ctx.redirect("/form")
}

async fn register(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[
        ("name", "required|min_length[2]"),
        ("email", "required|valid_email"),
        ("password", "required|min_length[6]"),
        ("password_confirm", "required|matches[password]"),
    ])
    .await?;
    let name = ctx.post("name").cloned().unwrap_or_default();
    let email = ctx.post("email").cloned().unwrap_or_default();
    let password = ctx.post("password").cloned().unwrap_or_default();
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))?
        .to_string();
    User::insert(
        &ctx.db,
        &[("name", &name), ("email", &email), ("password_hash", &hash)],
    )
    .await?;
    ctx.redirect("/login")
}

async fn login(ctx: Ctx) -> AppResult {
    let email = ctx.post("email").cloned().unwrap_or_default();
    let password = ctx.post("password").cloned().unwrap_or_default();
    // 스캐폴딩(make:auth)과 같은 로그인 시도 제한 흐름 (테스트는 윈도우 내 3회까지 허용)
    let throttle = LoginThrottle::new(ctx.cache.clone(), 3, 60);
    if throttle.attempt(&email, &ctx.ip).await.is_err() {
        ctx.session
            .set_flashdata("error", "로그인 시도가 너무 많습니다.")
            .await?;
        return ctx.redirect("/form");
    }
    let user = User::query()
        .where_eq("email", &email)
        .first(&ctx.db)
        .await?;
    let ok = user.as_ref().is_some_and(|u| {
        PasswordHash::new(&u.password_hash)
            .map(|p| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &p)
                    .is_ok()
            })
            .unwrap_or(false)
    });
    let Some(user) = user.filter(|_| ok) else {
        ctx.session
            .set_flashdata("error", "이메일 또는 비밀번호가 일치하지 않습니다.")
            .await?;
        return ctx.redirect("/form");
    };
    throttle.clear(&email, &ctx.ip).await;
    ctx.session.set("user_id", user.id).await?;
    ctx.redirect("/dashboard")
}

async fn logout(ctx: Ctx) -> AppResult {
    ctx.session.destroy().await;
    ctx.redirect("/form")
}

async fn dashboard(ctx: Ctx) -> AppResult {
    let id: i64 = ctx.session.get("user_id").await.unwrap_or_default();
    ctx.json(json!({ "user_id": id }))
}

async fn upload(ctx: Ctx) -> AppResult {
    let Some(file) = ctx.file("attachment") else {
        return ctx.api_fail(StatusCode::BAD_REQUEST, "파일이 없습니다.");
    };
    // 테스트마다 자기 디렉터리를 쓴다(병렬 실행 시 공유 상태 제거)
    let sub: String = ctx
        .get("dir")
        .map(|d| d.chars().filter(|c| c.is_ascii_alphanumeric()).collect())
        .unwrap_or_default();
    let path = file.store(&format!("uploads/_it_test_{sub}")).await?;
    ctx.json(json!({ "path": path, "title": ctx.post("title") }))
}

async fn items(ctx: Ctx) -> AppResult {
    let (items, pager) = Item::query()
        .order_by("id", "ASC")
        .paginate(&ctx, 2)
        .await?;
    ctx.view("items.html", context! { items, pager })
}

/// 캐시 통합 검증용: 첫 호출만 DB를 세고, 이후엔 캐시를 반환한다
async fn cached_count(ctx: Ctx) -> AppResult {
    let count: i64 = ctx
        .cache
        .remember("items:count", 60, || async {
            Ok::<_, AppError>(Item::query().get(&ctx.db).await?.len() as i64)
        })
        .await?;
    ctx.json(json!({ "count": count }))
}

async fn cache_invalidate(ctx: Ctx) -> AppResult {
    ctx.cache.forget("items:count").await?;
    ctx.json(json!({ "ok": true }))
}

async fn api_me(ctx: Ctx) -> AppResult {
    ctx.api_ok(json!({ "id": ctx.auth_id() }), "ok")
}

async fn api_echo(ctx: Ctx) -> AppResult {
    ctx.api_ok(ctx.json_body.clone(), "echo")
}

/// 임시 뷰 디렉터리 (Drop 시 삭제)
struct TempViews(PathBuf);

impl TempViews {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("aileno-views-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("임시 뷰 폴더 생성 실패");
        fs::write(dir.join("form.html"), FORM_VIEW).expect("뷰 작성 실패");
        fs::write(dir.join("items.html"), ITEMS_VIEW).expect("뷰 작성 실패");
        Self(dir)
    }
}

impl Drop for TempViews {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 격리 DB + 임시 뷰 + 라우터를 묶은 테스트 환경. 필드 선언 순서대로 Drop된다.
struct TestApp {
    client: TestClient,
    db: TestDb,
    _views: TempViews,
}

async fn spawn_app() -> Option<TestApp> {
    let db = test_db().await?;
    db.exec_script(&format!("{USERS_SQL};{ITEMS_SQL}")).await;
    let views = TempViews::new();

    let app = App::with_pool(AppConfig::get(), db.pool.clone())
        .view_dir(views.0.to_string_lossy())
        .global_filter(CsrfFilter::boxed())
        .get("/", form_page)
        .get("/form", form_page)
        .post("/form", form_submit)
        .post("/register", register)
        .post("/login", login)
        .get("/logout", logout)
        .post("/upload", upload)
        .get("/items", items)
        .get("/cached-count", cached_count)
        .get("/cache-forget", cache_invalidate)
        .group("/dashboard", &[AuthFilter::boxed()], |g| {
            g.get("/", dashboard)
        })
        .group("/api/v1", &[JwtAuthFilter::boxed()], |g| {
            g.get("/me", api_me).post("/echo", api_echo)
        });

    let client = TestClient::new(app.into_router()).csrf_source("/form");
    Some(TestApp {
        client,
        db,
        _views: views,
    })
}

macro_rules! app {
    () => {
        match spawn_app().await {
            Some(app) => app,
            None => return,
        }
    };
}

fn text_field_value(html: &str, name: &str) -> Option<String> {
    let marker = format!("name=\"{name}\" value=\"");
    let start = html.find(&marker)? + marker.len();
    Some(html[start..html[start..].find('"')? + start].to_string())
}

// ───────────────────────────── 가입 / 로그인 / 로그아웃 ─────────────────────────────

const VALID_USER: [(&str, &str); 4] = [
    ("name", "홍길동"),
    ("email", "gil@example.com"),
    ("password", "secret123"),
    ("password_confirm", "secret123"),
];

#[tokio::test]
async fn login_locks_after_repeated_failures_and_success_clears() {
    let mut app = app!();
    app.client.peer("10.1.1.1:4000");
    app.client.post_form("/register", &VALID_USER).await;

    let login = |pw: &'static str| [("email", "gil@example.com"), ("password", pw)];
    // 2회 실패 후 성공하면 카운터가 초기화된다
    for _ in 0..2 {
        app.client.post_form("/login", &login("bad")).await;
    }
    let ok = app.client.post_form("/login", &login("secret123")).await;
    assert_eq!(ok.location(), Some("/dashboard"));
    app.client.get("/logout").await;

    // 3회 연속 실패 → 잠금: 올바른 비밀번호도 거부
    for _ in 0..3 {
        app.client.post_form("/login", &login("bad")).await;
    }
    let locked = app.client.post_form("/login", &login("secret123")).await;
    assert_eq!(locked.location(), Some("/form"));
    assert!(app
        .client
        .get("/form")
        .await
        .text()
        .contains("너무 많습니다"));
    assert_eq!(
        app.client.get("/dashboard").await.location(),
        Some("/login")
    );

    // 다른 IP에서는 로그인 가능
    app.client.peer("10.2.2.2:4000");
    let other = app.client.post_form("/login", &login("secret123")).await;
    assert_eq!(other.location(), Some("/dashboard"));
}

#[tokio::test]
async fn register_login_logout_flow() {
    let mut app = app!();

    let res = app.client.post_form("/register", &VALID_USER).await;
    assert_eq!(res.location(), Some("/login"), "가입 성공 → /login");
    let row: (String,) = sqlx::query_as("SELECT email FROM users")
        .fetch_one(&app.db.pool)
        .await
        .expect("가입한 사용자가 DB에 있어야 한다");
    assert_eq!(row.0, "gil@example.com");

    // 비로그인 → 보호 페이지는 /login으로
    let res = app.client.get("/dashboard").await;
    assert_eq!(res.location(), Some("/login"));

    // 잘못된 비밀번호는 거부
    let res = app
        .client
        .post_form(
            "/login",
            &[("email", "gil@example.com"), ("password", "wrong-pass")],
        )
        .await;
    assert_eq!(res.location(), Some("/form"));
    assert!(app
        .client
        .get("/form")
        .await
        .text()
        .contains("일치하지 않습니다"));

    // 로그인 성공 → 세션으로 보호 페이지 접근
    let res = app
        .client
        .post_form(
            "/login",
            &[("email", "gil@example.com"), ("password", "secret123")],
        )
        .await;
    assert_eq!(res.location(), Some("/dashboard"));
    let res = app.client.get("/dashboard").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.json()["user_id"].as_i64().unwrap_or(0) > 0);

    // 로그아웃 → 세션 파기, 다시 보호 페이지는 막힘
    let res = app.client.get("/logout").await;
    assert_eq!(res.location(), Some("/form"));
    assert_eq!(
        app.client.get("/dashboard").await.location(),
        Some("/login")
    );
}

#[tokio::test]
async fn register_stores_argon2_hash() {
    let mut app = app!();
    app.client.post_form("/register", &VALID_USER).await;
    let hash: (String,) = sqlx::query_as("SELECT password_hash FROM users")
        .fetch_one(&app.db.pool)
        .await
        .expect("사용자 조회");
    assert!(hash.0.starts_with("$argon2"), "비밀번호는 Argon2로 저장");
    assert!(!hash.0.contains("secret123"));
}

// ───────────────────────────── 검증 실패 · old() · 에러 복원 ─────────────────────────────

#[tokio::test]
async fn validation_failure_restores_old_input_and_errors() {
    let mut app = app!();
    app.client.get("/form").await; // 직전 페이지(Referer) 기록

    let res = app.client.post_form("/form", &[("title", "ab")]).await;
    assert!(res.is_redirect(), "검증 실패 → 이전 페이지로 리다이렉트");
    assert!(res.location().unwrap_or("").ends_with("/form"));

    let page = app.client.get("/form").await.text();
    assert_eq!(
        text_field_value(&page, "title").as_deref(),
        Some("ab"),
        "old()로 이전 입력 복원"
    );
    assert!(page.contains("class=\"error\""), "필드 에러 메시지 표시");

    // 플래시는 1회성 — 다시 읽으면 사라진다
    let again = app.client.get("/form").await.text();
    assert_eq!(text_field_value(&again, "title").as_deref(), Some(""));
    assert!(!again.contains("class=\"error\""));
}

#[tokio::test]
async fn validation_success_sets_flash_once() {
    let mut app = app!();
    app.client.get("/form").await;
    let res = app
        .client
        .post_form("/form", &[("title", "충분히 긺")])
        .await;
    assert_eq!(res.location(), Some("/form"));
    assert!(app
        .client
        .get("/form")
        .await
        .text()
        .contains("저장되었습니다."));
    assert!(!app
        .client
        .get("/form")
        .await
        .text()
        .contains("저장되었습니다."));
}

#[tokio::test]
async fn follow_redirects_option_lands_on_final_page() {
    let mut app = app!();
    app.client.follow_redirects(true);
    app.client.get("/form").await;
    let res = app
        .client
        .post_form("/form", &[("title", "충분히 긺")])
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.text().contains("저장되었습니다."));
}

#[tokio::test]
async fn ctx_cache_serves_stale_until_forgotten() {
    let mut app = app!();
    let count = |res: &crate::testing::TestResponse| {
        serde_json::from_str::<serde_json::Value>(&res.text()).unwrap()["count"].as_i64()
    };
    assert_eq!(count(&app.client.get("/cached-count").await), Some(0));

    Item::insert(&app.db.pool, &[("title", "새 항목")])
        .await
        .unwrap();
    // 캐시된 값이 남아 있다
    assert_eq!(count(&app.client.get("/cached-count").await), Some(0));
    // 무효화하면 갱신된다
    app.client.get("/cache-forget").await;
    assert_eq!(count(&app.client.get("/cached-count").await), Some(1));
}

#[derive(Debug, sqlx::FromRow, serde::Serialize)]
struct Typed {
    id: i64,
    label: String,
    qty: i64,
    flag: bool,
    note: Option<String>,
}

impl Model for Typed {
    const TABLE: &'static str = "typed_values";
}

#[tokio::test]
async fn model_binds_typed_values_and_null() {
    let app = app!();
    let db = &app.db.pool;
    app.db
        .exec_script(
            "CREATE TABLE typed_values (id BIGINT AUTO_INCREMENT PRIMARY KEY, \
             label VARCHAR(20) NOT NULL, qty BIGINT NOT NULL, flag BOOLEAN NOT NULL, \
             note VARCHAR(20) NULL)",
        )
        .await;

    let id = Typed::insert::<DbValue>(
        db,
        &[
            ("label", "007".into()),
            ("qty", 5.into()),
            ("flag", true.into()),
            ("note", None::<&str>.into()),
        ],
    )
    .await
    .unwrap() as i64;

    let row = Typed::find(db, id).await.unwrap().unwrap();
    assert_eq!((row.label.as_str(), row.qty, row.flag), ("007", 5, true));
    assert_eq!(row.note, None);

    let found = Typed::query()
        .where_eq("qty", 5)
        .where_eq("flag", true)
        .where_eq("note", None::<&str>)
        .get(db)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);

    Typed::update::<DbValue>(
        db,
        id,
        &[("note", Some("x").into()), ("flag", false.into())],
    )
    .await
    .unwrap();
    let row = Typed::find(db, id).await.unwrap().unwrap();
    assert_eq!((row.flag, row.note.as_deref()), (false, Some("x")));
}

// ───────────────────────────── CSRF ─────────────────────────────

#[tokio::test]
async fn csrf_missing_token_is_rejected() {
    let mut app = app!();
    app.client.get("/form").await;
    let res = app
        .client
        .post_form_no_csrf("/form", &[("title", "토큰 없음")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn csrf_mismatched_token_is_rejected() {
    let mut app = app!();
    app.client.get("/form").await;
    let res = app
        .client
        .post_form(
            "/form",
            &[("title", "토큰 불일치"), ("_csrf_token", "forged")],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn csrf_without_session_is_rejected() {
    let mut app = app!();
    // 세션을 만든 적 없는 새 클라이언트의 POST
    let res = app
        .client
        .post_form_no_csrf("/form", &[("title", "세션 없음")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn csrf_header_token_is_accepted_and_wrong_header_rejected() {
    let mut app = app!();
    let token = app.client.fetch_csrf().await;
    let ok = app
        .client
        .json_with_csrf_header("/form", &json!({}), &token)
        .await;
    assert_ne!(ok.status, StatusCode::FORBIDDEN, "올바른 헤더 토큰은 통과");
    let bad = app
        .client
        .json_with_csrf_header("/form", &json!({}), "forged")
        .await;
    assert_eq!(bad.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn csrf_multipart_checked_too() {
    let mut app = app!();
    app.client.get("/form").await;
    let res = app
        .client
        .post_multipart_raw(
            "/upload",
            &[("_csrf_token".to_string(), "forged".to_string())],
            &[],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

// ───────────────────────────── 업로드 ─────────────────────────────

#[tokio::test]
async fn multipart_upload_stores_allowed_file() {
    let mut app = app!();
    let _cleanup = UploadCleanup("_it_test_allowed");
    let res = app
        .client
        .post_multipart(
            "/upload?dir=allowed",
            &[("title", "첨부")],
            &[FilePart {
                field: "attachment",
                filename: "photo.png",
                content_type: "image/png",
                bytes: b"\x89PNG-test",
            }],
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    let path = body["path"].as_str().unwrap_or_default();
    assert!(path.starts_with("/public/uploads/_it_test_allowed/"));
    assert!(path.ends_with(".png"));
    assert_eq!(body["title"], "첨부", "텍스트 필드도 함께 전달");
    assert_eq!(
        fs::read(path.trim_start_matches('/')).expect("저장된 파일"),
        b"\x89PNG-test"
    );
}

#[tokio::test]
async fn multipart_upload_rejects_blocked_extensions_with_422() {
    let mut app = app!();
    let _cleanup = UploadCleanup("_it_test_blocked");
    for name in ["evil.html", "evil.SVG", "evil.php", "evil.js"] {
        let res = app
            .client
            .post_multipart(
                "/upload?dir=blocked",
                &[],
                &[FilePart {
                    field: "attachment",
                    filename: name,
                    content_type: "text/html",
                    bytes: b"<script>alert(1)</script>",
                }],
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
    }
    assert!(
        !PathBuf::from("public/uploads/_it_test_blocked").exists()
            || fs::read_dir("public/uploads/_it_test_blocked")
                .map(|d| d.count())
                .unwrap_or(0)
                == 0,
        "차단된 파일은 디스크에 남지 않아야 한다"
    );
}

/// 업로드 테스트가 만든 폴더 정리
struct UploadCleanup(&'static str);

impl Drop for UploadCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(format!("public/uploads/{}", self.0));
    }
}

// ───────────────────────────── 페이지네이션 ─────────────────────────────

#[tokio::test]
async fn pagination_renders_links_and_slices_rows() {
    let mut app = app!();
    for i in 1..=5 {
        Item::insert(&app.db.pool, &[("title", format!("글{i}"))])
            .await
            .expect("시드 삽입");
    }

    let page1 = app.client.get("/items").await.text();
    assert!(page1.contains("글1") && page1.contains("글2") && !page1.contains("글3"));
    assert!(page1.contains("href=\"/items?page=2\""), "다음 페이지 링크");
    assert!(
        page1.contains("page-item disabled"),
        "첫 페이지는 이전 비활성"
    );

    let page3 = app.client.get("/items?page=3").await.text();
    assert!(page3.contains("글5") && !page3.contains("글4"));
    assert!(page3.contains("href=\"/items?page=2\""), "이전 페이지 링크");

    // 범위를 벗어난 page는 빈 목록이어도 오류 없이 렌더링
    assert_eq!(
        app.client.get("/items?page=99").await.status,
        StatusCode::OK
    );
}

// ───────────────────────────── JWT API ─────────────────────────────

#[tokio::test]
async fn jwt_protected_api_requires_valid_bearer() {
    let mut app = app!();

    let res = app.client.get("/api/v1/me").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "토큰 없음");

    app.client.bearer("not.a.jwt");
    assert_eq!(
        app.client.get("/api/v1/me").await.status,
        StatusCode::UNAUTHORIZED,
        "잘못된 토큰"
    );

    let token = create_jwt(42, "gil@example.com").expect("JWT 발급");
    app.client.bearer(&token);
    let res = app.client.get("/api/v1/me").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["data"]["id"], 42);
}

#[tokio::test]
async fn api_routes_skip_session_csrf() {
    let mut app = app!();
    let token = create_jwt(7, "a@b.co").expect("JWT 발급");
    app.client.bearer(&token);
    let res = app
        .client
        .json(Method::POST, "/api/v1/echo", &json!({ "hello": "world" }))
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "/api는 CSRF 토큰 없이 JWT로만 보호"
    );
    assert_eq!(res.json()["data"]["hello"], "world");
}

// ───────────────────────────── 마이그레이션 롤백 ─────────────────────────────

#[tokio::test]
async fn migrate_rollback_undoes_only_latest() {
    let Some(db) = test_db().await else { return };

    let dir = std::env::temp_dir().join(format!("aileno-mig-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("임시 마이그레이션 폴더");
    for (ver, table) in [(1, "mig_a"), (2, "mig_b")] {
        fs::write(
            dir.join(format!("{ver}_create_{table}.up.sql")),
            format!("CREATE TABLE {table} (id BIGINT PRIMARY KEY)"),
        )
        .expect("up 작성");
        fs::write(
            dir.join(format!("{ver}_create_{table}.down.sql")),
            format!("DROP TABLE {table}"),
        )
        .expect("down 작성");
    }
    let migrator = Migrator::new(dir.as_path()).await.expect("Migrator");
    migrator.run(&db.pool).await.expect("마이그레이션 적용");

    let exists = |table: &'static str| {
        let pool = db.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM information_schema.tables \
                 WHERE table_schema = DATABASE() AND table_name = ?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("information_schema 조회")
                > 0
        }
    };
    assert!(exists("mig_a").await && exists("mig_b").await);

    assert_eq!(
        rollback_latest(&db.pool, &migrator).await.ok(),
        Some(Some(2))
    );
    assert!(exists("mig_a").await, "이전 마이그레이션은 유지");
    assert!(!exists("mig_b").await, "최근 1건만 롤백");

    assert_eq!(
        rollback_latest(&db.pool, &migrator).await.ok(),
        Some(Some(1))
    );
    assert!(!exists("mig_a").await);

    assert_eq!(
        rollback_latest(&db.pool, &migrator).await.ok(),
        Some(None),
        "더 되돌릴 것이 없으면 None"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ───────────────────────────── 헬스체크 ─────────────────────────────

#[tokio::test]
async fn healthz_and_readyz_report_ok_with_request_id() {
    let Some(mut app) = spawn_app().await else {
        return;
    };

    let health = app.client.get("/healthz").await;
    assert_eq!(health.status, StatusCode::OK);
    assert_eq!(health.text(), "ok");
    assert!(health.header("x-request-id".parse().unwrap()).is_some());
    assert!(
        health.header(axum::http::header::SET_COOKIE).is_none(),
        "헬스체크는 세션 쿠키를 만들면 안 된다"
    );

    let ready = app.client.get("/readyz").await;
    assert_eq!(ready.status, StatusCode::OK);
    assert_eq!(ready.text(), "ok");
}

#[tokio::test]
async fn readyz_returns_503_without_leaking_details_when_db_down() {
    let Some(mut app) = spawn_app().await else {
        return;
    };
    app.db.pool.close().await;

    let ready = app.client.get("/readyz").await;
    assert_eq!(ready.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(ready.text(), "database unavailable");

    // 프로세스 생존 체크는 DB와 무관하게 통과해야 한다.
    assert_eq!(app.client.get("/healthz").await.status, StatusCode::OK);
}

// ───────────────────────────── 보안 헤더·세션 쿠키 ─────────────────────────────

#[tokio::test]
async fn security_headers_cover_pages_and_probes_and_session_cookie_is_hardened() {
    let Some(mut app) = spawn_app().await else {
        return;
    };

    // 쿠키는 세션이 처음 만들어지는 응답에서 확인한다 (변경 없는 요청은 다시 보내지 않는다)
    let mut session_cookie = None;
    for path in ["/form", "/healthz"] {
        let res = app.client.get(path).await;
        if path == "/form" {
            session_cookie = res
                .header(axum::http::header::SET_COOKIE)
                .map(str::to_ascii_lowercase);
        }
        assert_eq!(
            res.header("x-content-type-options".parse().unwrap()),
            Some("nosniff"),
            "{path}"
        );
        assert_eq!(
            res.header("x-frame-options".parse().unwrap()),
            Some("DENY"),
            "{path}"
        );
        assert!(
            res.header("referrer-policy".parse().unwrap()).is_some(),
            "{path}"
        );
    }

    // 세션을 만드는 페이지의 쿠키는 HttpOnly + SameSite가 명시돼야 한다
    let cookie = session_cookie.expect("세션 쿠키");
    assert!(cookie.contains("httponly"), "{cookie}");
    assert!(cookie.contains("samesite=strict"), "{cookie}");
}
