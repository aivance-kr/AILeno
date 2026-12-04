# 배포 가이드

## 빌드와 실행

```bash
cargo build --release   # views/ public/ migrations/ 가 바이너리에 내장됨
APP_ENV=production DATABASE_URL=mysql://... JWT_SECRET=<32바이트 이상> ./target/release/aileno serve
```

- 릴리즈 빌드는 `rust-embed`와 `sqlx::migrate!`로 `views/`, `public/`, `migrations/`를 바이너리에 내장합니다. 새 `views/` 파일을 추가하면 **다시 빌드**해야 반영됩니다.
- 런타임 업로드는 바이너리와 같은 디렉터리의 `public/uploads/`에 저장되므로 그 폴더를 만들고 쓰기 권한을 주세요.
- 서버는 `APP_HOST:APP_PORT`(기본 `127.0.0.1:3000`)에 바인딩합니다. 컨테이너에서는 `APP_HOST=0.0.0.0`.

## production 동작

`APP_ENV=production`에서는 다음이 달라집니다.

- `AUTO_MIGRATE`, `SESSION_SECURE`, JSON 로그가 기본 on. `SECURITY_HSTS_MAX_AGE_SECS`는 `SESSION_SECURE`와 함께 1년.
- `RATE_LIMIT_FAIL_OPEN`, `JWT_REVOCATION_FAIL_OPEN`은 기본 false(캐시 장애 시 차단).
- `JWT_SECRET`이 없거나 32바이트 미만이면 **기동을 거부**합니다. 생성 예: `openssl rand -base64 48`.
- 에러 상세 메시지는 응답에 노출되지 않습니다.

## 리버스 프록시

TLS를 프록시에서 끝낸다면:

```bash
TRUST_PROXY=true            # X-Forwarded-For의 가장 오른쪽 값(신뢰 프록시 1단)을 클라이언트 IP로 사용
FORCE_HTTPS=true            # http → https 308 (TRUST_PROXY=true 필수)
FORCE_HTTPS_HOSTS=example.com
```

`TRUST_PROXY`는 프록시 뒤에서만 켜세요. 직접 노출된 서버에서 켜면 IP 위조로 rate limit을 우회할 수 있습니다.

## 헬스체크

| 경로 | 용도 |
|------|------|
| `/healthz` | 프로세스 생존 (liveness) |
| `/readyz` | DB 핑 포함 준비 상태 (readiness) |

두 경로는 세션·전역 필터 바깥에 있어 프로브가 세션을 만들지 않습니다. 요청마다 `X-Request-Id`가 붙습니다.

## 다중 인스턴스 체크리스트

| 항목 | 상태 | 조치 |
|------|------|------|
| 세션 | MySQL 저장(기본) | 그대로 공유됨 |
| 큐 · 크론 락 | MySQL(`queue_jobs`, `cron_locks`) | 그대로 공유됨. Job은 멱등하게 |
| 캐시 · rate limit · 로그인 잠금 · JWT 폐기 | 기본 `memory`(프로세스 단위) | **`CACHE_DRIVER=redis` + `REDIS_URL`** |
| SSE/WebSocket 브로드캐스트 | 프로세스 내부 채널 | 인스턴스 간 전파 안 됨 |

`sessions`, `queue_jobs`, `cron_locks` 테이블은 부팅 시 자동 생성됩니다.

## 배포 전 점검

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo check --release
cargo test
cargo audit
```

자세한 한계와 설계 배경은 저장소의 `docs/TRD.md`를 참고하세요.
