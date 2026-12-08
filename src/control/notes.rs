//! Proactive notes: code turns build events and waiting sessions into short notes, so the
//! founder learns what changed without a question. No model runs here. The rules against noise:
//! - One note for each kind and subject (a task, a session or the supervisor) in each state. A
//!   note comes again only when the state changes.
//! - Events that come at most [`MERGE_SECS`] after the one before become one note.
//! - A note has at most [`MAX_LINES`] lines, and no history.
//! - The dashboard shows at most one new note in each [`SHOW_EVERY_SECS`] ([`Strip`]). The
//!   strip keeps the others, so "what happened?" can list them all.
//!
//! Telegram gets a note only when [`pushes`] says so: when the founder must decide.

use crate::jazari::feed::{self, Event};
use crate::jazari::store::{Store, clock};
use crate::model::{Session, Status};
use std::collections::{HashMap, HashSet, VecDeque};

// The kinds of build events that give a note, besides the status changes of tasks and
// `feed::DUPLICATE`. The writer puts the line for the founder in `detail`, and the state in
// `data.state` (else the note's state is `detail`).

/// The supervisor waits, with a reason. `data.reason` is the state. `data.cap_only` is true when
/// only a change of a cap can end the pause.
pub const PAUSED: &str = "budget.paused";
/// The supervisor runs and a task can start, but its last decision is old.
pub const STALE: &str = "supervisor.stale";
/// A follow-up starts before a milestone task of the same product.
pub const ORDER: &str = "queue.order";
/// Main moved, and a running or blocked branch now conflicts with it.
pub const MAIN_MOVED: &str = "main.moved";
/// jazari's share passed 80% of a cap. `data.window` (the window's reset time) is the state, so
/// the note comes one time per window.
pub const USAGE_RISING: &str = "usage.rising";
/// The auto fixes failed twice on the same task, so the chat stopped trying.
pub const AUTO_STOPPED: &str = "auto.stopped";
/// The chat opened a numbered ask on its own. `data.telegram` is true when Telegram can answer it.
pub const ASK: &str = "control.ask";
/// The chat explained on its own why a task is blocked or failed, and what would fix it.
pub const DIAGNOSIS: &str = "control.diagnosis";
/// An instruction from a session waits in the gate for the founder. `data.session` is its id.
pub const SESSION_REQUEST: &str = "session.request";

/// Events at most this many seconds apart become one note.
pub const MERGE_SECS: f64 = 60.0;
/// The most lines of one note.
pub const MAX_LINES: usize = 3;
/// How long a normal session waits for a permission or a question before it gets a note.
pub const SESSION_WAIT_SECS: f64 = 120.0;
/// The dashboard shows at most one new note in this many seconds.
pub const SHOW_EVERY_SECS: f64 = 300.0;
/// The longest line of a note.
const LINE_CHARS: usize = 200;
/// The most notes that the strip keeps for "what happened?".
const KEPT: usize = 50;
/// How often the dashboard reads the build events.
const READ_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// What a note is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Blocked,
    Failed,
    /// A task waits for the founder's answer or approval.
    Waits,
    /// A numbered ask. `telegram`: Telegram can answer it.
    Ask { telegram: bool },
    /// The auto fixes failed twice on one task, and the chat stopped trying.
    AutoStopped,
    /// The chat's own diagnosis of a blocked or failed task. Its asks are notes of their own.
    Diagnosis,
    /// The supervisor waits. `cap_only`: only a change of a cap ends the pause.
    Paused { cap_only: bool },
    Stale,
    Duplicate,
    Order,
    MainMoved,
    UsageRising,
    /// A normal session waits for a permission or a question.
    SessionWaits,
    /// An instruction from a session waits in the gate.
    SessionRequest,
    /// Memory is high, and the founder chooses which apps to close.
    CloseApps,
    /// In away mode, a request from a linked session waits for the founder's code and PIN.
    Confirm,
}

impl Kind {
    /// The name of the state that a note of this kind changes. The statuses of one task share
    /// one state, so "blocked" after "running" is a change, and "blocked" again is not.
    fn key(self) -> &'static str {
        match self {
            Kind::Blocked | Kind::Failed | Kind::Waits => "task",
            Kind::Ask { .. } => "ask",
            Kind::AutoStopped => "auto",
            Kind::Diagnosis => "diagnosis",
            Kind::Paused { .. } => "paused",
            Kind::Stale => "stale",
            Kind::Duplicate => "duplicate",
            Kind::Order => "order",
            Kind::MainMoved => "main",
            Kind::UsageRising => "usage",
            Kind::SessionWaits => "session.waits",
            Kind::SessionRequest => "session.request",
            Kind::CloseApps => "close-apps",
            Kind::Confirm => "confirm",
        }
    }
}

/// One note for the founder.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub kind: Kind,
    pub task: Option<i64>,
    /// The normal session that the note is about, by its id. Such a note never goes to Telegram.
    pub session: Option<String>,
    /// What the note is about now. The same state again gives no new note.
    pub state: String,
    /// The first lines, at most [`MAX_LINES`]. [`Note::text`] gives the note as it shows.
    pub lines: Vec<String>,
    /// How many events the note holds.
    pub count: usize,
    /// When the note's first and last events happened.
    pub at: f64,
    pub last: f64,
    /// The id of the note's first build event, if it came from one.
    pub event: Option<i64>,
}

impl Note {
    /// A note of one line.
    pub fn new(kind: Kind, line: &str, now: f64) -> Note {
        Note { kind, task: None, session: None, state: String::new(), lines: vec![one_line(line)], count: 1, at: now, last: now, event: None }
    }

    /// The note of a card in the outbox: a task's question or approval, or the confirmation of
    /// a request from a session that Telegram answers with the code and the PIN.
    pub fn card(task: Option<i64>, now: f64) -> Note {
        let kind = if task.is_some() { Kind::Waits } else { Kind::Confirm };
        Note { task, ..Note::new(kind, "a card that waits for your answer", now) }
    }

    /// The note as it shows: at most [`MAX_LINES`] lines. When more events came, the last line
    /// counts them.
    pub fn text(&self) -> String {
        if self.count <= MAX_LINES {
            return self.lines.join("\n");
        }
        let mut lines: Vec<String> = self.lines.iter().take(MAX_LINES - 1).cloned().collect();
        lines.push(format!("and {} more", self.count - (MAX_LINES - 1)));
        lines.join("\n")
    }

    fn subject(&self) -> String {
        match (&self.session, self.task) {
            (Some(s), _) => s.clone(),
            (None, Some(t)) => t.to_string(),
            (None, None) => String::new(),
        }
    }

    /// Adds a later note of the same kind.
    fn absorb(&mut self, other: Note) {
        if self.task != other.task {
            self.task = None;
        }
        if self.session != other.session {
            self.session = self.session.take().or(other.session);
        }
        for line in other.lines {
            if self.lines.len() < MAX_LINES {
                self.lines.push(line);
            }
        }
        self.count += other.count;
        self.last = self.last.max(other.last);
    }
}

fn one_line(text: &str) -> String {
    crate::hook::truncate(&text.split_whitespace().collect::<Vec<_>>().join(" "), LINE_CHARS)
}

/// Whether Telegram gets the note. Telegram gets a push only when the founder must decide:
/// - a numbered ask that Telegram can answer.
/// - a task that waits for the founder's answer or approval.
/// - the auto fixes that failed twice on one task.
/// - a pause that only a change of a cap can end.
///
/// Two cards from before these notes also push: the card about closing apps, and the card that
/// confirms a request from a session in away mode.
///
/// A note about a normal session that the founder started by hand never goes to Telegram. The
/// match has no catch-all, so a new kind must say whether it pushes.
pub fn pushes(note: &Note) -> bool {
    if note.session.is_some() {
        return false;
    }
    match note.kind {
        Kind::Ask { telegram } => telegram,
        Kind::Waits | Kind::AutoStopped => true,
        Kind::Paused { cap_only } => cap_only,
        // The founder must act on the machine's health. The card has no button, so Telegram
        // changes nothing on the machine.
        Kind::CloseApps => true,
        // The founder chose away mode for this. The confirmation needs the authenticator code and
        // the PIN, and the confirmed request runs only builder commands (jazari's sandbox work).
        Kind::Confirm => true,
        Kind::Blocked
        | Kind::Failed
        | Kind::Diagnosis
        | Kind::Stale
        | Kind::Duplicate
        | Kind::Order
        | Kind::MainMoved
        | Kind::UsageRising
        | Kind::SessionWaits
        | Kind::SessionRequest => false,
    }
}

/// The note of one build event. `waits`: the event's task waits for the founder now. A status
/// change other than blocked or failed, a priority change and a branch check give no note.
pub fn from_event(e: &Event, waits: bool) -> Option<Note> {
    let state = || e.data["state"].as_str().map(str::to_string).unwrap_or_else(|| e.detail.clone());
    let own_line = || format!("{} {}", clock(e.at), e.detail);
    let (kind, line, state) = match e.kind.as_str() {
        "task.blocked" if waits => (Kind::Waits, e.line(), "blocked".to_string()),
        "task.blocked" => (Kind::Blocked, e.line(), "blocked".to_string()),
        "task.failed" => (Kind::Failed, e.line(), "failed".to_string()),
        feed::DUPLICATE => (Kind::Duplicate, e.line(), e.data["like"].to_string()),
        PAUSED => {
            let reason = e.data["reason"].as_str().map(str::to_string).unwrap_or_else(state);
            (Kind::Paused { cap_only: e.data["cap_only"].as_bool().unwrap_or(false) }, own_line(), reason)
        }
        USAGE_RISING => (Kind::UsageRising, own_line(), e.data["window"].as_str().map(str::to_string).unwrap_or_else(|| e.data["window"].to_string())),
        STALE => (Kind::Stale, own_line(), state()),
        ORDER => (Kind::Order, own_line(), state()),
        MAIN_MOVED => (Kind::MainMoved, own_line(), state()),
        AUTO_STOPPED => (Kind::AutoStopped, own_line(), state()),
        DIAGNOSIS => (Kind::Diagnosis, own_line(), state()),
        ASK => (Kind::Ask { telegram: e.data["telegram"].as_bool().unwrap_or(false) }, own_line(), state()),
        SESSION_REQUEST => (Kind::SessionRequest, own_line(), state()),
        _ => return None,
    };
    let mut note = Note::new(kind, &line, e.at);
    note.task = e.task;
    note.state = state;
    note.event = Some(e.id);
    if kind == Kind::SessionRequest {
        // A request without its session's id is still about a session.
        note.session = Some(e.data["session"].as_str().unwrap_or("a session").to_string());
    }
    Some(note)
}

/// Whether an event is a task's status change.
fn status_of(e: &Event) -> Option<&str> {
    if e.kind == feed::DUPLICATE || e.kind == feed::PRIORITY {
        return None;
    }
    e.kind.strip_prefix("task.")
}

/// A normal session that waits for the founder.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub id: String,
    pub name: String,
    /// The permission prompt or the question, in one line.
    pub prompt: String,
    /// When it started to wait.
    pub since: f64,
}

/// The normal sessions that wait for a permission or a question. jazari's workers and teams are
/// left out: their questions reach the founder as tasks that wait.
pub fn waiting<'a>(sessions: impl IntoIterator<Item = &'a Session>) -> Vec<Waiting> {
    sessions
        .into_iter()
        .filter(|s| s.worker().is_none() && s.team().is_none())
        .filter_map(|s| {
            let prompt = match s.status {
                Status::Approve => format!("permission: {}", s.approve_command.as_deref().unwrap_or(&s.detail)),
                Status::Question => format!("a question: {}", s.detail),
                _ => return None,
            };
            Some(Waiting { id: s.id.clone(), name: s.name(), prompt, since: s.status_since })
        })
        .collect()
}

/// The notes as they form. A repeat of the same state is dropped, and a note takes new events
/// until [`MERGE_SECS`] pass with no new event.
#[derive(Debug, Default)]
pub struct Notes {
    /// The last state of each kind and subject that gave a note.
    seen: HashMap<(&'static str, String), String>,
    /// Notes that can still take a new event.
    open: Vec<Note>,
    /// The id of the last build event read.
    read: i64,
}

impl Notes {
    /// Notes that start after the build event `id`, so older events give no note.
    pub fn after(id: i64) -> Notes {
        Notes { read: id, ..Default::default() }
    }

    /// The id of the last build event read.
    pub fn read(&self) -> i64 {
        self.read
    }

    /// The build event after which a new reader must start so that it loses no note: the event
    /// before the first event of a note that is not ready yet.
    pub fn safe_after(&self) -> i64 {
        self.open.iter().filter_map(|n| n.event).map(|id| id - 1).min().map_or(self.read, |id| id.min(self.read))
    }

    /// Takes new build events, oldest first. `waits`: whether a task waits for the founder now.
    pub fn take(&mut self, events: &[Event], waits: &dyn Fn(i64) -> bool) {
        for e in events {
            if e.id <= self.read {
                continue;
            }
            self.read = e.id;
            if let (Some(status), Some(task)) = (status_of(e), e.task)
                && !matches!(status, "blocked" | "failed")
            {
                // A task that runs again can give a new note when it stops again.
                self.seen.insert(("task", task.to_string()), status.to_string());
                continue;
            }
            if let Some(n) = from_event(e, e.task.is_some_and(waits)) {
                self.add(n);
            }
        }
    }

    /// Takes the normal sessions that wait now. A session that waits for [`SESSION_WAIT_SECS`]
    /// or longer gets a note, one time for each prompt.
    pub fn sessions(&mut self, waiting: &[Waiting], now: f64) {
        for w in waiting.iter().filter(|w| now - w.since >= SESSION_WAIT_SECS) {
            let mut n = Note::new(Kind::SessionWaits, &format!("{} {} waits for your {}", clock(w.since), w.name, w.prompt), now);
            n.session = Some(w.id.clone());
            n.state = format!("{}:{}", w.since, w.prompt);
            self.add(n);
        }
    }

    /// Adds a note, unless the same state gave a note already. A note that comes at most
    /// [`MERGE_SECS`] after an open note of the same kind joins it.
    pub fn add(&mut self, n: Note) {
        let key = (n.kind.key(), n.subject());
        if self.seen.get(&key) == Some(&n.state) {
            return;
        }
        self.seen.insert(key, n.state.clone());
        let session = n.session.is_some();
        if let Some(open) = self.open.iter_mut().rev().find(|o| o.kind == n.kind && o.session.is_some() == session)
            && n.at - open.last <= MERGE_SECS
        {
            open.absorb(n);
            return;
        }
        self.open.push(n);
    }

    /// The notes that can take no more events: more than [`MERGE_SECS`] passed after their last
    /// event. Oldest first.
    pub fn ready(&mut self, now: f64) -> Vec<Note> {
        let (ready, open): (Vec<Note>, Vec<Note>) = std::mem::take(&mut self.open).into_iter().partition(|n| now - n.last > MERGE_SECS);
        self.open = open;
        ready
    }
}

/// The build events after the event `after`, and the tasks among them that wait for the founder
/// now.
pub fn read(store: &Store, after: i64) -> anyhow::Result<(Vec<Event>, HashSet<i64>)> {
    let events = feed::after(store, after, feed::MAX_READ)?;
    let mut waits = HashSet::new();
    for task in events.iter().filter(|e| e.kind == "task.blocked").filter_map(|e| e.task) {
        if store.task(task)?.is_some_and(|t| t.question.is_some() || t.approval.is_some()) {
            waits.insert(task);
        }
    }
    Ok((events, waits))
}

/// The notes of the dashboard: the strip over the input field shows at most one new note in
/// [`SHOW_EVERY_SECS`], and "what happened?" lists them all.
#[derive(Debug, Default)]
pub struct Strip {
    /// Notes that are not shown yet, oldest first.
    queue: VecDeque<Note>,
    /// When the strip last showed a new note.
    shown: Option<f64>,
    /// The newest [`KEPT`] notes, oldest first.
    all: Vec<Note>,
}

impl Strip {
    pub fn push(&mut self, n: Note) {
        self.all.push(n.clone());
        if self.all.len() > KEPT {
            self.all.remove(0);
        }
        self.queue.push_back(n);
    }

    /// The next note to show, at most one in [`SHOW_EVERY_SECS`]. When several wait, the newest
    /// shows, and the others stay in [`Strip::all`].
    pub fn next(&mut self, now: f64) -> Option<Note> {
        if self.shown.is_some_and(|at| now - at < SHOW_EVERY_SECS) {
            return None;
        }
        let n = self.queue.pop_back()?;
        self.queue.clear();
        self.shown = Some(now);
        Some(n)
    }

    /// Every note that the strip kept, oldest first.
    pub fn all(&self) -> &[Note] {
        &self.all
    }
}

/// The dashboard's notes. A thread reads the build events every [`READ_EVERY`], and only when
/// jazari's store exists. The dashboard adds its waiting sessions in `tick()`.
pub struct Watch {
    rx: std::sync::mpsc::Receiver<(Vec<Event>, HashSet<i64>)>,
    pub notes: Notes,
    pub strip: Strip,
}

impl Watch {
    pub fn start() -> Watch {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut store: Option<Store> = None;
            let mut after: Option<i64> = None;
            loop {
                if store.is_none() && crate::jazari::dir().join("jazari.db").exists() {
                    store = crate::jazari::open().ok();
                }
                if let Some(s) = &store {
                    // Events from before the dashboard started give no note.
                    if after.is_none() {
                        after = feed::last_id(s).ok();
                    }
                    if let Some(id) = after
                        && let Ok((events, waits)) = read(s, id)
                        && let Some(last) = events.last()
                    {
                        after = Some(last.id);
                        if tx.send((events, waits)).is_err() {
                            return;
                        }
                    }
                }
                std::thread::sleep(READ_EVERY);
            }
        });
        Watch { rx, notes: Notes::default(), strip: Strip::default() }
    }

    /// Takes the events that the thread read and the sessions that wait now. Returns the note
    /// that the strip shows now, if any.
    pub fn poll(&mut self, waiting: &[Waiting], now: f64) -> Option<Note> {
        for (events, waits) in self.rx.try_iter() {
            self.notes.take(&events, &|t| waits.contains(&t));
        }
        self.notes.sessions(waiting, now);
        for n in self.notes.ready(now) {
            self.strip.push(n);
        }
        self.strip.next(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::store::NewTask;
    use serde_json::{Value, json};

    fn event(id: i64, at: f64, kind: &str, task: Option<i64>, data: Value) -> Event {
        Event { id, at, kind: kind.into(), product: Some("shop".into()), task, detail: format!("detail {id}"), data }
    }

    fn status(id: i64, at: f64, task: i64, to: &str) -> Event {
        event(id, at, &format!("task.{to}"), Some(task), json!({"to": to, "reason": "the checks failed"}))
    }

    fn none(_: i64) -> bool {
        false
    }

    #[test]
    fn the_same_state_again_gives_one_note() {
        let mut n = Notes::default();
        // Telegram can send the same update again, and two writers can see one change.
        n.take(&[status(1, 0.0, 7, "failed"), status(2, 1.0, 7, "failed")], &none);
        n.add(Note { state: "failed".into(), task: Some(7), ..Note::new(Kind::Failed, "again", 2.0) });
        let notes = n.ready(100.0);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].count, 1, "the repeats were dropped, not merged");
        // A new state of the same task is a new note.
        n.take(&[status(3, 200.0, 7, "queued"), status(4, 210.0, 7, "failed")], &none);
        assert_eq!(n.ready(400.0).len(), 1, "failed after a retry is a change");
        n.take(&[status(5, 500.0, 7, "failed")], &none);
        assert!(n.ready(700.0).is_empty(), "failed while failed is not");
    }

    #[test]
    fn a_pause_shows_only_when_its_reason_changes() {
        let mut n = Notes::default();
        let paused = |id, at, reason: &str| event(id, at, PAUSED, None, json!({"reason": reason}));
        n.take(&[paused(1, 0.0, "the 5-hour cap"), paused(2, 300.0, "the 5-hour cap"), paused(3, 600.0, "the 7-day cap")], &none);
        let notes = n.ready(1_000.0);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1].state, "the 7-day cap");
    }

    #[test]
    fn events_at_most_60_seconds_apart_become_one_note() {
        let mut n = Notes::default();
        // The last event comes 61 seconds after the one before it, so it starts a new note.
        n.take(&[status(1, 0.0, 1, "failed"), status(2, 60.0, 2, "failed"), status(3, 100.0, 3, "failed"), status(4, 161.0, 4, "failed")], &none);
        assert!(n.ready(150.0).is_empty(), "a note waits until 60 seconds pass with no new event");
        let notes = n.ready(300.0);
        assert_eq!(notes.len(), 2);
        let note = &notes[0];
        assert_eq!((note.count, note.task, note.at, note.last), (3, None, 0.0, 100.0));
        assert_eq!((notes[1].count, notes[1].task), (1, Some(4)));
    }

    #[test]
    fn different_kinds_stay_apart() {
        let mut n = Notes::default();
        n.take(&[status(1, 0.0, 1, "failed"), status(2, 5.0, 2, "blocked"), event(3, 6.0, AUTO_STOPPED, Some(1), json!({}))], &none);
        let kinds: Vec<Kind> = n.ready(100.0).into_iter().map(|n| n.kind).collect();
        assert_eq!(kinds, [Kind::Failed, Kind::Blocked, Kind::AutoStopped]);
    }

    #[test]
    fn a_note_has_at_most_3_lines() {
        let mut n = Notes::default();
        let events: Vec<Event> = (1..=7).map(|i| status(i, i as f64, i, "failed")).collect();
        n.take(&events, &none);
        let note = n.ready(100.0).remove(0);
        let text = note.text();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.ends_with("and 5 more"), "{text}");
        assert!(note.lines.len() <= MAX_LINES);
        // A long line stays one line.
        let long = Note::new(Kind::Stale, &format!("one\ntwo {}", "x".repeat(500)), 0.0);
        assert_eq!(long.text().lines().count(), 1);
        assert!(long.text().chars().count() <= LINE_CHARS);
    }

    #[test]
    fn a_blocked_task_that_waits_for_the_founder_is_a_decision() {
        let mut n = Notes::default();
        n.take(&[status(1, 0.0, 9, "blocked"), status(2, 0.0, 10, "blocked")], &|t| t == 9);
        let notes = n.ready(100.0);
        assert_eq!(notes.iter().map(|n| (n.kind, n.task)).collect::<Vec<_>>(), [(Kind::Waits, Some(9)), (Kind::Blocked, Some(10))]);
    }

    #[test]
    fn pushes_only_the_4_cases_where_the_founder_decides() {
        let note = |kind| Note::new(kind, "x", 0.0);
        let pushed = [Kind::Ask { telegram: true }, Kind::Waits, Kind::AutoStopped, Kind::Paused { cap_only: true }];
        for kind in pushed {
            assert!(pushes(&note(kind)), "{kind:?}");
        }
        let kept = [
            Kind::Ask { telegram: false },
            Kind::Paused { cap_only: false },
            Kind::Blocked,
            Kind::Failed,
            Kind::Diagnosis,
            Kind::Stale,
            Kind::Duplicate,
            Kind::Order,
            Kind::MainMoved,
            Kind::UsageRising,
            Kind::SessionWaits,
            Kind::SessionRequest,
        ];
        for kind in kept {
            assert!(!pushes(&note(kind)), "{kind:?} stays in the dashboard");
        }
        assert!(pushes(&Note::card(Some(3), 0.0)), "a task's card waits for a decision");
    }

    #[test]
    fn the_card_about_closing_apps_pushes() {
        assert!(pushes(&Note::new(Kind::CloseApps, "memory is high", 0.0)));
    }

    #[test]
    fn the_away_mode_confirm_card_pushes() {
        let card = Note::card(None, 0.0);
        assert_eq!(card.kind, Kind::Confirm, "an outbox card with no task confirms a request");
        assert!(pushes(&card));
    }

    #[test]
    fn a_note_about_a_normal_session_never_pushes() {
        for kind in [Kind::Ask { telegram: true }, Kind::Waits, Kind::AutoStopped, Kind::Paused { cap_only: true }, Kind::CloseApps, Kind::Confirm, Kind::SessionWaits] {
            let n = Note { session: Some("1fe6aa00".into()), ..Note::new(kind, "x", 0.0) };
            assert!(!pushes(&n), "{kind:?}");
        }
        // A request from a session is about a session, even with no id.
        let mut n = Notes::default();
        n.take(&[event(1, 0.0, SESSION_REQUEST, None, json!({}))], &none);
        let note = n.ready(100.0).remove(0);
        assert!(note.session.is_some() && !pushes(&note));
        // An ask that only the computer can answer stays there too.
        let e = event(2, 0.0, ASK, None, json!({"telegram": false}));
        assert!(!pushes(&from_event(&e, false).unwrap()));
        assert!(pushes(&from_event(&event(3, 0.0, ASK, None, json!({"telegram": true})), false).unwrap()));
    }

    #[test]
    fn a_waiting_session_gets_a_dashboard_note_after_2_minutes() {
        let mut n = Notes::default();
        let w = Waiting { id: "1fe6aa00".into(), name: "login".into(), prompt: "permission: cargo test".into(), since: 1_000.0 };
        n.sessions(std::slice::from_ref(&w), 1_119.0);
        assert!(n.ready(1_300.0).is_empty(), "under 2 minutes: no note");
        n.sessions(std::slice::from_ref(&w), 1_120.0);
        n.sessions(std::slice::from_ref(&w), 1_200.0);
        let notes = n.ready(1_300.0);
        assert_eq!(notes.len(), 1, "one note for one prompt");
        let note = &notes[0];
        assert_eq!((note.kind, note.session.as_deref()), (Kind::SessionWaits, Some("1fe6aa00")));
        assert!(note.text().contains("login waits for your permission: cargo test"), "{}", note.text());
        assert!(!pushes(note), "only in the dashboard");
        // A new prompt later is a new note.
        let next = Waiting { prompt: "a question: which branch?".into(), since: 2_000.0, ..w };
        n.sessions(&[next], 2_200.0);
        assert_eq!(n.ready(2_300.0).len(), 1);
    }

    #[test]
    fn the_strip_shows_one_new_note_in_5_minutes_and_keeps_them_all() {
        let mut s = Strip::default();
        s.push(Note::new(Kind::Failed, "first", 0.0));
        assert_eq!(s.next(0.0).map(|n| n.lines[0].clone()).as_deref(), Some("first"));
        s.push(Note::new(Kind::Failed, "second", 10.0));
        s.push(Note::new(Kind::Failed, "third", 20.0));
        assert!(s.next(299.0).is_none());
        assert_eq!(s.next(300.0).map(|n| n.lines[0].clone()).as_deref(), Some("third"), "the newest shows");
        assert!(s.next(1_000.0).is_none(), "the older one is not shown late");
        assert_eq!(s.all().len(), 3);
    }

    #[test]
    fn a_reader_starts_after_the_first_open_note() {
        let mut n = Notes::after(10);
        n.take(&[status(5, 0.0, 1, "failed")], &none);
        assert!(n.ready(100.0).is_empty(), "events read before give no note");
        n.take(&[status(11, 0.0, 1, "failed"), status(12, 200.0, 2, "running")], &none);
        assert_eq!((n.read(), n.safe_after()), (12, 10), "the failed note is not out yet");
        assert_eq!(n.ready(100.0).len(), 1);
        assert_eq!(n.safe_after(), 12);
    }

    #[test]
    fn read_finds_the_tasks_that_wait() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let a = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Pay", ..Default::default() }, 0.0).unwrap();
        let b = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Ship", ..Default::default() }, 0.0).unwrap();
        s.wait_for_founder(a, Some("Which provider?"), None, 1.0).unwrap();
        s.set_status(b, "blocked", Some("no key"), None, 2.0).unwrap();
        let (events, waits) = read(&s, 0).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(waits, HashSet::from([a]));
        let mut n = Notes::default();
        n.take(&events, &|t| waits.contains(&t));
        let kinds: Vec<Kind> = n.ready(100.0).into_iter().map(|n| n.kind).collect();
        assert_eq!(kinds, [Kind::Waits, Kind::Blocked]);
    }
}
