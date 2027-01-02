# AI 작업 노트 (CLAUDE.md에서 분리)

> 배포·제약·위험·검증 훅 상세. 해당 작업 전에 읽는다.

## 5. Production Build and Deployment
- On release builds (`cargo build --release`), `rust-embed` and `sqlx::migrate!` compress and embed `views/`, `public/` and `migrations/` into the binary.
- User uploads are written to `public/uploads/` at runtime, so on the server you only need a writable `public/uploads/` directory next to the binary.
- With `APP_ENV=production`, `AUTO_MIGRATE` defaults to true (migrations run at boot). Any `APP_ENV` other than development/dev/local/test refuses to start when `JWT_SECRET` is missing, publicly known or under 32 bytes, and defaults `SESSION_SECURE` to true. With both `APP_ENV` and `JWT_SECRET` unset, a random per-process key is used (tokens die on restart).
- Dev mode (`debug_assertions`) loads `views/` and `public/` from disk (F5 reflects changes); release embeds them. A new `views/` file needs a new release build.

## 6. Known Constraints (do not assume otherwise)
- The default session store is the database (`SESSION_DRIVER=database`; the old name `mysql` is still accepted), so sessions survive restarts and multiple instances. `redis` also works across instances (uses `REDIS_URL`, needs the `redis` cargo feature); `file` survives restarts but is single-server only; `memory` is for single-instance development only.
- SSE/WebSocket broadcast is an in-process channel and does not propagate across instances. (Future work: see PRD/TRD.)
- Jobs are at-least-once (may re-run after restart or lease expiry). Cron runs once per occurrence via a DB lock, but if the running instance dies that occurrence is not re-run.
- `ainex-core` (Wasm plugin runtime core) is vendored in `crates/ainex-core` (originally from `aivance-kr/aivance`, `ainex/ainex-core` @ 6016f3d; integration tests/guests were not copied). No private dependency or token is needed. If its `wit/ainex.wit` changes, keep `crates/aileno-wasm/tests/guests/ainex-filter/wit/` in sync.
- Redis is an opt-in cargo feature (`redis`, not in `default`). `apps/aileno` is deployed without it (`deploy.yml`) because production does not use Redis. Before setting `CACHE_DRIVER=redis` or `SESSION_DRIVER=redis` in production, add `--features redis` back to the `deploy.yml` build and deploy that first; otherwise the app refuses to start. The `postgres`/`sqlite` CI and pre-push builds also run without it and cover the off configuration.
- DB backend is chosen at build time by a cargo feature: `mysql` (default; MySQL 8.0 and MariaDB 10.6+, same migrations) `postgres` or `sqlite` (`--no-default-features --features postgres|sqlite`; `cargo spark-sqlite ..` is the alias for the latter; framework and `apps/aileno`; AINoto lives in its own repo). One binary supports one DB; `DATABASE_URL`'s scheme must match. Hand-written SQL uses `?` placeholders through `dialect::query`/`query_as`/`query_scalar`/`insert_id` (or `dialect::sql()` for the raw string) and dialect helpers in `crates/aileno/src/dialect.rs`; since sqlx 0.9 these take `impl SqlSafeStr`: a `&'static str` literal, or `sqlx::AssertSqlSafe(..)` only after checking that every interpolated piece is a constant or a validated identifier (values always `.bind()`); never write DB-specific SQL outside `dialect`/`cfg`. MySQL migrations live in `migrations/`, PostgreSQL ones in `migrations-postgres/`, SQLite ones in `migrations-sqlite/` (generators use the backend folder when it exists). SQLite traps: a double-quoted unknown column silently becomes a string (so `quote_ident` uses backticks); a transaction that reads then writes must start with `dialect::begin_write`; times are compared as text, so bind `.naive_utc()`.
- Runtime themes (AINoto, #116): uploaded theme views live in `storage/themes/<slug>/views` and assets in `public/uploads/themes/<slug>` on **local disk (or a shared volume)**; multiple instances without a shared volume would not see each other's uploads. The overlay is process-global with a generation counter that invalidates the template env cache; `ThemeSyncFilter` re-syncs the active theme every 5 s. DB tests that touch the overlay must take the exclusive `APP_LOCK` (write) and restore the default overlay.
- Uploads matching the extension blocklist (html, svg, xml, js, php, ...) return 422. SVG upload is unsupported.
- Design background: [`docs/PRD.md`](docs/PRD.md), [`docs/TRD.md`](docs/TRD.md).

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
| **One DB per binary** | Keep SQL valid on MySQL 8.0, MariaDB 10.6+, PostgreSQL and SQLite (see the DB bullet above and `docs/superpowers/specs/2026-12-10-multi-db-design.md`). Compare emails/tags case-insensitively with `where_eq_ci`. Do not add other DBs without discussing first. |
| **Relies on AI consistency** | Scaffold with `cargo spark` first, and verify with `cargo check`, `clippy -D warnings` and `cargo test` before finishing. If a convention is violated repeatedly, add a rule to this document. |

---

## 8. Local Verification Hooks and CI

- CI (`.github/workflows/ci.yml`) runs **only on `dev → main` deploy PRs**. Local hooks cover verification before `feature → dev`.
- Exception: the public API gate (`.github/workflows/semver.yml`) also runs on `feature → dev` PRs that touch `crates/aileno/`. It runs `scripts/semver-gate.py`, which compares `cargo-semver-checks` findings against the last release with `crates/aileno/semver-approved.txt`. A new optional feature that the baseline lacks must be enabled only on the current side (`--current-features`) until the baseline includes it.
  - It fails on a breaking change that is not listed, and on a listed one that no longer exists, so the file always equals the real list of breaks since the last release.
  - To approve an intended break: paste the line printed in the failure log into the file with a reason (`lint | item # #354 D2`), and add the migration to the CHANGELOG. The file's diff in the PR is the approval record. There is no label or skip switch.
  - 0.x rule: listed breaks pass while the version is unreleased or goes up by a minor (0.4 → 0.5). They fail in a patch release (0.4.0 → 0.4.1). From 1.0 on they need a major.
  - After publishing a release: set `baseline` in the file to that version and delete all entries.
  - Only the `mysql` + `testing` + `redis` + `jwt` features are checked (DB backends are mutually exclusive). The Rust and tool versions are pinned together in the workflow; bump both at once.
  - Not covered: breaks the tool has no lint for, such as some type and generic-bound changes. A green gate is not proof of compatibility.
- Exception: the MSRV build (`.github/workflows/msrv.yml`) also runs on `feature → dev` PRs that touch `crates/aileno/` or the root `Cargo.toml`/`Cargo.lock`. It builds only `-p aileno` with the `rust-version` from the root `Cargo.toml` (`.0` patch), once per DB, with and without `redis`, `jwt` and `testing`. `aileno-wasm` and `ainex-core` need a newer Rust and are not covered.
- Exception: the dependency audit (`.github/workflows/audit.yml`) runs on every PR to `dev` or `main`, and weekly. It runs `scripts/audit-gate.py` (also used by `pre-push`), which fails on any known vulnerability in `Cargo.lock`. Warnings such as "unmaintained" do not fail it.
  - Fix by upgrading the dependency. Only when no fix is usable, add an exception to `.cargo/audit.toml`, one per line, with a reason and an expiry date: `"RUSTSEC-2026-0001", # reason | 만료 2026-03-31`. A missing note or a past date fails the gate.
  - The same workflow runs `cargo deny` with `deny.toml` (also in `pre-push` when installed). It fails on a license outside the allow list, a source other than crates.io (git dependencies included) and `*` versions. It does not check vulnerabilities; `cargo audit` does. Allow a new license only after checking its distribution terms; for a single crate use `[[licenses.exceptions]]` with the reason in a comment.
  - The tool version and its checksum are pinned together in the workflow; bump both at once.
- Enable once per clone: `git config core.hooksPath .githooks`
  - `pre-commit`: formats staged `*.rs` with `cargo fmt` and re-stages
  - `pre-push`: `fmt --check` → confirms wasmtime, redis and jsonwebtoken are not included without the `wasm`/`redis`/`jwt` features → `check --release` → tests with the `wasm`, `redis` and `jwt` features, linted by clippy in the same build (`RUSTC_WORKSPACE_WRAPPER=clippy-driver`, `-D warnings`; without the `wasm32-wasip2` target: `wasm` clippy, then tests with only `redis` and `jwt`) → `audit` (if installed). Blocks direct pushes to `main`; skipped for docs-only changes
  - DB integration tests: the hook needs `MYSQL_TEST_DATABASE_URL` and `PG_TEST_DATABASE_URL` from `.githooks/test-db.env` (copy `.githooks/test-db.env.example`; gitignored; a worktree falls back to the main checkout's file; DB names end in `_test`). Without them DB tests would be skipped silently, so the push is blocked. It runs the MySQL tests, the `postgres` feature tests and the `sqlite` feature tests (temp files, no server), as CI does
  - Emergency bypass: `SKIP_HOOKS=1 git push ...`
