# Architecture

This page explains the data flow, the usage database, the build pipeline and where
each feature lives in `src/`. For terms, see [CONCEPTS.md](../CONCEPTS.md). For the user view of
status rules and data folders, see [How it works](how-it-works.md).

Each claim names the file that holds it. The decision record is
[team/DECISIONS/0001-architecture.md](../team/DECISIONS/0001-architecture.md).

## One program

jazari is one Rust binary. No daemon must run. `main.rs` declares every module and parses the
command line with `clap`. Data lives in `~/.jazari`, or in `JAZARI_HOME` (`data_dir` in `main.rs`).
Claude Code's own files are in the `claude/` folder inside it (`claude_data_dir` in `main.rs`).

Slow work runs on a thread and reports through a channel that the dashboard reads in `tick()`
(`app.rs`). Side effects such as the clipboard and `claude -p` go through injectable functions, so
tests never touch them (see [Development](development.md)).

## From hook to dashboard

```
Claude Code event
      |
      v
jazari hook  --append-->  claude/events.jsonl  --tail-->  dashboard
 (hook.rs)                 (rotates at 20 MB)             (app.rs)
                                                              |
status line --> claude/status/<id>.json -----------------+    v
 (statusline.rs)                                         +--> events::apply
                                                              + reconcile
transcript JSONL (tokens, interrupts) ----------------------> (events.rs, model.rs)
```

1. `jazari install` adds the hooks and the status line to `~/.claude/settings.json`
   (`install.rs`).
2. Claude Code runs `jazari hook` for each event. It trims the event and appends one line to
   `events.jsonl` (`run` and `append` in `hook.rs`). At 20 MB it renames the log to
   `events.1.jsonl` (`MAX_LOG_BYTES` in `hook.rs`).
3. The dashboard reads new lines with `JsonlTail` (`jsonl.rs`). It starts from `events.1.jsonl`,
   then follows `events.jsonl` (`app.rs`).
4. `events::apply` turns each event into session state (`events.rs`). The `Status` order is in
   `model.rs`.
5. Reconciliation then fixes the status with facts from the transcript (`Session::reconcile` in
   `model.rs`, called from `app.rs`). The transcript reader is `transcript.rs`.
6. The status line command saves exact context and rate-limit figures to `claude/status/<id>.json`
   (`statusline.rs`).

The hook has two more jobs. On `SessionEnd` it starts `jazari watch sync` in the background. On
`SessionStart` it starts the disk watcher and refreshes the hooks (`hook.rs`).

## The usage database

```
transcripts (~/.claude/projects)
      |  sync_dir
      v
~/.jazari/usage.db
  sessions · usage_daily · skill_runs      detail history (retention can prune it)
  token_days · legacy_totals               permanent day counter
  skills_seen · badge_best · cleanups      never pruned
      |
      +--> Usage view, reports, badges, export
```

- `store.rs` owns the SQLite file `usage.db` and its tables. `open_and_sync` reads transcripts
  into it, and `sync_dir` does the work.
- Retention prunes the detail tables only. `token_days` is never pruned, so all-time totals stay
  right. The comments in `store.rs` say so. See "Day counter" in [CONCEPTS.md](../CONCEPTS.md).
- `usage.rs` shows the Usage view and runs the background sync.
- Reports and SQL come from `report.rs`. Export and import come from `portable.rs`.

## The build pipeline

```
founder  ->  queue  ->  supervisor  ->  worker (headless claude -p, in a container)
(shell or Telegram)       |                  |
                          |            commits come back as a bundle
                          v
        1 harness checks (team/checks.sh)  ->  2 CI on GitHub  ->  3 evaluator
        and secret scan                          (if on)                |
                                                                        v
        5 merge queue: checks again, then merge  <-  4 code review and security review
```

The gates run in this order (the header of `jazari/supervisor.rs`):

1. **Harness checks.** The base branch's `team/checks.sh` runs on a fresh clone. A secret scan
   of the diff runs too.
2. **CI on GitHub**, only for a product that turns it on. The host pushes the task branch, and
   the next gate starts after the product's workflows pass on it (`jazari/ci.rs`).
3. **Evaluator.** A fresh, read-only judge scores the work against the role's rubric, with the
   check output and the CI result as evidence.
4. **Code review, then security review.** Both are read-only. Documentation-only changes skip
   them. Any change to `checks.sh` gets both.
5. **Merge queue.** The approved commit is merged aside, and the checks run again on the result.
   Only then does the default branch move.

A failed gate sends a fix task back. The founder decides after `MAX_ROUNDS` (3) rounds. The
queue, runs and judgments are in SQLite, in `~/.jazari/build/jazari.db` (`jazari/store.rs`).

## The chat and the request layer

Text that you type goes through the request layer (`src/request/`) and, when needed, the chat
engine (`src/control/`). Both serve the dashboard's input field, the Build chat, Telegram and
`jazari ask`.

```
text  ->  matcher  ->  found: draft, gate, run
(request/matcher.rs)   |
                       v  not found, or a question
                  engine (control/mod.rs): rounds of tool calls
                       |
                       v  proposals, as data
                  gate (request/gate.rs, instruct.rs)  ->  registry action runs
```

1. **Matcher.** `request::quick` tries code only: a slash command, the name of an action, the
   details in the text (`request/matcher.rs`), and the answer to an open draft
   (`request/draft.rs`). This step makes no model call.
2. **Engine.** Text that the matcher cannot place, and every question, goes to `control::ask`.
   The engine makes one `claude -p` call for each round, with no tools of Claude Code
   (`control/brain.rs`). The model answers with JSON: tool calls or the final answer. jazari runs each
   tool call as Rust code (`control/tools.rs`, `control/sessions.rs`) and adds the result to the next round as
   marked, untrusted data. `control/snapshot.rs` writes the state that opens each question.
   `control/shape.rs` renders the answer, so the model cannot change its shape.
3. **Gate.** A proposal never runs inside the engine. It becomes an ask that waits for your yes.
   The gate (`request/gate.rs`, and `instruct.rs` for sessions) decides what the action needs: a tap,
   Touch ID, the authenticator code, or nothing for the small auto list. A proposal from the model
   is never "sure", and the gate can raise a tier but never lower it. Only the gate makes the ticket
   that a change needs.
4. **Registry.** `request/registry.rs` holds the actions. An action that passes the gate runs
   through its registry row, the same way as the typed command.

Around the engine:

- `control/memory.rs` keeps the chat's thread, the numbered asks and the standing rules in the
  build database, and reads your answer to the asks with no model call.
- `control/auto.rs` runs the auto list, and `control/diagnose.rs` starts a diagnosis of a stuck
  task. `control/notes.rs` turns build events into notes (`pushes` decides what Telegram gets).
- `control/eval.rs` scores the chat in fake worlds (`jazari build evals --chat`).

The user view of all this is [The chat](control.md).

## Where each feature lives

Every file in `src/` is named once in these tables.

### Entry and setup

| Files | What they do |
|---|---|
| `main.rs` | Command line and start-up |
| `install.rs` | Adds and removes hooks in `~/.claude/settings.json` |
| `update.rs` | Self-update from GitHub releases |
| `settings.rs`, `settings_view.rs` | Settings file and the settings view (`,`) |
| `keys.rs` | The keys of each dashboard view, one table per view; the footer and the key list read it |
| `account.rs` | Which Claude account is signed in |

### Hooks and status

| Files | What they do |
|---|---|
| `hook.rs` | `jazari hook`: appends events |
| `events.rs` | Events to session state |
| `model.rs` | `Status`, `Session` and reconciliation |
| `jsonl.rs` | Reads new lines of an append-only file |
| `transcript.rs` | Tokens and skill use from transcripts |
| `statusline.rs` | The status line command |
| `live.rs` | `jazari watch status`: the live view as text |

### Usage history

| Files | What they do |
|---|---|
| `store.rs` | The usage database |
| `usage.rs` | Usage view and background sync |
| `usage_guard.rs`, `after_reset.rs` | The usage limit guard, and what happens to a stopped session after the reset |
| `why.rs` | Why a session or a task stopped: the reason, where the work stands and how to go on |
| `carry.rs` | `jazari watch carry`: copy a session after a switch of Claude account |
| `report.rs` | `watch report` and `watch sql` |
| `portable.rs` | Export and import |
| `context.rs` | `watch context`: how full a session's context is |
| `handoff.rs`, `handoff_pick.rs` | Save a handoff prompt, and choose what the next session starts with |

### Dashboard

| Files | What they do |
|---|---|
| `app.rs` | Dashboard state and the `tick()` loop |
| `app/requests.rs` | The input field's keys, requests from the dashboard, and the actions that only a window runs |
| `input_bar.rs` | The input field at the bottom of every window, its two focus states, and the reply strip |
| `help_view.rs`, `help_ui.rs`, `help_chat.rs` | The conversation with jazari (the request "show the chat"), and answers from jazari's docs |
| `help_eval.rs` | Checks of the answers from the docs, for developers |
| `chat_view.rs`, `chat_ui.rs` | The Build view's chat: one discussion as a transcript, and its drawing |
| `session_view.rs` | A session's screen (enter on a session): its conversation, what waits, and where typed text goes |
| `app/workers.rs` | The workers of `jazari build supervisor` as dashboard rows |
| `ui.rs` | Draws the screens, and holds the footer key hints |
| `term.rs`, `terminal.rs` | Keeps complex text aligned, and opens a new terminal |
| `watch.rs` | `jazari guard`: the background disk watcher |
| `reply_view.rs` | The last reply of a session (`ctrl+o`) |
| `pin.rs` | A window that lists sessions and stays on top |
| `clipboard.rs` | Copy text to the clipboard |

### Requests in plain English and the chat

| Files | What they do |
|---|---|
| `request/mod.rs` | The request layer: one request from the dashboard, `jazari ask`, the build shell or Telegram, to a question, a confirmation or a run |
| `request/registry.rs` | The action table: phrases, details, risk and the input paths of each action; the build rows come from the build command table |
| `request/matcher.rs`, `request/draft.rs` | The fast matcher (code only), and the questions for each missing detail |
| `request/model.rs` | The model step when the matcher finds nothing, and the phrases that the founder confirmed |
| `request/gate.rs` | The rules for each input path, and the gate that every change passes; only it makes the ticket that a change needs |
| `request/settings.rs` | The settings that a request can change, their temporary values and the Touch ID rule for a looser change |
| `request/cli.rs`, `request/paths.rs` | `jazari ask` and the dashboard's place for requests; Telegram and the build shell |
| `control/mod.rs`, `control/brain.rs`, `control/shape.rs` | The chat engine, the model call of one round, and the answer shape |
| `control/tools.rs`, `control/snapshot.rs`, `control/sessions.rs` | The read tools, the state at the start of each question, and the tools and cards for your sessions |
| `control/memory.rs`, `control/auto.rs`, `control/diagnose.rs`, `control/notes.rs`, `control/eval.rs` | The thread, asks and rules; the auto list; the diagnosis of a stuck task; notes; the chat's own check |

### Talk to sessions

| Files | What they do |
|---|---|
| `channel.rs` | Messages to and from running sessions |
| `answer.rs`, `answer_view.rs` | Answer a prompt or question (`r`, or a short answer on the session's screen) |
| `attach.rs` | Images attached to a message |
| `act.rs` | The gate that every outside action passes |
| `instruct.rs`, `totp.rs` | The gate for instructions from your sessions, its tiers and proofs, and authenticator codes |
| `peer.rs`, `presence.rs` | Who is on a local socket, and whether the user is present |
| `alerts.rs` | Sounds and desktop notifications |

### Guards

| Files | What they do |
|---|---|
| `disk.rs` | Free space and warning levels |
| `clean.rs`, `clean_judge.rs`, `clean_view.rs` | Disk cleanup, Claude's opinion, and the view (`D`) |
| `pressure.rs`, `system.rs` | Memory and CPU pressure, and the system meters |
| `focus.rs` | Free memory by closing apps |
| `risk.rs` | The command check (`jazari guard --hook`) |

### Prompts, skills and projects

| Files | What they do |
|---|---|
| `board.rs` | The shared `AGENT-BOARD.md` |
| `rules.rs` | The prompts that jazari ships |
| `skills.rs`, `skill_check.rs` | Skills, and making a session load one at the right step |
| `launch.rs` | `jazari claude`: start Claude Code with the project's set |
| `prompt_gen.rs`, `prompt_view.rs` | Write a prompt from an idea, and its view |
| `project.rs`, `pick_term.rs` | Prompts and skills for one project, and the terminal picker |

### Badges and sharing

| Files | What they do |
|---|---|
| `badges.rs`, `badge_art.rs` | Ranks, achievements and their art |
| `card.rs`, `shot.rs` | The share card PNG and the badge view PNG |
| `share.rs`, `share_view.rs`, `share_history.rs` | Share to LinkedIn, its view, and past lines |

### Build part

| Files | What they do |
|---|---|
| `build_view.rs`, `build_ui.rs` | The Build view (the request `build`) and its drawing |
| `jazari/mod.rs` | Module list and the build command table |
| `jazari/supervisor.rs` | Runs tasks and the gates |
| `jazari/ci.rs` | CI on GitHub: pushes a task branch, reads its runs, deletes it after the merge |
| `jazari/worker.rs`, `jazari/sandbox.rs`, `jazari/egress.rs` | One worker run, its container, and the only way out |
| `jazari/store.rs`, `jazari/dashboard.rs`, `jazari/ledger.rs` | The task database, the Build view's reads and writes, the message ledger |
| `jazari/git.rs`, `jazari/manifest.rs`, `jazari/report.rs` | Git on the host, the manifest, task reports |
| `jazari/limits.rs`, `jazari/cadence.rs`, `jazari/routine.rs` | Usage windows, autonomous mode, and answers to worker questions |
| `jazari/personas.rs`, `jazari/profile.rs`, `jazari/evals.rs`, `jazari/retro.rs` | Roles, the founder profile, regression checks, the team retro |
| `jazari/branch.rs`, `jazari/dupes.rs`, `jazari/feed.rs` | A task branch compared with main and updated from main, duplicate tasks, and the build events |
| `jazari/desk.rs`, `jazari/schedule.rs`, `jazari/model_choice.rs` | Desk hours, which task runs next under the token caps, and the model and effort of a task |
| `jazari/asks.rs`, `jazari/discuss.rs`, `jazari/intent.rs` | A question to you, discussions, and plain-English requests in the form of build commands |
| `jazari/session_cli.rs` | The build commands for instructions from sessions, and for Telegram control |
| `jazari/connections.rs`, `jazari/accounts.rs` | What the build work connects to, and the saved Claude tokens and Telegram bots |
| `jazari/commands.rs`, `jazari/shell.rs`, `jazari/spinner.rs`, `jazari/classify.rs`, `jazari/llm.rs` | Shared commands, the build shell, its status line, message sorting and small model calls |
| `jazari/telegram.rs`, `jazari/bridge.rs`, `jazari/card.rs`, `jazari/service.rs`, `jazari/secrets.rs`, `jazari/audit.rs` | Telegram API, the bridge, message shape, background services, secrets, the audit log |

## Rules for changes

- Keep the hook protocol, the event format and the usage store as they are.
  Change them only if a new decision record says so.
- Add a user-visible change to `README.md`, `CHANGELOG.md` and the matching file in `docs/`
  (see `CLAUDE.md`).
