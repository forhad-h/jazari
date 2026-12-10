//! One session's screen, opened with enter on a session in the list: its conversation, the
//! prompt or question that waits for the founder, and the input field. Text typed here talks to
//! the session:
//! - A short answer while a prompt waits answers it: yes, allow, always, no, deny, or an
//!   option's number. An allow still asks for Touch ID in the session's hook.
//! - A whole phrase of a session action runs it: stop, interrupt, details, last reply, copy.
//! - Text that starts with `:` goes to jazari instead.
//! - Any other text is a message to the session, as `t` sends it.

use crate::answer::{Answer, Request};
use crate::model::{EventKind, MessageState, Session, TimelineEntry};
use crate::request::registry;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use std::collections::{BTreeMap, BTreeSet};

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));

/// Where a text typed on the session screen goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// The answer to the waiting prompt.
    Answer(Answer),
    /// The waiting prompt needs the full answer view: a question with several parts, a plan,
    /// or a multi-select.
    OpenAnswer,
    /// A request for jazari.
    Jazari(String),
    /// A message to the session.
    Message(String),
}

/// The session actions whose whole phrase runs the action on this screen.
const ACTIONS: &[&str] = &["session.stop", "session.interrupt", "session.details", "session.reply", "session.copy"];

/// Whether a text is a whole phrase of a session action, such as "stop" or "last reply".
fn is_action(text: &str) -> bool {
    let typed = crate::request::matcher::words(text).join(" ");
    let typed = typed.trim_start_matches("this ").trim_end_matches(" this").trim_end_matches(" it");
    ACTIONS.iter().filter_map(|a| registry::find(a)).flat_map(|a| a.phrases.iter()).any(|p| crate::request::matcher::words(p).join(" ") == typed)
}

/// The answer that a short text gives to a waiting prompt, if it is one.
fn short_answer(text: &str, req: &Request) -> Option<Route> {
    let t = text.trim().to_ascii_lowercase();
    let t = t.trim_start_matches("answer ").trim_end_matches(['.', '!']).trim();
    if req.questions.is_empty() {
        return match t {
            "yes" | "y" | "allow" | "ok" | "approve" => Some(Route::Answer(Answer::Allow)),
            "always" | "always allow" => Some(Route::Answer(Answer::AlwaysAllow)),
            "no" | "n" | "deny" | "reject" => Some(Route::Answer(Answer::Deny)),
            "answer" | "open" => Some(Route::OpenAnswer),
            _ => None,
        };
    }
    if matches!(t, "no" | "deny") {
        return Some(Route::Answer(Answer::Deny));
    }
    // One question with single choice: its option's number picks it.
    match req.questions.as_slice() {
        [q] if !q.multi => {
            let n = t.parse::<usize>().ok()?;
            let label = q.options.get(n.checked_sub(1)?)?;
            Some(Route::Answer(Answer::Choose { answers: BTreeMap::from([(q.question.clone(), label.clone())]), typed: BTreeSet::new() }))
        }
        _ if matches!(t, "answer" | "open") || t.parse::<usize>().is_ok() => Some(Route::OpenAnswer),
        _ => None,
    }
}

/// Where a typed text goes. `waiting` is the prompt that waits; `ended` that the session ended,
/// so text goes to jazari.
pub fn route(text: &str, waiting: Option<&Request>, ended: bool) -> Route {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix(':') {
        return Route::Jazari(rest.trim().to_string());
    }
    if ended {
        return Route::Jazari(text.to_string());
    }
    if let Some(r) = waiting.and_then(|req| short_answer(text, req)) {
        return r;
    }
    if is_action(text) {
        return Route::Jazari(text.to_string());
    }
    Route::Message(text.to_string())
}

fn clock(at: Option<&str>) -> String {
    at.and_then(|a| chrono::DateTime::parse_from_rfc3339(a).ok()).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_else(|| "     ".into())
}

/// The conversation: the founder's prompts, Claude's replies, the questions and jazari's
/// messages, oldest first.
/// How the last reply of a session that stopped working is marked: a coloured bar and a word that
/// say whether it needs the user, finished, or is stuck, and what still runs in the background.
#[derive(Clone, Debug, PartialEq)]
pub struct Last {
    pub color: Color,
    pub label: &'static str,
    /// What still runs, such as `background shell: npm run dev`.
    pub background: Option<String>,
}

/// The colour of what waits for the user, the same amber as the sidebar's.
const NEEDS_YOU: Color = Color::Indexed(214);

/// The mark of the last reply, from why the session stopped. None while the session works, or
/// when nothing about its stop stands out.
pub fn last_mark(s: &Session, why: Option<&crate::why::Why>, now: f64) -> Option<Last> {
    use crate::model::Status;
    use crate::why::Tone;
    if s.status == Status::Active || s.last_reply().is_none() {
        return None;
    }
    let background = s.work(now);
    let (color, label) = match (s.status, why.map(|w| (w.tone, !w.waiting.is_empty()))) {
        (Status::Approve | Status::Question, _) => (NEEDS_YOU, "needs you"),
        (_, Some((Tone::Waiting, _))) => (NEEDS_YOU, "needs you"),
        // A finished turn whose reply asks the user something waits for the user's word.
        (_, Some((Tone::Done | Tone::Idle, true))) => (NEEDS_YOU, "waits for your word"),
        (_, Some((Tone::Stopped, _))) => (Color::Red, "stopped"),
        (_, Some((Tone::Paused, _))) => (Color::Yellow, "paused"),
        (_, Some((Tone::Done, false))) if background.is_some() => (Color::Cyan, "done, work goes on"),
        (_, Some((Tone::Done, false))) => (Color::Green, "done"),
        _ if background.is_some() => (Color::Cyan, "work goes on"),
        _ => return None,
    };
    Some(Last { color, label, background })
}

pub fn conversation(entries: &[TimelineEntry], cards: &[crate::cards::Card], last: Option<&Last>) -> Vec<Line<'static>> {
    let who = |w: &str, c: Color| Span::styled(format!("{w:<7} "), Style::new().fg(c).add_modifier(Modifier::BOLD));
    let mut out = Vec::new();
    // The last reply gets the mark, when the session stopped working.
    let last_reply = entries.iter().rposition(|e| matches!(e.event.kind, EventKind::Response(_)));
    // The cards of `/` commands go between the events, by time.
    let mut cards = cards.iter().peekable();
    for (i, e) in entries.iter().enumerate() {
        if let (Some(mark), true, EventKind::Response(t)) = (last, Some(i) == last_reply, &e.event.kind) {
            if let Some(at) = e.event.at.as_deref() {
                while let Some(c) = cards.next_if(|c| c.at.as_str() < at) {
                    card_lines(c, &mut out);
                }
            }
            marked_reply(e.event.at.as_deref(), t, mark, &mut out);
            continue;
        }
        if let Some(at) = e.event.at.as_deref() {
            while let Some(c) = cards.next_if(|c| c.at.as_str() < at) {
                card_lines(c, &mut out);
            }
        }
        let at = Span::styled(format!("{} ", clock(e.event.at.as_deref())), Style::new().fg(MUTED));
        let (head, text, note) = match &e.event.kind {
            EventKind::Prompt(t) => (who("you", ACCENT), format!("› {t}"), None),
            EventKind::Response(t) => (who("claude", Color::Green), t.clone(), None),
            EventKind::Recap(t) => (who("recap", MUTED), format!("※ {t}"), None),
            EventKind::Question { question, answer } => (who("asked", Color::Yellow), question.clone(), Some(answer.clone().map_or_else(|| "waits".to_string(), |a| format!("→ {a}")))),
            EventKind::Message { text, state } => {
                let state = match state {
                    MessageState::Waiting => "waits",
                    MessageState::Read => "read",
                    MessageState::Dropped => "dropped",
                };
                (who("jazari", ACCENT), format!("› {text}"), Some(state.to_string()))
            }
            _ => continue,
        };
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("").to_string();
        let mut spans = vec![at, head, Span::raw(first)];
        if let Some(n) = note {
            spans.push(Span::styled(format!("   {n}"), Style::new().fg(MUTED)));
        }
        out.push(Line::from(spans));
        for l in lines {
            out.push(Line::from(vec![Span::raw(" ".repeat(14)), Span::raw(l.to_string())]));
        }
    }
    for c in cards {
        card_lines(c, &mut out);
    }
    if out.is_empty() {
        out.push(Line::from(Span::styled("Nothing said yet.", Style::new().fg(MUTED))));
    }
    out
}

/// The last reply of a session that stopped: a coloured bar beside every line, the label on the
/// first line, and what still runs in the background under it.
fn marked_reply(at: Option<&str>, text: &str, mark: &Last, out: &mut Vec<Line<'static>>) {
    let color = Style::new().fg(mark.color);
    out.push(Line::from(vec![
        Span::styled(format!("{} ", clock(at)), Style::new().fg(MUTED)),
        Span::styled(format!("{:<7} ", "claude"), color.add_modifier(Modifier::BOLD)),
        Span::styled(format!("▌ {} ", mark.label), color.add_modifier(Modifier::BOLD | Modifier::REVERSED)),
    ]));
    for l in text.lines() {
        out.push(Line::from(vec![Span::raw(" ".repeat(14)), Span::styled("▌ ", color), Span::raw(l.to_string())]));
    }
    if let Some(bg) = &mark.background {
        out.push(Line::from(vec![Span::raw(" ".repeat(14)), Span::styled("▌ ", color), Span::styled(format!("⚙ still running: {bg}"), Style::new().fg(Color::Cyan))]));
    }
}

/// The spinner line at the end of the conversation while the session works: the spinner, what
/// it does now, for how long, and what runs in the background. None when it does not work.
pub fn working_line(s: &Session, now: f64, tick: u64) -> Option<Line<'static>> {
    const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    if s.status != crate::model::Status::Active {
        return None;
    }
    let mut spans = vec![
        Span::styled(format!("{} ", SPINNER[(tick % 10) as usize]), Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)),
        Span::styled("working", Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)),
        Span::styled(format!(" · {}", crate::ui::fmt_duration(now - s.status_since)), Style::new().fg(MUTED)),
    ];
    // The detail names a tool call or a step. A detail left from waiting, or the background work
    // that `work()` adds below, would contradict or repeat the line.
    let doing = s.detail.lines().next().unwrap_or("").trim();
    let stale = doing.starts_with(crate::model::WAITING) || doing.starts_with("working · ");
    if !doing.is_empty() && !stale {
        spans.push(Span::styled(format!(" · {}", crate::hook::truncate(doing, 100)), Style::new().fg(MUTED)));
    }
    if let Some(bg) = s.work(now) {
        spans.push(Span::styled(format!(" · ⚙ {bg}"), Style::new().fg(Color::Cyan)));
    }
    Some(Line::from(spans))
}

/// A card in the conversation: the command on the first line, then its lines behind a bar.
fn card_lines(c: &crate::cards::Card, out: &mut Vec<Line<'static>>) {
    out.push(Line::from(vec![
        Span::styled(format!("{} ", clock(Some(&c.at))), Style::new().fg(MUTED)),
        Span::styled(format!("{:<7} ", "jazari"), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Span::styled(c.title.clone(), Style::new().fg(ACCENT)),
    ]));
    for l in &c.lines {
        out.push(Line::from(vec![Span::raw(" ".repeat(14)), Span::styled("│ ", Style::new().fg(ACCENT)), Span::raw(l.clone())]));
    }
}

/// The part that waits for the founder: the prompt and the answers to type, or why the
/// dashboard can't answer.
pub fn waiting_lines(req: Option<&Request>, answering_on: bool, ended: bool) -> Option<(String, Vec<Line<'static>>)> {
    let muted = |t: &str| Line::from(Span::styled(t.to_string(), Style::new().fg(MUTED)));
    if ended {
        return Some(("Ended".into(), vec![muted("This session has ended. /id copies its name and id for claude --resume. Text goes to jazari.")]));
    }
    let Some(req) = req else {
        return (!answering_on).then(|| ("Answering is off".into(), vec![muted("Answering from the dashboard is off. Turn it on with: jazari watch answering on")]));
    };
    let mut lines = Vec::new();
    if req.questions.is_empty() {
        lines.push(Line::from(vec![Span::styled(format!("{}: ", req.tool), Style::new().add_modifier(Modifier::BOLD)), Span::raw(req.summary.clone())]));
        let always = if req.rule.is_some() { " · always" } else { "" };
        let check = if crate::presence::on() { "      (yes asks for Touch ID)" } else { "" };
        lines.push(muted(&format!("type: yes{always} · no{check}")));
        return Some(("Waiting for you · permission".into(), lines));
    }
    for q in &req.questions {
        lines.push(Line::from(Span::styled(q.question.clone(), Style::new().add_modifier(Modifier::BOLD))));
        let opts: Vec<String> = q.options.iter().enumerate().map(|(i, o)| format!("{} {o}", i + 1)).collect();
        lines.push(Line::from(opts.join("   ")));
    }
    let how = match req.questions.as_slice() {
        [q] if !q.multi => "type an option's number, or answer for the full view",
        _ => "type answer for the full view",
    };
    lines.push(muted(how));
    Some(("Waiting for you · question".into(), lines))
}

/// The parts under the conversation: the summary of why the session stopped, and the box for the
/// prompt that waits.
pub struct Notes<'a> {
    pub why: Option<&'a crate::why::Why>,
    /// The cards of the `/` commands run on this session.
    pub cards: &'a [crate::cards::Card],
    /// The mark of the last reply, when the session stopped working.
    pub last: Option<Last>,
    /// The spinner line while the session works: what it does now and for how long.
    pub working: Option<Line<'static>>,
    pub waiting: Option<(String, Vec<Line<'static>>)>,
}

/// The screen: a header line, the conversation and the notes under it.
pub fn draw(f: &mut Frame, area: Rect, s: &Session, entries: &[TimelineEntry], notes: Notes, scroll: Option<u16>, last_row: &std::cell::Cell<u16>) {
    let Notes { why, cards, last, working, waiting } = notes;
    let wait_h = waiting.as_ref().map_or(0, |(_, l)| l.len() as u16 + 2);
    // The box that waits for an answer already lists what waits, so the summary leaves that out.
    let why_text = why.map(|w| Paragraph::new(w.lines(crate::why::Parts { stands: true, waiting: waiting.is_none() })).wrap(Wrap { trim: false }));
    // The conversation keeps at least a third of the screen.
    let why_h = why_text.as_ref().map_or(0, |p| (p.line_count(area.width.saturating_sub(4)) as u16 + 2).min(area.height.saturating_sub(wait_h + 1) * 2 / 3));
    let [head, talk, why_area, wait] = Layout::vertical([Constraint::Length(1), Constraint::Min(3), Constraint::Length(why_h), Constraint::Length(wait_h)]).areas(area);
    let status = format!("{:?}", s.status).to_uppercase();
    let header = Line::from(vec![
        Span::styled(format!(" {} ", s.name()), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Span::styled(format!("· {} · {status}", s.project()), Style::new().fg(MUTED)),
    ]);
    f.render_widget(Paragraph::new(header), head);
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(FRAME).title(Span::styled(" Conversation ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)));
    let inner = block.inner(talk);
    f.render_widget(block, talk);
    let mut lines = conversation(entries, cards, last.as_ref());
    if lines.is_empty() {
        let empty = if s.team().is_some() { "No worker has run for this product yet. /details shows its roles and tasks." } else { "Nothing in this session yet." };
        lines.push(Line::from(Span::styled(empty, Style::new().fg(MUTED))));
    }
    if let Some(w) = working {
        lines.push(Line::default());
        lines.push(w);
    }
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = text.line_count(inner.width).min(u16::MAX.into()) as u16;
    let last = rows.saturating_sub(inner.height);
    last_row.set(last);
    let top = scroll.unwrap_or(last).min(last);
    f.render_widget(text.scroll((top, 0)), inner);
    crate::ui::scrollbar(f, talk, rows.into(), top.into(), inner.height.into());
    if let (Some(text), Some(w)) = (why_text, why) {
        let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(w.tone_color())).title(Span::styled(" Summary ", Style::new().fg(w.tone_color()).add_modifier(Modifier::BOLD))).padding(ratatui::widgets::Padding::horizontal(1));
        f.render_widget(text.block(block), why_area);
    }
    if let Some((title, lines)) = waiting {
        let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(Color::Yellow)).title(Span::styled(format!(" {title} "), Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }).block(block), wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answer::Question;

    fn permission() -> Request {
        Request { session: "s1".into(), project: "jazari".into(), tool: "Bash".into(), summary: "git push".into(), detail: String::new(), questions: Vec::new(), rule: None, opened: 0.0, until: 60.0 }
    }

    fn stopped(status: crate::model::Status, reply: &str) -> Session {
        let mut s = Session::new("s1", 1.0);
        s.status = status;
        s.stats.timeline.push(crate::model::Event { at: Some("2026-12-08T10:00:00.000Z".into()), kind: EventKind::Response(reply.into()), tokens: Default::default() });
        s
    }

    fn why(tone: crate::why::Tone, waiting: Vec<String>) -> crate::why::Why {
        crate::why::Why { tone, reason: String::new(), short: String::new(), stands: Vec::new(), waiting, go_on: None }
    }

    #[test]
    fn the_last_reply_is_marked_by_what_it_needs() {
        use crate::model::Status;
        use crate::why::Tone;
        let s = stopped(Status::Idle, "All tests pass.");
        assert_eq!(last_mark(&s, Some(&why(Tone::Done, vec![])), 2.0).map(|m| m.label), Some("done"));
        let asks = why(Tone::Done, vec!["Shall I merge it?".into()]);
        assert_eq!(last_mark(&s, Some(&asks), 2.0).map(|m| (m.label, m.color)), Some(("waits for your word", NEEDS_YOU)));
        assert_eq!(last_mark(&s, Some(&why(Tone::Stopped, vec![])), 2.0).map(|m| m.color), Some(Color::Red));
        let q = stopped(Status::Question, "Which provider?");
        assert_eq!(last_mark(&q, None, 2.0).map(|m| m.label), Some("needs you"));
        let working = stopped(Status::Active, "Working on it.");
        assert_eq!(last_mark(&working, Some(&why(Tone::Done, vec![])), 2.0), None, "nothing is marked while it works");
    }

    #[test]
    fn work_that_goes_on_in_the_background_is_named_under_the_reply() {
        use crate::model::Status;
        let mut s = stopped(Status::Idle, "The server runs.");
        s.stats.background.push((5.0, "npm run dev".into()));
        let mark = last_mark(&s, Some(&why(crate::why::Tone::Done, vec![])), 6.0).unwrap();
        assert_eq!(mark.label, "done, work goes on");
        let entries: Vec<_> = s.timeline();
        let text: Vec<String> = conversation(&entries, &[], Some(&mark)).iter().map(|l| l.to_string()).collect();
        assert!(text.iter().any(|l| l.contains("▌ done, work goes on")), "{text:?}");
        assert!(text.iter().any(|l| l.contains("The server runs.")));
        assert!(text.iter().any(|l| l.contains("still running: background shell: npm run dev")), "{text:?}");
    }

    #[test]
    fn a_working_session_shows_a_spinner_line_with_what_it_does() {
        let mut s = stopped(crate::model::Status::Active, "x");
        s.status_since = 100.0;
        s.detail = "Bash: cargo test".into();
        let line = working_line(&s, 160.0, 3).unwrap().to_string();
        assert!(line.contains("working · 1m · Bash: cargo test"), "{line}");
        s.status = crate::model::Status::Idle;
        assert!(working_line(&s, 160.0, 3).is_none());
    }

    #[test]
    fn the_working_line_never_says_waiting_for_your_prompt() {
        let mut s = stopped(crate::model::Status::Active, "x");
        s.status_since = 100.0;
        for detail in [crate::model::WAITING.to_string(), format!("{} · 2 subagents running", crate::model::WAITING), "working · 2 subagents running".into()] {
            s.detail = detail;
            let line = working_line(&s, 160.0, 3).unwrap().to_string();
            assert!(!line.contains("waiting for your prompt") && !line.contains("working · working"), "{line}");
        }
    }

    #[test]
    fn cards_sit_between_the_events_by_time() {
        let s = stopped(crate::model::Status::Active, "Later reply.");
        let early = crate::cards::Card { at: "2026-12-08T09:00:00.000Z".into(), title: "/info".into(), lines: vec!["first".into()] };
        let entries: Vec<_> = s.timeline();
        let text: Vec<String> = conversation(&entries, &[early], None).iter().map(|l| l.to_string()).collect();
        let card = text.iter().position(|l| l.contains("/info")).unwrap();
        let reply = text.iter().position(|l| l.contains("Later reply.")).unwrap();
        assert!(card < reply, "{text:?}");
    }

    fn question(multi: bool) -> Request {
        let q = Question { question: "Which provider?".into(), options: vec!["Twilio".into(), "Vonage".into()], multi, header: String::new(), descriptions: Vec::new(), previews: Vec::new() };
        Request { questions: vec![q], ..permission() }
    }

    #[test]
    fn answer_yes_answers_the_waiting_prompt() {
        let p = permission();
        assert_eq!(route("answer yes", Some(&p), false), Route::Answer(Answer::Allow));
        assert_eq!(route("yes", Some(&p), false), Route::Answer(Answer::Allow));
        assert_eq!(route("always", Some(&p), false), Route::Answer(Answer::AlwaysAllow));
        assert_eq!(route("deny", Some(&p), false), Route::Answer(Answer::Deny));
        // With no prompt waiting, "yes" is a message.
        assert_eq!(route("yes", None, false), Route::Message("yes".into()));
    }

    #[test]
    fn a_question_takes_an_option_number_or_opens_the_full_view() {
        let q = question(false);
        let Route::Answer(Answer::Choose { answers, .. }) = route("2", Some(&q), false) else { panic!() };
        assert_eq!(answers.get("Which provider?").map(String::as_str), Some("Vonage"));
        assert_eq!(route("3", Some(&q), false), Route::Message("3".into()), "no third option");
        assert_eq!(route("answer", Some(&question(true)), false), Route::OpenAnswer, "a multi-select opens the full view");
    }

    #[test]
    fn other_text_is_a_message_and_a_colon_goes_to_jazari() {
        assert_eq!(route("run the whole suite before you push", None, false), Route::Message("run the whole suite before you push".into()));
        assert_eq!(route(":pause 2h", None, false), Route::Jazari("pause 2h".into()));
        assert_eq!(route("stop", None, false), Route::Jazari("stop".into()), "a session action's whole phrase runs it");
        assert_eq!(route("last reply", None, false), Route::Jazari("last reply".into()));
        assert_eq!(route("stop using the old clock", None, false), Route::Message("stop using the old clock".into()));
        assert_eq!(route("hello", None, true), Route::Jazari("hello".into()), "an ended session takes no messages");
    }

    #[test]
    fn the_waiting_part_says_what_to_type_or_why_it_cant() {
        let (title, lines) = waiting_lines(Some(&permission()), true, false).unwrap();
        assert_eq!(title, "Waiting for you · permission");
        let text: String = lines.iter().flat_map(|l| l.spans.iter().map(|s| s.content.to_string())).collect();
        assert!(text.contains("Bash: git push") && text.contains("type: yes") && !text.contains("Touch ID"), "Touch ID is off: {text}");
        let (title, _) = waiting_lines(None, false, false).unwrap();
        assert_eq!(title, "Answering is off");
        assert!(waiting_lines(None, true, false).is_none());
        assert_eq!(waiting_lines(None, true, true).unwrap().0, "Ended");
    }

    /// A session that stopped at the usage limit after a report that ends with a question.
    fn stopped_session() -> Session {
        use crate::model::{Event, IdleCause, TokenUsage};
        let mut s = Session::new("s1", 0.0);
        s.cwd = "/work/shop".into();
        let at = "2026-12-07T10:00:00Z".to_string();
        let report = "## Report\nThe dark mode switch works.\nThe tests pass.\n\nNext: the docs.\n\nShould I also update the docs?";
        s.stats.timeline = vec![
            Event { at: Some(at.clone()), kind: EventKind::Prompt("add dark mode".into()), tokens: TokenUsage::default() },
            Event { at: Some(at), kind: EventKind::Response(report.into()), tokens: TokenUsage::default() },
        ];
        s.set_idle(IdleCause::Finished, 10.0);
        s.stopped = true;
        s.last_hook = 20.0;
        s.limit_stop = Some(crate::usage_guard::LimitStop { kind: crate::usage_guard::Kind::FiveHour, resets_at: crate::now() + 3600.0, at: 10.0 });
        s
    }

    fn render(s: &Session, w: u16, h: u16) -> Vec<String> {
        let ctx = crate::why::Ctx { now: crate::now(), resume_on: true, compact_window: None, prompt: None };
        let why = crate::why::of_session(s, &ctx);
        let entries: Vec<_> = s.timeline().into_iter().filter(|e| e.agent == crate::model::MAIN_AGENT).collect();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, f.area(), s, &entries, Notes { why: why.as_ref(), cards: &[], last: None, working: None, waiting: None }, None, &std::cell::Cell::new(0))).unwrap();
        let b = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string()).collect()
    }

    #[test]
    fn the_session_screen_shows_why_it_stopped_in_the_summary_order() {
        let s = stopped_session();
        for (w, h) in [(182, 37), (110, 33)] {
            let rows = render(&s, w, h);
            let screen = rows.join("\n");
            let row = |needle: &str| rows.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("{w}x{h}: {needle}\n{screen}"));
            let at = crate::model::fmt_reset(s.limit_stop.unwrap().resets_at);
            assert!(rows[row("Why it stopped")..].iter().any(|r| r.contains(&format!("The window resets at {at}"))), "{w}x{h}\n{screen}");
            let order = [row("Conversation"), row("Summary"), row("Why it stopped"), row("Where the work stands"), row("Waiting for you"), row("1. Should I also update the docs?"), row("To go on")];
            assert!(order.windows(2).all(|p| p[0] < p[1]), "{w}x{h}: {order:?}\n{screen}");
            assert!(screen.contains("jazari wakes this session by itself"), "{w}x{h}\n{screen}");
            assert!(screen.contains("The tests pass.") && !screen.contains("• Should I also"), "{w}x{h}\n{screen}");
            assert!(rows.len() == h as usize && rows[row("To go on")..].iter().all(|r| !r.contains("Waiting for you · ")), "{w}x{h}");
        }
    }

    #[test]
    fn a_working_session_has_no_summary_box() {
        let mut s = stopped_session();
        s.set_status(crate::model::Status::Active, 30.0);
        assert!(!render(&s, 110, 33).join("\n").contains("Why it stopped"));
    }
}
