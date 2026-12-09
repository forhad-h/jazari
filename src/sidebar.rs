//! The session sidebar on the left of the dashboard. Its rows, from top to bottom:
//! 1. jazari watch, a fixed row for the machine and the app itself;
//! 2. the Claude Code sessions that the user started;
//! 3. jazari build, a fixed row for jazari's build work;
//! 4. one row per product of jazari's, under jazari build and aligned with the session rows.
//!
//! The two fixed rows have a background band, a `◆` mark and their own colour, so that they
//! stand apart from the session rows.

use crate::model::{Group, Session, Status};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

/// The sidebar's width, its border included.
pub const WIDTH: u16 = 30;
/// Under this many columns the sidebar hides itself.
pub const MIN_COLUMNS: u16 = 100;

pub const WATCH_COLOR: Color = Color::Cyan;
pub const BUILD_COLOR: Color = Color::Magenta;
/// The background band of the fixed rows.
const BAND: Color = Color::Indexed(236);
/// The colour of everything that waits for the user.
pub const ATTENTION: Color = Color::Indexed(214);
const MUTED: Color = Color::Indexed(247);
const FRAME: Color = Color::Indexed(240);

/// The row that is selected in the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Row {
    /// The machine and the app itself.
    #[default]
    Watch,
    /// The session in `App::selected`: one of the user's own, or a team row of jazari's.
    Session,
    /// jazari's build work.
    Build,
}

/// One line of the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Watch,
    Session(String),
    Build,
}

/// The sidebar's lines in order: jazari watch, the user's own sessions, jazari build, then
/// jazari's team rows. `listed` is the session list in its sort order.
pub fn entries(listed: &[&Session]) -> Vec<Entry> {
    let mut out = vec![Entry::Watch];
    out.extend(listed.iter().filter(|s| Group::of(s) == Group::You).map(|s| Entry::Session(s.id.clone())));
    out.push(Entry::Build);
    out.extend(listed.iter().filter(|s| Group::of(s) == Group::Jazari).map(|s| Entry::Session(s.id.clone())));
    out
}

/// The entry for the selected row.
pub fn current(row: Row, selected: Option<&str>) -> Entry {
    match (row, selected) {
        (Row::Watch, _) => Entry::Watch,
        (Row::Build, _) => Entry::Build,
        (Row::Session, Some(id)) => Entry::Session(id.to_string()),
        (Row::Session, None) => Entry::Watch,
    }
}

/// The entry `delta` lines away from `at`, stopping at either end. An entry that is not in the
/// list any more counts as the first one.
pub fn step(entries: &[Entry], at: &Entry, delta: isize) -> Option<Entry> {
    if entries.is_empty() {
        return None;
    }
    let i = entries.iter().position(|e| e == at).unwrap_or(0) as isize;
    let j = (i.saturating_add(delta)).clamp(0, entries.len() as isize - 1) as usize;
    entries.get(j).cloned()
}

/// Whether the sidebar shows in a window `columns` wide, with the user's choice `open`.
pub fn shown(open: bool, columns: u16) -> bool {
    open && columns >= MIN_COLUMNS
}

/// What the sidebar needs to draw itself.
pub struct View<'a> {
    pub entries: &'a [Entry],
    pub sessions: &'a [&'a Session],
    pub current: &'a Entry,
    /// Questions and approvals of jazari's workers that wait for the user.
    pub build_waiting: usize,
    /// Everything that waits for the user: jazari watch is its inbox.
    pub watch_waiting: usize,
    pub tick: u64,
    /// The sidebar has the focus: its border takes the accent colour.
    pub focused: bool,
}

/// Draws the sidebar.
pub fn draw(f: &mut Frame, area: Rect, v: &View) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if v.focused { WATCH_COLOR } else { FRAME }))
        .title(Span::styled(" Sessions ", if v.focused { Style::new().fg(WATCH_COLOR).bold() } else { Style::new().fg(MUTED) }))
        .title_bottom(Line::from(vec![
            Span::styled(" ctrl+o ", Style::new().bold()),
            Span::styled(if v.focused { "content " } else { "sidebar " }, Style::new().fg(MUTED)),
            Span::styled("ctrl+b ", Style::new().bold()),
            Span::styled("hide ", Style::new().fg(MUTED)),
        ]));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut hits = Vec::new();
    let mut shown_any_session = false;
    for entry in v.entries {
        let selected = entry == v.current;
        match entry {
            Entry::Watch => lines.push(fixed_line("jazari watch", WATCH_COLOR, v.watch_waiting, selected, width, v.tick)),
            Entry::Build => {
                if !shown_any_session {
                    lines.push(Line::from(Span::styled("  no sessions", Style::new().fg(MUTED))));
                }
                lines.push(rule(width));
                lines.push(fixed_line("jazari build", BUILD_COLOR, v.build_waiting, selected, width, v.tick));
            }
            Entry::Session(id) => {
                let Some(s) = v.sessions.iter().find(|s| &s.id == id) else { continue };
                if Group::of(s) == Group::You && !shown_any_session {
                    lines.push(rule(width));
                }
                shown_any_session |= Group::of(s) == Group::You;
                lines.push(session_line(s, selected, width, v.tick));
            }
        }
        if !matches!(entry, Entry::Session(_)) || lines.last().is_some() {
            hits.push((inner.y + lines.len() as u16 - 1, entry.clone()));
        }
    }
    // The selected line stays on screen: the list scrolls when it is longer than the sidebar.
    let at = hits.iter().position(|(_, e)| e == v.current).map_or(0, |i| hits[i].0 - inner.y);
    let skip = at.saturating_sub(inner.height.saturating_sub(1));
    f.render_widget(Paragraph::new(lines).scroll((skip, 0)), inner);
}

fn rule(width: usize) -> Line<'static> {
    Line::from(Span::styled("─".repeat(width), Style::new().fg(FRAME)))
}

/// A fixed row: a band across the whole line, a `◆` mark, the name in bold, and the count of
/// what waits on the right.
fn fixed_line(name: &str, color: Color, waiting: usize, selected: bool, width: usize, tick: u64) -> Line<'static> {
    let band = if selected { Style::new().bg(color).fg(Color::Black) } else { Style::new().bg(BAND).fg(color) };
    let count = if waiting > 0 { format!("{waiting}! ") } else { String::new() };
    let left = format!("{}◆ {name}", if selected { "›" } else { " " });
    let pad = width.saturating_sub(left.chars().count() + count.chars().count());
    let mut spans = vec![Span::styled(left, band.add_modifier(Modifier::BOLD)), Span::styled(" ".repeat(pad), band)];
    if waiting > 0 {
        let style = if selected { band.add_modifier(Modifier::BOLD) } else { blink(Style::new().bg(BAND).fg(ATTENTION).bold(), tick) };
        spans.push(Span::styled(count, style));
    }
    Line::from(spans)
}

/// A session row: its status mark, its name, and a `?` that blinks while it waits for the user.
/// A team row of jazari's lines up with the user's own session rows: the rule and the jazari
/// build band above it show where the group starts.
fn session_line(s: &Session, selected: bool, width: usize, tick: u64) -> Line<'static> {
    // The selected row starts with `›`, as the selected option of a question does, so it shows
    // without colour too.
    let indent = if selected { "›" } else { " " };
    let (mark, color) = mark(s.status, tick);
    // A session that waits blinks its own mark; a team row shows a `?` for its workers' questions.
    let waits = !s.status.needs_user() && s.team().is_some_and(|t| t.waiting().is_some());
    let tail = if waits { " ? " } else { "" };
    let name = s.team().map_or_else(|| s.name(), |t| t.product.clone());
    let room = width.saturating_sub(indent.chars().count() + 2 + tail.chars().count());
    let name = cut(&name, room);
    let pad = room.saturating_sub(name.chars().count());
    let base = if selected { Style::new().bg(Color::Indexed(238)).bold() } else { Style::new() };
    let mut spans = vec![
        Span::styled(indent.to_string(), base),
        Span::styled(format!("{mark} "), if s.status.needs_user() { blink(base.fg(color).bold(), tick) } else { base.fg(color) }),
        Span::styled(name, if s.status == Status::Ended { base.fg(MUTED) } else { base }),
        Span::styled(" ".repeat(pad), base),
    ];
    if waits {
        spans.push(Span::styled(tail.to_string(), blink(base.fg(ATTENTION).bold(), tick)));
    }
    Line::from(spans)
}

/// A style that changes between full and dim colour about once a second.
fn blink(style: Style, tick: u64) -> Style {
    if (tick / 4).is_multiple_of(2) { style } else { style.add_modifier(Modifier::DIM) }
}

fn mark(status: Status, tick: u64) -> (&'static str, Color) {
    const SPINNER: [&str; 4] = ["◐", "◓", "◑", "◒"];
    match status {
        Status::Approve => ("!", ATTENTION),
        Status::Question => ("?", ATTENTION),
        Status::Error => ("✗", Color::Red),
        Status::Active => (SPINNER[(tick / 2 % 4) as usize], Color::Green),
        Status::Idle => ("○", Color::Blue),
        Status::Ended => ("·", MUTED),
    }
}

/// `text` cut to `max` characters, with `…` at the end when it was longer.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Origin;

    fn session(id: &str, origin: Origin) -> Session {
        let mut s = Session::new(id, 1.0);
        s.origin = origin;
        s
    }

    #[test]
    fn the_fixed_rows_frame_the_users_sessions_and_the_teams_come_last() {
        let a = session("a", Origin::You);
        let team = session("team", Origin::Team(crate::model::Team { product: "shop".into(), ..Default::default() }));
        let b = session("b", Origin::You);
        let listed = vec![&a, &team, &b];
        let got = entries(&listed);
        assert_eq!(got, vec![Entry::Watch, Entry::Session("a".into()), Entry::Session("b".into()), Entry::Build, Entry::Session("team".into())]);
    }

    #[test]
    fn a_step_stops_at_either_end_and_a_lost_row_counts_as_the_first() {
        let list = vec![Entry::Watch, Entry::Session("a".into()), Entry::Build];
        assert_eq!(step(&list, &Entry::Watch, -1), Some(Entry::Watch));
        assert_eq!(step(&list, &Entry::Watch, 1), Some(Entry::Session("a".into())));
        assert_eq!(step(&list, &Entry::Build, 5), Some(Entry::Build));
        assert_eq!(step(&list, &Entry::Session("gone".into()), 1), Some(Entry::Session("a".into())));
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn team_rows_line_up_with_the_users_own_rows_and_the_selected_one_shows_a_marker() {
        let own = session("a", Origin::You);
        let team = session("team", Origin::Team(crate::model::Team { product: "shop".into(), ..Default::default() }));
        let col = |l: &Line| text(l).chars().position(|c| c == '○').unwrap();
        assert_eq!(col(&session_line(&own, false, 28, 0)), col(&session_line(&team, false, 28, 0)));
        assert_eq!(col(&session_line(&own, true, 28, 0)), col(&session_line(&team, true, 28, 0)));
        assert!(text(&session_line(&team, true, 28, 0)).starts_with("›○ shop"));
        assert!(text(&session_line(&team, false, 28, 0)).starts_with(" ○ shop"));
    }

    #[test]
    fn the_sidebar_hides_itself_in_a_narrow_window() {
        assert!(shown(true, 182));
        assert!(shown(true, 110), "the 110-column window keeps the sidebar");
        assert!(!shown(true, 99));
        assert!(!shown(false, 182));
    }
}
