# Vision

## The problem

Developers now run several Claude Code sessions at once. Each session can stop and wait for an
answer or an approval. The developer does not see this, so work sits idle. The developer also cannot
see what the sessions cost, or whether two sessions edit the same files.

Some developers go further. They want an AI team to turn an idea into a built, checked and merged
product. That needs a safe place to run the work, and a way to trust what the AI says it did.

## Who has it

- Developers who run several Claude Code sessions in parallel. They are the main user.
- Developers who watch their usage limits and token spend.
- Founders who build products with AI roles and want to decide, not type code.
- Developers who run several agents in one repo and need them not to collide.
- Developers who want to show real AI work, as a rank and a share card.

## What jazari is today (version 1.0.15)

jazari is one Rust program. `jazari` alone opens a terminal dashboard. It has two parts.

**`jazari watch`: see and protect.**
- Live session status: Approve, Question, Error, Active, Idle, Ended. It comes from Claude Code hooks
  and transcripts.
- Answer a permission prompt or a question, send a message, or stop a session, from the dashboard.
- Token history in SQLite. A per-day counter is never pruned. Reports by day, project, skill, model
  and agent. Read-only SQL.
- Context size, the 5-hour and 7-day limits, and a handoff warning.
- Guards: disk space, memory, and a check on risky commands.
- Coordination: rules files and an agent board for sessions that share a repo.
- Prompts and skills per project, and `jazari claude` to start a session with them.
- Ranks, achievements, and a LinkedIn share card.
- Telegram bridge, off until the user pairs a chat.

**`jazari build`: an AI software company.**
- An idea goes to the Chief of Staff. A team of 36 roles plans, builds, checks, reviews and merges.
- Every task runs in a container. Harness checks, an evaluator, code review and security review gate
  each merge. The merge queue runs `company/checks.sh` again.
- It learns the founder's preferences. Autonomous mode keeps improving the product.

The details are in `README.md`. The design is in `company/DECISIONS/0001-architecture.md`.

## Value

- The developer stops hunting for the session that waits.
- The developer sees cost and limits without leaving the terminal.
- All data stays on the machine, and there is no account.
- Claims are checked: status, totals and ranks come from real data, and AI work is verified.

## The goal for the next five days

Make jazari very easy for any developer, and keep the rich features.
A hard problem, a simple solution.

"Easy" means:
- A new developer installs jazari and sees a live session in under two minutes.
- The README is short. The long reference moves to `docs/`.
- Every first step has one clear command, and a failed step says how to fix it.
- Advanced features stay. They show only when the user asks for them.

## Success measures

1. Time from the install command to the first live session on the dashboard is under 2 minutes.
   This holds for a developer who has never seen jazari. Watch three people to measure it.
2. `README.md` is under 150 lines. Every old section is still reachable from it.
3. `jazari doctor` exists and reports a fix for each failed check.
4. `jazari build setup` takes a developer from nothing to a first queued task.
   It needs no token or Docker step that the README does not show.
5. No removed feature. Every command in the 1.0.15 README still works.
6. `company/checks.sh` passes on Linux, macOS and Windows CI.

## Non-goals

- No new big feature in these five days.
- No hosted service, account or telemetry.
- No web dashboard. The landing page stays a separate, later task.
- No change to ranks, badge art or brand rules (see `PRODUCT.md`).
- No removal of a feature to make things look simple. Hide depth. Do not delete it.

## Risks and assumptions

**Assumption.** The idea has two parts: clean documentation first, then a five-day plan. We read
"easy for any developer" as: easy to install, understand and start. We do not read it as a rewrite.

**Who it is really for.** The strongest fit is a developer who already uses Claude Code with two or
more sessions. `jazari watch` serves them with no setup beyond `jazari install`. `jazari build`
needs Docker, a Claude token and trust in autonomous merges. It fits fewer people, so it must not
block the first minute of the watch part.

**What could make it fail.**
- Simplifying by deleting depth upsets the users who like the rich features.
- The two parts are described as one product, so a new reader cannot tell what to try first.
- The README has about 1,400 lines. Readers leave before they find the quick start.
- Claude Code can change its hook format. Status would then be wrong.
- The build part's setup (token, Docker) fails in ways the README does not explain.
- We cannot run all three operating systems in this plan, so some failures show late.

**Cheapest test.** On day 1, ask three developers who do not know jazari to install it from the new README.
Ask each one to say when they see their first session. Write down where each one gets stuck.
Fix the top three stops first. Repeat on day 5.
