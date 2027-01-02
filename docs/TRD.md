# AILeno TRD (기술 요구사항·설계 문서)

- 상태: 초안 v0.1 (2026-12-04) — 구현 코드 기준으로 작성
- 관련: [PRD](PRD.md), [CLAUDE.md](../CLAUDE.md)

## 1. 기술 스택

| 영역 | 선택 | 비고 |
|------|------|------|
| 언어 | Rust stable, edition 2021 | |
| HTTP | axum 0.8 (+`multipart`, `ws`) | tower 0.5 기반 |
| 런타임 | tokio (full) | |
| DB | sqlx 0.9, MySQL·PostgreSQL·SQLite, `migrate` | 컴파일 타임 쿼리 매크로 미사용(DB 없이 빌드) |
| 템플릿 | minijinja 2 (`loader`) | |
| 세션 | tower-sessions 0.15 `MemoryStore` | 영속화 과제(§11) |
| 인증 | jsonwebtoken 12(HS256, `rust_crypto` 백엔드), argon2 0.5 | |
| 임베딩 | rust-embed 8, mime_guess | |
| 스케줄 | cron 0.12 + chrono | |
| CLI | clap 4 (derive) | `cargo spark` = `run --` 별칭 |

## 2. 아키텍처 개요

```text
Client ─▶ [SessionManagerLayer] ─▶ [DefaultBodyLimit] ─▶ [전역 Filter…] ─▶ Router
                                                                         ├─ 그룹 Filter… ─▶ handler(Ctx)
                                                                         └─ /public/{*path} ─▶ assets::serve_public
handler(Ctx) ─▶ Model(SQLx) / ctx.view(MiniJinja) / ctx.dispatch(Job) / ctx.broadcast(SSE)
```

- 단일 프로세스에 **웹 서버 + Job 워커 + Scheduler**가 같은 tokio 런타임으로 동작.
- 공유 상태 `AppState { view_dir, db: MySqlPool, realtime: RealtimeHub, queue: JobQueue }`를 `Clone`으로 전달.
- 레이어 순서: 세션 레이어가 가장 바깥이어야 필터/핸들러가 세션을 읽는다. 전역 필터는 `run()`에서 라우터 전체에 적용(등록 순서와 무관), 배열의 첫 필터가 가장 먼저 실행(내부적으로 역순 `layer`).

## 3. 모듈 구성 (`src/framework/`)

| 파일 | 책임 |
|------|------|
| `config.rs` | `.env` 로드, `AppConfig`(OnceLock, `#[non_exhaustive]`, 사본은 `from_env()`), `env/env_bool/env_num`, production 필수값 검증 |
| `core.rs` | `AppError`, `AppSession`, `AppState`, `Ctx`(+`FromRequest`), `Filter`, `App` 빌더 |
| `db.rs` | `Model` 트레이트, `ModelBuilder`, `Pager`(MiniJinja Object), `MIGRATOR` |
| `validation.rs` | 파이프 규칙 검증기(ko/en 메시지·필드 라벨·커스텀 규칙·`unique` DB 규칙) |
| `rate_limit.rs` | `RateLimitFilter`(IP 기준, 캐시 `incr` 고정 윈도우, 429+`Retry-After`), `LoginThrottle`(계정+IP 시도 횟수 원자 카운터, 초과·캐시 오류 시 거부), `client_ip` |
| `csrf.rs` | `CsrfFilter`, `CsrfPending`, 토큰 헬퍼 |
| `upload.rs` | `UploadedFile`, 확장자 차단 목록, 내용 시그니처 검사(`is_valid_mime`, `detected_mime`), `store()` |
| `server.rs` | 무중단 종료(SIGTERM·Ctrl+C, `SHUTDOWN_TIMEOUT_SECS`, 요청·큐 작업·크론 대기), 패닉 → 500 변환 |
| `helpers/` | 요청 상태가 없는 공용 순수 함수(`number::size_label`, 뷰 필터 `size_label`) |
| `jwt.rs` | `Claims`, `create_jwt`, `revoke_jwt`, `JwtAuthFilter` (`jwt` feature, 기본 꺼짐) |
| `realtime.rs` | `RealtimeHub`(broadcast 채널), SSE 스트림 |
| `worker.rs` | `Job`, `JobQueue`, `spawn_worker`, `Scheduler` |
| `assets.rs` | rust-embed 뷰/정적 파일, 템플릿 로더, `/public` 서빙 |

`src/cli.rs` + `stubs/*.stub`: 코드 생성·마이그레이션·시더 CLI. `src/app/`은 사용자 영역.

## 4. 요청 처리 상세

### 4.1 `Ctx` 추출 (`FromRequest<AppState>`)
1. 세션 추출 → 메서드/경로/Referer/Content-Type 보관.
2. 경로 파라미터(`Path<HashMap>`), 쿼리 파싱, 확장에서 `Claims`·`CsrfPending` 꺼냄.
3. GET/HEAD/OPTIONS 외 본문 파싱: `multipart`(필드·파일 분리) / `application/json`(`json_body`) / `urlencoded`(`post_data`). 크기 제한 `MAX_BODY_MB`.
4. `CsrfPending`이 있으면 `post_data["_csrf_token"]`와 세션 토큰 비교(불일치 403).
5. 웹 경로(`/api` 제외)면 CSRF 토큰을 확보. **GET에서만** 플래시/에러/이전 입력을 소비해 `ViewShared`에 저장 → `ctx.view()`는 동기로 동작.

### 4.2 뷰 렌더링
- 컨텍스트 = 기본 변수(`app_name`, `errors`, `flash`, `csrf_token()`, `csrf_field()`, `old(key, default)`) 위에 컨트롤러 데이터를 덮어쓰기.
- 개발: 요청마다 `path_loader(VIEW_DIR)`로 새 Environment(수정 즉시 반영). 릴리즈: `OnceLock`에 1회 구성한 Environment 복제 + 임베디드 로더. 요청별 값은 환경 전역이 아니라 **컨텍스트 값(함수)** 으로 주입해 캐시를 오염시키지 않는다.
- `Pager`는 `minijinja::Object` + `Serialize`(내부에서 `Value::from_object`)로 구현하여 `context!{ pager }`에서 `pager.links()` 호출 가능. 링크 쿼리스트링은 `serde_urlencoded` + HTML 이스케이프.

### 4.3 에러 모델
`AppError::{Message(500), Status(code,msg), Response(조기 응답)}`. 변환은 명시적 `From` 구현(sqlx, minijinja, io, serde_json, jsonwebtoken, argon2, 세션, `String/&str`, `(StatusCode,&str|String)`, `Response`). production에서는 500 상세를 숨기고 서버 로그에만 출력.

## 5. 데이터 계층

- `Model`: `TABLE`/`PRIMARY_KEY` 상수 + `find/all/insert/update/delete`. `insert/update`는 `&[(&str, V: ToString)]`(값 타입 단일) → 문자열 바인딩(MySQL 암묵 변환).
- `ModelBuilder`: where 절은 `AND` 결합, 연산자는 화이트리스트(`= <> > < LIKE`), 값은 항상 바인딩. 컬럼/정렬 식별자는 `[A-Za-z0-9_.]` 검증(첫 글자 숫자 불가) 후 실패 시 실행 단계에서 에러 반환. `ASC|DESC`만 허용.
- 페이지네이션: `COUNT(*)` 1회 + `LIMIT/OFFSET` 1회. `?page=N` (최소 1), 기존 쿼리 파라미터 유지.
- 마이그레이션: `sqlx::migrate!("./migrations")`를 바이너리에 내장(`build.rs`로 변경 감지). 파일명 `<14자리 타임스탬프>_<이름>.up.sql/.down.sql`. 롤백은 `_sqlx_migrations`에서 최근 2개 버전을 조회해 **직전 버전을 목표로** `undo` (sqlx의 `undo(target)`은 target보다 큰 모든 버전을 되돌리므로).
- 시간대: `TIMESTAMP` ↔ `chrono::DateTime<Utc>`. 서비스별 시간대 규칙은 상위 프로젝트 규칙을 따르며 프레임워크는 UTC로 매핑.

## 6. 보안 설계

| 위협 | 대응 |
|------|------|
| SQLi | 값 전부 바인딩, 식별자 검증, 연산자 화이트리스트 |
| XSS | MiniJinja 자동 이스케이프(`.html`), `\| safe`는 CSRF 필드·페이저 등 프레임워크 생성 HTML에만 사용 |
| CSRF | 세션 토큰(UUID v4). 폼 본문 / `X-CSRF-TOKEN` 헤더 검증, `/api/*` 제외 |
| 업로드 | 확장자 차단 목록(html,htm,xhtml,svg,xml,js,mjs,php,phtml,shtml)→422; UUID 파일명; `..` 경로 거부; 서빙 시 `nosniff` + `CSP: sandbox` + 활성 MIME은 octet-stream, 이미지 외 attachment |
| 인증 | Argon2 해시, 세션 쿠키(`SESSION_SECURE`), JWT HS256 고정·서명·만료 검증 |
| 시크릿 | `.env` gitignore, production에서 기본 JWT 시크릿이면 기동 거부 |
| 경로 탐색 | `/public/{*path}`에서 `..` 세그먼트 거부 |
| 정보 노출 | production 500 상세 숨김, 비밀번호 해시 `#[serde(skip_serializing)]` |

**알려진 보안 한계(과제):** CSRF 토큰 세션당 고정, `UploadedFile::store()` 단독으로는 파일 내용을 검사하지 않음(컨트롤러가 `is_valid_mime` 호출), `Referer` 기반 `redirect_back`(동일 출처 검증 없음). 

## 7. 실시간 · 백그라운드

- `RealtimeHub`: `tokio::sync::broadcast`(용량 1024). 느린 구독자는 Lagged로 건너뜀. SSE는 15초 keep-alive, 이벤트명 필터 지원. WebSocket은 `App::ws`로 소켓+상태를 핸들러에 전달.
- `JobQueue`: `mpsc(1024)` + 작업별 `tokio::spawn`, 실패 시 `1<<n`초 지수 백오프로 `max_retries`회. **비영속** — 종료 시 대기 작업 유실, 순서/중복 보장 없음.
- `Scheduler`: 6~7자리 크론(초 포함), 로컬 시간대 기준 다음 시각까지 sleep 후 실행. 프로세스마다 실행되므로 다중 인스턴스에서 중복.

## 8. 정적 파일 · 배포

- 개발(`debug_assertions`): `/public/*`를 디스크에서 읽음. 릴리즈: `EmbeddedPublic`에서 서빙하고 `uploads/`만 디스크(`Cache-Control` 각각 1일/1시간).
- 뷰는 개발 시 디스크, 릴리즈 시 `EmbeddedViews`(UTF-8 검증).
- 산출물: `target/release/aileno` 1개. 필요 런타임 조건: 환경변수, DB 접근, `public/uploads/` 쓰기 권한. `lto="thin"`, `strip=true`.
- 부팅 순서: 설정 로드 → DB 풀 연결 → (`AUTO_MIGRATE`) 마이그레이션 → 큐 워커 시작 → 라우터 구성 → (스케줄러) → listen.

## 9. CLI 설계

- `cli::handle_cli(start_server)`가 clap으로 파싱 후 서버 기동 클로저 또는 명령 실행. `make:*`는 DB·`.env` 없이 동작(DB 명령에서만 `DATABASE_URL` 요구).
- 생성기: `stubs/*.stub`(`include_str!`)의 `__NAME__/__SNAKE__/__TABLE__` 치환. 이름은 `[A-Za-z0-9_]`만 허용(경로 주입 방지), 기존 파일 덮어쓰기 거부, `make:auth`는 하나라도 존재하면 전체 중단.
- `register_mod`: `mod.rs`에 `pub mod x;` 중복 없이 추가. 시더는 `seeds/mod.rs`의 `// [MODULES]`/`// [MATCHES]` 마커에 모듈과 `"Pascal" | "snake"` 매칭을 삽입.

## 10. 테스트 · 품질 전략

| 계층 | 현황 | 계획 |
|------|------|------|
| 유닛 | 검증기, CLI 이름 변환 (5개) | `ModelBuilder` SQL 생성, `Pager`, JWT, 업로드 확장자 |
| 통합 | 수동 E2E(Docker MySQL: 가입·로그인·CSRF·업로드·페이지네이션·JWT·롤백) | `TestClient` 헬퍼로 자동화(F-19), CI에서 MySQL 컨테이너 |
| 정적 검사 | `cargo check` debug/release 경고 0 | `clippy`, `cargo fmt --check`, `cargo audit` CI 추가 |
| 성능 | 미측정 | `wrk`/`oha`로 정적 SSR·JSON·DB 조회 3시나리오 기준선 수립 후 PHP-FPM(CI4)과 비교 |

CI 제안: PR마다 `cargo fmt --check` → `cargo clippy -D warnings` → `cargo check --release` → `cargo test`. 테스트 DB는 `--tmpfs` + 내구성 비활성 옵션의 MySQL 컨테이너(컨테이너 러너는 사용자 정의 네트워크로 접속).

## 11. 기술 부채 · 개선 과제

1. **세션 영속화**: `MemoryStore` → MySQL/Redis 저장소(`tower-sessions-*`). 로그인 시 세션 ID 재발급.
2. **작업 큐 영속화 / 크론 단일 실행**: DB 기반 `jobs` 테이블 + `SELECT … FOR UPDATE SKIP LOCKED`, 크론은 DB 락.
3. **`Model` 값 타입 제약 해소**: 이종 값(`&str`/`&String`/숫자/`Option`)을 허용하는 `Value` 열거형 또는 매크로 `row!{}`. 현재는 슬라이스 요소 타입 단일.
4. **빌더 확장**: OR/그룹 조건, `IN`, 조인, 선택 컬럼, 소프트 삭제, 트랜잭션 헬퍼(`ctx.tx()`).
5. **관측성**: ✅ `tracing` 구조화 로그·요청 ID(`X-Request-Id`)·`/healthz`·`/readyz` 구현(`src/framework/observability.rs`). 남은 과제: 메트릭.
6. **템플릿 캐시 전략**: 개발 모드 요청마다 Environment 생성 비용 — 파일 mtime 기반 재사용 검토.
7. **프레임워크 크레이트 분리**: `framework`를 별도 lib 크레이트로 분리하면 `dead_code` 허용 없이 버전 관리 가능.
8. **업로드**: 매직바이트 검사, 용량/개수 제한 옵션, 외부 오리진·객체 스토리지 어댑터.
9. 보안 헤더(HSTS, X-Frame-Options 등) 기본 미들웨어. (Rate limiting / 로그인 잠금은 F-18로 구현 완료)
10. ~~**axum 0.8 마이그레이션**~~: 완료. 경로 문법은 `/{id}`·`/{*path}` 이며 옛 문법은 변환하지 않는다(#356).

## 12. 결정 기록 (ADR 요약)

| 결정 | 이유 |
|------|------|
| 컨트롤러 시그니처를 `fn(Ctx) -> AppResult`로 단일화 | CI4 감성 + AI 코딩 일관성 |
| `App`을 소유권 이동 빌더로 구현 | axum 라우터 조립과 자연스러움, 전역 필터 순서 문제 해결을 위해 `run()`에서 일괄 적용 |
| CSRF 폼 검증을 `Ctx` 추출 단계로 이동 | multipart 본문은 필터에서 안전하게 파싱 불가 → 이중 파싱 방지 |
| `ctx.view()` 동기화 | 플래시/CSRF를 요청 초기에 선읽기(GET 한정) → 컨트롤러 단순화 |
| 쿼리 매크로(`query!`) 미사용 | DB 없이 `cargo check` 가능, 동적 빌더 중심 설계 |
| 생성기 템플릿을 `stubs/` 파일로 분리 | `cli.rs` 가독성, 템플릿 수정 용이 |
| 프레임워크 `dead_code` 허용 | 바이너리 크레이트에서 공개 API 미사용 경고 억제(§11-7로 해소 예정) |
| 마이그레이션을 바이너리에 내장 | 단일 바이너리 배포 + 부팅 시 자동 적용 옵션 |
