//! Draws the conversation with jazari over the current window: the window's keys at the top, then
//! every request and reply, and a status line. The input field under it takes the text. The
//! footer keys come from `HelpView::keys()`.

use crate::help_view::HelpView;
use crate::keys::Key;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

// The same colors as `ui.rs` and `chat_ui.rs`.
const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));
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

/// jazari's chat as the conversation of a fixed sidebar row: the whole pane, with no key list.
pub fn draw_conversation(f: &mut Frame, area: Rect, v: &HelpView, name: &str, step: Option<&str>) {
    let outer = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME)
        .title(Line::from(vec![Span::styled(format!(" {name} "), Style::new().fg(ACCENT).bold()), dim("· conversation ")]));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    let [transcript, status] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    if v.turns.is_empty() {
        let hint = vec![
            Line::from(dim("Ask jazari about this machine and its sessions, in your own words.")),
            Line::from(dim("For example: \"how full is the disk?\" or \"which session uses the most tokens?\"")),
        ];
        f.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), transcript);
    } else {
        draw_transcript(f, transcript, v);
    }
    // While jazari works on the newest request, the status line says what it does now.
    match step.filter(|_| v.last().is_some_and(|t| t.answer.is_none())) {
        Some(step) => f.render_widget(Paragraph::new(Line::from(vec![Span::styled("jazari  ", Style::new().fg(ACCENT).bold()), dim(step.to_string())])), status),
        None => draw_status(f, status, v),
    }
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
