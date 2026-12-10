//! Everything that waits for the user, as one list, oldest first: the user's sessions that wait
//! at a permission prompt, a question or a plan, and the questions and approvals of jazari's
//! workers. A task that only waits for other work is not in it.
//!
//! jazari watch shows the list as its inbox, and `tab` on an empty field goes to the next item:
//! it selects the item's row and docks its question over the field.

use super::App;
use crate::model::{Group, Status};
use crate::sidebar::{Entry, Row};

/// Where an item waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// A session of the user's, by id.
    Session(String),
    /// A worker's task, and the team row of its product, when the sidebar shows one.
    Task { id: i64, team: Option<String> },
}

/// One thing that waits for the user.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub target: Target,
    /// The session's name, or the product and the task: `shop #275`.
    pub place: String,
    /// `question`, `approval`, `plan` or `questions in a file`.
    pub kind: &'static str,
    /// When it started to wait, in seconds since the epoch.
    pub since: f64,
    /// The question in one line.
    pub line: String,
}

impl Item {
    /// The same item from one reading to the next, as the inbox keeps its selection.
    pub(crate) fn key(&self) -> String {
        target_key(&self.target)
    }
}

fn target_key(t: &Target) -> String {
    match t {
        Target::Session(id) => format!("session:{id}"),
        Target::Task { id, .. } => format!("task:{id}"),
    }
}

/// `text` on one line, its spaces and line breaks made single spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl App {
    /// What waits for the user, oldest first. A worker's task comes from the Build view's last
    /// reading; before that reading, from the team rows.
    pub(crate) fn inbox(&self) -> Vec<Item> {
        let visible = self.visible();
        let mut items: Vec<Item> = visible.iter().filter(|s| Group::of(s) == Group::You && s.status.needs_user()).map(|s| self.session_item(s)).collect();
        let team_of = |product: &str| visible.iter().find(|s| s.team().is_some_and(|t| t.product == product)).map(|s| s.id.clone());
        match self.build.as_ref().filter(|b| b.loaded) {
            Some(build) => {
                for t in build.snap.needs_you() {
                    use crate::jazari::asks::Kind;
                    let Some(w) = t.wait() else { continue };
                    let kind = match w.kind {
                        Kind::Question => "question",
                        Kind::Approval => "approval",
                        Kind::FounderFile => "questions in a file",
                        Kind::Dependency => continue,
                    };
                    let line = match w.q.file.as_deref() {
                        Some(file) if w.q.decision.trim().is_empty() => format!("Answer the questions in {file}"),
                        _ => one_line(&w.q.decision),
                    };
                    items.push(Item { target: Target::Task { id: t.id, team: team_of(&t.product) }, place: format!("{} #{}", t.product, t.id), kind, since: t.updated, line });
                }
            }
            None => {
                for s in &visible {
                    let Some((team, w)) = s.team().and_then(|t| Some((t, t.waiting()?))) else { continue };
                    let (kind, line) = match w.note.strip_prefix("waits for your approval:") {
                        Some(rest) => ("approval", one_line(rest)),
                        None => ("question", one_line(w.note.strip_prefix("asks:").unwrap_or(&w.note))),
                    };
                    items.push(Item { target: Target::Task { id: w.id, team: Some(s.id.clone()) }, place: format!("{} #{}", team.product, w.id), kind, since: s.status_since, line });
                }
            }
        }
        items.sort_by(|a, b| a.since.total_cmp(&b.since).then_with(|| a.place.cmp(&b.place)));
        items
    }

    /// A waiting session of the user's: its prompt from the answer server when there is one, else
    /// what its status and its last hook say.
    fn session_item(&self, s: &crate::model::Session) -> Item {
        let req = self.answers.as_ref().and_then(|a| a.waiting(&s.id).first().copied());
        let (kind, line, since) = match req {
            Some(r) if r.is_plan() => ("plan", if r.summary.trim().is_empty() { "Claude's plan waits for your approval".to_string() } else { one_line(&r.summary) }, r.opened),
            Some(r) if !r.questions.is_empty() => {
                let more = r.questions.len() - 1;
                let first = one_line(&r.questions[0].question);
                ("question", if more > 0 { format!("{first} (and {more} more)") } else { first }, r.opened)
            }
            Some(r) => ("approval", one_line(&format!("{}: {}", r.tool, r.summary)), r.opened),
            None => {
                let kind = if s.status == Status::Approve { "approval" } else { "question" };
                let line = if s.detail.trim().is_empty() { "It waits at its terminal".to_string() } else { one_line(&s.detail) };
                (kind, line, s.status_since)
            }
        };
        Item { target: Target::Session(s.id.clone()), place: s.name(), kind, since, line }
    }

    /// The item that the selected row or the docked box stands for, if it waits.
    fn current_item(&self) -> Option<String> {
        if let Some(v) = &self.answer_view {
            return Some(match v.task {
                Some(id) => format!("task:{id}"),
                None => format!("session:{}", v.session),
            });
        }
        if self.row != Row::Session {
            return None;
        }
        let s = self.selected_session()?;
        Some(match s.team() {
            Some(t) => format!("task:{}", t.waiting()?.id),
            None => format!("session:{}", s.id),
        })
    }

    /// The inbox's selected item: the one selected last, else the oldest.
    pub(crate) fn inbox_index(&self, items: &[Item]) -> usize {
        self.inbox_at.as_ref().and_then(|k| items.iter().position(|i| &i.key() == k)).unwrap_or(0)
    }

    /// `↑↓` in the inbox: the item above or below, stopping at either end. False when the
    /// selection is already at that end.
    pub(crate) fn inbox_move(&mut self, delta: isize) -> bool {
        let items = self.inbox();
        if items.is_empty() {
            return false;
        }
        let from = self.inbox_index(&items);
        let at = from.saturating_add_signed(delta).min(items.len() - 1);
        self.inbox_at = Some(items[at].key());
        at != from
    }

    /// `enter` in the inbox: goes to the selected item.
    pub(crate) fn open_inbox_item(&mut self) {
        let items = self.inbox();
        if let Some(item) = items.get(self.inbox_index(&items)) {
            self.go_to(item);
        }
    }

    /// `tab`: the next item that waits, after the one on screen, and the first after the last.
    /// In jazari watch's open inbox it is the selected item.
    pub(crate) fn next_waiting(&mut self) {
        let items = self.inbox();
        if items.is_empty() {
            self.info = Some("nothing waits for you ".into());
            return;
        }
        let at = if self.watch_chat() && self.inbox_open {
            self.inbox_index(&items)
        } else {
            self.current_item().and_then(|k| items.iter().position(|i| i.key() == k)).map_or(0, |i| (i + 1) % items.len())
        };
        self.go_to(&items[at]);
        self.info = Some(format!("{} of {} waiting: {} ({}) ", at + 1, items.len(), items[at].place, items[at].kind));
    }

    /// Selects the item's row and docks its question, also one that esc closed.
    fn go_to(&mut self, item: &Item) {
        self.inbox_at = Some(item.key());
        let dismissed = match &item.target {
            Target::Session(id) => id.clone(),
            Target::Task { id, .. } => format!("build-task-{id}"),
        };
        if self.answer_dismissed.as_ref().is_some_and(|(s, _)| *s == dismissed) {
            self.answer_dismissed = None;
        }
        match &item.target {
            Target::Session(id) => self.select_entry(Entry::Session(id.clone())),
            Target::Task { id, team } => {
                let entry = team.clone().map_or(Entry::Build, Entry::Session);
                self.select_entry_at(entry, Some(*id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Origin, Session, Team, TeamTask};
    use crate::sidebar::Row;
    use crate::{app::View, jazari::dashboard::TaskRow};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn session(id: &str, origin: Origin, status: Status, since: f64) -> Session {
        let mut s = Session::new(id, 1.0);
        s.origin = origin;
        s.status = status;
        s.cwd = format!("/p/{id}");
        s.status_since = since;
        s
    }

    fn task(id: i64, product: &str, question: Option<&str>, approval: Option<&str>, updated: f64) -> TaskRow {
        TaskRow {
            id,
            product: product.into(),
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
            updated,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        }
    }

    const PROVIDER: &str = "Which SMS provider?\n1. Twilio: reliable\n2. MessageBird: cheap\nRecommended: Twilio";

    fn build(tasks: Vec<TaskRow>) -> crate::build_view::BuildView {
        let snap = crate::jazari::dashboard::Snapshot { tasks, exists: true, ..Default::default() };
        let (b, _rx, tx) = crate::build_view::BuildView::for_tests(snap.clone(), true);
        drop(tx);
        b
    }

    fn app(list: &[Session], tasks: Vec<TaskRow>) -> App {
        let mut app = App::for_tests();
        for s in list {
            app.sessions.insert(s.id.clone(), s.clone());
        }
        if !tasks.is_empty() {
            app.build = Some(build(tasks));
        }
        app
    }

    fn tab(app: &mut App) {
        app.on_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    }

    fn named(app: &App) -> String {
        match app.row {
            Row::Watch => "watch".into(),
            Row::Build => format!("build:{:?}", app.answer_view.as_ref().and_then(|v| v.task)),
            Row::Session => format!("{}:{:?}", app.selected.clone().unwrap_or_default(), app.answer_view.as_ref().and_then(|v| v.task)),
        }
    }

    fn mixed() -> App {
        let now = crate::now();
        let team = Team { product: "shop".into(), blocked: vec![TeamTask { id: 9, role: "ops".into(), title: "deploy".into(), status: "blocked".into(), note: "waits for your approval: Deploy".into(), waits: true }], ..Default::default() };
        app(
            &[session("a", Origin::You, Status::Question, now - 60.0), session("b", Origin::You, Status::Approve, now - 600.0), session("c", Origin::You, Status::Idle, now), session("team-shop", Origin::Team(team), Status::Approve, now)],
            vec![task(7, "blog", Some(PROVIDER), None, now - 300.0), task(9, "shop", None, Some("Deploy v1\nwhy: the release is ready"), now - 30.0)],
        )
    }

    #[test]
    fn the_inbox_lists_sessions_and_worker_tasks_oldest_first() {
        let items = mixed().inbox();
        let got: Vec<(&str, &str, &str)> = items.iter().map(|i| (i.place.as_str(), i.kind, i.line.as_str())).collect();
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(got[0].1, "approval", "b waited longest: {got:?}");
        assert_eq!((got[1].0, got[1].1, got[1].2), ("blog #7", "question", "Which SMS provider?"));
        assert_eq!(got[2].1, "question", "a, a session's question");
        assert_eq!((got[3].0, got[3].1), ("shop #9", "approval"));
        assert_eq!(items[3].target, Target::Task { id: 9, team: Some("team-shop".into()) }, "the team row shows the task");
        assert_eq!(items[1].target, Target::Task { id: 7, team: None }, "no team row: jazari build shows it");
    }

    #[test]
    fn a_task_that_waits_for_other_work_is_not_in_the_inbox() {
        let dep = "I made no changes, because M1 tasks 3, 5 and 7 are not on main yet.";
        let app = app(&[], vec![task(4, "shop", Some(dep), None, 1.0)]);
        assert!(app.build.as_ref().unwrap().snap.tasks[0].wait().is_some_and(|w| !w.needs_founder()), "the text reads as a dependency");
        assert!(app.inbox().is_empty());
    }

    #[test]
    fn tab_goes_through_every_waiting_item_oldest_first_and_wraps() {
        let mut app = mixed();
        let mut seen = Vec::new();
        for _ in 0..5 {
            tab(&mut app);
            seen.push(named(&app));
        }
        assert_eq!(seen, ["b:None", "build:Some(7)", "a:None", "team-shop:Some(9)", "b:None"]);
        assert!(app.info.as_deref().is_some_and(|i| i.starts_with("1 of 4 waiting")), "{:?}", app.info);
    }

    #[test]
    fn tab_docks_a_task_again_after_esc_closed_it() {
        let mut app = app(&[], vec![task(7, "blog", Some(PROVIDER), None, 1.0)]);
        tab(&mut app);
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(7));
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.answer_view.is_none());
        app.dock_answer();
        assert!(app.answer_view.is_none(), "esc keeps it closed");
        tab(&mut app);
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(7), "tab opens it again");
    }

    #[test]
    fn tab_on_jazari_build_docks_the_next_task_not_the_oldest() {
        let now = crate::now();
        let mut app = app(&[], vec![task(7, "blog", Some(PROVIDER), None, now - 60.0), task(8, "blog", None, Some("Deploy"), now - 30.0)]);
        app.select_entry(Entry::Build);
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(7));
        tab(&mut app);
        assert_eq!((app.row, app.answer_view.as_ref().and_then(|v| v.task)), (Row::Build, Some(8)));
        tab(&mut app);
        assert_eq!(app.answer_view.as_ref().and_then(|v| v.task), Some(7), "and wraps");
    }

    #[test]
    fn tab_with_nothing_waiting_says_so_and_stays() {
        let mut app = app(&[session("c", Origin::You, Status::Idle, 1.0)], Vec::new());
        tab(&mut app);
        assert_eq!((app.row, app.view), (Row::Watch, View::List));
        assert_eq!(app.info.as_deref(), Some("nothing waits for you "));
    }

    #[test]
    fn the_inbox_arrows_select_and_enter_goes_to_the_selected_item() {
        let mut app = mixed();
        assert!(app.watch_chat());
        app.run_slash("/inbox");
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        // The sidebar has the focus first; ctrl+o gives the arrows to the inbox.
        app.on_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(!app.sidebar_focused());
        app.on_key(down);
        app.on_key(down);
        assert_eq!(app.row, Row::Watch, "↑↓ select in the inbox and stay on jazari watch");
        app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.inbox_index(&app.inbox()), 1);
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(named(&app), "build:Some(7)");
        // Back on jazari watch with the inbox open, tab goes to the selected item, like enter.
        app.select_entry(Entry::Watch);
        app.run_slash("/inbox");
        tab(&mut app);
        assert_eq!(named(&app), "build:Some(7)");
        // With the focus on the content, ↓ stays in the inbox at its last item. ctrl+o gives the
        // focus back to the sidebar, and ↓ goes to the next row.
        app.select_entry(Entry::Watch);
        app.run_slash("/inbox");
        app.inbox_at = None;
        for _ in 0..app.inbox().len() + 2 {
            app.on_key(down);
        }
        assert_eq!((app.row, app.inbox_index(&app.inbox())), (Row::Watch, app.inbox().len() - 1));
        app.on_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        app.on_key(down);
        assert_ne!(app.row, Row::Watch, "with the sidebar's focus, ↓ moves to the next row");
    }

    #[test]
    fn an_empty_inbox_leaves_the_arrows_to_the_rows() {
        let mut app = app(&[session("c", Origin::You, Status::Idle, 1.0)], Vec::new());
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!((app.row, app.selected.as_deref()), (Row::Session, Some("c")));
    }

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    fn request(session: &str, tool: &str, summary: &str, question: Option<&str>, opened: f64) -> crate::answer::Request {
        let questions = question
            .map(|q| crate::answer::Question { question: q.into(), options: vec!["SQLite".into(), "Postgres".into()], multi: false, header: String::new(), descriptions: Vec::new(), previews: Vec::new() })
            .into_iter()
            .collect();
        crate::answer::Request { session: session.into(), project: session.into(), tool: tool.into(), summary: summary.into(), detail: String::new(), questions, rule: None, opened, until: opened + 3600.0 }
    }

    /// Two sessions of the user's, one with a question and one with a permission prompt, and two
    /// worker tasks, one with a question and one with an approval.
    fn four_kinds() -> App {
        let now = crate::now();
        let mut q = session("q", Origin::You, Status::Question, now - 120.0);
        q.title = Some("fix login".into());
        let mut p = session("p", Origin::You, Status::Approve, now - 900.0);
        p.title = Some("clean build".into());
        let mut app = app(&[q, p], vec![task(7, "blog", Some(PROVIDER), None, now - 300.0), task(9, "shop", None, Some("deploy: v1 to production"), now - 30.0)]);
        let (mut server, _answers) = crate::answer::server::Server::for_tests(vec![
            request("q", "AskUserQuestion", "", Some("Which database should the tests use?"), now - 120.0),
            request("p", "Bash", "rm -rf target", None, now - 900.0),
        ]);
        server.poll(now);
        app.answers = Some(server);
        app
    }

    #[test]
    fn the_inbox_shows_each_kind_its_question_and_its_wait_at_both_sizes() {
        let mut app = four_kinds();
        app.run_slash("/inbox");
        let kinds: Vec<&str> = app.inbox().iter().map(|i| i.kind).collect();
        assert_eq!(kinds, ["approval", "question", "question", "approval"]);
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            for want in [
                "jazari watch · 4 wait for you",
                "› ! clean build",
                "Bash: rm -rf target",
                "waiting 15m",
                "? fix login",
                "Which database should the tests use?",
                "? blog #7",
                "Which SMS provider?",
                "! shop #9",
                "approval",
                "The team wants to deploy: v1 to production",
                "tab 4 waiting",
                " jazari · esc closes the inbox",
            ] {
                assert!(s.contains(want), "{w}x{h}: {want:?} missing:\n{s}");
            }
            assert!(s.contains("jazari watch") && s.contains("4! "), "{w}x{h}: the sidebar counts everything on jazari watch:\n{s}");
        }
    }

    #[test]
    fn a_plan_is_its_own_kind() {
        let now = crate::now();
        let mut app = app(&[session("p", Origin::You, Status::Approve, now - 10.0)], Vec::new());
        let (mut server, _answers) = crate::answer::server::Server::for_tests(vec![request("p", "ExitPlanMode", "Add a login page", None, now - 10.0)]);
        server.poll(now);
        app.answers = Some(server);
        let items = app.inbox();
        assert_eq!((items[0].kind, items[0].line.as_str()), ("plan", "Add a login page"));
    }

    #[test]
    fn the_empty_inbox_says_so_and_points_to_jazaris_chat() {
        let mut app = app(&[session("c", Origin::You, Status::Idle, 1.0)], Vec::new());
        app.run_slash("/inbox");
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            assert!(s.contains("Nothing waits for you.") && s.contains("Ask jazari about this machine"), "{w}x{h}:\n{s}");
            assert!(!s.contains("No session or worker needs") && !s.contains("type in the field below"), "no line repeats another: {w}x{h}:\n{s}");
            assert!(!s.contains("waiting"), "no tab hint when nothing waits:\n{s}");
        }
    }

    #[test]
    fn a_reply_from_jazari_shows_under_the_inbox() {
        let mut app = four_kinds();
        app.help.asked("how full is the disk?");
        app.help.replied("The disk is 61% full.");
        app.run_slash("/inbox");
        let s = screen(&app, 110, 33);
        assert!(s.contains("› ! clean build") && s.contains("The disk is 61% full."), "{s}");
        if std::env::var_os("JAZARI_PRINT_INBOX").is_some() {
            let mut two = four_kinds();
            two.sessions.remove("q");
            two.build = Some(build(vec![task(9, "shop", None, Some("deploy: v1 to production"), crate::now() - 30.0)]));
            eprintln!("{}", screen(&two, 110, 33));
        }
    }

    #[test]
    fn shift_tab_still_switches_the_build_views_pane() {
        let mut app = app(&[], vec![task(7, "blog", Some(PROVIDER), None, 1.0)]);
        app.select_entry(Entry::Build);
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.answer_view.is_none());
        app.run_slash("/dashboard");
        assert_eq!(app.build.as_ref().unwrap().focus, crate::build_view::Pane::Needs);
        app.on_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!((app.row, app.view), (Row::Build, View::Build), "shift+tab stays on jazari build");
        assert_eq!(app.build.as_ref().unwrap().focus, crate::build_view::Pane::Products);
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.build_chat(), "esc closes the dashboard, back to the chat");
    }

    #[test]
    fn jazari_watch_shows_only_the_chat_until_inbox_opens_it() {
        let mut app = four_kinds();
        app.help.asked("how full is the disk?");
        app.help.replied("The disk is 61% full.");
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            assert!(s.contains("jazari watch · 4 wait for you · /inbox") && s.contains("The disk is 61% full."), "{w}x{h}:\n{s}");
            assert!(!s.contains("Bash: rm -rf target") && !s.contains("Which SMS provider?"), "no inbox before /inbox: {w}x{h}:\n{s}");
        }
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        app.on_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.row, Row::Watch, "enter on the chat goes nowhere");
        app.run_slash("/inbox");
        assert!(screen(&app, 110, 33).contains("Bash: rm -rf target"));
        app.on_key(down);
        assert_eq!(app.inbox_index(&app.inbox()), 1, "the open inbox has the arrows");
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.inbox_open && app.watch_chat(), "esc closes the inbox");
    }

    #[test]
    fn jazari_build_shows_only_the_chat_until_dashboard_opens_it() {
        let mut app = app(&[], vec![task(7, "blog", Some(PROVIDER), None, 1.0)]);
        app.select_entry(Entry::Build);
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.build_chat() && app.bar_shown());
        app.help.asked("what is the blog team doing?");
        app.help.replied("It waits for your answer on #7.");
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            assert!(s.contains("jazari build") && s.contains("It waits for your answer on #7."), "{w}x{h}:\n{s}");
            assert!(!s.contains("sandbox work") && !s.contains("supervisor"), "no dashboard before /dashboard: {w}x{h}:\n{s}");
        }
        app.run_slash("/dashboard");
        assert!(!app.build_chat());
        let s = screen(&app, 182, 37);
        assert!(s.contains("Build · jazari's sandbox work"), "{s}");
    }
}
