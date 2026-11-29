# 0001: Architecture

Status: accepted. This records the product as built in version 1.0.15.

## Context

jazari must be one tool. It must be easy to install and run on macOS, Linux and Windows.
It keeps data on the machine. It reacts in milliseconds to Claude Code events. The five-day goal is ease of use, so the
architecture must stay stable while the surface gets simpler.

## Decision

**One Rust binary.** `jazari` is a single program, about 42,000 lines, with no daemon that must run.
Rust gives a fast start, one file to install and safe memory use. The release tool `dist` builds it
for five targets.

**Stack.**

| Need | Choice |
|---|---|
| Terminal UI | `ratatui` 0.30 |
| Command line | `clap` (derive) |
| Storage | SQLite through `rusqlite` with bundled SQLite |
| Share card | `resvg` with bundled Inter fonts (OFL) |
| Time, JSON and hashes | `chrono`, `serde_json`, `sha2` |
| System meters | `sysinfo` |

All versions are pinned in `Cargo.toml` and `Cargo.lock`. CI runs `cargo test --locked`.

**Hooks are the source of status.** `jazari install` registers hooks and a status line in
`~/.claude/settings.json`. Each hook runs `jazari hook`, which appends one trimmed line to
`<data>/claude/events.jsonl`. Transcripts add facts that hooks lack (tokens, interrupts). A
reconciliation step corrects the status. See `CONCEPTS.md`.

**Local data, no account.** Data lives in `~/.jazari`, or in `JAZARI_HOME`. `usage.db` holds the
history and the never-pruned day counter. Nothing leaves the machine unless the user shares it.

**Two parts, one binary.**

- `watch` is the dashboard and the guards. It covers sessions, usage, disk, memory, risk checks,
  messages, answers, coordination, prompts, skills, badges, share and Telegram.
- `build` (the AI company): a supervisor runs tasks from a queue. Each task is a fresh headless
  Claude session in a container, in a fresh clone. Gates run in order: harness checks
  (`company/checks.sh`), evaluator, code review, security review, merge queue.

**Slow work runs on a thread** and reports through a channel that `tick()` reads. Side effects (clipboard,
browser, network, `claude -p`) go through injectable functions, so tests never touch them.

## Module map

| Area | Files in `src/` |
|---|---|
| Entry and commands | `main.rs`, `install.rs`, `update.rs`, `settings.rs`, `settings_view.rs` |
| Hooks and status | `hook.rs`, `events.rs`, `live.rs`, `transcript.rs`, `jsonl.rs`, `statusline.rs` |
| Usage history | `store.rs`, `usage.rs`, `report.rs`, `portable.rs`, `context.rs` |
| Dashboard | `app.rs`, `ui.rs`, `term.rs`, `terminal.rs`, `watch.rs`, `reply_view.rs` |
| Talk to sessions | `channel.rs`, `answer.rs`, `answer_view.rs`, `attach.rs`, `act.rs` |
| Guards | `disk.rs`, `clean.rs`, `clean_judge.rs`, `pressure.rs`, `system.rs`, `focus.rs`, `risk.rs`, `alerts.rs` |
| Coordination, prompts, skills | `board.rs`, `rules.rs`, `skills.rs`, `launch.rs`, `prompt_gen.rs`, `project.rs`, `handoff.rs` |
| Badges and share | `badges.rs`, `badge_art.rs`, `card.rs`, `share.rs`, `share_view.rs`, `share_history.rs` |
| Build part | `src/jazari/` and `build_view.rs`, `build_ui.rs`, `report.rs` |

## Consequences

- Good: one install, no service, offline use, fast hooks.
- Good: tests are in-module and never need a network.
- Cost: a large single crate. A few files pass 2,000 lines. Do not split them in the five-day plan.
- Cost: status depends on Claude Code's hook format. A change there needs a quick fix and a release.
- Cost: bundled SQLite and fonts make the binary big.
- Rule: the five-day plan changes docs, help text, setup flows and defaults. It does not change the
  data format, the hook protocol or the store.

## Alternatives rejected

- A background daemon with a web UI: more setup, more attack surface, an open port.
- A hosted service: needs accounts and uploads, against the local-first promise.
- Node or Python: slower start, and a runtime for the user to install.
