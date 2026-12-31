# 테스트 (TestClient · TestDb)

`aileno` 의 `testing` feature 는 CI4 의 FeatureTest 처럼 라우트를 직접 호출하는 테스트 도구입니다. 서버를 띄우거나 포트를 열지 않고 `routes()` 결과에 요청을 보냅니다.

## 켜기

운영 바이너리에 들어가지 않도록 앱의 `[dev-dependencies]` 에서만 켭니다. DB 백엔드는 `[dependencies]` 쪽 설정을 따르므로 `default-features = false` 를 꼭 붙입니다(빼면 `mysql` 이 함께 켜져 다른 DB 를 쓰는 앱은 컴파일되지 않습니다).

```toml
[dev-dependencies]
aileno = { version = "0.5", default-features = false, features = ["testing"] }
```

## 첫 테스트

앱은 바이너리 crate 라 `tests/` 폴더에서 `routes()` 를 부를 수 없습니다. `src/feature_tests.rs` 를 만들고 `src/main.rs` 에 등록합니다. 뷰를 디스크에서 읽는 디버그 빌드 전용입니다.

```rust
// src/main.rs
#[cfg(all(test, debug_assertions))]
mod feature_tests;
```

```rust
// src/feature_tests.rs
use crate::framework::{
    config::AppConfig,
    core::App,
    testing::{test_db, TestClient},
};

#[tokio::test]
async fn login_then_write_post() {
    // test_db() 가 앱 마이그레이션을 적용하려면 먼저 등록해야 한다
    crate::resources::register();
    let Some(db) = test_db().await else { return };
    let config = AppConfig::get();
    let app = crate::routes(App::with_pool(config, db.pool.clone()), config);
    let mut client = TestClient::new(app.into_router()).csrf_source("/login");

    // 목록은 누구나 본다
    assert_eq!(client.get("/posts").await.status.as_u16(), 200);

    // 로그인 전 글쓰기는 로그인 화면으로 간다
    let res = client.post_form("/posts/store", &[("title", "새 글")]).await;
    assert_eq!(res.location(), Some("/login"));

    // 가입·로그인 필드는 앱의 폼에 맞춘다
    // client.post_form("/login", &[("email", "..."), ("password", "...")]).await;
}
```

로그인과 글쓰기 리다이렉트까지 실제로 도는 전체 코드는 저장소의 [`apps/aileno/src/feature_tests.rs`](https://github.com/aivance-kr/AILeno/blob/main/apps/aileno/src/feature_tests.rs) 에 있습니다.

## CSRF · 쿠키 · 리다이렉트

| 동작 | 사용법 |
|---|---|
| CSRF | `post_form`·`post_multipart` 가 토큰을 자동으로 붙입니다. 토큰은 `csrf_source("/login")` 로 지정한 페이지의 `csrf_field()` 에서 읽습니다(기본 `/`). 그 페이지에 `csrf_field()` 가 없으면 패닉합니다. |
| 토큰 누락 시험 | `post_form_no_csrf(..)` → 403 |
| 쿠키 | 응답의 `Set-Cookie` 를 다음 요청에 보냅니다. 로그인 상태가 유지되며 `cookie("id")` 로 읽습니다. 사용자를 나누려면 라우터를 `clone()` 해 클라이언트를 따로 만듭니다. |
| 리다이렉트 | 기본은 따라가지 않으므로 `res.location()` 으로 검증합니다. `follow_redirects(true)` 면 도착한 화면을 돌려줍니다(최대 10회). |
| JSON API | `json(Method::POST, "/api/..", &json!({..}))`, 토큰은 `bearer("<jwt>")` |
| 파일 업로드 | `post_multipart(path, &fields, &[FilePart { .. }])` |
| 접속 IP | `peer("10.0.0.1:4000")` (요청 제한·로그인 잠금 시험) |

## 테스트 DB

`test_db()` 는 테스트마다 빈 DB 를 만들어 앱의 마이그레이션을 적용하고, 테스트가 끝나면 지웁니다. 표를 더 만들려면 `db.exec_script("CREATE TABLE ..").await` 를 씁니다.

- **SQLite**: 임시 폴더에 파일을 만들어 DB 서버 없이 항상 돕니다.
- **MySQL · MariaDB · PostgreSQL**: 환경변수 `TEST_DATABASE_URL` 이 필요합니다. 운영 DB 를 보호하려고 DB 이름이 `_test` 로 끝나지 않으면 패닉하고, `DATABASE_URL` 은 쓰지 않습니다. 변수가 없으면 `None` 을 돌려주어 건너뛰지만, `CI` 환경변수가 있으면 실패합니다.

`TestDb` 는 테스트 함수 안에서 drop 되게 둡니다. 다른 스레드로 옮기면 그 스레드가 끝날 때까지 DB 가 남습니다.
