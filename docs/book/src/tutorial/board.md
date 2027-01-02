# 게시판 만들기

로그인한 사용자가 글을 쓰고, 누구나 목록·상세를 보는 게시판을 만듭니다. 목표는 **첫 CRUD를 1시간 안에** 완성하는 것입니다.
[설치와 첫 실행](../guide/getting-started.md)을 마친 상태에서 시작합니다.

> **⚠️ 배포 디렉터리(`~/AILeno`)에서 따라 하지 마세요.** 마이그레이션이 운영 DB에 적용되어 다음 배포·재시작 때 운영 서버가 뜨지 않습니다. [설치와 첫 실행](../guide/getting-started.md)처럼 별도 디렉터리와 별도 DB를 씁니다.

## 1. 스캐폴딩

생성기를 먼저 씁니다. 파일을 손으로 만들지 마세요. SQLite로 시작했다면 이 문서의 `cargo spark`를 모두 `cargo spark-sqlite`로 바꿔 실행합니다.

```bash
cargo spark make:auth                      # 로그인/회원가입 + AuthFilter + users 마이그레이션
cargo spark make:migration create_posts    # posts 테이블 스텁
cargo spark make:model Post --table posts
cargo spark make:controller Post
```

## 2. 테이블 정의

생성된 `migrations/<ts>_create_posts.up.sql`에 컬럼을 추가합니다.

```sql
CREATE TABLE IF NOT EXISTS posts (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    title VARCHAR(150) NOT NULL,
    content TEXT NOT NULL,
    image_path VARCHAR(255) NOT NULL DEFAULT '',
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
```

> 위 SQL은 MySQL·MariaDB용입니다. SQLite(`cargo spark-sqlite`)나 PostgreSQL로 빌드했다면 `migrations-sqlite/`(또는 `migrations-postgres/`)에 생성된 스텁의 `id`·`created_at` 줄은 그대로 두고 `title`, `content`, `image_path` 세 줄만 사이에 추가합니다.

`.down.sql`에는 `DROP TABLE IF EXISTS posts;`를 넣고 적용합니다.

```bash
cargo spark migrate
```

## 3. 모델

`src/app/models/post.rs`의 내용을 아래 코드로 모두 바꿉니다. `TIMESTAMP`는 `DateTime<Utc>`입니다.

```rust
use crate::framework::db::Model;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub content: String,
    pub image_path: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl Model for Post {
    const TABLE: &'static str = "posts";
}
```

## 4. 컨트롤러

`src/app/controllers/post.rs`에 목록·작성 폼·저장·상세를 구현합니다.

```rust
use crate::app::models::post::Post;
use crate::framework::axum::http::StatusCode;
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;

/// 목록 (페이지네이션)
pub async fn index(ctx: Ctx) -> AppResult {
    let (posts, pager) = Post::query().order_by("id", "DESC").paginate(&ctx, 10).await?;
    ctx.view("post/index.html", minijinja::context! { posts, pager })
}

/// 작성 폼
pub async fn create(ctx: Ctx) -> AppResult {
    ctx.view("post/create.html", minijinja::context! {})
}

/// 저장 (검증 + 업로드 + INSERT + 플래시)
pub async fn store(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[
        ("title=제목", "required|min_length[2]|max_length[150]"),
        ("content=내용", "required|min_length[5]"),
    ])
    .await?;

    let title = ctx.post("title").unwrap().to_string();
    let content = ctx.post("content").unwrap().to_string();

    let mut image_path = String::new();
    if let Some(file) = ctx.file("thumbnail") {
        if !file.filename.is_empty() {
            if !file.is_valid_ext(&["jpg", "jpeg", "png", "gif", "webp"])
                || !file.is_valid_mime(&["image/jpeg", "image/png", "image/gif", "image/webp"])
            {
                return ctx.api_fail(StatusCode::UNPROCESSABLE_ENTITY, "이미지 파일만 올릴 수 있습니다.");
            }
            image_path = file.store("uploads/posts").await?;
        }
    }

    Post::insert(
        &ctx.db,
        &[("title", &title), ("content", &content), ("image_path", &image_path)],
    )
    .await?;

    ctx.redirect_with("/posts", "success", "게시글이 등록되었습니다.").await
}

/// 상세
pub async fn show(ctx: Ctx) -> AppResult {
    let not_found = (StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다.");
    let id: i64 = ctx.param_or("id", not_found)?;
    let post = Post::find(&ctx.db, id).await?.ok_or(not_found)?;
    ctx.view("post/show.html", minijinja::context! { post })
}
```

> 컨트롤러 액션의 인자는 `ctx: Ctx` 하나, 반환은 `AppResult`입니다. `?`로 DB·템플릿 에러가 500으로 변환됩니다.

## 5. 뷰

뷰는 `make:controller Post`가 만든 `views/post/` 폴더에 둡니다(`index.html`은 이미 있으니 내용을 바꿉니다). 폴더 이름은 컨트롤러 이름(`post`)을 따르고, URL(`/posts`)과 테이블(`posts`)만 복수형입니다.

`views/post/create.html` — 모든 POST 폼에 `csrf_field()`가 필수입니다.

```html
{% extends "layouts/base.html" %}

{% block content %}
<h2>새 글 작성</h2>

{% if flash.error %}<div class="alert alert-danger">{{ flash.error }}</div>{% endif %}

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

`views/post/index.html` — 목록과 페이지 링크입니다.

```html
{% extends "layouts/base.html" %}

{% block content %}
<h2>게시글 목록</h2>
<a href="/posts/create">새 글 작성</a>
<ul>
  {% for post in posts %}
  <li><a href="/posts/{{ post.id }}">{{ post.title }}</a></li>
  {% endfor %}
</ul>
{{ pager.links() | safe }}
{% endblock %}
```

`views/post/show.html` — 상세 화면입니다.

```html
{% extends "layouts/base.html" %}

{% block content %}
<h2>{{ post.title }}</h2>
{% if post.image_path %}<img src="{{ post.image_path }}" alt="">{% endif %}
<p>{{ post.content }}</p>
<a href="/posts">목록</a>
{% endblock %}
```

## 6. 라우트 등록

생성기는 `mod.rs`만 등록하므로 라우트는 `src/main.rs`(앱 폴더 기준)에 직접 추가합니다. 먼저 파일 위쪽에 필터를 가져옵니다.

```rust
use app::filters::auth::AuthFilter;
```

그다음 `routes()`의 `.get("/", home)` 바로 다음 줄에 아래를 끼워 넣습니다. `make:auth`가 만든 로그인 라우트, 공개 라우트, 로그인이 필요한 그룹 순서입니다.

```rust
        .get("/login", app::controllers::auth::login_form)
        .post("/login", app::controllers::auth::login_process)
        .get("/register", app::controllers::auth::register_form)
        .post("/register", app::controllers::auth::register_process)
        .post("/logout", app::controllers::auth::logout)
        .get("/posts", app::controllers::post::index)
        .get("/posts/{id}", app::controllers::post::show)
        .group("/posts", &[AuthFilter::boxed()], |g| {
            g.get("/create", app::controllers::post::create)
                .post("/store", app::controllers::post::store)
        })
```

`/posts/{id}`와 `/posts/create`가 겹치면 정적 경로가 우선합니다.

로그아웃은 `POST`만 받습니다. 주소창이나 링크로는 동작하지 않으므로 뷰에 버튼을 둡니다.

```html
<form method="POST" action="/logout">
  {{ csrf_field() | safe }}
  <button type="submit">로그아웃</button>
</form>
```

## 7. 확인

먼저 검사합니다.

```bash
cargo check && cargo clippy --all-targets -- -D warnings && cargo test
```

통과하면 서버를 띄웁니다. 서버는 `Ctrl+C`로 끝낼 때까지 실행됩니다.

```bash
cargo spark serve
```

`http://127.0.0.1:3000`의 `/register`로 가입 → `/login`에서 로그인(로그인하면 첫 화면으로 이동) → 주소창에 `/posts/create`를 입력해 글 작성 → `/posts`에서 목록과 페이지네이션을 확인합니다.

`Address already in use`로 서버가 뜨지 않거나, 폼을 보낼 때 `CSRF 세션 토큰이 없거나 만료되었습니다.`(403)가 나오면 [설치와 첫 실행](../guide/getting-started.md)의 포트·여러 앱 안내를 확인하세요.

## 다음 단계

- 수정·삭제를 추가하려면 `Post::update` / `Post::delete`와 `POST /posts/{id}/delete` 라우트를 그룹에 등록하세요.
- 목록이 느리면 [캐시](../reference/cache.md)의 `remember`로 감싸고 쓰기 때 `forget`하세요.
- 알림 메일 같은 후속 작업은 [큐](../reference/queue.md)로 분리하세요.
