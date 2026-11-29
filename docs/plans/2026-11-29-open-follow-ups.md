# Open follow-ups after 1.0.12

This file lists the work that is still open after release 1.0.12. It also keeps the release steps
and the traps that the team found. Each item is small, or it waits for the founder's decision.

## Waits for the founder

Do not start these items without the founder's explicit choice.

- **A copy of the audit head that this machine cannot change.** The plan for it is item 3 of
  `2026-11-26-jazari-hardening-followups.md`. Every option sends data off the machine:
  - Sigstore Rekor is free, and it holds only public hashes.
  - A GitHub repo with a protected branch is weaker, because an admin token can turn the
    protection off.
  - S3 with Object Lock costs money.

  The founder chose "later" on 2026-11-29.
- **`jazari claude --remote`:** Telegram control of one session that jazari started, as an opt-in
  for each project. It needs the same socket protection as the answer feature.
- **Telegram control of sessions that the founder starts by hand,** as an opt-in. Today the founder
  controls these sessions only from the dashboard.

## Small follow-ups

- **A report for a whole plan:** a task report lists the tasks that it queued, with their report paths.
  jazari does not yet write a report for a whole plan after all its tasks are finished.
- **Task reports in the Build view:** a key that opens the selected task's `human.md`. This change needs
  `src/build_view.rs` and the footer key hints.

- **Paste in the answer box:** the typed line in the `r` answer box (`e`) takes typed keys only.
  Paste needs `src/app.rs` to pass `Event::Paste` to the answer view.
- **Messages held by the dashboard:** the dashboard can quit while it holds a message from `t`.
  Then that message still counts as waiting. `src/channel.rs` can offer a function that drops all held
  messages, and `src/app.rs` calls it when the dashboard exits.
- **Typed answers to multi-select questions:** the `e` key works only for questions with one
  answer. Add multi-select after a test shows the format that the terminal uses.

## How to release

1. Merge the feature pull requests (squash) after CI is green on Linux, macOS and Windows.
2. In a fresh worktree off `origin/main`:
   - Bump `version` in `Cargo.toml`.
   - Run `cargo build --offline`, so that `Cargo.lock` changes too.
   - Rename `## Unreleased` to `## X.Y.Z - YYYY-MM-DD`.
3. Commit `chore(release): X.Y.Z`, open a pull request, and wait for CI. Then squash-merge it.
4. Tag the merge commit `vX.Y.Z` and push the tag. The `Release` workflow (`dist`) builds the
   assets.
5. If the `host` step fails on a GitHub artifact download, run `gh run rerun <id> --failed` once.
6. Check that the release has `jazari-installer.sh` and `jazari-installer.ps1`.

## Traps

- **CHANGELOG after a release:** after a release, `## Unreleased` is gone. A branch that was based
  on the code before the release still has the heading. When that branch merges, git can put its
  bullets inside the released `## X.Y.Z` section with no conflict. Before you merge, run
  `git diff origin/main -- CHANGELOG.md` on the branch. It must show only new lines under
  `## Unreleased`.
- **Line endings on Windows:** Windows CI checks the files out with CRLF line endings. A test
  that splits source text on `"\n"` fails there. Replace `"\r\n"` with `"\n"` first.
- **Hook ownership:** any hook command that runs a file named `jazari` belongs to jazari, and a
  refresh replaces it. A user's own wrapper script needs a different name.
- **Live tests with a Claude session:** use `CLAUDE_CONFIG_DIR=<scratch dir>`, so that the session
  never loads the real `~/.claude/settings.json`. Use `JAZARI_HOME=<scratch dir>` for jazari's
  data.
- **Squash merges and stacked branches:** a stacked branch conflicts after its base is
  squash-merged. Rebase it with `git rebase --onto origin/main <old base commit>`.
- **Message delivery:** a message to another session arrives when that session runs its next tool
  call. An idle session also gets a wake-up.
