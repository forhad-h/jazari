//! The chat's auto list: mechanical work that can be undone, which jazari runs with no tap while
//! the `chat_auto` setting is on. The chat proposes it, or an event at the computer starts it.
//!
//! - [`fix`]: a task's branch is behind main. jazari merges main into the branch, runs main's
//!   checks on the result in the worker container, and moves the branch only when they pass
//!   (`branch::update`). When the task was stuck, jazari then queues it again, one time.
//! - [`checks`]: runs main's checks on a task's branch. It changes nothing.
//!
//! Code checks each condition before anything runs, so text that a worker or a log injected
//! can at most start one of these safe steps:
//! - The request comes from the computer, never from Telegram.
//! - The task does not run, and no other task of the product runs (the checks restart the
//!   product's container).
//! - The branch does not change `team/checks.sh` or `team/EGRESS`.
//! - Main merges into the branch with no conflicts, and main has checks that pass on the result.
//! - Every action passes the gate (`request::gate`), which gives the ticket.
//!
//! The limits: at most [`PER_HOUR`] auto actions in an hour, and [`RETRIES_PER_DAY`] auto retry
//! of a task in a day. After [`FAILED_FIXES`] failed fixes of one task, the auto list stops for
//! that task and asks the founder.
//!
//! Each auto action writes a `control.auto` build event that waits for the audit record
//! (`feed::add_for_audit`). The limits are counted from these events, so the audit record and
//! the limits never disagree.

use super::shape::{Ask, Done, Proposal};
use crate::jazari::store::{Store, Task};
use crate::jazari::{branch, feed, git, worker};
use crate::request::{From, gate, registry, Args};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The kind of the build event and of the audit entry of an auto action.
pub const KIND: &str = "control.auto";
/// The most auto actions in an hour, over all tasks.
pub const PER_HOUR: usize = 6;
/// The most auto retries of one task in a day.
pub const RETRIES_PER_DAY: usize = 1;
/// After this many failed fixes of one task, the auto list stops for that task.
pub const FAILED_FIXES: usize = 2;

const HOUR: f64 = 3600.0;
const DAY: f64 = 24.0 * HOUR;
/// How long a failed fix counts, and how long a stop lasts.
const FAILURES_COUNT_FOR: f64 = 7.0 * DAY;
/// The checks script that must exist on main, so that passing checks prove the merge.
const CHECKS: &str = "team/checks.sh";
/// The option of a stuck task's question that runs the task again as it is.
const TRY_AGAIN: &str = "Try again";
/// What the worker's brief says when the auto list queues a blocked task again.
const RETRY_NOTE: &str = "the branch was behind main. Main is merged into it now, and main's checks pass on it, so the task runs again as it is.";

/// What started the auto action.
#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    /// The chat proposed it, in answer to a question from this path.
    Chat(From),
    /// An event that jazari saw at the computer, such as a task that became blocked.
    Event,
}

impl Trigger {
    /// The path as the gate sees it. An event happens at the computer.
    fn from(&self) -> From {
        match self {
            Trigger::Chat(f) => f.clone(),
            Trigger::Event => From::Dashboard,
        }
    }

    fn by(&self) -> &'static str {
        match self {
            Trigger::Chat(_) => "chat",
            Trigger::Event => "event",
        }
    }
}

/// The steps that write to a branch or start a container. Each one takes the gate's ticket for
/// its action. Tests pass fakes.
pub trait Hands {
    fn store(&self) -> &Store;
    fn now(&self) -> f64 {
        crate::now()
    }
    /// The auto list is on: the setting `chat_auto`, on by default.
    fn on(&self) -> bool {
        super::chat_settings().auto
    }
    /// `branch::update`: merges main into the task's branch, runs the checks, and moves the
    /// branch only from `expected`.
    fn update(&self, ticket: &gate::Ticket, task: i64, expected: &str) -> anyhow::Result<branch::Update>;
    /// `branch::check_branch`.
    fn check(&self, ticket: &gate::Ticket, task: i64, merged: bool) -> anyhow::Result<branch::Checked>;
}

/// The real steps: the product's container through the supervisor's dependencies.
pub struct Live {
    store: Store,
}

impl Live {
    pub fn open() -> anyhow::Result<Live> {
        Ok(Live { store: crate::jazari::open()? })
    }
}

/// Checks that the gate's ticket is for this action.
pub fn ticket_for(ticket: &gate::Ticket, action: &str) -> anyhow::Result<()> {
    anyhow::ensure!(ticket.action() == action, "that ticket is for {}, not {action}", ticket.action());
    Ok(())
}

impl Hands for Live {
    fn store(&self) -> &Store {
        &self.store
    }
    fn update(&self, ticket: &gate::Ticket, task: i64, expected: &str) -> anyhow::Result<branch::Update> {
        ticket_for(ticket, "branch.update")?;
        crate::jazari::with_deps(|d| branch::update(d, task, expected))?
    }
    fn check(&self, ticket: &gate::Ticket, task: i64, merged: bool) -> anyhow::Result<branch::Checked> {
        ticket_for(ticket, "checks")?;
        crate::jazari::with_deps(|d| branch::check_branch(d, task, merged))?
    }
}

/// What the auto list did, for the chat's answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// The actions that ran, for "Done". Each line comes from the action's result.
    pub done: Vec<Done>,
    /// What only the founder can decide now, as numbered asks.
    pub asks: Vec<Ask>,
    /// Why something did not run on its own, for the answer's text.
    pub notes: Vec<String>,
    /// The auto fixes of this task stopped just now, after [`FAILED_FIXES`] failures. This ask
    /// is a decision, so Telegram gets it too (`pushes`).
    pub stopped: Option<i64>,
}

impl Report {
    fn note(text: impl Into<String>) -> Report {
        Report { notes: vec![text.into()], ..Default::default() }
    }

    fn ask(&mut self, question: String, action: &str, args: Args, why: &str) {
        self.asks.push(Ask { question, propose: Proposal { action: action.into(), args, why: why.into() } });
    }

    fn ran(&mut self, action: &str, text: String) {
        self.done.push(Done { action: action.into(), text });
    }
}

/// Runs a proposal of the chat when its action is on the auto list. None: the action is not on
/// the list, so the caller asks the founder as usual. A `branch.update` is a [`fix`], so a stuck
/// task is queued again after its branch moves.
pub fn run(h: &dyn Hands, trigger: &Trigger, p: &Proposal, question: &str) -> Option<Report> {
    if !matches!(p.action.as_str(), "branch.update" | "checks" | "checks.run") {
        return None;
    }
    let Some(task) = p.args.get("task").and_then(|t| t.trim().trim_start_matches('#').parse::<i64>().ok()) else {
        return Some(Report::note(format!("The proposal of {} names no task.", p.action)));
    };
    Some(match p.action.as_str() {
        "branch.update" => fix(h, trigger, task, question),
        _ => checks(h, trigger, task, p.args.get("merged").is_some_and(|m| m == "true"), question),
    })
}

/// Where a task's branch is.
struct Place {
    repo: PathBuf,
    base: String,
    branch: String,
    /// The branch's commit now, or None when it has no branch yet.
    head: Option<String>,
}

fn place(store: &Store, t: &Task) -> anyhow::Result<Place> {
    let product = store.product(&t.product)?.ok_or_else(|| anyhow::anyhow!("no product called {}", t.product))?;
    let repo = PathBuf::from(&product.repo);
    let base = git::default_branch(&repo)?;
    let branch = worker::branch(t);
    let head = git::head(&repo, &format!("refs/heads/{branch}"));
    Ok(Place { repo, base, branch, head })
}

/// A task of the product that runs now: the task itself, or another one.
fn running(store: &Store, t: &Task) -> anyhow::Result<Option<i64>> {
    if t.status == "running" {
        return Ok(Some(t.id));
    }
    Ok(store.tasks(Some(&t.product), 10_000)?.into_iter().find(|o| o.status == "running").map(|o| o.id))
}

/// Whether a task's question offers to run it again as it is.
fn offers_try_again(question: &str) -> bool {
    question.lines().any(|l| l.split_once(". ").is_some_and(|(n, rest)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(TRY_AGAIN)))
}

/// A task that an auto retry can queue again: it failed, or it waits on a question that offers
/// to try again. A task that waits for an approval, or that the founder cancelled, never is.
pub fn stuck(t: &Task) -> bool {
    match t.status.as_str() {
        "failed" => true,
        "blocked" => t.approval.is_none() && t.question.as_deref().is_some_and(offers_try_again),
        _ => false,
    }
}

/// Queues a stuck task again. A blocked task gets jazari's own note in its brief, and no answer
/// is recorded, so nothing says that the founder chose to try again.
fn requeue(store: &Store, t: &Task, now: f64) -> anyhow::Result<()> {
    match (t.status.as_str(), t.question.as_deref()) {
        ("failed", _) => store.retry(t.id, now).map(|_| ()),
        ("blocked", Some(q)) if stuck(t) => store.retry_blocked(t.id, q, RETRY_NOTE, now).map(|_| ()),
        (s, _) => anyhow::bail!("task #{} is {s}, so the auto list doesn't queue it again", t.id),
    }
}

// ---------- the record and the limits ----------

/// One auto action as the audit record keeps it.
struct Entry<'a> {
    action: &'a str,
    /// It started work: it counts in the hourly limit.
    ran: bool,
    /// The fix did not reach its goal: it counts towards the stop.
    failed: bool,
    result: &'a str,
    extra: Value,
}

/// The audit entry of a branch update.
fn entry(result: &str, ran: bool, failed: bool, extra: Value) -> Entry<'_> {
    Entry { action: "branch.update", ran, failed, result, extra }
}

/// Writes the audit entry of an auto action. A failed write becomes a note, because the action
/// may have run already.
fn record(h: &dyn Hands, trigger: &Trigger, question: &str, t: &Task, e: Entry, r: &mut Report) {
    let mut data = json!({
        "question": question,
        "by": trigger.by(),
        "action": e.action,
        "task": t.id,
        "ran": e.ran,
        "failed": e.failed,
        "result": crate::hook::truncate(e.result, 500),
    });
    if let (Some(o), Value::Object(extra)) = (data.as_object_mut(), e.extra) {
        o.extend(extra);
    }
    if let Err(err) = feed::add_for_audit(h.store(), KIND, Some(&t.product), Some(t.id), &t.title, &data, h.now()) {
        r.notes.push(format!("jazari couldn't keep the audit entry of {}: {err:#}", e.action));
    }
}

/// The auto entries since a time, with their task, oldest first.
fn entries(store: &Store, since: f64) -> anyhow::Result<Vec<(Option<i64>, Value)>> {
    let mut st = store.conn().prepare("SELECT task, data FROM build_events WHERE kind = ?1 AND at >= ?2 ORDER BY id")?;
    let rows = st.query_map(rusqlite::params![KIND, since], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (task, data) = row?;
        out.push((task, serde_json::from_str(&data).unwrap_or(Value::Null)));
    }
    Ok(out)
}

/// The auto actions that ran in the last hour, over all tasks.
pub fn used_this_hour(store: &Store, now: f64) -> anyhow::Result<usize> {
    Ok(entries(store, now - HOUR)?.iter().filter(|(_, d)| d["ran"] == true).count())
}

fn retries_today(store: &Store, task: i64, now: f64) -> anyhow::Result<usize> {
    Ok(entries(store, now - DAY)?.iter().filter(|(t, d)| *t == Some(task) && d["action"] == "retry" && d["ran"] == true).count())
}

/// The failed fixes of a task. A fix that failed counts, and so does an earlier retry that
/// worked when the task is stuck again now: that fix did not hold.
fn failures(store: &Store, t: &Task, now: f64) -> anyhow::Result<usize> {
    let again = stuck(t);
    Ok(entries(store, now - FAILURES_COUNT_FOR)?
        .iter()
        .filter(|(id, d)| *id == Some(t.id) && (d["failed"] == true || (again && d["action"] == "retry" && d["ran"] == true && d["failed"] == false)))
        .count())
}

/// Whether the auto list stopped for a task: it asked the founder after the failed fixes.
pub fn stopped(store: &Store, task: i64, now: f64) -> anyhow::Result<bool> {
    Ok(entries(store, now - FAILURES_COUNT_FOR)?.iter().any(|(id, d)| *id == Some(task) && d["action"] == "stop"))
}

/// Stops the auto fixes of a task once they failed [`FAILED_FIXES`] times, and asks the founder.
/// True when the fixes stay stopped.
fn stop_if_failed(h: &dyn Hands, trigger: &Trigger, question: &str, t: &Task, r: &mut Report) -> anyhow::Result<bool> {
    let now = h.now();
    if stopped(h.store(), t.id, now)? {
        r.notes.push(format!("The automatic fixes of #{} failed {FAILED_FIXES} times, so jazari stopped them and asked you.", t.id));
        return Ok(true);
    }
    let failed = failures(h.store(), t, now)?;
    if failed < FAILED_FIXES {
        return Ok(false);
    }
    let text = format!("The automatic fix of #{} failed {failed} times, so jazari stopped trying.", t.id);
    record(h, trigger, question, t, Entry { action: "stop", ran: false, failed: false, result: &text, extra: json!({"failures": failed}) }, r);
    let state = format!("stopped after {failed} failed fixes at {now:.0}");
    if let Err(e) = crate::jazari::ledger::note_event(h.store(), super::notes::AUTO_STOPPED, &t.id.to_string(), &state, Some(&t.product), Some(t.id), &text, json!({}), now) {
        r.notes.push(format!("jazari couldn't write the note about the stop of #{}: {e:#}", t.id));
    }
    r.ask(format!("{text} Talk it through?"), "discuss", task_args(t.id), "the automatic fixes did not hold");
    r.stopped = Some(t.id);
    Ok(true)
}

fn task_args(task: i64) -> Args {
    Args::from([("task".to_string(), task.to_string())])
}

/// What the gate says about an auto action, with the chat as the proposer.
fn ruling(action: &str, task: i64, on: bool, trigger: &Trigger) -> gate::Ruling {
    let Some(spec) = registry::find(action) else {
        return gate::Ruling::Refuse(format!("jazari has no action {action}."));
    };
    let args = task_args(task);
    let same_as = registry::same_as(spec, &args);
    let from = trigger.from();
    gate::rule(&gate::Proposal {
        action: spec,
        args: &args,
        what: &same_as,
        same_as: &same_as,
        from: &from,
        floor: gate::floor(spec, &args, false),
        sure: false,
        // A typed retry asks for Touch ID; the auto list's retry after its own update doesn't.
        presence: action == "retry",
        factor: gate::Factor::Presence,
        code: &gate::no_code,
        by_model: true,
        auto: on,
    })
}

/// The gate's ticket, or what the report says instead.
fn ticket(action: &str, task: i64, on: bool, trigger: &Trigger, question: String, r: &mut Report) -> Option<gate::Ticket> {
    match ruling(action, task, on, trigger) {
        gate::Ruling::Go(t) => Some(t),
        gate::Ruling::Confirm { .. } => {
            r.ask(question, action, task_args(task), "the auto list is off");
            None
        }
        gate::Ruling::Refuse(why) => {
            r.notes.push(why);
            None
        }
    }
}

fn last_lines(log: &str, n: usize) -> String {
    let lines: Vec<&str> = log.lines().rev().take(n).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn short(rev: &str) -> &str {
    &rev[..rev.len().min(9)]
}

/// Brings a task's branch up to date with main when that is safe, and queues the task again one
/// time when it was stuck. See the module notes for every condition and limit.
pub fn fix(h: &dyn Hands, trigger: &Trigger, task: i64, question: &str) -> Report {
    match try_fix(h, trigger, task, question) {
        Ok(r) => r,
        Err(e) => Report::note(format!("jazari couldn't check the branch of #{task}: {e:#}")),
    }
}

/// What came of a task that became blocked or failed.
#[derive(Debug, PartialEq)]
pub enum FromEvent {
    /// No fix applies: the auto list is off, the task is not stuck, or its branch is not behind
    /// main.
    Skip,
    /// A task of the product runs now. Try again on a later tick.
    Later,
    /// [`fix`] ran on the task.
    Ran(Report),
}

impl FromEvent {
    /// The fix queued the task again, so a diagnosis has nothing to explain yet.
    pub fn helped(&self) -> bool {
        matches!(self, FromEvent::Ran(r) if r.done.iter().any(|d| d.action == "retry"))
    }
}

/// Runs [`fix`] on a task that became blocked with a "Try again" question, or failed, when its
/// branch is behind main. All the limits of [`fix`] apply.
pub fn on_event(h: &dyn Hands, t: &Task) -> anyhow::Result<FromEvent> {
    if !h.on() || !stuck(t) {
        return Ok(FromEvent::Skip);
    }
    let p = place(h.store(), t)?;
    let Some(head) = p.head else {
        return Ok(FromEvent::Skip);
    };
    let Some(base_head) = git::head(&p.repo, &format!("refs/heads/{}", p.base)) else {
        return Ok(FromEvent::Skip);
    };
    if git::is_ancestor(&p.repo, &base_head, &head) {
        return Ok(FromEvent::Skip);
    }
    if running(h.store(), t)?.is_some() {
        return Ok(FromEvent::Later);
    }
    Ok(FromEvent::Ran(fix(h, &Trigger::Event, t.id, &format!("task.{}", t.status))))
}

fn try_fix(h: &dyn Hands, trigger: &Trigger, task: i64, question: &str) -> anyhow::Result<Report> {
    if trigger.from() == From::Telegram {
        return Ok(Report::note("jazari updates a branch on its own only from the computer, never from Telegram."));
    }
    let store = h.store();
    let t = store.task(task)?.ok_or_else(|| anyhow::anyhow!("no task #{task}"))?;
    let mut r = Report::default();
    if stop_if_failed(h, trigger, question, &t, &mut r)? {
        return Ok(r);
    }
    let p = place(store, &t)?;
    let Some(head) = p.head.clone() else {
        return Ok(Report::note(format!("Task #{task} has no branch yet.")));
    };
    if let Some(id) = running(store, &t)? {
        return Ok(Report::note(format!("Task #{id} of {} runs now, and the checks would restart its container. jazari leaves the branch of #{task} until it ends.", t.product)));
    }
    let base_head = git::head(&p.repo, &format!("refs/heads/{}", p.base)).ok_or_else(|| anyhow::anyhow!("{} isn't a branch", p.base))?;
    let touched: Vec<String> = git::try_changed_files(&p.repo, &base_head, &head)?.into_iter().filter(|f| branch::PROTECTED.contains(&f.as_str())).collect();
    if !touched.is_empty() {
        return Ok(Report::note(format!("The branch of #{task} changes {}, so only you decide what happens to it.", touched.join(", "))));
    }
    if git::is_ancestor(&p.repo, &base_head, &head) {
        return Ok(Report::note(format!("The branch of #{task} already has every commit of {}.", p.base)));
    }
    if let git::MergeTree::Conflict { files } = git::merge_tree(&p.repo, &head, &base_head)? {
        let text = format!("Merge {} into {} for task #{task}, and resolve the conflicts in {}.", p.base, p.branch, files.join(", "));
        let args = Args::from([("product".to_string(), t.product.clone()), ("text".to_string(), text)]);
        r.ask(format!("{} conflicts with the branch of #{task} in {}. Ask a worker to merge them?", p.base, files.join(", ")), "task", args, "a conflict needs a worker");
        return Ok(r);
    }
    if git::show(&p.repo, &p.base, CHECKS).is_none() {
        r.notes.push(format!("{} has no {CHECKS}, so no checks can prove the merge, and jazari doesn't update the branch on its own.", p.base));
        r.ask(format!("Merge {} into the branch of #{task} with no checks?", p.base), "branch.update", task_args(task), "no checks on main");
        return Ok(r);
    }

    // The limits. A fix of a stuck task is 2 actions: the update and the retry.
    let now = h.now();
    let again = stuck(&t);
    let may_retry = again && retries_today(store, task, now)? < RETRIES_PER_DAY;
    let need = 1 + usize::from(may_retry);
    let used = used_this_hour(store, now)?;
    if used + need > PER_HOUR {
        r.notes.push(format!("jazari ran {used} automatic actions in the last hour, and the limit is {PER_HOUR}."));
        r.ask(format!("Update the branch of #{task} from {}?", p.base), "branch.update", task_args(task), "the hourly limit of the auto list");
        return Ok(r);
    }

    let on = h.on();
    let Some(ticket) = ticket("branch.update", task, on, trigger, format!("Update the branch of #{task} from {}? The checks run on the result first.", p.base), &mut r) else {
        return Ok(r);
    };
    let updated = match h.update(&ticket, task, &head) {
        Err(e) => {
            let text = format!("The update of the branch of #{task} failed: {e:#}");
            record(h, trigger, question, &t, entry(&text, true, true, json!({"old": head})), &mut r);
            r.notes.push(text);
            false
        }
        Ok(branch::Update::Updated { branch: b, old, new, base, checks, .. }) => {
            let text = if checks.missing {
                format!("Updated {b} from {base} (no conflicts). No checks ran.")
            } else {
                format!("Updated {b} from {base} (no conflicts). The checks pass in the worker container.")
            };
            record(h, trigger, question, &t, entry(&text, true, false, json!({"old": old, "new": new})), &mut r);
            r.ran("branch.update", format!("{text} It moved from {} to {}.", short(&old), short(&new)));
            // No checks prove the merge, so the task is not queued again on its own.
            if checks.missing && again {
                r.ask(format!("Queue #{task} again? No checks ran on its updated branch."), "retry", task_args(task), "no checks proved the merge");
            }
            !checks.missing
        }
        Ok(branch::Update::ChecksFailed(c)) => {
            let text = format!("The checks failed on {} merged into the branch of #{task}, so the branch didn't move. The last lines:\n{}", p.base, last_lines(&c.log, 10));
            record(h, trigger, question, &t, entry(&text, true, true, json!({"old": head})), &mut r);
            r.notes.push(text);
            false
        }
        Ok(branch::Update::Changed { found }) => {
            let text = format!("The branch of #{task} changed while jazari worked, so it didn't move.");
            record(h, trigger, question, &t, entry(&text, true, false, json!({"old": head, "found": found})), &mut r);
            r.notes.push(text);
            false
        }
        Ok(other) => {
            // A condition that changed after the checks above: nothing ran.
            let text = match other {
                branch::Update::Running(id) => format!("Task #{id} of {} started, so the branch of #{task} didn't move.", t.product),
                branch::Update::Protected(files) => format!("The branch of #{task} changes {}, so only you decide what happens to it.", files.join(", ")),
                branch::Update::Conflict(files) => format!("{} conflicts with the branch of #{task} in {}.", p.base, files.join(", ")),
                branch::Update::UpToDate => format!("The branch of #{task} already has every commit of {}.", p.base),
                _ => format!("Task #{task} has no branch yet."),
            };
            record(h, trigger, question, &t, entry(&text, false, false, json!({"old": head})), &mut r);
            r.notes.push(text);
            false
        }
    };
    if !updated {
        stop_if_failed(h, trigger, question, &t, &mut r)?;
        return Ok(r);
    }
    if !again {
        return Ok(r);
    }
    if !may_retry {
        r.notes.push(format!("jazari queued #{task} again on its own in the last day already."));
        r.ask(format!("Queue #{task} again? Its branch has main's commits now, and the checks pass."), "retry", task_args(task), "one automatic retry a day");
        return Ok(r);
    }
    retry(h, on, trigger, &t, question, &mut r);
    Ok(r)
}

/// The one automatic retry after the auto list's own branch update.
fn retry(h: &dyn Hands, on: bool, trigger: &Trigger, t: &Task, question: &str, r: &mut Report) {
    if ticket("retry", t.id, on, trigger, format!("Queue #{} again? Its branch has main's commits now, and the checks pass.", t.id), r).is_none() {
        return;
    }
    // Read again: the founder may have answered or cancelled the task while the checks ran.
    let now_task = match h.store().task(t.id) {
        Ok(Some(n)) => n,
        _ => t.clone(),
    };
    match requeue(h.store(), &now_task, h.now()) {
        Ok(()) => {
            let text = format!("Queued #{} again.", t.id);
            record(h, trigger, question, t, Entry { action: "retry", ran: true, failed: false, result: &text, extra: json!({"was": now_task.status}) }, r);
            r.ran("retry", text);
        }
        Err(e) => {
            let text = format!("jazari didn't queue #{} again: {e:#}", t.id);
            record(h, trigger, question, t, Entry { action: "retry", ran: false, failed: false, result: &text, extra: json!({"was": now_task.status}) }, r);
            r.notes.push(text);
        }
    }
}

/// Runs main's checks on a task's branch, or on main merged into it. Nothing is written to the
/// branch, so a failure of the checks is a result, not a failed fix.
pub fn checks(h: &dyn Hands, trigger: &Trigger, task: i64, merged: bool, question: &str) -> Report {
    match try_checks(h, trigger, task, merged, question) {
        Ok(r) => r,
        Err(e) => Report::note(format!("jazari couldn't run the checks of #{task}: {e:#}")),
    }
}

fn try_checks(h: &dyn Hands, trigger: &Trigger, task: i64, merged: bool, question: &str) -> anyhow::Result<Report> {
    if trigger.from() == From::Telegram {
        return Ok(Report::note("jazari runs the checks on its own only from the computer, never from Telegram."));
    }
    let store = h.store();
    let t = store.task(task)?.ok_or_else(|| anyhow::anyhow!("no task #{task}"))?;
    if place(store, &t)?.head.is_none() {
        return Ok(Report::note(format!("Task #{task} has no branch yet.")));
    }
    if let Some(id) = running(store, &t)? {
        return Ok(Report::note(format!("Task #{id} of {} runs now, and the checks would restart its container.", t.product)));
    }
    let mut r = Report::default();
    let used = used_this_hour(store, h.now())?;
    if used >= PER_HOUR {
        r.notes.push(format!("jazari ran {used} automatic actions in the last hour, and the limit is {PER_HOUR}."));
        r.ask(format!("Run main's checks on the branch of #{task}?"), "checks", task_args(task), "the hourly limit of the auto list");
        return Ok(r);
    }
    let Some(ticket) = ticket("checks", task, h.on(), trigger, format!("Run main's checks on the branch of #{task}?"), &mut r) else {
        return Ok(r);
    };
    match h.check(&ticket, task, merged) {
        Ok(c) => {
            let text = branch::checked_text(&c);
            record(h, trigger, question, &t, Entry { action: "checks", ran: true, failed: false, result: &text, extra: json!({"rev": c.rev, "merged_with": c.merged_with, "passed": c.checks.passed}) }, &mut r);
            r.ran("checks", text);
        }
        Err(e) => {
            let text = format!("The checks of #{task} didn't run: {e:#}");
            record(h, trigger, question, &t, Entry { action: "checks", ran: true, failed: false, result: &text, extra: json!({}) }, &mut r);
            r.notes.push(text);
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::branch::tests::World as Repo;
    use crate::jazari::git::tests::commit;
    use crate::jazari::store::NewTask;
    use std::cell::{Cell, RefCell};
    use std::path::Path;

    fn git_in(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// The question of a task that keeps failing its checks, as the supervisor asks it.
    const STUCK: &str = "Task #1 keeps failing its checks (3 tries). How should the team go on?\nWhy: main's checks have new stages.\n1. Try again: The team runs the task again as it is.\n2. Smaller steps: The team splits the task.\nRecommended: Try again";

    /// A product repo with checks on main, and task #1 blocked on its branch with the question
    /// of a task that keeps failing its checks. The hands are the real `branch::update` and
    /// `branch::check_branch`, with a fake container that answers the checks with the next exit
    /// code (0 when none is left).
    struct World {
        b: Repo,
        now: Cell<f64>,
        on: Cell<bool>,
        updates: Cell<usize>,
        fail_with: RefCell<Option<String>>,
    }

    impl World {
        fn new(name: &str) -> World {
            let b = Repo::new(&format!("auto-{name}"));
            b.store.wait_for_founder(1, Some(STUCK), None, 1.0).unwrap();
            World { b, now: Cell::new(100_000.0), on: Cell::new(true), updates: Cell::new(0), fail_with: RefCell::default() }
        }

        fn repo(&self) -> &Path {
            &self.b.repo
        }

        /// The task branch gets a commit, and main moves on: the branch is behind main.
        fn behind(&self) {
            self.b.on_branch(&format!("task-{}.txt", self.now.get()), "task\n");
            commit(self.repo(), &format!("main-{}.txt", self.now.get()), "main\n");
        }

        fn head(&self, rev: &str) -> String {
            self.b.head(rev)
        }

        fn task(&self) -> Task {
            self.b.store.task(1).unwrap().unwrap()
        }

        fn checks_run(&self) -> usize {
            self.b.runner.runs.borrow().len()
        }

        fn fail_checks(&self, codes: &[i32]) {
            self.b.runner.codes.borrow_mut().extend(codes);
        }

        fn later(&self, secs: f64) {
            self.now.set(self.now.get() + secs);
        }

        fn audited(&self) -> Vec<Value> {
            entries(&self.b.store, 0.0).unwrap().into_iter().map(|(_, d)| d).collect()
        }

        fn fix(&self) -> Report {
            fix(self, &Trigger::Event, 1, "")
        }

        fn checks(&self) -> Report {
            checks(self, &Trigger::Event, 1, false, "")
        }

        /// The task is stuck again, as after a retried run that failed.
        fn stuck_again(&self) {
            self.b.store.set_status(1, "blocked", None, None, self.now.get()).unwrap();
            self.b.store.wait_for_founder(1, Some(STUCK), None, self.now.get()).unwrap();
        }
    }

    impl Hands for World {
        fn store(&self) -> &Store {
            &self.b.store
        }
        fn now(&self) -> f64 {
            self.now.get()
        }
        fn on(&self) -> bool {
            self.on.get()
        }
        fn update(&self, ticket: &gate::Ticket, task: i64, expected: &str) -> anyhow::Result<branch::Update> {
            assert_eq!(ticket.action(), "branch.update");
            self.updates.set(self.updates.get() + 1);
            if let Some(e) = self.fail_with.borrow().clone() {
                anyhow::bail!(e);
            }
            self.b.with(|d| branch::update(d, task, expected))
        }
        fn check(&self, ticket: &gate::Ticket, task: i64, merged: bool) -> anyhow::Result<branch::Checked> {
            assert_eq!(ticket.action(), "checks");
            self.b.with(|d| branch::check_branch(d, task, merged))
        }
    }

    fn texts(done: &[Done]) -> Vec<String> {
        done.iter().map(|d| d.text.clone()).collect()
    }

    /// The founder's case: a blocked task whose branch is behind main is updated, checked and
    /// queued again, with no tap, and each step is in the audit record.
    #[test]
    fn a_blocked_task_behind_main_is_updated_checked_and_retried_with_no_tap() {
        let w = World::new("e2e");
        w.behind();
        let old = w.head("jazari/task-1");
        let main = w.head("main");
        assert!(super::super::chat_settings().auto, "the auto list is on by default");
        let r = w.fix();
        assert!(r.asks.is_empty() && r.notes.is_empty() && r.stopped.is_none(), "{r:?}");
        let done = texts(&r.done);
        assert_eq!(done.len(), 2, "{done:?}");
        assert!(done[0].starts_with("Updated jazari/task-1 from main (no conflicts). The checks pass in the worker container."), "{done:?}");
        assert_eq!(done[1], "Queued #1 again.");
        assert_eq!(w.checks_run(), 1, "the checks ran one time, in the product's container");
        let new = w.head("jazari/task-1");
        assert!(git::is_ancestor(w.repo(), &main, &new) && git::is_ancestor(w.repo(), &old, &new));
        let t = w.task();
        assert_eq!((t.status.as_str(), t.question.as_deref(), t.attempts), ("queued", None, 0));
        assert!(t.brief.ends_with(&format!("jazari: {RETRY_NOTE}")) && !t.brief.contains("founder"), "{}", t.brief);
        assert!(w.b.store.last_answer(1).unwrap().is_none(), "nothing says that the founder chose it");
        let a = w.audited();
        assert_eq!(a.len(), 2);
        assert_eq!((a[0]["action"].as_str(), a[0]["old"].as_str(), a[0]["new"].as_str(), a[0]["by"].as_str()), (Some("branch.update"), Some(old.as_str()), Some(new.as_str()), Some("event")));
        assert_eq!((a[1]["action"].as_str(), a[1]["was"].as_str(), a[1]["ran"].as_bool()), (Some("retry"), Some("blocked"), Some(true)));
        assert_eq!(used_this_hour(&w.b.store, w.now.get()).unwrap(), 2);
    }

    /// The supervisor copies the events that wait for the audit record with their audit kind, so
    /// an auto action keeps the kind `control.auto` in `audit.jsonl`.
    #[test]
    fn an_auto_action_keeps_its_kind_in_the_audit_record() {
        let w = World::new("audit-kind");
        w.behind();
        w.fix();
        let waiting: Vec<feed::Event> = feed::unaudited(&w.b.store).unwrap().into_iter().filter(|e| e.kind == KIND).collect();
        assert_eq!(waiting.len(), 2);
        for e in &waiting {
            assert_eq!((e.audit_kind(), e.task), (KIND, Some(1)));
            assert_eq!(e.audit_data()["at"].as_f64(), Some(w.now.get()));
        }
    }

    #[test]
    fn a_failed_task_is_queued_again_and_a_task_that_waits_for_other_answers_is_not() {
        let w = World::new("failed");
        w.behind();
        w.b.store.set_status(1, "failed", None, None, 2.0).unwrap();
        assert_eq!(texts(&w.fix().done).last().map(String::as_str), Some("Queued #1 again."));
        assert_eq!(w.task().status, "queued");

        // A question with no "Try again", or an approval: the branch moves, the task waits.
        for (i, (question, approval)) in [(Some("Which payment provider?\n1. Stripe: x\n2. Paddle: y"), None), (None, Some("deploy: production"))].into_iter().enumerate() {
            let w = World::new(&format!("waits-{i}"));
            w.behind();
            w.b.store.wait_for_founder(1, question, approval, 2.0).unwrap();
            let r = w.fix();
            assert_eq!(r.done.len(), 1, "only the update: {r:?}");
            assert_eq!(w.task().status, "blocked");
        }
        // A task that the founder cancelled stays cancelled.
        let w = World::new("cancelled");
        w.behind();
        w.b.store.cancel(1, 2.0).unwrap();
        let r = w.fix();
        assert_eq!((r.done.len(), w.task().status.as_str()), (1, "cancelled"));
    }

    #[test]
    fn nothing_runs_from_telegram_or_while_a_task_of_the_product_runs() {
        let w = World::new("telegram");
        w.behind();
        let old = w.head("jazari/task-1");
        let telegram = Trigger::Chat(From::Telegram);
        let r = fix(&w, &telegram, 1, "q1");
        assert!(r.done.is_empty() && r.asks.is_empty() && r.notes[0].contains("never from Telegram"), "{r:?}");
        let r = checks(&w, &telegram, 1, false, "q1");
        assert!(r.done.is_empty() && r.notes[0].contains("never from Telegram"), "{r:?}");
        assert_eq!((w.updates.get(), w.checks_run(), w.head("jazari/task-1")), (0, 0, old));
        // A chat at the computer runs it.
        assert_eq!(fix(&w, &Trigger::Chat(From::Dashboard), 1, "q2").done.len(), 2);

        let w = World::new("running");
        w.behind();
        let old = w.head("jazari/task-1");
        w.b.store.set_status(1, "running", None, None, 2.0).unwrap();
        assert!(w.fix().notes[0].contains("Task #1 of shop runs now"));
        w.b.store.set_status(1, "blocked", None, None, 3.0).unwrap();
        let other = w.b.store.add_task(&NewTask { product: "shop", role: "designer", title: "Logo", ..Default::default() }, 0.0).unwrap();
        w.b.store.set_status(other, "running", None, None, 3.0).unwrap();
        let r = w.fix();
        assert!(r.notes[0].contains(&format!("Task #{other} of shop runs now")), "{r:?}");
        assert!(w.checks().notes[0].contains("runs now"));
        assert_eq!((w.updates.get(), w.checks_run(), w.head("jazari/task-1")), (0, 0, old));
        assert!(w.audited().is_empty(), "nothing ran, so nothing is recorded");
    }

    #[test]
    fn a_branch_that_changes_the_checks_or_the_hosts_is_left_to_the_founder() {
        for (i, file) in branch::PROTECTED.iter().enumerate() {
            let w = World::new(&format!("protected-{i}"));
            w.b.on_branch(file, "changed\n");
            w.behind();
            let old = w.head("jazari/task-1");
            let r = w.fix();
            assert!(r.done.is_empty() && r.asks.is_empty() && r.notes[0].contains(&format!("changes {file}")), "{r:?}");
            assert_eq!((w.head("jazari/task-1"), w.updates.get()), (old, 0));
        }
        assert!(branch::PROTECTED.contains(&CHECKS));
    }

    #[test]
    fn a_conflict_becomes_a_proposed_task_for_a_worker() {
        let w = World::new("conflict");
        w.b.on_branch("README.md", "# task side\n");
        commit(w.repo(), "README.md", "# main side\n");
        let r = w.fix();
        assert!(r.done.is_empty() && w.updates.get() == 0, "{r:?}");
        assert_eq!(r.asks.len(), 1);
        let p = &r.asks[0].propose;
        assert_eq!((p.action.as_str(), p.args["product"].as_str()), ("task", "shop"));
        assert!(p.args["text"].contains("resolve the conflicts in README.md"), "{p:?}");
        assert_eq!(w.task().status, "blocked");
    }

    #[test]
    fn failing_checks_move_nothing_and_no_checks_on_main_asks_first() {
        let w = World::new("checks-fail");
        w.behind();
        let old = w.head("jazari/task-1");
        w.fail_checks(&[1]);
        let r = w.fix();
        assert!(r.done.is_empty() && r.notes[0].contains("The checks failed") && r.notes[0].contains("exit code 1"), "{r:?}");
        assert_eq!((w.head("jazari/task-1"), w.task().status), (old, "blocked".to_string()));
        let a = w.audited();
        assert_eq!((a.len(), a[0]["failed"].as_bool(), a[0]["ran"].as_bool()), (1, Some(true), Some(true)));

        let w = World::new("no-checks");
        git_in(w.repo(), &["rm", "-q", CHECKS]);
        git_in(w.repo(), &["commit", "-qm", "no checks"]);
        w.behind();
        let r = w.fix();
        assert!(r.done.is_empty() && r.notes[0].contains("has no team/checks.sh"), "{r:?}");
        assert_eq!((r.asks[0].propose.action.as_str(), w.updates.get()), ("branch.update", 0));
        // Up to date: nothing to do.
        let w = World::new("up-to-date");
        w.b.on_branch("task.txt", "task\n");
        assert!(w.fix().notes[0].contains("already has every commit of main"));
    }

    #[test]
    fn with_the_auto_list_off_every_step_becomes_an_ask() {
        let w = World::new("off");
        w.on.set(false);
        w.behind();
        let r = w.fix();
        assert!(r.done.is_empty() && w.updates.get() == 0, "{r:?}");
        assert_eq!((r.asks.len(), r.asks[0].propose.action.as_str(), r.asks[0].propose.args["task"].as_str()), (1, "branch.update", "1"));
        let r = w.checks();
        assert_eq!((r.asks[0].propose.action.as_str(), w.checks_run()), ("checks", 0));
        assert!(w.audited().is_empty());
    }

    #[test]
    fn at_most_six_auto_actions_run_in_an_hour() {
        let w = World::new("hourly");
        // 6 checks in the hour use the limit.
        for _ in 0..PER_HOUR {
            let r = w.checks();
            assert_eq!(r.done.len(), 1, "{r:?}");
            w.later(60.0);
        }
        let r = w.checks();
        assert!(r.done.is_empty() && r.notes[0].contains("limit is 6"), "{r:?}");
        assert_eq!((r.asks[0].propose.action.as_str(), w.checks_run()), ("checks", PER_HOUR));
        w.behind();
        let r = w.fix();
        assert!(r.done.is_empty() && r.asks[0].propose.action == "branch.update" && w.updates.get() == 0, "{r:?}");
        // A fix of a stuck task needs room for both of its actions.
        w.later(3300.0);
        assert_eq!(used_this_hour(&w.b.store, w.now.get()).unwrap(), 5);
        assert!(w.fix().done.is_empty(), "1 left, and the fix needs 2");
        w.later(60.0);
        assert_eq!(w.fix().done.len(), 2);
    }

    #[test]
    fn a_task_is_retried_on_its_own_only_once_a_day() {
        let w = World::new("daily");
        w.behind();
        assert_eq!(w.fix().done.len(), 2);
        // The run fails again; main moves on, so the next fix updates but asks before a retry.
        w.stuck_again();
        w.later(2.0 * HOUR);
        w.behind();
        let r = w.fix();
        assert_eq!(texts(&r.done).len(), 1, "{r:?}");
        assert!(r.notes.iter().any(|n| n.contains("in the last day already")), "{r:?}");
        assert_eq!((r.asks[0].propose.action.as_str(), w.task().status.as_str()), ("retry", "blocked"));
        // The ask's retry runs through the founder's own yes and Touch ID, not the auto list.
        assert!(matches!(ruling("retry", 1, false, &Trigger::Event), gate::Ruling::Confirm { ask: gate::Ask::Presence, .. }));
        assert_eq!(retries_today(&w.b.store, 1, w.now.get()).unwrap(), 1);
        w.later(DAY);
        assert_eq!(retries_today(&w.b.store, 1, w.now.get()).unwrap(), 0);
    }

    #[test]
    fn two_failed_fixes_stop_the_auto_list_for_the_task_and_ask_once() {
        let w = World::new("stop");
        w.behind();
        w.fail_checks(&[1, 1]);
        let r = w.fix();
        assert!(r.stopped.is_none() && r.asks.is_empty(), "one failure: {r:?}");
        w.later(HOUR);
        let r = w.fix();
        assert_eq!(r.stopped, Some(1), "{r:?}");
        assert_eq!(r.asks.len(), 1);
        assert!(r.asks[0].question.contains("failed 2 times") && r.asks[0].propose.action == "discuss", "{r:?}");
        // Later events don't run anything, and don't ask again.
        w.later(HOUR);
        let r = w.fix();
        assert!(r.done.is_empty() && r.asks.is_empty() && r.stopped.is_none() && r.notes[0].contains("stopped them"), "{r:?}");
        assert_eq!(w.updates.get(), 2);
        assert!(stopped(&w.b.store, 1, w.now.get()).unwrap());
        assert_eq!(w.audited().iter().filter(|a| a["action"] == "stop").count(), 1);
        // The stop gives one note, and only that one reaches Telegram.
        let notes: Vec<_> = feed::recent(&w.b.store, 50).unwrap().into_iter().filter(|e| e.kind == super::super::notes::AUTO_STOPPED).filter_map(|e| super::super::notes::from_event(&e, false)).collect();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].kind == super::super::notes::Kind::AutoStopped && notes[0].task == Some(1) && super::super::notes::pushes(&notes[0]), "{:?}", notes[0]);
        assert!(notes[0].lines[0].contains("failed 2 times"), "{:?}", notes[0].lines);

        // A fix that worked but did not hold counts too: the task is stuck again the next day.
        let w = World::new("did-not-hold");
        w.behind();
        assert_eq!(w.fix().done.len(), 2);
        w.stuck_again();
        w.later(DAY + 1.0);
        w.behind();
        w.fail_with.replace(Some("docker isn't running".into()));
        let r = w.fix();
        assert!(r.notes.iter().any(|n| n.contains("docker isn't running")), "{r:?}");
        assert_eq!(r.stopped, Some(1), "the retry that didn't hold and this failure: {r:?}");
    }

    #[test]
    fn a_proposal_of_the_chat_runs_only_when_it_is_on_the_list() {
        let w = World::new("proposal");
        w.behind();
        let p = |action: &str, args: Args| Proposal { action: action.into(), args, why: "w".into() };
        let chat = Trigger::Chat(From::Dashboard);
        assert!(run(&w, &chat, &p("cancel", task_args(1)), "q").is_none(), "not on the auto list");
        assert!(run(&w, &chat, &p("retry", task_args(1)), "q").is_none(), "a retry runs only after the list's own update");
        assert!(run(&w, &chat, &p("branch.update", Args::new()), "q").unwrap().notes[0].contains("names no task"));
        let r = run(&w, &chat, &p("checks", Args::from([("task".to_string(), "#1".to_string()), ("merged".to_string(), "true".to_string())])), "q7").unwrap();
        assert!(r.done[0].text.contains("The checks passed") && r.done[0].text.contains("merged in"), "{r:?}");
        let r = run(&w, &chat, &p("branch.update", task_args(1)), "q8").unwrap();
        assert_eq!(r.done.len(), 2, "{r:?}");
        let a = w.audited();
        assert_eq!(a.iter().map(|e| (e["question"].as_str().unwrap(), e["action"].as_str().unwrap(), e["by"].as_str().unwrap())).collect::<Vec<_>>(), [("q7", "checks", "chat"), ("q8", "branch.update", "chat"), ("q8", "retry", "chat")]);
    }

    #[test]
    fn only_a_question_that_offers_to_try_again_counts_as_stuck() {
        assert!(offers_try_again(STUCK));
        assert!(offers_try_again("Decide.\n2. Try again: run it as it is"));
        assert!(!offers_try_again("Which provider?\n1. Stripe: x\nTry again later"));
        assert!(!offers_try_again(""));
    }
}
