# Threat model

Scope: jazari 1.1, the `watch` and `build` parts, on a developer's own machine.

## Assets

1. The developer's source code and Claude transcripts, which can hold secrets.
2. The Claude login token that build workers use.
3. `~/.claude/settings.json`, where hooks run commands.
4. The usage history and the audit record in `~/.jazari`.
5. The developer's attention and trust: a false status or a false claim does harm.
6. The Telegram chat link, when paired.
7. The authenticator key, the PIN's hash and the session links, which let an instruction from a
   founder session or from Telegram change the builder's work.

## Trust boundaries

- Claude Code to jazari: hook JSON on stdin. Data from the session is untrusted.
- Session to session: one session must not pass as the user to another.
- jazari to a worker container: the worker and its output are untrusted.
- Worker branch to `main`: only gated commits cross.
- jazari to the outside: `claude -p`, Telegram, GitHub update checks, the share flow.
- Other programs of the same user: they can write files in the data folder.
- Founder session to the builder: a session's model can be injected, so an instruction from it is
  not proof that the founder meant it.
- The founder's phone to jazari: the phone holds both Telegram and the authenticator app, so it can
  be lost or taken together.

## STRIDE

| Threat | Example | Mitigation today |
|---|---|---|
| Spoofing | A program or session sends a message that looks like the user's. | Private socket. Jazari checks the peer's user and program, and that no Claude process is among its parents. Failed checks mark the message "not confirmed". Inbox files always count as not from the user. |
| Tampering | A worker or a tool call edits jazari's data or hooks. | Edits and shell writes into jazari's data, also through `..` or links, ask the user first. The safety net covers jazari's own actions. Hook ownership is by file name and path checks. |
| Tampering | A worker weakens its own gate. | `team/checks.sh` comes from `main`. The passing commit is pinned and merged as is. jazari never updates a branch on its own when the branch changes, renames or deletes `team/checks.sh` or `team/EGRESS` (`git diff --no-renames`). A git error stops the update. From Telegram, a request that names these files is refused. |
| Repudiation | Nobody can tell what jazari did. | `jazari watch actions` and an audit record, with answers and approvals, secrets redacted. A copy that the machine cannot change is a founder decision, open. |
| Information disclosure | Secrets leave through the share flow, Telegram or `claude -p`. | Redaction before sending. The user reviews the post first. Telegram is off until paired. The diff scan finds credentials before merge. |
| Information disclosure | Pasted images or attachments stay on disk. | Folder and files are owner-only on macOS and Linux. Files are deleted after 7 days. |
| Denial of service | A full disk or memory stops work. | Disk and memory guards warn and stop sessions at set levels. The event log rotates at 20 MB. |
| Elevation of privilege | A worker escapes its container, or runs git hooks on the host. | Workers run in a container with a fresh clone and no `.git` of the user. Host git commands turn off hooks, fsmonitor and the git-lfs filter. So a worker's `.lfsconfig` can't make the host send a request outside `team/EGRESS`. |
| Elevation of privilege | Risky commands run in a session. | A check before each tool call asks or refuses, and uses an evaluator for unclear cases. |
| Spoofing | An injected founder session runs `jazari build approve 14`. | A high-risk build command needs the founder's own step in the command's own process: Touch ID or the password, or a code typed outside the session. The caller comes from the process tree, never from `CLAUDE_CODE_SESSION_ID`. An unlinked session can only read. |
| Spoofing | A session sends a note or an answer in the founder's name. | A low-risk instruction needs a linked session and `--quote` with words from a prompt that the transcript marks as typed (`origin.kind = "human"`), less than 30 minutes old, after the link and newer than the builder's last message on that thread. Peer messages and `claude -p` prompts never count. The session's own words are labelled as such. |
| Spoofing | A session saves a handoff, or ends a session, in another session's name. | jazari takes the caller from the process tree, never from `CLAUDE_CODE_SESSION_ID` alone. In `jazari handoff` and `jazari handoff close`, a session can name only itself with `--session`. jazari checks this in its own process, so a command inside a script file is refused too. Only the founder's terminal and jazari's watcher can name another session. |
| Tampering | A session forges a typed prompt in its transcript. | Writes to `~/.claude/projects` and `~/.claude/sessions` from a session ask the founder first. A low-risk instruction can only stop work or reach a worker as a note, and the gates before a merge still apply. |
| Tampering | A Telegram card runs another command than the one it shows. | The command that a confirmation runs is made from the action, not from the session's text. A free-text command is shown in full on the card. A session's Touch ID text names every option. A session can't ask for an option that a waiting request can't run. So what runs is exactly the approved text. |
| Tampering | An injected chat model asks one thing and a yes runs another. | jazari holds a chat ask as a model proposal (`request::hold_model`). That step keeps only the action's own details, so a `line` detail can't change the command. A held build action runs only the command of its own name. Under each numbered question, code writes the action that a yes runs. A discussion's settle button runs only a settle command that Telegram can run: an answer, an idea, a task, feedback or a preference. Code writes "A yes runs: …" under each button. Any other proposal goes to the dashboard's input field. |
| Spoofing | A session runs `jazari ask` under `script`, which gives it a terminal, to act as the founder. | `jazari ask` and the build shell take the caller from the process tree (`instruct::detect`) and the `CLAUDECODE` variable. Any caller that is not the founder's own terminal only reads. The hook also finds jazari after `script`, `unbuffer`, `expect`, `tmux`, `screen` and `osascript`. |
| Elevation of privilege | A session starts a handoff on another saved Claude account and spends that account's usage. | The hook asks before `jazari resume --account` and `jazari build handoff resume --account`. In its own process, `jazari resume` takes `--account` from a caller other than the founder's terminal only when `usable_other_account()` picks the same account. So automatic switching must be on, and that account's own usage window and caps must allow work. |
| Tampering | A card or a request keeps a looser temporary cap in place, for example the same value with no end. | A change asks for Touch ID when it is looser than the value now. A temporary change can run already. Then jazari also asks when the new value is looser than the value that comes back, and the new change ends later or never ends. A temporary change of more than 7 days always asks. The requests and the Settings view use the same rule (`settings::needs_touch_id`). An end more than 6 days away shows its date. |
| Tampering | A session loosens the usage guard or the desk hours. | The hook asks before `usage-guard` with any option other than `--format`, and before `jazari build desk` with any option. The gate treats a desk change as a setting change, which asks for Touch ID. A session can't ask for it. |
| Information disclosure | The founder sends the code and the PIN when no request waits for them. | jazari deletes every Telegram message in the shape of a code and a PIN from the chat. The ledger keeps only a note, and the message never reaches the chat model. |
| Spoofing | Someone with the founder's lost phone confirms requests. | Telegram confirms only in away mode (set at the computer with Touch ID, at most 72 hours), and only with the authenticator code and a PIN that the phone does not store. Three wrong tries in 24 hours lock Telegram control until the computer unlocks it. `/lock` and `jazari build lock --rotate` take every power away. |
| Elevation of privilege | Telegram reaches what only the computer may do. | An allow list of commands for Telegram confirmations. Never a push or merge into main, the deletion of data or a branch, a change to pairing, the key, the PIN, away mode or the limits, a session link, or a shell command in a session. |
| Repudiation | A Telegram confirmation or a failed try leaves no trace. | Each instruction, confirmation, failed try and lock is a row in the message ledger, which the dashboard lists and the audit record copies. |
| Denial of service | A session and the builder reply to each other forever. | A low-risk instruction needs a new typed prompt for each turn. Limits: 30 instructions an hour from a session, 10 on a thread, 6 builder messages to a session on a thread, the same text once an hour, one wake-up per 10 minutes. A limit halts the thread for an hour. `watch tell` has the same kind of limits for every caller. A caller that jazari can't name as a session counts as one shared sender. |

## Known gaps and open items

- A copy of the audit head that the machine cannot change: waits for the founder (data would leave
  the machine).
- Windows has no private socket, so messages there are always "not confirmed".
- A program that starts jazari outside any Claude session still passes the peer check. The check is a
  second layer, not the only one.
- An instruction from Telegram is valid only for the sandbox inside jazari: products, tasks,
  workers, their questions and approvals, and the supervisor, plus the lock of Telegram control.
  It never acts on a session that the founder started by hand, and never on the computer outside
  the sandbox: no setting, guard, disk cleanup, account or app to close. `instruct::telegram_may`
  holds this rule as an allow list, and every Telegram path asks it, so a new command stays out of
  Telegram until the list names it. Telegram can confirm a builder request that a session made,
  only as described above, because that request runs only builder commands.
- Any program that runs as the same user can read the authenticator key: on macOS with the
  `security` tool, on Linux and Windows from its file. So at the computer a code proves little on its
  own. In Telegram it counts only with the PIN, the paired chat and away mode.
- The typed-prompt check reads Claude Code's transcript. A program that writes it without the shell
  command check (for example, from outside any session) can still forge a prompt.
- jazari keeps only an argon2id hash of the PIN, but a same-user program can read the hash and guess
  short PINs offline. A PIN needs at least 6 characters; a passphrase is better.
- The bridge and a supervisor that is just starting can send the same card twice.
- Status depends on Claude Code's hooks. A format change can show a wrong status.

## Review rule

Changes to hooks, the socket, the risk check, the answer feature, the build pipeline, the
instruction gate (`instruct.rs`) or Telegram confirmation need a security review. Day 2 and day 3
of the roadmap add `doctor` and `build setup`. Both read secrets' presence only and must never print
a token.
