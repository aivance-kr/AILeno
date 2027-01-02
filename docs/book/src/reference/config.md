# 설정 (.env)

`.env`는 커밋하지 않고 `.env.example`만 커밋합니다. 코드에서는 `AppConfig::get()` 또는 `env("KEY", "기본값")`으로 읽습니다.

일부 값만 바꾼 설정이 필요하면(테스트 등) `AppConfig { .. }` 리터럴 대신 `from_env()`로 받아 필드를 바꿉니다. 전역 설정은 바뀌지 않으므로, `AppConfig::get()`을 읽는 기능(JWT·로그인 제한 등)에는 적용되지 않고 이 값을 넘긴 함수에만 적용됩니다.

```rust
let mut config = AppConfig::from_env();
config.db_max_connections = 1;
```

## 애플리케이션

| 키 | 기본값 | 설명 |
|----|--------|------|
| `APP_ENV` | development | `production`이면 `AUTO_MIGRATE`·JSON 로그 기본 on. `development`가 아니면 상세 에러 숨김. 개발용 값(`development`/`dev`/`local`/`test`) 외에는 `SESSION_SECURE` 기본 on·`JWT_SECRET` 필수 |
| `APP_NAME` | AILeno App | 앱 이름 |
| `APP_LOCALE` | ko | 검증 메시지 언어 (`ko`\|`en`) |
| `APP_HOST` | 127.0.0.1 | 바인딩 주소 (컨테이너는 `0.0.0.0`) |
| `APP_PORT` | 3000 | 바인딩 포트 |
| `VIEW_DIR` | views | 개발 모드 템플릿 경로 (운영은 바이너리 내장) |
| `MAX_BODY_MB` | 20 | 요청 본문(업로드 포함) 제한 |
| `HEADER_TIMEOUT_SECS` | 75 | 요청 헤더를 다 받을 때까지 기다리는 최대 시간(초). 다음 요청 없이 쉬는 연결도 이 시간이 지나면 닫는다. 0이면 제한 없음. 프록시가 앞에 있으면 [배포 문서](../deploy/deployment.md#느린-연결과-처리-시간-제한) 참고 |
| `BODY_TIMEOUT_SECS` | 30 | 요청 본문이 이 시간(초) 동안 오지 않거나 평균 500바이트/초보다 느리면 408로 끊는다. 꾸준히 오는 업로드는 오래 걸려도 된다. 0이면 제한 없음 |
| `REQUEST_TIMEOUT_SECS` | 0 | 컨트롤러 액션의 최대 실행 시간(초). 넘으면 중단하고 503. 업로드 수신, SSE·다운로드 전송, WebSocket 은 제외. 기본 0은 제한 없음 |
| `SHUTDOWN_TIMEOUT_SECS` | 10 | 종료 신호(SIGTERM·Ctrl+C) 뒤 처리 중인 요청과 실행 중인 큐 작업·크론을 기다리는 최대 시간(초). 컨테이너·systemd 의 강제 종료 시간은 이보다 3초 이상 길게 둔다 |

## 데이터베이스

| 키 | 기본값 | 설명 |
|----|--------|------|
| `DATABASE_URL` | (DB 사용 시 필수) | `mysql://user:pw@host:3306/db` (PostgreSQL 빌드는 `postgres://user:pw@host:5432/db`, SQLite 빌드는 `sqlite://storage/app.db`(실행 폴더 기준. 절대 경로는 `sqlite:///var/lib/app/app.db`) 또는 `sqlite::memory:`(재시작하면 사라짐, 연결 1개). 스킴이 빌드한 DB 와 다르면 시작 시 오류) |
| `DB_MAX_CONNECTIONS` | 10 | 커넥션 풀 크기 |
| `DB_MIN_CONNECTIONS` | 0 | 놀고 있어도 유지할 최소 연결 수. `DB_MAX_CONNECTIONS` 보다 클 수 없다 |
| `DB_ACQUIRE_TIMEOUT_SECS` | 30 | 빈 연결을 기다리는 최대 시간(초, 1 이상). 넘으면 503 으로 응답하고 오류 로그를 남긴다 |
| `DB_IDLE_TIMEOUT_SECS` | 600 | 쓰지 않는 연결을 닫기까지의 시간(초). 0 이면 닫지 않는다 |
| `DB_MAX_LIFETIME_SECS` | 1800 | 연결을 새로 바꾸기까지의 시간(초). 0 이면 바꾸지 않는다. DB 서버나 방화벽이 연결을 끊는 시간보다 짧게 둔다 |
| `AUTO_MIGRATE` | production만 true | 부팅 시 마이그레이션 자동 적용 |
| `TEST_DATABASE_URL` | - | 통합 테스트 DB. 이름이 `_test`로 끝나야 하며 없으면 DB 테스트는 건너뜀 |
| `TEST_REDIS_URL` | - | Redis 통합 테스트용 |

SQLite 메모리 DB(`sqlite::memory:`)는 연결이 닫히면 데이터가 사라지므로 위 풀 설정과 관계없이 연결 하나를 닫지 않고 씁니다.

풀이 고갈되면(`DB_ACQUIRE_TIMEOUT_SECS` 안에 빈 연결을 얻지 못하면) `?` 로 넘긴 DB 오류와 DB 세션 읽기·쓰기 모두 503 으로 응답하고 `DB 연결 풀 고갈` 오류 로그를 남깁니다. 느린 쿼리를 먼저 찾고, 그래도 부족하면 `DB_MAX_CONNECTIONS` 를 늘립니다(프로세스 수 × 풀 크기가 DB 서버의 최대 연결 수를 넘지 않게).

## 세션 · 보안

| 키 | 기본값 | 설명 |
|----|--------|------|
| `SESSION_DRIVER` | database | `database`(옛 이름 `mysql` 도 받음) \| `redis`(`redis` feature 필요) \| `file` \| `memory` |
| `SESSION_FILE_PATH` | storage/sessions | `file` 드라이버의 세션 디렉터리 |
| `SESSION_LIFETIME_HOURS` | 2 | 세션 비활동 만료 |
| `SESSION_SECURE` | 개발 환경만 false | 쿠키 Secure |
| `SESSION_SAME_SITE` | strict | `strict` \| `lax` |
| `SECURITY_HEADERS` | true | 보안 응답 헤더 |
| `SECURITY_FRAME_OPTIONS` | DENY | `X-Frame-Options` |
| `SECURITY_HSTS_MAX_AGE_SECS` | 개발 환경이 아니고 `SESSION_SECURE`면 1년, 아니면 0 | HSTS |
| `SECURITY_CSP` | (비어 있음) | CSP 값. 비우면 미전송 |
| `SECURITY_CSP_REPORT_ONLY` | true | 차단 없이 보고만 |
| `FORCE_HTTPS` | false | http→https 308. `TRUST_PROXY=true` 필수 |
| `FORCE_HTTPS_HOSTS` | - | 리다이렉트 허용 호스트(쉼표). `FORCE_HTTPS=true`면 필수 |
| `TRUST_PROXY` | false | 리버스 프록시 뒤에서만 true (`X-Forwarded-For` 신뢰) |

## CORS

| 키 | 기본값 | 설명 |
|----|--------|------|
| `CORS_ORIGINS` | (off) | 허용 출처(쉼표). 비우면 CORS 꺼짐. `*`는 `CORS_CREDENTIALS=true`와 함께 쓰면 부팅 거부 |
| `CORS_CREDENTIALS` | false | 자격 증명 허용 |
| `CORS_MAX_AGE_SECS` | 600 | preflight 캐시 |

## 캐시 · 제한

| 키 | 기본값 | 설명 |
|----|--------|------|
| `CACHE_DRIVER` | memory | `memory` \| `redis`(`redis` feature 필요) |
| `REDIS_URL` | redis://127.0.0.1:6379 | Redis 접속 |
| `CACHE_PREFIX` | aileno: | 캐시 키 접두사 |
| `RATE_LIMIT_ENABLED` | true | rate limit 사용 |
| `RATE_LIMIT_MAX` | 120 | 윈도우당 IP별 최대 요청 |
| `RATE_LIMIT_WINDOW_SECS` | 60 | 윈도우(초) |
| `RATE_LIMIT_FAIL_OPEN` | 개발 환경만 true | 캐시 오류 시 통과 여부 |
| `LOGIN_MAX_ATTEMPTS` | 5 | 계정+IP별 허용 시도 |
| `LOGIN_ATTEMPT_WINDOW_SECS` | 900 | 로그인 시도 윈도우 |

## JWT

JWT 인증은 `jwt` feature 로 빌드해야 쓸 수 있습니다. `JWT_SECRET` 기동 검사는 feature 를 꺼도 동작합니다.

| 키 | 기본값 | 설명 |
|----|--------|------|
| `JWT_SECRET` | (dev 전용 기본값) | **개발 환경 외 필수, 32바이트 이상, 공개된 예시 값 거부**. `APP_ENV`도 없으면 프로세스마다 임의 키(재시작 시 토큰 무효) |
| `JWT_EXPIRE_HOURS` | 24 | 만료 |
| `JWT_REVOCATION_FAIL_OPEN` | 개발 환경만 true | 폐기 목록 조회 실패 시 통과 여부 |

## Wasm 필터 예제 (`wasm` feature)

| 키 | 기본값 | 설명 |
|----|--------|------|
| `WASM_FILTER_DIR` | (비어 있음) | 플러그인 디렉터리. 지정하면 `/api/wasm/me` 를 [Wasm 필터](filter.md#wasm-필터) 뒤에 연다 |
| `WASM_DEMO_TOKEN` | (비어 있음) | 예제 bearer-auth 가 받는 토큰(시연용) |

## 로깅

| 키 | 기본값 | 설명 |
|----|--------|------|
| `LOG_LEVEL` | info | 필터 우선순위: `RUST_LOG` > `LOG_LEVEL` > info |
| `LOG_FORMAT` | production=json, 그 외 pretty | `pretty` \| `json` |

요청 로그, `X-Request-Id`, `/healthz`, `/readyz`는 프레임워크가 자동 제공합니다. 비밀번호·토큰·쿠키·쿼리스트링은 로그에 남기지 않습니다.
