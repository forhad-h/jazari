//! Duplicate tasks: open tasks of one product whose titles say the same thing, such as two
//! planning runs that queued the same work. A new task that looks like an open one writes a
//! [`super::feed::DUPLICATE`] event, and [`pairs`] lists every such pair for the chat.
//!
//! Only build work counts. A judgment, a review and a fix use their task's title on purpose. A
//! task in the same line of parents also carries on the same work, so it is not a duplicate.

// Some readers of this API, such as the chat, are not connected yet.
#![allow(dead_code)]

use super::feed;
use super::store::{PAUSED, Store, Task, overlap, title_words};
use serde::Serialize;
use serde_json::json;
use std::collections::HashSet;

/// Titles that share this part of their words, against the shorter title, look the same.
pub const SIMILAR: f64 = 0.6;

/// Two open tasks of one product that look the same. `older` was queued first.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pair {
    pub product: String,
    pub older: i64,
    pub older_title: String,
    pub newer: i64,
    pub newer_title: String,
    /// The share of words that they have in common, from 0 to 1. The same title gives 1.
    pub score: f64,
}

/// How alike two titles are. The same words, in any case and with any punctuation, give 1.
/// Other titles give the share of meaningful words that they have in common.
pub fn likeness(a: &str, b: &str) -> f64 {
    let norm = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    if !norm(a).is_empty() && norm(a) == norm(b) {
        return 1.0;
    }
    overlap(&title_words(a), &title_words(b))
}

fn open_work(t: &Task) -> bool {
    t.kind == "work" && t.branch.is_none() && matches!(t.status.as_str(), "queued" | "running" | "blocked" | PAUSED)
}

/// The open build tasks, in one product or in all, oldest first.
fn open_tasks(store: &Store, product: Option<&str>) -> anyhow::Result<Vec<Task>> {
    let ids: Vec<i64> = store
        .conn()
        .prepare(
            "SELECT id FROM tasks WHERE (?1 IS NULL OR product = ?1) AND kind = 'work' AND branch IS NULL
             AND status IN ('queued', 'running', 'blocked', 'paused') ORDER BY id",
        )?
        .query_map([product], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for id in ids {
        out.extend(store.task(id)?.filter(open_work));
    }
    Ok(out)
}

/// The task and every task above it, by parent.
fn line(store: &Store, id: i64) -> anyhow::Result<HashSet<i64>> {
    let mut seen = HashSet::from([id]);
    let mut cur = store.task(id)?.and_then(|t| t.parent);
    while let Some(p) = cur {
        if !seen.insert(p) {
            break;
        }
        cur = store.task(p)?.and_then(|t| t.parent);
    }
    Ok(seen)
}

/// Whether one task is above the other in their line of parents.
fn related(lines: &std::collections::HashMap<i64, HashSet<i64>>, a: i64, b: i64) -> bool {
    lines.get(&a).is_some_and(|l| l.contains(&b)) || lines.get(&b).is_some_and(|l| l.contains(&a))
}

/// The open tasks of `product` that look like `title`, oldest first. `except` leaves out that
/// task and the tasks in its line of parents.
pub fn open_like(store: &Store, product: &str, title: &str, except: Option<i64>) -> anyhow::Result<Vec<Task>> {
    let skip = match except {
        Some(id) => line(store, id)?,
        None => HashSet::new(),
    };
    let mut out: Vec<Task> = Vec::new();
    for t in open_tasks(store, Some(product))? {
        if skip.contains(&t.id) || likeness(&t.title, title) < SIMILAR {
            continue;
        }
        // A task below `except` carries on its work.
        if let Some(e) = except
            && line(store, t.id)?.contains(&e)
        {
            continue;
        }
        out.push(t);
    }
    Ok(out)
}

/// Every pair of open tasks that look the same, in one product or in all, oldest first.
pub fn pairs(store: &Store, product: Option<&str>) -> anyhow::Result<Vec<Pair>> {
    let open = open_tasks(store, product)?;
    let mut lines = std::collections::HashMap::new();
    for t in &open {
        lines.insert(t.id, line(store, t.id)?);
    }
    let mut out = Vec::new();
    for (i, a) in open.iter().enumerate() {
        for b in &open[i + 1..] {
            if a.product != b.product || related(&lines, a.id, b.id) {
                continue;
            }
            let score = likeness(&a.title, &b.title);
            if score >= SIMILAR {
                out.push(Pair { product: a.product.clone(), older: a.id, older_title: a.title.clone(), newer: b.id, newer_title: b.title.clone(), score });
            }
        }
    }
    Ok(out)
}

/// Checks a task that was just queued against the open tasks of its product. When some look the
/// same, it writes one [`feed::DUPLICATE`] event and returns their ids.
pub fn note_new(store: &Store, id: i64, now: f64) -> anyhow::Result<Vec<i64>> {
    let Some(t) = store.task(id)? else { return Ok(vec![]) };
    if !open_work(&t) {
        return Ok(vec![]);
    }
    let like: Vec<i64> = open_like(store, &t.product, &t.title, Some(id))?.into_iter().map(|o| o.id).collect();
    if !like.is_empty() {
        feed::add(store, feed::DUPLICATE, Some(&t.product), Some(id), &t.title, &json!({ "task": id, "like": like }), now)?;
    }
    Ok(like)
}

/// The warning a reply gives after queuing a task that looks like open ones, or None.
pub fn warning(like: &[Task]) -> Option<String> {
    let first = like.first()?;
    let others = match like.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    Some(format!(
        "This looks like open task #{} ({}){others}. If it repeats that work, cancel one of them.",
        first.id,
        crate::hook::truncate(&first.title, 60)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::store::NewTask;

    fn shop() -> Store {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        s.add_product("blog", "/b", 0.0).unwrap();
        s
    }

    fn add(s: &Store, product: &str, title: &str, parent: Option<i64>) -> i64 {
        s.add_task(&NewTask { product, role: "engineer", title, parent, ..Default::default() }, 1.0).unwrap()
    }

    #[test]
    fn similar_titles_are_found_and_different_ones_are_not() {
        assert_eq!(likeness("Add OAuth login!", "add oauth LOGIN"), 1.0);
        assert!(likeness("Add OAuth login with Google", "OAuth login with Google accounts") >= SIMILAR);
        assert!(likeness("Add OAuth login", "Write the billing report") < SIMILAR);
        assert!(likeness("Cache", "Cache pages") < SIMILAR, "one word is too little to judge");

        let s = shop();
        let a = add(&s, "shop", "Rate-limit the login endpoint", None);
        let b = add(&s, "shop", "Rate limit login endpoint requests", None);
        add(&s, "shop", "Write the billing report", None);
        add(&s, "blog", "Rate-limit the login endpoint", None);
        let found = pairs(&s, None).unwrap();
        assert_eq!(found.iter().map(|p| (p.older, p.newer)).collect::<Vec<_>>(), [(a, b)], "only the pair in the same product");
        assert_eq!(found[0].product, "shop");
        assert_eq!(pairs(&s, Some("blog")).unwrap(), vec![]);

        let events = feed::of_task(&s, b).unwrap();
        assert_eq!(events.len(), 1, "the new task writes one duplicate event");
        assert_eq!((events[0].kind.as_str(), events[0].data["like"].clone()), (feed::DUPLICATE, json!([a])));
        assert!(feed::of_task(&s, a).unwrap().is_empty(), "the first one had nothing to repeat");
        assert!(warning(&open_like(&s, "shop", "Rate limit the login endpoint", None).unwrap()).unwrap().starts_with(&format!("This looks like open task #{a} ")));
        assert_eq!(warning(&[]), None);
    }

    #[test]
    fn finished_work_judgments_and_a_tasks_own_line_are_not_duplicates() {
        let s = shop();
        let a = add(&s, "shop", "Add OAuth login", None);
        // A fix works on the task's branch, and a review is not build work.
        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Fix: Add OAuth login", parent: Some(a), branch: Some("jazari/task-1"), ..Default::default() }, 1.0).unwrap();
        s.add_task(&NewTask { product: "shop", role: "reviewer", title: "Review: Add OAuth login", parent: Some(a), kind: "review", ..Default::default() }, 1.0).unwrap();
        // A follow-up that carries on the same work is in the task's line.
        let child = add(&s, "shop", "Add OAuth login tests", Some(a));
        assert_eq!(pairs(&s, None).unwrap(), vec![]);
        assert!(feed::of_task(&s, child).unwrap().is_empty());

        s.set_status(a, "done", None, None, 2.0).unwrap();
        s.set_status(child, "done", None, None, 2.0).unwrap();
        let again = add(&s, "shop", "Add OAuth login", None);
        assert!(feed::of_task(&s, again).unwrap().iter().all(|e| e.kind != feed::DUPLICATE), "done work is not open");
    }
}
