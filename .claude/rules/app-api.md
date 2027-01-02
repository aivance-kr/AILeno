---
paths:
  - "apps/*/src/**"
  - "crates/*/src/**"
---

# Core API Reference and Implementation Examples

> Applies together with the rules in the root `CLAUDE.md`. When a core API changes, update this document in the same PR.
> Template helpers (③) and the view example (Example 3) are in [`views.md`](views.md).

## 3. Core API Reference

**Imports:** `axum`, `argon2` and `async_trait` are re-exported by the framework: write `use crate::framework::axum::http::StatusCode;`, never `use axum::..`, and do not add them to the app's `Cargo.toml`. `use crate::framework::prelude::*;` brings in `App`, `AppError`, `AppResult`, `Ctx` and `Model` only.

### ① `Ctx` (unified request/response context)
- **Query and form parameters:**
  - `ctx.get("key")` -> `Option<&String>` (URL query string `?key=val`)
  - `ctx.post("key")` -> `Option<&String>` (`application/x-www-form-urlencoded` or `multipart/form-data` text field)
  - `ctx.input("key")` -> `Option<&String>` (POST first, then GET)
  - `ctx.file("key")` -> `Option<&UploadedFile>` (uploaded file)
  - `ctx.json_body` -> `Option<serde_json::Value>` (JSON API request body), `ctx.json_input::<T>()?` (deserialize into a struct)
  - `ctx.header("name")` -> `Option<&str>` (request header; clients can forge it, so trust only headers that a filter strips and sets)
- **Saving files (`UploadedFile`):**
  - `let saved_path = file.store("uploads/board").await?;` (saves to `public/uploads/board/<uuid>.ext`, returns web path `/public/uploads/board/<uuid>.ext`)
  - Check first with `file.is_valid_ext(&["png"])` and `file.is_valid_mime(&["image/png"])`. `is_valid_mime` requires the client-declared MIME to be allowed; for image/audio/video the content signature must be allowed too, and for everything else (documents, text, `application/octet-stream`) only executables are rejected, so a fake PDF passes — check `detected_mime()` when the exact type matters. `file.detected_mime()` -> `Option<&'static str>`. `store()` alone does not check content.
- **Route parameters:** `ctx.param("id")` -> `Option<&String>` (`/posts/{id}`). Typed: `let id: i64 = ctx.param_or("id", (StatusCode::NOT_FOUND, "없음"))?;` (any `FromStr` type; missing or unparsable returns the given error)
- **Other fields:** `ctx.db` (`DbPool`), `ctx.path` (full path including group prefixes), `ctx.method`, `ctx.query`, `ctx.post_data`, `ctx.referer`
- **Validation:**
  - For web forms (on failure: automatic `redirect_back` + `errors` flash + `old` input saved):
    ```rust
    ctx.validate_or_back(&[
        ("title", "required|min_length[2]|max_length[100]"),
        ("email", "required|valid_email"),
        ("age", "numeric"),
    ]).await?;
    ```
  - Fields whose name contains `password`, `passwd`, `pwd`, `secret` or `token` are never saved as `old` input (it would sit in the session store in plaintext).
  - Rules: `required`, `min_length[N]`, `max_length[N]`, `valid_email`, `numeric`, `matches[field]`, `in_list[a,b]`, `regex_match[pattern]`, `valid_url`, `unique[table.col]` (exclude own row on update: `unique[table.col,<id>]`; the PK column name is fixed to `id`)
  - Rules split only on `|` outside brackets, so patterns may contain `|`, e.g. `regex_match[^(a|b)$]`. Bad arguments, patterns or identifiers never pass silently: error log + validation failure.
  - Message locale: `APP_LOCALE=ko|en` (default ko). Field label: append `=label` to the field name `("email=이메일", "required")` → only the field name in messages is replaced (error key and `old()` stay `email`).
  - Custom rules: register `Validator::register_rule("even_len", |val, arg, all_data| if ok { Ok(()) } else { Err("{field} 오류".into()) })` before the server starts (`main.rs`), then use `"even_len"`/`"even_len[arg]"`. `{field}` is replaced with the label.
  - `validate_or_back` is the async path, so it also checks `unique` (DB lookup; DB error is 500). In sync `ctx.validate`/`Validator::validate`, `unique` fails (never passes silently). Unknown rule names also fail (typo guard). `regex_match` is a partial match, so write `^…$` for a full match. `valid_url` checks format only and is not an SSRF/redirect defense.
- **Session and flash data (`ctx.session`):**
  - `ctx.session.set("user_id", 123).await?;`
  - `let uid: Option<i64> = ctx.session.get("user_id").await;`
  - `ctx.session.remove("user_id").await?;`
  - `ctx.session.regenerate().await?;` (new session ID — **must be called right after successful login, before storing `user_id`**, to prevent session fixation; included in `make:auth`)
  - `ctx.session.destroy().await;` (destroy the session on logout)
  - Idle expiry: a session is saved only when it changes; read-only web requests refresh the expiry at most once every 60 seconds.
  - Store: `SESSION_DRIVER=database` (default, any DB; old name `mysql` accepted; `sessions` table auto-created at boot, logins survive restarts, expired sessions purged every 10 minutes), `redis` (needs the `redis` cargo feature; uses `REDIS_URL`, shared across instances), `file` (`SESSION_FILE_PATH`, default `storage/sessions`; single server only) or `memory` (no DB, reset on restart, single instance only)
  - `ctx.session.set_flashdata("success", "저장되었습니다.").await?;` (disappears after the next request)
- **Responses (`AppResult`):**
  - Render HTML view: `ctx.view("board/index.html", minijinja::context! { posts, title => "목록" })`
  - Redirect: `ctx.redirect("/board")` / previous page: `ctx.redirect_back()`
  - Redirect with a flash message: `ctx.redirect_with("/posts", "success", "저장되었습니다.").await` / previous page: `ctx.redirect_back_with("error", msg).await` (key is `"success"` or `"error"`, the ones views expose as `flash.*`). Prefer these over `set_flashdata` + `redirect`.
  - REST API success: `ctx.api_ok(data, "조회 성공")`
  - REST API failure: `ctx.api_fail(StatusCode::UNAUTHORIZED, "인증이 필요합니다.")`
- **Realtime push and async queue:**
  - SSE broadcast: `ctx.broadcast("notice_created", "새 공지가 등록되었습니다.");`
  - Dispatch a background job: `ctx.dispatch(SendEmailJob { to, subject }).await;`
- **Cache (`ctx.cache`):** values are JSON-serialized. `CACHE_DRIVER=memory|redis` (default memory; redis uses `REDIS_URL` and needs the `redis` cargo feature: without it a `redis` driver refuses to boot, no fallback).
  - Read-through: `let v: T = ctx.cache.remember("posts:list", 300, || async { Ok::<_, AppError>(...) }).await?;` (TTL in seconds, 0 = no expiry)
  - Direct: `ctx.cache.get::<T>(k)` / `set(k, &v, ttl)` / `forget(k)` (invalidate related keys on writes)
  - Atomic counter: `ctx.cache.incr(k, 1, ttl).await?` (TTL applies only when the key is first created)

### ② `Model` and chaining query builder (`crates/aileno/src/db.rs`)
- **Model definition:**
  ```rust
  #[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
  pub struct Post {
      pub id: i64,
      pub title: String,
      pub content: String,
      pub status: String,
      pub created_at: chrono::NaiveDateTime,
  }

  impl Model for Post {
      const TABLE: &'static str = "posts";
  }
  ```
- **CRUD and query methods:**
  - Find one: `Post::find(&ctx.db, id).await?` -> `Option<Post>`
  - Insert: `let new_id = Post::insert(&ctx.db, &[("title", &title), ("content", &content)]).await?;`
  - Update: `Post::update(&ctx.db, id, &[("title", &title)]).await?;`
  - Delete: `Post::delete(&ctx.db, id).await?;`
  - Chaining:
    ```rust
    let list = Post::query()
        .where_eq("status", "published")
        .where_like("title", "%공지%")
        .order_by("id", "DESC")
        .limit(10)
        .get(&ctx.db)
        .await?;
    ```
  - Automatic pagination (reads URL `?page=N`, returns a `pager` object for templates):
    ```rust
    let (posts, pager) = Post::query()
        .where_eq("status", "published")
        .order_by("id", "DESC")
        .paginate(&ctx, 10)
        .await?;
    ```

### ④ Routing and filters (`crates/aileno/src/core.rs`)
- `App` is a **builder (takes ownership)**: chain it as `app.get(..).post(..).group(..)...run(addr).await`. Writing `app.get(..);` and discarding the result loses the route.
- Methods: `get` `post` `put` `delete` `ws` `ws_with_limits` `ws_with_ctx`, `group(prefix, &[filters..], |g| g.get(..))`, `global_filter(F::boxed())`, `with_scheduler(..)`. Path parameters use `/{id}`.
- Register routes, global filters and jobs in `fn routes(app, config) -> App` in the app's `src/main.rs`; `cargo spark routes` runs it too, so keep side effects (such as `with_scheduler`) in `main`. The list shows `Filter::name()` (defaults to the type name).
- A filter that needs the DB cannot be `Default`: build it from `app.db_handle()` (a `DbPool` clone, like `cache_handle()`) and bind the `Arc` it returns.
- A filter is `#[derive(Default)]` + `impl Filter` (`before`/`after`), bound with `XxxFilter::boxed()`. The **first filter in the array runs first**. Use `make:filter`.
- `CsrfFilter` is registered globally (`/api/*` is excluded). Forms send the `_csrf_token` field; HTMX/fetch send the `X-CSRF-TOKEN` header (already set in the layout's `hx-headers`).
- **Rate limit**: bind `RateLimitFilter::from_config(app.cache_handle(), "global")` (or `build(cache, scope, max, window_secs, trust_proxy, fail_open)`) with `global_filter`/`group`. Over the limit: 429 + `Retry-After` (`/api` uses the `api_fail` JSON format). Register it first so floods are blocked early. `/public/*` is excluded. On cache errors, `RATE_LIMIT_FAIL_OPEN` decides pass/block (default: true=pass only for development/dev/local/test; any other `APP_ENV` is false=block). Different `scope` values use separate counters.
- **Login throttling**: in the controller, `LoginThrottle::from_config(&ctx.cache)` → before authenticating call `attempt(email, &ctx.ip)` (limit exceeded or cache error returns `Err(wait_secs)` = fail-closed) → `clear` on success. Keyed by account + IP (others cannot lock your account). Included in `make:auth`. `ctx.ip` trusts the rightmost `X-Forwarded-For` value (appended by one trusted proxy hop) only when `TRUST_PROXY=true` (enable only behind a proxy).
- Protected group example: `.group("/admin", &[AuthFilter::boxed()], |g| g.get("/", admin::index))`

- **Wasm filter** (`aileno-wasm` crate, `crates/aileno-wasm/src/lib.rs`; apps opt in via their `wasm` feature → `dep:aileno-wasm`; `aileno_wasm::WasmFilter`): bind `Arc::new(WasmFilter::new(WasmFilter::options(dir), config.trust_proxy, &["x-user-id"])?)`. Failures return 503 (fail-closed); an empty directory passes requests, so set `options.required`. Details: `docs/book/src/reference/filter.md`.
- **Wasm widget** (`aileno_wasm::WasmWidgets`): runs an `http-filter` plugin as a screen fragment: `render(file, sha256, slot)` calls it with a virtual `GET /_widget/<slot>` and reads the `respond` 200 body (max 64KB). Use a directory separate from filters. The hash must match the stored one, and the caller **must sanitize** the HTML (AINoto: `services/plugin.rs`, `/admin/plugins`).

### ⑤ Error handling (`AppError`)
- With `?`, `sqlx`, `minijinja`, `io`, `serde_json`, `argon2`, session and (with the `jwt` feature) `jsonwebtoken` errors convert automatically (500). The one exception is an exhausted DB pool (`sqlx::Error::PoolTimedOut`): 503 plus an error log; a request whose DB session could not be read for that reason also ends with 503 and its action does not run. Time limits: a request body that stalls for `BODY_TIMEOUT_SECS` or averages under 500 B/s ends with 408 and the action does not run; an action running past `REQUEST_TIMEOUT_SECS` is dropped at its next `.await` and answered with 503 (uncommitted transactions roll back, finished writes stay). Upload reading, SSE/streamed responses and WebSockets are outside the action limit. Detailed messages are exposed in responses only when `APP_ENV=development`.
- Set a status code: `.ok_or((StatusCode::NOT_FOUND, "없음"))?`; construct directly: `AppError::msg("..")`, `AppError::Status(code, msg)`. `AppError` and `DbValue` are `#[non_exhaustive]`: a `match` on them needs a `_` arm.
- A panic in a handler or filter becomes a logged 500 (message shown only in development) and session changes from that request are not saved. Do not rely on it: return `AppError` instead.
- `ctx.validate_or_back(..).await?` returns early with a **redirect to the previous page** on failure (errors and old input are flashed → `errors.field`, `old('field')`).

### ⑥ REST API and JWT
- Responses: `ctx.api_ok(data, msg)` (200), `api_created` (201), `api_fail(StatusCode, msg)`, `api_validation_errors(map)` (422).
- JWT needs the `jwt` cargo feature (default off): `aileno = { .., features = ["jwt"] }`. Without it `aileno::jwt`, `ctx.jwt_user` and `ctx.revoke_jwt` do not exist and `ctx.auth_id()` is always `None`.
- Auth: inside a `JwtAuthFilter::boxed()` group, `ctx.auth_id()` -> `Option<i64>`. Issue tokens with `create_jwt(user_id, email)?` (HS256 only, expiry `JWT_EXPIRE_HOURS`, unique `jti` per token). To revoke tokens on logout or theft, use `JwtAuthFilter::with_revocation(app.cache_handle())` on the group and call `ctx.revoke_jwt().await?` in the logout action (`boxed()` does not check the revocation list; use `CACHE_DRIVER=redis` in production). With the revocation filter, old tokens without `jti` are rejected (re-login needed). Unless `APP_ENV` is development/dev/local/test, `JWT_SECRET` must be at least 32 bytes and not a published example value, or startup is refused (both unset: random per-process key).
- Paths under `/api` are stateless: no session, CSRF or flash.

### ⑦ Realtime, queue and cron
- SSE: in the controller `ctx.sse(Some("event"))`, publish with `ctx.broadcast("event", "<div>html</div>")` / `broadcast_json`. WebSocket: `app.ws("/ws", |socket, state| async move {..})`; on public routes cap the incoming size with `app.ws_with_limits("/ws", WsLimits::new(64 * 1024), |socket, state| async move {..})`. To read the session user, IP, headers or path params, use `app.ws_with_ctx("/ws/{room}", WsLimits::new(64 * 1024), |socket, ctx| async move {..})`: cross-site `Origin` gets 403 (must match `Host`, or be in `CORS_ORIGINS` with `CORS_CREDENTIALS=true`), the session is a connect-time snapshot (logout does not close the socket) and session writes in the handler are not saved.
- **Job:** after `make:job`, `ctx.dispatch(job).await`. It is a **persistent queue**: jobs are stored as JSON in the `queue_jobs` table of the app's DB (auto-created at boot). Job structs must derive `Serialize + Deserialize` and provide `fn name() -> &'static str` (associated function; never change it once chosen). **To run after a restart, register with `app.register_job::<XxxJob>()` in `main.rs`** (before `run()`/`into_router`). Failures retry `max_retries()` (default 2) times with exponential backoff (1, 2, 4… seconds, capped at 1 hour); past the limit the row stays as `status='dead'` (check `last_error`). A job not finished within 5 minutes of being claimed can be reclaimed by another worker, so write jobs to be **idempotent** (at-least-once).
- **Shutdown:** on SIGTERM/Ctrl+C the server stops accepting connections, closes SSE streams at once and waits up to `SHUTDOWN_TIMEOUT_SECS` (10) for in-flight requests, running jobs and running cron tasks; no new job is claimed and no new cron occurrence starts. On timeout an unfinished job is stopped at its next `.await` and put back to `pending` (the cut run does not count as an attempt; it restarts from the beginning), and a cut cron task releases its lock but that occurrence is not replayed. Releasing can take up to 2 s more, so set the container/systemd kill timeout at least 3 s above it. CPU-bound code without `.await` cannot be stopped and is re-claimed after its lease.
- **Cron:** `Scheduler::new().cron("name", "0 0 3 * * *", |state| async move {..})`, then `app.with_scheduler(s)`. Expressions have **6–7 fields including seconds**. A `(name, scheduled time)` lock in the `cron_locks` table (auto-created) runs each occurrence once even with multiple instances (if the lock or DB fails, that occurrence is skipped).

### ⑧ More on models and the builder
- Builder: `where_eq` `where_eq_ci` `where_ne` `where_gt` `where_lt` `where_like`, `order_by(col, "ASC"|"DESC")`, `limit(n)`, `offset(n)`; terminals: `get` `first` `count` `paginate(&ctx, per_page)`.
- `Model` provides `all`, `find`, `insert`, `update`, `delete`. `insert`/`update`/`where_eq/ne/gt/lt` take typed values (`Into<DbValue>`: strings, integers, `bool`, floats, `DateTime<Utc>`, `Option<T>`; `None` is SQL `NULL`). One slice holds **one type**; to mix types wrap each as `DbValue`: `&[("qty", 5.into()), ("label", "a".into())]` (`use crate::framework::db_value::DbValue;`). Bind a value of the column's type, not its string form.
- Name DB types with the aliases `crate::framework::db::{Db, DbPool, DbRow}`, not `sqlx::MySql*`/`sqlx::Pg*`.
- **DB backends** (cargo feature `mysql` default, `postgres` or `sqlite`): write raw SQL with `?` placeholders and run it with `crate::framework::dialect::query(..)` / `query_as::<T>(..)` / `query_scalar::<T>(..)` (converted to `$n` on PostgreSQL; `dialect::sql(..)` returns just the converted string). Since sqlx 0.9 these take `impl SqlSafeStr`: pass a string literal, or wrap a built string in `sqlx::AssertSqlSafe(..)` only when every interpolated piece is a constant or validated identifier — values always go through `.bind()`; use `dialect` helpers (`insert_ignore`, `quote_ident`, `utc_ago("?", "DAY")`/`utc_after`) instead of DB-only syntax. Start a transaction that reads and then writes with `dialect::begin_write(&ctx.db)`, not `ctx.db.begin()` (on SQLite the latter can fail with `database is locked`). Case-insensitive equality (emails, tags): `where_eq_ci(col, val)`. PostgreSQL has no unsigned integers (use `i64`/`i32` in models) and needs `TIMESTAMPTZ` for `DateTime<Utc>` fields; `Model::insert` returns the new id on all. SQLite: `where_eq_ci`/`LIKE` ignore case for ASCII only, and raw SQL must bind `DateTime<Utc>` as `.naive_utc()` (the builder converts it).
- Models need `Serialize` + `FromRow` derives. Map `TIMESTAMP` columns to `chrono::DateTime<chrono::Utc>` (do not use `NaiveDateTime`). Put `#[serde(skip_serializing)]` on password hash fields.
- Files using model methods (`find`, `insert` …) must `use crate::framework::db::Model;`.

### ⑨ Configuration (`.env`, `AppConfig`)
`APP_ENV` `APP_NAME` `APP_LOCALE` (ko|en, default ko) `APP_HOST` `APP_PORT` `VIEW_DIR` `DATABASE_URL` `DB_MAX_CONNECTIONS` (10) `DB_MIN_CONNECTIONS` (0) `DB_ACQUIRE_TIMEOUT_SECS` (30) `DB_IDLE_TIMEOUT_SECS` (600, 0 = never) `DB_MAX_LIFETIME_SECS` (1800, 0 = never) (an in-memory SQLite DB ignores them: one connection, never closed) `AUTO_MIGRATE` (default: true only in production) `SESSION_DRIVER` `SESSION_FILE_PATH` `SESSION_LIFETIME_HOURS` `SESSION_SECURE` (default: false only in development environments) `MAX_BODY_MB` (default 20) `HEADER_TIMEOUT_SECS` (75, 0 = off; also closes idle keep-alive connections, so keep the proxy's upstream idle time shorter) `BODY_TIMEOUT_SECS` (30, 0 = off) `REQUEST_TIMEOUT_SECS` (0 = off) `SHUTDOWN_TIMEOUT_SECS` (default 10) `CORS_ORIGINS` (comma-separated; empty = CORS off) `CORS_CREDENTIALS` `CORS_MAX_AGE_SECS` `SESSION_SAME_SITE` (strict|lax) `SECURITY_HEADERS` (default on) `SECURITY_FRAME_OPTIONS` `SECURITY_HSTS_MAX_AGE_SECS` (1 year outside development environments when SESSION_SECURE) `SECURITY_CSP` `SECURITY_CSP_REPORT_ONLY` (default true) `FORCE_HTTPS` (only behind a proxy with `TRUST_PROXY=true`; `FORCE_HTTPS_HOSTS` required) `JWT_REVOCATION_FAIL_OPEN` (true only in development environments) `JWT_SECRET` `JWT_EXPIRE_HOURS` `RATE_LIMIT_ENABLED` `RATE_LIMIT_MAX` (120) `RATE_LIMIT_WINDOW_SECS` (60) `LOGIN_MAX_ATTEMPTS` (5) `LOGIN_ATTEMPT_WINDOW_SECS` (900) `RATE_LIMIT_FAIL_OPEN` (true only in development environments) `TRUST_PROXY` (false). In production, use `CACHE_DRIVER=redis` for rate limiting and login lockout (memory evicts past a 10,000-entry cap). In code use `AppConfig::get()` or `env("KEY", "default")`. `AppConfig` is `#[non_exhaustive]`: never build it with a literal; for a modified copy (tests) use `let mut config = AppConfig::from_env();` and assign fields (the global `get()` is unchanged, so code reading it, such as JWT and login throttling, ignores the copy).

---

## 4. Reference Implementation

Follow these patterns when building a new board or domain feature. Keep code comments and user-facing messages in Korean.

### Example 1: controller (`src/app/controllers/post_controller.rs`)
```rust
use crate::app::models::post::Post;
use crate::framework::axum::http::StatusCode;
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model; // find/insert/query 등 사용 시 필수

/// 목록 조회 (페이지네이션)
pub async fn index(ctx: Ctx) -> AppResult {
    let (posts, pager) = Post::query()
        .order_by("id", "DESC")
        .paginate(&ctx, 10)
        .await?;

    ctx.view("posts/index.html", minijinja::context! {
        posts,
        pager,
    })
}

/// 글쓰기 저장 처리 (검증 + 파일 업로드 + DB 삽입 + 플래시 알림)
pub async fn store(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[
        ("title", "required|min_length[2]|max_length[150]"),
        ("content", "required|min_length[5]"),
    ]).await?;

    let title = ctx.post("title").unwrap().to_string();
    let content = ctx.post("content").unwrap().to_string();

    let mut image_path = String::new();
    if let Some(file) = ctx.file("thumbnail") {
        if !file.filename.is_empty() {
            image_path = file.store("uploads/posts").await?;
        }
    }

    Post::insert(&ctx.db, &[
        ("title", &title),
        ("content", &content),
        ("image_path", &image_path),
    ]).await?;

    ctx.redirect_with("/posts", "success", "게시글이 등록되었습니다.").await
}

/// 상세 조회
pub async fn show(ctx: Ctx) -> AppResult {
    let not_found = (StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다.");
    let id: i64 = ctx.param_or("id", not_found)?;
    let post = Post::find(&ctx.db, id).await?.ok_or(not_found)?;

    ctx.view("posts/show.html", minijinja::context! { post })
}
```

### Example 2: router and filter binding (`src/main.rs`)
```rust
use framework::{core::Filter, csrf::CsrfFilter, jwt::JwtAuthFilter}; // jwt 는 `jwt` feature 필요
use app::filters::auth::AuthFilter;

// body of `fn routes(app: App, config: &AppConfig) -> App`; `main` calls `.run(..)` on the result
app.global_filter(CsrfFilter::boxed())
    // 공개 라우트
    .get("/posts", controllers::post_controller::index)
    .get("/posts/{id}", controllers::post_controller::show)
    // 인증이 필요한 그룹 라우트 (CSRF는 전역 필터로 이미 적용됨)
    .group("/posts", &[AuthFilter::boxed()], |g| {
        g.get("/create", controllers::post_controller::create)
            .post("/store", controllers::post_controller::store)
            .post("/{id}/delete", controllers::post_controller::delete)
    })
    // 모바일 앱용 무상태 JWT API 그룹 라우트
    .group("/api/v1", &[JwtAuthFilter::boxed()], |g| {
        g.get("/posts", controllers::api::post_api::index)
    })
```

> Note: when `/posts/{id}` (public) overlaps a static path such as `/create` in the `/posts` group, the static path wins.

### ⑩ App resources (`crates/aileno/src/resources.rs`)

The framework crate does not embed `views/`, `public/` or `migrations/`; each app does it in `src/resources.rs` and calls `resources::register(Resources { view, public, migrator, seeder })` first thing in `main` (see `apps/aileno/src/resources.rs`). Without registration the framework runs with no embedded views/static files and an empty migrator.

### ⑪ Runtime theme overlay (`crates/aileno/src/theme.rs`, AINoto issue #116)

Themes swap templates and static assets at runtime without a restart. The overlay is process-global state; with no overlay the template lookup is unchanged.

- `aileno::theme::ThemeOverlay { views_dir: Option<PathBuf>, embedded_prefix: Option<String>, asset_base: String, rev: String }`: where to look first (disk dir, then embedded views under `embedded_prefix`) the URL base for `theme_asset()`, and a content revision `rev` (uploaded theme: first 16 chars of its hash; builtin: empty). `rev` takes part in equality, so a same-slug reinstall bumps the generation; `theme_asset()` appends `?v=<rev>` when `rev` is non-empty.
- `set_overlay(Option<ThemeOverlay>)`: replace/clear the overlay. The generation counter only bumps when the value changes; the template env cache rebuilds when it changes.
- `set_overlay` and `ThemeOverlay` are the only public items; the rest of the module is internal. Template names are normalized first (`.` and empty segments dropped), then `admin/*`, `layouts/admin.html`, absolute paths and `..` are rejected, so admin templates are **never** themed.
- `Ctx::view` falls back once to an overlay-free env (warn log) when a themed template fails to load or render, so a broken theme never takes the site down.
- Template function `theme_asset("css/style.css")` = `asset_base()` + path (see `.claude/rules/views.md`).
- App side (AINoto repo): `services::theme` (`validate_zip`, `install`, `activate`, `delete`, `list`, `find`, `apply_active`) keeps one active theme in the `themes` table; `apply_active(&pool)` reads the active row and calls `set_overlay`. Call it once at boot (then `filters::theme_sync::mark_synced()`).
- `ThemeSyncFilter::with_db(app.db_handle())` is a global filter that re-syncs at most every 5 s (2 s timeout, skips `/public/`, failure only warns) so other instances follow an activation.
- Tests that change the overlay must hold the exclusive `APP_LOCK` write guard (the overlay is global); other DB tests take the read guard.

### ⑫ App-registered view globals (`crates/aileno/src/view_globals.rs`, AINoto issue #153)

- `view_globals::set(name, minijinja::Value)`, `remove(name)` and `all()` keep process-global values that `Ctx::view` merges into every render (also the overlay-free fallback render). Order: `app_name` default → globals → framework values (`errors`, `flash`, `csrf_*`, `old`) → controller data. So a global can replace `app_name`, but not framework values, and a controller still wins.
- State is per process; with several instances the app must re-sync from its own store (AINoto: `services::site` + `SiteSyncFilter`, same pattern as the theme overlay).
- Tests that set globals touch shared state: take the exclusive `APP_LOCK` write guard and clear the globals afterwards.

### ⑬ Test kit (`crates/aileno/src/testing.rs`, `testing` feature)

- Enable it only in the app's `[dev-dependencies]`: `aileno = { .., default-features = false, features = ["testing"] }`. Tests live inside the bin crate (`src/feature_tests.rs`, `#[cfg(all(test, debug_assertions))]`), because `tests/` cannot reach `routes()`.
- Setup: `crate::resources::register()` → `let Some(db) = test_db().await else { return };` → `routes(App::with_pool(config, db.pool.clone()), config)` → `TestClient::new(app.into_router()).csrf_source("/login")` (a page that renders `csrf_field()`).
- `TestClient`: `get`, `post_form` (CSRF added), `post_form_no_csrf`, `post_multipart`, `json`, `bearer`, `peer`, `cookie`, `follow_redirects(true)` (default off: check `res.location()`). `TestResponse`: `status`, `headers`, `body`, `text()`, `json()`, `is_redirect()`.
- `test_db()` gives each test its own migrated DB: a temp file on SQLite, otherwise `TEST_DATABASE_URL` (name must end with `_test`; unset = `None` locally, failure when `CI` is set). Extra tables: `db.exec_script(sql)`. Drop `TestDb` on the test thread.
- Working example: `apps/aileno/src/feature_tests.rs`.

### ⑭ Helpers (`crates/aileno/src/helpers/`)

Pure functions with no request state; there is no CI4-style `helper()` loader, just call them by path. Anything that needs the request is a `Ctx` method instead.
- `helpers::number::size_label(bytes: i64) -> String`: `1536` → `"1.5 KB"` (B/KB/MB/GB, negative = 0). In views use the filter `{{ file.size | size_label }}`.
