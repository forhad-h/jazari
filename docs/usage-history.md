# Usage history, export and import

How jazari records token use, and how to move or report it.

## Usage history

`u` opens the Usage view: totals for the period on top (tokens, sessions, average per day, busiest
day, a daily chart, and your all-time total), days on the left, and the selected day's sessions and
skills ranked by tokens on the right. `p` / `P` switch the period (the last 7 days, or everything
kept; with a longer retention also 30, 90 and 365 days). `tab` switches pane, and `enter` on a
session shows its per-day totals and every skill run. "Total" aggregates the whole period.

The history is a SQLite database at `~/.jazari/usage.db`, indexed from Claude Code
transcripts (`~/.claude/projects`). It includes sessions from before jazari was installed.
Tokens are bucketed by the local day each API call happened, so long sessions split across days.

Session details (sessions, per-agent days, skill runs) are kept for the **last 30 days** by
default; `jazari watch retention` changes that. Rows stay even after Claude Code deletes their
transcripts (it does after `cleanupPeriodDays`, 30 days by default). Each session is indexed when it ends (the `SessionEnd` hook starts a background
`jazari watch sync`), so it is recorded even if the dashboard isn't open. The dashboard also re-indexes
every minute while open, and `jazari watch sync` / `report` / `sql` / `total` index on demand (only
changed files are re-read).

Retention never touches the token counter: every session's tokens per agent and day are kept
for good, so the header's today and all-time figures, `report --by day` and the Usage view's daily
chart reach back past the retention window. `jazari watch total` prints the all-time total, ready to
share, with today, the last 7 and 30 days and their daily averages:

```sh
jazari watch total                # Claude Code tokens since Sep 21, 2026: 133,533,863 (133.5M) + breakdown
jazari watch total --format json  # also a `periods` list: today, 7d, 30d, all
jazari watch retention            # show how many days of details are kept
jazari watch retention 90         # keep 90 days; older details are deleted on the next sync
jazari watch retention forever
```

The all-time total starts from the oldest day jazari indexed, so usage that was already gone from
Claude Code's transcripts when jazari first ran isn't included. Days pruned by versions before 0.4
survive only as one sum, so they count toward all time but have no daily rows.

## Export and import

```sh
jazari watch export                     # writes jazari-export-YYYY-MM-DD.json in the current directory
jazari watch export ~/jazari-backup.json
jazari watch import ~/jazari-backup.json
jazari watch import --restore ~/jazari-backup.json   # this machine's own earlier data, after a reinstall
```

The export holds the token counter, the kept history and your settings. `import` merges it into
this machine's data and prints what it added: days and sessions already present keep the larger
count, so importing the same file twice, or importing a machine's own export back, never double
counts. Settings from the file fill only those not set here.

Use `--restore` when the file came from this same machine (a reinstall, or a new data folder) and
Claude Code's old transcripts are still on disk. Days that a pre-0.4 version had pruned into one
sum are then kept out of the day counter here, so they aren't counted twice. Without it, an
import never removes this machine's own days.

```sh
jazari watch report --by skill --days 7          # skills by ≈tokens this week
jazari watch report --by session --date 2026-10-04
jazari watch report --by day --format json       # also: project, model, agent; csv
jazari watch sql "SELECT skill, SUM(total) FROM skill_runs GROUP BY skill" --format json
jazari watch schema
jazari watch status                              # live: status, activity, context left, usage limits
jazari watch status --format json --all          # include ended sessions
jazari watch system --format json                # disk, memory, CPU: room for heavy work?
```

**For Claude:** `jazari install` adds a personal `jazari-usage` skill
(`~/.claude/skills/jazari-usage/SKILL.md`). Ask any Claude Code session things like "which
skills used the most tokens this week?" or "how much context is left in my other sessions?" and
it will use `jazari watch report` / `jazari watch sql` / `jazari watch status`. Before a large build, image pull or
install, it checks `jazari watch system`. `jazari watch sql` accepts only read-only
statements.
