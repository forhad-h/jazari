# First-run test: three developers, one README

This plan tests the install steps in `README.md`. A new developer must see a live session in under 2 minutes. The moderator takes notes. The moderator is the team member who sits with the developer, watches, and writes notes. The moderator does not help. The team asks no one to join until the founder approves (kind: contact).

## Pass rule

- The test passes if all 3 developers reach a live session in under 2 minutes, with no help.
- A developer who needs help, or takes 2 minutes or more, counts as a fail.
- If 1 developer fails, fix the step where they stopped. Then test again with a new developer.

## Before each session

1. Use a clean user account or a fresh container. It must have Claude Code but no jazari.
2. Set `JAZARI_HOME` to an empty scratch folder, so jazari does not write to `~/.jazari`.
3. Open `README.md` on the developer's screen. Give no other help.
4. Start one Claude Code session in a scratch project folder, and leave it open. T3 needs a live session to show. The developer does not do this step.
5. Ask the developer to say their thoughts aloud. Ask for consent to take notes.

## Script for the moderator

Say: "Please install jazari and open the dashboard. Use only this page. Say aloud what you think. I cannot help, but I can answer if you want to stop."

1. Start the timer when the developer first touches the keyboard.
2. Watch the developer install and run the quick start for watch.
3. Stop the timer when the dashboard shows one live Claude Code session.
4. Do not hint. If the developer is silent for 30 seconds, ask "What are you looking for?".
5. Stop the test at 5 minutes. Record it as a fail.

## What to time

| Mark | Event |
|---|---|
| T0 | The developer first touches the keyboard. |
| T1 | The install command finishes. |
| T2 | `jazari install` finishes. |
| T3 | The dashboard shows one live session. That time is the result. |

Pass when T3 minus T0 is under 120 seconds.

## Questions after the test

1. What did you expect to see first? What did you see?
2. Which step was unclear? Which word did you not know?
3. Did you read the key list? Did you need it?
4. What would you tell a colleague about jazari in one sentence?
5. On a scale of 1 to 5, how easy was it? Why?

## Record each stop

Use one row for each place where the developer stopped, read again, or made an error.

| Dev (D1 to D3) | Step | Seconds from T0 | What happened | Help needed? (yes/no) |
|---|---|---|---|---|
| D1 | | | | |

Also record each developer's T1, T2 and T3, and the pass or fail result.

## Record results without private data

- Use the labels D1, D2 and D3. Do not write names, emails, employers or user names.
- Do not record screen, voice or video. Write short notes by hand.
- Do not copy file paths, tokens, session names or prompts from the screen.
- Save the table only in `team/RESEARCH.md`. Delete raw notes after you copy the table.
- Tell each developer what you record, and that they can stop at any time.
