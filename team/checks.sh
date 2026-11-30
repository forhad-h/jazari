#!/usr/bin/env bash
# The quality gate: build, tests, lint and doc checks. Exits non-zero on any failure.
set -euo pipefail
cd "$(dirname "$0")/.."
# Fall back to the git root of the current folder if the script sits outside the project.
if [ ! -f Cargo.toml ]; then
  root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
  if [ -n "$root" ] && [ -f "$root/Cargo.toml" ]; then cd "$root"; fi
fi
if [ ! -f Cargo.toml ]; then
  echo "checks: Cargo.toml not found. Run the script from inside the project." >&2
  exit 1
fi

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
for md in list(pathlib.Path(".").glob("*.md")) + list(pathlib.Path("team").rglob("*.md")) + list(pathlib.Path("docs").rglob("*.md")):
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
