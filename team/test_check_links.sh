#!/usr/bin/env bash
# Test for team/check_links.py: a good link passes, a broken link fails.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "x" > "$tmp/target.md"
echo "[ok](target.md) [web](https://example.com) [anchor](target.md#top)" > "$tmp/README.md"
python3 -I "$here/check_links.py" "$tmp"
echo "[bad](missing.md)" > "$tmp/BAD.md"
if python3 -I "$here/check_links.py" "$tmp" 2>/dev/null; then
  echo "test_check_links: a broken link did not fail" >&2
  exit 1
fi
echo "test_check_links: ok"
