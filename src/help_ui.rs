//! Draws the conversation with jazari over the current window: the window's keys at the top, then
//! every request and reply, and a status line. The input field under it takes the text. The
//! footer keys come from `HelpView::keys()`. Also the chat panes of jazari watch and jazari
//! build, and jazari watch's inbox of what waits for the user.

use crate::app::inbox::Item;
use crate::help_view::HelpView;
use crate::keys::Key;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

// The same colors as `ui.rs`.
const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));
const ATTENTION: Color = crate::sidebar::ATTENTION;
/// The selected inbox item's row.
const HIGHLIGHT: Color = Color::Indexed(238);
/// The widest the window gets, so the answers stay easy to read on a wide terminal.
const MAX_WIDTH: u16 = 130;
/// The fewest rows the transcript keeps; the key list gives up rows before it does.
const MIN_TRANSCRIPT: u16 = 5;

fn dim(t: impl Into<String>) -> Span<'static> {
    Span::styled(t.into(), Style::new().fg(MUTED))
}

pub fn draw(f: &mut Frame, area: Rect, v: &HelpView, keys: &[Key]) {
    let w = area.width.saturating_sub(4).min(MAX_WIDTH);
    let [_, rect, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(w), Constraint::Fill(1)]).areas(area);
    f.render_widget(Clear, rect);
    let outer = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Line::from(" jazari · conversation ").bold())
        .title_bottom(own_keys(v, w.saturating_sub(4) as usize));
    let inner = outer.inner(rect);
    f.render_widget(outer, rect);
    // One column of space on each side, so the text doesn't touch the border.
    let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    // Under the keys: the title row, the transcript and the status line.
    let room = inner.height.saturating_sub(1 + 1 + MIN_TRANSCRIPT + 1);
    let grid = key_grid(keys, inner.width as usize, room as usize);
    let [keys_title, keys_area, chat_title, transcript, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(grid.len() as u16),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    f.render_widget(Paragraph::new(Line::from(Span::styled("Keys in this view", Style::new().fg(ACCENT).bold()))), keys_title);
    f.render_widget(Paragraph::new(grid), keys_area);
    let rule = Block::new().borders(Borders::TOP).border_style(FRAME).title(Line::from(vec![Span::styled(" Conversation ", Style::new().fg(ACCENT).bold()), dim("· type in the field below ")]));
    f.render_widget(rule, chat_title);
    draw_transcript(f, transcript, v);
    draw_status(f, status, v);
}

/// What a row's chat pane shows: jazari watch's or jazari build's.
pub struct Pane<'a> {
    /// The row's name, such as `jazari watch`.
    pub title: &'static str,
    /// How many things wait for the user, said in the title.
    pub waiting: usize,
    /// The inbox and its selected item, while `/inbox` has it open.
    pub inbox: Option<(&'a [Item], usize)>,
    /// The command that lists what waits, said in the title while the list is closed.
    pub list_with: &'static str,
    /// The two lines that show before the first request.
    pub hint: [&'static str; 2],
}

/// A row's chat pane: jazari's chat and nothing else, so a reply shows where the request was
/// typed. On jazari watch, `/inbox` opens the inbox of what waits for the user over the chat,
/// oldest first. `now` is the time the waits are counted to.
pub fn draw_chat(f: &mut Frame, area: Rect, v: &HelpView, pane: Pane, step: Option<&str>, now: f64) {
    let mut title = vec![Span::styled(format!(" {} ", pane.title), Style::new().fg(ACCENT).bold())];
    if pane.waiting > 0 {
        title.push(Span::styled(format!("· {} wait{} for you ", pane.waiting, if pane.waiting == 1 { "s" } else { "" }), Style::new().fg(ATTENTION).bold()));
        if pane.inbox.is_none() {
            title.push(dim(format!("· {} ", pane.list_with)));
        }
    }
    let outer = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title(Line::from(title));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    let chat = match pane.inbox {
        Some((inbox, selected)) => {
            let list = Paragraph::new(inbox_lines(inbox, selected, inner.width as usize, inner.height, now)).wrap(Wrap { trim: false });
            let rows = list.line_count(inner.width).min(usize::from(inner.height / 2)) as u16;
            let [list_area, rule, chat] = Layout::vertical([Constraint::Length(rows), Constraint::Length(1), Constraint::Min(1)]).areas(inner);
            f.render_widget(list, list_area);
            let rule_block = Block::new().borders(Borders::TOP).border_style(FRAME).title(Line::from(vec![Span::styled(" jazari ", Style::new().fg(ACCENT).bold()), dim("· esc closes the inbox ")]));
            f.render_widget(rule_block, rule);
            chat
        }
        None => inner,
    };
    let [transcript, status] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(chat);
    if v.turns.is_empty() {
        let hint: Vec<Line> = pane.hint.iter().map(|h| Line::from(dim(*h))).collect();
        f.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), transcript);
    } else {
        draw_transcript(f, transcript, v);
    }
    match step.filter(|_| v.last().is_some_and(|t| t.answer.is_none())) {
        Some(step) => f.render_widget(Paragraph::new(Line::from(vec![Span::styled("jazari  ", Style::new().fg(ACCENT).bold()), dim(step.to_string())])), status),
        None => draw_status(f, status, v),
    }
}

/// The inbox's lines: two for each item (what and where, its kind and how long it waits; then
/// the question), with the selected one marked `›`. The inbox takes at most about half of
/// `height`, and scrolls so that the selected item shows. With nothing waiting, it says so.
fn inbox_lines(inbox: &[Item], selected: usize, width: usize, height: u16, now: f64) -> Vec<Line<'static>> {
    if inbox.is_empty() {
        return vec![
            Line::from(Span::styled("Nothing waits for you.", Style::new().bold())),
            Line::default(),
        ];
    }
    let room = (usize::from(height) / 2).max(3);
    let fit = ((room - 1) / 2).max(1);
    let first = selected.saturating_sub(fit - 1).min(inbox.len().saturating_sub(fit));
    let place_w = inbox.iter().map(|i| i.place.chars().count()).max().unwrap_or(0).min(width / 3);
    let kind_w = inbox.iter().map(|i| i.kind.chars().count()).max().unwrap_or(0);
    let mut out = Vec::new();
    for (n, item) in inbox.iter().enumerate().skip(first).take(fit) {
        let on = n == selected;
        let base = if on { Style::new().bg(HIGHLIGHT).bold() } else { Style::new() };
        let mark = if matches!(item.kind, "approval" | "plan") { "!" } else { "?" };
        let place = crate::hook::truncate(&item.place, place_w);
        let waited = format!("waiting {}", crate::ui::fmt_duration(now - item.since));
        let head = format!("{} {mark} ", if on { "›" } else { " " });
        let place = format!("{place:<place_w$}  ");
        let kind = format!("{:<kind_w$}  ", item.kind);
        let pad = width.saturating_sub([&head, &place, &kind, &waited].iter().map(|t| t.chars().count()).sum());
        out.push(Line::from(vec![
            Span::styled(head, base.fg(ATTENTION)),
            Span::styled(place, base.bold()),
            Span::styled(kind, base.fg(ATTENTION)),
            Span::styled(waited, base.fg(MUTED)),
            Span::styled(" ".repeat(pad), base),
        ]));
        out.push(Line::from(Span::raw(format!("    {}", crate::hook::truncate(&item.line, width.saturating_sub(4))))));
    }
    // The last line says how many more are out of view, else it leaves a space before the chat.
    let hidden = inbox.len() - fit.min(inbox.len());
    out.push(if hidden > 0 { Line::from(dim(format!("{hidden} more · ↑↓ to see them"))) } else { Line::default() });
    out
}

/// The window's own keys, for its bottom border, so they show where the user looks. When the
/// width is too small for all of them, the first ones go, and `esc close` always stays.
fn own_keys(v: &HelpView, width: usize) -> Line<'static> {
    let mut keys: Vec<String> = v.keys().iter().map(|(k, label)| format!("{k} {label}")).collect();
    let text = |keys: &[String]| format!(" {} ", keys.join(" · "));
    while keys.len() > 1 && text(&keys).chars().count() > width {
        keys.remove(0);
    }
    Line::from(text(&keys)).fg(MUTED)
}

/// The keys in as many columns as the width holds, at most `max_rows` rows. When the rows are too
/// few, the last row says how many keys are left out.
fn key_grid(table: &[Key], width: usize, max_rows: usize) -> Vec<Line<'static>> {
    if table.is_empty() || max_rows == 0 {
        return Vec::new();
    }
    let key_w = table.iter().map(|k| k.keys.chars().count()).max().unwrap_or(0);
    let label_w = table.iter().map(|k| k.label.chars().count()).max().unwrap_or(0);
    let col_w = key_w + 2 + label_w;
    let cols = ((width + 3) / (col_w + 3)).max(1);
    let needed = table.len().div_ceil(cols);
    let rows = if needed > max_rows { max_rows - 1 } else { needed };
    let shown = (rows * cols).min(table.len());
    let mut lines: Vec<Line> = (0..rows)
        .map(|r| {
            let mut spans = Vec::new();
            for c in 0..cols {
                let Some(k) = table.get(c * rows + r) else { break };
                if c > 0 {
                    spans.push(Span::raw("   "));
                }
                spans.push(Span::styled(format!("{:<key_w$}", k.keys), Style::new().bold()));
                spans.push(dim(format!("  {:<label_w$}", k.label)));
            }
            Line::from(spans)
        })
        .collect();
    if shown < table.len() {
        lines.push(Line::from(dim(format!("… and {} more keys. Make the window taller to see them.", table.len() - shown))));
    }
    lines
}

/// A line of an answer: text in backticks shows as a key or a command, and `**` marks are dropped.
fn answer_line(text: &str) -> Line<'static> {
    let text = text.replace("**", "");
    let mut spans = Vec::new();
    for (i, part) in text.split('`').enumerate() {
        if part.is_empty() {
            continue;
        }
        if i % 2 == 1 {
            spans.push(Span::styled(part.to_string(), Style::new().fg(ACCENT).bold()));
        } else {
            spans.push(Span::raw(part.to_string()));
        }
    }
    Line::from(spans)
}

/// The questions and answers, oldest first, or what to ask when there is none yet.
fn lines(v: &HelpView) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    if v.turns.is_empty() {
        out.push(Line::from(dim("Type what you want in the field below, in your own words.")));
        out.push(Line::from(dim("For example: stop this · pause the build work for 2h · how do I connect a Telegram bot?")));
    }
    for (i, t) in v.turns.iter().enumerate() {
        if i > 0 {
            out.push(Line::default());
        }
        if !t.question.is_empty() {
            out.push(Line::from(Span::styled("You", Style::new().fg(ACCENT).bold())));
            out.extend(t.question.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::new().fg(ACCENT)))));
        }
        if let Some(a) = &t.answer {
            if !t.question.is_empty() {
                out.push(Line::default());
            }
            out.push(Line::from(Span::styled("jazari", Style::new().fg(Color::Green).bold())));
            out.extend(a.lines().map(answer_line));
        }
    }
    if let Some(at) = v.thinking {
        out.push(Line::default());
        out.push(Line::from(Span::styled(format!("jazari is reading your request… {}s", at.elapsed().as_secs()), Style::new().fg(MUTED).italic())));
    }
    out
}

fn draw_transcript(f: &mut Frame, area: Rect, v: &HelpView) {
    let text = Paragraph::new(lines(v)).wrap(Wrap { trim: false });
    let rows = text.line_count(area.width).min(u16::MAX.into()) as u16;
    let last = rows.saturating_sub(area.height);
    v.last_row.set(last);
    let top = v.scroll.unwrap_or(last).min(last);
    f.render_widget(text.scroll((top, 0)), area);
    crate::ui::scrollbar_beside(f, area, rows.into(), top.into(), area.height.into());
}

fn draw_status(f: &mut Frame, area: Rect, v: &HelpView) {
    let line = match v.status() {
        Some((t, true)) => Line::from(Span::styled(t, Style::new().fg(Color::Red))),
        Some((t, false)) => Line::from(Span::styled(t, Style::new().fg(ACCENT))),
        None => Line::default(),
    };
    f.render_widget(Paragraph::new(line).wrap(Wrap { trim: true }), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::help_view::Turn;
    use ratatui::backend::TestBackend;

    fn screen(w: u16, h: u16, v: &HelpView, keys: &[Key]) -> Vec<String> {
        let mut t = ratatui::Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, f.area(), v, keys)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect()
    }

    fn view() -> HelpView {
        let mut v = HelpView::default();
        v.show();
        v
    }

    #[test]
    fn the_window_shows_every_key_and_the_conversation() {
        let keys = crate::keys::list();
        let v = view();
        for (w, h) in [(180, 35), (108, 31)] {
            let rows = screen(w, h, &v, &keys);
            let all = rows.join("|");
            let bottom = rows.iter().rev().find(|r| r.contains("esc on empty close")).unwrap();
            assert!(bottom.contains("↑↓ shift+↑↓ scroll · esc on empty close"), "{w}x{h}: {bottom}");
            assert!(all.contains("jazari · conversation") && all.contains("Conversation · type in the field below"), "{w}x{h}: {all}");
            for Key { keys: k, label, .. } in &keys {
                assert!(rows.iter().any(|r| r.contains(&format!("{k}  ")) && r.contains(label.as_str())), "{w}x{h}: {k} {label} missing");
            }
            assert!(all.contains("Telegram bot") && all.contains("in your own words"), "{w}x{h}: the empty chat says what to type");
        }
    }

    #[test]
    fn a_short_window_cuts_the_keys_and_keeps_the_chat() {
        let keys = crate::keys::list();
        let rows = screen(100, 16, &view(), &keys);
        let all = rows.join("|");
        assert!(all.contains("more keys. Make the window taller") && all.contains("Conversation"), "{all}");
        let tiny = screen(40, 16, &view(), &keys).join("|");
        assert!(tiny.contains("esc on empty close") && !tiny.contains("shift+↑↓ scroll ·"), "{tiny}");
    }

    #[test]
    fn answers_show_keys_and_commands_in_their_own_style() {
        let line = answer_line("1. Run `jazari build telegram pair`. This is **required**.");
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "1. Run jazari build telegram pair. This is required.");
        assert_eq!(line.spans[1].content, "jazari build telegram pair");
        assert_eq!(line.spans[1].style.fg, Some(ACCENT));
    }

    #[test]
    fn the_transcript_follows_the_newest_answer() {
        let mut v = view();
        for i in 0..30 {
            v.turns.push(Turn { question: format!("question {i}"), answer: Some(format!("answer {i}")) });
        }
        let rows = screen(110, 33, &v, &[]);
        let all = rows.join("|");
        assert!(all.contains("answer 29") && !all.contains("question 0|"), "{all}");
    }
}
