# Changelog

`jazari update` shows the bullets under a version as "What's new", and `dist` copies them into the
GitHub release. Keep each bullet to one short line.

## Unreleased

- `jazari note` saves a note with a dated title; `jazari note list`, `show`, `path` and `add` work on it later
- Ask any session to "save a note to jazari"; jazari's chat also takes notes ("take a note: ...")
- `/notes` on every row lists your saved notes: show one, copy its @path, add to it or delete it
- The dashboard's list of recent events moved from `/notes` to `/recent`

## 1.2.11 - 2026-12-10

- The right pane shows only the conversation, also on jazari watch, jazari build and a product's team row
- A product's team row shows its newest run's conversation also after the run ended
- A product's team conversation scrolls with `↑↓`, `shift+↑↓` and `pgup`/`pgdn`; `/details` opens its roles and history
- `/inbox` on jazari watch lists what waits for you; `/dashboard` on jazari build opens the products and tasks
- A session's conversation shows each turn's own last reply and Claude Code's recap, in time order
- A command that only reads a transcript path no longer asks before it runs
- `/config` opens the settings (was `/settings`)
- A session that the usage limit stopped is woken after the reset, also after you sent it a new prompt at the limit
- `/id` copies a session's name and id (was `/copy`); earlier command names such as `/quit` are gone, so use `/exit`
- `/pin`, `/ended`, `/sort` and other small `/` commands run at once, without a y/n

## 1.2.10 - 2026-12-09

- A usage reset on claude.ai reaches jazari's build work at once; tasks no longer wait for the old reset time
- `/system` lists jazari's disk, memory and CPU in the same order as the computer's, without the alert settings
- jazari watch, an empty session and a session's summary drop hint lines that repeat the field's placeholder; the top bar says "1 session"

## 1.2.9 - 2026-12-09

- `/exit` exits jazari and the build shell, as in Claude Code; `/quit` still works
- Clearer window commands: `/toggle`, `/toggle-group`, `/copy`, `/refresh`, `/edit-post`, `/replace-token`; old names still work
- The footer names `shift+↑↓` for scrolling everywhere, and `shift+↑↓` scroll a tall question box
- `/system` groups the computer and jazari's own CPU, memory and data, with no usage or time line

## 1.2.8 - 2026-12-09

- `shift+↑↓` scroll the conversation, for keyboards without `pgup`/`pgdn`
- Windows such as Launch, share, prompt writer, settings and disk cleanup take `/` commands instead of letter keys
- A plan prompt lists numbered choices: approve, approve and accept edits, keep planning with a note, keep planning
- The input field drops the row name at its start; an empty field shows a placeholder for the selected row

## 1.2.7 - 2026-12-09

- Workers reach every host by default; the proxy blocks only payment, mail, deploy and upload hosts
- `jazari.egress` set to `allowlist` brings back the strict allow list of hosts
- `ctrl+o` moves the focus between the sidebar and the content; `↑↓` move in the side that has it
- Touch ID is off by default; turn it on in Settings (Safety, Touch ID) or with `"touch_id": true`

## 1.2.6 - 2026-12-09

- The product rows under jazari build line up with your own session rows in the sidebar
- The newest `/system` card updates live while it is the last message of the chat
- `/clear` keeps the old conversation, and `/resume` lists earlier ones and loads one back (`/chats` on jazari build)
- A task for a plain `engineer` gets a speciality from its words, or from the role that built the work

## 1.2.5 - 2026-12-08

- `tab` on an empty field goes to the next question or approval that waits for you, oldest first
- jazari watch shows an inbox of everything that waits for you, with jazari's chat under it
- On jazari watch, `↑↓` select an inbox item, and `enter` goes to it; the sidebar count is the total
- `shift+tab` switches the Build view's pane and a team's Roles box, which `tab` did before
- A session can send your short answer (yes, no, an option's number or label) with `--question <id>` of jazari's question
- A short answer goes only to the task's current question, and only when that question offered it
- jazari's chat engine decides routine build questions as the product's role and records an ADR; only hard lines reach you
- A session message about a build question names the chat question's id, for `--question`
- When the chat engine can't decide, the fixed rule decides routine questions, so an outage adds no stop
- `/retry` on a task that waits in the queue for another task ends the wait and runs it
- A hard-line question keeps the worker's options and recommendation, and no automatic path answers it
- The routine check judges what the chosen option does, not the words of the question
- The first time a task fails 3 times, the team takes smaller steps by itself; you are asked only if that fails too
- A run that runs out of turns moves the next run down a model step and gives it one step to do
- A fix task's brief starts with what to fix; the original spec is reference only
- A fix of docs only runs on Sonnet with half the turns
- A task that waits for jazari tasks waits in the queue behind them
- A worker can ask several questions at once; one answer covers them all

## 1.2.4 - 2026-12-08

- The questions and approvals of jazari's workers dock over the input field: numbers pick, "Type something" answers
- On a team row the box shows the team's task; on jazari build, the oldest waiting task
- The header names a team's waiting task, such as `shop #9 (approval)`
- jazari's replies show inside the selected row's conversation
- `/connections` on jazari build shows what jazari is connected to
- `pgup`/`pgdn` scroll a task's details on jazari build
- The Build view's own command line, chat and letter keys are gone; the input field and `/discuss` do their work
- A background shell leaves the working line when it ends, also without a notification
- The working line no longer says "waiting for your prompt" while the session works
- The input field is a box like Claude Code's prompt: several lines, `shift+enter` (or `\` + `enter`, `option+enter`, `ctrl+j`) for a new line
- The input field takes Claude Code's line keys: `ctrl+a/e`, `ctrl+k`, `ctrl+u`, `alt+b/f`, and `↑↓` between lines
- The selected sidebar row starts with `›`, and an approval shows as `!`; the sidebar stays down to 100 columns
- A docked question hides the summary box, and its keys show once, in the footer, with the real number range
- jazari watch counts your waiting sessions; jazari build counts every worker task, the products' tasks included
- The dashboard no longer captures the mouse: a drag selects text, and the keyboard does the moving; `/mouse` is gone
- A waiting build task shows one clear question: why it asks, the options with what each does, the recommended one first
- The team row shows the question itself, never the first words of a worker's report
- A task that waits for other work shows "waiting for #N", is not counted, and runs again when that work is ready (3 times at most)
- Questions in a repo file (Q1, Q2 …) get one tab each in the question box; the answers go as one
- When jazari finds why a task is stuck, its proposed answer becomes the recommended option, in the dashboard and in Telegram
- Telegram question cards mark the recommended option and say that a plain reply is your own answer
- A question that was cut short in the store shows in full, from the questions file on the task's branch
- A question box that is taller than its room scrolls with `pgup`/`pgdn`

## 1.2.3 - 2026-12-08

- Type `/` for a menu of the selected row's commands, as in Claude Code: it filters as you type, tab completes, enter runs
- `/info`, `/system` and `/sessions` put a card into the conversation
- A session's last reply is marked when it stops: needs you (amber), done (green), stopped (red), work goes on (cyan)
- The background work that still runs shows under the last reply
- A working session's conversation ends with a spinner line: what it does now and for how long
- A waiting question or permission prompt docks over the input field; number keys pick an option
- `(Recommended)` options show in green
- On jazari watch and jazari build, the chat reads every session; on a session's row, text goes to that session only
- `/attention tint|frame|off` changes how a wait shows
- The dashboard has no single-letter keys: every letter types; actions are `/` commands such as `/reply`, `/copy` and `/stop`
- `ctrl+o`, `ctrl+y`, `ctrl+x` and the single keys after esc are gone; esc on an empty field goes back to the conversation
- Windows that are lists (usage, disk, settings, board, details) keep their own keys while open

## 1.2.2 - 2026-12-08

- The dashboard has a sidebar: jazari watch, your sessions, jazari build and its products
- The right pane shows the selected row's conversation; other windows open over it, and esc goes back
- `↑↓` on an empty field and `alt+↑↓` everywhere move between rows; a click selects a row; `ctrl+b` hides the sidebar
- When something waits for you, the frame and the header turn amber, and the terminal background and window title change
- The `attention` setting chooses the signals: `tint` (default), `frame` or `off`
- The mouse is captured by default, so that a click selects a row
- The usage line sits under the input field: the selected session's context, and the account's newest 5h and 7d usage

## 1.2.1 - 2026-12-08

- New setting `weekly_pace`: turn it off and jazari can use the 7-day window up to the 7-day cap or the plan's reserve. It is a Settings row and a request, with temporary forms such as "until Friday"
- Turning the weekly pace off asks for Touch ID. `jazari build limits` shows `weekly pace: off until …`

## 1.2.0 - 2026-12-08

- The next run's prompt lists the commits that an unfinished run kept, and what that run had not done yet
- After a run that reached its turn limit, the next run gets half as many turns again (at most 75), once
- After you answer "Smaller steps", the next run does one small step, skips the docs and does not read the whole project again
- jazari no longer starts a worker on a task branch that conflicts with main. It asks you: start again from main, cancel the task, or keep the branch
- "Start again from main" makes a new branch from main. The next run's prompt lists what the old branch tried and the main commits that change the same files
- A task that waits for this choice counts no failed attempt and does not move to a stronger model
- After you answer "Explain the blocker", the next run reports the cause at once. It writes no notes or docs
- If that run reaches its turn limit before its report, its last words go to you in the question
- A temporary setting can end `until 6pm`, `until tomorrow` or `until Friday`, in plain English and in `/setting`
- The chat is now told the details that each action needs, so a question such as "is the queue in the right order?" gives a priority change that a yes can run
- Ask a question in any window, such as "why is #119 blocked?". The chat reads jazari's state and answers with the cause and numbered questions
- While the chat reads, the strip over the input field shows each step, such as "reading the report of #119…"
- Answer the numbered questions with "1 yes 2 no" or "yes to both". A yes runs the action with the same checks as a typed request, and in Telegram it runs only that action with its own details
- Each numbered question shows the line "A yes runs: …", which code writes from the action
- The chat is told the details that each action needs, so "is the queue in the right order?" gives a priority change that a yes can run
- "standing rules" lists the chat's rules, and "remove rule 2" removes one
- The Build chat reads jazari's state in the same way. Its proposals are buttons that you pick with alt+1-3
- A blocked or failed task whose branch is behind main gets main merged in, checked and run again, with no tap and with the dashboard closed. `chat_auto` turns this off
- A branch that renames `team/checks.sh` or `team/EGRESS` is not updated on its own
- When that fix does not apply, the chat finds out on its own why the task is stuck. Its answer shows as a note in the dashboard
- The chat can wake the supervisor so that it decides again at once, and restart the background services on this version. The auto list runs both with no tap
- In the dashboard, "run the checks on #119" and "update the branch of #119" run on their own and report when done
- The strip over the input field shows a short note when something needs you: a blocked or failed task, a wait of the supervisor, or a session that waits 2 minutes. "what happened?" lists all notes
- Notes also tell you when usage nears its stop, a follow-up starts before a milestone task, main moves under a waiting branch, a session request waits, or the supervisor's decision is out of date
- A note about a duplicate task asks "Cancel #104?". A note about the queue order asks to move the task to the top
- Telegram gets a message only when you must decide: a question, a task that waits for you, a fix that failed twice, or a wait that only a higher cap ends
- A plain message in Telegram goes to jazari's chat, which reads jazari's state and answers; reply "1 yes" or "1 no" to its numbered questions
- `/setting chat_budget_5h` and `chat_budget_7d` cap the chat's own tokens (400k per 5 hours, 1.5M per 7 days); `chat_auto` turns its own fixes on or off
- `jazari build evals --chat` runs 4 scenarios of the chat on Sonnet and Opus and prints a score for each
- At the computer, jazari's chat can message, wake and stop your sessions: one `y` on a card acts on each session that the card lists, and the card shows the full text and marks text that came from a log or a report
- Requests from your sessions that wait for you show as numbered questions in the chat
- The request `wake` tells an idle session to go on with its work
- Every dashboard window has an input field at the bottom: type what you want in your own words, such as "stop this" or "usage"
- jazari matches most requests with no model call, asks for each missing detail, and asks before it changes anything
- At your computer, a request that you typed exactly, such as `stop this` or `cancel task 12`, runs without a second y/n; `ctrl+x` and `S` still ask
- Change a setting or a cap in your own words, such as "set the usage block to 95%"; a looser change asks for Touch ID
- A change can be temporary (`/setting usage_block 95% until 13:00`, `for 2h`, `until reset`, `until 6pm`, `until tomorrow` or `until Friday`); jazari puts the old value back on time
- The Build chat offers a setting change as a card with Run it, and never tells you to run a command
- The Settings view has rows for the 5-hour and 7-day caps and the token caps in the Build area. They show the plan default, take a value or `off`, and ask for Touch ID for a higher cap
- Each session that does not work shows why it stopped: the reason, 5 lines of where the work stands, what waits for you and how to go on
- The reason shows on the session screen, in the details, above the last reply and as a few words in the list row
- The Build view shows the same summary in the details of a done, failed, blocked or paused task
- Near the usage limit, sessions keep working; the note no longer makes every session stop and write a handoff
- jazari asks for a handoff only when a session's context has 200,000 tokens left or fewer and heavy work is left
- `jazari watch usage-guard --handoff-left <tokens>` sets that level
- A session that the usage limit stopped is woken after the reset and goes on in the same session, also after the real limit
- A session that got the usage note and then finished its work is not woken after the reset
- A background watcher from an older jazari now restarts by itself after an update, so the wake after the reset works
- `jazari handoff` saves a handoff and `jazari resume [<id>]` starts it, for sessions and builder tasks
- `jazari resume` with no id starts the newest handoff of this folder, or shows a short list
- "resume my last handoff" starts the newest handoff in a new terminal, at the computer
- A handoff records its session, its folder and its builder task
- A session can no longer save a handoff in another session's name through `CLAUDE_CODE_SESSION_ID`
- `jazari build handoff` still works for one release
- The usage limit notes now say `jazari handoff` and `jazari resume`
- A waiting supervisor decides again within 5 seconds when you change a cap, the plan, a saved token or a product's mode, instead of sleeping until its old wake time
- `jazari build service install supervisor` on a loaded service waits until the old one has exited, then loads the new one, instead of failing with "Bootstrap failed: 5"; a failed load leaves no service file behind; the restart after `jazari update` uses the same steps
- `jazari build limits` shows the share of the 5-hour window of each model (Haiku, Sonnet, Opus, Fable): what one run takes, whether it fits, and when the window resets; the JSON has a `models` list
- The limits text in the Build view wraps to the box width, so the reason jazari would wait is no longer cut off
- `jazari build events [--since <id>] [--follow]` prints what changed in the team's work
- `jazari build checks <task> [--merged]` runs main's checks on a task's branch; `priority <task> <n>` reorders the queue with an audit entry
- A follow-up task that a worker queues never gets a higher priority than its milestone task
- `task` and `idea` say when an open task of the same product looks the same
- A task report says when the task's branch is behind the base branch by N commits, and which files conflict with it
- `jazari build tasks` shows when a waiting or queued task's branch is behind main or conflicts with it
- A question or approval from the team now opens with the decision, one line of why, the 5 lines that failed and numbered choices; the log, summary and brief show only on request
- A task that keeps failing offers to allow a host that the proxy refused, and its Telegram card has no raw log
- Desk hours (`jazari build desk`, Settings): on your own account, jazari starts only urgent work while you work at the desk
- Outside desk hours, jazari works up to 95% of each usage window, and it times its night work so that a fresh 5-hour window starts at desk start
- jazari keeps 7-day room for the office days left before the window resets, from your own measured use per office day (15% until it knows)
- `--override today|on` lets jazari work in desk hours too; `/limits` says when the override is on
- `jazari build desk` with an option asks for Touch ID, and a session can't change the desk hours
- Telegram acts only on jazari's sandbox work: never on a session that you started, and never on your computer outside the sandbox
- The Telegram message about closing apps now only lists them: close them at your computer with `jazari watch focus`
- Telegram refuses a request that names `team/checks.sh` or `team/EGRESS`
- Settle buttons of a discussion run only commands that Telegram is allowed to run, never an approve or a deny
- `/lock` in Telegram (now in its "/" menu) locks Telegram control at once; only the computer can unlock it
- Telegram's menu shows only /status, /tasks, /help and /lock; plain messages such as "pause task 4" match with no model call
- `/pause_task 4` holds one task until `/resume_task 4`, and `/close <product>` hides a product and stops its tasks; its repo and data stay
- jazari deletes a code and PIN that you send to Telegram when no request waits, and never keeps them
- A request from a session can be confirmed in Telegram only in away mode, with the authenticator code and your PIN in one message
- While the supervisor is stopped, the Telegram bridge sends the waiting cards itself
- Your Claude Code sessions can send the builder instructions: `jazari build link`, then `note`, `answer`, `stop` and more with `--quote` and your own words
- A high-risk build command from a session (approve, retry, new work, settings) needs your Touch ID, or your authenticator code at the computer
- A second high-risk request from a session within 2 minutes waits in the Build view, where `y` confirms it, instead of being refused
- `jazari build confirm|refuse <id>` and `jazari build inbox` handle the requests from sessions that wait for you
- A linked session gets a blocked task's short question or approval; a task's next run reads its notes, with your words kept apart from the session's
- `jazari build totp setup` shows an authenticator key as a QR code; `jazari build pin` sets the PIN for Telegram confirmations
- `jazari build away [12h]`, `lock`, `unlock` and `lock --rotate` control what Telegram may confirm
- Without Touch ID, stopping the supervisor while tasks wait, closing a product and an autonomous run ask for your authenticator code, in the dashboard and in the build shell
- The Touch ID text of a session's `limits`, `new` or `task` shows every option, and what runs is exactly that text
- A session's `usage-guard --handoff-left`, `--cancel` or `--resume` asks for your yes first
- `pause-task`, `resume-task` and `close` from a session go through the same checks as the other build commands
- In the `bypassPermissions` and `dontAsk` modes, jazari refuses the build shell from a session
- `jazari ask` and the build shell from a Claude session only read, also when the session gives them a terminal
- Messages (`jazari watch tell|say`, and `jazari build answer`, `approve`, `deny`, `cancel`, `pause`, `messages`) still run at the usage limit and past the context block
- `jazari watch tell` between sessions: the same text once an hour, at most 30 messages an hour from a session and 10 to a session
- The `watch tell` limits count every caller, not only a known session
- A session asks you before it writes Claude Code's transcripts or session files
- Host git commands run no git-lfs filter, so a worker's `.lfsconfig` can't make the host fetch
- The Build view lists the requests from sessions that wait for you: `y` confirms one, `n` refuses it; halted threads and Telegram confirmations show there too
- The header says when away mode is on or Telegram control is locked, and how many session requests wait
- Enter on a session opens its screen: its conversation, what waits for you, and a field that talks to the session
- `→` on an empty field opens a session's details; `ctrl+o`, `ctrl+y` and `ctrl+x` read the last reply, copy, and stop
- `o` and `ctrl+o` show the last reply in the session box, grown upward, and no longer draw over the session list's header
- `esc` on an empty field gives single keys (`j k i o y x X r t q`); the old keys such as `u` and `B` are now requests and show a note
- `ctrl+v` in the input field pastes an image (or drag an image file); `backspace` removes its chip
- On a session's screen the image goes to the session; elsewhere it goes to Claude in the conversation
- The request "show the chat" opens the whole conversation with jazari; it replaces the Help window (`?`)
- Every key works on a laptop keyboard without PgUp, PgDn, Home, End, Delete or F keys: `J`/`K` scroll boxes, `g`/`G` jump to the top or the bottom, `shift+↑↓` scrolls while you type, and `ctrl+a`, `ctrl+e` and `ctrl+d` edit a text box
- Every box that scrolls shows a scrollbar on its right edge when its content doesn't fit
- `jazari ask "<request>"` does what you ask in plain English, such as `jazari ask "pause the build work for 2h"`; a change asks y/N first
- Most `jazari build` commands and some `jazari watch` commands are hidden from `--help`; they still work for one release
- A settle button of a discussion runs only an answer, idea, task, feedback or preference, and shows "A yes runs: …"
- Making a looser temporary setting permanent or longer, or a temporary change of more than 7 days, asks for Touch ID
- An end time more than 6 days away shows its date
- A session can name only itself with `--session` in `jazari handoff` and `jazari handoff close`
- `jazari resume --account` from a session asks first, and uses only the account that jazari would pick itself

## 1.1.23 - 2026-12-07

- A failed task run keeps its commits, so the next run continues from them

## 1.1.22 - 2026-12-07

- At the usage block, jazari now refuses only heavy work: builds, test runs, installs, containers, new subagents and web research. Small steps go on until the handoff reserve; then only reading, searching and the handoff run
- `jazari watch usage-guard --reserve <points>` sets the handoff reserve (default 1 point, plus 3 minutes of use at the current rate); also in Settings
- A limit reset on claude.ai ends the usage block at the next status line report, and sessions that stopped at the limit go on without waiting for the old reset time
- After you switch Claude accounts with /login, the dashboard and the usage guard drop the old account's usage limits within a second, without a restart
- `jazari watch carry <session>` copies a session without its thinking and resumes it, after a switch to another Claude account; such a session gets a note with the command
- `jazari watch status --format json` has a `note` field for each session

## 1.1.21 - 2026-12-06

- `:` in the dashboard: ask jazari in plain English, such as "start a new product" or "add my project"
- jazari asks for each missing detail, such as the folder and the name, then shows the command with a Run it button
- `/clean`: how full the disk is and what can go; "Free" removes only caches that rebuild themselves
- Telegram: a plain message gets a plain chat reply, without the `M25 · message` line or command tips
- A one-off note such as "I'll allow GitHub tomorrow" is no longer saved as a preference
- `jazari build audit` and the supervisor no longer report a changed audit record when a timestamp reads back one bit off

## 1.1.20 - 2026-12-06

- `jazari build status`, `/status`, `jazari build limits` and the Build view show the error that stops a product's work, such as a missing Docker
- `jazari build connections` and the Build view have a required Docker row with the exact fix
- When Docker is not installed, the error says so, in place of "is Docker Desktop running?"

## 1.1.19 - 2026-12-05

- Every popup window lists its own keys on its bottom border, so you don't need to look at the footer
- In the Help window, `ctrl+l`, `/clear` or `/new` starts a new chat, and the chat's title line shows `ctrl+l`
- Help answers give one clear path to your goal, with no extra options, and say how to handle a token or a deletion safely
- Help answers questions about a single key, such as "what does S do?"
- The Telegram docs show how to create a bot safely, replace a bot, and what to do when a token leaks
- `jazari uninstall` also stops and removes the background services, and prints the command to finish if that fails
- `jazari build telegram token <name>`, or `t` in the settings view's bot list, saves a new token for a bot after `/revoke` and keeps its pairing
- The usage limit guard sees the usage of jazari's own Claude runs, such as the Help chat and the help eval
- A session that shows older, lower usage figures no longer hides a higher figure from the usage limit guard
- At the usage block level, jazari starts no Help chat, share draft, clean judge or prompt draft
- The help eval stops at the usage warning level and saves the cases that ran
- A session that stopped at the usage limit continues by itself after the reset, also with the dashboard closed
- The dashboard shows such a session as waiting for the usage reset, then as resumed
- "Resume after the reset" in Settings, or `jazari watch usage-guard --resume off`, turns it off
- A worker run that the usage limit cuts off goes back in the queue without a failed attempt
- A usage warning (`allowed_warning`) no longer counts as a refused run
- After the usage reset, a session whose context is at the handoff warning starts again from its saved handoff, and the old session ends
- A session near its context limit with no handoff is asked to write one first when it continues after the reset
- With automatic switching on, that fresh session starts at once on another saved Claude account
- `jazari build handoff resume <id> --account <token>` starts a handoff on a saved Claude account
- The session list and the Build view show what jazari will do after the reset, before it happens
- `C` on a session, or `jazari watch usage-guard --cancel <session>`, cancels it for that session

## 1.1.18 - 2026-12-05

- `?` opens a Help window: the keys of the view, and a chat that answers questions from jazari's docs
- `jazari help "<question>"` answers a question about jazari in the terminal
- The Build view shows what jazari is connected to: the Claude Code account, Telegram and the background supervisor, each marked required or optional and OK or missing, with the fix
- `L` in the Build view opens the Connections box: every saved token and bot, how the supervisor runs, its log, and where jazari keeps its data and hooks
- `jazari build connections` prints the same facts, and `--format json` prints them for tools
- jazari keeps a change that you save to `~/.claude/settings.json` while it edits the file
- A Claude Code session can run `jazari install` and any `--help` without a prompt; `jazari uninstall` still asks

## 1.1.17 - 2026-12-05

- `S` in the Build view starts and stops all of jazari's work: the tasks and Telegram in both directions
- On Linux, the supervisor runs as a systemd user service, so it keeps running after the dashboard closes
- Add Claude tokens and Telegram bots, choose the one in use, and pair a Telegram chat in the settings view (`,`)
- On Linux, secrets go to GNOME Keyring or KWallet directly, with no `secret-tool` to install

## 1.1.16 - 2026-12-05

- `jazari update` works when the GitHub API refuses requests because of its hourly limit
- On Linux with a desktop, the Build view's `S`, `/new`, `/idea`, `/task` and approvals ask for your password in the polkit dialog

## 1.1.15 - 2026-12-04

- On Linux, Claude tokens, Telegram bot tokens and the paired chat are saved in the Secret Service (GNOME Keyring or KWallet)
- `add` with the token already in its environment variable saves the name instead of failing

## 1.1.14 - 2026-12-02

- While Claude writes a prompt or skill, `m` hides the writer; `n` on the session list opens it again
- While Claude drafts a share line, `m` hides the share view; `p` on the session list opens it again

## 1.1.13 - 2026-12-02

- Sessions that jazari starts choose each subagent's and teammate's model and effort from the job
- An agent team's lead shuts each teammate down once its result is accepted, and again before the final report
- An agent team's lead no longer merges on its own: the project's rules and you decide when work is pushed or merged
- Teammates ask the lead for a file outside their list, and go on with other work while they wait
- `c` keeps the last ticks for a project that has a saved set
- The first `c` ticks every built-in prompt and skill
- Each task gets its model and effort from its kind, size and risk, on the plan of its token
- A failing evaluation, check or fix round moves the next run of a task to a stronger model
- Near the usage caps, a task waits for its own model and never runs on a weaker one
- Evaluation results move the model of each kind of task up or down; this replaces the per-role upgrade
- The Build view and `jazari build tasks` show each task's model, effort and why
- A session stays ACTIVE while its teammates, subagents or background shells still run
- After an approval, a session shows ACTIVE when the approved command starts, not when it ends
- Disk cleanup keeps build output only while a build uses it, not while a session works in the project
- Build output of a project in use is tier B, and Rust's incremental cache is tier A
- A Rust build folder is freed with `cargo clean`, also a shared one such as `.claude/team-target`
- Dev servers such as `next dev` and `vite` keep their build output, like a build does
- `y` in disk cleanup copies a path with a space in quotes, so it pastes as one path
- A drag selects text in the dashboard by default. `M` in the list, or the Mouse setting, switches to wheel scrolling
- The dashboard asks for a larger window when the terminal is under 100×24, instead of drawing a cut layout
- The pinned window cannot be resized smaller than its text, and its text follows the window's width

## 1.1.12 - 2026-12-02

- `S` in the Build view starts the supervisor after Touch ID, or stops it after the running task
- The pinned window labels the machine's line `system`, like the `jazari` line under it

## 1.1.11 - 2026-12-01

- `F` in disk cleanup frees all of tier A and tier B at once
- `jazari watch clean --quick` frees all of tier A and tier B from the terminal
- Automatic cleanup can start at the notice level: `jazari watch clean --auto-from notice`, or a row in the settings view

## 1.1.10 - 2026-12-01

- The pinned window leaves a gap between the machine lines and the context line
- Disk cleanup shows the result of a removal only when it is done, never next to the spinner
- With automatic switching on, a Claude token keeps the work until it hits a hard limit; being ahead of the weekly pace no longer moves work
- jazari's own model calls (sorting, discussions, judge checks, learning, retro) count against its token caps
- A task run that crashed or timed out counts the tokens it showed, or its estimate when it showed none
- The disk cleanup view lists only what can be freed; the "Not explained" folders stay in `jazari watch clean`

## 1.1.9 - 2026-12-01

- `D` opens the same disk cleanup view again while it still removes items, so the queue and progress stay
- Disk cleanup: `y` on a report-only item copies its command or path
- The pinned window leaves an empty line between the sessions and the machine lines
- Disk cleanup's group titles say plainly whether each group is safe, what you lose, and who removes it
- Disk cleanup: `space` ticks an item, `a` ticks a whole group, and `enter` removes all ticked items after one question
- Disk cleanup keeps working while it removes items: it shows how many are done and what was freed, and more removals wait their turn

## 1.1.8 - 2026-12-01

- The pinned window lists only sessions that work or need you; idle and ended sessions are left out
- The pinned window shows the machine and jazari's own use in two short lines, with context and the 5-hour limit at the bottom
- `jazari build claude`: save several Claude tokens, set their order, mark one "don't use", or remove one
- Automatic token switching (off by default): when the first token is full, the next task runs on the next one
- jazari's own model calls (sorting, discussions, judges, retro) run on its Claude token in use
- The scheduler picks the token for each task: each token has its own usage, refusals, plan, caps and budget
- A refused run stops only its own token; the work goes back to the first token after its window resets
- The plan's reserve for your own sessions is kept only on a token marked `--mine`
- `/limits`, `/status` and the Build view name the Claude token in use and show one line per token
- `jazari build telegram bots|add|pair|use|remove`: save several Telegram bots and choose the one in use
- A bot switch moves the open cards to the new bot; a running bridge follows at its next round
- Settings view: rows for the Claude tokens, automatic switching and the Telegram bot
- Usage limit guard: at 90% of the 5-hour or 7-day window, each session is told once to write a handoff
- Usage limit guard: at 98%, only reading, searching and the handoff run until the window resets
- `jazari watch usage-guard` shows the usage and sets the levels (`--warn`, `--block`); Settings view has both rows
- jazari estimates each task's tokens from earlier runs and starts only work that fits in its token caps
- A task that doesn't fit waits for the reset with a reason; smaller tasks and urgent fixes can go first
- `/limits`, `/status` and the Build view show the token budget left, the next reset and why a task waits
- Build view: a "Now" line says what the supervisor does, and each task shows its step or why it is blocked or failed
- Build view: `esc` and `B` leave the view while a `/` command runs; its reply shows when you open the view again
- An empty session list shows a "Next" block: the Build view, `jazari build new` and `jazari build telegram pair`
- The `c` launch list shows "Working with jazari · always on" as a locked row
- Disk cleanup: one line says how much disk is used, how much jazari found, and how much is not explained
- Disk cleanup: a space map lists the largest folders that no item explains
- Disk cleanup view (`D`): the summary line and the space map show too; `R` also measures the home folder again
- Disk cleanup: build output in old worktrees can go, even when the worktree itself is kept
- Disk cleanup: more caches, old Xcode device symbols, unused Hugging Face models, Ollama models and unavailable simulators
- Disk cleanup: Docker Desktop's disk image, and build output kept for a busy project, are reported with their size
- `jazari --help`, `jazari watch --help` and `jazari build --help` list the most used commands first, with a "Start here" line
- The README is now a short front door, and the full guide moved to the `docs/` folder
- A command piped into `head` no longer prints a panic when the pipe closes, and exits with code 141
- `/discuss #24` or `/discuss <text>`: talk a task or a product through with follow-up questions
- A discussion offers up to 3 ways to settle as buttons: answer the task, add an idea or a task, or save feedback or a preference
- `/threads` lists the discussions, and `/done [settled]` closes the current one; they also work in Telegram
- The footer shows at most 8 keys, the most useful for the selected row first; `?` lists every key of the view
- `q` and `esc` go back one level in every view and box; only `q` on the session list quits jazari
- `esc` on the session list no longer quits jazari
- `enter` no longer closes session details or Build task details; `esc` or `q` goes back
- Every confirmation says what will happen: `y` confirms, and any other key cancels
- Build view: `n` denies an approval (`d` still works for this release), and `y` then confirms it
- Build view: one key picks an option, then Touch ID confirms it, with no second press
- Build view: on a computer without Touch ID, answers and picked options are sent and recorded in the actions log
- Disk cleanup: `c` asks Claude about the data-holding items after a `y`, because it uses Claude usage
- Disk cleanup: `R` rescans (`r` still works for this release)
- Prompt writer: `y` discards an unsaved draft, and any other key keeps it
- Build view: `c` opens a chat about the selected task, and `C` a chat about the product
- The chat view shows the discussion as a transcript, with an input box that is always ready
- In the chat view, `alt+1`-`3` settles with a button, `ctrl+t` lists the discussions and `ctrl+d` closes one
- Telegram: every card about a task has a 💬 Discuss button; a discussion never approves or answers by itself
- Telegram: a normal message goes into the discussion that you used in the last 30 minutes, with a header and a Done button
- Telegram: a reply to a discussion's reply or to an approval card goes into a discussion
- Telegram: a card or reply that you decide with a button loses its buttons and says what you chose and when
- Telegram: a second tap on an old button shows a short note and sends no new message
- Telegram: a discussion shows 👀 on your message while it thinks, with no extra message
- Telegram: question cards say "Or reply to this card with your answer"
- An answer from the dashboard, the shell, the command line or jazari also updates the Telegram card and says where it came from
- A task answers only once: a second answer from any place says "Already answered …" and changes nothing
- An old card's button never answers a newer question of the same task
- The Build view shows where a task's last answer came from, for example "Answered from Telegram"
- New names: `jazari build supervisor`, `jazari build job` and `/job`, `jazari watch answering on|off`; the old names still work
- `/cancel`, `/retry` and `/top` (and `jazari build cancel|retry|top`) cancel a task, queue it again, or move it to the top
- `jazari build ask <question>` asks about the work from the command line, like `/ask`
- `/status`, `/new`, `/idea`, `/task`, `/job` and `/retry` say when the supervisor is not running, and how to start it
- Commands that start work name the next command, and the command line names command lines, not slash commands
- `/idea shop …` asks "Is 'shop' the product?" when shop is not the current product
- An unknown product name gets the list of products, for example "No product named 'webb'. Products: web, notes."
- The product is optional in `jazari build idea|task|mode|feedback|auto-answer|ci`; `--product` names it
- `jazari build pause --for 2h` works like `jazari watch pause`, and `/auto-answer` works like `/autoanswer`
- `jazari build status`, `tasks` and `limits` take `--format json`, and every `jazari build` argument has help text
- Without Touch ID, an answer typed in the build shell is sent and recorded in the actions log; approvals still need it
- `jazari watch status` says "No live Claude Code sessions." when there are none
- `jazari install` ends with the next commands to run
- Fix: `jazari update --check` no longer changes Claude Code's settings
- Build view: an answer typed in the `/` line also works on a computer without Touch ID, and the actions log records it
- The background service and the build shell start the supervisor with `jazari build supervisor`, and the messages use `jazari watch answering on`

## 1.1.7 - 2026-12-01

- An agent team's lead spawns a teammate for each task and only manages, so its own tokens go to planning and checking
- At the disk warning level, jazari goes on to tier B (unused Docker images, idle node_modules) when tier A is not enough
- With automatic cleanup on, the disk warning lets sessions go on with their work, without a handoff
- `jazari watch clean --auto-clean-tier-b on|off` and a Settings row turn automatic tier B cleanup on or off
- Disk cleanup: `enter` on a report-only item shows if it is safe to delete, what happens, and how to free it yourself
- `jazari build ci <product> on|off`: jazari runs the product's GitHub CI on each task branch before evaluation and merge
- With CI on, jazari pushes only the task branch, sends a CI failure back as a fix task, and deletes the branch after the merge
- With CI off, the evaluator no longer asks for CI proof that a worker can't get

## 1.1.6 - 2026-12-01

- In the Build view's task details, `J`/`K` scroll and `g`/`G` jump, as in session details, and the details stay on their task when the lists reload
- Task details no longer show the summary a second time when it is also the question
- A worker run keeps its report when its background agents wake it again afterwards, so it no longer fails with "no summary"
- A task that failed 3 times asks how to go on with three choices, and one is marked as recommended
- A task title like "Day 1.2: split the README" becomes "Split the README (day 1, step 2)"
- A skill counts as loaded as soon as Claude calls the Skill tool, so the next step is no longer refused
- The skill check installs a missing skill, asks at most 2 times, and then lets the work go on with a warning
- A product's details show its roles and tasks in their own Roles box, which `J`/`K` scroll
- The team retro leaves out checks failures from before the current jazari version, so it doesn't propose fixes for solved problems

## 1.1.5 - 2026-11-30

- The session list puts a blank line above jazari's worker group, so the two groups stand apart
- A fix with no new commits still sends its branch through the checks and the merge, so the tasks that wait for it start
- Autonomous mode also runs its jobs while your tasks wait for an answer or for another task to be merged
- The session list shows one row for each of jazari's products, in place of one row for each worker run
- A product's row stays in the list while the product exists, and shows ACTIVE, IDLE or that a task needs you
- `enter` on a product's row lists its roles with their tasks, and its queued and blocked tasks
- On a product's row, `x` stops the run that works now, and `r` opens the oldest waiting question

## 1.1.4 - 2026-11-30

- `jazari manifest` prints jazari's commands, roles, scheduled jobs and team/ files (`--format json` for tools)
- `/run <job> [product]` runs a scheduled job now, such as `/run red-team`. `/run` alone lists the jobs
- `/run` queues no second copy of a job that is already queued, running or waiting for you
- `jazari build run-job <job> [product]` does the same on the command line
- The prompt and skill generator knows jazari's exact command, role and job names when an idea is about jazari
- A question to jazari about how to do something gets an answer with the exact command

## 1.1.3 - 2026-11-30

- The session list shows your sessions first, then jazari's worker sessions, each under a header with its counts
- The TYPE column is gone. A worker's role follows its name, and the details pane shows it too
- `w` hides or shows jazari's worker sessions in the session list
- A group's header counts its sessions that wait for your answer, also while the group is hidden

## 1.1.2 - 2026-11-30

- `team/checks.sh` gets its own path as `$0`, so a script that finds the project from its own folder works

## 1.1.1 - 2026-11-30

- In the Build view, `/` opens a command line for the same commands as `jazari build` and Telegram
- The command line acts on the selected product and shows it in the prompt. Only `/use` changes the current product
- A selected question starts the line with `/answer <task>`
- Long replies such as `/help` open a box that scrolls; `1`–`9` picks a choice that a reply offers
- `↑` and `↓` in the command line bring back the lines that you ran before
- Answers, approvals and new work from the command line ask for Touch ID, as the keys do
- The Build view keys `i`, `t`, `N` and `m` are gone: use `/idea`, `/task`, `/new` and `/mode`
- While a command runs, `esc` keeps the Build view open, so its reply is not lost
- `/new` from the dashboard puts git's error in the reply, so it no longer writes over the screen

## 1.1.0 - 2026-11-30

- The first `jazari build run` after this update checks the judges again, because the role files changed
- Every plan now keeps 30% of the 5-hour and 25% of the 7-day window for you (Max plans kept 10%–15%)
- A product with a `develop` branch gets jazari's work on `develop`, so `main` keeps only releases
- Each product's team folder is now `team/` (it was `company/`); move an existing folder with `git mv company team`
- The worker image has Rust with clippy and rustfmt, so products whose checks run cargo can build
- A task that asks about the same thing after 2 of your answers gets a "still blocked" card that lists them
- That card has no buttons, so the same answer is not sent again; jazari does not answer it by itself
- A blocked run that names no question (for example only "placeholder") counts as a failed run
- `jazari build run` shows a spinner with the running task and its time, so you can see that it works
- `jazari build limits --max-5h 40 --max-7d 30` caps jazari's usage; `--max-tokens-5h` caps its own tokens
- A token cap counts only jazari's task runs, and jazari checks it before each task starts
- The session list shows each run of a `jazari build run` worker, with its task as the name
- A new TYPE column says who runs a session: `you` or `jazari`, with the worker's role when wide
- `enter` and `o` show a worker's history, tokens and last reply from its saved run log
- `r` on a worker opens its question or approval in the Build view; `x` stops a running worker
- A stopped worker's task waits for your reply instead of running again
- `x` stops a worker only while Claude works on its task, and only one stop runs at a time
- Telegram and jazari share one command list; Telegram shows it as a menu when you type `/`
- `/help` shows the main commands and guides: `/help new`, `existing`, `answer`, `feedback`, `status`, `all`
- `/products` and `/use <product>`: commands use the current product when you don't name one
- Telegram has `/task`, `/tasks <product>`, `/autoanswer`, `/limits` and `/plan`; each reply names the product
- `jazari build products`, `use`, `status`, `pause` and `resume` do the same at the computer
- `jazari build --help` lists the commands in groups, with the first steps
- `jazari build` alone opens the build shell: it starts the supervisor and takes the same commands as Telegram
- The shell shows a status line, asks for Touch ID before answers and approvals, and `/quit` waits for the running task
- A plain message is sorted by one Haiku call: feedback, a question, an answer, an idea or unclear
- Only feedback is stored at once; an answer or an idea waits for your tap, and a question gets an answer
- jazari asks you before a Claude Code session opens the build shell or sets the plan
- Lines piped into `jazari build` can't pause, resume or set the plan, and the reply names the command line
- In the shell, y and n pick Yes and No only when the reply has a No choice
- `jazari build use`, `products`, `status`, `pause` and `resume` exit with status 1 when they fail
- `/ask <question>` answers from the data that `/status` and `/tasks` show
- Each message you send in Telegram gets an id (M41) and a status, kept on your Mac with no time limit
- jazari replies to your message with that id and status, and edits the reply as a run uses it
- A question card shows which message answered it, and says when your answer had no effect
- `/messages` and `jazari build messages` list your messages and what came of each; with an id, the full trail
- Forwarded and edited messages, photos, and taps or replies on old cards get the reason, and never run
- A Telegram reply to an open question card answers that card's task
- A command that Telegram refuses is listed as failed in `/messages`
- A card that Telegram did not take waits and is sent again, up to every 30 minutes
- Task reports list your messages about the task, with the run that used each one and its effect
- Secrets in feedback are redacted before they are stored

## 1.0.17 - 2026-11-29

- The red team proves each finding with an exploit that has a harmless control request; no proof means no finding
- Each red-team run first runs every earlier exploit again, then checks every route as 4 identities
- The blue team marks a finding fixed only when its exploit, run again, prints `safe`
- The security rubric and two new judge test cases check for these rules
- Team retro: every 7 days, jazari proposes up to 3 edits to roles or rubrics where reviews keep failing
- An edit that removes a criterion, changes a role's tier or fails the lint is dropped before you see it
- You accept or ignore the proposal; `retros/<id>.md` shows each change before and after
- An accepted proposal is applied before the next task and undone if a judge check fails
- `jazari build retro` shows the open proposal or the next retro; `--now` runs one at once

## 1.0.16 - 2026-11-29

- A skill can list the steps it must be loaded before: `metadata: jazari-load-before: "reply, commit, pr, markdown"`
- A session started with such a skill can't commit, write a PR or edit a .md file until the skill is loaded
- A long final reply without the skill blocks the turn end once, so Claude loads it and writes the reply again
- Easy English lists these steps; the Settings view has a "Skill timing check" row to turn the check off

## 1.0.15 - 2026-11-29

- `r` on a question opens a full-screen window like Claude Code's: tabs, option descriptions and previews
- In that window, `↑↓` moves, `enter` chooses, `←→` changes the question, and a Submit tab shows every answer before sending
- `o` shows the selected session's last reply on the whole screen: `y` copies it, `t` sends the next step
- The session panel under the list shows the first line of the last reply and how long ago it came
- Session details mark the session's latest reply as `last reply`
- Replies are kept up to 12,000 characters. A longer reply or report keeps its start and its end
- In the `t` message box, `ctrl+v` pastes an image from the clipboard; it shows as `[Image #1]`
- A pasted path to an image file attaches the image; Claude opens each image with its Read tool
- A cyan bar marks the selected row in every table, so the selection is easy to see
- A message (`t`) sent while a session works reaches it when the turn ends, also with no further tool call
- The session's history shows the messages you sent it from jazari, and whether the session has read them
- A message from a dashboard started with a relative path (`./jazari`) now reaches the session as yours
- Disk cleanup no longer removes a folder that is in use when the folder is reached through a link (`/tmp`, a linked folder)
- An edit or a shell command that writes to jazari's data through `..` or a linked folder now asks you first
- A jazari command run with a relative path (`./jazari`) counts from the session's folder, not the hook's folder
- A `/rename` shows in the dashboard at once, also for an idle session
- `y` copies the session name in quotes: `"fix login" (1234…)`
- An agent team's lead is told to lead: spawn teammates as the work needs them and shut them down when done
- On Windows, an edit of jazari's data is now caught when the data folder does not exist yet

## 1.0.14 - 2026-11-29

- Each build task gets a report when it is done, fails or waits for you: `jazari build report <task>` (`--ai` for sessions)
- `jazari build reports` lists the reports; `--path` prints a report's file path for citing it
- Your answers, approvals and denials are now in the audit record as `task.reply`, with secrets redacted

## 1.0.13 - 2026-11-29

- Messages (`t`) and answers (`r`) from a dashboard in a macOS Terminal window reach the session. Before, they failed
- If the session can't check the sender, the message arrives marked as not confirmed, and the sender is told
- `?` shows every key of the current view; a footer too narrow for all its keys ends with `? more`
- `jazari watch answer --on` adds jazari's answer hook back if it is missing, and `r` says when it is missing
- `,` opens a Settings view: every setting with its value; turning a protection off asks for Touch ID

## 1.0.12 - 2026-11-29

- Session details show the session's subagents; the separate subagents screen and its `tab` key are gone
- In the `r` answer box, `e` answers a question with your own text instead of an option
- The `r` answer box approves a plan (`y`, or `A` to accept edits) or sends it back with a note (`n`, `e`)
- A session shows IDLE after Claude stops one of its background shells; before, it stayed ACTIVE

## 1.0.11 - 2026-11-29

- `jazari watch focus` works when Terminal is the app in front, and offers small apps such as TextEdit and Preview
- The `c` picker ticks the project set of the selected session's folder, also for "File path only"
- `s` in the `c` picker saves the ticked prompts and skills as the project's set
- Session details show the project's saved set for a session that jazari did not start, marked "not confirmed"

## 1.0.10 - 2026-11-29

- jazari answers a worker's routine question with the worker's recommended option; risky questions still come to you
- `jazari build auto-answer <product> off` sends every worker question of a product to you
- A message you send a session is held by the dashboard or `jazari watch tell` and checked by the hook; inbox file messages are marked as not from you
- `jazari watch tell` in a terminal waits until the session reads the message (up to 10 minutes)
- A tell message that times out or is cancelled with Ctrl-C no longer shows as waiting in the dashboard
- A session's command asks about jazari's data folder only when it writes there, not when a here-document names `~/.jazari`
- The check for jazari commands in a session asks only about real commands, not about `jazari update` in a heredoc, PR body or quoted text
- The risk check no longer refuses a commit message or PR body that names `tmux send-keys`
- jazari's risk check runs before each tool call of a worker in its container; risky calls are refused and logged in the audit record
- Worker containers reach the network only through a proxy that allows the Claude API, package registries, GitHub and the hosts in `company/EGRESS`
- Each refused host goes in the audit record, and Telegram asks you once per product and host whether to allow it
- `jazari watch focus` frees memory on macOS: it lists apps with their memory and closes the ones you choose
- With `jazari watch focus --auto on`, jazari asks on Telegram which apps to close when memory is strained; nothing closes without your tap
- A refusal in a worker's run is audited only when the same check refuses the call again outside the container
- jazari removes the worker images of earlier versions when it replaces their containers
- `B` opens the Build view: products, tasks, and the questions and approvals that jazari's workers wait on

## 1.0.9 - 2026-11-29

- `r` answers a session's permission prompt or question from the dashboard; turn it on with `jazari watch answer --on`
- Each allow or answer from the dashboard asks for Touch ID or your Mac password first; on Linux the dashboard can only deny
- The risk check refuses commands that type keys into other programs, or that name the dashboard's answer socket or the message inbox
- Only the installed jazari updates the hooks in ~/.claude/settings.json; development builds and test runs never touch it
- A refresh replaces every hook that runs a file named jazari, so stray paths and unknown hook kinds are removed

## 1.0.8 - 2026-11-26

- `jazari claude` starts Claude Code here with the project's prompts and skills; `--pick` chooses them, `--team` starts a team lead
- `jazari build project` shows, edits, adds to, removes from or clears the prompts and skills saved for a project
- A handoff starts with the old session's prompts and skills plus the project's set

## 1.0.7 - 2026-11-26

- Every session jazari starts gets "Working with jazari" first; it is no longer a choice in `c` or `jazari build rules`
- Telegram controls only jazari's own work: /tell and /stop are gone, and the sessions you start yourself are controlled at your computer
- /status on Telegram shows products, tasks, usage and the machine's disk and memory; /pause and /resume pause only product work
- Notes from the sessions you start yourself (`--attention`) no longer go to Telegram; they still sound, notify and show on the dashboard

## 1.0.6 - 2026-11-26

- `jazari update` starts the background services again on the new version; a busy supervisor finishes its task first

## 1.0.5 - 2026-11-26

- `jazari watch tell` and `t` send an idle session a wake-up, so it can read the message now (macOS and Linux)
- After a handoff, the new session starts with the old session's prompts and skills, your defaults, and up to 3 that a small model picks for the next step (`--pick off` turns this off)

## 1.0.4 - 2026-11-26

- Values jazari saves in the Keychain no longer show in the process list while they are saved
- Ctrl-C or stopping the service lets the supervisor save the audit head before it exits; a second Ctrl-C stops it at once

## 1.0.3 - 2026-11-26

- `jazari update` adds the Claude Code hooks a new version brings, so context warnings, messages and stops work without `jazari install`
- A new session adds missing jazari hooks too; a hook you removed yourself stays removed
- settings.json is written in one step, and its backup is made only the first time
- `jazari build audit` finds entries cut from the end of the audit record, or a record written again
- `jazari build service status` shows a running service as running
- Telegram gets a message only when you must decide or act; ask with /status, /tasks or /prefs for the rest
- At 90% context a session must hand off: jazari refuses other tool calls until it does (`jazari watch context --block`)
- `jazari watch context --allow <session>` lets a session keep going past the block until its next compact
- After a handoff, the old session now ends; `--keep` keeps it

## 1.0.2 - 2026-11-26

- Telegram pairing codes are 10 letters and digits, and each chat gets one try
- `jazari build service install|uninstall|status` runs the Telegram bridge and the supervisor in the background on macOS, from login

## 1.0.1 - 2026-11-26

- Telegram message text no longer shows in the process list: curl now reads it on stdin
- Autonomous jobs no longer queue a reworded copy of work that was done in the last 30 days
- The dashboard restores the terminal when it is stopped by a signal or its tab is closed, so mouse moves are no longer typed into the shell

## 1.0.0 - 2026-11-26

- First release: jazari runs a small AI software company on your Claude subscription, and watches every Claude Code session on your machine
- `jazari build new <name> <idea>` plans a product (vision, roadmap, ADR, threat model), then builds it task by task with 37 AI roles
- Every branch passes harness-run checks, a secret scan, an independent evaluator, code review and security review before the merge queue merges it
- Workers run in a locked-down Docker container per product, in their own clone, and never see your repo or its `.git`
- Two modes per product: normal stops after your tasks; autonomous keeps hunting bugs, fixing vulnerable dependencies and improving UX
- Telegram: pair a chat, get short cards with buttons, answer questions, approve deploys, spending and contact with users
- jazari learns how you like the work done, adapts when you change your mind, and never learns a rule that weakens quality
- jazari sleeps until your 5-hour or 7-day usage window resets, keeps a share for you, and spreads the week evenly
- `jazari watch`: the live dashboard, usage history and reports, badges and a share card, and guards for disk, memory and risky commands
