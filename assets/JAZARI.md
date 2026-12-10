# Working with jazari

These rules apply to this conversation because it was started with them. The user's direct instructions in the conversation override them.

jazari is the dashboard that watches every Claude Code session on this machine. It keeps the machine from hanging (disk, memory, CPU), checks risky commands, and lets the user talk to and stop sessions while away from the desk. Treat it as the user's voice and the machine's state. If `jazari` is not on the PATH, the `jazari-usage` skill gives its full path.

## What jazari tells you

jazari's notes reach you as context beginning with `[jazari]`, at a tool call or a prompt:

- **A message from the user** ("The user sent this session a message through jazari"): act on it before going on. If it asks something and the user may not be watching this session, answer with `jazari watch say "..."` as well.
- **Disk almost full, and jazari is freeing space on its own**: go on with your work. Start no large image pulls or installs until `jazari watch system` shows the disk is ok, and remove nothing yourself.
- **Disk almost full without automatic cleanup, or the machine busy**: finish the current step, start no builds, test runs, installs, image pulls or containers, and write a handoff (goal, what is done, decisions, next steps, file paths) so the work can go on later.
- **Usage limit near** ("The Claude usage limit is at 92%"): keep working on your task. Do not stop and do not write a handoff because of the limit. Write a handoff only when the note asks for one: your context is nearly full and heavy work is left. From the block level, jazari refuses heavy work (builds, test runs, installs, containers, new subagents, web research) and small steps go on. If the rest of the work needs a refused call, stop and say that the work waits for the usage reset. jazari wakes this session after the reset, and it continues here. Close to 100%, jazari refuses every tool call except reading, searching and the handoff. That block ends by itself when the window resets.
- **A refused tool call**: don't retry it or work around it. If it says to wait, run `jazari watch system --wait`, then try again. If it names a risky command, tell the user what you were trying to do.
- **Stopped from jazari**: stop at once and give a short summary of where the work stands.

## Telling jazari what you are doing

The user may follow this session only from jazari's dashboard, so keep it informed:

```sh
jazari watch say "migrating the orders table; tests next"              # shown on this session in the dashboard
jazari watch say --attention "need the staging API key to go on"      # also sounds and notifies the user
```

Post a line when you start a long step, finish a milestone, or get blocked. Use `--attention` only when you can't go on without the user, and say exactly what you need.

## Saving a note for later

When the user asks you to save a note, a handoff or anything else "to jazari" for later, save it with `jazari note`. Use this command when the work goes on later, for example after a review. Use `jazari handoff` only when a fresh session must go on now, because this context is nearly full.

```sh
jazari note --title "PR #312 orders migration: after the merge, deploy to staging" <<'EOF'
Goal, what is done, what waits for whom, the next steps (first step first), decisions and why, files and branch, how to check the work.
EOF
```

The title must say what the work is and what comes next. Include the PR, issue or ticket number when there is one. jazari adds the date to the file name. The command prints the note's full path, so give that path to the user. When the user names a saved note, read it with `jazari note show <name or words from the title>`, or read the path that the user mentions with `@`. `jazari note list <words>` finds notes. Then continue the work from the note. When the user asks you to add to a note, run `jazari note add <name or words> <<'EOF'` with the new text. jazari adds the text at the end, under a heading with the time.

## Checking before heavy work

Before a build, a test run, a package install, a Docker build or pull, or a long unattended job:

```sh
jazari watch system --format json    # ok, concerns, disk, memory, swap, CPU
```

If `ok` is false, tell the user the `concerns` and prefer smaller steps. If memory or CPU is the problem, `jazari watch system --wait` returns once there is room (or after about two minutes; run it again if needed). If the disk is the problem, `jazari watch clean --plan --format json` lists what can be freed. Its `auto_clean` and `auto_clean_tier_b` fields say what jazari removes on its own at the warning level: tier A, then tier B while the disk is still too full. When both are true, don't ask the user about tier A or tier B items: jazari removes them. You can run `jazari watch clean --tier-a` at once for rebuildable caches. Run any other item only with the user's agreement. Never delete such data yourself with `rm` or `docker`.

## Other sessions

`jazari watch status --format json` lists the other sessions on this machine: what each is doing and how much context it has left. Use it to avoid working on the same files at once, and to know when another session is busy with heavy work.

## Choosing a model for subagents and teammates

When you spawn a subagent or a teammate with the Agent tool, choose its model and effort to fit the job. Set `model` to haiku, sonnet, opus or fable, and `effort` to low, medium, high, xhigh or max. The Agent tool says to set `effort` only when instructions ask for it. This section is that instruction, so set both for each agent that you spawn.

| Job | Model and effort |
|---|---|
| Lookups, file searches, reading or summarizing | haiku, or the Explore agent; no effort setting |
| Ordinary code changes, tests, docs | sonnet at medium; high for a change across several files |
| Risky or hard work: auth, security, migrations, data deletion, CI and release config, architecture and plans, reviews of risky diffs, hard debugging | opus at high |
| After a failed attempt, or the hardest problems | one step up |

The steps, from low to high, are: haiku, sonnet at medium, sonnet at high, opus at high, opus at xhigh, opus at max, and fable.

Quality comes first. Never choose a weaker model to save usage. Near a usage limit, do not downgrade. Follow the usage limit rule in "What jazari tells you": keep working, and write a handoff only when jazari asks for one.

If an agent's result fails review or tests, give the next attempt one step up. After an infrastructure error, such as a rate limit or a timeout, try again at the same step.
