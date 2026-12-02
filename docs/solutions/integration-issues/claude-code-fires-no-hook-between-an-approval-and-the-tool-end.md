---
title: Claude Code fires no hook between an approval and the end of the tool
date: 2026-12-02
category: integration-issues
module: session status (events, model, app)
problem_type: integration_issue
component: hooks
symptoms:
  - A session stays APPROVE for minutes after the user approved its command
  - A session that jazari's dashboard answered stays APPROVE until the tool ends
root_cause: wrong_api
resolution_type: code_fix
severity: medium
retire_when: Claude Code fires a hook when a permission prompt is answered; check code.claude.com/docs/en/hooks.md for such an event
tags: [claude-code-hooks, permission-request, approve, status, bash, process-tree]
---

# Claude Code fires no hook between an approval and the end of the tool

## Problem

jazari sets a session to APPROVE on a `PermissionRequest` hook. After the user approves the call,
the session should show ACTIVE. But Claude Code fires no hook at the approval. The next hook is
the tool's `PostToolUse`, and it comes only after the tool ends. So a long command showed APPROVE
for its whole run time.

## What we measured

These facts come from jazari's hook log on 2026-12-02, with Claude Code 2.1.334 on macOS.

- The log had 101 `PermissionRequest` hooks from main agents, not counting questions. We measured
  the time from each one to the next main-agent hook. The median was 44 seconds, the 90th
  percentile was 588 seconds, and the maximum was 51,890 seconds. This time is the user's thinking time plus the tool's run time.
- The hook that came next was almost always the same tool's `PostToolUse`. The only hook in
  between was the `permission_prompt` notification, about 6 seconds after the request.
- The transcript also writes nothing at the approval. In one session, the `tool_use` entry came at
  04:07:49. The next entry was its `tool_result` at 04:09:14. The hooks were `PreToolUse`,
  `PermissionRequest`, the notification at 04:07:55, and then `PostToolUse` at 04:09:14.
- `~/.claude/sessions/<pid>.json` says `busy` during the prompt and after it.
- A second cause was in jazari itself. The answer hook logs `JazariPromptClosed` with outcome
  `dashboard` when it passes the user's answer to Claude Code. The status code ignored that event,
  so even an answer from the dashboard left APPROVE until `PostToolUse`.
- The dashboard reads new events every 250 ms, so its refresh was not part of the delay.

## The signal that exists

Claude Code runs an approved Bash command in a shell that is a direct child of the `claude`
process. The shell's command line sources the shell snapshot and contains the command:

```
/bin/zsh -c source ~/.claude/shell-snapshots/snapshot-zsh-….sh 2>/dev/null || true && … && eval '<command>' < /dev/null && pwd -P >| …
```

Before the approval, no such shell exists for that command. So the shell's start shows the
approval at once. Other tools need no such signal. Edit and Write end within about a second, so
their `PostToolUse` comes at once.

## Solution

- `events::apply` stores the first line of the Bash command that waits for approval
  (`Session::approve_command`). A `JazariPromptClosed` event with outcome `dashboard` moves
  APPROVE or QUESTION to ACTIVE at once. Every other outcome leaves the terminal prompt open.
- Each second, while some session waits for a Bash approval, `app::tool_shells` reads the
  process table with command lines. Then `model::mark_approved` sets ACTIVE when a child of the
  session's `claude` process matches all of these:
  1. It started at or after the `PermissionRequest`.
  2. Its command line contains `shell-snapshots`.
  3. Every word of the command's first line is a whole word of its command line.
- A hook can add a prefix to a command, so the shell can have more words than the command. A word
  with a single quote is skipped, because the shell escapes it. A summary that was cut at 120
  characters loses its last word.
- When the match is unsure, the session stays APPROVE. Examples: the command line can't be read,
  no word is left to compare, or a word is only part of a longer word. A false ACTIVE would hide a prompt that waits for
  the user, so it is worse than a late ACTIVE.

## Prevention

- The shell's command line is not documented. After a Claude Code update, approve a Bash command
  in a scratch session. Then check with `ps` that its shell still contains `shell-snapshots` and
  the command. If it does not, the terminal path goes back to waiting for `PostToolUse`. Nothing shows
  a false ACTIVE.
- `an_approval_at_the_terminal_shows_when_the_command_starts` and `an_unsure_match_keeps_the_prompt`
  in `src/events.rs` are the tests to start from.

## Related

- `claude-code-permission-request-hook-races-the-terminal-prompt.md`
- `claude-code-hooks-miss-interrupts-and-background-shells.md`
