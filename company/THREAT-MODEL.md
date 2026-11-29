# Threat model

Scope: jazari 1.0.15, the `watch` and `build` parts, on a developer's own machine.

## Assets

1. The developer's source code and Claude transcripts, which can hold secrets.
2. The Claude login token that build workers use.
3. `~/.claude/settings.json`, where hooks run commands.
4. The usage history and the audit record in `~/.jazari`.
5. The developer's attention and trust: a false status or a false claim does harm.
6. The Telegram chat link, when paired.

## Trust boundaries

- Claude Code to jazari: hook JSON on stdin. Data from the session is untrusted.
- Session to session: one session must not pass as the user to another.
- jazari to a worker container: the worker and its output are untrusted.
- Worker branch to `main`: only gated commits cross.
- jazari to the outside: `claude -p`, Telegram, GitHub update checks, the share flow.
- Other programs of the same user: they can write files in the data folder.

## STRIDE

| Threat | Example | Mitigation today |
|---|---|---|
| Spoofing | A program or session sends a message that looks like the user's. | Private socket. Jazari checks the peer's user and program, and that no Claude process is among its parents. Failed checks mark the message "not confirmed". Inbox files always count as not from the user. |
| Tampering | A worker or a tool call edits jazari's data or hooks. | Edits and shell writes into jazari's data, also through `..` or links, ask the user first. The safety net covers jazari's own actions. Hook ownership is by file name and path checks. |
| Tampering | A worker weakens its own gate. | `company/checks.sh` comes from `main`. The passing commit is pinned and merged as is. |
| Repudiation | Nobody can tell what jazari did. | `jazari watch actions` and an audit record, with answers and approvals, secrets redacted. A copy that the machine cannot change is a founder decision, open. |
| Information disclosure | Secrets leave through the share flow, Telegram or `claude -p`. | Redaction before sending. The user reviews the post first. Telegram is off until paired. The diff scan finds credentials before merge. |
| Information disclosure | Pasted images or attachments stay on disk. | Folder and files are owner-only on macOS and Linux. Files are deleted after 7 days. |
| Denial of service | A full disk or memory stops work. | Disk and memory guards warn and stop sessions at set levels. The event log rotates at 20 MB. |
| Elevation of privilege | A worker escapes its container, or runs git hooks on the host. | Workers run in a container with a fresh clone and no `.git` of the user. Host git commands turn off hooks and fsmonitor. |
| Elevation of privilege | Risky commands run in a session. | A check before each tool call asks or refuses, and uses an evaluator for unclear cases. |

## Known gaps and open items

- A copy of the audit head that the machine cannot change: waits for the founder (data would leave
  the machine).
- Windows has no private socket, so messages there are always "not confirmed".
- A program that starts jazari outside any Claude session still passes the peer check. The check is a
  second layer, not the only one.
- Telegram control of sessions that the user starts by hand: waits for the founder.
- Status depends on Claude Code's hooks. A format change can show a wrong status.

## Review rule

Changes to hooks, the socket, the risk check, the answer feature or the build pipeline need a security
review. Day 2 and day 3 of the roadmap add `doctor` and `build setup`. Both read secrets' presence only
and must never print a token.
