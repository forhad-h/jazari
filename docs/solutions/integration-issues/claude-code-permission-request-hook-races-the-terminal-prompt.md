---
title: A waiting PermissionRequest hook keeps the terminal prompt open, and the first answer wins
date: 2026-11-26
category: integration-issues
module: answering prompts (hooks)
problem_type: integration_issue
component: hooks
symptoms:
  - A question shows in the terminal, but the user cannot answer it while a hook waits
  - The terminal shows "running PreToolUse hooks" instead of the question
root_cause: wrong_api
resolution_type: design
severity: medium
retire_when: Claude Code documents a supported way for a local program to answer a pending prompt, or changes how PermissionRequest and PreToolUse hooks wait; check code.claude.com/docs/en/hooks.md
tags: [claude-code-hooks, permission-request, pre-tool-use, ask-user-question, exit-plan-mode, prompts]
---

# A waiting PermissionRequest hook keeps the terminal prompt open, and the first answer wins

## Problem

jazari should answer a session's prompts from the dashboard or Telegram. A hook must wait for that
answer. The docs do not say whether the terminal prompt is visible while a hook waits.

## What we tested

Claude Code 2.1.332 on macOS, on 2026-11-26. Each test used a new scratch session in tmux with its
own `--settings` file. The hook waited 10 or 15 seconds, and the screen was captured while it waited.

| Hook | Prompt | Visible while the hook waits? | Result |
|---|---|---|---|
| `PermissionRequest`, no output | Bash permission | Yes | A terminal answer applied at once. The hook kept running. |
| `PermissionRequest`, `allow` after 10 seconds | Bash permission | Yes | The open prompt closed, and the command ran. |
| `PreToolUse`, answer after 15 seconds | AskUserQuestion | No. The screen showed "running PreToolUse hooks". | The answer applied, but the user could not answer in the meantime. |
| `PermissionRequest`, `allow` with `updatedInput.answers` after 10 seconds | AskUserQuestion, default mode and auto mode | Yes | The answer applied. The screen showed "Allowed by PermissionRequest hook". |
| `PermissionRequest`, `allow` after 10 seconds | ExitPlanMode | Yes | The plan prompt stayed open after the hook ended. A plain `allow` does not approve a plan. |

The hook that answered a question returned this:

```json
{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow",
 "updatedInput":{"questions":[...the original questions...],"answers":{"Pick a fruit":"Pear"}}}}}
```

For ExitPlanMode, the hook input `tool_input` has `plan` and `planFilePath`. There were no
`permission_suggestions`.

### More tests on 2026-11-29

Claude Code 2.1.332 on macOS, with Haiku, in a scratch config folder (`CLAUDE_CONFIG_DIR`). The hook
waited 8 seconds each time, and in every test the terminal prompt stayed open while it waited.

| Hook output | Prompt | Result |
|---|---|---|
| `allow` only | ExitPlanMode | The plan prompt stayed open, the same as on 2026-11-26. |
| `allow` with `updatedInput` set to the hook's own `tool_input` | ExitPlanMode | The plan was approved: "Approved Claude's plan", "Allowed by PermissionRequest hook". The session left plan mode. Then the next file edit asked for permission. This is the same as the terminal choice "Yes, manually approve edits". |
| The same, plus `updatedPermissions: [{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]` | ExitPlanMode | The plan was approved, the status line showed "accept edits on", and the next file edit ran without a prompt. |
| `deny` with a `message` | ExitPlanMode | Claude got the message as an error, stayed in plan mode and changed the plan. This works like "Tell Claude what to change". |
| `allow` with `updatedInput.answers` set to text that is not an option label | AskUserQuestion | The answer applied as typed: "Pick a fruit → Mango, typed by hand". Claude repeated the exact text. |

The output that approves a plan:

```json
{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow",
 "updatedInput":{"plan":"...","planFilePath":"..."}}}}
```

The hooks reference says the same thing: `AskUserQuestion` and `ExitPlanMode` need `updatedInput`
together with `allow`.

## Rules

- Answer prompts only from a `PermissionRequest` hook. Then the terminal prompt stays open, and the
  first answer wins.
- Never wait in a `PreToolUse` hook. It hides the prompt, so a person at the desk sees a session
  that does not respond.
- After a terminal answer, the hook keeps running until its own wait ends. The hook must notice the
  terminal answer and then stop.
- A plan is approved only by `allow` together with `updatedInput`, which repeats the hook's own
  `tool_input`. A plain `allow` leaves the plan prompt open.
- `updatedPermissions` with `setMode` sets the mode after the plan, for example `acceptEdits`.
- A `deny` with a `message` keeps Claude in plan mode, and Claude reads the message as the user's
  feedback. So a note that turns a plan down is an instruction to Claude. It needs the same
  presence check as an allow.
- An AskUserQuestion answer can be the user's own text. `answers` takes any text, not only an option
  label.

## Prevention

After a Claude Code update, repeat the AskUserQuestion test in a scratch session. The test passes
if the question is visible while the hook waits and the hook's answer applies.

### How to run a live test safely

Start each scratch Claude session with its own config folder, for example
`CLAUDE_CONFIG_DIR=<scratch dir>`, and a scratch `HOME` if needed. Then nothing reads or writes the
real `~/.claude`. Never run a debug jazari from a session that loads the real settings.

On 2026-11-26 a scratch session loaded the real settings and ran a debug jazari on `SessionStart`.
That hook re-registered jazari's hooks in the real `~/.claude/settings.json` with the debug
binary's path, so every session on the machine ran unmerged code until `jazari update` fixed it.
`JAZARI_HOME` does not protect `~/.claude`.
