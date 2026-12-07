//! The keys of each dashboard view, one table per view. The footer shows the most useful keys of
//! the table (at most [`FOOTER_MAX`], by rank), and the Help window (`?`) lists the whole table in
//! its order, so the two never disagree. A table can depend on the selected row: a row that waits for an
//! answer puts `r` first.

use crate::app::App;
use crate::model::{Group, Session, Status};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The lines that `J`/`K` scroll in a view that is not typed into, and that Shift+↑/↓ scroll in a
/// view that is. Neither needs PgUp, PgDn, Home or End, which a laptop keyboard lacks.
pub const SCROLL_STEP: i32 = 3;

/// How far Shift+↑/↓ scroll while a text box has the focus, where `J` and `K` are letters. None for
/// any other key. Ctrl and Alt are left out: macOS takes Ctrl+↑/↓, and terminals often drop Alt.
pub fn shift_scroll(key: KeyEvent) -> Option<i32> {
    if !key.modifiers.contains(KeyModifiers::SHIFT) || key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
        return None;
    }
    match key.code {
        KeyCode::Up => Some(-SCROLL_STEP),
        KeyCode::Down => Some(SCROLL_STEP),
        _ => None,
    }
}

/// One row of a key table.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// The key or keys, as the user reads them: `r`, `s/S`, `↑↓`.
    pub keys: String,
    pub label: String,
    /// Lower comes first in the footer. [`LEAVE`] marks the key that leaves the view.
    pub rank: u8,
}

/// The most keys the footer shows; the rest are in the Help window (`?`).
pub const FOOTER_MAX: usize = 8;
/// The rank of the key that quits or goes back: the footer always shows it, last.
pub const LEAVE: u8 = u8::MAX;

impl Key {
    pub fn new(keys: impl Into<String>, label: impl Into<String>, rank: u8) -> Key {
        Key { keys: keys.into(), label: label.into(), rank }
    }
}

/// A table whose order is its rank: the first pair is the most useful. The last pair leaves the
/// view when it names `esc` or `q`.
pub fn ranked<K: Into<String>, L: Into<String>>(pairs: impl IntoIterator<Item = (K, L)>) -> Vec<Key> {
    let mut keys: Vec<Key> = pairs.into_iter().enumerate().map(|(i, (k, l))| Key::new(k, l, i.min(usize::from(LEAVE - 1)) as u8)).collect();
    if let Some(last) = keys.last_mut()
        && last.keys.split(['/', ' ']).any(|k| k == "esc" || k == "q")
    {
        last.rank = LEAVE;
    }
    keys
}

/// The footer's keys: the [`FOOTER_MAX`] best by rank, with the leaving key last, and whether the
/// table has more.
pub fn footer(keys: &[Key]) -> (Vec<&Key>, bool) {
    let mut sorted: Vec<&Key> = keys.iter().collect();
    sorted.sort_by_key(|k| k.rank);
    let leave = sorted.iter().position(|k| k.rank == LEAVE).map(|i| sorted.remove(i));
    let room = FOOTER_MAX - usize::from(leave.is_some());
    let more = sorted.len() > room;
    sorted.truncate(room);
    sorted.extend(leave);
    (sorted, more)
}

/// What the session list's table depends on.
#[derive(Default)]
pub struct ListState {
    /// Prompts that wait for an answer from the dashboard, in every session.
    pub waiting: usize,
    /// Build questions and approvals that wait.
    pub build: usize,
    /// The selected row is jazari's: a team or a worker.
    pub jazari: bool,
    /// The selected row has not ended.
    pub live: bool,
    /// `r` on the selected row answers something now.
    pub row_waits: bool,
    /// The selected row has a plan for after the usage reset, which `C` cancels.
    pub resume_plan: bool,
    pub show_ended: bool,
    pub pinned: bool,
    pub workers_folded: bool,
    pub alerts_on: bool,
    pub mouse_wheel: bool,
    pub sort: String,
    /// The prompt writer hidden while Claude works: its noun, and whether its draft is ready.
    pub hidden_writer: Option<(&'static str, bool)>,
    /// The share view hidden while Claude drafts: whether its line is ready.
    pub hidden_share: Option<bool>,
}

impl ListState {
    pub fn of(app: &App) -> ListState {
        let row = app.selected_session();
        ListState {
            waiting: app.answers.as_ref().map_or(0, |a| a.count()),
            build: app.build_watch.as_ref().map_or(0, |w| w.waiting),
            jazari: row.is_some_and(|s| Group::of(s) == Group::Jazari),
            live: row.is_some_and(|s| s.status != Status::Ended),
            row_waits: row.is_some_and(|s| row_waits(app, s)),
            resume_plan: row.is_some_and(|s| crate::after_reset::shown(s, crate::after_reset::resume_on()).is_some()),
            show_ended: app.show_ended,
            pinned: app.pin.is_some(),
            workers_folded: app.workers_folded,
            alerts_on: app.alerts_on,
            mouse_wheel: app.mouse_wheel,
            sort: app.sort.label().to_string(),
            hidden_writer: app.prompt_hidden.as_ref().map(|v| (v.kind().noun(), v.background() == crate::prompt_view::Background::Ready)),
            hidden_share: app.share_hidden.as_ref().map(|v| v.background() == crate::share_view::Background::Ready),
        }
    }
}

/// The session list. The selected row decides which keys come first: `r` for a row that waits for
/// an answer, `r` and `x` for a jazari team, `t` and `x` for a live session of the user's.
pub fn list(st: &ListState) -> Vec<Key> {
    let (r_label, r_rank) = match () {
        _ if st.row_waits => ("answer".to_string(), 0),
        _ if st.waiting > 0 => (format!("answer ({} waiting)", st.waiting), 1),
        _ if st.jazari => ("answer".to_string(), 2),
        _ => ("answer".to_string(), 40),
    };
    let build = if st.build > 0 { format!("build ({} question{})", st.build, if st.build == 1 { "" } else { "s" }) } else { "build".into() };
    vec![
        Key::new("↑↓", "select", 10),
        Key::new("enter", "details", 11),
        Key::new("r", r_label, r_rank),
        Key::new("t", "message", if st.live && !st.jazari { 12 } else { 44 }),
        Key::new("x", "stop", if st.jazari { 3 } else if st.live { 13 } else { 45 }),
        Key::new("X", "interrupt now", 46),
        Key::new("C", "cancel resume", if st.resume_plan { 0 } else { 47 }),
        Key::new("o", "last reply", 14),
        Key::new("y", "copy name+id", 20),
        Key::new("u", "usage", 15),
        Key::new("D", "disk cleanup", 16),
        Key::new(":", "ask jazari", 17),
        Key::new("B", build, if st.build > 0 { 1 } else { 21 }),
        Key::new(",", "settings", 22),
        // While a share is hidden, `p` opens it again; a ready line comes first.
        match st.hidden_share {
            Some(true) => Key::new("p", "share ready", 0),
            Some(false) => Key::new("p", "open share", 5),
            None => Key::new("p", "share", 23),
        },
        Key::new("P", if st.pinned { "unpin" } else { "pin on top" }, 24),
        Key::new("b", "board", 25),
        Key::new("c", "launch cmd", 26),
        // While a writer is hidden, `n` opens it again; a ready draft comes first.
        match st.hidden_writer {
            Some((noun, true)) => Key::new("n", format!("{noun} ready"), 0),
            Some((noun, false)) => Key::new("n", format!("open {noun}"), 4),
            None => Key::new("n", "new prompt", 27),
        },
        Key::new("a", if st.show_ended { "hide ended" } else { "show ended" }, 28),
        Key::new("w", if st.workers_folded { "show jazari" } else { "hide jazari" }, 29),
        Key::new("m", format!("alerts: {}", if st.alerts_on { "on" } else { "off" }), 30),
        Key::new("M", format!("mouse: {}", crate::settings_view::mouse_label(st.mouse_wheel)), 31),
        Key::new("s/S", format!("sort: {}", st.sort), 31),
        Key::new("g/G", "top/bottom", 32),
        Key::new("q", "quit", LEAVE),
    ]
}

/// Whether `r` on the row answers something now: a prompt waiting for jazari, or a team's or
/// worker's question or approval.
fn row_waits(app: &App, s: &Session) -> bool {
    if let Some(t) = s.team() {
        return t.waiting().is_some();
    }
    if s.worker().is_some() {
        return s.status.needs_user();
    }
    app.answers.as_ref().is_some_and(|a| !a.waiting(&s.id).is_empty())
}

/// Session details (`enter` on a session). `roles` is what `J/K` scroll; `team_run` adds `tab`.
pub fn history(roles: bool, team_run: bool, roles_focus: bool, filter: &str) -> Vec<Key> {
    let mut keys = vec![Key::new("↑↓", "scroll", 0), Key::new("J/K", if roles { "scroll roles" } else { "scroll details" }, 1)];
    if team_run {
        keys.push(Key::new("tab", if roles_focus { "J/K to details" } else { "J/K to roles" }, 2));
    }
    keys.extend([
        Key::new("f", format!("filter: {filter}"), 3),
        Key::new("o", "last reply", 4),
        Key::new("g/G", "top/bottom", 5),
        Key::new("y", "copy name+id", 6),
        Key::new("b", "board", 7),
        Key::new("q/esc", "back to the list", LEAVE),
    ]);
    keys
}

/// The shared board (`b`).
pub fn board() -> Vec<Key> {
    ranked([("↑↓", "scroll"), ("J/K", "scroll faster"), ("g/G", "top/bottom"), ("c", "launch command"), ("q/esc", "back")])
}

/// The usage history (`u`), or one session's runs in it (`drill`).
pub fn usage(drill: bool, period: &str) -> Vec<Key> {
    if drill {
        return ranked([("↑↓", "scroll"), ("J/K", "scroll faster"), ("g/G", "top/bottom"), ("q/esc", "back")]);
    }
    ranked([
        ("tab".to_string(), "pane".to_string()),
        ("↑↓".into(), "move".into()),
        ("enter".into(), "open session".into()),
        ("p/P".into(), format!("period: {period}")),
        ("r".into(), "resync".into()),
        ("q/esc".into(), "back".into()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pairs: &[(&str, u8)]) -> Vec<Key> {
        pairs.iter().map(|(k, r)| Key::new(*k, "x", *r)).collect()
    }

    #[test]
    fn the_footer_shows_the_best_ranked_keys_and_the_leaving_key_last() {
        let table = keys(&[("a", 5), ("q", LEAVE), ("b", 1), ("c", 9), ("d", 2), ("e", 3), ("f", 4), ("g", 6), ("h", 7), ("i", 8)]);
        let (shown, more) = footer(&table);
        let shown: Vec<&str> = shown.iter().map(|k| k.keys.as_str()).collect();
        assert_eq!(shown, ["b", "d", "e", "f", "a", "g", "h", "q"]);
        assert!(more);
        let (shown, more) = footer(&table[..4]);
        assert_eq!(shown.len(), 4);
        assert!(!more);
    }

    #[test]
    fn a_ranked_table_keeps_its_order_and_marks_the_way_out() {
        let t = ranked([("↑↓", "move"), ("enter", "open"), ("q/esc", "back")]);
        assert_eq!(t.iter().map(|k| k.rank).collect::<Vec<_>>(), [0, 1, LEAVE]);
        let t = ranked([("y", "remove"), ("any key", "keep")]);
        assert_eq!(t[1].rank, 1, "a confirmation has no way out of its own");
    }

    #[test]
    fn the_selected_row_puts_its_keys_first() {
        let first = |st: &ListState| footer(&list(st)).0.iter().take(2).map(|k| k.keys.clone()).collect::<Vec<_>>();
        assert_eq!(first(&ListState { row_waits: true, live: true, ..Default::default() }), ["r", "↑↓"]);
        assert_eq!(first(&ListState { jazari: true, live: true, ..Default::default() }), ["r", "x"]);
        assert_eq!(first(&ListState { live: true, ..Default::default() }), ["↑↓", "enter"]);
        let table = list(&ListState { live: true, ..Default::default() });
        let (shown, more) = footer(&table);
        assert_eq!(shown.len(), FOOTER_MAX);
        assert!(more && shown.last().is_some_and(|k| k.keys == "q"));
    }

    #[test]
    fn n_names_a_hidden_prompt_writer() {
        let n = |hidden| list(&ListState { hidden_writer: hidden, ..Default::default() }).into_iter().find(|k| k.keys == "n").map(|k| (k.label, k.rank)).unwrap();
        assert_eq!(n(None), ("new prompt".to_string(), 27));
        assert_eq!(n(Some(("prompt", false))), ("open prompt".to_string(), 4), "a hidden writer opens again");
        assert_eq!(n(Some(("skill", true))), ("skill ready".to_string(), 0), "a ready draft comes first");
    }

    #[test]
    fn p_names_a_hidden_share() {
        let p = |hidden| list(&ListState { hidden_share: hidden, ..Default::default() }).into_iter().find(|k| k.keys == "p").map(|k| (k.label, k.rank)).unwrap();
        assert_eq!(p(None), ("share".to_string(), 23));
        assert_eq!(p(Some(false)), ("open share".to_string(), 5), "a hidden share opens again");
        assert_eq!(p(Some(true)), ("share ready".to_string(), 0), "a ready line comes first");
    }

    #[test]
    fn c_comes_first_on_a_row_with_a_plan_for_after_the_usage_reset() {
        let c = |plan| list(&ListState { resume_plan: plan, live: true, ..Default::default() }).into_iter().find(|k| k.keys == "C").map(|k| k.rank).unwrap();
        assert_eq!(c(true), 0);
        assert!(c(false) > FOOTER_MAX as u8, "otherwise only the Help window lists it");
        let table = list(&ListState { resume_plan: true, live: true, ..Default::default() });
        assert_eq!(footer(&table).0[0].keys, "C", "the footer shows it first");
    }

    #[test]
    fn the_list_names_the_mouse_key_with_the_current_mode() {
        let label = |wheel| list(&ListState { mouse_wheel: wheel, ..Default::default() }).into_iter().find(|k| k.keys == "M").map(|k| k.label);
        assert_eq!(label(false).as_deref(), Some("mouse: select text"));
        assert_eq!(label(true).as_deref(), Some("mouse: scroll with the wheel"));
    }

    /// The chars a table names: `s/S` names `s` and `S`, `1-4` names 1 to 4, and `↑↓` names `j`
    /// and `k`, which move like the arrows.
    fn named(table: &[Key]) -> Vec<char> {
        let mut out = Vec::new();
        for k in table {
            for part in k.keys.split(['/', ' ']) {
                let chars: Vec<char> = part.chars().collect();
                match chars.as_slice() {
                    [c] => out.push(*c),
                    [a, '-', b] => out.extend(*a..=*b),
                    ['↑', '↓'] => out.extend(['j', 'k']),
                    _ => {}
                }
            }
        }
        out
    }

    /// The chars that the `match` arms of `src` handle, in arms whose line contains `scope`.
    fn handled(src: &str, scope: &str) -> Vec<char> {
        let mut out = Vec::new();
        for line in src.lines().filter(|l| l.contains(scope) && l.contains("=>")) {
            let mut rest = line.split("=>").next().unwrap_or("");
            while let Some(i) = rest.find("Char(") {
                rest = &rest[i + 5..];
                // `Char('x')`, `Char('x' | 'y')` or `Char(k @ ('x' | 'X'))`; a range is a digit key.
                let inner = &rest[..rest.find(')').unwrap_or(rest.len())];
                if !inner.contains("..=") {
                    out.extend(inner.split('\'').skip(1).step_by(2).filter_map(|c| c.chars().next()));
                }
            }
        }
        out
    }

    fn assert_named(view: &str, table: &[Key], handled: Vec<char>, hidden: &[char]) {
        let named = named(table);
        assert!(!handled.is_empty(), "{view}: no keys found in the source");
        for c in handled {
            assert!(named.contains(&c) || hidden.contains(&c), "{view}: `{c}` is handled but not in the key table");
        }
    }

    const APP: &str = include_str!("app.rs");

    #[test]
    fn every_key_the_main_views_handle_is_in_their_table() {
        // `h` and `l` move like the arrows, and space pages down: they stay out of the tables.
        assert_named("list", &list(&ListState::default()), handled(APP, "(View::List"), &['h', 'l']);
        assert_named("details", &history(false, true, false, "all"), handled(APP, "View::History"), &['h', 'l', ' ']);
        assert_named("board", &board(), handled(APP, "View::Board"), &['h', 'b', ' ']);
        let both: Vec<Key> = usage(true, "").into_iter().chain(usage(false, "")).collect();
        assert_named("usage", &both, handled(include_str!("usage.rs"), "KeyCode::Char"), &['h', 'l', ' ', 'u']);
        let clean = crate::clean_view::CleanView::for_tests(Vec::new());
        // `x` removes like enter, `r` rescans like `R`, and `D` and `h` go back like esc.
        assert_named("disk", &ranked(clean.keys()), handled(include_str!("clean_view.rs"), "KeyCode::Char"), &['x', 'r', 'D', 'h', 'y', 'Y']);
    }

    #[test]
    fn q_leaves_every_sub_view_and_only_the_list_quits() {
        assert!(APP.contains("(View::List, KeyCode::Char('q')) => return Action::Quit"));
        assert_eq!(APP.matches("Action::Quit").count(), 2, "the list's q, and the run loop that ends on it");
        assert!(!APP.contains("(View::List, KeyCode::Esc) => return Action::Quit"));
    }

    #[test]
    fn shift_with_the_arrows_scrolls_and_nothing_else_does() {
        let k = |code, m| KeyEvent::new(code, m);
        assert_eq!(shift_scroll(k(KeyCode::Down, KeyModifiers::SHIFT)), Some(SCROLL_STEP));
        assert_eq!(shift_scroll(k(KeyCode::Up, KeyModifiers::SHIFT)), Some(-SCROLL_STEP));
        assert_eq!(shift_scroll(k(KeyCode::Up, KeyModifiers::NONE)), None, "a plain arrow keeps its own job");
        assert_eq!(shift_scroll(k(KeyCode::Up, KeyModifiers::SHIFT | KeyModifiers::CONTROL)), None, "macOS takes Ctrl+arrows");
        assert_eq!(shift_scroll(k(KeyCode::Down, KeyModifiers::SHIFT | KeyModifiers::ALT)), None);
        assert_eq!(shift_scroll(k(KeyCode::Char('J'), KeyModifiers::SHIFT)), None, "J is a letter in a text box");
    }

    #[test]
    fn j_and_k_scroll_every_main_view_that_scrolls_and_the_tables_say_so() {
        for (view, scope, table) in [("board", "View::Board", board()), ("details", "View::History", history(false, false, false, "all"))] {
            let h = handled(APP, scope);
            assert!(h.contains(&'J') && h.contains(&'K') && h.contains(&'g') && h.contains(&'G'), "{view}: J/K and g/G are handled");
            let named = named(&table);
            assert!(named.contains(&'J') && named.contains(&'K') && named.contains(&'g') && named.contains(&'G'), "{view}: the table names them");
        }
        let drill = usage(true, "");
        assert!(named(&drill).contains(&'J') && handled(include_str!("usage.rs"), "KeyCode::Char").contains(&'J'));
    }
}
