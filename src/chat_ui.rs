//! Draws the chat view over the whole Build view: the title says what the discussion is about,
//! then the thread list when it is open, the transcript, the status line and the input box. The
//! footer keys come from `ChatView::keys()`.

use crate::chat_view::{ChatView, LIST_LEN, SETTLE_KEYS};
use crate::jazari::discuss::Who;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

// The same colors as `ui.rs` and `build_ui.rs`.
const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));
const HIGHLIGHT: Style = Style::new().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD);

fn dim(t: impl Into<String>) -> Span<'static> {
    Span::styled(t.into(), Style::new().fg(MUTED))
}

fn block(title: Line<'static>) -> Block<'static> {
    Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title(title)
}

pub fn draw(f: &mut Frame, area: Rect, v: &ChatView) {
    let status = v.thread.as_ref().map(|t| format!(" discussion {} · {} ", t.id, t.status)).unwrap_or_default();
    let outer = block(Line::from(Span::styled(format!(" {} ", v.header()), Style::new().fg(ACCENT).bold()))).title(Line::from(dim(status)).alignment(Alignment::Right));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let list_h = v.list.as_ref().map_or(0, |l| l.all.len().clamp(1, LIST_LEN) as u16 + 2);
    let [list_area, transcript, status_area, input_area] =
        Layout::vertical([Constraint::Length(list_h), Constraint::Min(3), Constraint::Length(1), Constraint::Length(3)]).areas(inner);
    draw_transcript(f, transcript, v);
    if v.list.is_some() {
        draw_list(f, list_area, v);
    }
    draw_status(f, status_area, v);
    draw_input(f, input_area, v);
}

/// The turns, oldest first: the founder's on the right, jazari's on the left, and the ways to
/// settle under jazari's last reply.
fn lines(v: &ChatView) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    if v.thread.is_none() {
        out.push(Line::from(dim("Opening the discussion…")));
        return out;
    }
    if v.turns.is_empty() && v.thinking.is_none() {
        out.push(Line::from(dim("Nothing is said yet. Type your question below and press enter.")));
        out.push(Line::from(dim("jazari reads the task or the product, and answers in a few sentences.")));
    }
    for (i, t) in v.turns.iter().enumerate() {
        if i > 0 {
            out.push(Line::default());
        }
        match t.who {
            Who::Founder => {
                out.push(Line::from(Span::styled("You", Style::new().fg(ACCENT).bold())).alignment(Alignment::Right));
                out.extend(t.text.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::new().fg(ACCENT))).alignment(Alignment::Right)));
            }
            Who::Jazari => {
                out.push(Line::from(Span::styled("jazari", Style::new().fg(Color::Green).bold())));
                out.extend(t.text.lines().map(|l| Line::from(l.to_string())));
            }
        }
    }
    let offers = v.offers();
    if !offers.is_empty() {
        out.push(Line::default());
        out.push(Line::from(dim(format!("Settle it: {SETTLE_KEYS} picks a way, or keep asking."))));
        for (i, s) in offers.iter().enumerate() {
            out.push(Line::from(vec![
                Span::styled(format!(" [{}] ", i + 1), Style::new().fg(ACCENT).bold()),
                Span::styled(s.label.clone(), Style::new().bold()),
                dim(format!("  {}", s.command)),
            ]));
        }
    }
    if v.thinking.is_some() {
        out.push(Line::default());
        out.push(Line::from(Span::styled("jazari is thinking…", Style::new().fg(MUTED).italic())));
    }
    out
}

fn draw_transcript(f: &mut Frame, area: Rect, v: &ChatView) {
    // One column of space on each side, so the text doesn't touch the border.
    let area = Rect { x: area.x + 1, width: area.width.saturating_sub(2), ..area };
    let text = Paragraph::new(lines(v)).wrap(Wrap { trim: false });
    let rows = text.line_count(area.width).min(u16::MAX.into()) as u16;
    let last = rows.saturating_sub(area.height);
    v.last_row.set(last);
    let top = v.scroll.unwrap_or(last).min(last);
    f.render_widget(text.scroll((top, 0)), area);
    crate::ui::scrollbar_beside(f, area, rows.into(), top.into(), area.height.into());
}

fn draw_list(f: &mut Frame, area: Rect, v: &ChatView) {
    let Some(list) = &v.list else { return };
    let b = block(Line::from(Span::styled(" Discussions · enter opens one ", Style::new().fg(ACCENT).bold())));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let current = v.thread.as_ref().map(|t| t.id);
    let lines: Vec<Line> = list
        .all
        .iter()
        .take(LIST_LEN)
        .enumerate()
        .map(|(i, t)| {
            let mark = if current == Some(t.id) { "▸" } else { " " };
            let line = Line::from(vec![Span::raw(format!(" {mark} {:<4} ", t.id)), dim(format!("{:<8} ", t.status)), Span::raw(format!("[{}] {}", t.product, t.title))]);
            if i == list.sel { line.style(HIGHLIGHT) } else { line }
        })
        .collect();
    if lines.is_empty() {
        f.render_widget(Paragraph::new(Line::from(dim(" No discussions yet."))), inner);
    } else {
        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn draw_status(f: &mut Frame, area: Rect, v: &ChatView) {
    let line = match v.status() {
        Some((t, true)) => Line::from(Span::styled(format!(" {t}"), Style::new().fg(Color::Red))),
        Some((t, false)) => Line::from(Span::styled(format!(" {t}"), Style::new().fg(ACCENT))),
        None => Line::default(),
    };
    f.render_widget(Paragraph::new(line), area);
}

/// The input box: the text with the cursor, scrolled so that the cursor stays in view.
fn draw_input(f: &mut Frame, area: Rect, v: &ChatView) {
    let open = v.thread.as_ref().is_none_or(|t| t.status == "open");
    let title = if open { " Your message · enter sends " } else { " This discussion is closed · esc, then c or C, starts a new one " };
    let b = block(Line::from(Span::styled(title, Style::new().fg(if open { ACCENT } else { MUTED }).bold())));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let chars = &v.input.chars;
    let cursor = v.input.cursor.min(chars.len());
    let w = inner.width.saturating_sub(2) as usize;
    let start = (cursor + 1).saturating_sub(w);
    let before: String = chars[start..cursor].iter().collect();
    let at: String = chars.get(cursor).map(|c| c.to_string()).unwrap_or_else(|| " ".into());
    let after: String = chars.iter().skip(cursor + 1).take(w.saturating_sub(cursor - start + 1)).collect();
    let line = Line::from(vec![Span::raw(format!(" {before}")), Span::styled(at, Style::new().add_modifier(Modifier::REVERSED)), Span::raw(after)]);
    f.render_widget(Paragraph::new(line), inner);
}

