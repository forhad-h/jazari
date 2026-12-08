# jazari

Rust TUI dashboard and CLI for Claude Code sessions (ratatui, rusqlite with bundled SQLite, resvg).
User-facing reference: `README.md` (the short front door) and the files in `docs/`. Product and terms: `PRODUCT.md`, `CONCEPTS.md`.

## Commands

```sh
cargo test                                    # all tests; they live in-module under #[cfg(test)]
cargo clippy --all-targets                    # must stay warning-free
JAZARI_HOME=/tmp/jazari-dev cargo run         # dashboard against a scratch data dir
JAZARI_HOME=/tmp/jazari-dev cargo run -- <subcommand>
```

CI runs `team/checks.sh` (build, test, clippy, doc links) with `--locked` on Linux, macOS and
Windows: commit `Cargo.lock`, and give every `cfg`-gated platform path a fallback. A PR that only
bumps the version runs on Linux only, the PR from `develop` to `main` runs no tests, and a push to
`develop` runs nothing. A push to `main` runs everything plus `cargo build --release --locked`.
The comment at the top of `.github/workflows/ci.yml` lists each case.

## Rules

- Never run `cargo fmt`. The code is not rustfmt-clean, and a format pass rewrites every file.
  Match the surrounding style by hand.
- Anything that writes data during development uses `JAZARI_HOME=<scratch dir>`. Never write to
  `~/.jazari`, and don't run `jazari install`/`uninstall`, which edit
  `~/.claude/settings.json`.
- Tests never touch the clipboard, browser, file manager, network or `claude -p`. Those side effects
  go through injectable functions (`share_view::Env`, `share::Desktop::for_tests()`, `run`
  closures); add new ones the same way.
- Slow work (sync, drafting, image rendering, launching tools) runs on a thread and reports back
  through a channel read in `tick()`. Clipboard copies stay on the main thread, because OSC 52
  writes to the terminal.
- To check a TUI layout, render into `ratatui::backend::TestBackend` at wide (about 182×37) and
  narrow (about 110×33) sizes, and delete the throwaway test afterwards.
- Before changing hooks, rules injection, SVG text or store dedupe, read the matching note in
  `docs/solutions/`.

## Every user-visible change also updates

- `README.md`: the main key list, when a main key changes. The full key list and the details go in the matching `docs/` file (`docs/watch.md`, `docs/build.md`, `docs/guards.md` and the others that README.md links). Keep `README.md` under 150 lines.
- `CHANGELOG.md` under `## Unreleased`: one short line per bullet, shown by `jazari update`.
- `assets/SKILL.md`, when a CLI command or its output changes.
- The footer key hints in `ui.rs` and `ShareView::keys()`.

## Git

- Conventional commits (`feat:`, `fix:`, `chore(release):`). Commit with explicit paths:
  `git commit -- <files>`.
- Work happens on `develop`. Branch from `develop`, and open every PR against `develop`.
  `main` only receives releases, so it always matches the latest release.
- Run `gh pr merge` only when asked, as a standalone command, without `--delete-branch`.
  A PR into `develop` is squash-merged.
- To release:
  1. On a branch from `develop`, bump `Cargo.toml` and `Cargo.lock`, and rename `## Unreleased`
     to `## X.Y.Z - YYYY-MM-DD`. Commit `chore(release): X.Y.Z` and merge that PR into `develop`.
  2. Open a PR from `develop` to `main`. Merge it with a merge commit (`gh pr merge --merge`).
     Then `develop` and `main` keep the same history.
  3. After CI passes on `main`, push the tag `vX.Y.Z` on that merge commit. `dist` builds the
     binaries and creates the GitHub release.

## Output hygiene

Code, comments, docs, commits and PRs describe the work, never the request or the process that
produced it. The full rules are in `assets/OUTPUT-HYGIENE.md`.
