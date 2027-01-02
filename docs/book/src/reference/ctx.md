# Ctx (요청/응답 컨텍스트)

모든 컨트롤러 액션은 `ctx: Ctx` 하나만 받고 `AppResult`를 반환합니다. (`crates/aileno/src/core.rs`)

## 입력

| 메서드 | 반환 | 설명 |
|--------|------|------|
| `ctx.get("key")` | `Option<&String>` | URL 쿼리스트링 |
| `ctx.post("key")` | `Option<&String>` | urlencoded / multipart 텍스트 필드 |
| `ctx.input("key")` | `Option<&String>` | POST 우선, 없으면 GET |
| `ctx.param("id")` | `Option<&String>` | 라우트 파라미터 (`/posts/{id}`) |
| `ctx.param_or("id", err)?` | `T: FromStr` | 변환한 라우트 파라미터. 없거나 변환할 수 없으면 `err` 반환 (예: `(StatusCode::NOT_FOUND, "없음")`) |
| `ctx.file("key")` | `Option<&UploadedFile>` | 업로드 파일(첫 번째) |
| `ctx.files("key")` | `Option<&Vec<UploadedFile>>` | 같은 키의 모든 업로드 파일 |
| `ctx.json_body` | `Option<serde_json::Value>` | JSON 본문 |
| `ctx.json_input::<T>()?` | `T` | JSON 구조체 역직렬화 |
| `ctx.header("name")` | `Option<&str>` | 요청 헤더(첫 값). 클라이언트가 위조할 수 있음 |

기타 필드: `ctx.db`(`DbPool`), `ctx.cache`, `ctx.session`, `ctx.ip`, `ctx.path`, `ctx.method`, `ctx.query`, `ctx.post_data`, `ctx.referer`. `ctx.path`는 그룹 접두사를 포함한 전체 경로입니다.

## 응답

```rust
ctx.view("board/index.html", minijinja::context! { posts, title => "목록" })
ctx.redirect("/board")
ctx.redirect_back()
ctx.redirect_with("/board", "success", "저장되었습니다.").await   // 플래시 메시지 + 이동
ctx.redirect_back_with("error", "처리하지 못했습니다.").await      // 플래시 메시지 + 이전 페이지
ctx.api_ok(data, "조회 성공")
ctx.api_created(data, "생성됨")
ctx.api_fail(StatusCode::UNAUTHORIZED, "인증이 필요합니다.")
```

## 파일 업로드

```rust
if let Some(file) = ctx.file("thumbnail") {
    if !file.filename.is_empty() {
        let path = file.store("uploads/posts").await?; // "/public/uploads/posts/<uuid>.ext"
    }
}
```

저장 전에 `is_valid_ext`, `is_valid_mime`으로 허용 확장자·MIME을 먼저 검사하세요. `is_valid_mime`은 클라이언트가 보낸 MIME을 확인하고, 이미지·음성·영상은 파일 내용(시그니처)까지 확인하므로 이름만 `.png`인 스크립트는 걸러집니다. 문서·텍스트·`application/octet-stream`은 PC 환경에 따라 MIME이 달라져서 내용이 실행 파일일 때만 거부합니다. 가짜 PDF까지 막으려면 `detected_mime()`을 직접 비교하세요. 실제 형식은 `file.detected_mime()`으로 얻습니다(txt·csv처럼 시그니처가 없으면 `None`). 확장자 차단 목록(html, svg, xml, js, php 등)에 걸리면 422입니다.

## 에러 처리 (`AppError`)

`?`로 `sqlx`, `minijinja`, `io`, `serde_json` 등이 자동 변환(500)됩니다. DB 연결 풀이 고갈된 오류만 503 입니다. 상세 메시지는 `APP_ENV=development`에서만 노출됩니다.

```rust
let post = Post::find(&ctx.db, id).await?
    .ok_or((StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다."))?;
AppError::msg("..");
AppError::Status(StatusCode::FORBIDDEN, "권한 없음".into());
```

## 템플릿 헬퍼

`{{ csrf_field() | safe }}`, `{{ old('field', '기본값') }}`, `{{ errors.field }}`, `{{ flash.success }}` / `{{ flash.error }}`, `{{ pager.links() | safe }}`, `{{ file.size | size_label }}`(바이트 → `1.5 KB`).
