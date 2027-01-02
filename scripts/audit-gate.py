#!/usr/bin/env python3
"""의존성 취약점 게이트 (CI: .github/workflows/audit.yml, 로컬: .githooks/pre-push).

1. .cargo/audit.toml 의 예외마다 사유와 만료일이 있고 만료되지 않았는지 확인한다.
2. cargo audit 를 돌린다. 취약점이 있으면 실패하고, 유지보수 중단 같은 경고는 통과한다.

예외 형식(한 줄에 하나): "RUSTSEC-2026-0001", # 사유 | 만료 2026-03-31
Python 3.11 이상이 필요하다(tomllib).
"""
import re
import subprocess
import sys
import tomllib
from datetime import datetime, timedelta, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / ".cargo/audit.toml"
ENTRY = re.compile(
    r"""^\s*["'](?P<id>[^"']+)["']\s*,?\s*#\s*(?P<reason>[^|]*[^|\s])\s*\|\s*만료\s+(?P<until>\d{4}-\d{2}-\d{2})\s*$"""
)


def check_exceptions(text, today):
    """audit.toml 을 검사해 오류 목록을 돌려준다. 만료일 당일까지는 유효하다.

    예외 목록은 cargo audit 와 똑같이 TOML 로 읽는다. 줄 모양만 보면 다른 표기로 검사를 피할 수 있다.
    """
    try:
        config = tomllib.loads(text)
    except tomllib.TOMLDecodeError as e:
        return [f"{CONFIG.name}: TOML 오류: {e}"]
    advisories = config.get("advisories", {})
    if set(config) - {"advisories"} or not isinstance(advisories, dict) or set(advisories) - {"ignore"}:
        return [f"{CONFIG.name}: [advisories] 의 ignore 만 쓸 수 있다 (severity_threshold 등은 검사를 약하게 한다)"]
    ids = advisories.get("ignore", [])
    if not isinstance(ids, list) or not all(isinstance(i, str) for i in ids):
        return [f"{CONFIG.name}: ignore 는 문자열 배열이어야 한다"]

    errors = []
    notes = [m for m in map(ENTRY.match, text.splitlines()) if m]
    for id_ in sorted(set(ids)):
        found = [m for m in notes if m["id"] == id_]
        if ids.count(id_) != 1 or len(found) != 1:
            errors.append(f"{id_}: 한 줄에 하나씩, 한 번만 `\"{id_}\", # 사유 | 만료 YYYY-MM-DD` 로 적는다")
            continue
        try:
            until = datetime.strptime(found[0]["until"], "%Y-%m-%d").date()
        except ValueError:
            errors.append(f"{id_}: 없는 날짜 {found[0]['until']}")
            continue
        if until < today:
            errors.append(f"{id_}: {until} 에 만료됐다. 의존성을 올리거나 사유를 다시 검토해 연장한다")
    return errors


def main():
    today = datetime.now(timezone(timedelta(hours=9))).date()
    errors = check_exceptions(CONFIG.read_text(encoding="utf-8"), today) if CONFIG.exists() else []
    for e in errors:
        print(f"[audit-gate] {e}", file=sys.stderr)
    # 예외가 잘못됐어도 취약점 결과까지 한 번에 보여준다.
    code = subprocess.run(["cargo", "audit"], cwd=ROOT).returncode
    return 1 if errors or code else 0


if __name__ == "__main__":
    sys.exit(main())
