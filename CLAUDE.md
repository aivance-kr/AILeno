# CI-Rust Web Framework Development Manual (AI Coding Guide)

This project is a lightweight, in-house Rust full-stack web framework modeled on **the productivity and intuitive syntax of CodeIgniter 4 (CI4)**.
When implementing new features, **use only the framework APIs and architecture patterns described here**. Do not write raw Axum extractors (`State`, `Form`, `Multipart`, `Json`) or other ORM syntax (Diesel, SeaORM).

---

## 1. Strict Rules

1. **Scaffold first:** do not hand-create new models, controllers, filters or migrations. Run the `cargo spark` CLI first.
2. **Unified context (`Ctx`):** every controller action takes only `ctx: Ctx` and returns `AppResult`.
3. **CSRF is mandatory:** every HTML `<form method="POST">` must contain `{{ csrf_field() | safe }}`.
4. **Compile integrity:** after writing code, run `cargo check` (and `cargo check --release` when needed) and finish only with all errors and warnings resolved. Tests: `cargo test`.
5. **Do not modify the framework core:** `crates/aileno/` is not user code. If a feature is missing, tell the user before changing it.
6. **SQL safety:** pass values only through the `Model`/builder binding APIs. The builder validates identifiers for column names and sort direction, but never pass user input as an identifier.
7. **Upload safety:** save files only with `file.store("uploads/<folder>")` (extension blocklist and serving hardening apply). Check allowed extension/MIME (`is_valid_ext`, `is_valid_mime`) in the controller first.
8. **Secrets:** never commit `.env`; commit only `.env.example`. `JWT_SECRET` is required in production.
9. **Logging:** use `tracing::{info,warn,error}!` instead of `println!/eprintln!`. Never log passwords, tokens, cookies or query strings. Request logs, `X-Request-Id`, `/healthz` and `/readyz` are provided by the framework. Request logs record the matched route pattern (e.g. `/p/:token`), or `/<unmatched>` when none matches, never the raw path, so secrets in URLs stay out of logs.

---

## 2. Directory Layout and `cargo spark` CLI

```text
├── Cargo.toml               # workspace: crates/aileno (framework lib), apps/aileno (reference app), apps/ainoto (board engine)
├── docs/                    # PRD.md, TRD.md
├── crates/aileno/           # framework crate (avoid modifying)
│   ├── src/                 # core engine + spark CLI (cli.rs) + resources.rs (app-injected embeds)
│   └── stubs/               # spark generator templates (*.stub, embedded in the binary)
└── apps/<app>/              # run app commands (cargo spark, cargo run) from this folder
    ├── .env / .env.example  # environment variables (.env is gitignored)
    ├── build.rs             # watches migrations/ (rebuilds sqlx::migrate!)
    ├── migrations/          # SQLx migrations (embedded in release builds)
    ├── public/              # static files (CSS, JS, images) and uploads/
    ├── views/               # MiniJinja HTML templates (extend layouts/base.html)
    └── src/
        ├── main.rs          # route registration, filter binding, cron scheduler
        ├── resources.rs     # embeds views/public/migrations → aileno::resources::register()
        └── app/             # business logic goes here
            ├── controllers/     # request handling and responses
            ├── models/          # DB table mapping and queries
            ├── filters/         # middleware (auth, permissions, CSRF, JWT, ...)
            ├── jobs/            # async background jobs (Job implementations)
            └── database/seeds/  # seeders (the CLI uses the [MODULES]/[MATCHES] markers in mod.rs; do not remove them)
```

AINoto (`apps/ainoto`) is managed in this workspace until both it and AILeno are complete; then it is split out to `aivance-kr/AINoto`.

### Common CLI commands (run from the app folder, e.g. `apps/aileno`)
- `cargo spark serve [--watch]` : dev server (`--watch` needs cargo-watch)
- `cargo spark make:controller <name>` : controller + `views/<name>/index.html`, auto-registered in `mod.rs`
- `cargo spark make:resource <name>` : full CRUD (model with `title`/`content`, controller index/show/create/store/edit/update/delete, 4 views, `create_<name>s` migration). Paste the printed routes into `routes()`. The printed snippet keeps index/show public and puts write routes in an `AuthFilter` group (needs `make:auth`, otherwise it does not compile). The table has `user_id`; edit/update/delete are limited to the author (403 otherwise)
- `cargo spark routes` : lists registered routes and filters (no DB connection)
- `cargo spark make:model <name> [--table <table>]` : model (default table: snake_case + `s`)
- `cargo spark make:filter <name>` : creates `<name>Filter` → bind with `<name>Filter::boxed()`
- `cargo spark make:job <name>` : creates `<name>Job` → `ctx.dispatch(<name>Job { .. }).await`
- `cargo spark make:migration <name>` : `migrations/<ts>_<name>.up.sql/.down.sql` (`create_xxx` gives an `xxx` table stub)
- `cargo spark make:seeder <name>` / `cargo spark db:seed <name>` : create / run a seeder
- `cargo spark migrate` / `cargo spark migrate:rollback` : apply / roll back the latest one (`.down.sql` required)
- `cargo spark make:auth` : session login/registration/`AuthFilter`/users migration in one go

> Generators only register in `mod.rs`. **Register routes, global filters and jobs yourself inside `fn routes()` in the app's `src/main.rs`** (`cargo spark routes` runs the same function, so keep side effects such as starting cron in `main`).

---

## 3. Core API and Examples (separate documents)

You cannot know this framework from prior knowledge. **Read the matching document before writing code.** It may not auto-load when you only create new files.

| Work | Read first |
|------|------------|
| `src/` code (controllers, models, routes, filters, validation, session, cache, JWT, queue, cron, config) | [`.claude/rules/app-api.md`](.claude/rules/app-api.md) |
| `apps/*/views/` templates | [`.claude/rules/views.md`](.claude/rules/views.md) |

Core shapes (details in the documents above):
- Controller: `pub async fn x(ctx: Ctx) -> AppResult`
- Input and validation: `ctx.input("k")`, `ctx.param("id")`, `ctx.validate_or_back(&[..]).await?`
- Responses: `ctx.view(..)`, `ctx.redirect(..)`, `ctx.api_ok(..)`, `ctx.api_fail(..)`
- DB: `use crate::framework::db::Model;` → `Post::find`, `Post::query().where_eq(..).get(&ctx.db)`

---

## 5. Production Build and Deployment
- On release builds (`cargo build --release`), `rust-embed` and `sqlx::migrate!` compress and embed `views/`, `public/` and `migrations/` into the binary.
- User uploads are written to `public/uploads/` at runtime, so on the server you only need a writable `public/uploads/` directory next to the binary.
- With `APP_ENV=production`, `AUTO_MIGRATE` defaults to true (migrations run at boot) and startup is refused without `JWT_SECRET`.
- Dev mode (`debug_assertions`) loads `views/` and `public/` from disk (F5 reflects changes); release embeds them. A new `views/` file needs a new release build.

## 6. Known Constraints (do not assume otherwise)
- The default session store is the database (`SESSION_DRIVER=database`; the old name `mysql` is still accepted), so sessions survive restarts and multiple instances. `redis` also works across instances (uses `REDIS_URL`); `file` survives restarts but is single-server only; `memory` is for single-instance development only.
- SSE/WebSocket broadcast is an in-process channel and does not propagate across instances. (Future work: see PRD/TRD.)
- Jobs are at-least-once (may re-run after restart or lease expiry). Cron runs once per occurrence via a DB lock, but if the running instance dies that occurrence is not re-run.
- Because of `ainex-core` (private git dependency), building needs read access to `aivance-kr/aivance` even with the feature off. When bumping its rev, update `crates/aileno/tests/guests/ainex-filter/wit/` too.
- DB backend is chosen at build time by a cargo feature: `mysql` (default; MySQL 8.0 and MariaDB 10.6+, same migrations) or `postgres` (`--no-default-features --features postgres`; framework, `apps/aileno` and AINoto; AINoto's legacy `/api/v1` board API is MySQL-only). One binary supports one DB; `DATABASE_URL`'s scheme must match. Hand-written SQL uses `?` placeholders through `dialect::sql()` and dialect helpers in `crates/aileno/src/dialect.rs`; never write DB-specific SQL outside `dialect`/`cfg`. MySQL migrations live in `migrations/`, PostgreSQL ones in `migrations-postgres/`.
- Runtime themes (AINoto, #116): uploaded theme views live in `storage/themes/<slug>/views` and assets in `public/uploads/themes/<slug>` on **local disk (or a shared volume)**; multiple instances without a shared volume would not see each other's uploads. The overlay is process-global with a generation counter that invalidates the template env cache; `ThemeSyncFilter` re-syncs the active theme every 5 s. DB tests that touch the overlay must take the exclusive `APP_LOCK` (write) and restore the default overlay.
- Uploads matching the extension blocklist (html, svg, xml, js, php, ...) return 422. SVG upload is unsupported.
- Design background: [`docs/PRD.md`](docs/PRD.md), [`docs/TRD.md`](docs/TRD.md), original concept `Rust와 PHP 프레임워크 방향성.txt`.

---

## 7. Framework Risks and AI Working Rules

The framework's value is "a narrow path that lets AI write safe, consistent code" (rationale and full table: [`README.md`](README.md)). Follow these so that AI does not amplify the risks.

| Risk | What the AI must do |
|------|---------------------|
| **No training data** — AI has no prior knowledge of this framework | Use only the APIs in this document and `.claude/rules/`; do not guess Axum/SQLx/other framework syntax from memory. For an unknown API, read `crates/aileno/src/` or ask the user. When a core API changes, update the `.claude/rules/` documents in the same PR. |
| **Maintenance burden** — security, sessions, CSRF and uploads are our responsibility | Do not hand-roll new security features; use existing filters and proven crates. Pin security behavior changes with integration tests. Check `cargo audit` before pushing. |
| **Core bloat** — more features erase the "narrow surface" advantage | Do not add features to `crates/aileno/` on your own. Only when a real service has shown the need, and after telling the user and getting approval before editing. If it can be solved in user code (`src/app/`), solve it there. |
| **Benefit not yet proven** | Performance and effort comparison with raw Axum will be done separately after features are complete. Until then, do not claim "faster" or "safer" without evidence. |
| **Single-process limits** — SSE/WS broadcast etc. | For features assuming multiple instances, check the section 6 constraints first and tell the user if they apply. Write queue jobs to be idempotent, and cron jobs to tolerate a missed occurrence. |
| **One DB per binary** | Keep SQL valid on MySQL 8.0, MariaDB 10.6+ and PostgreSQL (see the DB bullet above and `docs/superpowers/specs/2026-12-10-multi-db-design.md`). Compare emails/tags case-insensitively with `where_eq_ci`. Do not add other DBs without discussing first. |
| **Relies on AI consistency** | Scaffold with `cargo spark` first, and verify with `cargo check`, `clippy -D warnings` and `cargo test` before finishing. If a convention is violated repeatedly, add a rule to this document. |

---

## 8. Local Verification Hooks and CI

- CI (`.github/workflows/ci.yml`) runs **only on `dev → main` deploy PRs**. Local hooks cover verification before `feature → dev`.
- Enable once per clone: `git config core.hooksPath .githooks`
  - `pre-commit`: formats staged `*.rs` with `cargo fmt` and re-stages
  - `pre-push`: `fmt --check` → confirms wasmtime is not included without the `wasm` feature → `check --release` → tests with the `wasm` features, linted by clippy in the same build (`RUSTC_WORKSPACE_WRAPPER=clippy-driver`, `-D warnings`; without the `wasm32-wasip2` target: `wasm` clippy, then tests without the feature) → `audit` (if installed). Blocks direct pushes to `main`; skipped for docs-only changes
  - DB integration tests: the hook needs `MYSQL_TEST_DATABASE_URL` and `PG_TEST_DATABASE_URL` from `.githooks/test-db.env` (copy `.githooks/test-db.env.example`; gitignored; a worktree falls back to the main checkout's file; DB names end in `_test`). Without them DB tests would be skipped silently, so the push is blocked. It runs the MySQL tests and the `postgres` feature tests, as CI does
  - Emergency bypass: `SKIP_HOOKS=1 git push ...`
