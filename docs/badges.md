# Badges and sharing

Badges and sharing to LinkedIn.


`p` shows your rank and four achievements. Each one has its level in words. It also shows how far
it is to the next. Beside them are a drawing of your badge and the post to share. A later part of this page
describes the post. The rank counts every token, cache reads included, so it matches the header's all-time figure.

| Rank | All-time tokens | Badge |
|---|---|---|
| Novice | 0 | carved sandstone |
| Apprentice | 1B | carved cedar |
| Practitioner | 10B | bronze, Moorish tilework |
| Specialist | 40B | silver, Moorish tilework |
| Expert | 100B | gold, Moorish tilework |
| Master | 200B | gold, Persian tilework |
| Grandmaster | 400B | gold with jewels, Persian tilework |

The ladder is paced for years, not weeks. At about 8B tokens a month, a heavy daily user reaches
Practitioner within weeks. Specialist takes about five months, Expert about a year, Master about
two and Grandmaster about four. Gold achievements are long-term goals too.

| Achievement | Bronze | Silver | Gold |
|---|---|---|---|
| Longest streak (days in a row with usage) | 14 | 60 | 180 |
| Distinct skills | 25 | 75 | 150 |
| Subagents run | 1,000 | 10,000 | 50,000 |
| Busiest day (tokens) | 2B | 5B | 10B |

jazari keeps the best value each one ever reached, so retention pruning or an import never takes a
badge away. When a rank or level rises, the footer says so once (Esc dismisses it). `jazari watch badges`
prints the same (`--format json` or `csv` for scripts).

In the share view, `/save` saves the badges as an image, `Downloads/jazari-badge-YYYY-MM-DD.png`, and
shows it in your file manager. `jazari watch badges --png [PATH]` saves it from the command line.
jazari draws the image from the view itself. It uses the same art, colours and text, so it looks
the same in any terminal.

`/share` also prepares a LinkedIn post. It has a line about today's work, drafted by Claude Code. Then it
lists today's tokens, the last 7 and 30 days' tokens, the daily average, all-time tokens and your
rank. You see the whole post beside your badges first. These keys and commands work there:

- `enter` shares it to LinkedIn.
- `/copy` copies the whole post. It works again on the Done screen.
- `/save` saves the badge image.
- `/edit` edits the line.
- `/edit-post` opens the whole post in `$VISUAL`/`$EDITOR`.
- `/regenerate` drafts a new line.
- `/variant` shows the next of three variants of the line.
- `esc` or `/close` cancels without writing or opening anything.

Claude Code can take a while to draft the line. While it drafts, `/hide` hides the share view, and Claude keeps working. `/hide` works for the first line and for a new line after `/regenerate`. You can use the dashboard as usual. The status row under the header shows how the share is doing: `◐ share: drafting 0:20`, then `✓ share ready` or `✗ share failed`. The footer also says when the line is ready. On jazari watch, `/share` opens the share again in the state it is in. While a share is hidden, `/share` never starts a new one. If you quit while Claude still drafts, jazari stops that run, like `/close`. If a hidden line is ready but not shared or copied, `/exit` asks first, and a second `/exit` exits.

Each variant names the features you worked on that day. It uses your busiest session titles, with
project names taken out. jazari keeps lines you shared or copied in the last 10 days in
`~/.jazari/share/posts.jsonl`, so new drafts don't repeat them. When you confirm, jazari:

1. saves a 1200×627 card with your badge, rank, stats, achievements and `git config user.name` to
   `Downloads/jazari-YYYY-MM-DD.png` (or `~/.jazari/cards/`). A second share on the
   same day replaces it,
2. copies the post to your clipboard,
3. opens LinkedIn's post composer with the text filled in,
4. shows the card in your file manager, so you can attach it.

LinkedIn's prefill link is undocumented. If the composer opens empty, paste the post. A post
whose link would be too long opens the plain feed instead. Over SSH or without a display, jazari
skips steps 3 and 4. It shows the link and the card's path.

**What leaves your machine.** Only the drafting does. It goes only through your own Claude Code
login. It is one `claude -p` call. The call uses Haiku. It has no tools, no hooks, CLAUDE.md, plugins or MCP, and
no transcript, so it doesn't appear as a session. It gets today's session titles and the skills and
subagent types you used, with their counts. It also gets the token figures. jazari first removes every
project and folder name from today's sessions. That includes the folders that contain a
project outside your home folder. System folders such as `/srv`, `/opt` or `/Volumes` are the exception. Project
and folder fields are never sent. If the reply still names one, jazari uses a template line instead
and says why. jazari does **not** remove a client or company that appears only inside a session
title. That is a name not found in any project or folder name. Read the line in the preview before you confirm.
Without Claude Code, the post uses a template line built from the stats, with a note saying so. It
does the same if drafting fails or takes over a minute.

```sh
jazari watch share --print               # print the post and write the card; opens nothing
jazari watch share --print --no-ai --out card.png
```
