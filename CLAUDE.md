# CI-Rust 웹 프레임워크 개발 매뉴얼 (AI 코딩 지침서)

이 프로젝트는 **CodeIgniter 4(CI4)의 생산성과 직관적인 문법**을 모방하여 자체 구축한 경량 Rust 풀스택 웹 프레임워크입니다.
새로운 기능을 구현할 때는 **반드시 아래 프레임워크 전용 API와 아키텍처 패턴만 사용**하세요. 생 Axum 추출기(`State`, `Form`, `Multipart`, `Json`)나 타 ORM(Diesel, SeaORM) 문법을 직접 작성하지 마세요.

---

## 1. 핵심 금지 및 필수 규칙 (Strict Rules)

1. **스캐폴딩 우선:** 새로운 모델, 컨트롤러, 필터, 마이그레이션 파일을 수동으로 생성하지 말고 반드시 `cargo spark` CLI를 먼저 실행하세요.
2. **통합 컨텍스트(`Ctx`) 강제:** 모든 컨트롤러 액션의 인자는 오직 `ctx: Ctx` 하나만 사용하며, 반환 타입은 `AppResult`입니다.
3. **CSRF 보안 필수:** HTML의 모든 `<form method="POST">` 내부에는 반드시 `{{ csrf_field() | safe }}`를 삽입하세요.
4. **컴파일 무결성:** 코드 작성 후 반드시 `cargo check`를 실행하여 컴파일 에러와 경고를 모두 해결한 상태로 작업을 완료하세요.

---

## 2. 디렉토리 구조 및 `cargo spark` CLI

```text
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
        └── jobs/            # 비동기 백그라운드 작업 및 크론 태스크
```

### 자주 쓰는 CLI 명령어
- `cargo spark serve` : 개발 서버 실행 (포트 및 DB 자동 연결)
- `cargo spark make:controller <이름>` : `src/app/controllers/<이름>.rs` 생성
- `cargo spark make:model <이름> --table <테이블명>` : `src/app/models/<이름>.rs` 생성
- `cargo spark make:filter <이름>` : `src/app/filters/<이름>.rs` 생성
- `cargo spark make:migration <이름>` : `migrations/<타임스탬프>_<이름>.sql` 생성
- `cargo spark migrate` : 대기 중인 DB 마이그레이션 실행
- `cargo spark db:seed` : 초기 더미/시드 데이터 삽입
- `cargo spark make:auth` : 기본 세션 기반 로그인/회원가입 스캐폴딩

---

## 3. 코어 API 레퍼런스

### ① `Ctx` (통합 요청/응답 컨텍스트)
- **쿼리 & 폼 파라미터 조회:**
  - `ctx.get("key")` -> `Option<&String>` (URL 쿼리스트링 `?key=val`)
  - `ctx.post("key")` -> `Option<&String>` (`application/x-www-form-urlencoded` 또는 `multipart/form-data` 텍스트 필드)
  - `ctx.input("key")` -> `Option<&String>` (POST 우선 조회 후 없으면 GET 조회)
  - `ctx.file("key")` -> `Option<&UploadedFile>` (업로드된 파일 정보)
  - `ctx.json_body` -> `Option<serde_json::Value>` (JSON API 요청 본문)
- **파일 저장 (`UploadedFile`):**
  - `let saved_path = file.store("uploads/board").await?;` (`public/uploads/board/<uuid>.ext`로 저장 후 웹 경로 `/public/uploads/board/<uuid>.ext` 반환)
- **유효성 검증 (Validation):**
  - 웹 폼용 (실패 시 자동 `redirect_back` + `errors` 플래시 + `old` 입력값 저장):
    ```rust
    ctx.validate_or_back(&[
        ("title", "required|min_length[2]|max_length[100]"),
        ("email", "required|valid_email"),
        ("age", "numeric"),
    ]).await?;
    ```
  - 지원 규칙: `required`, `min_length[N]`, `max_length[N]`, `valid_email`, `numeric`, `matches[field]`
- **세션 & 플래시 데이터 (`ctx.session`):**
  - `ctx.session.set("user_id", 123).await?;`
  - `let uid: Option<i64> = ctx.session.get("user_id").await;`
  - `ctx.session.remove("user_id").await?;`
  - `ctx.session.set_flashdata("success", "저장되었습니다.").await?;` (다음 1회 요청 후 자동 소멸)
- **응답 반환 (`AppResult`):**
  - HTML 뷰 렌더링: `ctx.view("board/index.html", minijinja::context! { posts, title => "목록" })`
  - 페이지 이동: `ctx.redirect("/board")` / 이전 페이지: `ctx.redirect_back()`
  - REST API 성공: `ctx.api_ok(data, "조회 성공")`
  - REST API 실패: `ctx.api_fail(StatusCode::UNAUTHORIZED, "인증이 필요합니다.")`
- **실시간 푸시 & 비동기 큐:**
  - SSE 브로드캐스트: `ctx.broadcast("notice_created", "새 공지가 등록되었습니다.");`
  - 백그라운드 작업 등록: `ctx.dispatch(SendEmailJob { to, subject }).await;`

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
// 공개 라우트
app.get("/posts", controllers::post_controller::index);
app.get("/posts/:id", controllers::post_controller::show);

// 인증 + CSRF 보호가 필요한 그룹 라우트
app.group("/posts", &[AuthFilter::boxed(), CsrfFilter::boxed()], |g| {
    g.get("/create", controllers::post_controller::create);
    g.post("/store", controllers::post_controller::store);
    g.post("/:id/delete", controllers::post_controller::delete);
});

// 모바일 앱용 무상태 JWT API 그룹 라우트
app.group("/api/v1", &[JwtAuthFilter::boxed()], |g| {
    g.get("/posts", controllers::api::post_api::index);
});
```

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

