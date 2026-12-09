#!/usr/bin/env bash
# CI4(ci4-board) vs aileno 읽기 API 벤치마크 (ApacheBench).
# 사용: scripts/bench-ci4.sh [요청수=5000] [동시성=32] [반복=3]
# 두 서버가 이미 떠 있어야 한다: CI4_URL(기본 13052), AILENO_URL(기본 13051). 절차는 docs 참고.
set -euo pipefail

N=${1:-5000}; C=${2:-32}; RUNS=${3:-3}
CI4_URL=${CI4_URL:-http://127.0.0.1:13052}
AILENO_URL=${AILENO_URL:-http://127.0.0.1:13051}
ARTICLE=${ARTICLE:-26404}   # 게시판 free 의 글
SLUG=${SLUG:-free}

paths=(
  "boards"
  "boards/$SLUG"
  "boards/$SLUG/articles?per_page=15"
  "boards/$SLUG/articles?per_page=15&page=50"
  "boards/$SLUG/articles?keyword=ci"
  "boards/$SLUG/articles/$ARTICLE"
  "boards/$SLUG/articles/$ARTICLE/comments"
)

run_ab() { # url -> "rps mean_ms p95_ms failed"
  local out
  out=$(ab -q -n "$N" -c "$C" "$1" 2>&1)
  local rps mean p95 non2xx
  rps=$(awk '/Requests per second/{print $4}' <<<"$out")
  mean=$(awk '/Time per request:.*\(mean\)$/{print $4}' <<<"$out" | head -1)
  p95=$(awk '$1=="95%"{print $2}' <<<"$out")
  non2xx=$(awk '/Non-2xx responses/{print $3}' <<<"$out")
  echo "$rps $mean $p95 ${non2xx:-0}"
}

median() { sort -g | awk '{a[NR]=$1} END{print a[int((NR+1)/2)]}'; }

echo "n=$N c=$C runs=$RUNS (중앙값)"
printf '| 엔드포인트 | CI4 req/s | aileno req/s | 배수 | CI4 p95(ms) | aileno p95(ms) | 오류 |\n|---|---:|---:|---:|---:|---:|---:|\n'
for p in "${paths[@]}"; do
  for base in "$CI4_URL" "$AILENO_URL"; do
    ab -q -n 300 -c "$C" "$base/api/v1/$p" >/dev/null 2>&1 || true   # 워밍업
  done
  declare -a cr=() ar=() cp=() ap=(); errs=0
  for _ in $(seq "$RUNS"); do
    read -r rps _ p95 e < <(run_ab "$CI4_URL/api/v1/$p");    cr+=("$rps"); cp+=("$p95"); errs=$((errs + e))
    read -r rps _ p95 e < <(run_ab "$AILENO_URL/api/v1/$p"); ar+=("$rps"); ap+=("$p95"); errs=$((errs + e))
  done
  c=$(printf '%s\n' "${cr[@]}" | median); a=$(printf '%s\n' "${ar[@]}" | median)
  cpm=$(printf '%s\n' "${cp[@]}" | median); apm=$(printf '%s\n' "${ap[@]}" | median)
  printf '| `%s` | %s | %s | %.1fx | %s | %s | %s |\n' "$p" "$c" "$a" "$(echo "$a / $c" | bc -l)" "$cpm" "$apm" "$errs"
  unset cr ar cp ap
done
