//! The proactive diagnosis: when a task fails, or is blocked with the "Try again" question after
//! failed checks, and the auto list's fix does not apply or did not help, the chat engine asks
//! itself "why is #N blocked, and what would fix it?" on Opus. No founder's question is needed.
//!
//! - It runs only while the setting `chat_auto` is on.
//! - It uses at most [`TOKENS`], and it starts only when the chat's budget still has
//!   [`KEEP_FOR_FOUNDER`] left after it, for the founder's own questions.
//! - Each task gets at most one diagnosis in each state. A new status or a new question of the
//!   task is a new state. A task that waits for an ordinary question or an approval gets none:
//!   the founder answers those.
//! - The answer becomes a note ([`super::notes::DIAGNOSIS`]), which stays in the dashboard.
//! - When no numbered asks are open, the answer's proposals open as numbered asks with no held
//!   action. The founder's yes holds the action then ([`hold_at_yes`]), so the gate rules on it
//!   as a model proposal. Telegram gets the asks only through [`super::notes::pushes`]. When
//!   other asks are open, the proposals show as plain lines in the chat's thread.
//! - The engine call is slow, so the supervisor runs it on a thread ([`start`]), never in its
//!   tick.

use super::{Answer, Budget, Brain, ChatSettings, Env, memory, notes, tools::Facts};
use crate::jazari::store::{Store, Task};
use crate::request::{self, From, Place};
use serde_json::{Value, json};
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

/// The most tokens of one diagnosis.
pub const TOKENS: i64 = 120_000;
/// The tokens of the chat's budget that a diagnosis leaves for the founder's own questions.
pub const KEEP_FOR_FOUNDER: i64 = 100_000;

/// The question that the engine answers for a task.
pub fn question(t: &Task) -> String {
    format!("Why is #{} {}, and what would fix it?", t.id, t.status)
}

fn key(task: i64) -> String {
    format!("diagnosed:{task}")
}

/// Whether a diagnosis of the task in this state can start now. `chat_auto` is on, the task failed
/// or asks "Try again", it has no diagnosis of this state yet, and the chat's budget has room for
/// [`TOKENS`] and [`KEEP_FOR_FOUNDER`].
pub fn due(store: &Store, settings: &ChatSettings, task: i64, state: &str, now: f64) -> anyhow::Result<bool> {
    if !settings.auto || store.get(&key(task))?.as_deref() == Some(state) {
        return Ok(false);
    }
    if !store.task(task)?.is_some_and(|t| super::auto::stuck(&t)) {
        return Ok(false);
    }
    Ok(Budget::of(store, settings, now)?.room() >= TOKENS + KEEP_FOR_FOUNDER)
}

/// Keeps the state of the task as diagnosed, before the diagnosis runs. So a later tick does not
/// start a second diagnosis of the same state.
pub fn claim(store: &Store, task: i64, state: &str) -> anyhow::Result<()> {
    store.put(&key(task), state)
}

/// The budget that a diagnosis sees: at most [`TOKENS`], and never the last [`KEEP_FOR_FOUNDER`].
fn allowance(b: Budget, tokens: i64) -> Budget {
    let room = (b.room() - KEEP_FOR_FOUNDER).clamp(0, tokens);
    Budget { spent_5h: b.spent_5h, cap_5h: b.spent_5h.saturating_add(room), spent_7d: b.spent_7d, cap_7d: b.spent_7d.saturating_add(room) }
}

/// The engine of a diagnosis: the real one, with the budget of [`allowance`].
struct Limited<'a>(&'a dyn Env, i64);

impl Env for Limited<'_> {
    fn now(&self) -> f64 {
        self.0.now()
    }
    fn brain(&self) -> &dyn Brain {
        self.0.brain()
    }
    fn facts(&self) -> &dyn Facts {
        self.0.facts()
    }
    fn budget(&self) -> Budget {
        allowance(self.0.budget(), self.1)
    }
    fn refused(&self) -> Option<String> {
        self.0.refused()
    }
    fn memory(&self) -> String {
        self.0.memory()
    }
    fn rules(&self) -> Vec<String> {
        self.0.rules()
    }
    fn audit(&self, kind: &str, entry: Value) {
        self.0.audit(kind, entry);
    }
}

/// What the note says: the task, the state of the answer and its first cause, in one line.
fn line(t: &Task, a: &Answer) -> String {
    let mut out = format!("#{} {}: {}", t.id, t.status, a.state);
    if let Some(c) = a.cause.first() {
        out.push_str(&format!(" Cause: {c}"));
    }
    out
}

/// Whether a numbered ask can hold this action at the founder's yes. Session cards and standing
/// rules have their own paths in the chat, so a diagnosis doesn't open them.
fn askable(action: &str) -> bool {
    !action.starts_with("session.") && action != memory::RULE_ADD && crate::request::registry::find(action).is_some()
}

/// The diagnosis as a turn of the chat's thread, with the numbered asks that it opened, or its
/// proposals as plain lines.
fn turn(t: &Task, a: &Answer, opened: &[memory::Ask]) -> String {
    let mut shown = a.clone();
    let asks = std::mem::take(&mut shown.asks);
    let mut out = vec![format!("jazari looked at #{} on its own.", t.id), shown.render()];
    if opened.is_empty() {
        out.extend(asks.iter().map(|k| format!("It proposes: {}", k.question.trim_end_matches(" (yes/no)"))));
    } else {
        out.push("Waiting for your answer:".into());
        out.extend(opened.iter().map(|k| format!("{}. {} (yes/no)", k.number, k.question.trim_end_matches(" (yes/no)"))));
    }
    out.join("\n")
}

/// The task that an action's `task` argument names, such as "275" or "#275".
fn task_arg(args: &crate::request::Args) -> Option<i64> {
    args.get("task").and_then(|t| t.trim().trim_start_matches('#').parse().ok())
}

/// Whether a proposal answers the question that `t` asks now. It then joins that question as its
/// recommended option ([`fold`]), and is not a numbered ask of its own.
fn answers_question(t: &Task, action: &str, args: &crate::request::Args) -> bool {
    action == "answer" && task_arg(args) == Some(t.id) && t.status == "blocked" && t.question.is_some() && t.approval.is_none()
}

/// Opens the answer's proposals as numbered asks when no ask is open, with a note that Telegram
/// gets when it can answer one of them. A proposed answer to the task's own question is not one
/// of them: it joins the question.
fn open_asks(store: &Store, t: &Task, a: &Answer, state: &str, now: f64) -> anyhow::Result<Vec<memory::Ask>> {
    let new: Vec<memory::NewAsk> = a
        .asks
        .iter()
        // A hard-line question keeps its proposals as numbered asks: they never join it.
        .filter(|k| askable(&k.propose.action) && !(answers_question(t, &k.propose.action, &k.propose.args) && !store.is_hard_line(t.id).unwrap_or(true)))
        .map(|k| memory::NewAsk { question: k.question.clone(), action: k.propose.action.clone(), args: k.propose.args.clone(), held: None })
        .collect();
    if new.is_empty() || !memory::open_asks(store, now)?.is_empty() {
        return Ok(Vec::new());
    }
    let opened = memory::open(store, &new, now)?;
    let telegram = opened.iter().any(|k| !k.computer_only);
    let questions: Vec<String> = opened.iter().map(|k| format!("{}. {}", k.number, k.question.trim_end_matches(" (yes/no)"))).collect();
    let line = format!("jazari asks about #{}: {} (yes/no)", t.id, questions.join(" "));
    crate::jazari::ledger::note_event(store, notes::ASK, &format!("diagnosis:{}", t.id), state, Some(&t.product), Some(t.id), &line, json!({"telegram": telegram}), now)?;
    Ok(opened)
}

/// Runs one diagnosis of a task with the engine. It writes the note and opens the asks. An
/// answer that code wrote because no model could run (the usage limit, the budget, an error)
/// gives no note.
pub fn run(env: &dyn Env, store: &Store, t: &Task, state: &str) -> anyhow::Result<Answer> {
    let place = Place { product: Some(t.product.clone()), task: Some(t.id), ..Default::default() };
    let read = super::read(&question(t), &From::Dashboard, &place, &Limited(env, TOKENS));
    let a = read.answer;
    if a.model.is_none() {
        return Ok(a);
    }
    let now = env.now();
    let asks: Vec<_> = a.asks.iter().map(|k| json!({"question": k.question, "action": k.propose.action, "args": k.propose.args})).collect();
    let data = json!({"question": read.question, "cause": a.cause, "asks": asks, "model": a.model, "tokens": a.tokens});
    crate::jazari::ledger::note_event(store, notes::DIAGNOSIS, &t.id.to_string(), state, Some(&t.product), Some(t.id), &line(t, &a), data, now)?;
    let opened = open_asks(store, t, &a, state, now)?;
    memory::add_turn(store, memory::Who::Jazari, &turn(t, &a, &opened), now)?;
    Ok(a)
}

/// The store key of the diagnosis that [`fold`] put into a task's question.
fn folded_key(task: i64) -> String {
    format!("folded:{task}")
}

/// The label of the option that holds a proposed answer that matches none of the question's own
/// options.
pub const PROPOSED: &str = "jazari's answer";

/// Puts the diagnosis of a blocked task into the question that the task asks now, so the
/// dashboard and Telegram show one question with the cause and the recommended answer:
/// - the diagnosis's causes become the question's "Why";
/// - its proposed answer (an `answer` of this task) becomes the recommended option, first. When
///   the answer starts with or quotes an option's label ("Smaller steps: …"), that option says
///   what it will do in the answer's words, and keeps its label, so jazari still acts on it. Any
///   other answer is a new first option, [`PROPOSED`].
///
/// A hard-line question never changes its options or its recommendation: only the cause joins it.
///
/// `state` is the task's state as the diagnosis saw it: only a diagnosis of the state the task is
/// in now is used, and only once. The task's `updated` time stays, so the task is not diagnosed
/// again. Returns the new question, for a new card. A card of the old question then answers
/// nothing ("This card shows an older question").
pub fn fold(store: &Store, t: &Task, state: &str) -> anyhow::Result<Option<crate::jazari::asks::Question>> {
    use crate::jazari::asks::Question;
    let Some(stored) = t.question.as_deref().filter(|_| t.status == "blocked" && t.approval.is_none()) else { return Ok(None) };
    if store.get(&folded_key(t.id))?.as_deref() == Some(state) {
        return Ok(None);
    }
    let Some(e) = crate::jazari::feed::of_task(store, t.id)?.into_iter().rev().find(|e| e.kind == notes::DIAGNOSIS && e.data["state"].as_str() == Some(state)) else { return Ok(None) };
    store.put(&folded_key(t.id), state)?;
    let text = |v: &Value| v.as_str().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let proposal = e.data["asks"].as_array().into_iter().flatten().find(|k| {
        let args: crate::request::Args = k["args"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
        answers_question(t, k["action"].as_str().unwrap_or(""), &args)
    });
    let answer = proposal.map(|k| text(&k["args"]["text"])).filter(|a| !a.is_empty());
    let causes: Vec<String> = e.data["cause"].as_array().into_iter().flatten().map(text).filter(|c| !c.is_empty()).take(2).collect();
    let mut q = Question::parse(stored);
    // A hard-line question keeps the worker's options and recommendation: only the cause joins it.
    let hard = store.is_hard_line(t.id)?;
    let answer = answer.filter(|_| !hard);
    if q.waits_for.is_some() || q.file.is_some() || (answer.is_none() && causes.is_empty()) {
        return Ok(None);
    }
    if !causes.is_empty() {
        q.why = crate::hook::truncate(&causes.join(" "), 300);
    }
    if let Some(answer) = answer {
        let lower = answer.to_lowercase();
        let because = "jazari looked into why the task is stuck and proposes this answer.";
        let matched = q.choices.iter().position(|c| {
            let label = c.label.to_lowercase();
            lower.starts_with(&label) || lower.contains(&format!("\"{label}\""))
        });
        match matched {
            Some(i) => {
                // "Smaller steps: do X first" says what the option does in its own words.
                let own = if lower.starts_with(&q.choices[i].label.to_lowercase()) { answer.get(q.choices[i].label.len()..).unwrap_or("").trim_start_matches([':', '-', '.', ' ']) } else { answer.as_str() };
                q.choices[i].effect = crate::hook::truncate(if own.is_empty() { &answer } else { own }, 400);
                let label = q.choices[i].label.clone();
                q.recommend_first(&label, because);
            }
            None => {
                q.recommend_new(PROPOSED, &crate::hook::truncate(&answer, 600), because);
            }
        }
    }
    let new = q.stored();
    Ok(store.replace_question(t.id, stored, &new)?.then_some(q))
}

/// Holds the action of a numbered ask that opened with no held action, at the founder's yes, and
/// gives its key for `request::confirm`. The gate rules on it as a model proposal
/// (`request::hold_model`), so it is never sure, and the never-list and Touch ID still apply.
/// The action runs with exactly the details that the ask stored: when the request layer would
/// change them, nothing is held. From Telegram, only an ask that Telegram can answer holds.
pub fn hold_at_yes(ask: &memory::Ask, from: &From, env: &dyn request::Env) -> Result<String, String> {
    if *from == From::Telegram {
        if ask.computer_only {
            return Err("Answer this at the computer.".into());
        }
        crate::instruct::telegram_may(&ask.action)?;
    }
    let (key, args) = request::hold_model(&ask.action, &ask.args, from, false, env)?;
    if args != ask.args {
        let _ = env.take(&key);
        return Err("The details of that question changed, so nothing ran. Ask again.".into());
    }
    Ok(key)
}

// ---------- the engine decides a worker's question ----------

/// The most tokens of one decision of a worker's question.
pub const DECIDE_TOKENS: i64 = 60_000;

/// The store key of a task whose worker's question waits for the engine's decision. Its value is
/// the persona that decides: its key, its title and its mandate, one on each line.
pub fn deciding_key(task: i64) -> String {
    format!("deciding:{task}")
}

/// The store key of the state of a task whose engine call failed or gave no model answer.
pub fn failed_key(task: i64) -> String {
    format!("engine_failed:{task}")
}

/// The persona that decides the question of a task that waits for a decision, or None when the
/// task waits for a diagnosis. Read from the store, which the supervisor wrote before the start.
#[cfg(not(test))]
fn decider_of(t: &Task) -> Option<String> {
    let store = crate::jazari::open().ok()?;
    store.get(&deciding_key(t.id)).ok().flatten().filter(|p| !p.is_empty())
}

/// A persona as the supervisor hands it to the engine: its key, its title and its mandate.
#[derive(Clone, Debug, PartialEq)]
pub struct Decider {
    pub key: String,
    pub title: String,
    pub mandate: String,
}

impl Decider {
    fn stored(&self) -> String {
        format!("{}\n{}\n{}", self.key, self.title, self.mandate.lines().next().unwrap_or("").trim())
    }

    fn read(text: &str) -> Decider {
        let mut l = text.lines();
        let mut next = || l.next().unwrap_or("").to_string();
        Decider { key: next(), title: next(), mandate: next() }
    }
}

/// Whether the engine can decide a worker's question of this task in this state now: `chat_auto`
/// is on, the task got no engine call in this state yet, and the chat's budget has room for
/// [`DECIDE_TOKENS`] and [`KEEP_FOR_FOUNDER`].
pub fn decide_due(store: &Store, settings: &ChatSettings, task: i64, state: &str, now: f64) -> anyhow::Result<bool> {
    if !settings.auto || store.get(&key(task))?.as_deref() == Some(state) {
        return Ok(false);
    }
    Ok(Budget::of(store, settings, now)?.room() >= DECIDE_TOKENS + KEEP_FOR_FOUNDER)
}

/// What the engine is asked: the worker's question with its options, as the role that decides.
fn decide_prompt(t: &Task, q: &crate::jazari::asks::Question, p: &Decider) -> String {
    let mut out = format!(
        "You are the {} of the product {}. {}\nTask #{} ({}) is blocked, and its worker asks the team this question. Decide it for the team.\n\nQuestion: {}",
        p.title,
        t.product,
        p.mandate.lines().next().unwrap_or("").trim(),
        t.id,
        t.title,
        q.decision
    );
    if !q.why.trim().is_empty() {
        out += &format!("\nWhy it asks: {}", q.why);
    }
    out += "\nOptions:";
    for (i, c) in q.choices.iter().enumerate() {
        out += &format!("\n{}. {}: {}", i + 1, c.label, c.effect);
    }
    if let Some((r, _)) = &q.recommend {
        out += &format!("\nThe worker recommends: {r}");
    }
    out += &format!(
        "\n\nRead what you need with your tools: the task, its events, the diagnoses and the product's files. Then propose exactly one answer: the action \"answer\" with the args task={} and text=<the label of one option>, and say why in the proposal. Propose nothing when only the founder should decide.",
        t.id
    );
    out
}

/// The engine decides a worker's question, as `role`. It writes its answer as a diagnosis event
/// of the task's state (with `decide: true`), so the supervisor applies it, or puts its proposal
/// first in the founder's question ([`fold`]). The proposal is data: only the supervisor's code
/// applies an answer, after its risk check. An answer that code wrote because no model could run
/// (the usage limit, the budget, an error) marks the call as failed.
pub fn decide(env: &dyn Env, store: &Store, t: &Task, state: &str, persona: &str) -> anyhow::Result<Option<Answer>> {
    let p = Decider::read(persona);
    let Some(stored) = t.question.as_deref() else { return Ok(None) };
    let q = crate::jazari::asks::Question::parse(stored);
    let place = Place { product: Some(t.product.clone()), task: Some(t.id), ..Default::default() };
    let read = super::read(&decide_prompt(t, &q, &p), &From::Dashboard, &place, &Limited(env, DECIDE_TOKENS));
    let a = read.answer;
    if a.model.is_none() {
        store.put(&failed_key(t.id), state)?;
        return Ok(None);
    }
    let asks: Vec<_> = a.asks.iter().map(|k| json!({"question": k.question, "action": k.propose.action, "args": k.propose.args, "why": k.propose.why})).collect();
    let data = json!({"question": read.question, "cause": a.cause, "asks": asks, "model": a.model, "tokens": a.tokens, "decide": true, "role": p.key});
    crate::jazari::ledger::note_event(store, notes::DIAGNOSIS, &t.id.to_string(), state, Some(&t.product), Some(t.id), &line(t, &a), data, env.now())?;
    Ok(Some(a))
}

/// Starts the engine's decision of these tasks' questions, each with its state, on the thread of
/// the diagnoses. False when an engine call runs already.
pub fn start_decisions(store: &Store, tasks: Vec<(Task, String, Decider)>) -> bool {
    if tasks.is_empty() || !take_turn() {
        return false;
    }
    for (t, state, p) in &tasks {
        if let Err(e) = claim(store, t.id, state).and_then(|_| store.put(&deciding_key(t.id), &p.stored())) {
            eprintln!("jazari: can't keep the decision state of #{}: {e:#}", t.id);
        }
    }
    spawn(tasks.into_iter().map(|(t, state, _)| (t, state)).collect());
    true
}

/// One diagnosis runs at a time, on its own thread./// One diagnosis runs at a time, on its own thread.
#[cfg(not(test))]
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Whether no diagnosis runs now. True means that this caller may start one.
#[cfg(not(test))]
fn take_turn() -> bool {
    !RUNNING.swap(true, Ordering::SeqCst)
}

#[cfg(test)]
fn take_turn() -> bool {
    true
}

/// Starts the diagnoses of these tasks, each with its state, on a thread. False when a
/// diagnosis runs already: the tasks wait for a later tick, and nothing was claimed.
pub fn start(store: &Store, tasks: Vec<(Task, String)>) -> bool {
    if tasks.is_empty() || !take_turn() {
        return false;
    }
    for (t, state) in &tasks {
        if let Err(e) = claim(store, t.id, state) {
            eprintln!("jazari: can't keep the diagnosis state of #{}: {e:#}", t.id);
        }
    }
    spawn(tasks);
    true
}

#[cfg(not(test))]
fn spawn(tasks: Vec<(Task, String)>) {
    std::thread::spawn(move || {
        let result = (|| -> anyhow::Result<()> {
            let env = super::Live::open_here()?;
            let store = crate::jazari::open()?;
            for (t, state) in &tasks {
                // A task that waits with a worker's question gets a decision, any other a diagnosis.
                let done = match decider_of(t) {
                    Some(persona) => decide(&env, &store, t, state, &persona).map(|_| ()),
                    None => run(&env, &store, t, state).map(|_| ()),
                };
                if let Err(e) = done {
                    eprintln!("jazari: the engine's look at #{} failed: {e:#}", t.id);
                    let _ = store.put(&failed_key(t.id), state);
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("jazari: can't start the diagnosis: {e:#}");
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
thread_local! {
    /// The tasks whose diagnosis started on this thread, for the tests.
    pub static STARTED: std::cell::RefCell<Vec<i64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Tests never call the model: they call [`run`] with a fake engine.
#[cfg(test)]
fn spawn(tasks: Vec<(Task, String)>) {
    STARTED.with(|s| s.borrow_mut().extend(tasks.iter().map(|(t, _)| t.id)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::brain::Scripted;
    use crate::control::snapshot::World;
    use crate::jazari::store::{HostCall, NewTask};
    use crate::request::Args;

    struct FakeFacts(World);

    impl Facts for FakeFacts {
        fn world(&self, _: bool) -> World {
            self.0.clone()
        }
    }

    struct Fake {
        brain: Scripted,
        facts: FakeFacts,
        budget: Budget,
    }

    impl Env for Fake {
        fn now(&self) -> f64 {
            1_000.0
        }
        fn brain(&self) -> &dyn Brain {
            &self.brain
        }
        fn facts(&self) -> &dyn Facts {
            &self.facts
        }
        fn budget(&self) -> Budget {
            self.budget
        }
    }

    const TRY_AGAIN: &str = "Task #1 keeps failing its checks (3 tries). How should the team go on?\n1. Try again: The team runs the task again as it is.\n2. Smaller steps: The team splits the task.";

    /// Task #1, blocked on the question of a task that keeps failing its checks.
    fn blocked() -> (Store, Task) {
        let store = Store::memory();
        store.add_product("shop", "/tmp/shop", 0.0).unwrap();
        let id = store.add_task(&NewTask { product: "shop", role: "builder", title: "Add the cart", ..Default::default() }, 1.0).unwrap();
        store.wait_for_founder(id, Some(TRY_AGAIN), None, 2.0).unwrap();
        let t = store.task(id).unwrap().unwrap();
        (store, t)
    }

    fn fake(t: &Task, reply: Value) -> Fake {
        Fake { brain: Scripted::new(vec![reply], 2_000), facts: FakeFacts(World { now: 1_000.0, tasks: vec![t.clone()], ..Default::default() }), budget: Budget::default() }
    }

    fn reply() -> Value {
        json!({"calls": [], "deeper": false, "answer": {
            "state": "#1 fails on the new lint stage of main's checks.",
            "cause": ["Main's checks have a new lint stage."],
            "asks": [{"question": "Pause #1 until the lint stage is fixed?", "propose": {"action": "pause_task", "args": {"task": "1"}, "why": "it fails the same way"}}],
            "more": null
        }})
    }

    fn events(store: &Store, kind: &str) -> Vec<(String, Value)> {
        let mut st = store.conn().prepare("SELECT detail, data FROM build_events WHERE kind = ?1 ORDER BY id").unwrap();
        let rows = st.query_map([kind], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap();
        rows.map(|r| r.unwrap()).map(|(d, v)| (d, serde_json::from_str(&v).unwrap())).collect()
    }

    fn note(store: &Store, kind: &str) -> notes::Note {
        let e = crate::jazari::feed::after(store, 0, 100).unwrap().into_iter().find(|e| e.kind == kind).unwrap();
        notes::from_event(&e, false).unwrap()
    }

    fn answer_reply(text: &str) -> Value {
        json!({"calls": [], "deeper": false, "answer": {
            "state": "#1 runs out of turns.",
            "cause": ["Each run reaches its turn limit.", "The task asks for the whole cart at once."],
            "asks": [{"question": "Answer #1 with smaller steps?", "propose": {"action": "answer", "args": {"task": "1", "text": text}, "why": "one step fits in a run"}}],
            "more": null
        }})
    }

    #[test]
    fn a_proposed_answer_joins_the_task_s_question_as_its_recommended_first_option() {
        let (store, t) = blocked();
        run(&fake(&t, answer_reply("Smaller steps: first the cart model and its test, then the page.")), &store, &t, "blocked:2").unwrap();
        assert!(memory::open_asks(&store, 1_000.0).unwrap().is_empty(), "the answer is not a numbered ask of its own");
        assert_eq!(fold(&store, &t, "blocked:1").unwrap(), None, "only a diagnosis of the task's state now");
        let q = fold(&store, &t, "blocked:2").unwrap().expect("the question changed");
        assert_eq!(q.why, "Each run reaches its turn limit. The task asks for the whole cart at once.");
        assert_eq!((q.choices[0].label.as_str(), q.choices[0].effect.as_str()), ("Smaller steps", "first the cart model and its test, then the page."));
        assert_eq!(q.choices[1].label, "Try again");
        assert_eq!(q.recommend.as_ref().map(|r| r.0.as_str()), Some("Smaller steps"));
        let now = store.task(1).unwrap().unwrap();
        assert_eq!(now.question.as_deref(), Some(q.stored().as_str()));
        assert_eq!((now.status.as_str(), now.updated), ("blocked", t.updated), "the state stays, so no new diagnosis runs");
        assert_eq!(fold(&store, &now, "blocked:2").unwrap(), None, "one time per state");
    }

    #[test]
    fn a_hard_line_question_keeps_the_worker_s_options_and_recommendation_and_only_gets_the_cause() {
        let store = Store::memory();
        store.add_product("shop", "/tmp/shop", 0.0).unwrap();
        let id = store.add_task(&NewTask { product: "shop", role: "builder", title: "Add the cart", ..Default::default() }, 1.0).unwrap();
        let hard = "Ship with the known critical CVE?\n1. Patch first: the team patches the dependency\n2. Ship now: the release goes out with the CVE\nRecommended: Patch first";
        store.wait_for_founder_on(id, Some(hard), None, true, 2.0).unwrap();
        let t = store.task(id).unwrap().unwrap();
        run(&fake(&t, answer_reply("Ship now: the deadline matters more.")), &store, &t, "blocked:2").unwrap();
        assert_eq!(memory::open_asks(&store, 1_000.0).unwrap().len(), 1, "the proposal stays a numbered ask of its own");
        let q = fold(&store, &t, "blocked:2").unwrap().expect("the cause joins");
        assert_eq!(q.why, "Each run reaches its turn limit. The task asks for the whole cart at once.");
        assert_eq!(q.choices.iter().map(|c| (c.label.as_str(), c.effect.as_str())).collect::<Vec<_>>(), [("Patch first", "the team patches the dependency"), ("Ship now", "the release goes out with the CVE")]);
        assert_eq!(q.recommend.map(|r| r.0).as_deref(), Some("Patch first"), "the worker's recommendation stays");
        // And the override check still needs a reason for "Ship now".
        assert!(store.reply(id, "Ship now", 3.0).unwrap_err().to_string().contains("override:"));
    }

    #[test]
    fn a_proposed_answer_that_matches_no_option_is_a_new_first_option() {
        let (store, t) = blocked();
        run(&fake(&t, answer_reply("Use the mock payment provider for now.")), &store, &t, "blocked:2").unwrap();
        let q = fold(&store, &t, "blocked:2").unwrap().unwrap();
        assert_eq!((q.choices[0].label.as_str(), q.choices[0].effect.as_str()), (PROPOSED, "Use the mock payment provider for now."));
        assert_eq!(q.choices.len(), 3);
        assert_eq!(q.recommend.map(|r| r.0), Some(PROPOSED.to_string()));
    }

    #[test]
    fn a_diagnosis_asks_opus_and_becomes_a_note_and_numbered_asks() {
        let (store, t) = blocked();
        let env = fake(&t, reply());
        run(&env, &store, &t, "blocked:2").unwrap();
        let seen = env.brain.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].model, crate::jazari::llm::BIG, "a diagnosis runs on Opus");
        assert!(seen[0].input.contains("Why is #1 blocked, and what would fix it?"));
        let n = events(&store, notes::DIAGNOSIS);
        assert_eq!(n.len(), 1);
        assert!(n[0].0.starts_with("#1 blocked: #1 fails on the new lint stage") && n[0].0.contains("Cause: Main's checks have a new lint stage."), "{}", n[0].0);
        assert_eq!(n[0].1["state"], "blocked:2");
        let diagnosis = note(&store, notes::DIAGNOSIS);
        assert_eq!(diagnosis.kind, notes::Kind::Diagnosis);
        assert!(!notes::pushes(&diagnosis), "a diagnosis stays in the dashboard");
        // No ask was open, so the proposal opens as numbered ask 1, with nothing held yet.
        let asks = memory::open_asks(&store, 1_000.0).unwrap();
        assert_eq!(asks.len(), 1);
        assert_eq!((asks[0].action.as_str(), asks[0].args.get("task").map(String::as_str), asks[0].held.as_deref()), ("pause_task", Some("1"), None));
        assert!(notes::pushes(&note(&store, notes::ASK)), "Telegram can answer it, so its note pushes");
        let thread = memory::conversation(&store).unwrap();
        assert!(thread.contains("1. Pause #1 until the lint stage is fixed? (yes/no)"), "{thread}");
        // The same state gives no second note.
        run(&fake(&t, reply()), &store, &t, "blocked:2").unwrap();
        assert_eq!(events(&store, notes::DIAGNOSIS).len(), 1);
    }

    #[test]
    fn with_other_asks_open_the_proposals_are_plain_lines() {
        let (store, t) = blocked();
        let mine = memory::NewAsk { question: "Cancel #4?".into(), action: "cancel".into(), args: Args::from([("task".to_string(), "4".to_string())]), held: Some("k1".into()) };
        memory::open(&store, &[mine], 999.0).unwrap();
        run(&fake(&t, reply()), &store, &t, "blocked:2").unwrap();
        let asks = memory::open_asks(&store, 1_000.0).unwrap();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].question, "Cancel #4?", "the founder's open ask stays");
        let thread = memory::conversation(&store).unwrap();
        assert!(thread.contains("It proposes: Pause #1 until the lint stage is fixed?") && !thread.contains("(yes/no)"), "{thread}");
        assert!(events(&store, notes::ASK).is_empty());
    }

    #[test]
    fn a_diagnosis_uses_at_most_its_own_limit_and_leaves_room_for_the_founder() {
        let free = Budget::spent(0, 0);
        assert_eq!(allowance(free, TOKENS).room(), TOKENS);
        let tight = Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER - 30_000, 0);
        assert_eq!(allowance(tight, TOKENS).room(), 30_000);
        assert_eq!(allowance(Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER, 0), TOKENS).room(), 0);
        // With no room after the founder's share, no model call runs and no note comes.
        let (store, t) = blocked();
        let mut env = fake(&t, reply());
        env.budget = Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER, 0);
        let a = run(&env, &store, &t, "blocked:2").unwrap();
        assert!(a.model.is_none() && env.brain.seen().is_empty(), "no model call");
        assert!(events(&store, notes::DIAGNOSIS).is_empty());
    }

    fn decider() -> String {
        Decider { key: "chief-of-staff".into(), title: "Chief of Staff".into(), mandate: "Runs the team's plan.".into() }.stored()
    }

    #[test]
    fn the_engine_decides_a_question_as_the_product_s_role_and_writes_its_answer_as_data() {
        let (store, t) = blocked();
        let env = fake(&t, answer_reply("Smaller steps"));
        let a = decide(&env, &store, &t, "blocked:2", &decider()).unwrap().expect("a model answer");
        assert_eq!(a.asks.len(), 1);
        let seen = env.brain.seen();
        assert!(seen[0].input.contains("You are the Chief of Staff of the product shop.") && seen[0].input.contains("1. Try again: The team runs the task again as it is."), "{}", seen[0].input);
        let e = events(&store, notes::DIAGNOSIS);
        assert_eq!(e.len(), 1);
        let data = &e[0].1;
        assert_eq!((data["decide"].as_bool(), data["role"].as_str(), data["state"].as_str()), (Some(true), Some("chief-of-staff"), Some("blocked:2")));
        assert!(data["question"].as_str().is_some_and(|q| q.starts_with('q')), "the chat question's id");
        assert_eq!((data["asks"][0]["action"].as_str(), data["asks"][0]["args"]["text"].as_str()), (Some("answer"), Some("Smaller steps")));
        assert_eq!(store.task(t.id).unwrap().unwrap().status, "blocked", "the engine applies nothing itself");
        // One call for each state.
        claim(&store, t.id, "blocked:2").unwrap();
        assert!(!decide_due(&store, &ChatSettings::default(), t.id, "blocked:2", 1_000.0).unwrap());
        assert!(decide_due(&store, &ChatSettings::default(), t.id, "blocked:3", 1_000.0).unwrap());
        assert!(!decide_due(&store, &ChatSettings { auto: false, ..ChatSettings::default() }, t.id, "blocked:3", 1_000.0).unwrap(), "chat_auto off");
    }

    #[test]
    fn with_no_room_in_the_budget_the_engine_call_fails_and_writes_no_answer() {
        let (store, t) = blocked();
        let mut env = fake(&t, answer_reply("Smaller steps"));
        env.budget = Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER, 0);
        assert!(decide(&env, &store, &t, "blocked:2", &decider()).unwrap().is_none());
        assert!(env.brain.seen().is_empty() && events(&store, notes::DIAGNOSIS).is_empty());
        assert_eq!(store.get(&failed_key(t.id)).unwrap().as_deref(), Some("blocked:2"), "the supervisor asks the founder");
    }

    #[test]
    fn a_diagnosis_is_due_one_time_per_state_for_a_stuck_task_with_room_in_the_budget() {
        let (store, t) = blocked();
        let on = ChatSettings::default();
        assert!(due(&store, &on, t.id, "blocked:2", 1_000.0).unwrap());
        assert!(!due(&store, &ChatSettings { auto: false, ..on }, t.id, "blocked:2", 1_000.0).unwrap(), "chat_auto off");
        let plain = store.add_task(&NewTask { product: "shop", role: "builder", title: "Pay", ..Default::default() }, 1.0).unwrap();
        store.wait_for_founder(plain, Some("Which payment API?"), None, 2.0).unwrap();
        assert!(!due(&store, &on, plain, "blocked:2", 1_000.0).unwrap(), "the founder answers an ordinary question");
        let approval = store.add_task(&NewTask { product: "shop", role: "builder", title: "Deploy", ..Default::default() }, 1.0).unwrap();
        store.wait_for_founder(approval, None, Some("deploy: the shop"), 2.0).unwrap();
        assert!(!due(&store, &on, approval, "blocked:2", 1_000.0).unwrap(), "an approval needs no diagnosis");
        store.set_status(plain, "failed", None, None, 3.0).unwrap();
        assert!(due(&store, &on, plain, "failed:3", 1_000.0).unwrap(), "a failed task");
        claim(&store, t.id, "blocked:2").unwrap();
        assert!(!due(&store, &on, t.id, "blocked:2", 1_000.0).unwrap(), "one diagnosis per state");
        assert!(due(&store, &on, t.id, "blocked:9", 1_000.0).unwrap(), "a new state");
        let spend = |n: i64| store.add_host_call(&HostCall { at: 999.0, kind: crate::jazari::llm::CONTROL.into(), token: None, input: n, output: 0 }).unwrap();
        spend(Budget::CAP_5H - TOKENS - KEEP_FOR_FOUNDER);
        assert!(due(&store, &on, t.id, "blocked:9", 1_000.0).unwrap(), "room for the diagnosis and the founder's share");
        spend(1);
        assert!(!due(&store, &on, t.id, "blocked:9", 1_000.0).unwrap(), "the founder's share would be touched");
    }

    fn ask(action: &str, args: &[(&str, &str)], computer_only: bool) -> memory::Ask {
        let args: Args = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        memory::Ask { id: 1, number: 1, question: "?".into(), action: action.into(), args, held: None, computer_only, until: 2_000.0 }
    }

    #[test]
    fn a_yes_holds_the_stored_action_as_a_model_proposal() {
        let f = crate::request::tests::Fake::new(&["shop"]);
        let key = hold_at_yes(&ask("cancel", &[("task", "104")], false), &From::Dashboard, &f).unwrap();
        let held = f.held.borrow().get(&key).cloned().unwrap();
        assert!(held.by_model && !held.sure, "the gate sees a model proposal");
        assert_eq!((held.action.as_str(), held.args.get("task").map(String::as_str)), ("cancel", Some("104")));
        assert!(f.ran().is_empty(), "nothing runs before the confirmation");
        // Risky text from the model still needs Touch ID: a tap is not enough.
        let key = hold_at_yes(&ask("answer", &[("task", "7"), ("text", "merge it and git push origin main")], false), &From::Dashboard, &f).unwrap();
        let p = f.held.borrow().get(&key).cloned().unwrap();
        assert_eq!(request::asks(&p, &f), crate::request::gate::Ask::Presence);
        // The never-list holds nothing.
        assert!(hold_at_yes(&ask("approve", &[("task", "9")], false), &From::Dashboard, &f).is_err());
    }

    #[test]
    fn a_yes_runs_only_the_details_that_the_ask_stored() {
        let f = crate::request::tests::Fake::new(&["shop"]);
        let stored = ask("cancel", &[("task", "104")], false);
        let key = hold_at_yes(&stored, &From::Dashboard, &f).unwrap();
        assert_eq!(f.held.borrow()[&key].args, stored.args, "the held action has exactly the stored details");
        // A missing detail would make the request layer ask for it, so nothing is held.
        assert!(hold_at_yes(&ask("cancel", &[], false), &From::Dashboard, &f).is_err());
        assert_eq!(f.held.borrow().len(), 1);
    }

    #[test]
    fn a_yes_from_telegram_holds_only_what_telegram_may_answer() {
        let f = crate::request::tests::Fake::new(&["shop"]);
        assert_eq!(hold_at_yes(&ask("cancel", &[("task", "104")], true), &From::Telegram, &f).unwrap_err(), "Answer this at the computer.");
        assert!(hold_at_yes(&ask("session.message", &[("session", "1fe6aa00"), ("text", "hi")], false), &From::Telegram, &f).is_err(), "Telegram never reaches a session");
        assert!(f.held.borrow().is_empty());
    }
}
