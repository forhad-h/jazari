//! The proactive diagnosis: when a task becomes blocked or failed, and the auto list's fix does
//! not apply or did not help, the chat engine asks itself "why is #N blocked, and what would fix
//! it?" on Opus. No founder's question is needed.
//!
//! - It runs only while the setting `chat_auto` is on, and only while the chat's budget has room.
//! - Each task gets at most one diagnosis in each state. A new status or a new question of the
//!   task is a new state. A task that waits for an approval gets none: its reason is known.
//! - The answer becomes a note ([`super::notes::DIAGNOSIS`]), which stays in the dashboard. The
//!   asks of the answer become numbered asks. Telegram gets a note only when
//!   [`super::notes::pushes`] says so.
//! - The engine call is slow, so the supervisor runs it on a thread ([`start`]), never in its
//!   tick.

use super::{Answer, Budget, ChatSettings, Env, memory, notes};
use crate::jazari::store::{Store, Task};
use crate::request::{From, Place};
use serde_json::json;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

/// The question that the engine answers for a task.
pub fn question(t: &Task) -> String {
    format!("Why is #{} {}, and what would fix it?", t.id, t.status)
}

fn key(task: i64) -> String {
    format!("diagnosed:{task}")
}

/// Whether a diagnosis of the task in this state can start now: `chat_auto` is on, the chat's
/// budget has room, and the task has no diagnosis of this state yet.
pub fn due(store: &Store, settings: &ChatSettings, task: i64, state: &str, now: f64) -> anyhow::Result<bool> {
    if !settings.auto || store.get(&key(task))?.as_deref() == Some(state) {
        return Ok(false);
    }
    if store.task(task)?.is_none_or(|t| t.approval.is_some()) {
        return Ok(false);
    }
    Ok(Budget::of(store, settings, now)?.room() > 0)
}

/// Keeps the state of the task as diagnosed, before the diagnosis runs. So a later tick does not
/// start a second diagnosis of the same state.
pub fn claim(store: &Store, task: i64, state: &str) -> anyhow::Result<()> {
    store.put(&key(task), state)
}

/// What the note says: the task, the state of the answer and its first cause, in one line.
fn line(t: &Task, a: &Answer) -> String {
    let mut out = format!("#{} {}: {}", t.id, t.status, a.state);
    if let Some(c) = a.cause.first() {
        out.push_str(&format!(" Cause: {c}"));
    }
    out
}

/// The diagnosis as a turn of the chat's thread. Its proposals are not numbered asks here, so
/// they show as plain lines that the founder can ask the chat to run.
fn turn(t: &Task, a: &Answer) -> String {
    let mut shown = a.clone();
    let asks = std::mem::take(&mut shown.asks);
    let mut out = vec![format!("jazari looked at #{} on its own.", t.id), shown.render()];
    out.extend(asks.iter().map(|k| format!("It proposes: {}", k.question.trim_end_matches(" (yes/no)"))));
    out.join("\n")
}

/// Runs one diagnosis of a task with the engine. It writes the note and opens the asks. An
/// answer that code wrote because no model could run (the usage limit, the budget, an error)
/// gives no note.
pub fn run(env: &dyn Env, store: &Store, t: &Task, state: &str) -> anyhow::Result<Answer> {
    let place = Place { product: Some(t.product.clone()), task: Some(t.id), ..Default::default() };
    let read = super::read(&question(t), &From::Dashboard, &place, env);
    let a = read.answer;
    if a.model.is_none() {
        return Ok(a);
    }
    let now = env.now();
    let asks: Vec<_> = a.asks.iter().map(|k| json!({"question": k.question, "action": k.propose.action, "args": k.propose.args})).collect();
    let data = json!({"question": read.question, "cause": a.cause, "asks": asks, "model": a.model, "tokens": a.tokens});
    crate::jazari::ledger::note_event(store, notes::DIAGNOSIS, &t.id.to_string(), state, Some(&t.product), Some(t.id), &line(t, &a), data, now)?;
    memory::add_turn(store, memory::Who::Jazari, &turn(t, &a), now)?;
    Ok(a)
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
    use crate::control::brain::{Brain, Scripted};
    use crate::control::snapshot::World;
    use crate::control::tools::Facts;
    use crate::jazari::store::{HostCall, NewTask};
    use serde_json::Value;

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

    fn blocked() -> (Store, Task) {
        let store = Store::memory();
        store.add_product("shop", "/tmp/shop", 0.0).unwrap();
        let id = store.add_task(&NewTask { product: "shop", role: "builder", title: "Add the cart", ..Default::default() }, 1.0).unwrap();
        store.wait_for_founder(id, Some("Which payment API?"), None, 2.0).unwrap();
        let t = store.task(id).unwrap().unwrap();
        (store, t)
    }

    fn fake(t: &Task, reply: Value) -> Fake {
        Fake { brain: Scripted::new(vec![reply], 2_000), facts: FakeFacts(World { now: 1_000.0, tasks: vec![t.clone()], ..Default::default() }), budget: Budget::default() }
    }

    fn reply() -> Value {
        json!({"calls": [], "deeper": false, "answer": {
            "state": "#1 waits for the founder to choose the payment API.",
            "cause": ["The brief names two payment APIs."],
            "asks": [{"question": "Pause #1 until you choose?", "propose": {"action": "pause_task", "args": {"task": "1"}, "why": "it can't go on"}}],
            "more": null
        }})
    }

    fn notes_of(store: &Store) -> Vec<(String, Value)> {
        let mut st = store.conn().prepare("SELECT detail, data FROM build_events WHERE kind = ?1 ORDER BY id").unwrap();
        let rows = st.query_map([notes::DIAGNOSIS], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap();
        rows.map(|r| r.unwrap()).map(|(d, v)| (d, serde_json::from_str(&v).unwrap())).collect()
    }

    #[test]
    fn a_diagnosis_asks_opus_and_becomes_a_note_that_stays_in_the_dashboard() {
        let (store, t) = blocked();
        let env = fake(&t, reply());
        let a = run(&env, &store, &t, "blocked:2").unwrap();
        let seen = env.brain.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].model, crate::jazari::llm::BIG, "a diagnosis runs on Opus");
        assert!(seen[0].input.contains("Why is #1 blocked, and what would fix it?"));
        assert_eq!(a.asks.len(), 1);
        let n = notes_of(&store);
        assert_eq!(n.len(), 1);
        assert!(n[0].0.starts_with("#1 blocked: #1 waits for the founder") && n[0].0.contains("Cause: The brief names two payment APIs."), "{}", n[0].0);
        assert_eq!(n[0].1["state"], "blocked:2");
        assert_eq!(n[0].1["asks"][0]["action"], "pause_task");
        let thread = memory::conversation(&store).unwrap();
        assert!(thread.contains("It proposes: Pause #1 until you choose?") && !thread.contains("(yes/no)"), "{thread}");
        let e = crate::jazari::feed::after(&store, 0, 100).unwrap().into_iter().find(|e| e.kind == notes::DIAGNOSIS).unwrap();
        let note = notes::from_event(&e, false).unwrap();
        assert_eq!(note.kind, notes::Kind::Diagnosis);
        assert!(!notes::pushes(&note), "a diagnosis stays in the dashboard");
        // The same state gives no second note.
        let env = fake(&t, reply());
        run(&env, &store, &t, "blocked:2").unwrap();
        assert_eq!(notes_of(&store).len(), 1);
    }

    #[test]
    fn no_note_comes_when_the_budget_is_spent() {
        let (store, t) = blocked();
        let mut env = fake(&t, reply());
        env.budget = Budget::spent(Budget::CAP_5H, 0);
        let a = run(&env, &store, &t, "blocked:2").unwrap();
        assert!(a.model.is_none() && env.brain.seen().is_empty(), "no model call");
        assert!(notes_of(&store).is_empty());
    }

    #[test]
    fn a_diagnosis_is_due_one_time_per_state_with_chat_auto_on_and_room_in_the_budget() {
        let (store, t) = blocked();
        let on = ChatSettings::default();
        assert!(due(&store, &on, t.id, "blocked:2", 1_000.0).unwrap());
        assert!(!due(&store, &ChatSettings { auto: false, ..on }, t.id, "blocked:2", 1_000.0).unwrap(), "chat_auto off");
        let approval = store.add_task(&NewTask { product: "shop", role: "builder", title: "Deploy", ..Default::default() }, 1.0).unwrap();
        store.wait_for_founder(approval, None, Some("deploy: the shop"), 2.0).unwrap();
        assert!(!due(&store, &on, approval, "blocked:2", 1_000.0).unwrap(), "an approval needs no diagnosis");
        claim(&store, t.id, "blocked:2").unwrap();
        assert!(!due(&store, &on, t.id, "blocked:2", 1_000.0).unwrap(), "one diagnosis per state");
        assert!(due(&store, &on, t.id, "failed:9", 1_000.0).unwrap(), "a new state");
        store.add_host_call(&HostCall { at: 999.0, kind: crate::jazari::llm::CONTROL.into(), token: None, input: Budget::CAP_5H, output: 0 }).unwrap();
        assert!(!due(&store, &on, t.id, "failed:9", 1_000.0).unwrap(), "the chat's budget is spent");
    }
}
