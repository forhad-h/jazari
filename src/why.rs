//! Why a session or a builder task stopped, paused or went idle, also after it succeeded. The
//! summary has the same shape as a question in `jazari/asks.rs`:
//!
//! 1. The reason, from jazari's own records: the usage events, the command check, a stop from
//!    jazari, an error, a full context, or the state of the task in the store.
//! 2. At most [`MAX_STANDS`] lines of where the work stands, cut by code from the last reply.
//! 3. A numbered "Waiting for you" list: a prompt, a question or an approval.
//! 4. The command or the event that goes on: the reset time and that jazari wakes the session by
//!    itself, `jazari resume <id>` for a handoff, or the Build command that answers a task.
//!
//! The dashboard shows it on the session screen, in the details, above the last reply and as one
//! short reason in the list row, and in the Build view's task details. No model writes any of it.

use crate::after_reset::{How, Outcome};
use crate::answer::Request;
use crate::jazari::dashboard::TaskRow;
use crate::model::{IdleCause, Session, Status};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// The most lines of where the work stands.
pub const MAX_STANDS: usize = 5;
/// The most questions that the last reply adds to the waiting list.
const MAX_QUESTIONS: usize = 3;
/// A shown line is cut to this many characters.
const LINE: usize = 110;
/// A context with this share of its tokens left or less counts as full.
const FULL_LEFT: f64 = 0.05;

const MUTED: Color = Color::Indexed(247);

/// How the reason is colored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// It finished its work.
    Done,
    /// It waits for a time or for a reset, and goes on by itself.
    Paused,
    /// It waits for the founder.
    Waiting,
    /// Something went wrong or jazari stopped it.
    Stopped,
    /// Nothing special: it waits at its prompt.
    Idle,
}

impl Tone {
    fn color(self) -> Color {
        match self {
            Tone::Done => Color::Green,
            Tone::Paused | Tone::Waiting => Color::Yellow,
            Tone::Stopped => Color::Red,
            Tone::Idle => MUTED,
        }
    }
}

/// The summary: one reason, where the work stands, what waits for the founder, how to go on.
#[derive(Clone, Debug, PartialEq)]
pub struct Why {
    pub tone: Tone,
    /// The reason, in one sentence.
    pub reason: String,
    /// The reason in a few words, for a list row.
    pub short: String,
    /// Where the work stands, at most [`MAX_STANDS`] lines.
    pub stands: Vec<String>,
    /// What waits for the founder. The lines are numbered when shown.
    pub waiting: Vec<String>,
    /// The command or the event that goes on.
    pub go_on: Option<String>,
}

/// What the summary of a session needs besides the session.
pub struct Ctx<'a> {
    pub now: f64,
    /// Whether "Resume after the reset" is on.
    pub resume_on: bool,
    /// The auto-compact setting, for the size of the context.
    pub compact_window: Option<u64>,
    /// The prompt of the session that waits for an answer, if the dashboard has it.
    pub prompt: Option<&'a Request>,
}

/// Which parts [`Why::lines`] shows.
#[derive(Clone, Copy, Debug)]
pub struct Parts {
    pub stands: bool,
    pub waiting: bool,
}

#[cfg(test)]
impl Parts {
    const ALL: Parts = Parts { stands: true, waiting: true };
}

fn cut(s: &str, max: usize) -> String {
    crate::hook::truncate(s, max)
}

/// One line of text: control characters and line breaks become spaces.
fn flat(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of a reply that carry text: no code, no table rules and no empty lines. A heading
/// loses its `#`, a list item its marker's markup, and bold marks go.
fn prose(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for raw in text.lines() {
        let t = raw.trim();
        if t.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || t.is_empty() || t.chars().all(|c| matches!(c, '-' | '=' | '*' | '_' | '|' | ':' | ' ')) {
            continue;
        }
        let t = t.trim_start_matches('#').trim_start_matches('>').trim();
        let t = match t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            Some(rest) => format!("• {rest}"),
            None => t.to_string(),
        };
        // A table row reads as its cells.
        let t = if t.starts_with('|') { t.trim_matches('|').split('|').map(str::trim).collect::<Vec<_>>().join(" · ") } else { t };
        let t = flat(&t.replace("**", "").replace("__", ""));
        if !t.is_empty() {
            out.push(t);
        }
    }
    out
}

/// The questions that a reply ends with: the lines of its last paragraph that end with `?`.
fn trailing_questions(text: &str) -> Vec<String> {
    let last = text.trim_end().rsplit("\n\n").next().unwrap_or("");
    let mut qs: Vec<String> = prose(last).into_iter().filter(|l| l.ends_with('?')).collect();
    qs.truncate(MAX_QUESTIONS);
    qs
}

/// Where the work stands: the lines of `text` that carry text, at most [`MAX_STANDS`]. A longer text
/// shows its first line, "…" and its last three lines, because a report starts with the result
/// and ends with what comes next. `skip` lines (the questions that the waiting list has) are left out.
pub fn stands(text: &str, skip: &[String]) -> Vec<String> {
    let lines: Vec<String> = prose(text).into_iter().filter(|l| !skip.contains(l)).collect();
    let cut_all = |v: &[String]| v.iter().map(|l| cut(l, LINE)).collect::<Vec<_>>();
    if lines.len() <= MAX_STANDS {
        return cut_all(&lines);
    }
    let mut out = cut_all(&lines[..1]);
    out.push("…".into());
    out.extend(cut_all(&lines[lines.len() - (MAX_STANDS - 2)..]));
    out
}

/// A reason that has its own parts.
struct Reason {
    tone: Tone,
    reason: String,
    short: String,
    waiting: Vec<String>,
    go_on: Option<String>,
}

fn reason(tone: Tone, reason: impl Into<String>, short: impl Into<String>) -> Reason {
    Reason { tone, reason: reason.into(), short: short.into(), waiting: Vec::new(), go_on: None }
}

impl Reason {
    fn go(mut self, go_on: impl Into<String>) -> Reason {
        self.go_on = Some(go_on.into());
        self
    }

    fn wait(mut self, waiting: Vec<String>) -> Reason {
        self.waiting = waiting;
        self
    }
}

/// `jazari resume <id>`, the command that starts a session from a saved handoff.
fn resume_command(handoff: &str) -> String {
    format!("jazari resume {handoff}")
}

/// What the usage stop of a session waits for.
fn usage(s: &Session, c: &Ctx, stop: &crate::usage_guard::LimitStop) -> Reason {
    let at = crate::model::fmt_reset(stop.resets_at);
    let window = stop.kind.label();
    let r = reason(Tone::Paused, format!("It stopped at the usage limit ({window}). The window resets at {at}."), format!("usage limit, resets {at}"));
    if !c.resume_on {
        return r.go(format!("\"Resume after the reset\" is off. After {at}, send the session a message to go on."));
    }
    let plan = crate::after_reset::shown(s, true);
    let waits = c.now < stop.resets_at;
    match plan {
        Some(p) if waits => {
            let by_itself = format!("jazari wakes this session by itself at {at}: it {}.", p.describe(&s.project()));
            match &p.how {
                How::Fresh(h) => r.go(format!("{by_itself} To start it yourself: {}", resume_command(h))),
                _ => r.go(by_itself),
            }
        }
        None if waits => r.go(format!("jazari wakes this session by itself at {at}.")),
        _ => r.go(format!("The window reset at {at}. jazari wakes this session by itself when the usage drops.")),
    }
}

/// What became of a usage stop after its reset.
fn resumed(done: &crate::after_reset::Done) -> Reason {
    let at = crate::model::fmt_reset(done.stop.resets_at);
    match &done.outcome {
        Outcome::Continued => reason(Tone::Idle, format!("jazari woke it after the usage reset at {at}."), "woken after reset").go("It goes on with its work by itself."),
        Outcome::Fresh(h) => reason(Tone::Done, format!("The work went on in a fresh session from the handoff {h}, after the usage reset at {at}. This session is done."), "went on in a fresh session")
            .go(resume_command(h)),
        Outcome::Cancelled => reason(Tone::Paused, format!("It stopped at the usage limit, and the plan for after the reset at {at} was cancelled."), "usage limit, no plan")
            .go(format!("After {at}, send the session a message to go on.")),
    }
}

/// A halt by jazari: its note, such as "stopped from jazari" or "disk almost full", and how to go on.
fn halted(note: &str, id: &str) -> Reason {
    let body = note.strip_prefix("halted: ").unwrap_or(note);
    let (why, go) = body.split_once(" · ").unwrap_or((body, ""));
    let short = if why.starts_with("disk") { "disk almost full" } else { "stopped by jazari" };
    let go = if go.is_empty() { format!("claude --resume {id}") } else { go.to_string() };
    let tone = if why.starts_with("disk") { Tone::Stopped } else { Tone::Waiting };
    reason(tone, format!("jazari halted it: {why}."), short).go(go)
}

/// The waiting prompt of a session as lines for the list: a permission, or each question with its options.
fn prompt_lines(req: &Request) -> Vec<String> {
    if req.questions.is_empty() {
        return vec![format!("Allow or deny {}: {}", req.tool, cut(&flat(&req.summary), LINE))];
    }
    req.questions
        .iter()
        .map(|q| if q.options.is_empty() { flat(&q.question) } else { format!("{} ({})", flat(&q.question), q.options.join(" / ")) })
        .collect()
}

/// The reason for a session, without the parts that need its last reply. None while it works.
fn classify(s: &Session, c: &Ctx) -> Option<Reason> {
    match s.status {
        Status::Active => return None,
        Status::Ended => {
            let note = if s.detail.is_empty() { String::new() } else { format!(" ({})", cut(&flat(&s.detail), 60)) };
            let short = if s.detail.is_empty() { "ended".to_string() } else { format!("ended: {}", cut(&flat(&s.detail), 20)) };
            return Some(reason(Tone::Idle, format!("The session ended{note}."), short).go(format!("claude --resume {}", s.id)));
        }
        _ => {}
    }
    if let Some(note) = &s.halted {
        return Some(halted(note, &s.id));
    }
    if let Some(stop) = s.waits_for_reset() {
        return Some(usage(s, c, stop));
    }
    if let Some(done) = &s.limit_resumed {
        return Some(resumed(done));
    }
    if s.stop_requested {
        return Some(reason(Tone::Stopped, "A stop from jazari waits for the next tool call of the session.", "stop requested"));
    }
    if s.status == Status::Error {
        let what = if s.detail.is_empty() { "an API error".to_string() } else { cut(&flat(&s.detail), 80) };
        return Some(reason(Tone::Stopped, format!("It stopped with an error: {what}."), "error").go("Send the session a message to try again."));
    }
    if let Some(flag) = s.flag.as_ref().filter(|f| f.starts_with("refused") || f.starts_with("a subagent's call refused")) {
        return Some(reason(Tone::Stopped, format!("jazari's command check {}.", cut(&flat(flag), 150)), "command refused"));
    }
    match s.status {
        Status::Approve => {
            let command = s.approve_command.as_deref().or(Some(s.detail.as_str()).filter(|d| !d.is_empty()));
            let wait = c.prompt.map(prompt_lines).unwrap_or_else(|| vec![format!("Allow or deny: {}", command.map_or_else(|| "a tool call".to_string(), |d| cut(&flat(d), LINE)))]);
            return Some(reason(Tone::Waiting, "It waits for your approval.", "needs approval").wait(wait).go("Answer it in the box over the input field, or type yes or no."));
        }
        Status::Question => {
            let wait = c.prompt.map(prompt_lines).unwrap_or_else(|| vec![format!("Answer: {}", if s.detail.is_empty() { "it asked a question".to_string() } else { cut(&flat(&s.detail), LINE) })]);
            return Some(reason(Tone::Waiting, "It asked you a question and waits for the answer.", "asked you").wait(wait).go("Answer it in the box over the input field, or type the answer."));
        }
        _ => {}
    }
    if s.context(c.compact_window).is_some_and(|x| x.limit > 0 && (x.left() as f64) <= x.limit as f64 * FULL_LEFT) {
        return Some(reason(Tone::Stopped, "The context is full. The session cannot take much more work before it compacts.", "context full").go("Type /compact in the session, or hand the work to a fresh session."));
    }
    // The field's placeholder already says where the next step goes, so these have no "To go on".
    Some(match s.idle_cause {
        IdleCause::Finished => reason(Tone::Done, "It finished its turn.", "done"),
        IdleCause::Interrupted => reason(Tone::Idle, "You interrupted the turn.", "interrupted"),
        IdleCause::Other => reason(Tone::Idle, "It waits at its prompt.", "waits for a prompt"),
    })
}

/// The reason of a session in a few words, for its list row. None while it works.
pub fn short(s: &Session, c: &Ctx) -> Option<String> {
    classify(s, c).map(|r| r.short)
}

/// The summary for a session. None while it works.
pub fn of_session(s: &Session, c: &Ctx) -> Option<Why> {
    let r = classify(s, c)?;
    let reply = match s.last_reply().map(|e| &e.kind) {
        Some(crate::model::EventKind::Response(t)) => t.as_str(),
        _ => "",
    };
    let mut waiting = r.waiting;
    // A turn that ends with a question waits for its answer.
    let questions = if s.status == Status::Idle && s.idle_cause == IdleCause::Finished && s.halted.is_none() { trailing_questions(reply) } else { Vec::new() };
    waiting.extend(questions.iter().cloned());
    Some(Why { tone: r.tone, reason: r.reason, short: r.short, stands: stands(reply, &questions), waiting, go_on: r.go_on })
}

/// The reason that "jazari would wait" gives in the limits text of the Build view, if it gives one.
fn limits_wait(limits: &str) -> Option<String> {
    let rest = &limits[limits.find("jazari would wait: ")? + "jazari would wait: ".len()..];
    let end = rest.find(" · ").or_else(|| rest.find('\n')).unwrap_or(rest.len());
    Some(rest[..end].trim().to_string()).filter(|r| !r.is_empty())
}

/// What a queued task waits for: a pause for desk hours or for the usage, from its own note or
/// from the limits text.
fn paused(t: &TaskRow, limits: &str) -> Option<String> {
    if let Some(p) = t.model_why.as_deref().and_then(|w| w.strip_prefix("paused: ")) {
        return Some(p.to_string());
    }
    limits_wait(limits)
}

/// The summary for a task of the Build view. None while it runs or waits its turn.
pub fn of_task(t: &TaskRow, limits: &str) -> Option<Why> {
    let first = |s: &str| s.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| cut(&flat(l), 150)).unwrap_or_default();
    let stands = |summary: &str| self::stands(summary, &[]);
    let id = t.id;
    let r = match t.status.as_str() {
        "done" => Why { tone: Tone::Done, reason: "The task is done.".into(), short: "done".into(), stands: stands(&t.summary), waiting: Vec::new(), go_on: t.branch.as_ref().map(|b| format!("The work is on the branch {b}.")) },
        "cancelled" => Why { tone: Tone::Idle, reason: "The task was cancelled.".into(), short: "cancelled".into(), stands: stands(&t.summary), waiting: Vec::new(), go_on: Some(format!("jazari build retry {id}")) },
        "failed" => {
            let tries = if t.attempts > 0 { format!(" after {} {}", t.attempts, if t.attempts == 1 { "try" } else { "tries" }) } else { String::new() };
            let why = Some(first(&t.summary)).filter(|w| !w.is_empty()).map(|w| format!(": {w}")).unwrap_or_default();
            Why { tone: Tone::Stopped, reason: format!("The task failed{tries}{why}"), short: "failed".into(), stands: stands(&t.summary), waiting: Vec::new(), go_on: Some(format!("jazari build retry {id}")) }
        }
        "blocked" if t.approval.is_some() => {
            let a = t.approval.as_deref().unwrap_or_default();
            let decision = crate::jazari::asks::approval(a, &t.summary).decision;
            Why { tone: Tone::Waiting, reason: "The task waits for your approval.".into(), short: "needs approval".into(), stands: stands(&t.summary), waiting: vec![decision], go_on: Some(format!("jazari build approve {id}  (or: jazari build deny {id})")) }
        }
        "blocked" if t.question.is_some() => {
            let shown = crate::jazari::asks::parse(t.question.as_deref().unwrap_or_default());
            let mut waiting = vec![cut(&flat(&shown.decision), 200)];
            waiting.extend(shown.options.iter().map(|(name, _)| format!("Option: {name}")));
            Why { tone: Tone::Waiting, reason: "The task waits for your answer.".into(), short: "needs your answer".into(), stands: shown.failed.iter().map(|l| cut(l, LINE)).collect(), waiting, go_on: Some(format!("jazari build answer {id} \"<your answer>\"")) }
        }
        "blocked" => {
            let why = first(&t.summary);
            let why = if why.is_empty() { "it gave no reason".to_string() } else { why };
            Why { tone: Tone::Stopped, reason: format!("The task is blocked: {why}"), short: "blocked".into(), stands: stands(&t.summary), waiting: Vec::new(), go_on: Some(format!("jazari build retry {id}")) }
        }
        "queued" => {
            let p = paused(t, limits)?;
            let desk = p.contains("desk hours");
            let (reason, short) = if desk { (format!("The task is paused for desk hours: {p}."), "desk hours") } else { (format!("The task is paused: {p}."), "paused") };
            Why { tone: Tone::Paused, reason, short: short.into(), stands: Vec::new(), waiting: Vec::new(), go_on: Some("jazari starts it by itself when the pause ends. `jazari build limits` shows the reading.".into()) }
        }
        _ => return None,
    };
    Some(r)
}

impl Why {
    pub fn tone_color(&self) -> Color {
        self.tone.color()
    }

    /// The lines to draw: the reason, where the work stands, the numbered waiting list and how to go on.
    pub fn lines(&self, parts: Parts) -> Vec<Line<'static>> {
        let head = |t: &str| Line::from(Span::styled(t.to_string(), Style::new().fg(MUTED).add_modifier(Modifier::BOLD)));
        let mut out = vec![Line::from(vec![Span::styled("Why it stopped  ", Style::new().fg(MUTED)), Span::styled(self.reason.clone(), Style::new().fg(self.tone.color()).add_modifier(Modifier::BOLD))])];
        if parts.stands && !self.stands.is_empty() {
            out.push(head("Where the work stands"));
            out.extend(self.stands.iter().map(|l| Line::from(format!("  {l}"))));
        }
        if parts.waiting && !self.waiting.is_empty() {
            out.push(head("Waiting for you"));
            out.extend(self.waiting.iter().enumerate().map(|(i, l)| Line::from(vec![Span::styled(format!("  {}. ", i + 1), Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)), Span::raw(l.clone())])));
        }
        if let Some(go) = &self.go_on {
            out.push(Line::from(vec![Span::styled("To go on  ", Style::new().fg(MUTED)), Span::styled(go.clone(), Style::new().fg(Color::Cyan))]));
        }
        out
    }

    /// The text of [`Why::lines`], one line per row.
    #[cfg(test)]
    fn text(&self, parts: Parts) -> String {
        self.lines(parts).iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::after_reset::{Done, Plan};
    use crate::model::{Event, EventKind, TokenUsage};
    use crate::usage_guard::{Kind, LimitStop};

    const RESET: f64 = 4_000_000_000.0;

    fn ctx(prompt: Option<&Request>) -> Ctx<'_> {
        Ctx { now: RESET - 600.0, resume_on: true, compact_window: None, prompt }
    }

    fn reply(s: &mut Session, text: &str) {
        s.stats.timeline.push(Event { at: Some("2026-12-07T10:00:00Z".into()), kind: EventKind::Response(text.into()), tokens: TokenUsage::default() });
    }

    fn idle(finished: bool) -> Session {
        let mut s = Session::new("sess1234", 0.0);
        s.cwd = "/work/shop".into();
        s.set_idle(if finished { IdleCause::Finished } else { IdleCause::Other }, 1.0);
        s
    }

    fn stop() -> LimitStop {
        LimitStop { kind: Kind::FiveHour, resets_at: RESET, at: 10.0 }
    }

    fn stopped_at_limit() -> Session {
        let mut s = idle(true);
        s.stopped = true;
        s.last_hook = 20.0;
        s.limit_stop = Some(stop());
        s
    }

    fn permission() -> Request {
        Request { session: "sess1234".into(), project: "shop".into(), tool: "Bash".into(), summary: "git push".into(), detail: String::new(), questions: Vec::new(), rule: None, opened: 0.0, until: 60.0 }
    }

    fn task(status: &str) -> TaskRow {
        TaskRow {
            id: 12,
            product: "shop".into(),
            role: "builder".into(),
            title: "Add gift cards".into(),
            status: status.into(),
            summary: String::new(),
            brief: String::new(),
            branch: None,
            question: None,
            approval: None,
            answered_by: None,
            answered: None,
            updated: 0.0,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        }
    }

    #[test]
    fn a_working_session_has_no_reason() {
        let mut s = idle(true);
        s.set_status(Status::Active, 2.0);
        assert!(of_session(&s, &ctx(None)).is_none() && short(&s, &ctx(None)).is_none());
    }

    #[test]
    fn a_finished_turn_says_so_and_shows_where_the_work_stands() {
        let mut s = idle(true);
        reply(&mut s, "## Report\nThe tests pass.\n\nShould I merge it?");
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.tone, w.reason.as_str(), w.short.as_str()), (Tone::Done, "It finished its turn.", "done"));
        assert_eq!(w.stands, ["Report", "The tests pass."], "the question is not repeated");
        assert_eq!(w.waiting, ["Should I merge it?"]);
        assert_eq!(w.go_on, None, "the field's placeholder says where the next step goes");
    }

    #[test]
    fn an_interrupt_and_a_fresh_prompt_have_their_own_reasons() {
        let mut s = idle(false);
        assert_eq!(of_session(&s, &ctx(None)).unwrap().reason, "It waits at its prompt.");
        s.set_idle(IdleCause::Interrupted, 3.0);
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.reason.as_str(), w.short.as_str()), ("You interrupted the turn.", "interrupted"));
    }

    #[test]
    fn a_usage_stop_shows_the_reset_and_that_jazari_wakes_the_session() {
        let s = stopped_at_limit();
        let at = crate::model::fmt_reset(RESET);
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!(w.tone, Tone::Paused);
        assert_eq!(w.reason, format!("It stopped at the usage limit (5-hour window). The window resets at {at}."));
        assert_eq!(w.go_on.unwrap(), format!("jazari wakes this session by itself at {at}."));
        assert_eq!(w.short, format!("usage limit, resets {at}"));
        // With the plan, the go-on line says what jazari does.
        let mut planned = stopped_at_limit();
        planned.limit_plan = Some(Plan { stop: stop(), how: How::Continue, context_pct: None, account: None });
        let go = of_session(&planned, &ctx(None)).unwrap().go_on.unwrap();
        assert!(go.contains("wakes this session by itself") && go.contains("continues shop"), "{go}");
        // With "Resume after the reset" off, the founder goes on by hand.
        let off = Ctx { resume_on: false, ..ctx(None) };
        assert!(of_session(&s, &off).unwrap().go_on.unwrap().contains("is off"));
        // After the reset time, jazari waits for the usage to drop.
        let after = Ctx { now: RESET + 1.0, ..ctx(None) };
        assert!(of_session(&s, &after).unwrap().go_on.unwrap().contains("when the usage drops"));
    }

    #[test]
    fn a_fresh_session_plan_names_the_resume_command() {
        let mut s = stopped_at_limit();
        s.limit_plan = Some(Plan { stop: stop(), how: How::Fresh("20261207-101010-abcd1234".into()), context_pct: Some(91.0), account: None });
        let go = of_session(&s, &ctx(None)).unwrap().go_on.unwrap();
        assert!(go.ends_with("jazari resume 20261207-101010-abcd1234"), "{go}");
    }

    #[test]
    fn what_became_of_a_stop_after_the_reset() {
        let mut s = idle(true);
        s.limit_resumed = Some(Done { stop: stop(), outcome: Outcome::Continued });
        assert_eq!(of_session(&s, &ctx(None)).unwrap().short, "woken after reset");
        s.limit_resumed = Some(Done { stop: stop(), outcome: Outcome::Fresh("20261207-101010-abcd1234".into()) });
        let w = of_session(&s, &ctx(None)).unwrap();
        assert!(w.reason.contains("fresh session") && w.go_on.unwrap() == "jazari resume 20261207-101010-abcd1234");
        s.limit_resumed = Some(Done { stop: stop(), outcome: Outcome::Cancelled });
        assert_eq!(of_session(&s, &ctx(None)).unwrap().short, "usage limit, no plan");
    }

    #[test]
    fn a_halt_by_jazari_says_why_and_how_to_resume() {
        let mut s = idle(true);
        s.halted = Some("halted: stopped from jazari · claude --resume sess1234".into());
        s.set_status(Status::Error, 5.0);
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.reason.as_str(), w.short.as_str()), ("jazari halted it: stopped from jazari.", "stopped by jazari"));
        assert_eq!(w.go_on.as_deref(), Some("claude --resume sess1234"));
        s.halted = Some("halted: disk almost full (96% full, 9.0 GB free) · free space, then claude --resume sess1234".into());
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.tone, w.short.as_str()), (Tone::Stopped, "disk almost full"));
        assert_eq!(w.go_on.as_deref(), Some("free space, then claude --resume sess1234"));
    }

    #[test]
    fn a_stop_that_waits_for_the_next_tool_call() {
        let mut s = idle(true);
        s.stop_requested = true;
        assert_eq!(of_session(&s, &ctx(None)).unwrap().short, "stop requested");
    }

    #[test]
    fn an_error_and_a_refused_command_are_reasons() {
        let mut s = idle(true);
        s.set_status(Status::Error, 4.0);
        s.detail = "overloaded".into();
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.reason.as_str(), w.short.as_str()), ("It stopped with an error: overloaded.", "error"));
        let mut r = idle(true);
        r.flag = Some("refused (download-exec): pipes a download into a shell".into());
        let w = of_session(&r, &ctx(None)).unwrap();
        assert_eq!(w.short, "command refused");
        assert!(w.reason.contains("refused (download-exec)"), "{}", w.reason);
        r.flag = Some("asked (risky): x".into());
        assert_eq!(of_session(&r, &ctx(None)).unwrap().short, "done", "a command that only asked is no reason");
    }

    #[test]
    fn a_full_context_is_a_reason() {
        let mut s = idle(true);
        s.stats.context_used = Some(190_000);
        s.stats.context_at = Some(1.0);
        s.model = Some("claude-sonnet-4".into());
        let w = of_session(&s, &Ctx { compact_window: Some(200_000), ..ctx(None) }).unwrap();
        assert_eq!(w.short, "context full");
        assert!(w.go_on.unwrap().contains("/compact"));
    }

    #[test]
    fn an_approval_and_a_question_fill_the_waiting_list() {
        let mut s = idle(true);
        s.set_status(Status::Approve, 2.0);
        s.approve_command = Some("git push origin main".into());
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.tone, w.short.as_str()), (Tone::Waiting, "needs approval"));
        assert_eq!(w.waiting, ["Allow or deny: git push origin main"]);
        let p = permission();
        assert_eq!(of_session(&s, &ctx(Some(&p))).unwrap().waiting, ["Allow or deny Bash: git push"]);
        s.set_status(Status::Question, 3.0);
        s.detail = "Which provider?".into();
        assert_eq!(of_session(&s, &ctx(None)).unwrap().waiting, ["Answer: Which provider?"]);
        let q = crate::answer::Question { question: "Which provider?".into(), options: vec!["Twilio".into(), "Vonage".into()], multi: false, header: String::new(), descriptions: Vec::new(), previews: Vec::new() };
        let req = Request { questions: vec![q], ..permission() };
        assert_eq!(of_session(&s, &ctx(Some(&req))).unwrap().waiting, ["Which provider? (Twilio / Vonage)"]);
    }

    #[test]
    fn an_ended_session_names_how_to_resume() {
        let mut s = idle(true);
        s.set_status(Status::Ended, 9.0);
        s.detail = "logout".into();
        let w = of_session(&s, &ctx(None)).unwrap();
        assert_eq!((w.reason.as_str(), w.short.as_str()), ("The session ended (logout).", "ended: logout"));
        assert_eq!(w.go_on.as_deref(), Some("claude --resume sess1234"));
    }

    #[test]
    fn the_cut_keeps_five_lines_with_the_start_and_the_end_of_a_long_reply() {
        let text = "Done.\n```\ncode\n```\nOne\n\nTwo\n- Three\n**Four**\n| a | b |\n|---|---|\nFive\nNext: ship";
        assert_eq!(stands(text, &[]), ["Done.", "…", "a · b", "Five", "Next: ship"], "code and table rules are gone");
        assert_eq!(prose("**Four**"), ["Four"]);
        assert_eq!(prose("- item")[0], "• item");
        assert_eq!(stands("a\nb\nc", &[]), ["a", "b", "c"]);
        let five = "1\n2\n3\n4\n5";
        assert_eq!(stands(five, &[]).len(), 5);
        assert_eq!(stands("1\n2\n3\n4\n5\n6", &[]), ["1", "…", "4", "5", "6"]);
        assert!(stands(&"x".repeat(300), &[])[0].chars().count() <= LINE);
        assert!(stands("", &[]).is_empty());
    }

    #[test]
    fn the_waiting_list_takes_the_questions_of_the_last_paragraph_only() {
        assert_eq!(trailing_questions("Is this early question done?\n\nSummary.\n\nWhich branch?\nShould I push?"), ["Which branch?", "Should I push?"]);
        assert!(trailing_questions("Is it ok?\n\nAll done.").is_empty());
        assert_eq!(trailing_questions("a?\nb?\nc?\nd?").len(), MAX_QUESTIONS);
    }

    #[test]
    fn tasks_that_end_say_how() {
        let done = TaskRow { summary: "Added gift cards.\nTests pass.".into(), branch: Some("task/12".into()), ..task("done") };
        let w = of_task(&done, "").unwrap();
        assert_eq!((w.tone, w.reason.as_str(), w.stands.len()), (Tone::Done, "The task is done.", 2));
        let failed = TaskRow { summary: "not ok 3 - the gate passes".into(), attempts: 4, ..task("failed") };
        let w = of_task(&failed, "").unwrap();
        assert_eq!(w.reason, "The task failed after 4 tries: not ok 3 - the gate passes");
        assert_eq!(w.go_on.as_deref(), Some("jazari build retry 12"));
        assert_eq!(of_task(&task("cancelled"), "").unwrap().short, "cancelled");
        assert!(of_task(&task("running"), "").is_none() && of_task(&task("queued"), "jazari would start a task now").is_none());
    }

    #[test]
    fn a_blocked_task_waits_for_an_answer_an_approval_or_gives_a_reason() {
        let asked = TaskRow { question: Some("Which payment provider?\nWhy: It is a business choice.\n1. Stripe: cheaper\n2. Adyen: wider".into()), ..task("blocked") };
        let w = of_task(&asked, "").unwrap();
        assert_eq!(w.waiting, ["Which payment provider?", "Option: Stripe", "Option: Adyen"]);
        assert_eq!(w.go_on.as_deref(), Some("jazari build answer 12 \"<your answer>\""));
        let approval = TaskRow { approval: Some("deploy: staging".into()), ..task("blocked") };
        let w = of_task(&approval, "").unwrap();
        assert!(w.waiting[0].contains("wants to deploy: staging") && w.go_on.unwrap().starts_with("jazari build approve 12"));
        let plain = TaskRow { summary: "The branch conflicts with main.".into(), ..task("blocked") };
        assert_eq!(of_task(&plain, "").unwrap().reason, "The task is blocked: The branch conflicts with main.");
    }

    #[test]
    fn a_queued_task_pauses_for_desk_hours_or_the_usage_with_the_reset_time() {
        let desk = "5-hour 20% used · jazari would wait: desk hours 09:00–18:00 (UTC+6): new work starts after 18:00";
        let w = of_task(&task("queued"), desk).unwrap();
        assert_eq!((w.tone, w.short.as_str()), (Tone::Paused, "desk hours"));
        assert_eq!(w.reason, "The task is paused for desk hours: desk hours 09:00–18:00 (UTC+6): new work starts after 18:00.");
        let usage = TaskRow { model_why: Some("paused: Opus needed, 5h window resets in 1h 20m".into()), ..task("queued") };
        let w = of_task(&usage, "").unwrap();
        assert_eq!(w.reason, "The task is paused: Opus needed, 5h window resets in 1h 20m.");
        assert!(w.go_on.unwrap().contains("by itself"));
    }

    #[test]
    fn the_lines_follow_the_order_reason_stands_waiting_go_on() {
        let mut s = idle(true);
        reply(&mut s, "All green.\nShould I push?");
        let mut w = of_session(&s, &ctx(None)).unwrap();
        // A finished turn has no "To go on" of its own; a specific one, as for a full context, goes last.
        w.go_on = Some("Type /compact in the session.".into());
        let text = w.text(Parts::ALL);
        let at = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle} in {text}"));
        assert!(at("Why it stopped") < at("Where the work stands") && at("Where the work stands") < at("Waiting for you") && at("Waiting for you") < at("To go on"));
        assert!(text.contains("  1. Should I push?"));
        let slim = w.text(Parts { stands: false, waiting: false });
        assert!(!slim.contains("Where the work stands") && !slim.contains("Waiting for you") && slim.contains("To go on"));
    }
}
