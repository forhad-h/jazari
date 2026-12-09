//! jazari's earlier conversations on the dashboard, kept so that `/clear` starts a new one
//! without losing the old one, and `/resume` loads one back. Each conversation is one JSON file
//! in `<JAZARI_HOME>/chats/`, named by the time that it started, such as `20261208-193012.json`.

use crate::help_view::Turn;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The most conversations that `/resume` lists.
pub const LISTED: usize = 20;
/// The most conversations that are kept. Older ones are deleted when a new one is saved.
const KEPT: usize = 200;

#[derive(Serialize, Deserialize)]
struct File {
    started: f64,
    turns: Vec<Turn>,
}

/// One earlier conversation, as `/resume` lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: String,
    pub started: f64,
    /// The first question that the founder typed.
    pub first: String,
    pub turns: usize,
}

/// The name of a new conversation's file, from the time that it starts.
pub fn new_id(now: f64) -> String {
    chrono::DateTime::from_timestamp(now as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%Y%m%d-%H%M%S").to_string()).unwrap_or_else(|| format!("{}", now as i64))
}

fn path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// Writes a conversation. It goes to a temporary file first and is then renamed, so that a crash
/// never leaves half a file.
pub fn save(dir: &Path, id: &str, started: f64, turns: &[Turn]) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{id}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(&File { started, turns: turns.to_vec() })?)?;
    std::fs::rename(&tmp, path(dir, id))?;
    prune(dir);
    Ok(())
}

/// The turns of one conversation and when it started.
pub fn load(dir: &Path, id: &str) -> anyhow::Result<(f64, Vec<Turn>)> {
    let f: File = serde_json::from_slice(&std::fs::read(path(dir, id))?)?;
    Ok((f.started, f.turns))
}

fn ids(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string))
        .filter(|n| !n.starts_with('.'))
        .collect();
    // The names start with the time, so the newest sorts last.
    ids.sort();
    ids
}

fn prune(dir: &Path) {
    let all = ids(dir);
    for id in all.iter().take(all.len().saturating_sub(KEPT)) {
        let _ = std::fs::remove_file(path(dir, id));
    }
}

/// The earlier conversations, newest first, at most [`LISTED`]. `skip` is the conversation that
/// shows now, which is not listed. A file that can't be read is left out.
pub fn list(dir: &Path, skip: Option<&str>) -> Vec<Summary> {
    ids(dir)
        .into_iter()
        .rev()
        .filter(|id| Some(id.as_str()) != skip)
        .filter_map(|id| {
            let (started, turns) = load(dir, &id).ok()?;
            let first = turns.iter().map(|t| t.question.trim()).find(|q| !q.is_empty()).unwrap_or("(no question)").to_string();
            Some(Summary { id, started, first, turns: turns.len() })
        })
        .take(LISTED)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-chats-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn turn(q: &str, a: &str) -> Turn {
        Turn { question: q.into(), answer: Some(a.into()) }
    }

    #[test]
    fn conversations_are_saved_listed_newest_first_and_loaded_back() {
        let d = scratch("list");
        assert!(list(&d, None).is_empty(), "no folder yet");
        save(&d, "20261208-100000", 1.0, &[turn("how do I quit?", "Type /quit."), turn("thanks", "You're welcome.")]).unwrap();
        save(&d, "20261208-110000", 2.0, &[turn("", "Stopped."), turn("/system", "Disk 50% full")]).unwrap();
        let got = list(&d, None);
        assert_eq!(got.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["20261208-110000", "20261208-100000"]);
        assert_eq!((got[0].first.as_str(), got[0].turns), ("/system", 2), "the first question that was typed");
        assert_eq!((got[1].first.as_str(), got[1].turns), ("how do I quit?", 2));
        assert_eq!(list(&d, Some("20261208-110000")).len(), 1, "the conversation that shows now is not listed");
        let (started, turns) = load(&d, "20261208-100000").unwrap();
        assert_eq!((started, turns[1].answer.as_deref()), (1.0, Some("You're welcome.")));
        std::fs::write(d.join("broken.json"), "not json").unwrap();
        assert_eq!(list(&d, None).len(), 2, "a file that can't be read is left out");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_the_newest_conversations_are_kept() {
        let dir = scratch("prune");
        for i in 0..KEPT + 3 {
            save(&dir, &format!("2026{i:06}"), i as f64, &[turn("q", "a")]).unwrap();
        }
        let left = ids(&dir);
        assert_eq!(left.len(), KEPT);
        assert_eq!(left[0], "2026000003", "the oldest ones are deleted");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
