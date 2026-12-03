# AILeno

Rust의 강력한 성능과 CI4의 실용적인 간결함을 담은 초경량·고속 웹 프레임워크, **ai-Leno**

An ultra-lightweight web framework combining Rust's raw speed with the intuitive simplicity of CI4.

CodeIgniter 4의 문법·구조에 익숙한 개발자가 **PHP 감성 그대로 Rust의 성능과 안전성**을 쓰도록 만든 풀스택 프레임워크입니다. 서버에는 **실행 파일 1개**만 올리면 웹 서버 + 큐 워커 + 크론 + 마이그레이션이 함께 동작합니다.

## 특징

| 영역 | 내용 |
|------|------|
| 관측성 | `tracing` 로그(`RUST_LOG`/`LOG_LEVEL`, `LOG_FORMAT=pretty\|json`), 요청당 1줄 로그 + `X-Request-Id`, `GET /healthz`(생존)·`/readyz`(DB 핑) |
| 요청/응답 | 통합 컨텍스트 `Ctx` 하나로 쿼리·폼·JSON·파일·세션(MySQL 영속, `SESSION_DRIVER=mysql\|memory`)·응답 처리 |
| DB | SQLx(MySQL) 기반 `Model` + 체이닝 쿼리 빌더 + 자동 페이지네이션 |
| 폼 | 파이프(`\|`) 규칙 검증, 실패 시 자동 리다이렉트 + `old()` 입력 복원 |
| 보안 | 세션 CSRF(폼/multipart/헤더), JWT(HS256 고정), Argon2, 업로드 확장자 차단·서빙 하드닝 |
| 뷰 | MiniJinja 템플릿, 개발 중 F5 즉시 반영, 운영은 바이너리 내장 |
| 실시간/백그라운드 | SSE·WebSocket 브로드캐스트, 내장 작업 큐(재시도), 코드 기반 크론 |
| 개발 도구 | `cargo spark` CLI: 스캐폴딩, 마이그레이션, 시더, `make:auth` |

스택: Axum 0.7 · SQLx 0.8 · MiniJinja 2 · tower-sessions · Tokio

## 요구사항

- Rust (stable, edition 2021) — [rustup](https://rustup.rs)
- MySQL 8.x (로컬 또는 Docker)
- (선택) `cargo install cargo-watch` — `serve --watch`용

## 빠른 시작

```bash
git clone https://github.com/aivance-kr/AILeno.git && cd AILeno
cp .env.example .env            # DATABASE_URL 등 수정
```

DB가 없다면 Docker로 바로 띄울 수 있습니다.

```bash
docker run -d --name aileno-mysql -e MYSQL_ROOT_PASSWORD=password -e MYSQL_DATABASE=aileno -p 3306:3306 mysql:8.0
```

```bash
cargo spark migrate             # 마이그레이션 적용
cargo spark serve               # http://127.0.0.1:3000
cargo spark serve --watch       # .rs 변경 시 자동 재시작
```

## 첫 기능 만들기 (5분 예제)

```bash
cargo spark make:auth                      # 로그인/회원가입 + users 마이그레이션
cargo spark make:migration create_posts    # posts 테이블 스텁 → .up.sql 에 컬럼 추가
cargo spark make:model Post --table posts
cargo spark make:controller Post
cargo spark migrate
```

`src/main.rs`에 라우트를 등록합니다(생성기는 `mod.rs`만 자동 등록).

```rust
app.global_filter(CsrfFilter::boxed())
    .get("/posts", app::controllers::post::index)
    .group("/posts", &[AuthFilter::boxed()], |g| {
        g.post("/store", app::controllers::post::store)
    })
    .run(&config.bind_addr())
    .await;
```

## spark CLI

| 명령 | 설명 |
|------|------|
| `serve [--watch]` | 서버 실행 / 자동 재시작 |
| `make:controller <Name>` | 컨트롤러 + 뷰 생성, `mod.rs` 자동 등록 |
| `make:model <Name> [--table t]` | 모델 생성 |
| `make:filter <Name>` | 필터(미들웨어) 생성 → `<Name>Filter::boxed()` |
| `make:job <Name>` | 백그라운드 작업 생성 → `ctx.dispatch(...)` |
| `make:migration <name>` | `migrations/<ts>_<name>.up/down.sql` (`create_xxx`면 테이블 스텁) |
| `make:seeder <Name>` / `db:seed <Name>` | 시더 생성 / 실행 |
| `make:auth` | 로그인·회원가입·AuthFilter·users 마이그레이션 일괄 생성 |
| `migrate` / `migrate:rollback` | 적용 / 최근 1건 롤백 |

생성기는 프로젝트 루트에서 실행합니다.

## 프로젝트 구조

```text
├── src/main.rs        라우트·필터·스케줄러 등록
├── src/cli.rs         spark CLI
├── src/framework/     코어 엔진 (수정 지양)
├── src/app/           controllers · models · filters · jobs · database/seeds
├── stubs/             생성기 템플릿
├── views/             MiniJinja 템플릿 (layouts/base.html)
├── public/            정적 파일, uploads/
├── migrations/        SQL 마이그레이션 (바이너리에 내장)
└── docs/              PRD.md · TRD.md
```

## 설정 (`.env`)

| 키 | 기본값 | 설명 |
|----|--------|------|
| `APP_ENV` | development | `production`이면 상세 에러 숨김·`SESSION_SECURE`/`AUTO_MIGRATE` 기본 true |
| `APP_HOST` / `APP_PORT` | 127.0.0.1 / 3000 | 바인딩 주소 |
| `DATABASE_URL` | (필수, DB 명령 시) | `mysql://user:pw@host:3306/db` |
| `DB_MAX_CONNECTIONS` | 10 | 커넥션 풀 크기 |
| `AUTO_MIGRATE` | prod만 true | 부팅 시 마이그레이션 자동 적용 |
| `SESSION_LIFETIME_HOURS` | 2 | 세션 비활동 만료 |
| `MAX_BODY_MB` | 20 | 요청 본문(업로드 포함) 제한 |
| `JWT_SECRET` | (dev 전용 기본값) | **production 필수** |
| `JWT_EXPIRE_HOURS` | 24 | JWT 만료 |

## 개발 · 검증

```bash
cargo check            # 경고 0 유지
cargo check --release  # 운영 빌드 경로(rust-embed) 확인
cargo test             # 유닛 테스트 + (TEST_DATABASE_URL 지정 시) DB 통합 테스트
```

### 테스트 실행

통합 테스트(가입/로그인, CSRF, 업로드, 페이지네이션, JWT API, 마이그레이션 롤백)는 **테스트 전용 MySQL**이 필요합니다. `TEST_DATABASE_URL`(또는 `.env`)로 지정하세요.

```bash
docker run -d --name aileno-test-mysql -e MYSQL_ROOT_PASSWORD=password -e MYSQL_DATABASE=aileno_test \
  -p 127.0.0.1:3307:3306 --tmpfs /var/lib/mysql mysql:8.0
TEST_DATABASE_URL=mysql://root:password@127.0.0.1:3307/aileno_test cargo test
```

- DB 이름이 `_test`로 끝나지 않으면 즉시 중단합니다(운영 DB 보호). `DATABASE_URL`로는 절대 대체하지 않습니다.
- 각 테스트는 `aileno_test_<난수>` 스키마를 새로 만들어 마이그레이션을 적용하고, 끝나면 삭제합니다(테스트 간 격리·병렬 실행 가능).
- `TEST_DATABASE_URL`이 없으면 DB 테스트를 건너뜁니다. CI(`CI` 환경변수 설정 시)에서는 실패로 처리합니다.
- 헬퍼는 `src/framework/testing.rs`의 `TestClient`(쿠키 유지, CSRF 자동 추출, 폼/multipart/JSON, 리다이렉트 추적)와 `TestDb`입니다. 시나리오 예시는 `src/framework/integration_tests.rs`를 참고하세요.
- 통합 테스트는 디버그 프로파일 전용입니다(템플릿 디스크 로더 사용).

## 배포

```bash
cargo build --release   # views/ public/ migrations/ 가 바이너리에 내장됨
DATABASE_URL=... APP_ENV=production JWT_SECRET=... ./target/release/aileno serve
```

- 운영 환경은 `AUTO_MIGRATE`가 기본 true이며 `JWT_SECRET`이 없으면 기동을 거부합니다.
- 런타임 업로드는 바이너리 옆 `public/uploads/`에 저장되므로 쓰기 권한이 필요합니다.
- 현재 세션 저장소는 메모리입니다(재시작 시 로그아웃, 단일 인스턴스 전제). 자세한 한계는 [TRD](docs/TRD.md) 참고.

## 문서

- [`CLAUDE.md`](CLAUDE.md) — 개발 규칙·API 레퍼런스 (AI 코딩 지침서)
- [`docs/PRD.md`](docs/PRD.md) — 제품 요구사항
- [`docs/TRD.md`](docs/TRD.md) — 기술 설계
- `Rust와 PHP 프레임워크 방향성.txt` — 초기 구상

## 라이선스

Apache License 2.0 — [LICENSE](LICENSE)
