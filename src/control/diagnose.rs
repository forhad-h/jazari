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
fn allowance(b: Budget) -> Budget {
    let room = (b.room() - KEEP_FOR_FOUNDER).clamp(0, TOKENS);
    Budget { spent_5h: b.spent_5h, cap_5h: b.spent_5h.saturating_add(room), spent_7d: b.spent_7d, cap_7d: b.spent_7d.saturating_add(room) }
}

/// The engine of a diagnosis: the real one, with the budget of [`allowance`].
struct Limited<'a>(&'a dyn Env);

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
        allowance(self.0.budget())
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

/// Opens the answer's proposals as numbered asks when no ask is open, with a note that Telegram
/// gets when it can answer one of them.
fn open_asks(store: &Store, t: &Task, a: &Answer, state: &str, now: f64) -> anyhow::Result<Vec<memory::Ask>> {
    let new: Vec<memory::NewAsk> = a
        .asks
        .iter()
        .filter(|k| askable(&k.propose.action))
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
    let read = super::read(&question(t), &From::Dashboard, &place, &Limited(env));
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

/// One diagnosis runs at a time, on its own thread.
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
                if let Err(e) = run(&env, &store, t, state) {
                    eprintln!("jazari: the diagnosis of #{} failed: {e:#}", t.id);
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
        assert_eq!(allowance(free).room(), TOKENS);
        let tight = Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER - 30_000, 0);
        assert_eq!(allowance(tight).room(), 30_000);
        assert_eq!(allowance(Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER, 0)).room(), 0);
        // With no room after the founder's share, no model call runs and no note comes.
        let (store, t) = blocked();
        let mut env = fake(&t, reply());
        env.budget = Budget::spent(Budget::CAP_5H - KEEP_FOR_FOUNDER, 0);
        let a = run(&env, &store, &t, "blocked:2").unwrap();
        assert!(a.model.is_none() && env.brain.seen().is_empty(), "no model call");
        assert!(events(&store, notes::DIAGNOSIS).is_empty());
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
