# Changelog

버전 정책: 0.x 동안 breaking 변경은 minor 를 올리고, 호환되는 수정은 patch 를 올린다. 1.0 이후 SemVer 를 따른다.

공개 API 정책: 0.x 동안 모든 `pub mod` 를 유지하되, 사용처가 적은 모듈(`assets`, `cors`, `force_https`, `jwt`, `security_headers`, `session_file`, `session_redis`, `session_store`, `validation`)은 minor 버전에서 breaking 변경(축소·이름 변경)이 있을 수 있다.

## [Unreleased]

## [0.2.0] - 2026-12-21

### ⚠️ 호환성 깨짐 (Breaking)

- **MSRV 1.89 → 1.94.** sqlx 0.9 가 요구한다. 워크스페이스 `rust-version = "1.94"`.
- **sqlx 0.8 → 0.9.1.** 앱 `Cargo.toml` 의 `sqlx` 도 `0.9.1` 로 올려야 한다(버전이 다르면 타입이 맞지 않는다).
- **`dialect::query` / `query_as` / `query_scalar` / `insert_id` 가 `impl sqlx::SqlSafeStr` 를 받는다.**
  - 문자열 리터럴(`&'static str`)은 그대로 넘긴다.
  - 런타임에 조립한 SQL 은 끼워 넣은 조각이 상수이거나 검증된 식별자인지 확인한 뒤 `sqlx::AssertSqlSafe(sql)` 로 감싼다. 값은 계속 `.bind()` 로 넘긴다.
  - 기존 `sqlx::query(&dialect::sql(..))` 패턴은 컴파일되지 않는다(sqlx 0.9 가 `&str`/`Cow` 를 거부). 위 `dialect::query*` 로 바꾼다.
  - `dialect::sql(..)` 은 그대로 남아 있다(변환된 문자열만 돌려준다).
- **jsonwebtoken 9 → 12** (`rust_crypto` 백엔드). `create_jwt`/`verify_jwt` 공개 시그니처는 그대로다.
  - 빈 `JWT_SECRET` 으로는 키를 만들 수 없다. 발급은 오류, 검증은 실패로 처리된다.
  - 앱이 `jsonwebtoken` 을 직접 쓰면 `EncodingKey`/`DecodingKey::from_secret` 이 이제 `Result` 를 돌려준다.

### 보안

- GHSA-h395-gr6q-cpjc (jsonwebtoken): 12.0 으로 해소.
- RUSTSEC-2023-0071 (rsa Marvin Attack): sqlx-mysql·jsonwebtoken 이 rsa 0.10 을 쓰면서 해소. `.cargo/audit.toml` 예외 제거.
- RUSTSEC-2026-0459 (libsqlite3-sys): 락파일 0.40 으로 해소(빌드 그래프에는 원래 없었다). 예외 제거.

### 변경

- `mysql` feature 가 `sqlx/mysql-rsa` 를 함께 켠다. sqlx 0.9 에서 RSA 가 별도 feature 로 분리되었고, aileno 는 TLS feature 를 켜지 않으므로 MySQL 8 `caching_sha2_password` 인증이 이 경로를 탄다.

## [0.1.1] - 2026-12-19
- crates.io README 보완: 문서 링크, 만든 이유, 코드 예제, 시작 방법, AINoto 실전 예제, 빈 프로젝트 설치 절차, feature 플래그

## [0.1.0] - 2026-12-19
- 최초 버전
- crates.io 게시 준비 (메타데이터, `include` 범위, CHANGELOG)
