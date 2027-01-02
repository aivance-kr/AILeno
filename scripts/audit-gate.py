#!/usr/bin/env python3
"""의존성 취약점 게이트 (CI: .github/workflows/audit.yml, 로컬: .githooks/pre-push).

1. .cargo/audit.toml 의 예외마다 사유와 만료일이 있고 만료되지 않았는지 확인한다.
2. cargo audit 를 돌린다. 취약점이 있으면 실패하고, 유지보수 중단 같은 경고는 통과한다.

예외 형식(한 줄에 하나): "RUSTSEC-2026-0001", # 사유 | 만료 2026-03-31
"""
import re
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / ".cargo/audit.toml"
NOTE = re.compile(r"#\s*(?P<reason>[^|]*[^|\s])\s*\|\s*만료\s+(?P<until>\d{4}-\d{2}-\d{2})\s*$")


def check_exceptions(text, today):
    """ignore 배열의 예외를 검사해 오류 목록을 돌려준다. 만료일 당일까지는 유효하다."""
    errors = []
    inside = False
    for no, line in enumerate(text.splitlines(), 1):
        code = line.split("#", 1)[0]
        if re.match(r"\s*ignore\s*=", code):
            inside = True
            code = code.split("=", 1)[1]
        if not inside:
            continue
        ids = re.findall(r"""["']([^"']+)["']""", code)
        if "]" in code:
            inside = False
        if not ids:
            continue
        where = f"{CONFIG.name}:{no} {', '.join(ids)}"
        note = NOTE.search(line)
        if len(ids) > 1:
            errors.append(f"{where}: 예외는 한 줄에 하나만 적는다")
        elif not note:
            errors.append(f"{where}: `# 사유 | 만료 YYYY-MM-DD` 가 없다")
        else:
            try:
                until = datetime.strptime(note["until"], "%Y-%m-%d").date()
            except ValueError:
                errors.append(f"{where}: 없는 날짜 {note['until']}")
                continue
            if until < today:
                errors.append(f"{where}: {until} 에 만료됐다. 의존성을 올리거나 사유를 다시 검토해 연장한다")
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
