#!/usr/bin/env bash
# AINoto 서버 최초 설치. 배포 계정으로 실행한다: bash deploy/setup-ainoto.sh
# 여러 번 실행해도 안전하다(이미 된 단계는 건너뛴다).
#  1) apps/ainoto/.env 생성(없을 때만) + 운영 값 채움 + JWT_SECRET 자동 생성
#  2) DATABASE_URL·SMTP 가 비어 있으면 안내하고 멈춤 → 채우고 다시 실행
#  3) systemd 사용자 서비스 등록 → 배포(deploy-ainoto.sh)
#  4) Apache vhost 반영(비밀번호 없는 sudo 가 있을 때만, 없으면 명령을 출력)
# 전제: Deploy 워크플로가 한 번 실행되어 bin/ainoto 가 있어야 한다.
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD"
app="$root/apps/ainoto"
env="$app/.env"

DOMAIN="${NOTO_DOMAIN:-noto.aivance.kr}"
PORT="${NOTO_PORT:-13041}"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"

[ -x bin/ainoto ] || [ -f incoming/ainoto ] || { echo "ERROR: bin/ainoto 가 없습니다. Actions 에서 Deploy 워크플로를 먼저 실행하세요" >&2; exit 1; }

# KEY=VALUE 를 .env 에 설정한다(활성/주석 처리된 줄은 교체, 없으면 추가). 값에 / & | 가 없다고 가정한다.
set_env() {
  local key="$1" val="$2"
  # 활성 줄(KEY=...) 또는 값만 있는 주석 줄(# KEY=값)만 대상. 설명 문장 속 "# KEY=... 에서는" 같은 주석은 건드리지 않는다.
  if grep -qE "^(${key}=|# ?${key}=[^ ]*$)" "$env"; then
    sed -i.bak -E "s|^(${key}=.*\|# ?${key}=[^ ]*$)|${key}=${val}|" "$env" && rm -f "$env.bak"
  else
    printf '%s=%s\n' "$key" "$val" >> "$env"
  fi
}
get_env() { sed -n "s/^$1=\(.*\)/\1/p" "$env" | tail -n1; }

echo "▶ 1/4 .env"
if [ ! -f "$env" ]; then
  cp "$app/.env.example" "$env"
  chmod 600 "$env"
  set_env APP_ENV production
  set_env APP_PORT "$PORT"
  set_env APP_BASE_URL "https://$DOMAIN"
  set_env SESSION_SECURE true
  set_env TRUST_PROXY true
  set_env FORCE_HTTPS true
  set_env FORCE_HTTPS_HOSTS "$DOMAIN"
  set_env JWT_SECRET "$(openssl rand -base64 48 | tr -d '/+=\n')"
  echo "  .env 생성: $env"
else
  echo "  .env 있음(기존 값 유지)"
fi

echo "▶ 2/4 필수 값 확인"
# 운영은 JWT_SECRET 32바이트 이상이 아니면 기동을 거부한다. 기본값·짧은 값이면 새로 만든다(첫 기동 전이라 안전).
if [ "$(get_env JWT_SECRET | wc -c | tr -d ' ')" -lt 33 ]; then
  set_env JWT_SECRET "$(openssl rand -base64 48 | tr -d '/+=\n')"
  echo "  JWT_SECRET 이 없거나 32바이트 미만이라 새로 생성했습니다"
fi
# 조회수 IP 해시 salt: 비었거나 기본값(change-me-in-production)이면 운영 기동을 거부한다. 새로 만든다.
case "$(get_env VIEW_HASH_SALT)" in
  ""|change-me-in-production)
    set_env VIEW_HASH_SALT "$(openssl rand -base64 48 | tr -d '/+=\n')"
    echo "  VIEW_HASH_SALT 가 없거나 기본값이라 새로 생성했습니다" ;;
esac
missing=()
case "$(get_env DATABASE_URL)" in ""|*root:password@*) missing+=("DATABASE_URL (AINoto 전용 DB, 미리 생성)");; esac
[ -n "$(get_env SMTP_HOST)" ] || missing+=("SMTP_HOST")
[ -n "$(get_env SMTP_FROM)" ] || missing+=("SMTP_FROM")
if [ "${#missing[@]}" -gt 0 ]; then
  echo "  아래 값을 $env 에 채운 뒤 이 스크립트를 다시 실행하세요:" >&2
  printf '   - %s\n' "${missing[@]}" >&2
  exit 2
fi

echo "▶ 3/4 서비스 등록·배포"
if ! systemctl --user cat ainoto >/dev/null 2>&1; then
  systemctl --user link "$root/deploy/ainoto.service"
fi
systemctl --user enable ainoto >/dev/null 2>&1 || true
if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null)" != "yes" ]; then
  if sudo -n true 2>/dev/null; then
    sudo loginctl enable-linger "$USER"
  else
    echo "  참고: 로그아웃 후에도 서비스가 유지되려면 관리자가 'sudo loginctl enable-linger $USER' 를 실행해야 합니다"
  fi
fi
bash "$root/deploy/deploy-ainoto.sh"

echo "▶ 4/4 Apache vhost ($DOMAIN)"
site="/etc/apache2/sites-available/$DOMAIN.conf"
if [ -e "$site" ]; then
  echo "  이미 있음: $site"
elif sudo -n true 2>/dev/null; then
  sudo ln -s "$root/deploy/ainoto.apache.conf" "$site"
  sudo a2ensite "$DOMAIN" >/dev/null
  sudo apache2ctl configtest
  sudo systemctl reload apache2
  echo "  반영 완료"
else
  echo "  비밀번호 없는 sudo 가 없어 건너뜁니다. 관리자가 아래를 실행하세요:"
  echo "    sudo ln -s $root/deploy/ainoto.apache.conf $site"
  echo "    sudo a2ensite $DOMAIN && sudo apache2ctl configtest && sudo systemctl reload apache2"
fi

echo "✅ 설치 완료. 확인: curl -fsS https://$DOMAIN/readyz"
