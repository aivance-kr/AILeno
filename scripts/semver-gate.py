#!/usr/bin/env python3
"""aileno 공개 API breaking 게이트 (CI: .github/workflows/semver.yml).

cargo-semver-checks 결과를 crates/aileno/semver-approved.txt 와 대조한다.
둘이 정확히 일치해야 통과한다: 승인 안 된 breaking 도, 더는 없는 승인 항목도 실패다.

로컬 실행: python3 scripts/semver-gate.py  (cargo-semver-checks 0.52 필요)
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APPROVED = ROOT / "crates/aileno/semver-approved.txt"
# DB 백엔드 feature 는 서로 배타적이라 도구 기본값(모든 feature)을 쓸 수 없다.
FEATURES = "mysql,testing"
# 기준 버전(0.4.0)에 없는 feature 는 현재 쪽에만 켠다. 그래야 RedisCache 등이 계속 비교된다.
# 기준 버전을 0.5.0 으로 올리면 FEATURES 로 옮긴다.
CURRENT_ONLY_FEATURES = "redis"
EXIT_BREAKING = 100  # 이 밖의 0 아닌 종료 코드는 도구·빌드 오류다


def die(msg):
    print(f"[semver] 실패: {msg}", file=sys.stderr)
    sys.exit(1)


def load_approved():
    baseline, entries = None, {}
    for no, raw in enumerate(APPROVED.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if m := re.fullmatch(r"baseline = (\d+\.\d+\.\d+)", line):
            baseline = m[1]
            continue
        entry, sep, reason = line.rpartition(" # ")
        if not sep or " | " not in entry or not reason.strip():
            die(f"{APPROVED.name}:{no} 형식은 `lint | 항목 # 승인 근거` 다: {line}")
        entries[entry.strip()] = reason.strip()
    if baseline is None:
        die(f"{APPROVED.name} 에 `baseline = X.Y.Z` 가 없다")
    return baseline, entries


def parse_findings(out):
    """`--- failure <lint>:` 블록의 `Failed in:` 아래 항목을 `lint | 항목` 으로 모은다."""
    found = set()
    for block in re.split(r"^--- failure ", out, flags=re.M)[1:]:
        lint = block.split(":", 1)[0]
        body = block.partition("Failed in:\n")[2]
        items = re.findall(r"^  (\S.*)$", body, flags=re.M)
        if not items:
            die(f"`{lint}` 결과를 해석하지 못했다. 도구 출력 형식이 바뀌었는지 확인")
        for item in items:
            # 기기마다 다른 절대 경로와 줄 번호를 뗀다
            found.add(f"{lint} | " + re.sub(r"/\S*/(src/\S+?):\d+", r"\1", item))
    return found


def crate_version():
    meta = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    )
    return next(p["version"] for p in json.loads(meta.stdout)["packages"] if p["name"] == "aileno")


def breaking_allowed(baseline, version):
    """0.x 는 minor, 1.0 부터는 major 를 올려야 breaking 을 낼 수 있다. 버전을 아직 안 올린 개발 중은 허용."""
    b, v = ([int(n) for n in s.split("-")[0].split(".")] for s in (baseline, version))
    if b == v:
        return True
    return v[0] > b[0] or (b[0] == 0 and v[1] > b[1])


def main():
    sys.stdout.reconfigure(line_buffering=True)  # CI 로그에서 stderr 와 순서가 섞이지 않게
    baseline, approved = load_approved()
    version = crate_version()
    # minor 로 고정: 버전 번호와 무관하게 breaking 은 모두 보고받고, 판정은 승인 목록이 한다
    run = subprocess.run(
        ["cargo", "semver-checks", "-p", "aileno", "--baseline-version", baseline,
         "--release-type", "minor", "--only-explicit-features", "--features", FEATURES,
         "--current-features", CURRENT_ONLY_FEATURES, "--color", "never"],
        cwd=ROOT, stdout=subprocess.PIPE, text=True,
    )
    print(run.stdout)
    if run.returncode not in (0, EXIT_BREAKING):
        die(f"cargo semver-checks 가 오류로 끝났다 (exit {run.returncode})")
    found = parse_findings(run.stdout)
    if run.returncode == EXIT_BREAKING and not found:
        die("breaking 이 보고됐지만 항목을 읽지 못했다")

    new, stale = sorted(found - approved.keys()), sorted(approved.keys() - found)
    print(f"[semver] {baseline} → {version}: breaking {len(found)}건, 승인 {len(approved)}건")
    if new:
        print(f"\n승인 안 된 breaking {len(new)}건. 의도한 것이면 {APPROVED.relative_to(ROOT)} 에 근거와 함께 추가:")
        print("\n".join(f"{e} # <근거>" for e in new))
    if stale:
        print(f"\n목록에는 있으나 실제로는 없는 breaking {len(stale)}건. 지울 것:")
        print("\n".join(stale))
    if new or stale:
        die("승인 목록과 실제 breaking 이 다르다")
    if found and not breaking_allowed(baseline, version):
        die(f"{version} 은 {baseline} 과 호환돼야 하는 버전이다. breaking 을 내려면 0.x 는 minor, 1.0 이후는 major 를 올린다")
    print("[semver] 통과")


if __name__ == "__main__":
    main()
