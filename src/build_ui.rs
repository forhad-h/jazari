//! Draws the Build view: Needs you, the products, the selected product's tasks or a task's
//! details, the reply box, the input box or the command line, and the status lines. The footer keys come from `BuildView::keys()`.

use crate::build_view::{BuildView, Pane, SupervisorState};
use crate::jazari::connections::{Connections, Health, Tone};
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
/// The most rows "From sessions" takes below its heading.
const SESSION_ROWS: usize = 4;
/// The Build view shows one row per connection from this height, and one summary row below it.
const CONN_ROWS_MIN_HEIGHT: u16 = 22;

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

#[cfg(test)]
pub fn draw(f: &mut Frame, area: Rect, v: &BuildView) {
    draw_with(f, area, v, &[]);
}

/// [`draw`] with what jazari will do for each session that stopped at the usage limit, after the
/// reset ([`resume_lines`]).
pub fn draw_with(f: &mut Frame, area: Rect, v: &BuildView, resumes: &[String]) {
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
    let sessions_h = if first.is_some() { 0 } else { session_rows(v).len().min(SESSION_ROWS) as u16 + u16::from(shows_sessions(v)) };
    let now_h = if first.is_some() { 0 } else { 1 };
    let input_h = if v.input.is_some() || v.line_open { 3 } else { 0 };
    // One row per connection with its mark, or one row for all when the screen is short.
    let conn_h = match (&v.conn, inner.height) {
        (None, _) => 0,
        (Some(c), h) if h >= CONN_ROWS_MIN_HEIGHT => c.rows().len() as u16,
        _ => 1,
    };
    let [now_area, conn_area, needs_area, sessions_area, panes, input_area, status_area] = Layout::vertical([
        Constraint::Length(now_h),
        Constraint::Length(conn_h),
        Constraint::Length(needs_h),
        Constraint::Length(sessions_h),
        Constraint::Min(3),
        Constraint::Length(input_h),
        // One line per Claude token when there are several (token wiring), then the plans for
        // after the usage reset.
        Constraint::Length(1 + limit_rows(&v.snap.limits, inner.width as usize).len() as u16 + resumes.len().min(MAX_RESUMES) as u16),
    ])
    .areas(inner);

    if let Some(c) = &v.conn {
        draw_connections(f, conn_area, c);
    }
    if let Some(text) = first {
        f.render_widget(Paragraph::new(Line::from(dim(format!(" {text}")))).wrap(Wrap { trim: false }), panes);
    } else {
        draw_now(f, now_area, v);
        draw_needs(f, needs_area, v, &needs);
        draw_sessions(f, sessions_area, v);
        let [left, right] = Layout::horizontal([Constraint::Percentage(30), Constraint::Percentage(70)]).areas(panes);
        draw_products(f, left, v);
        match v.task().filter(|_| v.details) {
            Some(t) => draw_details(f, right, t, v),
            None => draw_tasks(f, right, v),
        }
    }
    if let Some(r) = &v.reply {
        draw_reply(f, panes, r, &crate::keys::ranked(v.keys()));
    }
    if v.conn_open {
        // Over Needs you and the panes, so that the three rows above it stay in view.
        let over = Rect { y: needs_area.y, height: panes.bottom().saturating_sub(needs_area.y), ..panes };
        draw_connections_box(f, over, v);
    }
    if v.line_open {
        draw_line(f, input_area, v);
    } else if let Some(input) = &v.input {
        draw_input(f, input_area, input);
    }
    draw_status(f, status_area, v, resumes);
}

/// The most rows the limits text takes in the status area.
const MAX_LIMIT_ROWS: usize = 5;

/// The limits text as rows that fit `width` columns, each with its leading space. A row breaks
/// between the " · " parts first; a part that is still too wide breaks at spaces. Rows after the
/// first of a line are indented. Past `MAX_LIMIT_ROWS` the last row ends with "…".
fn limit_rows(text: &str, width: usize) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut rows: Vec<String> = Vec::new();
        let mut cur = String::new();
        for part in line.split(" · ") {
            if !cur.is_empty() && cur.chars().count() + 3 + part.chars().count() <= width {
                cur.push_str(" · ");
                cur.push_str(part);
                continue;
            }
            if !cur.is_empty() {
                rows.push(std::mem::take(&mut cur));
            }
            cur = if rows.is_empty() { " ".into() } else { "   ".into() };
            for word in part.split(' ') {
                let filled = !cur.trim().is_empty();
                if filled && cur.chars().count() + 1 + word.chars().count() > width {
                    rows.push(std::mem::replace(&mut cur, "   ".into()));
                } else if filled {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
        }
        if !cur.is_empty() {
            rows.push(cur);
        }
        all.extend(rows);
    }
    if all.is_empty() {
        all.push(String::new());
    }
    if all.len() > MAX_LIMIT_ROWS {
        all.truncate(MAX_LIMIT_ROWS);
        let last = all.last_mut().unwrap();
        *last = last.chars().take(width.saturating_sub(1)).collect::<String>().trim_end().to_string();
        last.push('…');
    }
    all
}

/// The most plans for after the usage reset that the status area shows.
const MAX_RESUMES: usize = 3;

/// One line per session that waits for the usage reset with a plan: "After the reset, jazari
/// continues api at 2:10pm". `C` on the session in the session list cancels it.
/// None while "Resume after the reset" is off (`on`).
pub fn resume_lines<'a>(sessions: impl Iterator<Item = &'a crate::model::Session>, on: bool) -> Vec<String> {
    let mut plans: Vec<(f64, String)> = sessions.filter_map(|s| crate::after_reset::shown(s, on).map(|p| (p.stop.resets_at, p.describe(&s.project())))).collect();
    plans.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    plans.into_iter().map(|(_, text)| format!("After the reset, jazari {text}")).collect()
}

fn health_style(h: Health) -> Style {
    Style::new().fg(match h {
        Health::Ok => Color::Green,
        Health::Missing => Color::Red,
        Health::Check => Color::Yellow,
    })
}

fn tone_style(t: Tone) -> Style {
    match t {
        Tone::Head => Style::new().fg(ACCENT).bold(),
        Tone::Plain => Style::new(),
        Tone::Dim => Style::new().fg(MUTED),
        Tone::Ok => Style::new().fg(Color::Green),
        Tone::Warn => Style::new().fg(Color::Yellow),
        Tone::Bad => Style::new().fg(Color::Red),
    }
}

/// What jazari is connected to: one row each for the Claude Code account, Telegram, the
/// background supervisor and Docker, marked required or optional and OK or missing. On a short
/// screen, one row with all the marks.
fn draw_connections(f: &mut Frame, area: Rect, c: &Connections) {
    let width = area.width as usize;
    let rows = c.rows();
    if (area.height as usize) < rows.len() {
        let mut spans = vec![Span::styled(" Connections ", Style::new().fg(ACCENT).bold())];
        for r in &rows {
            spans.push(Span::raw(format!("{} ", r.name)));
            spans.push(Span::styled(format!("{}  ", r.health.word()), health_style(r.health)));
        }
        spans.push(dim("L details"));
        f.render_widget(Paragraph::new(Line::from(spans)), area);
        return;
    }
    let lines: Vec<Line> = rows
        .iter()
        .map(|r| {
            let lead = format!(" {:<11} {:<9}", r.name, r.need.word());
            let word = format!("{:<8}", r.health.word());
            let room = width.saturating_sub(lead.chars().count() + word.chars().count() + 1);
            let text = cut(&r.compact(room), room);
            let text_style = if r.health == Health::Ok { Style::new() } else { Style::new().fg(MUTED) };
            Line::from(vec![dim(lead), Span::styled(word, health_style(r.health).bold()), Span::styled(text, text_style)])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
}

/// The connections box (`L`) over the panes: the same facts in full, with the exact fix.
fn draw_connections_box(f: &mut Frame, area: Rect, v: &BuildView) {
    f.render_widget(Clear, area);
    let b = block("Connections · what jazari is connected to", true).padding(ratatui::widgets::Padding::horizontal(1));
    let inner = b.inner(area);
    let keys = crate::keys::ranked(v.keys());
    let Some(c) = &v.conn else {
        f.render_widget(b.title_bottom(crate::ui::window_keys(&keys, area.width)), area);
        f.render_widget(Paragraph::new(Line::from(dim("Reading the secret store and the service manager…"))), inner);
        return;
    };
    let lines: Vec<Line> = c.lines().into_iter().map(|l| Line::from(Span::styled(l.text, tone_style(l.tone)))).collect();
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = text.line_count(inner.width).min(u16::MAX.into()) as u16;
    let max = rows.saturating_sub(inner.height);
    v.conn_scroll_max.set(max);
    let scroll = v.conn_scroll.min(max);
    // The place in the text sits at the right end of the bottom border; the keys take the rest.
    let more = if max > 0 { format!(" lines {}–{} of {rows} ", scroll + 1, (scroll + inner.height).min(rows)) } else { String::new() };
    let more_w = more.chars().count() as u16;
    f.render_widget(b.title_bottom(crate::ui::window_keys(&keys, area.width.saturating_sub(more_w))), area);
    if max > 0 {
        let at = Rect { x: area.x + area.width.saturating_sub(more_w + 2), y: area.y + area.height - 1, width: more_w, height: 1 };
        f.render_widget(Paragraph::new(Line::from(dim(more))), at);
    }
    f.render_widget(text.scroll((scroll, 0)), inner);
    crate::ui::scrollbar(f, area, rows.into(), scroll.into(), inner.height.into());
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

/// Whether "From sessions" shows: a request waits, a thread is halted, Telegram confirmed something
/// in the last 24 hours, or away mode or the lock is on.
fn shows_sessions(v: &BuildView) -> bool {
    let s = &v.snap.sessions;
    !s.is_empty() || s.phone.as_ref().is_some_and(|p| p.away_until.is_some() || p.locked.is_some())
}

/// The rows of "From sessions": the requests that wait (selectable, first), the halted threads, and
/// what Telegram confirmed. Each row is its text and, for a request, its index in `waiting`.
fn session_rows(v: &BuildView) -> Vec<(Option<usize>, String)> {
    let s = &v.snap.sessions;
    let mut rows: Vec<(Option<usize>, String)> = s
        .waiting
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let who = m.peer.as_deref().map(|p| format!("session {}", crate::jazari::ledger::short(p))).unwrap_or_default();
            let until = m.expires.map(|e| format!(" · until {}", clock(e))).unwrap_or_default();
            (Some(i), format!("M{:<5} {who} asks: {}{until}", m.id, m.text.replace('\n', " ")))
        })
        .collect();
    rows.extend(s.halted.iter().map(|(thread, why, until)| (None, format!("{thread} halted until {}: {why}", clock(*until)))));
    rows.extend(s.telegram.iter().map(|m| (None, format!("{} confirmed in Telegram: {}", clock(m.updated), m.text.replace('\n', " ")))));
    rows
}

fn clock(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

/// "From sessions": the high-risk requests from founder sessions that wait for the founder (`y`
/// confirms, `n` refuses), the halted threads, what Telegram confirmed, and away mode or the lock.
fn draw_sessions(f: &mut Frame, area: Rect, v: &BuildView) {
    if area.height == 0 {
        return;
    }
    let s = &v.snap.sessions;
    let focused = v.focus == Pane::Sessions;
    let head = Style::new().fg(if s.waiting.is_empty() { MUTED } else { Color::Yellow }).bold();
    let mut title = vec![Span::styled(format!(" From sessions ({})", s.waiting.len()), if focused { head.fg(ACCENT) } else { head })];
    if let Some(p) = &s.phone {
        if p.locked.is_some() {
            title.push(Span::styled(" · Telegram control locked", Style::new().fg(Color::Red).bold()));
        } else if let Some(until) = p.away_until {
            title.push(Span::styled(format!(" · away mode until {}", clock(until)), Style::new().fg(Color::Yellow)));
        }
    }
    let mut lines = vec![Line::from(title)];
    let width = area.width as usize;
    let rows = session_rows(v);
    // The selected request stays in view; the other rows follow it.
    for (i, text) in rows.iter().skip((v.sel_sessions + 1).saturating_sub(SESSION_ROWS)).take(SESSION_ROWS) {
        let selected = focused && *i == Some(v.sel_sessions);
        let line = Line::from(if i.is_some() { Span::raw(format!("   {}", cut(text, width.saturating_sub(4)))) } else { dim(format!("   {}", cut(text, width.saturating_sub(4)))) });
        lines.push(if selected { line.style(HIGHLIGHT) } else { line });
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
    draw_details_with(f, area, t, v, v.more);
}

/// The task's details. With `more`, they also show the full question, the summary and the brief.
fn draw_details_with(f: &mut Frame, area: Rect, t: &TaskRow, v: &BuildView, more: bool) {
    let b = block(&format!("#{} · {}", t.id, t.product), true).padding(ratatui::widgets::Padding::horizontal(1));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let label = |k: &str| Span::styled(format!("{k:<10}"), Style::new().fg(MUTED));
    let mut lines = vec![
        Line::from(Span::raw(t.title.clone()).bold()),
        Line::from(vec![label("status"), Span::styled(t.status.clone(), status_style(&t.status)), dim(format!(" · {}", t.role))]),
    ];
    let step = crate::build_view::task_step(t, crate::now());
    // Why the task stopped, then where it stands and how to go on. A question or an approval has
    // its own lines further down, so the summary leaves out what they show.
    let why = crate::why::of_task(t, &v.snap.limits);
    match &why {
        Some(w) => {
            lines.push(Line::default());
            lines.extend(w.lines(crate::why::Parts { stands: !t.waits(), waiting: false }));
            lines.push(Line::default());
        }
        None if !step.is_empty() && !t.waits() => lines.push(Line::from(vec![label(if t.status == "running" { "now" } else { "reason" }), Span::raw(step)])),
        None => {}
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
    let ask = Style::new().fg(Color::Yellow).bold();
    // What the short view leaves out: the full question text, the summary and the brief.
    let (mut hidden, mut cut_question) = (false, false);
    if let Some(a) = &t.approval {
        let shown = crate::jazari::asks::approval(a, &t.summary);
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(shown.decision, ask)));
        if !shown.why.is_empty() {
            lines.push(Line::from(vec![label("why"), Span::raw(shown.why)]));
        }
        lines.push(Line::from(shown.effect));
        lines.push(Line::from(dim("y approves, n denies. Then y confirms it, and any other key cancels.")));
        hidden |= !t.summary.is_empty();
    }
    if let Some(q) = &t.question {
        let shown = crate::jazari::asks::parse(q);
        lines.push(Line::default());
        // An older question can hold a whole log in its first lines: the short view cuts it.
        let decision = crate::hook::truncate(&shown.decision, 240);
        cut_question = decision != shown.decision;
        lines.push(Line::from(Span::styled(decision, ask)));
        if let Some(why) = &shown.why {
            lines.push(Line::from(vec![label("why"), Span::raw(why.clone())]));
        }
        if !shown.failed.is_empty() {
            lines.push(Line::from(Span::styled("What failed:", Style::new().bold())));
            lines.extend(shown.failed.iter().map(|l| Line::from(format!("  - {l}"))));
        }
        for (i, (name, effect)) in shown.options.iter().enumerate() {
            let mut spans = vec![Span::styled(format!("{}. ", i + 1), Style::new().fg(ACCENT).bold()), Span::raw(name.clone())];
            if shown.recommended.as_deref() == Some(name.as_str()) {
                spans.push(Span::styled(" (recommended)", Style::new().fg(Color::Green)));
            }
            if !effect.is_empty() {
                spans.push(dim(format!(": {effect}")));
            }
            lines.push(Line::from(spans));
        }
        let pick = match shown.options.len() {
            0 => String::new(),
            1 => "1 picks it · ".to_string(),
            n => format!("1-{} pick an option · ", n.min(4)),
        };
        lines.push(Line::from(dim(format!("Keys: {pick}a types your own answer · /cancel {} closes the task", t.id))));
        hidden |= cut_question;
        if more && t.recommended().is_some() {
            lines.push(Line::from(dim(
                "If this question crosses a hard line, another option than the recommended one needs an answer that starts with \"override:\" and gives your reason.",
            )));
        }
    }
    // A worker that stops without its own question asks with its summary: then it shows once.
    let asked = t.question.as_deref().is_some_and(|q| q.trim().starts_with(t.summary.trim()));
    hidden |= !t.brief.is_empty() || (!t.summary.is_empty() && !asked);
    if more {
        if let Some(q) = t.question.as_deref().filter(|_| cut_question) {
            lines.push(Line::default());
            lines.push(Line::from(label("question")));
            lines.extend(q.lines().map(|l| Line::from(dim(format!("  {l}")))));
        }
        if !t.summary.is_empty() && !asked {
            lines.push(Line::default());
            lines.push(Line::from(vec![label("summary"), Span::raw(t.summary.clone())]));
        }
        if !t.brief.is_empty() {
            lines.push(Line::default());
            lines.extend(t.brief.lines().map(|l| Line::from(dim(l.to_string()))));
        }
        lines.push(Line::default());
        lines.push(Line::from(dim("→ hides the full text")));
    } else if hidden {
        lines.push(Line::from(dim("→ shows the full log, summary and brief")));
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
fn draw_reply(f: &mut Frame, area: Rect, r: &crate::build_view::ReplyBox, keys: &[crate::keys::Key]) {
    f.render_widget(Clear, area);
    let b = block(&cut(&r.line, area.width.saturating_sub(6) as usize), true)
        .padding(ratatui::widgets::Padding::horizontal(1))
        .title_bottom(crate::ui::window_keys(keys, area.width));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let style = if r.failed { Style::new().fg(Color::Red) } else { Style::new() };
    let choices: Vec<Line> = crate::jazari::shell::choices(&r.buttons).into_iter().enumerate().map(|(i, (label, _))| Line::from(vec![Span::styled(format!("{} ", i + 1), Style::new().fg(ACCENT).bold()), Span::raw(label.clone())])).collect();
    let [text_area, choice_area] = Layout::vertical([Constraint::Min(1), Constraint::Length(choices.len() as u16)]).areas(inner);
    r.width.set(text_area.width);
    let top = r.scroll.min(r.last_row());
    let total = r.paragraph().line_count(text_area.width);
    f.render_widget(r.paragraph().style(style).scroll((top, 0)), text_area);
    crate::ui::scrollbar_beside(f, text_area, total, top.into(), text_area.height.into());
    f.render_widget(Paragraph::new(choices), choice_area);
}

/// The command line: the current product, then the text with the cursor. Opened with `:`, it
/// asks for a request in plain English, with examples while it is empty.
fn draw_line(f: &mut Frame, area: Rect, v: &BuildView) {
    let title = if v.line_plain { "Ask jazari · say what you want done · enter sends · esc closes" } else { "Command · /help lists them" };
    let b = block(title, true);
    let inner = b.inner(area);
    f.render_widget(b, area);
    if v.line_plain && v.line.line().is_empty() {
        let hint = "start a new product · add my project at ~/code/shop · free some disk space · retry task 12";
        let line = Line::from(vec![Span::raw(format!(" {}", v.prompt())), Span::styled(" ", Style::new().add_modifier(Modifier::REVERSED)), dim(format!(" {hint}"))]);
        f.render_widget(Paragraph::new(line), inner);
        return;
    }
    let (shown, col) = v.line.view_with(&format!(" {}", v.prompt()), inner.width as usize);
    let chars: Vec<char> = shown.chars().collect();
    let before: String = chars[..col.min(chars.len())].iter().collect();
    let at: String = chars.get(col).map(|c| c.to_string()).unwrap_or_else(|| " ".into());
    let after: String = chars.iter().skip(col + 1).collect();
    let line = Line::from(vec![Span::raw(before), Span::styled(at, Style::new().add_modifier(Modifier::REVERSED)), Span::raw(after)]);
    f.render_widget(Paragraph::new(line), inner);
}

fn draw_status(f: &mut Frame, area: Rect, v: &BuildView, resumes: &[String]) {
    let mut lines = Vec::new();
    lines.push(match v.status() {
        Some((t, true)) => Line::from(Span::styled(format!(" {t}"), Style::new().fg(Color::Red))),
        Some((t, false)) => Line::from(Span::styled(format!(" {t}"), Style::new().fg(ACCENT))),
        None if !v.checks => Line::from(dim(" This computer can't ask for Touch ID, so approvals are refused here. Answers are sent and recorded in the actions log.")),
        None => Line::default(),
    });
    for l in limit_rows(&v.snap.limits, area.width as usize) {
        lines.push(Line::from(dim(l)));
    }
    for l in resumes.iter().take(MAX_RESUMES) {
        lines.push(Line::from(Span::styled(format!(" {}", cut(l, (area.width as usize).saturating_sub(2))), Style::new().fg(Color::Yellow))));
    }
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(v: &BuildView, w: u16, h: u16) -> String {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, f.area(), v)).unwrap();
        let b = t.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_long_limits_line_wraps_so_the_wait_reason_is_readable() {
        let reason = "#216 paused: Opus needed, but only Sonnet is allowed on this account until the 7-day window resets tomorrow morning";
        let limits = format!("5-hour 28% used · 7-day 37% used · jazari tokens 5h 2M of 2M, 7d 6.7M of 15M · jazari would wait: {reason}");
        for (w, h) in [(182u16, 37u16), (110, 33)] {
            let mut v = BuildView::for_render();
            v.snap.limits = limits.clone();
            let screen = render(&v, w, h);
            assert!(screen.contains("tomorrow morning"), "{w}x{h}\n{screen}");
            assert!(screen.contains("jazari would wait: #216"), "{w}x{h}\n{screen}");
        }
        // Text past the maximum ends with an ellipsis and keeps the panes.
        let mut v = BuildView::for_render();
        v.snap.limits = format!("{limits} {}", "word ".repeat(200));
        assert_eq!(limit_rows(&v.snap.limits, 60).len(), MAX_LIMIT_ROWS);
        assert!(limit_rows(&v.snap.limits, 60).last().unwrap().ends_with('…'));
        assert!(render(&v, 110, 33).contains('…'));
    }

    #[test]
    fn the_connections_show_as_marked_rows_and_in_a_box() {
        for (w, h) in [(182, 37), (110, 33)] {
            let mut v = BuildView::for_render();
            v.conn = Some(crate::jazari::connections::sample(false));
            let screen = render(&v, w, h);
            assert!(screen.contains("Claude Code required Missing") && screen.contains("claude setup-token"), "{w}x{h}\n{screen}");
            assert!(screen.contains("Telegram    optional Missing") && screen.contains("Background  required Missing"), "{w}x{h}\n{screen}");
            assert!(screen.contains("Docker      required Missing") && screen.contains("Install Docker"), "{w}x{h}\n{screen}");
            v.conn = Some(crate::jazari::connections::sample(true));
            let screen = render(&v, w, h);
            assert!(screen.contains("Claude Code required OK") && screen.contains("next task: work (max20)"), "{w}x{h}\n{screen}");
            assert!(screen.contains("Background  required OK") && screen.contains("systemd user unit"), "{w}x{h}\n{screen}");
            v.conn_open = true;
            let screen = render(&v, w, h);
            assert!(screen.contains("Connections · what jazari is connected to") && screen.contains("Claude Code accounts · required · OK"), "{w}x{h}\n{screen}");
            assert!(screen.contains("Claude Code required OK"), "the rows stay above the box");
        }
        // A short screen has one row with all the marks.
        let mut v = BuildView::for_render();
        v.conn = Some(crate::jazari::connections::sample(true));
        let screen = render(&v, 110, 18);
        assert!(screen.contains("Connections Claude Code OK  Telegram OK  Background OK  Docker OK"), "{screen}");
    }

    const TAP_LOG: &str = "TAP version 13\n# Subtest: the gate passes with bash -c from the repo root\nok 8 - the gate passes with bash -c from the repo root\n  ---\n  duration_ms: 82.462\n  ...\nnot ok 9 - the k6 download host is allowed in team/EGRESS\n  ---\n  duration_ms: 3.1\n  error: 'dl.k6.io is not in team/EGRESS'\n  ...\n";

    fn failing_task(more_log: usize) -> TaskRow {
        let findings = format!("The harness ran `team/checks.sh` on your branch and it failed:\n```\nexit code 1\n{TAP_LOG}{}```\nMake it pass.", "ok 1 - passing test\n  duration_ms: 1.0\n".repeat(more_log));
        let q = crate::jazari::asks::fix_question(119, 4, &findings, &["dl.k6.io".to_string()]).stored();
        TaskRow {
            id: 119,
            product: "load-test-kit".into(),
            role: "platform-engineer".into(),
            title: "Fix: Allow the GitHub hosts for the pinned k6 download in team/EGRESS".into(),
            status: "blocked".into(),
            summary: "The worker changed team/EGRESS.".into(),
            brief: format!("{findings}\n\nThe original spec:\nPin k6."),
            branch: Some("jazari/task-96".into()),
            question: Some(q),
            approval: None,
            answered_by: None,
            answered: None,
            updated: 0.0,
            kind: "work".into(),
            round: 4,
            attempts: 0,
            model_why: None,
        }
    }

    fn render_details(t: &TaskRow, more: bool, w: u16, h: u16) -> String {
        let mut v = BuildView::for_render();
        v.snap.tasks = vec![t.clone()];
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw_details_with(f, f.area(), t, &v, more)).unwrap();
        let b = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_question_shows_the_decision_the_reason_what_failed_and_numbered_choices_and_hides_the_rest() {
        let t = failing_task(30);
        for (w, h) in [(182, 37), (110, 33)] {
            let screen = render_details(&t, false, w, h);
            for needle in [
                "Task #119 keeps failing its checks (4 tries). How should the team go on?",
                "why       The team cannot fix it alone: the proxy refused `dl.k6.io`",
                "What failed:",
                "- not ok 9 - the k6 download host is allowed in team/EGRESS",
                "- `team/checks.sh` exited with code 1",
                "1. Allow `dl.k6.io` (recommended)",
                "2. Try again",
                "Keys: 1-2 pick an option · a types your own answer · /cancel 119 closes the task",
                "→ shows the full log, summary and brief",
            ] {
                assert!(screen.contains(needle), "{w}x{h}: {needle}\n{screen}");
            }
            assert!(!screen.contains("duration_ms") && !screen.contains("```") && !screen.contains("The original spec") && !screen.contains("The worker changed"), "{w}x{h}\n{screen}");
        }
    }

    #[test]
    fn a_task_that_stopped_says_why_where_it_stands_and_how_to_go_on() {
        let base = TaskRow { question: None, approval: None, branch: None, ..failing_task(0) };
        let done = TaskRow { status: "done".into(), summary: "Added gift cards.\nThe checks pass.".into(), ..base.clone() };
        let failed = TaskRow { status: "failed".into(), attempts: 3, summary: "not ok 3 - the gate passes\nexit code 1".into(), ..base.clone() };
        let paused = TaskRow { status: "queued".into(), model_why: Some("paused: Opus needed, 5h window resets in 1h 20m".into()), ..base.clone() };
        let asked = failing_task(0);
        for (w, h) in [(182, 37), (110, 33)] {
            for (t, needles) in [
                (&done, vec!["Why it stopped  The task is done.", "Where the work stands", "Added gift cards.", "The checks pass."]),
                (&failed, vec!["The task failed after 3 tries: not ok 3 - the gate passes", "To go on  jazari build retry 119"]),
                (&paused, vec!["The task is paused: Opus needed, 5h window resets in 1h 20m.", "jazari starts it by itself"]),
                (&asked, vec!["Why it stopped  The task waits for your answer.", "To go on  jazari build answer 119", "1. Allow `dl.k6.io` (recommended)"]),
            ] {
                let screen = render_details(t, false, w, h);
                for needle in needles {
                    assert!(screen.contains(needle), "{w}x{h}: {needle}\n{screen}");
                }
            }
        }
    }

    #[test]
    fn the_full_text_shows_when_asked() {
        let t = failing_task(3);
        let screen = render_details(&t, true, 110, 80);
        assert!(screen.contains("duration_ms") && screen.contains("The original spec") && screen.contains("The worker changed team/EGRESS."), "{screen}");
        assert!(screen.contains("→ hides the full text") && !screen.contains("shows the full"), "{screen}");
    }

    #[test]
    fn an_approval_says_what_happens_and_why_before_the_keys() {
        let mut t = failing_task(0);
        (t.question, t.approval, t.summary) = (None, Some("deploy: v1 to fly.io".into()), "The build passed and the release is tagged.".into());
        let screen = render_details(&t, false, 110, 33);
        for needle in ["The team wants to deploy: v1 to fly.io. Approve it?", "why       The build passed and the release is tagged.", "If you approve (y), the team goes on and does it.", "y approves, n denies."] {
            assert!(screen.contains(needle), "{needle}\n{screen}");
        }
    }

    #[test]
    fn a_short_old_question_still_shows_and_a_task_with_nothing_more_has_no_hint() {
        let mut t = failing_task(0);
        (t.question, t.summary, t.brief) = (Some("Which name?".into()), String::new(), String::new());
        let screen = render_details(&t, false, 110, 33);
        assert!(screen.contains("Which name?") && screen.contains("Keys: a types your own answer"), "{screen}");
        assert!(!screen.contains("shows the full"), "{screen}");
    }

    #[test]
    fn the_window_keeps_the_selection_in_view() {
        assert_eq!(window(10, 0, 4), 0..4);
        assert_eq!(window(10, 5, 4), 2..6);
        assert_eq!(window(3, 2, 4), 0..3);
        assert_eq!(window(0, 0, 4), 0..0);
    }

    #[test]
    fn the_connections_box_and_the_reply_box_show_their_keys_on_their_bottom_border() {
        for (w, h) in [(182, 37), (110, 33)] {
            let mut v = BuildView::for_render();
            v.conn = Some(crate::jazari::connections::sample(true));
            v.conn_open = true;
            let screen = render(&v, w, h);
            let border = |needle: &str| screen.lines().any(|r| r.contains('╰') && r.contains(needle));
            for needle in ["↑↓ J/K scroll", "r read again", "S supervisor", "L/q/esc close"] {
                assert!(border(needle), "{w}x{h}: {needle}\n{screen}");
            }
            // The place in the text keeps its end of the border, and the close key still shows.
            v.conn_scroll = 1;
            let screen = render(&v, w, 24);
            assert!(screen.lines().any(|r| r.contains('╰') && r.contains("L/q/esc close") && r.contains(" of ")), "{w}x24\n{screen}");

            let mut v = BuildView::for_render();
            v.reply = Some(crate::build_view::ReplyBox {
                line: "/products".into(),
                text: "shop\nblog".into(),
                buttons: vec![("Open".into(), "/open shop".into())],
                failed: false,
                scroll: 0,
                width: Default::default(),
            });
            let screen = render(&v, w, h);
            let border = |needle: &str| screen.lines().any(|r| r.contains('╰') && r.contains(needle));
            assert!(border("1-9 choose") && border("q/esc close"), "{w}x{h}\n{screen}");
        }
    }
}
