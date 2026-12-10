# Guards, disk and safety

What jazari watches on your machine and what it does to protect it.

## Handoff warning and `jazari handoff`

When a session's context passes **80%** of the auto-compact point, jazari tells Claude once that
the context is nearly full. It asks Claude to hand off. Claude writes a handoff prompt that a
fresh session can start from. The prompt has the goal, what is done and what is left. It also has decisions,
files changed, dead ends, and how to check the work. Claude passes it to `jazari handoff`.
`install` registers this as a synchronous hook (`jazari watch context --hook`, a few ms) on
`UserPromptSubmit` and `PostToolUse`. So the note also reaches a long turn between tool calls. The
warning comes back after a compact or `/clear` brings the context under the threshold.

At **90%**, the handoff is required. The guard hook (`jazari guard --hook`) refuses every tool
call except these:

- Tools that read and search files (Read, Grep, Glob and similar tools).
- `git status`, `git diff` and `git log`.
- `jazari watch context`, `usage-guard`, `status`, `system` and `say`.
- Messages, which spend no tokens: `jazari watch tell|say`, and `jazari build answer`,
  `approve`, `deny`, `cancel`, `pause` and `messages`. Text in quotes
  can be anything, but the command can hold no other shell syntax. The command check still asks
  you where it would at other times, and an approval still needs your own step.
- The handoff itself: `jazari handoff <<'EOF'`, with the delimiter in quotes. `--open` is allowed with it.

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

Inside Claude Code, `jazari watch context` finds its own session. That works in a Bash tool call or
a hook. Elsewhere, pass `--session`.

## Usage limit guard

Claude's 5-hour and 7-day usage limits belong to the whole account, so all sessions use the same
limits. The guard hook (`jazari guard --hook`) reads the usage figures that the status lines of
all sessions reported. A session that draws its status line again shows the figures from its own
last reply. So each status report also keeps a short history: the figures that the session showed
in the last 20 minutes, and the time when each figure was first shown. This time is when the
figure was taken.

For each kind of window, the figure that was taken last names the current window by its reset
time. Usage in one window only grows until the reset. So the guard takes the highest figure among
the figures with that reset time. A report that shows old figures again can be lower than a
figure that another session reported earlier, and it does not change the result.

The guard trusts a reading only in these cases:

- The reading is at most 15 minutes old. An older reading might come from before you switched to
  another Claude account.
- The reset time of the window has not passed. After the reset, the old figure no longer counts.

With no trusted reading, the guard does nothing. Each status line report names the account that
was signed in when it was written. After `/login`, reports from another Claude account do not
count, so the old account's usage does not hold the new account. A report with no account name
(from an older jazari, or from jazari's own runs) still counts. The guard also combines readings
only when their reset times are less than 1 minute apart. After you switch accounts, the next
status line report of any session replaces the old figures.

At **90%** of either window, each session gets a note from jazari once. The note says that the
session keeps working on its task. It does not stop and it does not write a handoff because of the
limit. If the limit stops the session later, jazari wakes it after the reset, and it continues in
the same session. A session gets the note again only for a new window, or after the usage dropped
below the level.

A handoff is useful only for a session that could not do much more work after the reset. So the
note asks for a handoff only when both of these are true:

- The session's own context has **200,000 tokens** left or fewer before the auto-compact point.
- Heavy work is left. The session decides this itself.

Then the session writes a handoff with `jazari handoff`. Its last message says
that the work waits for the usage reset. This command saves the handoff and prints the
`jazari resume <id>` command. After the reset, jazari starts a fresh session from
the handoff. When only small steps are left, the session finishes them in place.
`jazari watch usage-guard --handoff-left <tokens>` changes the 200,000 tokens.

At **98%** (the block level), jazari refuses only heavy work. So a session can finish the step that
it is on, and it does not stop with the work half done. Heavy work is:

- builds and test runs: `cargo build|test|check|clippy|run`, `npm|pnpm|yarn|bun build|test`,
  `make`, `gradle`, `mvn`, `go build|test`, `pytest`, `jest`, `vitest`, `tsc` and similar
- package installs: `npm install`, `pip install`, `cargo install`, `brew install` and similar
- containers: `docker build|pull|run|compose`
- `claude` runs, new subagents and teammates (the Agent tool), and web research (WebSearch,
  WebFetch)
- every Bash call that runs in the background

Every other call is a small step and still runs: reading, searching, editing files, git and short
shell commands. An unknown command counts as a small step. Text in quotes and in here-documents
does not count, so `git commit -m "make the tests pass"` is a small step. The refusal names the
window and its reset time. It says that small steps can go on. If the rest of the work needs the
refused call, the session stops and says that the work waits for the usage reset. jazari wakes it
after the reset. A session whose context is nearly full writes a handoff before it stops.

When only the **handoff reserve** is left, jazari refuses every tool call except the ones that the
context block allows. These are reading, searching, `git status|diff|log`, jazari's own read
commands, messages and the handoff. By default the reserve is 1 point of the window. The guard adds the
points that the account uses in 3 minutes at the current rate. The guard measures the rate from
the figures of the last 10 minutes of the window. For example, at 0.1 points a minute the reserve
starts at 98.7%. At 1 point a minute it starts at once at the block level. When the guard cannot
measure the rate, the reserve starts at 99%. For example, the rate is unknown right after the
first reading of a window. The reserve never starts before the block level.

The reserve keeps the last part of the window for sessions that must write a handoff. The refusal
in the reserve names the window and its reset time, and it asks the session to stop now. A session
with enough context stops without a handoff, and jazari wakes it after the reset. A session whose
context is nearly full writes its handoff first. Subagents are refused in both stages,
because they use the same account. At the block level, a subagent is told to finish with small
steps and report to the main agent. In the reserve, it is told to stop at once. The block never
applies after the window resets.

### A reset on claude.ai

On claude.ai, Settings > Usage can reset a limit at once ("Limit resets"). After such a reset, the
usage is near 0% before the reset time. Usage in one window only grows until its reset. So the
guard counts a reset when a figure is at least 20 points lower than the highest figure, and the
lower figure was taken after the highest one. From then on, only the figures taken after the
reset count. The lower figure can come from any session, or from jazari's own runs. So the block
ends at the first status report after the reset. jazari's build work reads the same figures, so a
reset also lets its tasks start again (see [build.md](build.md)).

A report that only shows old figures again cannot end the block. Its figures keep the time when
they were first taken. Some reports were written by a jazari version without the history. These
reports cannot end the block either, because they do not say when their figures were taken.

### jazari's own Claude runs

jazari also runs `claude -p` itself. Examples are the Help chat, the help eval, share drafts, the
clean judge and prompt drafts. These runs use the same account as your sessions, but they show no
status line. So each run saves the usage that it reports. The guard reads this usage like a
status line report. At the block level, none of these runs starts. Then
the place that asked for the run says that the usage limit is near.

The help eval (`jazari help --eval`) tests the Help chat with many questions inside one command.
No hook can stop a command while it runs, so the eval checks the guard before each question. When
a window reaches the warning level, the eval starts no new question. It saves the cases that ran
and exits with an error that names the window. With `JAZARI_HOME` set, the eval reads the levels
and the usage in that folder.

```sh
jazari watch usage-guard              # the usage, the rate, when each window resets, and the levels
jazari watch usage-guard --format json
jazari watch usage-guard --warn 85    # warn at 85% instead of 90%
jazari watch usage-guard --block 95   # refuse heavy work at 95% instead of 98%
jazari watch usage-guard --block off  # never refuse tool calls; only warn
jazari watch usage-guard --reserve 3  # keep 3 points instead of 1 for the handoff
jazari watch usage-guard --handoff-left 150000  # ask for a handoff only with 150,000 tokens of context left or fewer
```

The table output says which stage is on now. The JSON output has `stage` (`open`,
`no_heavy_work` or `handoff_only`), `reserve_points`, `handoff_left_tokens`, and `pct_per_min` for
each window (`null` when the rate is unknown). In settings.json the handoff level is the key
`usage_handoff_left`.

A session that runs `usage-guard` with any option other than `--format` is asked for your yes first. In the Settings view, a
later level or `off` asks for Touch ID or your password, while the Touch ID check is on (see "Touch
ID" in [watch.md](watch.md)).

### Going on after the reset

A session that stopped at the usage limit continues by itself after the reset. jazari counts a
session as stopped at the limit only in this case: its turn ended, and it waits at its prompt.
Before that, a cause from this table happened:

| Cause | When it counts |
|---|---|
| `limit` | The real usage limit ended the turn. Claude Code runs the `StopFailure` hook with the error `rate_limit`, and a window is at the warning level or above. |
| `reserve` | The block refused a tool call of the main agent in the handoff reserve. |
| `hold` | The block refused a heavy call of the main agent, and then the turn ended. The work needed the call, so the session waits for the reset. |
| `note` | The main agent got the note, and then the turn ended. The last reply mentions the usage limit, the reset or a handoff. A handoff that the session saved after the note counts too. |

A session that got the note and then finished its work does not count. jazari does not wake it.
Each stop is a `JazariUsageStop` line in the hook log, with its `cause`.

The background watcher (`jazari guard`) checks these sessions every 20 seconds. The first
`SessionStart` hook starts the watcher, and every Stop hook starts it again if it is not running.
It runs while any session runs. A session that waits at its prompt is still running, so the watcher
runs while the dashboard is closed too. When the watcher starts, it reads the whole hook log. So it
also finds a stop whose reset passed while no watcher ran. It skips a session that has ended since
then, and a stop that the log shows as already handled. The watcher
tells a session to go on when all of these are true:

- The window that stopped the session has reset, at least 1 minute ago. A reset on claude.ai
  counts at once: the newest usage figure was taken after the stop, and the same kind of window
  is at least 20 points under the warning level.
- In the newest usage reading, every other window is under the warning level. When the warning is
  off, the block level counts. A window whose reset time has passed counts as reset. So if the
  7-day window is also near its limit, the session waits for that reset too.
- The session still waits at its prompt. Claude Code's own list of sessions must say `idle`.

As soon as a session waits at its prompt, jazari chooses what it will do after the reset:

| The session | After the reset |
|---|---|
| Its context is nearly full, and it saved a handoff for this stop | jazari starts a fresh session from the handoff, as `jazari resume <id>` does. The old session ends when "Handoff ends old session" is on. |
| Its context is nearly full, and it saved no handoff | The session continues. Its note asks it to write a handoff first. |
| Any other case | The session continues in the same session. A saved handoff stays as a fallback. |

The context is nearly full when it has 200,000 tokens or fewer left before the auto-compact
point. The same level decides when the usage note asks for a handoff, and
`jazari watch usage-guard --handoff-left <tokens>` changes it. When jazari cannot read the
context, the session continues in place. A handoff counts for the stop when the session saved it
at most 10 minutes before the stop, or later. The lead of an agent team always continues in the
same session. A fresh session would leave its teammates without a lead.

A fresh session can also start before the reset, on another saved Claude account. This happens
only when all of these are true:

- Automatic switching is on (`jazari build claude auto-switch on`).
- The account has "use" on, and its token is stored.
- Your own Claude Code sessions don't use the account.
- The account is not at a limit of its own.

The plan then says, for example, "starts a fresh session for api now on Work (context 87%) from
20261205-101010-abcd1234". The token goes only into the new session's environment. A session that
continues in place always waits for the reset, because its process stays on the account that hit
the limit.

The plan shows before it happens. The session list says, for example, "starts a fresh session
for api at 2:10pm (context 87%) from 20261205-101010-abcd1234" or "continues api at 2:10pm". The Build
view lists the same plans under the token lines. To cancel the plan for one session, press `C` on
the session in the session list, or run this command:

```sh
jazari watch usage-guard --cancel <session>   # the session id, or its first characters
```

After a cancel, the session waits at its prompt until you write to it.

The fresh session opens in a new terminal, in the same way as after `jazari handoff --open`. The
list of terminals is at the end of this section. If no terminal opens, jazari tells the old
session to continue instead.

To tell a session to go on, jazari sends it one short prompt through Claude Code's cross-session
socket: "jazari: the Claude usage limit has reset. Go on with your work from where you stopped."
The guard hook adds jazari's note to this prompt: "The usage limit has reset (5-hour window,
2:10pm). Go on with the work in this session, from where you stopped. You need no handoff for
this. If the work is already done, say so in one line and stop." The note is dropped if no tool
call or prompt takes it within 1 hour.

jazari sends one message per stop. If the session stops at the limit again, that is a new stop.
jazari does not resume a session in these cases:

- You typed a new prompt after the stop.
- You cancelled the plan (`C`, or `jazari watch usage-guard --cancel <session>`).
- You stopped the session with Esc, or from jazari (`x`, `X`, `jazari watch tell --stop`). Claude
  Code runs no hook for Esc, so the turn has no Stop, and the session does not count as waiting.
- The session ended, or you started it again with `claude --resume`.
- The session is a teammate of an agent team. Only the lead is told to go on, and the note asks
  it to tell its teammates.
- Claude Code's list of sessions has no idle entry with a socket for the session. Examples are a
  teammate that runs inside the process of its lead, and every session on Windows. Then jazari
  records that it could not wake the session, and you start it by hand.
- jazari is paused (`jazari watch pause`).

```sh
jazari watch usage-guard --resume off   # do nothing for any session after the reset
jazari watch usage-guard --resume on    # the default
```

The Settings view has the same switch: "Resume after the reset". In settings.json the key is
`usage_resume`. Each wake-up, fresh session and cancel is in the action log
(`jazari watch actions`).

To check by hand what jazari did for a session, read its lines in the hook log:

```sh
grep -E '"JazariUsage(Stop|Plan|Resumed)"' ~/.jazari/claude/events.jsonl | grep <session id>
```

- `JazariUsageStop`: the session stopped at the limit. `cause` says why: `limit`, `reserve`,
  `hold` or `note`.
- `JazariUsagePlan`: what jazari will do after the reset. `how` is `continue`, `handoff_first`
  or `fresh`.
- `JazariUsageResumed`: what jazari did. `outcome` is `sent` (woken in place), `fresh`,
  `teammate`, `unreachable` or `cancelled`.

The background watcher runs the code of the jazari binary that started it. After `jazari update`
it exits at its next check, and the next hook of any session starts it again from the new binary.

`jazari handoff` saves the prompt. `jazari handoff --open` also opens a new terminal that starts
`claude` with the prompt, in the folder of the session. It tries these options in order:

1. The terminal the session runs in. Inside tmux, a new tmux window opens. Otherwise a new tab or
   window opens. It opens in Warp (through a launch configuration), iTerm2, Terminal.app,
   Ghostty, WezTerm, kitty or Windows Terminal.
2. The system default. On macOS it is Terminal.app, and on Windows a new console window. On
   Linux, it is `x-terminal-emulator`, or GNOME Terminal, Konsole, Xfce Terminal or xterm.
3. A detached tmux session. jazari prints the `tmux attach` command.

```sh
jazari handoff <<'EOF'                # save the prompt on stdin (or --file handoff.md)
Goal: ...
EOF
jazari handoff --task 12              # record the builder task it comes from (`JAZARI_TASK` does the same)
jazari handoff --open                 # also open a new terminal that starts it
jazari handoff --open --terminal tmux # only this terminal (warp, iterm, terminal, ghostty, wezterm, kitty, windows-terminal, default)
jazari handoff --open --keep          # keep this session running (by default it ends 5 s after the new one opens)
jazari handoff --auto-close off       # keep the old session by default (`--close` ends it once)
jazari handoff --pick off             # never let the model add prompts or skills
jazari resume                         # start the newest handoff of this folder in this terminal
jazari resume <id>                    # start this handoff, in the folder it was written for
jazari resume --list                  # list the handoffs of this folder, newest first
jazari resume --all                   # choose among the handoffs of every folder
jazari resume <id> --no-pick          # start it with the old set and your defaults only
jazari resume <id> --account work     # start it on a saved Claude account (`jazari build claude tokens`)
```

Every handoff records where it came from: the session, the folder and, for a builder task, the
task number. `jazari resume` with no id starts the newest handoff that was written for the current
folder. When several fit, it shows the newest five and asks which one to start. Enter starts the
first. With no terminal to ask in, it names the choices and asks you to pass an id.

jazari finds the session of a handoff from the process tree, not from `CLAUDE_CODE_SESSION_ID`. If that
variable names another session, `jazari handoff` saves nothing and says so. After a usage reset, jazari
starts a fresh session only from a handoff that the stopped session itself saved. A session can name
only itself with `--session`, in `jazari handoff` and in `jazari handoff close`. Your own terminal can
name any session.

`jazari resume <id> --account <token>` from a session asks you first. From anything other than your own terminal,
it starts only on the account that jazari would pick itself before a reset. That account needs
"Auto-switch tokens" on, and its own usage window and caps must allow work. At your own terminal,
any saved account with "use" on works.

In the dashboard or in `jazari ask`, "resume my last handoff" opens a new terminal that starts the
newest handoff of any folder. It works only at the computer.

`jazari build handoff` is the old name of `jazari handoff` and `jazari resume`. It still works for
one release. Unlike `jazari handoff`, it opens a terminal unless you pass `--no-launch`.

The new session starts with prompts and skills from your library:

1. The prompts and skills of the old session. jazari reads them from the name of the file that the
   old session was started with (`--append-system-prompt-file`). On Windows, this part is empty.
   It is also empty when jazari can't read the old session's command line.
2. Your ticked defaults (`jazari build rules`).
3. Up to 3 more that a small model picks for the next step in the handoff. The model is Haiku,
   through `claude -p`. The model sees each prompt's and skill's key, title and summary, never its
   text. It can only add keys from your library, and it never removes one. If it fails or takes
   longer than 20 seconds, the session starts with parts 1 and 2 only.

The new session's first reply lists the set, with the reason for each added key. The details view
of the session in the dashboard (`Enter`) shows it too. Each pick is in `jazari watch actions`.

Closing ends the old Claude Code process. Inside tmux, it closes the pane. In other terminals, the
tab stays open at its shell prompt. A session handed to a detached tmux session is never closed,
since the new one isn't on screen yet. `install` offers to install tmux when it is missing. It
uses Homebrew on macOS and the system package manager on Linux. tmux is the last fallback.

## Disk guard and system meters

A full disk can hang the machine. Swap can't grow, and Claude Code can't write its transcript.
`install` registers `jazari guard --hook` as a synchronous `PreToolUse` and `UserPromptSubmit` hook
(about 7 ms). So every tool call of every running session checks free space first, whether or not
the dashboard is open. The hook measures the volume that holds your home folder and the session's
folder. It counts only space a process can write, not APFS purgeable space. The System panel and
`jazari watch system` show free space the way Finder does, purgeable space included.

| Level | Default | What happens |
|---|---|---|
| notice | 80% full or under 30 GB free | shown in the meters |
| warning | 90% or 15 GB | jazari frees space on its own (see [Disk cleanup](#disk-cleanup)), and Claude is told once to go on but start no large pulls or installs. With auto-clean off, Claude is told to finish the step and write a handoff |
| critical | 95% or 8 GB | the next tool call is refused and the session stops, with its state saved. `claude --resume <id>` continues it once space is freed |
| emergency | 98% or 3 GB | the watcher deletes its ballast and interrupts running sessions (SIGINT) |

Each level starts at the percent or the free space, whichever comes first. So large disks aren't
left with 100 GB "full". A warning comes back only after usage drops 2 points under the level. A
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
meters. They are colored by how close each is to trouble. The panel also shows what jazari itself
uses. Swap turns yellow once it passes a quarter of RAM and red past half, however full its own bar
is. CPU shows its idle capacity in cores, such as `7.2 of 8 cores idle`. Once the load average
passes twice the core count, it takes that place in red, for example `load 35.7 · 3.6× cores`.
`jazari watch system` always shows the 1, 5 and 15 minute values.

## Background disk watcher

The first session's `SessionStart` hook starts `jazari guard`, a small background process. It
checks the same volumes every 20 seconds. So it also catches a disk filled between tool calls, with or without the dashboard. A build or an
image pull can fill a disk this way. Only one runs at a time
(`~/.jazari/claude/guard.pid`), and it exits once no session has run for 10 minutes. It needs no
launchd or systemd unit.

- **Desktop notification and sound** once per crossing of notice, warning, critical and emergency.
- **Cleanup** of rebuildable data from the warning level (see [Disk cleanup](#disk-cleanup)).
- **Emergency stop**: at the emergency level it sends SIGINT to each running session's Claude Code
  process, once per crossing. It never sends a kill. First it checks the process. It must still
  be Claude Code. The dashboard marks the session `halted`, and `claude --resume <id>` continues it.
  On Windows it only notifies.
- **Ballast** (off by default): `disk.ballast_gb` keeps a file of that size at `~/.jazari/ballast`.
  jazari writes it only while the disk stays under the warning level with it in place. At the
  emergency level, jazari deletes it first, so stopping sessions and cleaning up have room. It is
  written again once usage is back under warning.
- **Phone notification** (off by default): it starts from the warning level, once per crossing. It
  goes to an [ntfy](https://ntfy.sh) topic (`disk.ntfy`, the full topic URL) and/or a webhook
  (`disk.webhook`). The webhook gets a JSON POST of `level`, `used_pct`, `free_gb` and `text`.
  jazari sends it with `curl`. It carries only the level, percent full and GB free. It has no
  project names or paths.

```json
{ "disk": { "ballast_gb": 5, "ntfy": "https://ntfy.sh/<your-topic>", "webhook": "https://example.com/hook" } }
```

`jazari watch disk` shows whether the watcher is running, the ballast and which phone notifications are set.

## Memory and CPU guard

The same hook reads memory, swap and the load average before each tool call and prompt. So it
catches a machine that runs out of memory or is buried in work, before it stops responding.

| Level | Default | What happens |
|---|---|---|
| strained | 90% of memory used, or a load over twice the cores | each session is told once to pause builds, test runs, installs and containers |
| critical | 95% of memory used while swapping, or a load over four times the cores | heavy commands are refused with "run `jazari watch system --wait`, then try again". Examples are `cargo build`, `npm install`, `docker build`, `make` and `pytest`. Light work and the session go on |

`jazari watch system --wait` returns once memory and CPU have room again. It also returns after 110
seconds, which is under the Bash tool's two-minute limit. Then the session can wait again or carry
on with light work. The background watcher notifies you once each time the level rises. Change the
limits under `resources` in `~/.jazari/settings.json`. Set `"guard": false` there to only warn:

```json
{ "resources": { "memory_strained_pct": 85, "memory_critical_pct": 95, "load_strained_per_core": 2, "load_critical_per_core": 4 } }
```

## Free memory by closing apps

On macOS, jazari can close apps that the work does not need, such as a browser or a music app.
Nothing closes without your answer. Each close is a normal Quit request, the same as ⌘Q. So an
app with unsaved work asks you to save, and it stays open.

```sh
jazari watch focus                    # at the terminal: list the apps with their memory, and choose which to close
jazari watch focus --list             # only list them
jazari watch focus --telegram         # tell you on Telegram instead (a session that runs `jazari watch focus` always does)
jazari watch focus --auto on          # tell you on Telegram by itself when memory reaches the strained level (off by default)
jazari watch focus --keep "Spotify"   # never offer this app; --unkeep takes it off the list
jazari watch focus --reopen "Google Chrome"   # open an app again that jazari closed
```

In Telegram, the message lists the apps and their memory, and it has no buttons. An instruction
from Telegram acts only on jazari's sandbox work, and closing an app acts on your computer. So you
close apps at the computer, with `jazari watch focus`. jazari sends this message at most once in
60 minutes. The Telegram bridge must run (`jazari build bridge`), because it sends the message.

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

## Disk cleanup

`D` in the dashboard (or `jazari watch clean`) lists what can be removed, measured on disk, in three
tiers. jazari already knows which projects have live sessions and when each was last active. So
"idle" comes from that, not from file times, which installs and git keep refreshing.

| Tier | What | How it is removed |
|---|---|---|
| **A** rebuilt automatically, no data | npm, npx, Yarn, pip, uv, Go, Gradle, Bun, Deno, CocoaPods, Swift, Composer, conda, pre-commit, node-gyp, TypeScript, Electron, sccache and act caches, Cargo crates and git checkouts, Homebrew downloads, Xcode DerivedData, simulator caches, Docker build cache. Also `.next`, `.turbo`, `.parcel-cache`, Cargo `target/` and any folder with a standard `CACHEDIR.TAG` file, such as a shared Cargo target folder, in projects and in their worktrees with no session for a day. Also Rust's incremental cache (`target/debug/incremental`) in a project that had a session in the last day | on its own once the disk reaches the warning level. At critical it runs even with auto-clean off. It runs at most every 30 minutes, then sends one notification saying what was freed |
| **B** rebuilt, but slow to get back | `node_modules` in projects idle 14 days, or 7 days when a lockfile is next to it, Docker images no container uses, pnpm store, Maven repository, Puppeteer browsers, Gradle wrapper versions and NuGet packages. Also Xcode device symbols for older OS versions (the newest stays), Hugging Face models that nothing changed for 30 days, Claude Code worktrees whose branch is merged and clean, and old Claude Code versions. Also build output in a project that had a session in the last day, including a project where a session runs now | on its own after tier A, while the disk is still at the warning level. It removes the largest first, one at a time, until the disk is below the warning level. With auto-clean tier B off, after one confirmation |
| **C** holds data | backup copies next to their original (`src.bak-1119`, `app-backup`, `site_old`) and Docker volumes no container uses. Also each container stopped over 7 days, because its own files can hold data. Also simulators whose iOS version is no longer installed (`xcrun simctl delete unavailable`) and Ollama models, because a model made with `ollama create` can't be downloaded again. Worktrees with changes or unmerged commits are listed but never removed. Their build output is listed apart, in tier A or B | only from `D`, never from `--run`. You tick the items, and one confirmation for the ticked items says how many of them can't be brought back. jazari then removes them one at a time and checks each one again right before it deletes it |

Build output (in tier A or tier B) is never removed while a build uses it. A build uses a build
folder in these cases:

- A build tool runs in the project or in the build folder. A build tool in a folder that holds
  the project counts too, for example in the root of a monorepo. The home folder doesn't count.
  A build in the main folder of a repository doesn't count for its worktrees. The build tools for a Rust build folder are `cargo`, `rustc`,
  `rust-analyzer`, Clippy and `rustdoc`. For `.next`, `.turbo` and `.parcel-cache` they are
  `npm`, `pnpm`, `yarn`, `bun`, `deno`, `next`, `vite`, `tsc`, `turbo`, `parcel` and other
  bundlers. `node` alone doesn't count, because MCP servers and language servers also run as
  `node`. jazari counts `node` only when the script that it runs is one of these tools. With
  `npx` or `npm`, the package that they start decides. Dev servers and watch modes count too:
  `next dev`, `vite`, `nuxt dev`, `webpack serve`, `tsc --watch` and `cargo watch`.
- Something wrote to the build folder in the last 10 minutes. A build writes to its folder
  all the time while it compiles. The 10 minutes cover a long link step, and the short time
  between two builds.

A Claude Code session that only works in the project doesn't keep its build output. jazari
frees a Rust build folder with `cargo clean --manifest-path <project>/Cargo.toml --target-dir
<folder>`, so a shared folder such as `.claude/team-target` is cleaned the same way. Without
cargo, or when `cargo clean` fails, jazari deletes the folder itself. The incremental cache
alone is deleted as a folder. `node_modules` and Python virtual environments are dependencies,
not build output: a session in the project still keeps them.

A fourth group, **Report only**, lists two kinds of space:

- Space that belongs to an app or tool: Claude desktop's VM image, Claude Code transcripts, iOS
  simulators, Xcode archives, Docker Desktop's disk image, the Trash, Node versions from nvm,
  Rust toolchains, LM Studio models and Time Machine local snapshots. Also Hugging Face downloads
  that several models share, and the largest app caches. Examples of these caches are Google,
  ms-playwright and an app's `ShipIt` update cache.
- What jazari keeps for now: build output that a build uses, dependencies and worktrees of a
  project where a session runs or ran recently, and models that were used in the last 30 days. jazari never deletes these items. Select one
and press `enter` to see a short guide in a box under the list:

- **safe?** yes, yes with a condition (for example "with the app quit"), or no.
- **if deleted:** what comes back on its own and what is lost.
- **how:** the exact way to free it yourself, all of it or by date. Examples:
  `cleanupPeriodDays` in `~/.claude/settings.json` or a `find ... -mtime +30 -delete` command for
  transcripts, and `nvm uninstall <version>` after you check `.nvmrc` and `engines` in your projects.

`jazari watch clean` prints the same three lines under each report-only item, and
`--format json` gives them as `safe`, `effect` and `how`.

### Where the space is

`jazari watch clean` and the dashboard's cleanup view (`D`) start with one line about the whole
disk:

```text
Used 225.5 GB · found by jazari 136.4 GB · not explained 89.1 GB (18.7 GB in the home folder, 70.4 GB outside it)
```

"Found by jazari" is the total of all items in the plan. The last group, **Not explained**, is
the space map. It lists the largest folders in the home folder that no item covers, from 1 GB.
Each byte is counted once: a folder that is listed inside another folder is taken out of the
outer one. The rest of the home folder is one line, "smaller folders and files". The space
outside the home folder belongs to macOS, apps and local snapshots.

To make the space map, jazari measures the whole home folder. This takes up to 2 minutes, so
jazari keeps the result for 6 hours and measures again after a cleanup. If the time runs out,
the map says that part of the home folder is missing. Only `jazari watch clean`, its
`--format json` and the cleanup view make the space map. The daily scan and the automatic
cleanup never make it.

The cleanup view lists only what can be freed, so it doesn't show the space map; `jazari watch
clean` does. The view still measures the home folder for the top line. The plan shows at once, and
the "not explained" split into the home folder and the rest follows when jazari has measured the
home folder. `/rescan` scans again and also measures the home folder again. While the home folder
is being measured, `/rescan` waits.
`--format json` gives the line as `summary`, the numbers as `used_bytes`, `found_bytes` and
`not_explained_bytes`, and the map as items with tier `unknown`.

`J` in the view (`jazari watch clean --judge`) asks Claude whether each tier C item can go. Claude
gets names, sizes, ages and top-level entry names. The home folder is written as `~`. Claude never
gets file contents. It answers keep, suggest or safe with a reason. The reason shows on the item
and in the confirmation. It only advises. jazari does the removing. The run is isolated like the
prompt writer: `--safe-mode`, no tools, no transcript. It tries Sonnet, then Opus, then your
default model. `models.clean_judge` in the settings changes the first.

What keeps it safe:

- Every removal is one of a fixed set of actions. These are: delete one of a fixed list of folder
  names, `docker builder|image prune`, `docker volume rm <name>`, `docker rm <id>`,
  `ollama rm <name>`, `xcrun simctl delete unavailable`, and `git worktree remove` without
  `--force`. A cache is deleted only at its own place in the home folder. No model writes a command that runs.
- Right before deleting, jazari checks each folder again:
  - It still exists.
  - It is a plain folder, not a link, and no link is in its path.
  - It is inside the home or temp folder and at least two levels down.
  - It isn't in `.git`, `.ssh` or `.env*`.
  - For build output: no build uses it, which jazari checks again with a new list of the
    running processes. For dependencies: no session runs in its project.
  - The tool that uses a cache isn't running (Xcode for device symbols, Python for models).
  - No process works in a worktree whose dependencies are deleted.

  Build output removed on its own must be ignored by git or marked by Cargo. A backup is removed
  only while the folder it copies still exists.
- Folders are deleted outright with Rust's standard library, never `rm -rf` through a shell.
  Moving them to the Trash frees nothing.
- In `D` you can tick several items and remove them after one confirmation. The confirmation
  gives the number and size of the items in each tier, and says how many items may hold data.
  jazari still removes the items one at a time, with the same checks for each item. If an item is
  kept or fails, the view reports it with the reason and does not try it again.
- The quick cleanup (`F` in `D`, or `jazari watch clean --quick`) removes every tier A and tier B
  item in one step, without a question. These are the same items that automatic cleanup removes on
  its own. It never includes tier C, report-only items or the folders that no item explains. Each
  item still goes through the same checks right before it is deleted. The quick cleanup also takes
  the same cleanup lock and is recorded in the same way. A Claude session must get the user's yes
  before it runs `--quick`. The Telegram bridge can't run it.
- Each action is recorded in the `cleanups` table of the usage history, with the bytes it freed.
  `D` and `jazari watch clean` show the total for the last 30 days. Docker Desktop's disk image may
  give space back only after Docker restarts.

```sh
jazari watch clean                     # the plan, by tier, with sizes and ids
jazari watch clean --format json       # the same for a session (`claude` holds Claude's advice)
jazari watch clean --tier-a            # remove every tier A item now
jazari watch clean --quick             # remove every tier A and tier B item now
jazari watch clean --run npm-cache ~/Projects/web/node_modules   # tier A or B items by id
jazari watch clean --judge             # ask Claude about the tier C items
jazari watch clean --auto-clean off    # don't clean tier A on its own at the warning level
jazari watch clean --auto-clean-tier-b off   # don't go on to tier B on its own
jazari watch clean --auto-from notice  # start automatic cleanup at the notice level
```

Automatic cleanup starts at the warning level by default. With `--auto-from notice`, or the
"Auto-clean starts at" row in the settings view (`,`), it starts at the notice level (80% used or
30 GB free by default). It then also stops only after the disk is below the notice level. It still
removes only tiers A and B. The setting is `disk.auto_clean_from` (`warning` or `notice`). In the
settings view, the change to `notice` asks for Touch ID or your password, because jazari then
deletes files sooner on its own.

At the critical level, the guard still lets plain `jazari watch disk`, `jazari watch system` and
`jazari watch clean` commands through. So a session can check and free space.

## Command check

Claude Code runs the commands and code a model writes. The same `jazari guard --hook` checks each
tool call for well-known dangerous shapes before it runs. It either asks you in the permission
prompt or refuses the call. When it refuses, Claude is told why and not to retry.

Refused:

- Commands that delete the home folder, the filesystem root or a system folder: `rm -rf ~`, `rm -rf /*`,
  `rm -rf $HOME`, `find / -delete`.
- Commands that write onto a disk device or erase one: `dd of=/dev/disk2`, `diskutil eraseDisk`, `mkfs`.
- Reading secrets and sending data out in the same command. The secrets are `~/.ssh`, `~/.aws`,
  `~/.gnupg`, `.env` files, the keychain (`security find-generic-password`), and browser profiles
  and cookies. The sending tools are `curl`, `wget`, `nc`, `scp`/`rsync` to a host, or `/dev/tcp`.

Asked about:

- Commands that run downloads: `curl … | sh` (or `bash`, `python`, `node`), `bash <(curl …)`,
  `sh -c "$(curl …)"`. Also a command that downloads a file and runs it.
- Commands that decode and run hidden data: `base64 -d | sh`, `eval` of decoded data, `python -c` with
  `exec(b64decode(…))`, `node -e` with `eval(Buffer.from(…, 'base64'))`.
- Persistence: writing to `~/Library/LaunchAgents`, `/Library/LaunchDaemons`, `crontab`, shell
  startup files (`.zshrc`, `.bashrc`, `.bash_profile`, `.profile`) or `~/.ssh/authorized_keys`.
- Commands that weaken security: `spctl --master-disable`, `csrutil disable`, `chmod 777` on a system or home
  folder, and a password piped into `sudo -S`. Removing the quarantine mark is also asked about:
  `xattr -d com.apple.quarantine`.
- Remote shells: `nc -e`, `bash -i >& /dev/tcp/…`, `socat … EXEC:`.
- File writes (`Write`, `Edit`, `MultiEdit`) with the same execution shapes or persistence paths.
  Package install hooks that download, decode or `eval` count too. These are the `preinstall`,
  `install`, `postinstall` and `prepare` entries in `package.json`, `setup.py` and `build.rs`.
  Writing a file never gets more than a question.
- Package names one letter away from a popular package in `npm`/`pnpm`/`yarn`/`bun add`,
  `pip install`, `uv add` and `cargo add`. Examples are `reqeusts`, `expresss` and `lodahs`. The
  question shows the name you probably meant.

jazari logs each finding. `jazari watch risk` lists the recent ones.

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

- **OSV lookups** (`"osv": true`): jazari sends the names of packages being installed to
  `https://api.osv.dev` with `curl`. The limit is 1.2 seconds, and the lookups run side by side.
  jazari refuses a package that OSV lists as malicious. Its advisory id starts with `MAL-`. Nothing
  leaves the machine unless you turn this on.
- **Malware scanner** (`"scanner": "clamdscan"` or `"clamscan"`): a command can run or source a
  file that changed in the last 10 minutes. The file may be in the session's folder, `~/Downloads`
  or a temporary folder. Examples are `./install.sh`, `bash setup.sh` and `python file.py`. Then
  jazari hands that file alone to ClamAV. The limit is 1.5 seconds for all files, and no shell is
  used. jazari refuses a detection and names the signature. A timeout or error lets the
  call through. Set it up with `brew install clamav` and `freshclam`. Use `clamdscan` with the
  `clamd` daemon running. `clamscan` loads its signatures on every call and seldom finishes in
  time. Commercial engines have no free command-line scanner that jazari can call on macOS.
  Bitdefender is one example.

Limits: the patterns catch the common and the careless cases. Some things can get past them. Code written to
hide what it does can get past them. So can a script that fetches its payload later. So can a
command split across several tool calls. A refused command can also be reached another way. Claude Code's
`/sandbox` limits what commands can read, write and reach on the network. It is the stronger layer.
This check sits in front of it, not in place of it.

## Safety net for jazari's own actions

jazari changes things outside its own reports. It messages, stops, interrupts and ends sessions.
It removes caches, changes settings and updates itself. Every one of those goes through one gate:

- **Who asked** is recorded with each action. It can be you in the dashboard or a terminal. It can be a
  Claude Code session (by its id), the background watcher, or a hook. A message one session sends
  another reaches it marked as not from you. So Claude weighs it instead of following it.
- **A session asks you first.** Some jazari commands make the hook show Claude Code's permission
  prompt, with the reason. These are the commands that stop, interrupt or end a session. They also remove
  cleanup items with `--run`, change a guard or setting, pause jazari, update it, or uninstall it. Edits to
  jazari's data folder by a session ask too. Only the commands that the shell runs count. So a
  here-document body or a commit message that names `~/.jazari` does not ask. These run
  without asking: reading status,
  `say`, `tell` with a message, a handoff of its own session, `jazari watch clean --tier-a`,
  `jazari install` and any command with `--help` or `-h`.
- **Builder commands check their caller.** A `jazari build` command that changes the builder's
  work checks who runs it, in its own process. From a session it needs a link and your words, or
  your own Touch ID or code (see "Instructions from your Claude Code sessions" in
  [build.md](build.md)). This works in every permission mode, because the command itself asks,
  not Claude Code. The authenticator, PIN and Telegram control commands work only in your own
  terminal.
- **No question, no run.** In the `bypassPermissions` and `dontAsk` permission modes, Claude Code
  might run a call without showing you the question. So jazari refuses the build shell
  (`jazari build` with no command) from a session in these two modes. Run the command yourself in
  a terminal, or use the build shell or the dashboard.
- **Install and uninstall.** Earlier versions asked before a session ran `jazari install`, because it
  edits `~/.claude/settings.json`. That prompt is gone. `install` only adds or refreshes jazari's own
  hooks and keeps all other settings, and the prompt stopped autonomous work while it waited for you.
  `jazari uninstall` still asks, because it turns jazari's checks off.
- **No double run.** The same interrupt can't hit a session twice within 30 seconds. A second
  Ctrl-C quits Claude Code. The same end-session can't repeat within a minute, even from two
  dashboards.
- **Checked at the last moment.** Before an interrupt or end, the process must still be Claude
  Code and older than the session's run. `node` counts only when it runs Claude Code. Ending a
  session after a handoff reads its process from jazari's records, never from arguments. It closes
  a tmux pane only when the pane holds that session. A session can only end itself.
- **Limits on messages.** jazari drops control characters. It cuts a message at 2,000 characters.
  No more than 20 messages wait for one session.
- **No loops between sessions.** A session can send the same text to the same session only once
  per hour. One session can send at most 30 messages an hour. One session can get at most 10
  messages an hour from other sessions. When jazari reaches a limit, it stops messages to that
  session for an hour, and the dashboard marks the sender once. jazari finds the sender from the process tree,
  so a session can't pass as another one. Messages from you, in a terminal or the dashboard, have
  no such limit.
- **Transcripts are Claude Code's.** A session asks you before it writes Claude Code's transcripts
  (`~/.claude/projects`) or session files (`~/.claude/sessions`). jazari reads these files to check
  that you typed an instruction. A project's `memory` folder does not count, because sessions write
  their notes there. A command that only reads a transcript path, such as
  `T=~/.claude/projects/… cargo test`, does not ask, even when another part of it writes a file.
- **One cleanup at a time.** Cleanups from the dashboard, the command line and the automatic one
  share a lock.
- **`jazari watch pause`** (`--for 30m`, `2h`, `1d`) holds everything jazari does on its own.
  This covers interrupting sessions at the disk emergency, ending a session after a handoff,
  automatic cleanups and automatic updates. Warnings, the command check and what you ask for still work.
- **`JAZARI_DRY_RUN=1`** makes every action report what it would do and do nothing.
- **`jazari watch actions`** (`-n 50`, `--format json`) lists what jazari did, refused, held or
  dry-ran. It shows who asked and why. The list comes from `actions.jsonl` in jazari's data folder.

`jazari watch disk --guard off` now also stops the background watcher from interrupting sessions at
the emergency level, as it says. The watcher only warns.
