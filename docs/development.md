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
4. A check that every relative link in the Markdown files leads to a file that exists. The check is
   `team/check_links.py`. Its test is `team/test_check_links.sh`.

### Help chat eval

The Help window's answers have their own eval. The questions and what each answer must have are in
`assets/help_evals.json`. The eval asks each question with the real model, so it spends Claude
usage, and `cargo test` never runs it. It needs a scratch `JAZARI_HOME`:

```sh
JAZARI_HOME=/tmp/jazari-dev cargo run -- help --eval                                # every question, fixed checks only
JAZARI_HOME=/tmp/jazari-dev cargo run -- help --eval --judge                        # a model judges each answer too
JAZARI_HOME=/tmp/jazari-dev cargo run -- help --eval --only telegram-replace-bot    # some questions, ids separated by commas
```

It prints a score table and the answers that failed, and it saves the run in
`$JAZARI_HOME/help-evals/`. Run it before and after you change the Help chat's prompt, its search
or the docs. Then compare the two runs.

## Releasing

[`dist`](https://opensource.axo.dev/cargo-dist/) builds releases in `.github/workflows/release.yml`.
It builds for macOS (arm64, x64), Linux (arm64, x64) and Windows (x64).
Bump `version` in `Cargo.toml`. Rename `## Unreleased` in `CHANGELOG.md` to `## X.Y.Z - date`.
Dist puts that section in the release notes, and `jazari update` shows it as "What's new".
Then commit and run:

```sh
git tag v1.0.0 && git push origin v1.0.0
```

After changing `dist-workspace.toml`, run `dist generate` to refresh the workflow.
