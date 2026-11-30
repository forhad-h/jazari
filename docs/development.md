# Development and releasing

How to build, test and release jazari.

## Development

```sh
cargo test
JAZARI_HOME=/tmp/jazari-dev cargo run          # use a separate event log
bash team/checks.sh                            # the full quality gate
```

`team/checks.sh` is the single quality gate, and CI runs it on Linux, macOS and Windows. It
needs `bash`, `cargo` and `python3`. It runs these steps and exits non-zero if one fails:

1. `cargo build --locked`
2. `cargo test --locked`
3. `cargo clippy --locked --all-targets -- -D warnings`
4. A check that every relative link in the Markdown files points to a file that exists
   (`team/check_links.py`), and its test (`team/test_check_links.sh`).

## Releasing

Releases are built by [`dist`](https://opensource.axo.dev/cargo-dist/) in
`.github/workflows/release.yml` for macOS (arm64, x64), Linux (arm64, x64) and Windows (x64).
Bump `version` in `Cargo.toml`, rename `## Unreleased` in `CHANGELOG.md` to `## X.Y.Z - date`
(dist puts that section in the release notes, and `jazari update` shows it as "What's new"),
commit, then:

```sh
git tag v1.0.0 && git push origin v1.0.0
```

After changing `dist-workspace.toml`, run `dist generate` to refresh the workflow.
