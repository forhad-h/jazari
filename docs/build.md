# jazari build: building products

How the AI team builds a product, and the Build view. To ask jazari why something happened, see
[The chat](control.md).

## Building products

jazari runs a small AI software team on your Claude subscription. You bring the ideas, and it plans, builds,
reviews and merges them. It asks you only for decisions and approvals.

```sh
jazari build new notes "A private, end-to-end encrypted notes app"   # a new repo, planned by the Chief of Staff
jazari build idea --product notes "Add sharing a note by link"       # a new idea (without --product: the current product)
jazari build product add shop ~/code/shop                            # or bring a repo you already have
jazari build products                                                # the products, and which one is current
jazari build use shop                                                # the product that commands use when they name none
jazari build task "Add rate limiting to login" --role backend-engineer --priority 2
jazari build job red-team shop                                       # run a scheduled job now, as a normal task (alone: list the jobs)
jazari build plan max5                                               # pro, max5 or max20: how hard it works
jazari build limits --max-5h 40 --max-7d 30                          # cap jazari's share of the usage windows
jazari build desk on                                                 # desk hours: no new work on your account 09:00–18:00 (UTC+6), Sun–Thu
jazari build supervisor                                              # the supervisor; --once runs at most one task
jazari build service install supervisor                              # macOS: run it in the background, from login
jazari build status                                                  # products, tasks, usage, disk and memory (--format json)
jazari build tasks                                                   # the queue, and what waits for you (--format json); a branch behind main says so
jazari build events [--since <id>] [--follow]                        # what changed in the team's work: status changes, duplicate tasks, priority changes
jazari build checks <task> [--merged]                                # run main's team/checks.sh on a task's branch in its container; changes nothing
jazari build priority <task> <n>                                     # a higher number starts first; the audit record keeps the change
jazari build cancel 12                                               # cancel a task; a running task's worker stops
jazari build retry 12                                                # queue a failed or cancelled task again, or end a wait for another task
jazari build top 12                                                  # move a queued task to the top of its product's queue
jazari build ask "why did task 40 fail?"                             # ask about the work
jazari build pause --for 2h                                          # start no new task for 2 hours (resume: start again)
jazari build answer 12 "Use Twilio"                                  # answer a task's question
jazari build approve 14                                              # decide on a deploy, spend or contact
jazari build deny 14                                                 # or deny it
jazari build report 12                                               # what jazari did for task 12, and why (--ai: full version)
jazari build reports                                                 # every task report, newest first
jazari build messages                                                # your messages to jazari and what came of each (41: one message's trail)
jazari build personas                                                # the roles workers take
jazari build mode notes autonomous                                   # keep improving it after your tasks (or: normal; without notes: the current product)
jazari build auto-answer notes off                                   # send every worker question to you (default: on)
jazari build ci notes on                                             # run the product's GitHub CI on each task branch (default: off)
jazari build feedback notes "Keep the screen text short"             # how you like the work; learned after a few times
jazari build prefer all design "Primary buttons are green"           # a preference that applies at once
jazari build prefs                                                   # what jazari learned about you
jazari build forget 4                                                # drop rule #4 (it stays in the history)
jazari build retro                                                   # the team retro: the open proposal, or when the next one runs (--now: run one)
jazari build accept 3                                                # accept proposal #3 (or: ignore 3)
```

The old names still work for this release: `jazari build run` (now `supervisor`) and
`jazari build run-job` (now `job`). In the build shell and Telegram, `/run` still works as `/job`.

**Which product a command uses.** The command line forms of `idea`, `task`, `mode`, `feedback`,
`auto-answer` and `ci` take the product as an option or as the first word. Without a product, they
use the current product (`jazari build use`). A first word that names the current product is the
product. If the first word names another product, jazari does not guess:

- In the build shell and Telegram, jazari asks "Is 'shop' the product?" with two buttons. One
  button queues the rest of the text for that product. The other button queues the whole text for
  the current product.
- On the command line, jazari prints both command lines with `--product`, and queues nothing.

A product name that does not exist gets the list of products, for example:
`No product named 'webb'. Products: web, notes.`

**What to run next.** After a command that starts work, jazari names the next command, for example
`Next: jazari build tasks shows the queue.` The supervisor starts the tasks. If it is not running,
`status`, `new`, `idea`, `task`, `job` and `retry` say so. To start it, run `jazari build supervisor`.
To start it at login, run `jazari build service install supervisor`. On the jazari build row of the
dashboard, `/supervisor start` and `/supervisor stop` also start and stop it. See "Starting the
supervisor from the Build view".
Running `jazari build service install supervisor` again is safe. If the service is loaded, jazari unloads it,
waits until it has exited (up to 150 seconds, because it finishes its task first), and loads the new one. If it
can't load it, jazari removes the service file, says that no supervisor runs, and names the command to try
again. It refuses to install while a supervisor that you started by hand runs, because only one can run.

In a terminal, `jazari build supervisor` shows a status line under its messages. The line has a spinner and
the task that runs now. When no task runs, it says why the supervisor waits. It also shows how long
that has taken. The background
service writes to a log, so it shows no status line.

The chat can wake the supervisor (`supervisor.wake`): it decides again within 5 seconds, for example after a cap changed. With no supervisor running, it says so and changes nothing.
The chat can restart the background services (`service.restart`): each one stops, waits and loads again on this version of jazari. A supervisor in the middle of a task is left alone.

**The build shell.** `jazari build` with no command opens the build shell in the terminal. It works
like Claude Code: the messages scroll, and the input line stays at the bottom.

```text
⏸ #39 shop waits for you: Which payment provider? (/answer 39 …)
› /answer 39 Stripe
Thanks. Task #39 is back in the queue with your answer.
jazari build · shop (normal) · supervisor running · #42 qa-engineer: Test the search box · 5h 23% · 7d 41%
› _
```

- The shell starts the supervisor, the same as `jazari build supervisor`, and prints its messages over the
  input line. If a supervisor already runs (the background service or another terminal), the shell
  starts no second one. Your commands still reach that supervisor, and the shell prints each task
  that starts to wait for you.
- The status line sits over the input line. It shows the current product, the supervisor, the
  running task and the number of tasks that wait for you. It also shows the usage at the last run.
- Type the same commands as in Telegram. `/help` lists them. A normal message is sorted as in
  Telegram. You type the number of a choice, such as `1` for "Queue it".
- While the Touch ID check is on, the shell asks for Touch ID or the Mac password first. The check is off by
  default; see "Touch ID" in [watch.md](watch.md).
  It applies to an answer, an approval, an accepted proposal, new work, `/retry`, `/resume_task` and `/close`. The Build view in the dashboard does the same.
  It asks for its `/` commands. A deny, `/cancel`, `/top` and `/pause_task` need no check.
  On a computer that can't ask for Touch ID or the password, an answer is sent without the check,
  and the actions log (`jazari watch actions`) records it. An approval and new work are still refused there.
- `/exit` or Ctrl-D leaves after the running task finishes. Press Ctrl-D again to stop at once: the
  task then goes back in the queue. Ctrl-C clears the input line.
- When the input is not a terminal, the shell runs each line as a command and starts no supervisor:
  `echo /status | jazari build`. In this mode the shell does not pause or resume jazari, and it does
  not set the plan. It names the command line to run instead, such as `jazari build pause 1d`.
  A Claude Code session can send lines through a pipe. So jazari asks you before a session runs
  `jazari build` with no command.

**Before the first run:** save a long-lived Claude login token for the workers. Run `claude setup-token`,
then on macOS save the token with `security add-generic-password -a "$USER" -s jazari-claude-token -w`.
Elsewhere, set `JAZARI_CLAUDE_TOKEN`. You can also save it with `jazari build claude add <name>`
(see Claude tokens). `jazari build connections` checks the token, Telegram, the supervisor and Docker. New products' repos go in
`~/.jazari/build/products/`. When `JAZARI_HOME` is set, they go under it. You can also use the folder set by
`jazari.products_dir` in `settings.json`.

**The team.** Each task names a role from `jazari build personas`. There are 36 roles:
- **Leadership and planning:** Chief of Staff, Product Manager, Architect, Security Architect, CISO, Tech Lead.
- **Engineers:** backend, frontend, mobile, data, ML, edge/offline, platform/SRE, database. A new task for
  a plain `engineer` gets one of these specialities. jazari takes it from the words of the task, such as
  "migration" or "endpoint". If no word fits, it takes the speciality of the role that built the work
  before. The task stays `engineer` only when neither one gives a speciality.
- **Design:** UX, UI, accessibility, technical writing.
- **Quality:** QA, bug hunter, performance, code review.
- **Security:** AppSec, red team, blue team, supply chain, cryptography, privacy, compliance, incident response.

**Red team and blue team.** A security finding counts only when a script proves it.
1. The red team starts the product inside its container, at a loopback address, against a throwaway database. It
   attacks nothing else.
2. It first runs every earlier exploit in `team/redteam/exploits/` again, so an old hole that comes back is found.
3. It calls every route as anonymous, a user, a second user and an admin.
   Then it attacks the 6 highest-ranked threats from `team/THREAT-MODEL.md`.
4. Each exploit sends the attack and a harmless control request. It prints `exploited` only when the attack works
   and the control does not. Ideas that no exploit proves are listed as tried, never as findings.
5. Each proven finding goes to `team/SECURITY-FINDINGS.md` with a verdict, a severity and OWASP, CWE and WSTG
   tags. It also becomes a blue-team task.
6. The blue team writes a regression test that fails first, makes the smallest fix, and runs the exploit again.
   The finding is fixed only when the exploit prints `safe`. Otherwise the blue team marks it "fix unverified", and
   the CISO treats it as a release blocker.

This red-team process is strong automated testing, but it does not replace a human penetration test before a high-stakes launch.
- **Growth:** market, research, growth, communications, support.

jazari picks the model and effort for each task from the task itself (see "How jazari picks the model"). A new idea
goes to the Chief of Staff. It writes `team/VISION.md`, the roadmap, an architecture ADR, the threat model and
`SECURITY.md`, and then queues the first milestone's tasks. They run in order: each starts once the one before it
is merged. These files are in the `team/` folder of the product's repo, and they are the team's memory.

**The pipeline: nothing a worker claims is trusted until it is verified.** Every task runs as a fresh
headless Claude session in the product's container. It runs inside a fresh clone that jazari makes in
`~/.jazari/build/work/<product>/`. The container never sees your repo or its `.git`, and your checkout is
never switched. The worker's commits come back as a git bundle, which jazari fetches into your repo as
`jazari/task-<id>`. Every git command jazari runs on your Mac turns off hooks and fsmonitor. So nothing a
worker writes can run there. A branch with new commits passes these gates in order:

1. **Harness checks.** These are deterministic and cost no tokens:
   - jazari runs `team/checks.sh` (build, tests, linters, type checks) in the container, on a fresh clone of
     the branch. The script comes from `main`, not from the branch, so a worker can't weaken the gate it is
     judged by. Until `main` has a script, jazari uses the branch's new one once. jazari tells you,
     and that change gets full code and security review.
   - it scans the diff for credentials, including key files, tokens, JWTs and passwords in URLs.

   Code without a checks script fails this gate. The commit that passes is pinned: every later stage judges
   it, and the merge uses exactly that commit.
2. **CI on GitHub**, only when the product has it on (see "CI on GitHub" after this list). jazari pushes the
   task branch, and the next gate starts after the product's workflows pass on the pinned commit.
3. **The evaluator.** A separate, read-only judge with a fresh context scores the work against the builder's role
   rubric (`assets/jazari/rubrics.md`):
   - every role is judged on: done as asked, claims match evidence, scope, and no secrets.
   - each kind of work adds its own criteria: code, plan, design, docs or security.

   Each criterion is pass or fail, with evidence. jazari gives the harness's check output and the CI result to the
   judge as evidence. So a claim like "the tests pass" is verified, not believed. When CI on GitHub is off, the
   judge is told so, and it does not ask for CI proof that a worker can't get. To pass:
   - every critical criterion must pass.
   - at least 80% of all criteria must pass.
   - the overall score must be 4 or 5.
4. **Code review, then security review.** Both reviewers are read-only. Changes to `*.md` files only skip both
   reviews. Any other change, `team/checks.sh` included, gets both.
5. **The merge queue.** jazari builds the merge commit aside, and `team/checks.sh` runs again on the merged result.
   Only then does the base branch move. The base branch is `develop` when the repo has one, so `main` keeps
   only your releases. Without `develop`, it is `main`, then `master`.

A failed gate sends a fix task back to the role that built the branch. The fix carries the findings, the failed
criteria and the original spec. After three rounds the task waits for you. A merge that conflicts goes back to
the builder. If your checkout of `main` has uncommitted changes, the merge waits until it is clean. jazari pushes nothing,
except a task branch for CI on GitHub when you turn it on.

**CI on GitHub.** Workers can't push, because they have no GitHub login and the proxy limits their network.
So a worker can't prove that the product's GitHub workflows pass, for example a Windows job. Turn CI on for a
product with `jazari build ci <product> on` (or `/ci on` in the build shell). Then jazari runs CI for the
workers:

1. A branch passes the checks and the secret scan. Then jazari pushes only that branch from your computer, with
   a lease on that one branch: `git push --force-with-lease=refs/heads/jazari/task-N:<last pushed commit>
   origin refs/heads/jazari/task-N:refs/heads/jazari/task-N`. No worker sees a token.
2. On later ticks, jazari reads the runs for that branch and commit with `gh run list`, once a minute. The
   supervisor does other work in the meantime.
3. When every run passes, the evaluator starts with the result as evidence, and the merge can follow.
   - A failed run sends a fix task to the builder. The fix carries the failed jobs and the end of their log
     (`gh run view --log-failed`).
   - Runs that don't finish within 45 minutes count as "CI timed out", and a fix task goes to the builder.
4. After the merge, jazari deletes the remote task branch. It deletes the branch only if the branch still has
   the commit that jazari pushed.

jazari never pushes another branch, never opens or merges a pull request on GitHub, and never changes another
remote branch. CI needs a GitHub `origin`, `gh` logged in (`gh auth login`), and a workflow that runs on pushes
to `jazari/**` branches. Sometimes one of these is missing, or no run starts within 10 minutes. Then jazari
continues without CI, tells the evaluator, and tells you on Telegram once a day. The merge of a commit waits
for CI to pass. A commit that was evaluated before you turned CI on gets CI before its merge. `/ci off` works
from Telegram too. `/ci on` needs Touch ID or the Mac password, and works only at your computer. Each push and result is in the
audit record (`ci.pushed`, `ci.passed`, `ci.failed`, `ci.skipped`, `ci.deleted`). `/products` shows which
products have CI on.


**Quality per role.** Every judgment is recorded. `jazari build quality` shows, for each role and gate:
- how often it ran.
- how often it passed.
- the average score.

When fewer than 80% of a role's recent work passes its first evaluation, that kind of task moves up to a stronger
model. `jazari build quality` marks such a role with `↑ model moved up in N buckets`. See "How jazari picks the model".

**How jazari picks the model.** Before a task runs, jazari scores it and picks a model and an effort. Quality comes
first: jazari never picks a weaker model to save usage.

The score has four parts:
- **Kind:** new work, a fix, an evaluation, a code review or a security review.
- **Role:** planning roles count as larger work. Support roles can use Haiku for small, plain tasks. The work of
  a role with the security rubric counts as risky.
- **Size:** for a branch that exists, the files and lines it changes. Small is at most 3 files and under 150
  lines. Large is more than 10 files or more than 600 lines. For new work, jazari counts the file paths that the
  brief names and the length of the brief.
- **Risk:** words and paths in the title, the brief, the spec and the changed files. The classes are auth (login,
  session, token, password, secret and similar words), migrations, data deletion, and CI or release config. A
  false match only costs a stronger model.

The score picks a step on this ladder, from weak to strong:

| Step | Model and effort | Used for |
|---|---|---|
| 0 | Haiku | small, plain tasks of support roles |
| 1 | Sonnet · medium | small, plain work |
| 2 | Sonnet · high | medium work, planning roles, evaluations and reviews of plain changes |
| 3 | Opus · high | risky or large work, every security review, and judges of risky or large changes |
| 4 | Opus · xhigh | work that is both risky and large |
| 5 | Opus · max | the highest step that the score or learning can reach |
| 6 | Fable · max | only after failures |

- **The token's plan.** The token that runs the task decides which models it can use. Max 5x and Max 20x can use
  every model. jazari assumes that Pro can't use Opus or Fable, so on Pro the Opus steps run on Sonnet at
  `xhigh` or `max`. Claude Code can refuse a model for a token. Then jazari records the refusal and runs the task
  again on the strongest model that the token has left. The reason says so, for example
  `Sonnet · max: this token can't use Opus`. After a day, the token tries the model again. Only
  a status 404 or Claude Code's own words for a refused model count, so another error never takes
  a model away. When Claude Code refuses the effort flag by name, the token runs without it for a
  day. A refusal does not count as a failed try. Any other early stop of a run is a crash.
- **Several tokens.** A task needs the strongest choice that any of the saved tokens can make. A token that can't
  reach that model does not run the task, so automatic switching never moves a task to a weaker model.
- **Failures move a task up.** Each fix round moves the next run up one step. A fix round follows a failing
  evaluation, review, check or test. A run that reports that it failed also moves the next try up one step.
  A usage limit, a timeout, a crash, a refused model or a pause for the caps does not move a task up.
- **A run out of turns moves a task down.** A stronger effort uses its turns faster. So each run that
  reaches its turn limit moves the next run one step down, but never below the planned step. The next
  run also does less (see "One step after a run out of turns").
- **A fix of docs only stays small.** A fix task whose findings name only Markdown files runs on Sonnet
  medium, whatever its round, with half the usual turns.
- **Learning.** After the first evaluation of a branch, jazari records the result for the bucket of the branch's
  first task. A bucket is the kind, plain or risky, and the size, for example `work:plain:small`. The record
  also keeps the role, the model, the effort, the tokens and the fix rounds. When fewer than 80% of at least 5
  of the last 10 results passed, the bucket and role move up one step. A bucket moves down one step only when
  all of these are true:
  - the bucket is plain.
  - at least 12 results are known, and at least 95% of them passed.
  - the branches needed 0.2 fix rounds or fewer on average.
  - at least 20 results came in after its last move up.

  A move down never goes under Sonnet for work, and never more than one step under the score. A role that moved
  to the lead model in an earlier version starts one step up in every bucket. Its results then move each bucket.

**Changing the team.** `jazari build personas --export` copies the built-in `personas.md` and `rubrics.md` to
`~/.jazari/build/`. jazari uses your copies from then on. `jazari build evals` checks a change with effort
matched to its size, so a small edit costs little or nothing:

- **No change:** each role, each rubric group and the evaluator have a fingerprint. If none changed, jazari spends no
  tokens.
- **Lint, always run, free:** it finds duplicate or missing roles, unknown rubric groups and rubrics with no critical
  criterion. It also finds unsafe instructions and the prompt-size budget. Unsafe instructions are such as "git push" or "always approve".
- **A minor edit (a few words):** lint only, then the canary watches live results.
- **A moderate edit:** the judges see only the known-bad calibration cases (`assets/jazari/evals.json`).
  It is one batched call per rubric group, on the small model at low effort.
- **A major change:** every case, on the plan's build model (Sonnet) at high effort. This is the model that
  judges plain changes. A change counts as major in four cases.
  First, a criterion is added, removed or re-weighted. Second, a role's tier or rubric changes.
  Third, more than a third of the text changes. Fourth, it is the first check.

A judge that approves one of the planted defects blocks `jazari build supervisor`. Such defects include missing tests
behind a "tests pass" claim, SQL injection and scope creep. They also include a committed key, a vague plan and poor contrast.
They also include a wrong command in docs and an unproven security finding. `--skip-evals` overrides the block. jazari tags live judgments
with the role's prompt version. If a changed role passes clearly less often than its earlier versions, jazari
tells you.

`jazari build evals --chat` checks the chat (see [The chat](control.md)) instead of the team. It asks 4 questions in fake worlds:
- a task is blocked because its branch is behind main.
- the supervisor made a decision that is out of date after a cap change.
- two queued tasks repeat finished work.
- follow-up tasks start before a milestone that has a deadline.

Each question runs on Sonnet and on Opus with the real model, and jazari prints a score for each run. The score counts the tools that the chat read, the shape of the answer (the state line first, a numbered cause, numbered yes/no asks) and the actions that it proposed. The command spends Claude usage, so set `JAZARI_HOME` to a scratch folder. jazari saves the run there, in `chat-evals/`. `cargo test` runs the same scenarios with a fake model.

**Two modes, set per product.**
- **Normal (the default):** jazari does the tasks from your ideas and answers, then stops.
- **Autonomous:** when none of your tasks can start, jazari keeps improving the product. This includes the time when
  your tasks wait for your answer, or wait for another task to be merged. The jobs are a bug hunt, a dependency
  vulnerability check and a red-team attack on the local app. They also include a usability and accessibility audit,
  a performance check, a docs refresh, and finding the next improvement. Each job runs only when it is due and the
  code changed since it last ran. So an idle product costs no tokens. Cheaper plans run the jobs less often.
  For example, the bug hunt runs weekly on Pro.
  It runs every 2 days on Max 5x and daily on Max 20x.

Use `jazari build new <name> <idea> --autonomous`, `jazari build mode <product> autonomous|normal`, or
`/mode` in Telegram.

**Run a job now.** `/job <job> [product]` queues one of these jobs at once, as a normal task for the product.
It works in any mode. Without a product, it uses the current product. For example, `/job red-team` starts a
red-team attack on the current product. jazari then counts the job as run, so the schedule does not queue it
again before its next interval. `/job` alone lists the jobs: `bugs`, `dependencies`, `red-team`, `ux`,
`performance`, `docs` and `next`. It works in the build shell, on the jazari build row of the dashboard and in
Telegram. In the shell and the Build view, it asks for Touch ID or the Mac password, like `/task`. On the
command line, use `jazari build job <job> [product]`.

**What needs you.** Every message jazari sends you is a short card in Easy English:
1. the decision, as the title. For example: "Task #119 keeps failing its checks (4 tries). How should the team go on?"
2. why the team needs you, in one line.
3. what failed, in at most 5 lines. jazari takes them from the log: the names of the failing tests or checks,
   the error lines, and the failing command with its exit code. Passing tests, timings and YAML blocks are left
   out, and a repeated line shows once. When no line looks like a failure, the last 3 lines show.
4. the choices, numbered, with the recommended choice first and what each one does.
5. how to reply.

The Build view shows a question and an approval the same way, in the task's details. The full question, the
worker's summary and the brief stay hidden until you open the task's details with `enter` on an empty field. The full log is always in the task's brief.
In the dashboard, the question or approval of the oldest waiting task docks over the input field on the jazari build row. On a product's team row, the box shows that team's task. Pick an option with its number, or type your own answer in "Type something". An approval offers Approve and Deny. See "Questions and permission prompts" in [watch.md](watch.md).
You can also type `/answer <task> <text>` to answer, `/approve <task>` to approve and `/deny <task>` to deny. To close the task, type `/cancel <task>`.
A task that waits for you stays paused until you answer.

When a task keeps failing and the egress proxy refused a host that is not in `team/EGRESS` yet, the first
choice is "Allow `<host>`". In the open mode, the proxy refuses only the hosts of the hard lines. Add the host to `team/EGRESS` on the base branch, then pick it. Only you can add a host.

Options come as buttons. A worker that needs a decision asks this way, and you tap a button or reply with
`/answer`. To deploy, spend money or contact real users, a worker must ask for approval with ✅ Approve and ❌ Deny
buttons. No production, payment or outreach credentials ever enter the container. Approved work comes back as
runbooks for you to run.

**It pushes back.** Workers check your instructions against the threat model, the security rules, the ADRs and user
data. When an instruction conflicts with them, they ask instead of following it silently. They offer a safer
alternative with the evidence. You decide, and a choice against the advice is recorded as an ADR with your reason.
A few choices cross a hard line. They are shipping a known critical vulnerability, a secret in the code, harm to user
data, or anything illegal. For those, a button isn't enough. You reply with `/answer <task> override: <your reason>`.

**The team decides routine questions by itself.** You give the idea. The team's roles solve the problem.

When a worker asks a question, jazari's own chat engine looks at it first. It is the `claude -p` engine of
jazari's chat, with read tools over jazari's store, the diagnoses and the product's files. It answers as the
product's role: the chief of staff, or the security architect for a security task or a question about auth,
secrets or permissions. The engine reads what it needs and proposes one option, with its reasons. You get no
Telegram message while it looks.

The engine's proposal is data. Only code applies an answer, after a fixed check. No model takes part in that
check. The check judges what the chosen option does, not the words of the question. Routine means that the option
only changes code, tests or docs in the task's branch. Code applies the engine's answer only when all of these are
true:

- The question has at least two options, and the engine names exactly one of them.
- It is one question, not several at once, and it is not a hard line or a deploy, spend or contact request.
- The chosen option's label, what it does and the engine's reason have no hard-line word, and no price such as
  `$49`. The hard-line words cover these things: a deploy, release, tag, merge or push; spending money; contact
  with real users, testers or a waitlist; deleting, removing, resetting or migrating data; keys, secrets, `.env`
  and credentials; servers, accounts and production config; the sandbox and the network outside it (`curl`,
  URLs, uploads, webhooks); reaching many people (public, all users, everyone, invites, posts); live
  systems and infrastructure (flags, restarts, scaling, clusters, Kubernetes, nginx, `fly.toml`, tiers,
  upgrades); tables, databases, vaults, tokens such as JWTs, and `git clean`; and legal matters. jazari's
  own options ("Smaller steps", "Try again" and "Explain the blocker", with jazari's own text) skip this word
  check, because what they do is known. The hard-line flag still applies to them. The check matches whole words, ignores case and also reads common
  spelling tricks, such as `d3ploy` or `de-ploy`.
- That text was not cut short, it says what the option does, and it has no unusual characters, such as look-alike
  letters.
- The team answered this task fewer than 3 times before.

So the team can answer "Smaller steps" on a docs task of a security product. It never answers "Deploy to
production". A report with no question gets jazari's own question about how to go on. The engine looks at that
question too. But a report that names a hard line itself, such as "Need the Stripe API key", comes to you.

Each decision is a short decision record: the question, the choice, why, the other options and how to undo it.
jazari can't write to the branch without a run. So the record goes into the task's brief, and the next run commits
it as `team/decisions/NNNN-<slug>.md` on the task branch. The audit record gets a `task.decided` entry and a
`task.auto_answer` entry, and `jazari build tasks` shows the task as "answered by jazari". While the task is still
queued, `/answer <task> <answer>` replaces the team's answer.

A proposal that fails the check, or no clear proposal, reaches you as a question. The engine's proposal is then
the recommended option, when it made one.

Sometimes the engine can't decide. The call failed, or it did not end within 15 minutes, or the chat may not run
now. The chat may not run when `chat_auto` is off, when the usage limit refuses the call, or when the chat's budget
has no room for it. A call needs room for 60,000 tokens, and 100,000 tokens stay for your own questions. Then the
fixed rule decides: the same check, on the worker's own recommended option. The decision record says "decided by
the fixed rule, the engine was not available" and why. Only a question that fails the check reaches you, so an
engine outage never adds a stop.

**A hard line stays the founder's.** No automatic path answers a task whose question is a hard line: not the
engine, not "Smaller steps" by itself, and not the requeue of a wait for other work. A diagnosis adds only its
cause to such a question. It never changes the options or the recommendation. The override check compares your
answer with the worker's own recommendation, which jazari keeps when the question is made. So a recommendation
that jazari or its model writes later never counts as the worker's.

Each engine call counts against the chat's budget. A task gets at most one engine call in each state. jazari
never retries a call in a loop. A message to a linked session about the question names the chat question's id,
such as `(question q1796717254607)`, so the session can pass on your short answer with `--question`.
`jazari build auto-answer <product> off` sends every question of that product to you.

**It tells you when your answer did not help.** Some answers need a change outside the task, for example in the
worker image or in the allowed hosts. The task can't make that change, so it asks about the same thing again.
An answer counts as one that did not help in two cases. Either the next question is about the same thing, or the
question offers your answer again as an option. After one such answer, the question card says so. After 2, you
get a "still blocked" card instead. It lists those answers and has no buttons, so you don't send the same answer
again. jazari does not answer such a task by itself, and the audit record gets a `task.stuck` entry. A new,
different question starts the count again from zero. A run can also end blocked but say nothing that you could
answer, for example only "placeholder". That run counts as a failed run, so you don't get it as a question.

**It learns how you like the work.** Everything you tell jazari is a signal. Signals are answers, ideas, `/feedback`, and plain
messages that are sorted as feedback. A small batched call turns the signals into short rules, such as "Primary buttons are green".
- **Learn:** A rule becomes active after you say it 3 times, or 2 times when you are firm ("always", "never").
  `/prefer` sets one at once.
- **Use:** each role gets only the rules for its area. A designer gets design rules, and a writer gets copy rules.
  The evaluator checks them, so you don't have to ask a fourth time.
- **Change:** When you go in a new direction twice, the new rule replaces the old one. The old one stays in the
  history.
- **Fade:** A rule you haven't mentioned in 60 days becomes a suggestion, which is followed but not checked.
- **Refuse:** A request that would weaken quality or security, such as "skip the tests", is never learned as a
  rule.
- **Tell you:** changes are not pushed to Telegram. `/prefs` lists them, each with `/forget <id>` to undo it.
  The whole profile is in `~/.jazari/build/FOUNDER.md`.

**It learns from its own rework.** When a branch needed fixes before it merged, jazari draws a one-line lesson
from what the gates found. The next workers get it, and every 5 lessons a task writes them into the product's
`team/LEARNINGS/`. When the same review criterion fails 3 times in two weeks, jazari proposes an automatic check
in `team/checks.sh`. That is the cheapest lasting fix. You accept it with one tap.

**It improves the team itself.** From time to time, jazari holds a team retro. It looks at which review
criteria failed, and it proposes changes to the roles and the rubrics:
1. **When:** every 7 days (14 on Pro). A retro needs at least 10 new judgments, and some of them must have
   failed. When nothing failed, jazari makes no call.
2. **What:** one call on the plan's lead model reads the failed criteria per role. It also reads the scores and the
   lessons from rework. It proposes at most 3 small edits. An example is a new line for the Backend Engineer: "quote
   the checks' output in your summary". It leaves out `team/checks.sh` failures from before the current
   jazari version, because an update can fix the harness or the tools in the worker image.
3. **Fixed checks:** jazari drops an edit that weakens the team or doesn't fit. That is an edit that:
   - removes a criterion or a `[critical]` mark.
   - changes a heading (a role's tier or rubric) or the scoring rules.
   - matches no passage, or more than one.
   - fails the lint of `jazari build evals`.
4. **You decide:** you get one card with ✅ Accept and Ignore. `~/.jazari/build/retros/<id>.md` shows every
   change before and after. `jazari build retro` shows the open proposal, and `--now` runs a retro at once.
5. **Apply:** before its next task, the supervisor backs up the files to `retros/<id>/`. Then it writes the
   changes and calibrates the judges. If a judge check fails or can't run, jazari puts the backup back.
   After that, the canary compares the changed roles' live results with their earlier versions.

jazari writes only the file that the changes touch, as your own copy in `~/.jazari/build/`. jazari then uses
that copy instead of the built-in file. So later jazari updates to that file don't reach it.

**Skills.** Workers get jazari's skills in their Claude folder. The default is Easy English, with its checker.
`"jazari": {"skills": ["easy-english", "ae-bangla-copy"]}` in `settings.json` picks others, and `["all"]` gives
every skill in the library. The checker's report on changed docs goes to the evaluator as evidence.

**The container.** The first task builds the worker image (`jazari-worker:4-<version>`). It has Node.js, Python 3, Rust with clippy and rustfmt, a C toolchain, git, ripgrep and shellcheck. Workers install anything else in user space. The first task then creates the product's container
(`jazari-<name>`). The container:
- sees only the product's work folder (the clones jazari makes), mounted at `/work`.
- runs as a normal user, with no Linux capabilities.
- is limited to 2 CPUs, 2 GB of memory and 512 processes.
- is restarted before every task and every check run, so nothing a worker starts outlives it.
- uses the image of the running jazari version. jazari removes the images of earlier versions when it
  replaces their containers.
- reaches the network only through the product's egress proxy (see the next paragraph).

**The network.** Each product has its own internal Docker network (`jazari-net-<name>`), which has no route
out. Its worker container is only on that network. Its one way out is the product's proxy
(`jazari-egress-<name>`, a small tinyproxy container). The proxy has two modes. You choose the mode with
`jazari.egress` in `settings.json`:

- `open`, the default: workers can reach every host, except the hosts of the hard lines. The built-in block
  list (`BLOCKED` in `src/jazari/egress.rs`) has these groups:
  - payment APIs, such as `api.stripe.com` and `api.paypal.com`
  - mail, text and chat messages to people, such as `api.sendgrid.com`, `api.twilio.com` and `hooks.slack.com`
  - deploy and cloud control, such as `api.vercel.com`, `api.fly.io` and `ec2.*.amazonaws.com`
  - sites that take anonymous uploads or catch requests, such as `pastebin.com` and `webhook.site`.

  A host in the product's `team/EGRESS` is taken off the block list for that product.
- `allowlist`: workers reach only these hosts:
  - the Claude API: `api.anthropic.com`
  - the package registries: `registry.npmjs.org`, `pypi.org`, `files.pythonhosted.org`, `crates.io`,
    `index.crates.io` and `static.crates.io`
  - GitHub: `github.com`, `codeload.github.com` and `objects.githubusercontent.com`
  - the hosts in the product's `team/EGRESS`.

`team/EGRESS` has one host per line. `*.example.com` allows the subdomains of `example.com`.
jazari reads `team/EGRESS` from the default branch, so a worker's branch can't add a host before it is
reviewed. A change to the file gets the full code review and security review. The proxy tunnels only to port
443. The container's DNS server is set to an address where nothing answers. So it can't look up outside
names, or send data out inside DNS queries. Each host that the proxy refuses goes in the audit record as
`egress.denied`. Telegram asks you once per product and host whether to add it to `team/EGRESS`. In the open
mode, this happens only for a host of the block list.

Workers run with permissions bypassed, which applies only inside that container. Only the Claude runs get the
login token. The checks and git commands don't. A run is stopped after 45 minutes.

**The risk check in the container.** jazari's risk check also runs inside the container, before each tool call
of a worker. Permissions are bypassed there, so the check is what stops a risky command. The image installs
the Linux jazari of the same version from its GitHub release and checks the file's sha256. The check passes
to each run through `--settings`, which the worker can't change. It also sets `disableAllHooks` to false, so a
project file can't turn the hook off. The check ignores the settings inside the container, and the worker
can't remove the program. Nobody can answer a question during a run. So a call that the check would ask
about is refused, like a call it blocks. The worker is told to stop with the status "blocked" and to ask you
what it needs. Each refusal goes in the audit record as `risk.refused`, with the task, the rule and the
reason. jazari runs the same check again outside the container, on the call's own input, before it writes
the entry. So a command that only prints a refusal adds no entry. A development build has no release to
install. So it gets an image without the check,
and jazari says so when it builds that image.

**Limits to know.** These are not handled yet. The plan to fix them is in
`docs/plans/2026-11-26-jazari-hardening-followups.md`:
- **Allowed hosts that take uploads.** The proxy checks only the host name. Some allowed hosts accept uploads
  from anyone with a token. Examples are a push or a gist on GitHub, and a new package on npm, PyPI or crates.io. With such a
  token, a worker can send data out through them. A worker has no such token by default. But a token in a
  prompt, an issue or a file of the repo opens that way out. Keep tokens out of what the workers read.
- **The rule to ask first.** The workers must ask you before a deploy, a spend or contact with users. That is
  still a rule that they follow. The proxy makes it hard to break, but only for the services that it knows.
  In the open mode, it blocks only the hosts of the built-in block list. A service that is not on that list
  is reachable. Workers have no tokens for such services by default, so they can't use them. Keep tokens out
  of what the workers read. For the strict allow list, set `jazari.egress` to `allowlist`.
- **The audit record's check stays on your Mac.** Someone with access to your Mac can rewrite the record and its
  saved head together, and `jazari build audit` won't notice. A copy that this machine can't change would fix
  that, and it is planned.
- **Stopping during a task.** Ctrl-C, or macOS stopping the service, lets the supervisor finish the task it is on.
  Then it saves the audit head and exits. A second Ctrl-C stops it at once. macOS waits only about 20 seconds,
  so it cuts off a long task. Then the head is not saved, and the task goes back in the queue at the next start.
- **The hard-line flag comes from the worker.** A worker marks a question as a hard line, so the written override
  is a courtesy check, not a gate. The gates still stop the real risks. These gates are the checks and the reviews. Also, no production,
  payment or outreach credentials are in the container.

**Usage limits.** Each run reports the 5-hour and 7-day windows, and jazari waits when it must.
- When the next task would eat into the share kept for you, jazari sleeps until that window resets. On every plan, jazari keeps 30% of the 5-hour window for your own sessions.
  It also keeps 25% of the 7-day window for them.
  So it stops at 70% and 75% of the account's use. Bigger plans get more turns per task, not a smaller share.
  Desk hours change these stops on your own account (see Desk hours).
- It also sleeps if a window refused the run.
- It sleeps when it is ahead of an even pace through the week. This weekly pace applies only when the work
  can't move to another token. That is the case with one token, or with automatic switching off (see Claude tokens).
  The pace holds work at about the 7-day cap times the share of the week that has passed, plus 10 points. You can turn
  it off (see Weekly pace). Then only the hard limits stop work: the 7-day cap or the plan's reserve, a refusal from
  Claude and the token caps.
- A task refused for usage goes back in the queue without counting as a failure. The same is true for a run
  that the limit cuts off in the middle of its work. Claude Code can end such a run without the worker's
  report. Then the run ends with Claude Code's own notice, for example `You've hit your limit · resets 2:10pm`
  or `5-hour limit reached`, or with an API error 429. jazari then marks the fullest window of that run's
  reading as refused. So the task waits for the reset of that window, and it does not retry at once. If the
  limit cuts the run off again right after the reset, the task waits for the next reset. Without any reading,
  the task waits 15 minutes and tries again.
- A window with the status `allowed_warning` only warns that the limit is near. The run continues, and its
  result counts as usual.
- Near the point where work stops, a task waits unless the 5-hour window has room for a run of its own model.
  Opus and Fable need 6 points of the window, Sonnet 3 and Haiku 1. After 5 runs of a model, jazari uses the
  median rise of the window over those runs instead. The task keeps its model and shows why it waits, for
  example `paused: Opus needed, 5h window resets in 1h 20m`. A smaller task that fits can start first.
- `jazari build limits` shows the last reading, your caps, jazari's own tokens and whether it would start a task.
- A run saves its reading, but no run starts while a window is over its cap. So the scheduler also reads the
  live figures of your own sessions' status lines, the same figures as the usage guard. A live figure counts
  for a window with the same reset time, so the figures of another account's token never mix in. When the live
  figure is at least 20 points lower, the usage was reset on claude.ai: the scheduler can start tasks again at
  once, and jazari's own token budget for that window counts from the reset.
- `jazari build limits` also shows the share of the 5-hour window of each model that the token can use. A reading
  has only the 5-hour and the 7-day window of the account, so the share of a model is what one run of that model
  takes from the 5-hour window. The line says whether a run fits in the points left before work stops. When it
  does not fit, the line gives the time to the reset and the points left, for example
  `Fable 6% (waits for the reset in 2h 9m, 4% left)`. In the JSON, `models` lists `model`, `run_pct`, `left_pct`,
  `fits` and `resets_at` for the token in use, and each entry of `tokens` has the same list.

**Usage caps.** You can set your own limits in place of the plan's share. jazari saves them in `settings.json`,
and the supervisor reads them before each task, so a change needs no restart.

```sh
jazari build limits --max-5h 40 --max-7d 30    # stop when the account has used 40% of the 5-hour or 30% of the 7-day window
jazari build limits --max-tokens-5h 2M         # stop when jazari has used 2M tokens in this 5-hour window
jazari build limits --max-7d off               # remove one cap
jazari build limits --clear                    # remove all caps
```

- The Settings view (`,`) has four rows for the caps in the Build area, under "Claude plan": 5-hour cap (%),
  7-day cap (%), Tokens per 5 hours and Tokens per 7 days. Each row shows the value in effect. A percent cap that
  is not set shows the plan's stop point, for example `70% (plan reserve)`. A token cap that is not set shows
  `no cap`. Enter opens a field for the value. It checks the value as the command does: a percent from 1 to 100,
  a token count such as `500k` or `2M`, or `off` to remove the cap. Add `until 13:00` or `for 2h` to make the
  change temporary, and the row then shows `95% until 13:00, then 80%`. A higher cap, or `off` on a token cap,
  asks for Touch ID or your password. The view has no way to remove all caps at once.
- You can also change a cap with a plain-English request in the dashboard, for example `set the weekly cap to 90%
  until Friday`, or with `/setting max_7d 90 until 13:00`. Both run the same code as the Settings row and ask for Touch ID
  in the same cases. `jazari build limits` stays the command line for the same change.
- **Weekly pace.** The setting `weekly_pace` is `on` by default. While it is on, jazari holds its work at a level
  that depends on the week. The level is the 7-day cap times the share of the week that has passed, plus 10 points.
  For example, on Tuesday at 10:29 with a 95% cap, the level is 65%. So jazari can wait for hours with tasks in the queue.
  `off` removes this hold, and jazari can use the 7-day window up to its cap. The 7-day cap or the plan's reserve,
  a refusal from Claude and the token caps still stop work. The setting is a row in the Settings view, in the Build
  area after the 7-day cap. Enter turns it on or off. You can also type `turn off the weekly pace until Friday`,
  `/setting weekly_pace off for 8h` or `/setting weekly_pace off until reset`.
  The change `off` asks for Touch ID or your password, also when it is temporary, because it lets jazari use more of
  the week. The change `on` does not ask. A temporary `off` is put back like a temporary cap, and the row shows
  `off until Fri 00:00, then on`. `jazari build limits` shows the line `weekly pace: off until Fri 00:00, then on`,
  or `weekly pace: off`. Its JSON has `weekly_pace` (false when it is off) and `weekly_pace_returns_at`.
  A change wakes the supervisor within 5 seconds, also from a pace sleep.
- A temporary change ends at `for 2h`, `until 13:00`, `until 6pm`, `until tomorrow`, `until Friday` or
  `until reset`. A clock time that has passed means the next day. A day, such as `tomorrow` or a weekday, means
  the start of that day (00:00, local time), and a weekday is the next time it comes. A time that is not today
  shows with its weekday, for example `90% until Fri 00:00, then 60%`. A time more than 6 days away also shows
  its date, for example `Tue 2027-01-12 14:00`.
- A temporary change that ends more than 7 days from now asks for Touch ID or your password. This is also true
  for a stricter value.
- While a temporary change runs, jazari also compares the new value with the value that comes back after it. A
  change asks for Touch ID when its value is looser than the value that comes back, and it ends later or never
  ends. For example, the row shows `95% until 13:00, then 60%`. A new cap of 95% or 90% with no end asks first.
- `off` on a percent cap goes back to the plan's reserve, for example 70% for the 5-hour window. That is stricter
  when the cap was above the reserve, so it asks for Touch ID only when the cap was below it.
- The window percentages count the whole account: your own sessions and jazari's runs together. So a percent cap
  limits the total. It replaces the plan's share for that window, and the weekly pace spreads that cap over the week.
- A token cap counts all of jazari's own use, and nothing of your own sessions. It adds up the input and output
  tokens in the current window from two sources:
  - the task runs that ended in the window.
  - jazari's own small model calls on your computer. These calls sort your messages, run discussions and check the
    judges. They also learn your preferences, draw lessons from rework and run the team retro. Each call is kept in the `host_calls` table
    with the token that it ran on and what it was for.

  Cached reads are not counted. jazari cannot measure its own share as a percentage, because Claude reports only
  the total for the account.
- A run that crashed or timed out gives no final report. Only the final report adds up a run's tokens. So
  jazari adds up the usage of the model messages that it saw before the run stopped (`runs.counted` is `partial`).
  If it saw none, the run's estimate counts in the budget in their place (`runs.counted` is `estimate`). These
  runs are not used for later estimates.
- jazari checks the caps before it starts each task. It does not stop a task that is running. So a long task
  can go past a token cap, and the next task waits. The audit record gets `budget.overshoot` with the numbers.
- When a cap stops work, the sleep reason names that cap. For example: "5-hour usage is 41%, and your 5-hour cap
  is 40%".
- A sleeping supervisor decides again at once when you change a cap, the plan, a saved token or a product's
  mode, from the CLI, the dashboard or Telegram. It compares those settings every 5 seconds and writes
  `Settings changed: deciding again.` to its log. A queue that was idle because of the old caps starts without
  waiting for the old wake time.

**Desk hours.** Desk hours keep your own Claude account free for you while you work at the desk. They
are off until you turn them on.

```sh
jazari build desk                                       # show the setting and what it does now
jazari build desk on                                    # turn on: 09:00–18:00 at UTC+6, Sunday to Thursday
jazari build desk --hours 09:00-18:00 --utc +6 --days sun-thu
jazari build desk --override today                      # jazari works in desk hours until today's desk hours end
jazari build desk --override on                         # jazari works in desk hours until you turn the override off
jazari build desk --override off
jazari build desk off
```

A change of the desk hours asks for Touch ID or your password. A session can't change them.

The rules count only on the account that your own sessions use. That account is the `default` token,
or a token that you saved with `--mine`. Other accounts keep their own rules. With automatic switching on, jazari's work moves to
them in desk hours.

- In desk hours on an office day, jazari starts no new task on your account. A running task is never
  stopped. Urgent work can still start. Urgent work is a fix that a branch needs before jazari can merge
  it, and a task that you answered. In desk hours, urgent work stops when the 5-hour window reaches
  30%, so most of that window stays yours. In the 7-day window it stops at the plan's reserve (75%), or
  earlier to keep the share for the office days left. A task that waits shows the reason, for example
  `#12 desk hours 09:00–18:00 (UTC+6): new work starts after 18:00` or
  `5-hour usage is 31%; in desk hours urgent work stops at 30%`.
- Outside desk hours, and all day on days off, jazari works up to 95% of each window. The plan's reserve
  does not count then. The last 5% stays for help chat, Telegram replies and jazari's own model calls.
  Your caps from `jazari build limits` still count when they are lower.
- jazari times its night work so that a fresh 5-hour window starts at about desk start. A 5-hour window
  starts at the first use after a reset, and it lasts 5 hours. So jazari starts no task in a window that
  would still be open 15 minutes after desk start. When no window is open, it starts no task if the new
  window would still be open then. A task can also open the next window. So in the last 30 minutes of a
  window, jazari starts no task if the next window would be open at desk start. For example, take desk
  hours from 09:00. A window that began at 04:00 resets at 09:00, so a task can start in it. A window
  that began at 04:30 gets no new task.
- jazari keeps part of the 7-day window for the office days that are left before that window resets. For
  each of these days it keeps your use of one office day. A day that is only partly left counts as that
  part. For example, with 2 office days left and 15% per day, jazari stops at 70% of the 7-day window.
  The weekly pace does not count on your account then, because this share already spreads the week.
- jazari learns your use per office day. In desk hours it reads the 7-day window from your sessions'
  status line and from its own runs. Your use in one office day is how much the window grew in that day's
  desk hours. jazari takes the 90th percentile of your last 30 office days and adds 3 points. So it also
  covers a busy day. Until jazari has measured 5 office days, it keeps 15% per office day. jazari does not
  measure a day without new use, or a day with the override on.
- jazari does not run in desk hours, so the reading from its own last run gets out of date. So for
  these rules jazari also reads your sessions' status line, and it uses the newer figures. A status
  line report counts only when it is from the same account as jazari's token. jazari knows that when
  the report's 7-day window resets at the same time as the window in its own reading. After that, it
  remembers the account, and it ignores a report that names another account.
- The override lets jazari work in desk hours too, for example while you watch its work. Then only the
  95% stop and your caps count. New work does not wait for the end of desk hours. jazari does not time the
  5-hour window, and it keeps no 7-day share. `--override today` ends when today's desk hours end. On a day off, it ends when the
  next desk hours end. `--override 15:00` ends at 15:00 in the desk hours' time zone.
- `/limits` and `jazari build limits` show what desk hours do now, and your use per office day.
- The Settings view (`,`) has a Desk hours row. Enter steps through off, on, an override until today's
  desk hours end, and an override with no end. Turning desk hours off or adding an override asks for
  Touch ID or your password.

**Scheduling by the token budget.** The token caps are jazari's budget. Before a task starts, jazari estimates
what the task will cost. Then it starts only work that fits in the tokens that are left.

- The estimate comes from earlier runs of the same kind and role. A fix is compared only with other fixes.
  jazari takes the 75th percentile: 3 of 4 earlier runs used no more than the estimate. It needs 3 runs of the
  role. With fewer, it uses runs of the same kind by any role. Without any runs, it uses 40k tokens for work.
  It uses 30k for a fix, an evaluation or a review. A brief that is longer than usual raises the estimate by up to half.
  A shorter brief lowers it by up to a fifth.
- Each run records its estimate next to the tokens that it used, so the next estimates learn from it.
- 10% of each token cap is kept for urgent work. Urgent work is a fix that a branch needs before it can be
  merged, and a task that you answered.
- Tasks still go by priority (`/top`), then by age. A task that waits for another task, waits for your answer,
  or was cancelled never starts. A paused task (`/pause_task 4`) does not start until `/resume_task 4`. If the first task does not fit, it waits with a reason, and a smaller task
  behind it can start. Here is an example of a reason:
  "#12 waits for the 5-hour window: needs ~120k, 40k left after the 90k kept for urgent work, resets Tue 15:30".
- When 20% of a cap or less is left, the budget is low. Then the cheapest of the tasks with the same priority
  goes first, and the team retro waits. The budget stays low until 30% is left again, so it does not switch on
  and off after every run.
- A task that has waited 6 hours and still does not fit stops other work from going ahead of it. Urgent work
  can still start. So the waiting task gets the room after the window resets, and no task waits forever.
- A task bigger than a whole window waits for a fresh window, and then it starts.
- Work that needs no tokens never waits for the budget. This work is the merge queue and CI on GitHub. It is
  also a review whose branch moved, because jazari skips that review without a run. The checks and the secret scan run right after a worker run, and
  they need no tokens either.
- `/limits`, `/status` and the Build view show the budget that is left and when each window resets. They also
  show why the next task waits.
- The budget is kept per Claude token (see Claude tokens). Each token has its own usage reading, its own
  refusals, its own caps and its own budget. A run counts only toward the budget of the token that it ran on.
  With only the `default` token, everything works as it did before saved tokens.

**Telling you.** When Telegram is paired, jazari sends you a message only when you must decide or act:
- a question, or a deploy, spend or contact to approve.
- a task that keeps failing, or that waits until you say how to go on.
- a proposal to add a check, or a role that got worse after a change.
- a product on hold, or a supervisor that won't start or keeps failing.

**When a product can't start work.** If jazari can't prepare a product's container or its copy of
the repo, the product is on hold for 10 minutes. Then jazari tries again. Other products keep
working. The error is shown in these places, with the time of the next try:
- `jazari build status` and `/status` on Telegram
- `jazari build limits`, under "jazari would start a task now"
- the usage lines at the bottom of the Build view
- the `holds` field of `jazari build status --format json`

For example, if Docker is not installed, the line says so and names the fix.
- an audit record that was changed.

The first time a task fails 3 times in a row, the team chooses **Smaller steps** by itself. It sends no
Telegram message. The dashboard shows the answer, and the audit record gets a `task.auto_smaller_steps`
entry. If the smaller step fails too, jazari stops the task and asks you how to go on. The question has
three buttons: **Try again**, **Smaller steps** and **Explain the blocker**, and a line says that smaller
steps were already tried. jazari marks one option as recommended. If the last run ended without a clear
error, it recommends trying again. Otherwise, it recommends smaller steps. A worker's own background agents can wake it after its report. jazari then keeps
that report, so the run does not count as failed.

**A run that stops before it finishes keeps its commits.** A run can reach its turn limit, crash, time out
or fail. When the worker made commits before that, jazari keeps them on the task branch:
1. jazari fetches the commits aside. The task branch does not move yet.
2. jazari keeps the oldest commits up to the first commit that it can't keep. It can't keep a commit that
   adds a credential or does not build on the branch.
   - The kept commits can change `team/checks.sh` or `team/EGRESS`, like the commits of a run that finished.
     Then the branch gets the full code review and security review, and the checks still come from `main`.
   - The audit record, the task report and the next run's prompt name each of those two files that the kept
     commits change.
3. The branch moves to the last kept commit, but only if it still points where the run started. So jazari
   never overwrites a branch that moved during the run.

The next run of the task starts on top of these commits. Its prompt lists them and any commits that jazari
did not keep. It also lists the open steps of the earlier run's to-do list, or the earlier run's last words.
So the next run does not read the whole project again. A run with no commits changes nothing. The gates
check the kept commits only after a later run of the task ends done.

A run can reach its turn limit. Then the next run of the task gets half as many turns again, at most 75.
For example, it gets 45 turns instead of 30 on Max 5x. A task gets these extra turns only once, and no other
failure gives extra turns. The task report shows the kept commits and the extra turns.

**One step after a run out of turns.** A run can reach its turn limit. Then the next run does not get the
same brief again. Its prompt gets a section named "One step this run" with one step to do:
1. the smaller scope that jazari's diagnosis proposed;
2. else the first step that the last run left open in its to-do list;
3. else the first open item of the task.

The run commits that step as soon as it passes the checks, then goes on while it has turns left. It reports
"done" only when the whole task is done. A diagnosis counts only when it is of the state that began when the run
ran out of turns, when no answer rejected its proposal, and when its text has no hard-line word. Your own answer
ends the section. That run also uses one model step less. The section "A run out of turns moves a task down"
explains this.

**A fix task's brief.** A fix task starts with "What to fix": the findings of the evaluator, the reviewer or
the checks. The original spec follows under "Reference only, do not redo", because its work is already on the
branch. Its constraints still apply to the fix.

**Smaller steps.** When you answer a blocked task with **Smaller steps**, the next run gets a short
section named "Smaller steps" in its prompt. It tells the worker to:
- do one step only: the smallest part of the task that can pass `team/checks.sh` on its own. The worker
  takes it from the open items of the evaluator or the reviewer, or else the first open item of the task.
- not read the whole project again, but use the "Work from an earlier run" section and the files of that
  step only.
- skip docs and README changes in this step.
- commit and write the structured result as soon as that one step passes, with the status `done`. What is
  left goes in one follow-up, so the rest of the task stays open for the next run.

A later answer with another option ends this section.

**Explain the blocker.** When you answer a blocked task with **Explain the blocker**, the next run gets a new
section in its prompt. This section tells the worker to:
- change no code, and find why the task keeps failing.
- write the structured result as soon as it knows the cause. The result has the status `blocked`, the cause
  in the summary, and one exact question for you with its options.
- not write or polish notes, docs, LEARNINGS or ROADMAP files.

Such a run can reach its turn limit before it writes its result. Then jazari does not count a failed attempt.
It sends you a question with the run's last words, because the run has usually found the cause by then.

**A branch that conflicts with main.** A worker can't merge, rebase or switch branches. So a run on a
branch that conflicts with main can never pass the merge check. Before jazari starts or retries a builder
task on an existing branch, it compares the branch with main:
- The branch is only behind main and merges cleanly: the task runs. The automatic fix (see "What jazari
  tries first") can update the branch.
- The branch conflicts with main: jazari does not start a worker. The task waits, and you get a question
  in Telegram and in the dashboard. The question lists the conflicting files and the newer main commits that
  change them. jazari writes an audit entry (`task.branch_conflict`) and a "main moved" note.

The question has three options:
1. **Start again from main** (recommended). jazari points the branch `jazari/task-<id>` of the task at
   main and queues the task on it. The old branch does not change. The audit entry `task.restarted` keeps
   the commit where each branch pointed before. The next run's prompt has a section "Started again from main". It lists
   what the old branch tried and the files that it changed. It also lists the main commits that change the
   same files.
   So the worker builds only what main does not have yet.
2. **Cancel the task.** jazari cancels the task. The old branch stays as it is.
3. **Keep the branch.** You merge main into the branch and resolve the conflicts. The task waits. When the
   branch no longer conflicts with main, jazari queues the task again.

If you answer with your own words instead, jazari queues the task. If its branch still conflicts, jazari asks
again before the run. A task that waits for this choice never counts a failed attempt and never moves to
a stronger model. The chat does not diagnose it, because the question already has the facts. The task
report shows the conflict and your choice.

**What jazari tries first.** When a task becomes blocked or fails, the supervisor first tries to
help on its own. The supervisor does this when the dashboard is closed too. It runs only while the
chat's automatic fixes are on (`chat_auto`, on by default):
1. The task asks "Try again", or it failed. If its branch is behind main, jazari merges main into
   the branch. Then it runs main's checks on the result. If the checks pass, the branch moves and
   the task runs again one time. The limits of the automatic fixes apply:
   - at most 6 actions in an hour.
   - 1 retry of a task in a day.
   - a stop after 2 failed fixes of a task.
2. That fix might not apply, or it did not help. Then the chat asks itself on Opus why the task is
   blocked or failed, and what would fix it. Each task gets at most one such diagnosis in each
   state. A diagnosis uses at most 120,000 tokens. It starts only when the chat's budget still
   has 100,000 tokens for your own questions after it. A task that waits for your answer to an
   ordinary question or an approval gets none. The answer shows as a note in the dashboard and
   in the chat's thread. When no other questions of the chat are open, its proposals become
   numbered questions, and your yes runs them with the usual checks.

jazari does not send news. News is built, merged, sleeping until a limit resets, and preferences learned. Ask with `/status`,
`/tasks` or `/prefs`, and the supervisor's output has all of it.

**Pausing.** `jazari watch pause` pauses it, together with everything else jazari does on its own. `/pause`
on Telegram pauses only the supervisor.

**The record.** Every start, finish, merge and sleep is added to `~/.jazari/build/audit.jsonl`. Each entry
carries the hash of the one before it, so `jazari build audit` finds an edited or deleted entry.
- The head is the hash of the last entry. The supervisor saves the entry count and the head in
  `audit-head.json`. It does this at start, at stop and every 50 entries.
- `jazari build audit` fails when the record has fewer entries than that copy, or a different hash at that
  entry. So it finds entries cut from the end, and a record that was written again. From 50 entries on, a
  missing copy is an error too.
- If the record is already broken when the supervisor starts, it tells you on Telegram.
- Your answers, approvals and denials go in the record as `task.reply` entries, with secrets redacted. The
  supervisor writes them at its next step, because it is the only writer of the record.

**Task reports.** When a task is done, fails or waits for you, the supervisor writes a report about it. A retry or a
pause for a usage limit puts the task back in the queue. That run gets no report of its own, but the next report
shows it.
Every fact in a report comes from the task queue, the audit record or git. No model writes any part of it.
- `human.md` is short: what was asked, what jazari did, the result, what needs your attention, and where to
  look next.
- `ai.md` is the full version for Claude sessions. It has front matter with the schema and the jazari version.
  Then it has the brief and a timeline with the line number of each audit entry. It also has questions and
  answers, and your messages and what came of each. It also has approvals, gates, risk refusals, refused hosts,
  runs and tokens, the commits and files changed, and related tasks.
  Text that a worker wrote is quoted in fenced blocks marked `untrusted`.
- Both versions have secrets redacted. Reports are never sent to Telegram.
- They are kept in `~/.jazari/build/reports/<product>/task-<id>/` (under `JAZARI_HOME` when it is set).

```sh
jazari build report 12              # the short version
jazari build report 12 --ai         # the full version
jazari build report 12 --ai --path  # only its file path, to cite it
jazari build report 12 --refresh    # build it again from the current data
jazari build reports --product shop # list the reports
```

## Claude tokens

jazari's work runs on the Claude login tokens that you save. Each token is the long-lived token
from `claude setup-token`. The first token is saved as `default`. It uses the Keychain name
`jazari-claude-token` (or `JAZARI_CLAUDE_TOKEN`), so a setup from an older version keeps working
with no change.

**Keep the token safe.** The token is like a password. Anyone who has it can use your Claude
subscription. `claude setup-token` prints it in the terminal. Do not paste it into a chat, a Claude
Code session, a file or a git repository. Paste it only when `jazari build claude add <name>` asks
for it. The typing is hidden, and jazari saves the token in the Keychain or the Secret Service.

```sh
jazari build claude tokens                       # the saved tokens, in the order of use
jazari build claude add work --plan max20        # save a token: paste it, it is not shown
jazari build claude use work                     # move it to the top of the order
jazari build claude order work default           # set the order: the named tokens first
jazari build claude skip work on                 # "don't use": jazari skips it (off uses it again)
jazari build claude remove work                  # remove it and its secret
jazari build claude auto-switch on               # use the next token when the first one is full
```

- The secret goes to the Keychain as `jazari-claude-token.<id>`. On Linux it goes to the Secret
  Service (GNOME Keyring or KWallet) over D-Bus, with the attributes `application jazari` and
  `service jazari-claude-token.<id>`. No other program is needed. Without a secret store, set
  `JAZARI_CLAUDE_TOKEN_<ID>`, then run `add` and paste the same token: jazari saves the name and
  reads the token from the environment. `settings.json` keeps only the names, the order and the choices
  (`jazari.claude_tokens`, `jazari.claude_auto_switch`).
- `add --mine` marks a token whose account your own Claude Code sessions use too.
- Each token has its own plan and caps. A token's entry in `jazari.claude_tokens` can have
  `"plan": "max20"` and `"caps": {"max_5h_pct": 70, "max_tokens_5h": 900000}`. The `default`
  token uses `jazari.plan` and the caps that `jazari build limits` sets.
- The plan keeps 30% of the 5-hour window and 25% of the 7-day window for your own sessions. jazari
  keeps this reserve only on a token marked `--mine`. On a token that only jazari uses, work can use
  up to 95% of each window, or up to the token's own caps.
- Only tokens that have "use" on and a stored secret count. jazari reads the tokens again before
  each task, so a change takes effect at the next task, with no restart. A running task keeps its
  token to its end, even when you change the tokens while it runs.
- jazari's own model calls on your computer run on the token in use. The token in use is the token
  that the next task would run on now. These calls sort your messages, answer discussions, check
  the judges, learn your preferences and run the team retro. So all of jazari's usage is on its own
  tokens. When you store no token, these calls use your own Claude Code login.
- These changes ask for Touch ID or your password: `add`, `use`, `order`, `remove`, `skip … off`
  and `auto-switch on`. `skip … on` and `auto-switch off` only make jazari use less, so they need
  no check. On a computer without Touch ID, the commands run as typed. jazari then asks you before
  a Claude Code session runs them.
- Telegram can't list or change the tokens. The Settings view shows the token in use and has a
  row for automatic switching.
- Automatic switching also helps your own sessions at the usage limit. A session that stopped there
  can continue before the reset, in a fresh session from its handoff. That session runs on a token
  that is not marked `--mine` and can take work now. The section "Going on after the reset" in
  [guards.md](guards.md) has the details.

**How the scheduler picks the token.** Before each task, the scheduler (see "Scheduling by the
token budget") looks at each token on its own. A token can't run a task in these cases:

- Claude refused the last run on it. Without a reset time, the token rests for 15 minutes.
- A usage window is at the point where work stops on the token. On an account that only jazari uses,
  this point is 95%. On an account that your own sessions use too, it is the plan's reserve. A percent
  cap of the token replaces either one.
- The token is at its token cap, or the next task does not fit in the budget that is left on it.

These are the hard limits. Only a hard limit moves the work to another token. A token that is ahead
of the weekly pace keeps the work. With automatic switching on and more than one token, the weekly
pace does not slow the work either. The work changes tokens only at a hard limit. Without
this rule, several tokens could swap the work about every 30 minutes.

Then the scheduler picks the token and the task together:

1. If a task can run on the first token in the order, it runs there.
2. If not, and automatic switching is on, it runs on the next token in the order that can run it.
3. If no token can run it, jazari waits. With automatic switching off, it waits for the first
   token. With it on, it waits for the token that frees first. The note says why.

**Automatic switching** is off unless you turn it on. A token that can't run a task stays passed
over until its own window resets. Then it is first again, so the work goes back to it. A token
changes at most one time per reset, so the work does not move back and forth.

**What you see.** A switch needs no decision from you, so jazari does not send it to Telegram.

- The audit record gets `token.switched` with `from`, `to`, `why` and `auto`. It holds the ids of
  the tokens, never a secret. A return to the first token after an automatic switch counts as
  automatic too.
- Each run stores the id of its token (`runs.token`). Each token's usage reading and refusal are
  kept under its own id (`limits:<id>`, `backoff_until:<id>`). For the `default` token, jazari also
  writes the older keys `limits` and `backoff_until`, so older readers keep working.
- With more than one token, `/status`, `/limits` and the Build view name the token in use. They
  show one line per token, with its usage, the budget that is left, the reset time, and until when
  it waits. With only the `default` token, they show what they showed before.

## Pause a task or close a product

- `/pause_task 4`, or "pause task 4", holds one task. It does not start until `/resume_task 4`. A
  running task's worker stops, and nothing of that run is merged. A paused question or approval
  comes back when you resume the task.
- `/close shop`, or "close the product shop", closes a product at your computer. The product
  leaves the lists, and its queued, waiting and running tasks are cancelled. Its repo, its tasks
  and its history stay. Closing a product asks for the strongest confirmation: Touch ID or your
  password, or the code from your authenticator app on a computer without Touch ID.

## Discussions

A discussion lets you ask follow-up questions about one task or one product, and then decide. The
build shell, the Build view and Telegram share the same discussions. `/discuss #24` opens the
discussion about task 24, `/discuss` the one about the current product, and `/discuss <text>` asks
in the current discussion. Each question makes one Sonnet call with no tools. The model reads the
task or the product's `team/` files as data, never as instructions.

When you seem ready, the reply offers up to 3 ways to settle as buttons. Each button is an
`/answer`, `/idea`, `/task`, `/feedback` or `/prefer` command, and jazari drops any other command.
So a discussion never approves a deploy, a spend or a contact. A button runs like a typed command.
After the command works, jazari marks the discussion as settled. `/threads` lists the discussions,
and `/done` closes the current one (`/done settled` marks it settled).

A discussion never tells you to run a command. You can ask it to change a setting, a cap, desk
hours, the mode or the plan, or to pause or resume. Then the reply ends with a card and a Run it
button, for example `Change: Usage limit block: 98% → 95% until 13:00`. The button sends the
change through the same checks as a request in the input field. A looser change asks for Touch ID
or your password, and Telegram can't run a change of a setting. A temporary change comes back on
its own at its end, and `/limits` shows a temporary cap as `5-hour cap: 85% until 13:00, then
70%`. See "Settings view" in [watch.md](watch.md).

## Requests in plain English

You can ask jazari to do something in your own words, without the command. Type it in the input
field at the bottom of the dashboard, in the build shell, after `jazari ask` in a terminal, or in
Telegram. Examples:

- "start a new product called notes: a private notes app"
- "add my existing project"
- "free some disk space"
- "retry task 12", "pause for 2 hours", "how is it going?"

jazari understands it like this:

1. Code tries first, with no model call. A slash command, such as `/retry 12`, matches at once.
   So does the whole name of an action, such as `status`. Code also takes out the details: `#12` or
   `task 12` is a task, `2h` is a time, a product's name names it, and `~/code/shop` is a folder.
   The other words are compared with the names of the actions, with words of the same meaning
   and one typing error allowed.
2. Only when code finds nothing, one small model call finds the command and the details that
   your message gives. It uses Haiku at low effort, with no tools and no CLAUDE.md, hooks,
   plugins or MCP servers. Your words go to it as data. In Telegram and the build shell, the same
   call also sorts feedback, ideas and answers to a task's question, as before.
3. jazari checks each detail:
   - a product must exist.
   - a product name must use lowercase letters, digits and dashes.
   - a folder must exist, and a task must be a number.
4. When a detail is missing or wrong, jazari asks for it, one question at a time. For example,
   "add my existing project" gets "Where is the project?". Then it gets "What should jazari call
   it?", with a button for the folder's name. Your next message is the answer, and it needs no model
   call. "no" or "cancel" drops the request. jazari also drops a request that gets no answer for
   10 minutes.
5. When every detail is there, jazari shows what it would do and the command that does the same,
   for example `Add the project in /home/me/code/shop as shop? (same as /add shop /home/me/code/shop)`.
   Nothing runs until you choose "Run it". That choice asks for Touch ID or the password, like
   the command itself. Requests that only read, such as `/status` and `/tasks`, run at once. A
   command that you typed exactly, such as `/pause 2h` or `cancel task 12`, runs at once too,
   unless the command asks for Touch ID. At your computer, a second y/n would add no safety,
   because a program that can type into the dashboard can also type the y. A `/` command of the
   dashboard that stops something, such as `/stop` or `/supervisor stop`, still asks y/n first. In
   Telegram, a stop or a cancel always asks first.

Three requests ask for the strongest confirmation:

- stopping the supervisor while tasks wait in the queue
- closing a product
- starting an autonomous run (`/mode <product> autonomous`).

At your computer, they ask for Touch ID or the password. On a computer that can't ask for Touch
ID, they ask for the current code from your authenticator app (`jazari build totp setup` sets it
up). In the build shell and in the Build view's command line, you type the code as the next line.
Each code works once, for that one request. Without Touch ID and without the app, jazari
refuses these three requests. In Telegram, they ask for a tap on "Run it". Stopping a session or
pausing jazari never asks for the code.

These requests can:

- start a new product, add a project, choose the current product, or close a product.
- queue a task, run a scheduled job, or cancel, retry, pause, resume or move a task.
- approve or deny a request, and pause or resume jazari.
- show the status, the tasks, the products, the limits or a report.
- free disk space.

Through a pipe, a request only reads: for a change, the reply names the command line instead.

A question, such as "why is #119 blocked?", goes to jazari's chat. It reads the state of the work and
answers with numbered questions. See [The chat](control.md).

**Disk space.** "free some disk space" runs `/clean`. It says how full the disk is. It also says
how much space can go without losing anything. That space is the caches that rebuild themselves
(tier A in `jazari watch clean`). The "Free" button runs `/clean free`, which removes only those caches. The
disk cleanup view (`disk` in the dashboard's input field) shows everything else. `/clean` and the request to add a
project work only at your computer. In Telegram, jazari says so.

## Instructions from your Claude Code sessions

You can tell the builder something from one of your own Claude Code sessions. For example, you can
say "tell task 14 to use Stripe" or "approve 14". Your session then runs the `jazari build`
command for you. jazari sorts each instruction by the harm that it can do:

| Kind | Commands | What jazari needs |
|---|---|---|
| Reads | `status`, `tasks`, `messages`, `inbox`, `report` | nothing |
| Low risk | `note`, `answer`, `deny`, `cancel`, `stop`, `pause`, `pause-task`, `top` | a linked session, and your words from a prompt that you typed in it |
| High risk | `approve`, `accept`, `retry`, `new`, `idea`, `task`, `job`, `resume`, `resume-task`, `close`, `mode`, `auto-answer`, `ci`, `plan`, `limits`, `desk`, `link`, an answer with `override:` | the low-risk checks, then your own step for each one |

**Link a session first.** Ask the session to run `jazari build link`. It asks for Touch ID or the
password. The link lasts until the session's Claude process ends, or 12 hours at most. A session
that is not linked can only read.

**Your words.** A low-risk instruction needs `--quote` with at least 3 of your words. jazari finds
those words in a prompt that you typed in that session in the last 30 minutes, after the link.
Messages from other sessions and from the builder never count as your prompts. One prompt
authorizes at most 3 instructions. The session's own words go in `--context`, and a worker reads
them as the session's words, not yours. An answer from a session must use words from your quote.

```sh
jazari build link                                    # in the session: link it (Touch ID or your code)
jazari build note 14 --quote "use Stripe, not PayPal" --context "the EU shop"   # the next run of #14 reads it
jazari build answer 14 Stripe --quote "go with Stripe please"
jazari build answer 275 yes --question q1796717254607 --quote "yes"   # a short answer to jazari's question
jazari build stop 14 --quote "stop task 14 now"      # stop the worker and cancel the task
jazari build inbox                                   # in a session: the builder's messages for it
jazari build thread task:14 [--open]                 # whether a thread is halted; --open opens it (high risk)
```

**Short answers.** jazari's chat can ask you about a blocked task. You can then answer in the
session with a short answer: yes, no, an option's number or an option's label. The session then names the
question with `--question` and its id, such as `q1796717254607`.
`jazari build events --format json` shows that id as `question`. The quote can be just your
answer, such as `--quote "yes"`.
jazari accepts the short answer only when all of these are true:

- The question is about that task, and it is still the task's current question. The task still
  waits, it did not ask again, and jazari asked nothing newer about it.
- The question offered that answer. Yes and no answer only a question in which jazari proposed
  exactly one answer, and you did not answer that proposal in another place. A number must be one
  of the options (1 to N), and a label must match an option. The case of the letters and
  "(Recommended)" do not matter.
- The options are still in the order that they had when jazari asked. jazari's look at a stuck
  task can put its own answer first, and then the numbers move. After that, only a label picks
  an option.
- Your prompt is just the answer, typed after jazari asked: "yes", "2", "go with 2" or "yes
  please". A few words such as "please", "go with" and "option" are allowed. "fix the 2 failing
  tests" does not answer 2, and a prompt with both yes and no answers nothing.
- When more than one task waits for you, your prompt names the task, such as "yes for #275",
  or the question id. When it names neither, the session must have shown you that task's
  question first.
- One prompt gives one short answer, and nothing else after it.
- The answer sends no override and no risky text. If jazari's proposal or the option would
  override a hard line, push or merge into main, delete data or a branch, or change the checks or
  the allowed hosts, answer it in the dashboard or in your own terminal.
- The task's question does not cross a hard line. A question that crosses a hard line takes no
  short answer: answer it in the dashboard or in your own terminal, with Touch ID.
- The session is linked, and the other checks for low-risk instructions pass: the age of the
  prompt, the limits, and the log.

What each short answer does:

| Answer | What jazari does |
|---|---|
| a number or a label | picks that option, as a pick in the dashboard does. The worker reads "the founder chose option N", and the pick is not learned as your preference. |
| yes | sends jazari's proposed answer, marked as jazari's words that you accepted. When the question holds that answer as an option ("jazari's answer", or an option that the answer names as "Label: …"), yes picks that option. |
| no | sends nothing. The task keeps waiting for your answer, and the log records the no. |

A short answer without `--question` is refused, because the quote has fewer than 3 words. Any
other answer still needs at least 3 of your words. An approval takes no short answer: `approve`
still needs your own step, and `deny` still needs 3 of your words.

**Your own step.** A high-risk instruction asks for Touch ID or the password at once, in the
command's own process. jazari shows at most one such dialog per session every 2 minutes. A second
request from the same session in that time waits for you in the From sessions part of the Build
view. On a computer without that dialog, the request waits for you for 15 minutes:

- At the computer: `jazari build inbox` in your terminal lists the waiting requests.
  `jazari build confirm <id>` confirms one with the current code from your authenticator app.
  `jazari build refuse <id>` refuses it.
- In Telegram, only in away mode: tap Confirm on the card, then send the code and your PIN in
  one message (see [Telegram](telegram.md)).

Without Touch ID and without an authenticator app, jazari refuses high-risk instructions from a
session. Run them in your own terminal or in the build shell instead. In your own terminal, a
high-risk command also asks for Touch ID where the computer can. On a computer without Touch ID
but with the authenticator app, it asks for the code in that terminal. A command that runs with no
terminal can't give the code, so jazari refuses it.

The dialog and the card show the whole command with every option. A request that waits for you
later runs exactly that text as a build shell command. So a session can't ask for an option that no
build shell command has. These options are:

- the caps and `--clear` of `limits`
- `--autonomous` of `new`
- `--role`, `--priority` and `--brief` of `task`
- any change of `desk`

Run these in your own terminal.

`jazari ask` and the build shell from a session only read. They also only read when the session gives
them a terminal, for example with `script`. jazari finds the session from the process tree and from
the `CLAUDECODE` variable.

**Limits.** A session can send 30 instructions an hour, and a task can get 10 an hour. The same
text to the same task works once an hour, and at most 3 requests from one session can wait for you
at once. When a limit is reached, jazari halts that thread for an hour and tells the session once.
`jazari build thread <thread> --open` opens it again sooner.

**Messages from the builder.** When a task stops for your answer or your approval, jazari also
hands the short question to each linked session, for example `#14 asks: Which provider? 1. Stripe
2. PayPal (recommended: Stripe)`. The session gets it at its next tool call, marked as not from
you, and asks you. jazari wakes an idle session for a question or an approval, at most once every
10 minutes. A session gets at most 6 such messages about one task in an hour.

**Notes in the run.** The next run of a task reads its notes in a section of its prompt. The
section names your words as yours. A session's own words follow under a label that says that they
are not yours.

### The authenticator app, the PIN and Telegram control

These commands work only in your own terminal, never from a Claude Code session:

```sh
jazari build totp setup      # a new authenticator key, shown once as a QR code (Touch ID first)
jazari build totp status     # whether a key and a PIN are set
jazari build pin             # the PIN or passphrase that a confirmation from Telegram needs (Touch ID first)
jazari build away [12h]      # Telegram may confirm requests for this long (at most 72h); `away off` ends it
jazari build lock            # lock Telegram control now (/lock in Telegram does the same)
jazari build unlock          # unlock it (Touch ID or your password)
jazari build lock --rotate   # also unpair Telegram, delete the key and the PIN, and end every session link
```

`totp setup` shows a QR code to scan with an authenticator app, such as Google Authenticator or
1Password. It also shows the key and an `otpauth://` link, for typing by hand. A new key replaces
the old one. On macOS jazari keeps the key and the PIN's hash in the Keychain. Elsewhere it keeps
them in files in jazari's data folder that only you can read. jazari never reads them from an
environment variable.

## jazari manifest

`jazari manifest` prints a short description of jazari, in Markdown. It lists:

- the build commands, where each one works, and its command line form
- the scheduled jobs, with their roles and how often each one runs on each plan
- the roles that workers take
- the files in each product's `team/` folder that jazari and its roles read and write.

jazari makes this text from the tables that its code runs on, so the names in it are always exact.
`jazari manifest --format json` prints the same data as JSON, for tools.

Two parts of jazari send the manifest to Claude:

- The prompt and skill generator (`/prompt` in the dashboard) gets the whole manifest in one case.
  Your idea, its name or your feedback must say "jazari", such as "a prompt about jazari's red-teaming".
  Then the draft uses the exact names, such as the `red-team` role and `/job red-team`.
  The generator does not ask you for them. Other ideas don't get the manifest.
- A plain message to jazari, in Telegram or in the build shell, gets the commands and the jobs. So a
  question such as "how do I start red-teaming?" gets an answer that names `/job red-team`.

## Build view

The jazari build row in the dashboard's sidebar shows only jazari's chat, the same chat as on
jazari watch. Type
`/dashboard` there to open the Build view, and `esc` to close it. The request `build` opens it too. It shows jazari's own work: products, tasks and the
questions that workers ask you. Each product's team also shows in the session list. See
"jazari's teams in the session list".

- **Now:** what the supervisor does now. It names the task that runs, its step and how long it has run.
  When no task runs, it says why the next queued task waits, for example a usage limit. It also says when no task is
  queued, when only your answers are missing, and when the supervisor is stopped.
- **Needs you:** every blocked task with a question or an approval, oldest first.
- **From sessions:** the high-risk requests from your Claude Code sessions that wait for you. Each
  row shows the session, the command and the time that the request ends. The next rows show the
  threads that jazari halted. The last rows show the requests that you confirmed in Telegram in
  the last 24 hours. The heading also says when away mode is on or Telegram control is locked.
  To confirm a request, type `jazari build confirm <id>` in a terminal, or tap Confirm in
  Telegram. `jazari build refuse <id>` refuses it. This part shows only when it has something to
  show. See "Instructions from your Claude Code
  sessions".
- **Products:** each product's mode, and how many tasks run, wait for you or wait in the queue.
- **Tasks:** the selected product's tasks, in the same order as `jazari build tasks`. A task whose
  question jazari answered by itself shows "answered by jazari", so you can check the answer.
  After its title, each task shows its step or its reason. A running task shows its step
  (building, reviewing or evaluating), the review round, the try number after a failed run, and
  how long it has run, with its model. For example: `reviewing, round 2, try 2, Opus · high, running for 4m`.
  A queued task shows its model, its effort and why, for example `Opus · high: touches auth`, or why it waits
  for its model, for example `paused: Opus needed, 5h window resets in 1h 20m`. A blocked task
  shows what it waits for. A failed task shows the first line of its summary.
  The details show the same text on a `now` or `reason` line. A queued or running task also has a `model` line.
  The details of an answered task show the last answer and where it came from, for example
  `Answered from Telegram: Try again · 14:02`.
- An answer applies only once. If you answer a task that was answered already in another place,
  such as Telegram, the Build view says `Already answered in Telegram at 14:02: Try again` and
  changes nothing.
- **Connections:** three rows under Now. They show what jazari is connected to. See "Connections".
- **Status line:** whether the supervisor runs, and the 5-hour and 7-day usage.

The dashboard has no single-letter keys, so the Build view has none either. The input field at the
bottom has the label "build ›". Type a request there, such as `pause task 4` or `approve 14`: the
selected product and task come first. Type `/` to see the commands of the row. Plain text goes to
jazari's chat. These keys work with an empty field:

- `↑↓` select a row in the lists.
- `shift+tab` switches between Needs you, Products and Tasks, and From sessions while a request waits there. `tab` goes to the next item that waits for you.
- `enter` opens the selected task's details.
- `shift+↑↓` scroll the open details. `pgup`/`pgdn` do the same on a keyboard that has them.
- `alt+↑↓` move to the previous or the next row of the sidebar.
- `esc` clears the field. With an empty field, it closes an open box or the details.

These commands run the actions of the Build view. Each one is a build command, so it also works in
the build shell and in Telegram. The exception is `/supervisor`, which works only here:

| Command | What it does |
|---|---|
| `/supervisor start` | starts the supervisor. It asks for Touch ID first |
| `/supervisor stop` | stops the supervisor. While tasks wait in the queue, it asks for Touch ID. On a computer without Touch ID, it asks for the code from your authenticator app. With no task in the queue, it asks y/n |
| `/answer <task> <text>` | answers the question of a task |
| `/approve <task>` | approves a deploy, a spend or a contact |
| `/deny <task>` | denies it |
| `/discuss [product\|#task] [text]` | opens the discussion about a task or a product (see "Discussions") |
| `/connections` | opens the box that shows what jazari is connected to (see "Connections"). `↑↓` scroll it, `/refresh` reads again, `esc` closes it |
| `/use <product>` | chooses the product that commands use when you name none |

Every other build command works the same way, for example `/status`, `/tasks`, `/idea`, `/task`,
`/new`, `/mode`, `/feedback`, `/messages` and `/help`. `/help` lists them all.

In the task details, `↑↓` select the previous or the next task, and the details follow it. `enter`
does nothing in the details. The details stay on their task when the lists reload, and so does the
selection.

Every write that approves or speaks for you asks for Touch ID or your Mac password first. A deny
needs no check. On Linux, the check is the desktop's password
dialog (polkit, opened through `pkexec`). It asks for the password of an administrator, which is
your own password when you are in the `sudo` group, or a fingerprint where the system offers one. A
Claude Code session can type into the dashboard, but it can't answer this dialog. On a computer
that can't ask (Windows, or Linux without a desktop, for example over SSH), the Build view refuses approvals. It still sends answers, and it
records them in the actions log. The Build view refuses the other commands that need the check,
such as `/new`, `/idea` and `/task`. Use `jazari build ...` in a terminal for them.

**Connections.** jazari works in the background, so the Build view shows what it is connected to.
Three rows under the Now line each have a mark, `required` or `optional`, and a state, `OK`,
`Missing` or `Check`. When a row is not OK, it shows the exact fix.

| Row | Mark | OK when | Fix when it is not OK |
|---|---|---|---|
| Claude Code | required | a saved token is not skipped and has its secret stored | `claude setup-token`, then `jazari build claude add <name>` |
| Telegram | optional | the bot in use has its token stored and a paired chat | `jazari build telegram add <name>`, then `jazari build telegram pair` |
| Background | required | the supervisor runs | `/supervisor start`, or `jazari build service install supervisor` |
| Docker | required | `docker version` gets an answer from the Docker engine | install Docker, start it, or add yourself to the `docker` group |

- **Claude Code.** A task runs on a saved Claude token. Without one, no task starts. The row
  shows how many tokens are saved. It names the token that the next task runs on, which is the
  first token that is not skipped and has its secret stored. It also says whether automatic
  switching is on. With no token stored, jazari's own model calls use your own Claude Code login.
  These calls sort your messages and run the discussions.
- **Telegram.** It is optional. jazari sends nothing to Telegram until you save a bot and pair a
  chat. The row names the bot in use and says whether its chat is paired. It also says whether
  the supervisor or a bridge takes your messages now.
- **Background.** The supervisor runs the tasks and takes your Telegram messages. The row says
  how it runs: as a systemd user unit, as a launchd agent, or as a plain process. It also shows
  the process id and the log file.
- **Docker.** Each product's tasks run in the product's own container. So without Docker, no
  task starts. The row says whether Docker is not installed, is not running, or does not let
  jazari use it. When Docker works, the row shows the version of the Docker engine.

`jazari build connections` lists every saved token and bot with its state, and the fix for each
problem. It also shows these facts:

- where jazari keeps its data, and whether `JAZARI_HOME` sets that folder
- where the secrets live
- how many of Claude Code's hook events have a jazari hook in `~/.claude/settings.json`
- the supervisor's log path

The command changes no setting. A screen with fewer than 22 rows shows one row
with all the states instead of one row for each.

jazari reads the secret store and the service manager on its own thread. It reads every 20
seconds, and again each time the supervisor starts or stops. So the screen never waits for them.

`jazari build connections --format json` prints the facts for tools. Its `ready` field is true only
when every required row is OK.

**Starting the supervisor from the Build view.** When the supervisor is stopped, the Now line says
that no task starts and how to start the supervisor. Type `/supervisor start`.

- `/supervisor start` asks for Touch ID or the Mac password first. If you cancel the check, nothing starts.
- The supervisor also takes your messages from the paired Telegram chat. So `/supervisor start`
  starts all of jazari's work, the tasks and Telegram in both directions, and `/supervisor stop`
  stops all of it.
- On macOS and on Linux with systemd, `/supervisor start` installs the supervisor's background
  service. This is the same as `jazari build service install supervisor`: a LaunchAgent on macOS, a systemd user unit on Linux.
  So the supervisor keeps running after the dashboard closes, and it starts again at login. On
  other systems, `/supervisor start` starts `jazari build supervisor` in the background. The output goes to
  `logs/supervisor.log` in jazari's data folder.
- A computer that can't ask (Windows, or Linux without a desktop) starts nothing. The status line gives the
  command to run in a terminal instead: `jazari build supervisor`.
- While the supervisor starts, the title says `starting the supervisor…`. It checks the roles and
  the judges before its first heartbeat, and this can take a few minutes. When the heartbeat comes,
  the title says `supervisor running`. If the supervisor stops before that, the status line gives
  the last line of its log and the log's path. On macOS the background service is then removed, so
  launchd does not start it again every minute.

When the supervisor runs, `/supervisor stop` stops it. It asks first, for example
`Stop the supervisor? Task #42 finishes first, and no new task starts.` Type `1` or `y` to stop it,
and `2`, `n` or `esc` to keep it running. A stop needs no Touch ID. The supervisor finishes the task that runs, and then it exits. Until then,
the title says `supervisor stopping…`. When the supervisor runs as the macOS background service, the
stop also removes the service, so it does not start again at login. A supervisor that you started in
a terminal gets the same signal as Ctrl-C.

**Commands.** Type `/` in the input field on the jazari build row. A menu lists every build command
and `/supervisor`. The commands are the same as in the build shell (`jazari build`) and Telegram.
Examples are `/idea`, `/task`, `/new`, `/mode`, `/feedback`, `/messages`, `/status` and `/help`.

- A command that names no product uses the selected product: the selected task's product, or the
  selected product. For example, `/task Add gift cards` queues the task for that product. The view
  does not change the current product. Only `/use <product>` changes it.
- `enter` runs the line, and `esc` clears it. `ctrl+p` and `ctrl+n` bring back the lines that you
  ran before.
- A reply shows in the strip over the field. When a reply offers choices, such as "Queue it" for a
  normal message, type the number of a choice to pick it.
- jazari sorts a normal message without `/` as in Telegram. The sorting can take up to 30 seconds,
  and you can go on using the view in that time. A command keeps running if you leave the
  view. Its reply shows when you open the Build view again.
- Some commands ask for Touch ID or the Mac password in the shell, and they ask for it here too.
  These are answers, approvals, accepted proposals, new products, ideas, tasks, `/retry`, `/mode`,
  `/autoanswer` and `/ci`. Without
  Touch ID, the view refuses them.
- The view uses the same code as the `jazari build` commands, and it sends
  nothing to Telegram. When build questions wait, the session list's footer shows their count next
  to `build`.

**Requests in plain English.** The input field at the bottom takes the same requests in your own
words, and so does the input field of every other window. You do not need to know the command.
See "Requests in plain English".

**Discussions.** `/discuss #24 why?`, `/discuss shop` and `/discuss` work on the jazari build row
in the same way as in the build shell (see "Discussions"). jazari's reply shows in the row's
conversation. When it offers ways to settle, type the number of a choice. `/threads` lists the
discussions, and `/done` closes the current one.

## jazari's teams in the session list

The session list has two groups. The sessions that you started come first, under
`Your sessions`. jazari's work comes after them, under `jazari`, with one row for each product
in jazari's build store. Each group's header shows how many rows it has and how many of them are
active, for example `Your sessions · 5 · 1 active`. Inside each group, the list uses the sort
column that you chose with `/sort`. A group with no rows has no header.

A product's row is its team, for example `shop team`. The project is the product. The row stays
in the list while the product is in the store. The row also stays when no worker ran for days. So the row
never shows `ENDED`. Its status is one of these:

| Status | When |
|---|---|
| `QUESTION` or `APPROVE` | A task of the product waits for your answer or approval. |
| `ACTIVE` | A worker of the product works now, and no task waits for you. |
| `IDLE` | No worker works now. |

When a task waits for you and a worker works at the same time, the row shows the question. The
header still counts the team as active. When a worker waits for your answer or approval, the
header also says so, for example `1 need you`.

After the name, the row shows in grey how many tasks are queued and blocked. CONTEXT LEFT, TIME
and TOKENS come from the run that the row shows. This run is the newest run that works now. If no
run works, it is the newest run that waits for you. When the team has no such run, these columns are empty.

A team's row shows only the team's conversation: the run's prompts and replies, and your
exchanges with jazari on that row. `↑↓` scroll it. Text that you type there goes to jazari's build
team. `/details` opens the team's details, and `esc` closes them. A separate Roles box shows:

- each role that ran or runs now, with `ACTIVE` or `IDLE`
- its current task or its last task, with that task's status
- every queued task and every blocked task, with what a blocked task waits for

`J`/`K` scroll the Roles box. The row can show a run. Then the details under the Roles box also
show the context, tokens and history of that run, and `shift+tab` moves `J`/`K` between the Roles box and
the details of the selected event.

The Build view (the request `build`) shows every task.

### What a blocked task waits for

A blocked task waits for one of four things. The dashboard, Telegram and `jazari build tasks`
read the same stored question. So they always show the same question and options.

| Kind | What you see | What you do |
|---|---|---|
| Question | The question, why the team asks, and 2 to 4 options. The recommended option is first and marked. Each option says what the team does when you choose it. | Choose an option, or type your own answer. |
| Approval | What the team wants to do (deploy, spend or contact), why, and Approve or Deny. | Approve or deny. Approve needs Touch ID or your password. |
| Several questions | The numbered questions (`Q1`, `Q2` …) that the worker wrote in a file of the repo, such as `team/FOUNDER-QUESTIONS.md`, or in its result (`questions` in `needs_founder`). | Answer each question. jazari sends the answers to the task as one answer, one line for each: `Q1: Stripe`. |
| Other work | `waiting for #12`, or `waiting for other work: M1 tasks 3, 5 and 7 are not on main yet`. | Nothing. |

**A task that waits for other work** needs nothing from you. It is not counted in "wait for you", and
it gets no question box and no Telegram message. `/tasks` lists it under "Waiting for other
work". jazari queues the task again when that work might be ready:
- The report can name jazari tasks, such as `#88, #90 and #94`. Then the task goes back in the
  queue behind them. It starts when each of those tasks is merged (or had nothing to merge),
  cancelled or gone. A task that is only done can still wait for CI, its evaluation or its merge,
  so it still holds the wait up. jazari does not ask you and does not run it after every merge.
- Two tasks can wait for each other, directly or through other tasks. Then neither could start, so
  jazari asks you, with **Try again** and **Cancel the task**.
- After a task has waited for other work for 24 hours, jazari tells you one time for that wait. The
  message says what it waits for, and how to run it now or drop it (`/cancel <id>`). A task that
  waits in the queue runs now with `/retry <id>`: it ends the wait. A task that waits blocked runs
  now with `/answer <id> Try again`.
- The report can name other work, such as "M1 tasks 3, 5 and 7" of the plan. Then the task runs
  again after the next merge to main of its product.

jazari queues a task again in this way at most 3 times. The store keeps the count, so a restart
does not reset it. If the task still waits after that, it asks you: "Task #N still waits for … after
3 tries". The options are **Explain the blocker** (recommended), **Try again** and **Cancel the
task**. To run a waiting task at once, answer it with `Try again` in the Build view or with
`/answer <id> Try again`.

jazari reads a report as a wait for other work only when it is sure. Otherwise the report is a
question for you. The report must meet all of these rules:
- A sentence says that the work is not on main, is not merged, or that the task waits for it.
- That sentence names the work by its number: `#12`, "task 4" or "M1 tasks 3, 5 and 7".
- The report asks for nothing. It has no "?". Outside that sentence, it has no word such as
  "need", "please", "key", "access", "decide", "choose" or "approve".

**A report with no question.** Sometimes a worker stops as blocked, but it writes only a report
and asks nothing. jazari then reads the report:
- If the report names a questions file, the task asks you to answer the questions in that file.
  jazari reads the questions from the task's branch, or else from the base branch.
- If the report only says that other work is not on main yet (see the rules in the section before), the task waits for that work.
- In every other case, the task asks how the team should go on. The report is the reason, and
  **Explain the blocker** is the recommended option.

An older blocked task that stored only a report is read in the same way. So the team row never
shows the first words of a report as a question.

**The question box.** On a team row, and on jazari build, the question of a waiting task docks over
the input field:
1. The first line is the question.
2. The next lines say why the team asks, and what failed, when something failed.
3. Then come the options, with the recommended option first and marked `(Recommended)`. What
   each option does shows next to it, or under it when the line is too short.
4. The last row is "Type something", for your own answer.

Questions in a file show one tab for each question. Each tab takes your typed answer, and a last
step sends all the answers together. An approval shows Approve and Deny with what each one does.
Without Touch ID, the box offers only Deny.

**The team row** shows the question of its waiting task. The question comes first, for example
`#275 asks: How should the team go on? It failed 3 times in a row, and jazari stopped retrying it.`
The Roles box shows the same line for each blocked task.

**When jazari finds the cause.** jazari can study a stuck task by itself (see the diagnosis in
`docs/control.md`). When that diagnosis proposes an answer to the task's question, the answer
joins the question:
- The cause from the diagnosis becomes the question's reason.
- The proposed answer can start with an option's name, such as "Smaller steps: …". Then that option
  becomes the recommended option and moves first. Its text then says what the team will do. It
  keeps its name, so jazari still acts on it in the same way.
- Any other proposed answer becomes a new first option, **jazari's answer**.

Telegram then gets the question again, with the cause and the recommended answer. The buttons of
the older card for the same question then do nothing. The reply to a tap says that a newer card waits.

**A long question that was cut short.** jazari stores a worker's question with at most 400
characters. It stores each option with at most 80 characters for its name and 160 for what it does. A
longer text ends with "…" in the store. The worker often wrote the full text in its questions file,
`team/FOUNDER-QUESTIONS.md` or the file that the question names. So jazari reads that file from the
task's branch, or else from the base branch. It reads the file with `git show`, so it checks out
nothing and writes nothing in the repo. jazari looks for the start of the question's
text in the file. If it does not find it, it uses the `Qn` that the question names. Then:
- The supervisor stores the full question and the full options, and Telegram gets the full question
  again. The buttons of the older card then do nothing. The supervisor does this one time for each stored question.
- The dashboard shows the full text at once, even before the supervisor stores it.
- Each option keeps its place, so option 2 is the same option in every place.

A question box can be taller than its room. Then `shift+↑↓` (or `pgup` and `pgdn`) move its
text, and `↑↓` follow the highlighted option. So the box never cuts a long question.

The request `hide jazari` on jazari watch hides the team rows, and `show jazari` shows them again.
While they are hidden, the `jazari` header stays in the list with its counts. `↑↓` then moves only through your own sessions.

A worker runs `claude -p` in the product's container, so its transcript stays in the container.
For this reason, `jazari build supervisor` saves the output of each run on your computer, in
`~/.jazari/build/sessions/<product>/task-<id>-<session>.jsonl`. The dashboard reads this file
as the run's transcript. So the team's details show the history and the tokens of its run, and
`/reply` shows the run's last reply. When a new run of the product starts, jazari removes the files
that are older than 30 days.

A worker can't take a message while it runs, so the commands do different things on a team row:

- The team's waiting question or approval docks over the input field. You answer it there, with
  the same Touch ID or password check as everywhere else. `/answer` opens it again after `esc`.
- `/stop` stops the run that works now. jazari restarts the product's container, which
  ends the run at once. The task then waits for your reply, so jazari does not run it again until
  you answer. `/stop` works only while Claude works on the task. After the run's result, jazari checks
  the work, and that step can't be stopped. While one stop is in progress, `/stop` waits. When
  no worker of the team runs, `/stop` says so.
- `/reply` shows the last reply of the run that the row shows.

A worker's question does not play the dashboard's alert sound. It reaches you through the count
next to `build` in the session list's footer and through Telegram, while the supervisor runs.
