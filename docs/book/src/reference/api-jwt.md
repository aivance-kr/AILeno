# REST API · JWT

## 응답 헬퍼

| 메서드 | 상태 |
|--------|------|
| `ctx.api_ok(data, msg)` | 200 |
| `ctx.api_created(data, msg)` | 201 |
| `ctx.api_fail(StatusCode, msg)` | 지정 |
| `ctx.api_validation_errors(map)` | 422 |

`/api` 하위 경로는 세션·CSRF·플래시를 쓰지 않는 무상태 영역입니다.

## JWT 인증

JWT 는 `jwt` feature 로 빌드해야 합니다. 없이 빌드하면 `aileno::jwt`, `ctx.jwt_user`, `ctx.revoke_jwt`가 없고 `ctx.auth_id()`는 항상 `None`입니다.

```toml
[dependencies]
aileno = { version = "0.6", features = ["jwt"] }
```

```rust
// 토큰 발급 (HS256 고정, 만료 JWT_EXPIRE_HOURS, 토큰마다 고유 jti)
let token = create_jwt(user.id, &user.email)?;

// 보호 그룹 안에서
let uid: Option<i64> = ctx.auth_id();
```

- 그룹에 `JwtAuthFilter::boxed()`를 바인딩합니다.
- 로그아웃·탈취 대응으로 토큰을 폐기하려면 `JwtAuthFilter::with_revocation(app.cache_handle())`를 쓰고 로그아웃 액션에서 `ctx.revoke_jwt().await?`를 호출합니다. `boxed()`는 폐기 목록을 보지 않습니다.
- 폐기 필터를 쓰면 `jti` 없는 예전 토큰은 거부됩니다(재로그인 필요).
- 폐기 목록 조회 실패 시 동작은 `JWT_REVOCATION_FAIL_OPEN`(개발 환경만 기본 true)입니다. 운영은 `CACHE_DRIVER=redis`를 권장합니다.
- 개발 환경(`development`/`dev`/`local`/`test`)이 아니면 `JWT_SECRET`은 **32바이트 이상**이어야 하며, 없거나 공개된 예시 값이면 기동이 거부됩니다.
