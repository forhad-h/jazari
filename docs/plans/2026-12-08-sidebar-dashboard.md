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
│ ◆ jazari watch     ││   right pane: the conversation of the selected row,       │
│ ────────────────── ││   with the cards of the commands that you ran in it       │
│ ● fix login     ?  ││                                                           │
│ ○ docs cleanup     ││                                                           │
│ ────────────────── ││ ┌ Question from Claude ─────────────────────────────────┐ │
│ ◆ jazari build  2! ││ │ › 1. SQLite (Recommended)  fast, no Docker            │ │
│   shop · 2 running ││ └───────────────────────────────────────────────────────┘ │
│   blog · idle      ││ > /de                                                     │
│                    ││   /details   history, subagents and messages              │
└ ctrl+b hide ───────┘└ esc back · / commands · alt+↑↓ session ─────────────────┘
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

The right pane shows the conversation of the selected row, at all times. You never switch
between views to read something:

- **A Claude Code session:** its conversation, as on the session screen of today
  (`session_view.rs`).
- **jazari watch:** jazari's chat about the machine and the app.
- **jazari build:** jazari's chat about the build work.
- **A team row:** the run of the product's team, and its questions.

A command's result goes into the conversation as a card, the same way as Claude Code shows the
result of `/cost` or `/context`. The card stays in the conversation, under the earlier text, so
you read on and type the next line in the same place. Examples:

| Command | Its card |
|---|---|
| `/info` on a session | name, project, status, model, context left, tokens, subagents, the last reply in short, and what waits for you |
| `/details` on a session | the history, the subagents and the messages |
| `/system` in jazari watch | disk, memory, CPU, usage limits, alerts, auto-clean and updates |
| `/sessions` in jazari watch | a short table of all sessions (the old session list) |
| `/status` in jazari build | Now, Needs you, Products and Connections (the old Build view) |
| `/tasks` in jazari build | the tasks of the current product |

A card holds the state at the time of the command. A card that is still the last thing in the
conversation updates itself, so `/system` at the end shows live figures.

A few commands are lists that you act on: `/disk` (tick items and remove them), `/settings`,
`/launch` (choose prompts and skills), `/prompt` and `/share`. These open as a panel over the
conversation. `esc`, or the end of the action, closes the panel and shows the conversation
again. The panel then leaves one card in the conversation, such as `Removed 3 items, 4.2 GB`.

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

### When something waits for you

Something waits for you when a session has a permission prompt, a question or a plan, or when a
jazari worker has a question or an approval. Then the whole dashboard changes, so that you see it
from across the room:

1. **The frame.** A border goes round the whole dashboard. Its colour is grey when nothing waits.
   When something waits, it is amber (`Indexed(214)`), and it changes between amber and bright
   amber once a second.
2. **The header.** The header row gets an amber band with the count and the names, such as
   `2 wait for you: fix login (question) · shop (approval)`.
3. **The sidebar.** Each row that waits shows an amber `?` that blinks.
4. **The terminal background.** jazari tints the terminal's background colour with the OSC 11
   escape code, to a dark amber. When nothing waits any more, and when the dashboard quits, it
   restores the colour with OSC 111. Terminals that do not know OSC 11 ignore it. These include
   macOS Terminal. iTerm2, Ghostty, kitty, WezTerm and xterm support it. Inside tmux, jazari
   wraps the code for tmux, as it does for OSC 52 (`clipboard.rs`).
5. **The window title.** The title of the terminal window and tab becomes `⚠ 2 waiting · jazari`
   (OSC 2). So you can see it in the tab bar and in the window list.

The sound and the system notification of today (`alerts.rs`) stay as they are. The tint and the
frame colour have a setting, `attention`, with three values: `tint` (the default: all five
signals), `frame` (no change of the terminal background), and `off`. `/attention` changes it.
The code lives in a new `attention.rs`. Its function that writes escape codes is injectable,
so tests never write to the terminal.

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

1. **Layout.** The sidebar with the fixed rows, the conversation in the right pane, the
   navigation keys, mouse clicks, the small-window rule, and the signals when something waits
   for you. Every view draws into the right pane as a panel over the conversation. Phase 2
   turns the read-only views into cards. Files: `ui.rs`, `app.rs`, a new `sidebar.rs`, a new
   `attention.rs`, `session_view.rs`, `keys.rs`, `settings.rs`.
2. **The `/` menu and cards.** The `slash` and `kinds` fields in the action table, the menu
   with filtering and completion, the command sets, the routing of plain text per kind, the
   cards in the conversation, and a separate chat for jazari watch and for jazari build. Files:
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
