//! Draws the Build view: Needs you, the products, the selected product's tasks or a task's
//! details, the reply box, the input box or the command line, and the status lines. The footer keys come from `BuildView::keys()`.

use crate::build_view::{BuildView, Pane, SupervisorState};
use crate::jazari::dashboard::TaskRow;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

// The same colors as `ui.rs`.
const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));
const TITLE: Style = Style::new().fg(Color::Reset);
const HIGHLIGHT: Style = Style::new().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD);
/// The most rows Needs you takes; more scroll.
const NEEDS_ROWS: usize = 4;

fn dim(t: impl Into<String>) -> Span<'static> {
    Span::styled(t.into(), Style::new().fg(MUTED))
}

fn cut(s: &str, n: usize) -> String {
    crate::hook::truncate(s.lines().next().unwrap_or(""), n)
}

fn block(title: &str, focused: bool) -> Block<'static> {
    let style = if focused { Style::new().fg(ACCENT).bold() } else { TITLE };
    Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title(Span::styled(format!(" {title} "), style))
}

/// The rows of a list that fit in `height`, scrolled so that `selected` shows.
fn window(len: usize, selected: usize, height: usize) -> std::ops::Range<usize> {
    let start = (selected + 1).saturating_sub(height.max(1));
    start..len.min(start + height)
}

pub fn draw(f: &mut Frame, area: Rect, v: &BuildView) {
    // chat view: it covers the whole view while it is open.
    if let Some(chat) = &v.chat {
        crate::chat_ui::draw(f, area, chat);
        return;
    }
    let state = match v.supervisor() {
        SupervisorState::Running => Span::styled(" supervisor running ", Style::new().fg(Color::Green)),
        SupervisorState::Stopped => dim(" supervisor stopped "),
        SupervisorState::Starting => Span::styled(" starting the supervisor… ", Style::new().fg(Color::Yellow)),
        SupervisorState::Stopping { .. } => Span::styled(" supervisor stopping… ", Style::new().fg(Color::Yellow)),
    };
    let outer = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME)
        .title_style(TITLE)
        .title(Line::from(vec![Span::styled(" Build ", Style::new().fg(ACCENT).bold()), dim("· jazari's sandbox work ")]))
        .title(Line::from(state).alignment(Alignment::Right));
    let inner = outer.inner(area);
    f.render_widget(outer, area);

    let first = if !v.loaded {
        Some("Reading jazari's store…".to_string())
    } else if let Some(e) = &v.error {
        Some(format!("Couldn't read jazari's store: {e}"))
    } else if v.snap.products.is_empty() {
        Some("No products yet. Type /new <name> <idea> to start one, or /help for the commands.".to_string())
    } else {
        None
    };

    let needs = v.snap.needs_you();
    let needs_h = if first.is_some() { 0 } else { needs.len().clamp(1, NEEDS_ROWS) as u16 + 1 };
    let now_h = if first.is_some() { 0 } else { 1 };
    let input_h = if v.input.is_some() || v.line_open { 3 } else { 0 };
    let [now_area, needs_area, panes, input_area, status_area] = Layout::vertical([
        Constraint::Length(now_h),
        Constraint::Length(needs_h),
        Constraint::Min(3),
        Constraint::Length(input_h),
        // One line per Claude token when there are several (token wiring).
        Constraint::Length(1 + v.snap.limits.lines().count().clamp(1, 4) as u16),
    ])
    .areas(inner);

    if let Some(text) = first {
        f.render_widget(Paragraph::new(Line::from(dim(format!(" {text}")))).wrap(Wrap { trim: false }), panes);
    } else {
        draw_now(f, now_area, v);
        draw_needs(f, needs_area, v, &needs);
        let [left, right] = Layout::horizontal([Constraint::Percentage(30), Constraint::Percentage(70)]).areas(panes);
        draw_products(f, left, v);
        match v.task().filter(|_| v.details) {
            Some(t) => draw_details(f, right, t, v),
            None => draw_tasks(f, right, v),
        }
    }
    if let Some(r) = &v.reply {
        draw_reply(f, panes, r);
    }
    if v.line_open {
        draw_line(f, input_area, v);
    } else if let Some(input) = &v.input {
        draw_input(f, input_area, input);
    }
    draw_status(f, status_area, v);
}

/// One line: what the supervisor does now.
fn draw_now(f: &mut Frame, area: Rect, v: &BuildView) {
    let state = v.supervisor();
    let text = crate::build_view::now_line(&v.snap, &state, v.checks, crate::now());
    let style = if state == SupervisorState::Running { Style::new() } else { Style::new().fg(Color::Yellow) };
    let line = Line::from(vec![Span::styled(" Now ", Style::new().fg(ACCENT).bold()), Span::styled(cut(&text, (area.width as usize).saturating_sub(6)), style)]);
    f.render_widget(Paragraph::new(line), area);
}

fn draw_needs(f: &mut Frame, area: Rect, v: &BuildView, needs: &[&TaskRow]) {
    let focused = v.focus == Pane::Needs;
    let head = Style::new().fg(if needs.is_empty() { MUTED } else { Color::Yellow }).bold();
    let mut lines = vec![Line::from(vec![
        Span::styled(format!(" Needs you ({})", needs.len()), if focused && !needs.is_empty() { head.fg(ACCENT) } else { head }),
    ])];
    if needs.is_empty() {
        lines.push(Line::from(dim("   Nothing waits for you.")));
    }
    let width = area.width as usize;
    for i in window(needs.len(), v.sel_needs, NEEDS_ROWS) {
        let t = needs[i];
        let (mark, what) = match (&t.approval, &t.question) {
            (Some(a), _) => ("approve?", a.as_str()),
            (None, Some(q)) => ("question", q.as_str()),
            _ => ("", ""),
        };
        let lead = format!("   #{:<4} {:<12} {:<9}", t.id, cut(&t.product, 12), mark);
        let line = Line::from(vec![Span::raw(lead.clone()), Span::raw(cut(what, width.saturating_sub(lead.chars().count() + 1)))]);
        lines.push(if focused && i == v.sel_needs { line.style(HIGHLIGHT) } else { line });
    }
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_products(f: &mut Frame, area: Rect, v: &BuildView) {
    let b = block("Products", v.focus == Pane::Products);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let w = inner.width as usize;
    let mut lines = Vec::new();
    for i in window(v.snap.products.len(), v.sel_product, inner.height as usize) {
        let p = &v.snap.products[i];
        let mode = if p.mode == "autonomous" { " auto" } else { "" };
        let counts = [(p.running, "▶"), (p.blocked, "?"), (p.queued, "·")]
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, s)| format!("{s}{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        let name = cut(&p.name, w.saturating_sub(counts.chars().count() + mode.len() + 2));
        let pad = w.saturating_sub(name.chars().count() + mode.len() + counts.chars().count() + 1);
        let line = Line::from(vec![Span::raw(format!(" {name}")), Span::styled(mode.to_string(), Style::new().fg(ACCENT)), Span::raw(" ".repeat(pad)), dim(counts)]);
        lines.push(if i == v.sel_product { line.style(HIGHLIGHT) } else { line });
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn status_style(status: &str) -> Style {
    match status {
        "running" => Style::new().fg(Color::Green),
        "blocked" => Style::new().fg(Color::Yellow),
        "failed" => Style::new().fg(Color::Red),
        "queued" => Style::new(),
        _ => Style::new().fg(MUTED),
    }
}

fn draw_tasks(f: &mut Frame, area: Rect, v: &BuildView) {
    let title = v.product().map(|p| format!("Tasks · {}", p.name)).unwrap_or_else(|| "Tasks".into());
    let b = block(&title, v.focus == Pane::Tasks);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let tasks = v.product_tasks();
    if tasks.is_empty() {
        f.render_widget(Paragraph::new(Line::from(dim(" No tasks. Type /idea or /task to add work."))), inner);
        return;
    }
    let w = inner.width as usize;
    let now = crate::now();
    let mut lines = Vec::new();
    for i in window(tasks.len(), v.sel_task, inner.height as usize) {
        let t = tasks[i];
        let lead = format!(" #{:<4} ", t.id);
        let role = format!(" {:<14} ", cut(&t.role, 14));
        let mark = if t.answered_by.is_some() { " · answered by jazari" } else { "" };
        let used = lead.chars().count() + 8 + role.chars().count() + mark.chars().count();
        // The title keeps at least half of the room after the role, and the step or the reason
        // gets the rest.
        let room = w.saturating_sub(used + 1);
        let step = crate::build_view::task_step(t, now);
        let (title, step) = if step.is_empty() {
            (cut(&t.title, room), String::new())
        } else {
            let title_w = t.title.chars().count().min((room / 2).max(room.saturating_sub(step.chars().count() + 3)));
            let title = cut(&t.title, title_w);
            let left = room.saturating_sub(title.chars().count() + 3);
            (title, format!(" · {}", cut(&step, left)))
        };
        let line = Line::from(vec![
            Span::raw(lead),
            Span::styled(format!("{:<8}", t.status), status_style(&t.status)),
            dim(role),
            Span::raw(title),
            Span::styled(step, status_style(&t.status)),
            dim(mark.to_string()),
        ]);
        lines.push(if v.focus == Pane::Tasks && i == v.sel_task { line.style(HIGHLIGHT) } else { line });
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_details(f: &mut Frame, area: Rect, t: &TaskRow, v: &BuildView) {
    let b = block(&format!("#{} · {}", t.id, t.product), true).padding(ratatui::widgets::Padding::horizontal(1));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let label = |k: &str| Span::styled(format!("{k:<10}"), Style::new().fg(MUTED));
    let mut lines = vec![
        Line::from(Span::raw(t.title.clone()).bold()),
        Line::from(vec![label("status"), Span::styled(t.status.clone(), status_style(&t.status)), dim(format!(" · {}", t.role))]),
    ];
    let step = crate::build_view::task_step(t, crate::now());
    // A question or an approval has its own lines further down.
    if !step.is_empty() && !t.waits() {
        lines.push(Line::from(vec![label(if t.status == "running" { "now" } else { "reason" }), Span::raw(step)]));
    }
    if let Some(m) = t.model_why.as_ref().filter(|_| ["queued", "running"].contains(&t.status.as_str())) {
        lines.push(Line::from(vec![label("model"), Span::raw(m.clone())]));
    }
    if let Some(b) = &t.branch {
        lines.push(Line::from(vec![label("branch"), Span::raw(b.clone())]));
    }
    if let Some(who) = &t.answered_by {
        lines.push(Line::from(vec![label("answered"), Span::raw(format!("by {who}. It picked the worker's recommended option, shown in the brief."))]));
    } else if let (Some(a), false) = (&t.answered, t.waits()) {
        // The last answer from any place, such as Telegram.
        lines.push(Line::from(vec![label("answered"), Span::raw(a.clone())]));
    }
    if let Some(a) = &t.approval {
        lines.push(Line::default());
        lines.push(Line::from(vec![Span::styled("Waits for your approval: ", Style::new().fg(Color::Yellow).bold()), Span::raw(a.clone())]));
        lines.push(Line::from(dim("y approves, n denies. Then y confirms it, and any other key cancels.")));
    }
    if let Some(q) = &t.question {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled("Waits for your answer:", Style::new().fg(Color::Yellow).bold())));
        lines.extend(q.lines().map(|l| Line::from(format!("  {l}"))));
        if t.recommended().is_some() {
            lines.push(Line::from(dim(
                "If this question crosses a hard line, another option than the recommended one needs an answer that starts with \"override:\" and gives your reason.",
            )));
        }
    }
    // A worker that stops without its own question asks with its summary: then it shows once.
    let asked = t.question.as_deref().is_some_and(|q| q.trim().starts_with(t.summary.trim()));
    if !t.summary.is_empty() && !asked {
        lines.push(Line::default());
        lines.push(Line::from(vec![label("summary"), Span::raw(t.summary.clone())]));
    }
    if !t.brief.is_empty() {
        lines.push(Line::default());
        lines.extend(t.brief.lines().map(|l| Line::from(dim(l.to_string()))));
    }
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    // Scrolling stops when the last row reaches the bottom of the box.
    let rows = text.line_count(inner.width).min(u16::MAX.into()) as u16;
    let max = rows.saturating_sub(inner.height);
    v.scroll_max.set(max);
    let scroll = v.scroll.min(max);
    if max > 0 {
        let last = (scroll + inner.height).min(rows);
        let more = format!(" lines {}–{last} of {rows} · J/K scroll ", scroll + 1);
        let at = Rect { x: area.x + area.width.saturating_sub(more.chars().count() as u16 + 2), y: area.y + area.height - 1, width: more.chars().count() as u16, height: 1 };
        f.render_widget(Paragraph::new(Line::from(dim(more))), at);
    }
    f.render_widget(text.scroll((scroll, 0)), inner);
}

fn draw_input(f: &mut Frame, area: Rect, input: &crate::build_view::Input) {
    let b = block(&input.kind.label(), true);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let chars = &input.text.chars;
    let cursor = input.text.cursor;
    // Scroll so that the cursor stays in view.
    let w = inner.width.saturating_sub(2) as usize;
    let start = (cursor + 1).saturating_sub(w);
    let before: String = chars[start..cursor].iter().collect();
    let at: String = chars.get(cursor).map(|c| c.to_string()).unwrap_or_else(|| " ".into());
    let after: String = chars.iter().skip(cursor + 1).take(w.saturating_sub(cursor - start + 1)).collect();
    let line = Line::from(vec![Span::raw(format!(" {before}")), Span::styled(at, Style::new().add_modifier(Modifier::REVERSED)), Span::raw(after)]);
    f.render_widget(Paragraph::new(line), inner);
}

/// A command's reply over the panes, scrolled, with its buttons as numbered choices.
fn draw_reply(f: &mut Frame, area: Rect, r: &crate::build_view::ReplyBox) {
    f.render_widget(Clear, area);
    let b = block(&cut(&r.line, area.width.saturating_sub(6) as usize), true).padding(ratatui::widgets::Padding::horizontal(1));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let style = if r.failed { Style::new().fg(Color::Red) } else { Style::new() };
    let choices: Vec<Line> = r.buttons.iter().enumerate().map(|(i, (label, _))| Line::from(vec![Span::styled(format!("{} ", i + 1), Style::new().fg(ACCENT).bold()), Span::raw(label.clone())])).collect();
    let [text_area, choice_area] = Layout::vertical([Constraint::Min(1), Constraint::Length(choices.len() as u16)]).areas(inner);
    r.width.set(text_area.width);
    f.render_widget(r.paragraph().style(style).scroll((r.scroll.min(r.last_row()), 0)), text_area);
    f.render_widget(Paragraph::new(choices), choice_area);
}

/// The command line: the current product, then the text with the cursor.
fn draw_line(f: &mut Frame, area: Rect, v: &BuildView) {
    let b = block("Command · /help lists them", true);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let (shown, col) = v.line.view_with(&format!(" {}", v.prompt()), inner.width as usize);
    let chars: Vec<char> = shown.chars().collect();
    let before: String = chars[..col.min(chars.len())].iter().collect();
    let at: String = chars.get(col).map(|c| c.to_string()).unwrap_or_else(|| " ".into());
    let after: String = chars.iter().skip(col + 1).collect();
    let line = Line::from(vec![Span::raw(before), Span::styled(at, Style::new().add_modifier(Modifier::REVERSED)), Span::raw(after)]);
    f.render_widget(Paragraph::new(line), inner);
}

fn draw_status(f: &mut Frame, area: Rect, v: &BuildView) {
    let mut lines = Vec::new();
    lines.push(match v.status() {
        Some((t, true)) => Line::from(Span::styled(format!(" {t}"), Style::new().fg(Color::Red))),
        Some((t, false)) => Line::from(Span::styled(format!(" {t}"), Style::new().fg(ACCENT))),
        None if !v.checks => Line::from(dim(" This computer can't ask for Touch ID, so approvals are refused here. Answers are sent and recorded in the actions log.")),
        None => Line::default(),
    });
    for l in v.snap.limits.lines() {
        lines.push(Line::from(dim(format!(" {l}"))));
    }
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_keeps_the_selection_in_view() {
        assert_eq!(window(10, 0, 4), 0..4);
        assert_eq!(window(10, 5, 4), 2..6);
        assert_eq!(window(3, 2, 4), 0..3);
        assert_eq!(window(0, 0, 4), 0..0);
    }
}
