# Usage history, export and import

How jazari records token use, and how to move or report it.

## Usage history

`u` opens the Usage view. The totals for the period are on top. They are tokens, sessions, average
per day, busiest day, a daily chart, and your all-time total. Days are on the left. The selected
day's sessions and skills, ranked by tokens, are on the right. `p` / `P` switch the period. The
choices are the last 7 days or everything kept. With a longer retention, 30, 90 and 365 days work too. `tab` switches pane, and `enter` on a
session shows its per-day totals and every skill run. "Total" aggregates the whole period.

The history is a SQLite database at `~/.jazari/usage.db`, indexed from Claude Code
transcripts (`~/.claude/projects`). It includes sessions from before jazari was installed.
Tokens are bucketed by the local day each API call happened, so long sessions split across days.

jazari keeps session details for the **last 30 days** by default. These are sessions, per-agent
days and skill runs. `jazari watch retention` changes that. Rows stay even after Claude Code deletes their
transcripts. Claude Code does that after `cleanupPeriodDays`, 30 days by default.

jazari indexes each session when it ends. The `SessionEnd` hook starts a background
`jazari watch sync`, so the session is recorded even if the dashboard isn't open. The dashboard also
re-indexes every minute while open. `jazari watch sync` / `report` / `sql` / `total` index on demand.
They re-read only changed files.

Retention never touches the token counter. jazari keeps every session's tokens per agent and day
forever. So the header's today and all-time figures, `report --by day` and the Usage view's daily
chart reach back past the retention window. `jazari watch total` prints the all-time total, ready to
share, with today, the last 7 and 30 days and their daily averages:

```sh
jazari watch total                # Claude Code tokens since Sep 21, 2026: 133,533,863 (133.5M) + breakdown
jazari watch total --format json  # also a `periods` list: today, 7d, 30d, all
jazari watch retention            # show how many days of details are kept
jazari watch retention 90         # keep 90 days; older details are deleted on the next sync
jazari watch retention forever
```

The all-time total starts from the oldest day jazari indexed. Usage that was already gone from
Claude Code's transcripts when jazari first ran isn't included. Versions before 0.4 pruned some
days. Those days survive only as one sum, so they count toward all time but have no daily rows.

## Export and import

```sh
jazari watch export                     # writes jazari-export-YYYY-MM-DD.json in the current directory
jazari watch export ~/jazari-backup.json
jazari watch import ~/jazari-backup.json
jazari watch import --restore ~/jazari-backup.json   # this machine's own earlier data, after a reinstall
```

The export holds the token counter, the kept history and your settings. `import` merges it into
this machine's data and prints what it added. Days and sessions already present keep the larger
count. So importing the same file twice never double counts. Importing a machine's own export back
never double counts either. Settings from the file fill only those not set here.

Use `--restore` when the file came from this same machine and Claude Code's old transcripts are
still on disk. An example is a reinstall or a new data folder. A version before 0.4 may have pruned
some days into one sum. With `--restore`, those days stay out of the day counter here, so they
aren't counted twice. Without it, an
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
