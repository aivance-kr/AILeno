#!/usr/bin/env bash
# 운영 서버에서 현재 체크아웃을 릴리즈 빌드하고 서비스를 재시작한다.
# 배포 계정으로 실행한다: bash deploy/deploy.sh
set -euo pipefail

cd "$(dirname "$0")/.."

[ -f .env ] || { echo "ERROR: $PWD/.env 가 없습니다" >&2; exit 1; }

# 비대화형 SSH 에는 cargo PATH 와 사용자 systemd 버스 경로가 없다
export PATH="$HOME/.cargo/bin:$PATH"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
# 비공개 의존성(ainex-core)은 서버 git 의 자격 증명으로 받는다
export CARGO_NET_GIT_FETCH_WITH_CLI=true
export GIT_TERMINAL_PROMPT=0

echo "▶ 릴리즈 빌드"
cargo build --release --locked

echo "▶ 서비스 재시작"
systemctl --user daemon-reload
systemctl --user restart aileno

port="$(sed -n 's/^APP_PORT=\([0-9]*\).*/\1/p' .env | tail -n1)"
url="http://127.0.0.1:${port:-3000}/readyz"

echo "▶ 헬스체크: $url"
for _ in $(seq 1 30); do
  sleep 2
  # 포트를 다른 프로세스가 쓰고 있어도 통과하지 않도록 서비스 상태를 함께 본다
  if systemctl --user is-active --quiet aileno && curl -fsS "$url" >/dev/null 2>&1; then
    echo "✅ 배포 완료: $(git rev-parse --short HEAD)"
    exit 0
  fi
done

# 운영 로그는 CI 로그로 내보내지 않는다
echo "ERROR: 헬스체크 실패. 서버에서 journalctl --user -u aileno 를 확인하세요" >&2
exit 1
