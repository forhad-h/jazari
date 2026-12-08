# Dashboard with a sidebar and `/` commands

The dashboard gets one layout. A session sidebar is on the left. On the right, one content pane
has the input field under it. You select a session, and you type `/` commands or plain text for
it. Single-letter keys go away. A few keys stay, only for moving around.

## What exists already

The new layout reuses these parts. It does not replace them.

| Part | File | What it gives the new layout |
|---|---|---|
| The input field under every window | `src/input_bar.rs` | text, image paste, history (`ctrl+p`/`ctrl+n`), confirmations |
| The session screen | `src/session_view.rs` | the conversation, the waiting prompt, routing of typed text |
| The action table | `src/request/registry.rs` | one row per action, with its summary, details and risk |
| The build command table | `src/jazari/commands.rs` (`SPECS`) | the build commands, already slash commands |
| The answer view | `src/answer_view.rs` | questions with tabs, options, descriptions and previews |
| Each window's drawing | `src/ui.rs`, `build_ui.rs`, `settings_view.rs`, `clean_view.rs` | drawn into the right pane, with a smaller area |

## The layout

```
┌ header: disk · memory · CPU · 5h and 7d usage ─────────────────────────────────┐
┌ Sessions ──────────┐┌ fix login · api · working · ctx 62% left ─────────────────┐
│ ◆ jazari watch     ││                                                           │
│ ────────────────── ││   right pane: the session's info, its conversation,       │
│ ● fix login     ?  ││   or the view of the last command (/disk, /details …)     │
│ ○ docs cleanup     ││                                                           │
│ ────────────────── ││ ┌ Question from Claude ─────────────────────────────────┐ │
│ ◆ jazari build  2! ││ │ › 1. SQLite (Recommended)  fast, no Docker            │ │
│   shop · 2 running ││ └───────────────────────────────────────────────────────┘ │
│   blog · idle      ││ > /de                                                     │
│                    ││   /details   history, subagents and messages              │
└ ctrl+b hide ───────┘└ esc back · ctrl+t info/chat · alt+↑↓ session ────────────┘
```

### The sidebar

Rows, from top to bottom:

1. **jazari watch**: always first. It stands for the machine and the app itself.
2. The Claude Code sessions that you started. Sessions that need you come first, then working
   sessions, then idle sessions. Ended sessions are hidden (`/ended` shows them).
3. **jazari build**: always after the sessions. It stands for jazari's build work: products,
   tasks and the supervisor.
4. jazari's team rows, one per product, indented under jazari build.

The two fixed rows look different from session rows, so that they are easy to find:

- a `◆` mark in place of the status dot, and the name in bold.
- a background band across the whole row (a dark grey, `Indexed(236)`).
- an accent colour per row: cyan for jazari watch, magenta for jazari build.
- a thin rule on each side of the group of sessions.
- a count on the right, such as `2!`, when something there needs you.

Each session row shows its status dot, its name, and a `?` when a question or a permission
prompt waits. The sidebar is 28 columns wide. `ctrl+b` hides or shows it. Below 120 columns
it hides itself, and the right pane's title names the selected session.

### The right pane

The right pane always shows one thing. There are three kinds of content:

| Content | When it shows | Back |
|---|---|---|
| **Info** | a session is selected and has no conversation yet | |
| **Conversation** | the session has a conversation. It fills the whole pane | `ctrl+t` or `/info` switches to Info and back |
| **A command view** | after a command such as `/disk`, `/details` or `/settings` | `esc` returns to Info or Conversation |

- **Info for a session:** name, project, status, model, context left, tokens, subagents, the
  last reply in short, and what waits for you.
- **Info for jazari watch:** the System panel, usage limits, alerts, auto-clean and updates, and a
  short table of all sessions (the old session list).
- **Info for jazari build:** Now, Needs you, Products, Connections, and the selected product's
  tasks (the old Build view).
- **Info for a team row:** the product's run, its roles and its waiting questions.

The conversation of a Claude Code session is the session screen of today (`session_view.rs`).
The conversation of jazari watch and jazari build is jazari's chat (`help_view.rs`).

### The input field and the `/` menu

The field sits under the right pane, at all times. The key `/` opens a menu over the field, in the
same way as in Claude Code:

- The menu lists only the commands of the selected row's kind (see "Command sets").
- Each line shows the command, its arguments and its summary.
- Each letter filters the list: first the commands that start with the text, then fuzzy matches.
- `↑↓` choose a line, `tab` completes it, `enter` runs it, and `esc` closes the menu.
- A command that needs details asks for them in the field, as requests do today (`draft.rs`).

Text without `/`:

- For a Claude Code session: a message to the session, as `t` sends it today. A short answer
  such as `1` or `yes` answers a waiting prompt (`session_view::route`).
- For jazari watch and jazari build: a request to jazari's chat, as today.

### Questions, in the style of Claude Code

A waiting question, permission prompt or plan shows in a box over the field:

- Options have numbers. The option that the question recommends shows `(Recommended)` after it.
- the option's description in grey on the same line or under it.
- a last option "Type your own answer", which moves the cursor into the field.
- `↑↓` move between options, `enter` picks one, and a number key picks that option at once.
- a question with several parts shows tabs, and `←→` move between them.
- a multi-select question ticks with `space`, and `enter` sends the ticks.
- a permission prompt offers Allow, Always allow and Deny, and Allow still asks for Touch ID.

While the question box is open, `↑↓` belong to the box, not to the sidebar. The same box answers
the questions of jazari's workers in jazari build. The answer logic stays in `answer.rs`. Only
the drawing and the keys move from `answer_view.rs` into the box.

## Command sets

The `/` menu takes its rows from the action table (`ACTIONS`). Each row gets two new fields:

- `slash`: the command name, such as `disk` for `view.disk`.
- `kinds`: the row kinds where it shows: `Watch`, `Session`, `Build`, `Team`.

A first list, to be refined in phase 2:

| jazari watch | A Claude Code session | jazari build | A team row |
|---|---|---|---|
| `/system` | `/details` | `/status` | `/details` |
| `/disk` (cleanup) | `/reply` | `/products`, `/use` | `/answer` |
| `/usage`, `/report` | `/copy` | `/new`, `/add` | `/stop` |
| `/launch` (prompts and skills) | `/message` | `/tasks`, `/task` | `/tasks` |
| `/prompt`, `/skills` | `/answer` | `/answer`, `/approve`, `/deny` | `/report` |
| `/settings` | `/wake` | `/pause`, `/resume` | `/checks` |
| `/board`, `/share`, `/pin` | `/stop`, `/interrupt` | `/supervisor`, `/limits` | |
| `/alerts`, `/mouse`, `/ended`, `/sort` | `/cancel-resume`, `/carry` | `/telegram`, `/claude` | |
| `/help`, `/clear`, `/quit` | `/info`, `/chat` | `/help`, `/clear` | `/info`, `/chat` |

Rules:

- A command that asks for confirmation today still asks `y/n` in the field. These are `/stop`, `/interrupt`,
  `/cancel`, `/close`, disk removal, and every action on more than one session.
- `/help`, `/clear` and `/quit` show for every kind.
- A build command with the scope `Shell` or `Terminal` shows only for jazari build.
- Telegram does not change. Sessions that you started by hand are still controlled only from
  the dashboard.

## Keys that stay

| Key | What it does |
|---|---|
| `alt+↑↓` | select the previous or the next sidebar row, always |
| `↑↓` | the same, when the field is empty and no menu, question or list view is open |
| `ctrl+b` | hide or show the sidebar |
| `ctrl+t` | switch the right pane between Info and Conversation |
| `esc` | close the menu, then clear the field, then close the command view |
| `tab` | complete the selected `/` command |
| `pgup`/`pgdn`, mouse wheel | scroll the right pane |
| a mouse click | select a sidebar row, an option or a list item |
| `ctrl+v` | paste an image |
| `ctrl+p`/`ctrl+n` | earlier and later text in the field |
| `ctrl+c` | quit (also `/quit`) |

Command views that are lists keep their list keys while the field is empty: `↑↓` move,
`space` ticks, and `enter` acts. These are the disk cleanup, the settings, the prompt and skill
picker, the board and the usage history. Every other single-letter key goes away, in the
session list, the Build view and every other view.

The mouse is captured by default, so that a click selects a row. `/mouse` switches to text
selection with a drag, as today. `/copy` copies the name and id, and `/reply` has a copy line.

## Phases

Each phase is one PR into `develop`. Each one keeps `cargo test` and
`cargo clippy --all-targets` clean.

1. **Layout.** The sidebar with the fixed rows, the right pane with Info and Conversation, the
   navigation keys, mouse clicks, and the small-window rule. Every view draws into the right
   pane. The old List view becomes the Info of jazari watch, and the Build view becomes the Info
   of jazari build. Files: `ui.rs`, `app.rs`, a new `sidebar.rs`, `session_view.rs`,
   `build_ui.rs`, `keys.rs`.
2. **The `/` menu.** The `slash` and `kinds` fields in the action table, the menu with filtering
   and completion, the command sets, and the routing of plain text per kind. Files:
   `request/registry.rs`, `input_bar.rs`, a new `slash_menu.rs`, `app/requests.rs`.
3. **Questions in the box.** The question box over the field for sessions and for jazari's
   workers. Files: `answer_view.rs`, `session_view.rs`, `build_view.rs`.
4. **Old keys go, docs follow.** The single-letter keys and `OLD_KEYS` go away, and the footer
   hints, `ShareView::keys()`, `README.md`, `docs/watch.md`, `docs/build.md`,
   `assets/SKILL.md` and `CHANGELOG.md` change to the new layout.

## Tests

- Each phase renders into `TestBackend` at about 182×37 and 110×33, to check the layout, and
  deletes the throwaway test after.
- Unit tests check:
  - the sidebar order: the fixed rows, and sessions that need you first;
  - the hidden sidebar under 120 columns;
  - menu filtering and completion;
  - the command set of each kind, and the routing of plain text per kind;
  - the order of what `esc` closes.
- Tests of the question box check:
  - a choice by arrow, by number and by click, and your own text;
  - questions with several parts, and multi-select;
  - that Allow still asks for Touch ID.

## Risks

- **Many tests press the old keys.** Phase 4 changes them to commands or removes them.
- **Other work touches the same files.** `settings_view.rs` and `docs/build.md` are claimed on
  the agent board by other work. Phase 4 waits for those claims to end.
- **Mouse capture by default stops drag selection.** `/mouse` and `/copy` cover this. If people
  miss drag selection, the default can go back.
- **A command view and the sidebar both want `↑↓`.** `alt+↑↓` always moves in the sidebar, so a
  session switch never depends on the view.
