# 설치와 첫 실행

## 요구사항

- Rust 안정 버전 (`cargo`). 최소 설치(minimal 프로필, Docker `rust` 이미지 등)라면 `rustup component add clippy`도 실행합니다.
- C 컴파일러(링커). 우분투·데비안은 `sudo apt-get install -y build-essential`, macOS는 `xcode-select --install`
- MySQL 8, MariaDB 10.6+ 또는 PostgreSQL 16 (세션·큐·마이그레이션에 사용. PostgreSQL 은 `--no-default-features --features postgres` 로 빌드)
- (선택) Redis — 운영의 캐시·rate limit에 권장

## 실행

> **⚠️ 배포 디렉터리(`~/AILeno`)에서는 실행하지 마세요.** 이 안내와 튜토리얼은 개발용입니다. 배포 디렉터리의 `.env`는 운영 설정이라 포트가 충돌하고(`Address already in use`), `cargo spark migrate`나 `serve`가 운영 DB를 바꾸며, 개발 서버의 큐 워커가 운영 작업을 처리합니다.
> 개발 PC에서 진행하세요. 배포 서버에서 해야 한다면 아래처럼 `~/AILeno-dev`에 따로 받고, `.env`의 `DATABASE_URL`은 **운영과 다른 DB**, `APP_PORT`는 비어 있는 포트로 씁니다.

```bash
git clone https://github.com/aivance-kr/AILeno.git AILeno-dev && cd AILeno-dev
cd apps/aileno                  # 앱 명령은 앱 폴더에서 실행합니다
cp .env.example .env            # DATABASE_URL 등 수정
```

DB가 없다면 Docker로 바로 띄웁니다.

```bash
docker run -d --name aileno-mysql -e MYSQL_ROOT_PASSWORD=password -e MYSQL_DATABASE=aileno -p 3306:3306 mysql:8.0
```

```bash
cargo spark migrate             # 마이그레이션 적용
cargo spark serve               # http://127.0.0.1:3000 (Ctrl+C로 종료)
```

`.rs`를 고칠 때마다 자동으로 재시작하려면(선택) `cargo-watch`를 설치하고 `--watch`를 붙입니다.

```bash
cargo install cargo-watch --locked
```

```bash
cargo spark serve --watch
```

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

DB가 필요한 테스트는 `TEST_DATABASE_URL`(스키마 이름이 `_test`로 끝나야 함)이 없으면 건너뜁니다.

## 다음 단계

[게시판 튜토리얼](../tutorial/board.md)로 첫 CRUD를 만들어 보세요.
