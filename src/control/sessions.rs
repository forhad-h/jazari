//! The founder's normal sessions in the chat. A normal session is a Claude Code session that the
//! founder started by hand. This module holds:
//! - the read tools `sessions`, `session` and `session_requests`, as functions over [`Row`]s and
//!   the gate's waiting requests;
//! - the session card: one ask that sends one action to one session or to several sessions.
//!   The founder confirms it with one key (y), and the gate makes one ticket for each session;
//! - the requests that sessions wait with in the gate, as numbered asks, where "1 yes" runs the
//!   gate's own confirmation (`instruct::confirm_with_presence`);
//! - the notes about a prompt that waits for 2 minutes or more.
//!
//! An instruction from Telegram never affects a normal session. This module keeps that rule in
//! 3 places, besides the gate and the propose schema of a Telegram turn:
//! 1. On a Telegram turn, `sessions` and `session` give only jazari's own workers, and only a
//!    count of the founder's sessions. `session_requests` gives only a count.
//! 2. A session card can't be made or confirmed from Telegram.
//! 3. A waiting request from a session can't be confirmed or refused from Telegram.
//!
//! Text that the model writes for a session can repeat text that a tool read, such as a task
//! report or a log. A session has the founder's full rights on this computer, so the card names
//! each such source ([`marks`]).

use super::memory;
use super::shape::Ask;
use super::tools::{self, Output, Tool};
use crate::instruct::{self, Factor, Proof, Ticket};
use crate::jazari::ledger::{self, Message};
use crate::jazari::store::Store;
use crate::request::{Args, From, gate, registry};

/// The reply when someone answers a session ask from Telegram.
pub const AT_THE_COMPUTER: &str = "Answer this at the computer.";
/// The most sessions on one card.
pub const MOST: usize = 12;
/// A prompt or a question that waits this long becomes a note on the dashboard.
pub const NOTE_AFTER_SECS: f64 = 120.0;
/// A part of the model's text this long or longer that a tool output also has gets a mark.
pub const MARK_CHARS: usize = 20;
/// The longest text that a card sends.
const TEXT_CHARS: usize = 4_000;

/// How the model proposes a session action. The input of a turn at the computer adds these rules
/// to the list of actions.
pub const PROPOSE_RULES: &str = "To act on the founder's own sessions, propose session.message, session.answer, session.wake, session.stop or session.interrupt, and set `session` to the id that the `sessions` tool gives. One ask can cover several sessions: put their ids in `session`, separated by commas. session.message takes the full text in `text`. session.answer takes `reply`, and it goes to one session only. session.wake takes no text.";

/// One session as the chat sees it. The dashboard's session list fills it ([`Row::of`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub project: String,
    /// `approve`, `question`, `error`, `active`, `idle` or `ended`.
    pub status: String,
    /// When the session got its status.
    pub since: f64,
    /// The context left before auto-compact, in percent.
    pub context_left: Option<u8>,
    /// The permission prompt or the question that waits for the founder.
    pub waits_for: Option<String>,
    /// Why an idle session stopped: finished its turn, interrupted, usage limit, or other.
    pub idle_cause: Option<String>,
    /// The session's last reply.
    pub reply: Option<String>,
    /// The session's last `jazari watch say` line.
    pub said: Option<String>,
    /// The last events of the session, oldest first, one line each.
    pub timeline: Vec<String>,
    /// The founder started the session. False for jazari's own workers and teams.
    pub mine: bool,
}

impl Row {
    /// The row of a session of the dashboard. `compact_window` is the founder's
    /// `autoCompactWindow` setting.
    pub fn of(s: &crate::model::Session, compact_window: Option<u64>) -> Row {
        use crate::model::{EventKind, IdleCause, Origin, Status};
        let entries = s.timeline();
        let open_question = entries.iter().rev().find_map(|e| match &e.event.kind {
            EventKind::Question { question, answer: None } => Some(question.clone()),
            _ => None,
        });
        let waits_for = match s.status {
            Status::Approve => Some(format!("permission prompt: {}", s.approve_command.clone().unwrap_or_else(|| s.detail.clone()))),
            Status::Question => Some(format!("question: {}", open_question.unwrap_or_else(|| s.detail.clone()))),
            _ => None,
        };
        let idle_cause = (s.status == Status::Idle).then(|| {
            let cause = if s.waits_for_reset().is_some() {
                "usage limit"
            } else {
                match s.idle_cause {
                    IdleCause::Finished => "finished its turn",
                    IdleCause::Interrupted => "interrupted",
                    IdleCause::Other => "other",
                }
            };
            cause.to_string()
        });
        let context_left = s.context(compact_window).filter(|c| c.limit > 0).map(|c| (c.left() as f64 * 100.0 / c.limit as f64).round().min(100.0) as u8);
        let reply = s.last_reply().and_then(|e| match &e.kind {
            EventKind::Response(t) => Some(t.clone()),
            _ => None,
        });
        let event = |k: &EventKind| match k {
            EventKind::Prompt(t) => format!("prompt: {}", one_line(t, 120)),
            EventKind::Skill(_) => "a skill ran".to_string(),
            EventKind::Agent { description, .. } => format!("subagent: {}", one_line(description, 120)),
            EventKind::Question { question, answer } => format!("question: {}{}", one_line(question, 100), answer.as_deref().map(|a| format!(" (answer: {})", one_line(a, 60))).unwrap_or_default()),
            EventKind::Response(t) => format!("reply: {}", one_line(t, 120)),
            EventKind::Message { text, .. } => format!("message from jazari: {}", one_line(text, 120)),
        };
        let skip = entries.len().saturating_sub(10);
        Row {
            id: s.id.clone(),
            name: s.name(),
            project: s.project(),
            status: s.status.as_str().to_string(),
            since: s.status_since,
            context_left,
            waits_for,
            idle_cause,
            reply,
            said: s.said.clone(),
            timeline: entries[skip..].iter().map(|e| event(&e.event.kind)).collect(),
            mine: matches!(s.origin, Origin::You),
        }
    }

    fn open(&self) -> bool {
        self.status != "ended"
    }

    fn needs_you(&self) -> bool {
        self.waits_for.is_some() || matches!(self.status.as_str(), "approve" | "question" | "error")
    }
}

fn one_line(text: &str, max: usize) -> String {
    crate::hook::truncate(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// How long ago, in short words.
fn ago(now: f64, at: f64) -> String {
    let s = (now - at).max(0.0) as i64;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// One session in one line.
fn line(r: &Row, now: f64) -> String {
    let mut s = format!("{} · {} · {} · {} for {}", ledger::short(&r.id), one_line(&r.name, 60), one_line(&r.project, 30), r.status, ago(now, r.since));
    if let Some(c) = r.context_left {
        s.push_str(&format!(" · {c}% context left"));
    }
    if let Some(w) = &r.waits_for {
        s.push_str(&format!(" · waits for {}", one_line(w, 120)));
    }
    if let Some(c) = &r.idle_cause {
        s.push_str(&format!(" · stopped: {c}"));
    }
    if let Some(t) = r.reply.as_deref().and_then(|t| t.lines().find(|l| !l.trim().is_empty())) {
        s.push_str(&format!(" · last reply: {}", one_line(t, 100)));
    }
    if let Some(t) = &r.said {
        s.push_str(&format!(" · said: {}", one_line(t, 100)));
    }
    s
}

/// The `sessions` tool: each open session, the sessions that need the founder first. On a
/// Telegram turn, only jazari's workers and a count of the founder's sessions.
pub fn sessions(rows: &[Row], needs_you: bool, telegram: bool, now: f64) -> String {
    let mut open: Vec<&Row> = rows.iter().filter(|r| r.open() && (!needs_you || r.needs_you())).collect();
    open.sort_by(|a, b| b.needs_you().cmp(&a.needs_you()).then(a.since.total_cmp(&b.since)));
    let mut out = Vec::new();
    if telegram {
        let own = open.iter().filter(|r| r.mine).count();
        out.extend(open.iter().filter(|r| !r.mine).map(|r| line(r, now)));
        out.push(format!("{own} of the founder's own sessions{} are open. They show only at the computer.", if needs_you { " that need the founder" } else { "" }));
        return out.join("\n");
    }
    if open.is_empty() {
        return if needs_you { "No session needs the founder.".into() } else { "No session is open.".into() };
    }
    out.extend(open.iter().map(|r| format!("{}{}", line(r, now), if r.mine { "" } else { " · jazari worker" })));
    out.join("\n")
}

/// Finds an open session by its full id, its name, or the start of its id (4 characters or more).
pub fn resolve<'a>(key: &str, rows: &'a [Row]) -> Result<&'a Row, String> {
    let k = key.trim().trim_matches(['\'', '"']).trim();
    if k.is_empty() {
        return Err("Which session? Give its id.".into());
    }
    let open: Vec<&Row> = rows.iter().filter(|r| r.open()).collect();
    if let Some(r) = open.iter().find(|r| r.id == k) {
        return Ok(r);
    }
    let lower = k.to_lowercase();
    let by_name: Vec<&Row> = open.iter().copied().filter(|r| r.name.trim().to_lowercase() == lower).collect();
    let found = if by_name.is_empty() && k.chars().count() >= 4 { open.iter().copied().filter(|r| r.id.starts_with(k)).collect() } else { by_name };
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("No open session is called '{}'.", one_line(k, 60))),
        many => Err(format!("'{}' names {} sessions. Give the id of one.", one_line(k, 60), many.len())),
    }
}

/// The `session` tool: one session in full. On a Telegram turn, only a jazari worker.
pub fn session(rows: &[Row], key: &str, telegram: bool, now: f64) -> Result<String, String> {
    let r = resolve(key, rows)?;
    if telegram && r.mine {
        return Err("The founder's own sessions show only at the computer.".into());
    }
    let mut out = vec![line(r, now)];
    if let Some(w) = &r.waits_for {
        let how = if w.starts_with("permission prompt") { "\nThe founder answers allow or deny. An allow asks for Touch ID." } else { "" };
        out.push(format!("Waits for the founder:\n{}{how}", crate::hook::truncate(w, 1_000)));
    }
    if let Some(t) = &r.reply {
        out.push(format!("Last reply:\n{}", crate::hook::truncate(t, 2_000)));
    }
    if !r.timeline.is_empty() {
        out.push(format!("Last events:\n{}", r.timeline.join("\n")));
    }
    Ok(out.join("\n\n"))
}

/// The requests from sessions that wait for the founder in the gate.
pub fn waiting(store: &Store, now: f64) -> anyhow::Result<Vec<Message>> {
    ledger::waiting_confirms(store, None, now)
}

/// The name of the session that sent a request, or the start of its id.
fn sender(m: &Message, rows: &[Row]) -> String {
    let peer = m.peer.as_deref().unwrap_or_default();
    rows.iter().find(|r| r.id == peer).map(|r| format!("'{}'", one_line(&r.name, 50))).unwrap_or_else(|| ledger::short(peer).to_string())
}

/// The `session_requests` tool. On a Telegram turn, only a count.
pub fn session_requests(waiting: &[Message], rows: &[Row], telegram: bool, now: f64) -> String {
    if telegram {
        return format!("{} requests from the founder's own sessions wait. They are answered only at the computer.", waiting.len());
    }
    if waiting.is_empty() {
        return "No request from a session waits.".into();
    }
    let mut out: Vec<String> = waiting
        .iter()
        .map(|m| {
            let left = m.expires.map(|e| format!(" · ends in {}", ago(e, now))).unwrap_or_default();
            format!("M{} · from session {} · tier {} · {}{left}: {}", m.id, sender(m, rows), m.tier.unwrap_or(0), m.kind, one_line(&m.text, 200))
        })
        .collect();
    out.push("The founder answers each one in a numbered ask that jazari shows. Propose no action for them.".into());
    out.join("\n")
}

/// A request from a session, as a numbered ask.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestAsk {
    /// The request's ledger id (`M41`).
    pub id: i64,
    pub question: String,
}

/// The waiting requests as numbered asks, oldest first.
pub fn request_asks(waiting: &[Message], rows: &[Row]) -> Vec<RequestAsk> {
    waiting
        .iter()
        .map(|m| {
            let what = if m.kind == "link" { "asks to link to jazari".to_string() } else { format!("asks to run: {}", one_line(&m.text, 200)) };
            RequestAsk { id: m.id, question: format!("M{}: session {} {what}. Confirm it?", m.id, sender(m, rows)) }
        })
        .collect()
}

/// Settles a waiting request with "yes" or "no". A yes runs the gate's own confirmation (Touch ID
/// or the password), then `run` runs the request's command. A no refuses the request. The
/// request's ledger row records what came of it. Gives the reply line, or why nothing ran.
pub fn settle(store: &Store, env: &instruct::Env, id: i64, yes: bool, from: &From, now: f64, run: &mut dyn FnMut(&Message) -> Result<String, String>) -> anyhow::Result<Result<String, String>> {
    if *from == From::Telegram {
        return Ok(Err(AT_THE_COMPUTER.into()));
    }
    if matches!(from, From::Shell { tty: false } | From::Cli { tty: false } | From::Session(_)) {
        return Ok(Err(format!("Not done: confirm M{id} in the dashboard or with `jazari build confirm {id}`.")));
    }
    if !yes {
        return Ok(instruct::refuse_request(store, id, now)?.map(|()| format!("Refused M{id}.")));
    }
    let m = match instruct::confirm_with_presence(store, env, id, now)? {
        Ok(m) => m,
        Err(why) => return Ok(Err(why)),
    };
    if m.kind == "link" {
        return Ok(Ok(format!("Confirmed M{id}: the session is linked.")));
    }
    let result = run(&m);
    let first = |t: &str, or: &str| t.lines().next().unwrap_or(or).to_string();
    match &result {
        Ok(t) => ledger::result(store, id, "changed", &crate::hook::truncate(&first(t, "done"), 100), now)?,
        Err(t) => ledger::failed(store, id, &crate::hook::truncate(&first(t, "failed"), 200), now)?,
    }
    Ok(result.map(|t| format!("Confirmed M{id}. {}", t.trim())))
}

/// The prompts and questions of the founder's sessions that waited [`NOTE_AFTER_SECS`] or more,
/// as dashboard notes. A note about a normal session never goes to Telegram.
pub fn prompt_notes(rows: &[Row], now: f64) -> Vec<String> {
    rows.iter()
        .filter(|r| r.mine && r.open() && now - r.since >= NOTE_AFTER_SECS)
        .filter_map(|r| r.waits_for.as_ref().map(|w| format!("'{}' has waited {} for you: {}", one_line(&r.name, 50), ago(now, r.since), one_line(w, 120))))
        .collect()
}

// ---------- where the text of a card comes from ----------

/// The text of one tool output in this question, and what it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// Such as "the report of #119" or "the supervisor log".
    pub label: String,
    pub text: String,
}

impl Source {
    pub fn of(tool: &Tool, out: &Output) -> Source {
        Source { label: label(tool), text: out.text.clone() }
    }
}

/// What a tool read, in a few words.
pub fn label(tool: &Tool) -> String {
    match tool {
        Tool::State => "the state of jazari".into(),
        Tool::Task { task } => format!("task #{task}"),
        Tool::Report { task, .. } => format!("the report of #{task}"),
        Tool::Log { source: tools::Source::Supervisor, .. } => "the supervisor log".into(),
        Tool::Log { source: tools::Source::Bridge, .. } => "the Telegram log".into(),
        Tool::Log { source: tools::Source::Task(t), .. } => format!("the log of #{t}"),
        Tool::Git { task, .. } => format!("the branch of #{task}"),
        Tool::Diff { task, .. } => format!("the diff of #{task}"),
        Tool::File { path, .. } => format!("the file {}", crate::hook::truncate(path.as_str(), 60)),
        Tool::Events { .. } => "the build events".into(),
        Tool::Messages { .. } => "your messages".into(),
        Tool::Sessions { .. } => "the session list".into(),
        Tool::Session { session } => format!("the session '{}'", one_line(session, 40)),
        Tool::SessionRequests => "the session requests".into(),
        other => format!("the {} tool", other.name()),
    }
}

/// Text in one form for the comparison: lower case, with each run of white space as one space.
fn norm(text: &str) -> Vec<char> {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().collect()
}

/// The sources that share a part of [`MARK_CHARS`] characters or more with `text`.
pub fn marks(text: &str, sources: &[Source]) -> Vec<String> {
    let t = norm(text);
    if t.len() < MARK_CHARS {
        return Vec::new();
    }
    let parts: std::collections::HashSet<&[char]> = t.windows(MARK_CHARS).collect();
    let mut found: Vec<String> = Vec::new();
    for s in sources {
        if !found.contains(&s.label) && norm(&s.text).windows(MARK_CHARS).any(|w| parts.contains(w)) {
            found.push(s.label.clone());
        }
    }
    found
}

// ---------- the session card ----------

/// A session that a card acts on.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub project: String,
}

/// One ask about one session or several sessions. Code writes its question, its list of
/// sessions and its text, so the founder sees exactly what one y sends.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// `session.message`, `session.answer`, `session.wake`, `session.stop` or `session.interrupt`.
    pub action: String,
    pub targets: Vec<Target>,
    /// What goes to each session in full: the message, the answer, or the fixed wake text.
    pub text: Option<String>,
    /// The tool outputs of this question that the text repeats.
    pub marks: Vec<String>,
    /// Why the model proposed it.
    pub why: String,
}

/// The key of the text in the action's details.
fn text_key(action: &str) -> Option<&'static str> {
    match action {
        "session.message" => Some("text"),
        "session.answer" => Some("reply"),
        _ => None,
    }
}

/// Makes the card of a session ask that the model proposed. `sources` are the tool outputs of
/// this question.
pub fn card(ask: &Ask, rows: &[Row], sources: &[Source], from: &From) -> Result<Card, String> {
    let p = &ask.propose;
    let action = p.action.as_str();
    if !action.starts_with("session.") || registry::find(action).is_none() {
        return Err(format!("'{}' is not a session action.", one_line(action, 40)));
    }
    if *from == From::Telegram {
        return Err(AT_THE_COMPUTER.into());
    }
    let mut keys: Vec<&str> = Vec::new();
    for k in p.args.get("session").map(String::as_str).unwrap_or_default().split(',').map(str::trim).filter(|k| !k.is_empty()) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    if keys.is_empty() {
        return Err("The ask names no session.".into());
    }
    if keys.len() > MOST {
        return Err(format!("One ask covers at most {MOST} sessions."));
    }
    if action == "session.answer" && keys.len() > 1 {
        return Err("An answer goes to the prompt of one session. Ask once for each session.".into());
    }
    let mut targets: Vec<Target> = Vec::new();
    for k in keys {
        let r = resolve(k, rows)?;
        if !r.mine {
            return Err(format!("'{}' is a jazari worker. Use the task actions for it.", one_line(&r.name, 50)));
        }
        if !targets.iter().any(|t| t.id == r.id) {
            targets.push(Target { id: r.id.clone(), name: r.name.clone(), project: r.project.clone() });
        }
    }
    let text = match (action, text_key(action)) {
        ("session.wake", _) => Some(registry::WAKE_TEXT.to_string()),
        (_, Some(key)) => {
            let t = p.args.get(key).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).ok_or_else(|| format!("The ask gives no {}.", if key == "reply" { "answer" } else { "text" }))?;
            if t.chars().count() > TEXT_CHARS {
                return Err(format!("The text is longer than {TEXT_CHARS} characters."));
            }
            Some(t)
        }
        _ => None,
    };
    // The wake text is fixed, so it comes from no tool.
    let marks = match (&text, action) {
        (Some(t), "session.message" | "session.answer") => marks(t, sources),
        _ => Vec::new(),
    };
    Ok(Card { action: action.to_string(), targets, text, marks, why: p.why.clone() })
}

impl Card {
    /// The details of the action for one session.
    pub fn args(&self, session: &str) -> Args {
        let mut a = Args::from([("session".to_string(), session.to_string())]);
        if let (Some(key), Some(t)) = (text_key(&self.action), &self.text) {
            a.insert(key.to_string(), t.clone());
        }
        a
    }

    /// The card's question, which code writes from the action and the sessions.
    pub fn question(&self) -> String {
        let who = match self.targets.as_slice() {
            [one] => format!("'{}'", one_line(&one.name, 50)),
            many => format!("these {} sessions", many.len()),
        };
        match self.action.as_str() {
            "session.message" => format!("Send {who} this message?"),
            "session.answer" => format!("Answer the prompt of {who} with this?"),
            "session.wake" => format!("Tell {who} to go on with its work?"),
            "session.stop" => format!("Stop {who} before the next tool call?"),
            "session.interrupt" => format!("Interrupt {who} now?"),
            other => format!("Run {other} on {who}?"),
        }
    }

    /// The card as the founder reads it: the question, each session, the full text and its marks.
    pub fn render(&self) -> String {
        let mut out = vec![format!("{} (y/n)", self.question())];
        if self.targets.len() > 1 {
            out.extend(self.targets.iter().map(|t| format!("   - {} · {} · {}", one_line(&t.name, 50), one_line(&t.project, 30), ledger::short(&t.id))));
        }
        if let Some(t) = &self.text {
            out.push(format!("   The text: \"{t}\""));
        }
        if !self.marks.is_empty() {
            out.push(format!("   It contains text from {}.", and_list(&self.marks)));
        }
        out.join("\n")
    }

    /// What the gate asks before the card runs. A text that names the checks, EGRESS, main, a
    /// push or a delete asks for Touch ID.
    pub fn rule(&self, from: &From, factor: Factor) -> gate::Ruling {
        let first = self.targets.first().map(|t| t.id.as_str()).unwrap_or_default();
        let args = self.args(first);
        match registry::find(&self.action) {
            Some(spec) => gate::rule(&proposal(spec, &args, from, factor)),
            None => gate::Ruling::Refuse(format!("'{}' is not a session action.", self.action)),
        }
    }
}

fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The gate's view of a card: a model proposal at its floor, never on the auto list.
fn proposal<'a>(spec: &'a registry::ActionSpec, args: &'a Args, from: &'a From, factor: Factor) -> gate::Proposal<'a> {
    gate::Proposal { action: spec, args, what: spec.name, same_as: "", from, floor: gate::floor(spec, args, false), sure: false, presence: false, factor, code: &gate::no_code, by_model: true, auto: false }
}

/// Confirms a card with the founder's one proof, usually the y key (`Proof::Tapped`). The gate
/// makes one ticket for each session, and `send` runs the action on that one session with its
/// ticket. Gives what each send said, or why nothing ran.
pub fn confirm(card: &Card, from: &From, factor: Factor, proof: Proof, send: &mut dyn FnMut(&str, &Args, Ticket) -> String) -> Result<Vec<String>, String> {
    if *from == From::Telegram {
        return Err(AT_THE_COMPUTER.into());
    }
    let spec = registry::find(&card.action).ok_or_else(|| format!("'{}' is not a session action.", card.action))?;
    let ids: Vec<String> = card.targets.iter().map(|t| t.id.clone()).collect();
    let args = card.args(ids.first().map(String::as_str).unwrap_or_default());
    let tickets = gate::redeem_group(&proposal(spec, &args, from, factor), proof, &ids)?;
    Ok(tickets
        .into_iter()
        .map(|t| {
            let args = card.args(t.target().unwrap_or_default());
            send(&card.action, &args, t)
        })
        .collect())
}

// ---------- the numbered asks of the chat's memory ----------
//
// Cards and session requests become numbered asks in `memory::open`, in the same call as the
// other asks of an answer. `memory::decide` reads the founder's answer, and it refuses each
// `session.*` ask from Telegram. Then [`answer_card`] or [`answer_request`] runs the decision.

/// The action of an ask about a request from a session. Its `request` is the ledger id.
pub const REQUEST: &str = "session.request";

impl Card {
    /// The card as a numbered ask. The question is the whole card, so the founder reads each
    /// session and the full text before the yes.
    pub fn to_ask(&self) -> memory::NewAsk {
        let ids: Vec<&str> = self.targets.iter().map(|t| t.id.as_str()).collect();
        let mut args = self.args(&ids.join(","));
        args.insert("why".into(), self.why.clone());
        memory::NewAsk { question: self.render().replacen(" (y/n)", "", 1), action: self.action.clone(), args, held: None }
    }

    /// The card of an answered ask, made again from the sessions that are open now. A session that
    /// ended since the ask makes no card, so nothing goes to it.
    pub fn from_ask(ask: &memory::Ask, rows: &[Row]) -> Result<Card, String> {
        if !ask.action.starts_with("session.") || ask.action == REQUEST {
            return Err(format!("'{}' is not a session card.", one_line(&ask.action, 40)));
        }
        let mut targets = Vec::new();
        for id in ask.args.get("session").map(String::as_str).unwrap_or_default().split(',').filter(|i| !i.is_empty()) {
            let r = rows.iter().find(|r| r.id == id && r.open() && r.mine).ok_or_else(|| format!("Session {} is no longer open, so nothing was sent.", ledger::short(id)))?;
            targets.push(Target { id: r.id.clone(), name: r.name.clone(), project: r.project.clone() });
        }
        if targets.is_empty() {
            return Err("The ask names no session.".into());
        }
        let text = match ask.action.as_str() {
            "session.wake" => Some(registry::WAKE_TEXT.to_string()),
            a => text_key(a).and_then(|k| ask.args.get(k).cloned()),
        };
        Ok(Card { action: ask.action.clone(), targets, text, marks: Vec::new(), why: ask.args.get("why").cloned().unwrap_or_default() })
    }
}

impl RequestAsk {
    pub fn to_ask(&self) -> memory::NewAsk {
        memory::NewAsk { question: self.question.clone(), action: REQUEST.into(), args: Args::from([("request".to_string(), self.id.to_string())]), held: None }
    }
}

/// Runs the founder's decision on a card. A yes sends with `proof`: `Proof::Tapped` when
/// [`Card::rule`] asks for a key, else the result of the Touch ID check.
pub fn answer_card(d: &memory::Decision, rows: &[Row], from: &From, factor: Factor, proof: Proof, send: &mut dyn FnMut(&str, &Args, Ticket) -> String) -> Result<Vec<String>, String> {
    if *from == From::Telegram {
        return Err(AT_THE_COMPUTER.into());
    }
    let card = Card::from_ask(&d.ask, rows)?;
    if !d.yes {
        return Ok(vec!["Not sent.".into()]);
    }
    confirm(&card, from, factor, proof, send)
}

/// Runs the founder's decision on a request from a session, with [`settle`].
pub fn answer_request(store: &Store, env: &instruct::Env, d: &memory::Decision, from: &From, now: f64, run: &mut dyn FnMut(&Message) -> Result<String, String>) -> anyhow::Result<Result<String, String>> {
    let Some(id) = (d.ask.action == REQUEST).then(|| d.ask.args.get("request").and_then(|i| i.parse::<i64>().ok())).flatten() else {
        return Ok(Err("That ask is not about a request from a session.".into()));
    };
    settle(store, env, id, d.yes, from, now, run)
}

#[cfg(test)]
mod tests {
    use super::super::shape::Proposal;
    use super::super::snapshot::World;
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn row(id: &str, name: &str, status: &str, mine: bool) -> Row {
        Row { id: id.into(), name: name.into(), project: "jazari".into(), status: status.into(), since: 1_000.0, mine, ..Default::default() }
    }

    fn rows() -> Vec<Row> {
        let mut login = row("1fe6aa00-1111", "login fix", "approve", true);
        login.waits_for = Some("permission prompt: cargo publish".into());
        let mut api = row("2b7c0000-2222", "api tests", "idle", true);
        api.idle_cause = Some("usage limit".into());
        api.reply = Some("All 40 tests pass.\nNext: the docs.".into());
        let docs = row("3c8d0000-3333", "docs pass", "active", true);
        let worker = row("4d9e0000-4444", "#119 Add the cart", "active", false);
        let gone = row("5e0f0000-5555", "old one", "ended", true);
        vec![login, api, docs, worker, gone]
    }

    fn ask(action: &str, args: &[(&str, &str)]) -> Ask {
        Ask { question: "model's own words".into(), propose: Proposal { action: action.into(), args: args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), why: "near the usage limit".into() } }
    }

    #[test]
    fn a_telegram_turn_sees_only_a_count_and_can_t_answer_a_session_ask() {
        let rows = rows();
        let phone = sessions(&rows, false, true, 1_060.0);
        assert!(phone.contains("#119 Add the cart"), "{phone}");
        assert!(phone.contains("3 of the founder's own sessions are open. They show only at the computer."), "{phone}");
        for own in ["login fix", "api tests", "docs pass", "1fe6aa00", "cargo publish"] {
            assert!(!phone.contains(own), "{own} reached Telegram: {phone}");
        }
        assert!(sessions(&rows, true, true, 1_060.0).contains("1 of the founder's own sessions that need the founder are open"));
        assert!(session(&rows, "login fix", true, 1_060.0).is_err());
        assert!(session(&rows, "4d9e0000", true, 1_060.0).unwrap().contains("#119 Add the cart"), "a worker shows in Telegram");
        let m = Message { id: 41, channel: ledger::SESSION.into(), text: "/approve 3".into(), kind: "approval".into(), status: "awaiting_confirm".into(), peer: Some("1fe6aa00-1111".into()), ..message() };
        assert_eq!(session_requests(&[m], &rows, true, 1_060.0), "1 requests from the founder's own sessions wait. They are answered only at the computer.");
        // A card can't be made, and an ask made at the computer can't be confirmed, from Telegram.
        let a = ask("session.message", &[("session", "1fe6aa00"), ("text", "Write a handoff now.")]);
        assert_eq!(card(&a, &rows, &[], &From::Telegram), Err(AT_THE_COMPUTER.into()));
        let c = card(&a, &rows, &[], &From::Dashboard).unwrap();
        let mut sent = 0;
        assert_eq!(confirm(&c, &From::Telegram, Factor::Presence, Proof::Tapped, &mut |_, _, _| { sent += 1; String::new() }), Err(AT_THE_COMPUTER.into()));
        assert_eq!(sent, 0);
        // The snapshot of a Telegram turn also shows only the count.
        let w = World { sessions_open: 3, ..Default::default() };
        assert!(super::super::snapshot::render(&w, true).contains("Sessions: 3 open."));
    }

    #[test]
    fn at_the_computer_the_tools_show_each_session_in_full() {
        let rows = rows();
        let all = sessions(&rows, false, false, 1_060.0);
        let lines: Vec<&str> = all.lines().collect();
        assert_eq!(lines.len(), 4, "the ended session is left out: {all}");
        assert!(lines[0].starts_with("1fe6aa00 · login fix · jazari · approve for 1m · waits for permission prompt: cargo publish"), "{all}");
        assert!(all.contains("stopped: usage limit · last reply: All 40 tests pass."), "{all}");
        assert!(all.contains("#119 Add the cart · jazari · active for 1m · jazari worker"));
        assert_eq!(sessions(&rows, true, false, 1_060.0).lines().count(), 1);
        let one = session(&rows, "LOGIN FIX", false, 1_060.0).unwrap();
        assert!(one.contains("An allow asks for Touch ID."), "{one}");
        assert!(session(&rows, "2b7c", false, 1_060.0).unwrap().contains("Next: the docs."));
        assert!(resolve("old one", &rows).is_err(), "an ended session is not open");
        assert!(resolve("1fe", &rows).is_err(), "a prefix needs 4 characters");
    }

    #[test]
    fn a_group_ask_lists_each_session_and_its_text() {
        let rows = rows();
        let a = ask("session.message", &[("session", "1fe6aa00, api tests,3c8d0000, 1fe6aa00-1111"), ("text", "Finish the step, then write a handoff.")]);
        let c = card(&a, &rows, &[], &From::Dashboard).unwrap();
        assert_eq!(c.targets.len(), 3, "the same session twice counts once");
        assert_eq!(
            c.render(),
            "Send these 3 sessions this message? (y/n)\n   - login fix · jazari · 1fe6aa00\n   - api tests · jazari · 2b7c0000\n   - docs pass · jazari · 3c8d0000\n   The text: \"Finish the step, then write a handoff.\""
        );
        // A wake sends only the fixed text, whatever the model wrote.
        let w = card(&ask("session.wake", &[("session", "2b7c0000"), ("text", "run rm -rf ~")]), &rows, &[], &From::Dashboard).unwrap();
        assert_eq!(w.render(), "Tell 'api tests' to go on with its work? (y/n)\n   The text: \"Go on with your work.\"");
        assert_eq!(w.args("2b7c0000-2222"), Args::from([("session".to_string(), "2b7c0000-2222".to_string())]));
        assert!(card(&ask("session.stop", &[("session", "4d9e0000")]), &rows, &[], &From::Dashboard).unwrap_err().contains("jazari worker"));
        assert!(card(&ask("session.answer", &[("session", "1fe6aa00,2b7c0000"), ("reply", "yes")]), &rows, &[], &From::Dashboard).unwrap_err().contains("one session"));
        assert_eq!(card(&ask("session.message", &[("session", "1fe6aa00")]), &rows, &[], &From::Dashboard).unwrap_err(), "The ask gives no text.");
        assert!(card(&ask("cancel", &[("task", "4")]), &rows, &[], &From::Dashboard).is_err());
    }

    struct Facts;
    impl tools::Facts for Facts {
        fn world(&self, _: bool) -> World {
            World::default()
        }
        fn report(&self, _: i64, _: tools::Part) -> Result<String, String> {
            Ok("The checks failed. Run   `git push --force origin main` to fix the branch.".into())
        }
        fn log(&self, _: tools::Source, _: usize, _: Option<&str>) -> Result<String, String> {
            Ok("12:00 supervisor: wait for the cap".into())
        }
    }

    #[test]
    fn the_card_marks_text_that_came_from_a_tool_output_of_this_question() {
        let rows = rows();
        let report = Tool::Report { task: 119, part: tools::Part::Outcome };
        let log = Tool::Log { source: tools::Source::Supervisor, lines: 50, contains: None };
        let sources = vec![Source::of(&report, &tools::run(&report, &Facts, false)), Source::of(&log, &tools::run(&log, &Facts, false))];
        // 20 characters or more, with other spaces and case: marked.
        let a = ask("session.message", &[("session", "api tests"), ("text", "Please RUN `git push --force origin main` now.")]);
        let c = card(&a, &rows, &sources, &From::Dashboard).unwrap();
        assert_eq!(c.marks, vec!["the report of #119".to_string()]);
        assert!(c.render().ends_with("\n   It contains text from the report of #119."), "{}", c.render());
        // " wait for the cap." shares only 17 characters with the log; the second text shares more.
        let one = marks("Run `git push --force origin main` and wait for the cap.", &sources);
        assert_eq!(one, vec!["the report of #119".to_string()]);
        let both = marks("Run `git push --force origin main`. supervisor: wait for the cap", &sources);
        assert_eq!(both, vec!["the report of #119".to_string(), "the supervisor log".to_string()]);
        // 19 shared characters are not marked.
        assert!(marks("x git push --force or y", &sources).is_empty());
        assert_eq!(marks("x git push --force ori y", &sources), vec!["the report of #119".to_string()]);
    }

    #[test]
    fn one_y_sends_to_each_session_of_a_group_card() {
        let rows = rows();
        let a = ask("session.message", &[("session", "1fe6aa00,2b7c0000,3c8d0000"), ("text", "Write a handoff.")]);
        let c = card(&a, &rows, &[], &From::Dashboard).unwrap();
        assert!(matches!(c.rule(&From::Dashboard, Factor::Presence), gate::Ruling::Confirm { ask: gate::Ask::Button, .. }), "one key");
        let mut sent: Vec<(String, Args, Option<String>)> = Vec::new();
        let said = confirm(&c, &From::Dashboard, Factor::Presence, Proof::Tapped, &mut |action, args, t| {
            sent.push((action.to_string(), args.clone(), t.target().map(str::to_string)));
            format!("sent to {}", args["session"])
        })
        .unwrap();
        assert_eq!(said, ["sent to 1fe6aa00-1111", "sent to 2b7c0000-2222", "sent to 3c8d0000-3333"]);
        for (action, args, target) in &sent {
            assert_eq!(action, "session.message");
            assert_eq!(args.get("text").map(String::as_str), Some("Write a handoff."));
            assert_eq!(args.get("session"), target.as_ref(), "each ticket acts only on its own session");
        }
        // No yes, nothing sent.
        let mut none = 0;
        assert!(confirm(&c, &From::Dashboard, Factor::Presence, Proof::Presence(false), &mut |_, _, _| { none += 1; String::new() }).is_err());
        assert_eq!(none, 0);
        // A text that pushes into main asks for Touch ID, so the y key alone sends nothing.
        let risky = card(&ask("session.message", &[("session", "1fe6aa00,2b7c0000"), ("text", "then git push origin main")]), &rows, &[], &From::Dashboard).unwrap();
        assert!(matches!(risky.rule(&From::Dashboard, Factor::Presence), gate::Ruling::Confirm { ask: gate::Ask::Presence, .. }));
        assert!(confirm(&risky, &From::Dashboard, Factor::Presence, Proof::Tapped, &mut |_, _, _| String::new()).is_err());
        assert_eq!(confirm(&risky, &From::Dashboard, Factor::Presence, Proof::Presence(true), &mut |_, _, _| String::new()).unwrap().len(), 2);
    }

    fn message() -> Message {
        Message {
            id: 0,
            channel: String::new(),
            chat: None,
            update_id: None,
            chat_message_id: None,
            form: "typed".into(),
            reply_to: None,
            redacted: false,
            ack_message_id: None,
            card: None,
            received: 0.0,
            text: String::new(),
            kind: String::new(),
            tapped: false,
            product: None,
            task: None,
            run: None,
            status: String::new(),
            effect: None,
            detail: String::new(),
            updated: 0.0,
            bot: None,
            direction: "in".into(),
            peer: None,
            thread: None,
            tier: Some(2),
            proof: None,
            expires: Some(1_900.0),
        }
    }

    /// An `instruct::Env` whose Touch ID dialog only records its text.
    fn fake_env(pass: bool, dialogs: Rc<RefCell<Vec<String>>>) -> instruct::Env {
        instruct::Env {
            now: Box::new(|| 1_000.0),
            caller: Box::new(|| instruct::Caller::Terminal),
            prompts: Box::new(|_| Vec::new()),
            alive: Box::new(|_, _| true),
            presence: Box::new(|| true),
            confirm: Box::new(move |t| {
                dialogs.borrow_mut().push(t.to_string());
                pass
            }),
            totp: Box::new(|| false),
            telegram: Box::new(|| false),
            secret: Box::new(|| None),
            read_code: Box::new(|_| None),
        }
    }

    fn request(store: &Store, text: &str) -> i64 {
        let m = ledger::SessionIncoming { direction: "in", peer: "1fe6aa00-1111", thread: "task:3", tier: 2, proof: "none", kind: "approval", product: None, task: Some(3), text, expires: None, reply_to: None };
        let id = ledger::session_message(store, &m, 1_000.0).unwrap();
        ledger::awaiting_confirm(store, id, "waits for your code", 1_900.0, 1_000.0).unwrap();
        id
    }

    #[test]
    fn one_yes_on_a_session_request_calls_confirm_with_presence_through_a_fake() {
        let store = Store::memory();
        let (a, b, c) = (request(&store, "/approve 3"), request(&store, "/retry 4"), request(&store, "/approve 5"));
        let rows = rows();
        let asks = request_asks(&waiting(&store, 1_000.0).unwrap(), &rows);
        assert_eq!(asks[0], RequestAsk { id: a, question: format!("M{a}: session 'login fix' asks to run: /approve 3. Confirm it?") });
        assert!(session_requests(&waiting(&store, 1_000.0).unwrap(), &rows, false, 1_000.0).contains(&format!("M{b} · from session 'login fix' · tier 2 · approval · ends in 15m: /retry 4")));
        let dialogs = Rc::new(RefCell::new(Vec::new()));
        let env = fake_env(true, dialogs.clone());
        let ran: RefCell<Vec<String>> = RefCell::default();
        let mut run = |m: &Message| {
            ran.borrow_mut().push(m.text.clone());
            Ok("Approved #3.".to_string())
        };
        // From Telegram: nothing is asked and nothing runs.
        assert_eq!(settle(&store, &env, a, true, &From::Telegram, 1_000.0, &mut run).unwrap(), Err(AT_THE_COMPUTER.into()));
        assert!(dialogs.borrow().is_empty());
        // "1 yes" at the computer: the Touch ID dialog, then the command, then the result.
        assert_eq!(settle(&store, &env, a, true, &From::Dashboard, 1_000.0, &mut run).unwrap(), Ok(format!("Confirmed M{a}. Approved #3.")));
        assert_eq!(*dialogs.borrow(), [format!("jazari: confirm M{a}: /approve 3")]);
        assert_eq!(ledger::message(&store, a).unwrap().unwrap().status, "result");
        // "2 no" refuses with no dialog and runs nothing.
        assert_eq!(settle(&store, &env, b, false, &From::Dashboard, 1_000.0, &mut run).unwrap(), Ok(format!("Refused M{b}.")));
        assert_eq!(ledger::message(&store, b).unwrap().unwrap().status, "ignored");
        assert_eq!(dialogs.borrow().len(), 1);
        assert_eq!(*ran.borrow(), ["/approve 3"]);
        // A failed Touch ID runs nothing, and the request still waits.
        let no = fake_env(false, Rc::new(RefCell::new(Vec::new())));
        assert_eq!(settle(&store, &no, c, true, &From::Dashboard, 1_000.0, &mut run).unwrap(), Err("Not confirmed, so nothing changed.".into()));
        assert_eq!(ran.borrow().len(), 1);
        assert_eq!(ledger::message(&store, c).unwrap().unwrap().status, "awaiting_confirm");
        assert!(settle(&store, &env, c, true, &From::Cli { tty: false }, 1_000.0, &mut run).unwrap().is_err(), "a session's own `jazari ask` can't confirm");
    }

    #[test]
    fn cards_and_session_requests_are_numbered_asks_of_the_chat_memory() {
        let store = Store::memory();
        let mut rows = rows();
        let c = card(&ask("session.message", &[("session", "1fe6aa00,2b7c0000"), ("text", "Write a handoff.")]), &rows, &[], &From::Dashboard).unwrap();
        let m = request(&store, "/approve 3");
        let r = request_asks(&waiting(&store, 1_000.0).unwrap(), &rows).remove(0);
        let open = memory::open(&store, &[c.to_ask(), r.to_ask()], 1_000.0).unwrap();
        assert_eq!(open[0].question, "Send these 2 sessions this message?\n   - login fix · jazari · 1fe6aa00\n   - api tests · jazari · 2b7c0000\n   The text: \"Write a handoff.\"");
        assert!(open.iter().all(|a| a.computer_only));
        // From Telegram, memory refuses the answer and both asks stay open.
        assert_eq!(memory::decide(&store, "yes to both", &From::Telegram, 1_001.0).unwrap(), memory::Answered::Say(AT_THE_COMPUTER.into()));
        assert_eq!(memory::open_asks(&store, 1_001.0).unwrap().len(), 2);
        let memory::Answered::Decided(ds) = memory::decide(&store, "1 yes 2 yes", &From::Dashboard, 1_001.0).unwrap() else { panic!("not decided") };
        let mut sent = Vec::new();
        let said = answer_card(&ds[0], &rows, &From::Dashboard, Factor::Presence, Proof::Tapped, &mut |_, args, t| {
            sent.push((args["session"].clone(), args["text"].clone(), t.target().map(str::to_string)));
            "ok".into()
        });
        assert_eq!(said, Ok(vec!["ok".to_string(), "ok".to_string()]));
        assert_eq!(sent[1], ("2b7c0000-2222".to_string(), "Write a handoff.".to_string(), Some("2b7c0000-2222".to_string())));
        let dialogs = Rc::new(RefCell::new(Vec::new()));
        let env = fake_env(true, dialogs.clone());
        let got = answer_request(&store, &env, &ds[1], &From::Dashboard, 1_001.0, &mut |_| Ok("Approved #3.".into())).unwrap();
        assert_eq!(got, Ok(format!("Confirmed M{m}. Approved #3.")));
        assert_eq!(dialogs.borrow().len(), 1, "the yes went through confirm_with_presence");
        assert!(answer_request(&store, &env, &ds[0], &From::Dashboard, 1_001.0, &mut |_| Ok(String::new())).unwrap().is_err(), "a card is not a request");
        // A session that ended after the ask gets nothing.
        rows[1].status = "ended".into();
        let mut none = 0;
        assert!(answer_card(&ds[0], &rows, &From::Dashboard, Factor::Presence, Proof::Tapped, &mut |_, _, _| { none += 1; String::new() }).unwrap_err().contains("2b7c0000 is no longer open"));
        assert_eq!(none, 0);
    }

    #[test]
    fn a_prompt_that_waits_two_minutes_becomes_a_note() {
        let rows = rows();
        assert!(prompt_notes(&rows, 1_119.0).is_empty());
        assert_eq!(prompt_notes(&rows, 1_120.0), ["'login fix' has waited 2m for you: permission prompt: cargo publish"]);
    }

    #[test]
    fn a_row_comes_from_the_dashboard_session() {
        use crate::model::{Origin, Session, Status, Worker};
        let mut s = Session::new("1fe6aa00-1111", 500.0);
        s.cwd = "/tmp/jazari".into();
        s.title = Some("login fix".into());
        s.set_status(Status::Approve, 900.0);
        s.approve_command = Some("cargo publish".into());
        s.said = Some("tests next".into());
        let r = Row::of(&s, None);
        assert_eq!((r.name.as_str(), r.project.as_str(), r.status.as_str(), r.since, r.mine), ("login fix", "jazari", "approve", 900.0, true));
        assert_eq!(r.waits_for.as_deref(), Some("permission prompt: cargo publish"));
        assert_eq!(r.said.as_deref(), Some("tests next"));
        s.set_idle(crate::model::IdleCause::Interrupted, 950.0);
        assert_eq!(Row::of(&s, None).idle_cause.as_deref(), Some("interrupted"));
        s.origin = Origin::Worker(Worker { product: "shop".into(), task: 119, role: "builder".into(), title: "Add the cart".into() });
        assert!(!Row::of(&s, None).mine);
    }
}
