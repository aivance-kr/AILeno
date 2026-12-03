# AILeno

Rust의 강력한 성능과 CI4의 실용적인 간결함을 담은 초경량·고속 웹 프레임워크, **ai-Leno**

An ultra-lightweight web framework combining Rust's raw speed with the intuitive simplicity of CI4.

- 스택: Axum · SQLx(MySQL) · MiniJinja · tower-sessions
- 포함: `Ctx` 통합 컨텍스트, `Model` 체이닝 쿼리 + 자동 페이지네이션, 파이프(`|`) 폼 검증, CSRF, 파일 업로드, 세션/플래시, JWT API, SSE/WebSocket 실시간, 작업 큐 + 크론, 단일 바이너리 배포(rust-embed)
- 개발 규칙·API 레퍼런스: [`CLAUDE.md`](CLAUDE.md) / 설계 배경: `Rust와 PHP 프레임워크 방향성.txt`

## 빠른 시작

```bash
cp .env.example .env            # DATABASE_URL 등 수정
cargo spark migrate             # 마이그레이션 적용 (MySQL 필요)
cargo spark serve               # http://127.0.0.1:3000
cargo spark serve --watch       # .rs 변경 시 자동 재시작 (cargo install cargo-watch)
```

## spark CLI

| 명령 | 설명 |
|------|------|
| `make:controller <Name>` | 컨트롤러 + 뷰 생성, `mod.rs` 자동 등록 |
| `make:model <Name> [--table t]` | 모델 생성 |
| `make:filter <Name>` | 필터(미들웨어) 생성 → `<Name>Filter::boxed()` |
| `make:job <Name>` | 백그라운드 작업 생성 → `ctx.dispatch(...)` |
| `make:migration <name>` | `migrations/<ts>_<name>.up/down.sql` (`create_xxx`면 테이블 스텁) |
| `make:seeder <Name>` / `db:seed <Name>` | 시더 생성/실행 |
| `make:auth` | 로그인·회원가입·AuthFilter·users 마이그레이션 일괄 생성 |
| `migrate` / `migrate:rollback` | 마이그레이션 적용 / 최근 1건 롤백 |

> 생성기는 프로젝트 루트에서 실행하며, 라우트는 `src/main.rs`에 직접 등록한다.

## 배포

```bash
cargo build --release   # views/ public/ migrations/ 가 바이너리에 내장됨
DATABASE_URL=... APP_ENV=production JWT_SECRET=... ./target/release/aileno serve
```

운영 환경(`APP_ENV=production`)에서는 `AUTO_MIGRATE` 기본값이 `true`이고 `JWT_SECRET` 설정이 필수다. 런타임 업로드 파일은 바이너리 옆 `public/uploads/`에 저장된다.
