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
    /// The selected row is jazari's: a team or a worker.
    pub jazari: bool,
    /// The selected row has not ended.
    pub live: bool,
    /// `r` on the selected row answers something now.
    pub row_waits: bool,
}

impl ListState {
    pub fn of(app: &App) -> ListState {
        let row = app.selected_session();
        ListState {
            waiting: app.answers.as_ref().map_or(0, |a| a.count()),
            jazari: row.is_some_and(|s| Group::of(s) == Group::Jazari),
            live: row.is_some_and(|s| s.status != Status::Ended),
            row_waits: row.is_some_and(|s| row_waits(app, s)),
        }
    }
}

/// The session list: the input field's keys in typing focus, then the single keys of window
/// focus (after esc on an empty field). Every other action is a request typed into the field,
/// such as "usage" or "sort by tokens". A row that waits for an answer puts `r` first.
pub fn list(st: &ListState) -> Vec<Key> {
    let (r_label, r_rank) = match () {
        _ if st.row_waits => ("answer".to_string(), 0),
        _ if st.waiting > 0 => (format!("answer ({} waiting)", st.waiting), 2),
        _ if st.jazari => ("answer".to_string(), 3),
        _ => ("answer".to_string(), 40),
    };
    vec![
        Key::new("enter", "send the request", 1),
        Key::new("↑↓", "select", 4),
        Key::new("enter on empty", "open the session", 5),
        Key::new("→ on empty", "details", 6),
        Key::new("ctrl+o", "last reply", 7),
        Key::new("ctrl+y", "copy name+id", 8),
        Key::new("ctrl+x", "stop (asks first)", if st.live { 9 } else { 45 }),
        Key::new("ctrl+p/n", "earlier requests", 30),
        Key::new("ctrl+u/w", "clear, delete a word", 31),
        Key::new("esc on empty", "single keys", 32),
        Key::new("j/k g/G", "move, top/bottom (single keys)", 33),
        Key::new("l i", "open, details (single keys)", 34),
        Key::new("o y x X", "reply, copy, stop, interrupt (single keys)", 35),
        Key::new("r", r_label, r_rank),
        Key::new("t", "message (single keys)", 36),
        Key::new(":", "type again (single keys)", 37),
        Key::new("q", "quit (single keys)", LEAVE),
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

/// A session's screen in window focus (esc on an empty field).
pub fn session() -> Vec<Key> {
    ranked([
        ("↑↓ j/k", "scroll"),
        ("J/K g/G", "scroll faster, top/bottom"),
        ("i →", "details"),
        ("r", "answer"),
        ("o", "last reply"),
        ("y", "copy name+id"),
        ("x X", "stop, interrupt"),
        (":", "type"),
        ("q/esc", "back to the list"),
    ])
}

/// Session details (→ on a session). `roles` is what `J/K` scroll; `team_run` adds `tab`.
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
        assert_eq!(first(&ListState { row_waits: true, live: true, ..Default::default() }), ["r", "enter"]);
        assert_eq!(first(&ListState { jazari: true, live: true, ..Default::default() }), ["enter", "r"]);
        assert_eq!(first(&ListState { live: true, ..Default::default() }), ["enter", "↑↓"]);
        let table = list(&ListState { live: true, ..Default::default() });
        let (shown, more) = footer(&table);
        assert_eq!(shown.len(), FOOTER_MAX);
        assert!(more && shown.last().is_some_and(|k| k.keys == "q"));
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
        // The list's single keys are the input field's; the Ctrl letters are named with ctrl+.
        assert_named("list", &list(&ListState::default()), handled(include_str!("input_bar.rs"), "KeyCode::Char"), &['h', 'p', 'n', 'u', 'w', 'v', '@']);
        assert_named("details", &history(false, true, false, "all"), handled(APP, "View::History"), &['h', 'l', ' ']);
        assert_named("session", &session(), handled(APP, "View::Session"), &['h']);
        assert_named("board", &board(), handled(APP, "View::Board"), &['h', 'b', ' ']);
        let both: Vec<Key> = usage(true, "").into_iter().chain(usage(false, "")).collect();
        assert_named("usage", &both, handled(include_str!("usage.rs"), "KeyCode::Char"), &['h', 'l', ' ', 'u']);
        let clean = crate::clean_view::CleanView::for_tests(Vec::new());
        // `x` removes like enter, `r` rescans like `R`, and `D` and `h` go back like esc.
        assert_named("disk", &ranked(clean.keys()), handled(include_str!("clean_view.rs"), "KeyCode::Char"), &['x', 'r', 'D', 'h', 'y', 'Y']);
    }

    #[test]
    fn q_leaves_every_sub_view_and_only_the_list_quits() {
        // Only the run loop ends on a quit; the list's `q` in window focus asks for it.
        assert_eq!(APP.matches("Action::Quit").count(), 1);
        let bar = include_str!("input_bar.rs");
        assert!(bar.contains("KeyCode::Char('q') => Key::Quit"));
        assert!(!bar.contains("KeyCode::Esc => Key::Quit"));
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
