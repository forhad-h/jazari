//! Build events: a short record of what changed in the team's work. jazari writes each event when
//! the change happens. So the dashboard, `jazari build events` and the chat can tell the founder
//! without a question from the founder.
//!
//! The store writes them (`build_events` in `store.rs`):
//! - `task.<status>`: a task's status changed. A trigger in the database writes it, so every
//!   process and every code path that changes a status is covered.
//! - [`DUPLICATE`]: a new task looks like an open task of the same product (`dupes.rs`).
//! - [`PRIORITY`]: a task's priority changed. It also waits for the audit record: only the
//!   supervisor writes that record, so it copies these events with [`unaudited`] and
//!   [`mark_audited`].
//! - `branch.*`: a check or an update of a task branch outside the supervisor
//!   ([`add_for_audit`]). It waits for the audit record in the same way.


use super::store::Store;
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};

/// A new task looks like an open task of the same product.
pub const DUPLICATE: &str = "task.duplicate";
/// A task's priority changed.
pub const PRIORITY: &str = "task.priority";

/// The most events one read returns.
pub const MAX_READ: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    pub id: i64,
    /// Unix time.
    pub at: f64,
    pub kind: String,
    pub product: Option<String>,
    pub task: Option<i64>,
    /// The task's title when the event is about a task. Workers can write titles, so a reader
    /// that passes this to a model fences it as untrusted.
    pub detail: String,
    /// The event's own facts:
    /// - a status change: `from`, `to` and `reason`.
    /// - a priority change: `task`, `from`, `to` and `by`.
    /// - a duplicate: `task`, and `like`, the ids of the similar tasks.
    pub data: Value,
}

impl Event {
    /// One line for a person: `14:02 #119 blocked: Add OAuth login (the deploy needs a key)`.
    pub fn line(&self) -> String {
        let task = self.task.map(|t| format!("#{t} ")).unwrap_or_default();
        let title = crate::hook::truncate(&self.detail, 60);
        let what = match self.kind.as_str() {
            PRIORITY => format!("priority {} → {} ({}): {title}", self.data["from"], self.data["to"], self.data["by"].as_str().unwrap_or("?")),
            DUPLICATE => {
                let like: Vec<String> = self.data["like"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|i| format!("#{i}")).collect();
                format!("may repeat {}: {title}", like.join(", "))
            }
            kind => {
                let status = kind.strip_prefix("task.").unwrap_or(kind);
                let reason = self.data["reason"].as_str().map(|r| format!(" ({})", crate::hook::truncate(r.lines().next().unwrap_or(""), 80))).unwrap_or_default();
                format!("{status}: {title}{reason}")
            }
        };
        format!("{} {task}{what}", super::store::clock(self.at))
    }

    /// The kind of the audit entry: `priority`, or the event's own kind for a branch check or
    /// update (`branch.checks`, `branch.update`) and for an action of the chat (`control.auto`).
    pub fn audit_kind(&self) -> &str {
        match self.kind.as_str() {
            PRIORITY => "priority",
            k if k.starts_with("branch.") || k.starts_with("control.") => k,
            _ => "build.event",
        }
    }

    /// The data of the audit entry, with the time the change happened.
    pub fn audit_data(&self) -> Value {
        let mut data = self.data.clone();
        if let Some(o) = data.as_object_mut() {
            o.insert("at".into(), json!(self.at));
        }
        data
    }
}

fn event_from(r: &rusqlite::Row) -> rusqlite::Result<Event> {
    let data: String = r.get(6)?;
    Ok(Event { id: r.get(0)?, at: r.get(1)?, kind: r.get(2)?, product: r.get(3)?, task: r.get(4)?, detail: r.get(5)?, data: serde_json::from_str(&data).unwrap_or(Value::Null) })
}

const COLUMNS: &str = "id, at, kind, product, task, detail, data";

/// Writes an event that needs no audit entry, and returns its id.
pub fn add(store: &Store, kind: &str, product: Option<&str>, task: Option<i64>, detail: &str, data: &Value, now: f64) -> anyhow::Result<i64> {
    anyhow::ensure!(!kind.trim().is_empty(), "an event needs a kind");
    store.conn().execute(
        "INSERT INTO build_events (at, kind, product, task, detail, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![now, kind, product, task, detail, data.to_string()],
    )?;
    Ok(store.conn().last_insert_rowid())
}

/// Writes an event that also waits for the audit record, and returns its id. Code outside the
/// supervisor uses it, because only the supervisor writes `audit.jsonl`.
pub fn add_for_audit(store: &Store, kind: &str, product: Option<&str>, task: Option<i64>, detail: &str, data: &Value, now: f64) -> anyhow::Result<i64> {
    anyhow::ensure!(!kind.trim().is_empty(), "an event needs a kind");
    store.conn().execute(
        "INSERT INTO build_events (at, kind, product, task, detail, data, audited) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
        params![now, kind, product, task, detail, data.to_string()],
    )?;
    Ok(store.conn().last_insert_rowid())
}

/// The events after the event `id`, oldest first, at most `limit`. A reader that follows the
/// feed passes the last id it has seen.
pub fn after(store: &Store, id: i64, limit: usize) -> anyhow::Result<Vec<Event>> {
    let mut st = store.conn().prepare(&format!("SELECT {COLUMNS} FROM build_events WHERE id > ?1 ORDER BY id LIMIT ?2"))?;
    let rows = st.query_map(params![id, limit.min(MAX_READ) as i64], event_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The newest `limit` events, oldest first.
pub fn recent(store: &Store, limit: usize) -> anyhow::Result<Vec<Event>> {
    let mut st = store.conn().prepare(&format!("SELECT {COLUMNS} FROM (SELECT {COLUMNS} FROM build_events ORDER BY id DESC LIMIT ?1) ORDER BY id"))?;
    let rows = st.query_map([limit.min(MAX_READ) as i64], event_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The events of one task, oldest first.
#[allow(dead_code)] // for the chat's task tool
pub fn of_task(store: &Store, task: i64) -> anyhow::Result<Vec<Event>> {
    let mut st = store.conn().prepare(&format!("SELECT {COLUMNS} FROM build_events WHERE task = ?1 ORDER BY id"))?;
    let rows = st.query_map([task], event_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The id of the newest event, or 0 when there is none.
pub fn last_id(store: &Store) -> anyhow::Result<i64> {
    Ok(store.conn().query_row("SELECT COALESCE(MAX(id), 0) FROM build_events", [], |r| r.get(0))?)
}

/// The events that wait for the audit record, oldest first.
pub fn unaudited(store: &Store) -> anyhow::Result<Vec<Event>> {
    let mut st = store.conn().prepare(&format!("SELECT {COLUMNS} FROM build_events WHERE audited = 0 ORDER BY id"))?;
    let rows = st.query_map([], event_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Marks events as copied into the audit record.
pub fn mark_audited(store: &Store, ids: &[i64]) -> anyhow::Result<()> {
    for id in ids {
        store.conn().execute("UPDATE build_events SET audited = 1 WHERE id = ?1", [id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::store::NewTask;

    fn store_with_task() -> (Store, i64) {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Add OAuth login", ..Default::default() }, 0.0).unwrap();
        (s, id)
    }

    #[test]
    fn a_status_change_writes_one_event() {
        let (s, id) = store_with_task();
        assert!(recent(&s, 10).unwrap().is_empty(), "adding a task is not a status change");
        s.set_status(id, "running", None, None, 5.0).unwrap();
        s.set_status(id, "running", None, None, 6.0).unwrap();
        let events = of_task(&s, id).unwrap();
        assert_eq!(events.len(), 1, "the same status again writes nothing");
        let e = &events[0];
        assert_eq!((e.kind.as_str(), e.at, e.product.as_deref(), e.detail.as_str()), ("task.running", 5.0, Some("shop"), "Add OAuth login"));
        assert_eq!((e.data["from"].as_str(), e.data["to"].as_str()), (Some("queued"), Some("running")));
        assert!(e.data["reason"].is_null(), "a start has no reason");
    }

    #[test]
    fn a_blocked_or_failed_task_gives_its_reason() {
        let (s, id) = store_with_task();
        s.wait_for_founder(id, Some("Which payment provider?"), None, 7.0).unwrap();
        s.set_status(id, "failed", Some("The checks failed on main's new stage."), None, 8.0).unwrap();
        let events = of_task(&s, id).unwrap();
        assert_eq!(events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["task.blocked", "task.failed"]);
        assert_eq!(events[0].data["reason"], "Which payment provider?");
        assert!(events[1].line().ends_with(&format!("#{id} failed: Add OAuth login (The checks failed on main's new stage.)")), "{}", events[1].line());
    }

    #[test]
    fn every_code_path_that_changes_a_status_is_covered() {
        let (s, id) = store_with_task();
        s.pause_task(id, 1.0).unwrap();
        s.resume_task(id, 2.0).unwrap();
        s.cancel(id, 3.0).unwrap();
        s.retry(id, 4.0).unwrap();
        s.set_status(id, "running", None, None, 5.0).unwrap();
        s.requeue_running(6.0).unwrap();
        let kinds: Vec<String> = of_task(&s, id).unwrap().into_iter().map(|e| e.kind).collect();
        assert_eq!(kinds, ["task.paused", "task.queued", "task.cancelled", "task.queued", "task.running", "task.queued"]);
    }

    #[test]
    fn the_feed_is_read_after_an_id_and_the_newest_last() {
        let (s, id) = store_with_task();
        for (i, status) in ["running", "queued", "running"].iter().enumerate() {
            s.set_status(id, status, None, None, 10.0 + i as f64).unwrap();
        }
        let all = recent(&s, 10).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(recent(&s, 2).unwrap(), all[1..].to_vec(), "the newest 2, oldest first");
        assert_eq!(after(&s, all[0].id, 10).unwrap(), all[1..].to_vec());
        assert_eq!(after(&s, all[0].id, 1).unwrap(), all[1..2].to_vec(), "a follower reads on from where it stopped");
        assert_eq!(last_id(&s).unwrap(), all[2].id);
        let other = add(&s, "budget.paused", None, None, "", &json!({"reason": "5-hour cap"}), 20.0).unwrap();
        assert_eq!(after(&s, all[2].id, 10).unwrap().iter().map(|e| e.id).collect::<Vec<_>>(), [other]);
        assert!(unaudited(&s).unwrap().is_empty(), "status changes and plain events need no audit entry");
    }
}
