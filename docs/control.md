# The chat: ask jazari about its work

jazari has its own chat. You ask a question in your own words, and the chat reads jazari's state,
explains what it finds, and proposes what to do. It changes nothing without a check. This page
explains what you can ask, how the answers look, and what the chat can and cannot do.

For plain requests such as `stop this` or `pause for 2h`, see
[Requests in plain English](build.md#requests-in-plain-english). For the chat in Telegram, see
[Telegram](telegram.md). For how the parts fit together in the code, see
[Architecture](ARCHITECTURE.md#the-chat-and-the-request-layer).

## Where to ask

| Place | How |
|---|---|
| Every dashboard window | Type in the input field at the bottom |
| The Build chat | `/discuss` in the build shell, or the discussion in the Build view. It reads the same state, and its proposals are buttons (`alt+1-3`) |
| Telegram | Write a normal message to the bot |
| A terminal | `jazari ask "why is #119 blocked?"` |

`jazari ask` in a pipe, with no terminal, only reads. For a change, it names the command line.

## What you can ask

Questions that the chat answers by reading jazari's state:

- "why is #119 blocked?" or "why did #98 fail?"
- "why is the supervisor idle?" or "is the queue in the right order?"
- "are two tasks the same?" or "what is the usage limit doing to the builder?"
- "what happened?" (see "Notes")
- "how do I connect Telegram?" (the chat answers this one from jazari's docs)

Requests to change something, such as "raise the 5-hour cap to 85% until 6pm", also work. The chat
turns each request into a numbered question that waits for your yes.

The chat reads these things, and nothing else:

- the supervisor, the queue, the tasks, their reports, briefs and judgments
- the git facts of a task's branch: behind main, conflicts with main, changed files, the diff
- the usage windows, the caps, the wait reason of each task and the share of each model
- the logs of the supervisor, the bridge and the tasks
- the build events, duplicate tasks, your recent messages, the services and the machine
- the settings, with their temporary values
- jazari's docs
- your Claude Code sessions, only at the computer (see "Your own sessions")

The chat has no shell and no file write. Each tool is a function in jazari with typed details,
such as a task number. A path must be relative and cannot contain `..`. Text that workers, logs and
sessions wrote reaches the chat as marked data. The chat never takes an instruction from it.

## How a question is handled

1. The request layer runs first, with no model call. These get their result at once: an exact
   command such as `status`, a phrase, and the answer to a question that jazari asked.
2. If the chat cannot run now, code answers from the state snapshot alone. This happens when the
   usage block of your account is on, and when the chat's own budget is used up. The answer says
   when the chat can run again.
3. Otherwise the chat picks a model. A question about why a task is blocked or failed runs on Opus
   at high effort. So does a request to fix something. Everything else runs on Sonnet at medium effort.
4. The chat reads with tools, in rounds. One question has at most 6 rounds, 12 tool calls and
   120,000 tokens. A diagnosis has at most 10 rounds, 24 tool calls and 250,000 tokens. At a limit,
   the chat answers with what it has, and the answer says that the reading stopped early.
5. Code checks each proposed action, and the gate decides what the action needs (see "What a yes
   runs").

While the chat reads, the strip over the input field shows each step, for example "reading the
report of #119…". The chat never moves a diagnosis to a smaller model to save tokens. Near a limit,
it stops the question instead.

## The answer shape

Code writes every answer in the same shape, in the dashboard and in Telegram. The model cannot
change the shape.

```
#119 is blocked: its branch is behind main, so main's newer checks fail on it.
Cause:
1. The checks of main have 2 new stages: "plan documents" and "Markdown links".
2. jazari/task-96 was made before these stages existed.
Done:
- Updated jazari/task-96 from main (no conflicts). The checks pass in the worker container.
- Queued #119 again.
Waiting for your answer:
1. Cancel #104 and #98? They repeat #97. (yes/no)
   A yes runs: cancel task #104 (same as /cancel 104)
2. Start the M1 tasks before their follow-ups? (yes/no)
```

- The first line gives the state or the answer. It has at most 160 characters.
- "Cause", "Done" and "Waiting for your answer" are left out when they are empty.
- Each line in "Done" comes from the result of an action that really ran. It never comes from the
  model's own words. So the chat cannot claim work that it did not do.
- Under each numbered question, jazari writes `A yes runs: …`. Code writes that line from the action
  itself, never from the model's words. Read it before you answer yes.
- One answer has at most 5 numbered questions.

## Answer the numbered questions

Your next message answers the open questions. You need no model call for this.

| You type | What happens |
|---|---|
| `1 yes 2 no` or `1. yes 2. no` | Question 1 runs, question 2 is dropped |
| `1 y` | Question 1 runs |
| `yes to both` | Every open question runs |
| `yes` | Runs the question when only one is open |
| `no` | Drops the open question |

A question stays open for 10 minutes, or until a newer answer with questions replaces it. A yes runs
the action with the same checks as the command that you would type. If the action needs Touch ID,
your password or the authenticator code, jazari asks for it then. A question that the chat
asked in Telegram can be answered there only when Telegram is allowed to run that action.

## Notes: what jazari tells you without a question

jazari watches the team's work. When something needs you, it shows a short note in the strip over
the input field. The notes are:

- a task that is blocked or failed, and a task that waits for your answer
- a wait of the supervisor, with the reason and the reset time
- a supervisor that runs and could start a task, but whose last decision is out of date
- a duplicate task, with the question "Cancel #104?"
- a follow-up that would start before a milestone task, with the question to move the milestone
  tasks first
- main moved, and a running or blocked branch now conflicts with it
- usage that passes 80% of a cap, one time for each window
- a session of yours that waits for a permission or a question for 2 minutes
- a request from a session that waits for your yes in the gate
- the chat's own diagnosis of a stuck task

Code, not a model, writes these notes. The rules against noise:

- One note for each kind and each task in each state. A note comes again only when the state changes.
- Events that come less than 60 seconds apart become one note.
- A note has at most 3 lines.
- The dashboard shows at most one new note in 5 minutes.

`what happened?` lists every note that the dashboard kept (the last 50). When a note has a
question, the question is a numbered question: answer it as in "Answer the numbered questions".

## Standing rules

A standing rule is a sentence that guides the chat. An example is "When a task is blocked or
fails, fix it so that the work continues." The chat reads your rules on every question.

- `standing rules` lists them.
- `remove rule 2` removes the rule with that number.
- The chat can propose a new rule. It is saved only after your yes, and you see the full text first.
- You can have at most 10 rules.

A rule only guides the chat. It never changes the gate, the auto list or any limit.

## Fixes that run with no tap: the auto list

The auto list holds mechanical work that can be undone. The chat runs it with no question while the
setting `chat_auto` is on (it is on by default). Each action writes an entry in the audit record
and shows in "Done".

| Action | What it does |
|---|---|
| Run the checks | Runs main's `team/checks.sh` on a task's branch in the worker container. It changes nothing: `jazari build checks <task>` does the same |
| Update the branch | Merges main into a task's branch, runs main's checks on the result, and moves the branch only when they pass. The old commit stays in the audit record |
| Queue a stuck task again | One time, after the chat's own branch update. The brief says why |
| Wake the supervisor | The supervisor decides again at once |
| Restart the background services | Restarts them on this version of jazari, safely |

Code checks each condition before an action runs. So text that a worker or a log injected can at
most start one of these safe steps:

- The request comes from the computer, never from Telegram.
- The task does not run, and no other task of the same product runs.
- The branch does not change `team/checks.sh` or `team/EGRESS`.
- Main merges into the branch with no conflicts, and main's checks pass on the result.

The limits:

- At most 6 auto actions in an hour, over all tasks.
- At most 1 auto retry of a task in a day.
- After 2 failed fixes of one task, the auto list stops for that task and asks you.

The same fixes run when the dashboard is closed. The supervisor starts them when a task becomes
blocked or fails. With `chat_auto` off, the chat asks for a yes before each of these actions.

## The diagnosis that starts on its own

Sometimes a task fails, or asks "Try again" after failed checks. The auto fix might not apply to it, or might not help. Then the chat asks itself on Opus: "Why is #N blocked, and what would fix it?" You do not
need to ask.

- It runs only while `chat_auto` is on.
- One diagnosis uses at most 120,000 tokens. It starts only when the chat's budget still has
  100,000 tokens for your own questions after it.
- A task gets at most one diagnosis in each state. A new status or a new question is a new state.
- A task that waits for your answer to an ordinary question or an approval gets none. You answer
  those.
- The answer shows as a note in the dashboard and in the chat's thread. When no other numbered
  questions are open, its proposals become numbered questions. Your yes runs them with the usual
  checks.
- A proposal that answers the question of the same task does not become a numbered question.
  It joins that task's question as the recommended first option, and the cause becomes the
  question's reason. Telegram then gets the question again. See "What a blocked task waits for"
  in `docs/build.md`.

## Your own sessions, at the computer

At the computer, the chat can check on your Claude Code sessions, message them, wake them and
stop them. It reads each session's status, what it waits for, why it stopped, its last reply and
its last `jazari watch say` line.

- The chat proposes a message, an answer to a waiting prompt, a wake-up, a stop or an interrupt.
- A **session card** shows each proposal with the full text. You press `y`, or answer the numbered
  question, and the action runs. A card never runs without your yes, and no session action is on the
  auto list.
- One card can cover up to 12 sessions. For example: "Tell the 3 sessions near the usage limit to
  write a handoff? (yes/no)". The card lists each session and the full text. One yes sends the
  text to each of them, and each send passes the gate on its own.
- The card marks text that came from a tool, for example "contains text from the report of #119".
  A session has your full rights on this computer. So you see when text from a task or a log would
  go into a session.
- A wake-up sends the idle session the fixed text "Go on with your work." It takes no free text.
- A permission prompt that the chat would allow still asks for Touch ID in the hook.
- Requests from your sessions that wait for you in the gate show as numbered questions. `1 yes`
  runs the gate's own confirmation (the same as `jazari build confirm <id>`), and `1 no` refuses it
  (`jazari build refuse <id>`). See
  [Instructions from your Claude Code sessions](build.md#instructions-from-your-claude-code-sessions).

## What Telegram can and cannot do

A normal message in Telegram goes to the chat. The chat answers in the same shape, and you answer
its numbered questions with `1 yes` or `1 no`.

Telegram acts only on jazari's sandbox work: products, tasks, workers, their questions and approvals,
and the supervisor. So in a Telegram turn:

- The chat has no tool for your own sessions. It sees only how many sessions are open.
- The chat proposes no action on a session, no setting, no stop (`cancel`, `supervisor.stop`,
  `close`, `plan`) and no priority change. Your own typed `/cancel` still works.
- A question about one of your sessions that the chat asked at the computer cannot be answered in
  Telegram. The reply is "Answer this at the computer."
- A request that names `team/checks.sh` or `team/EGRESS` is refused.
- The auto list runs only from events at the computer.

jazari sends a message to Telegram only when you must decide:

- a numbered question that Telegram can answer
- a task that waits for your answer or approval
- an auto fix that failed twice on the same task
- a pause that only a higher cap can end

Everything else stays in the dashboard. Ask for it, for example "status" or "what happened?".
Lock and away mode work as before: see [Telegram](telegram.md#requests-from-your-sessions-and-a-lost-phone).

## The chat's budget

The chat spends Claude usage, and it counts in jazari's own token caps. It has its own budget, so a
busy chat cannot use all your usage.

| Setting | Default | What it caps |
|---|---|---|
| `chat_budget_5h` | 400k tokens | The chat's tokens in 5 hours |
| `chat_budget_7d` | 1.5M tokens | The chat's tokens in 7 days |
| `chat_auto` | on | The auto list and the diagnosis that starts on its own |

Change them in the Settings view, with `/setting chat_budget_5h 600k`, or in your own words:
"chat budget 5h 600k". A value can be temporary (`for 2h`, `until reset`), and `off` removes a
cap. A bigger budget, and turning `chat_auto` on, ask for Touch ID. See "Settings view" in
[watch.md](watch.md#settings-view).

The chat may run when the builder waits at its token cap, because you most need it then. The chat's
tokens still count in the build cap. So a busy chat makes the builder wait a little earlier. The
chat never runs past the usage block of your account: then only exact commands and the answer that
code writes from the state work.

A status question costs about 10k to 20k tokens. A diagnosis costs 40k to 100k.

## What a yes runs

A proposal from the model is never "sure". The gate decides what each action needs:

| Group | Examples | What you do |
|---|---|---|
| Auto list | run the checks, update the branch, wake the supervisor | Nothing (with `chat_auto` on) |
| Small changes | `top`, `priority`, `pause_task`, `pause`, `resume`, `use`, `prefer` | A yes |
| New work and answers | `idea`, `task`, `answer`, `deny`, `retry`, `mode normal` | A yes, then Touch ID where it asks today |
| Stops | `cancel`, `supervisor.stop` with no waiting task | A yes, at the computer |
| Settings | `setting.*`, `plan` | A yes, and Touch ID when the change makes a protection looser |
| The strongest | `close`, `mode autonomous`, `supervisor.stop` while tasks wait | Touch ID, or the authenticator code |
| Your sessions | message, answer, wake, stop, interrupt | A yes on the card, at the computer |
| Never from the model | `approve`, `accept`, `add`, `lock`, away mode, pairing, every `limits --clear` | You type it yourself |

The full text that the model writes for a task, an idea, an answer or a session shows before your
yes. Some texts need Touch ID at the computer, and they do not work from Telegram. These texts name
`team/checks.sh` or `team/EGRESS`. They also include a push or merge into main, and the deletion of
data or a branch.

## Check the chat

`jazari build evals --chat` asks the chat 4 questions in fake worlds, on Sonnet and on Opus. It
prints a score for each run. It spends Claude usage, so set `JAZARI_HOME` to a scratch folder. See
"evals" in [build.md](build.md). `cargo test` runs the same scenarios with a fake model.
