# 업그레이드와 버전 정책

aileno 를 다음 minor 로 올릴 때 볼 문서입니다. 변경 전체 목록은 [CHANGELOG](https://github.com/aivance-kr/AILeno/blob/main/crates/aileno/CHANGELOG.md)에 있고, 여기에는 앱에서 **무엇을 바꿔야 하는지**만 적습니다.

## 버전 정책

- 0.x 동안 breaking 변경은 minor 를, 호환되는 수정은 patch 를 올립니다. 1.0 이후에는 SemVer 를 따릅니다.
- 한 번에 한 minor 씩 올립니다. 이 문서의 안내는 0.4 → 0.5 부터 있고, 그 이전 구간은 CHANGELOG 의 "호환성 깨짐" 항목을 봅니다.

### 공개 항목 제거 (deprecation)

0.6.0 부터 적용합니다.

- 공개 항목은 **최소 한 minor 전에** `#[deprecated]` 로 예고한 뒤에만 제거합니다. 0.6 에서 예고한 항목은 빨라도 0.7 에서 제거합니다.
- 예고에는 시작 버전과 대체 방법을 적습니다: `#[deprecated(since = "0.6.0", note = "utc_ago 를 쓰세요")]`. CHANGELOG 에도 같은 내용을 적습니다.
- 이름 변경도 제거입니다. 새 이름을 먼저 추가하고 옛 이름은 예고한 채로 한 minor 이상 남겨 둡니다.
- 예고 기간에는 앱이 그대로 컴파일되고 경고만 나옵니다. `-D warnings` 로 빌드하는 앱은 이 경고가 오류가 되므로, 올릴 때 함께 고칩니다.

0.5.0 의 제거는 이 규칙을 정하기 전이라 예고 없이 이루어졌습니다.

### 최소 Rust 버전 (MSRV)

- 현재 `aileno` 의 MSRV 는 **Rust 1.94** 입니다(`Cargo.toml` 의 `rust-version`).
- MSRV 는 minor 에서만 올리고 patch 에서는 올리지 않습니다. 올릴 때는 CHANGELOG 의 호환성 깨짐 항목에 이전 버전, 새 버전, 이유를 적습니다.
- `wasm` 기능(`aileno-wasm`)은 wasmtime 때문에 Rust 1.97 이상이 필요합니다.
- CI 는 최신 안정 버전으로 테스트하고, `aileno` 를 바꾸는 PR 에서는 Rust 1.94.0 으로도 빌드합니다(`.github/workflows/msrv.yml`). MySQL, PostgreSQL, SQLite 를 각각 기본 구성과 `redis`·`jwt`·`testing` 을 켠 구성으로 확인합니다.
- 이 검사는 저장소의 `Cargo.lock` 에 고정된 의존성 기준입니다. 앱에서 의존성을 더 새 버전으로 올리면 그 의존성이 더 높은 Rust 를 요구할 수 있습니다.

## 0.6 → 0.7

axum 이 0.7 에서 0.8 로 올라 **라우트 경로 문법이 바뀌었습니다.** 경로 파라미터나 와일드카드를 쓰는 앱은 반드시 고쳐야 합니다.

### 라우트 경로 바꾸기 (자동 치환)

| 0.6 | 0.7 |
|------|------|
| `/posts/:id` | `/posts/{id}` |
| `/files/*path` | `/files/{*path}` |

> ⚠️ 옛 문법은 **컴파일은 되지만 앱이 시작할 때 panic 으로 멈춥니다.** `cargo check` 만으로는 찾을 수 없습니다.

앱의 `Cargo.toml` 이 있는 폴더에서 실행합니다. 라우트를 다른 파일에도 등록했다면 그 파일도 함께 적습니다.

```bash
sed -i.bak -E 's#/:([A-Za-z_][A-Za-z0-9_]*)#/{\1}#g; s#/\*([A-Za-z_][A-Za-z0-9_]*)"#/{*\1}"#g' src/main.rs && rm src/main.rs.bak
```

바꾼 줄을 확인한 뒤 라우트를 실제로 등록해 봅니다. 남은 옛 경로가 있으면 이 명령이 panic 메시지로 알려 줍니다.

```bash
git diff src/main.rs
```

```bash
cargo spark routes
```

`ctx.param("id")` 처럼 값을 읽는 코드와 브라우저가 쓰는 URL 은 그대로입니다.

### WebSocket 메시지 만들기

`Message::Text` 는 `String` 대신 `Utf8Bytes` 를, `Message::Binary` 는 `Vec<u8>` 대신 `Bytes` 를 담습니다. 보낼 때 `.into()` 를 붙입니다.

```rust
socket.send(Message::Text(text.into())).await
```

### axum 을 직접 의존하는 앱

`Cargo.toml` 에 `axum`, `tower-sessions`, `tower-http` 를 직접 적었다면 `0.8`, `0.15`, `0.7` 로 올립니다. `crate::framework::axum` 만 쓴다면 할 일이 없습니다. axum 의 `FromRequest`·`FromRequestParts` 를 직접 구현했다면 그 `impl` 의 `#[async_trait]` 를 지웁니다. `Filter` 와 `Job` 구현에는 그대로 둡니다.

로그인 세션은 저장 형식이 같아서 업그레이드해도 유지됩니다.

### 느린 연결 차단 확인하기

서버가 느리거나 쉬는 연결을 기본으로 끊습니다. 코드 수정은 필요 없습니다.

- 프록시가 앱과의 유휴 연결을 75초 이상 유지한다면 그보다 짧게 줄이거나 `HEADER_TIMEOUT_SECS` 를 늘립니다([설명](deployment.md#느린-연결과-처리-시간-제한)).
- 본문 전송이 30초 넘게 멈추는 클라이언트가 있다면 `BODY_TIMEOUT_SECS` 를 늘립니다. 0이면 예전처럼 제한하지 않습니다.

## 0.5 → 0.6

공개 API 는 0.5.0 과 같아서 버전만 올리면 됩니다.

### 버전 올리기 (자동 치환)

앱의 `Cargo.toml` 이 있는 폴더에서 실행합니다. crates.io 버전으로 적은 앱:

```bash
sed -i.bak -E '/^aileno(-wasm)? *=/s/"0\.5(\.[0-9]+)?"/"0.6"/' Cargo.toml && rm Cargo.toml.bak
```

git 태그로 적은 앱:

```bash
sed -i.bak -E '/^aileno(-wasm)? *=/s/tag = "v0\.5\.[0-9]+"/tag = "v0.6.0"/' Cargo.toml && rm Cargo.toml.bak
```

### 로그인 코드 고치기 (`make:auth` 를 쓴 앱)

`make:auth` 가 만든 파일은 앱의 코드라서 aileno 버전을 올려도 바뀌지 않습니다. 고치지 않아도 컴파일과 동작은 그대로지만 아래 보안 문제가 남습니다.

`src/app/controllers/auth.rs` 를 [새 생성 코드](https://github.com/aivance-kr/AILeno/blob/main/crates/aileno/stubs/auth/auth_controller.rs.stub)와 비교해 옮깁니다.

1. **해시 함수:** `HASH_SLOTS`, `run_hashing`, `hash_password`, `verify_password` 를 추가하고 `login_process` 와 `register_process` 가 이 함수를 쓰게 합니다. 없는 계정도 같은 계산을 거치고, 계산이 다른 요청을 막지 않습니다. 앱에 `tokio` 의존성이 필요합니다.
2. **로그아웃 라우트:** `src/main.rs` 의 `.get("/logout", ..)` 을 `.post("/logout", ..)` 으로 바꿉니다.
3. **로그아웃 링크:** 뷰의 `<a href="/logout">` 을 아래 폼으로 바꿉니다. 남겨 둔 링크는 405 를 돌려줍니다.

```html
<form method="POST" action="/logout">
  {{ csrf_field() | safe }}
  <button type="submit">로그아웃</button>
</form>
```

## 0.4 → 0.5

대부분의 앱은 버전과 feature 만 바꾸면 됩니다. 실제 앱 [AINoto](https://github.com/aivance-kr/AINoto) 는 소스 수정 없이 올라갔습니다([측정 기록](#측정-기록-ainoto)).

### 1. 버전 올리기 (자동 치환)

앱의 `Cargo.toml` 이 있는 폴더에서 실행합니다. crates.io 버전으로 적은 앱:

```bash
sed -i.bak -E '/^aileno(-wasm)? *=/s/"0\.4(\.[0-9]+)?"/"0.5"/' Cargo.toml && rm Cargo.toml.bak
```

git 태그로 적은 앱:

```bash
sed -i.bak -E '/^aileno(-wasm)? *=/s/tag = "v0\.4\.[0-9]+"/tag = "v0.5.0"/' Cargo.toml && rm Cargo.toml.bak
```

### 2. feature 켜기 (판단 필요)

`redis` 와 `jwt` 가 기본에서 빠졌습니다. 아래에 해당하면 `aileno` 의존성의 `features` 에 더합니다.

| 조건 | 더할 feature | 빠뜨리면 |
|---|---|---|
| 운영·개발 `.env` 중 하나라도 `CACHE_DRIVER=redis` 또는 `SESSION_DRIVER=redis` | `redis` | **컴파일은 되고 서버가 시작되지 않는다** |
| 앱을 설치하는 사람이 Redis 를 고를 수 있게 안내한다 | `redis` | 위와 같다 |
| `aileno::jwt`, `ctx.jwt_user()`, `ctx.revoke_jwt()` 를 쓴다 | `jwt` | 컴파일 오류(E0432, E0599) |

```toml
aileno = { version = "0.5", default-features = false, features = ["postgres", "redis"] }
```

`redis` 는 컴파일러가 잡아 주지 못합니다. 배포 전에 서버의 `.env` 를 직접 확인합니다.

```bash
grep -nE '^(CACHE|SESSION)_DRIVER=' .env
```

### 3. 컴파일 오류 고치기 (호출부 수정)

`cargo check --all-targets` 를 실행하고 오류 코드로 찾습니다. 앱이 여러 DB 를 지원하면 DB feature 마다 확인합니다.

| 오류 | 원인 | 고치는 방법 |
|---|---|---|
| E0004 `_` not covered | `AppError`, `DbValue`, `SessionDriver`, `CacheDriver`, `Locale` 의 변형을 모두 나열한 `match` | `_ => ..` 가지를 더한다 |
| E0638 `..` required | `RealtimeMessage`, `RouteInfo`, `TestResponse` 구조 분해 | 끝에 `..` 를 더한다 |
| E0603 `CacheError` is private | `CacheError(..)` 를 직접 만듦 | `AppError::msg("..")` 를 쓴다 |
| E0432, E0603, E0624 | 공개 API 에서 빠진 모듈·타입·메서드 | 아래 대체 표를 본다 |

| 빠진 항목 | 대체 |
|---|---|
| `dialect::interval` | `dialect::utc_ago`, `dialect::utc_after` |
| `dialect::EPOCH_NOW` | `chrono::Utc::now().timestamp()` 를 바인딩 |
| `db::rollback_latest` | `cargo spark migrate:rollback` |
| `MemoryCache`, `RedisCache`, `CacheStore`, `Cache::new` | `ctx.cache`, `App::cache_handle()` |
| `csrf::get_or_create_csrf_token` 등 `csrf` 상수 | 뷰의 `csrf_field()` |
| `jwt::verify_jwt`, `jwt::is_jwt_revoked` | `JwtAuthFilter` |
| `App::into_router_with_store` | `App::into_router()` |
| `RealtimeHub::sse_stream` | `ctx.sse(..)` |
| `JobQueue::try_dispatch`, `App::queue_handle` | `ctx.dispatch(..)` |

여기 없는 항목은 CHANGELOG 의 0.5.0 절에 모두 있습니다. 이름만 바꾸면 되는 항목은 없어서 소스용 자동 치환 명령은 제공하지 않습니다.

### 4. 확인

```bash
cargo check --all-targets && cargo test
```

그다음 운영과 같은 `.env` 로 한 번 실행해 `/readyz` 가 200 을 돌려주는지 봅니다. 2번의 `redis` 누락은 이 단계에서만 드러납니다.

### 측정 기록 (AINoto)

2027-01-01, AINoto `dev` (`3976c8e`) 를 aileno 0.4.0 에서 0.5.0 으로 올린 기록입니다.

| 항목 | 결과 |
|---|---|
| 수정 파일 | 3개 (`Cargo.toml` 2줄, `README.md` 1줄, `Cargo.lock`). 소스 수정 0개 |
| 컴파일 오류·경고 | 0건 (SQLite, MySQL + wasm, PostgreSQL 빌드 각각) |
| 시작부터 테스트 통과까지 | 7분 42초. 이 중 전체 테스트가 약 5분(세 DB 를 동시에 실행) |
| 테스트 | SQLite 692개, MySQL + wasm 689개, PostgreSQL 689개 모두 통과 |
| 실행 확인 | 메모리 캐시와 Redis(캐시·세션) 설정으로 각각 실행해 `/readyz`, `/`, `/login` 이 200 |

변경을 세 종류로 나누면 다음과 같습니다.

- **자동 치환:** 버전 태그 2줄.
- **호출부 수정:** 없음. AINoto 는 0.5.0 에서 빠진 항목을 쓰지 않는다.
- **판단 필요:** `redis` feature 1건. 켜지 않아도 컴파일은 되지만 `CACHE_DRIVER=redis` 로 실행하면 시작하지 못한다. AINoto 는 Redis 를 선택지로 안내하므로 켰다.

시간은 AI 코딩 도구로 작업한 값이고 CHANGELOG 를 읽은 시간은 들어 있지 않습니다. 앱 하나의 결과이므로 0.5.0 에서 빠진 항목을 쓰는 앱은 3번 단계만큼 더 걸립니다.
