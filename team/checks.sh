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

# Windows runners often have only "python". Use whichever one really runs.
if python3 -c "" >/dev/null 2>&1; then PY=python3
elif python -c "" >/dev/null 2>&1; then PY=python
else echo "checks: python is missing. Install Python 3." >&2; exit 1; fi
# Every relative markdown link in the docs must point to a file that exists.
"$PY" -I team/check_links.py .
bash team/test_check_links.sh
echo "checks: ok"
