# How it works

Where jazari keeps data, how it finds each status, and its known limits. For the design and the
source files, see [Architecture](ARCHITECTURE.md).

- **Data** lives in `~/.jazari` (`%USERPROFILE%\.jazari` on Windows). `JAZARI_HOME` moves it. The
  settings, usage history, prompts and launch files are at the top. Claude Code's own files are in
  `claude/`. These are the event log and the status line reports. Only the hooks, the `jazari-usage` skill
  and the status line live in `~/.claude`. The build part's files are in `build/`. These are its task
  database, the founder profile, product repos and work folders.

- **Status** comes from [Claude Code hooks](https://code.claude.com/docs/en/hooks). Each event runs
  `jazari hook` (async, a few ms), which appends a trimmed line to `~/.jazari/claude/events.jsonl`.

  | Status | Events |
  |---|---|
  | Approve | `PermissionRequest`, `Notification[permission_prompt]` (except for questions) |
  | Question | `AskUserQuestion` tool (including its permission request), `Elicitation`, `Notification[elicitation_dialog]` |
  | Active | `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `SubagentStart`, `PreCompact`. A background shell that Claude started after the session last launched or resumed also counts, while it is still running |
  | Idle | `Stop`, `Notification[idle_prompt]`. The transcript can also show the turn ended with no `Stop`. Esc on a prompt and an interrupted turn both cause it |
  | Error | `StopFailure` |
  | Ended | `SessionEnd`, or the session's Claude Code process is gone (every hook event records its pid) |

- **Tokens** are read from each session's transcript (`message.usage`, deduped by message id),
  including subagent transcripts under `<session>/subagents/`. Hooks don't carry usage data.
- **Per-skill tokens (≈)** are approximate. After a skill runs, each assistant turn is charged to it. The skill can start
  from the Skill tool or a typed `/skill`. Charging stops at the next user prompt or the next skill.

## Known limitations

- `/btw` side questions and `!` shell commands run no hook and leave nothing in the transcript. So
  they don't change a session's status.

- After you approve a permission prompt, the row stays on APPROVE until the tool finishes.
  Claude Code runs no hook on approval.
- Sessions started before `jazari install` appear only after you restart them.
- The event log rotates at 20 MB (`events.1.jsonl` keeps the previous one).
