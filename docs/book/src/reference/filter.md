# 라우팅과 필터

(`src/framework/core.rs`) `App`은 **빌더(소유권 이동)**입니다. `app.get(..);`만 쓰고 버리면 라우트가 사라지니 체이닝하세요.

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
