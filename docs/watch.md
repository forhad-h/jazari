# jazari watch: sessions, keys and windows

How to use the dashboard and the `jazari watch` commands. The [README](../README.md) lists the main keys.

## Commands and keys

```sh
jazari install     # registers hooks + status line in ~/.claude/settings.json (the first time, your file is backed up alongside), creates the folder for your own prompts, offers to install tmux
jazari install --no-statusline   # hooks only; context size is then estimated from transcripts
jazari             # open the dashboard
jazari claude      # start Claude Code here with the project's prompts and skills (see "Prompts and skills per project")
jazari uninstall   # removes jazari's hooks, skill and generated prompt files (your own prompts stay), and stops and removes the background services
jazari update      # install the latest version (shows current → latest and what's new) and add the hooks it brings
jazari watch status      # live sessions: status, activity, context left and usage limits ("No live Claude Code sessions." when none)
jazari watch report      # token usage by day, session, skill, project, model and agent
jazari watch clean       # find caches and build output that can be rebuilt, and remove them safely
jazari watch clean --quick   # free tiers A and B now, in one step
jazari watch disk        # free disk space and the levels where sessions are warned and stopped
jazari watch system      # disk, memory, swap and CPU in one reading
jazari watch usage-guard # the 5-hour and 7-day usage, and when sessions are warned and refused work
jazari watch answering on   # answer permission prompts from the dashboard (see "Talking to sessions")
jazari watch tell <id> "…"   # send a session a message, or stop or interrupt it
jazari watch pause --for 2h   # hold what jazari does on its own; `jazari watch resume` turns it back on
jazari watch actions     # what jazari did, refused or held, and who asked
jazari watch focus       # free memory: choose apps to close (macOS; see "Free memory by closing apps")
```

Restart running Claude Code sessions after `install` so they load the hooks.

When no session runs yet, the session list shows a "Next" block. It names the Build view (type
`build`), and the commands that start a product (`jazari build new <name> "<idea>"`) and connect
Telegram (`jazari build telegram pair`).

The dashboard has no single-letter keys. Every letter, digit and mark types into the input field. Every action is a `/` command or a request in your own words. See "The sidebar", "`/` commands" and "The input field".

Every key works without `pgup`, `pgdn`, `home`, `end`, `insert`, forward `delete` and the `F` keys, because many laptop keyboards have none of them. Some windows open over the conversation. Examples are the Launch command window, the share view, the prompt writer, the usage history, disk cleanup, settings, the board, session details and the reply view. These keys do the same job in every such window:

- `↑↓` move or scroll, `enter` opens or runs what is selected, and `esc` closes the window.
- `/` opens the input field with the window's own commands, such as `/new`, `/edit`, `/save`, `/rescan` or `/close`. `tab` completes a command, and `enter` runs it. A command that takes a number, such as `/toggle 3`, also works without the number when it has a default.
- A letter does nothing in such a window. The status line then says to type `/`.
- A yes/no question in a window still takes `y`, and a numbered choice still takes its number.

In a text box, every letter is text. There `shift+↑↓` scrolls by 3 lines, `ctrl+a` moves the cursor to the start of the line, and `ctrl+e` moves it to the end. `ctrl+d` deletes the character after the cursor. `ctrl+e` keeps its other job in the prompt writer (it opens the editor) and in the chat (it scrolls to the newest turn). The chat also keeps `ctrl+d` for closing the thread.

### The sidebar

The dashboard has a sidebar on the left. Its rows, from top to bottom:

1. **jazari watch**: the machine and the app itself. Its pane shows only jazari's chat. `/inbox`
   lists everything that waits for you (see "The inbox on jazari watch").
2. Your own Claude Code sessions. Each row shows the session's status mark and its name.
3. **jazari build**: jazari's build work. Its pane shows only jazari's chat. This chat is the same
   one as on jazari watch, so `/clear` on either row starts a new one for both. `/dashboard`
   opens the Build view.
4. One row for each product of jazari's, under jazari build. These rows start in the same column
   as your own session rows. A product's row shows the team's conversation, which scrolls like a
   session's conversation. `/details` opens its roles and history.

The two jazari rows have a `◆` mark, a grey band and their own colour (cyan and magenta). A
count such as `1!` on a jazari row says how much waits for you there. On jazari watch it counts
everything that waits, the same number as the header. On jazari build it counts the tasks of
jazari's workers, the products' tasks included.

The selected row starts with `›`. The status marks are: a turning `◐` works, `?` asks a question, `!` waits
for an approval, `○` waits for your next message, `✗` stopped with an error, and `·` ended. So
every state reads without colour too.

The right pane shows the selected row's conversation. Other windows, such as the usage history
or disk cleanup, open over it. `esc` goes back to the conversation.

Keys:

- `ctrl+o` moves the focus between the sidebar and the content. The sidebar starts with the
  focus. While it has the focus, its border has the accent colour.
- `↑↓` on an empty field select the previous or the next row while the sidebar has the focus.
  While the content has the focus, `↑↓` move in the content. For example, they select an item of
  jazari watch's inbox or a task in jazari build, or they scroll a session's conversation. A window that opens
  over the conversation, such as `/config`, always gets the arrows.
- `alt+↑↓` select the previous or the next row in every window, in a terminal that sends
  `option` as Meta.
- `tab` on an empty field goes to the next item that waits for you (see "The next item that
  waits").
- `shift+↑↓` scroll the conversation. `pgup`/`pgdn` do the same on a keyboard that has them.
- `ctrl+b` hides or shows the sidebar. In a window narrower than 100 columns, the sidebar hides
  itself, and the title over the conversation names the selected session.

The line under the input field shows usage. With a session row selected, it starts with that
session's context. Then come the account's 5-hour and 7-day usage, from the newest report of any
session. So a session that stopped at 50% does not hide that the account is now at 80%.

The keyboard does all the moving around. The dashboard does not capture the mouse, so the mouse
works as in any terminal app: a drag selects text, and `Cmd+C` copies it (`Ctrl+Shift+C` in most
Linux terminals).

### Where text goes

- On a session's row, text goes to that session as a message. Only that session reads it, with
  its own context. Text that starts with `:` goes to jazari's chat about that session.
- On jazari watch and jazari build, text goes to jazari's chat. The chat reads every session, so
  you can ask "which session uses the most tokens?" or "what waits for me?".

### The inbox on jazari watch

Type `/inbox` on jazari watch to open the inbox over the chat. The inbox lists everything that
waits for you, oldest first:

- Your sessions that wait at a permission prompt, a question or a plan.
- The questions and approvals of jazari's workers, for every product.

A worker's task that only waits for other work is not in the inbox, because it needs nothing
from you. Each item has two lines:

```
› ! clean build  approval  waiting 15m
    Bash: rm -rf target
  ? shop #9      question  waiting 30s
    Which SMS provider?
```

The first line shows the session's name or the task, such as `shop #9`. Then it shows the kind
(`question`, `approval`, `plan` or `questions in a file`) and how long the item has waited. The second line shows
the question. The selected item starts with `›`, and `!` marks an approval or a plan.

- `↑↓` select an item while the content has the focus (`ctrl+o`).
- `enter` or `tab` goes to the selected item: it selects the item's row and docks its question
  over the input field.
- `esc` closes the inbox. Then the pane shows only the chat again.

When nothing waits, the inbox says "Nothing waits for you." jazari's chat stays under the inbox.
While the inbox is closed, the pane's title says how many things wait, for example
`jazari watch · 2 wait for you · /inbox`.
Text that you type on jazari watch goes to the chat, and the reply shows there. On any other row,
text that starts with `:` goes to the chat too.

### The next item that waits

`tab` on an empty input field goes to the next item that waits for you. The order is the inbox's
order, oldest first. `tab` selects the item's row and docks its question at once, also a question
that you closed with `esc`. Press `tab` again for the next item. After the last item, `tab` goes
back to the first. The status line says where you are, such as `2 of 3 waiting: shop #9
(approval)`.

- A worker's task opens on its product's team row. A task with no team row opens on jazari
  build.
- While a question is docked, `tab` also goes to the next item. `←→` move between the parts of
  a question with several parts. While you type an answer in the box, `tab` does nothing.
- When nothing waits, `tab` does nothing, and the status line says "nothing waits for you".

While something waits, the footer starts with `tab` and the count, such as `tab 2 waiting`.

### `/` commands

Type `/` in the input field. A menu opens over the field with the commands of the selected row,
as in Claude Code:

- Each letter filters the list. Names that start with the text come first.
- `↑↓` choose a command, `tab` completes it, and `enter` runs it.
- A command with arguments, such as `/sort`, first completes to `/sort `. Type the argument, then
  press `enter`.
- `esc` clears the field.

| Row | Commands |
|---|---|
| jazari watch | `/inbox`, `/system`, `/sessions`, `/usage`, `/disk`, `/config`, `/launch`, `/prompt`, `/share`, `/pin`, `/alerts on\|off`, `/ended`, `/sort`, `/attention tint\|frame\|off`, `/handoff`, `/recent`, `/chat` |
| A session | `/info`, `/details`, `/reply`, `/id`, `/answer`, `/wake`, `/stop`, `/interrupt`, `/cancel-resume`, `/board` |
| jazari build | `/dashboard`, every build command, such as `/status`, `/tasks`, `/new` and `/pause`, `/supervisor start\|stop`, and `/connections` |
| A product's team | `/info`, `/details`, `/reply`, `/answer`, `/stop`, and the build commands |

`/recent` lists what happened recently on this dashboard: blocked tasks, waits and sessions that
wait for you. `/notes` (your saved notes, see [Saved notes](#saved-notes)), `/help` and `/exit`
work on every row. A small change that is easy to undo, such as `/pin`,
`/ended` or `/sort`, runs at once. A command that starts, answers or stops work, such as `/stop`,
still asks first.

jazari's chat on jazari watch and jazari build has two more commands:

- `/clear` starts a new conversation. jazari saves the old one.
- `/resume` lists the earlier conversations, newest first: the date, the first question and the
  number of turns. `/resume 2` loads the second one back. Your next question then continues that conversation.
  On jazari build the same command is `/chats`, because `/resume` there starts tasks again after
  `/pause`.

jazari saves each conversation as one file in `~/.jazari/chats/` (or `$JAZARI_HOME/chats/`). It
keeps the newest 200. The chat engine reads the conversation that shows, so
after `/resume` it knows the turns of the loaded conversation.

Some commands put a card into the conversation, the same way as Claude Code shows `/cost`:

- `/info`: the session's name, project, status, model, context, tokens, subagents, what waits
  for you, and the start of its last reply.
- `/system`: two groups with a blank line between them. "This computer" has the disk, memory,
  swap and CPU. "jazari" has jazari's own disk (its data folder), memory and CPU, in the same
  order. The status line under the field shows the 5-hour and 7-day usage.
- `/sessions`: one line for each session.

A card holds the state at the time of the command. The `/system` card is the one exception. While
it is the newest message of the chat, it updates each time the dashboard reads the machine again.
After a newer message, the card stays as it was. Type `/system` again for a new live card. Other commands, such as `/disk` and
`/config`, open their window over the conversation. `esc` goes back.

### A session's conversation

The conversation shows your prompts, Claude's replies, Claude Code's recap (`※ recap`), the
messages that jazari passed on, and the cards of your commands, in time order. Each turn keeps its
own reply, also a turn that another session's message started.

While the session works, the last line has a spinner. It says what the session does now, for how
long, and what runs in the background, such as `⠋ working · 3m · Bash: cargo test`.
A background shell leaves the line when it ends. jazari sees the end in the transcript, or in the
shell's output file when the transcript has no line about it.

When the session stops, its last reply gets a coloured bar and a label:

| Label | Colour | When |
|---|---|---|
| needs you | amber | it asks a question or waits for a permission |
| waits for your word | amber | it finished its turn, but its reply asks you something, such as "Shall I merge it?" |
| done | green | it finished its work |
| done, work goes on | cyan | it finished its turn, and background shells or subagents still run |
| stopped | red | it stopped with an error, or jazari stopped it |
| paused | yellow | it waits for a usage reset |

When something still runs in the background, a line under the reply names it, such as
`⚙ still running: background shell: npm run dev`.

### Questions and permission prompts

When the selected session waits for an answer, the question docks over the input field, in the
same way as Claude Code shows it:

- The options are numbered. An option that ends with `(Recommended)` shows that part in green.
- `↑↓` move, `enter` picks, and a number key picks that option at once.
- The last option, "Type something", takes your own answer.
- A question with several parts shows tabs, and `←→` move between them.
- A permission prompt offers `1` Allow, `2` Always allow (when a rule applies) and `3` Deny. An
  allow still asks for Touch ID or your password.

`esc` closes the box until another prompt comes, and `/answer` opens it again. `ctrl+o` and
`↑↓` still move to another row while the box is open. Answering needs `jazari watch answering on`.

The questions and approvals of jazari's workers dock in the same box:

- On a product's team row, the box shows the team's waiting task, such as `shop #9 asks`.
- On jazari build, it shows the oldest task that waits for you, or the task that `tab` went to.
  The title says how many wait.
- A question has numbered options, `(Recommended)` in green, and "Type something" for your own
  answer. A number key picks an option.
- An approval offers `1` Approve and `2` Deny. Approve asks for Touch ID or your password, and it
  shows only on a computer that can ask for them.
- The answer goes to jazari's store in the same way as `/answer`, `/approve` and `/deny`. If you
  already answered the task in Telegram, the status line says so and nothing changes.

### When something waits for you

A session can wait for your answer to a permission prompt, a question or a plan. A jazari worker
can wait for you too. Then the dashboard shows it in five ways:

1. The frame round the dashboard turns amber, and it changes between amber and bright amber.
2. The header shows an amber band, such as `⚠ 3 wait for you: fix login (question) · shop #9 (approval) · jazari build (1)`.
   A product's team row names its waiting task. `jazari build (N)` counts the other worker tasks.
3. The session's mark in the sidebar blinks.
4. The terminal's background turns dark amber. When nothing waits any more, and when the
   dashboard quits, the background goes back to its own colour. This works in iTerm2, Ghostty,
   kitty, WezTerm and xterm, and in tmux inside them. macOS Terminal does not change its
   background.
5. The window title becomes `⚠ 2 waiting · jazari`. When the dashboard quits, the title from
   before comes back.

`/attention` on jazari watch, or the setting `attention` in `settings.json`, chooses how much shows:

| Value | What shows |
|---|---|
| `tint` | all five signals (the default) |
| `frame` | everything except the background colour |
| `off` | none of them. The frame stays grey, and the title stays `jazari` |

The sound and the notification of "Alerts" do not change.

### The input field

Every window has one input field at the bottom. Type what you want in your own words and press
`enter`. For example: `stop this`, `pause the build work for 2h`, `sort by tokens` or `how do I
connect a Telegram bot?`. While the field is empty, its dim placeholder says where the text goes:
"ask jazari" on jazari watch, "message <session>" on a session's row, "message the <product>
team" on a team's row, and "tell the build team" on jazari build. The open window's own actions
match first, but every action works from every window.

jazari finds the action like this:

1. When jazari asked you for a detail, your text is the answer. `no`, `cancel` or `never mind`
   drops the request.
2. A command with a slash, such as `/pause 2h`, or the whole name of an action, such as
   `usage`, matches at once.
3. Code takes out the details:
   - `#12` or `task 12` is a task, and `2h` is a time.
   - A product's or a session's name names it, and a folder such as `~/code/shop` is a path.
   - `this`, `it` or `that` is the selected session or task.
4. The other words are compared with the names of the actions. A word with the same meaning, such
   as `end` or `kill` for `stop`, and a word with one typing error also count. When two actions
   are close, jazari asks "Did you mean 1 …, or 2 …?". A text that starts with a question word
   (how, what, why, where, when, can, does, is) never becomes an action in this step.
5. Only when these steps find nothing, one small model call sorts the text. A question goes to
   jazari's docs. You might confirm an action that the model found. Then jazari keeps your words
   in `request-aliases.json` in its data folder. So the same words need no model call next time.
   The request `forget my phrases` clears them. A kept phrase still asks for the confirmation.

jazari then asks for each detail that is missing, one question at a time. It shows what it will
do and the command that does the same, such as `Same as: jazari watch tell 1fe6 --stop`. The
confirmation is as strong as the command that does the same. Stopping a session asks
y/n, and approving a build task asks for Touch ID or your password. Type `1` or `y` to run it, and
`2`, `n` or `esc` to drop it. A request that only reads, such as `usage`, runs at once.

The strip over the field shows your last request and jazari's reply, with numbered choices. A
number picks a choice. `esc` closes the strip.

The input field is the box with the accent-coloured border at the bottom. It works like Claude
Code's prompt. It takes several lines and grows with the text, up to 8 rows. A longer text
scrolls with the cursor. A pasted text keeps its line breaks.

Keys in the input field:

- `enter` sends the text. With an empty field, it opens what is selected in the open window. For
  example, it opens a task's details in jazari build.
- `/` opens the command menu (see "`/` commands"): `↑↓` choose, `tab` completes, `enter` runs and
  `esc` clears the field.
- `shift+enter` starts a new line. A terminal that cannot tell `shift+enter` from `enter` sends
  the text instead. These keys start a new line in every terminal: `\` right before `enter`,
  `option+enter` (`alt+enter`), and `ctrl+j`. jazari asks the terminal for the kitty keyboard
  protocol, so `shift+enter` works in terminals that support it, such as kitty and Ghostty. If
  you ran Claude Code's `/terminal-setup`, your terminal sends `shift+enter` as `option+enter`, so
  it works here too.
- `↑↓` move between the lines of the text. On its first or last line, and with an empty field,
  they select the previous or the next row of the sidebar, or move in the content after
  `ctrl+o` (see "The sidebar").
- `tab` with an empty field goes to the next item that waits for you (see "The next item that
  waits").
- `shift+tab` with an empty field goes to the open window. For example, it switches the pane in
  jazari build.
- `shift+↑↓` scroll the conversation. `pgup`/`pgdn` do the same on a keyboard that has them.
- `ctrl+b` hides or shows the sidebar.
- `ctrl+v` pastes an image from the clipboard.
- `ctrl+p` and `ctrl+n` bring back your earlier and later requests.
- `ctrl+a` and `ctrl+e` go to the start and the end of the line. `alt+b` and `alt+f` (or
  `alt+←→`) move by a word.
- `ctrl+u` deletes to the start of the line, `ctrl+k` deletes to its end, and `ctrl+w` deletes the
  word before the cursor.
- `esc` clears the text. With an empty field, `esc` closes the open window and goes back to the
  row's conversation. `←` with an empty field goes back too.
- `/exit` exits the dashboard.

To open a session's details, type `/details`. To read its last reply, type `/reply`. To copy its
name and id, type `/id`. To stop it, type `/stop`.

These Ctrl keys need Ctrl without Alt. On many keyboards, Ctrl+Alt (AltGr) types characters such
as `@`, and those characters still type.

Windows that are lists keep their own keys while they are open, and the input field is hidden
then. These are the usage history, disk cleanup, settings and the board. They are also the session
details (opened with `/details`), the reply view (`/reply`), the share view, the prompt writer and
the launch-command picker. `esc` closes them, and so does `q` where a window had it. Their own keys
are in the sections of each window. The footer shows them.

More requests:

- In the usage view: `last week`, `last month`, `all time`, `resync`.
- In disk cleanup: `free the caches` (it ticks them, then asks y/n), `rescan`, `turn auto-clean off`.
- In the Build view: `start the supervisor`, `stop the supervisor`, `pause task 4`, `approve 14`,
  and every build command in your own words. See "Requests in plain English" in
  [build.md](build.md#requests-in-plain-english).
- In settings: `turn alerts off`, `plan max20`.

The footer shows the keys of the open window. When the window is too narrow for every key hint,
the footer leaves out some keys. The key that closes the window always stays.

### The conversation

`/chat` (or the request `show the chat`) opens the whole conversation over the window: every request that you
typed and jazari's reply, oldest first. At the top, it lists every key of the window under it.
The input field stays at the bottom. `↑↓` scroll by one line, `shift+↑↓` by 3 lines, and the mouse
wheel scrolls too. `esc` with an empty field closes it. The conversation stays until you quit the
dashboard.

A question about jazari's work, such as "why is #119 blocked?", goes to the chat. It reads the
state of the work and answers with numbered questions (see [The chat](control.md)).

A question about how to use jazari, such as "how do I connect a Telegram bot?", gets its answer from jazari's own docs.
jazari finds the parts of the docs that match. Claude Code (`claude`) answers from those parts
only, and it takes your earlier questions into account. Each question is one `claude -p` run with
no tools and no saved session, so the run does not show in the session list.

**Images.** `ctrl+v` in the input field pastes an image from the clipboard. A pasted or dragged
image file (PNG, JPEG, GIF or WebP) works too. Each image shows in the text as a chip, such as
`[Image #1]`, and `backspace` right after a chip removes the chip and its image. A request with an
image skips the matching of actions, and it goes to Claude with the image, in the conversation.
Claude reads the image and answers, for example about a screenshot of an error. A request takes at
most 5 images of at most 10 MB each.

`jazari ask "<request>"` takes the same requests in a terminal. `jazari help "<question>"` answers
a question from the docs. `jazari help` alone lists the commands, and `jazari help watch status`
shows the help of that command.

The dashboard needs a terminal of at least 100 columns by 24 rows. In a smaller window it draws only the message "Make the window larger". The message shows the size that jazari needs and the size that the window has. A smaller window would cut the session table, the details and the System panel. Keys still work. You cannot make the window that `/pin` opens smaller than one full session row and the machine lines. So its text is never cut.

Select and copy text: the dashboard never captures the mouse. A drag selects text as in any terminal app, and `Cmd+C` copies it (`Ctrl+Shift+C` in most Linux terminals). `/id` copies the session name and id. In the disk view, `/copy` copies how to free an item by hand. In the reply view, `/copy` copies the reply.
Some terminals turn the mouse wheel into `↑↓` keys in a full-screen app. macOS Terminal does this by default, and iTerm2 does it with "Scroll wheel sends arrow keys when in alternate screen mode". Then the wheel does what `↑↓` do: in a list or a window it scrolls, and on a row's conversation it moves to another row. To scroll a conversation, use `shift+↑↓`, or press `ctrl+o` first so that the wheel scrolls the content.
Over a text box the wheel arrives as an arrow key. Over a `y/n` confirmation it ends the question and keeps your data.
Older versions saved `mouse_wheel` in `settings.json`. The dashboard now ignores this setting.
In session details: `↑↓` scroll · `esc` back · `/filter` shows the next kind of events · `/close` closes the details.
History lists the newest events first. By default, sessions that are working or waiting on you sit on top. The rest keep their place. So rows don't jump around as sessions run.

## Window on top

`/pin` (or the request `pin on top`) opens a small window in the top-right corner. It stays on top of every other app. It lists
each session that works or needs you (ACTIVE, QUESTION, APPROVE or ERROR) in the dashboard's order:
name, project, then its status in the dashboard's color. Idle and ended sessions are left out; the
title line still counts the idle ones. After an empty line, at the bottom as in the dashboard, it shows two short
lines: the machine (CPU, memory and disk, with what is free) and jazari's own CPU, memory and data.
The last line is the selected session's context and the 5-hour limit, colored as on the dashboard. So you can watch sessions while you read or browse, without switching back to the terminal.
The window doesn't take focus when clicked. Drag it anywhere. `/pin` again or its close button closes
it, and it closes with the dashboard. It works on macOS only, because it runs through `osascript`.
On other systems, use your terminal's own "always on top" setting.

## Touch ID

jazari can ask for Touch ID or your password before these steps:
- an allow or an answer for a session's prompt
- an approval of a build task
- a change that turns a protection off or makes it looser.

On Linux, a password dialog takes the place of Touch ID. A session can type into the dashboard,
for example with `tmux send-keys`, but it can't pass this check.

The check is off by default, so these steps run at once. To turn it on, select the "Touch ID" row
in the Safety group of the Settings view and press `enter`, or set `"touch_id": true` in
`~/.jazari/settings.json`. Turning it off again asks for Touch ID or your password.

Paths that a Claude session can run itself keep the check even while it is off. These paths are
an instruction from a session (such as `jazari build approve`), `jazari ask`, a piped build shell
and `jazari build claude|telegram`. While the check is off, they act as on a computer without Touch
ID: the request waits for you outside the session, or the command check asks you first.

While the check is off, only the text rules of the risk check stop a session that types into the
dashboard or writes to jazari's answer files. Those rules match the text of a command, so a
variable or base64 can get past them. The other docs describe what happens while the check is on.

## Settings view

`/config` (or the request `settings`) opens the Settings view. It lists jazari's settings in groups, such as Safety, Disk and
Build. Each row shows the current value, and the selected row shows a line about what the setting
does. `↑↓` selects a row, `enter` or `space` changes it, and `esc` goes back to the list.

A session can type keys into the dashboard, so the view sorts changes by how safe they are:

- A change that keeps jazari as safe, or makes it safer, is saved at once. Examples: alerts, the
  launch mode of `/launch`, turning auto-clean off, turning a guard back on, or an earlier handoff
  warning.
- A change that turns a protection off or makes it looser first asks for Touch ID or your Mac
  password. A session cannot pass this check. The check covers these changes:
  - Turn off the command check, OSV lookups, the disk guard or the memory and CPU guard.
  - Turn off the skill timing check (see "Skills").
  - Set a later handoff warning or context block, or turn one of them off.
  - Set a later usage limit warning or block, or turn one of them off.
  - Pause jazari, or change whether a handoff ends the old session.
  - Turn auto-clean or auto-clean tier B on, because it then deletes files on its own.
  - Make auto-clean start at the earlier notice level, because it then deletes files sooner.

  On Linux, the check is the desktop's password dialog (polkit). It asks for the password of an
  administrator, which is your own password when you are in the `sudo` group. Without a desktop
  (for example over SSH), and on Windows, the view shows the command to run in a terminal instead.
- Some settings are only shown, with the command that changes them. `jazari watch answering` can be
  changed only from a terminal outside Claude Code. A shorter history retention deletes history.
  Models, disk limits and the other Build settings are free text or belong to the Build view.

Changes go through the same code as the matching command, so `jazari watch actions` lists them.

**Change a setting in your own words.** In the input field, at your computer, type a request such
as `set the usage block to 95%` or `turn the disk guard off`. The same rule applies: a looser
change asks for Touch ID or your password first. Telegram can't change a setting. A change can be
temporary: `/setting usage_block 95% until 13:00`, `for 2h`, or `until reset`, which means until
the 5-hour usage window resets. The row then shows `95% until 13:00, then 98%`. At that time,
jazari puts the old value back. The supervisor does it, and the dashboard does it too while it is
open. jazari keeps the changes to undo in `temporary-settings.json` in its data folder.
`/setting` takes these keys: `command_check`, `osv`, `disk_guard`, `resources_guard`,
`handoff_warning`, `context_block`, `handoff_pick`, `handoff_close`, `usage_warning`,
`usage_block`, `handoff_reserve`, `usage_resume`, `skill_check`, `auto_clean`, `auto_clean_b`,
`auto_clean_from`, `focus_auto`, `auto_switch`, `desk`, and the caps `max_5h`, `max_7d`,
`max_tokens_5h` and `max_tokens_7d`.

### Claude tokens and Telegram

You can set up Claude tokens and a Telegram bot in the Build group of the view. You do not need a
terminal. Each action runs the same code as the matching `jazari build claude` or
`jazari build telegram` command.

- **Claude tokens** row:
  - `a` opens a form that saves a new token. Type a name, such as `work`. When the `default` entry
    has no token yet, the name starts as `default`. Choose the plan with `←→` (you can leave it
    unset). Then paste the token from `claude setup-token`. The token field shows only dots.
    jazari never draws the token and never writes it to a message or a log. `tab` or `↑↓` moves
    between fields, `enter` on the last field saves, and `esc` cancels.
  - `enter` opens the list of saved tokens. Select one and press `enter` to run the next task on
    it. This is the same as `jazari build claude use <name>`.
- **Telegram bot** row:
  - `a` opens the same form for a bot: a name and the token that @BotFather gave you. jazari asks
    Telegram if the token works before it saves it.
  - `enter` opens the list of saved bots. `enter` chooses the bot that jazari talks through. `p`
    pairs a chat with the selected bot. A bot must be paired before you can choose it. `t` saves a
    new token for the selected bot, for example after `/revoke` in @BotFather. The paired chat
    stays. This is the same as `jazari build telegram token <name>`.
  - `p` on the row pairs a chat with the bot in use.
- **Telegram bridge** row: `enter` pairs a chat with the bot in use.

Pairing shows a one-time code in a large box, for example:
"Send this code to @your_bot in a private chat within 10 minutes: ABCDE-FGHJK". Open Telegram,
start a private chat with the bot, and send the code. The box counts down the time that is left
and tells you about each wrong code. At the end it shows that the chat is paired, or why pairing
failed. `esc` stops a pairing that still waits for the code. After pairing, Telegram works while
the supervisor runs. Type `/supervisor start` or `/supervisor stop` on the jazari build row to start or stop the supervisor.

Saving a Claude token and choosing a token or a bot ask for Touch ID or your password first, the
same as the terminal commands. Saving a bot and pairing don't ask. When this computer can't ask
(for example over SSH), the view changes nothing and shows the command to run in a terminal.

## Idle and active

A session is IDLE only when nothing in it runs. While its main agent waits for your prompt, the
session stays ACTIVE if it started work that still runs:

- a teammate of an agent team that works now, in its own Claude Code session
- a subagent, also one that Claude started in the background
- a background shell

The `now` line then says what runs. Examples: `waiting for your prompt · 2 teammates and 1
subagent running`, or `waiting for your prompt · background shell: cargo build`. After the last of
them ends, the session goes back to IDLE. A teammate that waits for its next message counts as
idle, even when its Claude Code pane stays open. A subagent or teammate that has sent no hook for
15 minutes no longer counts, because its stop might not have reached jazari. A session that waits for your approval or your
answer shows APPROVE or QUESTION instead. The pinned window and `jazari watch status` show the same
status.

After you approve a prompt from jazari, the session shows ACTIVE at once. After you approve a Bash
command at the terminal, it shows ACTIVE within about a second, when the command starts.

## Alerts

While the dashboard is open, it plays a sound when a session starts waiting on you. The states are
QUESTION or APPROVE. It plays another sound when a session finishes its work. It also shows a
desktop notification that names the project and what it is waiting on. If you press Esc or
interrupt a turn, that doesn't count as finishing. A session that still has work running
finishes only when that work is done. `/alerts off` and `/alerts on` turn them off and on. The same requests in your own words work too. jazari keeps the choice
in `~/.jazari/settings.json`.

macOS uses its Ping and Glass sounds. It shows notifications on the lock screen if Script Editor
is allowed to in System Settings → Notifications. `osascript` runs as Script Editor. Linux uses `paplay`
and `notify-send` when installed. Windows plays system sounds only. Without a sound player the
terminal bell rings instead.

## Updates

The dashboard checks GitHub for a new release once a day. It shows a yellow
``v0.3.0 available · run `jazari update` `` notice in the bottom right. `jazari update` shows your
current and the latest version, and a short "What's new". Then it installs the new version with the
release's installer. The installer writes into the same directory as the running binary.
`jazari update --check` only shows the versions.

After it installs, the new version updates jazari's hooks in `~/.claude/settings.json`. It adds
the hooks that are new in that version and points the others at the new binary. Your own hooks
and the status line stay as they are. You or Claude Code can save the file while jazari edits it.
Then jazari starts again from the saved file, so it keeps your change. A jazari hook that you
removed yourself stays removed: jazari keeps a list of the hooks it added in
`~/.jazari/installed-hooks.json`. Each new session does the same check, so the hooks also stay
current if you never run `jazari update`. After `jazari uninstall`, nothing is added back.
Sessions that are already running use the new hooks after a restart (or `/hooks reload`).

```sh
jazari update --auto on    # the dashboard installs new versions in the background
jazari update --auto off
```

With automatic updates on, the notice changes to `updated to v0.3.0 · restart jazari`. Set
`JAZARI_NO_UPDATE_CHECK=1` to turn off the daily check. Builds from source can't update themselves. These are builds from `cargo install`, or a
binary outside a `bin` directory. Reinstall them the same way instead.

## Context and usage limits

The **CONTEXT LEFT** column shows how many tokens remain before auto-compact. The color is green,
then yellow at 60%, then red at 85%. The row on top of the footer reads like Claude Code's own
status line. It shows the selected session's context used and left. Then it shows your 5-hour and
7-day usage limits with the local time each resets, such as `↻7:20pm`. The limits work with
claude.ai Pro/Max only. The header keeps today's and all-time token totals. It also says
`away until 21:40` while Telegram's away mode is on, and `Telegram locked` while Telegram control is
locked. When requests from your sessions wait for your confirmation, the header counts them, for
example `2 session requests wait`. The Build view lists them.

Under the list, the left panel shows what the selected session is doing now. It also shows its id
and model, plus any command check finding or waiting message. Its `reply` line shows the first line of the
session's last reply and how long ago it came. Type `/details` for its details. They show the full
context gauge, tokens, permission mode, folder, agents and skills. The history comes after them.

### Why a session stopped

A session that does not work shows one summary of why it stopped. This also holds after it finished
its work. jazari writes the summary from its own records, and no model is involved. The summary has
four parts, always in this order:

1. The reason. It can be the usage limit, or a halt by jazari (a stop, or a full disk). It can be a stop
   that waits for the next tool call. It can also be an error, a command that the check refused, or a
   full context. The last two reasons are a prompt that waits for you and the plain end of a turn.
2. At most 5 lines of where the work stands, cut from the last reply. A longer reply shows its first
   line, `…` and its last 3 lines.
3. A numbered "Waiting for you" list. It has the permission prompt or the question that waits. It
   also has the questions that the last reply ends with.
4. How to go on. After a usage stop, it shows the reset time and says that jazari wakes the session
   by itself. For a handoff, it shows the command `jazari resume <id>` with the id of the handoff.

The summary shows in four places:

- The box under the conversation on the session screen.
- One `why` line in the details.
- The top of the last reply (`/reply`).
- A few words after the session's name in the list row, such as `usage limit, resets 2:10pm` or `done`.

The Build view shows the same summary in the details of a task. A task can be done, failed, blocked
or cancelled. It can also be paused for desk hours or for the usage.

These exact figures come from Claude Code's status line feed. So `jazari install` sets
`statusLine` to `jazari statusline`. That command prints a compact
`ctx 42% · 412k left · 5h 23% · 7d 41%`. If you already had a status line, jazari wraps it. Your
status line keeps rendering exactly as before, and `jazari uninstall` restores it. Without the
status line, jazari infers the window size from the model id. It marks this with `≈`. Usage limits
are not shown.

The usage limits belong to the Claude account that is signed in. When you switch accounts with
`/login` in a running session, the dashboard sees it within a second. It reads the signed-in
account from Claude Code's `~/.claude.json` (it never writes it), or from `$CLAUDE_CONFIG_DIR/.claude.json`.
The status line saves the account with each report. The dashboard then drops the limits of the old
account and shows the new ones with the next report, so a short gap with no limits is normal. The
context figures and the token totals stay, because they don't depend on the account.

Near the usage limit, sessions keep working. At 90% of the 5-hour or 7-day window, each session
gets a note once. The note asks for a handoff only when the session's own context has 200,000
tokens left or fewer and heavy work is left. At 98%, jazari refuses heavy work, and small steps go
on. Close to 100%, only reading, searching and the handoff run until the window resets.
`jazari watch usage-guard` shows the figures and sets the levels. The section "Usage limit guard"
in [guards.md](guards.md) has the details.

After the reset, jazari starts such a session again by itself. While the session waits, its `now`
line says what jazari will do at the reset:

- `continues api at 2:10pm`: jazari tells the session to go on.
- `starts a fresh session for api at 2:10pm (context 87%) from 20261205-101010-abcd1234`: the context
  has 200,000 tokens or fewer left, and the session saved a handoff. So a new session starts from the
  handoff, and the old session ends.
- `starts a fresh session for api now on Work (context 87%) from 20261205-101010-abcd1234`: the
  same, but at once, on another saved Claude account that can take work now.

`/cancel-resume` (or the request `cancel the resume`) on the selected session cancels the plan. The Build view lists the same plans. After the reset, if the
usage is still too high, the line says `usage reset at 2:10pm · waits for the usage to drop`.
Afterwards the `jazari` line says `resumed after the usage reset at 2:10pm`, or that the work went
on in a fresh session, until your next prompt. The background watcher does this, so it works while
the dashboard is closed. The section "Going on after the reset" in [guards.md](guards.md) has the
details.

Auto-compact point: 967K on native 1M-context models, otherwise the full window, or your
`autoCompactWindow` / `CLAUDE_CODE_AUTO_COMPACT_WINDOW` if set.

## After a switch to another account

Thinking belongs to the account that wrote it. After `/login` moves a running session to another
account, Claude Code shows "Claude can't use thinking from another organization". It then drops the
old thinking from every request. jazari shows a note on that session, and the `note` field of
`jazari watch status --format json` has the same note.

`jazari watch carry <session>` copies the session without its thinking and opens the copy in a new
terminal. With `--no-launch` it prints the `claude --resume` command instead.

- The copy has a new id and sits beside the original in the same project folder.
- The copy has no thinking, no warning and no failed replies at its end.
- The original does not change.
- The copy starts with no token usage, so the history does not count the old turns twice. The
  context gauge can read low until the first reply.
- jazari removes a copy 7 days after it made it. It does this only when no session uses the copy
  and the copy has not changed for an hour. It never removes other transcripts.

## Talking to sessions

jazari can reach a running session even when you aren't at its terminal. A session can also reach
you through jazari.

The easiest way is the session's screen (see "A session's screen"). Text that you type on a
session's row goes to the session. The commands below work on a session's row. Each one has a
request too, such as `tell it run the tests`, `stop this` or `answer`.

- **A message** is plain text on the session's row. The command `jazari watch tell <id> "…"` sends
  one too. The message goes to the selected session. The guard hook hands it
  to Claude at the session's next tool call or prompt. Claude gets it as a note to act on before going on. If the
  turn ends before another tool call, the hook keeps the turn going and hands the message over then.
  If the session is idle, jazari also sends it a wake-up through Claude Code's session socket (macOS and
  Linux). The wake-up starts a turn, unless the session holds it, and carries none of the message
  text. The session's history shows each message as `› message`: waiting, read or dropped.

  Your message never goes through a file. The dashboard keeps it in memory until the session's hook
  takes it. `jazari watch tell` in a terminal does the same: the command waits up to 10 minutes, and
  Ctrl-C cancels the message. If you quit the dashboard first, the messages that it holds are lost.
  The hook takes a message over a private socket, and first it checks the process at the other end.
  That process must run as your user and from the same jazari program. No Claude Code process can
  be among its parent processes. Only then does Claude read the message as yours. If the check fails,
  Claude still gets the message, but marked as not confirmed. The dashboard or the command tells you
  about it. Messages from other sessions reach Claude marked as not from you. So does anything else
  in the session's inbox file, because any program of yours can write that file. A program that starts jazari outside every Claude
  Code session still passes the check. So the check is a second layer. Windows has no such socket. So there a message
  waits in the inbox file. Claude reads it as not confirmed.

  A message can carry up to 5 images, each up to 10 MB. In the input field, `ctrl+v` pastes the
  image on the clipboard. If the clipboard has no image, `ctrl+v` pastes its text. A pasted path to
  a PNG, JPEG, GIF or WebP file attaches that image. A file that you drop on the terminal pastes
  such a path.
  Each image shows in the field as `[Image #1]`, `[Image #2]`, and `backspace` deletes it as one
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
- **`/stop`** (`jazari watch tell <id> --stop`) stops the session before its next tool call. The turn ends
  cleanly and `claude --resume <id>` continues it. A prompt you send the session first cancels it, and
  so does the end of the turn.
- **`/interrupt`** (`jazari watch tell <id> --interrupt`) interrupts it now, as Esc does, after checking the process is
  still that session's Claude Code. Both commands ask first, in the input field.
- **`/answer`** answers the selected session's permission prompt, question or plan from the dashboard. The prompt docks over the input field (see "Questions and permission prompts"). `/answer` opens it again after `esc`. Turn it on
  with `jazari watch answering on`, in a terminal outside Claude Code. A Claude Code session can't turn it on,
  because then the dashboard can approve that session's tool calls. The answer feature works on macOS and Linux. `--wait <secs>` sets how long a
  prompt waits, 120 s by default. `jazari watch answering off` turns it off. `on` also adds jazari's PermissionRequest hook back
  to Claude Code's settings if it is missing. Without that hook, no prompt reaches the dashboard,
  and `/answer` says so. Only a prompt that opens after both are on can be answered from the dashboard.
  A prompt then waits for you in the dashboard. The footer shows how many wait. The terminal prompt
  stays open too, and the first answer wins. The old form, `jazari watch answer --on` or `--off`, still works for this release.
  For a permission prompt, `y` allows and `n` denies. The numbered rows do the same, and one of
  them allows and adds the rule that Claude Code suggests. A plan prompt lists numbered choices:
  approve, approve and accept edits, keep planning with a note, and keep planning. A question (AskUserQuestion) opens a full-screen window that shows what the
  session's terminal shows. Each question has a tab with its header. Each option shows its
  description under its name. If the highlighted option has a preview, the preview shows next to
  the options. In a narrow window, it shows under them. `↑↓` or `jk` moves the cursor, and `enter`
  chooses the option. `1`-`9` chooses an option by its number. In a multi-select question,
  `enter`, `space` or a number marks an option. The last row moves on. It reads **Next** or
  **Submit**. `←→` or `tab` moves between questions. A prompt with several questions ends with a
  **Submit** tab that lists every answer. `enter` there sends them all. In a question with one
  answer, the last row is **Type something**, or press `e`. It opens a line where you type your
  own answer, up to 500 characters. `enter` sends it, and `esc` goes back to the options. If the
  text is the same as an option's name, the window sends that option. Claude gets the text exactly
  as you typed it. The event log keeps it, with secrets such as tokens removed. On a system without
  Touch ID, the arrow keys still move around a question's window so you can read it. But you
  answer at the terminal. `esc` leaves the prompt to the terminal. If no answer comes before the
  wait ends, nothing is decided, and the terminal prompt stays.

  For a plan, the box shows the plan file, the first line and the plan text. `y` approves the plan,
  and Claude then asks before each file edit. `A` approves it, and Claude then makes file edits
  without asking (accept edits). `n` turns the plan down, and Claude keeps planning. `e` opens a
  line for a note to Claude, such as "add a test step". `enter` sends the note, and Claude keeps
  planning with it. The dashboard does not offer auto mode for a plan.

  Every allow and every answer asks for Touch ID or your Mac password before it applies. The hook
  itself asks. The system dialog names the session and the action, for example "allow Bash
  `rm -rf build` in session marsad". A typed answer, a plan's file and first line, and a note for a
  plan are in the dialog too. A note for a plan asks too, because Claude follows it like a message
  from you. So a program that types into the dashboard or imitates it cannot approve a tool call.
  If a dialog names an action you did not choose, cancel it. A deny needs no confirmation, and
  neither does `n` for a plan. On Linux, there is no such check, so the dashboard can only deny a
  tool call. The `/` commands of jazari build still run the commands that only read, such as
  `/status`. The box shows the full command, a file's new content or the change, and the rule that
  `A` adds.

  As defence in depth, the hook talks only to a dashboard that runs as your user. The dashboard
  must run from the same jazari program, with no Claude Code process among its parent processes. The prompt travels over
  a private socket and never through a file. The risk check also refuses shell commands and file
  writes that name that socket or the message inbox. It also refuses commands that type keys into
  other programs: `tmux send-keys`, `screen -X stuff`, AppleScript keystrokes and `xdotool`. The
  key check reads only the commands that the shell runs. So it does not refuse a commit message or
  a pull request body that names `tmux send-keys`. These checks only match text, so they are a second
  layer.
- **`jazari watch say "…"`**, run by the session, shows what it is doing on its row in the dashboard.
  `--attention` also marks it as needing you, with the question sound and a notification.

An idle session reads its messages with your next prompt to it, because hooks run only while a
session works. Every session that jazari starts gets the **Working with jazari** prompt. This
covers the `/launch` command, an agent team's lead and teammates, and a session started from a
handoff. The prompt tells Claude to read jazari's notes and post its progress with
`jazari watch say`. It also tells Claude to wait for resources with `jazari watch system --wait`,
and to stop when asked. It also tells Claude which model and effort to give each subagent and
teammate that it spawns. The job decides: haiku for lookups, sonnet for ordinary changes, and opus
for risky or hard work, one step higher after a failed attempt. It is always first in the launch
file. So you cannot untick it. The `/launch` list and the `jazari claude --pick` list show it as a
locked row,
"Working with jazari · always on", above the prompts that you can tick.

## A session's screen

The session's row shows the session's screen. It shows the
conversation: your prompts, Claude's replies and recaps, the questions and jazari's messages, oldest first.
Under it, a box shows the permission prompt or the question that waits for you, or why the
dashboard can't answer it. The input field has the session's name as its label.

Text that you type there goes to that session:

- A short answer while a prompt waits answers it: `yes`, `allow`, `answer yes`, `always`, `no` or
  `deny`, or an option's number for a question. An allow still asks for Touch ID in the session's
  hook. A question with several parts, a multi-select or a plan opens the full answer view, as
  `/answer` does.
- The whole name of a session action runs it: `stop`, `interrupt`, `wake`, `details`, `last reply`,
  `copy`. The `/` commands do the same: `/stop`, `/interrupt`, `/wake`, `/details`, `/reply` and
  `/id`. `wake` sends the session the fixed text "Go on with your work." and wakes it when it is
  idle.
- Text that starts with `:` goes to jazari instead.
- Any other text is a message to the session. An idle session gets the wake-up. A message needs no
  command: plain text on a session's row is the message.
- An image that you paste with `ctrl+v`, or a dragged image file, goes to the session with the
  message. Claude opens it with its Read tool. With `:` first, the image goes to jazari's
  conversation instead.

An ended session shows its conversation only. `/id` copies its name and id for
`claude --resume`, and text goes to jazari. A jazari worker or team row takes no messages. Its
waiting question docks over the input field, and `/answer` opens it again after `esc`.

`shift+↑↓` scroll the conversation. These commands work on a session's
row:

| Command | What it does |
|---|---|
| `/details` | opens the session's details (see "Session details") |
| `/reply` | shows the last reply on the whole screen (see "Session details") |
| `/id` | copies the session's name and id |
| `/answer` | answers the session's permission prompt, question or plan |
| `/wake` | tells an idle session to go on |
| `/stop` | stops the session before its next tool call |
| `/interrupt` | interrupts the session now |
| `/info` | puts a card with the session's state into the conversation |

`esc` on an empty field goes back to the row's conversation, and so does `←`.

## Session details

`/details` on a session opens its details. They show what it is doing now, context, tokens, model,
permission mode, folder, agents by type and skills. Under them sits a scrollable timeline of
what happened in it, newest first. The newest event is selected when the details open:

| Event | Shows |
|---|---|
| prompt | what you typed (including `/commands` and `!` shell commands), and the tokens of the turn it started |
| reply | Claude's reply that ended the turn. The session's latest reply is marked `last reply`, because it is usually the session's final report |
| skill | the skill, whether Claude called it (`tool`) or you typed it (`/cmd`), turns, output and ≈ tokens in its window |
| agent | the subagent's type and task, running or done, the model it ran on, its tokens, and its final report. Until the subagent replies, the model is the one the launch asked for |
| question | each AskUserQuestion question and your answer. If you declined, it shows the note you left |

Skills and questions from subagents are included, marked with the subagent's type. The pane
under the list shows the selected event in full. `J`/`K` scroll it. `f` filters the list to
one kind of event. Prompts and subagent reports are kept up to 4,000 characters each, and
replies up to 12,000. A longer reply or report keeps its start and its end, because the end
usually holds the next steps. A line such as `… 8,000 characters left out …` shows where text
was cut. A prompt keeps only its start.

`/reply` on a session shows the session's last reply on the whole screen.
`↑↓` and the mouse wheel scroll it. `/copy` copies the reply. `/message` opens the message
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
To go through all subagents, type `/filter` until the filter shows "agents", then use `↑↓`.

## Saved notes

A saved note keeps what a session knows when the work goes on days later. For example, a session
opens a PR, and the next step waits until a reviewer merges it. A handoff is for a fresh session
that goes on now. A note is for later, and you find it again by its title.

In a session, ask Claude to "save a note to jazari". Claude writes the note and runs `jazari note`.
You can also run the command yourself:

```sh
jazari note --title "PR #312 orders migration: after the merge, deploy to staging" <<'EOF'
Goal, what is done, what waits for whom, the next steps, decisions, files and branch.
EOF
jazari note --file notes.md --title "Billing webhook retries"   # the note from a file
```

jazari saves each note as one Markdown file in `~/.jazari/notes/` (or `$JAZARI_HOME/notes/`). The
file name starts with the date, and the words of the title follow, such as
`2026-12-10-pr-312-orders-migration-after-the-merge-deploy-to-staging.md`. A save never overwrites
another note: a second note with the same name gets `-2` at the end. Without `--title`, the note's
first heading, or else its first line, is the title. The file starts with a header that records the
title, the time, the folder, the git branch and the session.

```sh
jazari note list                  # every note, newest first, with its full path
jazari note list orders --here    # notes that contain "orders", saved in this folder
jazari note find staging          # the same as list
jazari note show 312              # print the note whose name or title contains "312"
jazari note show                  # print the newest note of this folder
jazari note path billing          # print the note's full path
jazari note rm 2026-12-10-billing-webhook-retries   # delete a note by its exact name
```

`show` and `path` accept the exact name, the full path, or words. With words, jazari first looks in
the names, titles, folders and branches. If no note fits, it looks in the text. If several notes
fit, the command lists them and stops, so that you can name one exactly. `--format json` on `list`
gives every field.

To add to a note, ask the session, or run `jazari note add <name or words>` with the text on stdin.
jazari adds the text at the end, under a heading with the time. `jazari note rm` moves the file to
the `deleted` folder next to the notes, so you can bring it back by hand. A session that runs
`jazari note rm` asks you first.

To give a note to a new session, mention its path in Claude Code: `@` and the path that
`jazari note path` prints. Or tell the session the note's name, and the session reads the note with
`jazari note show`.

### Notes in the dashboard

Type `/notes` on any row of the dashboard. jazari lists your notes with numbers, newest first. The
numbers refer to the list that `/notes` showed last.

| Command | What it does |
|---|---|
| `/notes` | List every note |
| `/notes <words>` | List the notes that contain all the words |
| `/notes 2` | Show note 2 |
| `/notes copy 2` | Copy `@<path>` of note 2, to paste into a session |
| `/notes add 2 <text>` | Add text at the end of note 2 |
| `/notes rm 2` | Delete note 2 (the file moves to `deleted`) |
| `/notes new <text>` | Save a new note; its first line is the title |

jazari's chat understands plain English, such as "take a note: PR 312 waits for review",
"show my notes", "add to note 2: …" or "delete note 2". The chat lists and shows notes at once.
It asks you before it saves, changes or deletes a note. A note that jazari's chat saves is about the
selected session's folder. `jazari note show`, `path` and `add` with no name use the newest note of
this folder, and stop when this folder has none. From
a Claude Code session, `jazari ask` does not save notes. The session runs `jazari note` instead.

## Coordinating several sessions

When several Claude Code sessions work in one repo, jazari's coordination rules keep them from editing the same files. Sessions that load the rules share one `AGENT-BOARD.md` at the root of the repo's main checkout. One board serves all its worktrees. Git ignores it through `.git/info/exclude`. A bare clone or a submodule keeps it inside its git directory. On the board, sessions register and claim files before editing them. They record binding decisions and message each other. They log conflicts they can't settle as `needs-human`.

`/launch` (or the request `launch command`) opens a picker of prompts. It lists the prompts jazari ships: **Coordination** and **Output hygiene**. It also lists your own. **Output hygiene** keeps the request, who asked and how the work was done out of code, commits, PRs and docs. Add your own as `.md` files in `~/.jazari/prompts/`. The first `# ` heading is its title. The first line of text is its summary. Each row is tagged `[built-in]` or `[yours]`. Tick prompts with `space` or their number and press `enter`. Then choose what the command starts:

- **Normal session**: one Claude Code session follows the prompts.
- **Agent team**: the lead of an [agent team](https://code.claude.com/docs/en/agent-teams) follows them and passes them on. A teammate never sees the lead's system prompt. It sees only the project's CLAUDE.md, skills and MCP servers, and the spawn prompt the lead writes. So jazari writes a second file for the teammates. It tells the lead to start every spawn prompt with "read this file". The lead's file also tells it how to lead:
  - The lead manages and teammates do the work, so the lead's tokens go to planning and checking.
  - Split the work and spawn a teammate for each task. The lead does a task itself only when it is a lookup or a change of a line or two.
  - Give each teammate its own files or worktree.
  - Shut a teammate down right after its result is accepted, or when its work is no longer needed. Its idle notice after the final report is the cue. Before the final report to you, no teammate without a task is left. The lead sends the shutdown request as an object, `{"type": "shutdown_request", "reason": "..."}`.
  - Check each result before building on it, and send a wrong result back to its teammate to fix. The project's rules and you decide when work is pushed or merged.
  - A message to a busy teammate arrives after its turn ends, so the lead does not send it again.
  - A teammate that needs a file outside its list asks the lead with the file name and the exact change. The lead answers at once.

  Coordination stays with the lead. Teammates coordinate through the team's task list and messages. The lead claims files on the board for them. The teammates' file also tells each teammate to edit only its own files, to go on with other parts of its task while it waits for an answer, and to leave the usage-limit handoff to the lead.

Press `enter` to copy the command. Your choice is remembered, so next time `/launch`, `enter`, `enter` is enough.

**Writing your own.** `/prompt` (or the request `new prompt`), or `n` in the picker, opens a text box. You write a rough idea in your own words ("make Claude stop over-explaining in PRs") and an optional name. Keys in the box:

- `tab` moves between the idea, the name, and the **Write prompt** and **Cancel** buttons.
- `enter` writes the prompt, or presses the focused button.
- `alt+enter` starts a new line.
- `ctrl+e` opens the idea in `$EDITOR`.
- `ctrl+a` moves the cursor to the start of the idea, and `ctrl+d` deletes the character after it.
- `esc` cancels.

Claude can take a minute or two to write or revise the draft. In that time, `/hide` hides the writer, and Claude keeps working. You can use the dashboard as usual. The status row under the header shows how the writer is doing: `◐ prompt: writing 1:05`, then `✓ prompt ready` or `✗ prompt failed`. The footer also says when the draft is ready. On jazari watch, `/prompt` opens the writer again in the state it is in. While a writer is hidden, `/prompt` never starts a new one. It opens the hidden writer instead, so a hidden draft is never lost. If you quit while Claude still works, jazari stops that run, like `esc`. If a hidden draft is ready but not saved, `/exit` asks first, and a second `/exit` exits.

Claude turns the idea into a prompt file. It has explicit, checkable rules with their reasons, and it is short enough to follow. The review shows the draft, what Claude assumed, and the questions the idea left open. Keys and commands in the review:

- `enter` saves it to your prompts and ticks it.
- `/edit` opens it in `$EDITOR`.
- `/change` opens a box under the draft, where you ask Claude for a change in your own words. In that box, `alt+enter` starts a new line and `ctrl+e` opens `$EDITOR`. `enter` sends it, and `esc` goes back to the draft. `shift+↑↓` scrolls the draft while you type.
- `↑↓` scroll the draft by one line.
- `/answer 2` answers question 2 in the same box. This also revises the draft.
- `/rename` renames it.
- `esc` discards it. An unsaved draft asks first. Press `esc` again to discard it.

On one of your prompts, `/edit` opens the same review with that box already open. Type the change and press `enter`. Claude rewrites the prompt with the same model that writes new ones. You review the result before it is saved. `/delete` deletes one of your prompts after asking. `/undo` brings back the prompt just deleted.

**Versions.** Every edit, rename, restore and delete keeps the text it replaces in `~/.jazari/prompts/.versions/<name>/`, up to the newest 50 per prompt. `v` on one of your prompts lists its earlier versions. Each shows when it was replaced and a preview of the text. `enter` makes the highlighted one the prompt again. The text it replaces is kept as a version too, so you can undo a restore. A built-in prompt can't be changed. `e` on one saves a copy under a new name. Coordination can't be copied, because an agent team recognises it by name to keep it with the lead.

One `claude -p` run writes the draft. It has no tools and runs in `--safe-mode`, which means no CLAUDE.md, hooks, plugins or MCP servers. It runs from jazari's own folder and without a transcript. So nothing from your projects reaches it, and it never appears as a session. Your situation, names and reasons stay out of the prompt unless they are the rule itself. It uses the strongest model Claude Code accepts, `fable`. When an alias isn't available, it uses `opus`, and then your default. Set `"generator_model"` in `~/.jazari/settings.json` to choose another. `JAZARI_CLAUDE` points jazari at a different `claude` program.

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
