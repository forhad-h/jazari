# Skills, prompts and projects

Skills, and prompts and skills for each project.

## Skills

The picker lists the prompts under a **Prompts** heading, then the skills under a **Skills** heading. Each skill shows the first sentence of its description. The highlighted one shows the whole description, which says when Claude loads it. A ticked skill goes into the launch file as a short section. In it, the session must load each skill with the Skill tool before the first step its description names. The session then follows the skill for the whole session. An agent team's teammates' file gets the same section. jazari remembers the ticked skills with the prompts.

**When a skill must be loaded.** A model does not always load a skill at the right time. It can load it too early, or forget it and write a commit message without it. So a skill can list the steps that it must be loaded before, in its `SKILL.md` frontmatter:

```yaml
metadata:
  jazari-load-before: "reply, commit, pr, markdown"
```

| Step | When it happens |
|---|---|
| `reply` | the final reply of a turn is long: more than 3 sentences or 400 characters, outside code blocks |
| `commit` | a Bash call runs `git commit` with a message (`-m`, `-F`, `--message`, `--file`) |
| `pr` | a Bash call runs `gh pr create`, `edit`, `comment` or `review`, or `gh issue create` or `comment` |
| `markdown` | Write, Edit or MultiEdit of a `.md` or `.mdx` file |
| `start` | the session's first prompt |

A command counts only when the shell runs it. A `git commit -m` inside quotes or a here-document is text, so it does not count. The launch file names the listed steps after each skill.

jazari's guard hook checks these steps in a session that was started with the skill. It reads the skills from the session's launch file. Then it reads the session's transcript to find the skills that are loaded. A skill is loaded after a Skill tool call or a typed `/<skill>`. It is also loaded when Claude Code attaches it again after a compaction. A compaction drops a skill's text, so a skill loaded only before the last compaction counts as not loaded. If a skill for the step is not loaded:

- A commit, a PR text or a Markdown edit is refused. The note tells Claude to load the skill, write the text by it, and run the step again. A refusal by the command check, the disk guard or the memory and CPU guard comes first. The skill refusal comes before a question to you, so you approve the step after the skill is loaded.
- A long final reply blocks the end of the turn one time. The note tells Claude to load the skill and write the reply again. A message from jazari for the session comes first. The turn end is never blocked two times in a row.
- At a prompt, Claude gets a note that names each `start` skill that is not loaded yet.

A Skill tool call counts as a load at once. Claude Code writes the call to the transcript a few seconds
later, so jazari does not wait for it. The check asks for a skill, but it never stops the work:

- If Claude Code can't find the skill, jazari installs it from its library into `~/.claude/skills` first.
- If jazari can't install it, the step continues, and Claude gets one warning that names the missing skill.
- jazari refuses at most 2 steps for one skill in a session. If the skill is still not loaded after that,
  the steps continue, with one warning.

For a teammate of an agent team, jazari uses the teammate's own transcript. It uses the skills in the teammates' file that the spawn prompt names. Other subagents are not checked. When jazari can't read the launch set or the transcript, it checks nothing. A skill without `jazari-load-before` is never checked. Easy English lists `reply`, `commit`, `pr` and `markdown`. The **Skill timing check** row in the Settings view turns the check off.

jazari ships one skill, **Easy English** (`easy-english`). It makes Claude write technical English that every reader understands on the first read, whatever their first language. It applies to commit messages, pull requests, comments, docs, UI text and long replies. It comes with a checker (`scripts/check.py`, Python 3 with no packages). The checker finds long sentences, idioms, noun stacks and words outside a B2 word list. Without Python 3 the skill skips the checker and applies its rules by hand.

Claude Code loads skills from `~/.claude/skills/`. So when you copy a command with a skill ticked, jazari makes sure the skill is there:

- No copy there: jazari installs its library copy, with a `.jazari-skill.json` file that records which files it wrote.
- A copy jazari installed that nobody changed since: jazari updates it to the library's version.
- Any other copy: jazari uses it as it is. This covers a copy you wrote and a copy jazari installed that you changed by hand. The exception is a library skill with a newer `version:` in its frontmatter than the copy. A copy with no version counts as older. Then jazari keeps the old copy in `~/.jazari/skill-backups/<name>/` and installs the new version.

The footer says which of these happened. The same check runs at the start of every session. A ticked skill that is missing from `~/.claude/skills` is installed again. jazari also brings installed copies of library skills up to date, both there and in the project's `.claude/skills` folders. Claude Code finds a skill installed this way a moment after the session starts. It finds it by its next turn at the latest. The launch prompt tells Claude to run `jazari build skill sync` if a skill it needs is still missing. `JAZARI_CLAUDE_SKILLS` points jazari at another skills folder, for testing.

**Your own skills** are folders in `~/.jazari/skills/<name>/`, each with a `SKILL.md`, tagged `[yours]`. `/new` on a skill in the picker writes a new skill from a rough idea. It uses the same text box and review as a prompt. On a prompt, it writes a new prompt. Claude writes the `SKILL.md` frontmatter. The frontmatter has a `name` and a `description`. The description names the concrete moments to load the skill and when not to. Claude also writes the steps, and any scripts the skill needs. The review lists the files the draft changes. `/edit` on one of your skills opens the review with the change box open. Claude can change `SKILL.md` and the skill's other text files. Large data files are kept as they are. From the review, `/edit` opens `SKILL.md` in `$EDITOR`. `/edit` on a built-in skill saves a copy under a new name. The copy's `name` and its paths (`~/.claude/skills/<name>/…`) follow the new name. When you save an edit, jazari also updates the installed copy in `~/.claude/skills/`. It does this only if it installed that copy and nobody changed it. Otherwise it tells you and leaves it alone. Every edit, rename, restore and delete keeps the whole folder it replaces in `~/.jazari/skills/.versions/<name>/`. It keeps up to the newest 20 per skill. `/versions` lists them and `enter` restores one. Deleting a skill leaves its installed copy in `~/.claude/skills/`.

```sh
jazari build skill list                                     # built-in and your own skills, and which are installed
jazari build skill new "check that every migration has a rollback"   # write, review, save; --from <file> or stdin also work
jazari build skill edit my-skill                            # SKILL.md in $EDITOR; --with "<change>" revises the skill with Claude
jazari build skill copy easy-english --as plain-english     # a copy of a built-in skill you can change
jazari build skill rm my-skill                              # its folder is kept as a version
jazari build skill versions my-skill                        # earlier versions; add a number to print one's SKILL.md
jazari build skill restore my-skill 2                       # make v2 the skill again; without a number, the newest
jazari build skill install easy-english                     # install into ~/.claude/skills unless a copy is there
jazari build skill sync                                     # what each session start does: install missing ticked skills, update old copies
jazari build rules coordination easy-english                # a launch command with a prompt and a skill
```

Easy English's word lists are the CEFR-J Wordlist 1.5 and the New General Service List 1.2. The CEFR-J Wordlist 1.5 is by Yukio Tono, Tokyo University of Foreign Studies. It is free for research and commercial use with this citation. The New General Service List 1.2 is by Browne, Culligan and Phillips (CC BY-SA 4.0). They are included unchanged. `assets/skills/easy-english/data/SOURCES.md` has the full credits.

Claude Code reads only the last `--append-system-prompt-file` it is given. So jazari merges the chosen prompts into one file in `~/.jazari/launch/`. It writes the file when the command is copied. The file is named after its role, its prompts and a hash of its text, such as `lead-jazari+coordination+output-hygiene-8873230f.md`. Every file starts with "Working with jazari", once, also when a saved choice names it. jazari removes a session's or lead's file when its command hasn't been copied for a week. A conversation keeps the prompt it started with. A teammates' file is kept, because a resumed lead still refers to it. `jazari build coordination` prints the stable `~/.jazari/coordination.md`.

The prompts are added to the session's system prompt, so they survive `/clear` and compaction. They apply to new conversations only: a resumed conversation keeps the system prompt it started with. The coordination rules add about 2k tokens to each request of those sessions.

Over SSH, `/launch` sends the command through your terminal and also shows it so you can copy it by hand. It uses OSC 52, which kitty, WezTerm, Alacritty and iTerm2 with clipboard access allow. tmux needs `set-clipboard on`. `jazari build rules` lists the prompts. `jazari build rules coordination output-hygiene` prints the command. Add `--team` for an agent team. Add `--path` for only the file's path to paste into a running session. Add `--format json` for scripts. `jazari build coordination` is short for `jazari build rules coordination`.

`/board` on a session opens its repo's board, read-only and live. It shows agents with their last-seen times, claims, decisions, messages, conflicts and handoff notes. Agents and their claims not seen for more than 2 hours are marked `[stale]`. `needs-human` conflicts are tagged in yellow. A relation map at the top shows how the agents are linked. It shows messages one sent another (or everyone), conflicts between them, and claims that cover the same file. jazari never edits the board. The sessions own it. To change output hygiene, save a copy (`/edit` in the picker, or `jazari build prompt copy`) and tick that instead.

## Prompts and skills per project

Each project can have its own set of prompts and skills. A project is the main checkout of a git
repo, so all its worktrees share one set. Outside git, the project is the folder itself. jazari
keeps the set in `~/.jazari/projects/<name>-<hash>.json`, never in the repo. A project without a
saved set uses the set that you ticked last in `c`.

```sh
jazari build project                       # the project of this folder, its set, and where the set comes from
jazari build project edit                  # choose the set in a picker and save it for the project
jazari build project add easy-english      # add a prompt or skill; a name that is not in your library is refused
jazari build project remove easy-english   # remove one
jazari build project clear                 # delete the project's set; the set from `c` applies again
jazari build project list                  # every project with a saved set
```

Every command takes `--path <folder>` to work on another project.

`jazari claude` starts Claude Code in the current folder with the project's set. "Working with
jazari" is always first. The first line that it prints names the set and where it comes from:

```sh
jazari claude                    # jazari: starting with jazari (always), coordination, easy-english (project shop)
jazari claude --pick             # choose the set for this start; the last step can save it for the project
jazari claude -- --model opus    # everything after `--` goes to claude unchanged
jazari claude -- --resume <id>   # a resumed session keeps its id
```

jazari installs the ticked skills where Claude Code loads them, as `c` does. It also checks that the session loads each one before the steps that the skill lists. "When a skill must be loaded" under "Skills" explains this. A saved name can be missing from your library. Then jazari leaves it out with one warning line, and Claude Code still starts. jazari sets `--session-id` and `--append-system-prompt-file` itself, so it refuses them after `--`. On Windows, jazari waits for Claude Code and exits with its exit code.

For an agent team, `jazari claude --team` starts the lead. The teammates read their own set:
`jazari build project edit --teammates` saves it for the project, and `--teammates a,b` sets it
for one start. Without a saved teammates' set, the teammates get the lead's set without
coordination, as with `c`.

A handoff (`jazari resume`) starts the new session with the old session's set plus the
project's set.

`/launch` still copies a launch command, or only the path of the prompts' file. You paste that path into
a session that is already running. The picker works with the project of the selected session's
folder:

- When that project has a saved set, the picker ticks it at the start, in every mode. So `/launch`,
  `enter`, `3`, `enter` copies the path of the project's set for a running session.
- `/save` saves the ticked prompts and skills as the project's set. The teammates' set stays as it is.
- A copy for a project with a saved set also saves the ticks as that set. The next `/launch` there
  starts with them. The copy does not change the defaults of other folders.

The session details (`enter`) show a "started" line with the set that jazari started the session
with. For a session that jazari did not start, that line shows the project's saved set. It is
marked "project set of <name>, not confirmed".
