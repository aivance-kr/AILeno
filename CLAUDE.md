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
9. **Logging:** use `tracing::{info,warn,error}!` instead of `println!/eprintln!`. Never log passwords, tokens, cookies or query strings. Request logs, `X-Request-Id`, `/healthz` and `/readyz` are provided by the framework. Request logs record the matched route pattern (e.g. `/p/{token}`), or `/<unmatched>` when none matches, never the raw path, so secrets in URLs stay out of logs.

---

## 2. Directory Layout and `cargo spark` CLI

```text
├── Cargo.toml               # workspace: crates/aileno (framework lib), apps/aileno (reference app)
├── docs/                    # PRD.md, TRD.md, ROADMAP.md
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

AINoto (board engine) lives in its own repo: [https://github.com/aivance-kr/AINoto](https://github.com/aivance-kr/AINoto). It depends on the `aileno` crate.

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
- Input and validation: `ctx.input("k")`, `ctx.param("id")`, `ctx.param_or("id", err)?`, `ctx.validate_or_back(&[..]).await?`
- Responses: `ctx.view(..)`, `ctx.redirect(..)`, `ctx.redirect_with(uri, "success", msg).await`, `ctx.api_ok(..)`, `ctx.api_fail(..)`
- DB: `use crate::framework::db::Model;` → `Post::find`, `Post::query().where_eq(..).get(&ctx.db)`

---

---

## 5. On-demand notes

Read [`docs/ai-working-notes.md`](docs/ai-working-notes.md) **before** touching: production build/deploy, DB backend or SQL dialect, sessions/SSE/jobs/cron/themes/uploads (known constraints), git hooks/CI, or when unsure about framework risks.

Always-on essentials:
- Do not add features to `crates/aileno/` without telling the user and getting approval; solve in `src/app/` first.
- No guessing Axum/SQLx syntax: use only documented APIs. Verify with `cargo check`, `clippy -D warnings`, `cargo test`.
- SQL must stay valid on MySQL 8 / MariaDB 10.6+ / PostgreSQL / SQLite; DB-specific SQL only in `dialect`/`cfg`; use `where_eq_ci` for emails/tags.
- Pre-push hook enables with `git config core.hooksPath .githooks`; CI runs only on `dev → main`, except the public API gate (`semver.yml`), the MSRV build (`msrv.yml`) and the dependency gates (`audit.yml`: `cargo audit`, `cargo deny`), which also run on PRs to `dev`.
