# Roadmap

Five days, five milestones. Each milestone is small, can ship alone and has a test.
Rule for every day: add no feature, remove no feature. Make the existing ones easier to find and start.
Every change also updates `README.md`, `CHANGELOG.md` and the footer key hints, as `CLAUDE.md` says.

## Day 1: clean documentation and a clear front door (first milestone)

Goal: a new reader knows what jazari is, and how to start, in one minute.
- The quality gate `team/checks.sh` runs in CI.
- `README.md` becomes a short front door. The long reference moves to `docs/`, with nothing lost.
- A short architecture guide describes what is built, by module.
- `jazari --help` groups commands so the main ones come first.

Done when:
- README is under 150 lines.
- Every old README section exists under `docs/`.
- All doc links resolve.
- The Easy English checker passes on the new docs.
- `team/checks.sh` passes.

## Day 2: first run in one step

Goal: `install` to first live session with no guessing.
- `jazari doctor`: a read-only check of `claude` on PATH, hooks, data folder, Docker and the build
  token. Each failure prints the command that fixes it.
- First run of bare `jazari` with no hooks installed offers `jazari install`, and explains in two lines.
- The dashboard with zero sessions shows what to do next, not an empty table.

Done when:
- Tests cover each doctor check with injected inputs.
- A scratch `JAZARI_HOME` run shows the hint.
- No test touches `~/.claude`.

## Day 3: build in one step

Goal: from nothing to a first queued task.
- `jazari build setup`: checks Docker, helps save the token, sets the products folder, and runs a
  dry check. It never starts a paid run without asking.
- Plain errors for every missing piece of build setup, with the fix.
- A worked example in the docs: idea in, merged branch out.

Done when setup is tested with injected Docker and token checks. Tests make no real container or network call. A saved token stays in the system keychain or an environment variable.

## Day 4: simple by default, rich on request

Goal: the dashboard shows few keys first, and the rest on request.
- The footer shows the six most useful keys. `?` shows all of them. This exists today, so tune the list.
- A "simple" and a "full" setting for which panels show.
- Check wide (182×37), narrow (110×33) and no-colour output.

Done when render tests at both sizes pass. Every key from 1.0.15 must still work.

## Day 5: prove it with new users and release

Goal: confirm the claims with real use, then ship.
- A clean-machine script: install, `jazari doctor`, `jazari watch status`, with a scratch data folder,
  run in CI on three systems.
- Three new developers try the README. Write down every stop, fix the top three.
  The plan is in [the first-run test](../docs/plans/first-run-test.md). Results go in [team/RESEARCH.md](RESEARCH.md).
- Release 1.1.0 with a short "what's new".

Done when the success measures in `VISION.md` are met, or the gaps are written down. The release notes are in `CHANGELOG.md`.

## After day 5 (not planned yet)

- A landing page on GitHub Pages.
- The items in `docs/plans/2026-11-29-open-follow-ups.md`. Some of them wait for the founder.

## What needs the founder's approval

- Publishing a release (a deploy). Day 5 only prepares it.
- Asking real people to test (contact). Day 1 and day 5 name this. The team does not do it alone.
- Any change that sends data off the machine.
