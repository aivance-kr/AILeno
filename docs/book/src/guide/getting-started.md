# 설치와 첫 실행

## 요구사항

- Rust 안정 버전 (`cargo`)
- MySQL 8 (세션·큐·마이그레이션에 사용)
- (선택) Redis — 운영의 캐시·rate limit에 권장

## 실행

```bash
git clone https://github.com/aivance-kr/AILeno.git && cd AILeno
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
