# Handoff: a skill library in marsad, with "Easy English" as the first built-in skill

## Goal

marsad has a prompt library. Add a **skill library** that works the same way. A user
picks skills in the `c` picker. Then every session that starts from that command **must
use** those skills.

The first built-in skill is **Easy English**. It already exists and works. It makes Claude
write English that a reader whose second language is English understands on the first
read. The owner wants it in marsad, not in a project's `CLAUDE.md`. Several people share a
project's `CLAUDE.md`, and some developers write their code comments in Bengali. So a
rule for the whole project about English prose does not fit there.

## The skill that exists today

Path: `~/.claude/skills/easy-english/` (built and tested on 2026-11-25). Read all of it
before you start.

| File | What it is |
|---|---|
| `SKILL.md` | The rules. Its frontmatter `description` says when Claude loads it. |
| `scripts/check.py` | A checker. Python 3, no packages. It finds long sentences, idioms, -ing openers, noun stacks and words outside a B2 word list. Findings change the exit code. Notes do not. |
| `data/cefrj-vocabulary.csv` | CEFR-J word list 1.5 (about 230 KB). Free for research and commercial use if cited. |
| `data/ngsl-forms.csv` | New General Service List 1.2 with word forms (about 90 KB). CC BY-SA 4.0. |
| `data/tech-words.txt` | Technical words that a developer knows. Written for this skill. |
| `data/SOURCES.md` | Credit lines for the two word lists. |

How we tested it: a test agent used the skill to rewrite 7 hard passages. Then a blind
judge compared the rewrites with the originals. Understanding on the first read went from about 2.1 to
3.9 out of 5. The judge found that simplifying can change the meaning, so the skill has a
section "Keep the meaning exact". Keep that section.

Run the checker on any text to see what it does:

```sh
python3 ~/.claude/skills/easy-english/scripts/check.py ~/.claude/skills/easy-english/SKILL.md
```

## What to build

### 1. Built-in skills inside marsad

- Ship the skill inside marsad, for example under `assets/skills/easy-english/`. Embed
  it in the binary in the same way as the built-in prompts and `assets/SKILL.md`.
- Nobody can change a built-in skill, the same as a built-in prompt. "Copy as …" makes
  the user's own copy, and the user can change that copy.

### 2. "Use the installed copy, or install it from the library"

When a session starts with a skill ticked:

1. If `~/.claude/skills/<key>/SKILL.md` exists, use that copy as it is. Never overwrite a
   copy that the user owns or changed.
2. If it does not exist, write the skill from marsad's library into
   `~/.claude/skills/<key>/`. Add a small marker file that says that marsad installed it,
   and which version it is. marsad can update a copy that has this marker and no local
   changes.
3. Tell the user which case happened.

Today the owner's copy is in `~/.claude/skills/easy-english/` and has no marker. So case 1
applies, and marsad must not touch it.

### 3. Own skills, versions and a skill generator

Follow the prompt library's design (`src/rules.rs`, `src/prompt_gen.rs`,
`src/prompt_view.rs`, `assets/PROMPT-GENERATOR.md`, and
`docs/plans/2026-11-23-prompt-generator-handoff.md`):

- Own skills live in a folder under the marsad data folder, one folder per skill, tagged
  `[yours]`. Built-in ones are tagged `[built-in]`.
- **Edit a skill**, the same way as a prompt:
  - `e` on one of your skills opens the review with the change box already open. The user
    types the change in their own words, and Claude rewrites the skill with the generator
    model. The user reviews the result before it is saved.
  - From the review, `e` opens `SKILL.md` in `$EDITOR`.
  - `e` on a built-in skill first saves a copy under a new name, and then edits the copy.
  - A skill is a folder, not one file. An edit by Claude may change `SKILL.md` and the
    skill's other text files (scripts, word lists). The review shows which files changed.
  - CLI: `marsad skill edit <key>` opens `$EDITOR`, and `--with "<change>"` revises the
    skill with Claude.
  - Editing in marsad changes marsad's library copy. If the same skill is installed in
    `~/.claude/skills/<key>/` with marsad's marker and no local changes, update it there
    too. An unmarked copy that the user owns is never overwritten: tell the user instead.
- Versions: every edit, rename, restore and delete keeps the replaced version, as with
  prompts. For a skill, keep a copy of the whole folder, not only `SKILL.md`.
- A **skill generator**: the user types a rough idea in a text box, and Claude turns it
  into a skill folder. The folder has a `SKILL.md` with the frontmatter `name` and
  `description`, then the body. The review also shows what Claude assumed and the
  questions that the idea left open. Use the same isolated `claude -p` run as the prompt generator.
  Write its instructions in a new file such as `assets/SKILL-GENERATOR.md`. The hardest
  part of a skill is the `description`, because it decides when Claude loads the skill.
  The generator must write it as a list of concrete moments, for example "before you
  write a commit message". It must also say when Claude must not load the skill.
- A CLI that matches `marsad prompt …`, for example `marsad skill new|edit|copy|rm|versions|restore|install`.

### 4. Force use from the `c` picker

- Show skills in the picker next to the prompts, so that the user can tick them.
- A ticked skill goes into the merged launch file as a short section, for example:

  > This session must use these skills. Load each one with the Skill tool before the
  > first step that its description names. Follow it for the whole session:
  > - **easy-english**: \<the skill's description\>

- For an agent team, put the same section in the teammates' file too. A teammate sees
  user skills, but it does not see the lead's system prompt.
- marsad remembers the choice, as it does for prompts.

## Questions for the owner

Ask these before you build the part that each one affects:

1. **Licences.** marsad is MIT-licensed and public. The NGSL list is CC BY-SA 4.0, and
   CEFR-J needs a citation. Is it OK to ship both, unchanged, with `SOURCES.md`? If not,
   the checker can download them on first use. Or it can work without the word check. It
   already skips the word check when the lists are missing.
2. **The reader.** `SKILL.md` describes the reader as "first language Bengali, B1–B2".
   For a public built-in skill, should it describe a general reader instead? For example:
   "a reader whose second language is English", with the first language as an option.
3. **Python.** The checker needs `python3`. marsad also runs on Windows. One choice: skip the
   checker when there is no Python. Another choice: move the checker to Rust as a
   `marsad` subcommand. Which one?
4. **Where own skills live:** `~/.marsad/skills/` next to `~/.marsad/prompts/`?

## Rules to follow in this repo

Read `CLAUDE.md` first. The ones that matter most here:

- Use `MARSAD_HOME=<scratch dir>` for anything that writes data. Do not write to the real
  `~/.claude/skills/` in tests or during development. Make the skills folder injectable,
  like the other side effects.
- Do not run `cargo fmt`. Do not run `marsad install` or `uninstall`.
- Tests never call `claude -p`. Use the fake-claude pattern that `prompt_gen` uses.
- Every user-visible change also updates `README.md`, `CHANGELOG.md` under
  `## Unreleased`, `assets/SKILL.md` for CLI changes, and the footer key hints.
- Register on `AGENT-BOARD.md` and claim files before you edit them.
- Work on a branch. PRs go to `main`. Do not merge unless the owner asks.

## How to check the work

1. `cargo test` and `cargo clippy --all-targets` pass with no warnings.
2. With `MARSAD_HOME` and a scratch skills folder: tick Easy English in the picker. The
   skill is installed when it is missing, and it is left alone when an unmarked copy exists.
3. The launch file has the "must use these skills" section, and an agent team's teammates'
   file has it too.
4. Start a real session from the copied command and ask it to write a commit message. It
   loads `easy-english` before it writes the message.
5. Generate a skill from a rough idea. Check that its `description` names concrete moments.
