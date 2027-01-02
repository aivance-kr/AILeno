# AILeno

Rust의 강력한 성능과 CI4의 실용적인 간결함을 담은 초경량·고속 웹 프레임워크, **ai-Leno**

An ultra-lightweight web framework combining Rust's raw speed with the intuitive simplicity of CI4.

CodeIgniter 4의 문법·구조에 익숙한 개발자가 **PHP 감성 그대로 Rust의 성능과 안전성**을 쓰도록 만든 풀스택 프레임워크입니다. 서버에는 **실행 파일 1개**만 올리면 웹 서버 + 큐 워커 + 크론 + 마이그레이션이 함께 동작합니다.

**바로 가기**

- 🚀 **데모** — [noto.aivance.kr](https://noto.aivance.kr): AILeno로 만든 게시판 엔진 [AINoto](https://github.com/aivance-kr/AINoto) 실서비스
- ⏱️ **5분 빠른 시작** — [아래 빠른 시작](#빠른-시작) · [게시판 튜토리얼](https://leno.aivance.kr/public/docs/tutorial/board.html) · [문서 사이트](https://leno.aivance.kr/docs/)
- 💬 **질문·아이디어** — [Discussions](https://github.com/aivance-kr/AILeno/discussions)
- 🐛 **버그 신고·기능 제안** — [Issues](https://github.com/aivance-kr/AILeno/issues)

## 특징

| 영역 | 내용 |
|------|------|
| 관측성 | `tracing` 로그(`RUST_LOG`/`LOG_LEVEL`, `LOG_FORMAT=pretty\|json`), 요청당 1줄 로그 + `X-Request-Id`, `GET /healthz`(생존)·`/readyz`(DB 핑) |
| 요청/응답 | 통합 컨텍스트 `Ctx` 하나로 쿼리·폼·JSON·파일·세션(기본 DB 저장, `SESSION_DRIVER=database\|redis\|file\|memory`)·응답 처리 |
| DB | SQLx(SQLite·MySQL·MariaDB·PostgreSQL) 기반 `Model` + 체이닝 쿼리 빌더 + 자동 페이지네이션 |
| 폼 | 파이프(`\|`) 규칙 검증, 실패 시 자동 리다이렉트 + `old()` 입력 복원 |
| 보안 | 세션 CSRF(폼/multipart/헤더), JWT(HS256 고정, `jwt` feature), Argon2, 업로드 확장자 차단·서빙 하드닝 |
| 뷰 | MiniJinja 템플릿, 개발 중 F5 즉시 반영, 운영은 바이너리 내장 |
| 실시간/백그라운드 | SSE·WebSocket 브로드캐스트, 내장 작업 큐(재시도), 코드 기반 크론 |
| 개발 도구 | `cargo spark` CLI: 스캐폴딩, 마이그레이션, 시더, `make:auth` |

스택: Axum 0.8 · SQLx 0.8 · MiniJinja 2 · tower-sessions · Tokio

## 왜 이 프레임워크인가 — 장점과 위험

코드는 AI(Claude Code)가 쓰는 시대라 "사람이 타이핑을 덜 한다"는 가치는 약해졌습니다. AILeno의 존재 이유는 **AI가 안전하고 일관되게 코드를 쓰도록 좁은 길을 깔아주는 규약 계층**입니다. 성능 비교(생 Axum+SQLx 대비 개발 시간·버그 수·토큰)는 기능이 갖춰진 뒤 별도로 수행합니다.

### 장점

1. **좁은 API 표면** — `Ctx` · `AppResult` · `Model` 위주라 AI가 고를 선택지가 적고, 생 Axum 추출기 조합처럼 코드 스타일이 매번 흔들리지 않습니다.
2. **보안 기본값 강제** — CSRF, 세션 ID 재발급, 업로드 확장자 차단, SQL 식별자 검증, 로그인 시도 제한이 프레임워크에 내장되어 AI가 빠뜨려도 안전합니다. 여러 프로젝트를 운영할 때 일관됩니다.
3. **컨텍스트 절약** — 규칙이 [`CLAUDE.md`](CLAUDE.md)와 [`.claude/rules/`](.claude/rules/)에 모여 있어 프로젝트마다 구조를 다시 설명하지 않아도 됩니다.
4. **컴파일러가 리뷰어** — Rust 타입 검사와 `cargo check`·`clippy`가 AI 실수를 즉시 잡아 검증 루프가 짧습니다.
5. **단순한 배포** — 뷰·정적 파일·마이그레이션을 내장한 단일 바이너리. 서버에 PHP/Apache 스택이 필요 없습니다.

### 위험과 대응

| 위험 | 대응 |
|------|------|
| **학습 데이터 없음** — 자체 프레임워크라 AI가 사전 지식 없이 지침 문서에만 의존 | `.claude/rules/`를 API의 단일 기준으로 유지하고, 코어 API 변경 시 같은 PR에서 갱신합니다. 표준 구현 예제를 두고 `cargo spark` 스캐폴딩으로 AI가 임의 구조를 만들지 못하게 합니다. |
| **유지보수 부담** — 보안 패치·세션·CSRF·업로드를 직접 책임짐 | 직접 구현을 최소화하고 검증된 크레이트(axum, tower, argon2, jsonwebtoken 등)를 조합합니다. `cargo audit`를 pre-push에 포함하고 보안 동작은 통합 테스트로 고정합니다. |
| **코어 비대화** — 기능이 늘면 "좁은 표면" 장점이 사라짐 | `crates/aileno/`는 얇게 유지하고, 기능 추가는 실제 서비스에서 필요가 확인된 뒤에만 합니다. 사용자 코드는 코어를 수정하지 않습니다(부족하면 먼저 논의). |
| **이득이 증명되지 않음** | 기능 완성 후 같은 CRUD 기능을 생 Axum과 AILeno로 각각 구현해 개발 시간·버그 수·토큰 사용량을 비교합니다. 결과가 불리하면 범위를 축소하거나 "스캐폴드·규약"으로 재정의합니다. |
| **단일 프로세스 한계** — 큐·크론·SSE가 프로세스 내장, 다중 인스턴스 시 제약 | 세션과 작업 큐는 DB 테이블, 크론은 실행 시각별 분산 락으로 다중 인스턴스에서도 동작하도록 보강했습니다. SSE/WebSocket 브로드캐스트처럼 남은 한계는 [TRD](docs/TRD.md)에 명시하고 필요 시 Redis 등 외부 브로커로 확장합니다. |
| **빌드당 DB 하나** — 실행 중 DB 전환 불가 | MySQL·MariaDB 는 기본 빌드, PostgreSQL·SQLite 는 `--no-default-features --features postgres`(또는 `sqlite`)로 빌드합니다(프레임워크와 `apps/aileno` 지원, AINoto 는 별도 저장소). 한 바이너리는 한 DB 만 지원하며 `DATABASE_URL` 스킴이 빌드와 같아야 합니다. |
| **AI 일관성 의존** — 규약을 AI가 어길 수 있음 | `pre-push` 훅(`fmt`·`clippy -D warnings`·`check --release`·`test`·`audit`)과 CI로 기계적으로 막고, 규약 위반은 리뷰에서 `CLAUDE.md` 규칙으로 환원합니다. |

## 요구사항

- Rust (stable, edition 2021) — [rustup](https://rustup.rs)
- DB: SQLite(설치할 서버 없음, C 컴파일러 필요), MySQL 8.x, MariaDB 10.6 이상, PostgreSQL 16 중 하나. 모두 CI 에서 같은 테스트로 검증합니다(AINoto 는 별도 저장소).
- (선택) `wasm` feature: Rust 1.97 이상. 테스트에는 `rustup target add wasm32-wasip2` ([Wasm 필터](docs/book/src/reference/filter.md#wasm-필터))
- (선택) `cargo install cargo-watch` — `serve --watch`용

## 빠른 시작

```bash
git clone https://github.com/aivance-kr/AILeno.git && cd AILeno
cd apps/aileno                  # 앱 명령은 앱 폴더에서 실행합니다
cp .env.example .env            # 기본값은 SQLite (sqlite://storage/app.db)
```

```bash
cargo spark-sqlite migrate      # 마이그레이션 적용 (storage/app.db 를 만든다)
cargo spark-sqlite serve        # http://127.0.0.1:3000 (Ctrl+C로 종료)
```

`cargo spark-sqlite` 는 SQLite 로 빌드하는 `cargo spark` 입니다(`.cargo/config.toml` 의 별칭). 생성기의 마이그레이션 SQL 이 DB 마다 다르므로 SQLite 로 개발하는 동안에는 문서의 `cargo spark …` 를 모두 `cargo spark-sqlite …` 로 바꿔 실행하세요.

### MySQL·MariaDB·PostgreSQL 로 실행하기

기본 빌드(`cargo spark`)는 MySQL·MariaDB 입니다. DB 가 없다면 Docker 로 띄웁니다.

```bash
docker run -d --name aileno-mysql -e MYSQL_ROOT_PASSWORD=password -e MYSQL_DATABASE=aileno -p 3306:3306 mysql:8.0
```

`.env` 의 `DATABASE_URL` 을 `mysql://root:password@127.0.0.1:3306/aileno` 로 바꾸고 `cargo spark` 로 실행합니다.

```bash
cargo spark migrate             # 마이그레이션 적용
cargo spark serve               # http://127.0.0.1:3000 (Ctrl+C로 종료)
```

PostgreSQL 은 `DATABASE_URL` 을 `postgres://…` 로 바꾸고 `cargo run --no-default-features --features postgres -- migrate`(이어서 `-- serve`)로 실행합니다.

자동 재시작(`serve --watch`)은 [설치와 첫 실행](docs/book/src/guide/getting-started.md)을 보세요.

## 첫 기능 만들기

[게시판 튜토리얼](docs/book/src/tutorial/board.md)을 따라 하면 로그인·글쓰기·목록·상세까지 만듭니다.

## spark CLI

| 명령 | 설명 |
|------|------|
| `serve [--watch]` | 서버 실행 / 자동 재시작 |
| `make:controller <Name>` | 컨트롤러 + 뷰 생성, `mod.rs` 자동 등록 |
| `make:resource <Name>` | 모델·컨트롤러(CRUD)·뷰·마이그레이션 일괄 생성 + 라우트 코드 출력(쓰기 라우트는 `AuthFilter` 그룹, `make:auth` 필요, 수정·삭제는 작성자만) |
| `routes` | 등록된 라우트·필터 목록 |
| `make:model <Name> [--table t]` | 모델 생성 |
| `make:filter <Name>` | 필터(미들웨어) 생성 → `<Name>Filter::boxed()` |
| `make:job <Name>` | 백그라운드 작업 생성 → `ctx.dispatch(...)` |
| `make:migration <name>` | `migrations/<ts>_<name>.up/down.sql` (`create_xxx`면 테이블 스텁) |
| `make:seeder <Name>` / `db:seed <Name>` | 시더 생성 / 실행 |
| `make:auth` | 로그인·회원가입·AuthFilter·users 마이그레이션 일괄 생성 |
| `migrate` / `migrate:rollback` | 적용 / 최근 1건 롤백 |

생성기는 앱 폴더(`apps/aileno`)에서 실행합니다.

## 프로젝트 구조

```text
├── crates/aileno/            프레임워크 crate: 코어 엔진 · spark CLI(cli.rs) · stubs/ (수정 지양)
├── apps/aileno/              기준 앱 (라우트·필터·스케줄러는 src/main.rs)
│   ├── src/app/              controllers · models · filters · jobs · database/seeds
│   ├── views/                MiniJinja 템플릿 (layouts/base.html)
│   ├── public/               정적 파일, uploads/
│   └── migrations/           SQL 마이그레이션 (바이너리에 내장)
└── docs/                     PRD.md · TRD.md · ROADMAP.md
```

## 설정 (`.env`)

| 키 | 기본값 | 설명 |
|----|--------|------|
| `APP_ENV` | development | `production`이면 `AUTO_MIGRATE` 기본 true. 개발용 값(`development`/`dev`/`local`/`test`) 외에는 `SESSION_SECURE` 기본 true·`JWT_SECRET` 필수 |
| `APP_HOST` / `APP_PORT` | 127.0.0.1 / 3000 | 바인딩 주소 |
| `DATABASE_URL` | (필수, DB 명령 시) | `mysql://user:pw@host:3306/db` (PostgreSQL 빌드는 `postgres://…`, SQLite 빌드는 `sqlite://storage/app.db`) |
| `DB_MAX_CONNECTIONS` | 10 | 커넥션 풀 크기 |
| `DB_MIN_CONNECTIONS` | 0 | 놀고 있어도 유지할 최소 연결 수. `DB_MAX_CONNECTIONS` 보다 클 수 없다 |
| `DB_ACQUIRE_TIMEOUT_SECS` | 30 | 빈 연결을 기다리는 최대 시간(초, 1 이상). 넘으면 503 으로 응답하고 오류 로그를 남긴다 |
| `DB_IDLE_TIMEOUT_SECS` | 600 | 쓰지 않는 연결을 닫기까지의 시간(초). 0 이면 닫지 않는다 |
| `DB_MAX_LIFETIME_SECS` | 1800 | 연결을 새로 바꾸기까지의 시간(초). 0 이면 바꾸지 않는다. DB 서버나 방화벽이 연결을 끊는 시간보다 짧게 둔다 |
| `AUTO_MIGRATE` | prod만 true | 부팅 시 마이그레이션 자동 적용 |
| `SESSION_LIFETIME_HOURS` | 2 | 세션 비활동 만료 |
| `MAX_BODY_MB` | 20 | 요청 본문(업로드 포함) 제한 |
| `HEADER_TIMEOUT_SECS` | 75 | 요청 헤더를 다 받을 때까지 기다리는 최대 시간(초). 다음 요청 없이 쉬는 연결도 이 시간이 지나면 닫는다. 0이면 제한 없음. 프록시가 앞에 있으면 [배포 문서](docs/book/src/deploy/deployment.md#느린-연결과-처리-시간-제한) 참고 |
| `BODY_TIMEOUT_SECS` | 30 | 요청 본문이 이 시간(초) 동안 오지 않거나 평균 500바이트/초보다 느리면 408로 끊는다. 꾸준히 오는 업로드는 오래 걸려도 된다. 0이면 제한 없음 |
| `REQUEST_TIMEOUT_SECS` | 0 | 컨트롤러 액션의 최대 실행 시간(초). 넘으면 중단하고 503. 업로드 수신, SSE·다운로드 전송, WebSocket 은 제외. 기본 0은 제한 없음 |
| `SHUTDOWN_TIMEOUT_SECS` | 10 | 종료 신호(SIGTERM·Ctrl+C) 뒤 처리 중인 요청과 실행 중인 큐 작업·크론을 기다리는 최대 시간(초). 컨테이너·systemd 의 강제 종료 시간은 이보다 3초 이상 길게 둔다 |
| `JWT_SECRET` | (dev 전용 기본값) | **개발 환경 외 필수, 32바이트 이상** |
| `JWT_EXPIRE_HOURS` | 24 | JWT 만료 |

## 개발 · 검증

```bash
cargo check            # 경고 0 유지
cargo check --release  # 운영 빌드 경로(rust-embed) 확인
cargo test             # 유닛 테스트 + (TEST_DATABASE_URL 지정 시) DB 통합 테스트
```

### 테스트 실행

통합 테스트(가입/로그인, CSRF, 업로드, 페이지네이션, JWT API, 마이그레이션 롤백)는 SQLite 빌드라면 준비 없이 바로 돕니다(테스트마다 임시 파일).

```bash
cargo test -p aileno --all-targets --no-default-features --features sqlite
```

MySQL(기본 빌드)·PostgreSQL 빌드는 **테스트 전용 DB**가 필요합니다. `TEST_DATABASE_URL`(또는 `.env`)로 지정하세요.

```bash
docker run -d --name aileno-test-mysql -e MYSQL_ROOT_PASSWORD=password -e MYSQL_DATABASE=aileno_test \
  -p 127.0.0.1:3307:3306 --tmpfs /var/lib/mysql mysql:8.0
TEST_DATABASE_URL=mysql://root:password@127.0.0.1:3307/aileno_test cargo test
```

- DB 이름이 `_test`로 끝나지 않으면 즉시 중단합니다(운영 DB 보호). `DATABASE_URL`로는 절대 대체하지 않습니다.
- 각 테스트는 `aileno_test_<난수>` 스키마를 새로 만들어 마이그레이션을 적용하고, 끝나면 삭제합니다(테스트 간 격리·병렬 실행 가능).
- `TEST_DATABASE_URL`이 없으면 DB 테스트를 건너뜁니다. CI(`CI` 환경변수 설정 시)에서는 실패로 처리합니다.
- 헬퍼는 `crates/aileno/src/testing.rs`의 `TestClient`(쿠키 유지, CSRF 자동 추출, 폼/multipart/JSON, 리다이렉트 추적)와 `TestDb`입니다. 시나리오 예시는 `crates/aileno/src/integration_tests.rs`를 참고하세요.
- 통합 테스트는 디버그 프로파일 전용입니다(템플릿 디스크 로더 사용).

## 배포

```bash
cargo build --release -p aileno-app   # views/ public/ migrations/ 가 바이너리에 내장됨
cd apps/aileno
DATABASE_URL=... APP_ENV=production JWT_SECRET=... ../../target/release/aileno serve
```

- 운영 환경은 `AUTO_MIGRATE`가 기본 true이며 `JWT_SECRET`이 없거나 공개된 예시 값이거나 32바이트 미만이면 기동을 거부합니다.
- 런타임 업로드는 바이너리 옆 `public/uploads/`에 저장되므로 쓰기 권한이 필요합니다.
- 세션 저장소는 기본이 DB(`SESSION_DRIVER=database`, 옛 이름 `mysql` 도 받음)라 재시작 후에도 로그인이 유지됩니다. `redis`는 다중 인스턴스 공유, `file`은 단일 서버 전용, `memory`는 단일 인스턴스 개발용입니다. 자세한 한계는 [TRD](docs/TRD.md) 참고.

## 문서

- [`docs/book`](docs/book/src/SUMMARY.md) — **문서 사이트**(mdBook): 시작하기·API 레퍼런스·게시판 튜토리얼·배포 가이드. 로컬 빌드: `mdbook serve docs/book --open`
- [`CLAUDE.md`](CLAUDE.md) — 개발 규칙 (AI 코딩 지침서)
- [`.claude/rules/`](.claude/rules/) — API 레퍼런스·구현 예제 (작업 경로별 로드)
- [`docs/PRD.md`](docs/PRD.md) — 제품 요구사항
- [`docs/TRD.md`](docs/TRD.md) — 기술 설계
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — 0.4.0에서 1.0.0까지 로드맵
- [`SECURITY.md`](SECURITY.md) — 취약점 제보 방법과 지원 버전

## 라이선스

Apache License 2.0 — [LICENSE](LICENSE)
