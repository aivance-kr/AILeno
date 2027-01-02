# Changelog

버전 정책: 0.x 동안 breaking 변경은 minor 를 올리고, 호환되는 수정은 patch 를 올린다. 1.0 이후 SemVer 를 따른다.

공개 API 정책: 0.x 동안 모든 `pub mod` 를 유지한다. 사용처가 적은 모듈(`jwt`, `validation`)을 줄이거나 이름을 바꿀 때도 아래 제거 정책에 따라 먼저 예고한다.

제거·MSRV 정책: 0.6.0 부터 공개 항목은 최소 한 minor 전에 `#[deprecated]` 로 예고한 뒤에만 제거한다. MSRV 는 minor 에서만 올리고 여기에 적는다. 자세한 내용과 버전별 업그레이드 방법은 [업그레이드와 버전 정책](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/upgrade.md)에 있다.

## [Unreleased]

업그레이드 방법은 [0.6 → 0.7](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/upgrade.md#06--07)에 있다.

### ⚠️ 호환성 깨짐 (Breaking)

- ⚠️ **axum 을 0.7 에서 0.8 로 올렸다. 라우트 경로는 `/:id` 대신 `/{id}`, `/*path` 대신 `/{*path}` 로 쓴다.** 옛 문법은 컴파일되지만 앱이 시작할 때 panic 으로 멈춘다. (#356)
  - 재노출하는 `aileno::axum` 도 0.8 이다. `ws::Message::Text`·`Binary` 에는 `.into()` 를 붙이고, `FromRequest` 를 직접 구현했다면 `#[async_trait]` 를 지운다. `Filter` 와 `Job` 은 그대로다.
  - `tower-sessions` 0.15, `tower-http` 0.7 로 함께 올렸다. 0.6 에서 저장한 세션은 그대로 읽는다.

### 추가

- DB 풀 설정: `DB_MIN_CONNECTIONS`·`DB_ACQUIRE_TIMEOUT_SECS`·`DB_IDLE_TIMEOUT_SECS`·`DB_MAX_LIFETIME_SECS`. 기본값은 지금까지의 동작과 같다.
- HTTP 시간 제한: `HEADER_TIMEOUT_SECS`(75), `BODY_TIMEOUT_SECS`(30), `REQUEST_TIMEOUT_SECS`(0 = 제한 없음) 환경 변수와 같은 이름의 `AppConfig` 필드. 액션 실행 제한을 넘으면 503 으로 응답하며, 업로드 수신·SSE·다운로드·WebSocket 은 대상이 아니다.

### 변경

- DB 연결 풀이 고갈되면 500 대신 503 으로 응답하고 오류 로그를 남긴다. DB 세션을 읽지 못한 요청도 로그인 화면으로 보내지 않고 503 으로 끝낸다.
- 요청 헤더를 75초 안에 다 보내지 않는 연결과 그동안 쉬는 keep-alive 연결을 닫고, 본문 전송이 30초 멈추거나 평균 500바이트/초보다 느리면 408 로 끊는다(slowloris 방어). 앞단 프록시의 유휴 연결 유지 시간이 75초보다 길면 줄여야 한다. 0 으로 두면 예전 동작이다.

## [0.6.0] - 2027-01-02

공개 API 는 0.5.0 과 같다. 버전만 올리면 되고, `make:auth` 를 쓴 앱은 아래 보안 항목을 직접 옮긴다.

### 변경

- 공개 항목 제거와 MSRV 인상 규칙을 정했다. 이 버전부터 공개 항목은 최소 한 minor 전에 `#[deprecated]` 로 예고한 뒤에만 제거한다. MSRV 는 1.94 그대로다. (#355)

### 보안

`make:auth` 가 만드는 `src/app/controllers/auth.rs` 를 고쳤다. **이미 만든 앱에는 적용되지 않으므로** 업그레이드 가이드의 "0.5 → 0.6" 을 보고 직접 고친다.

- 로그인: 없는 계정이어도 더미 해시를 계산한다. 응답 시간으로 가입 여부를 알아낼 수 있었다.
- 로그인·회원가입: Argon2 계산을 블로킹 스레드로 옮기고 동시에 4건까지만 실행한다. 로그인이 몰리면 다른 요청까지 멈출 수 있었다.
- 로그아웃: `GET` 대신 CSRF 토큰이 있는 `POST /logout` 으로 받는다. 다른 사이트의 링크로 로그아웃시킬 수 있었다.

## [0.5.0] - 2026-12-31

### ⚠️ 호환성 깨짐 (Breaking)

- ⚠️ **공개 타입 9개에 `#[non_exhaustive]` 를 붙였다.** 이후 변형·필드 추가가 앱을 깨지 않게 하기 위해서다. (#354)
  - enum `AppError`, `DbValue`, `SessionDriver`, `CacheDriver`, `Locale`: 변형을 모두 나열한 `match` 에는 `_ => ..` 가지를 더한다. `AppError::Status(..)` 처럼 값을 만드는 코드와 `==` 비교는 그대로 된다.
  - struct `CacheError`, `RouteInfo`, `RealtimeMessage`, `TestResponse`: 앱에서 직접 만들 수 없다. 프레임워크가 돌려준 값의 필드 읽기는 그대로 된다. 구조 분해에는 `..` 를 더한다 (`RealtimeMessage { event, data, .. }`, `CacheError(msg, ..)`).
  - `CacheError` 를 직접 만들어 돌려주던 코드는 `AppError::msg("..")` 를 쓴다.
- ⚠️ **Redis 드라이버가 `redis` feature 뒤로 옮겨졌고 기본으로 꺼져 있다.** Redis 를 쓰지 않는 앱의 빌드가 가벼워진다. (#354)
  - `.env` 의 `CACHE_DRIVER` 나 `SESSION_DRIVER` 가 `redis` 인 앱은 feature 를 켠다: `aileno = { version = "0.5", features = ["redis"] }`. DB 백엔드를 고르는 앱은 `default-features = false, features = ["postgres", "redis"]` 처럼 함께 적는다.
  - 켜지 않고 드라이버를 `redis` 로 두면 다른 저장소로 대체하지 않고 서버가 시작되지 않는다. 배포 전에 운영 `.env` 를 확인한다.
  - AINoto: 코드에서 두 타입을 쓰지 않고 `.env.example` 기본값도 `database`·`memory` 다. 다만 Redis 를 설정으로 고를 수 있게 안내하고 CI 에서 Redis 테스트를 돌리므로, 0.5 로 올릴 때 `redis` 를 켜야 지금 동작이 그대로 유지된다.
- ⚠️ **JWT 인증이 `jwt` feature 뒤로 옮겨졌고 기본으로 꺼져 있다.** (#354)
  - `aileno::jwt`(`Claims`, `create_jwt`, `revoke_jwt`, `JwtAuthFilter`), `Ctx::jwt_user`, `Ctx::revoke_jwt` 를 쓰는 앱은 feature 를 켠다: `aileno = { version = "0.5", features = ["jwt"] }`. 코드는 그대로 둔다.
  - `Ctx::auth_id()` 는 feature 와 상관없이 있다. 꺼져 있으면 항상 `None` 이다.
  - 개발 환경 외의 `JWT_SECRET` 기동 검사는 feature 와 상관없이 그대로다.
- ⚠️ **앱이 쓰지 않는 내부 항목을 공개 API 에서 뺐다.** 전체 목록과 이유는 [공개 API 감사](https://github.com/aivance-kr/AILeno/blob/main/docs/public-api-audit.md)에 있다. (#354)
  - 모듈 전체: `assets`, `cors`, `force_https`, `security_headers`, `session_file`, `session_redis`, `session_store`. 동작은 지금처럼 `.env` 로 고른다.
  - `cache`: `CacheStore`, `MemoryCache`, `RedisCache`, `Cache::new`. 캐시는 `ctx.cache` 나 `App::cache_handle()` 로 받는다. 앱이 만든 캐시 저장소는 더 끼울 수 없다.
  - `cli`: `Cli`, `Commands`. `cli::handle_cli` 는 그대로다.
  - `csrf`: `CSRF_FIELD_NAME`, `CSRF_HEADER_NAME`, `CsrfPending`, `get_or_create_csrf_token`. 뷰에서 `csrf_field()` 를 쓴다.
  - `db`: `rollback_latest`. `cargo spark migrate:rollback` 을 쓴다.
  - `dialect`: `EPOCH_NOW`, `interval`, `SKIP_LOCKED`, `check_url_scheme`. 시각 계산은 `utc_ago`·`utc_after` 로 바꾸고, 현재 epoch 초는 `chrono::Utc::now().timestamp()` 를 바인딩한다.
  - `jwt`: `verify_jwt`, `is_jwt_revoked`. 검증은 `JwtAuthFilter` 가 한다.
  - `observability`: `REQUEST_ID_HEADER`, `RequestId`, `LogFormat`, `UNMATCHED_PATH`, `log_path`, `request_log`, `healthz`, `readyz`. 요청 로그와 `/healthz`·`/readyz` 는 그대로 동작한다.
  - `theme`: `generation`, `asset_base`, `is_active`, `asset_rev`, `overlay_source`. `set_overlay` 와 템플릿 함수 `theme_asset()` 을 쓴다.
  - `worker`: `ensure_tables`, `spawn_worker`, `acquire_cron_lock`, `JobQueue::try_dispatch`. 작업은 `ctx.dispatch(..)` 로 넣는다.
  - 메서드: `AppState::jinja_env`, `AppState::base_jinja_env`, `App::into_router_with_store`, `App::queue_handle`, `RealtimeHub::sse_stream`. 라우터는 `App::into_router()`, SSE 는 `ctx.sse(..)` 를 쓴다.

## [0.4.0] - 2026-12-30

### ⚠️ 호환성 깨짐 (Breaking)

- **생성기(`cargo spark make:*`)가 만드는 코드의 import 경로가 바뀌었다.** `use axum::…`, `use argon2::…`, `use async_trait::…` 대신 `use crate::framework::axum::…` 처럼 aileno 가 재노출한 crate 를 쓴다. 이미 생성한 코드가 있는 앱은 둘 중 하나를 고르면 되고, 둘 다 동작한다. (#348)
  - import 를 `crate::framework::…` 로 바꾸고 `Cargo.toml` 에서 `axum`·`argon2`·`async-trait` 를 지운다.
  - 기존 import 와 의존성을 그대로 둔다. 이때 버전은 지금처럼 aileno 와 같아야 한다.
- **앱에서 `AppConfig { .. }` 리터럴로 설정을 만들 수 없다** (`#[non_exhaustive]`). `..base` 로 나머지를 채우는 방식도 컴파일되지 않는다. `let mut config = AppConfig::from_env();` 로 받아 필드를 바꾼다. 앞으로 설정 필드가 늘어도 앱 코드는 깨지지 않는다. `AppConfig::init()`·`AppConfig::get()` 과 필드 읽기는 그대로다. (#350)

### 추가

- `AppConfig::from_env()`: 전역 설정을 건드리지 않고 `.env`·환경변수로 새 설정 값을 만든다. (#350)
- `aileno::{axum, argon2, async_trait}` 재노출: 앱이 이 crate 들의 버전을 맞춰 적지 않아도 된다. (#348)
- `aileno::prelude`: 컨트롤러가 매번 쓰는 `App`·`AppError`·`AppResult`·`Ctx`·`Model` 을 한 번에 가져온다. (#348)
- SQLite 백엔드 (`sqlite` feature). DB 서버 없이 `sqlite://storage/app.db` 로 시작할 수 있다. WAL·외래 키·잠금 대기 5초를 기본으로 켜고 파일이 없으면 소유자 전용(0600)으로 만든다. `public/` 아래에는 만들지 않는다. 기본 feature 는 그대로 `mysql` 이다. (#346)
- `db::connect`, `dialect::{utc_ago, utc_after, begin_write}`: 세 DB 에서 같은 코드로 쓰는 연결·시각 계산·쓰기 트랜잭션 함수. SQLite 에는 `dialect::interval` 이 없으므로 시각 계산은 `utc_ago`·`utc_after` 를 쓴다. (#346)
- 생성기(`make:migration`·`make:auth`·`make:resource`)가 `migrations-<DB>` 폴더가 있으면 그 폴더에 마이그레이션을 만든다. 전에는 PostgreSQL 앱도 `migrations/` 에 만들어 적용되지 않았다. (#346)
- `testing` feature: 프레임워크 내부에서만 쓰던 `TestClient`·`TestDb`·`TestResponse`·`FilePart`·`test_db` 를 앱 테스트에 공개한다. 앱의 `routes()` 를 포트 없이 호출하고 CSRF 토큰·쿠키·리다이렉트를 처리한다. `[dev-dependencies]` 에서 켜며, 끄면 기존 빌드와 같다. (#347)
- `App::ws_with_ctx`: WebSocket 핸들러가 `Ctx`(헤더·세션·IP·경로 파라미터)를 받는다. 다른 사이트에서 연 연결은 `Origin` 검사로 403 거부한다. 기존 `App::ws`, `App::ws_with_limits` 는 그대로다. (#336)
- `Ctx::param_or`: 라우트 파라미터를 원하는 타입으로 변환하고, 없거나 변환할 수 없으면 넘긴 에러를 돌려준다. (#352)
- `Ctx::redirect_with`, `Ctx::redirect_back_with`: 플래시 메시지 저장과 이동을 한 번에 한다. 생성기(`make:controller`·`make:resource`·`make:auth`)도 이 메서드를 쓴다. (#352)
- `helpers::number::size_label` 과 뷰 필터 `size_label`: 바이트 수를 `1.5 KB` 처럼 표시한다. (#352)

### 변경

- 무중단 종료가 실행 중인 큐 작업과 크론도 기다린다. 종료 신호를 받으면 새 작업과 새 회차를 시작하지 않고, 실행 중인 것을 요청과 함께 `SHUTDOWN_TIMEOUT_SECS` 까지 기다린다. (#349)
  - 시간 안에 못 끝난 작업은 중단하고 바로 다시 실행할 수 있게 큐로 되돌린다. 끊긴 실행은 재시도 횟수에 넣지 않는다. 처음부터 다시 실행되므로 작업은 지금처럼 멱등해야 한다.
  - 시간 안에 못 끝난 크론은 중단하고 그 회차의 락을 지운다. 끊긴 회차를 다시 실행하지는 않으며 다음 회차부터 정상 실행된다.
  - 되돌리는 데 최대 2초가 더 걸릴 수 있다. 컨테이너·systemd 의 강제 종료 시간은 `SHUTDOWN_TIMEOUT_SECS` 보다 3초 이상 길게 둔다(Docker 기본값은 10초).

### 수정

- `TestDb` 의 임시 DB 삭제를 테스트 런타임이 끝난 뒤로 미뤘다. PostgreSQL 에서 인증 중이던 연결 하나 때문에 병렬 테스트가 60초까지 멈추던 문제를 해소한다. (#341)

## [0.3.1] - 2026-12-22

### 추가

- `App::ws_with_limits` 와 `WsLimits`: WebSocket 수신 메시지·프레임의 최대 크기를 지정한다. 기존 `App::ws` 는 그대로다(메시지 64MB, 프레임 16MB).

## [0.3.0] - 2026-12-22

### ⚠️ 호환성 깨짐 (Breaking)

- **`UploadedFile::is_valid_mime` 이 파일 내용도 검사한다.** 함수 시그니처는 그대로지만 전에 통과하던 파일이 거부될 수 있다.
  - 이미지·음성·영상: 내용의 시그니처도 허용 목록에 있어야 한다. 테스트에서 가짜 이미지 바이트를 쓰면 실제 시그니처로 바꾼다.
  - 문서·텍스트·`application/octet-stream`: 내용이 실행 파일일 때만 거부한다. 가짜 PDF 는 통과하므로 특정 형식이어야 하면 `detected_mime()` 으로 확인한다.
- `AppConfig` 에 `shutdown_timeout_secs` 필드가 생겼다. 구조체를 리터럴로 직접 만드는 코드는 필드를 추가해야 한다.

### 추가

- `UploadedFile::detected_mime()`: 파일 시그니처로 알아낸 실제 MIME.
- 무중단 종료: SIGTERM·Ctrl+C 를 받으면 새 연결을 막고 SSE 를 닫은 뒤, 처리 중인 요청을 `SHUTDOWN_TIMEOUT_SECS`(기본 10초)까지 기다린다. 이 버전에서는 실행 중인 큐 작업과 크론을 기다리지 않는다(다음 버전부터 기다린다, #349).

### 변경

- 핸들러·필터의 패닉이 연결 끊김 대신 500 응답이 된다. 상세 메시지는 개발 환경에서만 보인다.

## [0.2.0] - 2026-12-21

### ⚠️ 호환성 깨짐 (Breaking)

- **MSRV 1.89 → 1.94.** sqlx 0.9 가 요구한다. 워크스페이스 `rust-version = "1.94"`.
- **sqlx 0.8 → 0.9.1.** 앱 `Cargo.toml` 의 `sqlx` 도 `0.9.1` 로 올려야 한다(버전이 다르면 타입이 맞지 않는다).
- **`dialect::query` / `query_as` / `query_scalar` / `insert_id` 가 `impl sqlx::SqlSafeStr` 를 받는다.**
  - 문자열 리터럴(`&'static str`)은 그대로 넘긴다.
  - 런타임에 조립한 SQL 은 끼워 넣은 조각이 상수이거나 검증된 식별자인지 확인한 뒤 `sqlx::AssertSqlSafe(sql)` 로 감싼다. 값은 계속 `.bind()` 로 넘긴다.
  - 기존 `sqlx::query(&dialect::sql(..))` 패턴은 컴파일되지 않는다(sqlx 0.9 가 `&str`/`Cow` 를 거부). 위 `dialect::query*` 로 바꾼다.
  - `dialect::sql(..)` 은 그대로 남아 있다(변환된 문자열만 돌려준다).
- **jsonwebtoken 9 → 12** (`rust_crypto` 백엔드). `create_jwt`/`verify_jwt` 공개 시그니처는 그대로다.
  - 빈 `JWT_SECRET` 으로는 키를 만들 수 없다. 발급은 오류, 검증은 실패로 처리된다.
  - 앱이 `jsonwebtoken` 을 직접 쓰면 `EncodingKey`/`DecodingKey::from_secret` 이 이제 `Result` 를 돌려준다.

### 보안

- GHSA-h395-gr6q-cpjc (jsonwebtoken): 12.0 으로 해소.
- RUSTSEC-2023-0071 (rsa Marvin Attack): sqlx-mysql·jsonwebtoken 이 rsa 0.10 을 쓰면서 해소. `.cargo/audit.toml` 예외 제거.
- RUSTSEC-2026-0459 (libsqlite3-sys): 락파일 0.40 으로 해소(빌드 그래프에는 원래 없었다). 예외 제거.

### 변경

- `mysql` feature 가 `sqlx/mysql-rsa` 를 함께 켠다. sqlx 0.9 에서 RSA 가 별도 feature 로 분리되었고, aileno 는 TLS feature 를 켜지 않으므로 MySQL 8 `caching_sha2_password` 인증이 이 경로를 탄다.

## [0.1.1] - 2026-12-19
- crates.io README 보완: 문서 링크, 만든 이유, 코드 예제, 시작 방법, AINoto 실전 예제, 빈 프로젝트 설치 절차, feature 플래그

## [0.1.0] - 2026-12-19
- 최초 버전
- crates.io 게시 준비 (메타데이터, `include` 범위, CHANGELOG)
