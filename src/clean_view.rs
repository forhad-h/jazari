//! The dashboard's cleanup view (`D`): the summary line, the plan by tier with sizes, ticking items
//! and removing them after one confirmation, and the space map. Scanning, mapping and removing run
//! on worker threads that report through channels read in `tick()`, so the view keeps taking keys
//! while items are removed.

use crate::clean::{Item, Outcome, Tier};
use ratatui::crossterm::event::KeyCode;
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

enum Msg {
    /// The plan, the used disk, and the space map when a fresh walk was kept. Without one, a
    /// `Map` follows once the home folder is walked.
    Plan { items: Vec<Item>, used: Option<u64>, map: Option<Vec<Item>> },
    Map(Vec<Item>),
    Judged(Result<usize, String>),
    /// One item of a batch went through `run_and_record`.
    Ran { item: Item, outcome: Outcome },
    /// The batch is over.
    Finished,
}

/// What a scan does on the worker thread. `true` walks the home folder again even when a walk is
/// kept. Tests replace it.
type Scan = Arc<dyn Fn(bool, &Sender<Msg>) + Send + Sync>;

/// Removes a batch of items one at a time and reports each outcome. Tests replace it.
type Remove = Arc<dyn Fn(&[Item], &mut dyn FnMut(&Item, Outcome)) + Send + Sync>;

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

/// Every item goes through `run_and_record`, which checks it again right before it deletes.
fn real_remove(items: &[Item], done: &mut dyn FnMut(&Item, Outcome)) {
    let env = crate::clean::Env::real();
    let lock = crate::clean::CleanLock::take();
    for item in items {
        let outcome = match lock {
            Some(_) => crate::clean::run_and_record(item, &env, false),
            None => Outcome::Kept("another cleanup is running".into()),
        };
        done(item, outcome);
    }
}

/// The space key ticks the selected item.
const SPACE: char = ' ';

/// What waits for `y`.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    /// The item with this id.
    One(String),
    TierA,
    /// Every ticked item.
    Ticked,
    /// Asking Claude about the data-holding items, which uses Claude usage.
    AskClaude,
}

/// What the removals since the view was last idle did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// Items asked for, including the ones still waiting.
    pub total: usize,
    /// Items with an outcome.
    pub done: usize,
    pub removed: usize,
    /// The size of the removed items.
    pub freed: u64,
    /// "what: why" for each item kept or failed.
    pub kept: Vec<String>,
    pub failed: Vec<String>,
}

pub struct CleanView {
    /// Puts text on the clipboard; tests replace it so they never touch the real one.
    pub copy: fn(&str) -> crate::clipboard::Copied,
    pub items: Vec<Item>,
    pub selected: usize,
    pub scanning: bool,
    /// Items are being removed, or wait to be removed.
    pub running: bool,
    pub confirm: Option<Confirm>,
    /// What the last run did, or the last note.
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
    /// Ids of the ticked items.
    pub ticked: BTreeSet<String>,
    pub progress: Progress,
    /// Items waiting for the batch on the worker to end.
    queue: VecDeque<Item>,
    /// The summary of the last removals, shown once the rescan after them is done, so it never
    /// sits next to a spinner.
    after_scan: Option<Vec<String>>,
    /// Ids of the items in the batch on the worker that have no outcome yet.
    in_flight: BTreeSet<String>,
    scan_fn: Scan,
    remove_fn: Remove,
    rx: Option<Receiver<Msg>>,
    run_rx: Option<Receiver<Msg>>,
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
            ticked: BTreeSet::new(),
            progress: Progress::default(),
            queue: VecDeque::new(),
            after_scan: None,
            in_flight: BTreeSet::new(),
            scan_fn: Arc::new(real_scan),
            remove_fn: Arc::new(real_remove),
            rx: None,
            run_rx: None,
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

    /// Adds `items` to the removals: they start now, or after the batch that is running.
    fn enqueue(&mut self, items: Vec<Item>) {
        let items: Vec<Item> = items.into_iter().filter(|i| !self.pending(&i.id)).collect();
        if items.is_empty() {
            return;
        }
        if !self.running {
            self.progress = Progress::default();
            self.log.clear();
        }
        for item in &items {
            self.ticked.remove(&item.id);
        }
        self.progress.total += items.len();
        self.queue.extend(items);
        self.running = true;
        self.pump();
    }

    /// Hands the waiting items to a worker, unless a batch is still running there.
    fn pump(&mut self) {
        if self.run_rx.is_some() || self.queue.is_empty() {
            return;
        }
        let batch: Vec<Item> = self.queue.drain(..).collect();
        self.in_flight = batch.iter().map(|i| i.id.clone()).collect();
        let (tx, rx) = channel();
        let remove = self.remove_fn.clone();
        std::thread::spawn(move || {
            remove(&batch, &mut |item, outcome| {
                let _ = tx.send(Msg::Ran { item: item.clone(), outcome });
            });
            let _ = tx.send(Msg::Finished);
        });
        self.run_rx = Some(rx);
    }

    /// Whether the item waits to be removed or is being removed.
    pub fn pending(&self, id: &str) -> bool {
        self.in_flight.contains(id) || self.queue.iter().any(|i| i.id == id)
    }

    /// Whether `space` can tick the item: one jazari can remove, not already on its way out.
    pub fn tickable(&self, item: &Item) -> bool {
        matches!(item.tier, Tier::A | Tier::B | Tier::C) && item.action != crate::clean::Action::None && !self.pending(&item.id)
    }

    /// The ticked items, in list order.
    fn ticked_items(&self) -> Vec<&Item> {
        self.items.iter().filter(|i| self.ticked.contains(&i.id)).collect()
    }

    /// "N ticked · X GB", while anything is ticked.
    pub fn ticked_line(&self) -> Option<String> {
        let items = self.ticked_items();
        let total: u64 = items.iter().map(|i| i.bytes).sum();
        (!items.is_empty()).then(|| format!("{} ticked · {}", items.len(), crate::clean::fmt_bytes(total)))
    }

    /// "removing 3 of 17 · 4.0 GB freed", while removals run.
    pub fn progress_line(&self) -> Option<String> {
        let p = &self.progress;
        self.running.then(|| format!("removing {} of {} · {} freed", (p.done + 1).min(p.total), p.total, crate::clean::fmt_bytes(p.freed)))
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
        self.tick_removals();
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
                    let ids: BTreeSet<&String> = self.items.iter().map(|i| &i.id).collect();
                    self.ticked.retain(|id| ids.contains(id));
                    self.selected = self.selected.min(self.items.len().saturating_sub(1));
                    self.scanning = false;
                    if let Some(summary) = self.after_scan.take() {
                        self.log = summary;
                    }
                }
                Msg::Map(map) => self.set_map(map),
                Msg::Judged(_) | Msg::Ran { .. } | Msg::Finished => {}
            }
        }
        self.rx = Some(rx);
    }

    /// Takes the outcomes of the removals. A removed row leaves the list at once; when the last
    /// batch ends, the summary goes to the log and the plan is measured again.
    fn tick_removals(&mut self) {
        let Some(rx) = self.run_rx.take() else { return };
        let mut finished = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Ran { item, outcome } => {
                    self.in_flight.remove(&item.id);
                    self.progress.done += 1;
                    let what = format!("{} ({})", item.what, crate::clean::fmt_bytes(item.bytes));
                    match outcome {
                        Outcome::Done { .. } => {
                            self.progress.removed += 1;
                            self.progress.freed += item.bytes;
                            self.drop_row(&item.id);
                        }
                        Outcome::Kept(why) => self.progress.kept.push(format!("{what}: {why}")),
                        Outcome::Failed(e) => self.progress.failed.push(format!("{what}: {e}")),
                    }
                }
                Msg::Finished => {
                    finished = true;
                    break;
                }
                _ => {}
            }
        }
        if !finished {
            self.run_rx = Some(rx);
            return;
        }
        self.in_flight.clear();
        if !self.queue.is_empty() {
            self.pump();
            return;
        }
        self.running = false;
        // The rescan below shows a spinner; the summary waits until it is done.
        self.after_scan = Some(self.summary_lines());
        self.log.clear();
        self.freed_30d = crate::clean::freed_last_30_days(crate::now());
        // A cleanup that removed something drops the kept walk, so this walks again.
        self.scan(false);
    }

    /// The final lines of a run: what was removed, then each item kept or failed, with the reason.
    pub fn summary_lines(&self) -> Vec<String> {
        let p = &self.progress;
        let plural = |n: usize| if n == 1 { "item" } else { "items" };
        let mut head = format!("removed {} {} ({} freed)", p.removed, plural(p.removed), crate::clean::fmt_bytes(p.freed));
        if !p.kept.is_empty() {
            head.push_str(&format!(" · kept {}", p.kept.len()));
        }
        if !p.failed.is_empty() {
            head.push_str(&format!(" · failed {}", p.failed.len()));
        }
        let mut lines = vec![head];
        lines.extend(p.kept.iter().map(|l| format!("kept {l}")));
        lines.extend(p.failed.iter().map(|l| format!("failed {l}")));
        lines
    }

    /// Takes a removed item out of the list and the ticks; the selection stays on the same row.
    fn drop_row(&mut self, id: &str) {
        self.ticked.remove(id);
        if let Some(i) = self.items.iter().position(|it| it.id == id) {
            self.items.remove(i);
            if i < self.selected {
                self.selected -= 1;
            }
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
        }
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
            ticked: BTreeSet::new(),
            progress: Progress::default(),
            queue: VecDeque::new(),
            after_scan: None,
            in_flight: BTreeSet::new(),
            scan_fn: Arc::new(|_, _| {}),
            remove_fn: Arc::new(|_, _| panic!("a test removed an item without a fake remover")),
            rx: None,
            run_rx: None,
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
            Confirm::One(id) => self.items.iter().find(|it| &it.id == id).map(|it| {
                let warn = if it.tier == Tier::C { " It holds data and can't be brought back." } else { "" };
                let claude = self.verdict(it).map(|v| format!(" Claude says {}: {}.", v.call, v.reason)).unwrap_or_default();
                format!("Remove {} ({})?{warn}{claude}", it.what, crate::clean::fmt_bytes(it.bytes))
            }),
            Confirm::TierA => {
                let total: u64 = self.tier_a().iter().map(|i| i.bytes).sum();
                Some(format!("Remove everything in tier A ({})?", crate::clean::fmt_bytes(total)))
            }
            Confirm::Ticked => Some(batch_question(&self.ticked_items())),
            Confirm::AskClaude => {
                let n = crate::clean_judge::candidates(&self.items).len();
                Some(format!("Ask Claude about {n} data-holding item(s)? This runs `claude -p`, which uses your Claude usage."))
            }
        }
    }

    /// The tier A items that are not already on their way out.
    fn tier_a(&self) -> Vec<Item> {
        self.items.iter().filter(|i| i.tier == Tier::A && !self.pending(&i.id)).cloned().collect()
    }

    /// What `F` frees: every tier A and tier B item that is not already on its way out.
    fn quick(&self) -> Vec<Item> {
        crate::clean::quick_set(&self.items).into_iter().filter(|i| !self.pending(&i.id)).cloned().collect()
    }

    /// `F`: frees tiers A and B at once, without a question. These are the items automatic
    /// cleanup removes on its own, so the batch starts right away and its first line says what
    /// goes.
    fn free_now(&mut self) {
        let items = self.quick();
        if items.is_empty() {
            self.log = vec!["nothing in tier A or B to free".into()];
            return;
        }
        let line = format!("freeing {}…", crate::clean::quick_line(&items.iter().collect::<Vec<_>>()));
        self.enqueue(items);
        self.log = vec![line];
    }

    /// Ticks or unticks every item of the selected item's group: all of them, unless all are
    /// ticked already.
    fn tick_group(&mut self) {
        let Some(tier) = self.items.get(self.selected).map(|i| i.tier) else { return };
        let ids: Vec<String> = self.items.iter().filter(|i| i.tier == tier && self.tickable(i)).map(|i| i.id.clone()).collect();
        if ids.is_empty() {
            self.log = vec!["jazari only reports this group, so it can't be ticked".into()];
        } else if ids.iter().all(|id| self.ticked.contains(id)) {
            ids.iter().for_each(|id| {
                self.ticked.remove(id);
            });
        } else {
            self.ticked.extend(ids);
        }
    }

    fn tick_selected(&mut self) {
        let Some(item) = self.items.get(self.selected) else { return };
        if !self.tickable(item) {
            let why = if self.pending(&item.id) { "it is waiting to be removed" } else { "jazari only reports it" };
            self.log = vec![format!("{} can't be ticked: {why}", item.what)];
        } else if !self.ticked.remove(&item.id) {
            self.ticked.insert(item.id.clone());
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
                _ if self.scanning => {}
                Confirm::One(id) => self.enqueue(self.items.iter().filter(|i| i.id == id).cloned().collect()),
                Confirm::TierA => self.enqueue(self.tier_a()),
                Confirm::Ticked => self.enqueue(self.ticked_items().into_iter().cloned().collect()),
            }
            return true;
        }
        match code {
            KeyCode::Esc if !self.ticked.is_empty() => self.ticked.clear(),
            KeyCode::Esc | KeyCode::Char('q' | 'D') | KeyCode::Left | KeyCode::Char('h') => return false,
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char(SPACE) => self.tick_selected(),
            KeyCode::Char('a') => self.tick_group(),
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
            KeyCode::Enter | KeyCode::Char('x') if !self.ticked.is_empty() => {
                if !self.scanning {
                    self.confirm = Some(Confirm::Ticked);
                }
            }
            KeyCode::Enter | KeyCode::Char('x') if self.info_selected() => self.guide_open = !self.guide_open,
            KeyCode::Char('y') if self.info_selected() => self.copy_how(),
            KeyCode::Enter | KeyCode::Char('x') if !self.scanning => match self.items.get(self.selected) {
                Some(item) if item.action == crate::clean::Action::None => self.log = vec![format!("{}: jazari only reports this ({})", item.what, item.note)],
                Some(item) if self.pending(&item.id) => self.log = vec![format!("{} is waiting to be removed", item.what)],
                Some(item) => self.confirm = Some(Confirm::One(item.id.clone())),
                None => {}
            },
            KeyCode::Char('A') if !self.scanning && !self.tier_a().is_empty() => self.confirm = Some(Confirm::TierA),
            KeyCode::Char('F') if !self.scanning => self.free_now(),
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
        let enter = match (self.ticked.is_empty(), self.info_selected(), self.guide_open) {
            (false, _, _) => "remove ticked",
            (true, true, false) => "how to free it",
            (true, true, true) => "hide how",
            _ => "remove",
        };
        let mut keys = vec![("↑↓", "select"), ("enter", enter), ("F", "free space now (A+B)"), ("space", "tick"), ("a", "tick group")];
        if self.info_selected() {
            keys.push(("y", "copy how"));
        }
        keys.extend([
            ("A", "all tier A"),
            ("o", if self.auto { "auto-clean: on" } else { "auto-clean: off" }),
            ("c", "ask Claude (uses usage)"),
            ("R", "rescan and map"),
            (if self.ticked.is_empty() { "q/esc" } else { "q" }, "back"),
        ]);
        if !self.ticked.is_empty() {
            keys.insert(keys.len() - 1, ("esc", "clear ticks"));
        }
        keys
    }
}

/// The question for removing several items: the count and size, per tier when there is more than
/// one, and a plain warning for the items that may hold data.
fn batch_question(items: &[&Item]) -> String {
    let fmt = crate::clean::fmt_bytes;
    let plural = |n: usize| if n == 1 { "item" } else { "items" };
    let total: u64 = items.iter().map(|i| i.bytes).sum();
    let tiers: Vec<(&str, usize, u64)> = [(Tier::A, "A"), (Tier::B, "B"), (Tier::C, "C")]
        .into_iter()
        .map(|(t, name)| {
            let of: Vec<&&Item> = items.iter().filter(|i| i.tier == t).collect();
            (name, of.len(), of.iter().map(|i| i.bytes).sum())
        })
        .filter(|(_, n, _)| *n > 0)
        .collect();
    let mut q = format!("Remove {} {} ({})", items.len(), plural(items.len()), fmt(total));
    if tiers.len() > 1 {
        let parts: Vec<String> = tiers.iter().map(|(name, n, b)| format!("{n} in {name} ({})", fmt(*b))).collect();
        q.push_str(&format!(": {}", parts.join(", ")));
    }
    q.push('?');
    if let Some((_, c, _)) = tiers.iter().find(|(name, _, _)| *name == "C") {
        q.push_str(&format!(" {c} may hold data and can't be brought back."));
    }
    q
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
        assert_eq!(v.confirm, Some(Confirm::One("a".into())));
        assert_eq!(v.question().unwrap(), "Remove a (1.0 GB)?");
        v.on_key(KeyCode::Char('n'));
        assert_eq!((v.confirm.clone(), v.running), (None, false), "any other key keeps it");
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, Some(Confirm::One("c".into())), "a backup asks first");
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
                procs: Box::new(Vec::new),
                build_quiet: std::time::Duration::ZERO,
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
        assert!(v.mapping_since.is_some(), "the walk is still running");
        assert!(!v.summary().unwrap().contains("home folder"), "no split until the map is in");
        v.on_key(KeyCode::Char('R'));
        assert!(!v.scanning, "a rescan waits for the walk");
        go.send(()).unwrap();
        while v.mapping_since.is_some() {
            v.tick();
            std::thread::yield_now();
        }
        assert_eq!(v.map.iter().map(|i| i.what.as_str()).collect::<Vec<_>>(), vec!["~/Big", "~/Small"], "largest first");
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
        assert_eq!(v.confirm, Some(Confirm::One("a".into())));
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

    /// Removes items only when the test says go, one go per item, and records the order. An id
    /// that starts with "keep" is kept and one that starts with "fail" fails.
    fn gated(v: &mut CleanView) -> (Sender<()>, Arc<std::sync::Mutex<Vec<String>>>) {
        let (go, wait) = channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s = seen.clone();
        v.remove_fn = Arc::new(move |items, done| {
            for item in items {
                let _ = wait.lock().unwrap().recv();
                s.lock().unwrap().push(item.id.clone());
                let outcome = if item.id.starts_with("keep") {
                    Outcome::Kept("in use".into())
                } else if item.id.starts_with("fail") {
                    Outcome::Failed("denied".into())
                } else {
                    Outcome::Done { freed: item.bytes }
                };
                done(item, outcome);
            }
        });
        (go, seen)
    }

    fn until(v: &mut CleanView, done: impl Fn(&CleanView) -> bool) {
        let start = Instant::now();
        while !done(v) {
            assert!(start.elapsed().as_secs() < 10, "timed out");
            v.tick();
            std::thread::yield_now();
        }
    }

    fn ids(v: &CleanView) -> Vec<&str> {
        v.items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn space_ticks_and_unticks_and_skips_report_only_rows() {
        let mut info = item("nvm:v18.0.0", Tier::Info);
        info.action = Action::None;
        let mut v = view(vec![item("a", Tier::A), item("b", Tier::B), info]);
        v.on_key(KeyCode::Char(' '));
        assert_eq!(v.ticked_line().as_deref(), Some("1 ticked · 1.0 GB"));
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Char(' '));
        assert_eq!(v.ticked_line().as_deref(), Some("2 ticked · 2.0 GB"));
        v.on_key(KeyCode::Char(' '));
        assert_eq!(v.ticked.iter().collect::<Vec<_>>(), vec!["a"], "space again unticks");
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Char(' '));
        assert_eq!(v.ticked.len(), 1, "a report-only row can't be ticked");
        assert!(v.log[0].contains("can't be ticked"), "{:?}", v.log);
        v.on_key(KeyCode::Char('a'));
        assert_eq!(v.ticked.len(), 1);
        assert!(v.log[0].contains("only reports this group"), "{:?}", v.log);
    }

    #[test]
    fn a_ticks_and_unticks_the_whole_group() {
        let mut v = view(vec![item("a", Tier::A), item("c1", Tier::C), item("c2", Tier::C), item("c3", Tier::C)]);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Char('a'));
        assert_eq!(v.ticked.iter().collect::<Vec<_>>(), vec!["c1", "c2", "c3"], "only the selected item's group");
        v.on_key(KeyCode::Char('a'));
        assert!(v.ticked.is_empty(), "a second a unticks the group");
        v.on_key(KeyCode::Char(' '));
        v.on_key(KeyCode::Char('a'));
        assert_eq!(v.ticked.len(), 3, "with some ticked, a ticks the rest");
    }

    #[test]
    fn ticked_items_are_removed_after_one_confirmation() {
        let backups: Vec<Item> = (0..17)
            .map(|n| {
                let mut i = item(&format!("src-{n:02}"), Tier::C);
                i.bytes = 1_300_000_000;
                i
            })
            .collect();
        let mut v = view(backups);
        v.on_key(KeyCode::Char('a'));
        assert_eq!(v.keys()[1], ("enter", "remove ticked"));
        v.on_key(KeyCode::Enter);
        assert_eq!(v.confirm, Some(Confirm::Ticked));
        assert_eq!(v.question().unwrap(), "Remove 17 items (22.1 GB)? 17 may hold data and can't be brought back.");
        assert_eq!(v.keys(), vec![("y", "remove"), ("any key", "keep")]);
        v.on_key(KeyCode::Char('n'));
        assert_eq!((v.confirm.clone(), v.running, v.ticked.len()), (None, false, 17), "any other key keeps the ticks");

        let mut v = view(vec![item("a", Tier::A), item("b", Tier::B), item("c", Tier::C)]);
        v.on_key(KeyCode::Char(' '));
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Char(' '));
        v.on_key(KeyCode::Char('x'));
        assert_eq!(v.question().unwrap(), "Remove 2 items (2.0 GB): 1 in A (1.0 GB), 1 in C (1.0 GB)? 1 may hold data and can't be brought back.");
        v.on_key(KeyCode::Char('n'));
        v.on_key(KeyCode::Char(' '));
        v.on_key(KeyCode::Enter);
        assert_eq!(v.question().unwrap(), "Remove 1 item (1.0 GB)?", "without tier C there is no warning");
    }

    #[test]
    fn keys_work_while_removing_and_a_second_batch_waits_for_the_first() {
        let mut v = view(vec![item("a1", Tier::A), item("a2", Tier::A), item("b1", Tier::B), item("b2", Tier::B)]);
        let (go, seen) = gated(&mut v);
        v.on_key(KeyCode::Char('a'));
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('y'));
        assert!(v.running && v.ticked.is_empty());
        assert_eq!(v.progress_line().as_deref(), Some("removing 1 of 2 · 0 MB freed"));
        v.on_key(KeyCode::Char(' '));
        assert!(v.ticked.is_empty() && v.log[0].contains("waiting to be removed"), "a row on its way out can't be ticked");
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Down);
        assert_eq!(v.selected, 2, "moving works while removing");
        v.on_key(KeyCode::Char(' '));
        assert_eq!(v.ticked_line().as_deref(), Some("1 ticked · 1.0 GB"), "ticking works while removing");
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('y'));
        assert_eq!(v.progress.total, 3, "the new batch is queued");
        go.send(()).unwrap();
        until(&mut v, |v| v.progress.done == 1);
        assert_eq!(v.progress_line().as_deref(), Some("removing 2 of 3 · 1.0 GB freed"));
        assert_eq!(ids(&v), vec!["a2", "b1", "b2"], "a removed row leaves the list at once");
        assert_eq!(v.selected, 1, "the selection stays on the same row");
        go.send(()).unwrap();
        go.send(()).unwrap();
        until(&mut v, |v| !v.running);
        assert_eq!(*seen.lock().unwrap(), vec!["a1", "a2", "b1"], "the second batch runs after the first");
        assert_eq!(ids(&v), vec!["b2"]);
        assert!(v.scanning, "the plan is measured again after the last batch");
        assert!(v.log.is_empty(), "no result next to the spinner while the plan is measured again");
        assert_eq!(v.after_scan, Some(vec!["removed 3 items (3.0 GB freed)".to_string()]));
    }

    #[test]
    fn the_summary_shows_once_the_rescan_is_done() {
        let mut v = view(vec![item("a", Tier::A), item("b", Tier::A)]);
        let (go, _) = gated(&mut v);
        (0..1).for_each(|_| go.send(()).unwrap());
        // The rescan after the removals sends back the plan without the removed item.
        let left = vec![item("b", Tier::A)];
        v.scan_fn = Arc::new(move |_, tx| {
            let _ = tx.send(Msg::Plan { items: left.clone(), used: None, map: Some(Vec::new()) });
        });
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('y'));
        until(&mut v, |v| !v.running && !v.scanning);
        assert_eq!(v.log, vec!["removed 1 item (1.0 GB freed)".to_string()], "the result shows alone, after the rescan");
        assert!(v.progress_line().is_none() && v.after_scan.is_none());
    }

    #[test]
    fn the_summary_says_what_was_kept_or_failed_and_why() {
        let mut v = view(vec![item("ok", Tier::B), item("keep", Tier::B), item("fail", Tier::B)]);
        let (go, _) = gated(&mut v);
        (0..3).for_each(|_| go.send(()).unwrap());
        v.on_key(KeyCode::Char('a'));
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('y'));
        until(&mut v, |v| !v.running);
        assert_eq!(
            v.after_scan.clone().unwrap(),
            vec!["removed 1 item (1.0 GB freed) · kept 1 · failed 1", "kept keep (1.0 GB): in use", "failed fail (1.0 GB): denied"]
        );
        assert_eq!(ids(&v), vec!["keep", "fail"], "kept and failed rows stay");
        assert!(v.ticked.is_empty(), "and are not ticked again, so nothing is retried");
    }

    #[test]
    fn f_frees_tiers_a_and_b_at_once_and_skips_waiting_items() {
        let mut info = item("info", Tier::Info);
        info.action = Action::None;
        let mut v = view(vec![item("a1", Tier::A), item("a2", Tier::A), item("b1", Tier::B), item("b2", Tier::B), item("c", Tier::C), info]);
        assert_eq!(v.keys()[2], ("F", "free space now (A+B)"), "among the first keys");
        let (go, seen) = gated(&mut v);
        // a2 is already on its way out.
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('y'));
        v.on_key(KeyCode::Char('F'));
        assert_eq!(v.confirm, None, "no question");
        assert_eq!(v.log, vec!["freeing 3.0 GB: 1 in A (1.0 GB, rebuilds itself), 2 in B (2.0 GB, slow to get back)…".to_string()]);
        assert_eq!(v.progress.total, 4, "a2 is not queued twice");
        assert!(v.progress_line().is_some());
        (0..4).for_each(|_| go.send(()).unwrap());
        until(&mut v, |v| !v.running);
        assert_eq!(*seen.lock().unwrap(), vec!["a2", "a1", "b1", "b2"]);
        assert_eq!(ids(&v), vec!["c", "info"], "tier C and report-only rows stay");
        assert_eq!(v.after_scan, Some(vec!["removed 4 items (4.0 GB freed)".to_string()]));
    }

    #[test]
    fn f_says_so_when_tiers_a_and_b_are_empty() {
        let mut v = view(vec![item("c", Tier::C)]);
        v.on_key(KeyCode::Char('F'));
        assert!(!v.running && v.confirm.is_none());
        assert_eq!(v.log, vec!["nothing in tier A or B to free".to_string()]);
        let mut v = view(vec![item("a", Tier::A)]);
        v.scanning = true;
        v.on_key(KeyCode::Char('F'));
        assert!(!v.running, "F waits while the plan is measured");
    }

    #[test]
    fn esc_clears_the_ticks_before_it_leaves() {
        let mut v = view(vec![item("a", Tier::A)]);
        v.on_key(KeyCode::Char(' '));
        assert!(v.keys().contains(&("esc", "clear ticks")));
        assert!(v.on_key(KeyCode::Esc), "the first esc clears the ticks");
        assert!(v.ticked.is_empty());
        assert!(!v.keys().contains(&("esc", "clear ticks")));
        assert!(!v.on_key(KeyCode::Esc), "the second esc leaves");
    }
}
