# Badges and sharing

Badges and sharing to LinkedIn.


`p` shows your rank and four achievements, each with its level in words and how far it is to the
next, beside a drawing of your badge and the post to share (see below). The rank counts every token, cache reads included, so it
matches the header's all-time figure.

| Rank | All-time tokens | Badge |
|---|---|---|
| Novice | 0 | carved sandstone |
| Apprentice | 1B | carved cedar |
| Practitioner | 10B | bronze, Moorish tilework |
| Specialist | 40B | silver, Moorish tilework |
| Expert | 100B | gold, Moorish tilework |
| Master | 200B | gold, Persian tilework |
| Grandmaster | 400B | jewelled gold, Persian tilework |

The ladder is paced for years, not weeks: at about 8B tokens a month, a heavy daily user reaches
Practitioner within weeks, Specialist in about five months, Expert in about a year, Master in about
two and Grandmaster in about four. Gold achievements are long-term goals too.

| Achievement | Bronze | Silver | Gold |
|---|---|---|---|
| Longest streak (days in a row with usage) | 14 | 60 | 180 |
| Distinct skills | 25 | 75 | 150 |
| Subagents run | 1,000 | 10,000 | 50,000 |
| Busiest day (tokens) | 2B | 5B | 10B |

jazari keeps the best value each one ever reached, so retention pruning or an import never takes a
badge away. When a rank or level rises, the footer says so once (Esc dismisses it). `jazari watch badges`
prints the same (`--format json` or `csv` for scripts).

In the share view, `s` saves the badges as an image, `Downloads/jazari-badge-YYYY-MM-DD.png`, and
shows it in your file manager. `jazari watch badges --png [PATH]` saves it from the command line.
The image is drawn from the view itself (same art, colours and text), so it looks the same in any
terminal.

`p` also prepares a LinkedIn post: a line about today's work drafted by Claude Code, then today's,
the last 7 and 30 days', the daily average and all-time tokens, and your rank. You see the whole
post beside your badges first: `enter` shares it to LinkedIn, `c` copies the whole post (and works
again on the Done screen), `s` saves the badge image, `e` edits the line, `E` opens the whole post
in `$VISUAL`/`$EDITOR`, `r` drafts a new line, `v` shows the next of three variants of the line, and
`q`/`esc` cancels without writing or opening anything. Each variant names the features you worked
on that day (your busiest session titles, with project names taken out), and lines you shared or
copied in the last 10 days are kept in `~/.jazari/share/posts.jsonl` so new drafts don't repeat
them. Confirming:

1. saves a 1200×627 card with your badge, rank, stats, achievements and `git config user.name` to
   `Downloads/jazari-YYYY-MM-DD.png` (or `~/.jazari/cards/`); sharing again the same day
   replaces it,
2. copies the post to your clipboard,
3. opens LinkedIn's post composer with the text filled in,
4. shows the card in your file manager, so you can attach it.

LinkedIn's prefill link is undocumented, so if the composer opens empty, paste the post; a post
whose link would be too long opens the plain feed instead. Over SSH or without a display, steps 3
and 4 are skipped and the link and the card's path are shown.

**What leaves your machine.** Only the drafting does, and only through your own Claude Code login:
one `claude -p` call (Haiku, no tools, no hooks, CLAUDE.md, plugins or MCP, and no transcript, so it
doesn't appear as a session) gets today's session titles, the skills and subagent types you used
with their counts, and the token figures. Every project and folder name from today's sessions is
removed from them first, including the folders above a project outside your home folder (system
folders such as `/srv`, `/opt` or `/Volumes` aside), and project and folder fields are never sent. If the reply still names one,
jazari uses a template line instead and says why. A client or company named only inside a session
title, and not in any project or folder name, is **not** removed: read the line in the preview
before you confirm. Without Claude Code, or if drafting fails or takes over a minute, the post uses
a template line built from the stats, with a note saying so.

```sh
jazari watch share --print               # print the post and write the card; opens nothing
jazari watch share --print --no-ai --out card.png
```
