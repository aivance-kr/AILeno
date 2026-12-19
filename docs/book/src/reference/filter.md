# 라우팅과 필터

(`crates/aileno/src/core.rs`) `App`은 **빌더(소유권 이동)**입니다. `app.get(..);`만 쓰고 버리면 라우트가 사라지니 체이닝하세요.

```rust
app.global_filter(CsrfFilter::boxed())
    .get("/posts", controllers::post_controller::index)
    .get("/posts/:id", controllers::post_controller::show)
    .group("/posts", &[AuthFilter::boxed()], |g| {
        g.get("/create", controllers::post_controller::create)
            .post("/store", controllers::post_controller::store)
    })
    .group("/api/v1", &[JwtAuthFilter::boxed()], |g| {
        g.get("/posts", controllers::api::post_api::index)
    })
    .run(&config.bind_addr())
    .await;
```

메서드: `get` `post` `put` `delete` `ws`, `group(prefix, &[필터..], |g| ..)`, `global_filter(..)`, `with_scheduler(..)`, `register_job::<J>()`. 정적 경로가 `/:id`와 겹치면 정적 경로가 우선합니다.

## 필터 작성

`cargo spark make:filter Auth` 후 `before`/`after`를 구현하고 `AuthFilter::boxed()`로 바인딩합니다. 배열의 **첫 필터가 먼저** 실행됩니다.

```rust
use crate::framework::core::{AppSession, Filter};
use async_trait::async_trait;
use axum::{
    extract::Request,
    response::{IntoResponse, Redirect, Response},
};

/// 세션 로그인 필수 필터 (`make:auth`가 생성하는 AuthFilter와 같은 형태)
#[derive(Default)]
pub struct AuthFilter;

#[async_trait]
impl Filter for AuthFilter {
    // Err(Response)를 반환하면 그 응답으로 즉시 종료
    async fn before(&self, _req: &mut Request, session: &AppSession) -> Result<(), Response> {
        if session.get::<i64>("user_id").await.is_none() {
            return Err(Redirect::to("/login").into_response());
        }
        Ok(())
    }
    // 응답 후처리가 필요하면 `async fn after(&self, res: &mut Response)`를 구현
}
```

## 내장 필터

| 필터 | 용도 |
|------|------|
| `CsrfFilter` | 전역 등록. 폼은 `_csrf_token` 필드, HTMX/fetch는 `X-CSRF-TOKEN` 헤더. `/api/*`는 자동 제외 |
| `RateLimitFilter::from_config(app.cache_handle(), "global")` | 요청 제한. 초과 시 429 + `Retry-After`. `scope`가 다르면 카운터 분리 |
| `JwtAuthFilter` | 무상태 API 인증 ([REST API · JWT](api-jwt.md)) |

Rate limit은 첫 필터로 등록해 폭주 요청을 먼저 차단하세요. `/public/*`은 제외됩니다. 캐시 오류 시 `RATE_LIMIT_FAIL_OPEN`(개발 환경만 기본 true)에 따라 통과/차단합니다.

## 로그인 시도 제한

```rust
let throttle = LoginThrottle::from_config(&ctx.cache);
if let Err(wait_secs) = throttle.attempt(&email, &ctx.ip).await { /* 잠금 */ }
// 로그인 성공 시
throttle.clear(&email, &ctx.ip).await;
```

계정+IP 기준이라 타인이 남의 계정을 잠글 수 없으며 한도 초과·캐시 오류는 fail-closed입니다. `make:auth` 스캐폴딩에 포함됩니다.
`ctx.ip`는 `TRUST_PROXY=true`일 때만 `X-Forwarded-For`의 가장 오른쪽 값을 신뢰합니다.

## Wasm 필터

인증·접근 정책을 [ai-Nex](https://github.com/aivance-kr/aivance/tree/dev/ainex) `http-filter` 플러그인(`.wasm`)으로 실행합니다. 파일을 바꾸면 재시작 없이 반영됩니다. `wasm` feature 로만 컴파일됩니다(Rust 1.97 이상).

```rust
use aileno_wasm::WasmFilter; // 앱 Cargo.toml 에 aileno-wasm 의존 추가
use std::sync::Arc;

let mut options = WasmFilter::options("plugins");
options.required = vec!["10_auth.wasm".into()];
let auth = WasmFilter::new(options, config.trust_proxy, &["x-user-id"])?;
app.group("/api/me", &[Arc::new(auth)], |g| g.get("/", me)); // me: ctx.header("x-user-id")
```

- 플러그인은 `*.wasm` 파일명 순으로 실행됩니다. `next` 는 요청 헤더를 덮어쓰고, `respond` 는 그 응답으로 즉시 끝냅니다. 잘못된 상태 코드·헤더는 500 입니다.
- 실행 실패(트랩, 시간·연산량·메모리 상한 초과)는 기본이 **차단(503)** 입니다. `options.on_error` 로 바꿉니다.
- `trusted_headers` 의 헤더는 클라이언트가 보낸 값을 먼저 제거합니다. 핸들러가 믿는 헤더는 모두 여기에 적으세요.
- **디렉터리가 비어 있으면 모두 통과합니다.** 꼭 있어야 하는 파일은 `options.required` 에 적으세요. 교체 실패 시에는 이전 플러그인을 유지합니다.
- 디렉터리 쓰기 권한은 인증 우회 권한입니다. 배포 계정만 쓰게 하고, 같은 파일시스템의 임시 파일을 `mv` 해 교체하세요.
- 요청 본문과 세션은 플러그인에 넘기지 않습니다. 경로는 퍼센트 디코딩하지 않은 원본입니다. `Authorization`·`Cookie` 를 포함한 모든 헤더는 넘어가므로 믿을 수 있는 플러그인만 넣으세요.

예제 실행: ai-Nex 저장소의 `ainex/` 에서 `cargo build --release --target wasm32-wasip2 -p bearer-auth` 한 뒤 `bearer_auth.wasm` 을 `plugins/10_auth.wasm` 으로 복사합니다.

```bash
WASM_FILTER_DIR=plugins WASM_DEMO_TOKEN=demo-token cargo run --features wasm
```

```bash
curl -H "Authorization: Bearer demo-token" http://127.0.0.1:3000/api/wasm/me
```

> `ainex-core` 는 비공개 git 의존성입니다. cargo 는 feature 를 꺼도 소스를 해석하므로 빌드하는 모든 환경에 `aivance-kr/aivance` 읽기 권한이 필요합니다(`gh auth setup-git`). CI 는 `AINEX_READ_TOKEN` secret 을 씁니다.
