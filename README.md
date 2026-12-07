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
 ↑↓ select  enter details  o last reply  y copy name+id  u usage  t/x message/stop  …  q quit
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

`jazari --help` lists install, claude, watch, build and update first, with a "Start here" line.
`jazari watch --help` and `jazari build --help` list their commands, the most used first.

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
jazari build new notes "A private, end-to-end encrypted notes app"   # a new product
jazari build supervisor                                              # start the supervisor (or: jazari build, the build shell)
jazari build status                                                  # products, tasks, usage, disk and memory
```

## Main keys

| Key | What it does |
|---|---|
| `↑↓` or `jk` | select a session |
| `J` / `K`, `g` / `G` | scroll a box or a long text by 3 lines, and jump to the top or the bottom. In a text box, `shift+↑↓` scrolls |
| `enter` | session details, with its subagents |
| `o` | read the last reply of the session |
| `t` | send the session a message |
| `r` | answer the permission prompt, question or plan of the session |
| `x` | stop the session before its next tool call |
| `u` | usage history |
| `B` | Build view: products, tasks and questions |
| `:` | ask jazari in plain English, such as "add my project" or "free some disk space" |
| `c` / `C` | in the Build view: chat about the selected task / the product |
| `S` | in the Build view: start or stop the supervisor |
| `L` | in the Build view: what jazari is connected to (Claude Code, Telegram, background work) |
| `,` | settings |
| `M` | mouse: select text with a drag, or scroll with the wheel |
| `D` | disk cleanup |
| `?` | Help: every key of the current view, and answers to your questions about jazari |
| `q` | quit |

The full key list is in [Commands and keys](docs/watch.md#commands-and-keys).

## Docs

| File | What it covers |
|---|---|
| [docs/watch.md](docs/watch.md) | The dashboard, keys, alerts, updates, context and usage limits, messages to sessions |
| [docs/guards.md](docs/guards.md) | Handoff warning, disk and memory guards, disk cleanup, command check, safety net |
| [docs/build.md](docs/build.md) | `jazari build`: products, tasks, roles, the Build view and the team rows |
| [docs/telegram.md](docs/telegram.md) | Telegram bot and background services |
| [docs/skills.md](docs/skills.md) | Skills, and prompts and skills for each project |
| [docs/usage-history.md](docs/usage-history.md) | Usage history, retention, export, import and reports |
| [docs/badges.md](docs/badges.md) | Badges and sharing |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Data flow, the usage database, the build gates and where each feature lives in `src/` |
| [docs/how-it-works.md](docs/how-it-works.md) | Data folder, status rules and known limitations |
| [docs/development.md](docs/development.md) | Tests, the quality gate and releases |

Product and terms: [PRODUCT.md](PRODUCT.md) and [CONCEPTS.md](CONCEPTS.md). Changes:
[CHANGELOG.md](CHANGELOG.md).
