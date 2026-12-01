# jazari

jazari is a small AI software team that runs on your Claude subscription, and a live dashboard
for every Claude Code session on your machine. It has two parts:

- **`jazari build`** builds products. You bring an idea, on the command line or from Telegram. A team of
  AI roles plans it, builds it, checks it, reviews it and merges it, and asks you only for decisions
  and approvals. It learns how you like the work done, and in autonomous mode it keeps improving the
  product on its own.
- **`jazari watch`** watches and protects. It shows what each session is doing, which ones need you,
  which skills they ran and how many tokens they used. It also guards the machine: disk space, memory,
  and risky commands.

`jazari` alone opens the dashboard.

The name comes from Ismail al-Jazari (1136–1206), the engineer whose *Book of Knowledge of Ingenious
Mechanical Devices* describes machines that work on their own.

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

`jazari --help` lists the two parts; `jazari watch --help` and `jazari build --help` list their commands.

## Usage

```sh
jazari install     # registers hooks + status line in ~/.claude/settings.json (the first time, your file is backed up alongside), creates the folder for your own prompts, offers to install tmux
jazari install --no-statusline   # hooks only; context size is then estimated from transcripts
jazari             # open the dashboard
jazari claude      # start Claude Code here with the project's prompts and skills (see "Prompts and skills per project")
jazari uninstall   # removes only jazari's hooks, skill and generated prompt files (your own prompts stay)
jazari update      # install the latest version (shows current → latest and what's new) and add the hooks it brings
jazari watch pause --for 2h   # hold what jazari does on its own; `jazari watch resume` turns it back on
jazari watch actions     # what jazari did, refused or held, and who asked
jazari watch focus       # free memory: choose apps to close (macOS; see "Free memory by closing apps")
```

Restart running Claude Code sessions after `install` so they pick up the hooks.

Keys: `↑↓`/`jk` select · `enter` session details (with its subagents) · `o` read the session's last reply on the whole screen (`y` copies it, `t` sends the session a message) · `y` copy the session name in quotes and its id (`"fix login" (1234…)`) · `t` send the session a message (`ctrl+v` in the box pastes an image) · `x` stop it before its next tool call · `X` interrupt it now · `r` answer the session's permission prompt, question or plan, with an option or your own text (`e`); a question opens full screen with its tabs, option descriptions and previews (after `jazari watch answer --on`) · for a jazari team row (in the `jazari` group), `r` opens its oldest waiting question in the Build view and `x` stops the run that works now (see "jazari's teams in the session list") · `u` usage history · `B` Build view: products, tasks, what jazari's workers ask you, and a `/` command line for the build commands (see "Build view") · `,` settings: see every setting and change it (see "Settings view") · `D` disk cleanup (`enter` remove, or on a report-only item show how to free it yourself, `A` all tier A, `J` ask Claude, `o` auto-clean on/off, `r` rescan) · `p` badges and share to LinkedIn · `P` pin a status window on top of other apps (macOS) · `b` agent board · `c` copy a launch command with your choice of prompts and skills, for a session or an agent team, or only the prompts' file path to paste into a running session; the selected session's project set is ticked, and `s` saves the ticks as that project's set; write your own (`n` new prompt or skill, `e` edit, `d` delete, `v` versions, `u` undo a delete) · `n` write a new prompt from a rough idea · `a` show/hide ended sessions · `w` show/hide jazari's team rows · `m` alerts on/off · `s` cycle sort column (status → project → context → time → tokens) · `S` reverse sort · `?` all keys of the current view · `q` quit.
When the window is too narrow for every key hint, the footer ends with `? more`. `?` opens a box with every key of the current view and what each key does. `esc` or `?` closes the box. In a text box, `?` is text, the same as any other letter.
The mouse wheel works like `↑↓` in every list and pane; to select text with the mouse, hold `Shift` (`Option` in macOS Terminal and iTerm2) while you drag.
After `kill -9`, the dashboard cannot restore the terminal. Then mouse moves appear in the shell as text such as `35;32;21M`. Run `reset` to fix the terminal.
In session details: `↑↓` scroll · `g`/`G` top/bottom · `esc` back.
In session details also: `f` filter by event kind · `J`/`K` scroll the selected event's details. For a jazari team, `J`/`K` scroll the Roles box when the team has no run. When it has a run, `tab` moves `J`/`K` between the Roles box and the event's details.
History lists the newest events first. By default sessions that are working or waiting on you sit on top and the rest keep their place, so rows don't jump around as sessions run.

### Window on top

`P` opens a small window in the top-right corner that stays above every other app, listing each
live session in the dashboard's order (name, project, then its status in the dashboard's color)
under the selected session's context and the 5-hour limit, colored as on the dashboard, so you can
keep an eye on sessions while reading or browsing without switching back to the terminal. It
doesn't take focus when clicked; drag it anywhere. `P` again or its close button closes it, and it
closes with the dashboard. macOS only (it runs through `osascript`); on other systems use your
terminal's own "always on top" setting.

### Settings view

`,` opens the Settings view. It lists jazari's settings in groups, such as Safety, Disk and
Build. Each row shows the current value, and the selected row shows a line about what the setting
does. `↑↓` selects a row, `enter` or `space` changes it, and `esc` goes back to the list.

A session can type keys into the dashboard, so the view sorts changes by how safe they are:

- A change that keeps jazari as safe, or makes it safer, is saved at once. Examples: alerts, the
  launch mode of `c`, turning auto-clean off, turning a guard back on, or an earlier handoff
  warning.
- A change that turns a protection off or makes it looser first asks for Touch ID or your Mac
  password. A session cannot pass this check. The check covers these changes:
  - turning off the command check, OSV lookups, the disk guard or the memory and CPU guard
  - turning off the skill timing check (see "Skills")
  - a later handoff warning or context block, or turning one of them off
  - pausing jazari, and any change to whether a handoff ends the old session
  - turning auto-clean or auto-clean tier B on, because it then deletes files on its own

  On a computer without Touch ID (Linux and Windows), the view shows the command to run in a
  terminal instead.
- Some settings are only shown, with the command that changes them. `jazari watch answer` can be
  changed only from a terminal outside Claude Code. A shorter history retention deletes history.
  Models, disk limits and Build settings are free text or belong to the Build view.

Changes go through the same code as the matching command, so `jazari watch actions` lists them.

### Alerts

While the dashboard is open it plays a sound when a session starts waiting on you (QUESTION or
APPROVE) and another when a session finishes its work, and shows a desktop notification naming the
project and what it is waiting on. Pressing Esc or interrupting a turn doesn't count as finishing,
and a session that leaves a background shell running finishes only when that work is done. `m`
turns alerts off and on; the choice is kept in `~/.jazari/settings.json`.

macOS uses its Ping and Glass sounds and shows notifications on the lock screen if Script Editor
(which `osascript` runs as) is allowed to in System Settings → Notifications. Linux uses `paplay`
and `notify-send` when installed. Windows plays system sounds only. Without a sound player the
terminal bell rings instead.

### Updates

The dashboard checks GitHub for a new release once a day and shows a yellow
``v0.3.0 available · run `jazari update` `` notice in the bottom right. `jazari update` shows your
current and the latest version, a short "What's new", and installs it with the release's installer
(into the same directory as the running binary). `jazari update --check` only shows the versions.

After it installs, the new version updates jazari's hooks in `~/.claude/settings.json`. It adds
the hooks that are new in that version and points the others at the new binary. Your own hooks
and the status line stay as they are. A jazari hook that you removed yourself stays removed:
jazari keeps a list of the hooks it added in `~/.jazari/installed-hooks.json`. Each new session
does the same check, so the hooks also stay current if you never run `jazari update`. After
`jazari uninstall`, nothing is added back. Sessions that are already running use the new hooks
after a restart (or `/hooks reload`).

```sh
jazari update --auto on    # the dashboard installs new versions in the background
jazari update --auto off
```

With automatic updates on, the notice changes to `updated to v0.3.0 · restart jazari`. Set
`JAZARI_NO_UPDATE_CHECK=1` to turn off the daily check. Builds from source (`cargo install`, or a
binary outside a `bin` directory) can't update themselves; reinstall them the same way instead.

### Context and usage limits

The **CONTEXT LEFT** column shows how many tokens remain before auto-compact, colored green →
yellow (60%) → red (85%). The row above the footer reads like Claude Code's own status line: the
selected session's context used and left, then your 5-hour and 7-day usage limits with the local
time each resets, such as `↻7:20pm` (claude.ai Pro/Max only). The header keeps today's and
all-time token totals.

Below the list, the left panel shows what the selected session is doing now, its id and model,
plus any command check finding or waiting message. Its `reply` line shows the first line of the
session's last reply and how long ago it came. Press `enter` for its details: the full
context gauge, tokens, permission mode, folder, agents and skills, above its history.

These exact figures come from Claude Code's status line feed, so `jazari install` sets
`statusLine` to `jazari statusline`, which prints a compact `ctx 42% · 412k left · 5h 23% · 7d 41%`.
If you already had a status line, jazari wraps it: your status line keeps rendering exactly as
before, and `jazari uninstall` restores it. Without the status line, the window size is inferred from the
model id (marked `≈`) and usage limits are not shown.

Auto-compact point: 967K on native 1M-context models, otherwise the full window, or your
`autoCompactWindow` / `CLAUDE_CODE_AUTO_COMPACT_WINDOW` if set.

### Handoff warning and `jazari build handoff`

When a session's context passes **80%** of the auto-compact point, jazari tells Claude once that
the context is nearly full and asks it to hand off: write a handoff prompt a fresh session can start
from (the goal, what is done, what is left, decisions, files changed, dead ends, how to check the
work) and pass it to `jazari build handoff`. `install` registers this as a synchronous hook
(`jazari watch context --hook`, a few ms) on `UserPromptSubmit` and `PostToolUse`, so the note also
reaches a long turn between tool calls. The warning comes back after a compact or `/clear` brings
the context below the threshold.

At **90%**, the handoff is required. The guard hook (`jazari guard --hook`) refuses every tool
call except these:

- Reading and searching files (Read, Grep, Glob and similar tools).
- `git status`, `git diff` and `git log`.
- `jazari watch context`, `status`, `system` and `say`.
- The handoff itself: `jazari build handoff <<'EOF'`, with the delimiter in quotes.

The refusal tells Claude what to do next, with the exact commands. Subagents are not blocked,
because their context is their own. If you want the session to keep going, tell it so. It then
runs `jazari watch context --allow <session>`, which asks for your yes first. The allowance lasts
until the next compact or `/clear`.

```sh
jazari watch context              # this session: context used, left, and the warning threshold
jazari watch context --session 1fe6 --format json
jazari watch context --warn 70    # warn at 70% instead
jazari watch context --warn off
jazari watch context --block 95   # require the handoff at 95% instead of 90%
jazari watch context --block off  # never refuse tool calls; only warn
jazari watch context --allow 1fe6 # let this session go past the block until its next compact (asks first)
```

Inside Claude Code (a Bash tool call or a hook), `jazari watch context` finds its own session; elsewhere
pass `--session`.

`jazari build handoff` saves the prompt and opens a new terminal that starts `claude` with it, in the
session's folder. It tries, in order:

1. the terminal the session runs in: a new tmux window when inside tmux, otherwise a new Warp tab
   (through a launch configuration), iTerm2 tab, Terminal.app window, Ghostty, WezTerm, kitty or
   Windows Terminal tab;
2. the system default: Terminal.app on macOS, `x-terminal-emulator` (or GNOME Terminal, Konsole,
   Xfce Terminal, xterm) on Linux, a new console window on Windows;
3. a detached tmux session, and prints the `tmux attach` command.

```sh
jazari build handoff <<'EOF'          # the prompt on stdin (or --file handoff.md)
Goal: ...
EOF
jazari build handoff --terminal tmux  # only this terminal (warp, iterm, terminal, ghostty, wezterm, kitty, windows-terminal, default)
jazari build handoff --keep           # keep this session running (by default it ends 5 s after the new one opens)
jazari build handoff --auto-close off # keep the old session by default (`--close` ends it once)
jazari build handoff --no-launch      # only save it
jazari build handoff list             # saved handoffs, newest first
jazari build handoff resume <id>      # start a saved handoff in this terminal
jazari build handoff resume <id> --no-pick  # start it with the old set and your defaults only
jazari build handoff --pick off       # never let the model add prompts or skills
```

The new session starts with prompts and skills from your library:

1. The prompts and skills of the old session. jazari reads them from the name of the file that the
   old session was started with (`--append-system-prompt-file`). On Windows, or when jazari can't
   read the old session's command line, this part is empty.
2. Your ticked defaults (`jazari build rules`).
3. Up to 3 more that a small model (Haiku, through `claude -p`) picks for the next step in the
   handoff. The model sees each prompt's and skill's key, title and summary, never its text. It can
   only add keys from your library, and it never removes one. If it fails or takes longer than
   20 seconds, the session starts with parts 1 and 2 only.

The new session's first reply lists the set, with the reason for each added key. The details view
of the session in the dashboard (`Enter`) shows it too. Each pick is in `jazari watch actions`.

Closing ends the old Claude Code process; inside tmux it closes the pane. In other terminals the tab
stays open at its shell prompt. A session handed to a detached tmux session is never closed, since
the new one isn't on screen yet. `install` offers to install tmux when it is missing (Homebrew on
macOS, the system package manager on Linux), since it is the last fallback.

### Disk guard and system meters

A full disk can hang the machine: swap can't grow and Claude Code can't write its transcript.
`install` registers `jazari guard --hook` as a synchronous `PreToolUse` and `UserPromptSubmit` hook
(about 7 ms), so every tool call of every running session checks free space first, whether or not
the dashboard is open. It measures the volume that holds your home folder and the session's folder,
and counts only space a process can write (not APFS purgeable space). The System panel and
`jazari watch system` show free space the way Finder does, purgeable space included.

| Level | Default | What happens |
|---|---|---|
| notice | 80% full or under 30 GB free | shown in the meters |
| warning | 90% or 15 GB | jazari frees space on its own (see [Disk cleanup](#disk-cleanup)), and Claude is told once to go on but start no large pulls or installs. With auto-clean off, Claude is told to finish the step and write a handoff |
| critical | 95% or 8 GB | the next tool call is refused and the session stops, with its state saved; `claude --resume <id>` continues it once space is freed |
| emergency | 98% or 3 GB | the watcher deletes its ballast and interrupts running sessions (SIGINT) |

Each level fires at the percent or the free space, whichever comes first, so large disks aren't
left with 100 GB "full". A warning comes back only after usage drops 2 points below the level. A
stopped session shows `halted: disk almost full` in the dashboard, with its resume command. Change
a level in `~/.jazari/settings.json`, field by field:

```json
{ "disk": { "critical": { "pct": 93, "free_gb": 12 }, "guard": true } }
```

```sh
jazari watch disk                  # free space on each volume in use, the levels and the guard
jazari watch disk --format json
jazari watch disk --guard off      # only warn, never stop a session (--guard on to restore)
jazari watch system                # disk, memory, swap, CPU and load, with what to be careful about
jazari watch system --format json  # `ok` and `concerns` for a session deciding whether to start heavy work
```

The dashboard's bottom-right **System** panel shows the same CPU, memory, swap and disk
meters, colored by how close each is to trouble, and what jazari itself uses. Swap turns
yellow once it passes a quarter of RAM and red past half, however full its own bar is.
CPU shows its idle capacity in cores, such as `7.2 of 8 cores idle`. Once the load average passes
twice the core count, it takes that place in red, for example `load 35.7 · 3.6× cores`;
`jazari watch system` always shows the 1, 5 and 15 minute values.

### Background disk watcher

The first session's `SessionStart` hook starts `jazari guard`, a small background process that
checks the same volumes every 20 seconds, so a disk filled between tool calls (a build, an image
pull) is caught too, with or without the dashboard. Only one runs at a time (`~/.jazari/claude/guard.pid`),
and it exits once no session has run for 10 minutes. It needs no launchd or systemd unit.

- **Desktop notification and sound** once per crossing of notice, warning, critical and emergency.
- **Cleanup** of rebuildable data from the warning level (see [Disk cleanup](#disk-cleanup)).
- **Emergency stop**: at the emergency level it sends SIGINT (never a kill) to each running
  session's Claude Code process, once per crossing, after checking the process is still Claude
  Code. The dashboard marks the session `halted`; `claude --resume <id>` continues it. On Windows
  it only notifies.
- **Ballast** (off by default): `disk.ballast_gb` keeps a file of that size at `~/.jazari/ballast`,
  written only while the disk stays under the warning level with it in place. At the emergency
  level it is deleted first, so stopping sessions and cleaning up have room, and written again
  once usage is back under warning.
- **Phone notification** (off by default): from the warning level, once per crossing, to an
  [ntfy](https://ntfy.sh) topic (`disk.ntfy`, the full topic URL) and/or a webhook (`disk.webhook`,
  which gets a JSON POST of `level`, `used_pct`, `free_gb` and `text`). It is sent with `curl`
  and carries only the level, percent full and GB free: no project names or paths.

```json
{ "disk": { "ballast_gb": 5, "ntfy": "https://ntfy.sh/<your-topic>", "webhook": "https://example.com/hook" } }
```

`jazari watch disk` shows whether the watcher is running, the ballast and which phone notifications are set.

### Memory and CPU guard

The same hook reads memory, swap and the load average before each tool call and prompt, so a
machine running out of memory or buried in work is caught before it stops responding.

| Level | Default | What happens |
|---|---|---|
| strained | 90% of memory used, or a load over twice the cores | each session is told once to hold off builds, test runs, installs and containers |
| critical | 95% of memory used while swapping, or a load over four times the cores | heavy commands (`cargo build`, `npm install`, `docker build`, `make`, `pytest` and the like) are refused with "run `jazari watch system --wait`, then try again"; light work and the session go on |

`jazari watch system --wait` returns once memory and CPU have room again, or after 110 seconds (under the
Bash tool's two-minute limit) so the session can wait again or carry on with light work. The
background watcher notifies you once each time the level rises. Change the limits under
`resources` in `~/.jazari/settings.json`, or set `"guard": false` there to only warn:

```json
{ "resources": { "memory_strained_pct": 85, "memory_critical_pct": 95, "load_strained_per_core": 2, "load_critical_per_core": 4 } }
```

### Free memory by closing apps

On macOS, jazari can close apps that the work does not need, such as a browser or a music app.
Nothing closes without your answer. Each close is a normal Quit request, the same as ⌘Q. So an
app with unsaved work asks you to save, and it stays open.

```sh
jazari watch focus                    # at the terminal: list the apps with their memory, and choose which to close
jazari watch focus --list             # only list them
jazari watch focus --telegram         # ask on Telegram instead (a session that runs `jazari watch focus` always asks there)
jazari watch focus --auto on          # ask on Telegram by itself when memory reaches the strained level (off by default)
jazari watch focus --keep "Spotify"   # never offer this app; --unkeep takes it off the list
jazari watch focus --reopen "Google Chrome"   # open an app again that jazari closed
```

The Telegram question is one message with a button for each app, and "Close all" and "Not now".
A tap on an app closes only that app. Then the same message changes to show the result. jazari
sends no other message about it. If you do not answer in 10 minutes, nothing closes. jazari asks at
most once in 60 minutes. The Telegram bridge must run (`jazari build bridge`), because it sends
the question and reads your taps.

jazari never offers these apps:

- the app in front, which is the app you are using now
- call apps, such as zoom.us, Microsoft Teams, FaceTime, Webex and Discord, and every app whose
  name suggests calls
- terminals, Finder, Claude, and container apps such as Docker Desktop (closing one stops
  jazari's workers)
- an app that runs a Claude Code session, for example in its built-in terminal
- Chrome, when a session used browser tools in the last 10 minutes
- apps on your keep list

A browser or Slack can hold a call, for example Google Meet in a browser or a call in Slack.
jazari cannot see that call. So "Close all" leaves them out, and only their own button closes them. While any
app uses the microphone, jazari does not offer them at all. An app's memory includes its helper
processes, so the memory of Chrome includes all its helper processes.

If jazari closed Chrome and a session then calls a Claude in Chrome tool, jazari starts Chrome.
It refuses that one call and asks the session to wait 15 seconds and try again. A session that
needs another closed app runs `jazari watch focus --reopen "<app>"`. jazari opens only apps that
it closed. Every question,
answer and close is in `jazari watch actions`, and `jazari watch pause` stops the questions.

### Talking to sessions

jazari can reach a running session even when you aren't at its terminal, and a session can reach
you through jazari.

- **`t`** (or `jazari watch tell <id> "…"`) sends the selected session a message. The guard hook hands it
  to Claude at the session's next tool call or prompt, as a note to act on before going on. If the
  turn ends before another tool call, the hook keeps the turn going and hands the message over then.
  If the session is idle, jazari also sends it a wake-up through Claude Code's session socket (macOS and
  Linux). The wake-up starts a turn, unless the session holds it, and carries none of the message
  text. The session's history shows each message as `› message`: waiting, read or dropped.

  Your message never goes through a file. The dashboard keeps it in memory until the session's hook
  takes it. `jazari watch tell` in a terminal does the same: the command waits up to 10 minutes, and
  Ctrl-C cancels the message. If you quit the dashboard first, the messages that it holds are lost.
  The hook takes a message over a private socket, and first it checks the process at the other end.
  That process must run as your user and from the same jazari program, and no Claude Code process can
  be among its parent processes. Only then does Claude read the message as yours. If the check fails,
  Claude still gets the message, but marked as not confirmed. The dashboard or the command tells you
  about it. Messages from other sessions reach Claude marked as not from you. So does anything else
  in the session's inbox file, because any program of yours can write that file. A program that starts jazari outside every Claude
  Code session still passes the check. So the check is a second layer. Windows has no such socket, so there a message
  waits in the inbox file, and Claude reads it as not confirmed.

  A message can carry up to 5 images, each up to 10 MB. In the message box, `ctrl+v` pastes the
  image on the clipboard. If the clipboard has no image, `ctrl+v` pastes its text. A pasted path to
  a PNG, JPEG, GIF or WebP file attaches that image. A file that you drop on the terminal pastes
  such a path.
  Each image shows in the box as `[Image #1]`, `[Image #2]`, and `backspace` deletes it as one
  unit. jazari reads the clipboard with `pngpaste` or `osascript` on macOS, `wl-paste` or `xclip`
  on Linux, and PowerShell on Windows.

  jazari saves each image under `~/.jazari/attachments/<session id>/`. On macOS and Linux, only
  your user can open that folder and its files. Claude gets the message with the full path of each
  image. A line after the message tells Claude to open the images with its Read tool. The
  session's log shows only the `[Image #1]` chips, so the long paths stay out of it. jazari removes these files 7 days after it saved them,
  when the dashboard starts.

  An image travels as a file, but the message text does not. So another program of yours can change
  the image file after you send the message and before Claude reads it. The check on the
  message does not cover the file.
- **`x`** (`jazari watch tell <id> --stop`) stops the session before its next tool call. The turn ends
  cleanly and `claude --resume <id>` continues it. A prompt you send the session first cancels it, and
  so does the end of the turn.
- **`X`** (`jazari watch tell <id> --interrupt`) interrupts it now, as Esc does, after checking the process is
  still that session's Claude Code. Both ask for `y` first.
- **`r`** answers the selected session's permission prompt, question or plan from the dashboard. Turn it on
  with `jazari watch answer --on` (macOS and Linux; `--wait <secs>` sets how long a prompt waits,
  120 s by default, and `--off` turns it off). `--on` also adds jazari's PermissionRequest hook back
  to Claude Code's settings if it is missing. Without that hook, no prompt reaches the dashboard,
  and `r` says so. Only a prompt that opens after both are on can be answered from the dashboard.
  A prompt then waits for you in the dashboard, and
  the footer shows how many wait. The terminal prompt stays open too, and the first answer wins.
  For a permission prompt, `y` allows, `A` allows and adds the rule that Claude Code suggests, and
  `n` denies. A question (AskUserQuestion) opens a full-screen window that shows what the
  session's terminal shows. Each question has a tab with its header, and each option shows its
  description under its name. If the highlighted option has a preview, the preview shows next to
  the options, or under them in a narrow window. `↑↓` or `jk` moves the cursor, and `enter`
  chooses the option. `1`-`9` chooses an option by its number. In a multi-select question,
  `enter`, `space` or a number marks an option, and the last row (**Next** or **Submit**) moves
  on. `←→` or `tab` moves between questions. A prompt with several questions ends with a
  **Submit** tab that lists every answer, and `enter` there sends them all. In a question with one
  answer, the last row **Type something** (or `e`) opens a line where you type your own
  answer, up to 500 characters. `enter` sends it, and `esc` goes back to the options. If the text
  is the same as an option's name, the window sends that option. Claude gets the text exactly as you
  typed it. The event log keeps it, with secrets such as tokens removed. On a system without
  Touch ID, the arrow keys still move around a question's window so you can read it, but you
  answer at the terminal. `esc` leaves the prompt to the terminal. With no answer before the wait
  ends, nothing is decided, and the terminal prompt stays.

  For a plan, the box shows the plan file, the first line and the plan text. `y` approves the plan,
  and Claude then asks before each file edit. `A` approves it, and Claude then makes file edits
  without asking (accept edits). `n` turns the plan down, and Claude keeps planning. `e` opens a
  line for a note to Claude, such as "add a test step". `enter` sends the note, and Claude keeps
  planning with it. The dashboard does not offer auto mode for a plan.

  Every allow and every answer asks for Touch ID or your Mac password before it applies. The hook
  itself asks, and the system dialog names the session and the action, for example "allow Bash
  `rm -rf build` in session marsad". A typed answer, a plan's file and first line, and a note for a plan are in the dialog too. A note
  for a plan asks too, because Claude follows it like a message from you. So a program that types into the dashboard or imitates it
  cannot approve a tool call. If a dialog names an action you did not choose, cancel it. A deny needs no
  confirmation, and neither does `n` for a plan. On Linux, where there is no such check, the dashboard can only deny a tool call. The Build view's command line still runs the commands that only read, such as `/status`. The box shows
  the full command, a file's new content or the change, and the rule that `A` adds.

  As defence in depth, the hook talks only to a dashboard that runs as your user, from the same
  jazari program, with no Claude Code process among its parent processes. The prompt travels over
  a private socket and never through a file. The risk check also refuses shell commands and file
  writes that name that socket or the message inbox. It also refuses commands that type keys into
  other programs: `tmux send-keys`, `screen -X stuff`, AppleScript keystrokes and `xdotool`. The
  key check reads only the commands that the shell runs. So it does not refuse a commit message or
  a pull request body that names `tmux send-keys`. These checks only match text, so they are a second
  layer.
- **`jazari watch say "…"`**, run by the session, shows what it is doing on its row in the dashboard;
  `--attention` also marks it as needing you, with the question sound and a notification.

An idle session picks its messages up with your next prompt to it: hooks run only while a session
works. Every session that jazari starts gets the **Working with jazari** prompt: the `c` launch
command, an agent team's lead and teammates, and a session started from a handoff. It tells Claude to
read jazari's notes, post its progress with `jazari watch say`, wait for resources with
`jazari watch system --wait`, and stop when asked. It is always first in the launch file, so it is
not a choice in the `c` list or in `jazari build rules`.

### Telegram

`jazari build` connects jazari to a Telegram bot. Then you can follow jazari's own product work and
decide on it from your phone. Telegram never reaches the sessions that you start yourself. It is off
until you set it up, and nothing is sent anywhere before that.

1. Create a bot with [@BotFather](https://t.me/BotFather) (`/newbot`), and send it `/setjoingroups`
   → Disable so it can't be added to groups.
2. Save the bot token where jazari reads it, without it passing through a command line or a chat.
   - On macOS, use the Keychain: `security add-generic-password -a "$USER" -s jazari-telegram-token -w`.
   - Elsewhere, set `JAZARI_TELEGRAM_TOKEN`.
3. Pair your chat: `jazari build telegram pair` shows a one-time code of 10 letters and digits,
   such as `ABCDE-FGHJK`. Send that code to the bot in a private chat within 10 minutes. Case,
   spaces and the dash do not matter. Each chat gets one try. Messages that are not shaped like a
   code, such as `/start`, do not count. After a wrong code, the bot ignores that chat until you
   pair again, and the terminal tells you. From then on, the bot obeys
   only the paired chat. Every other chat is ignored and gets no reply.
4. Start the bridge: `jazari build bridge` keeps running until you stop it, so run it in tmux or a
   spare terminal. On macOS, `jazari build service install` runs it in the background instead (see
   Background services).

#### Background services

On macOS, jazari can run the bridge and the supervisor as background services. A service starts
when you log in. If it stops with an error, macOS starts it again after 60 seconds. Nothing runs
this way until you install it.

```sh
jazari build service install               # the bridge
jazari build service install supervisor    # the supervisor too; it spends your Claude usage
jazari build service status                # installed? running? where is the log?
jazari build service uninstall             # stop and remove both; the logs stay
```

- Each service is a LaunchAgent in `~/Library/LaunchAgents` (`jazari.bridge.plist`,
  `jazari.supervisor.plist`).
- Its output goes to `~/.jazari/logs/bridge.log` or `supervisor.log`.
- The service gets the `PATH` of the shell that installed it, so it finds `docker` and `git`. After
  you change your `PATH`, run `install` again.
- `jazari update`, and the dashboard's automatic update, start the installed services again on the
  new version. A supervisor in the middle of a task finishes it first, then restarts by itself.
  `jazari watch pause` holds these restarts, and `jazari watch actions` lists them.
- Stop any bridge you started by hand first. Only one bridge can run at a time. If another copy
  is still running, the service keeps stopping and starting again every minute, and
  `service status` tells you.
- Other systems are not supported yet. There, run `jazari build bridge` and `jazari build run` in
  tmux or a terminal that stays open.

Telegram controls only jazari's own work: products, tasks, the workers' questions and approvals,
and the supervisor. The sessions you start yourself are controlled only at your computer, from the
jazari dashboard. In the paired chat:

| Command | What it does |
|---|---|
| `/help`, `/help all` | The main commands and the guides, or every command |
| `/status` | Products, tasks, the usage at the last run, and the machine's disk and memory |
| `/products`, `/use <product>` | List the products, and choose the current product |
| `/new <name> <idea>`, `/idea [product] <idea>`, `/task [product] <title>` | Start a product, give one a new idea, or queue one task (see Building products) |
| `/run [job] [product]` | Run a scheduled job now as a normal task, for example `/run red-team`. `/run` alone lists the jobs |
| `/tasks [product]` | What the team is doing, and what waits for you |
| `/answer <task> <answer>` | Answer a task's question |
| `/approve <task>`, `/deny <task>` | Decide on a deploy, spend or contact; the buttons do the same |
| `/accept <id>`, `/ignore <id>` | Decide on a proposal: a new check, or a change from the team retro |
| `/feedback`, `/prefer`, `/prefs`, `/forget` | Your preferences (see "It learns how you like the work" in Building products) |
| `/mode [product] normal\|autonomous`, `/autoanswer [product] on\|off` | How a product works, and who answers routine questions |
| `/ci [product] on\|off` | Run the product's GitHub CI on each task branch before it merges (see "CI on GitHub"). You turn it on only at your computer |
| `/pause [30m\|2h\|1d]` and `/resume` | Pause product work: the supervisor starts no new task. Your own sessions are not affected |
| `/limits`, `/plan` | The usage and your caps, and your Claude plan |
| `/messages`, `/messages <id>` | Your recent messages and what came of each, or the full trail of one message |
| `/ask <question>` | An answer about the work, from the data that `/status`, `/tasks` and `/prefs` show |

You can also write a normal message. One small model call sorts it into one of five kinds. The call
uses Haiku at low effort, with no tools, and stops after 30 seconds.

| Kind | What jazari does |
|---|---|
| Feedback | Stores it as a preference signal, and names the product in the reply |
| Question | Answers it from the data that `/status`, `/tasks` and `/prefs` show, with task numbers. It does not read the task reports or your own sessions. When that data has no answer, the reply says so |
| Answer to a waiting task | Asks "Is this your answer to task #39?" with the buttons Yes and No |
| Idea | Asks "Queue this as an idea for shop?" with the buttons Queue it and No |
| Unclear | Asks whether it is feedback or a question, with a button for each |

Only feedback is stored at once. An answer or an idea reaches the team only after your tap, and a
button works once, for 10 minutes. The model reads your message as data, never as instructions, and
its reply never runs a command. A command word without its slash, such as `status`, gets a hint and no
model call. The build shell sorts a normal message in the same way, and you type the number of a
choice instead of a tap.

A command that takes a product reads its first word. When that word is the exact name of a product,
it is the product. Otherwise jazari uses the current product, which `/use` sets. A new product
becomes the current product, and so does the only product. Each reply starts with the product's
name in brackets, for example `[shop] Idea queued as task #43`. So you can see at once which product
a command went to.

Telegram shows these commands in its menu when you type `/`. Some commands work only at your computer:
`/report`, `/reports`, `/team`, `/add` and setting the plan. The reason is that they read your files,
change how every role works, or change how much of your own usage jazari leaves free. `/tell` and `/stop` reach your own
sessions, so the bot refuses them.

Nothing about the sessions you start yourself goes to Telegram. A `jazari watch say --attention "…"` note
sounds, notifies you on the desktop and shows on the dashboard, because only you at your computer can answer
it.
`jazari build notify "…"` sends your own message, from a script or from stdin. `jazari watch actions`
lists everything done from Telegram with the origin `telegram`.

Before anything is sent, credentials are replaced with `[redacted]`:
- known token prefixes (`sk-ant-`, `ghp_`, `github_pat_` and others);
- Telegram bot tokens;
- the value in `KEY=value` when the key names a token, secret or password.

`jazari build telegram status` checks the setup, `telegram test` sends a test message, and
`telegram unpair` forgets the chat.

#### What happens to each message you send

jazari stores each message from the paired chat before it acts on it, and gives it an id such as
`M41`. jazari keeps the text in `jazari.db` on your Mac, with secrets redacted. The text never
expires. So you can always see what happened to a message.

A message moves through these states:

| State | Meaning |
|---|---|
| received | jazari stored the message. |
| understood | jazari decided what it is: an answer to a task, a decision, an idea, feedback or a command. |
| acted | jazari did something with it, for example it put the task back in the queue. |
| in run | A worker run uses your answer. |
| result | The effect is known. `changed`: the work continued. `no effect`: the run asked the same question again. `recorded`: jazari stored the feedback for later. |
| ignored | jazari did not act on it, on purpose. The reply says why. |
| failed | jazari tried and could not. The reply says why. |

What you see in the chat:

1. jazari replies to your own message with one line, for example `M41 · answer to #7 · back in the
   queue, waiting for a run`. It also puts a reaction on your message. 👀 means that the work
   continues. 👌 means a result. 🤔 means no effect, ignored or failed.
2. jazari edits that reply when a run uses your answer and when the run ends. It also edits the
   question card: the card says which message answered it, and it loses its buttons. Telegram does
   not notify you about an edit, so your phone stays quiet.
3. When your answer had no effect, the next question card says so, with the message id.

jazari stores and answers these messages, but it never runs them:

- A forwarded message, because someone else might have written it. Type it yourself.
- An edited message, so a command can't run twice. Send it again as a new message.
- A photo, a voice note, a file or a sticker. jazari reads only text.
- A tap on a button of an old card, or a typed reply to an old card. A newer question waits on a
  newer card, and the reply names it.

To answer a question card, tap a button, or use Telegram's reply on the card and type your answer.
A reply to an open card answers that card's task. A command that you send as a reply still runs
as a command.

After a restart, jazari runs only the typed messages and taps that it stored but did not handle.
A stored message that had a secret in it does not run. jazari keeps that text without the secret,
so it is not what you sent. Send it again.

`/messages` lists your recent messages. Messages with no effect, ignored or failed come first.
`/messages 41` shows each step of `M41` with its time, task, run and card. At the computer,
`jazari build messages` does the same (`--all`, `--product <name>`, `--format json`).

jazari stores each card before it sends it. When jazari can't reach Telegram, the card waits.
jazari tries again after 30 seconds, then after twice as long each time, up to every 30 minutes.
Only the supervisor writes the audit record. It copies each change of a message's state there
(`message.received`, `message.result` and the others) without the text. It also writes
`card.sent` with a hash of the card's text.

### Building products

jazari runs a small AI software team on your Claude subscription. You bring the ideas, and it plans, builds,
reviews and merges them. It asks you only for decisions and approvals.

```sh
jazari build new notes "A private, end-to-end encrypted notes app"   # a new repo, planned by the Chief of Staff
jazari build idea notes "Add sharing a note by link"                 # a new idea for an existing product
jazari build product add shop ~/code/shop                            # or bring a repo you already have
jazari build products                                                # the products, and which one is current
jazari build use shop                                                # the product that the shell and Telegram use by default
jazari build task shop "Add rate limiting to login" --role backend-engineer --priority 2
jazari build run-job red-team shop                                   # run a scheduled job now, as a normal task (alone: list the jobs)
jazari build plan max5                                               # pro, max5 or max20: how hard it works
jazari build limits --max-5h 40 --max-7d 30                          # cap jazari's share of the usage windows
jazari build run                                                     # the supervisor; --once runs at most one task
jazari build service install supervisor                              # macOS: run it in the background, from login
jazari build status                                                  # products, tasks, usage, disk and memory
jazari build tasks                                                   # the queue, and what waits for you
jazari build pause 2h                                                # start no new task for 2 hours (resume: start again)
jazari build answer 12 "Use Twilio"                                  # answer a task's question
jazari build approve 14                                              # decide on a deploy, spend or contact
jazari build deny 14                                                 # or deny it
jazari build report 12                                               # what jazari did for task 12, and why (--ai: full version)
jazari build reports                                                 # every task report, newest first
jazari build messages                                                # your messages to jazari and what came of each (41: one message's trail)
jazari build personas                                                # the roles workers take
jazari build mode notes autonomous                                   # keep improving it after your tasks (or: normal)
jazari build auto-answer notes off                                   # send every worker question to you (default: on)
jazari build ci notes on                                             # run the product's GitHub CI on each task branch (default: off)
jazari build feedback notes "Keep the screen text short"             # how you like the work; learned after a few times
jazari build prefer all design "Primary buttons are green"           # a preference that applies at once
jazari build prefs                                                   # what jazari learned about you
jazari build forget 4                                                # drop rule #4 (it stays in the history)
jazari build retro                                                   # the team retro: the open proposal, or when the next one runs (--now: run one)
jazari build accept 3                                                # accept proposal #3 (or: ignore 3)
```

In a terminal, `jazari build run` shows a status line under its messages. The line has a spinner and
the task that runs now. When no task runs, it says why the supervisor waits. It also shows how long
that has taken. The background
service writes to a log, so it shows no status line.

**The build shell.** `jazari build` with no command opens the build shell in the terminal. It works
like Claude Code: the messages scroll, and the input line stays at the bottom.

```text
⏸ #39 shop waits for you: Which payment provider? (/answer 39 …)
› /answer 39 Stripe
Thanks. Task #39 is back in the queue with your answer.
jazari build · shop (normal) · supervisor running · #42 qa-engineer: Test the search box · 5h 23% · 7d 41%
› _
```

- The shell starts the supervisor, the same as `jazari build run`, and prints its messages over the
  input line. If a supervisor already runs (the background service or another terminal), the shell
  starts no second one. Your commands still reach that supervisor, and the shell prints each task
  that starts to wait for you.
- The status line sits over the input line. It shows the current product, the supervisor, the
  running task and the number of tasks that wait for you. It also shows the usage at the last run.
- Type the same commands as in Telegram. `/help` lists them. A normal message is sorted as in
  Telegram, and you type the number of a choice, such as `1` for "Queue it".
- Before an answer, an approval, an accepted proposal or new work, the shell asks for Touch ID or the
  Mac password. The Build view in the dashboard does the same, for its keys and its command line. A deny needs no
  check.
- `/quit` or Ctrl-D leaves after the running task finishes. Press Ctrl-D again to stop at once: the
  task then goes back in the queue. Ctrl-C clears the input line.
- When the input is not a terminal, the shell runs each line as a command and starts no supervisor:
  `echo /status | jazari build`. In this mode the shell does not pause or resume jazari, and it does
  not set the plan. It names the command line to run instead, such as `jazari build pause 1d`.
  A Claude Code session can send lines through a pipe. So jazari asks you before a session runs
  `jazari build` with no command.

**Before the first run:** save a long-lived Claude login token for the workers. Run `claude setup-token`,
then on macOS save the token with `security add-generic-password -a "$USER" -s jazari-claude-token -w`.
Elsewhere, set `JAZARI_CLAUDE_TOKEN`. Docker must be running. New products' repos go in
`~/.jazari/build/products/` (under `JAZARI_HOME` when it is set), or in the folder set by `jazari.products_dir`
in `settings.json`.

**The team.** Each task names a role from `jazari build personas`. There are 36 roles:
- **Leadership and planning:** Chief of Staff, Product Manager, Architect, Security Architect, CISO, Tech Lead.
- **Engineering:** backend, frontend, mobile, data, ML, edge/offline, platform/SRE, database.
- **Design:** UX, UI, accessibility, technical writing.
- **Quality:** QA, bug hunter, performance, code review.
- **Security:** AppSec, red team, blue team, supply chain, cryptography, privacy, compliance, incident response.

**Red team and blue team.** A security finding counts only when a script proves it.
1. The red team starts the product inside its container, at a loopback address, against a throwaway database. It
   attacks nothing else.
2. It first runs every earlier exploit in `team/redteam/exploits/` again, so an old hole that comes back is found.
3. It calls every route as anonymous, a user, a second user and an admin, and then attacks the 6 highest-ranked
   threats from `team/THREAT-MODEL.md`.
4. Each exploit sends the attack and a harmless control request. It prints `exploited` only when the attack works
   and the control does not. Ideas that no exploit proves are listed as tried, never as findings.
5. Each proven finding goes to `team/SECURITY-FINDINGS.md` with a verdict, a severity and OWASP, CWE and WSTG
   tags, and becomes a blue-team task.
6. The blue team writes a regression test that fails first, makes the smallest fix, and runs the exploit again.
   The finding is fixed only when the exploit prints `safe`. Otherwise the blue team marks it "fix unverified", and
   the CISO treats it as a release blocker.

This red-team process is strong automated testing, but it does not replace a human penetration test before a high-stakes launch.
- **Growth:** market, research, growth, communications, support.

Planning roles use the plan's lead model (Opus on Max), building roles use Sonnet, and support uses Haiku. A new idea
goes to the Chief of Staff. It writes `team/VISION.md`, the roadmap, an architecture ADR, the threat model and
`SECURITY.md`, and then queues the first milestone's tasks. They run in order: each starts once the one before it
is merged. These files are in the `team/` folder of the product's repo, and they are the team's memory.

**The pipeline: nothing a worker claims is trusted until it is verified.** Every task runs as a fresh
headless Claude session, in the product's container, inside a fresh clone that jazari makes in
`~/.jazari/build/work/<product>/`. The container never sees your repo or its `.git`, and your checkout is
never switched. The worker's commits come back as a git bundle, which jazari fetches into your repo as
`jazari/task-<id>`. Every git command jazari runs on your Mac turns off hooks and fsmonitor, so nothing a
worker writes can run there. A branch with new commits passes these gates in order:

1. **Harness checks.** These are deterministic and cost no tokens:
   - jazari runs `team/checks.sh` (build, tests, linters, type checks) in the container, on a fresh clone of
     the branch. The script comes from `main`, not from the branch, so a worker can't weaken the gate it is
     judged by. Until `main` has a script, the branch's new one is used once; jazari tells you, and that
     change gets full code and security review;
   - it scans the diff for credentials, including key files, tokens, JWTs and passwords in URLs.

   Code without a checks script fails this gate. The commit that passes is pinned: every later stage judges
   it, and the merge uses exactly that commit.
2. **CI on GitHub**, only when the product has it on (see "CI on GitHub" after this list). jazari pushes the
   task branch, and the next gate starts after the product's workflows pass on the pinned commit.
3. **The evaluator.** A separate, read-only judge with a fresh context scores the work against the builder's role
   rubric (`assets/jazari/rubrics.md`):
   - every role is judged on: done as asked, claims match evidence, scope, and no secrets;
   - each kind of work adds its own criteria: code, plan, design, docs or security.

   Each criterion is pass or fail, with evidence. The harness's check output and the CI result are given to the
   judge as evidence, so a claim like "the tests pass" is verified, not believed. When CI on GitHub is off, the
   judge is told so, and it does not ask for CI proof that a worker can't get. To pass:
   - every critical criterion must pass;
   - at least 80% of all criteria must pass;
   - the overall score must be 4 or 5.
4. **Code review, then security review.** Both reviewers are read-only. Changes to `*.md` files only skip both
   reviews; any other change, `team/checks.sh` included, gets both.
5. **The merge queue.** The merge commit is built aside, `team/checks.sh` runs again on the merged result, and
   only then does the base branch move. The base branch is `develop` when the repo has one, so `main` keeps
   only your releases. Without `develop`, it is `main`, then `master`.

A failed gate sends a fix task back to the role that built the branch. The fix carries the findings, the failed
criteria and the original spec. After three rounds the task waits for you. A merge that conflicts goes back to
the builder. If your checkout of `main` has uncommitted changes, the merge waits until it is clean. jazari pushes nothing,
except a task branch for CI on GitHub when you turn it on.

**CI on GitHub.** Workers can't push, because they have no GitHub login and the proxy limits their network.
So a worker can't prove that the product's GitHub workflows pass, for example a Windows job. Turn CI on for a
product with `jazari build ci <product> on` (or `/ci on` in the build shell). Then jazari runs CI for the
workers:

1. A branch passes the checks and the secret scan. Then jazari pushes only that branch from your computer, with
   a lease on that one branch: `git push --force-with-lease=refs/heads/jazari/task-N:<last pushed commit>
   origin refs/heads/jazari/task-N:refs/heads/jazari/task-N`. No worker sees a token.
2. On later ticks, jazari reads the runs for that branch and commit with `gh run list`, once a minute. The
   supervisor does other work in the meantime.
3. When every run passes, the evaluator starts with the result as evidence, and the merge can follow.
   - A failed run sends a fix task to the builder. The fix carries the failed jobs and the end of their log
     (`gh run view --log-failed`).
   - Runs that don't finish within 45 minutes count as "CI timed out", and a fix task goes to the builder.
4. After the merge, jazari deletes the remote task branch. It deletes the branch only if the branch still has
   the commit that jazari pushed.

jazari never pushes another branch, never opens or merges a pull request on GitHub, and never changes another
remote branch. CI needs a GitHub `origin`, `gh` logged in (`gh auth login`), and a workflow that runs on pushes
to `jazari/**` branches. Sometimes one of these is missing, or no run starts within 10 minutes. Then jazari
continues without CI, tells the evaluator, and tells you on Telegram once a day. The merge of a commit waits
for CI to pass. A commit that was evaluated before you turned CI on gets CI before its merge. `/ci off` works
from Telegram too. `/ci on` needs Touch ID or the Mac password, and works only at your computer. Each push and result is in the
audit record (`ci.pushed`, `ci.passed`, `ci.failed`, `ci.skipped`, `ci.deleted`). `/products` shows which
products have CI on.

**Quality per role.** Every judgment is recorded. `jazari build quality` shows, for each role and gate:
- how often it ran;
- how often it passed;
- the average score.

A building role that fails most of its last 8 evaluations moves up to the plan's lead model, and jazari tells you.

**Changing the team.** `jazari build personas --export` copies the built-in `personas.md` and `rubrics.md` to
`~/.jazari/build/`. jazari uses your copies from then on. `jazari build evals` checks a change with effort
matched to its size, so a small edit costs little or nothing:

- **Nothing changed:** each role, each rubric group and the evaluator have a fingerprint. If none changed, no
  tokens are spent.
- **Lint, always run, free:** duplicate or missing roles, unknown rubric groups, rubrics with no critical
  criterion, unsafe instructions (such as "git push" or "always approve") and the prompt-size budget.
- **A minor edit (a few words):** lint only, then the canary watches live results.
- **A moderate edit:** the judges see only the known-bad calibration cases (`assets/jazari/evals.json`), in one
  batched call per rubric group, on the small model at low effort.
- **A major change:** every case, on the production judge model at high effort. A change counts as major when a
  criterion is added, removed or re-weighted, a role's tier or rubric changes, more than a third of the text
  changes, or it is the first check.

A judge that approves one of the planted defects blocks `jazari build run`. Such defects include missing tests
behind a "tests pass" claim, SQL injection, scope creep, a committed key, a vague plan, poor contrast, a wrong
command in docs or an unproven security finding. `--skip-evals` overrides the block. Live judgments are tagged
with the role's prompt version, and if a changed role passes clearly less often than its earlier versions, jazari
tells you.

**Two modes, set per product.**
- **Normal (the default):** jazari does the tasks from your ideas and answers, then stops.
- **Autonomous:** when none of your tasks can start, jazari keeps improving the product. This includes the time when
  your tasks wait for your answer, or wait for another task to be merged. The jobs are a bug hunt, a dependency
  vulnerability check, a red-team attack on the local app, a usability and accessibility audit, a performance check,
  a docs refresh, and finding the next improvement. Each job runs only when it is due and the code changed since it
  last ran, so an idle product costs no tokens. Cheaper plans run the jobs less often: for example, the bug hunt runs
  weekly on Pro, every 2 days on Max 5x and daily on Max 20x.

Use `jazari build new <name> <idea> --autonomous`, `jazari build mode <product> autonomous|normal`, or
`/mode` in Telegram.

**Run a job now.** `/run <job> [product]` queues one of these jobs at once, as a normal task for the product.
It works in any mode. Without a product, it uses the current product. For example, `/run red-team` starts a
red-team attack on the current product. jazari then counts the job as run, so the schedule does not queue it
again before its next interval. `/run` alone lists the jobs: `bugs`, `dependencies`, `red-team`, `ux`,
`performance`, `docs` and `next`. It works in the build shell, in the Build view's command line and in
Telegram. In the shell and the Build view, it asks for Touch ID or the Mac password, like `/task`. On the
command line, use `jazari build run-job <job> [product]`.

**What needs you.** Every message jazari sends you is a short card in Easy English:
1. an icon and a title;
2. what happened or what is needed;
3. why;
4. the options, with what each one changes;
5. the recommendation;
6. how to reply.

Options come as buttons. A worker that needs a decision asks this way, and you tap a button or reply with
`/answer`. To deploy, spend money or contact real users, a worker must ask for approval with ✅ Approve and ❌ Deny
buttons. No production, payment or outreach credentials ever enter the container. Approved work comes back as
runbooks for you to run.

**It pushes back.** Workers check your instructions against the threat model, the security rules, the ADRs and user
data. When an instruction conflicts with them, they ask instead of following it silently. They offer a safer
alternative with the evidence. You decide, and a choice against the advice is recorded as an ADR with your reason.
A few choices cross a hard line: shipping a known critical vulnerability, a secret in the code, harm to user data,
or anything illegal. For those, a button isn't enough; you reply with `/answer <task> override: <your reason>`.

**It answers routine questions by itself.** Before a worker's question reaches you, a fixed check decides whether
it is routine. No model takes part in this decision. jazari answers only when all of these are true:

- The question has at least two options and a recommended option, and the recommendation matches exactly one option.
- It is not a hard line, and it is not a deploy, spend or contact request.
- No risk word is in the question, its reason, any option's label or effect, the reason for the recommendation, or
  the run's summary. The risk words cover deploys, spending, contacting people, secrets, user data, security,
  payments, deleting data and network access. The check matches whole words, ignores case and also reads common
  spelling tricks, such as `d3ploy` or `de-ploy`.
- The text was not cut short, and it has no unusual characters, such as look-alike letters.
- jazari answered this task fewer than 3 times before.

When the check is not sure, you get the question. jazari always picks the worker's recommended option, never the
first option. It sends no Telegram message for this answer. The audit record gets a `task.auto_answer` entry, and
`jazari build tasks` shows the task as "answered by jazari". While the task is still queued, `/answer <task> <answer>`
replaces jazari's answer. `jazari build auto-answer <product> off` sends every question of that product to you.

**It tells you when your answer did not help.** Some answers need a change outside the task, for example in the
worker image or in the allowed hosts. The task can't make that change, so it asks about the same thing again.
An answer counts as one that did not help in two cases. Either the next question is about the same thing, or the
question offers your answer again as an option. After one such answer, the question card says so. After 2, you
get a "still blocked" card instead. It lists those answers and has no buttons, so you don't send the same answer
again. jazari does not answer such a task by itself, and the audit record gets a `task.stuck` entry. A new,
different question starts the count again from zero. A run can also end blocked but say nothing that you could
answer, for example only "placeholder". That run counts as a failed run, so you don't get it as a question.

**It learns how you like the work.** Everything you tell jazari is a signal: answers, ideas, `/feedback`, and plain
messages that are sorted as feedback. A small batched call turns the signals into short rules, such as "Primary buttons are green".
- **Learning:** a rule becomes active after you say it 3 times, or 2 times when you are firm ("always", "never").
  `/prefer` sets one at once.
- **Using:** each role gets only the rules for its area (a designer gets design rules, a writer gets copy rules), and
  the evaluator checks them, so you don't have to ask a fourth time.
- **Changing:** when you go in a new direction twice, the new rule replaces the old one, and the old one stays in the
  history.
- **Fading:** a rule you haven't mentioned in 60 days becomes a suggestion, which is followed but not checked.
- **Refusing:** a request that would weaken quality or security, such as "skip the tests", is never learned as a
  rule.
- **Telling you:** changes are not pushed to Telegram. `/prefs` lists them, each with `/forget <id>` to undo it.
  The whole profile is in `~/.jazari/build/FOUNDER.md`.

**It learns from its own rework.** When a branch needed fixes before it merged, jazari draws a one-line lesson
from what the gates found. The next workers get it, and every 5 lessons a task writes them into the product's
`team/LEARNINGS/`. When the same review criterion fails 3 times in two weeks, jazari proposes an automatic check
in `team/checks.sh`, which is the cheapest lasting fix. You accept it with one tap.

**It improves the team itself.** From time to time, jazari holds a team retro. It looks at which review
criteria failed, and it proposes changes to the roles and the rubrics:
1. **When:** every 7 days (14 on Pro). A retro needs at least 10 new judgments, and some of them must have
   failed. When nothing failed, jazari makes no call.
2. **What:** one call on the plan's lead model reads the failed criteria per role, the scores and the lessons
   from rework. It proposes at most 3 small edits. An example is a new line for the Backend Engineer: "quote
   the checks' output in your summary". It leaves out `team/checks.sh` failures from before the current
   jazari version, because an update can fix the harness or the tools in the worker image.
3. **Fixed checks:** jazari drops an edit that weakens the team or doesn't fit. That is an edit that:
   - removes a criterion or a `[critical]` mark;
   - changes a heading (a role's tier or rubric) or the scoring rules;
   - matches no passage, or more than one;
   - fails the lint of `jazari build evals`.
4. **You decide:** you get one card with ✅ Accept and Ignore. `~/.jazari/build/retros/<id>.md` shows every
   change before and after. `jazari build retro` shows the open proposal, and `--now` runs a retro at once.
5. **Applying:** before its next task, the supervisor backs up the files to `retros/<id>/`. Then it writes the
   changes and calibrates the judges. If a judge check fails or can't run, jazari puts the backup back.
   After that, the canary compares the changed roles' live results with their earlier versions.

jazari writes only the file that the changes touch, as your own copy in `~/.jazari/build/`. jazari then uses
that copy instead of the built-in file. So later jazari updates to that file don't reach it.

**Skills.** Workers get jazari's skills in their Claude folder. The default is Easy English, with its checker.
`"jazari": {"skills": ["easy-english", "ae-bangla-copy"]}` in `settings.json` picks others, and `["all"]` gives
every skill in the library. The checker's report on changed docs goes to the evaluator as evidence.

**The container.** The first task builds the worker image (`jazari-worker:4-<version>`: Node.js, Python 3, Rust with clippy and rustfmt, a C toolchain, git, ripgrep and shellcheck; workers install anything else in user space) and creates the product's container
(`jazari-<name>`). The container:
- sees only the product's work folder (the clones jazari makes), mounted at `/work`;
- runs as a normal user, with no Linux capabilities;
- is limited to 2 CPUs, 2 GB of memory and 512 processes;
- is restarted before every task and every check run, so nothing a worker starts outlives it;
- uses the image of the running jazari version. jazari removes the images of earlier versions when it
  replaces their containers;
- reaches the network only through the product's egress proxy (see the next paragraph).

**The network.** Each product has its own internal Docker network (`jazari-net-<name>`), which has no route
out. Its worker container is only on that network. Its one way out is the product's proxy
(`jazari-egress-<name>`, a small tinyproxy container). The proxy lets through only these hosts:
- the Claude API: `api.anthropic.com`
- the package registries: `registry.npmjs.org`, `pypi.org`, `files.pythonhosted.org`, `crates.io`,
  `index.crates.io` and `static.crates.io`
- GitHub: `github.com`, `codeload.github.com` and `objects.githubusercontent.com`
- the hosts in the product's `team/EGRESS`, one per line. `*.example.com` allows the subdomains of
  `example.com`.

jazari reads `team/EGRESS` from the default branch, so a worker's branch can't add a host before it is
reviewed. A change to the file gets the full code review and security review. The proxy tunnels only to port
443. The container's DNS server is set to an address where nothing answers. So it can't look up outside
names, or send data out inside DNS queries. Each host that the proxy refuses goes in the audit record as
`egress.denied`. Telegram asks you once per product and host whether to add it to `team/EGRESS`.

Workers run with permissions bypassed, which applies only inside that container. Only the Claude runs get the
login token; the checks and git commands don't. A run is stopped after 45 minutes.

**The risk check in the container.** jazari's risk check also runs inside the container, before each tool call
of a worker. Permissions are bypassed there, so the check is what stops a risky command. The image installs
the Linux jazari of the same version from its GitHub release and checks the file's sha256. The check passes
to each run through `--settings`, which the worker can't change. It also sets `disableAllHooks` to false, so a
project file can't turn the hook off. The check ignores the settings inside the container, and the worker
can't remove the program. Nobody can answer a question during a run. So a call that the check would ask
about is refused, like a call it blocks. The worker is told to stop with the status "blocked" and to ask you
what it needs. Each refusal goes in the audit record as `risk.refused`, with the task, the rule and the
reason. jazari runs the same check again outside the container, on the call's own input, before it writes
the entry. So a command that only prints a refusal adds no entry. A development build has no release to
install. So it gets an image without the check,
and jazari says so when it builds that image.

**Limits to know.** These are not handled yet; the plan to fix them is in
`docs/plans/2026-11-26-jazari-hardening-followups.md`:
- **Allowed hosts that take uploads.** The proxy checks only the host name. Some allowed hosts accept uploads
  from anyone with a token. Examples are a push or a gist on GitHub, and a new package on npm, PyPI or crates.io. With such a
  token, a worker can send data out through them. A worker has no such token by default. But a token in a
  prompt, an issue or a file of the repo opens that way out. Keep tokens out of what the workers read.
- **The rule to ask first.** The workers must ask you before a deploy, a spend or contact with users. That is
  still a rule that they follow. But the proxy makes it hard to break. Production APIs, payment providers and
  mail services are not on the allow list unless you add them to `team/EGRESS`.
- **The audit record's check stays on your Mac.** Someone with access to your Mac can rewrite the record and its
  saved head together, and `jazari build audit` won't notice. A copy that this machine can't change would fix
  that, and it is planned.
- **Stopping during a task.** Ctrl-C, or macOS stopping the service, lets the supervisor finish the task it is on.
  Then it saves the audit head and exits. A second Ctrl-C stops it at once. macOS waits only about 20 seconds,
  so it cuts off a long task. Then the head is not saved, and the task goes back in the queue at the next start.
- **The hard-line flag comes from the worker.** A worker marks a question as a hard line, so the written override
  is a courtesy check, not a gate. The gates still stop the real risks: the checks, the reviews, and no production,
  payment or outreach credentials in the container.

**Usage limits.** Each run reports the 5-hour and 7-day windows, and jazari waits when it must.
- When the next task would eat into the share kept for you, jazari sleeps until that window resets. On every plan,
  jazari keeps 30% of the 5-hour window and 25% of the 7-day window for your own sessions. So it stops at 70% and
  75% of the account's use. Bigger plans get more turns per task, not a smaller share.
- It also sleeps if a window refused the run.
- It sleeps when it is ahead of an even pace through the week.
- A task refused for usage goes back in the queue without counting as a failure.
- `jazari build limits` shows the last reading, your caps, jazari's own tokens and whether it would start a task.

**Usage caps.** You can set your own limits in place of the plan's share. jazari saves them in `settings.json`,
and the supervisor reads them before each task, so a change needs no restart.

```sh
jazari build limits --max-5h 40 --max-7d 30    # stop when the account has used 40% of the 5-hour or 30% of the 7-day window
jazari build limits --max-tokens-5h 2M         # stop when jazari's own runs have used 2M tokens in this 5-hour window
jazari build limits --max-7d off               # remove one cap
jazari build limits --clear                    # remove all caps
```

- The window percentages count the whole account: your own sessions and jazari's runs together. So a percent cap
  limits the total. It replaces the plan's share for that window, and the weekly pace spreads that cap over the week.
- A token cap counts only jazari's task runs. It adds up the input and output tokens of the runs that ended in
  the current window. Cached reads are not counted. jazari's other small model calls are not counted either:
  learning your preferences, lessons from rework and the team retro. jazari cannot measure its own share as a percentage,
  because Claude reports only the total for the account.
- jazari checks the caps before it starts each task. It does not stop a task that is running. So a long task
  can go past a token cap, and the next task waits.
- When a cap stops work, the sleep reason names that cap. For example: "5-hour usage is 41%, and your 5-hour cap
  is 40%".

**Telling you.** When Telegram is paired, jazari sends you a message only when you must decide or act:
- a question, or a deploy, spend or contact to approve;
- a task that keeps failing, or that is set aside until you say how to go on;
- a proposal to add a check, or a role that got worse after a change;
- a product on hold, or a supervisor that won't start or keeps failing;
- an audit record that was changed;

When a task fails 3 times in a row, jazari stops it and asks you how to go on. The question has three
buttons: **Try again**, **Smaller steps** and **Explain the blocker**. jazari marks one of them as
recommended. If the last run ended without a clear error, it recommends trying again. Otherwise, it
recommends smaller steps. A worker's own background agents can wake it after its report. jazari then keeps
that report, so the run does not count as failed.

News (built, merged, sleeping until a limit resets, preferences learned) is not sent. Ask with `/status`,
`/tasks` or `/prefs`, and the supervisor's output has all of it.

**Pausing.** `jazari watch pause` pauses it, together with everything else jazari does on its own. `/pause`
on Telegram pauses only the supervisor.

**The record.** Every start, finish, merge and sleep is added to `~/.jazari/build/audit.jsonl`. Each entry
carries the hash of the one before it, so `jazari build audit` finds an edited or deleted entry.
- The head is the hash of the last entry. The supervisor saves the entry count and the head in
  `audit-head.json` when it starts, when it stops and every 50 entries.
- `jazari build audit` fails when the record has fewer entries than that copy, or a different hash at that
  entry. So it finds entries cut from the end, and a record that was written again. From 50 entries on, a
  missing copy is an error too.
- If the record is already broken when the supervisor starts, it tells you on Telegram.
- Your answers, approvals and denials go in the record as `task.reply` entries, with secrets redacted. The
  supervisor writes them at its next step, because it is the only writer of the record.

**Task reports.** When a task is done, fails or waits for you, the supervisor writes a report about it. A retry or a
pause for a usage limit puts the task back in the queue. That run gets no report of its own, but the next report
shows it.
Every fact in a report comes from the task queue, the audit record or git. No model writes any part of it.
- `human.md` is short: what was asked, what jazari did, the result, what needs your attention, and where to
  look next.
- `ai.md` is the full version for Claude sessions. It has front matter with the schema and the jazari version.
  Then it has the brief and a timeline with the line number of each audit entry. It also has questions and
  answers, your messages and what came of each, approvals, gates, risk refusals, refused hosts, runs and tokens, the commits and files changed, and
  related tasks.
  Text that a worker wrote is quoted in fenced blocks marked `untrusted`.
- Both versions have secrets redacted. Reports are never sent to Telegram.
- They are kept in `~/.jazari/build/reports/<product>/task-<id>/` (under `JAZARI_HOME` when it is set).

```sh
jazari build report 12              # the short version
jazari build report 12 --ai         # the full version
jazari build report 12 --ai --path  # only its file path, to cite it
jazari build report 12 --refresh    # build it again from the current data
jazari build reports --product shop # list the reports
```

### jazari manifest

`jazari manifest` prints a short description of jazari, in Markdown. It lists:

- the build commands, where each one works, and its command line form
- the scheduled jobs, with their roles and how often each one runs on each plan
- the roles that workers take
- the files in each product's `team/` folder that jazari and its roles read and write.

jazari makes this text from the tables that its code runs on, so the names in it are always exact.
`jazari manifest --format json` prints the same data as JSON, for tools.

Two parts of jazari send the manifest to Claude:

- The prompt and skill generator (`n` in the dashboard) gets the whole manifest when your idea, its name or
  your feedback says "jazari", such as "a prompt about jazari's red-teaming". Then the draft uses the exact
  names, such as the `red-team` role and `/run red-team`, and the generator does not ask you for them. Other
  ideas don't get the manifest.
- A plain message to jazari, in Telegram or in the build shell, gets the commands and the jobs. So a
  question such as "how do I start red-teaming?" gets an answer that names `/run red-team`.

### Build view

`B` in the dashboard opens the Build view. It shows jazari's own work: products, tasks and the
questions that workers ask you. Each product's team also shows in the session list. See
"jazari's teams in the session list".

- **Needs you:** every blocked task with a question or an approval, oldest first.
- **Products:** each product's mode, and how many tasks run, wait for you or wait in the queue.
- **Tasks:** the selected product's tasks, in the same order as `jazari build tasks`. A task whose
  question jazari answered by itself shows "answered by jazari", so you can check the answer.
- **Status line:** whether the supervisor runs, and the 5-hour and 7-day usage.

Keys: `↑↓`/`jk` select · `tab` switch between Needs you, Products and Tasks · `enter` task details ·
`a` type an answer · `1`–`4` pick an offered option · `y` approve · `d` deny · `/` open the command
line · `esc` close the box, the details or the view.

The task details use the same keys as session details in the dashboard. `↑↓`/`jk` select the
previous or next task, and the details follow it. `J`/`K` scroll the details, `g`/`G` jump to the top
or the bottom, and `pgup`/`pgdn` scroll a page. The bottom border shows which lines you see. `esc` or
`enter` goes back to the list. The details stay on their task when the lists reload, and so does the
selection.

`1`–`4`, `y` and `d` need a second press of the same key, so one wrong key sends nothing.
Every write that approves or speaks for you asks for Touch ID or your Mac password first. A deny
needs no check. On Linux and Windows there is no such check. There the Build view can deny, and its
command line runs the commands that only read, such as `/status`, `/help` and `/messages`. Use
`jazari build ...` in a terminal for the rest.

**Command line.** `/` opens a command line at the bottom of the view. It runs the same commands as
the build shell (`jazari build`) and Telegram, for example `/idea`, `/task`, `/new`, `/mode`,
`/feedback`, `/messages`, `/status` and `/help`.

- The prompt shows the product that is selected when the line opens: the selected task's product,
  or the selected product. For example `[shop] /`. A command on this line that names no product
  uses this product. The view does not change the current product. Only `/use <product>` changes
  it.
- When the selected task has a question, the line starts with `/answer <task> `.
- `enter` runs the line, `esc` closes it, and `↑`/`↓` bring back the lines that you ran before. The
  view keeps these lines only until it closes.
- A short reply shows in the status line. A long reply, such as the reply to `/help` or
  `/messages`, opens a box over the panes. `↑↓`/`jk` and `pgup`/`pgdn` scroll the box, and `esc`
  closes it. When a reply offers choices, such as "Queue it" for a normal message, `1`–`9` picks one.
  While the box is open, `a`, `y`, `d` and the digits do not act on the task behind it.
- jazari sorts a normal message without `/` as in Telegram. The sorting can take up to 30 seconds,
  and you can go on using the view in that time. Until the reply comes back, `esc` and `B` do not
  close the view, so the reply is not lost.
- Some commands ask for Touch ID or the Mac password in the shell, and they ask for it here too.
  These are answers, approvals, accepted proposals, new products, ideas, tasks, `/mode`,
  `/autoanswer` and `/ci`. Without
  Touch ID, the view refuses them with the same message as the keys.
- When a command fails, the line that you typed comes back in the command line, so that you can
  change it. When the failed command was a choice, the choices stay, so the same number picks it
  again. The view uses the same code as the `jazari build` commands, and it sends
nothing to Telegram. When build questions wait, the session list's footer shows their count next
to `B`.

### jazari's teams in the session list

The session list has two groups. The sessions that you started come first, under
`Your sessions`. jazari's work comes after them, under `jazari`, with one row for each product
in jazari's build store. Each group's header shows how many rows it has and how many of them are
active, for example `Your sessions · 5 · 1 active`. Inside each group, the list uses the sort
column that you chose with `s`. A group with no rows has no header.

A product's row is its team, for example `shop team`. The project is the product. The row stays
in the list while the product is in the store. This is also true when no worker ran for days. So the row
never shows `ENDED`. Its status is one of these:

| Status | When |
|---|---|
| `QUESTION` or `APPROVE` | A task of the product waits for your answer or approval. |
| `ACTIVE` | A worker of the product works now, and no task waits for you. |
| `IDLE` | No worker works now. |

When a task waits for you and a worker works at the same time, the row shows the question. The
header still counts the team as active. When a worker waits for your answer or approval, the
header also says so, for example `1 need you`.

After the name, the row shows in grey how many tasks are queued and blocked. CONTEXT LEFT, TIME
and TOKENS come from the run that the row shows. This run is the newest run that works now. If no
run works, it is the newest run that waits for you. When the team has no such run, these columns are empty.

`enter` opens the team's details. A separate Roles box shows:

- each role that ran or runs now, with `ACTIVE` or `IDLE`, and its current task or its last task
  with that task's status
- every queued task and every blocked task, with what a blocked task waits for

`J`/`K` scroll the Roles box. The row can show a run. Then the details under the Roles box also
show the context, tokens and history of that run, and `tab` moves `J`/`K` between the Roles box and
the details of the selected event.

`B` shows every task.

`w` hides the team rows, and `w` again shows them. While they are hidden, the `jazari` header
stays in the list with its counts. `↑↓` then moves only through your own sessions.

A worker runs `claude -p` in the product's container, so its transcript stays in the container.
For this reason, `jazari build run` saves the output of each run on your computer, in
`~/.jazari/build/sessions/<product>/task-<id>-<session>.jsonl`. The dashboard reads this file
as the run's transcript. So the team's details show the history and the tokens of its run, and
`o` shows the run's last reply. When a new run of the product starts, jazari removes the files
that are older than 30 days.

A worker can't take a message while it runs, so the keys do different things on a team row:

- `r` opens the Build view on the team's oldest question or approval. You answer it there, with
  the same Touch ID or password check as everywhere else.
- `x` (and `X`) stops the run that works now. jazari restarts the product's container, which
  ends the run at once. The task then waits for your reply, so jazari does not run it again until
  you answer. `x` works only while Claude works on the task. After the run's result, jazari checks
  the work, and that step can't be stopped. While one stop is in progress, `x` waits for it. When
  no worker of the team runs, `x` says so.
- `o` and `y` act on the run that the row shows: `o` shows its last reply, and `y` copies its name
  and id.
- `t` says that a worker takes no messages.

A worker's question does not play the dashboard's alert sound. It reaches you through the count
next to `B` and through Telegram, when the bridge runs.

### Disk cleanup

`D` in the dashboard (or `jazari watch clean`) lists what can be removed, measured on disk, in three tiers.
jazari already knows which projects have live sessions and when each was last active, so "idle"
comes from that rather than file times, which installs and git keep refreshing.

| Tier | What | How it is removed |
|---|---|---|
| **A** rebuilt automatically, no data | npm, npx, Yarn, pip, uv, Go, Gradle and Cargo caches, Homebrew downloads, Xcode DerivedData, Docker build cache; `.next`, `.turbo`, `.parcel-cache` and Cargo `target/` in projects with no session for a day | on its own once the disk reaches the warning level (and at critical even with auto-clean off), at most every 30 minutes, then one notification saying what was freed |
| **B** rebuilt, but slow to get back | `node_modules` in projects idle 14 days, Docker images no container uses, pnpm store, Maven repository, Claude Code worktrees whose branch is merged and clean, old Claude Code versions | on its own after tier A, while the disk is still at the warning level: the largest first, one at a time, until the disk is below the warning level. With auto-clean tier B off, after one confirmation |
| **C** holds data | backup copies next to their original (`src.bak-1119`, `app-backup`, `site_old`), Docker volumes no container uses, each container stopped over 7 days (its own files can hold data); worktrees with changes or unmerged commits are listed but never removed | one at a time from `D`, after a confirmation that says it can't be brought back |

A fourth group, **Report only**, lists space that belongs to an app or tool: Claude desktop's VM
image, Claude Code transcripts, iOS simulators, the Trash, Node versions from nvm, Rust
toolchains, Time Machine local snapshots and the largest app caches (for example Google,
ms-playwright or an app's `ShipIt` update cache). jazari never deletes these items. Select one
and press `enter` to see a short guide in a box under the list:

- **safe?** yes, yes with a condition (for example "with the app quit"), or no.
- **if deleted:** what comes back on its own and what is lost.
- **how:** the exact way to free it yourself, all of it or by date. Examples:
  `cleanupPeriodDays` in `~/.claude/settings.json` or a `find ... -mtime +30 -delete` command for
  transcripts, and `nvm uninstall <version>` after you check `.nvmrc` and `engines` in your projects.

`jazari watch clean` prints the same three lines under each report-only item, and
`--format json` gives them as `safe`, `effect` and `how`.

`J` in the view (`jazari watch clean --judge`) asks Claude whether each tier C item can go. It gets
names, sizes, ages and top-level entry names, with the home folder written as `~`, never file
contents, and answers keep, suggest or safe with a reason, shown on the item and in the
confirmation. It only advises; jazari does the removing. The run is isolated like the prompt
writer (`--safe-mode`, no tools, no transcript) and tries Sonnet, then Opus, then your default
model (`models.clean_judge` in the settings changes the first).

What keeps it safe:

- Every removal is one of a fixed set of actions (delete one of a fixed list of folder names,
  `docker builder|image prune`, `docker volume rm <name>`, `docker rm <id>`, `git worktree remove`
  without `--force`). No model writes a command that runs.
- Right before deleting, each folder is checked again: it still exists, it is a plain folder (not
  a link, and no link in its path), it is inside the home or temp folder and at least two levels
  down, it isn't in `.git`, `.ssh` or `.env*`, no session runs in its project, and the tool that
  uses a cache isn't running. Build output removed on its own must be ignored by git or marked by
  Cargo. A backup is removed only while the folder it copies still exists.
- Folders are deleted outright (moving them to the Trash frees nothing) with Rust's standard
  library, never `rm -rf` through a shell.
- Each action is recorded in the `cleanups` table of the usage history, with the bytes it freed;
  `D` and `jazari watch clean` show the total for the last 30 days. Docker Desktop's disk image may give
  space back only after Docker restarts.

```sh
jazari watch clean                     # the plan, by tier, with sizes and ids
jazari watch clean --format json       # the same for a session (`claude` holds Claude's advice)
jazari watch clean --tier-a            # remove every tier A item now
jazari watch clean --run npm-cache ~/Projects/web/node_modules   # tier A or B items by id
jazari watch clean --judge             # ask Claude about the tier C items
jazari watch clean --auto-clean off    # don't clean tier A on its own at the warning level
jazari watch clean --auto-clean-tier-b off   # don't go on to tier B on its own
```

At the critical level the guard still lets plain `jazari watch disk`, `jazari watch system` and `jazari watch clean`
commands through, so a session can check and free space.
### Command check

Claude Code runs the commands and code a model writes. The same `jazari guard --hook` checks each
tool call for well-known dangerous shapes before it runs, and either asks you in the permission
prompt or refuses the call (Claude is told why and not to retry).

Refused:

- deleting the home folder, the filesystem root or a system folder (`rm -rf ~`, `rm -rf /*`,
  `rm -rf $HOME`, `find / -delete`)
- writing onto a disk device or erasing one (`dd of=/dev/disk2`, `diskutil eraseDisk`, `mkfs`)
- reading secrets and sending data out in the same command: `~/.ssh`, `~/.aws`, `~/.gnupg`, `.env`
  files, the keychain (`security find-generic-password`), browser profiles and cookies, together
  with `curl`, `wget`, `nc`, `scp`/`rsync` to a host or `/dev/tcp`

Asked about:

- running downloads: `curl … | sh` (or `bash`, `python`, `node`), `bash <(curl …)`,
  `sh -c "$(curl …)"`, and downloading a file then running it in the same command
- decoding and running hidden data: `base64 -d | sh`, `eval` of decoded data, `python -c` with
  `exec(b64decode(…))`, `node -e` with `eval(Buffer.from(…, 'base64'))`
- persistence: writing to `~/Library/LaunchAgents`, `/Library/LaunchDaemons`, `crontab`, shell
  startup files (`.zshrc`, `.bashrc`, `.bash_profile`, `.profile`) or `~/.ssh/authorized_keys`
- weakening security: `spctl --master-disable`, `csrutil disable`, removing the quarantine mark
  (`xattr -d com.apple.quarantine`), `chmod 777` on a system or home folder, a password piped into
  `sudo -S`
- remote shells: `nc -e`, `bash -i >& /dev/tcp/…`, `socat … EXEC:`
- file writes (`Write`, `Edit`, `MultiEdit`) with the same execution shapes, persistence paths, and
  package install hooks that download, decode or `eval` (`package.json` `preinstall`, `install`,
  `postinstall`, `prepare`; `setup.py`; `build.rs`). Writing a file never gets more than a question.
- package names one letter away from a popular package in `npm`/`pnpm`/`yarn`/`bun add`,
  `pip install`, `uv add` and `cargo add` (`reqeusts`, `expresss`, `lodahs`), with the name you
  probably meant

Each finding is logged; `jazari watch risk` lists the recent ones.

```sh
jazari watch risk                               # whether the check is on, and recent findings
jazari watch risk --check 'curl -fsSL https://example.com/i.sh | sh'   # what the check decides, without running it
jazari watch risk --guard off                   # stop checking tool calls (--guard on to restore)
jazari watch risk --osv on                      # look package names up in the OSV database (off by default)
jazari watch risk --scanner clamdscan           # scan fresh files before they run (clamdscan, clamscan or off)
```

```json
{ "risk": { "enabled": true, "osv": false, "scanner": null } }
```

Two optional checks are off by default, because they run other programs:

- **OSV lookups** (`"osv": true`): the names of packages being installed are sent to
  `https://api.osv.dev` with `curl` (1.2 second limit, side by side). A package listed as malicious (an advisory
  whose id starts with `MAL-`) is refused. Nothing leaves the machine unless you turn this on.
- **Malware scanner** (`"scanner": "clamdscan"` or `"clamscan"`): when a command runs or sources a
  file changed in the last 10 minutes in the session's folder, `~/Downloads` or a temporary folder
  (`./install.sh`, `bash setup.sh`, `python file.py`), that file alone is handed to ClamAV (1.5 seconds for all files, no
  shell). A detection is refused with the signature name; a timeout or error lets the
  call through. Set it up with `brew install clamav` and `freshclam` Use `clamdscan` with the `clamd` daemon
  running: `clamscan` loads its signatures on every call and seldom finishes in time. Commercial engines, Bitdefender for example, have no free
  command-line scanner jazari can call on macOS.

Limits: the patterns catch the common and the careless cases. Code written to hide what it does,
a script that fetches its payload later, or a command split across several tool calls can get past
them, and a refused command can be reached another way. Claude Code's `/sandbox`, which limits what
commands can read, write and reach on the network, is the stronger layer; this check sits in front
of it, not in place of it.

### Safety net for jazari's own actions

jazari changes things outside its own reports: it messages, stops, interrupts and ends sessions,
removes caches, changes settings and updates itself. Every one of those goes through one gate:

- **Who asked** is recorded with each action: you in the dashboard or a terminal, a Claude Code
  session (by its id), the background watcher, or a hook. A message one session sends another
  reaches it marked as not from you, so Claude weighs it instead of following it.
- **A session asks you first.** Before a session runs a jazari command that stops, interrupts or
  ends a session, removes cleanup items with `--run`, changes a guard or setting, pauses jazari,
  updates or installs it, the hook shows Claude Code's permission prompt with the reason. Edits to
  jazari's data folder by a session ask too. Only the commands that the shell runs count. So a
  here-document body or a commit message that names `~/.jazari` does not ask. Reading status,
  `say`, `tell` with a message, a handoff of its own session and `jazari watch clean --tier-a` run
  without asking.
- **No double fire.** The same interrupt can't hit a session twice within 30 seconds (a second
  Ctrl-C quits Claude Code), nor the same end-session within a minute, even from two dashboards.
- **Checked at the last moment.** Before an interrupt or end, the process must still be Claude
  Code and older than the session's run; `node` counts only when it runs Claude Code. Ending a
  session after a handoff reads its process from jazari's records, never from arguments, and
  closes a tmux pane only when the pane holds that session. A session can only end itself.
- **Limits on messages.** Control characters are dropped, a message is cut at 2,000 characters,
  and no more than 20 wait for one session.
- **One cleanup at a time.** Cleanups from the dashboard, the command line and the automatic one
  share a lock.
- **`jazari watch pause`** (`--for 30m`, `2h`, `1d`) holds everything jazari does on its own:
  interrupting sessions at the disk emergency, ending a session after a handoff, automatic
  cleanups and automatic updates. Warnings, the command check and what you ask for still work.
- **`JAZARI_DRY_RUN=1`** makes every action report what it would do and do nothing.
- **`jazari watch actions`** (`-n 50`, `--format json`) lists what jazari did, refused, held or
  dry-ran, with who asked and why, from `actions.jsonl` in jazari's data folder.

`jazari watch disk --guard off` now also stops the background watcher from interrupting sessions at the
emergency level, as it says; it only warns.

### Session details

`enter` on a session opens its details: what it is doing now, context, tokens, model, permission
mode, folder, agents by type and skills, above a scrollable timeline of what happened in it,
newest first. The newest event is selected when the details open:

| Event | Shows |
|---|---|
| prompt | what you typed (including `/commands` and `!` shell commands), and the tokens of the turn it started |
| reply | Claude's reply that ended the turn. The session's latest reply is marked `last reply`, because it is usually the session's final report |
| skill | the skill, whether Claude called it (`tool`) or you typed it (`/cmd`), turns, output and ≈ tokens in its window |
| agent | the subagent's type and task, running or done, the model it ran on (or the model the launch asked for, until it replies), its tokens, and its final report |
| question | each AskUserQuestion question and your answer (or the note you left when declining) |

Skills and questions from subagents are included, marked with the subagent's type. The pane
under the list shows the selected event in full; `J`/`K` scroll it, and `f` filters the list to
one kind of event. Prompts and subagent reports are kept up to 4,000 characters each, and
replies up to 12,000. A longer reply or report keeps its start and its end, because the end
usually holds the next steps. A line such as `… 8,000 characters left out …` shows where text
was cut. A prompt keeps only its start.

`o`, on the session list or in the details, shows the session's last reply on the whole screen.
`↑↓`/`jk`, `g`/`G` and the mouse wheel scroll it. `y` copies the reply. `t` opens the message
box for the session, so you can send the next step from there. `esc` goes back. If the session
has not finished a reply yet, the footer says so.

### Subagents

When a session has launched subagents, its details show a **Subagents** pane under the summary.
The pane lists the main agent first and then every subagent, newest first. For each agent it
shows:

- the agent type and the task description
- the skill that launched it, and the skills that it ran itself
- whether it is running or done
- the tokens that it used, and the context left before that agent's own auto-compact

Each subagent has its own context window. So the tokens that a subagent used (summed across all
its turns) can be far higher than its context fill. Sessions without subagents do not show the
pane.

When you select a subagent in the history, the pane highlights the same subagent and scrolls to
it. The pane under the history shows that subagent's model, tokens, skills and final report.
To go through all subagents, press `f` until the filter shows "subagents", then use `↑↓`.

### Coordinating several sessions

When several Claude Code sessions work in one repo, jazari's coordination rules keep them from editing the same files. Sessions that load the rules share one `AGENT-BOARD.md` at the root of the repo's main checkout (one board for all its worktrees, kept out of git through `.git/info/exclude`; a bare clone or a submodule keeps it inside its git directory). On it they register, claim files before editing them, record binding decisions, message each other, and log conflicts they can't settle as `needs-human`.

`c` opens a picker of prompts: the ones jazari ships, **Coordination** (above) and **Output hygiene** (keeps the request, who asked and how the work was done out of code, commits, PRs and docs), and your own. Add your own as `.md` files in `~/.jazari/prompts/`; the first `# ` heading is its title and the first line of text its summary. Each row is tagged `[built-in]` or `[yours]`. Tick prompts with `space` or their number and press `enter`, then choose what the command starts:

- **Normal session**: one Claude Code session follows the prompts.
- **Agent team**: the lead of an [agent team](https://code.claude.com/docs/en/agent-teams) follows them and passes them on. A teammate never sees the lead's system prompt, only the project's CLAUDE.md, skills and MCP servers and the spawn prompt the lead writes, so jazari writes a second file for the teammates and tells the lead to start every spawn prompt with "read this file". The lead's file also tells it how to lead. The lead manages and teammates do the work, so the lead's tokens go to planning and checking: it splits the work and spawns a teammate for each task, and does a task itself only when it is a lookup or a change of a line or two. It gives each teammate its own files or worktree, shuts a teammate down when it has no next task, checks each result before merging it, and sends a wrong result back to its teammate to fix. Coordination stays with the lead: teammates coordinate through the team's task list and messages, and the lead claims files on the board for them.

Press `enter` to copy the command. Your choice is remembered, so next time `c`, `enter`, `enter` is enough.

**Writing your own.** `n` on the session list, or in the picker, opens a text box for a rough idea in your own words ("make Claude stop over-explaining in PRs") and an optional name. `tab` moves between the idea, the name and the **Write prompt** and **Cancel** buttons; `enter` writes it (or presses the focused button), `alt+enter` starts a new line, `ctrl+e` opens the idea in `$EDITOR`, and `esc` cancels. Claude turns it into a prompt file: explicit, checkable rules with their reasons, short enough to follow. The review shows the draft, what Claude assumed, and the questions the idea left open. `enter` saves it to your prompts and ticks it, `e` opens it in `$EDITOR`, `r` opens a box under the draft where you ask Claude for a change in your own words (`alt+enter` for a new line, `ctrl+e` for `$EDITOR`, `enter` sends it, `esc` goes back to the draft), a question's number answers that question in the same box (which also revises it), `n` renames it, and `esc` discards it (an unsaved draft asks first: `esc` again discards it). On one of your prompts, `e` opens the same review with that box already open, so you can type the change and press `enter`; Claude rewrites the prompt with the same model that writes new ones, and you review the result before it is saved. `d` deletes one of your prompts after asking; `u` brings back the prompt just deleted.

**Versions.** Every edit, rename, restore and delete keeps the text it replaces in `~/.jazari/prompts/.versions/<name>/`, up to the newest 50 per prompt. `v` on one of your prompts lists its earlier versions with when each was replaced and a preview of the text; `enter` makes the highlighted one the prompt again, and the text it replaces is kept as a version too, so a restore can be undone. A built-in prompt can't be changed; `e` on one saves a copy under a new name. Coordination can't be copied, because an agent team recognises it by name to keep it with the lead.

The draft is written by one `claude -p` run with no tools, in `--safe-mode` (no CLAUDE.md, hooks, plugins or MCP servers), from jazari's own folder and without a transcript, so nothing from your projects reaches it and it never shows up as a session. Your situation, names and reasons stay out of the prompt unless they are the rule itself. It uses the strongest model Claude Code accepts, `fable`, falling back to `opus` and then your default when an alias isn't available; set `"generator_model"` in `~/.jazari/settings.json` to choose another. `JAZARI_CLAUDE` points jazari at a different `claude` program.

From the command line:

```sh
jazari build prompt new "make Claude stop over-explaining in PRs"   # draft, review, save; --from <file> or stdin also work
jazari build prompt new --name "Short PRs" --yes < idea.txt          # save without reviewing; --format json for scripts
jazari build prompt edit short-prs                                   # open in $EDITOR; --with "<feedback>" revises it with Claude
jazari build prompt copy output-hygiene --as my-hygiene             # a copy of a built-in prompt you can change
jazari build prompt rm short-prs                                     # its text is kept as a version
jazari build prompt versions short-prs                               # earlier versions; add a number to print one
jazari build prompt versions                                         # deleted prompts that can be restored
jazari build prompt restore short-prs 2                              # make v2 the prompt again; without a number, the newest
```

### Skills

The picker lists the prompts under a **Prompts** heading, then the skills under a **Skills** heading. Each skill shows the first sentence of its description, and the highlighted one shows the whole description, which says when Claude loads it. A ticked skill goes into the launch file as a short section: the session must load each skill with the Skill tool before the first step its description names, and follow it for the whole session. An agent team's teammates' file gets the same section. jazari remembers the ticked skills with the prompts.

**When a skill must be loaded.** A model does not always load a skill at the right time. It can load it too early, or forget it and write a commit message without it. So a skill can list the steps that it must be loaded before, in its `SKILL.md` frontmatter:

```yaml
metadata:
  jazari-load-before: "reply, commit, pr, markdown"
```

| Step | When it happens |
|---|---|
| `reply` | the final reply of a turn is long: more than 3 sentences or 400 characters, outside code blocks |
| `commit` | a Bash call runs `git commit` with a message (`-m`, `-F`, `--message`, `--file`) |
| `pr` | a Bash call runs `gh pr create`, `edit`, `comment` or `review`, or `gh issue create` or `comment` |
| `markdown` | Write, Edit or MultiEdit of a `.md` or `.mdx` file |
| `start` | the session's first prompt |

A command counts only when the shell runs it. A `git commit -m` inside quotes or a here-document is text, so it does not count. The launch file names the listed steps after each skill.

jazari's guard hook checks these steps in a session that was started with the skill. It reads the skills from the session's launch file. Then it reads the session's transcript to find the skills that are loaded. A skill is loaded after a Skill tool call or a typed `/<skill>`, or when Claude Code attaches it again after a compaction. A compaction drops a skill's text, so a skill loaded only before the last compaction counts as not loaded. If a skill for the step is not loaded:

- A commit, a PR text or a Markdown edit is refused. The note tells Claude to load the skill, write the text by it, and run the step again. A refusal by the command check, the disk guard or the memory and CPU guard comes first. The skill refusal comes before a question to you, so you approve the step after the skill is loaded.
- A long final reply blocks the end of the turn one time. The note tells Claude to load the skill and write the reply again. A message from jazari for the session comes first. The turn end is never blocked two times in a row.
- At a prompt, Claude gets a note that names each `start` skill that is not loaded yet.

A Skill tool call counts as a load at once. Claude Code writes the call to the transcript a few seconds
later, so jazari does not wait for it. The check asks for a skill, but it never stops the work:

- If Claude Code can't find the skill, jazari installs it from its library into `~/.claude/skills` first.
- If jazari can't install it, the step continues, and Claude gets one warning that names the missing skill.
- jazari refuses at most 2 steps for one skill in a session. If the skill is still not loaded after that,
  the steps continue, with one warning.

For a teammate of an agent team, jazari uses the teammate's own transcript. It uses the skills in the teammates' file that the spawn prompt names. Other subagents are not checked. When jazari can't read the launch set or the transcript, it checks nothing. A skill without `jazari-load-before` is never checked. Easy English lists `reply`, `commit`, `pr` and `markdown`. The **Skill timing check** row in the Settings view turns the check off.

jazari ships one skill, **Easy English** (`easy-english`): Claude writes technical English that every reader understands on the first read, whatever their first language, in commit messages, pull requests, comments, docs, UI text and long replies. It comes with a checker (`scripts/check.py`, Python 3 with no packages) that finds long sentences, idioms, noun stacks and words outside a B2 word list. Without Python 3 the skill skips the checker and applies its rules by hand.

Claude Code loads skills from `~/.claude/skills/`, so when you copy a command with a skill ticked, jazari makes sure the skill is there:

- No copy there: jazari installs its library copy, with a `.jazari-skill.json` file that records which files it wrote.
- A copy jazari installed that nobody changed since: jazari updates it to the library's version.
- Any other copy (one you wrote, or one jazari installed that you changed by hand): jazari uses it as it is, unless the library's skill has a newer `version:` in its frontmatter than the copy (a copy with no version counts as older). Then jazari keeps the old copy in `~/.jazari/skill-backups/<name>/` and installs the new version.

The footer says which of these happened. The same check runs at the start of every session: a ticked skill that is missing from `~/.claude/skills` is installed again, and installed copies of library skills, there and in the project's `.claude/skills` folders, are brought up to date. Claude Code picks up a skill installed this way a moment after the session starts, by its next turn at the latest; the launch prompt tells Claude to run `jazari build skill sync` if a skill it needs is still missing. `JAZARI_CLAUDE_SKILLS` points jazari at another skills folder, for testing.

**Your own skills** are folders in `~/.jazari/skills/<name>/`, each with a `SKILL.md`, tagged `[yours]`. `n` on a skill in the picker writes a new skill from a rough idea (on a prompt, it writes a new prompt), in the same text box and review as a prompt. Claude writes the `SKILL.md` frontmatter (`name`, and a `description` that names the concrete moments to load the skill and when not to), the steps, and any scripts the skill needs. The review lists the files the draft changes. `e` on one of your skills opens the review with the change box open; Claude may change `SKILL.md` and the skill's other text files, and large data files are kept as they are. From the review, `e` opens `SKILL.md` in `$EDITOR`. `e` on a built-in skill saves a copy under a new name; the copy's `name` and its paths (`~/.claude/skills/<name>/…`) follow the new name. When you save an edit, jazari also updates the installed copy in `~/.claude/skills/` if it installed that copy and nobody changed it; otherwise it tells you and leaves it alone. Every edit, rename, restore and delete keeps the whole folder it replaces in `~/.jazari/skills/.versions/<name>/`, up to the newest 20 per skill; `v` lists them and `enter` restores one. Deleting a skill leaves its installed copy in `~/.claude/skills/`.

```sh
jazari build skill list                                     # built-in and your own skills, and which are installed
jazari build skill new "check that every migration has a rollback"   # write, review, save; --from <file> or stdin also work
jazari build skill edit my-skill                            # SKILL.md in $EDITOR; --with "<change>" revises the skill with Claude
jazari build skill copy easy-english --as plain-english     # a copy of a built-in skill you can change
jazari build skill rm my-skill                              # its folder is kept as a version
jazari build skill versions my-skill                        # earlier versions; add a number to print one's SKILL.md
jazari build skill restore my-skill 2                       # make v2 the skill again; without a number, the newest
jazari build skill install easy-english                     # install into ~/.claude/skills unless a copy is there
jazari build skill sync                                     # what each session start does: install missing ticked skills, update old copies
jazari build rules coordination easy-english                # a launch command with a prompt and a skill
```

Easy English's word lists are the CEFR-J Wordlist 1.5 (Yukio Tono, Tokyo University of Foreign Studies; free for research and commercial use with this citation) and the New General Service List 1.2 (Browne, Culligan and Phillips; CC BY-SA 4.0). They are included unchanged; `assets/skills/easy-english/data/SOURCES.md` has the full credits.

Claude Code reads only the last `--append-system-prompt-file` it is given, so the chosen prompts are merged into one file in `~/.jazari/launch/`, written when the command is copied and named after its role, its prompts and a hash of its text, such as `lead-jazari+coordination+output-hygiene-8873230f.md`. Every file starts with "Working with jazari", once, also when a saved choice names it. A session's or lead's file whose command hasn't been copied for a week is removed (a conversation keeps the prompt it started with); a teammates' file is kept, since a resumed lead still points at it. `jazari build coordination` prints the stable `~/.jazari/coordination.md`.

The prompts are added to the session's system prompt, so they survive `/clear` and compaction. They apply to new conversations only: a resumed conversation keeps the system prompt it started with. The coordination rules add about 2k tokens to each request of those sessions.

Over SSH, `c` sends the command through your terminal (OSC 52, which kitty, WezTerm, Alacritty and iTerm2 with clipboard access allow; tmux needs `set-clipboard on`) and also shows it so you can copy it by hand. `jazari build rules` lists the prompts and `jazari build rules coordination output-hygiene` prints the command (`--team` for an agent team, `--path` for only the file's path to paste into a running session, `--format json` for scripts); `jazari build coordination` is short for `jazari build rules coordination`.

`b` on a session opens its repo's board, read-only and live: agents with their last-seen times, claims, decisions, messages, conflicts and handoff notes. Agents and their claims not seen for more than 2 hours are marked `[stale]`, and `needs-human` conflicts are tagged in yellow. A relation map at the top shows how the agents are linked: messages one sent another (or everyone), conflicts between them, and claims that cover the same file. jazari never edits the board; the sessions own it. To change output hygiene, save a copy (`e` in the picker, or `jazari build prompt copy`) and tick that instead.

### Prompts and skills per project

Each project can have its own set of prompts and skills. A project is the main checkout of a git
repo, so all its worktrees share one set. Outside git, the project is the folder itself. jazari
keeps the set in `~/.jazari/projects/<name>-<hash>.json`, never in the repo. A project without a
saved set uses the set that you ticked last in `c`.

```sh
jazari build project                       # the project of this folder, its set, and where the set comes from
jazari build project edit                  # choose the set in a picker and save it for the project
jazari build project add easy-english      # add a prompt or skill; a name that is not in your library is refused
jazari build project remove easy-english   # remove one
jazari build project clear                 # delete the project's set; the set from `c` applies again
jazari build project list                  # every project with a saved set
```

Every command takes `--path <folder>` to work on another project.

`jazari claude` starts Claude Code in the current folder with the project's set. "Working with
jazari" is always first. The first line that it prints names the set and where it comes from:

```sh
jazari claude                    # jazari: starting with jazari (always), coordination, easy-english (project shop)
jazari claude --pick             # choose the set for this start; the last step can save it for the project
jazari claude -- --model opus    # everything after `--` goes to claude unchanged
jazari claude -- --resume <id>   # a resumed session keeps its id
```

jazari installs the ticked skills where Claude Code loads them, as `c` does, and checks that the session loads
each one before the steps that the skill lists (see "When a skill must be loaded" under "Skills"). A saved name can be missing
from your library. Then jazari leaves it out with one warning line, and Claude Code still starts. jazari sets
`--session-id` and `--append-system-prompt-file` itself, so it refuses them after `--`. On Windows,
jazari waits for Claude Code and exits with its exit code.

For an agent team, `jazari claude --team` starts the lead. The teammates read their own set:
`jazari build project edit --teammates` saves it for the project, and `--teammates a,b` sets it
for one start. Without a saved teammates' set, the teammates get the lead's set without
coordination, as with `c`.

A handoff (`jazari build handoff`) starts the new session with the old session's set plus the
project's set.

`c` still copies a launch command, or only the path of the prompts' file. You paste that path into
a session that is already running. The picker works with the project of the selected session's
folder:

- When that project has a saved set, the picker ticks it at the start, in every mode. So `c`,
  `enter`, `3`, `enter` copies the path of the project's set for a running session.
- `s` saves the ticked prompts and skills as the project's set. The teammates' set stays as it is.
- A copy from a project's saved set does not change the defaults of other folders.

The session details (`enter`) show a "started" line with the set that jazari started the session
with. For a session that jazari did not start, that line shows the project's saved set. It is
marked "project set of <name>, not confirmed".

### Badges and sharing

`p` shows your rank and four achievements, each with its level in words and how far it is to the
next, beside a drawing of your badge and the post to share (see below). The rank counts every token, cache reads included, so it
matches the header's all-time figure.

| Rank | All-time tokens | Badge |
|---|---|---|
| Novice | 0 | carved sandstone |
| Apprentice | 1B | carved cedar |
| Practitioner | 10B | bronze, Moorish tilework |
| Specialist | 40B | silver, Moorish tilework |
| Expert | 100B | gold, Moorish tilework |
| Master | 200B | gold, Persian tilework |
| Grandmaster | 400B | jewelled gold, Persian tilework |

The ladder is paced for years, not weeks: at about 8B tokens a month, a heavy daily user reaches
Practitioner within weeks, Specialist in about five months, Expert in about a year, Master in about
two and Grandmaster in about four. Gold achievements are long-term goals too.

| Achievement | Bronze | Silver | Gold |
|---|---|---|---|
| Longest streak (days in a row with usage) | 14 | 60 | 180 |
| Distinct skills | 25 | 75 | 150 |
| Subagents run | 1,000 | 10,000 | 50,000 |
| Busiest day (tokens) | 2B | 5B | 10B |

jazari keeps the best value each one ever reached, so retention pruning or an import never takes a
badge away. When a rank or level rises, the footer says so once (Esc dismisses it). `jazari watch badges`
prints the same (`--format json` or `csv` for scripts).

In the share view, `s` saves the badges as an image, `Downloads/jazari-badge-YYYY-MM-DD.png`, and
shows it in your file manager. `jazari watch badges --png [PATH]` saves it from the command line.
The image is drawn from the view itself (same art, colours and text), so it looks the same in any
terminal.

`p` also prepares a LinkedIn post: a line about today's work drafted by Claude Code, then today's,
the last 7 and 30 days', the daily average and all-time tokens, and your rank. You see the whole
post beside your badges first: `enter` shares it to LinkedIn, `c` copies the whole post (and works
again on the Done screen), `s` saves the badge image, `e` edits the line, `E` opens the whole post
in `$VISUAL`/`$EDITOR`, `r` drafts a new line, `v` shows the next of three variants of the line, and
`q`/`esc` cancels without writing or opening anything. Each variant names the features you worked
on that day (your busiest session titles, with project names taken out), and lines you shared or
copied in the last 10 days are kept in `~/.jazari/share/posts.jsonl` so new drafts don't repeat
them. Confirming:

1. saves a 1200×627 card with your badge, rank, stats, achievements and `git config user.name` to
   `Downloads/jazari-YYYY-MM-DD.png` (or `~/.jazari/cards/`); sharing again the same day
   replaces it,
2. copies the post to your clipboard,
3. opens LinkedIn's post composer with the text filled in,
4. shows the card in your file manager, so you can attach it.

LinkedIn's prefill link is undocumented, so if the composer opens empty, paste the post; a post
whose link would be too long opens the plain feed instead. Over SSH or without a display, steps 3
and 4 are skipped and the link and the card's path are shown.

**What leaves your machine.** Only the drafting does, and only through your own Claude Code login:
one `claude -p` call (Haiku, no tools, no hooks, CLAUDE.md, plugins or MCP, and no transcript, so it
doesn't appear as a session) gets today's session titles, the skills and subagent types you used
with their counts, and the token figures. Every project and folder name from today's sessions is
removed from them first, including the folders above a project outside your home folder (system
folders such as `/srv`, `/opt` or `/Volumes` aside), and project and folder fields are never sent. If the reply still names one,
jazari uses a template line instead and says why. A client or company named only inside a session
title, and not in any project or folder name, is **not** removed: read the line in the preview
before you confirm. Without Claude Code, or if drafting fails or takes over a minute, the post uses
a template line built from the stats, with a note saying so.

```sh
jazari watch share --print               # print the post and write the card; opens nothing
jazari watch share --print --no-ai --out card.png
```

## How it works

- **Data** lives in `~/.jazari` (`%USERPROFILE%\.jazari` on Windows; `JAZARI_HOME` moves it). The
  settings, usage history, prompts and launch files are at the top, and Claude Code's own files
  (the event log, status line reports) are in `claude/`. Only the hooks, the `jazari-usage` skill
  and the status line live in `~/.claude`. The build part's files (its task database, the founder
  profile, product repos and work folders) are in `build/`.

- **Status** comes from [Claude Code hooks](https://code.claude.com/docs/en/hooks). Each event runs
  `jazari hook` (async, a few ms), which appends a trimmed line to `~/.jazari/claude/events.jsonl`.

  | Status | Events |
  |---|---|
  | Approve | `PermissionRequest`, `Notification[permission_prompt]` (except for questions) |
  | Question | `AskUserQuestion` tool (including its permission request), `Elicitation`, `Notification[elicitation_dialog]` |
  | Active | `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `SubagentStart`, `PreCompact`; or a background shell Claude started since the session last launched or resumed is still running |
  | Idle | `Stop`, `Notification[idle_prompt]`; or the transcript shows the turn ended with no `Stop` (Esc on a prompt, or an interrupted turn) |
  | Error | `StopFailure` |
  | Ended | `SessionEnd`, or the session's Claude Code process is gone (every hook event records its pid) |

- **Tokens** are read from each session's transcript (`message.usage`, deduped by message id),
  including subagent transcripts under `<session>/subagents/`. Hooks don't carry usage data.
- **Per-skill tokens (≈)** are approximate: after a skill is invoked (Skill tool or a typed
  `/skill`), each assistant turn is charged to it until the next user prompt or the next skill.

### Usage history

`u` opens the Usage view: totals for the period on top (tokens, sessions, average per day, busiest
day, a daily chart, and your all-time total), days on the left, and the selected day's sessions and
skills ranked by tokens on the right. `p` / `P` switch the period (the last 7 days, or everything
kept; with a longer retention also 30, 90 and 365 days). `tab` switches pane, and `enter` on a
session shows its per-day totals and every skill run. "Total" aggregates the whole period.

The history is a SQLite database at `~/.jazari/usage.db`, indexed from Claude Code
transcripts (`~/.claude/projects`). It includes sessions from before jazari was installed.
Tokens are bucketed by the local day each API call happened, so long sessions split across days.

Session details (sessions, per-agent days, skill runs) are kept for the **last 30 days** by
default; `jazari watch retention` changes that. Rows stay even after Claude Code deletes their
transcripts (it does after `cleanupPeriodDays`, 30 days by default). Each session is indexed when it ends (the `SessionEnd` hook starts a background
`jazari watch sync`), so it is recorded even if the dashboard isn't open. The dashboard also re-indexes
every minute while open, and `jazari watch sync` / `report` / `sql` / `total` index on demand (only
changed files are re-read).

Retention never touches the token counter: every session's tokens per agent and day are kept
for good, so the header's today and all-time figures, `report --by day` and the Usage view's daily
chart reach back past the retention window. `jazari watch total` prints the all-time total, ready to
share, with today, the last 7 and 30 days and their daily averages:

```sh
jazari watch total                # Claude Code tokens since Sep 21, 2026: 133,533,863 (133.5M) + breakdown
jazari watch total --format json  # also a `periods` list: today, 7d, 30d, all
jazari watch retention            # show how many days of details are kept
jazari watch retention 90         # keep 90 days; older details are deleted on the next sync
jazari watch retention forever
```

The all-time total starts from the oldest day jazari indexed, so usage that was already gone from
Claude Code's transcripts when jazari first ran isn't included. Days pruned by versions before 0.4
survive only as one sum, so they count toward all time but have no daily rows.

### Export and import

```sh
jazari watch export                     # writes jazari-export-YYYY-MM-DD.json in the current directory
jazari watch export ~/jazari-backup.json
jazari watch import ~/jazari-backup.json
jazari watch import --restore ~/jazari-backup.json   # this machine's own earlier data, after a reinstall
```

The export holds the token counter, the kept history and your settings. `import` merges it into
this machine's data and prints what it added: days and sessions already present keep the larger
count, so importing the same file twice, or importing a machine's own export back, never double
counts. Settings from the file fill only those not set here.

Use `--restore` when the file came from this same machine (a reinstall, or a new data folder) and
Claude Code's old transcripts are still on disk. Days that a pre-0.4 version had pruned into one
sum are then kept out of the day counter here, so they aren't counted twice. Without it, an
import never removes this machine's own days.

```sh
jazari watch report --by skill --days 7          # skills by ≈tokens this week
jazari watch report --by session --date 2026-10-04
jazari watch report --by day --format json       # also: project, model, agent; csv
jazari watch sql "SELECT skill, SUM(total) FROM skill_runs GROUP BY skill" --format json
jazari watch schema
jazari watch status                              # live: status, activity, context left, usage limits
jazari watch status --format json --all          # include ended sessions
jazari watch system --format json                # disk, memory, CPU: room for heavy work?
```

**For Claude:** `jazari install` adds a personal `jazari-usage` skill
(`~/.claude/skills/jazari-usage/SKILL.md`). Ask any Claude Code session things like "which
skills used the most tokens this week?" or "how much context is left in my other sessions?" and
it will use `jazari watch report` / `jazari watch sql` / `jazari watch status`. Before a large build, image pull or
install, it checks `jazari watch system`. `jazari watch sql` accepts only read-only
statements.

### Known limitations

- `/btw` side questions and `!` shell commands fire no hook and leave nothing in the transcript, so
  they don't change a session's status.

- After you approve a permission prompt, the row stays on APPROVE until the tool finishes
  (Claude Code fires no hook on approval).
- Sessions started before `jazari install` show up only after they are restarted.
- The event log rotates at 20 MB (`events.1.jsonl` keeps the previous one).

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
4. A check that every relative link in the Markdown files points to a file that exists
   (`team/check_links.py`), and its test (`team/test_check_links.sh`).

## Releasing

Releases are built by [`dist`](https://opensource.axo.dev/cargo-dist/) in
`.github/workflows/release.yml` for macOS (arm64, x64), Linux (arm64, x64) and Windows (x64).
Bump `version` in `Cargo.toml`, rename `## Unreleased` in `CHANGELOG.md` to `## X.Y.Z - date`
(dist puts that section in the release notes, and `jazari update` shows it as "What's new"),
commit, then:

```sh
git tag v1.0.0 && git push origin v1.0.0
```

After changing `dist-workspace.toml`, run `dist generate` to refresh the workflow.
