# CI-Rust 웹 프레임워크 개발 매뉴얼 (AI 코딩 지침서)

이 프로젝트는 **CodeIgniter 4(CI4)의 생산성과 직관적인 문법**을 모방하여 자체 구축한 경량 Rust 풀스택 웹 프레임워크입니다.
새로운 기능을 구현할 때는 **반드시 아래 프레임워크 전용 API와 아키텍처 패턴만 사용**하세요. 생 Axum 추출기(`State`, `Form`, `Multipart`, `Json`)나 타 ORM(Diesel, SeaORM) 문법을 직접 작성하지 마세요.

---

## 1. 핵심 금지 및 필수 규칙 (Strict Rules)

1. **스캐폴딩 우선:** 새로운 모델, 컨트롤러, 필터, 마이그레이션 파일을 수동으로 생성하지 말고 반드시 `cargo spark` CLI를 먼저 실행하세요.
2. **통합 컨텍스트(`Ctx`) 강제:** 모든 컨트롤러 액션의 인자는 오직 `ctx: Ctx` 하나만 사용하며, 반환 타입은 `AppResult`입니다.
3. **CSRF 보안 필수:** HTML의 모든 `<form method="POST">` 내부에는 반드시 `{{ csrf_field() | safe }}`를 삽입하세요.
4. **컴파일 무결성:** 코드 작성 후 반드시 `cargo check`(필요 시 `cargo check --release`)를 실행하여 컴파일 에러와 경고를 모두 해결한 상태로 작업을 완료하세요. 테스트는 `cargo test`.
5. **프레임워크 코어 수정 금지:** `src/framework/`는 사용자 코드가 아닙니다. 기능이 부족하면 수정 전에 사용자에게 먼저 알리세요.
6. **SQL 안전:** 값은 반드시 `Model`/빌더의 바인딩 API로 전달하세요. 컬럼명·정렬 방향은 빌더가 식별자 검증을 하지만, 사용자 입력을 식별자로 직접 넘기지 마세요.
7. **업로드 안전:** 파일은 `file.store("uploads/<폴더>")`로만 저장하세요(확장자 차단 목록과 서빙 하드닝이 적용됨). 허용 확장자/MIME 검사(`is_valid_ext`, `is_valid_mime`)를 컨트롤러에서 먼저 수행하세요.
8. **비밀 정보:** `.env`는 커밋 금지, `.env.example`만 커밋. production에서는 `JWT_SECRET` 필수.
9. **로깅:** `println!/eprintln!` 대신 `tracing::{info,warn,error}!`를 사용하세요. 비밀번호·토큰·쿠키·쿼리스트링은 로그에 남기지 않습니다. 요청 로그·`X-Request-Id`·`/healthz`·`/readyz`는 프레임워크가 자동 제공합니다.

---

## 2. 디렉토리 구조 및 `cargo spark` CLI

```text
├── .env / .env.example      # 환경변수 (.env는 gitignore)
├── build.rs                 # migrations/ 변경 감지 (sqlx::migrate! 재빌드)
├── stubs/                   # spark 생성기 템플릿 (*.stub, 바이너리에 포함)
├── docs/                    # PRD.md, TRD.md
├── migrations/              # SQLx 마이그레이션 파일 (릴리즈 빌드 시 바이너리 내장)
├── public/                  # 정적 파일 (CSS, JS, 이미지) 및 uploads/
├── views/                   # MiniJinja HTML 템플릿 (layouts/base.html 상속)
└── src/
    ├── main.rs              # 라우트 등록, 필터 바인딩, 크론 스케줄러 등록
    ├── cli.rs               # spark CLI 구현체
    ├── framework/           # 프레임워크 코어 엔진 (수정 지양)
    └── app/                 # 비즈니스 로직 작성 영역
        ├── controllers/     # 요청 처리 및 응답 반환
        ├── models/          # DB 테이블 매핑 및 쿼리 로직
        ├── filters/         # 미들웨어 (인증, 권한, CSRF, JWT 등)
        ├── jobs/            # 비동기 백그라운드 작업 (Job 구현)
        └── database/seeds/  # 시더 (mod.rs의 [MODULES]/[MATCHES] 마커는 CLI가 사용 — 지우지 말 것)
```

### 자주 쓰는 CLI 명령어 (프로젝트 루트에서 실행)
- `cargo spark serve [--watch]` : 개발 서버 (`--watch`는 cargo-watch 필요)
- `cargo spark make:controller <이름>` : 컨트롤러 + `views/<이름>/index.html` 생성, `mod.rs` 자동 등록
- `cargo spark make:model <이름> [--table <테이블명>]` : 모델 생성 (테이블 기본값: 스네이크케이스 + `s`)
- `cargo spark make:filter <이름>` : `<이름>Filter` 생성 → `<이름>Filter::boxed()`로 바인딩
- `cargo spark make:job <이름>` : `<이름>Job` 생성 → `ctx.dispatch(<이름>Job { .. }).await`
- `cargo spark make:migration <이름>` : `migrations/<ts>_<이름>.up.sql/.down.sql` (`create_xxx`면 `xxx` 테이블 스텁)
- `cargo spark make:seeder <이름>` / `cargo spark db:seed <이름>` : 시더 생성 / 실행
- `cargo spark migrate` / `cargo spark migrate:rollback` : 마이그레이션 적용 / 최근 1건 롤백(.down.sql 필수)
- `cargo spark make:auth` : 세션 로그인/회원가입/`AuthFilter`/users 마이그레이션 일괄 생성

> 생성기는 `mod.rs`만 자동 등록합니다. **라우트는 `src/main.rs`에 직접 등록**하세요.

---

## 3. 코어 API 레퍼런스

### ① `Ctx` (통합 요청/응답 컨텍스트)
- **쿼리 & 폼 파라미터 조회:**
  - `ctx.get("key")` -> `Option<&String>` (URL 쿼리스트링 `?key=val`)
  - `ctx.post("key")` -> `Option<&String>` (`application/x-www-form-urlencoded` 또는 `multipart/form-data` 텍스트 필드)
  - `ctx.input("key")` -> `Option<&String>` (POST 우선 조회 후 없으면 GET 조회)
  - `ctx.file("key")` -> `Option<&UploadedFile>` (업로드된 파일 정보)
  - `ctx.json_body` -> `Option<serde_json::Value>` (JSON API 요청 본문), `ctx.json_input::<T>()?` (구조체 역직렬화)
  - `ctx.header("name")` -> `Option<&str>` (요청 헤더. 클라이언트가 위조할 수 있으므로 필터가 제거·설정한 헤더만 신뢰)
- **파일 저장 (`UploadedFile`):**
  - `let saved_path = file.store("uploads/board").await?;` (`public/uploads/board/<uuid>.ext`로 저장 후 웹 경로 `/public/uploads/board/<uuid>.ext` 반환)
- **라우트 파라미터:** `ctx.param("id")` -> `Option<&String>` (`/posts/:id`)
- **기타 필드:** `ctx.db`(MySqlPool), `ctx.path`, `ctx.method`, `ctx.query`, `ctx.post_data`, `ctx.referer`
- **유효성 검증 (Validation):**
  - 웹 폼용 (실패 시 자동 `redirect_back` + `errors` 플래시 + `old` 입력값 저장):
    ```rust
    ctx.validate_or_back(&[
        ("title", "required|min_length[2]|max_length[100]"),
        ("email", "required|valid_email"),
        ("age", "numeric"),
    ]).await?;
    ```
  - 지원 규칙: `required`, `min_length[N]`, `max_length[N]`, `valid_email`, `numeric`, `matches[field]`, `in_list[a,b]`, `regex_match[패턴]`, `valid_url`, `unique[table.col]`(수정 시 자기 행 제외: `unique[table.col,<id>]`, PK 컬럼명은 `id` 고정)
  - 규칙은 대괄호 밖의 `|`로만 나뉘므로 `regex_match[^(a|b)$]`처럼 패턴에 `|` 사용 가능. 잘못된 인자·패턴·식별자는 조용히 통과하지 않고 에러 로그 + 검증 실패 처리.
  - 메시지 로케일: `APP_LOCALE=ko|en`(기본 ko). 필드 라벨: 필드명에 `=` 라벨 부착 `("email=이메일", "required")` → 메시지의 필드명만 라벨로 치환(에러 키·`old()`는 `email` 그대로).
  - 커스텀 규칙: `Validator::register_rule("even_len", |val, arg, all_data| if ok { Ok(()) } else { Err("{field} 오류".into()) })` 를 서버 가동 전(`main.rs`)에 등록 후 `"even_len"`/`"even_len[인자]"`로 사용. `{field}`는 라벨로 치환.
  - `validate_or_back`은 비동기 경로라 `unique`(DB 조회, DB 오류는 500)까지 검사한다. 동기 `ctx.validate`/`Validator::validate`에서 `unique`는 실패 처리된다(조용히 통과 금지). 알 수 없는 규칙 이름도 실패 처리(오타 방지). `regex_match`는 부분 일치이므로 전체 일치는 `^…$`를 직접 쓴다. `valid_url`은 형식만 확인하며 SSRF·리다이렉트 방어용이 아니다.
- **세션 & 플래시 데이터 (`ctx.session`):**
  - `ctx.session.set("user_id", 123).await?;`
  - `let uid: Option<i64> = ctx.session.get("user_id").await;`
  - `ctx.session.remove("user_id").await?;`
  - `ctx.session.regenerate().await?;` (세션 ID 재발급 — **로그인 성공 직후, `user_id` 저장 전에 반드시 호출**해 세션 고정 공격 방어. `make:auth` 스캐폴딩에 포함)
  - `ctx.session.destroy().await;` (로그아웃 시 세션 완전 파기)
  - 저장소는 `SESSION_DRIVER=mysql`(기본, `sessions` 테이블을 부팅 시 자동 생성, 재시작 후에도 로그인 유지, 만료 세션 10분마다 자동 삭제) 또는 `memory`(DB 불필요, 재시작 시 초기화·단일 인스턴스 전용)
  - `ctx.session.set_flashdata("success", "저장되었습니다.").await?;` (다음 1회 요청 후 자동 소멸)
- **응답 반환 (`AppResult`):**
  - HTML 뷰 렌더링: `ctx.view("board/index.html", minijinja::context! { posts, title => "목록" })`
  - 페이지 이동: `ctx.redirect("/board")` / 이전 페이지: `ctx.redirect_back()`
  - REST API 성공: `ctx.api_ok(data, "조회 성공")`
  - REST API 실패: `ctx.api_fail(StatusCode::UNAUTHORIZED, "인증이 필요합니다.")`
- **실시간 푸시 & 비동기 큐:**
  - SSE 브로드캐스트: `ctx.broadcast("notice_created", "새 공지가 등록되었습니다.");`
  - 백그라운드 작업 등록: `ctx.dispatch(SendEmailJob { to, subject }).await;`
- **캐시 (`ctx.cache`):** 값은 JSON 직렬화. `CACHE_DRIVER=memory|redis`(기본 memory, redis는 `REDIS_URL`).
  - 조회+저장: `let v: T = ctx.cache.remember("posts:list", 300, || async { Ok::<_, AppError>(...) }).await?;` (TTL 초, 0=무기한)
  - 직접: `ctx.cache.get::<T>(k)` / `set(k, &v, ttl)` / `forget(k)` (쓰기 시 관련 키 무효화)
  - 원자적 카운터: `ctx.cache.incr(k, 1, ttl).await?` (TTL은 키 최초 생성 시에만 적용)

### ② `Model` & 체이닝 쿼리 빌더 (`src/framework/db.rs`)
- **모델 정의:**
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
- **CRUD 및 조회 메서드:**
  - 단건 조회: `Post::find(&ctx.db, id).await?` -> `Option<Post>`
  - 삽입: `let new_id = Post::insert(&ctx.db, &[("title", &title), ("content", &content)]).await?;`
  - 수정: `Post::update(&ctx.db, id, &[("title", &title)]).await?;`
  - 삭제: `Post::delete(&ctx.db, id).await?;`
  - 체이닝 조회:
    ```rust
    let list = Post::query()
        .where_eq("status", "published")
        .where_like("title", "%공지%")
        .order_by("id", "DESC")
        .limit(10)
        .get(&ctx.db)
        .await?;
    ```
  - 자동 페이지네이션 (URL `?page=N` 자동 인식 + 템플릿용 `pager` 객체 반환):
    ```rust
    let (posts, pager) = Post::query()
        .where_eq("status", "published")
        .order_by("id", "DESC")
        .paginate(&ctx, 10)
        .await?;
    ```

### ③ MiniJinja 템플릿 내장 전역 함수 (`views/*.html`)
템플릿에서는 컨트롤러가 넘긴 변수 외에 아래 헬퍼를 기본 사용할 수 있습니다.
- `{{ csrf_field() | safe }}` : `<input type="hidden" name="_csrf_token" value="...">` 출력
- `{{ old('field_name', '기본값') }}` : 폼 검증 실패 리다이렉트 시 직전 사용자 입력값 복원
- `{{ errors.field_name }}` : 해당 필드의 유효성 검증 실패 에러 메시지
- `{{ flash.success }}` / `{{ flash.error }}` : 1회성 플래시 메시지
- `{{ pager.links() | safe }}` : 이전/다음 및 페이지 번호 HTML 네비게이션 렌더링

---

### ④ 라우팅 · 필터 (`src/framework/core.rs`)
- `App`은 **빌더(소유권 이동)**입니다: `app.get(..).post(..).group(..)...run(addr).await` 처럼 체이닝하세요. `app.get(..);`만 쓰고 버리면 라우트가 사라집니다.
- 메서드: `get` `post` `put` `delete` `ws`, `group(prefix, &[필터..], |g| g.get(..))`, `global_filter(F::boxed())`, `with_scheduler(..)`. 경로 파라미터는 `/:id`.
- 필터는 `#[derive(Default)]` + `impl Filter`(`before`/`after`) 후 `XxxFilter::boxed()`로 바인딩. 배열의 **첫 필터가 먼저** 실행됩니다. `make:filter`를 쓰세요.
- `CsrfFilter`는 전역 등록(`/api/*`는 자동 제외). 폼은 `_csrf_token` 필드, HTMX/fetch는 `X-CSRF-TOKEN` 헤더(레이아웃 `hx-headers`에 이미 설정됨).
- **Rate limit**: `RateLimitFilter::from_config(app.cache_handle(), "global")`(또는 `build(cache, scope, max, window_secs, trust_proxy, fail_open)`)를 `global_filter`/`group`에 바인딩. 초과 시 429 + `Retry-After`(`/api`는 `api_fail` JSON 포맷). 첫 필터로 등록해 폭주 요청을 먼저 차단. `/public/*`은 제외. 캐시 오류 시 `RATE_LIMIT_FAIL_OPEN`(기본: development/dev/local/test만 true=통과, 그 외 모든 `APP_ENV`는 false=차단)에 따라 통과/차단. `scope`가 다르면 카운터 분리.
- **로그인 시도 제한**: 컨트롤러에서 `LoginThrottle::from_config(&ctx.cache)` → 인증 전 `attempt(email, &ctx.ip)`(한도 초과·캐시 오류면 `Err(대기초)` = fail-closed) → 성공 시 `clear`. 계정+IP 기준(타인이 남의 계정을 잠그지 못함). `make:auth` 스캐폴딩에 포함. `ctx.ip`는 `TRUST_PROXY=true`일 때만 `X-Forwarded-For`의 가장 오른쪽 값(신뢰 프록시 1단이 덧붙인 값) 신뢰(프록시 뒤에서만 켤 것).
- 보호 그룹 예: `.group("/admin", &[AuthFilter::boxed()], |g| g.get("/", admin::index))`

- **Wasm 필터** (`wasm` feature, `src/framework/wasm_filter.rs`): `Arc::new(WasmFilter::new(WasmFilter::options(dir), config.trust_proxy, &["x-user-id"])?)`를 바인딩. 실패 시 503(fail-closed), 디렉터리가 비면 통과하므로 `options.required` 지정. 상세: `docs/book/src/reference/filter.md`.

### ⑤ 에러 처리 (`AppError`)
- `?`로 `sqlx`, `minijinja`, `io`, `serde_json`, `jsonwebtoken`, `argon2`, 세션 에러가 자동 변환(500)됩니다. 상세 메시지는 `APP_ENV=development`에서만 응답에 노출됩니다.
- 상태 코드 지정: `.ok_or((StatusCode::NOT_FOUND, "없음"))?`, 직접 생성: `AppError::msg("..")`, `AppError::Status(code, msg)`.
- `ctx.validate_or_back(..).await?`는 실패 시 **이전 페이지 리다이렉트**로 조기 반환합니다(에러·이전 입력은 플래시 → `errors.field`, `old('field')`).

### ⑥ REST API · JWT
- 응답: `ctx.api_ok(data, msg)`(200), `api_created`(201), `api_fail(StatusCode, msg)`, `api_validation_errors(map)`(422).
- 인증: `JwtAuthFilter::boxed()` 그룹 안에서 `ctx.auth_id()` -> `Option<i64>`. 토큰 발급: `create_jwt(user_id, email)?`(HS256 고정, 만료 `JWT_EXPIRE_HOURS`, 토큰마다 고유 `jti`). 로그아웃·탈취 대응으로 토큰을 폐기하려면 그룹에 `JwtAuthFilter::with_revocation(app.cache_handle())`를 쓰고 로그아웃 액션에서 `ctx.revoke_jwt().await?`를 호출한다(`boxed()`는 폐기 목록을 보지 않음. 운영은 `CACHE_DRIVER=redis` 권장). 폐기 필터를 쓰면 `jti` 없는 예전 토큰은 거부된다(재로그인 필요). production의 `JWT_SECRET`은 32바이트 이상.
- `/api` 하위 경로는 세션/CSRF/플래시를 사용하지 않는 무상태 영역으로 취급됩니다.

### ⑦ 실시간 · 큐 · 크론
- SSE: 컨트롤러에서 `ctx.sse(Some("이벤트"))`, 발행은 `ctx.broadcast("이벤트", "<div>html</div>")` / `broadcast_json`. WebSocket: `app.ws("/ws", |socket, state| async move {..})`.
- **Job:** `make:job` 후 `ctx.dispatch(job).await`. 작업은 MySQL `queue_jobs` 테이블(부팅 시 자동 생성)에 JSON으로 저장되는 **영속 큐**입니다. Job 구조체는 `Serialize + Deserialize` derive 필수, `fn name() -> &'static str`(연관 함수, 한 번 정하면 변경 금지). **재시작 후에도 실행되려면 `main.rs`에서 `app.register_job::<XxxJob>()`로 등록**하세요(`run()`/`into_router` 전에). 실패 시 지수 백오프(1,2,4…초, 상한 1시간)로 `max_retries()`(기본 2)회 재시도하고, 한도 초과 시 `status='dead'` 행으로 남습니다(`last_error` 확인). 점유 후 5분 안에 끝나지 않으면 다른 워커가 되찾으므로 Job은 **멱등**하게 작성하세요(at-least-once).
- **크론:** `Scheduler::new().cron("이름", "0 0 3 * * *", |state| async move {..})` 후 `app.with_scheduler(s)`. 표현식은 **초 포함 6~7자리**. `cron_locks` 테이블(자동 생성)의 `(이름, 예정시각)` 락으로 다중 인스턴스에서도 회차당 1회만 실행됩니다(락 획득 실패·DB 오류 시 해당 회차는 건너뜀).

### ⑧ 모델 · 빌더 추가 사항
- 빌더: `where_eq` `where_ne` `where_gt` `where_lt` `where_like`, `order_by(col, "ASC"|"DESC")`, `limit(n)`, `offset(n)`, 종결: `get` `first` `count` `paginate(&ctx, per_page)`.
- `Model::all`, `find`, `insert`, `update`, `delete` 제공. `insert`/`update`의 값 슬라이스는 **모두 같은 타입**이어야 합니다(`&String`끼리 또는 `&str`끼리). 섞이면 컴파일 에러 → 전부 `.to_string()` 또는 `&String`으로 통일.
- 모델은 `Serialize` + `FromRow` derive 필요. `TIMESTAMP` 컬럼은 `chrono::DateTime<chrono::Utc>`로 매핑합니다(`NaiveDateTime` 사용 금지). 비밀번호 해시 필드엔 `#[serde(skip_serializing)]`.
- 모델 메서드(`find`, `insert` …)를 쓰는 파일에는 `use crate::framework::db::Model;` 필수.

### ⑨ 설정 (`.env`, `AppConfig`)
`APP_ENV` `APP_NAME` `APP_LOCALE`(ko|en, 기본 ko) `APP_HOST` `APP_PORT` `VIEW_DIR` `DATABASE_URL` `DB_MAX_CONNECTIONS` `AUTO_MIGRATE`(기본: production만 true) `SESSION_LIFETIME_HOURS` `SESSION_SECURE` `MAX_BODY_MB`(기본 20) `CORS_ORIGINS`(쉼표 구분, 비면 CORS off) `CORS_CREDENTIALS` `CORS_MAX_AGE_SECS` `SESSION_SAME_SITE`(strict|lax) `SECURITY_HEADERS`(기본 on) `SECURITY_FRAME_OPTIONS` `SECURITY_HSTS_MAX_AGE_SECS`(production+SESSION_SECURE면 1년) `SECURITY_CSP` `SECURITY_CSP_REPORT_ONLY`(기본 true) `FORCE_HTTPS`(프록시 뒤 `TRUST_PROXY=true`에서만, `FORCE_HTTPS_HOSTS` 필수) `JWT_REVOCATION_FAIL_OPEN`(개발 환경만 true) `JWT_SECRET` `JWT_EXPIRE_HOURS` `RATE_LIMIT_ENABLED` `RATE_LIMIT_MAX`(120) `RATE_LIMIT_WINDOW_SECS`(60) `LOGIN_MAX_ATTEMPTS`(5) `LOGIN_ATTEMPT_WINDOW_SECS`(900) `RATE_LIMIT_FAIL_OPEN`(개발 환경만 true) `TRUST_PROXY`(false). 운영에서 rate limit·로그인 잠금은 `CACHE_DRIVER=redis` 권장(메모리는 10,000개 상한 초과 시 퇴출). 코드에서는 `AppConfig::get()` 또는 `env("KEY", "기본값")`.

---

## 4. 표준 구현 예제 (Reference Implementation)

새로운 게시판이나 도메인 기능을 만들 때는 아래 표준 패턴을 그대로 따르세요.

### 예제 1: 컨트롤러 (`src/app/controllers/post_controller.rs`)
```rust
use crate::app::models::post::Post;
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model; // find/insert/query 등 사용 시 필수
use axum::http::StatusCode;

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

    ctx.session.set_flashdata("success", "게시글이 등록되었습니다.").await?;
    ctx.redirect("/posts")
}

/// 상세 조회
pub async fn show(ctx: Ctx) -> AppResult {
    let id: i64 = ctx.param("id").and_then(|v| v.parse().ok()).unwrap_or(0);
    let post = Post::find(&ctx.db, id)
        .await?
        .ok_or((StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다."))?;

    ctx.view("posts/show.html", minijinja::context! { post })
}
```

### 예제 2: 라우터 & 필터 바인딩 (`src/main.rs`)
```rust
use framework::{core::Filter, csrf::CsrfFilter, jwt::JwtAuthFilter};
use app::filters::auth::AuthFilter;

app.global_filter(CsrfFilter::boxed())
    // 공개 라우트
    .get("/posts", controllers::post_controller::index)
    .get("/posts/:id", controllers::post_controller::show)
    // 인증이 필요한 그룹 라우트 (CSRF는 전역 필터로 이미 적용됨)
    .group("/posts", &[AuthFilter::boxed()], |g| {
        g.get("/create", controllers::post_controller::create)
            .post("/store", controllers::post_controller::store)
            .post("/:id/delete", controllers::post_controller::delete)
    })
    // 모바일 앱용 무상태 JWT API 그룹 라우트
    .group("/api/v1", &[JwtAuthFilter::boxed()], |g| {
        g.get("/posts", controllers::api::post_api::index)
    })
    .run(&config.bind_addr())
    .await;
```

> 주의: `/posts/:id`(공개)와 `/posts` 그룹의 `/create` 같은 정적 경로가 겹치면 정적 경로가 우선합니다.

### 예제 3: 뷰 템플릿 (`views/posts/create.html`)
```html
{% extends "layouts/base.html" %}

{% block content %}
<h2>새 글 작성</h2>

{% if flash.error %}
  <div class="alert alert-danger">{{ flash.error }}</div>
{% endif %}

<form action="/posts/store" method="POST" enctype="multipart/form-data">
  {{ csrf_field() | safe }}

  <div>
    <label>제목</label>
    <input type="text" name="title" value="{{ old('title') }}">
    {% if errors.title %}<small class="error">{{ errors.title }}</small>{% endif %}
  </div>

  <div>
    <label>내용</label>
    <textarea name="content">{{ old('content') }}</textarea>
    {% if errors.content %}<small class="error">{{ errors.content }}</small>{% endif %}
  </div>

  <div>
    <label>썸네일 이미지</label>
    <input type="file" name="thumbnail" accept="image/*">
  </div>

  <button type="submit">등록하기</button>
</form>
{% endblock %}
```

---

## 5. 프로덕션 빌드 및 배포 규칙
- 릴리즈 빌드(`cargo build --release`) 시 `rust-embed`와 `sqlx::migrate!`가 `views/`, `public/`, `migrations/` 폴더를 실행 바이너리 내부에 자동 압축 내장합니다.
- 런타임에 사용자가 업로드하는 파일은 `public/uploads/` 경로에 저장되므로 운영 서버 배포 시 바이너리와 같은 디렉토리에 쓰기 권한이 있는 `public/uploads/` 폴더만 생성해 두면 됩니다.
- `APP_ENV=production`에서는 `AUTO_MIGRATE`가 기본 true(부팅 시 마이그레이션 적용)이고 `JWT_SECRET`이 없으면 기동이 거부됩니다.
- 개발 모드(`debug_assertions`)는 `views/`·`public/`을 디스크에서 실시간 로드(F5 즉시 반영), 릴리즈는 바이너리 내장입니다. 새 `views/` 파일을 추가한 뒤 릴리즈 빌드를 다시 해야 반영됩니다.

## 6. 알려진 제약 (AI가 가정하지 말 것)
- 세션 저장소는 기본 MySQL(`SESSION_DRIVER=mysql`)이라 재시작·다중 인스턴스에서도 유지됩니다. `memory`는 개발용 단일 인스턴스 전용입니다.
- SSE/WebSocket 브로드캐스트는 프로세스 내부 채널이라 다중 인스턴스 간에 전파되지 않습니다. (개선 과제: PRD/TRD 참고)
- Job은 at-least-once(재시작·점유 만료 시 재실행 가능), 크론은 DB 락으로 회차당 1회지만 실행 중 인스턴스가 죽으면 그 회차는 재실행되지 않습니다.
- `ainex-core`(비공개 git 의존성) 때문에 feature 를 꺼도 빌드에 `aivance-kr/aivance` 읽기 권한이 필요합니다. rev 를 올릴 때는 `tests/guests/ainex-filter/wit/` 도 같이 맞춥니다.
- DB는 MySQL 전용(SQLx `mysql`). 다른 DB 문법을 쓰지 마세요.
- 업로드 확장자 차단 목록(html, svg, xml, js, php 등)에 걸리면 422. SVG 업로드는 미지원.
- 기획/설계 배경: [`docs/PRD.md`](docs/PRD.md), [`docs/TRD.md`](docs/TRD.md), 원본 구상 `Rust와 PHP 프레임워크 방향성.txt`.

---

## 7. 프레임워크 위험과 AI 작업 규칙

이 프레임워크의 가치는 "AI가 안전하고 일관되게 코드를 쓰도록 좁은 길을 깔아주는 것"입니다(근거와 전체 표: [`README.md`](README.md)). 아래 위험을 AI가 키우지 않도록 작업 중 다음을 지키세요.

| 위험 | AI가 지킬 것 |
|------|--------------|
| **학습 데이터 없음** — 이 프레임워크를 AI가 사전 지식으로 알지 못함 | 이 문서의 API만 사용하고, 기억에 의존해 Axum/SQLx/타 프레임워크 문법을 추측하지 않습니다. 모르는 API는 `src/framework/`를 읽어 확인하거나 사용자에게 묻습니다. 코어 API가 바뀌면 같은 PR에서 이 문서를 갱신합니다. |
| **유지보수 부담** — 보안·세션·CSRF·업로드 직접 책임 | 보안 기능을 새로 직접 구현하지 말고 기존 필터·검증된 크레이트를 씁니다. 보안 동작을 바꾸면 통합 테스트로 고정합니다. 푸시 전 `cargo audit` 결과를 확인합니다. |
| **코어 비대화** — 기능이 늘면 "좁은 표면" 장점 상실 | `src/framework/`에 기능을 임의로 추가하지 않습니다. 실제 서비스에서 필요가 확인된 경우에만, 수정 전에 사용자에게 알리고 승인받습니다. 사용자 코드(`src/app/`)에서 해결 가능하면 거기서 해결합니다. |
| **이득이 증명되지 않음** | 생 Axum과의 성능·개발량 비교는 기능 완성 후 별도 수행 예정입니다. 그 전에는 "더 빠르다/더 안전하다"를 근거 없이 단정하지 않습니다. |
| **단일 프로세스 한계** — SSE/WS 브로드캐스트 등 | 다중 인스턴스 전제의 기능을 만들 때는 위 6장의 제약을 먼저 확인하고, 해당되면 사용자에게 알립니다. 큐 Job은 멱등하게, 크론은 회차 누락 가능성을 감안해 작성합니다. |
| **MySQL 전용** | MySQL 외 DB 문법을 쓰지 않습니다. 다른 DB 요구가 나오면 구현하지 말고 사용자와 먼저 상의합니다. |
| **AI 일관성 의존** | 스캐폴딩(`cargo spark`)을 먼저 쓰고, 완료 전 `cargo check`·`clippy -D warnings`·`cargo test`로 직접 검증합니다. 규약 위반이 반복되면 이 문서에 규칙으로 추가합니다. |

---

## 8. 로컬 검증 훅 · CI

- CI(`.github/workflows/ci.yml`)는 **`dev → main` 배포 PR에서만** 돈다. `feature → dev` 전 검증은 로컬 훅이 담당한다.
- 클론당 1회 활성화: `git config core.hooksPath .githooks`
  - `pre-commit`: 스테이징된 `*.rs`를 `cargo fmt`로 자동 정리·재스테이징
  - `pre-push`: `fmt --check` → `clippy -D warnings` → `check --release` → `wasm` feature(wasmtime 미포함 확인·clippy·테스트) → `test` → `audit`(설치 시). `main` 직접 푸시 차단, 문서 전용 변경은 생략
  - 긴급 우회: `SKIP_HOOKS=1 git push ...`
