//! What the dashboard's Build view reads from jazari's store and writes to it. Every write goes
//! through the same functions as the CLI and the Telegram bridge, so their rules (the hard-line
//! override, which answers become founder signals) stay in one place.

use super::{limits, store};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The key that holds the time of the supervisor's last heartbeat.
const ALIVE: &str = "supervisor:alive";
/// A heartbeat older than this means that the supervisor is not running.
const ALIVE_SECS: f64 = 120.0;
/// How often the supervisor writes its heartbeat.
const BEAT_SECS: u64 = 30;

/// What the footer says when a write was not sent.
pub const NOT_CONFIRMED: &str = "Not sent: the presence check failed or was cancelled.";
pub const NO_CHECK: &str = "Not sent: this needs Touch ID or the Mac password. Run it as a command line in a terminal instead, for example `jazari build answer 12 Stripe` or `jazari build approve 14`.";

#[derive(Clone, Debug, PartialEq)]
pub struct ProductRow {
    pub name: String,
    pub mode: String,
    pub running: usize,
    pub blocked: usize,
    pub queued: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskRow {
    pub id: i64,
    pub product: String,
    pub role: String,
    pub title: String,
    pub status: String,
    pub summary: String,
    pub brief: String,
    pub branch: Option<String>,
    pub question: Option<String>,
    pub approval: Option<String>,
    /// `jazari` when jazari answered the question by itself.
    pub answered_by: Option<String>,
    /// The last answer or decision on the task, and where it came from:
    /// `Answered from Telegram: Try again · 14:02`.
    pub answered: Option<String>,
    /// Unix time the task last changed, for example when a run of it started.
    pub updated: f64,
    /// `work`, `review`, `eval` or another kind of step.
    pub kind: String,
    /// How many review rounds the branch has been through.
    pub round: i64,
    /// How many runs of the task failed.
    pub attempts: i64,
    /// The model and effort of the task's next or current run, and why (`Opus · high: touches
    /// auth`), or why it waits for its model.
    pub model_why: Option<String>,
}

impl TaskRow {
    fn of(t: store::Task) -> Self {
        TaskRow { id: t.id, product: t.product, role: t.role, title: t.title, status: t.status, summary: t.summary, brief: t.brief, branch: t.branch, question: t.question, approval: t.approval, answered_by: t.answered_by, answered: None, updated: t.updated, kind: t.kind, round: t.round, attempts: t.attempts, model_why: t.model_why }
    }

    /// The row with its last answer, read from the store.
    fn read(s: &store::Store, t: store::Task) -> anyhow::Result<Self> {
        let answered = s.last_answer(t.id)?.map(|a| a.origin_line());
        Ok(TaskRow { answered, ..TaskRow::of(t) })
    }

    /// Whether the task is blocked with a question or an approval, so an answer can unblock it.
    pub fn waits(&self) -> bool {
        self.status == "blocked" && (self.question.is_some() || self.approval.is_some())
    }

    /// What the blocked task waits for, as the dashboard and Telegram show it.
    pub fn wait(&self) -> Option<super::asks::Wait> {
        if !self.waits() {
            return None;
        }
        super::asks::Wait::of(self.id, self.question.as_deref(), self.approval.as_deref(), &self.summary)
    }

    /// Whether the task waits for the founder's answer or decision. A task that waits for other
    /// work to reach main does not: it is not counted and gets no question box.
    pub fn needs_founder(&self) -> bool {
        self.wait().is_some_and(|w| w.needs_founder())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub products: Vec<ProductRow>,
    /// Running and blocked first, then queued, then finished, like `jazari build tasks`.
    pub tasks: Vec<TaskRow>,
    /// The last usage reading and whether jazari would start a task now.
    pub limits: String,
    pub supervisor: bool,
    /// The product that commands use when they name none (`/use`).
    pub current: Option<String>,
    /// False when jazari has no store yet (no product was ever made).
    pub exists: bool,
    /// Instructions from founder sessions, and Telegram control.
    pub sessions: FromSessions,
}

/// What the Build view shows about instructions from founder sessions and Telegram control.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FromSessions {
    /// Away mode and the lock. None when they couldn't be read.
    pub phone: Option<crate::instruct::Phone>,
    /// High-risk requests from sessions that wait for the founder's confirmation, oldest first.
    pub waiting: Vec<super::ledger::Message>,
    /// Requests that the founder confirmed from Telegram in the last 24 hours, newest first.
    pub telegram: Vec<super::ledger::Message>,
    /// Halted threads: the thread, why it halted, and when it opens again.
    pub halted: Vec<(String, String, f64)>,
}

impl FromSessions {
    /// How far back the Telegram confirmations go: 24 hours.
    pub const TELEGRAM_SECS: f64 = 24.0 * 3600.0;

    pub fn read(s: &store::Store, now: f64) -> anyhow::Result<Self> {
        Ok(FromSessions {
            phone: Some(crate::instruct::phone(s, now)?),
            waiting: super::ledger::waiting_confirms(s, None, now)?,
            telegram: crate::instruct::telegram_actions(s, now - Self::TELEGRAM_SECS)?,
            halted: super::ledger::halted_threads(s, now)?,
        })
    }

    /// Whether there is anything to show.
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.telegram.is_empty() && self.halted.is_empty()
    }
}

impl Snapshot {
    /// The tasks that wait for the founder, by task number (oldest first). A task that waits for
    /// other work is not one of them.
    pub fn needs_you(&self) -> Vec<&TaskRow> {
        let mut v: Vec<&TaskRow> = self.tasks.iter().filter(|t| t.needs_founder()).collect();
        v.sort_by_key(|t| t.id);
        v
    }

    pub fn tasks_of(&self, product: &str) -> Vec<&TaskRow> {
        self.tasks.iter().filter(|t| t.product == product).collect()
    }
}

/// A write from the Build view.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A typed answer: a founder signal, unless it only picks an offered option.
    Answer { task: i64, text: String },
    /// An offered option picked with a digit key: never a signal, like a Telegram button tap.
    Pick { task: i64, label: String },
    Approve { task: i64 },
    Deny { task: i64 },
}

impl Action {
    /// Every write that approves or speaks for the founder asks for the presence check where this
    /// computer can ask. Deny is safe without it: it only stops something.
    pub fn needs_presence(&self) -> bool {
        !matches!(self, Action::Deny { .. })
    }

    /// Only an approval (deploy, spend, contact) is refused on a computer that can't ask for the
    /// presence check. An answer or a picked option is sent there without the check, and the
    /// actions log records it.
    pub fn requires_presence(&self) -> bool {
        matches!(self, Action::Approve { .. })
    }

    /// The entry for jazari's actions log.
    fn act(&self) -> crate::act::Action {
        let (task, said) = match self {
            Action::Answer { task, text } => (task, text.as_str()),
            Action::Pick { task, label } => (task, label.as_str()),
            Action::Approve { task } | Action::Deny { task } => (task, ""),
        };
        crate::act::Action::new(crate::act::Kind::Answer, format!("build task #{task}")).detail(said)
    }

    /// The reason in the system's Touch ID or password dialog, which reads "jazari is trying to
    /// <reason>".
    pub fn reason(&self) -> String {
        match self {
            Action::Answer { task, .. } | Action::Pick { task, .. } => format!("answer build task #{task}"),
            Action::Approve { task } => format!("approve the request of build task #{task}"),
            Action::Deny { task } => format!("deny the request of build task #{task}"),
        }
    }
}

/// The outcome of the presence check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Presence {
    Confirmed,
    /// Failed or cancelled.
    Failed,
    /// This computer can't ask for it.
    Unavailable,
}

/// Whether this computer can run the presence check. Without it the Build view is read-only plus
/// deny.
pub fn presence_available() -> bool {
    crate::presence::available()
}

/// [`presence`] for a path that a session can drive, such as a piped build shell: it never
/// passes only because the check is off (`crate::presence::strict_available`).
pub fn strict_presence(reason: &str) -> Presence {
    if !crate::presence::strict_available() {
        Presence::Unavailable
    } else if crate::presence::strict_confirm(reason) {
        Presence::Confirmed
    } else {
        Presence::Failed
    }
}

/// Asks for Touch ID or the Mac password. It blocks for up to 2 minutes, so only the worker thread
/// calls it.
pub fn presence(reason: &str) -> Presence {
    if !crate::presence::available() {
        Presence::Unavailable
    } else if crate::presence::confirm(reason) {
        Presence::Confirmed
    } else {
        Presence::Failed
    }
}

/// jazari's store, as the Build view uses it.
pub struct Db {
    store: store::Store,
    /// The full text of each cut question, by task and stored text, so that the questions file
    /// is read one time for each question.
    full: std::sync::Mutex<std::collections::HashMap<(i64, String), Option<String>>>,
}

impl Db {
    fn path() -> PathBuf {
        super::dir().join("jazari.db")
    }

    /// Whether jazari has a store yet. The view only reads until then, so opening it creates
    /// nothing.
    pub fn exists() -> bool {
        Self::path().exists()
    }

    pub fn open() -> anyhow::Result<Self> {
        Ok(Db { store: super::open()?, full: Default::default() })
    }

    /// How many tasks wait for the founder, for the count in the List view.
    pub fn waiting(&self) -> anyhow::Result<usize> {
        Ok(self.store.tasks(None, 1000)?.into_iter().map(TaskRow::of).filter(TaskRow::needs_founder).count())
    }

    /// Telegram control, and how many requests from sessions wait for the founder, for the
    /// dashboard's header.
    pub fn gate(&self, now: f64) -> anyhow::Result<(crate::instruct::Phone, usize)> {
        Ok((crate::instruct::phone(&self.store, now)?, super::ledger::waiting_confirms(&self.store, None, now)?.len()))
    }

    /// The products' names and every task, without the usage reading that [`Db::snapshot`] adds.
    pub fn work(&self) -> anyhow::Result<(Vec<String>, Vec<TaskRow>)> {
        let products = self.store.products()?.into_iter().map(|p| p.name).collect();
        let mut rows: Vec<TaskRow> = self.store.tasks(None, 1000)?.into_iter().map(|t| TaskRow::read(&self.store, t)).collect::<anyhow::Result<_>>()?;
        self.complete(&mut rows);
        Ok((products, rows))
    }

    /// The full text of a blocked task's question that was cut short in the store, from the
    /// questions file on the task's branch, or else on the base branch. The file is read with
    /// `git show`: nothing is checked out or written. The supervisor stores the same full text
    /// later, so the dashboard shows the full question even before that.
    fn full_question(&self, t: &TaskRow) -> Option<String> {
        let stored = t.question.as_deref().filter(|q| t.status == "blocked" && super::asks::is_cut(q))?;
        let key = (t.id, stored.to_string());
        if let Some(found) = self.full.lock().ok()?.get(&key) {
            return found.clone();
        }
        let found = (|| {
            let repo = std::path::PathBuf::from(self.store.product(&t.product).ok()??.repo);
            let file = super::asks::questions_file(&[stored, &t.summary]);
            let branch = t.branch.clone().unwrap_or_else(|| format!("jazari/task-{}", t.id));
            let text = super::git::show(&repo, &branch, &file).or_else(|| super::git::default_branch(&repo).ok().and_then(|b| super::git::show(&repo, &b, &file)))?;
            super::asks::complete(stored, &text)
        })();
        if let Ok(mut cache) = self.full.lock() {
            cache.insert(key, found.clone());
        }
        found
    }

    /// Shows the full text of each question that was cut short in the store.
    fn complete(&self, rows: &mut [TaskRow]) {
        for t in rows.iter_mut() {
            if let Some(full) = self.full_question(t) {
                t.question = Some(full);
            }
        }
    }

    /// The label as the store has it, for an option picked from a question that the dashboard
    /// shows in full ([`Db::full_question`]): the option at the same place, whose stored label
    /// can be cut.
    fn stored_label(&self, task: i64, label: &str) -> String {
        let found = (|| {
            let t = TaskRow::of(self.store.task(task).ok()??);
            let full = super::asks::Question::parse(&self.full_question(&t)?);
            let i = full.choices.iter().position(|c| c.label == label)?;
            super::asks::Question::parse(t.question.as_deref()?).choices.get(i).map(|c| c.label.clone())
        })();
        found.unwrap_or_else(|| label.to_string())
    }

    pub fn snapshot(&self, now: f64) -> anyhow::Result<Snapshot> {
        let mut snap = snapshot_with(&self.store, &super::schedule::saved(), now)?;
        self.complete(&mut snap.tasks);
        Ok(snap)
    }

    /// Runs a write after the presence check it needs. The error text is shown word for word.
    pub fn run(&self, a: &Action, presence: &dyn Fn(&str) -> Presence) -> Result<String, String> {
        self.run_logged(a, presence, &crate::act::check, &crate::act::record)
    }

    /// [`Db::run`] with the actions log's check and record passed in, so tests write no log.
    fn run_logged(
        &self,
        a: &Action,
        presence: &dyn Fn(&str) -> Presence,
        check: &dyn Fn(&crate::act::Action) -> Result<(), String>,
        record: &dyn Fn(&crate::act::Action, &str, &str),
    ) -> Result<String, String> {
        if a.needs_presence() {
            match presence(&a.reason()) {
                Presence::Confirmed => {}
                Presence::Failed => return Err(NOT_CONFIRMED.into()),
                Presence::Unavailable if a.requires_presence() => return Err(NO_CHECK.into()),
                Presence::Unavailable => {
                    let act = a.act();
                    check(&act)?;
                    let result = self.apply(a).map_err(|e| e.to_string());
                    match &result {
                        Ok(_) => record(&act, "done", "this computer can't ask for Touch ID"),
                        Err(e) => record(&act, "failed", e),
                    }
                    return result;
                }
            }
        }
        self.apply(a).map_err(|e| e.to_string())
    }

    fn apply(&self, a: &Action) -> anyhow::Result<String> {
        let s = &self.store;
        let task = match a {
            Action::Answer { task, .. } | Action::Pick { task, .. } | Action::Approve { task } | Action::Deny { task } => *task,
        };
        // A task answered meanwhile in another place (Telegram, the shell) says so and changes
        // nothing.
        s.ensure_waiting(task)?;
        match a {
            Action::Answer { task, text } => {
                anyhow::ensure!(!text.trim().is_empty(), "type an answer");
                super::answer_task(s, *task, text.trim(), true)?;
                Ok(format!("Task #{task} is back in the queue with your answer."))
            }
            Action::Pick { task, label } => {
                super::answer_task(s, *task, &self.stored_label(*task, label), false)?;
                Ok(format!("Task #{task} is back in the queue with \"{label}\"."))
            }
            Action::Approve { task } => super::decide(s, *task, true),
            Action::Deny { task } => super::decide(s, *task, false),
        }
    }
}

fn snapshot_with(s: &store::Store, tokens: &super::schedule::Tokens, now: f64) -> anyhow::Result<Snapshot> {
    let tasks: Vec<TaskRow> = s.tasks(None, 1000)?.into_iter().map(|t| TaskRow::read(s, t)).collect::<anyhow::Result<_>>()?;
    let count = |p: &str, status: &str| tasks.iter().filter(|t| t.product == p && t.status == status).count();
    let products = s
        .products()?
        .into_iter()
        .map(|p| ProductRow { running: count(&p.name, "running"), blocked: count(&p.name, "blocked"), queued: count(&p.name, "queued"), name: p.name, mode: p.mode })
        .collect();
    // A store from before the session messages can't be read for them; the rest still shows.
    let sessions = FromSessions::read(s, now).unwrap_or_default();
    Ok(Snapshot { products, limits: limits_line(s, tokens, now)?, supervisor: alive(s, now), tasks, current: super::commands::current_product(s), exists: true, sessions })
}

/// The same reading as `jazari build limits`, on one line for the Claude token in use. With
/// several tokens, the line names it, and one more line per other token follows.
fn limits_line(s: &store::Store, tokens: &super::schedule::Tokens, now: f64) -> anyhow::Result<String> {
    // Token wiring: the token in use, as the supervisor would choose it now.
    let o = super::schedule::outlook(s, tokens, now)?;
    let Some(t) = o.in_use() else { return Ok(format!("jazari would wait: {}", super::schedule::NO_TOKEN)) };
    let caps = &t.caps;
    let l = limits::reading_on(s, &t.id);
    let show = |name: &str, w: Option<limits::Window>, cap: Option<u32>| {
        let cap = cap.map(|c| format!(" (cap {c}%)")).unwrap_or_default();
        match w {
            Some(w) if w.resets_at <= now => format!("{name}: reset since the last reading{cap}"),
            Some(w) => format!("{name} {:.0}% used{}{cap}", w.used_pct, if w.allowed { "" } else { " (refused)" }),
            None => format!("{name}: no reading yet{cap}"),
        }
    };
    let mut parts = vec![show("5-hour", l.five_hour, caps.max_5h_pct), show("7-day", l.seven_day, caps.max_7d_pct)];
    let token_caps = caps.max_tokens_5h.is_some() || caps.max_tokens_7d.is_some();
    if token_caps {
        let spent = limits::spent_on(s, &l, &t.id, now)?;
        let own = |name: &str, used: u64, max: Option<u64>| max.map(|m| format!("{name} {} of {}", crate::model::fmt_count(used), crate::model::fmt_count(m)));
        let own: Vec<String> = [own("5h", spent.tokens_5h, caps.max_tokens_5h), own("7d", spent.tokens_7d, caps.max_tokens_7d)].into_iter().flatten().collect();
        parts.push(format!("jazari tokens {}", own.join(", ")));
    }
    // Claude's windows and the caps first, then the scheduler: a task may wait for jazari's budget.
    let go = match o.decision() {
        limits::Decision::Go => "jazari would start a task now".to_string(),
        limits::Decision::Sleep { reason, .. } => format!("jazari would wait: {reason}"),
    };
    parts.push(go);
    // What stops a product's work, under the usage line, so the Build view shows it.
    let holds = super::supervisor::hold_lines(s, now)?;
    if !o.named {
        return Ok(std::iter::once(parts.join(" · ")).chain(holds).collect::<Vec<_>>().join("\n"));
    }
    let mut lines = vec![format!("Claude {}{} · {}", t.name, if o.chosen.auto { " (switched automatically)" } else { "" }, parts.join(" · "))];
    let i = o.chosen.token;
    lines.extend(o.on.iter().enumerate().filter(|(k, _)| Some(*k) != i).map(|(_, on)| super::schedule::token_line(s, on, false, now)));
    lines.extend(holds);
    Ok(lines.join("\n"))
}

/// Whether the supervisor's heartbeat is recent.
fn alive(s: &store::Store, now: f64) -> bool {
    s.get(ALIVE).ok().flatten().and_then(|t| t.parse::<f64>().ok()).is_some_and(|t| t > 0.0 && now - t < ALIVE_SECS)
}

/// The supervisor's heartbeat: a thread that writes the time to the store every 30 seconds. One
/// supervisor tick can run a whole task, which takes much longer than [`ALIVE_SECS`], so a beat
/// once per tick would show "stopped" during a long task.
pub(super) struct Heartbeat {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Heartbeat {
    pub(super) fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            // rusqlite's Connection isn't Sync, so the thread has its own store.
            let Ok(store) = super::open() else { return };
            loop {
                let _ = store.put(ALIVE, &crate::now().to_string());
                // Notes the supervisor's decision when it is out of date. This thread has its own
                // store and never blocks the dashboard.
                let _ = super::schedule::note_stale(&store, &super::schedule::saved(), crate::now());
                for _ in 0..BEAT_SECS {
                    if flag.load(Ordering::Relaxed) {
                        let _ = store.put(ALIVE, "0");
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        });
        Heartbeat { stop, thread: Some(thread) }
    }

    /// Ends the heartbeat and marks the supervisor as stopped. A supervisor that ends without this
    /// (a crash, `process::exit` or `_exit` from the signal handler) leaves an old beat, and the
    /// view shows "stopped" after [`ALIVE_SECS`].
    pub(super) fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        let store = store::Store::memory();
        store.add_product("shop", "/repos/shop", 0.0).unwrap();
        Db { store, full: Default::default() }
    }

    fn task(d: &Db, title: &str) -> i64 {
        d.store.add_task(&store::NewTask { product: "shop", role: "engineer", title, brief: "b", ..Default::default() }, 0.0).unwrap()
    }

    const QUESTION: &str = "Remove the login rate limit?\n1. Raise the limit to 10: keeps the protection\n2. Remove it: allows guessing\nRecommended: Raise the limit to 10";

    fn yes(_: &str) -> Presence {
        Presence::Confirmed
    }

    fn signals(d: &Db) -> usize {
        d.store.pending_signals(100).unwrap().len()
    }

    fn status(d: &Db, id: i64) -> String {
        d.store.task(id).unwrap().unwrap().status
    }

    #[test]
    fn needs_you_holds_only_waiting_tasks_oldest_first() {
        let d = db();
        let a = task(&d, "a");
        let b = task(&d, "b");
        let c = task(&d, "c");
        d.store.wait_for_founder(b, Some("Which?"), None, 0.0).unwrap();
        d.store.wait_for_founder(a, None, Some("deploy: to production"), 0.0).unwrap();
        let s = snapshot_with(&d.store, &one(limits::Caps::default()), 1000.0).unwrap();
        assert_eq!(s.needs_you().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b]);
        assert_eq!(s.products, vec![ProductRow { name: "shop".into(), mode: "normal".into(), running: 0, blocked: 2, queued: 1 }]);
        assert_eq!(s.current.as_deref(), Some("shop"), "the only product is the current one");
        // A task that waits for other work is blocked but asks the founder nothing.
        d.store.wait_for_founder(c, Some("Task #3 waits for other work: #1 is not merged yet.\nWaits for: #1 is not merged yet\n1. Try again: now"), None, 0.0).unwrap();
        let s = snapshot_with(&d.store, &one(limits::Caps::default()), 1000.0).unwrap();
        assert_eq!(s.needs_you().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b]);
        assert_eq!(d.waiting().unwrap(), 2);
        assert!(s.tasks.iter().any(|t| t.id == c && t.waits() && !t.needs_founder()), "it can still be answered");
    }

    #[test]
    fn the_snapshot_holds_the_requests_from_sessions() {
        use super::super::ledger::{self, SessionIncoming};
        let d = db();
        let now = crate::now();
        let m = SessionIncoming { direction: "in", peer: "3f2a91c0-1111", thread: "task:3", tier: 2, proof: "none", kind: "approval", product: None, task: Some(3), text: "/approve 3", expires: None, reply_to: None };
        let id = ledger::session_message(&d.store, &m, now).unwrap();
        ledger::awaiting_confirm(&d.store, id, "waits for your code", now + 900.0, now).unwrap();
        ledger::halt(&d.store, "task:9", "too many", now).unwrap();
        let s = snapshot_with(&d.store, &one(limits::Caps::default()), now).unwrap();
        assert_eq!(s.sessions.waiting.iter().map(|m| m.id).collect::<Vec<_>>(), vec![id]);
        assert_eq!(s.sessions.halted[0].0, "task:9");
        assert_eq!(s.sessions.phone.as_ref().map(|p| p.away_until), Some(None));
        assert_eq!(d.gate(now).unwrap().1, 1, "the header counts the waiting request");
    }

    #[test]
    fn the_limits_line_shows_the_caps_and_which_one_stops_work() {
        let d = db();
        let l = limits::Limits { five_hour: Some(limits::Window { used_pct: 45.0, resets_at: 5000.0, allowed: true }), seven_day: None };
        d.store.put("limits", &serde_json::to_string(&l).unwrap()).unwrap();
        let caps = limits::Caps { max_5h_pct: Some(40), max_tokens_7d: Some(2_000_000), ..Default::default() };
        let s = snapshot_with(&d.store, &one(caps), 1000.0).unwrap();
        assert_eq!(s.limits, "5-hour 45% used (cap 40%) · 7-day: no reading yet · jazari tokens 7d 0 of 2M · jazari would wait: 5-hour usage is 45%, and your 5-hour cap is 40%");
    }

    #[test]
    fn the_limits_line_does_not_show_a_reading_from_before_its_reset_as_current() {
        let d = db();
        let l = limits::Limits { five_hour: Some(limits::Window { used_pct: 95.0, resets_at: 5000.0, allowed: false }), seven_day: None };
        d.store.put("limits", &serde_json::to_string(&l).unwrap()).unwrap();
        let s = snapshot_with(&d.store, &one(limits::Caps::default()), 6000.0).unwrap();
        assert_eq!(s.limits, "5-hour: reset since the last reading · 7-day: no reading yet · jazari would start a task now");
    }

    fn one(caps: limits::Caps) -> super::super::schedule::Tokens {
        super::super::schedule::Tokens::single(caps, limits::Plan::Max5.profile())
    }

    #[test]
    fn with_several_tokens_the_limits_line_names_the_token_in_use_and_lists_the_others() {
        use super::super::schedule::{token_profile, Token, Tokens};
        let d = db();
        let l = limits::Limits { five_hour: Some(limits::Window { used_pct: 100.0, resets_at: 5000.0, allowed: false }), seven_day: None };
        limits::save_reading(&d.store, "a", &l).unwrap();
        let token = |id: &str| Token { id: id.into(), name: id.into(), caps: limits::Caps::default(), profile: token_profile(limits::Plan::Max5, false) };
        let s = snapshot_with(&d.store, &Tokens { list: vec![token("a"), token("b")], auto_switch: true }, 1000.0).unwrap();
        let lines: Vec<&str> = s.limits.lines().collect();
        assert_eq!(lines[0], "Claude b (switched automatically) · 5-hour: no reading yet · 7-day: no reading yet · jazari would start a task now");
        assert!(lines[1].starts_with("a: 5h 100% (resets ") && lines[1].contains("waits until"), "{lines:?}");
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn options_and_recommendation_are_read_from_the_question() {
        let d = db();
        let id = task(&d, "t");
        d.store.wait_for_founder(id, Some(QUESTION), None, 0.0).unwrap();
        let t = TaskRow::of(d.store.task(id).unwrap().unwrap());
        let w = t.wait().unwrap();
        assert_eq!(w.q.choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Raise the limit to 10", "Remove it"]);
        assert_eq!(w.q.recommend.map(|r| r.0).as_deref(), Some("Raise the limit to 10"));
    }

    #[test]
    fn a_question_cut_short_in_the_store_shows_in_full_from_the_task_s_branch_and_a_pick_still_matches() {
        use super::super::asks::{self, tests::{q3_file, q3_stored}};
        use super::super::git::tests::{commit, repo};
        let dir = repo("cut-question");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success(), "{args:?}");
        // The questions file is only on the task's branch.
        git(&["checkout", "-qb", "jazari/task-1"]);
        commit(&dir, "team/FOUNDER-QUESTIONS.md", &q3_file());
        git(&["checkout", "-q", "main"]);
        let store = store::Store::memory();
        store.add_product("shop", &dir.to_string_lossy(), 0.0).unwrap();
        let d = Db { store, full: Default::default() };
        let id = task(&d, "Production list");
        assert_eq!(id, 1);
        let stored = q3_stored();
        d.store.wait_for_founder(id, Some(&stored), None, 0.0).unwrap();
        let (_, rows) = d.work().unwrap();
        let shown = rows[0].question.clone().unwrap();
        assert!(!shown.contains('…') && shown.contains("own entry in team/EGRESS."), "{shown}");
        assert_eq!(d.snapshot(0.0).unwrap().tasks[0].question.as_deref(), Some(shown.as_str()));
        assert_eq!(d.store.task(id).unwrap().unwrap().question.as_deref(), Some(stored.as_str()), "the dashboard writes nothing");
        assert!(!dir.join("team/FOUNDER-QUESTIONS.md").exists(), "nothing is checked out");
        // The box sends the full label; the store gets option 1 as it stored it.
        let full = asks::Question::parse(&shown).choices[0].label.clone();
        d.run(&Action::Pick { task: id, label: full }, &yes).unwrap();
        let brief = d.store.task(id).unwrap().unwrap().brief;
        assert!(brief.contains("The founder chose option 1"), "{brief}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_typed_answer_is_a_signal_and_a_picked_option_is_not() {
        let d = db();
        let a = task(&d, "a");
        let b = task(&d, "b");
        d.store.wait_for_founder(a, Some(QUESTION), None, 0.0).unwrap();
        d.store.wait_for_founder(b, Some(QUESTION), None, 0.0).unwrap();
        d.run(&Action::Pick { task: a, label: "Remove it".into() }, &yes).unwrap();
        assert_eq!((status(&d, a), signals(&d)), ("queued".into(), 0));
        d.run(&Action::Answer { task: b, text: "Use a captcha after 5 tries".into() }, &yes).unwrap();
        assert_eq!((status(&d, b), signals(&d)), ("queued".into(), 1));
    }

    #[test]
    fn a_hard_line_answer_without_an_override_is_refused_word_for_word() {
        let d = db();
        let id = task(&d, "t");
        d.store.wait_for_founder_on(id, Some(QUESTION), None, true, 0.0).unwrap();
        let e = d.run(&Action::Pick { task: id, label: "Remove it".into() }, &yes).unwrap_err();
        assert!(e.contains("crosses a hard line"), "{e}");
        assert_eq!(status(&d, id), "blocked");
    }

    /// Runs `a` with a presence check that gives `check`, and returns the result and the actions
    /// log's entries as `action target outcome`.
    fn run_logged(d: &Db, a: &Action, check: Presence) -> (Result<String, String>, Vec<String>) {
        let log = std::cell::RefCell::new(Vec::new());
        let record = |act: &crate::act::Action, outcome: &str, _: &str| log.borrow_mut().push(format!("{} {} {outcome}", act.kind.key(), act.target));
        let result = d.run_logged(a, &|_| check, &|_| Ok(()), &record);
        (result, log.into_inner())
    }

    #[test]
    fn an_answer_from_telegram_shows_in_the_row_and_a_second_answer_here_is_refused() {
        let d = db();
        let id = task(&d, "t");
        d.store.wait_for_founder(id, Some(QUESTION), None, 0.0).unwrap();
        store::TEST_SOURCE.with(|s| *s.borrow_mut() = "telegram".into());
        d.store.reply(id, "Raise the limit to 10", 1000.0).unwrap();
        store::TEST_SOURCE.with(|s| *s.borrow_mut() = "terminal".into());
        let at = store::clock(1000.0);
        let row = d.work().unwrap().1.into_iter().find(|t| t.id == id).unwrap();
        assert_eq!(row.answered.as_deref(), Some(format!("Answered from Telegram: Raise the limit to 10 · {at}").as_str()));
        let e = d.run(&Action::Pick { task: id, label: "Remove it".into() }, &yes).unwrap_err();
        assert_eq!(e, format!("Already answered in Telegram at {at}: Raise the limit to 10. Nothing changed"));
        // An approval decided in Telegram is not decided again here.
        let a = task(&d, "deploy");
        d.store.wait_for_founder(a, None, Some("deploy: to production"), 0.0).unwrap();
        store::TEST_SOURCE.with(|s| *s.borrow_mut() = "telegram".into());
        super::super::decide(&d.store, a, true).unwrap();
        store::TEST_SOURCE.with(|s| *s.borrow_mut() = "terminal".into());
        let e = d.run(&Action::Deny { task: a }, &yes).unwrap_err();
        assert!(e.starts_with("Already answered in Telegram at ") && e.contains(": Approved."), "{e}");
    }

    #[test]
    fn a_failed_presence_check_writes_nothing() {
        let d = db();
        let id = task(&d, "t");
        d.store.wait_for_founder(id, None, Some("deploy: to production"), 0.0).unwrap();
        let writes = [
            Action::Approve { task: id },
            Action::Answer { task: id, text: "go".into() },
            Action::Pick { task: id, label: "x".into() },
        ];
        for a in &writes {
            assert_eq!(run_logged(&d, a, Presence::Failed), (Err(NOT_CONFIRMED.to_string()), Vec::new()), "{a:?}");
        }
        assert_eq!(run_logged(&d, &writes[0], Presence::Unavailable), (Err(NO_CHECK.to_string()), Vec::new()), "an approval needs the check");
        assert_eq!(status(&d, id), "blocked");
        assert_eq!(signals(&d), 0);
    }

    #[test]
    fn without_a_presence_check_an_answer_is_sent_and_logged() {
        let d = db();
        let id = task(&d, "t");
        d.store.wait_for_founder(id, Some(QUESTION), None, 0.0).unwrap();
        let (result, log) = run_logged(&d, &Action::Pick { task: id, label: "Remove it".into() }, Presence::Unavailable);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(log, [format!("answer build task #{id} done")]);
        assert_eq!(status(&d, id), "queued");
        let (result, log) = run_logged(&d, &Action::Answer { task: id, text: "go".into() }, Presence::Unavailable);
        assert!(result.is_err(), "the task no longer waits");
        assert_eq!(log, [format!("answer build task #{id} failed")]);
    }

    #[test]
    fn deny_needs_no_presence_check() {
        let d = db();
        let id = task(&d, "t");
        d.store.wait_for_founder(id, None, Some("spend: $20 a month"), 0.0).unwrap();
        let said = d.run(&Action::Deny { task: id }, &|_| Presence::Unavailable).unwrap();
        assert!(said.starts_with("Denied"), "{said}");
        assert_eq!(status(&d, id), "queued");
    }

    #[test]
    fn the_heartbeat_counts_for_two_minutes() {
        let d = db();
        assert!(!alive(&d.store, 1000.0));
        d.store.put(ALIVE, "1000").unwrap();
        assert!(alive(&d.store, 1000.0 + ALIVE_SECS - 1.0));
        assert!(!alive(&d.store, 1000.0 + ALIVE_SECS));
        d.store.put(ALIVE, "0").unwrap();
        assert!(!alive(&d.store, 1.0));
    }
}
