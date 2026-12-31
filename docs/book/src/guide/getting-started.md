# 설치와 첫 실행

## 요구사항

- Rust 안정 버전 (`cargo`). 최소 설치(minimal 프로필, Docker `rust` 이미지 등)라면 `rustup component add clippy`도 실행합니다.
- C 컴파일러(링커). 우분투·데비안은 `sudo apt-get install -y build-essential`, macOS는 `xcode-select --install`
- DB: SQLite(설치할 서버 없음), MySQL 8, MariaDB 10.6+, PostgreSQL 16 중 하나 (세션·큐·마이그레이션에 사용)
- (선택) Redis — 운영의 캐시·rate limit에 권장 (`redis` feature 필요)

## 실행

> **⚠️ 배포 디렉터리(`~/AILeno`)에서는 실행하지 마세요.** 이 안내와 튜토리얼은 개발용입니다. 배포 디렉터리의 `.env`는 운영 설정이라 포트가 충돌하고(`Address already in use`), `cargo spark migrate`나 `serve`가 운영 DB를 바꾸며, 개발 서버의 큐 워커가 운영 작업을 처리합니다.
> 개발 PC에서 진행하세요. 배포 서버에서 해야 한다면 아래처럼 `~/AILeno-dev`에 따로 받고, `.env`의 `DATABASE_URL`은 **운영과 다른 DB**, `APP_PORT`는 비어 있는 포트로 씁니다.

```bash
git clone https://github.com/aivance-kr/AILeno.git AILeno-dev && cd AILeno-dev
cd apps/aileno                  # 앱 명령은 앱 폴더에서 실행합니다
cp .env.example .env            # 기본값은 SQLite (sqlite://storage/app.db)
```

```bash
cargo spark-sqlite migrate      # 마이그레이션 적용 (storage/app.db 를 만든다)
cargo spark-sqlite serve        # http://127.0.0.1:3000 (Ctrl+C로 종료)
```

`cargo spark-sqlite` 는 SQLite 로 빌드하는 `cargo spark` 입니다(`.cargo/config.toml` 의 별칭). 생성기의 마이그레이션 SQL 이 DB 마다 다르므로 SQLite 로 개발하는 동안에는 문서의 `cargo spark …` 를 모두 `cargo spark-sqlite …` 로 바꿔 실행하세요.

`.rs`를 고칠 때마다 자동으로 재시작하려면(선택) `cargo-watch`를 설치하고 `--watch`를 붙입니다.

```bash
cargo install cargo-watch --locked
```

```bash
cargo spark serve --watch
```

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

### SQLite 의 한계

- 쓰기는 한 번에 하나만 실행됩니다. 다른 쓰기는 최대 5초 기다리고, 넘으면 `database is locked` 오류가 납니다. 쓰기가 많거나 인스턴스를 여러 대 띄우는 서비스는 MySQL·PostgreSQL 을 쓰세요.
- DB 파일은 로컬 디스크에 둡니다. WAL 을 쓰므로 NFS 같은 네트워크 디스크에서는 안전하지 않습니다. 백업할 때는 `app.db` 만 복사하지 말고 `sqlite3 storage/app.db ".backup backup.db"` 를 씁니다.
- 대소문자를 무시하는 비교(`where_eq_ci`, `where_like`, 이메일 중복 검사)는 ASCII 영문자에만 적용됩니다.

### 포트가 이미 사용 중일 때

`Address already in use`가 나오면 다른 프로그램이 3000 포트를 쓰고 있는 것입니다. `.env`의 `APP_PORT`를 비어 있는 포트(예: `APP_PORT=3001`)로 바꾸고 다시 실행합니다. 이후 안내의 주소도 그 포트로 바꿔 엽니다.

### 로컬에서 AILeno 앱을 둘 이상 띄울 때

세션 쿠키 이름은 모든 앱이 `id`로 같고, 브라우저는 쿠키를 포트별로 나누지 않습니다. 그래서 같은 호스트의 다른 AILeno 앱을 열면 먼저 로그인한 앱의 세션이 풀리고, 폼을 보낼 때 `CSRF 세션 토큰이 없거나 만료되었습니다.`(403)가 나올 수 있습니다. 앱마다 호스트를 다르게 열거나(예: 하나는 `127.0.0.1`, 다른 하나는 `localhost`) 브라우저 프로필을 나눠 씁니다.

### 화면 수정

개발 모드(`debug_assertions`)에서는 `views/`와 `public/`을 디스크에서 실시간으로 읽어 새로고침만으로 반영됩니다.

## 검증

```bash
cargo check
cargo clippy --all-targets -- -D warnings
cargo test
```

DB가 필요한 테스트는 `TEST_DATABASE_URL`(스키마 이름이 `_test`로 끝나야 함)이 없으면 건너뜁니다. SQLite 빌드(`cargo test --no-default-features --features sqlite`)는 임시 파일을 써서 이 설정 없이 모두 돕니다. 앱 테스트를 직접 작성하는 방법은 [테스트](../reference/testing.md)에 있습니다.

## 다음 단계

[게시판 튜토리얼](../tutorial/board.md)로 첫 CRUD를 만들어 보세요.
