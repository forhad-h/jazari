# jazari watch: sessions, keys and windows

How to use the dashboard and the `jazari watch` commands. The [README](../README.md) lists the main keys.

## Commands and keys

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

Keys: `↑↓`/`jk` select · `enter` session details (with its subagents) · `o` read the session's last reply on the whole screen (`y` copies it, `t` sends the session a message) · `y` copy the session name in quotes and its id (`"fix login" (1234…)`) · `t` send the session a message (`ctrl+v` in the box pastes an image) · `x` stop it before its next tool call · `X` interrupt it now · `r` answer the session's permission prompt, question or plan, with an option or your own text (`e`); a question opens full screen with its tabs, option descriptions and previews (after `jazari watch answer --on`) · for a jazari team row (in the `jazari` group), `r` opens its oldest waiting question in the Build view and `x` stops the run that works now (see "jazari's teams in the session list") · `u` usage history · `B` Build view: products, tasks, what jazari's workers ask you, and a `/` command line for the build commands (see "Build view") · `,` settings: see every setting and change it (see "Settings view") · `D` disk cleanup (`enter` remove, `A` all tier A, `J` ask Claude, `o` auto-clean on/off, `r` rescan) · `p` badges and share to LinkedIn · `P` pin a status window on top of other apps (macOS) · `b` agent board · `c` copy a launch command with your choice of prompts and skills, for a session or an agent team, or only the prompts' file path to paste into a running session; the selected session's project set is ticked, and `s` saves the ticks as that project's set; write your own (`n` new prompt or skill, `e` edit, `d` delete, `v` versions, `u` undo a delete) · `n` write a new prompt from a rough idea · `a` show/hide ended sessions · `w` show/hide jazari's team rows · `m` alerts on/off · `s` cycle sort column (status → project → context → time → tokens) · `S` reverse sort · `?` all keys of the current view · `q` quit.
When the window is too narrow for every key hint, the footer ends with `? more`. `?` opens a box with every key of the current view and what each key does. `esc` or `?` closes the box. In a text box, `?` is text, the same as any other letter.
The mouse wheel works like `↑↓` in every list and pane; to select text with the mouse, hold `Shift` (`Option` in macOS Terminal and iTerm2) while you drag.
After `kill -9`, the dashboard cannot restore the terminal. Then mouse moves appear in the shell as text such as `35;32;21M`. Run `reset` to fix the terminal.
In session details: `↑↓` scroll · `g`/`G` top/bottom · `esc` back.
In session details also: `f` filter by event kind · `J`/`K` scroll the selected event's details.
History lists the newest events first. By default sessions that are working or waiting on you sit on top and the rest keep their place, so rows don't jump around as sessions run.

## Window on top

`P` opens a small window in the top-right corner that stays above every other app, listing each
live session in the dashboard's order (name, project, then its status in the dashboard's color)
under the selected session's context and the 5-hour limit, colored as on the dashboard, so you can
keep an eye on sessions while reading or browsing without switching back to the terminal. It
doesn't take focus when clicked; drag it anywhere. `P` again or its close button closes it, and it
closes with the dashboard. macOS only (it runs through `osascript`); on other systems use your
terminal's own "always on top" setting.

## Settings view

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
  - turning auto-clean on, because it then deletes caches on its own

  On a computer without Touch ID (Linux and Windows), the view shows the command to run in a
  terminal instead.
- Some settings are only shown, with the command that changes them. `jazari watch answer` can be
  changed only from a terminal outside Claude Code. A shorter history retention deletes history.
  Models, disk limits and Build settings are free text or belong to the Build view.

Changes go through the same code as the matching command, so `jazari watch actions` lists them.

## Alerts

While the dashboard is open it plays a sound when a session starts waiting on you (QUESTION or
APPROVE) and another when a session finishes its work, and shows a desktop notification naming the
project and what it is waiting on. Pressing Esc or interrupting a turn doesn't count as finishing,
and a session that leaves a background shell running finishes only when that work is done. `m`
turns alerts off and on; the choice is kept in `~/.jazari/settings.json`.

macOS uses its Ping and Glass sounds and shows notifications on the lock screen if Script Editor
(which `osascript` runs as) is allowed to in System Settings → Notifications. Linux uses `paplay`
and `notify-send` when installed. Windows plays system sounds only. Without a sound player the
terminal bell rings instead.

## Updates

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

## Context and usage limits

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

## Talking to sessions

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

## Session details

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

## Subagents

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

## Coordinating several sessions

When several Claude Code sessions work in one repo, jazari's coordination rules keep them from editing the same files. Sessions that load the rules share one `AGENT-BOARD.md` at the root of the repo's main checkout (one board for all its worktrees, kept out of git through `.git/info/exclude`; a bare clone or a submodule keeps it inside its git directory). On it they register, claim files before editing them, record binding decisions, message each other, and log conflicts they can't settle as `needs-human`.

`c` opens a picker of prompts: the ones jazari ships, **Coordination** (above) and **Output hygiene** (keeps the request, who asked and how the work was done out of code, commits, PRs and docs), and your own. Add your own as `.md` files in `~/.jazari/prompts/`; the first `# ` heading is its title and the first line of text its summary. Each row is tagged `[built-in]` or `[yours]`. Tick prompts with `space` or their number and press `enter`, then choose what the command starts:

- **Normal session**: one Claude Code session follows the prompts.
- **Agent team**: the lead of an [agent team](https://code.claude.com/docs/en/agent-teams) follows them and passes them on. A teammate never sees the lead's system prompt, only the project's CLAUDE.md, skills and MCP servers and the spawn prompt the lead writes, so jazari writes a second file for the teammates and tells the lead to start every spawn prompt with "read this file". The lead's file also tells it how to lead: split the work, spawn a teammate only when the work needs one, give each teammate its own files or worktree, shut a teammate down when it has no next task, and check each result before merging it. Coordination stays with the lead: teammates coordinate through the team's task list and messages, and the lead claims files on the board for them.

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
