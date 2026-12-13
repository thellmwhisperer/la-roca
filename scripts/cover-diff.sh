#!/bin/sh
# Measure only lines in executable regions reached through the CLI.
set -eu
cd "$(git rev-parse --show-toplevel)"
if ! base=${COVER_BASE:-$(git merge-base HEAD origin/main)} || ! git rev-parse --verify "$base^{commit}" >/dev/null 2>&1; then
    echo "cover-diff: cannot find the base commit" >&2
    git branch -a >&2
    exit 1
fi
if git diff --quiet "$base" -- 'src/*.rs'; then
    echo "cover-diff: no Rust changes"
    exit 0
fi
mkdir -p .scratch/coverage
export LLVM_PROFILE_FILE="$PWD/.scratch/coverage/%p-%m.profraw"
tools=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | awk '/^host:/ {print $2}')/bin
RUSTFLAGS="-C instrument-coverage" cargo build --locked --offline --bin roca
python3 -B tests/acceptance.py target/debug/roca
scripts/upgrade-gauntlet.sh target/debug/roca
"$tools/llvm-profdata" merge -sparse .scratch/coverage/*.profraw -o .scratch/coverage/roca.profdata
"$tools/llvm-cov" export -format=lcov -instr-profile .scratch/coverage/roca.profdata target/debug/roca > .scratch/coverage/coverage.info
git diff -U0 "$base" -- 'src/*.rs' > .scratch/coverage/changes
python3 -B - <<'PY'
from pathlib import Path
import re
p=Path(".scratch/coverage")
changed=set()
for line in (p/"changes").read_text().splitlines():
    if line.startswith("+++ b/"):
        path=line[6:]
    if line.startswith("@@ "):
        start,count=re.search(r'\+(\d+)(?:,(\d+))?',line).groups()
        changed.update((path,n) for n in range(int(start),int(start)+int(count or 1)))
missed=[]
for line in (p/"coverage.info").read_text().splitlines():
    if line.startswith("SF:"):
        path=Path(line[3:]).resolve()
    if line.startswith("DA:") and path.is_relative_to(Path.cwd()):
        n,hits,*_=map(int,line[3:].split(",")[:2])
        key=(str(path.relative_to(Path.cwd())),n)
        if not hits and key in changed:missed.append(key)
if missed:raise SystemExit(f"Uncovered changes ({len(missed)}): {missed[:30]}")
PY
