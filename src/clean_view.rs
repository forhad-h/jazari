//! The dashboard's cleanup view (`D`): the summary line, the plan by tier with sizes, removing items
//! one at a time after a confirmation, and the space map. Scanning, mapping and removing run on a
//! worker thread that reports through a channel read in `tick()`.

use crate::clean::{Item, Outcome, Tier};
use ratatui::crossterm::event::KeyCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

enum Msg {
    /// The plan, the used disk, and the space map when a fresh walk was kept. Without one, a
    /// `Map` follows once the home folder is walked.
    Plan { items: Vec<Item>, used: Option<u64>, map: Option<Vec<Item>> },
    Map(Vec<Item>),
    Judged(Result<usize, String>),
    Ran { what: String, outcome: Outcome },
}

/// What a scan does on the worker thread. `true` walks the home folder again even when a walk is
/// kept. Tests replace it.
type Scan = Arc<dyn Fn(bool, &Sender<Msg>) + Send + Sync>;

/// Plans without the space map, so the list shows at once, then takes the map from the kept walk
/// or walks the home folder (up to two minutes).
fn real_scan(remap: bool, tx: &Sender<Msg>) {
    let mut env = crate::clean::Env::real();
    env.space_cache = Some(crate::clean::space_cache_path());
    let items = crate::clean::plan(&env);
    let used = crate::disk::measure(&env.home).map(|r| r.total.saturating_sub(r.available));
    let map = if remap { None } else { crate::clean::cached_space_map(&env, &items) };
    let walk = map.is_none();
    let _ = tx.send(Msg::Plan { items: items.clone(), used, map });
    if walk {
        let _ = tx.send(Msg::Map(crate::clean::walk_space_map(&env, &items)));
    }
}

/// What waits for `y`.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    One(usize),
    TierA,
    /// Asking Claude about the data-holding items, which uses Claude usage.
    AskClaude,
}

pub struct CleanView {
    /// Puts text on the clipboard; tests replace it so they never touch the real one.
    pub copy: fn(&str) -> crate::clipboard::Copied,
    pub items: Vec<Item>,
    pub selected: usize,
    pub scanning: bool,
    /// Items being removed right now.
    pub running: bool,
    pub confirm: Option<Confirm>,
    /// What the last run did, newest last.
    pub log: Vec<String>,
    pub auto: bool,
    pub freed_30d: Option<u64>,
    /// Claude's saved verdicts on data-holding items, by id.
    pub verdicts: serde_json::Map<String, serde_json::Value>,
    /// Claude is being asked right now.
    pub judging: bool,
    /// The guide (safe? if deleted, how) shows under the list for a selected report-only item.
    pub guide_open: bool,
    /// Used disk space, measured with the plan.
    pub used: Option<u64>,
    /// The space map: the largest folders no item covers. Report-only, never selectable.
    pub map: Vec<Item>,
    /// When the home folder walk for the space map started, while it runs.
    pub mapping_since: Option<Instant>,
    scan_fn: Scan,
    rx: Option<Receiver<Msg>>,
    judge_rx: Option<Receiver<Msg>>,
}

impl CleanView {
    pub fn open() -> Self {
        let mut v = CleanView {
            items: Vec::new(),
            selected: 0,
            scanning: false,
            running: false,
            confirm: None,
            log: Vec::new(),
            auto: crate::clean::auto_enabled(),
            freed_30d: crate::clean::freed_last_30_days(crate::now()),
            verdicts: crate::clean_judge::load(),
            judging: false,
            guide_open: false,
            copy: crate::clipboard::copy,
            used: None,
            map: Vec::new(),
            mapping_since: None,
            scan_fn: Arc::new(real_scan),
            rx: None,
            judge_rx: None,
        };
        v.scan(false);
        v
    }

    /// Scans on a worker thread; `remap` walks the home folder again for the space map.
    fn scan(&mut self, remap: bool) {
        let (tx, rx) = channel();
        let scan = self.scan_fn.clone();
        std::thread::spawn(move || scan(remap, &tx));
        self.rx = Some(rx);
        self.scanning = true;
    }

    /// Removes `items` one at a time, then scans again.
    fn start(&mut self, items: Vec<Item>) {
        let (tx, rx) = channel();
        let scan = self.scan_fn.clone();
        std::thread::spawn(move || {
            let env = crate::clean::Env::real();
            let lock = crate::clean::CleanLock::take();
            for item in &items {
                let outcome = match lock {
                    Some(_) => crate::clean::run_and_record(item, &env, false),
                    None => crate::clean::Outcome::Kept("another cleanup is running".into()),
                };
                let _ = tx.send(Msg::Ran { what: format!("{} ({})", item.what, crate::clean::fmt_bytes(item.bytes)), outcome });
            }
            drop((lock, env));
            // A cleanup that removed something drops the kept walk, so this walks again.
            scan(false, &tx);
        });
        self.rx = Some(rx);
        self.running = true;
        self.log.clear();
    }

    /// Asks Claude about the data-holding items on a worker thread.
    fn judge(&mut self) {
        let ask: Vec<Item> = crate::clean_judge::candidates(&self.items).into_iter().cloned().collect();
        if ask.is_empty() {
            self.log = vec!["no data-holding items to ask Claude about".into()];
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let refs: Vec<&Item> = ask.iter().collect();
            let _ = tx.send(Msg::Judged(crate::clean_judge::judge(&refs).map(|v| v.len())));
        });
        self.judge_rx = Some(rx);
        self.judging = true;
    }

    /// Claude's verdict on an item, if it gave one for the item's current size.
    pub fn verdict(&self, item: &Item) -> Option<crate::clean_judge::Verdict> {
        crate::clean_judge::lookup(&self.verdicts, item)
    }

    pub fn tick(&mut self) {
        if let Some(Ok(Msg::Judged(result))) = self.judge_rx.as_ref().map(|rx| rx.try_recv()) {
            self.judging = false;
            self.judge_rx = None;
            match result {
                Ok(n) => {
                    self.verdicts = crate::clean_judge::load();
                    self.log = vec![format!("Claude looked at {n} item(s); its advice is shown on each")];
                }
                Err(e) => self.log = vec![format!("couldn't ask Claude: {e}")],
            }
        }
        let Some(rx) = self.rx.take() else { return };
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Plan { items, used, map } => {
                    // Space map rows are never in the selectable list.
                    let (map_rows, items): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|i| i.tier == Tier::Unknown);
                    self.items = items;
                    self.used = used.or(self.used);
                    match map {
                        Some(map) => self.set_map(map_rows.into_iter().chain(map).collect()),
                        None => {
                            self.map.clear();
                            self.mapping_since = Some(Instant::now());
                        }
                    }
                    self.selected = self.selected.min(self.items.len().saturating_sub(1));
                    self.scanning = false;
                    if self.running {
                        self.running = false;
                        self.freed_30d = crate::clean::freed_last_30_days(crate::now());
                    }
                }
                Msg::Map(map) => self.set_map(map),
                Msg::Judged(_) => {}
                Msg::Ran { what, outcome } => self.log.push(match outcome {
                    Outcome::Done { .. } => format!("removed {what}"),
                    Outcome::Kept(why) => format!("kept {what}: {why}"),
                    Outcome::Failed(e) => format!("failed {what}: {e}"),
                }),
            }
        }
        self.rx = Some(rx);
    }

    fn set_map(&mut self, mut map: Vec<Item>) {
        map.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.id.cmp(&b.id)));
        self.map = map;
        self.mapping_since = None;
    }

    /// Used, found by jazari, and not explained; once the space map is in, the last part is split
    /// into the home folder and outside it.
    pub fn summary(&self) -> Option<String> {
        let used = self.used?;
        let all: Vec<Item> = self.items.iter().chain(&self.map).cloned().collect();
        Some(crate::clean::summary_line(used, &all))
    }

    /// The space map section: a waiting line while the home folder is walked, then one line per
    /// folder. Empty until the first plan is in.
    pub fn map_lines(&self) -> Vec<String> {
        if let Some(since) = self.mapping_since {
            return vec![format!("Mapping the disk… {}s", since.elapsed().as_secs())];
        }
        if self.used.is_none() && self.items.is_empty() {
            return Vec::new();
        }
        if self.map.is_empty() {
            return vec!["No folder of 1 GB or more outside the plan.".into()];
        }
        self.map
            .iter()
            .map(|i| {
                let note = if i.note.is_empty() { String::new() } else { format!("  · {}", i.note) };
                format!("{:>9}  {}{note}", crate::clean::fmt_bytes(i.bytes), i.what)
            })
            .collect()
    }

    #[cfg(test)]
    pub fn for_tests(items: Vec<Item>) -> Self {
        CleanView {
            items,
            selected: 0,
            scanning: false,
            running: false,
            confirm: None,
            log: Vec::new(),
            auto: true,
            freed_30d: None,
            verdicts: Default::default(),
            judging: false,
            guide_open: false,
            copy: crate::clipboard::copy,
            used: None,
            map: Vec::new(),
            mapping_since: None,
            scan_fn: Arc::new(|_, _| {}),
            rx: None,
            judge_rx: None,
        }
    }

    /// The guide to show under the list: the selected item's, when it is report-only and open.
    pub fn guide(&self) -> Option<crate::clean::Guide> {
        let item = self.items.get(self.selected).filter(|i| i.tier == Tier::Info && self.guide_open)?;
        crate::clean::guide(&item.id)
    }

    fn info_selected(&self) -> bool {
        self.items.get(self.selected).is_some_and(|i| i.tier == Tier::Info)
    }

    pub fn busy(&self) -> bool {
        self.scanning || self.running
    }

    /// The question waiting for `y`, if any.
    pub fn question(&self) -> Option<String> {
        match self.confirm.as_ref()? {
            Confirm::One(i) => self.items.get(*i).map(|it| {
                let warn = if it.tier == Tier::C { " It holds data and can't be brought back." } else { "" };
                let claude = self.verdict(it).map(|v| format!(" Claude says {}: {}.", v.call, v.reason)).unwrap_or_default();
                format!("Remove {} ({})?{warn}{claude}", it.what, crate::clean::fmt_bytes(it.bytes))
            }),
            Confirm::TierA => {
                let total: u64 = self.items.iter().filter(|i| i.tier == Tier::A).map(|i| i.bytes).sum();
                Some(format!("Remove everything in tier A ({})?", crate::clean::fmt_bytes(total)))
            }
            Confirm::AskClaude => {
                let n = crate::clean_judge::candidates(&self.items).len();
                Some(format!("Ask Claude about {n} data-holding item(s)? This runs `claude -p`, which uses your Claude usage."))
            }
        }
    }

    /// Handles a key; false means the view should close.
    pub fn on_key(&mut self, code: KeyCode) -> bool {
        if let Some(confirm) = self.confirm.take() {
            if !matches!(code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                return true;
            }
            match confirm {
                Confirm::AskClaude if !self.busy() && !self.judging => self.judge(),
                Confirm::AskClaude => {}
                _ if self.busy() => {}
                Confirm::One(i) => self.start(self.items.get(i).cloned().into_iter().collect()),
                Confirm::TierA => self.start(self.items.iter().filter(|i| i.tier == Tier::A).cloned().collect()),
            }
            return true;
        }
        match code {
            KeyCode::Esc | KeyCode::Char('q' | 'D') | KeyCode::Left | KeyCode::Char('h') => return false,
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            // `r` is the old key for a rescan, kept for one release. A rescan also walks the home
            // folder again, so it waits for a walk that is still running.
            KeyCode::Char('R' | 'r') if !self.busy() && self.mapping_since.is_none() => self.scan(true),
            KeyCode::Char('c') if !self.busy() && !self.judging => {
                if crate::clean_judge::candidates(&self.items).is_empty() {
                    self.log = vec!["no data-holding items to ask Claude about".into()];
                } else {
                    self.confirm = Some(Confirm::AskClaude);
                }
            }
            KeyCode::Char('o') => {
                self.auto = !self.auto;
                if crate::clean::set_auto(self.auto).is_err() {
                    self.auto = !self.auto;
                    self.log = vec!["couldn't save the auto-clean setting".into()];
                }
            }
            KeyCode::Enter | KeyCode::Char('x') if self.info_selected() => self.guide_open = !self.guide_open,
            KeyCode::Char('y') if self.info_selected() => self.copy_how(),
            KeyCode::Enter | KeyCode::Char('x') if !self.busy() => match self.items.get(self.selected) {
                Some(item) if item.action == crate::clean::Action::None => self.log = vec![format!("{}: jazari only reports this ({})", item.what, item.note)],
                Some(_) => self.confirm = Some(Confirm::One(self.selected)),
                None => {}
            },
            KeyCode::Char('A') if !self.busy() && self.items.iter().any(|i| i.tier == Tier::A) => self.confirm = Some(Confirm::TierA),
            _ => {}
        }
        true
    }

    /// Copies the selected report-only item's way to free it: its command, else its path, else the
    /// whole line. It runs on the main thread, because a terminal copy (OSC 52) writes to the terminal.
    fn copy_how(&mut self) {
        let Some(item) = self.items.get(self.selected) else { return };
        let Some(g) = crate::clean::guide(&item.id) else { return };
        let text = crate::clean::how_to_copy(&g.how);
        self.log = vec![match (self.copy)(&text) {
            crate::clipboard::Copied::Native(_) => format!("copied: {text}"),
            crate::clipboard::Copied::Terminal => format!("sent to your terminal's clipboard: {text}"),
            crate::clipboard::Copied::Failed => format!("couldn't reach a clipboard; copy it by hand: {text}"),
        }];
    }

    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        match self.confirm {
            Some(Confirm::AskClaude) => return vec![("y", "ask Claude"), ("any key", "cancel")],
            Some(_) => return vec![("y", "remove"), ("any key", "keep")],
            None => {}
        }
        let enter = match (self.info_selected(), self.guide_open) {
            (true, false) => "how to free it",
            (true, true) => "hide how",
            _ => "remove",
        };
        let mut keys = vec![("↑↓", "select"), ("enter", enter)];
        if self.info_selected() {
            keys.push(("y", "copy how"));
        }
        keys.extend([
            ("A", "all tier A"),
            ("o", if self.auto { "auto-clean: on" } else { "auto-clean: off" }),
            ("c", "ask Claude (uses usage)"),
            ("R", "rescan and map"),
            ("q/esc", "back"),
        ]);
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean::{Action, DirKind};

    fn item(id: &str, tier: Tier) -> Item {
        Item {
            id: id.into(),
            tier,
            what: id.into(),
            bytes: 1_000_000_000,
            action: Action::RemoveDir { path: "/nowhere/_cacache".into(), kind: DirKind::Cache { tools: &[] } },
            note: "n".into(),
        }
    }

    fn view(items: Vec<Item>) -> CleanView {
        CleanView::for_tests(items)
    }

    #[test]
    fn y_copies_how_to_free_a_report_only_item() {
        thread_local!(static COPIED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
        let mut info = item("nvm:v18.0.0", Tier::Info);
        info.action = Action::None;
        let mut v = view(vec![item("a", Tier::A), info]);
        v.copy = |t| {
            COPIED.with(|c| *c.borrow_mut() = t.to_string());
            crate::clipboard::Copied::Native("test")
        };
        assert!(!v.keys().contains(&("y", "copy how")), "only a report-only item has something to copy");
        v.on_key(KeyCode::Char('y'));
        assert_eq!(COPIED.with(|c| c.borrow().clone()), "", "y does nothing on other items");
        v.on_key(KeyCode::Down);
        assert!(v.keys().contains(&("y", "copy how")));
        v.on_key(KeyCode::Char('y'));
        assert_eq!(COPIED.with(|c| c.borrow().clone()), "nvm uninstall v18.0.0");
        assert_eq!(v.log, vec!["copied: nvm uninstall v18.0.0".to_string()]);
    }

    #[test]
    fn removing_needs_a_confirmation_and_report_only_items_never_ask() {
        let mut v = view(vec![item("a", Tier::A), item("b", Tier::B), item("c", Tier::C)]);
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, Some(Confirm::One(0)));
        assert_eq!(v.question().unwrap(), "Remove a (1.0 GB)?");
        v.on_key(KeyCode::Char('n'));
        assert_eq!((v.confirm.clone(), v.running), (None, false), "any other key keeps it");
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, Some(Confirm::One(2)), "a backup is removed one at a time, after a confirmation");
        assert!(v.question().unwrap().contains("can't be brought back"));
        v.on_key(KeyCode::Char('n'));
        v.items[2].action = Action::None;
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, None);
        assert!(v.log[0].contains("only reports"), "{:?}", v.log);
        v.on_key(KeyCode::Char('A'));
        assert_eq!(v.confirm, Some(Confirm::TierA));
        assert!(v.on_key(KeyCode::Esc), "esc answers the question first");
        assert!(!v.on_key(KeyCode::Esc));
    }

    #[test]
    fn enter_on_a_report_only_item_shows_how_to_free_it() {
        let mut info = item("nvm:v18.0.0", Tier::Info);
        info.action = Action::None;
        let mut v = view(vec![item("a", Tier::A), info]);
        assert_eq!(v.keys()[1], ("enter", "remove"));
        v.on_key(KeyCode::Down);
        assert_eq!(v.keys()[1], ("enter", "how to free it"));
        assert_eq!(v.guide(), None, "closed until enter");
        v.scanning = true;
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, None, "report-only items never ask to remove");
        assert!(v.guide().unwrap().how.contains("nvm uninstall v18.0.0"), "it opens even while busy");
        assert_eq!(v.keys()[1], ("enter", "hide how"));
        v.on_key(KeyCode::Up);
        assert_eq!(v.guide(), None, "only report-only items have a guide");
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Enter);
        assert_eq!(v.guide(), None);
    }

    #[test]
    fn asking_claude_says_it_uses_claude_and_waits_for_y() {
        let mut v = view(vec![item("a", Tier::A)]);
        v.on_key(KeyCode::Char('c'));
        assert_eq!(v.confirm, None, "nothing to ask about");
        assert!(v.log[0].contains("no data-holding items"));
        v.items.push(item("pg", Tier::C));
        v.on_key(KeyCode::Char('J'));
        assert_eq!(v.confirm, None, "J no longer asks Claude");
        v.on_key(KeyCode::Char('c'));
        assert_eq!(v.confirm, Some(Confirm::AskClaude));
        assert!(v.question().unwrap().contains("uses your Claude usage"));
        assert_eq!(v.keys(), vec![("y", "ask Claude"), ("any key", "cancel")]);
        v.on_key(KeyCode::Char('c'));
        assert!(v.confirm.is_none() && !v.judging, "any other key cancels");
        let keys: Vec<&str> = v.keys().iter().map(|(k, _)| *k).collect();
        assert!(keys.contains(&"c") && keys.contains(&"R") && keys.contains(&"o") && !keys.contains(&"J"), "{keys:?}");
        assert!(!v.on_key(KeyCode::Char('q')), "q goes back");
    }

    fn space(path: &str, gb: u64) -> Item {
        Item { id: format!("space:{path}"), tier: Tier::Unknown, what: path.into(), bytes: gb * 1_000_000_000, action: Action::None, note: String::new() }
    }

    /// Runs `scan` as the view's worker and waits until its plan is in.
    fn scanned(items: Vec<Item>, scan: Scan) -> CleanView {
        let mut v = view(items);
        v.scan_fn = scan;
        v.scan(false);
        while v.scanning {
            v.tick();
            std::thread::yield_now();
        }
        v
    }

    fn temp_home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-clean-view-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_kept_walk_shows_the_summary_and_the_map_at_once() {
        const G: u64 = 1_000_000_000;
        let home = temp_home("kept");
        let cache = home.join("data/space.json");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        let nodes = serde_json::json!([[home.join("Big").display().to_string(), 30 * G], [home.display().to_string(), 31 * G]]);
        std::fs::write(&cache, serde_json::json!({ "home": home.display().to_string(), "nodes": nodes }).to_string()).unwrap();
        let (h, c) = (home.clone(), cache.clone());
        let scan: Scan = Arc::new(move |remap, tx| {
            let env = crate::clean::Env {
                home: h.clone(),
                temp: h.join("tmp"),
                now: 0.0,
                live: Vec::new(),
                projects: Vec::new(),
                running: Default::default(),
                cwds: Vec::new(),
                scratch: None,
                live_ids: Default::default(),
                space_limit: None,
                space_cache: Some(c.clone()),
                run: Box::new(|_, _, _| None),
            };
            assert!(!remap);
            let items = vec![item("a", Tier::A)];
            let map = crate::clean::cached_space_map(&env, &items);
            assert!(map.is_some(), "the kept walk is used, nothing is walked");
            let _ = tx.send(Msg::Plan { items, used: Some(200 * G), map });
        });
        let v = scanned(vec![], scan);
        assert_eq!(v.mapping_since, None);
        assert_eq!(v.map.iter().map(|i| i.what.as_str()).collect::<Vec<_>>(), vec!["~/Big", "smaller folders and files in the home folder"]);
        assert_eq!(v.map_lines()[0], "  30.0 GB  ~/Big");
        assert_eq!(
            v.summary().unwrap(),
            "Used 200.0 GB · found by jazari 1.0 GB · not explained 199.0 GB (31.0 GB in the home folder, 168.0 GB outside it)"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn without_a_kept_walk_the_map_waits_and_follows_the_plan() {
        let (go, wait) = channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let scan: Scan = Arc::new(move |_, tx| {
            let _ = tx.send(Msg::Plan { items: vec![item("a", Tier::A)], used: Some(10_000_000_000), map: None });
            let _ = wait.lock().unwrap().recv();
            let _ = tx.send(Msg::Map(vec![space("~/Small", 2), space("~/Big", 5)]));
        });
        let mut v = scanned(vec![], scan);
        assert_eq!(v.items.len(), 1, "the plan shows before the walk ends");
        assert!(v.map_lines()[0].starts_with("Mapping the disk… "), "{:?}", v.map_lines());
        assert!(!v.summary().unwrap().contains("home folder"), "no split until the map is in");
        v.on_key(KeyCode::Char('R'));
        assert!(!v.scanning, "a rescan waits for the walk");
        go.send(()).unwrap();
        while v.mapping_since.is_some() {
            v.tick();
            std::thread::yield_now();
        }
        assert_eq!(v.map_lines(), vec!["   5.0 GB  ~/Big", "   2.0 GB  ~/Small"], "largest first");
        assert!(v.summary().unwrap().contains("(7.0 GB in the home folder"));
        v.on_key(KeyCode::Char('R'));
        assert!(v.scanning, "R scans and walks again");
    }

    #[test]
    fn map_rows_are_never_selected_or_removed() {
        let scan: Scan = Arc::new(|_, tx| {
            // Even a plan that carries map rows keeps them out of the selectable list.
            let items = vec![item("a", Tier::A), space("~/Stray", 3)];
            let _ = tx.send(Msg::Plan { items, used: Some(50_000_000_000), map: Some(vec![space("~/Big", 9)]) });
        });
        let mut v = scanned(vec![], scan);
        assert_eq!(v.items.len(), 1);
        assert_eq!(v.map.len(), 2);
        for _ in 0..5 {
            v.on_key(KeyCode::Down);
        }
        assert_eq!(v.selected, 0);
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, Some(Confirm::One(0)));
        assert_eq!(v.question().unwrap(), "Remove a (1.0 GB)?");
        v.on_key(KeyCode::Char('n'));
        v.items.clear();
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('A'));
        assert_eq!(v.confirm, None, "with only map rows there is nothing to remove");
    }

    #[test]
    fn keys_wait_while_busy() {
        let mut v = view(vec![item("a", Tier::A)]);
        v.scanning = true;
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('A'));
        assert_eq!(v.confirm, None);
    }
}
