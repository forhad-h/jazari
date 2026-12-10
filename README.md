# jazari

jazari is a small AI software team that runs on your Claude subscription. It is also a live
dashboard for every Claude Code session on your machine. It has two parts:

- **`jazari build`** builds products. You bring an idea, on the command line or from Telegram. A team of
  AI roles plans it, builds it, checks it, reviews it and merges it. It asks you only for decisions
  and approvals. It learns how you like the work done, and in autonomous mode it keeps improving the
  product on its own.
- **`jazari watch`** watches and protects. It shows what each session is doing and which ones need you.
  It also shows which skills they ran and how many tokens they used. It guards the machine too:
  disk space, memory and risky commands.

`jazari` alone opens the dashboard.

The name comes from Ismail al-Jazari (1136–1206). He was an engineer. His *Book of Knowledge of
Ingenious Mechanical Devices* describes machines that work on their own.

```
 jazari   3 sessions · 1 active · 2 need you                      today 23.0M · all-time 16.1B 
╭ Sessions ───────────────────────────────────────────────────────────────────────────────────╮
│ SESSION                            PROJECT        CONTEXT LEFT  TIME  TOKENS         STATUS │
│ Your sessions · 2 · 1 active                                                                │
│ Fix the flaky login test           jazari         ▰▱▱▱▱ 801.0k   37s    2.0M      APPROVE ● │
│ Dark mode settings              +2 web            ▰▰▱▱▱ 552.6k   12s  414.8k       ACTIVE ◐ │
│ jazari · 1 · 0 active                                                                       │
│ #8 Pick an SMS provider · tester   notes          ▰▱▱▱▱ 920.4k   37s    8.1k     QUESTION ? │
╰─────────────────────────────────────────────────────────────────────────────────────────────╯
╭ Dark mode settings · web ───────────────────╮╭ System ──────────────────────────────────────╮
│now      › add dark mode to the settings page││cpu      ▰▱▱▱▱▱▱▱▱▱  10%  7.2 of 8 cores idle │
│reply    Plan ready · 4m ago  o read         ││memory   ▰▰▰▰▰▱▱▱▱▱  51%  7.8 GiB free        │
│id       1fe612e4-0c3b-4d5e-9a7f-2b8c6d1e0f93││swap     ▰▰▱▱▱▱▱▱▱▱  20%  0.4 of 2.0 GiB used │
│model    claude-opus-5-5                     ││disk     ▰▰▰▰▰▱▱▱▱▱  55%  110.9 GB free       │
│                                             ││jazari   cpu 0.4% · mem 38 MB · data 12 MB    │
╰─────────────────────────────────────────────╯╰──────────────────────────────────────────────╯
 ctx 45% · 552.6k left · 5h 23% ↻7:20pm · 7d 41% ↻Sat 9:00am
 enter send  / commands  ↑↓ session  shift+↑↓ scroll  shift+enter new line  ctrl+b sidebar
```

## Install

macOS / Linux:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/forhad-h/jazari/releases/latest/download/jazari-installer.sh | sh
```

Windows (PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/forhad-h/jazari/releases/latest/download/jazari-installer.ps1 | iex"
```

Or download a binary from [Releases](https://github.com/forhad-h/jazari/releases), or build from
source with `cargo install --git https://github.com/forhad-h/jazari`.

`jazari --help` lists install, claude, watch, build, handoff, resume, note, update and ask, with a "Start here" line.
`jazari watch --help` and `jazari build --help` list their commands, the most used first.
`jazari handoff` saves a handoff from a session or a builder task, and `jazari resume` starts it in a
fresh session. [docs/guards.md](docs/guards.md) has the details. `jazari note` saves a note with a
dated title, for work that goes on days later. See [docs/watch.md](docs/watch.md#saved-notes).

## Quick start: watch

```sh
jazari install    # add the hooks and the status line to ~/.claude/settings.json (it backs up your file)
jazari            # open the dashboard
jazari watch status   # the same sessions as text
```

Restart running Claude Code sessions after `install` so that they load the hooks.

`jazari uninstall` removes the hooks and the status line. It also stops and removes jazari's
background services, if you installed any. If that step fails, it prints the command to finish it:
`jazari build service uninstall`.

## Quick start: build

```sh
jazari ask "start a new product called notes: a private, end-to-end encrypted notes app"
jazari build                          # the build shell: it starts the supervisor, and takes requests in your own words
jazari ask status                     # products, tasks, usage, disk and memory
```

## Main keys

Type what you want in the input field at the bottom of every window, in your own words. For
example: `stop this`, `pause the build work for 2h`, `usage` or `how do I connect Telegram?`. jazari finds
the action, asks for each missing detail, and asks before it changes anything.

A question such as `why is #119 blocked?` goes to jazari's chat. It reads the state of the work,
answers with the cause, and asks numbered questions that you answer with `1 yes 2 no`. It works
in every window, in Telegram and with `jazari ask`. See [docs/control.md](docs/control.md).

| Key | What it does |
|---|---|
| `/` | open the menu of the selected row's commands, such as `/info`, `/system`, `/resume` or `/tasks`; `tab` completes, `enter` runs |
| `enter` | send the request, or the message to the selected session |
| `shift+enter` | start a new line, as in Claude Code. `\` + `enter`, `option+enter` and `ctrl+j` do the same in every terminal |
| `tab` on an empty field | go to the next question or approval that waits for you, oldest first, and dock it over the field |
| `↑↓` on an empty field | select the previous or the next row in the sidebar, or move in the content after `ctrl+o` |
| `ctrl+o` | move the focus between the sidebar and the content, such as the conversation or the inbox |
| `ctrl+b` | hide or show the sidebar |
| `shift+↑↓` | scroll the conversation (`pgup` / `pgdn` too, where the keyboard has them) |
| `ctrl+v` | paste an image; a dragged image file works too. On a session's screen it goes to the session, elsewhere to Claude |
| `ctrl+p` / `ctrl+n` | earlier and later requests |
| `esc` | clear the field. On an empty field: close the open window and go back to the conversation |

The dashboard has no single-letter keys: every letter types into the field. Actions such as the
last reply, copy and stop are `/` commands: `/reply`, `/id` and `/stop`.

The sidebar on the left lists jazari watch, your sessions, then jazari build and its products.
The right pane shows only the conversation of the selected row, and `↑↓` scroll it. Other
information opens with a `/` command, and `esc` goes back to the conversation:

- `/inbox` on jazari watch lists everything that waits for you.
- `/dashboard` on jazari build shows the products and tasks.
- `/details` on a session or a team shows its history, and a team's roles.

When something waits for your answer,
the frame and the terminal turn amber. The question docks over the input field, and number keys
pick an option. This works for your sessions and for the tasks of jazari's workers. See
[The sidebar](docs/watch.md#the-sidebar).

The mouse only selects and copies text. The keyboard does all the moving around.

On a session's screen, text goes to that session: `yes`, `always` or `no` answers its waiting
prompt, and other text is a message. Text that starts with `:` goes to jazari. The full key list
is in [Commands and keys](docs/watch.md#commands-and-keys).

## Docs

| File | What it covers |
|---|---|
| [docs/watch.md](docs/watch.md) | The dashboard, keys, alerts, updates, context and usage limits, messages to sessions |
| [docs/guards.md](docs/guards.md) | Handoff warning, disk and memory guards, disk cleanup, command check, safety net |
| [docs/build.md](docs/build.md) | `jazari build`: products, tasks, roles, the Build view and the team rows |
| [docs/control.md](docs/control.md) | The chat: questions, numbered answers, notes, fixes that need no tap, and what Telegram can do |
| [docs/telegram.md](docs/telegram.md) | Telegram bot and background services |
| [docs/skills.md](docs/skills.md) | Skills, and prompts and skills for each project |
| [docs/usage-history.md](docs/usage-history.md) | Usage history, retention, export, import and reports |
| [docs/badges.md](docs/badges.md) | Badges and sharing |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Data flow, the usage database, the build gates and where each feature lives in `src/` |
| [docs/how-it-works.md](docs/how-it-works.md) | Data folder, status rules and known limitations |
| [docs/development.md](docs/development.md) | Tests, the quality gate and releases |

Product and terms: [PRODUCT.md](PRODUCT.md) and [CONCEPTS.md](CONCEPTS.md). Changes:
[CHANGELOG.md](CHANGELOG.md).
