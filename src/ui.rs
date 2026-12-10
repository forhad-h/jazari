use crate::app::{App, FooterNote, HistoryFilter, View};
use crate::update::Notice;
use crate::usage::{Pane, Usage};
use crate::model::{ContextInfo, DAY_FMT, EventKind, Group, Level, fmt_tokens, MAIN_AGENT, MessageState, Session, SortKey, Status, Team, TeamTask, TimelineEntry, TokenUsage, Via, role_name};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use crate::badges::{Badges, Level as BadgeLevel};
use crate::share_view::{Mark, Screen, ShareView};
use ratatui::symbols::Marker;
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, HighlightSpacing, Paragraph, Row, Scrollbar, ScrollbarOrientation, ScrollbarState, Sparkline, Table,
    TableState, Wrap,
};

const SPINNER: [&str; 4] = ["◐", "◓", "◑", "◒"];
const ACCENT: Color = Color::Cyan;
/// Secondary text (hints, units, details): a fixed mid gray, lighter than the terminal's own
/// dark gray, which many themes draw too faint to read. It stays above 4.5:1 on the background and
/// on the selected row, even on a warm "reading mode" display.
const MUTED: Color = Color::Indexed(247);
/// Panel borders: darker than text, so the frame recedes behind what it holds.
const FRAME: Style = Style::new().fg(Color::Indexed(240));
/// Titles draw over the border, so they set their own color instead of taking the frame's.
const TITLE: Style = Style::new().fg(Color::Reset);

const HIGHLIGHT: Style = Style::new().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD);
/// Marks the selected row at the left edge. The row's background alone is too close to many
/// terminal backgrounds to see, and a brighter one would push [`MUTED`] text below 4.5:1.
const SELECTED_MARK: &str = "▌";

/// A table with the dashboard's standard spacing and selection highlight. The mark's column is
/// always kept, so the columns do not move when the selection appears.
fn styled_table<'a>(rows: impl IntoIterator<Item = Row<'a>>, widths: &[Constraint], block: Block<'a>) -> Table<'a> {
    Table::new(rows, widths.to_vec())
        .column_spacing(1)
        .row_highlight_style(HIGHLIGHT)
        .highlight_symbol(Span::styled(SELECTED_MARK, Style::new().fg(ACCENT)))
        .highlight_spacing(HighlightSpacing::Always)
        .block(block)
}

fn right_cell(text: impl Into<String>) -> Cell<'static> {
    Cell::from(Line::from(text.into()).alignment(Alignment::Right))
}

fn via_span(via: Via) -> Span<'static> {
    match via {
        Via::Tool => dim("tool"),
        Via::Command => Span::styled("/cmd", Style::new().fg(ACCENT)),
    }
}

const RUN_WIDTHS: [Constraint; 9] = [
    Constraint::Length(3),
    Constraint::Length(12),
    Constraint::Length(18),
    Constraint::Fill(1),
    Constraint::Length(4),
    Constraint::Length(5),
    Constraint::Length(7),
    Constraint::Length(8),
    Constraint::Length(10),
];
const RUN_HEADER: [&str; 9] = ["  #", "TIME", "AGENT", "SKILL", "VIA", "TURNS", "OUT", "TOKENS", ""];

/// One row of a skill-run table (live history and the usage drill-down share the layout).
#[allow(clippy::too_many_arguments)]
fn run_row(i: usize, at: Option<&str>, agent: &str, skill: &str, via: Via, turns: u32, output: u64, total: u64, max: u64) -> Row<'static> {
    let agent_style = if agent == MAIN_AGENT { Style::new() } else { Style::new().fg(ACCENT) };
    Row::new(vec![
        Cell::from(dim(format!("{:>3}", i + 1))),
        Cell::from(Span::raw(fmt_local(at))),
        Cell::from(Span::styled(agent.to_string(), agent_style)),
        Cell::from(Span::styled(skill.to_string(), Style::new().fg(Color::Magenta).bold())),
        Cell::from(via_span(via)),
        right_cell(turns.to_string()),
        right_cell(fmt_tokens(output)),
        right_cell(format!("≈{}", fmt_tokens(total))),
        Cell::from(Span::styled(bar(weight(total as i64, max as i64), 10), Style::new().fg(Color::Magenta))),
    ])
}

fn runs_table(rows: Vec<Row<'static>>, block: Block<'static>) -> Table<'static> {
    styled_table(rows, &RUN_WIDTHS, block).header(Row::new(RUN_HEADER).style(Style::new().fg(MUTED)))
}

fn status_style(s: Status) -> (Style, &'static str) {
    match s {
        Status::Approve => (Style::new().fg(Color::Yellow).bold(), "APPROVE"),
        Status::Question => (Style::new().fg(Color::Magenta).bold(), "QUESTION"),
        Status::Error => (Style::new().fg(Color::Red).bold(), "ERROR"),
        Status::Active => (Style::new().fg(Color::Green), "ACTIVE"),
        Status::Idle => (Style::new().fg(Color::Blue), "IDLE"),
        Status::Ended => (Style::new().fg(MUTED), "ENDED"),
    }
}

fn status_glyph(s: Status, tick: u64) -> &'static str {
    match s {
        Status::Approve => "●",
        Status::Question => "?",
        Status::Error => "✗",
        Status::Active => SPINNER[(tick / 2 % 4) as usize],
        Status::Idle => "○",
        Status::Ended => "·",
    }
}

pub(crate) fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// Local wall-clock time for an ISO-8601 transcript timestamp.
fn fmt_local(iso: Option<&str>) -> String {
    let Some(t) = iso.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) else { return "—".into() };
    let t = t.with_timezone(&chrono::Local);
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M:%S").to_string()
    } else {
        t.format("%b %d %H:%M").to_string()
    }
}

/// How long ago an ISO-8601 transcript timestamp was, like `5m ago`.
pub(crate) fn ago(iso: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    Some(format!("{} ago", fmt_duration(crate::now() - t.timestamp_millis() as f64 / 1000.0)))
}

fn short_path(p: &str) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(&*h.to_string_lossy()).map(str::to_string)) {
        Some(rest) => format!("~{rest}"),
        None => p.to_string(),
    }
}

/// Green while there is room, yellow past 60%, red past 85%.
fn ratio_color(r: f64) -> Color {
    match Level::of(r) {
        Level::Critical => Color::Red,
        Level::Warn => Color::Yellow,
        Level::Ok => Color::Green,
    }
}

fn bar(ratio: f64, width: usize) -> String {
    let filled = ((ratio.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    "▰".repeat(filled) + &"▱".repeat(width - filled)
}

/// `▰▰▰▱▱▱ 42% · 412k left before auto-compact` with the whole gauge colored by fill.
fn context_spans(ctx: &ContextInfo, width: usize, long: bool) -> Vec<Span<'static>> {
    let r = ctx.used_ratio();
    let style = Style::new().fg(ratio_color(r));
    let approx = if ctx.estimated { "≈" } else { "" };
    let mut spans = vec![
        Span::styled(bar(r, width), style),
        Span::styled(format!(" {approx}{:.0}%", r * 100.0), style.bold()),
    ];
    if long {
        spans.push(Span::raw(format!("   {} left", fmt_tokens(ctx.left()))));
        spans.push(Span::styled(
            format!(" before auto-compact at {} · window {}", fmt_tokens(ctx.limit), fmt_tokens(ctx.window)),
            Style::new().fg(MUTED),
        ));
    }
    spans
}

/// The smallest terminal the dashboard draws in: 100 columns hold the session table beside the
/// System panel's longest line, and 24 rows hold the table, the selected session's details at
/// their tallest and the footer. Smaller than this, the dashboard asks for a larger window.
pub const MIN_COLS: u16 = 100;
pub const MIN_ROWS: u16 = 24;

/// Draws a scrollbar on the right border of `area`, a bordered box, between its corners, so it
/// takes no column from the text. `total` rows of content, `visible` of them shown, from row
/// `offset`. When everything fits, it draws nothing. Every scrolling view uses it, so they all
/// look the same: a dim track and a brighter thumb, with plain characters and no arrows.
pub fn scrollbar(f: &mut Frame, area: Rect, total: usize, offset: usize, visible: usize) {
    if area.width < 2 || area.height < 3 {
        return;
    }
    let track = Rect { x: area.x + area.width - 1, y: area.y + 1, width: 1, height: area.height - 2 };
    scrollbar_in(f, track, total, offset, visible);
}

/// [`scrollbar`] in the column just right of `inner`: a box's border, or the margin between the
/// text and the border. At the right edge of the screen, it takes the last column of `inner`.
pub fn scrollbar_beside(f: &mut Frame, inner: Rect, total: usize, offset: usize, visible: usize) {
    let x = inner.x + inner.width;
    let track = if x < f.area().x + f.area().width { Rect { x, width: 1, ..inner } } else { inner };
    scrollbar_in(f, track, total, offset, visible);
}

/// [`scrollbar`] in a column of its own: the last column of `area`, for a box with no border.
/// The caller leaves that column free of text.
pub fn scrollbar_in(f: &mut Frame, area: Rect, total: usize, offset: usize, visible: usize) {
    if total <= visible || area.width == 0 || area.height == 0 {
        return;
    }
    let track = Rect { x: area.x + area.width - 1, width: 1, ..area };
    // One position for each first row that can show, so the last position puts the thumb at the
    // bottom.
    let positions = total - visible + 1;
    let mut state = ScrollbarState::new(positions).position(offset.min(positions - 1)).viewport_content_length(visible);
    let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("│"))
        .thumb_symbol("█")
        .track_style(Style::new().fg(Color::Indexed(240)))
        .thumb_style(Style::new().fg(MUTED));
    f.render_stateful_widget(bar, track, &mut state);
}

pub fn too_small(area: Rect) -> bool {
    area.width < MIN_COLS || area.height < MIN_ROWS
}

/// The one thing drawn below the minimum size, centered and wrapped to the window.
fn draw_too_small(f: &mut Frame, area: Rect) {
    let lines = wrap_line(Line::from("Make the window larger".bold()), area.width as usize)
        .into_iter()
        .chain(wrap_line(Line::from(format!("jazari needs at least {MIN_COLS}×{MIN_ROWS} (now {}×{})", area.width, area.height)).fg(MUTED), area.width as usize))
        .collect::<Vec<_>>();
    let height = (lines.len() as u16).min(area.height);
    let [_, middle, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(height), Constraint::Fill(1)]).areas(area);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}

pub fn draw(f: &mut Frame, app: &App) {
    if too_small(f.area()) {
        draw_too_small(f, f.area());
        return;
    }
    // A frame round the whole dashboard. It turns amber while something waits for the user.
    let waiting = app.waiting();
    let frame = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(crate::attention::frame_color(waiting.count() > 0, app.attention, app.tick)));
    let inside = frame.inner(f.area());
    f.render_widget(frame, f.area());
    let [header, rest] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inside);
    // The sidebar on the left; everything else goes into the right pane.
    app.sidebar_drawn.set(crate::sidebar::shown(app.sidebar_open, f.area().width));
    let main = if crate::sidebar::shown(app.sidebar_open, f.area().width) {
        let [side, main] = Layout::horizontal([Constraint::Length(crate::sidebar::WIDTH), Constraint::Min(0)]).areas(rest);
        let visible = app.visible();
        let entries = crate::sidebar::entries(&visible);
        let current = app.current_entry();
        let view = crate::sidebar::View {
            entries: &entries,
            sessions: &visible,
            current: &current,
            build_waiting: waiting.build + waiting.teams,
            // jazari watch is the inbox of everything that waits.
            watch_waiting: waiting.count(),
            tick: app.tick,
            focused: app.sidebar_focus && app.at_base(),
        };
        crate::sidebar::draw(f, side, &view);
        main
    } else {
        rest
    };
    let listed = app.listed();
    let inbox = if app.watch_chat() && app.inbox_open { app.inbox() } else { Vec::new() };
    let note_height = if app.copy_note.is_some() { 4 } else { 0 };
    let status = status_row(app);
    // The input field under every window, and the reply strip over it.
    let bar = app.bar_shown();
    // The `/` menu opens over the field, in place of the reply strip.
    let menu = if bar { crate::input_bar::menu_height(&app.bar) } else { 0 };
    // A waiting question or prompt of the session docks over the field, as in Claude Code.
    let docked = app.answer_view.as_ref().filter(|v| app.view == View::Session || v.task.is_some());
    let dock = docked.map_or(0, |v| v.docked_height(main.width, main.height.saturating_sub(8).max(5)));
    let strip = match app.help.last() {
        Some(t) if bar && menu == 0 && app.bar.strip && !app.help.open && !app.conversation_shows_chat() => {
            let lines = crate::input_bar::strip_lines(&t.question, t.answer.as_deref(), app.bar.step.as_deref(), &app.bar.choices);
            let h = crate::input_bar::strip_height(&lines, main.width);
            Some((lines, h))
        }
        _ => None,
    };
    // The usage line sits at the very bottom, under the field and over the key hints.
    let [body, copy_note, dock_area, menu_area, strip_area, field, status_area, footer] = Layout::vertical([
        Constraint::Min(4),
        Constraint::Length(note_height),
        Constraint::Length(dock),
        Constraint::Length(menu),
        Constraint::Length(strip.as_ref().map_or(0, |s| s.1)),
        Constraint::Length(if bar { crate::input_bar::field_height(&app.bar, main.width) } else { 0 }),
        Constraint::Length(u16::from(status.is_some())),
        Constraint::Length(1),
    ])
    .areas(main);
    if let Some((lines, _)) = strip {
        crate::input_bar::draw_strip(f, strip_area, lines);
    }
    if bar {
        crate::input_bar::draw_field(f, field, &app.bar, &app.bar_placeholder());
    }
    if menu > 0 {
        crate::input_bar::draw_menu(f, menu_area, &app.bar);
    }
    draw_header(f, header, app, &listed, &waiting);
    if let Some(build) = status {
        // Reset times go first when the row doesn't fit.
        let line = Some(build(true)).filter(|l| l.width() <= status_area.width as usize).unwrap_or_else(|| build(false));
        f.render_widget(Paragraph::new(line), status_area);
    }

    use crate::keys::{Key, ranked};
    let keys: Vec<Key> = match (app.view, app.selected_session()) {
        (View::Usage, _) if app.usage.drill.is_some() => {
            draw_drill(f, body, &app.usage);
            crate::keys::usage(true, "")
        }
        (View::Usage, _) => {
            draw_usage(f, body, &app.usage);
            crate::keys::usage(false, &app.usage.period_label())
        }
        // jazari build: jazari's chat, the same one as on jazari watch; `/dashboard` opens the products and tasks.
        (View::Build, _) if app.build_chat() => {
            let pane = crate::help_ui::Pane {
                title: "jazari build",
                waiting: waiting.build + waiting.teams,
                inbox: None,
                list_with: "/dashboard",
                hint: ["Tell the build team what to build or change, in your own words.", "/dashboard shows the products, tasks and sessions; /status sums them up."],
            };
            crate::help_ui::draw_chat(f, body, &app.help, pane, app.bar.step.as_deref(), crate::now());
            Vec::new()
        }
        (View::Build, _) if app.build.is_some() => {
            let build = app.build.as_ref().unwrap();
            crate::build_ui::draw_with(f, body, build, &crate::build_ui::resume_lines(app.sessions.values(), crate::after_reset::resume_on()));
            ranked(build.keys())
        }
        (View::Settings, _) if app.settings.is_some() => {
            let settings = app.settings.as_ref().unwrap();
            crate::settings_view::draw(f, body, settings);
            ranked(settings.keys())
        }
        (View::Clean, _) if app.clean.is_some() => {
            let clean = app.clean.as_ref().unwrap();
            draw_clean(f, body, clean, app.system.as_ref(), app.tick);
            ranked(clean.keys())
        }
        (View::Session, Some(s)) => {
            let entries: Vec<_> = s.timeline().into_iter().filter(|e| e.agent == crate::model::MAIN_AGENT).collect();
            let ended = s.status == Status::Ended;
            // A docked question says what waits and how to answer: the summary would repeat it.
            let docked = app.answer_view.is_some();
            let waiting = if docked { None } else { crate::session_view::waiting_lines(app.waiting_prompt(), crate::answer::enabled(), ended) };
            let why = why_of(app, s);
            let session_cards = app.session_cards(&s.id);
            let last = crate::session_view::last_mark(s, why.as_ref(), crate::now());
            // A reply marked done says it already; the summary stays for a stop that needs a reason.
            let summary = why.as_ref().filter(|w| !docked && (!matches!(w.tone, crate::why::Tone::Done) || last.is_none()));
            crate::session_view::draw(f, body, s, &entries, crate::session_view::Notes { why: summary, cards: &session_cards, last, working: crate::session_view::working_line(s, crate::now(), app.tick), waiting }, app.session_scroll, &app.session_last);
            crate::keys::session()
        }
        (View::History, Some(s)) => {
            draw_history(f, body, app, s);
            let team_run = s.team().is_some_and(|t| t.lead.is_some());
            crate::keys::history(app.scrolls_roles(), team_run, app.roles_focus, app.history_filter.label())
        }
        (View::Board, _) => {
            draw_board(f, body, app);
            crate::keys::board()
        }
        // jazari watch: jazari's chat, and the inbox of what waits over it after `/inbox`.
        _ if app.watch_chat() => {
            let pane = crate::help_ui::Pane {
                title: "jazari watch",
                waiting: waiting.count(),
                inbox: app.inbox_open.then(|| (inbox.as_slice(), app.inbox_index(&inbox))),
                list_with: "/inbox",
                hint: ["Ask jazari about this machine and its sessions, in your own words.", "For example: \"how full is the disk?\" or \"which session uses the most tokens?\""],
            };
            crate::help_ui::draw_chat(f, body, &app.help, pane, app.bar.step.as_deref(), crate::now());
            Vec::new()
        }
        _ => {
            draw_list(f, body, app, &listed);
            crate::keys::list()
        }
    };
    let keys = match &app.reply {
        Some(reply) => {
            // In the list, the reply is already drawn in the session box.
            if !reply_in_list(app) {
                let why = app.selected_session().and_then(|s| why_of(app, s));
                crate::reply_view::draw(f, body, reply, why_block(why.as_ref()));
            }
            ranked(reply.keys())
        }
        None => keys,
    };
    let keys = match (&app.share, &app.prompt_view, &app.rules_picker) {
        (Some(share), ..) => {
            draw_share(f, body, share, app.badges.as_ref(), app.cell_aspect, app.tick);
            ranked(share.keys())
        }
        (None, Some(view), _) => {
            draw_prompt_view(f, body, view, app.tick);
            ranked(view.keys())
        }
        (None, None, Some(picker)) => {
            draw_rules_picker(f, body, picker);
            rules_picker_keys(picker)
        }
        (None, None, None) => keys,
    };
    let keys = if let Some(v) = &app.answer_view {
        ranked(v.keys())
    } else if app.compose.is_some() {
        compose_keys()
    } else if let Some(c) = &app.control {
        control_keys(c)
    } else {
        keys
    };
    if let Some(v) = docked {
        v.draw_docked(f, dock_area, crate::now());
    } else if let Some(v) = &app.answer_view {
        v.draw(f, body, crate::now());
    } else if let Some(c) = &app.compose {
        draw_compose(f, body, c, app.tick);
    } else if let Some(c) = &app.control {
        draw_control(f, body, c);
    }
    // The conversation lists the whole table of the window under it, so the footer and the
    // table never disagree. The footer shows the field's keys while it has the keys.
    let help = false;
    let keys = if app.help.open {
        crate::help_ui::draw(f, body, &app.help, &keys);
        ranked(app.help.keys().into_iter().chain(app.bar.keys(false)))
    } else if bar && app.view == View::Session && app.on_team_row() {
        ranked([("enter", "send to the team"), ("/", "commands"), ("shift+enter", "new line"), ("↑↓", "scroll"), ("ctrl+o", "sidebar or content"), ("/details", "roles and history"), ("ctrl+b", "sidebar")])
    } else if bar && app.view == View::Session {
        ranked([("enter", "send to the session"), ("/", "commands"), ("shift+enter", "new line"), ("↑↓", "session"), ("ctrl+o", "sidebar or content"), ("shift+↑↓", "scroll"), ("ctrl+v", "image"), (":", "to jazari"), ("ctrl+b", "sidebar")])
    } else if bar && app.watch_chat() && app.inbox_open && !inbox.is_empty() && app.bar.menu().is_empty() && !app.sidebar_focused() {
        // The content has the focus: the inbox has the arrows and enter.
        let enter = if app.bar.is_empty() { "go to it" } else { "send" };
        ranked([("↑↓", "select"), ("enter", enter), ("esc", "close"), ("ctrl+o", "sidebar"), ("/", "commands"), ("shift+↑↓", "scroll"), ("shift+enter", "new line"), ("ctrl+b", "sidebar")])
    } else if bar && (app.view == View::List || app.build_chat()) {
        ranked(app.bar.keys(true))
    } else if bar {
        ranked(app.bar.keys(false))
    } else {
        // A window that has its own keys, such as disk cleanup.
        keys
    };
    // A window's actions are `/` commands: the footer shows `/` and no letters.
    let keys = if app.window_commands().is_some() && !app.window_line { crate::keys::as_slash(keys) } else { keys };
    // tab goes to the next item that waits, from the empty field or a docked box.
    let tab_works = (bar && app.bar.is_empty() && app.bar.menu().is_empty()) || docked.is_some_and(|v| !v.typing());
    let keys = match waiting.count() {
        n if n > 0 && tab_works => std::iter::once(crate::keys::Key::new("tab", format!("{n} waiting"), 0)).chain(keys).collect(),
        _ => keys,
    };
    let note = app.footer_note().map(|n| match n {
        FooterNote::Error(e) => (format!("{e} "), Color::Red),
        FooterNote::Info(i) => (i.to_string(), Color::Green),
        FooterNote::Badge(a) => (format!("★ {a} "), Color::Green),
        FooterNote::Update(Notice::Available(v)) => (format!("v{v} available · run `jazari update` "), Color::Yellow),
        FooterNote::Update(Notice::Installed(v)) => (format!("updated to v{v} · restart jazari "), Color::Yellow),
    });
    if let Some(note) = &app.copy_note {
        draw_copy_note(f, copy_note, note);
    }
    let footer = match note {
        Some((text, color)) => {
            let [keys, note] =
                Layout::horizontal([Constraint::Min(0), Constraint::Length(text.chars().count() as u16)]).areas(footer);
            f.render_widget(Paragraph::new(Span::styled(text, Style::new().fg(color))), note);
            keys
        }
        None => footer,
    };
    f.render_widget(Paragraph::new(key_hints(&keys, footer.width as usize, help)), footer);
}

/// The footer: the best keys of the view's table by rank (see [`crate::keys::footer`]), cut to
/// `width`, and with `help`, `? help` at the end, which opens the Help window with the whole table.
/// When keys are left out, the last pair (quit or back) still shows.
fn key_hints(table: &[crate::keys::Key], width: usize, help: bool) -> Line<'static> {
    let (shown, _) = crate::keys::footer(table);
    let keys: Vec<(&str, &str)> = shown.iter().map(|k| (k.keys.as_str(), k.label.as_str())).collect();
    fit_hints(&keys, width, help)
}

/// The keys of a popup window for its bottom border (`Block::title_bottom`): the whole table by
/// rank, in the footer's style. A window `width` columns wide has `width - 2` columns between its
/// corners; when the keys don't fit, the lowest-ranked go first and the leaving key stays last.
pub(crate) fn window_keys(table: &[crate::keys::Key], width: u16) -> Line<'static> {
    let mut sorted: Vec<&crate::keys::Key> = table.iter().collect();
    sorted.sort_by_key(|k| k.rank);
    if let Some(at) = sorted.iter().position(|k| k.rank == crate::keys::LEAVE) {
        let leave = sorted.remove(at);
        sorted.push(leave);
    }
    let keys: Vec<(&str, &str)> = sorted.iter().map(|k| (k.keys.as_str(), k.label.as_str())).collect();
    fit_hints(&keys, width.saturating_sub(2) as usize, false)
}

/// `keys` as footer pairs cut to `width`: the pairs that fit, in order, and the last pair always.
fn fit_hints(keys: &[(&str, &str)], width: usize, help: bool) -> Line<'static> {
    let pair = |(k, label): &(&str, &str)| [k.to_string().bold(), format!(" {label}  ").fg(MUTED)];
    let pair_width = |p: &(&str, &str)| p.0.chars().count() + p.1.chars().count() + 3;
    let more = ("?", "help");
    let more_width = if help { pair_width(&more) } else { 0 };
    let total = 1 + keys.iter().map(pair_width).sum::<usize>() + more_width;
    let mut spans = vec![Span::raw(" ")];
    if total <= width {
        spans.extend(keys.iter().flat_map(pair));
        if help {
            spans.extend(pair(&more));
        }
        return Line::from(spans);
    }
    let Some((last, rest)) = keys.split_last() else { return Line::default() };
    let mut room = width.saturating_sub(1 + pair_width(last) + more_width);
    for p in rest {
        let w = pair_width(p);
        if w > room {
            break;
        }
        room -= w;
        spans.extend(pair(p));
    }
    spans.extend(pair(last));
    if help {
        spans.extend(pair(&more));
    }
    Line::from(spans)
}

fn draw_header(f: &mut Frame, area: Rect, app: &App, visible: &[&Session], waiting: &crate::attention::Waiting) {
    let active = visible.iter().filter(|s| s.status == Status::Active).count();
    let mut left = vec![
        Span::styled(" jazari ", Style::new().fg(Color::Black).bg(ACCENT).bold()),
        Span::raw(format!("  {} session{}", visible.len(), if visible.len() == 1 { "" } else { "s" })),
        Span::styled(format!(" · {active} active"), Style::new().fg(Color::Green)),
    ];
    // What waits for the user, on an amber band that is hard to miss.
    if waiting.count() > 0 {
        left.push(Span::raw("  "));
        left.push(Span::styled(format!(" ⚠ {} ", waiting.line()), Style::new().fg(Color::Black).bg(crate::sidebar::ATTENTION).bold()));
    }
    if let Some(w) = app.build_watch.as_ref() {
        left.extend(gate_spans(w.phone.as_ref(), w.requests));
    }
    let left = Line::from(left);
    let room = (area.width as usize).saturating_sub(left.width() + 2);
    f.render_widget(Paragraph::new(left), area);

    let (today, all_time) = app.counter.totals();
    // A narrow terminal drops the all-time total, then today's.
    let build = |drop: u8| {
        let mut right = Vec::new();
        if drop < 2 {
            right.extend([Span::raw("today "), Span::styled(fmt_tokens(today.max(0) as u64), Style::new().bold())]);
        }
        if drop < 1 {
            right.extend([
                Span::styled(" · ", Style::new().fg(MUTED)),
                Span::raw("all-time "),
                Span::styled(crate::model::fmt_count(all_time.max(0) as u64), Style::new().bold()),
            ]);
        }
        right.push(Span::raw(" "));
        Line::from(right)
    };
    let right = (0..=2).map(build).find(|l| l.width() <= room).unwrap_or_else(|| build(2));
    f.render_widget(Paragraph::new(right).alignment(Alignment::Right), area);
}

/// Telegram control and the requests from sessions, for the header: "Telegram locked" or "away
/// until 21:40", and how many requests wait for a confirmation in the Build view.
fn gate_spans(phone: Option<&crate::instruct::Phone>, requests: usize) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    match phone {
        Some(p) if p.locked.is_some() => spans.push(Span::styled(" · Telegram locked", Style::new().fg(Color::Red).bold())),
        Some(crate::instruct::Phone { away_until: Some(until), .. }) => {
            let at = chrono::DateTime::from_timestamp(*until as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
            spans.push(Span::styled(format!(" · away until {at}"), Style::new().fg(Color::Yellow)));
        }
        _ => {}
    }
    if requests > 0 {
        spans.push(Span::styled(format!(" · {requests} session request{} wait", if requests == 1 { "" } else { "s" }), Style::new().fg(Color::Yellow).bold()));
    }
    spans
}

/// The row above the footer, laid out like Claude Code's own status line: the selected session's
/// context, then the 5-hour and 7-day limits. None when there is nothing to show. The builder
/// takes whether to include reset times.
/// The usage line: the selected session's context, and the account's 5-hour and 7-day usage.
/// The limits come from the newest report of any session, because a session that stopped keeps
/// an old figure. The context shows only while a session row is selected.
fn status_row(app: &App) -> Option<impl Fn(bool) -> Line<'static>> {
    let ctx = (app.row == crate::sidebar::Row::Session).then(|| app.selected_run().and_then(|s| s.context(app.compact_window))).flatten();
    let limits = app.rate_limits();
    let prompt = hidden_prompt_status(app);
    let share = hidden_share_status(app);
    if ctx.is_none() && limits.is_none() && prompt.is_none() && share.is_none() {
        return None;
    }
    Some(move |resets: bool| {
        let mut parts: Vec<Vec<Span<'static>>> = Vec::new();
        parts.extend(prompt.clone());
        parts.extend(share.clone());
        if let Some(ctx) = &ctx {
            let r = ctx.used_ratio();
            let approx = if ctx.estimated { "≈" } else { "" };
            parts.push(vec![
                Span::styled(format!("ctx {approx}{:.0}%", r * 100.0), Style::new().fg(ratio_color(r)).bold()),
                dim(format!(" · {} left", fmt_tokens(ctx.left()))),
            ]);
        }
        for (label, w) in limits.into_iter().flat_map(|(five, seven)| [("5h", five), ("7d", seven)]) {
            if let Some(w) = w {
                let mut spans = vec![Span::styled(format!("{label} {:.0}%", w.used_pct), Style::new().fg(ratio_color(w.used_pct / 100.0)).bold())];
                if let Some(t) = w.resets_at.filter(|_| resets) {
                    spans.push(dim(format!(" ↻{}", crate::model::fmt_reset(t))));
                }
                parts.push(spans);
            }
        }
        let mut spans = vec![Span::raw(" ")];
        for (i, part) in parts.into_iter().enumerate() {
            if i > 0 {
                spans.push(dim(" · "));
            }
            spans.extend(part);
        }
        Line::from(spans)
    })
}

/// The status of the prompt writer hidden with `m`: still writing, ready, or failed. On the session
/// list, where `n` opens it, it can name the key.
fn hidden_prompt_status(app: &App) -> Option<Vec<Span<'static>>> {
    use crate::prompt_view::Background;
    let view = app.prompt_hidden.as_ref()?;
    let noun = view.kind().noun();
    let mut spans = match view.background() {
        Background::Running { secs, revising } => vec![
            Span::styled(format!("{} {noun}", SPINNER[(app.tick / 2 % 4) as usize]), Style::new().fg(ACCENT).bold()),
            dim(format!(": {} {}:{:02}", if revising { "revising" } else { "writing" }, secs / 60, secs % 60)),
        ],
        Background::Ready => vec![Span::styled(format!("✓ {noun} ready"), Style::new().fg(Color::Green).bold())],
        Background::Failed => vec![Span::styled(format!("✗ {noun} failed"), Style::new().fg(Color::Red).bold())],
    };
    if names_open_keys(app) {
        spans.push(dim(" · /prompt opens"));
    }
    Some(spans)
}

/// The status of the share view hidden with `m`: still drafting, ready, or failed. On the session
/// list, where `p` opens it, it can name the key.
fn hidden_share_status(app: &App) -> Option<Vec<Span<'static>>> {
    use crate::share_view::Background;
    let view = app.share_hidden.as_ref()?;
    let mut spans = match view.background() {
        Background::Running { secs, again } => vec![
            Span::styled(format!("{} share", SPINNER[(app.tick / 2 % 4) as usize]), Style::new().fg(ACCENT).bold()),
            dim(format!(": {} {}:{:02}", if again { "redrafting" } else { "drafting" }, secs / 60, secs % 60)),
        ],
        Background::Ready => vec![Span::styled("✓ share ready", Style::new().fg(Color::Green).bold())],
        Background::Failed => vec![Span::styled("✗ share failed", Style::new().fg(Color::Red).bold())],
    };
    if names_open_keys(app) {
        spans.push(dim(" · /share opens"));
    }
    Some(spans)
}

/// Whether the hidden writer's and share's status names the key that opens it: only on the session
/// list with nothing open over it, and not with both hidden, when the footer names `n` and `p` and
/// the row needs the room.
fn names_open_keys(app: &App) -> bool {
    app.view == View::List && app.share.is_none() && app.prompt_view.is_none() && (app.prompt_hidden.is_none() || app.share_hidden.is_none())
}

/// CPU, memory, swap and disk meters, one per line, each colored by how close it is to trouble.
/// Swap gets its own line when the machine has any. Narrow panels get shorter bars.
fn system_lines(s: &crate::system::Snapshot, width: u16) -> Vec<Line<'static>> {
    use crate::disk::Level as Disk;
    let wide = width >= 60;
    let bar_w = if wide { 10 } else { 6 };
    let meter = |name: &'static str, ratio: f64, color: Color| {
        let style = Style::new().fg(color);
        vec![
            label(name),
            Span::styled(bar(ratio, bar_w), style),
            Span::styled(format!(" {:>3.0}%", ratio * 100.0), style.bold()),
            Span::raw("  "),
        ]
    };
    let gib = |b: u64| b as f64 / (1024.0 * 1024.0 * 1024.0);
    let mut lines = Vec::new();
    let mut spans = match s.cpu_pct {
        Some(cpu) => {
            let r = cpu as f64 / 100.0;
            meter("cpu", r, ratio_color(r))
        }
        None => vec![label("cpu"), dim("…  ")],
    };
    // Idle cores, the CPU's "free". Load replaces it once processes queue at more than twice the
    // core count, since the queue matters more than idle capacity then.
    let room = (width as usize).saturating_sub(spans.iter().map(|x| x.width()).sum());
    let fits = |t: &str| t.chars().count() <= room;
    if s.cores > 0 && s.load[0] > s.cores as f64 * 2.0 {
        let mut text = format!("load {:.1}", s.load[0]);
        let per_core = format!("{text} · {:.1}× cores", s.load[0] / s.cores as f64);
        if fits(&per_core) {
            text = per_core;
        }
        spans.push(Span::styled(text, Style::new().fg(Color::Red)));
    } else if let (Some(cpu), true) = (s.cpu_pct, s.cores > 0) {
        let idle = s.cores as f64 * (1.0 - (cpu as f64 / 100.0).clamp(0.0, 1.0));
        let long = format!("{idle:.1} of {} cores idle", s.cores);
        let short = format!("{idle:.1} cores idle");
        if fits(&long) {
            spans.push(Span::raw(long));
        } else if fits(&short) {
            spans.push(Span::raw(short));
        }
    }
    lines.push(Line::from(spans));
    let mem = s.mem_used_ratio();
    let mut spans = meter("memory", mem, ratio_color(mem));
    spans.push(Span::raw(format!("{:.1} GiB free", gib(s.mem_available))));
    lines.push(Line::from(spans));
    if s.swap_total > 0 {
        // macOS grows swap on demand, so a full bar alone means little: the color comes from
        // swap in use against RAM, the same measure as the swap concern.
        let vs_ram = if s.mem_total > 0 { s.swap_used as f64 / s.mem_total as f64 } else { 0.0 };
        let color = if vs_ram > 0.5 { Color::Red } else if vs_ram > 0.25 { Color::Yellow } else { Color::Green };
        let mut spans = meter("swap", s.swap_used as f64 / s.swap_total as f64, color);
        spans.push(Span::raw(format!("{:.1} of {:.1} GiB used", gib(s.swap_used), gib(s.swap_total))));
        lines.push(Line::from(spans));
    }
    if let Some((level, r)) = &s.disk {
        let color = match level {
            Disk::Ok => Color::Green,
            Disk::Notice | Disk::Warning => Color::Yellow,
            Disk::Critical | Disk::Emergency => Color::Red,
        };
        let mut spans = meter("disk", r.used_pct() / 100.0, color);
        spans.push(Span::raw(format!("{:.1} GB free", r.free_gb())));
        if *level >= Disk::Warning {
            spans.push(Span::styled(format!(" · {}", level.key()), Style::new().fg(color).bold()));
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// What jazari itself uses: its CPU, memory and data folder.
fn own_line(s: &crate::system::Snapshot) -> Line<'static> {
    let mut text = String::new();
    if let Some(cpu) = s.own_cpu {
        text.push_str(&format!("cpu {cpu:.1}% · "));
    }
    text.push_str(&format!("mem {:.0} MB", s.own_mem as f64 / 1e6));
    if let Some(n) = s.own_data {
        text.push_str(&format!(" · data {}", crate::clean::fmt_bytes(n)));
    }
    Line::from(vec![label("jazari"), dim(text)])
}

/// The bottom-right panel: the machine's CPU, memory, swap and disk, then jazari's own share.
fn draw_system(f: &mut Frame, area: Rect, snap: Option<&crate::system::Snapshot>) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(" System ").bold());
    let lines = match snap {
        Some(s) => {
            let mut lines = system_lines(s, block.inner(area).width);
            lines.push(own_line(s));
            lines
        }
        None => vec![Line::from(dim("reading…"))],
    };
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_clean(f: &mut Frame, area: Rect, v: &crate::clean_view::CleanView, sys: Option<&crate::system::Snapshot>, tick: u64) {
    use crate::clean::{Tier, fmt_bytes};
    let dim = |t: String| Span::styled(t, Style::new().fg(MUTED));
    let mut title = vec![Span::styled(" Disk cleanup ", Style::new().fg(ACCENT).bold())];
    if let Some((_, r)) = sys.and_then(|s| s.disk.as_ref()) {
        title.push(dim(format!("· {:.0}% full, {:.1} GB free ", r.used_pct(), r.free_gb())));
    }
    let mut right = vec![dim(format!(" auto-clean {} ", if v.auto { "on" } else { "off" }))];
    if let Some(n) = v.freed_30d.filter(|n| *n > 0) {
        right.push(dim(format!("· freed {} in 30 days ", fmt_bytes(n))));
    }
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(title))
        .title(Line::from(right).alignment(Alignment::Right));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let ticked = v.ticked_line();
    let status_lines = if v.confirm.is_some() || v.busy() || v.judging || !v.log.is_empty() || ticked.is_some() {
        (v.log.len() as u16 + 1 + u16::from(ticked.is_some())).clamp(2, 7)
    } else {
        0
    };
    let guide = v.guide().map(|g| {
        let labels = [(" safe? ", g.safe, Color::Green), (" if deleted: ", g.effect, Color::Yellow), (" how: ", g.how, ACCENT)];
        // Each part wraps on its own; the box grows to fit them.
        let width = inner.width.saturating_sub(3).max(1) as usize;
        let lines: Vec<Line> = labels
            .into_iter()
            .flat_map(|(l, t, c)| {
                let mut rows = wrap_line(Line::from(vec![Span::styled(l, Style::new().fg(c).bold()), Span::raw(t)]), width);
                rows.iter_mut().skip(1).for_each(|r| r.spans.insert(0, Span::raw(" ")));
                rows
            })
            .collect();
        let rows = lines.len() as u16 + 2;
        (lines, rows)
    });
    let guide_rows = guide.as_ref().map_or(0, |g| g.1);
    // The summary line on top.
    // A line too wide for the view breaks before the split of what is not explained.
    let summary: Vec<String> = match v.summary() {
        Some(l) if l.chars().count() + 1 > inner.width as usize && l.contains(" (") => l.splitn(2, " (").enumerate().map(|(i, p)| if i == 0 { p.to_string() } else { format!("({p}") }).collect(),
        Some(l) => vec![l],
        None => Vec::new(),
    };
    let summary_rows = if summary.is_empty() { 0 } else { summary.len() as u16 + 1 };
    // Only what can be freed is listed here; the folders that no item explains are left to
    // `jazari watch clean`, which shows the space map.
    let [summary_area, list, guide_area, status] = Layout::vertical([
        Constraint::Length(summary_rows),
        Constraint::Min(3),
        Constraint::Length(guide_rows),
        Constraint::Length(status_lines),
    ])
    .areas(inner);
    let summary: Vec<Line> = summary.into_iter().map(|l| Line::from(Span::styled(format!(" {l}"), Style::new().bold()))).collect();
    f.render_widget(Paragraph::new(summary).wrap(Wrap { trim: false }), summary_area);
    if let (Some((lines, _)), Some(item)) = (guide, v.items.get(v.selected)) {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(FRAME)
            .title(Span::styled(format!(" Free {} yourself · jazari only reports it · y copies ", item.what), Style::new().fg(MUTED)));
        f.render_widget(Paragraph::new(lines).block(block), guide_area);
    }
    let heads = [
        (Tier::A, "A · safe to remove: it rebuilds itself and no data is lost", Color::Green),
        (Tier::B, "B · safe to remove, but slow to get back: it is downloaded or built again", Color::Yellow),
        (Tier::C, "C · may hold your data: check each one before you tick it; removed items can't be brought back", Color::Red),
        (Tier::Info, "Report only · jazari never removes these: free them in the app that owns them (enter shows how)", MUTED),
    ];
    let mut lines = Vec::new();
    let mut selected_line = 0;
    for (tier, head, color) in heads {
        let items: Vec<(usize, &crate::clean::Item)> = v.items.iter().enumerate().filter(|(_, i)| i.tier == tier).collect();
        if items.is_empty() {
            continue;
        }
        let total: u64 = items.iter().map(|(_, i)| i.bytes).sum();
        lines.push(Line::from(vec![Span::styled(format!(" {head}"), Style::new().fg(color).bold()), dim(format!("  {}", fmt_bytes(total)))]));
        for (idx, item) in items {
            let sel = idx == v.selected;
            if sel {
                selected_line = lines.len();
            }
            let style = if sel { Style::new().reversed() } else { Style::new() };
            let id = if item.id.starts_with('/') { short_path(&item.id) } else { item.id.clone() };
            // Ticked, waiting to be removed, can be ticked, or report-only.
            let mark = if v.ticked.contains(&item.id) {
                "[x]"
            } else if v.pending(&item.id) {
                " … "
            } else if v.tickable(item) {
                "[ ]"
            } else {
                "   "
            };
            let mut spans = vec![
                Span::styled(format!(" {mark} {:>9}  {}", fmt_bytes(item.bytes), item.what), style),
                dim(format!("  {id}")),
            ];
            if !item.note.is_empty() {
                spans.push(dim(format!("  · {}", item.note)));
            }
            lines.push(Line::from(spans));
            if let Some(verdict) = v.verdict(item) {
                let color = match verdict.call.as_str() {
                    "safe" => Color::Green,
                    "suggest" => Color::Yellow,
                    _ => Color::Red,
                };
                lines.push(Line::from(vec![
                    Span::raw("                "),
                    Span::styled(format!("Claude: {}", verdict.call), Style::new().fg(color)),
                    dim(format!(" · {}", verdict.reason)),
                ]));
            }
        }
        lines.push(Line::from(""));
    }
    if lines.is_empty() {
        let msg = if v.scanning { "Measuring caches, idle projects and Docker…" } else { "Nothing to clean." };
        lines.push(Line::from(dim(format!(" {msg}"))));
    }
    let skip = selected_line.saturating_sub(list.height.saturating_sub(2) as usize);
    let total = lines.len();
    f.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)), list);
    scrollbar_beside(f, list, total, skip, list.height as usize);

    let mut out = Vec::new();
    let spin = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][(tick as usize) % 10];
    if let Some(q) = v.question() {
        let yes = if v.confirm == Some(crate::clean_view::Confirm::AskClaude) { "y asks, any other key cancels" } else { "y removes, any other key keeps it" };
        out.push(Line::from(Span::styled(format!(" {q}  {yes}"), Style::new().fg(Color::Yellow).bold())));
    } else if let Some(p) = v.progress_line() {
        out.push(Line::from(dim(format!(" {spin} {p}"))));
    } else if v.judging {
        out.push(Line::from(dim(format!(" {spin} asking Claude about the data-holding items…"))));
    } else if v.scanning && !v.items.is_empty() {
        out.push(Line::from(dim(format!(" {spin} measuring…"))));
    }
    if let Some(t) = ticked.filter(|_| v.confirm.is_none()) {
        out.push(Line::from(Span::styled(format!(" {t} · enter removes them, esc clears"), Style::new().fg(ACCENT).bold())));
    }
    out.extend(v.log.iter().map(|l| Line::from(format!(" {l}"))));
    f.render_widget(Paragraph::new(out).wrap(Wrap { trim: false }), status);
}

/// Whether the open reply is drawn inside the list's session box.
fn reply_in_list(app: &App) -> bool {
    app.view == View::List && app.reply.is_some() && app.selected_session().is_some()
}

fn draw_list(f: &mut Frame, area: Rect, app: &App, listed: &[&Session]) {
    let reply = app.reply.as_ref().filter(|_| reply_in_list(app));
    let table = |f: &mut Frame, rect: Rect| {
        if listed.is_empty() {
            draw_empty(f, rect, app);
        } else {
            draw_table(f, rect, app, listed);
        }
    };
    let why = app.selected_session().and_then(|s| why_of(app, s));
    draw_list_parts(f, area, app.selected_session(), why.as_ref(), reply, app.system.as_ref(), table);
}

/// The summary of why the selected session `s` stopped, with the prompt that waits for an answer.
fn why_of(app: &App, s: &Session) -> Option<crate::why::Why> {
    crate::why::of_session(s, &crate::why::Ctx { now: crate::now(), resume_on: crate::after_reset::resume_on(), compact_window: app.compact_window, prompt: app.waiting_prompt() })
}

/// The lines above the last reply: why the session stopped, what waits for the founder and how to
/// go on. The reply under them has the report itself, so where the work stands is left out.
fn why_block(why: Option<&crate::why::Why>) -> Option<Vec<Line<'static>>> {
    why.map(|w| w.lines(crate::why::Parts { stands: false, waiting: true }))
}

/// The list's three parts: the table, then below it the selected session's box and the machine's.
/// The open `reply` replaces the session box and grows it upward, so it takes rows from the table
/// and nothing is drawn over the table's header.
fn draw_list_parts(
    f: &mut Frame,
    area: Rect,
    selected: Option<&Session>,
    why: Option<&crate::why::Why>,
    reply: Option<&crate::reply_view::ReplyView>,
    system: Option<&crate::system::Snapshot>,
    table: impl FnOnce(&mut Frame, Rect),
) {
    // Session info on the left, the machine on the right; the taller side sets the height.
    let session_rows = selected.map_or(0, |s| 5 + u16::from(why.is_some()) + u16::from(s.flag.is_some()) + u16::from(s.said.is_some() || s.waiting > 0 || s.stop_requested || s.limit_resumed.is_some()));
    let system_rows = system.map_or(1, |s| 3 + u16::from(s.disk.is_some()) + u16::from(s.swap_total > 0));
    let natural = 2 + session_rows.max(system_rows);
    // The open reply grows the session box to two thirds of the screen.
    let height = if reply.is_some() { (area.height * 2 / 3).max(natural) } else { natural };
    let [top, bottom] = Layout::vertical([Constraint::Min(4), Constraint::Length(height)]).areas(area);
    table(f, top);
    match selected {
        Some(s) => {
            let [details, machine] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(bottom);
            match reply {
                Some(reply) => crate::reply_view::draw(f, details, reply, why_block(why)),
                None => draw_details(f, details, s, why),
            }
            // The machine's box keeps its height at the bottom edge.
            let rows = natural.min(machine.height);
            draw_system(f, Rect { y: machine.y + machine.height - rows, height: rows, ..machine }, system);
        }
        None => draw_system(f, bottom, system),
    }
}

fn draw_empty(f: &mut Frame, area: Rect, app: &App) {
    draw_empty_with(f, area, app.hooks_installed);
}

fn draw_empty_with(f: &mut Frame, area: Rect, hooks_installed: bool) {
    let msg = if hooks_installed {
        vec![
            Line::from("No sessions yet.".bold()),
            Line::from(""),
            Line::from("Start (or restart) a Claude Code session and it will appear here.".fg(MUTED)),
            Line::from(""),
            Line::from(vec![
                "Press ".fg(MUTED),
                "c".bold(),
                " to copy a command that starts Claude Code with coordination or other prompts.".fg(MUTED),
            ]),
            Line::from(""),
        ]
        .into_iter()
        .chain(next_steps())
        .collect()
    } else {
        vec![
            Line::from("jazari hooks are not installed.".bold()),
            Line::from(""),
            Line::from(vec!["Run ".fg(MUTED), "jazari install".fg(ACCENT).bold(), ", then restart your Claude Code sessions.".fg(MUTED)]),
        ]
    };
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title_style(TITLE);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let height = msg.len() as u16;
    let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(height), Constraint::Fill(1)]).areas(inner);
    f.render_widget(Paragraph::new(msg).alignment(Alignment::Center), mid);
}

/// The "Next" block of the empty session list: the Build view and Telegram, with the commands that
/// start them. Every line is padded to the same width, so the centered block keeps one left edge.
fn next_steps() -> Vec<Line<'static>> {
    let rows: [(&str, &str); 3] = [
        ("B", "opens the Build view: AI roles build a product from your idea"),
        ("jazari build new <name> \"<idea>\"", "starts a product in a new git repo"),
        ("jazari build telegram pair", "connects Telegram, to answer and approve from your phone"),
    ];
    let key_w = rows.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
    let width = rows.iter().map(|(_, t)| key_w + 2 + t.chars().count()).max().unwrap_or(0);
    let pad = |used: usize| " ".repeat(width.saturating_sub(used));
    let mut lines = vec![Line::from(vec!["Next".bold(), Span::raw(pad(4))])];
    for (key, text) in rows {
        let used = key_w + 2 + text.chars().count();
        lines.push(Line::from(vec![format!("{key:<key_w$}  ").fg(ACCENT).bold(), text.fg(MUTED), Span::raw(pad(used))]));
    }
    lines
}

/// The launch command to copy by hand, drawn without borders so a mouse selection copies only the
/// command. When it is wider than the terminal, the flag and the path go on separate lines.
/// The keys of the message box.
fn compose_keys() -> Vec<crate::keys::Key> {
    crate::keys::ranked([("enter", "send"), ("ctrl+v", "paste image"), ("esc", "cancel")])
}

/// The keys of the question before stopping or interrupting a session.
fn control_keys(c: &crate::app::Control) -> Vec<crate::keys::Key> {
    crate::keys::ranked([("y", if c.interrupt { "interrupt now" } else { "stop" }), ("any key", "keep it running")])
}

/// A window's keys as `/` commands, unless it takes text now.
fn slash_unless(takes_text: bool, keys: Vec<crate::keys::Key>) -> Vec<crate::keys::Key> {
    if takes_text { keys } else { crate::keys::as_slash(keys) }
}

/// The picker's keys in its border: `/` commands, except while a delete waits for y.
fn rules_picker_border_keys(picker: &crate::app::RulesPicker) -> Vec<crate::keys::Key> {
    slash_unless(picker.deleting.is_some(), rules_picker_keys(picker))
}

/// The keys of the `c` picker, which depend on its screen.
fn rules_picker_keys(picker: &crate::app::RulesPicker) -> Vec<crate::keys::Key> {
    let digits = format!("space/1-{}", picker.library.len().clamp(1, 9));
    if picker.deleting.is_some() {
        crate::keys::ranked([("y", "delete"), ("any key", "keep")])
    } else if picker.versions.is_some() && picker.mode.is_none() {
        crate::keys::ranked([("↑↓", "move"), ("enter", "restore"), ("q/esc", "back")])
    } else if picker.mode.is_some() {
        let mut keys = vec![("↑↓", "move"), ("1-3", "pick"), ("enter", "copy"), ("c", "close"), ("q/esc", "back")];
        if picker.project.is_some() {
            keys.insert(3, ("s", "save for project"));
        }
        crate::keys::ranked(keys)
    } else {
        let mut keys = vec![
            ("↑↓", "move"),
            (digits.as_str(), "tick"),
            ("enter", "next"),
            ("n", if picker.library.get(picker.cursor).is_some_and(|r| r.kind == crate::rules::Kind::Skill) { "new skill" } else { "new prompt" }),
            ("e", "edit"),
            ("d", "delete"),
            ("v", "versions"),
            ("q/esc", "close"),
        ];
        if picker.restorable.is_some() {
            keys.insert(7, ("u", "undo delete"));
        }
        if picker.project.is_some() {
            keys.insert(3, ("s", "save for project"));
        }
        crate::keys::ranked(keys)
    }
}

/// A small box over the list for typing a message to one session.
fn draw_compose(f: &mut Frame, area: Rect, c: &crate::app::Compose, tick: u64) {
    let w = area.width.saturating_sub(8).min(100);
    let [_, rect, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(w), Constraint::Fill(1)]).areas(area);
    let [_, rect, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(6), Constraint::Fill(1)]).areas(rect);
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Line::from(format!(" Message to {} ", c.name)).bold())
        .title_bottom(window_keys(&compose_keys(), rect.width));
    let cursor = if tick % 4 < 2 { "▏" } else { " " };
    let mut text = compose_spans(&c.text, &c.images);
    text.push(Span::styled(cursor, Style::new().fg(ACCENT)));
    let below = match &c.note {
        Some(note) => Span::styled(note.clone(), Style::new().fg(Color::Yellow)),
        None => Span::styled("An idle session is woken now. A busy one reads it at its next tool call or when its turn ends. ctrl+v pastes an image.", Style::new().fg(MUTED)),
    };
    let lines = vec![Line::from(text), Line::from(""), Line::from(below)];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), rect);
}

/// The message text with each image chip highlighted.
fn compose_spans(text: &str, images: &[(usize, std::path::PathBuf)]) -> Vec<Span<'static>> {
    let chips: Vec<String> = images.iter().map(|(id, _)| crate::attach::chip(*id)).collect();
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some((at, chip)) = chips.iter().filter_map(|c| rest.find(c.as_str()).map(|at| (at, c))).min_by_key(|(at, _)| *at) {
        if at > 0 {
            spans.push(Span::raw(rest[..at].to_string()));
        }
        spans.push(Span::styled(chip.clone(), Style::new().fg(ACCENT).bold()));
        rest = &rest[at + chip.len()..];
    }
    if !rest.is_empty() {
        spans.push(Span::raw(rest.to_string()));
    }
    spans
}

/// The question before stopping or interrupting a session.
fn draw_control(f: &mut Frame, area: Rect, c: &crate::app::Control) {
    let (title, what) = if let Some(w) = &c.worker {
        (" Stop ", format!("Stop task #{} now? The {} container restarts; the task then waits for your reply.", w.task, w.product))
    } else if c.interrupt {
        (" Interrupt now ", format!("Interrupt {} now, as Esc does? Its current step stops.", c.name))
    } else {
        (" Stop ", format!("Stop {} before its next tool call? It is saved; `claude --resume` continues it.", c.name))
    };
    let w = (what.chars().count() as u16 + 4).min(area.width);
    let [_, rect, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(w), Constraint::Fill(1)]).areas(area);
    let rows = what.chars().count().div_ceil(w.saturating_sub(2).max(1) as usize) as u16;
    let [_, rect, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(rows + 2), Constraint::Fill(1)]).areas(rect);
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::Yellow))
        .title(Line::from(title).bold())
        .title_bottom(window_keys(&control_keys(c), rect.width));
    f.render_widget(Paragraph::new(Line::from(what)).wrap(Wrap { trim: false }).block(block), rect);
}

fn draw_copy_note(f: &mut Frame, area: Rect, note: &crate::app::CopyNote) {
    let mut lines = vec![Line::from(note.headline.yellow())];
    if note.command.chars().count() <= area.width as usize {
        lines.push(Line::from(note.command.clone().bold()));
    } else {
        lines.push(Line::from("claude --append-system-prompt-file".bold()));
        lines.push(Line::from(note.path.clone().bold()));
    }
    lines.push(Line::from(dim(format!("or run `{}` in another terminal", note.cli))));
    f.render_widget(Paragraph::new(lines), area);
}

/// The `c` picker, a small modal: the prompts with tick boxes, then a choice of session or team.
fn draw_rules_picker(f: &mut Frame, area: Rect, picker: &crate::app::RulesPicker) {
    let row = |selected: bool, label: String, title: String, tag: Option<Span<'static>>| {
        let mut spans = vec![Span::raw(if selected { "› " } else { "  " }), Span::styled(label, Style::new().fg(ACCENT)), title.bold()];
        spans.extend(tag);
        let line = Line::from(spans);
        if selected { line.patch_style(Style::new().add_modifier(Modifier::REVERSED)) } else { line }
    };
    let (mut lines, footer, title, cursor_line) = match (picker.mode, &picker.versions) {
        (None, Some(v)) => {
            let mut lines = vec![Line::from(dim(format!("Earlier versions of {}, newest first:", v.title))), Line::from("")];
            for (i, version) in v.list.iter().enumerate() {
                let title = if version.title == v.title { String::new() } else { format!("  {}", version.title) };
                lines.push(row(i == v.cursor, format!("v{:<3} ", version.number), format!("{}{title}", version.when()), None));
                lines.push(Line::from(dim(format!("      {}", version.summary))));
            }
            let mut footer = vec![Line::from("")];
            if let Some(chosen) = v.list.get(v.cursor) {
                footer.extend(chosen.body.lines().take(8).map(|l| Line::from(dim(format!("  │ {}", crate::rules::shorten(l, 72))))));
            }
            footer.push(Line::from(""));
            let noun = v.kind.noun();
            footer.push(hint(&[("enter", if noun == "skill" { " makes it the skill again; the current folder is kept as a version" } else { " makes it the prompt again; the current text is kept as a version" })]));
            (lines, footer, if noun == "skill" { " Skill versions " } else { " Prompt versions " }, 2 + v.cursor * 2)
        }
        (None, None) => {
            let mut lines = vec![Line::from(dim("Copy the command that starts Claude Code with:"))];
            lines.extend(project_note(picker));
            lines.extend([
                Line::from(""),
                Line::from(vec![Span::styled("Prompts", Style::new().bold()), dim(" · rules added to the session's system prompt")]),
                locked_jazari_row(),
            ]);
            // The skills follow the prompts under a heading of their own.
            let first_skill = picker.library.iter().position(|r| r.kind == crate::rules::Kind::Skill);
            // Summaries wrap instead of being cut, so each one can be read in full.
            let text_width = (area.width as usize).saturating_sub(16).clamp(30, 100);
            let mut cursor_line = 0;
            for (i, rule) in picker.library.iter().enumerate() {
                if Some(i) == first_skill {
                    lines.push(Line::from(""));
                    lines.push(Line::from(vec![Span::styled("Skills", Style::new().bold()), dim(" · step-by-step guides the session must load and follow")]));
                }
                let tick = if picker.ticked[i] { "[x]" } else { "[ ]" };
                let digit = if i < 9 { format!("{}", i + 1) } else { " ".into() };
                // Every prompt says whose it is: built into jazari, or the user's own file.
                let tag = if rule.own { Span::styled("  [yours]", Style::new().fg(Color::Green)) } else { Span::styled("  [built-in]", Style::new().fg(MUTED)) };
                lines.push(row(i == picker.cursor, format!("{digit} {tick} "), rule.title.clone(), Some(tag)));
                // The highlighted skill shows its whole description: when Claude loads it, and when not.
                let (_, description) = crate::skills::front(rule.body());
                let summary = if i == picker.cursor && rule.kind == crate::rules::Kind::Skill && !description.trim().is_empty() {
                    description.split_whitespace().collect::<Vec<_>>().join(" ")
                } else {
                    rule.summary.clone()
                };
                for l in wrap_line(Line::from(dim(summary)), text_width) {
                    let mut spans = vec![Span::raw("        ")];
                    spans.extend(l.spans);
                    lines.push(Line::from(spans));
                }
                if i == picker.cursor {
                    // The scroll keeps two lines from here in view: so here is the entry's end less one.
                    cursor_line = lines.len().saturating_sub(2);
                }
            }
            let footer = match picker.deleting.and_then(|i| picker.library.get(i)) {
                Some(rule) => vec![
                    Line::from(""),
                    Line::from({
                        let warn = Style::new().fg(Color::Yellow).bold();
                        vec![
                            Span::styled(format!("Delete {}? ", rule.title), warn),
                            "y".bold(),
                            Span::styled(" deletes its file, any other key keeps it.", warn),
                        ]
                    }),
                ],
                None => vec![
                    Line::from(""),
                    hint(&[("/new", " writes a new one with Claude, in the highlighted group · "), ("/edit", " edits yours or copies a built-in")]),
                    hint(&[("/delete", " deletes yours · "), ("/versions", " lists earlier versions to restore · "), ("/undo", " brings back the one just deleted")]),
                    Line::from(""),
                    Line::from(dim(format!("Your prompts: {} (one .md file each)", home_relative(&crate::rules::prompts_dir())))),
                    Line::from(dim(format!("Your skills: {} (one folder each)", home_relative(&crate::skills::skills_dir())))),
                    Line::from(dim(format!("A ticked skill is installed to {} when it is missing there", home_relative(&crate::skills::claude_skills_dir())))),
                ],
            };
            (lines, footer, " Launch command ", cursor_line)
        }
        (Some(mode), _) => {
            let mut lines = vec![Line::from(dim(format!("Start {} as:", crate::rules::titles(&picker.chosen())))), Line::from("")];
            for (i, m) in crate::rules::Choice::ALL.into_iter().enumerate() {
                lines.push(row(m == mode, format!("{} ", i + 1), m.title().to_string(), None));
                lines.push(Line::from(dim(format!("    {}", m.summary()))));
            }
            let mut footer = vec![Line::from(""), Line::from(dim("A command applies to new conversations; your choice is remembered."))];
            footer.extend(project_note(picker));
            (lines, footer, " Launch command · 2 of 2 ", 2)
        }
    };
    let body_len = lines.len();
    // Footer lines wrap to the window, so a narrow terminal or a long path cuts nothing off.
    let room = area.width.saturating_sub(4) as usize;
    lines.extend(footer.into_iter().flat_map(|l| wrap_line(l, room)));
    let w = lines.iter().map(|l| l.width() as u16).max().unwrap_or(0) + 4;
    let (w, h) = (w.min(area.width), (lines.len() as u16 + 2).min(area.height));
    let [_, rect, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(w), Constraint::Fill(1)]).areas(area);
    let [_, rect, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(h), Constraint::Fill(1)]).areas(rect);
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(title.bold())
        .title_bottom(window_keys(&rules_picker_border_keys(picker), rect.width));
    let inner = block.inner(rect).inner(Margin { horizontal: 1, vertical: 0 });
    f.render_widget(block, rect);
    // A long library scrolls so the highlighted prompt and its summary stay in view.
    let visible = inner.height as usize;
    let scroll = (cursor_line + 2).saturating_sub(visible).min(body_len.saturating_sub(1));
    let total = lines.len();
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    scrollbar_beside(f, inner, total, scroll, visible);
}

/// The row for "Working with jazari" at the top of the prompts: every launch file starts with it,
/// so it shows as ticked and the cursor never lands on it.
pub(crate) fn locked_jazari_row() -> Line<'static> {
    Line::from(vec![
        Span::raw("    "),
        Span::styled("[x] ", Style::new().fg(MUTED)),
        Span::styled("Working with jazari", Style::new().fg(MUTED).bold()),
        Span::styled(" · always on", Style::new().fg(MUTED)),
    ])
}

/// Where the picker's ticks come from, and what `s` saves them for.
fn project_note(picker: &crate::app::RulesPicker) -> Option<Line<'static>> {
    let p = picker.project.as_ref()?;
    let name = &p.project.name;
    Some(match p.saved {
        Some(_) => hint(&[("", &format!("Ticked: the set saved for {name} · ")), ("/save", &format!(" saves the ticks as the set for {name}"))]),
        None => hint(&[("", &format!("Ticked: your defaults, because {name} has no saved set · ")), ("/save", &format!(" saves the ticks as the set for {name}"))]),
    })
}

/// `path` with the home directory shown as `~`.
fn home_relative(path: &std::path::Path) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    path.strip_prefix(&home).map(|rest| format!("~/{}", rest.display())).unwrap_or_else(|_| path.display().to_string())
}

/// The prompt writer over the picker: the rough idea, a spinner while Claude writes, then the review.
fn draw_prompt_view(f: &mut Frame, area: Rect, view: &crate::prompt_view::PromptView, tick: u64) {
    use crate::prompt_view::Screen as Prompt;
    f.render_widget(Clear, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(view.title().bold())
        .title_bottom(window_keys(&slash_unless(view.takes_text(), crate::keys::ranked(view.keys())), area.width));
    let inner = block.inner(area).inner(Margin { horizontal: 1, vertical: 0 });
    f.render_widget(block, area);
    let status: Vec<Line<'static>> = view
        .warning
        .iter()
        .map(|w| Line::from(w.clone().red()))
        .chain(view.notice.iter().map(|n| Line::from(n.clone().green())))
        .collect();
    match view.screen() {
        Prompt::Idea { idea, name, field } => draw_prompt_idea(f, inner, view.kind(), idea, name, field, status),
        Prompt::Generating { model, secs, revising } => {
            let what = format!("{} the {}", if revising { "Revising" } else { "Writing" }, view.kind().noun());
            let lines = vec![
                Line::from(vec![
                    Span::styled(format!("{} ", SPINNER[(tick / 2 % 4) as usize]), Style::new().fg(ACCENT)),
                    Span::raw(format!("{what} with Claude ({model})… {}:{:02}", secs / 60, secs % 60)),
                ]),
                Line::from(""),
                Line::from(dim("A strong model can take a minute or two. /hide hides this, and Claude keeps working. Esc cancels.")),
            ];
            let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(3), Constraint::Fill(1)]).areas(inner);
            f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), mid);
        }
        Prompt::Review { draft, key, line } => draw_prompt_review(f, inner, view, draft, key, line, status),
    }
}

/// A text field's lines with the cursor drawn as a reversed cell when it is focused.
fn cursor_lines(text: &crate::prompt_view::TextBox, focused: bool) -> Vec<Line<'static>> {
    let cursor = Style::new().add_modifier(Modifier::REVERSED);
    let (mut lines, mut spans, mut buf) = (Vec::new(), Vec::new(), String::new());
    for (i, &c) in text.chars.iter().enumerate() {
        if focused && i == text.cursor {
            spans.push(Span::raw(std::mem::take(&mut buf)));
            spans.push(Span::styled(if c == '\n' { " ".to_string() } else { c.to_string() }, cursor));
            if c != '\n' {
                continue;
            }
        }
        if c == '\n' {
            spans.push(Span::raw(std::mem::take(&mut buf)));
            lines.push(Line::from(std::mem::take(&mut spans)));
        } else {
            buf.push(c);
        }
    }
    spans.push(Span::raw(buf));
    if focused && text.cursor >= text.chars.len() {
        spans.push(Span::styled(" ", cursor));
    }
    lines.push(Line::from(spans));
    lines
}

fn draw_prompt_idea(
    f: &mut Frame,
    area: Rect,
    kind: crate::rules::Kind,
    idea: &crate::prompt_view::TextBox,
    name: &crate::prompt_view::TextBox,
    field: crate::prompt_view::Field,
    status: Vec<Line<'static>>,
) {
    use crate::prompt_view::Field;
    let width = area.width as usize;
    let intro = wrap_line(
        Line::from(dim(if kind == crate::rules::Kind::Skill {
            "Describe the skill you want, in your own words: what Claude should do, and when. Claude writes the skill's \
             SKILL.md (and any scripts it needs), and you review it before it is saved."
        } else {
            "Describe the standing instruction you want, in your own words. Claude turns it into a prompt for your library, \
             and you review it before it is saved."
        })),
        width,
    );
    let status: Vec<Line> = status.into_iter().flat_map(|l| wrap_line(l, width)).collect();
    let [intro_area, _, idea_label, idea_box, _, name_label, name_box, _, buttons, _, status_area, _] = Layout::vertical([
        Constraint::Length(intro.len() as u16),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Max(14),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(status.len() as u16),
        Constraint::Fill(1),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(intro), intro_area);
    let boxed = |focused: bool| Block::bordered().border_type(BorderType::Rounded).border_style(if focused { Style::new().fg(ACCENT) } else { Style::new().fg(MUTED) });
    let labelled = |text: &'static str, focused: bool| Paragraph::new(Span::styled(text, if focused { Style::new().fg(ACCENT).bold() } else { Style::new().bold() }));
    f.render_widget(labelled("Rough idea", field == Field::Idea), idea_label);
    let block = boxed(field == Field::Idea);
    let inner = block.inner(idea_box);
    f.render_widget(block, idea_box);
    let rows: Vec<Line> = cursor_lines(idea, field == Field::Idea).into_iter().flat_map(|l| wrap_line(l, inner.width as usize)).collect();
    // Typing happens at the end, so a long idea shows its last rows.
    let scroll = rows.len().saturating_sub(inner.height as usize) as u16;
    let total = rows.len();
    f.render_widget(Paragraph::new(rows).scroll((scroll, 0)), inner);
    scrollbar_beside(f, inner, total, scroll.into(), inner.height.into());
    f.render_widget(labelled("Name (optional)", field == Field::Name), name_label);
    let block = boxed(field == Field::Name);
    let inner = block.inner(name_box);
    f.render_widget(block, name_box);
    f.render_widget(Paragraph::new(cursor_lines(name, field == Field::Name)), inner);
    let button = |text: &'static str, focused: bool, primary: bool| {
        let style = match (focused, primary) {
            (true, _) => Style::new().fg(Color::Black).bg(ACCENT).bold(),
            (false, true) => Style::new().fg(ACCENT).bold(),
            (false, false) => Style::new().fg(MUTED),
        };
        Span::styled(format!("[ {text} ]"), style)
    };
    let mut row = vec![
        button(if kind == crate::rules::Kind::Skill { "Write skill" } else { "Write prompt" }, field == Field::Submit, true),
        Span::raw("  "),
        button("Cancel", field == Field::Cancel, false),
        Span::raw("   "),
    ];
    row.extend(hint(&[("tab", " moves here · "), ("enter", " presses")]).spans);
    let row = Line::from(row);
    f.render_widget(Paragraph::new(row), buttons);
    f.render_widget(Paragraph::new(status), status_area);
}

/// Markdown as styled lines: headings, bullets, code fences and inline code and bold.
pub(crate) fn markdown_lines(text: &str) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut fenced = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            out.push(Line::from(dim(line.to_string())));
            continue;
        }
        if fenced {
            out.push(Line::from(Span::styled(line.to_string(), Style::new().fg(Color::Green))));
            continue;
        }
        if let Some(h) = line.strip_prefix("# ") {
            out.push(Line::from(Span::styled(h.to_string(), Style::new().fg(ACCENT).bold())));
            continue;
        }
        if let Some(h) = line.strip_prefix("## ").or_else(|| line.strip_prefix("### ")) {
            out.push(Line::from(Span::styled(h.to_string(), Style::new().bold())));
            continue;
        }
        let rest = line.trim_start();
        let indent = " ".repeat(line.len() - rest.len());
        let mut spans = vec![Span::raw(indent)];
        let body = match rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")) {
            Some(item) => {
                spans.push(Span::styled("• ", Style::new().fg(ACCENT)));
                item
            }
            None => rest,
        };
        spans.extend(inline_markdown(body));
        out.push(Line::from(spans));
    }
    out
}

/// `code` in the accent colour and **bold** in bold; everything else as is.
fn inline_markdown(text: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            spans.push(Span::styled(part.to_string(), Style::new().fg(ACCENT)));
            continue;
        }
        for (j, piece) in part.split("**").enumerate() {
            if !piece.is_empty() {
                spans.push(if j % 2 == 1 { Span::styled(piece.to_string(), Style::new().bold()) } else { Span::raw(piece.to_string()) });
            }
        }
    }
    spans
}

fn draw_prompt_review(
    f: &mut Frame,
    area: Rect,
    view: &crate::prompt_view::PromptView,
    draft: &crate::prompt_gen::Draft,
    key: &str,
    line: Option<(crate::prompt_view::LineFor, &crate::prompt_view::TextBox)>,
    status: Vec<Line<'static>>,
) {
    use crate::prompt_view::LineFor;
    let wide = area.width >= 120;
    let side_width = if wide { (area.width * 2 / 5).clamp(44, 70) } else { area.width };
    let w = side_width as usize;
    let skill = view.kind() == crate::rules::Kind::Skill;
    let saved_at = if skill { crate::skills::skills_dir().join(key).join(crate::skills::SKILL_MD) } else { crate::rules::prompts_dir().join(format!("{key}.md")) };
    let mut side: Vec<Line<'static>> = vec![
        Line::from(vec![Span::styled("Saves as ", Style::new().bold()), Span::styled(key.to_string(), Style::new().fg(ACCENT).bold())]),
        Line::from(dim(home_relative(&saved_at))),
    ];
    if skill {
        let changed = view.changed_files();
        side.push(Line::from(""));
        side.push(Line::from(Span::styled("Files changed", Style::new().fg(ACCENT).bold())));
        if changed.is_empty() {
            side.push(Line::from(dim("none yet")));
        }
        for (path, what) in changed {
            side.push(Line::from(vec![Span::styled("• ", Style::new().fg(ACCENT)), Span::raw(path), dim(format!("  {what}"))]));
        }
    }
    let list = |side: &mut Vec<Line<'static>>, heading: &str, items: &[String], numbered: bool, empty: &str| {
        side.push(Line::from(""));
        side.push(Line::from(Span::styled(heading.to_string(), Style::new().fg(ACCENT).bold())));
        if items.is_empty() {
            side.push(Line::from(dim(empty.to_string())));
        }
        for (i, item) in items.iter().enumerate() {
            let mark = if numbered { format!("{}. ", i + 1) } else { "• ".into() };
            side.push(Line::from(vec![Span::styled(mark, Style::new().fg(ACCENT)), Span::raw(item.trim().to_string())]));
        }
    };
    list(&mut side, "What I assumed", &draft.assumptions, false, "nothing beyond the idea");
    list(&mut side, "Questions for you", &draft.questions, true, "none: the idea settled every choice");
    if !draft.questions.is_empty() && line.is_none() {
        side.push(Line::from(dim("Press a question's number to answer it; the answer revises the draft.")));
    }
    if line.is_none() {
        side.push(Line::from(""));
        side.push(Line::from(dim("Press r to ask Claude for a change in your own words.")));
    }
    let key_line = line.filter(|(purpose, _)| !purpose.multiline());
    if let Some((_, text)) = key_line {
        side.push(Line::from(""));
        side.push(Line::from(Span::styled("New name (lowercase letters, digits, hyphens):", Style::new().bold())));
        let mut input = vec![Span::styled("› ", Style::new().fg(ACCENT).bold())];
        input.extend(cursor_lines(text, true).into_iter().flat_map(|l| l.spans));
        side.push(Line::from(input));
    }
    side.extend(status.into_iter().flat_map(|l| [Line::from(""), l]));
    // Feedback and answers get a box of their own across the bottom, like a chat input.
    let area = match line.filter(|(purpose, _)| purpose.multiline()) {
        Some((purpose, text)) => {
            let label = match purpose {
                LineFor::Answer(i) => {
                    let question = draft.questions.get(i).map(|q| q.trim().to_string()).unwrap_or_default();
                    Line::from(vec![Span::styled(format!("Your answer to question {}: ", i + 1), Style::new().fg(ACCENT).bold()), Span::raw(question)])
                }
                _ => Line::from(vec![
                    Span::styled(format!("Ask Claude to change this {}", view.kind().noun()), Style::new().fg(ACCENT).bold()),
                    dim(format!("  {} rewrites the draft from what you write here; you review it before it is saved.", view.model())),
                ]),
            };
            let label = wrap_line(label, area.width as usize);
            let box_width = area.width.saturating_sub(2) as usize;
            let rows: Vec<Line> = cursor_lines(text, true).into_iter().flat_map(|l| wrap_line(l, box_width)).collect();
            let height = (rows.len() as u16).clamp(2, 6) + 2;
            let [rest, _, label_area, box_area] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1), Constraint::Length(label.len() as u16), Constraint::Length(height)]).areas(area);
            f.render_widget(Paragraph::new(label), label_area);
            let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(ACCENT));
            let inner = block.inner(box_area);
            f.render_widget(block, box_area);
            // Typing happens at the end, so a long request shows its last rows.
            let scroll = (rows.len() as u16).saturating_sub(inner.height);
            let total = rows.len();
            f.render_widget(Paragraph::new(rows).scroll((scroll, 0)), inner);
            scrollbar_beside(f, inner, total, scroll.into(), inner.height.into());
            rest
        }
        None => area,
    };
    let side: Vec<Line> = side.into_iter().flat_map(|l| wrap_line(l, w)).collect();
    let [draft_area, side_area] = if wide {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(side_width)]).spacing(2).areas(area)
    } else {
        let rows = (side.len() as u16).min(area.height / 2);
        Layout::vertical([Constraint::Fill(1), Constraint::Length(rows)]).spacing(1).areas(area)
    };
    let file_title = if skill { format!(" {key}/{} ", crate::skills::SKILL_MD) } else { format!(" {key}.md ") };
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title_style(TITLE).title(file_title);
    let inner = block.inner(draft_area).inner(Margin { horizontal: 1, vertical: 0 });
    f.render_widget(block, draft_area);
    let rows: Vec<Line> = markdown_lines(&draft.body).into_iter().flat_map(|l| wrap_line(l, inner.width as usize)).collect();
    view.max_scroll.set((rows.len() as u16).saturating_sub(inner.height));
    let (total, top) = (rows.len(), view.scroll.min(view.max_scroll.get()));
    f.render_widget(Paragraph::new(rows).scroll((top, 0)), inner);
    scrollbar_beside(f, inner, total, top.into(), inner.height.into());
    // The name input is last, so a long side panel keeps it in view.
    let scroll = (side.len() as u16).saturating_sub(side_area.height);
    f.render_widget(Paragraph::new(side).scroll((if key_line.is_some() { scroll } else { 0 }, 0)), side_area);
}

fn rgb(c: crate::badge_art::Rgb) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

/// `c` lightened towards white by `t`, so dark glazes stay visible on a dark terminal.
fn lighten(c: crate::badge_art::Rgb, t: f64) -> Color {
    rgb(crate::badge_art::mix(c, (0xff, 0xff, 0xff), t))
}

fn level_color(level: usize) -> Color {
    match level {
        3 => Color::Rgb(0xe6, 0xb8, 0x3c),
        2 => Color::Rgb(0xc0, 0xc8, 0xd0),
        1 => Color::Rgb(0xcd, 0x7f, 0x32),
        _ => MUTED,
    }
}

/// The badge art's height in rows at most; its width follows the cell shape.
const ART_ROWS: u16 = 22;

/// A cell's height over its width when the terminal doesn't report its size in pixels.
pub const DEFAULT_CELL_ASPECT: f64 = 2.0;

/// A cell's height over its width, from the terminal's size in cells and pixels.
pub fn cell_aspect(size: Option<ratatui::backend::WindowSize>) -> f64 {
    match size {
        Some(s) if s.columns_rows.width > 0 && s.columns_rows.height > 0 && s.pixels.width > 0 && s.pixels.height > 0 => {
            let cell_w = s.pixels.width as f64 / s.columns_rows.width as f64;
            let cell_h = s.pixels.height as f64 / s.columns_rows.height as f64;
            (cell_h / cell_w).clamp(1.2, 3.0)
        }
        _ => DEFAULT_CELL_ASPECT,
    }
}

/// The rank, its progress, and the four achievements with their levels as text, beside the badge art
/// when there is room for it; the art is dropped first so the rows never clip. `cell_aspect` is a
/// cell's height over its width, so the art comes out square.
pub(crate) fn draw_badges(f: &mut Frame, area: Rect, badges: Option<&Badges>, cell_aspect: f64) {
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title_style(TITLE).title(" Badges ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let Some(b) = badges else {
        f.render_widget(Paragraph::new(dim(" Reading your badges…")), inner);
        return;
    };
    let rows = 4 + 3 * b.achievements.len() as u16;
    // A cell is `cell_aspect` times as tall as wide, so that many columns per row is square; the art
    // is never taller than ART_ROWS, so a bigger terminal doesn't stretch it.
    let art_rows = inner.height.min(ART_ROWS).min((inner.width.saturating_sub(50) as f64 / cell_aspect) as u16);
    let text = if art_rows >= 12 {
        let art_cols = (art_rows as f64 * cell_aspect).round() as u16;
        let [art, _, text] = Layout::horizontal([Constraint::Length(art_cols), Constraint::Length(2), Constraint::Min(0)]).areas(inner);
        let [_, art, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(art_rows), Constraint::Fill(1)]).areas(art);
        draw_badge_art(f, art, b.rank.tier);
        text
    } else {
        inner
    };
    let [_, text, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(rows.min(text.height)), Constraint::Fill(1)]).areas(text);
    f.render_widget(Paragraph::new(badge_lines(b, text.width as usize)), text);
}

fn badge_lines(b: &Badges, width: usize) -> Vec<Line<'static>> {
    let palette = crate::badge_art::palette(b.rank.tier);
    // Room for the longest label after a bar, " 1000 subagents to gold".
    let bar_width = width.saturating_sub(26).clamp(10, 40);
    let tokens = crate::badges::fmt_value(b.rank.tokens, "tokens");
    let next = match (b.rank.next, b.rank.next_threshold) {
        (Some(name), Some(at)) => format!("{tokens} · {} to {name}", crate::badges::fmt_value(at - b.rank.tokens, "tokens")),
        _ => format!("{tokens} · top tier"),
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(b.rank.name.to_string(), Style::new().fg(rgb(palette.metal.light)).bold()),
            dim(format!("   rank {} of {}", b.rank.tier + 1, crate::badges::TIERS.len())),
        ]),
        Line::from(vec![
            Span::styled(bar(b.rank.progress, bar_width), Style::new().fg(lighten(palette.field, 0.35))),
            Span::raw(format!(" {:.0}%", b.rank.progress * 100.0)),
        ]),
        Line::from(dim(next)),
        Line::from(""),
    ];
    for a in &b.achievements {
        lines.extend(achievement_lines(a, bar_width));
    }
    lines
}

fn achievement_lines(a: &BadgeLevel, bar_width: usize) -> Vec<Line<'static>> {
    let level = a.level_name.unwrap_or("not yet");
    let progress = match (a.next_level, a.next_threshold) {
        (Some(next), Some(at)) => format!(" {} to {next}", crate::badges::fmt_value((at - a.value).max(0), a.unit)),
        _ => " complete".to_string(),
    };
    vec![
        Line::from(vec![
            Span::styled(format!("{:<16}", a.name), Style::new().bold()),
            Span::styled(format!("{level:<8}"), Style::new().fg(level_color(a.level)).bold()),
            Span::raw(crate::badges::fmt_value(a.value, a.unit)),
        ]),
        Line::from(vec![Span::styled(bar(a.progress, bar_width), Style::new().fg(level_color(a.level + 1))), dim(progress)]),
        Line::from(""),
    ]
}

/// A tier's badge as coloured line segments, built once per tier: the geometry is too costly to
/// rebuild on every frame.
fn badge_segments(tier: usize) -> &'static [CanvasLine] {
    static SEGMENTS: [std::sync::OnceLock<Vec<CanvasLine>>; crate::badge_art::TIERS] = [const { std::sync::OnceLock::new() }; crate::badge_art::TIERS];
    let tier = tier.min(crate::badge_art::TIERS - 1);
    SEGMENTS[tier].get_or_init(|| {
        let badge = crate::badge_art::badge(tier);
        let (metal, field) = (badge.palette.metal, badge.palette.field);
        badge
            .segments()
            .into_iter()
            .map(|((x1, y1), (x2, y2), role)| {
                let color = match role {
                    crate::badge_art::Role::Rim => rgb(metal.mid),
                    crate::badge_art::Role::Band => rgb(metal.light),
                    crate::badge_art::Role::Tile => lighten(field, 0.3),
                };
                CanvasLine { x1, y1, x2, y2, color }
            })
            .collect()
    })
}

/// The tier's badge drawn with braille lines: rim, band ornament and tile outlines.
fn draw_badge_art(f: &mut Frame, area: Rect, tier: usize) {
    let segments = badge_segments(tier);
    let canvas = Canvas::default().marker(Marker::Braille).x_bounds([-1.05, 1.05]).y_bounds([-1.05, 1.05]).paint(|ctx| {
        for line in segments {
            ctx.draw(line);
        }
    });
    f.render_widget(canvas, area);
}

/// The share view over the view it was opened from: the badges beside the post when the terminal is
/// wide enough, above it otherwise. `fallback` stands in for the badges until the share has its own.
fn draw_share(f: &mut Frame, area: Rect, share: &ShareView, fallback: Option<&Badges>, cell_aspect: f64, tick: u64) {
    f.render_widget(Clear, area);
    let [badges, rect] = if area.width >= 140 {
        let post = (area.width * 2 / 5).max(60);
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(post)]).areas(area)
    } else {
        // The rank and achievements' rows plus the border, leaving the post at least 10 rows.
        let rows = (6 + 3 * 4).min(area.height.saturating_sub(10));
        Layout::vertical([Constraint::Length(rows), Constraint::Fill(1)]).areas(area)
    };
    draw_badges(f, badges, share.badges().or(fallback), cell_aspect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(" Share to LinkedIn ".bold())
        .title_bottom(window_keys(&slash_unless(share.takes_text(), crate::keys::ranked(share.keys())), rect.width));
    let inner = block.inner(rect).inner(Margin { horizontal: 1, vertical: 0 });
    f.render_widget(block, rect);
    match share.screen() {
        Screen::Busy(what) => {
            let mut lines = vec![Line::from(vec![Span::styled(format!("{} ", SPINNER[(tick / 2 % 4) as usize]), Style::new().fg(ACCENT)), Span::raw(format!("{what}…"))])];
            if share.drafting() {
                lines.extend([Line::from(""), Line::from(dim("/hide hides this, and Claude keeps working."))]);
            }
            let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(lines.len() as u16), Constraint::Fill(1)]).areas(inner);
            f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).wrap(Wrap { trim: true }), mid);
        }
        Screen::Failed(why) => {
            let lines = vec![Line::from("Couldn't prepare the share.".red().bold()), Line::from(""), Line::from(why.to_string())];
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        }
        Screen::Preview { post, editing, note, warning, notice } => draw_share_preview(f, inner, share, &post, editing, note, warning, notice),
        Screen::Done(done) => {
            let mut lines = vec![Line::from("Shared.".green().bold()), Line::from("")];
            for (name, mark, text) in done.steps() {
                let (sym, style) = match mark {
                    Mark::Done => ("✓", Style::new().fg(Color::Green)),
                    Mark::Skipped => ("–", Style::new().fg(MUTED)),
                    Mark::Failed => ("✗", Style::new().fg(Color::Red)),
                };
                lines.push(Line::from(vec![Span::styled(format!("{sym} "), style.bold()), Span::styled(format!("{name:<10}"), Style::new().bold()), Span::raw(text)]));
            }
            if let Some(url) = done.manual_url() {
                lines.extend([Line::from(""), Line::from(dim("Open this link to post:")), Line::from(url.to_string())]);
            }
            if done.copied == crate::clipboard::Copied::Failed {
                lines.extend([Line::from(""), Line::from(dim("The post:"))]);
                lines.extend(done.post.lines().map(|l| Line::from(l.to_string())));
            }
            let (notice, warning) = share.status();
            lines.extend(warning.map(|w| Line::from(w.to_string().red())).into_iter().chain(notice.map(|n| Line::from(n.to_string().green()))));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_share_preview(f: &mut Frame, area: Rect, share: &ShareView, post: &str, editing: Option<(&[char], usize)>, note: Option<String>, warning: Option<&str>, notice: Option<&str>) {
    let width = area.width as usize;
    let edit_rows = editing.map_or(0, |(t, _)| (t.len() + 7) / width.max(1) + 3) as u16;
    let status: Vec<Line> = warning
        .map(|w| Line::from(w.to_string().red()))
        .into_iter()
        .chain(note.map(|n| Line::from(n.yellow())))
        .chain(notice.map(|n| Line::from(n.to_string().green())))
        .flat_map(|l| wrap_line(l, width))
        .collect();
    let [edit, body, status_area, count] = Layout::vertical([
        Constraint::Length(edit_rows),
        Constraint::Min(3),
        Constraint::Length(status.len() as u16),
        Constraint::Length(1),
    ])
    .areas(area);
    if let Some((chars, cursor)) = editing {
        let (before, at, after): (String, String, String) = (
            chars[..cursor].iter().collect(),
            chars.get(cursor).map_or(" ".to_string(), |c| c.to_string()),
            chars.get(cursor + 1..).map_or(String::new(), |r| r.iter().collect()),
        );
        let lines = vec![
            hint(&[("", "Edit the line · "), ("enter", " keeps it, "), ("esc", " discards it")]),
            Line::from(vec![Span::styled("› ", Style::new().fg(ACCENT).bold()), Span::raw(before), Span::styled(at, Style::new().add_modifier(Modifier::REVERSED)), Span::raw(after)]),
        ];
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), edit);
    }
    let rows: Vec<Line> = post.lines().flat_map(|l| wrap_line(Line::from(l.to_string()), width)).collect();
    share.max_scroll.set((rows.len() as u16).saturating_sub(body.height));
    let (total, top) = (rows.len(), share.scroll.min(share.max_scroll.get()));
    f.render_widget(Paragraph::new(rows).scroll((top, 0)), body);
    scrollbar_beside(f, body, total, top.into(), body.height.into());
    f.render_widget(Paragraph::new(status), status_area);
    let n = post.chars().count();
    let style = if n > crate::share_view::MAX_POST { Style::new().fg(Color::Red).bold() } else { Style::new().fg(MUTED) };
    f.render_widget(Paragraph::new(Span::styled(format!("{n} / {} characters", crate::share_view::MAX_POST), style)).alignment(Alignment::Right), count);
}

fn draw_board(f: &mut Frame, area: Rect, app: &App) {
    let state = &app.board;
    let path = state.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let repo = state
        .path
        .as_ref()
        .and_then(|p| p.parent())
        .and_then(|d| d.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(format!(" Board · {repo} ")).fg(ACCENT));
    let inner = block.inner(area).inner(Margin::new(1, 0));
    f.render_widget(block, area);

    let Some(board) = &state.board else {
        let msg = match &state.read_error {
            Some(e) => vec![Line::from(format!("Couldn't read the board: {e}").red())],
            None => {
                vec![
                    Line::from(format!("No board for {repo} yet.").bold()),
                    Line::from(""),
                    Line::from(dim("Sessions started with the coordination rules create it when they begin work.")),
                    Line::from(vec![dim("Press "), "c".bold(), dim(" and tick Coordination to copy the command that starts one, or run:")]),
                    Line::from("jazari build coordination".fg(ACCENT)),
                ]
            }
        };
        let height = msg.len() as u16;
        let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(height), Constraint::Fill(1)]).areas(inner);
        f.render_widget(Paragraph::new(msg).alignment(Alignment::Center).wrap(Wrap { trim: false }), mid);
        state.max_scroll.set(0);
        return;
    };

    let now = chrono::Local::now().naive_local();
    let stale = crate::board::staleness(board, now);
    let mut lines: Vec<Line> = Vec::new();
    if let Some(e) = &state.read_error {
        lines.push(Line::from(format!("Couldn't re-read the board ({e}); showing the last version.").red()));
    }
    if state.truncated {
        lines.push(Line::from(dim(format!("The board is over {} KB; the rest is not shown.", crate::board::READ_CAP / 1024))));
    }
    lines.push(Line::from(dim(path)));
    lines.push(Line::from(dim("Only sessions started with the coordination rules register here; `c` copies that command.")));
    let tag = |stale: bool, orphan: bool| match (orphan, stale) {
        (true, _) => dim("  [orphan]"),
        (false, true) => dim("  [stale]"),
        _ => Span::raw(""),
    };

    relation_map(&mut lines, board, &stale.agents);
    heading(&mut lines, "Agents", board.agents.len());
    for (a, &is_stale) in board.agents.iter().zip(&stale.agents) {
        let name = if is_stale { dim(a.name.clone()) } else { a.name.clone().bold() };
        lines.push(Line::from(vec![
            Span::raw("  "),
            name,
            Span::raw(format!("  {}", a.task)),
            dim(format!("  last seen {}", a.last_seen)),
            tag(is_stale, false),
        ]));
    }
    heading(&mut lines, "Claims", board.claims.len());
    // An orphan claim is always stale too.
    for ((c, &is_stale), &orphan) in board.claims.iter().zip(&stale.claims).zip(&stale.orphans) {
        let path = if is_stale { dim(c.path.clone()) } else { c.path.clone().bold() };
        lines.push(Line::from(vec![
            Span::raw("  "),
            path,
            Span::raw(format!("  {}", c.agent)),
            dim(format!("  since {}", c.since)),
            tag(is_stale, orphan),
        ]));
    }
    heading(&mut lines, "Decisions", board.decisions.len());
    lines.extend(board.decisions.iter().map(|d| Line::from(format!("  {d}"))));
    heading(&mut lines, "Messages", board.messages.len());
    lines.extend(board.messages.iter().map(|m| Line::from(format!("  {m}"))));
    heading(&mut lines, "Conflicts", board.conflicts.len());
    for c in &board.conflicts {
        // The status already shows as the tag or the styling, so drop its trailing `| status` cell.
        let text = match c.status {
            crate::board::ConflictStatus::Unknown => c.text.clone(),
            _ => c.text.rsplit_once('|').map_or(c.text.as_str(), |(t, _)| t.trim_end()).to_string(),
        };
        lines.push(match c.status {
            crate::board::ConflictStatus::NeedsHuman => Line::from(vec![
                Span::raw("  "),
                Span::styled("NEEDS HUMAN ", Style::new().fg(Color::Yellow).bold()),
                Span::styled(text, Style::new().fg(Color::Yellow)),
            ]),
            crate::board::ConflictStatus::Resolved => Line::from(vec![Span::raw("  "), dim(format!("{text}  (resolved)"))]),
            _ => Line::from(format!("  {text}")),
        });
    }
    heading(&mut lines, "Handoff notes", board.handoffs.len());
    lines.extend(board.handoffs.iter().map(|h| Line::from(format!("  {h}"))));
    if !board.other.is_empty() {
        heading(&mut lines, "Other lines", board.other.len());
        lines.extend(board.other.iter().map(|o| Line::from(dim(format!("  {o}")))));
    }

    // Wrapped here rather than by the Paragraph, so the scroll limit counts exactly the rows drawn.
    let rows: Vec<Line> = lines.into_iter().flat_map(|l| wrap_line(l, inner.width as usize)).collect();
    state.max_scroll.set(rows.len().saturating_sub(inner.height as usize));
    let scroll = state.scroll.min(state.max_scroll.get()) as u16;
    let total = rows.len();
    f.render_widget(Paragraph::new(rows).scroll((scroll, 0)), inner);
    scrollbar_beside(f, inner, total, scroll.into(), inner.height.into());
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

/// The agents as nodes, then who messages whom, who is in conflict and whose claims overlap.
fn relation_map(lines: &mut Vec<Line<'static>>, board: &crate::board::Board, stale: &[bool]) {
    use crate::board::{ConflictStatus, Link};
    let links = crate::board::relations(board);
    lines.push(Line::from(""));
    lines.push(Line::from(vec![Span::styled("Relations", Style::new().fg(ACCENT).bold()), dim(format!("  {} · {}", plural(board.agents.len(), "agent"), plural(links.len(), "link")))]));
    let mut nodes = vec![Span::raw("  ")];
    for (a, &is_stale) in board.agents.iter().zip(stale) {
        let style = if is_stale { Style::new().fg(MUTED) } else { Style::new().fg(Color::Green).bold() };
        nodes.extend([dim("["), Span::styled(format!(" {} ", a.name), style), dim("]  ")]);
    }
    if board.agents.is_empty() {
        nodes.push(dim("(no agents registered)"));
    }
    lines.push(Line::from(nodes));
    let name = |n: &str| if n == "all" { Span::styled("everyone".to_string(), Style::new().italic()) } else { Span::styled(n.to_string(), Style::new().bold()) };
    for r in &links {
        let (arrow, style) = match &r.link {
            Link::Messages(n) => (format!(" ──✉ {n}──▶ "), Style::new().fg(ACCENT)),
            Link::Conflict(status) => {
                let (what, color) = match status {
                    ConflictStatus::NeedsHuman => ("needs human", Color::Yellow),
                    ConflictStatus::Resolved => ("resolved", MUTED),
                    _ => ("open", Color::Red),
                };
                (format!(" ◀──✗ conflict, {what}──▶ "), Style::new().fg(color))
            }
            Link::Overlap(path) => (format!(" ◀┄┄ both claim {path} ┄┄▶ "), Style::new().fg(Color::Yellow)),
        };
        lines.push(Line::from(vec![Span::raw("  "), name(&r.from), Span::styled(arrow, style), name(&r.to)]));
    }
    let linked = |n: &str| links.iter().any(|r| r.from == n || r.to == n);
    let alone: Vec<&str> = board.agents.iter().map(|a| a.name.as_str()).filter(|n| !linked(n)).collect();
    if !alone.is_empty() && !links.is_empty() {
        lines.push(Line::from(dim(format!("  no links: {}", alone.join(", ")))));
    } else if links.is_empty() && !board.agents.is_empty() {
        lines.push(Line::from(dim("  no messages, conflicts or overlapping claims yet")));
    }
}

/// Splits a line into rows of at most `width` columns, breaking after whitespace where it can and
/// mid-word only when a word is wider than a row. Whitespace that falls at a break is dropped.
pub(crate) fn wrap_line(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let base = line.style;
    let mut rows: Vec<Vec<(String, Style, usize)>> = vec![Vec::new()];
    let (mut used, mut brk) = (0, None);
    for g in line.spans.iter().flat_map(|s| s.styled_graphemes(base)) {
        let w = Span::raw(g.symbol).width();
        let space = g.symbol.chars().all(char::is_whitespace);
        if used + w > width && used > 0 {
            if space {
                (used, brk) = (0, None);
                rows.push(Vec::new());
                continue;
            }
            // Carry the word in progress to the next row when the row has a break before it.
            let row = rows.last_mut().unwrap();
            let carry = match brk {
                Some(i) if i < row.len() => row.split_off(i),
                _ => Vec::new(),
            };
            used = carry.iter().map(|c| c.2).sum();
            brk = None;
            rows.push(carry);
            if used + w > width && used > 0 {
                used = 0;
                rows.push(Vec::new());
            }
        }
        used += w;
        let row = rows.last_mut().unwrap();
        row.push((g.symbol.to_string(), g.style, w));
        if space {
            brk = Some(row.len());
        }
    }
    rows.into_iter()
        .map(|row| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for (sym, style, _) in row {
                match spans.last_mut() {
                    Some(last) if last.style == style => last.content.to_mut().push_str(&sym),
                    _ => spans.push(Span::styled(sym, style)),
                }
            }
            Line::from(spans)
        })
        .collect()
}

/// A board section's heading with its count, and `(none)` under it when empty.
fn heading(lines: &mut Vec<Line<'static>>, name: &str, count: usize) {
    lines.push(Line::from(""));
    lines.push(Line::from(vec![Span::styled(name.to_string(), Style::new().fg(ACCENT).bold()), dim(format!("  {count}"))]));
    if count == 0 {
        lines.push(Line::from(dim("  (none)")));
    }
}

/// A row of the session table.
enum TableItem<'a> {
    /// A group's header: the group, its session count, how many of them work and how many wait
    /// for the founder's answer or approval. A team that works and waits counts for both.
    Header { group: Group, count: usize, active: usize, waiting: usize, folded: bool },
    Session(&'a Session),
}

/// The session table's rows: each group's header, then its sessions unless the group is folded.
/// An empty group gets no header. `listed` is in group order, as [`App::listed`] gives it.
fn table_items<'a>(listed: &[&'a Session], workers_folded: bool) -> Vec<TableItem<'a>> {
    let mut items = Vec::new();
    for group in [Group::You, Group::Jazari] {
        let members: Vec<&Session> = listed.iter().copied().filter(|s| Group::of(s) == group).collect();
        if members.is_empty() {
            continue;
        }
        let folded = group == Group::Jazari && workers_folded;
        let active = members.iter().filter(|s| s.working()).count();
        let waiting = members.iter().filter(|s| matches!(s.status, Status::Question | Status::Approve)).count();
        items.push(TableItem::Header { group, count: members.len(), active, waiting, folded });
        if !folded {
            items.extend(members.into_iter().map(TableItem::Session));
        }
    }
    items
}

/// The table row of the session `id`, counting the header rows above it.
fn item_row(items: &[TableItem], id: Option<&str>) -> Option<usize> {
    items.iter().position(|i| matches!(i, TableItem::Session(s) if Some(s.id.as_str()) == id))
}

/// A group's header row, for example `Your sessions · 5 · 1 active`.
fn group_header(group: Group, count: usize, active: usize, waiting: usize, folded: bool) -> Row<'static> {
    let mut spans = vec![
        Span::styled(format!(" {}", group.name()), Style::new().fg(ACCENT).bold()),
        dim(format!(" · {count} · {active} active")),
    ];
    // A hidden worker that waits for an answer must still be seen.
    if waiting > 0 {
        spans.push(Span::styled(format!(" · {waiting} need you"), Style::new().fg(Color::Magenta).bold()));
    }
    if folded {
        spans.push(dim(" · hidden (w)"));
    }
    Row::new(vec![Cell::from(Line::from(spans))])
}

/// The reason that a session stopped, in a few words for its list row. A prompt that waits has
/// no reason here, because the status column says it, and a team's row has none.
fn row_reason(s: &Session, now: f64, compact_window: Option<u64>) -> Option<String> {
    if s.team().is_some() || s.status.needs_user() {
        return None;
    }
    crate::why::short(s, &crate::why::Ctx { now, resume_on: crate::after_reset::resume_on(), compact_window, prompt: None })
}

fn session_row<'a>(app: &App, s: &'a Session, now: f64) -> Row<'a> {
    let (style, label) = status_style(s.status);
    let running = s.subagents.values().filter(|a| a.running).count();
    let agents = if running > 0 { format!("+{running}") } else { String::new() };
    let context = match s.context(app.compact_window) {
        Some(ctx) => {
            let style = Style::new().fg(ratio_color(ctx.used_ratio()));
            Line::from(vec![
                Span::styled(bar(ctx.used_ratio(), 5), style),
                Span::styled(format!(" {:>6}", fmt_tokens(ctx.left())), style),
            ])
        }
        None => Line::from(""),
    };
    // A worker's role follows its name dimly; the cell cuts it first when the name is long.
    let mut name = vec![Span::styled(format!(" {}", s.name()), Style::new().bold())];
    if let Some(w) = s.worker().filter(|w| !w.role.is_empty()) {
        name.push(dim(format!(" · {}", w.role)));
    }
    name.extend(row_reason(s, now, app.compact_window).map(|r| dim(format!(" · {r}"))));
    // A team shows the work that waits; with no run now, it has no context, time or tokens.
    let mut run = true;
    if let Some(t) = s.team() {
        let waiting: Vec<String> = [(t.queued.len(), "queued"), (t.blocked.len(), "blocked")].into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}")).collect();
        if !waiting.is_empty() {
            name.push(dim(format!(" · {}", waiting.join(" · "))));
        }
        run = t.lead.is_some();
    }
    // Status sits at the right edge so it stays visible when another window covers the left side.
    let row = Row::new(vec![
        Cell::from(Line::from(name)),
        Cell::from(Span::styled(agents, Style::new().fg(ACCENT))),
        Cell::from(Span::styled(s.project(), Style::new().fg(ACCENT))),
        Cell::from(context),
        right_cell(if run { fmt_duration(s.running_secs(now)) } else { String::new() }),
        right_cell(if run { fmt_tokens(s.total_tokens().total()) } else { String::new() }),
        Cell::from(Line::from(vec![
            Span::styled(label, style),
            Span::styled(format!(" {} ", status_glyph(s.status, app.tick)), style),
        ])
        .alignment(Alignment::Right)),
    ]);
    if s.status == Status::Ended { row.style(Style::new().fg(MUTED)) } else { row }
}

fn draw_table(f: &mut Frame, area: Rect, app: &App, listed: &[&Session]) {
    let now = crate::now();
    let items = table_items(listed, app.workers_folded);
    let selected = item_row(&items, app.selected_session().map(|s| s.id.as_str()));
    let rows = items.into_iter().enumerate().map(|(i, item)| match item {
        // A blank line above every group but the first keeps the groups apart.
        TableItem::Header { group, count, active, waiting, folded } => group_header(group, count, active, waiting, folded).top_margin(u16::from(i > 0)),
        TableItem::Session(s) => session_row(app, s, now),
    });
    let widths = [
        Constraint::Fill(1),
        Constraint::Length(3),
        Constraint::Length(18),
        Constraint::Length(13),
        Constraint::Length(5),
        Constraint::Length(8),
        Constraint::Length(13),
    ];
    let sorted_col = match app.sort {
        SortKey::Project => 2,
        SortKey::Context => 3,
        SortKey::Age => 4,
        SortKey::Tokens => 5,
        SortKey::Status => 6,
    };
    let arrow = if app.sort_reversed { "▴" } else { "▾" };
    let header = Row::new([" SESSION", "", "PROJECT", "CONTEXT LEFT", "TIME", "TOKENS", "STATUS"].into_iter().enumerate().map(
        |(i, h)| {
            let span = if i == sorted_col { Span::styled(format!("{h}{arrow}"), Style::new().fg(ACCENT)) } else { Span::raw(h) };
            // Status hugs the right edge, so its header does too.
            if i == 6 { Cell::from(Line::from(vec![span, Span::raw(" ")]).alignment(Alignment::Right)) } else { Cell::from(span) }
        },
    ))
    .style(Style::new().fg(MUTED));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(" Sessions ").fg(ACCENT));
    let len = rows.len();
    let table = styled_table(rows, &widths, block).header(header);
    let mut state = TableState::default().with_selected(selected);
    f.render_stateful_widget(table, area, &mut state);
    // Borders and header take three rows.
    scrollbar(f, area, len, state.offset(), area.height.saturating_sub(3) as usize);
}

fn usage_spans(u: &TokenUsage) -> Vec<Span<'static>> {
    let kv = |k: &'static str, v: u64| [Span::styled(format!("{k} "), Style::new().fg(MUTED)), Span::raw(format!("{}   ", fmt_tokens(v)))];
    let mut spans = Vec::new();
    spans.extend(kv("in", u.input));
    spans.extend(kv("out", u.output));
    spans.extend(kv("cache read", u.cache_read));
    spans.extend(kv("cache write", u.cache_write));
    spans.push(Span::styled("total ", Style::new().fg(MUTED)));
    spans.push(Span::styled(fmt_tokens(u.total()), Style::new().bold()));
    spans
}

fn label(t: &'static str) -> Span<'static> {
    Span::styled(format!("{t:<9}"), Style::new().fg(ACCENT))
}

/// A line of key hints styled like the footer: each key bold, what it does muted.
fn hint(parts: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, text) in parts {
        if !key.is_empty() {
            spans.push(key.to_string().bold());
        }
        spans.push(dim(text.to_string()));
    }
    Line::from(spans)
}

fn dim(t: impl Into<String>) -> Span<'static> {
    Span::styled(t.into(), Style::new().fg(MUTED))
}

fn session_heading(s: &Session) -> Line<'static> {
    Line::from(vec![Span::styled(format!(" {} ", s.name()), Style::new().bold()), dim(format!("· {} ", s.project()))])
}

fn context_line(s: &Session, app: &App) -> Line<'static> {
    let mut spans = vec![label("context")];
    match s.context(app.compact_window) {
        Some(ctx) => spans.extend(context_spans(&ctx, 20, true)),
        None => spans.push(dim("no API calls yet")),
    }
    Line::from(spans)
}

fn draw_details(f: &mut Frame, area: Rect, s: &Session, why: Option<&crate::why::Why>) {
    let width = area.width.saturating_sub(2) as usize;
    let now = now_line(s, width);
    // A team's row has the id of the run it shows, which `y` copies.
    let id = match s.team() {
        Some(Team { lead: Some(run), .. }) => vec![label("run"), Span::styled(run.clone(), Style::new().fg(Color::Yellow))],
        Some(_) => vec![label("run"), dim("no worker runs now")],
        None => vec![label("id"), Span::styled(s.id.clone(), Style::new().fg(Color::Yellow))],
    };
    let model = s.snapshot.as_ref().and_then(|x| x.model.clone()).or(s.model.clone());
    let model = vec![label("model"), model.map_or_else(|| dim("not known yet"), Span::raw)];
    let mut lines = vec![now, reply_line(s, width), type_line(s), Line::from(id), Line::from(model)];
    lines.extend(why.map(|w| why_line(w, width)));
    lines.extend(flag_line(s));
    lines.extend(channel_line(s));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(session_heading(s));
    // Each line keeps to one row; a long one is cut rather than pushing the others out.
    f.render_widget(Paragraph::new(lines).block(block), area);
}

/// Why the session stopped, in one line: the whole reason when it fits, else the short one.
fn why_line(w: &crate::why::Why, width: usize) -> Line<'static> {
    let room = width.saturating_sub(10);
    let text = if w.reason.chars().count() <= room { w.reason.clone() } else { crate::hook::truncate(&w.short, room) };
    Line::from(vec![label("why"), Span::styled(text, Style::new().fg(w.tone_color()))])
}

/// Who runs the session. For a jazari worker: its role, task and product, and the keys that act
/// on it.
fn type_line(s: &Session) -> Line<'static> {
    if let Some(t) = s.team() {
        let mut spans = vec![label("type"), Span::styled("jazari team", Style::new().fg(Color::Cyan))];
        if t.waiting().is_some() {
            spans.extend([Span::raw("  "), "r".bold(), dim(" answer")]);
        }
        if t.working() {
            spans.extend([Span::raw("  "), "x".bold(), dim(" stop")]);
        }
        spans.extend([Span::raw("  "), "enter".bold(), dim(" roles")]);
        spans.push(Span::raw(format!(" · {}", team_counts(t))));
        return Line::from(spans);
    }
    let Some(w) = s.worker() else { return Line::from(vec![label("type"), Span::raw("you"), dim(" · Claude Code that you started")]) };
    // The keys come before the role, so a narrow pane still shows them.
    let mut spans = vec![label("type"), Span::styled("jazari worker", Style::new().fg(Color::Cyan)), dim(format!(" · task #{}", w.task))];
    match s.status {
        Status::Question | Status::Approve => spans.extend([Span::raw("  "), "r".bold(), dim(" answer")]),
        Status::Active => spans.extend([Span::raw("  "), "x".bold(), dim(" stop")]),
        _ => {}
    }
    if !w.role.is_empty() {
        spans.push(Span::raw(format!(" · {}", w.role)));
    }
    Line::from(spans)
}

/// What the session is doing now, cut to `width`.
fn now_line(s: &Session, width: usize) -> Line<'static> {
    let now = if let Some(text) = limit_wait(s, crate::now(), crate::after_reset::resume_on()) {
        Span::styled(text, Style::new().fg(Color::Yellow))
    } else if !s.detail.is_empty() {
        Span::raw(s.detail.clone())
    } else {
        dim(match s.status {
            Status::Idle => "waiting for your next prompt",
            Status::Ended => "ended",
            _ => "working",
        })
    };
    Line::from(vec![label("now"), Span::styled(crate::hook::truncate(&now.content, width.saturating_sub(10)), now.style)])
}

/// What a session that stopped at the usage limit waits for: the reset, then the usage to drop.
/// Before the reset it says what jazari will do then, while "Resume after the reset" is on (`on`).
fn limit_wait(s: &Session, now: f64, on: bool) -> Option<String> {
    let stop = s.waits_for_reset()?;
    let at = crate::model::fmt_reset(stop.resets_at);
    Some(match crate::after_reset::shown(s, on) {
        Some(plan) if now < stop.resets_at => plan.describe(&s.project()),
        _ if now < stop.resets_at => format!("waits for the usage reset at {at}"),
        _ => format!("usage reset at {at} · waits for the usage to drop"),
    })
}

/// The first line of the session's last reply and how long ago it came, cut to `width`, with
/// the key that shows all of it.
fn reply_line(s: &Session, width: usize) -> Line<'static> {
    let Some(e) = s.last_reply() else { return Line::from(vec![label("reply"), dim("no reply yet")]) };
    let EventKind::Response(text) = &e.kind else { return Line::default() };
    let first = text.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or_default();
    let when = e.at.as_deref().and_then(ago).map(|a| format!(" · {a}")).unwrap_or_default();
    let tail = format!("{when}  o read");
    let room = width.saturating_sub(9 + tail.chars().count());
    Line::from(vec![label("reply"), Span::raw(crate::hook::truncate(first, room)), dim(when), Span::raw("  "), "o".bold(), dim(" read")])
}

/// How many of a team's roles work, and how many tasks wait.
fn team_counts(t: &Team) -> String {
    let active = t.roles.iter().filter(|r| r.active).count();
    format!("{active} of {} roles active · {} queued · {} blocked", t.roles.len(), t.queued.len(), t.blocked.len())
}

/// A team's roles, each with its status and its current or last task, then its queued and blocked
/// tasks: the lines of the Roles box in session details.
fn team_lines(t: &Team) -> Vec<Line<'static>> {
    let indent = || Span::raw(" ".repeat(9));
    let mut lines = Vec::new();
    let width = t.roles.iter().map(|r| role_name(&r.name).chars().count()).max().unwrap_or(0);
    for (i, r) in t.roles.iter().enumerate() {
        let (style, state) = status_style(if r.active { Status::Active } else { Status::Idle });
        let task = match &r.task {
            Some(task) if r.active => Span::raw(format!("#{} {}", task.id, task.title)),
            Some(task) => dim(format!("last #{} {} · {}", task.id, task.title, task.status)),
            None => Span::raw(""),
        };
        let head = if i == 0 { label("roles") } else { indent() };
        lines.push(Line::from(vec![head, Span::raw(format!("{:<width$}  ", role_name(&r.name))), Span::styled(format!("{state:<6}  "), style), task]));
    }
    if t.roles.is_empty() {
        lines.push(Line::from(vec![label("roles"), dim("no worker has run yet")]));
    }
    for (name, tasks) in [("queued", &t.queued), ("blocked", &t.blocked)] {
        lines.extend(task_lines(name, tasks));
    }
    lines
}

/// A team's tasks of one kind.
fn task_lines(name: &'static str, tasks: &[TeamTask]) -> Vec<Line<'static>> {
    if tasks.is_empty() {
        return vec![Line::from(vec![label(name), dim("none")])];
    }
    tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut spans = vec![if i == 0 { label(name) } else { Span::raw(" ".repeat(9)) }, Span::raw(format!("#{} {}", t.id, t.title))];
            if !t.role.is_empty() {
                spans.push(dim(format!(" · {}", t.role)));
            }
            if !t.note.is_empty() {
                let style = if t.waits { Style::new().fg(Color::Magenta) } else { Style::new().fg(MUTED) };
                spans.push(Span::styled(format!(" · {}", t.note), style));
            }
            Line::from(spans)
        })
        .collect()
}

/// Model, permission mode and folder, then the agents by type and the skills the session ran. A
/// team with no run now has none of these; its roles and tasks are in their own box.
fn session_lines(s: &Session, tick: u64, project: Option<&crate::app::ProjectSet>) -> Vec<Line<'static>> {
    if s.team().is_some_and(|t| t.lead.is_none()) {
        return Vec::new();
    }
    run_lines(s, tick, project)
}

/// A team's Roles box: its roles and tasks, scrolled with `J`/`K` while `focused`.
fn draw_roles(f: &mut Frame, area: Rect, t: &Team, scroll: u16, focused: bool) {
    let lines = team_lines(t);
    let inner = area.height.saturating_sub(2);
    let scroll = scroll.min((lines.len() as u16).saturating_sub(inner));
    let hint = if focused { vec![dim(" J/K "), Span::raw("scroll ")] } else { vec![dim(" shift+tab "), Span::raw("scroll here ")] };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused { Style::new().fg(ACCENT) } else { FRAME })
        .title_style(TITLE)
        .title(Line::from(" Roles ").fg(ACCENT))
        .title(Line::from(dim(format!(" {} ", team_counts(t)))).alignment(Alignment::Right))
        .title_bottom(Line::from(vec![dim(" B "), Span::raw("every task ")]))
        .title_bottom(Line::from(hint).alignment(Alignment::Right));
    let len = lines.len();
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)).block(block), area);
    scrollbar(f, area, len, scroll.into(), inner as usize);
}

fn run_lines(s: &Session, tick: u64, project: Option<&crate::app::ProjectSet>) -> Vec<Line<'static>> {
    let sep = || dim("   ·   ");
    let mut about = vec![label("session")];
    if let Some(w) = s.worker() {
        let role = if w.role.is_empty() { String::new() } else { format!(" ({})", w.role) };
        about.extend([Span::styled(format!("jazari worker{role}"), Style::new().fg(Color::Cyan)), dim(format!(" for task #{} in {}", w.task, w.product)), sep()]);
    }
    let model = s.snapshot.as_ref().and_then(|x| x.model.clone()).or(s.model.clone());
    if let Some(m) = model {
        about.extend([dim("model "), Span::raw(m), sep()]);
    }
    if let Some(m) = s.permission_mode.as_ref() {
        about.extend([dim("mode "), Span::raw(m.clone()), sep()]);
    }
    about.push(Span::raw(short_path(&s.cwd)));
    let mut lines = vec![Line::from(about)];
    let mut agents = vec![label("agents"), Span::raw("main "), Span::styled(fmt_tokens(s.stats.tokens.total()), Style::new().bold())];
    let mut by_type: std::collections::BTreeMap<&str, (usize, usize, u64)> = Default::default();
    for a in s.subagents.values() {
        let e = by_type.entry(a.agent_type.as_str()).or_default();
        e.0 += 1;
        e.1 += usize::from(a.running);
        e.2 += a.stats.tokens.total();
    }
    for (agent_type, (count, running, tokens)) in by_type {
        let (mark, mark_style) = if running > 0 {
            (format!("{} {running} running", SPINNER[(tick / 2 % 4) as usize]), Style::new().fg(Color::Green))
        } else {
            ("✓".to_string(), Style::new().fg(MUTED))
        };
        let count = if count > 1 { format!(" ×{count}") } else { String::new() };
        agents.extend([dim(" · "), Span::raw(format!("{agent_type}{count} ")), Span::styled(format!("{mark} "), mark_style), Span::raw(fmt_tokens(tokens))]);
    }
    lines.push(Line::from(agents));
    if !s.launch_set.is_empty() {
        let mut started = vec![label("started")];
        for (i, (key, why)) in s.launch_set.iter().enumerate() {
            if i > 0 {
                started.push(dim(", "));
            }
            match why {
                Some(why) => started.extend([Span::styled(key.clone(), Style::new().fg(Color::Cyan)), dim(format!(" (added: {why})"))]),
                None => started.push(Span::raw(key.clone())),
            }
        }
        lines.push(Line::from(started));
    } else if let Some((name, keys)) = project.and_then(|p| Some((&p.name, p.keys.as_ref()?))) {
        // jazari didn't start this session, so the project's set is only a likely guess.
        let set = if keys.is_empty() { "only Working with jazari".to_string() } else { keys.join(", ") };
        lines.push(Line::from(vec![label("started"), Span::raw(set), dim(format!("  (project set of {name}, not confirmed)"))]));
    }
    let mut skills_list: Vec<_> = s.all_skills().into_iter().collect();
    skills_list.sort_by(|a, b| b.1.tokens.total().cmp(&a.1.tokens.total()).then(b.1.calls.cmp(&a.1.calls)));
    if !skills_list.is_empty() {
        let mut skills = vec![label("skills")];
        for (i, (name, st)) in skills_list.iter().enumerate() {
            if i > 0 {
                skills.push(dim(", "));
            }
            skills.extend([Span::styled(short_skill(name).to_string(), Style::new().fg(Color::Magenta)), dim(format!(" ×{}", st.calls))]);
        }
        lines.push(Line::from(skills));
    }
    lines
}

/// What the session last posted with `jazari watch say`, and what jazari has waiting for it.
fn channel_line(s: &Session) -> Option<Line<'static>> {
    let mut spans = vec![label("jazari")];
    if let Some(done) = &s.limit_resumed {
        spans.push(dim(done.describe()));
    }
    if let Some(said) = &s.said {
        if spans.len() > 1 {
            spans.push(dim("   ·   "));
        }
        spans.push(Span::raw(format!("says: {said}")));
    }
    let mut waiting = Vec::new();
    if s.waiting > 0 {
        waiting.push(format!("{} message{} waiting", s.waiting, if s.waiting == 1 { "" } else { "s" }));
    }
    if s.stop_requested {
        waiting.push("stop requested".to_string());
    }
    if !waiting.is_empty() {
        if spans.len() > 1 {
            spans.push(dim("   ·   "));
        }
        spans.push(Span::styled(waiting.join(" · "), Style::new().fg(Color::Yellow)));
    }
    (spans.len() > 1).then(|| Line::from(spans))
}

/// The command check's latest finding for the session, in yellow, until the next prompt.
fn flag_line(s: &Session) -> Option<Line<'static>> {
    let flag = s.flag.as_ref()?;
    Some(Line::from(vec![label("check"), Span::styled(flag.clone(), Style::new().fg(Color::Yellow))]))
}

const EVENT_WIDTHS: [Constraint; 6] = [
    Constraint::Length(3),
    Constraint::Length(12),
    Constraint::Length(16),
    Constraint::Length(12),
    Constraint::Fill(1),
    Constraint::Length(8),
];
const EVENT_HEADER: [&str; 6] = ["  #", "TIME", "AGENT", "EVENT", "DETAIL", "TOKENS"];

/// Label and color of an event kind. `last` marks the session's latest reply, its final report.
fn event_style(kind: &EventKind, last: bool) -> (&'static str, Style) {
    match kind {
        EventKind::Prompt(_) => ("› prompt", Style::new().fg(Color::Green).bold()),
        EventKind::Response(_) if last => ("‹ last reply", Style::new().fg(Color::Blue).bold()),
        EventKind::Response(_) => ("‹ reply", Style::new().fg(Color::Blue)),
        EventKind::Skill(_) => ("skill", Style::new().fg(Color::Magenta).bold()),
        EventKind::Agent { .. } => ("agent", Style::new().fg(ACCENT)),
        EventKind::Question { .. } => ("question", Style::new().fg(Color::Yellow)),
        EventKind::Message { .. } => ("› message", Style::new().fg(ACCENT).bold()),
        EventKind::Recap(_) => ("※ recap", Style::new().fg(MUTED)),
    }
}

/// Text on one line, for a table cell.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn agent_state(s: &Session, tool_use_id: &str, result: &Option<String>, tick: u64) -> Span<'static> {
    // Once its report is in it's done; before that, trust the subagent's own hooks.
    let running = result.is_none() && s.subagent_for(tool_use_id).map_or(s.status != Status::Ended, |a| a.running);
    if running {
        Span::styled(format!("running {}", SPINNER[(tick / 2 % 4) as usize]), Style::new().fg(Color::Green))
    } else {
        dim("done ✓")
    }
}

/// Where a message sent from jazari is, in words.
fn message_state(state: MessageState) -> Span<'static> {
    match state {
        MessageState::Waiting => Span::styled("… waiting", Style::new().fg(Color::Yellow).bold()),
        MessageState::Read => dim("read ✓"),
        MessageState::Dropped => Span::styled("dropped", Style::new().fg(Color::Red)),
    }
}

/// One-line summary of an event, for the DETAIL column.
fn event_summary(e: &TimelineEntry, s: &Session, tick: u64) -> Line<'static> {
    match &e.event.kind {
        EventKind::Prompt(text) | EventKind::Response(text) | EventKind::Recap(text) => Line::from(one_line(text)),
        EventKind::Skill(_) => match e.skill_run() {
            Some(r) => Line::from(vec![
                Span::styled(r.name.clone(), Style::new().fg(Color::Magenta)),
                Span::raw(" "),
                via_span(r.via),
                dim(format!("  {} turns · out {}", r.turns, fmt_tokens(r.tokens.output))),
            ]),
            None => Line::from(""),
        },
        EventKind::Agent { agent_type, description, tool_use_id, result, .. } => Line::from(vec![
            Span::styled(format!("{agent_type} "), Style::new().fg(ACCENT)),
            Span::raw(format!("{description}  ")),
            agent_state(s, tool_use_id, result, tick),
        ]),
        EventKind::Question { question, answer } => Line::from(vec![
            Span::raw(format!("{} ", one_line(question))),
            match answer {
                Some(a) => Span::styled(format!("→ {}", one_line(a)), Style::new().fg(Color::Yellow)),
                None => Span::styled("… waiting", Style::new().fg(Color::Yellow).bold()),
            },
        ]),
        EventKind::Message { text, state } => Line::from(vec![Span::raw(format!("{}  ", one_line(text))), message_state(*state)]),
    }
}

/// Tokens shown for an event: a prompt's turn, a skill's window, or a subagent's own transcript.
fn event_tokens(e: &TimelineEntry, s: &Session) -> String {
    let n = match &e.event.kind {
        EventKind::Prompt(_) => e.event.tokens.total(),
        EventKind::Skill(_) => return e.skill_run().map(|r| format!("≈{}", fmt_tokens(r.tokens.total()))).unwrap_or_default(),
        EventKind::Agent { tool_use_id, .. } => s.subagent_for(tool_use_id).map_or(0, |a| a.stats.tokens.total()),
        _ => 0,
    };
    if n > 0 { fmt_tokens(n) } else { String::new() }
}

/// Everything known about one event, for the pane under the timeline.
fn event_detail(e: &TimelineEntry, s: &Session, app: &App) -> Vec<Line<'static>> {
    let text = |t: &str| t.lines().map(|l| Line::from(l.to_string())).collect::<Vec<_>>();
    let mut lines = Vec::new();
    match &e.event.kind {
        EventKind::Prompt(prompt) => {
            let t = &e.event.tokens;
            if t.total() > 0 {
                lines.push(Line::from(vec![label("turn"), dim("tokens "), Span::raw(fmt_tokens(t.total())), dim("   out "), Span::raw(fmt_tokens(t.output))]));
                lines.push(Line::from(""));
            }
            lines.extend(text(prompt));
        }
        EventKind::Response(reply) | EventKind::Recap(reply) => lines.extend(text(reply)),
        EventKind::Skill(_) => {
            if let Some(r) = e.skill_run() {
                let how = match r.via {
                    Via::Tool => "Claude called the Skill tool",
                    Via::Command => "you typed the command",
                };
                lines.push(Line::from(vec![label("skill"), Span::styled(r.name.clone(), Style::new().fg(Color::Magenta).bold()), dim(format!("   {how}"))]));
                lines.push(Line::from(vec![label("turns"), Span::raw(r.turns.to_string())]));
                let mut tokens = vec![label("tokens")];
                tokens.extend(usage_spans(&r.tokens));
                lines.push(Line::from(tokens));
                lines.push(Line::from(dim("≈ tokens of the turns run inside the skill's window")));
            }
        }
        EventKind::Agent { agent_type, description, tool_use_id, model, result } => {
            lines.push(Line::from(vec![label("agent"), Span::styled(agent_type.clone(), Style::new().fg(ACCENT).bold()), Span::raw("  "), agent_state(s, tool_use_id, result, app.tick)]));
            lines.push(Line::from(vec![label("task"), Span::raw(description.clone())]));
            let agent = s.subagent_for(tool_use_id);
            // The subagent's own transcript names the model it ran on; until it has
            // replied, the launch's override is all there is.
            match (agent.and_then(|a| a.stats.model.clone()), model) {
                (Some(m), _) => lines.push(Line::from(vec![label("model"), Span::raw(m)])),
                (None, Some(m)) => lines.push(Line::from(vec![label("model"), Span::raw(m.clone()), dim("  requested")])),
                (None, None) => {}
            }
            if let Some(a) = agent {
                let mut tokens = vec![label("tokens")];
                tokens.extend(usage_spans(&a.stats.tokens));
                lines.push(Line::from(tokens));
                if !a.stats.skills.is_empty() {
                    lines.push(Line::from(vec![label("skills"), Span::styled(skill_names(&a.stats), Style::new().fg(Color::Magenta))]));
                }
            }
            lines.push(Line::from(""));
            match result {
                Some(r) => {
                    lines.push(Line::from(Span::styled("report", Style::new().fg(ACCENT))));
                    lines.extend(text(r));
                }
                None => lines.push(Line::from(dim("No report yet."))),
            }
        }
        EventKind::Question { question, answer } => {
            lines.push(Line::from(Span::styled("question", Style::new().fg(Color::Yellow))));
            lines.extend(text(question));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled("answer", Style::new().fg(Color::Yellow))));
            match answer {
                Some(a) => lines.extend(text(a)),
                None => lines.push(Line::from(dim("Waiting for an answer."))),
            }
        }
        EventKind::Message { text: message, state } => {
            lines.push(Line::from(vec![label("message"), dim("sent from jazari  "), message_state(*state)]));
            lines.push(Line::from(""));
            lines.extend(text(message));
        }
    }
    lines
}

/// Full-screen details of a session: what it is doing, its context, tokens, agents and skills,
/// its subagents (when it has any), then a scrollable history of prompts, replies, skills, subagents and questions with their
/// answers, with the selected event in full underneath.
fn draw_history(f: &mut Frame, area: Rect, app: &App, s: &Session) {
    let all = s.timeline();
    let events = app.history(s);
    let total = s.total_tokens();
    let about = session_lines(s, app.tick, app.project_sets.get(&s.cwd));
    // A team with no run now has no context, tokens or history to show, only its roles.
    let run = s.team().is_none_or(|t| t.lead.is_some());
    let summary_height = if run { 6 } else { 3 } + about.len() as u16;
    let roles_height = match s.team() {
        None => 0,
        Some(_) if !run => area.height.saturating_sub(summary_height),
        Some(t) => (team_lines(t).len() as u16 + 2).min((area.height / 4).max(5)),
    };
    let [summary, roles, agents, list, detail] = Layout::vertical([
        Constraint::Length(summary_height),
        Constraint::Length(roles_height),
        Constraint::Length(if run { subagents_height(s, area.height) } else { 0 }),
        Constraint::Min(if run { 6 } else { 0 }),
        Constraint::Percentage(if run { 40 } else { 0 }),
    ])
    .areas(area);
    if let Some(t) = s.team() {
        draw_roles(f, roles, t, app.roles_scroll, app.scrolls_roles());
    }
    if !run {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(FRAME).title_style(TITLE)
            .title(session_heading(s))
            .title(Line::from(" Details ").fg(ACCENT).alignment(Alignment::Right));
        f.render_widget(Paragraph::new(now_line(s, summary.width.saturating_sub(2) as usize)).block(block), summary);
        return;
    }
    let selected_agent = events.get(app.history_scroll.min(events.len().saturating_sub(1))).and_then(|e| match &e.event.kind {
        EventKind::Agent { tool_use_id, .. } => Some(tool_use_id.as_str()),
        _ => None,
    });
    if agents.height > 0 {
        draw_subagents(f, agents, s, selected_agent, app.tick, app.compact_window);
    }

    let mut tokens = vec![label("tokens")];
    tokens.extend(usage_spans(&total));
    let mut counts = vec![label("history")];
    let mut filter = HistoryFilter::All.next();
    while filter != HistoryFilter::All {
        if counts.len() > 1 {
            counts.push(dim("  ·  "));
        }
        let n = all.iter().filter(|e| filter.matches(&e.event.kind)).count();
        counts.extend([Span::styled(n.to_string(), Style::new().bold()), dim(format!(" {}", filter.label()))]);
        filter = filter.next();
    }
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(session_heading(s))
        .title(Line::from(" Details ").fg(ACCENT).alignment(Alignment::Right));
    let mut lines = vec![now_line(s, summary.width.saturating_sub(2) as usize), context_line(s, app), Line::from(tokens)];
    lines.extend(about);
    lines.push(Line::from(counts));
    f.render_widget(Paragraph::new(lines).block(block), summary);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(" History ").fg(ACCENT))
        .title(Line::from(dim(format!(" showing {} · {} events ", app.history_filter.label(), events.len()))).alignment(Alignment::Right));
    let detail_block = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title_style(TITLE);
    if events.is_empty() {
        let msg = if all.is_empty() {
            "Nothing in this session yet."
        } else { "No events of this kind. Press f to change the filter." };
        f.render_widget(Paragraph::new(dim(msg)).alignment(Alignment::Center).block(block), list);
        f.render_widget(detail_block, detail);
        return;
    }

    // Newest first, numbered in the order they happened.
    let last_reply = s.last_reply();
    let is_last = |e: &TimelineEntry| last_reply.is_some_and(|r| std::ptr::eq(r, e.event));
    let rows: Vec<Row> = events
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let (kind, kind_style) = event_style(&e.event.kind, is_last(e));
            let agent_style = if e.agent == MAIN_AGENT { Style::new() } else { Style::new().fg(ACCENT) };
            Row::new(vec![
                Cell::from(dim(format!("{:>3}", events.len() - i))),
                Cell::from(Span::raw(fmt_local(e.event.at.as_deref()))),
                Cell::from(Span::styled(e.agent.to_string(), agent_style)),
                Cell::from(Span::styled(kind, kind_style)),
                Cell::from(event_summary(e, s, app.tick)),
                right_cell(event_tokens(e, s)),
            ])
        })
        .collect();
    let len = rows.len();
    let table = styled_table(rows, &EVENT_WIDTHS, block).header(Row::new(EVENT_HEADER).style(Style::new().fg(MUTED)));
    let scroll = app.history_scroll.min(len - 1);
    render_scrolled(f, table, list, len, scroll);

    let e = &events[scroll];
    let (kind, kind_style) = event_style(&e.event.kind, is_last(e));
    let detail_block = detail_block.title(Line::from(vec![
        Span::styled(format!(" {kind} "), kind_style),
        dim(format!("· {} · {} ", e.agent, fmt_local(e.event.at.as_deref()))),
    ]));
    let lines = event_detail(e, s, app);
    // Rough bound: wrapped lines can only add to this, so it never hides the end.
    let scroll = app.detail_scroll.min(lines.len().saturating_sub(1) as u16);
    let hint = if app.scrolls_roles() { vec![dim(" shift+tab "), Span::raw("scroll here ")] } else { vec![dim(" J/K "), Span::raw("scroll ")] };
    let detail_block = detail_block.title_bottom(Line::from(hint).alignment(Alignment::Right));
    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = para.line_count(detail.width.saturating_sub(2));
    f.render_widget(para.scroll((scroll, 0)).block(detail_block), detail);
    scrollbar(f, detail, total, scroll.into(), detail.height.saturating_sub(2).into());
}

/// Renders a bordered table with a header, selecting row `scroll`, plus a scrollbar
/// when the rows overflow.
fn render_scrolled(f: &mut Frame, table: Table<'static>, area: Rect, len: usize, scroll: usize) {
    let scroll = scroll.min(len.saturating_sub(1));
    let mut state = TableState::default().with_selected(Some(scroll));
    f.render_stateful_widget(table, area, &mut state);
    // Borders and header take three rows.
    scrollbar(f, area, len, state.offset(), area.height.saturating_sub(3) as usize);
}

const AGENT_WIDTHS: [Constraint; 10] = [
    Constraint::Length(3),
    Constraint::Length(12),
    Constraint::Length(16),
    Constraint::Fill(3),
    Constraint::Fill(1),
    Constraint::Fill(1),
    Constraint::Length(9),
    Constraint::Length(7),
    Constraint::Length(13),
    Constraint::Length(7),
];
const AGENT_HEADER: [&str; 10] =
    ["  #", "STARTED", "AGENT", "TASK", "LAUNCHED BY", "SKILLS RUN", "STATUS", "USED", "CONTEXT", "LEFT"];

/// Skill name without its plugin prefix, so `compound-engineering:ce-plan` fits as `ce-plan`.
fn short_skill(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// `ce-plan, ce-work ×2` for the skills one agent invoked itself.
fn skill_names(stats: &crate::model::TranscriptStats) -> String {
    let names: Vec<String> = stats
        .skills
        .iter()
        .map(|(name, st)| {
            let name = short_skill(name);
            if st.calls > 1 { format!("{name} ×{}", st.calls) } else { name.to_string() }
        })
        .collect();
    if names.is_empty() { "—".into() } else { names.join(", ") }
}

/// Gauge and tokens-left cells; context is measured against each agent's own auto-compact point.
fn context_cells(ctx: Option<ContextInfo>) -> [Cell<'static>; 2] {
    match ctx {
        Some(ctx) => {
            let style = Style::new().fg(ratio_color(ctx.used_ratio()));
            let approx = if ctx.estimated { "≈" } else { "" };
            [
                Cell::from(Line::from(vec![
                    Span::styled(bar(ctx.used_ratio(), 6), style),
                    Span::styled(format!(" {approx}{:.0}%", ctx.used_ratio() * 100.0), style.bold()),
                ])),
                right_cell(fmt_tokens(ctx.left())),
            ]
        }
        None => [Cell::from(dim("—")), right_cell("—")],
    }
}

/// Rows the Subagents pane takes in session details: none without subagents, otherwise the main
/// agent and the subagents, up to about a sixth of the screen, plus borders and header.
fn subagents_height(s: &Session, area_height: u16) -> u16 {
    if s.subagents.is_empty() {
        return 0;
    }
    let rows = (s.subagents.len() + 1) as u16;
    rows.min((area_height / 6).max(2)) + 3
}

/// The main agent and the session's subagents, newest first: what launched each one, what it ran,
/// how many tokens it used and how much context it has left. The subagent of the selected history
/// event is highlighted and scrolled into view.
fn draw_subagents(f: &mut Frame, area: Rect, s: &Session, selected: Option<&str>, tick: u64, compact_window: Option<u64>) {
    let mut agents = s.subagents_by_start();
    let total = s.total_tokens().total();
    let in_agents: u64 = agents.iter().map(|(a, _)| a.stats.tokens.total()).sum();
    let running = agents.iter().filter(|(a, _)| a.running).count();
    let share = if total > 0 { in_agents as f64 / total as f64 * 100.0 } else { 0.0 };
    let mut title = vec![Span::styled(" Subagents ", Style::new().fg(ACCENT)), Span::styled(format!("{} launched", agents.len()), Style::new().bold())];
    if running > 0 {
        title.push(Span::styled(format!(" · {running} running"), Style::new().fg(Color::Green)));
    }
    title.extend([dim("  "), Span::raw(fmt_tokens(in_agents)), dim(format!(" tokens ({share:.0}% of session) "))]);

    // The main agent comes first so each subagent can be compared against it.
    let (main_style, _) = status_style(s.status);
    let mut rows = vec![Row::new(
        [
            Cell::from(dim(format!("{:>3}", 0))),
            Cell::from(Span::raw(fmt_local(s.stats.started.as_deref()))),
            Cell::from(Span::styled(MAIN_AGENT, Style::new().bold())),
            Cell::from(Span::raw(s.name())),
            Cell::from(dim("—")),
            Cell::from(Span::styled(skill_names(&s.stats), Style::new().fg(Color::Magenta))),
            Cell::from(Span::styled(format!("{} {}", s.status.as_str(), status_glyph(s.status, tick)), main_style)),
            right_cell(fmt_tokens(s.stats.tokens.total())),
        ]
        .into_iter()
        .chain(context_cells(s.context(compact_window)))
        .collect::<Vec<_>>(),
    )];
    let count = agents.len();
    agents.reverse();
    let mut highlight = None;
    for (i, (a, launched_by)) in agents.iter().enumerate() {
        if selected.is_some() && a.tool_use_id.as_deref() == selected {
            highlight = Some(rows.len());
        }
        let status = if a.running {
            Span::styled(format!("running {}", SPINNER[(tick / 2 % 4) as usize]), Style::new().fg(Color::Green))
        } else {
            dim("done ✓")
        };
        let launched_by = match launched_by {
            Some(skill) => Span::styled(short_skill(skill).to_string(), Style::new().fg(Color::Magenta).bold()),
            None => dim("—"),
        };
        let cells = [
            Cell::from(dim(format!("{:>3}", count - i))),
            Cell::from(Span::raw(fmt_local(a.stats.started.as_deref()))),
            Cell::from(Span::styled(a.agent_type.clone(), Style::new().fg(ACCENT))),
            Cell::from(Span::raw(a.description.clone())),
            Cell::from(launched_by),
            Cell::from(Span::styled(skill_names(&a.stats), Style::new().fg(Color::Magenta))),
            Cell::from(status),
            right_cell(fmt_tokens(a.stats.tokens.total())),
        ];
        rows.push(Row::new(cells.into_iter().chain(context_cells(a.context(compact_window))).collect::<Vec<_>>()));
    }

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(title))
        .title_bottom(Line::from(dim(" context left = tokens before each agent's auto-compact ")).alignment(Alignment::Right));
    let len = rows.len();
    let table = styled_table(rows, &AGENT_WIDTHS, block).header(Row::new(AGENT_HEADER).style(Style::new().fg(MUTED)));
    let mut state = TableState::default().with_selected(highlight);
    f.render_stateful_widget(table, area, &mut state);
    scrollbar(f, area, len, state.offset(), area.height.saturating_sub(3) as usize);
}

fn pane_block(title: &'static str, focused: bool) -> Block<'static> {
    let border = if focused { Style::new().fg(ACCENT) } else { FRAME };
    let title_style = if focused { Style::new().fg(ACCENT).bold() } else { TITLE };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title_style(TITLE)
        .title(Line::from(Span::styled(format!(" {title} "), title_style)))
}

fn fmt_day(day: &str) -> String {
    match chrono::NaiveDate::parse_from_str(day, DAY_FMT) {
        Ok(d) if d == chrono::Local::now().date_naive() => "Today".into(),
        Ok(d) => d.format("%a %b %d").to_string(),
        Err(_) => day.to_string(),
    }
}

/// A day with its year, e.g. "Sep 21, 2026".
pub fn fmt_since(day: &str) -> String {
    chrono::NaiveDate::parse_from_str(day, DAY_FMT).map_or_else(|_| day.to_string(), |d| d.format("%b %-d, %Y").to_string())
}

fn weight(v: i64, max: i64) -> f64 {
    if max <= 0 { 0.0 } else { v as f64 / max as f64 }
}

/// Totals for the period, and a daily chart with one column per day (oldest left).
fn draw_summary(f: &mut Frame, area: Rect, u: &Usage) {
    let sum = &u.summary;
    let mut spans = vec![
        label("tokens"),
        Span::styled(fmt_tokens(sum.total as u64), Style::new().bold()),
        dim("   sessions "),
        Span::raw(sum.sessions.to_string()),
        dim("   per day "),
        Span::raw(fmt_tokens(sum.daily_average() as u64)),
        dim(format!(" over {} days", sum.span_days)),
    ];
    if let Some((day, total)) = &sum.busiest {
        spans.extend([dim("   busiest "), Span::raw(format!("{} ", fmt_day(day))), Span::raw(fmt_tokens(*total as u64))]);
    }
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(Span::styled(format!(" Usage · {} ", u.period_label()), Style::new().fg(ACCENT).bold())));
    let block = match &u.lifetime.since {
        Some(since) => block.title(
            Line::from(vec![
                dim(" all time "),
                Span::styled(crate::model::fmt_count(u.lifetime.total as u64), Style::new().bold()),
                dim(format!(" since {} ", fmt_since(since))),
            ])
            .alignment(Alignment::Right),
        ),
        None => block,
    };
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [text, chart] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);
    f.render_widget(Paragraph::new(Line::from(spans)), text);

    // Zero-filled daily totals, newest last, trimmed to the columns available; each day is
    // repeated so a short period still spans the width.
    let today = chrono::Local::now().date_naive();
    let n = (sum.span_days.max(0) as usize).min(chart.width as usize);
    let per_day = (chart.width as usize).checked_div(n).unwrap_or(1).max(1);
    let series: Vec<u64> = (0..n)
        .rev()
        .flat_map(|back| {
            let day = (today - chrono::Days::new(back as u64)).format(DAY_FMT).to_string();
            let total = u.days.iter().find(|d| d.day == day).map_or(0, |d| d.total.max(0) as u64);
            std::iter::repeat_n(total, per_day)
        })
        .collect();
    f.render_widget(Sparkline::default().data(&series).style(Style::new().fg(ACCENT)), chart);
}

/// Usage browser: a summary of the period on top, its days on the left, and the selected
/// day's (or whole period's) sessions and skills on the right.
fn draw_usage(f: &mut Frame, area: Rect, u: &Usage) {
    let [top, area] = Layout::vertical([Constraint::Length(6), Constraint::Fill(1)]).areas(area);
    draw_summary(f, top, u);
    let [left, right] = Layout::horizontal([Constraint::Length(34), Constraint::Fill(1)]).areas(area);
    let [sessions_area, skills_area] = Layout::vertical([Constraint::Fill(3), Constraint::Fill(2)]).areas(right);

    // Days
    let max_day = u.days.iter().map(|d| d.total).max().unwrap_or(0);
    let all_total: i64 = u.days.iter().map(|d| d.total).sum();
    let mut rows = vec![Row::new(vec![
        Cell::from(Span::styled("Total", Style::new().bold())),
        Cell::from(""),
        right_cell(fmt_tokens(all_total as u64)),
    ])];
    rows.extend(u.days.iter().map(|d| {
        Row::new(vec![
            Cell::from(fmt_day(&d.day)),
            Cell::from(Span::styled(bar(weight(d.total, max_day), 8), Style::new().fg(ACCENT))),
            right_cell(fmt_tokens(d.total as u64)),
        ])
    }));
    let mut title = pane_block("Days", u.focus == Pane::Days);
    if u.syncing {
        title = title.title_bottom(Line::from(dim(" indexing… ")).alignment(Alignment::Right));
    } else if let Some(e) = &u.error {
        title = title.title_bottom(Line::from(Span::styled(format!(" {} ", crate::hook::truncate(e, 28)), Style::new().fg(Color::Red))));
    }
    let widths = [Constraint::Length(11), Constraint::Length(8), Constraint::Fill(1)];
    let len = rows.len();
    let table = styled_table(rows, &widths, title);
    let mut state = TableState::default().with_selected(Some(u.day_index()));
    f.render_stateful_widget(table, left, &mut state);
    scrollbar(f, left, len, state.offset(), left.height.saturating_sub(2) as usize);

    let scope = u.day.as_deref().map(fmt_day).unwrap_or_else(|| u.period_label());

    // Sessions
    let max_s = u.sessions.first().map(|s| s.total).unwrap_or(0);
    let rows = u.sessions.iter().map(|s| {
        Row::new(vec![
            Cell::from(Span::styled(s.project.clone(), Style::new().fg(ACCENT))),
            Cell::from(Span::raw(s.title.clone())),
            Cell::from(Span::raw(s.model.trim_start_matches("claude-").to_string())),
            right_cell(s.turns.to_string()),
            right_cell(if s.skill_runs > 0 { s.skill_runs.to_string() } else { String::new() }),
            right_cell(fmt_tokens(s.output as u64)),
            right_cell(fmt_tokens(s.total as u64)),
            Cell::from(Span::styled(bar(weight(s.total, max_s), 8), Style::new().fg(ACCENT))),
        ])
    });
    let widths = [
        Constraint::Length(18),
        Constraint::Fill(1),
        Constraint::Length(12),
        Constraint::Length(5),
        Constraint::Length(6),
        Constraint::Length(7),
        Constraint::Length(7),
        Constraint::Length(8),
    ];
    let header = Row::new(["PROJECT", "TITLE", "MODEL", "TURNS", "SKILLS", "OUT", "TOKENS", ""]).style(Style::new().fg(MUTED));
    let block = pane_block("Sessions", u.focus == Pane::Sessions)
        .title(Line::from(dim(format!(" {scope} · {} ", u.sessions.len()))).alignment(Alignment::Right));
    let sel = (u.focus == Pane::Sessions && !u.sessions.is_empty()).then_some(u.session_idx);
    let len = rows.len();
    let table = styled_table(rows, &widths, block).header(header);
    let mut state = TableState::default().with_selected(sel);
    f.render_stateful_widget(table, sessions_area, &mut state);
    scrollbar(f, sessions_area, len, state.offset(), sessions_area.height.saturating_sub(3) as usize);

    // Skills
    let max_k = u.skills.first().map(|s| s.total).unwrap_or(0);
    let rows = u.skills.iter().map(|s| {
        Row::new(vec![
            Cell::from(Span::styled(s.skill.clone(), Style::new().fg(Color::Magenta).bold())),
            right_cell(s.calls.to_string()),
            right_cell(s.sessions.to_string()),
            right_cell(fmt_tokens(s.output as u64)),
            right_cell(format!("≈{}", fmt_tokens(s.total as u64))),
            Cell::from(Span::styled(bar(weight(s.total, max_k), 8), Style::new().fg(Color::Magenta))),
        ])
    });
    let widths = [
        Constraint::Fill(1),
        Constraint::Length(5),
        Constraint::Length(8),
        Constraint::Length(7),
        Constraint::Length(8),
        Constraint::Length(8),
    ];
    let header = Row::new(["SKILL", "CALLS", "SESSIONS", "OUT", "TOKENS", ""]).style(Style::new().fg(MUTED));
    let block = pane_block("Skills", u.focus == Pane::Skills)
        .title(Line::from(dim(format!(" {scope} · ≈ tokens inside skill windows "))).alignment(Alignment::Right));
    let sel = (u.focus == Pane::Skills && !u.skills.is_empty()).then_some(u.skill_idx);
    let len = rows.len();
    let table = styled_table(rows, &widths, block).header(header);
    let mut state = TableState::default().with_selected(sel);
    f.render_stateful_widget(table, skills_area, &mut state);
    scrollbar(f, skills_area, len, state.offset(), skills_area.height.saturating_sub(3) as usize);
}

/// One session from history: per-day totals and every skill run.
fn draw_drill(f: &mut Frame, area: Rect, u: &Usage) {
    let Some(d) = u.drill.as_ref() else { return };
    let s = &d.session;
    let [summary, list] = Layout::vertical([Constraint::Length(5), Constraint::Min(3)]).areas(area);

    let mut days = vec![label("days")];
    for (i, (day, total)) in d.days.iter().enumerate() {
        if i > 0 {
            days.push(dim("  ·  "));
        }
        days.extend([dim(format!("{} ", fmt_day(day))), Span::raw(fmt_tokens(*total as u64))]);
    }
    let lines = vec![
        Line::from(vec![
            label("session"),
            dim(s.session_id.clone()),
            dim("   model "),
            Span::raw(s.model.clone()),
        ]),
        Line::from(vec![
            label("tokens"),
            Span::styled(fmt_tokens(s.total as u64), Style::new().bold()),
            dim(format!("   out {}   turns {}   skill runs {}", fmt_tokens(s.output as u64), s.turns, d.runs.len())),
        ]),
        Line::from(days),
    ];
    let mut heading = vec![Span::styled(format!(" {} ", s.project), Style::new().bold())];
    if !s.title.is_empty() {
        heading.push(dim(format!("· {} ", s.title)));
    }
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title_style(TITLE).title(Line::from(heading));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), summary);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME).title_style(TITLE)
        .title(Line::from(" Skill runs ").fg(ACCENT));
    if d.runs.is_empty() {
        f.render_widget(Paragraph::new(dim("No skills invoked in this session.")).alignment(Alignment::Center).block(block), list);
        return;
    }
    let max = d.runs.iter().map(|r| r.total).max().unwrap_or(0) as u64;
    let rows: Vec<Row<'static>> = d
        .runs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let turns = r.turns as u32;
            run_row(i, Some(&r.at), &r.agent_type, &r.skill, r.via, turns, r.output as u64, r.total as u64, max)
        })
        .collect();
    let len = rows.len();
    let table = runs_table(rows, block);
    let mut state = TableState::default().with_selected(Some(d.scroll));
    f.render_stateful_widget(table, list, &mut state);
    scrollbar(f, list, len, state.offset(), list.height.saturating_sub(3) as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The column of a scrollbar drawn on the right border of a box `h` rows high.
    fn bar_rows(total: usize, offset: usize, visible: usize, h: u16) -> String {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(10, h)).unwrap();
        t.draw(|f| scrollbar(f, f.area(), total, offset, visible)).unwrap();
        let buf = t.backend().buffer().clone();
        (1..h - 1).map(|y| buf[(9, y)].symbol().to_string()).collect()
    }

    #[test]
    fn the_scrollbar_shows_only_when_the_content_does_not_fit() {
        assert_eq!(bar_rows(10, 0, 10, 12), " ".repeat(10), "everything fits: no bar");
        assert_eq!(bar_rows(5, 0, 10, 12), " ".repeat(10));
        let top = bar_rows(100, 0, 10, 12);
        assert!(top.starts_with('█') && top.ends_with('│'), "{top}");
        let bottom = bar_rows(100, 90, 10, 12);
        assert!(bottom.starts_with('│') && bottom.ends_with('█'), "{bottom}");
        let middle = bar_rows(100, 45, 10, 12);
        assert!(middle.starts_with('│') && middle.ends_with('│') && middle.contains('█'), "{middle}");
        assert!(!top.contains('▲') && !top.contains('↑'), "no arrows");
    }

    #[test]
    fn a_session_stopped_at_the_limit_says_what_it_waits_for_and_then_that_it_went_on() {
        let mut s = Session::new("s1", 0.0);
        s.limit_stop = Some(crate::usage_guard::LimitStop { kind: crate::usage_guard::Kind::FiveHour, resets_at: 1000.0, at: 10.0 });
        (s.stopped, s.idle_cause, s.last_hook) = (true, crate::model::IdleCause::Finished, 20.0);
        assert!(limit_wait(&s, 500.0, true).is_some_and(|t| t.contains("waits for the usage reset at")));
        assert!(limit_wait(&s, 2000.0, true).is_some_and(|t| t.contains("waits for the usage to drop")));
        // The plan that the watcher logged shows before the reset.
        s.cwd = "/x/api".into();
        let stop = s.limit_stop.unwrap();
        s.limit_plan = Some(crate::after_reset::Plan { stop, how: crate::after_reset::How::Fresh("20261205-101010-abcd1234".into()), context_pct: Some(87.0), account: None });
        let t = limit_wait(&s, 500.0, true).unwrap();
        assert!(t.starts_with("starts a fresh session for api at ") && t.ends_with("(context 87%) from 20261205-101010-abcd1234"), "{t}");
        s.limit_plan = Some(crate::after_reset::Plan { stop, how: crate::after_reset::How::Continue, context_pct: Some(30.0), account: None });
        assert!(limit_wait(&s, 500.0, true).is_some_and(|t| t.starts_with("continues api at ")));
        // With "Resume after the reset" off, jazari does nothing then, so no plan shows.
        assert!(limit_wait(&s, 500.0, false).is_some_and(|t| t.starts_with("waits for the usage reset at")));
        assert!(crate::build_ui::resume_lines(std::iter::once(&s), false).is_empty());
        assert_eq!(crate::build_ui::resume_lines(std::iter::once(&s), true).len(), 1);
        assert!(limit_wait(&s, 2000.0, true).is_some_and(|t| t.contains("waits for the usage to drop")), "after the reset the plan is due");
        s.stopped = false;
        assert_eq!(limit_wait(&s, 500.0, true), None, "still in its turn");
        s.limit_resumed = Some(crate::after_reset::Done { stop: s.limit_stop.take().unwrap(), outcome: crate::after_reset::Outcome::Continued });
        let line: String = channel_line(&s).unwrap().spans.iter().map(|x| x.content.to_string()).collect();
        assert!(line.starts_with("jazari") && line.contains("resumed after the usage reset at "), "{line}");
        s.limit_resumed = Some(crate::after_reset::Done { stop, outcome: crate::after_reset::Outcome::Fresh("20261205-101010-abcd1234".into()) });
        let line: String = channel_line(&s).unwrap().spans.iter().map(|x| x.content.to_string()).collect();
        assert!(line.contains("went on in a fresh session from 20261205-101010-abcd1234"), "{line}");
    }

    /// A session in folder `/x/<project>`; a `role` makes it jazari's team row of that product,
    /// with that role working while the row is active.
    fn listed_session(id: &str, project: &str, status: Status, started: f64, role: Option<&str>) -> Session {
        let mut s = Session::new(id, started);
        s.cwd = format!("/x/{project}");
        s.status = status;
        if let Some(role) = role {
            let roles = vec![crate::model::Role { name: role.into(), active: status == Status::Active, task: None }];
            s.origin = crate::model::Origin::Team(Team { product: project.into(), roles, ..Default::default() });
        }
        s
    }

    /// `sessions` sorted by `key` and put in group order, as the session list shows them.
    fn in_list_order(sessions: &[Session], key: SortKey) -> Vec<&Session> {
        let mut list: Vec<&Session> = sessions.iter().collect();
        crate::model::sort_sessions(&mut list, key, false, None);
        crate::model::group_sessions(&mut list);
        list
    }

    fn kinds(items: &[TableItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                TableItem::Header { group, count, active, waiting, folded } => format!("{}:{count}:{active}:{waiting}{}", group.name(), if *folded { ":folded" } else { "" }),
                TableItem::Session(s) => s.id.clone(),
            })
            .collect()
    }

    #[test]
    fn the_session_table_shows_your_sessions_then_jazaris_under_group_headers() {
        let sessions = [
            listed_session("w-idle", "shop", Status::Idle, 1.0, Some("backend engineer")),
            listed_session("mine-idle", "alpha", Status::Idle, 2.0, None),
            listed_session("w-active", "shop", Status::Active, 3.0, Some("tester")),
            listed_session("mine-active", "beta", Status::Active, 4.0, None),
            listed_session("mine-asks", "gamma", Status::Question, 5.0, None),
        ];
        let list = in_list_order(&sessions, SortKey::Status);
        let items = table_items(&list, false);
        assert_eq!(
            kinds(&items),
            ["Your sessions:3:1:1", "mine-active", "mine-asks", "mine-idle", "jazari:2:1:0", "w-active", "w-idle"],
            "each group keeps the chosen sort order"
        );
        // The selected session's row counts the header rows above it.
        assert_eq!(item_row(&items, Some("mine-asks")), Some(2));
        assert_eq!(item_row(&items, Some("w-active")), Some(5));
        assert_eq!(item_row(&items, None), None);

        // Folded, jazari's header keeps its counts and its sessions are gone from the table.
        let folded = table_items(&list, true);
        assert_eq!(kinds(&folded), ["Your sessions:3:1:1", "mine-active", "mine-asks", "mine-idle", "jazari:2:1:0:folded"]);
        assert_eq!(item_row(&folded, Some("w-active")), None);

        // One kind of session still gets its header; an empty group gets none.
        let workers = in_list_order(&sessions[..1], SortKey::Status);
        assert_eq!(kinds(&table_items(&workers, false)), ["jazari:1:0:0", "w-idle"]);
        let mine = in_list_order(&sessions[1..2], SortKey::Status);
        assert_eq!(kinds(&table_items(&mine, false)), ["Your sessions:1:0:0", "mine-idle"]);
        assert!(table_items(&[], false).is_empty());
    }

    #[test]
    fn a_resort_keeps_the_groups_apart() {
        let sessions = [
            listed_session("w", "aaa", Status::Active, 1.0, Some("tester")),
            listed_session("m1", "zzz", Status::Idle, 2.0, None),
            listed_session("m2", "bbb", Status::Active, 3.0, None),
        ];
        let ids = |key| in_list_order(&sessions, key).iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(SortKey::Status), ["m2", "m1", "w"]);
        assert_eq!(ids(SortKey::Project), ["m2", "m1", "w"], "the worker of project aaa stays below the user's sessions");
        assert_eq!(ids(SortKey::Age), ["m1", "m2", "w"]);
    }

    fn text(rows: &[Line]) -> Vec<String> {
        rows.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    #[test]
    fn a_teams_details_list_its_roles_and_the_tasks_that_wait() {
        let task = |id: i64, role: &str, status: &str, note: &str, waits: bool| TeamTask { id, role: role.into(), title: format!("task {id}"), status: status.into(), note: note.into(), waits };
        let team = Team {
            product: "shop".into(),
            lead: Some("run-1".into()),
            roles: vec![
                crate::model::Role { name: "backend engineer".into(), active: true, task: Some(task(7, "backend engineer", "running", "", false)) },
                crate::model::Role { name: "tester".into(), active: false, task: Some(task(6, "tester", "done", "", false)) },
            ],
            queued: (10..15).map(|id| task(id, "", "queued", "", false)).collect(),
            blocked: vec![task(8, "tester", "blocked", "asks: Which SMS provider?", true)],
        };
        assert_eq!(team_counts(&team), "1 of 2 roles active · 5 queued · 1 blocked");
        assert_eq!(text(&team_lines(&team)), [
            "roles    backend engineer  ACTIVE  #7 task 7",
            "         tester            IDLE    last #6 task 6 · done",
            "queued   #10 task 10",
            "         #11 task 11",
            "         #12 task 12",
            "         #13 task 13",
            "         #14 task 14",
            "blocked  #8 task 8 · tester · asks: Which SMS provider?",
        ]);
        let mut s = Session::new("team:shop", 0.0);
        s.origin = crate::model::Origin::Team(team);
        assert_eq!(text(&[type_line(&s)]), ["type     jazari team  r answer  x stop  enter roles · 1 of 2 roles active · 5 queued · 1 blocked"]);

        // With no run now, the details have only the Roles box; the team has no role yet.
        let idle = Team { product: "blog".into(), ..Default::default() };
        assert_eq!(text(&team_lines(&idle)), ["roles    no worker has run yet", "queued   none", "blocked  none"]);
        let mut s = Session::new("team:blog", 0.0);
        s.origin = crate::model::Origin::Team(idle);
        assert!(session_lines(&s, 0, None).is_empty());
    }

    #[test]
    fn wrapping_breaks_at_spaces_and_counts_every_row() {
        // Width alone would say two rows; word wrapping needs three.
        let rows = wrap_line(Line::from("aaaaaa bbbbbb cccccc"), 10);
        assert_eq!(text(&rows), ["aaaaaa ", "bbbbbb ", "cccccc"]);
        assert_eq!(text(&wrap_line(Line::from("abcdefghijkl"), 5)), ["abcde", "fghij", "kl"], "a long word breaks mid-word");
        assert_eq!(text(&wrap_line(Line::from("short"), 10)), ["short"]);
        assert_eq!(text(&wrap_line(Line::from(""), 10)), [""], "an empty line still takes a row");
        assert_eq!(text(&wrap_line(Line::from("ab cd"), 0)), ["a", "b", "c", "d"], "a zero width still makes progress");
    }

    #[test]
    fn wrapping_keeps_each_span_style() {
        let rows = wrap_line(Line::from(vec![Span::raw("  "), "name".bold(), Span::raw(" task text")]), 8);
        assert_eq!(text(&rows), ["  name ", "task ", "text"]);
        assert_eq!(rows[0].spans[1], "name".bold());
        assert!(rows.iter().all(|r| r.width() <= 8));
    }

    fn screen(w: u16, h: u16, draw: impl FnOnce(&mut Frame)) -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(draw).unwrap();
        let buf = term.backend().buffer();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect()).collect()
    }

    #[test]
    fn details_show_the_subagents_and_hide_the_pane_without_them() {
        let mut s = Session::new("s", 0.0);
        assert_eq!(subagents_height(&s, 34), 0, "no subagents, no pane");
        for (id, kind, task, running) in [("a", "Explore", "map the store", false), ("b", "Plan", "plan the cache", true)] {
            let mut a = crate::model::Subagent { agent_type: kind.into(), description: task.into(), tool_use_id: Some(format!("t-{id}")), running, ..Default::default() };
            a.stats.started = Some(if id == "a" { "2026-11-29T10:00:00Z" } else { "2026-11-29T10:05:00Z" }.into());
            s.subagents.insert(id.into(), a);
        }
        assert_eq!(subagents_height(&s, 34), 3 + 3, "the main agent and both subagents fit");
        assert_eq!(subagents_height(&s, 12), 2 + 3, "a short screen keeps two rows");

        let rows = screen(182, 6, |f| draw_subagents(f, f.area(), &s, Some("t-a"), 0, None));
        let row = |needle: &str| rows.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("{needle} missing"));
        assert!(rows[0].contains("Subagents") && rows[0].contains("2 launched") && rows[0].contains("1 running"));
        assert!(row(MAIN_AGENT) < row("plan the cache"), "the main agent comes first");
        assert!(row("plan the cache") < row("map the store"), "newest subagent next");
        assert!(rows[row("Plan")].contains("running") && rows[row("Explore")].contains("done"));
    }

    #[test]
    fn the_open_reply_grows_the_session_box_and_leaves_the_table_header_alone() {
        use crate::model::{Event, EventKind, TokenUsage};
        let mut s = Session::new("s1", 0.0);
        s.cwd = "/work/shop".into();
        let body: Vec<String> = (1..=60).map(|i| format!("Reply line {i}")).collect();
        s.stats.timeline = vec![
            Event { at: Some("2026-11-29T10:00:00Z".into()), kind: EventKind::Prompt("go".into()), tokens: TokenUsage::default() },
            Event { at: Some("2026-11-29T10:09:00Z".into()), kind: EventKind::Response(format!("## Report\n{}", body.join("\n"))), tokens: TokenUsage::default() },
        ];
        let view = crate::reply_view::ReplyView::open(&s).unwrap();
        for (w, h) in [(182, 37), (110, 33)] {
            let draw_with = |reply: Option<&crate::reply_view::ReplyView>| {
                screen(w, h, |f| {
                    let table = |f: &mut Frame, rect: Rect| {
                        f.render_widget(Block::bordered().title(" sessions ").title_bottom(" end of table "), rect);
                        f.render_widget(Paragraph::new("NAME  STATUS  CONTEXT"), Rect { x: rect.x + 1, y: rect.y + 1, width: rect.width - 2, height: 1 });
                    };
                    draw_list_parts(f, f.area(), Some(&s), None, reply, None, table);
                })
            };
            let closed = draw_with(None);
            let open = draw_with(Some(&view));
            assert!(open[0].contains("sessions") && open[1].contains("NAME  STATUS  CONTEXT"), "{w}x{h}: the table header is intact: {:?}", &open[..2]);
            let left = |row: &String| row.chars().take(w as usize / 2).collect::<String>();
            let right = |row: &String| row.chars().skip(w as usize / 2).collect::<String>();
            let title = open.iter().position(|r| left(r).contains("Last reply")).expect("the box has the reply's title");
            assert!(left(&open[title]).contains("esc") && left(&open[title]).contains("close"), "{w}x{h}: the title says how to close");
            assert!(open[title - 1].contains("end of table"), "{w}x{h}: the box sits right under the table: {:?}", open[title - 1]);
            assert!(left(&open[title + 1]).contains("Report"), "{w}x{h}: the reply starts in the box: {:?}", open[title + 1]);
            assert!(open.iter().all(|r| !right(r).contains("Reply line") && !right(r).contains("Report")), "{w}x{h}: the reply stays in the left box");
            assert!(title <= h as usize / 2, "{w}x{h}: the box grew upward to about two thirds of the screen");
            assert!(view.max_scroll.get() > 0, "{w}x{h}: a long reply scrolls");
            assert!(open.iter().any(|r| r.chars().nth(w as usize / 2 - 1) == Some('█')), "{w}x{h}: the scrollbar sits on the box's right edge");
            assert!(open.len() == closed.len() && closed.iter().all(|r| !r.contains("Last reply")), "{w}x{h}: closed, the box is the session box");
        }
    }

    #[test]
    fn the_summary_shows_in_the_list_the_details_and_above_the_reply() {
        use crate::model::{Event, EventKind, IdleCause, TokenUsage};
        let mut s = Session::new("s1", 0.0);
        s.cwd = "/work/shop".into();
        s.stats.timeline = vec![
            Event { at: Some("2026-12-07T10:00:00Z".into()), kind: EventKind::Prompt("go".into()), tokens: TokenUsage::default() },
            Event { at: Some("2026-12-07T10:09:00Z".into()), kind: EventKind::Response("## Report\nThe dark mode switch works.\n\n".to_string() + &"More text.\n".repeat(40)), tokens: TokenUsage::default() },
        ];
        s.set_idle(IdleCause::Finished, 10.0);
        let ctx = crate::why::Ctx { now: crate::now(), resume_on: true, compact_window: None, prompt: None };
        assert_eq!(row_reason(&s, ctx.now, None).as_deref(), Some("done"), "the list row says why in a few words");
        s.set_status(Status::Approve, 11.0);
        assert_eq!(row_reason(&s, ctx.now, None), None, "a waiting prompt is in the status column");
        s.set_idle(IdleCause::Finished, 12.0);
        let why = crate::why::of_session(&s, &ctx);
        assert!(why.is_some());
        let view = crate::reply_view::ReplyView::open(&s).unwrap();
        for (w, h) in [(182, 37), (110, 33)] {
            let draw_with = |reply: Option<&crate::reply_view::ReplyView>| {
                screen(w, h, |f| {
                    let table = |f: &mut Frame, rect: Rect| f.render_widget(Block::bordered().title(" sessions "), rect);
                    draw_list_parts(f, f.area(), Some(&s), why.as_ref(), reply, None, table);
                })
            };
            let left = |rows: &[String]| rows.iter().map(|r| r.chars().take(w as usize / 2).collect::<String>()).collect::<Vec<_>>().join("\n");
            let details = left(&draw_with(None));
            assert!(details.contains("why") && details.contains("It finished its turn."), "{w}x{h}: the details have the reason\n{details}");
            let open = left(&draw_with(Some(&view)));
            let at = |needle: &str| open.find(needle).unwrap_or_else(|| panic!("{w}x{h}: {needle}\n{open}"));
            assert!(at("Why it stopped") < at("Report"), "{w}x{h}: the summary is above the reply\n{open}");
            assert!(!open.contains("To go on"), "{w}x{h}: the field's placeholder says where the next step goes\n{open}");
            assert!(!open.contains("Where the work stands"), "{w}x{h}: the reply under it has the report, so it is not repeated");
        }
    }

    fn list_keys() -> Vec<crate::keys::Key> {
        crate::keys::ranked([("r", "answer (2 waiting)"), ("↑↓", "select"), ("enter", "details"), ("y", "copy name+id"), ("u", "usage"), ("t", "message"), ("D", "disk cleanup"), ("q", "quit")])
    }

    fn line_text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn the_header_shows_the_lock_or_away_mode_and_the_waiting_requests() {
        use crate::instruct::Phone;
        let text = |p: Option<&Phone>, n: usize| gate_spans(p, n).iter().map(|s| s.content.to_string()).collect::<String>();
        let off = Phone { away_until: None, locked: None, failures: 0 };
        assert_eq!(text(Some(&off), 0), "");
        assert_eq!(text(None, 1), " · 1 session request wait");
        let away = Phone { away_until: Some(1_796_600_000.0), ..off.clone() };
        assert!(text(Some(&away), 2).starts_with(" · away until ") && text(Some(&away), 2).ends_with(" · 2 session requests wait"));
        let locked = Phone { locked: Some((0.0, "lost phone".into())), ..away };
        assert_eq!(text(Some(&locked), 0), " · Telegram locked", "the lock wins over away mode");
    }

    #[test]
    fn a_narrow_footer_keeps_the_first_keys_and_ends_with_help() {
        let keys = list_keys();
        let full = line_text(&key_hints(&keys, 500, true));
        assert!(full.trim_end().ends_with("q quit  ? help"), "everything fits, and `? help` comes last: {full:?}");
        assert!(!line_text(&key_hints(&keys, 500, false)).contains("? help"), "in a text box, ? is text");
        for width in [40, 60, 80] {
            let line = key_hints(&keys, width, true);
            let text = line_text(&line);
            assert!(line.width() <= width, "{width}: {text:?}");
            assert!(text.starts_with(" r answer (2 waiting)  "), "the most important key comes first: {text:?}");
            assert!(text.trim_end().ends_with("q quit  ? help"), "quit stays, then `? help`: {text:?}");
            assert!(!text.contains("D disk"), "{width}: the later keys are left out");
        }
    }

    #[test]
    fn the_footer_holds_at_most_eight_keys_and_the_rest_are_behind_help() {
        let mut keys = list_keys();
        keys.insert(7, crate::keys::Key::new("p", "share", 7));
        keys.insert(8, crate::keys::Key::new("b", "board", 8));
        let text = line_text(&key_hints(&keys, 500, true));
        assert!(text.contains("D disk cleanup") && !text.contains("p share") && !text.contains("b board"), "{text:?}");
        assert!(text.trim_end().ends_with("q quit  ? help"), "{text:?}");
    }

    #[test]
    fn the_launch_picker_shows_working_with_jazari_as_always_on() {
        let r = |k: &str, kind| crate::rules::Rule::new(k.into(), format!("{k} title"), format!("{k} summary"), "b".into(), false, kind);
        let library = vec![r("coordination", crate::rules::Kind::Prompt), r("easy-english", crate::rules::Kind::Skill)];
        let picker = crate::app::RulesPicker { library, ticked: vec![true, false], cursor: 0, mode: None, deleting: None, versions: None, restorable: None, project: None };
        for (w, h) in [(182, 37), (110, 33)] {
            let rows = screen(w, h, |f| draw_rules_picker(f, f.area(), &picker));
            let row = |needle: &str| rows.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("{w}x{h}: {needle} missing"));
            assert!(row("[x] Working with jazari · always on") < row("1 [x] coordination title"), "{w}x{h}: the locked row comes first and takes no digit");
        }
    }

    #[test]
    fn the_empty_session_list_shows_the_next_steps() {
        for (w, h) in [(182, 37), (110, 33)] {
            let rows = screen(w, h, |f| draw_empty_with(f, f.area(), true));
            let all = rows.join("\n");
            for needle in ["No sessions yet.", "Next", "B ", "Build view", "jazari build new <name> \"<idea>\"", "jazari build telegram pair"] {
                assert!(all.contains(needle), "{w}x{h}: {needle} missing");
            }
            let col = |needle: &str| rows.iter().find_map(|r| r.find(needle)).unwrap();
            assert_eq!(col("jazari build new"), col("jazari build telegram"), "{w}x{h}: the block keeps one left edge");
        }
        let rows = screen(110, 33, |f| draw_empty_with(f, f.area(), false));
        assert!(!rows.join("").contains("Next"), "without hooks, installing them comes first");
    }

    #[test]
    fn hint_keys_are_bold_and_their_text_muted() {
        let line = hint(&[("", "Edit the line · "), ("enter", " keeps it")]);
        assert_eq!(line.spans, vec![dim("Edit the line · "), "enter".bold(), dim(" keeps it")]);
    }

    #[test]
    fn below_the_minimum_size_only_the_request_for_a_larger_window_is_drawn() {
        let size = |w, h| Rect::new(0, 0, w, h);
        assert!(!too_small(size(MIN_COLS, MIN_ROWS)), "the minimum itself draws the dashboard");
        assert!(!too_small(size(182, 37)) && !too_small(size(110, 33)));
        for (w, h) in [(80, 24), (MIN_COLS, MIN_ROWS - 1), (MIN_COLS - 1, MIN_ROWS), (30, 6), (10, 2), (1, 1), (0, 0)] {
            assert!(too_small(size(w, h)), "{w}x{h}");
            // Drawing the message never panics, at any size.
            let rows = screen(w, h, |f| draw_too_small(f, f.area()));
            let text = rows.join("\n");
            if w >= 60 && h >= 2 {
                assert!(text.contains("Make the window larger"), "{w}x{h}:\n{text}");
                assert!(text.contains(&format!("jazari needs at least {MIN_COLS}×{MIN_ROWS} (now {w}×{h})")), "{w}x{h}:\n{text}");
            }
        }
        // Centered both ways.
        let rows = screen(80, 24, |f| draw_too_small(f, f.area()));
        let row = rows.iter().position(|r| r.contains("Make the window larger")).unwrap();
        assert!((10..=12).contains(&row), "row {row}");
        let col = rows[row].find('M').unwrap();
        assert!((20..=30).contains(&col), "column {col}");
        assert!(rows.iter().filter(|r| !r.trim().is_empty()).count() == 2, "only the two message lines: {rows:?}");
        // A narrow window wraps the message instead of cutting it.
        let narrow = screen(30, 6, |f| draw_too_small(f, f.area())).join(" ");
        assert!(narrow.contains("now") && narrow.contains("30×6"), "{narrow}");
    }

    #[test]
    fn a_window_keys_line_drops_the_lowest_ranked_keys_and_keeps_the_leaving_key_last() {
        let table = crate::keys::ranked([("↑↓", "move"), ("enter", "choose"), ("e", "edit"), ("q/esc", "close")]);
        let text = |w| line_text(&window_keys(&table, w));
        assert_eq!(text(60), " ↑↓ move  enter choose  e edit  q/esc close  ");
        assert_eq!(text(40), " ↑↓ move  enter choose  q/esc close  ", "the lowest-ranked key goes first");
        assert_eq!(text(10), " q/esc close  ", "the leaving key stays when nothing else fits");
        assert_eq!(line_text(&window_keys(&[], 40)), " ");
    }

    /// The rows of a drawn frame, for the popup tests.
    fn rows_of(w: u16, h: u16, draw: impl FnOnce(&mut Frame)) -> String {
        screen(w, h, draw).join("\n")
    }

    fn on_border(rows: &str, needles: &[&str]) {
        for needle in needles {
            assert!(rows.lines().any(|r| r.contains('╰') && r.contains(needle)), "{needle} is not on a bottom border\n{rows}");
        }
    }

    #[test]
    fn the_message_and_stop_windows_show_their_keys_at_the_narrow_size() {
        for (w, h) in [(182, 37), (110, 33)] {
            let mut c = crate::app::Compose::open("s".into(), "api".into());
            c.text = "hello".into();
            let rows = rows_of(w, h, |f| draw_compose(f, f.area(), &c, 0));
            on_border(&rows, &["enter send", "ctrl+v paste image", "esc cancel"]);
            for interrupt in [false, true] {
                let c = crate::app::Control { session: "s".into(), name: "api".into(), interrupt, worker: None };
                let rows = rows_of(w, h, |f| draw_control(f, f.area(), &c));
                on_border(&rows, &[if interrupt { "y interrupt now" } else { "y stop" }, "any key keep it running"]);
            }
        }
    }

    #[test]
    fn the_launch_picker_shows_its_keys_on_each_screen_at_the_narrow_size() {
        let r = |k: &str, kind| crate::rules::Rule::new(k.into(), format!("{k} title"), format!("{k} summary"), "b".into(), false, kind);
        let library = vec![r("coordination", crate::rules::Kind::Prompt), r("easy-english", crate::rules::Kind::Skill)];
        let mut picker = crate::app::RulesPicker { library, ticked: vec![true, false], cursor: 0, mode: None, deleting: None, versions: None, restorable: None, project: None };
        for (w, h) in [(182, 37), (110, 33)] {
            picker.mode = None;
            picker.deleting = None;
            let rows = rows_of(w, h, |f| draw_rules_picker(f, f.area(), &picker));
            on_border(&rows, &["/ commands", "↑↓ move", "space/1-2 tick", "enter next", "esc close"]);
            picker.deleting = Some(0);
            let rows = rows_of(w, h, |f| draw_rules_picker(f, f.area(), &picker));
            on_border(&rows, &["y delete", "any key keep"]);
            picker.deleting = None;
            picker.mode = Some(crate::rules::Choice::ALL[0]);
            let rows = rows_of(w, h, |f| draw_rules_picker(f, f.area(), &picker));
            on_border(&rows, &["/ commands", "enter copy", "esc back"]);
        }
    }

    #[test]
    fn the_prompt_writer_and_the_share_window_show_their_keys_at_the_narrow_size() {
        let env = crate::prompt_view::Env {
            generate: std::sync::Arc::new(|_, _| Err("none".into())),
            save: std::sync::Arc::new(|_, _, _, _| Err("none".into())),
            library: std::sync::Arc::new(Vec::new),
            files: std::sync::Arc::new(|_| Vec::new()),
            model: "sonnet".into(),
            kind: crate::rules::Kind::Prompt,
        };
        let view = crate::prompt_view::PromptView::new(env);
        let dir = crate::share_view::tests::scratch("popup-keys");
        let (env, _) = crate::share_view::tests::env(&dir, "A line.", std::time::Duration::ZERO, crate::clipboard::Copied::Native("pbcopy"));
        let mut share = ShareView::start(env);
        for _ in 0..2000 {
            if !matches!(share.screen(), Screen::Busy(_)) {
                break;
            }
            share.tick();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for (w, h) in [(182, 37), (110, 33)] {
            let rows = rows_of(w, h, |f| draw_prompt_view(f, f.area(), &view, 0));
            on_border(&rows, &["enter write it", "esc cancel"]);
            let rows = rows_of(w, h, |f| draw_share(f, f.area(), &share, None, 2.0, 0));
            on_border(&rows, &["/ commands", "enter share to LinkedIn", "esc cancel"]);
        }
    }
}

