//! The sidebar's side of the dashboard: which row is selected, the view that belongs to it, and
//! the keys that move between rows.
//!
//! Each row has one base view, and it shows only the row's conversation:
//! - jazari watch: jazari's chat;
//! - a session of the user's: the session screen;
//! - a team row of jazari's: the team's conversation, on the same screen;
//! - jazari build: jazari's chat, the same one as on jazari watch.
//!
//! Everything else opens with a `/` command as a panel over the conversation: `/inbox` on
//! jazari watch, `/dashboard` on jazari build, `/details` on a session or a team. `esc` goes back
//! to the conversation.

use super::{App, View};
use crate::model::{Group, Status};
use crate::sidebar::{self, Entry, Row};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
                Some(_) => View::Session,
                None => View::List,
            },
        }
    }

    /// Whether the selected row's own view shows, with no panel over it.
    pub(crate) fn at_base(&self) -> bool {
        self.view == self.base_view() && self.reply.is_none()
    }

    /// Whether jazari watch's own pane shows, with no panel over it: jazari's chat, and the inbox
    /// of what waits for the user over it while `/inbox` has it open.
    pub(crate) fn watch_chat(&self) -> bool {
        self.row == Row::Watch && self.view == View::List && self.reply.is_none() && !self.help.open
    }

    /// Whether jazari build's own pane shows jazari's chat: no dashboard (`/dashboard`)
    /// and no panel over it.
    pub(crate) fn build_chat(&self) -> bool {
        self.row == Row::Build && self.view == View::Build && !self.build_board && self.reply.is_none() && !self.help.open
    }

    /// Whether the selected row is a team row of jazari's: its text goes to jazari's build team,
    /// not to a Claude Code session.
    pub(crate) fn on_team_row(&self) -> bool {
        self.row == Row::Session && self.selected_session().is_some_and(|s| Group::of(s) == Group::Jazari)
    }

    /// Goes back to the selected row's own view.
    pub(crate) fn back_to_row(&mut self) {
        let view = self.base_view();
        // A panel over the conversation closes with it.
        self.inbox_open = false;
        self.build_board = false;
        if view == View::Build && self.build.is_none() {
            self.build = Some(crate::build_view::BuildView::open());
        }
        self.view = view;
    }

    /// Selects a sidebar line and shows its view.
    pub(crate) fn select_entry(&mut self, entry: Entry) {
        self.select_entry_at(entry, None);
    }

    /// Selects a sidebar line and shows its view, with the question of worker task `task` docked
    /// when the line shows that task: jazari build, or its product's team row.
    pub(crate) fn select_entry_at(&mut self, entry: Entry, task: Option<i64>) {
        self.dock_task = task;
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
        if self.view == View::Session || self.answer_view.as_ref().is_some_and(|v| v.task.is_some()) {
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

    /// Whether `↑↓` on an empty field move between the sidebar's rows: the sidebar shows, has
    /// the focus, and the row's own view is open, with no window over it.
    pub(crate) fn sidebar_focused(&self) -> bool {
        self.sidebar_focus && self.sidebar_open && self.sidebar_drawn.get() && self.at_base()
    }

    /// Selects the line `delta` lines away from the selected one.
    pub(crate) fn move_row(&mut self, delta: isize) {
        let entries = self.sidebar_entries();
        if let Some(next) = sidebar::step(&entries, &self.current_entry(), delta) {
            self.select_entry(next);
        }
    }

    /// The keys that work in every view: `ctrl+o` moves the focus between the sidebar and the
    /// content, `alt+↑↓` move between rows, `ctrl+b` hides or shows the sidebar, and
    /// `shift+↑↓` (or `pgup`/`pgdn`, which many laptops lack) scroll the conversation. True when
    /// the key was used.
    pub(crate) fn nav_key(&mut self, key: KeyEvent) -> bool {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL) && !alt;
        match key.code {
            KeyCode::Up if alt => self.move_row(-1),
            KeyCode::Down if alt => self.move_row(1),
            KeyCode::Char('b') if ctrl => self.sidebar_open = !self.sidebar_open,
            KeyCode::Char('o') if ctrl => {
                self.sidebar_focus = !self.sidebar_focus;
                self.info = Some(if self.sidebar_focus { "↑↓ select a row " } else { "↑↓ move in the content; ctrl+o goes back to the sidebar " }.into());
            }
            KeyCode::Up | KeyCode::Down if self.at_base() && crate::keys::shift_scroll(key).is_some() => {
                return self.scroll_conversation(crate::keys::shift_scroll(key).unwrap_or(0));
            }
            KeyCode::PageUp if self.at_base() => return self.scroll_conversation(-PAGE_STEP),
            KeyCode::PageDown if self.at_base() => return self.scroll_conversation(PAGE_STEP),
            _ => return false,
        }
        true
    }

    /// Scrolls the conversation of the selected row, when it has one that scrolls.
    pub(crate) fn scroll_conversation(&mut self, delta: i32) -> bool {
        if self.watch_chat() || self.build_chat() {
            self.help.scroll_by(delta);
            return true;
        }
        if self.view == View::Session && self.reply.is_none() {
            self.scroll_session(delta);
            return true;
        }
        // On jazari build, shift+↑↓ and pgup/pgdn scroll a task's open details.
        self.view == View::Build && self.build.as_mut().is_some_and(|b| b.scroll_details(delta))
    }

    /// Docks the selected session's waiting prompt over the input field, as Claude Code shows its
    /// questions, while its conversation is on screen. A prompt that the user closed with esc stays
    /// closed; `/answer` opens it again.
    pub(crate) fn dock_answer(&mut self) {
        self.dock_worker();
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

    /// Docks the question or approval of a worker's task over the input field: the task that `tab`
    /// or the inbox went to, else on a team row its waiting task, and on jazari build the oldest
    /// waiting task. The answer goes through the Build
    /// view's own write, so the presence check and "Already answered in Telegram" apply. The box
    /// closes when the task no longer waits, and esc closes it until the task asks again.
    pub(crate) fn dock_worker(&mut self) {
        if let Some(id) = self.answer_view.as_ref().and_then(|v| v.task) {
            if self.build.as_ref().is_some_and(|b| b.loaded && !b.snap.needs_you().iter().any(|t| t.id == id)) {
                self.answer_view = None;
            }
            return;
        }
        if self.answer_view.is_some() || !self.at_base() || self.help.open || !self.bar.is_empty() {
            return;
        }
        // A team row docks its waiting task, or the task of its product that `tab` went to.
        let (team_task, product) = match self.row {
            Row::Watch => return,
            Row::Build => (None, None),
            Row::Session => match self.selected_session().and_then(|s| s.team()) {
                Some(t) if t.waiting().is_some() || self.dock_task.is_some() => (t.waiting().map(|w| w.id), Some(t.product.clone())),
                _ => return,
            },
        };
        // A team row reads the question through a Build view of its own. Tests never open one.
        if self.build.is_none() && !cfg!(test) {
            self.build = Some(crate::build_view::BuildView::open());
        }
        let Some(build) = self.build.as_ref().filter(|b| !b.owns_keys()) else { return };
        let waiting = build.snap.needs_you();
        let wanted = self.dock_task.and_then(|id| waiting.iter().find(|t| t.id == id && product.as_ref().is_none_or(|p| *p == t.product)));
        let task = wanted.or_else(|| match (team_task, &product) {
            (Some(id), _) => waiting.iter().find(|t| t.id == id),
            (None, None) => waiting.first(),
            (None, Some(_)) => None,
        });
        let Some(t) = task else { return };
        if self.answer_dismissed.as_ref().is_some_and(|(s, at)| *s == format!("build-task-{}", t.id) && *at == t.updated) {
            return;
        }
        let view = crate::answer_view::AnswerView::for_task(t, waiting.len(), build.checks);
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
        self.watch_chat() || self.build_chat() || (self.row == Row::Session && self.view == View::Session && self.reply.is_none())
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
        let names: Vec<String> = self
            .visible()
            .into_iter()
            .filter(|s| Group::of(s) == Group::You && s.status.needs_user())
            .map(|s| format!("{} ({})", s.name(), if s.status == Status::Approve { "approval" } else { "question" }))
            .collect();
        // A team row whose task waits is named with that task; jazari build counts the rest.
        let teams: Vec<String> = self
            .visible()
            .into_iter()
            .filter_map(|s| s.team())
            .filter_map(|t| t.waiting().map(|w| format!("{} #{} ({})", t.product, w.id, if w.note.starts_with("waits for your approval") { "approval" } else { "question" })))
            .collect();
        // The Build view's reading, when it has one, is the one that the inbox lists.
        let tasks = match self.build.as_ref().filter(|b| b.loaded) {
            Some(b) => b.snap.needs_you().len(),
            None => self.build_watch.as_ref().map_or(0, |w| w.waiting),
        };
        let build = tasks.saturating_sub(teams.len());
        let count = teams.len();
        let names = names.into_iter().chain(teams).collect();
        crate::attention::Waiting { names, build, teams: count }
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
        app.select_entry(Entry::Watch);
        assert!(app.nav_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT)), "shift+↑ scrolls jazari watch's chat, with no pgup key");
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

    fn build_with(tasks: Vec<crate::jazari::dashboard::TaskRow>, checks: bool) -> (crate::build_view::BuildView, std::sync::mpsc::Receiver<crate::jazari::dashboard::Action>) {
        let snap = crate::jazari::dashboard::Snapshot { tasks, exists: true, ..Default::default() };
        let (mut b, rx, tx) = crate::build_view::BuildView::for_tests(snap.clone(), checks);
        tx.send(crate::build_view::Msg::Snapshot(Ok(snap))).unwrap();
        b.tick();
        (b, rx)
    }

    fn task(id: i64, question: Option<&str>, approval: Option<&str>) -> crate::jazari::dashboard::TaskRow {
        crate::jazari::dashboard::TaskRow {
            id,
            product: "shop".into(),
            role: "engineer".into(),
            title: format!("task {id}"),
            status: "blocked".into(),
            summary: String::new(),
            brief: String::new(),
            branch: None,
            question: question.map(str::to_string),
            approval: approval.map(str::to_string),
            answered_by: None,
            answered: None,
            updated: 1.0,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        }
    }

    const PROVIDER: &str = "Which SMS provider?\n1. Twilio: reliable\n2. MessageBird: cheap\nRecommended: Twilio";

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    fn press(app: &mut App, code: KeyCode) {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn jazari_build_docks_the_oldest_waiting_question_and_a_number_answers_it_through_the_build_view() {
        let mut app = app_with(&[]);
        let (b, rx) = build_with(vec![task(9, None, Some("Deploy")), task(7, Some(PROVIDER), None)], true);
        app.build = Some(b);
        app.select_entry(Entry::Build);
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(7), "the oldest task first");
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            assert!(s.contains("shop #7 asks · 2 waiting") && s.contains("1. Twilio (Recommended)") && s.contains("3. Type something"), "{w}x{h}:\n{s}");
        }
        press(&mut app, KeyCode::Char('2'));
        let sent: Vec<_> = rx.try_iter().collect();
        assert_eq!(sent, vec![crate::jazari::dashboard::Action::Pick { task: 7, label: "MessageBird".into() }]);
        assert!(app.answer_view.is_none());
        app.dock_answer();
        assert!(app.answer_view.is_none(), "the answered question does not dock again before the store reloads");
    }

    #[test]
    fn esc_closes_a_workers_box_until_answer_opens_it_again() {
        let mut app = app_with(&[]);
        app.build = Some(build_with(vec![task(7, Some(PROVIDER), None)], true).0);
        app.select_entry(Entry::Build);
        press(&mut app, KeyCode::Esc);
        assert!(app.answer_view.is_none());
        app.dock_answer();
        assert!(app.answer_view.is_none(), "esc keeps it closed");
        app.answer_key();
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(7));
    }

    #[test]
    fn a_team_row_docks_its_own_waiting_task_and_the_header_names_it() {
        use crate::model::{Team, TeamTask};
        let waiting = TeamTask { id: 9, role: "ops".into(), title: "deploy".into(), status: "blocked".into(), note: "waits for your approval: Deploy".into(), waits: true };
        let team = Team { product: "shop".into(), blocked: vec![waiting], ..Default::default() };
        let mut app = app_with(&[session("team-shop", Origin::Team(team), Status::Approve)]);
        let (b, rx) = build_with(vec![task(7, Some(PROVIDER), None), task(9, None, Some("Deploy"))], false);
        app.build = Some(b);
        app.select_entry(Entry::Session("team-shop".into()));
        assert_eq!(app.view, View::Session, "a team row shows its conversation");
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(9), "the team's own task, not the oldest");
        assert!(app.waiting().names.contains(&"shop #9 (approval)".to_string()), "{:?}", app.waiting().names);
        let s = screen(&app, 110, 33);
        assert!(s.contains("shop #9 asks for your approval") && !s.contains("1. Approve"), "no presence check here, so only deny:\n{s}");
        press(&mut app, KeyCode::Char('1'));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![crate::jazari::dashboard::Action::Deny { task: 9 }]);
        app.answer_dismissed = None;
        app.dock_answer();
        assert!(app.answer_view.is_some());
        app.select_entry(Entry::Watch);
        assert!(app.answer_view.is_none(), "the box belongs to its row");
    }

    #[test]
    fn a_team_row_shows_only_its_conversation_which_scrolls_and_details_open_with_a_command() {
        use crate::model::{Event, EventKind, Team};
        let mut s = session("team-shop", Origin::Team(Team { product: "shop".into(), ..Default::default() }), Status::Idle);
        let reply: String = (1..=80).map(|n| format!("line {n} of the report\n")).collect();
        s.stats.timeline = vec![
            Event { at: Some("2026-12-10T10:00:00Z".into()), kind: EventKind::Prompt("Product: shop Task #1".into()), tokens: Default::default() },
            Event { at: Some("2026-12-10T10:01:00Z".into()), kind: EventKind::Response(reply), tokens: Default::default() },
        ];
        let mut app = app_with(&[s]);
        app.select_entry(Entry::Session("team-shop".into()));
        assert_eq!(app.view, View::Session);
        for (w, h) in [(182, 37), (110, 33)] {
            let screen = screen(&app, w, h);
            assert!(screen.contains("Conversation") && screen.contains("line 80 of the report"), "{w}x{h}:\n{screen}");
            assert!(!screen.contains(" Roles ") && !screen.contains(" History ") && !screen.contains(" Details "), "only the conversation: {w}x{h}:\n{screen}");
        }
        // The content has the focus: ↑ scrolls the conversation up.
        if app.sidebar_focused() {
            app.on_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        }
        press(&mut app, KeyCode::Up);
        assert_eq!(app.row, Row::Session, "↑ stays on the team row");
        assert!(app.session_scroll.is_some(), "↑ scrolls the conversation");
        let before = app.session_scroll.unwrap();
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.session_scroll, Some(before - 10), "pgup scrolls a page up");
        app.run_slash("/details");
        assert_eq!(app.view, View::History);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view, View::Session, "esc goes back to the conversation");
    }
}
