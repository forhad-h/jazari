# Guards, disk and safety

What jazari watches on your machine and what it does to protect it.

## Handoff warning and `jazari build handoff`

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

## Disk guard and system meters

A full disk can hang the machine: swap can't grow and Claude Code can't write its transcript.
`install` registers `jazari guard --hook` as a synchronous `PreToolUse` and `UserPromptSubmit` hook
(about 7 ms), so every tool call of every running session checks free space first, whether or not
the dashboard is open. It measures the volume that holds your home folder and the session's folder,
and counts only space a process can write (not APFS purgeable space). The System panel and
`jazari watch system` show free space the way Finder does, purgeable space included.

| Level | Default | What happens |
|---|---|---|
| notice | 80% full or under 30 GB free | shown in the meters |
| warning | 90% or 15 GB | Claude is told once to finish the step, start no large builds, pulls or installs, and write a handoff |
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

## Background disk watcher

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

## Memory and CPU guard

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

## Free memory by closing apps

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

## Disk cleanup

`D` in the dashboard (or `jazari watch clean`) lists what can be removed, measured on disk, in three tiers.
jazari already knows which projects have live sessions and when each was last active, so "idle"
comes from that rather than file times, which installs and git keep refreshing.

| Tier | What | How it is removed |
|---|---|---|
| **A** rebuilt automatically, no data | npm, npx, Yarn, pip, uv, Go, Gradle and Cargo caches, Homebrew downloads, Xcode DerivedData, Docker build cache; `.next`, `.turbo`, `.parcel-cache` and Cargo `target/` in projects with no session for a day | on its own once the disk reaches the warning level (and at critical even with auto-clean off), at most every 30 minutes, then one notification saying what was freed |
| **B** rebuilt, but slow to get back | `node_modules` in projects idle 14 days, Docker images no container uses, pnpm store, Maven repository, Claude Code worktrees whose branch is merged and clean | after one confirmation |
| **C** holds data | backup copies next to their original (`src.bak-1119`, `app-backup`, `site_old`), Docker volumes no container uses, each container stopped over 7 days (its own files can hold data); worktrees with changes or unmerged commits are listed but never removed | one at a time from `D`, after a confirmation that says it can't be brought back |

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
```

At the critical level the guard still lets plain `jazari watch disk`, `jazari watch system` and `jazari watch clean`
commands through, so a session can check and free space.

## Command check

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

## Safety net for jazari's own actions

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
