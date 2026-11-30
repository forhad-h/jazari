#!/usr/bin/env bash
# Test for team/check_links.py: a good link passes, a broken link fails.
set -euo pipefail
# Windows runners often have only "python". Use whichever one really runs.
if python3 -c "" >/dev/null 2>&1; then PY=python3
elif python -c "" >/dev/null 2>&1; then PY=python
else echo "checks: python is missing. Install Python 3." >&2; exit 1; fi
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "x" > "$tmp/target.md"
echo "[ok](target.md) [web](https://example.com) [anchor](target.md#top)" > "$tmp/README.md"
"$PY" -I "$here/check_links.py" "$tmp"
echo "[bad](missing.md)" > "$tmp/BAD.md"
if "$PY" -I "$here/check_links.py" "$tmp" 2>/dev/null; then
  echo "test_check_links: a broken link did not fail" >&2
  exit 1
fi
echo "test_check_links: ok"
