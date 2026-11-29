#!/usr/bin/env bash
# The quality gate: build, tests, lint and doc checks. Exits non-zero on any failure.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v cargo >/dev/null 2>&1; then
  echo "checks: cargo is missing. Install Rust with rustup (https://rustup.rs)." >&2
  exit 1
fi

cargo build --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings

# Every relative markdown link in the docs must point to a file that exists.
python3 -I - <<'PY'
import pathlib, re, sys
bad = []
for md in list(pathlib.Path(".").glob("*.md")) + list(pathlib.Path("company").rglob("*.md")) + list(pathlib.Path("docs").rglob("*.md")):
    for target in re.findall(r"\]\(([^)#\s]+)(?:#[^)]*)?\)", md.read_text(encoding="utf-8")):
        if re.match(r"[a-z]+:", target):
            continue
        if not (md.parent / target).exists():
            bad.append(f"{md}: {target}")
if bad:
    print("checks: broken links:\n" + "\n".join(bad), file=sys.stderr)
    sys.exit(1)
PY
echo "checks: ok"
