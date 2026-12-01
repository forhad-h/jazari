"""Check that every relative markdown link points to a file that exists.

Usage: python3 -I team/check_links.py [ROOT]
Scans *.md in ROOT, and team/ and docs/ below it. Exits 1 on a broken link.
"""
import pathlib, re, sys

root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".")
files = list(root.glob("*.md"))
for sub in ("team", "docs"):
    files += (root / sub).rglob("*.md")
bad = []
for md in files:
    for target in re.findall(r"\]\(([^)#\s]+)(?:#[^)]*)?\)", md.read_text(encoding="utf-8")):
        if re.match(r"[a-z]+:", target):
            continue
        if not (md.parent / target).exists():
            bad.append(f"{md}: {target}")
if bad:
    print("checks: broken links:\n" + "\n".join(bad), file=sys.stderr)
    sys.exit(1)
