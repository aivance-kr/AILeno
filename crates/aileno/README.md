# aileno

[![crates.io](https://img.shields.io/crates/v/aileno.svg)](https://crates.io/crates/aileno)
[![docs.rs](https://img.shields.io/docsrs/aileno)](https://docs.rs/aileno)
[![License](https://img.shields.io/crates/l/aileno.svg)](https://github.com/aivance-kr/AILeno/blob/main/LICENSE)

**Rust 속도 + CodeIgniter 4 감성의 초경량 풀스택 웹 프레임워크** (Axum · SQLx · MiniJinja 기반)

An ultra-lightweight full-stack web framework combining Rust's raw speed with the intuitive simplicity of CodeIgniter 4.

```rust
pub async fn index(ctx: Ctx) -> AppResult {
    let (posts, pager) = Post::query().order_by("id", "DESC").paginate(&ctx, 10).await?;
    ctx.view("post/index.html", context! { posts, pager })
}
```

## 📚 문서

| 문서 | 내용 |
|------|------|
| [**사용 설명서 (mdBook)**](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/SUMMARY.md) | 전체 목차 |
| [빈 프로젝트에서 직접 설치하기](#빈-프로젝트에서-직접-설치하기) | crates.io 의 `aileno` 로 새 앱 만들기 (이 문서) |
| [설치와 첫 실행](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/guide/getting-started.md) | 요구사항, DB 준비, 첫 실행 |
| [프로젝트 구조와 spark CLI](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/guide/structure.md) | 폴더 구조, `cargo spark` 명령 |
| [게시판 튜토리얼](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/tutorial/board.md) | 로그인·글쓰기·목록·상세를 처음부터 |
| API 레퍼런스 | [Ctx](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/ctx.md) · [Model·쿼리 빌더](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/model.md) · [검증](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/validation.md) · [라우팅·필터](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/filter.md) · [세션](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/session.md) · [캐시](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/cache.md) · [큐·크론](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/queue.md) · [REST·JWT](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/api-jwt.md) · [SSE·WebSocket](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/realtime.md) · [설정(.env)](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/config.md) |
| [배포 가이드](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/deployment.md) | 릴리즈 빌드, 환경변수, 프록시, 다중 인스턴스 |
| [실전 예제: AINoto](https://github.com/aivance-kr/AINoto) | aileno 로 만든 게시판 엔진 전체 소스 |
| [CI4와 성능 비교](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/benchmark-ci4.md) | 같은 게시판 API의 처리량·지연 측정 |
| [AI 코딩 가이드 (CLAUDE.md)](https://github.com/aivance-kr/AILeno/blob/main/CLAUDE.md) | CI-Rust Web Framework Development Manual (AI Coding Guide): AI 코딩 도구용 개발 규칙·폴더 구조·`cargo spark` 명령 |
| [Rust API 문서 (docs.rs)](https://docs.rs/aileno) | 타입·함수 시그니처 |
| [CHANGELOG](https://github.com/aivance-kr/AILeno/blob/main/crates/aileno/CHANGELOG.md) | 버전 정책과 변경 내역 |

## 왜 만들었나

**1. PHP/CI4의 생산성은 좋지만 구조적 한계가 있습니다.**
요청마다 프로세스가 사라지는 구조라 실시간 통신·상시 워커·높은 동시성에 약하고, 운영하려면 php-fpm·Supervisor·crontab·Redis 같은 부가 인프라를 따로 관리해야 합니다.

**2. Rust 웹 프레임워크는 빠르지만 CI4 개발자에게 낯섭니다.**
Axum·Actix 등은 추출기·제네릭·트레이트 바운드 조합을 요구해 "컨트롤러 하나 만들기"까지의 거리가 멉니다.

**3. 그래서 둘을 합쳤습니다.**
CI4의 폴더 구조·Model·Filter·Validation·spark CLI 감성을 그대로 두고, 엔진만 Rust(Axum + Tokio + SQLx)로 바꿨습니다. 결과물은 **실행 파일 1개**이며, 웹 서버 + 작업 큐 워커 + 크론 + 마이그레이션이 함께 돕니다.

**4. 그리고 AI가 코드를 쓰는 시대를 위해 만들었습니다.**
사람이 타이핑을 덜 하는 가치는 AI 시대에 약해졌습니다. aileno의 진짜 목적은 **AI 코딩 도구(Claude Code 등)가 안전하고 일관되게 코드를 쓰도록 "좁은 길"을 깔아주는 규약 계층**입니다.

- **좁은 API 표면** — 컨트롤러는 항상 `fn(ctx: Ctx) -> AppResult`. AI가 고를 선택지가 적어 스타일이 흔들리지 않습니다.
- **보안 기본값 강제** — CSRF, 세션 ID 재발급, SQL 바인딩·식별자 검증, 업로드 확장자 차단, 로그인 시도 제한, JWT 알고리즘 고정이 내장되어 AI가 빠뜨려도 안전합니다.
- **컴파일러가 리뷰어** — 타입 검사와 `cargo check`·`clippy`가 AI의 실수를 즉시 잡습니다.
- **규칙 문서 일원화** — 저장소의 [`CLAUDE.md`](https://github.com/aivance-kr/AILeno/blob/main/CLAUDE.md)와 [`.claude/rules/`](https://github.com/aivance-kr/AILeno/tree/main/.claude/rules)를 AI 지침서로 그대로 쓸 수 있습니다.

같은 게시판 읽기 API를 CI4에서 옮겨 측정했을 때 단순 조회는 1.7~4배, 목록(조인+카운트)은 최대 19배의 처리량 차이가 났습니다([측정 상세](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/benchmark-ci4.md)).

## 특징

| 영역 | 내용 |
|------|------|
| 요청/응답 | 통합 컨텍스트 `Ctx` 하나로 쿼리·폼·JSON·파일·세션·경로 파라미터·응답 처리 |
| DB | SQLx 기반 `Model` + 체이닝 쿼리 빌더 + 자동 페이지네이션 (SQLite · MySQL 8 · MariaDB 10.6+ · PostgreSQL) |
| 폼 | 파이프(`\|`) 규칙 검증, 실패 시 자동 리다이렉트 + `old()` 입력 복원 |
| 보안 | 세션 CSRF(폼/multipart/헤더), JWT(HS256 고정, `jwt` feature), Argon2, 업로드 확장자 차단·서빙 하드닝, rate limit |
| 세션 | `SESSION_DRIVER=database\|redis\|file\|memory` (기본: DB 저장, 재시작 후에도 유지) |
| 뷰 | MiniJinja 템플릿. 개발 중엔 F5로 즉시 반영, 운영은 바이너리에 내장 |
| 실시간/백그라운드 | SSE·WebSocket 브로드캐스트, 내장 작업 큐(재시도), 코드 기반 크론(다중 인스턴스 분산 락) |
| 관측성 | `tracing` 로그(pretty/json), 요청당 1줄 로그 + `X-Request-Id`, `/healthz`·`/readyz` |
| 개발 도구 | `cargo spark` CLI: 스캐폴딩, 마이그레이션, 시더, `make:auth`, `make:resource`(CRUD 일괄) |

## 코드 맛보기

```rust
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;

/// 저장: 검증 실패 시 이전 페이지로 돌아가 에러와 입력값을 복원한다
pub async fn store(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[
        ("title=제목", "required|min_length[2]|max_length[150]"),
        ("content=내용", "required|min_length[5]"),
    ])
    .await?;

    let title = ctx.post("title").unwrap().to_string();
    let content = ctx.post("content").unwrap().to_string();
    Post::insert(&ctx.db, &[("title", &title), ("content", &content)]).await?;

    ctx.redirect("/posts")
}
```

라우트는 CI4처럼 한곳에서 등록하고, 필터(미들웨어)는 그룹 단위로 붙입니다.

```rust
fn routes(app: App, config: &AppConfig) -> App {
    app.global_filter(CsrfFilter::boxed())
        .get("/posts", post::index)
        .group("/posts", &[AuthFilter::boxed()], |g| g.post("/", post::store))
}
```

## 시작하기

aileno 는 라이브러리 crate 이지만, 뷰·정적 파일·마이그레이션을 앱 바이너리에 내장하고 `cargo spark` CLI 를 앱이 실행하는 구조라서 **기준 앱(`apps/aileno`)을 템플릿으로 시작하는 것을 권장합니다.** 빈 프로젝트에서 시작하려면 아래 [빈 프로젝트에서 직접 설치하기](#빈-프로젝트에서-직접-설치하기)를 따르세요.

```bash
git clone https://github.com/aivance-kr/AILeno.git && cd AILeno/apps/aileno
cp .env.example .env                   # 기본값은 SQLite (DB 서버 불필요)

cargo spark-sqlite migrate             # 마이그레이션 적용 (storage/app.db 를 만든다)
cargo spark-sqlite serve               # http://127.0.0.1:3000
cargo spark-sqlite make:auth           # 로그인·회원가입 일괄 생성
cargo spark-sqlite make:resource Post  # 모델·CRUD 컨트롤러·뷰·마이그레이션 일괄 생성
```

MySQL·MariaDB 는 `DATABASE_URL` 을 `mysql://…` 로 바꾸고 `cargo spark …` 로 실행합니다. 자세한 내용은 [설치와 첫 실행](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/guide/getting-started.md)을 보세요.

다음은 [게시판 튜토리얼](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/tutorial/board.md)을 따라 해 보세요.

### 빈 프로젝트에서 직접 설치하기

crates.io 의 `aileno` 만으로 새 앱을 만드는 절차입니다. 아래 파일을 그대로 만들면 `cargo spark serve` 까지 동작합니다.

**1. 프로젝트 생성**

```bash
cargo new myapp && cd myapp
mkdir -p .cargo src/app/{controllers,models,filters,jobs} views/layouts public migrations
touch src/app/{controllers,models,filters,jobs}/mod.rs public/.gitkeep
```

`src/app/` 아래 폴더와 `mod.rs` 는 `cargo spark make:*` 생성기가 파일을 만들고 모듈을 등록하는 곳이라 비어 있어도 있어야 합니다. `migrations/` 도 비어 있어도 됩니다. 세션·작업 큐 테이블은 프레임워크가 직접 만듭니다.

**2. `Cargo.toml` 의존성**

```toml
[dependencies]
aileno = { version = "0.6", default-features = false, features = ["sqlite"] }
# #[tokio::main] 비동기 런타임
tokio = { version = "1", features = ["full"] }
# migrate!() 매크로와 모델의 FromRow derive (매크로가 앱에서 sqlx 경로를 직접 찾는다)
sqlx = { version = "0.9.1", features = ["runtime-tokio", "sqlite", "migrate"] }
# 뷰에 값을 넘기는 context! 매크로
minijinja = "2"
# views/ · public/ 을 바이너리에 내장하는 derive
rust-embed = "8"
# 모델·작업의 Serialize/Deserialize derive
serde = { version = "1", features = ["derive"] }
# JSON API 를 만들 때 쓰는 json! 매크로와 Value (안 쓰면 빼도 된다)
serde_json = "1"
# 모델의 날짜 컬럼 타입 DateTime<Utc>
chrono = { version = "0.4", features = ["serde"] }
# 로그 매크로 (info!, error! 등)
tracing = "0.1"
```

axum·argon2·async-trait 는 적지 않아도 됩니다. aileno 가 재노출하므로 `crate::framework::axum::…` 처럼 씁니다.

`sqlite` feature 는 0.4.0 부터 있습니다. MySQL·MariaDB 를 쓰려면 위의 두 줄에서 `sqlite` 를 `mysql` 로, PostgreSQL 은 `postgres` 로 바꿉니다.

**3. `.cargo/config.toml`**: `cargo spark` 별칭

```toml
[alias]
spark = "run --"
```

**4. `build.rs`**: 마이그레이션 파일이 바뀌면 다시 내장

```rust
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
```

**5. `src/resources.rs`**: 뷰·정적 파일·마이그레이션을 바이너리에 내장해 프레임워크에 등록

디버그 빌드는 디스크에서 읽으므로 F5 로 바로 반영되고, 릴리즈 빌드는 내장된 것을 씁니다.

```rust
use aileno::resources::{self, Resources};
use rust_embed::RustEmbed;
use sqlx::migrate::Migrator;

#[derive(RustEmbed)]
#[folder = "views/"]
struct Views;

#[derive(RustEmbed)]
#[folder = "public/"]
struct Public;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub fn register() {
    resources::register(Resources {
        view: |name| Views::get(name).map(|f| f.data),
        public: |path| Public::get(path).map(|f| f.data),
        migrator: &MIGRATOR,
        seeder: None, // 시더를 쓰려면 기준 앱의 src/app/database/seeds 구성을 참고
    });
}
```

**6. `src/app/mod.rs`**

```rust
pub mod controllers;
pub mod filters;
pub mod jobs;
pub mod models;
```

**7. `src/main.rs`**: 라우트 등록과 서버·CLI 진입점

```rust
mod app;
mod resources;

// spark 생성기가 만드는 코드는 crate::framework::.. 경로를 쓴다
pub use aileno as framework;

use framework::{
    config::AppConfig,
    core::{App, AppResult, Ctx, Filter},
    csrf::CsrfFilter,
    observability,
};
use minijinja::context;

async fn home(ctx: Ctx) -> AppResult {
    ctx.view("home.html", context! { title => "Hello aileno" })
}

/// 라우트·필터 등록. 서버와 `cargo spark routes` 가 함께 쓰므로 부수효과는 넣지 않는다
fn routes(app: App, _config: &AppConfig) -> App {
    app.global_filter(CsrfFilter::boxed()).get("/", home)
}

#[tokio::main]
async fn main() {
    resources::register();
    aileno::cli::handle_cli(routes, || async {
        let config = AppConfig::init();
        observability::init_logging(config);
        let app = match App::from_config(config).await {
            Ok(app) => app,
            Err(e) => {
                tracing::error!(error = %e, "초기화 실패 (DB 연결 확인)");
                std::process::exit(1);
            }
        };
        routes(app, config).run(&config.bind_addr()).await;
    })
    .await;
}
```

**8. 뷰**: `views/layouts/base.html`, `views/home.html`

```html
<!doctype html>
<html lang="ko">
<head><meta charset="utf-8"><title>{% block title %}{% endblock %}</title></head>
<body>{% block content %}{% endblock %}</body>
</html>
```

```html
{% extends "layouts/base.html" %}
{% block title %}{{ title }}{% endblock %}
{% block content %}<h1>{{ title }}</h1>{% endblock %}
```

**9. `.env` 와 실행**

```bash
echo 'DATABASE_URL=sqlite://storage/app.db' > .env   # .env 와 storage/ 는 커밋하지 않는다
cargo spark migrate
cargo spark serve        # http://127.0.0.1:3000
```

나머지 설정 키는 [설정 문서](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/reference/config.md)와 기준 앱의 [`.env.example`](https://github.com/aivance-kr/AILeno/blob/main/apps/aileno/.env.example)을 보세요. 이제 `cargo spark make:controller Post` 처럼 생성기로 기능을 추가하고, 출력된 라우트를 `routes()` 에 붙이면 됩니다.

## 실전 예제: AINoto

**[AINoto](https://github.com/aivance-kr/AINoto)** 는 aileno 위에서 만든 SSR 커뮤니티 게시판 엔진입니다. aileno 로 실제 서비스를 어떻게 만드는지 보여 주는 가장 큰 예제이고, 뷰·CSS·마이그레이션을 실행 파일에 담아 바이너리 하나로 배포합니다.

| 기능 | 내용 |
|------|------|
| 게시판 | 다중 게시판, 게시판별 읽기·쓰기·댓글 권한, 목록 스킨 4종, 태그·시리즈·공지·비밀글·예약 발행·수정 이력·검색 |
| 회원 | 이메일 인증 가입, 비밀번호 재설정, 소셜 로그인(Google·네이버·카카오) |
| 운영자 | 게시판·회원·미디어·메뉴·배너 관리, 방문 통계, 활동 로그, 휴지통, 2단계 인증(TOTP), 백업 |
| 보안·확장 | 댓글 승인, 금칙어, IP 차단, HTML 정화, 테마·플러그인·웹훅, SEO(사이트맵·RSS·OG 이미지) |

aileno 의 기능이 실제로 어떻게 쓰이는지 볼 때 참고하세요.

- **구조:** `cargo spark` 생성기로 만든 controllers / models / filters / jobs 구성
- **API 이식:** CI4 게시판 API 를 aileno 로 옮긴 [`board_api.rs`](https://github.com/aivance-kr/AINoto/blob/dev/src/app/controllers/board_api.rs). 위 [성능 비교](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/benchmark-ci4.md)의 측정 대상입니다.
- **DB 지원:** MySQL·PostgreSQL 두 빌드를 함께 지원하는 마이그레이션 구성(`migrations/`, `migrations-postgres/`)

AINoto 는 별도 저장소에서 관리하며 `aileno` crate 에 의존합니다. 실행 방법은 [AINoto README](https://github.com/aivance-kr/AINoto#readme)를 보세요.

## Feature 플래그

| feature | 설명 |
|---------|------|
| `mysql` (기본) | MySQL 8 / MariaDB 10.6+ |
| `postgres` | PostgreSQL. `default-features = false` 와 함께 사용 |
| `sqlite` | SQLite(서버 불필요, C 컴파일러 필요). `default-features = false` 와 함께 사용. 쓰기는 한 번에 하나씩 실행된다 |
| `redis` | `CACHE_DRIVER=redis`·`SESSION_DRIVER=redis` 를 쓸 때 켠다. 없이 빌드하고 드라이버를 redis 로 두면 서버가 시작되지 않는다 |

DB 백엔드는 빌드당 정확히 하나만 고를 수 있으며 `DATABASE_URL` 스킴이 빌드와 같아야 합니다.

## 요구사항

- Rust 1.94 이상 (edition 2021)
- SQLite / MySQL 8 / MariaDB 10.6+ / PostgreSQL 16 중 하나 (세션·큐·마이그레이션에 사용)
- (선택) Redis — 운영 환경의 캐시·rate limit·세션 공유에 권장 (`redis` feature 필요)

## 상태

0.x 단계입니다. 0.x 동안 breaking 변경은 minor 버전을, 호환되는 수정은 patch 버전을 올립니다. 버전을 올리는 방법과 deprecation·MSRV 정책은 [업그레이드와 버전 정책](https://github.com/aivance-kr/AILeno/blob/main/docs/book/src/deploy/upgrade.md)에, 변경 내역은 [CHANGELOG](https://github.com/aivance-kr/AILeno/blob/main/crates/aileno/CHANGELOG.md)에 있습니다.

## 링크

- 저장소: <https://github.com/aivance-kr/AILeno>
- AINoto (aileno 기반 게시판 엔진, 실전 예제): <https://github.com/aivance-kr/AINoto>
- 이슈: <https://github.com/aivance-kr/AILeno/issues>

## 라이선스

Apache License 2.0 — [LICENSE](https://github.com/aivance-kr/AILeno/blob/main/LICENSE)
