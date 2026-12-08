# Dashboard follow-ups after 1.2.3

This plan continues `docs/plans/2026-12-08-sidebar-dashboard.md`. Version 1.2.3 shipped the
sidebar, the `/` menu, cards, the marked last reply, the docked question box for sessions, and the
dashboard without single-letter keys.

Work on the branch `agent-chat-in-conversation` (pushed, no PR yet). It already has one commit,
"fix: show jazari's replies inside the row's conversation". Add the work in this plan to the same
branch, then open one PR into `develop`.

## 1. Answer the questions of jazari's workers in the dashboard (urgent)

**The problem:** the header says `3 wait for you: jazari build (3)`, but no screen lets the user
answer. Since 1.2.3:

- A team row, such as `load-test-kit`, shows the team's details (`View::History`). The details
  show the run, but not the question.
- The Build view (the jazari build row) answered with single keys: `1-4`, `a`, `y`, `n`. These
  keys no longer reach the Build view, because every letter types into the input field.
- The `/answer <task> <text>`, `/approve <task>` and `/deny <task>` build commands work, but
  nothing on screen shows the question, its options or the task number.

**What to build:** a docked question box for a worker's question or approval. It should work the
same way as the docked box for a session (`AnswerView::draw_docked` in `src/answer_view.rs`):

- It docks over the input field when the selected row has a waiting question: a team row with
  `team().waiting()`, or the jazari build row with any waiting task (oldest first).
- A question shows numbered options, `(Recommended)` in green, and a last row "Type something".
  Number keys pick an option, and `enter` sends.
- An approval shows `1 Approve` and `2 Deny`. An approval keeps the same presence check (Touch
  ID) that the Build view uses.
- The answer goes through the same path as the Build view's answer today, so "Already answered in
  Telegram" still works. Read `src/build_view.rs` (how it answers a task: search for `question`,
  `approval`, `answer`) and `answer_key()` and `open_build_at()` in `src/app/requests.rs`.
- `esc` closes the box until another question comes, as for sessions (`answer_dismissed` in
  `src/app.rs`, `dock_answer()` in `src/app/rows.rs`).
- Selecting a team row whose task waits shows the box at once. The amber band in the header names
  the waiting task, such as `load-test-kit #259 (question)`, in place of `jazari build (3)`.

Tests: render the box in `ratatui::backend::TestBackend` at about 182×37 and 110×33, check the
number keys, and check that an answer reaches the same function as the Build view's answer.
Tests never touch jazari's store: build `BuildView` and the task rows by hand, as the tests in
`src/build_view.rs` do.

## 2. The working line names a background shell that has ended

The spinner line of a working session can name `background shell: until gh run list …` long after
that shell has ended. The name comes from `Session::work()` → `shells()` in `src/model.rs`, which
reads `stats.background`. A Bash call with `run_in_background`, or one that Claude Code moved to
the background after its timeout, seems to stay in that list after it ends. Find where
`src/transcript.rs` adds and removes background shells, and remove a shell when its end shows in
the transcript. Add a test with a transcript where such a shell ends.

## 3. The working line says "waiting for your prompt" while the session works

`working_line()` in `src/session_view.rs` shows `s.detail`. While the status is Active, that
detail can still be an old "waiting for your prompt". Show the detail only when it describes
work, such as a tool call, and test it.

## 4. Smaller items

- The Build view's Connections box opened only with the `L` key. Add `/connections` to the jazari
  build commands in `src/slash.rs` (a dashboard command, as `/supervisor` is), and make it open the
  box.
- The Build view still has code for the removed single keys (`S`, `L`, `c`, `y`, `n`, `a`, `q`, its
  own `/` and `:` lines). After item 1, remove the code that no key can reach, and update
  `BuildView::keys()`.

## Then

1. Update `docs/watch.md`, `docs/build.md` and `CHANGELOG.md` (under `## Unreleased`).
2. Run `cargo test` and `cargo clippy --all-targets`. Both must be clean.
3. Open the PR into `develop`. When CI passes, release 1.2.4 with the steps in `CLAUDE.md`
   ("To release").

## Things to know

- The agent board rules apply: register on `AGENT-BOARD.md`, and claim files before editing them.
- jazari refuses `tmux send-keys`, so the dashboard cannot be driven by typed keys. Check the
  layout with `TestBackend` renders.
- A jazari check refuses a shell command whose text names a way to type keys into another
  program, even inside a string. Edit files with the file tools.
- The test `share::tests::a_clean_reply_is_the_line_and_the_call_is_isolated` can fail under load.
  Run it again on its own.
