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
- `JWT_SECRET`이 없거나 공개된 예시 값이거나 32바이트 미만이면 **기동을 거부**합니다(`staging`·`prod` 등 개발용 값이 아닌 모든 `APP_ENV`에 적용, `SESSION_SECURE` 기본 on도 같음). 생성 예: `openssl rand -base64 48`.
- 에러 상세 메시지는 응답에 노출되지 않습니다.

## 리버스 프록시

TLS를 프록시에서 끝낸다면:

```bash
TRUST_PROXY=true            # X-Forwarded-For의 가장 오른쪽 값(신뢰 프록시 1단)을 클라이언트 IP로 사용
FORCE_HTTPS=true            # http → https 308 (TRUST_PROXY=true 필수)
FORCE_HTTPS_HOSTS=example.com
```

`TRUST_PROXY`는 프록시 뒤에서만 켜세요. 직접 노출된 서버에서 켜면 IP 위조로 rate limit을 우회할 수 있습니다.

### 느린 연결과 처리 시간 제한

요청을 일부러 천천히 보내 연결을 붙잡는 공격(slowloris)은 서버가 기본으로 끊습니다.

| 구간 | 설정 | 넘으면 |
|---|---|---|
| 요청 헤더 수신, 요청 사이에 쉬는 시간 | `HEADER_TIMEOUT_SECS` (75) | 연결을 닫음 |
| 요청 본문 수신 | `BODY_TIMEOUT_SECS` (30) | 408 |
| 컨트롤러 액션 실행 | `REQUEST_TIMEOUT_SECS` (0 = 제한 없음) | 503 |

- **프록시 뒤:** 프록시가 앱과의 유휴 연결을 유지하는 시간은 `HEADER_TIMEOUT_SECS` 보다 **짧아야** 합니다. 더 길면 앱이 닫은 연결로 프록시가 요청을 보내 가끔 502가 납니다. nginx `upstream` 의 `keepalive_timeout` 기본값(60초)은 그대로 두면 됩니다. Apache 는 `ProxyPass` 에 `ttl` 을 적습니다: `ProxyPass "/" "http://127.0.0.1:3000/" ttl=60`
- **직접 노출:** 프록시가 없으면 `HEADER_TIMEOUT_SECS` 를 10~20초로 낮추세요.
- **`REQUEST_TIMEOUT_SECS`:** 액션은 다음 `.await` 에서 중단됩니다. 커밋 전 트랜잭션은 롤백되지만 이미 끝난 쓰기, 파일 저장, 외부 호출은 되돌리지 않습니다. 여러 번 쓰는 액션은 트랜잭션으로 묶은 뒤 켜세요. 필터와 `.await` 없는 CPU 작업에는 걸리지 않습니다.

아래는 앱이 막지 않으므로 프록시에서 설정합니다.

- 응답을 아주 느리게 **받는** 클라이언트: nginx `send_timeout`, Apache `Timeout`. SSE 가 끊기지 않을 값으로 둡니다.
- IP 하나가 여는 동시 연결 수: nginx `limit_conn`

## 자동 배포 (GitHub Actions)

`main` 에 push 되면 `.github/workflows/deploy.yml` 이 러너의 `rust:1-bookworm` 컨테이너에서 릴리즈 빌드해 바이너리를 서버의 `~/AILeno/incoming/` 으로 보냅니다. 이어서 `~/AILeno` 를 같은 커밋으로 맞추고 `deploy/deploy.sh`(바이너리 교체 → 재시작 → `/readyz` 확인)를 실행합니다. 서버에서는 컴파일하지 않습니다. 서비스는 배포 계정의 systemd 사용자 서비스라 sudo 설정이 필요 없습니다.

저장소 secrets: `SSH_USER`(배포 계정), `SSH_KEY`, `TS_OAUTH_CLIENT_ID`, `TS_AUDIENCE`, `SSH_TAILNET_HOST`(서버의 Tailscale IP), `SSH_HOST_FINGERPRINT`(서버 SSH 호스트 키의 ECDSA 지문).

### 러너와 서버 연결

빌드와 배포는 GitHub 호스팅 러너(`ubuntu-latest`)에서 돕니다. 공개 저장소이므로 조직 self-hosted 러너로 되돌리지 않습니다. 빌드가 운영 서버의 CPU 를 쓰지 않습니다.

**Tailscale 연결 설정** — 러너는 매 실행 새로 만들어지는 VM 이라, 배포 때만 사설망에 임시로 붙습니다. 저장해 두는 장기 키는 없습니다.

- Tailscale 자격 증명(Settings → Trust credentials → OpenID Connect, GitHub)은 `aivance-kr` 저장소들이 하나를 함께 씁니다. Subject `repo:aivance-kr@308968254/*:environment:production`, scope `auth_keys`(쓰기), 태그 `tag:aicopia-deploy`(운영 서버 22번 포트만 허용).
- `TS_OAUTH_CLIENT_ID` · `TS_AUDIENCE` · `SSH_TAILNET_HOST` · `SSH_HOST_FINGERPRINT` 중 하나라도 없으면 배포는 서버에 접속하기 전에 실패합니다.
- Subject 에 브랜치가 없으므로 GitHub `production` 환경의 배포 브랜치를 `main` 으로 제한해 둡니다.
- 지문은 서버에서 `ssh-keygen -lf /etc/ssh/ssh_host_ecdsa_key.pub` 로 확인합니다. SSH 포트는 22 고정입니다.

### 서버 최초 1회 준비 (배포 계정으로)

이 저장소를 비대화형으로 읽을 수 있는 git 자격 증명이 있어야 합니다. Rust 는 필요 없습니다.

```bash
git clone https://github.com/aivance-kr/AILeno.git ~/AILeno
```

`~/AILeno/.env` 를 `.env.example` 을 바탕으로 작성합니다. `APP_ENV=production`, `DATABASE_URL`, `JWT_SECRET`(32바이트 이상)은 필수이고, `APP_PORT` 는 서버에서 비어 있는 포트를 씁니다(주석 없이 `APP_PORT=숫자`). 그 뒤 Deploy 워크플로를 한 번 실행합니다(서비스 등록 전이라 재시작 단계에서 실패하지만 바이너리는 `bin/` 에 놓입니다). 이어서:

```bash
sudo loginctl enable-linger "$USER"
```

```bash
systemctl --user link ~/AILeno/deploy/aileno.service
```

```bash
systemctl --user enable aileno
```

```bash
bash ~/AILeno/deploy/deploy.sh
```

로그는 `journalctl --user -u aileno` 로 봅니다. 외부 공개(리버스 프록시·TLS)는 아래 "리버스 프록시"를 참고해 따로 설정합니다.

> 마이그레이션은 기동 시 자동 적용됩니다. 되돌릴 때는 `main` 에 revert 커밋을 올리되, 이미 적용된 마이그레이션 파일은 지우지 마세요.

### 배포 디렉터리에서 개발 명령을 실행했다면

`~/AILeno`에서는 `cargo spark serve`·`migrate`·`make:*`를 실행하지 않습니다. 배포 바이너리에 없는 마이그레이션이 DB에 기록되면 다음 재시작 때 기동이 실패합니다. 서비스를 재시작하거나 배포하기 **전에** 되돌립니다.

1. 개발 서버가 떠 있으면 `Ctrl+C`로 끕니다.
2. DB에 무엇이 적용됐는지 먼저 확인합니다.

```bash
DB=$(sed -n 's#^DATABASE_URL=.*/\([^/?"]*\).*#\1#p' ~/AILeno/.env) && sudo mysql "$DB" -e "SELECT version, description FROM _sqlx_migrations ORDER BY version"
```

직접 추가한 마이그레이션이 목록 **맨 아래**에 있을 때만, 그 개수만큼 아래를 반복합니다. 목록에 없으면 실행하지 마세요. 저장소의 원래 마이그레이션이 되돌려집니다. `.down.sql`이 테이블을 삭제하므로, 원래 있던 테이블이 아닌지도 확인합니다.

```bash
cd ~/AILeno && cargo spark migrate:rollback
```

3. 파일 변경을 치워 둡니다(`git stash pop`으로 다른 곳에서 되살릴 수 있습니다).

```bash
cd ~/AILeno && git stash push -u -m dev-work
```

## 문서 사이트 (`/docs`)

배포 빌드는 이 문서를 `public/docs/`에 만들어 바이너리에 내장합니다. `사이트주소/docs`로 접속하며 로그인 없이 누구나 볼 수 있습니다. 비밀번호·서버 주소 같은 값은 문서에 쓰지 마세요. 로컬에서 `/docs`를 확인하려면 먼저 빌드합니다.

```bash
mdbook build docs/book -d "$PWD/public/docs"
```

## 헬스체크

| 경로 | 용도 |
|------|------|
| `/healthz` | 프로세스 생존 (liveness) |
| `/readyz` | DB 핑 포함 준비 상태 (readiness) |

두 경로는 세션·전역 필터 바깥에 있어 프로브가 세션을 만들지 않습니다. 요청마다 `X-Request-Id`가 붙습니다.

## 다중 인스턴스 체크리스트

| 항목 | 상태 | 조치 |
|------|------|------|
| 세션 | DB 저장(기본) | 그대로 공유됨 |
| 큐 · 크론 락 | DB(`queue_jobs`, `cron_locks`) | 그대로 공유됨. Job은 멱등하게 |
| 캐시 · rate limit · 로그인 잠금 · JWT 폐기 | 기본 `memory`(프로세스 단위) | **`redis` feature 로 빌드 + `CACHE_DRIVER=redis` + `REDIS_URL`** |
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
