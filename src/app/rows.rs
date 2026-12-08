//! The sidebar's side of the dashboard: which row is selected, the view that belongs to it, and
//! the keys and clicks that move between rows.
//!
//! Each row has one base view, its conversation:
//! - jazari watch: jazari's chat;
//! - a session of the user's: the session screen;
//! - a team row of jazari's: the team's details;
//! - jazari build: the Build view.
//!
//! Every other view opens as a panel over the base view, and `esc` goes back to the base view.

use super::{App, View};
use crate::model::{Group, Status};
use crate::sidebar::{self, Entry, Row};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The rows that the mouse wheel and `pgup`/`pgdn` move a conversation by.
const WHEEL_STEP: i32 = 3;
const PAGE_STEP: i32 = 10;

impl App {
    /// The sidebar's lines, in order.
    pub(crate) fn sidebar_entries(&self) -> Vec<Entry> {
        sidebar::entries(&self.visible())
    }

    /// The selected sidebar line.
    pub(crate) fn current_entry(&self) -> Entry {
        let id = self.selected_session().map(|s| s.id.clone());
        sidebar::current(self.row, id.as_deref())
    }

    /// The view that belongs to the selected row.
    pub(crate) fn base_view(&self) -> View {
        match self.row {
            Row::Watch => View::List,
            Row::Build => View::Build,
            Row::Session => match self.selected_session() {
                Some(s) if Group::of(s) == Group::Jazari => View::History,
                Some(_) => View::Session,
                None => View::List,
            },
        }
    }

    /// Whether the selected row's own view shows, with no panel over it.
    pub(crate) fn at_base(&self) -> bool {
        self.view == self.base_view() && self.reply.is_none()
    }

    /// Whether jazari's chat fills the right pane: jazari watch with no panel over it.
    pub(crate) fn watch_chat(&self) -> bool {
        self.row == Row::Watch && self.view == View::List && self.reply.is_none() && !self.help.open
    }

    /// Goes back to the selected row's own view.
    pub(crate) fn back_to_row(&mut self) {
        let view = self.base_view();
        if view == View::Build && self.build.is_none() {
            self.build = Some(crate::build_view::BuildView::open());
        }
        self.view = view;
    }

    /// Selects a sidebar line and shows its view.
    pub(crate) fn select_entry(&mut self, entry: Entry) {
        match entry {
            Entry::Watch => self.row = Row::Watch,
            Entry::Build => self.row = Row::Build,
            Entry::Session(id) => {
                self.row = Row::Session;
                self.selected = Some(id);
            }
        }
        self.reply = None;
        // A docked question belongs to the row that was selected.
        if self.view == View::Session {
            self.answer_view = None;
        }
        self.help.open = false;
        self.session_scroll = None;
        self.history_scroll = 0;
        self.detail_scroll = 0;
        self.roles_scroll = 0;
        self.roles_focus = false;
        self.back_to_row();
        self.dock_answer();
    }

    /// Selects the line `delta` lines away from the selected one.
    pub(crate) fn move_row(&mut self, delta: isize) {
        let entries = self.sidebar_entries();
        if let Some(next) = sidebar::step(&entries, &self.current_entry(), delta) {
            self.select_entry(next);
        }
    }

    /// The keys that work in every view: `alt+↑↓` move between rows, `ctrl+b` hides or shows the
    /// sidebar, and `pgup`/`pgdn` scroll the conversation. True when the key was used.
    pub(crate) fn nav_key(&mut self, key: KeyEvent) -> bool {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL) && !alt;
        match key.code {
            KeyCode::Up if alt => self.move_row(-1),
            KeyCode::Down if alt => self.move_row(1),
            KeyCode::Char('b') if ctrl => self.sidebar_open = !self.sidebar_open,
            KeyCode::PageUp if self.at_base() => return self.scroll_conversation(-PAGE_STEP),
            KeyCode::PageDown if self.at_base() => return self.scroll_conversation(PAGE_STEP),
            _ => return false,
        }
        true
    }

    /// Scrolls the conversation of the selected row, when it has one that scrolls.
    pub(crate) fn scroll_conversation(&mut self, delta: i32) -> bool {
        if self.watch_chat() {
            self.help.scroll_by(delta);
            return true;
        }
        if self.view == View::Session && self.reply.is_none() {
            self.scroll_session(delta);
            return true;
        }
        false
    }

    /// The wheel over the conversation scrolls it. True when it did.
    pub(crate) fn wheel_conversation(&mut self, down: bool) -> bool {
        self.at_base() && self.scroll_conversation(if down { WHEEL_STEP } else { -WHEEL_STEP })
    }

    /// A click of the left mouse button: on a sidebar line, it selects that line.
    pub(crate) fn on_click(&mut self, column: u16, row: u16) {
        let area = self.sidebar_area.get();
        if area.width == 0 || column < area.x || column >= area.x + area.width {
            return;
        }
        let hit = self.sidebar_hits.borrow().iter().find(|(y, _)| *y == row).map(|(_, e)| e.clone());
        if let Some(entry) = hit {
            self.select_entry(entry);
        }
    }

    /// Docks the selected session's waiting prompt over the input field, as Claude Code shows its
    /// questions, while its conversation is on screen. A prompt that the user closed with esc stays
    /// closed; `/answer` opens it again.
    pub(crate) fn dock_answer(&mut self) {
        if self.row != Row::Session || self.view != View::Session || self.answer_view.is_some() || self.reply.is_some() || !self.bar.is_empty() {
            return;
        }
        let Some(req) = self.waiting_prompt() else { return };
        if self.answer_dismissed.as_ref().is_some_and(|(s, at)| *s == req.session && *at == req.opened) {
            return;
        }
        let Some(s) = self.selected_session() else { return };
        let waiting = self.answers.as_ref().map_or(1, |a| a.waiting(&s.id).len());
        let view = crate::answer_view::AnswerView::open(&s.id, s.project(), req.clone(), waiting, crate::presence::available());
        self.answer_view = Some(view);
    }

    /// Records the exchanges with jazari that the last key started on a session's row, so that
    /// they show in that session's conversation and not in a box under it.
    pub(crate) fn keep_session_turns(&mut self, before: usize) {
        if self.row != Row::Session || self.help.turns.len() <= before {
            return;
        }
        let Some(id) = self.selected_session().map(|s| s.id.clone()) else { return };
        let at = crate::cards::now_iso();
        let list = self.session_turns.entry(id).or_default();
        list.extend((before..self.help.turns.len()).map(|i| (at.clone(), i)));
    }

    /// Whether the right pane's conversation already shows the exchanges with jazari, so that the
    /// box under it stays hidden: jazari watch's chat, or a session's conversation.
    pub(crate) fn conversation_shows_chat(&self) -> bool {
        self.watch_chat() || (self.row == Row::Session && self.view == View::Session && self.reply.is_none())
    }

    /// The selected session's cards: the `/` command cards and its exchanges with jazari, by time.
    /// The newest exchange shows the choices that wait in the field, or the step jazari is on.
    pub(crate) fn session_cards(&self, id: &str) -> Vec<crate::cards::Card> {
        let mut out: Vec<crate::cards::Card> = self.cards.get(id).cloned().unwrap_or_default();
        let newest = self.help.turns.len().checked_sub(1);
        for (at, i) in self.session_turns.get(id).into_iter().flatten() {
            let Some(t) = self.help.turns.get(*i) else { continue };
            let mut lines: Vec<String> = match &t.answer {
                Some(a) => a.lines().map(str::to_string).collect(),
                None => vec![self.bar.step.clone().unwrap_or_else(|| "reading your request…".into())],
            };
            if Some(*i) == newest && !self.bar.choices.is_empty() {
                let choices: Vec<String> = self.bar.choices.iter().enumerate().map(|(n, (label, _))| format!("{} {label}", n + 1)).collect();
                lines.push(format!("{}   (type the number)", choices.join("   ")));
            }
            let title = if t.question.is_empty() { "jazari".to_string() } else { format!("› {}", t.question) };
            out.push(crate::cards::Card { at: at.clone(), title, lines });
        }
        out.sort_by(|a, b| a.at.cmp(&b.at));
        out
    }

    /// Writes the terminal codes for a change of what waits: the background tint and the window
    /// title. `write` sends them to the terminal; tests give their own.
    pub(crate) fn update_signals(&mut self, write: &mut dyn FnMut(&str)) {
        let count = self.waiting().count();
        self.signals.update(count, self.attention, crate::attention::in_tmux(), write);
    }

    /// What waits for the user now: each of the user's sessions with a permission prompt, a
    /// question or a plan, and the questions and approvals of jazari's workers.
    pub(crate) fn waiting(&self) -> crate::attention::Waiting {
        let names = self
            .visible()
            .into_iter()
            .filter(|s| Group::of(s) == Group::You && s.status.needs_user())
            .map(|s| format!("{} ({})", s.name(), if s.status == Status::Approve { "approval" } else { "question" }))
            .collect();
        let build = self.build_watch.as_ref().map_or(0, |w| w.waiting);
        crate::attention::Waiting { names, build }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Origin, Session};

    fn session(id: &str, origin: Origin, status: Status) -> Session {
        let mut s = Session::new(id, 1.0);
        s.origin = origin;
        s.status = status;
        s.cwd = format!("/p/{id}");
        s.status_since = crate::now();
        s
    }

    fn app_with(list: &[Session]) -> App {
        let mut app = App::for_tests();
        for s in list {
            app.sessions.insert(s.id.clone(), s.clone());
        }
        app
    }

    #[test]
    fn arrows_walk_from_jazari_watch_through_the_sessions_and_the_rows_open_their_view() {
        let mut app = app_with(&[session("a", Origin::You, Status::Idle)]);
        assert_eq!(app.row, Row::Watch);
        app.move_row(1);
        assert_eq!((app.row, app.selected.as_deref(), app.view), (Row::Session, Some("a"), View::Session));
        app.move_row(-1);
        assert_eq!((app.row, app.view), (Row::Watch, View::List));
        assert!(app.watch_chat(), "jazari watch shows jazari's chat");
    }

    #[test]
    fn esc_from_a_panel_goes_back_to_the_rows_own_view() {
        let mut app = app_with(&[session("a", Origin::You, Status::Idle)]);
        app.move_row(1);
        app.view = View::History;
        assert!(!app.at_base());
        app.back_to_row();
        assert_eq!(app.view, View::Session);
    }

    #[test]
    fn alt_arrows_and_ctrl_b_work_in_every_view() {
        let mut app = app_with(&[session("a", Origin::You, Status::Idle)]);
        app.view = View::Usage;
        assert!(app.nav_key(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT)));
        assert_eq!((app.row, app.view), (Row::Session, View::Session));
        assert!(app.nav_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)));
        assert!(!app.sidebar_open);
        assert!(!app.nav_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)), "a plain arrow is for the field");
    }

    #[test]
    fn a_click_on_a_sidebar_line_selects_it() {
        let mut app = app_with(&[session("a", Origin::You, Status::Idle)]);
        app.sidebar_area.set(ratatui::layout::Rect::new(0, 1, 30, 20));
        *app.sidebar_hits.borrow_mut() = vec![(2, Entry::Watch), (4, Entry::Session("a".into()))];
        app.on_click(5, 4);
        assert_eq!((app.row, app.selected.as_deref()), (Row::Session, Some("a")));
        app.on_click(50, 2);
        assert_eq!(app.row, Row::Session, "a click outside the sidebar changes nothing");
    }

    #[test]
    fn a_request_names_a_session_only_on_that_sessions_row() {
        let mut app = app_with(&[session("a", Origin::You, Status::Idle)]);
        app.move_row(1);
        assert_eq!(app.request_place().session.as_deref(), Some("a"), "a session's own row: this is the session");
        app.move_row(-1);
        assert_eq!(app.row, Row::Watch);
        assert_eq!(app.selected.as_deref(), Some("a"), "the last session stays selected");
        assert_eq!(app.request_place().session, None, "jazari watch reads every session");
    }

    #[test]
    fn an_exchange_with_jazari_on_a_session_row_shows_in_that_sessions_conversation() {
        let mut app = app_with(&[session("a", Origin::You, Status::Idle)]);
        app.move_row(1);
        let before = app.help.turns.len();
        app.help.asked("restart the services");
        app.help.replied("Restart jazari's background services?");
        app.bar.choices = vec![("Run it".into(), "yes".into()), ("No".into(), "no".into())];
        app.keep_session_turns(before);
        let cards = app.session_cards("a");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].title, "› restart the services");
        assert!(cards[0].lines.iter().any(|l| l.starts_with("1 Run it   2 No")), "{:?}", cards[0].lines);
        assert!(app.conversation_shows_chat(), "the box under the conversation stays hidden");
        app.move_row(-1);
        let before = app.help.turns.len();
        app.help.asked("usage");
        app.keep_session_turns(before);
        assert_eq!(app.session_cards("a").len(), 1, "jazari watch's exchanges stay in its own chat");
    }

    #[test]
    fn only_the_users_waiting_sessions_are_named() {
        let app = app_with(&[session("a", Origin::You, Status::Question), session("b", Origin::You, Status::Active), session("c", Origin::You, Status::Approve)]);
        let mut names = app.waiting().names;
        names.sort();
        assert_eq!(names.len(), 2);
        assert!(names[0].ends_with("(question)") && names[1].ends_with("(approval)"), "{names:?}");
    }
}
