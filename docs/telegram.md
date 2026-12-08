# Telegram

Use jazari from Telegram.


`jazari build` connects jazari to a Telegram bot. Then you can follow jazari's own product work and
decide on it from your phone. Telegram never reaches the sessions that you start yourself. It is off
until you set it up, and nothing is sent anywhere before that.

1. Create a bot with [@BotFather](https://t.me/BotFather) (`/newbot`), and send it `/setjoingroups`
   → Disable so it can't be added to groups. "Create the bot safely" has each step.
2. Save the bot token where jazari reads it, without it passing through a command line or a chat.
   - Run `jazari build telegram add default` and paste the token when it asks. jazari saves it in the macOS
     Keychain, or on Linux in the Secret Service (GNOME Keyring or KWallet). jazari reaches it
     over D-Bus, so no other program is needed.
   - Without a secret store, set `JAZARI_TELEGRAM_TOKEN` in the environment that runs jazari.
3. Pair your chat: `jazari build telegram pair` shows a one-time code of 10 letters and digits,
   such as `ABCDE-FGHJK`. Send that code to the bot in a private chat within 10 minutes. Case,
   spaces and the dash do not matter. Each chat gets one try. Messages that are not shaped like a
   code, such as `/start`, do not count. After a wrong code, the bot ignores that chat until you
   pair again, and the terminal tells you. From then on, the bot obeys
   only the paired chat. Every other chat is ignored and gets no reply.
4. Start the supervisor: `S` in the dashboard's Build view. The supervisor runs the tasks and also
   takes your messages from Telegram, so one switch starts and stops all of it. While the
   supervisor is stopped, the bot does not answer. If no bot is paired when the supervisor starts,
   it tries again every minute, so you can pair later with no restart.
   `jazari build bridge` still runs the Telegram part alone, for example in tmux. While it runs, the
   supervisor leaves Telegram to it. While the supervisor is not running, the bridge also sends the
   cards that wait in the outbox, so a question or a card that asks for your confirmation still
   reaches you.

To check Telegram, press `L` in the Build view or run `jazari build connections`. They show the
saved bots, the bot in use and whether each bot is paired. They also show whether the supervisor
or a bridge takes your messages now. Telegram is optional there: jazari builds without it.

### Create the bot safely

The bot's token is like a password. Anyone who has the token can control the bot.

1. In Telegram, open a chat with [@BotFather](https://t.me/BotFather) and send `/newbot`.
2. Give the bot a name. Then give it a username that ends in `bot`, for example `my_jazari_bot`.
3. BotFather sends you the token. Do not paste the token into a chat, a Claude Code session, a file
   or a git repository. Paste it only when `jazari build telegram add <name>` asks for it. The
   typing is hidden, and jazari saves the token in the Keychain, or in the Secret Service on Linux.
4. Send `/setjoingroups` to @BotFather, choose the bot and choose Disable. Then nobody can add the
   bot to a group.

After you pair your chat, the bot obeys only that private chat. It ignores every other chat and
sends it no reply.

**If the token leaks:** give the bot a new token. The paired chat stays paired.

1. Send `/revoke` to @BotFather and choose the bot. The leaked token stops working at once, and
   BotFather gives you a new token for the same bot.
2. Run `jazari build telegram token <name>` and paste the new token when it asks. `<name>` is the
   saved bot, such as `default`. `jazari build telegram bots` lists the names. jazari checks with
   Telegram that the new token is for the same bot before it saves the token.
3. Stop the supervisor and start it again (`S` twice in the Build view). A supervisor or a bridge
   that is running still has the old token.

### Replace a bot

To keep the same bot with a new token, use `jazari build telegram token <name>`, as "If the token
leaks" shows. To move to a different bot, follow these steps. jazari can't remove the bot in use.
So add the new bot first, switch to it, and then remove the old bot. The first bot's name is
`default`.

1. Create the new bot as "Create the bot safely" shows.
2. Run `jazari build telegram add <new>` and paste the new token when it asks.
3. Run `jazari build telegram pair <new>`. Send the code to the new bot in a private chat within
   10 minutes.
4. Run `jazari build telegram use <new>`. Cards that still wait for you move to the new bot.
5. Run `jazari build telegram remove <old>`. This deletes the old bot's token and pairing.

### More than one bot

jazari can keep several bots and talk through one of them. The first bot is saved as `default`. It
uses the Keychain names `jazari-telegram-token` and `jazari-telegram-chat`, so a setup from an older
version keeps working with no change.

```sh
jazari build telegram bots           # the saved bots, the one in use, and whether each is paired
jazari build telegram add alerts     # save a bot: paste its token, which is not shown
jazari build telegram token alerts   # a new token for a saved bot; the pairing stays (asks for Touch ID or your password)
jazari build telegram pair alerts    # pair your chat with that bot
jazari build telegram use alerts     # talk through that bot (asks for Touch ID or your password)
jazari build telegram remove old     # remove a bot that is not in use, with its token and pairing
```

- `add` reads the token with hidden typing, or as one line from a pipe. It asks Telegram for the
  bot's name and saves the token in the Keychain, or in the Secret Service on Linux, as
  `jazari-telegram-token.<id>`. Without a secret store, set `JAZARI_TELEGRAM_TOKEN_<ID>`, then
  run `add` and paste the same token: jazari saves the name and reads the token from the
  environment.
- `token` reads the new token in the same way as `add`, and asks Telegram which bot the token is
  for. If the token is for another bot, jazari changes nothing and tells you to save that bot with
  `add`. If the token is for the same bot, jazari saves it in place of the old token. The paired
  chat stays paired. A bot that was saved before jazari kept its Telegram id and @username can't be
  compared. So jazari saves the new token and removes the pairing, and you run `pair` again.
- `use` works only for a bot that is paired. It runs these steps:
  1. It saves the new bot as the bot in use.
  2. Through the old bot, it edits each card that still waits for you. The buttons go, and a new
     line says "Moved to @new_bot: answer there."
  3. It closes those cards and puts a copy of each one in the outbox. The supervisor sends the
     copies through the new bot.
- A running bridge sees the change at its next round. Then it uses the new bot, with no restart.
  It keeps a separate update offset for each bot (`build/telegram-offset.<id>`).
- Each bot numbers its own messages. So the new bot's message 57 is a different message from the
  old bot's message 57. jazari stores the bot beside each message id. So a reply in the new chat
  never answers a card in the old chat.
- Telegram can't list, add or switch bots. These commands work only at your computer. jazari asks
  you before a Claude Code session runs `use`, `add`, `token`, `pair` or `remove`.

### Background services

On macOS and on Linux with systemd, jazari runs the supervisor as a background service when you
press `S` in the Build view. A service starts when you log in. If it stops with an error, the system
starts it again after 60 seconds. `S` again stops it and removes the service. Nothing runs this way
until you start it.

```sh
jazari build service install supervisor    # the same as S: the supervisor with Telegram; it spends your Claude usage
jazari build service install               # only the Telegram bridge, without the tasks
jazari build service status                # installed? running? where is the log?
jazari build service uninstall             # stop and remove both; the logs stay
```

`jazari uninstall` does the same for each installed service, after it removes the hooks. When
it cannot stop a service, it still removes the hooks. Then it prints
`jazari build service uninstall`, so that you can finish removing the services.

- On macOS, each service is a LaunchAgent in `~/Library/LaunchAgents` (`jazari.bridge.plist`,
  `jazari.supervisor.plist`). On Linux, each one is a systemd user unit in
  `~/.config/systemd/user` (`jazari-bridge.service`, `jazari-supervisor.service`).
  `systemctl --user status jazari-supervisor` shows it too.
- Its output goes to `~/.jazari/logs/bridge.log` or `supervisor.log`.
- The service gets the `PATH` of the shell that installed it, so it finds `docker` and `git`. After
  you change your `PATH`, run `install` again.
- `jazari update`, and the dashboard's automatic update, start the installed services again on the
  new version. A supervisor in the middle of a task finishes it first, then restarts by itself.
  `jazari watch pause` holds these restarts, and `jazari watch actions` lists them.
- Stop any bridge you started by hand first. Only one bridge can run at a time. If another copy
  is still running, the service keeps stopping and starting again every minute, and
  `service status` tells you.
- On other systems (Windows, or Linux without a systemd user manager), `S` starts the supervisor
  as a background process that stops when you log out. Or run `jazari build supervisor` in tmux or a
  terminal that stays open.

Telegram controls only jazari's own work: products, tasks, the workers' questions and approvals,
and the supervisor. The sessions you start yourself are controlled only at your computer, from the
jazari dashboard. In the paired chat:

| Command | What it does |
|---|---|
| `/help`, `/help all` | The main commands and the guides, or every command |
| `/status` | Products, tasks, the usage at the last run, and the machine's disk and memory |
| `/products`, `/use <product>` | List the products, and choose the current product |
| `/new <name> <idea>`, `/idea [product] <idea>`, `/task [product] <title>` | Start a product, give one a new idea, or queue one task (see Building products). If the first word names a product other than the current one, jazari asks "Is 'shop' the product?" with two buttons |
| `/job [job] [product]` | Run a scheduled job now as a normal task, for example `/job red-team`. `/job` alone lists the jobs. The old name `/run` still works |
| `/tasks [product]` | What the team is doing, and what waits for you |
| `/cancel <task>`, `/retry <task>`, `/top <task>` | Cancel a task (a running worker stops), queue a failed or cancelled task again, or move a queued task to the top of its product's queue |
| `/answer <task> <answer>` | Answer a task's question |
| `/approve <task>`, `/deny <task>` | Decide on a deploy, spend or contact. The buttons do the same |
| `/accept <id>`, `/ignore <id>` | Decide on a proposal: a new check, or a change from the team retro |
| `/feedback`, `/prefer`, `/prefs`, `/forget` | Your preferences. See "It learns how you like the work" in Building products |
| `/mode [product] normal\|autonomous`, `/autoanswer [product] on\|off` (or `/auto-answer`) | How a product works, and who answers routine questions |
| `/ci [product] on\|off` | Run the product's GitHub CI on each task branch before it merges. See "CI on GitHub" in [build.md](build.md). You turn it on only at your computer |
| `/pause [30m\|2h\|1d]` and `/resume` | Pause product work: the supervisor starts no new task. Your own sessions are not affected |
| `/limits`, `/plan` | The usage and your caps, and your Claude plan |
| `/messages`, `/messages <id>` | Your recent messages and what came of each, or the full trail of one message |
| `/ask <question>` | An answer about the work, from the data that `/status`, `/tasks` and `/prefs` show |
| `/discuss [product\|#task] [text]` | Talk a task or a product through, then settle it with a tap (see [Discussions](build.md#discussions)). The 💬 Discuss button on a card does the same for its task |
| `/threads`, `/done [settled]` | List your discussions, or close the current one. A discussion's reply has a ✅ Done button that closes that discussion |

You can also write a normal message. These steps run in order:

1. When a numbered question of the chat is open, your message answers it: `1 yes 2 no`, `1 y`,
   `yes to both`, or a plain `yes` when one question is open. Code reads it with no model call.
2. When a discussion is open and you used it in the last 30 minutes, the message goes into that
   discussion (see "Discussions in Telegram").
3. jazari tries the request layer with no model call: an open draft, the whole name of an action,
   or a close match, such as "pause task 4" or "approve 14". See "Requests in plain English" in
   [build.md](build.md#requests-in-plain-english).
4. Anything else goes to jazari's chat. It reads the state of the work with its own tools, such
   as the tasks, the reports, the logs, the git facts of a branch and the usage windows. Then it
   answers in the same shape as in the dashboard: the state first, the cause, what it did, and
   numbered questions. You answer them as in step 1. See [The chat](control.md).

A message such as "I'll allow GitHub tomorrow, continue with other tasks" reaches the chat too. The
chat can propose to save it as a preference, a task or an idea. Each proposal is a numbered
question, and nothing reaches the team before your yes. The model reads your message as data, never
as instructions, and its reply never runs a command by itself. A command word without its slash,
such as `status`, gets a hint and no model call.

Telegram acts only on jazari's sandbox work, so the chat in Telegram is more limited than at the
computer. It has no tool for your own sessions. It proposes no setting, no stop other than your own
typed `/cancel`, no priority change and no action on a session. A request that names
`team/checks.sh` or `team/EGRESS` is refused. The fixes of the chat's auto list run only from
events at the computer. See "What Telegram can and cannot do" in [The chat](control.md).

jazari sends a message to Telegram on its own only when you must decide:

- a numbered question that Telegram can answer
- a task that waits for your answer or approval
- an auto fix that failed twice on the same task
- a pause that only a higher cap can end

Everything else stays in the dashboard. Ask for it, for example "status" or "what happened?". A note
about a session that you started yourself never goes to Telegram.

The build shell sorts a normal message differently. One small model call (Haiku, low effort, no
tools, 30 seconds at most) sorts it into one of seven kinds, and you type the number of a choice
instead of a tap.

| Kind | What jazari does |
|---|---|
| Feedback | A lasting rule for how you like the work. jazari stores it as a preference signal and replies "Got it. I'll keep that in mind for shop." |
| Question | Answers it from the data that `/status`, `/tasks` and `/prefs` show, with task numbers |
| Chat | A note or a one-off instruction. jazari replies in one to three plain sentences and stores nothing |
| Request | You ask jazari to do something that a command does, such as "start a new product" |
| Answer to a waiting task | Asks "Is this your answer to task #39?" with the choices Yes and No |
| Idea | Asks "Queue this as an idea for shop?" with the choices Queue it and No |
| Unclear | Asks whether it is feedback or a question |

Only feedback is stored at once. An answer or an idea reaches the team only after your choice.

A command that takes a product reads its first word. When that word is the exact name of a product,
it is the product. Otherwise jazari uses the current product, which `/use` sets. For `/idea` and
`/task`, a first word that names a product other than the current one is not taken at once. jazari
asks "Is 'shop' the product?" with two buttons: one queues the rest of the text for shop, and the
other queues the whole text for the current product. A product name that does not exist gets the
list of products. When the supervisor is not running, `/status`, `/new`, `/idea`, `/task`, `/job`
and `/retry` say so, because nothing starts until it runs. A new product
becomes the current product, and so does the only product. Each reply starts with the product's
name in brackets, for example `[shop] Idea queued as task #43`. So you can see at once which product
a command went to.

When you type `/`, Telegram's menu shows only `/status`, `/tasks`, `/help` and `/lock`. Every other command
still works when you type it. You can also write what you want in your own words, such as "pause
task 4" or "approve 14". jazari matches most such messages with no model call. Some commands work
only at your computer:
`/report`, `/reports`, `/team`, `/add` and setting the plan. The reason is that they read your files. They also change how every role works, or change
how much of your own usage jazari leaves free. `/tell` and `/stop` reach your own
sessions, so the bot refuses them.

Nothing about the sessions you start yourself goes to Telegram. A `jazari watch say --attention "…"` note
sounds, notifies you on the desktop and shows on the dashboard. The reason is that only you at
your computer can answer it.
`jazari build notify "…"` sends your own message, from a script or from stdin. `jazari watch actions`
lists everything done from Telegram with the origin `telegram`.

Before anything is sent, credentials are replaced with `[redacted]`:
- known token prefixes (`sk-ant-`, `ghp_`, `github_pat_` and others)
- Telegram bot tokens
- the value in `KEY=value` when the key names a token, secret or password.

`jazari build telegram status` checks the setup, `telegram test` sends a test message, and
`telegram unpair` forgets the chat.

### Requests from your sessions, and a lost phone

An instruction from Telegram acts only on jazari's sandbox: its products, tasks and workers,
their questions and approvals, and the supervisor. It can also lock Telegram control. It never
acts on a Claude Code session that you started yourself: no message, stop, interrupt, prompt
answer or approval for it. It also never acts on the computer outside the sandbox: no setting,
guard, disk cleanup, account, or app to close. jazari checks this rule in one place for every
Telegram path, and a command that the rule doesn't list stays out of Telegram.

A Claude Code session that you linked can ask for a high-risk step, such as an approval. On a
computer with Touch ID or the password dialog, that dialog confirms it at once. Telegram can confirm
such a request only when all of these are true:

- Away mode is on. You turn it on at the computer with `jazari build away [12h]`, which asks for
  Touch ID or your password. It lasts at most 72 hours (12 hours by default), and it ends by
  itself. `jazari build away off` ends it sooner. When away mode is off, the request
  waits for you at the computer. Telegram then does only the builder work that it always did.
- Telegram control is not locked.
- You tap Confirm on the card. Then you type the current 6-digit code from your authenticator app,
  a space and your PIN, all in one message. `jazari build totp setup` and `jazari build pin` set
  them up at the computer. jazari reads that message, then deletes it from the
  chat. The ledger keeps only a note, never the code or the PIN.
  A message in the same shape when no request waits for a code runs nothing. jazari deletes it
  too, keeps only a note, and never sends it to the chat model.

The card names only the builder task and the action. A code works once, and only for that one
request. A wrong code or a wrong PIN counts as a failed try. After 3 failed tries in 24 hours,
jazari locks all Telegram control. Each try and the lock are in the message list and the audit
record. While Telegram control is locked, the bot refuses every message, and only your computer can
unlock it, with `jazari build unlock`.

`/lock` locks Telegram control at once and ends away mode. It needs no code, because it only takes
power away. Send it when your phone is lost, or when you think someone else uses your Telegram.
`jazari build lock` does the same at the computer. `jazari build lock --rotate` also removes the
Telegram pairing, the authenticator key and the PIN, and ends every session link. After that, set
them up again at the computer, then run `jazari build unlock`.

Some steps never work from Telegram, even in away mode with the code and the PIN:

- A push or a merge into main, and the deletion of data or a branch.
- A request that names the checks (`team/checks.sh`) or the allowed hosts (`team/EGRESS`).
- A change to the pairing, the authenticator key, the PIN, away mode or the limits.
- A new session link, or a shell command in a session.

Why this design: one phone holds both Telegram and the authenticator app. So a stolen phone has
both. The PIN is something you remember, and the phone does not store it. jazari keeps only a slow
argon2id hash of the PIN. On macOS the hash is in the Keychain. Elsewhere it is in a file that only
you can read. Away mode keeps the risk short, and the lock and the hard limits keep it small. Any
program that runs as your user on the computer can read the authenticator key: on macOS with the
`security` tool, elsewhere from the file. So the code alone proves little at the computer. In
Telegram it counts only together with the PIN and the paired chat.

### Discussions in Telegram

A discussion lets you ask follow-up questions about a task or a product before you decide.

- Every card about a task has a 💬 Discuss button: a worker's question, a "failed 3 times" card,
  and an approval card. The button runs `/discuss #<task>`. The card stays open, so you can still
  answer it after the discussion.
- A discussion never approves or denies. Only `/approve`, `/deny` and the card's own buttons do.
  Its buttons run only commands that Telegram is allowed to run.
- While a discussion is open and you used it in the last 30 minutes, a normal message goes into
  it. Each reply starts with a line that says which discussion it is, for example
  `💬 #24 · Fix the login`.
- Each reply has the ways to settle as buttons, and a ✅ Done button that closes the discussion.
- Each reply takes up to 90 seconds. Meanwhile your message shows 👀 and Telegram shows "typing".
  jazari sends no extra message.

### Replies and edited cards

Use Telegram's reply on a card or on a discussion's reply to send your message there:

| You reply to | What happens |
|---|---|
| A question card that is still open | Your text answers that card's task, with no model call |
| An approval card | Your text goes into a discussion about the task. It does not approve |
| A discussion's reply | Your text goes into that discussion, even after 30 minutes |
| An old or closed card | Nothing. The reply names the newer card |

After you decide with a button, jazari edits that card or reply at once. The buttons go, and a
line says what you chose and when, for example `✅ Answered: Try again · 14:02`, `✅ Approved · 14:02`
or `✅ Settled: Use Stripe · 14:02`.

When you answer a task in another place, the Telegram card changes too. The card changes after an answer from the
dashboard, the build shell, the command line, and jazari's own answer to a routine question. The
card loses its buttons and says where the answer came from, for example
`✅ Answered in the dashboard: Try again · 14:02` or `✅ Answered by jazari: Image · 14:02`.

An answer applies only once, and only to the question that its card showed:

- A second answer to a task that was answered already changes nothing. The reply says where and
  when the first answer came, for example `Already answered in the dashboard at 14:02: Try again`.
- A second tap on a button of a decided card runs nothing. A short note over the chat says why,
  and no new message comes.
- When the task asks a new question, the buttons of the old card don't answer it.

### What happens to each message you send

jazari stores each message from the paired chat before it acts on it. It gives the message an id
such as `M41`. jazari keeps the text in `jazari.db` on your Mac, with secrets redacted. The text never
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

1. jazari replies to your own message with one line, for example
   `M41 · answer to #7 · back in the queue, waiting for a run`. It also puts a reaction on your message. 👀 means that the work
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
The card marks the recommended option with "(recommended)" and ends with "To answer in your own
words, reply to this message with plain text". A reply to an open card answers that
card's task. A command that you send as a reply still runs as a command. See "Replies and edited
cards".

Under each numbered question of the chat, jazari writes the line `A yes runs: <what> (same as
<command>)`. Code writes this line from the action itself, never from the model's words. So read it
before you answer yes.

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
