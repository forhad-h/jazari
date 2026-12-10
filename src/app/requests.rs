//! The dashboard's side of the input field: the keys that the field passes on, requests sent to
//! the request layer and the chat engine, the founder's answers to the chat's numbered asks, and
//! the actions that only a dashboard window can run.
//!
//! A text goes, in order:
//! 1. to the chat's open numbered asks ("1 yes 2 no"), read by code (`control::memory`);
//! 2. to the request layer's steps with no model call (`request::quick`);
//! 3. on a thread, to the small sorting call or the chat engine (`request::slow_to`). The
//!    engine's steps and its answer come back as turns through the channel that `refresh()` reads.

use super::{Action, App, Control, View, workers};
use crate::control::{self, memory, sessions};
use crate::input_bar::Key;
use crate::model::{Group, SortKey, Status};
use crate::request::{self, Args, From, Place, Request, Turn, gate};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    /// Whether the input field is on the screen: every window shows it, except while a window's
    /// own text box or question has the keys. Then only that box takes text.
    pub(crate) fn bar_shown(&self) -> bool {
        if self.window_line {
            return true;
        }
        let own_box = self.compose.is_some()
            || self.control.is_some()
            || self.answer_view.is_some()
            || self.prompt_view.is_some()
            || self.share.is_some()
            || self.rules_picker.is_some()
            || self.reply.is_some()
            // A window over the conversation that is a list keeps its own keys: ↑↓, space, enter,
            // its letters, and esc to go back.
            || matches!(self.view, View::Usage | View::Clean | View::Settings | View::Board)
            || (self.view == View::History && !self.at_base())
            || (self.view == View::Build && !self.build_chat() && self.build.as_ref().is_some_and(|b| b.owns_keys()))
            || (self.view == View::Settings && self.settings.as_ref().is_some_and(|s| s.popup_open()));
        !own_box
    }

    /// The dim text in the empty field: where the text goes on the selected row.
    pub(crate) fn bar_placeholder(&self) -> String {
        if self.window_line {
            return "a command for this window".into();
        }
        match self.row {
            crate::sidebar::Row::Session => match self.selected_session() {
                Some(s) => match s.team() {
                    Some(t) => format!("message the {} team · / for commands", t.product),
                    None => format!("message {} · / for commands", s.name()),
                },
                None => "ask jazari · / for commands".into(),
            },
            crate::sidebar::Row::Build => "tell the build team · / for commands".into(),
            crate::sidebar::Row::Watch => "ask jazari · / for commands".into(),
        }
    }

    /// The request layer's name of the open window.
    fn request_view(&self) -> request::View {
        match self.view {
            View::List => request::View::List,
            View::Session => request::View::Session,
            View::History => request::View::Details,
            View::Usage => request::View::Usage,
            View::Board => request::View::Board,
            View::Clean => request::View::Disk,
            View::Build => request::View::Build,
            View::Settings => request::View::Settings,
        }
    }

    /// Where a request is made: the window, and the session, product and task selected in it.
    pub(crate) fn request_place(&self) -> Place {
        let (product, task) = match (&self.view, &self.build) {
            (View::Build, Some(b)) if !self.build_chat() => (b.selected_product(), b.selected_task()),
            _ => (None, None),
        };
        // "this" is a session only on a session's own row. On jazari watch and jazari build the
        // request names no session, so jazari's chat reads every session.
        let on_session = self.row == crate::sidebar::Row::Session && matches!(self.view, View::List | View::Session | View::History);
        let session = on_session.then(|| self.selected_session().map(|s| s.id.clone())).flatten();
        Place { view: Some(self.request_view()), session, product, task }
    }

    /// The place for a request: the sessions in the list, and jazari's products and the real
    /// model once `run()` has turned requests on. Tests stay offline.
    fn request_env(&self) -> request::cli::Local {
        let mut env = request::cli::Local::new(request::cli::known(&self.sessions));
        env.state = self.requests.clone();
        env.place = self.place().to_string();
        env.history = self.help.exchanges();
        env.offline = !self.requests_online;
        // The chat on jazari build names no product: the dashboard's selection is hidden.
        if let (View::Build, Some(b)) = (&self.view, &self.build)
            && !self.build_chat()
        {
            env.machine = std::sync::Arc::new(crate::jazari::commands::Machine { current: b.selected_product() });
        }
        env
    }

    /// Sends a request. Steps 1 to 4 run here; the model step runs on a thread, and its turn
    /// comes back through a channel read in `refresh()`.
    pub(crate) fn send_request(&mut self, text: &str) {
        self.send_request_with(text, Vec::new());
    }

    /// An action from a single key: it asks y/n before it runs (`request::by_key`).
    pub(crate) fn key_action(&mut self, action: &str, args: Args, text: &str) {
        self.help.asked(text);
        self.bar.strip = true;
        let req = Request { text: text.to_string(), from: From::Dashboard, place: self.request_place(), images: Vec::new() };
        let env = self.request_env();
        let t = request::by_key(action, args, &req, &env);
        self.take_turn(t);
    }

    /// An action from a typed `/` command. A small change that is easy to undo, such as `/pin`,
    /// runs at once, as the same words typed in full do. A command that starts, answers or stops
    /// work still asks y/n, because the `/` menu can pick it from a few typed letters.
    pub(crate) fn typed_action(&mut self, action: &str, args: Args, text: &str) {
        use crate::request::registry::{self, Risk};
        if !registry::find(action).is_some_and(|a| matches!(a.risk, Risk::Read | Risk::Change)) {
            return self.key_action(action, args, text);
        }
        self.help.asked(text);
        self.bar.strip = true;
        let req = Request { text: text.to_string(), from: From::Dashboard, place: self.request_place(), images: Vec::new() };
        let env = self.request_env();
        let t = request::direct(action, args, &req, &env);
        self.take_turn(t);
    }

    /// Text with pasted images. On a session's screen, it is a message to the session, unless it
    /// starts with `:`. Elsewhere, and after `:`, it goes to the model with its images, in the
    /// conversation with jazari.
    pub(crate) fn send_images(&mut self, text: &str, images: Vec<(usize, std::path::PathBuf)>) {
        if self.view == View::Session && !self.on_team_row() && !text.starts_with(':') {
            let Some(s) = self.selected_session() else { return self.send_request_with(text, images) };
            if s.status == Status::Ended {
                self.help.asked(text);
                self.take_turn(Turn::Refused { why: "That session has ended, so it can't get the images.".into() });
                return;
            }
            let id = s.id.clone();
            let shown: Vec<(usize, String)> = images.iter().map(|(n, p)| (*n, p.to_string_lossy().into_owned())).collect();
            let args = Args::from([("session".to_string(), id), ("text".to_string(), text.to_string()), ("images".to_string(), serde_json::to_string(&shown).unwrap_or_default())]);
            self.help.asked(text);
            self.bar.strip = true;
            let req = Request { text: text.to_string(), from: From::Dashboard, place: self.request_place(), images: Vec::new() };
            let env = self.request_env();
            let t = request::direct("session.message", args, &req, &env);
            self.take_turn(t);
            return;
        }
        let text = text.strip_prefix(':').unwrap_or(text).trim().to_string();
        self.send_request_with(&text, images);
    }

    fn send_request_with(&mut self, text: &str, images: Vec<(usize, std::path::PathBuf)>) {
        self.help.asked(text);
        self.bar.strip = true;
        if images.is_empty() && self.answer_asks(text) {
            return;
        }
        let req = Request { text: text.to_string(), from: From::Dashboard, place: self.request_place(), images };
        let env = self.request_env();
        match request::quick(&req, &env) {
            Turn::Model => {
                self.bar.thinking = Some(std::time::Instant::now());
                self.help.thinking = self.bar.thinking;
                let tx = self.turn_tx.clone();
                // The chat engine needs jazari's store and the model, so tests stay offline.
                let rows = self.requests_online.then(|| self.session_rows());
                std::thread::spawn(move || {
                    let turn = match rows {
                        Some(rows) => {
                            let engine = || engine_turn(&req, &env, rows.clone(), tx.clone());
                            request::slow_to(&req, &env, Some(&engine))
                        }
                        None => request::slow(&req, &env),
                    };
                    let _ = tx.send(turn);
                });
            }
            turn => {
                self.take_turn(turn);
            }
        }
    }

    /// The sessions of the list, as the chat engine reads them.
    pub(crate) fn session_rows(&self) -> Vec<sessions::Row> {
        let mut rows: Vec<sessions::Row> = self.sessions.values().map(|s| sessions::Row::of(s, self.compact_window)).collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        rows
    }

    /// The founder's answer to the chat's numbered asks, such as "1 yes 2 no". Code reads it with
    /// no model call. False: the text is not such an answer, so it goes on as a request.
    fn answer_asks(&mut self, text: &str) -> bool {
        if !self.requests_online {
            return false;
        }
        let store = match crate::jazari::open() {
            Ok(s) => s,
            Err(_) => return false,
        };
        match memory::decide(&store, text, &From::Dashboard, crate::now()) {
            Ok(memory::Answered::Not) => false,
            Ok(memory::Answered::Say(why)) => {
                self.take_turn(Turn::answer(why));
                true
            }
            Ok(memory::Answered::Decided(ds)) => {
                for d in ds {
                    self.run_decision(d);
                }
                true
            }
            Err(e) => {
                self.take_turn(Turn::Refused { why: format!("Couldn't read the open questions: {e:#}") });
                true
            }
        }
    }

    /// Runs the founder's yes or no to one numbered ask.
    fn run_decision(&mut self, d: memory::Decision) {
        let action = d.ask.action.clone();
        if action == sessions::REQUEST {
            // A yes asks for Touch ID or the password, which blocks, so it runs on a thread.
            let (tx, now) = (self.turn_tx.clone(), crate::now());
            std::thread::spawn(move || {
                let turn = match crate::jazari::open() {
                    Ok(store) => {
                        let machine = crate::jazari::commands::Machine::default();
                        let mut run = |m: &crate::jazari::ledger::Message| crate::jazari::commands::execute_cli(crate::jazari::commands::parse(&m.text, &crate::jazari::commands::Ops::context(&machine)), &machine, false);
                        match sessions::answer_request(&store, &crate::instruct::Env::real(), &d, &From::Dashboard, now, &mut run) {
                            Ok(Ok(text)) => Turn::Done { text, choices: Vec::new() },
                            Ok(Err(why)) => Turn::Refused { why },
                            Err(e) => Turn::Refused { why: format!("Couldn't settle the request: {e:#}") },
                        }
                    }
                    Err(e) => Turn::Refused { why: format!("Couldn't open jazari's data: {e:#}") },
                };
                let _ = tx.send(turn);
            });
            return;
        }
        if action.starts_with("session.") {
            return self.run_card(d);
        }
        if action == memory::RULE_ADD {
            let rule = d.ask.args.get("text").cloned().unwrap_or_default();
            self.take_turn(Turn::answer(if d.yes { format!("Added the standing rule: {rule}") } else { "OK. No rule was added.".to_string() }));
            return;
        }
        match d.ask.held.clone() {
            Some(key) => self.confirm_request(key, d.yes),
            // A diagnosis opens its asks with nothing held: the yes holds the action now.
            None if !d.yes => {
                self.take_turn(Turn::answer("OK. Nothing was done."));
            }
            None => match crate::control::diagnose::hold_at_yes(&d.ask, &From::Dashboard, &self.request_env()) {
                Ok(key) => self.confirm_request(key, true),
                Err(why) => {
                    self.take_turn(Turn::Refused { why });
                }
            },
        }
    }

    /// Runs the founder's yes or no to a session card. One y sends to each session of the card
    /// with its own ticket. A text that needs Touch ID asks for it on a thread first.
    fn run_card(&mut self, d: memory::Decision) {
        let rows = self.session_rows();
        let card = match sessions::Card::from_ask(&d.ask, &rows) {
            Ok(c) => c,
            Err(why) => {
                self.take_turn(Turn::Refused { why });
                return;
            }
        };
        if !d.yes {
            self.take_turn(Turn::answer("OK. Nothing was sent."));
            return;
        }
        let factor = request::Env::factor(&self.request_env());
        match card.rule(&From::Dashboard, factor) {
            gate::Ruling::Refuse(why) => {
                self.take_turn(Turn::Refused { why });
            }
            gate::Ruling::Confirm { ask: gate::Ask::Presence, .. } => {
                let (tx, online) = (self.turn_tx.clone(), self.requests_online);
                let reason = card.question();
                self.bar.thinking = Some(std::time::Instant::now());
                std::thread::spawn(move || {
                    let proof = if online && crate::presence::available() { gate::Proof::Presence(crate::presence::confirm(&reason)) } else { gate::Proof::NoPresence };
                    let sent = sessions::answer_card(&d, &rows, &From::Dashboard, factor, proof, &mut |action, args, ticket| {
                        let _ = tx.send(Turn::Window { action: window_action(action), args: args.clone(), ticket: Some(ticket) });
                        String::new()
                    });
                    if let Err(why) = sent {
                        let _ = tx.send(Turn::Refused { why });
                    }
                });
            }
            gate::Ruling::Confirm { ask: gate::Ask::Code, .. } => {
                self.take_turn(Turn::Refused { why: "This text needs Touch ID, and this computer can't ask for it. Send it from the session's screen instead.".into() });
            }
            _ => {
                let mut sends: Vec<(&'static str, Args, gate::Ticket)> = Vec::new();
                let sent = sessions::answer_card(&d, &rows, &From::Dashboard, factor, gate::Proof::Tapped, &mut |action, args, ticket| {
                    sends.push((window_action(action), args.clone(), ticket));
                    String::new()
                });
                if let Err(why) = sent {
                    self.take_turn(Turn::Refused { why });
                }
                for (action, args, ticket) in sends {
                    self.run_window(action, &args, Some(ticket));
                }
            }
        }
    }

    /// A turn of the request layer: a reply in the strip, a confirmation in the field, or an
    /// action that this window runs.
    pub(super) fn take_turn(&mut self, turn: Turn) -> Action {
        if !matches!(turn, Turn::Step(_)) {
            self.bar.thinking = None;
            self.help.thinking = None;
            self.bar.step = None;
        }
        match turn {
            Turn::Answer { text, choices } | Turn::Done { text, choices } | Turn::Ask { question: text, choices } => {
                self.help.replied(&text);
                self.bar.replied(choices);
            }
            Turn::Refused { why } => {
                self.help.replied(&why);
                self.bar.replied(Vec::new());
            }
            Turn::Confirm { what, same_as, ask, tap, key } => {
                let how = match ask {
                    gate::Ask::Presence => "  It asks for Touch ID or your password.",
                    gate::Ask::Code => "  Type your authenticator code.",
                    _ => "",
                };
                self.help.replied(&format!("{what}?{how}\nSame as: {same_as}"));
                if !tap && ask == gate::Ask::Presence {
                    self.bar.replied(Vec::new());
                    self.confirm_request(key, true);
                } else {
                    self.bar.confirm(key, ask);
                }
            }
            Turn::Window { action, args, ticket } => return self.run_window(action, &args, ticket),
            Turn::Step(line) => {
                // The engine still works: the strip shows its step until the answer comes.
                self.bar.thinking = Some(self.bar.thinking.unwrap_or_else(std::time::Instant::now));
                self.help.thinking = self.bar.thinking;
                self.bar.step = Some(line);
            }
            Turn::Model => {}
        }
        Action::None
    }

    /// The founder's answer to a waiting confirmation. Touch ID blocks, so it runs on a thread.
    pub(crate) fn confirm_request(&mut self, key: String, yes: bool) {
        let env = self.request_env();
        if !yes {
            let t = request::decline(&key, &env);
            self.take_turn(t);
            return;
        }
        let pending = request::Env::take(&env, &key);
        let Some(pending) = pending else {
            self.take_turn(Turn::answer("That choice is too old or was already used. Ask again."));
            return;
        };
        let ask = request::asks(&pending, &env);
        if ask == gate::Ask::Presence {
            let reason = request::reason(&pending, &env);
            let tx = self.turn_tx.clone();
            let online = self.requests_online;
            self.bar.thinking = Some(std::time::Instant::now());
            std::thread::spawn(move || {
                let proof = match () {
                    _ if !online => gate::Proof::NoPresence,
                    _ if !crate::presence::available() => gate::Proof::NoPresence,
                    _ => gate::Proof::Presence(crate::presence::confirm(&reason)),
                };
                let _ = tx.send(request::confirm_pending(pending, proof, &env));
            });
            return;
        }
        let t = request::confirm_pending(pending, gate::Proof::Tapped, &env);
        self.take_turn(t);
    }

    /// The authenticator code for a waiting confirmation.
    pub(crate) fn confirm_code(&mut self, key: String, code: String) {
        let env = self.request_env();
        let t = request::confirm(&key, gate::Proof::Code(code), &env);
        self.take_turn(t);
    }

    /// A key that the field passed on.
    pub(super) fn on_bar_key(&mut self, k: Key) -> Action {
        let list = self.view == View::List;
        let rows = list || (self.at_base() && self.view == View::Session) || self.build_chat();
        let forward = |app: &mut App, code: KeyCode| app.view_key(KeyEvent::new(code, KeyModifiers::NONE));
        match k {
            Key::None => Action::None,
            Key::Send(text) => {
                if let Some(action) = self.run_slash(&text) {
                    return action;
                }
                let images = self.bar.take_images(&text);
                match (self.view, images.is_empty()) {
                    // A team row's text goes to jazari's build team, as on jazari build.
                    (View::Session, true) if !self.on_team_row() => self.session_text(&text),
                    (_, true) => self.send_request(&text),
                    (_, false) => self.send_images(&text, images),
                }
                Action::None
            }
            Key::Confirm(key, yes) => {
                self.confirm_request(key, yes);
                Action::None
            }
            Key::Code(key, code) => {
                self.confirm_code(key, code);
                Action::None
            }
            // While the sidebar has the focus, the arrows move between its rows (ctrl+o switches).
            Key::Up | Key::Down if self.sidebar_focused() => {
                self.move_row(if k == Key::Up { -1 } else { 1 });
                Action::None
            }
            // On jazari watch, the arrows select in the open inbox while something waits.
            Key::Up | Key::Down if self.watch_chat() && self.inbox_open && !self.inbox().is_empty() => {
                self.inbox_move(if k == Key::Up { -1 } else { 1 });
                Action::None
            }
            // With the focus on the content, the arrows scroll a row's conversation. A row with
            // nothing to scroll leaves them to the sidebar's rows.
            Key::Up | Key::Down if rows => {
                let delta = if k == Key::Up { -1 } else { 1 };
                if !self.scroll_conversation(delta) {
                    self.move_row(delta as isize);
                }
                Action::None
            }
            Key::Up => forward(self, KeyCode::Up),
            Key::Down => forward(self, KeyCode::Down),
            // jazari watch goes to the inbox's selected item.
            Key::Open if list && self.row == crate::sidebar::Row::Watch => {
                if self.inbox_open {
                    self.open_inbox_item();
                }
                Action::None
            }
            // jazari build's chat has nothing to open or close; the dashboard is `/dashboard`.
            Key::Open | Key::Back if self.build_chat() => Action::None,
            Key::Window(key) if self.build_chat() && key.code != KeyCode::Tab => Action::None,
            Key::Open if list => {
                self.open_session_screen();
                Action::None
            }
            Key::Open => forward(self, KeyCode::Enter),
            Key::Back if list => {
                self.inbox_open = false;
                Action::None
            }
            // In jazari build, esc first closes the Build view's own box or task details.
            Key::Back if self.view == View::Build => forward(self, KeyCode::Esc),
            Key::Back => {
                self.go_back();
                Action::None
            }
            Key::Window(key) if key.code == KeyCode::Tab => {
                self.next_waiting();
                Action::None
            }
            Key::Window(key) => self.view_key(key),
        }
    }

    /// `/exit`: exits, unless a hidden prompt writer or share holds unsaved work; then a second
    /// `/exit` exits.
    pub(super) fn quit_action(&mut self) -> Action {
        let armed = std::mem::take(&mut self.quit_armed);
        if self.quit_held(armed) { Action::None } else { Action::Quit }
    }

    /// Back to the list from any window.
    pub(crate) fn go_back(&mut self) {
        match self.view {
            View::Settings => self.settings = None,
            View::Build => {}
            _ => {}
        }
        self.back_to_row();
    }

    /// `r`: answers the selected row's prompt, or opens the Build view at a worker's question.
    pub(crate) fn answer_key(&mut self) {
        // On jazari build: the oldest waiting task's box, again after esc closed it.
        if self.row == crate::sidebar::Row::Build && self.view == View::Build {
            self.answer_dismissed = None;
            self.answer_view = None;
            self.dock_worker();
            if self.answer_view.is_none() {
                self.info = Some("no question or approval of jazari's workers waits for you ".into());
            }
            return;
        }
        match self.selected_session().and_then(|s| s.team()).map(|t| (t.product.clone(), t.waiting().map(|w| w.id))) {
            Some((_, Some(task))) => {
                // The docked box again, when esc closed it; else the Build view at the task.
                self.answer_dismissed = None;
                self.dock_worker();
                if self.answer_view.as_ref().and_then(|v| v.task) != Some(task) {
                    self.open_build_at(task);
                }
            }
            Some((product, None)) => self.info = Some(format!("{product}'s team has no question or approval waiting for you ")),
            None => match self.selected_session().and_then(|s| Some((s.worker()?.task, s.status.needs_user()))) {
                Some((task, true)) => self.open_build_at(task),
                Some((task, false)) => self.info = Some(format!("task #{task} has no question or approval waiting for you ")),
                None => self.open_answer(),
            },
        }
    }

    /// Selects the session that a request named.
    fn select(&mut self, args: &Args) -> bool {
        match args.get("session").filter(|id| self.sessions.contains_key(*id) || self.teams.iter().any(|t| &t.id == *id)) {
            Some(id) => {
                self.selected = Some(id.clone());
                true
            }
            None => args.get("session").is_none(),
        }
    }

    /// The stop or interrupt of a session that the gate allowed.
    fn stop_session(&mut self, args: &Args, interrupt: bool, _ticket: &gate::Ticket) -> Option<String> {
        if !self.select(args) {
            return Some("That session is gone.".into());
        }
        let s = self.selected_run().filter(|s| s.status != Status::Ended)?;
        if s.worker().is_some()
            && let Some(why) = workers::stop_refusal(s, self.stop_rx.is_some())
        {
            return Some(why);
        }
        let worker = s.worker().cloned();
        let name = if worker.is_some() { s.name() } else { s.project() };
        let c = Control { session: s.id.clone(), name, interrupt: interrupt && worker.is_none(), worker };
        self.apply_control(&c);
        None
    }

    /// A message to a session that the gate allowed.
    fn message_session(&mut self, args: &Args, _ticket: &gate::Ticket) -> String {
        let id = args.get("session").cloned().unwrap_or_default();
        let name = self.sessions.get(&id).map_or_else(|| id.chars().take(8).collect(), |s| s.name());
        let text = args.get("text").cloned().unwrap_or_default();
        // Images pasted on the session's screen: their numbers, as chips in the text, and files.
        let images: Vec<(usize, std::path::PathBuf)> = args.get("images").and_then(|j| serde_json::from_str::<Vec<(usize, String)>>(j).ok()).unwrap_or_default().into_iter().map(|(n, p)| (n, p.into())).collect();
        match crate::channel::tell_and_wake_with(&id, &text, &images) {
            Ok(true) => format!("Queued for {name}, and sent a wake-up to the idle session."),
            Ok(false) => format!("Queued for {name}: Claude reads it at the next tool call or when its turn ends."),
            Err(e) => format!("Couldn't queue the message: {e:#}"),
        }
    }

    /// Runs an action that only a window can run. A change needs the gate's ticket. The text, if
    /// any, goes to the reply strip.
    pub(super) fn run_window(&mut self, action: &str, args: &Args, ticket: Option<gate::Ticket>) -> Action {
        let said = match (action, ticket.as_ref()) {
            ("session.open", _) => {
                self.select(args);
                self.open_session_screen();
                None
            }
            ("session.details", _) => {
                self.select(args);
                self.open(View::History);
                None
            }
            ("session.reply", _) => {
                self.select(args);
                self.open_reply();
                None
            }
            ("session.copy", _) => {
                self.select(args);
                self.copy_session_id();
                None
            }
            ("session.answer", Some(_)) => {
                self.select(args);
                self.answer_session(args.get("reply").map(String::as_str))
            }
            ("session.message", Some(t)) => Some(self.message_session(args, t)),
            ("session.wake", Some(_)) => {
                let id = args.get("session").cloned().unwrap_or_default();
                let name = self.sessions.get(&id).map_or_else(|| id.chars().take(8).collect(), |s| s.name());
                Some(match crate::channel::tell_and_wake_with(&id, crate::request::registry::WAKE_TEXT, &[]) {
                    Ok(true) => format!("Woke {name}: it goes on with its work."),
                    Ok(false) => format!("Told {name} to go on: it reads it at its next tool call."),
                    Err(e) => format!("Couldn't wake {name}: {e:#}"),
                })
            }
            ("session.stop", Some(t)) => self.stop_session(args, false, t),
            ("session.interrupt", Some(t)) => self.stop_session(args, true, t),
            ("resume.cancel", Some(_)) => {
                self.select(args);
                self.cancel_resume();
                None
            }
            ("view.list", _) => {
                self.go_back();
                None
            }
            ("view.usage", _) => {
                self.view = View::Usage;
                self.usage.reload();
                None
            }
            ("view.disk", _) => {
                if !self.clean.as_ref().is_some_and(|c| c.running) {
                    self.clean = Some(crate::clean_view::CleanView::open());
                }
                self.view = View::Clean;
                None
            }
            ("view.settings", _) => {
                self.settings = Some(crate::settings_view::SettingsView::open());
                self.view = View::Settings;
                None
            }
            ("view.build", _) => {
                self.open_build();
                None
            }
            ("view.share", _) => {
                self.open_share();
                None
            }
            ("view.board", _) => {
                self.open_board();
                None
            }
            ("view.chat", _) => {
                self.help.show();
                None
            }
            ("view.launch", _) => {
                self.open_rules_picker();
                None
            }
            ("view.prompt", _) => {
                if super::reopen_prompt(&mut self.prompt_view, &mut self.prompt_hidden).is_none() {
                    self.prompt_view = Some(crate::prompt_view::PromptView::new(crate::prompt_view::Env::real(crate::rules::Kind::Prompt)));
                }
                None
            }
            ("alerts.on" | "alerts.off", Some(_)) => {
                self.alerts_on = action == "alerts.on";
                let saved = crate::settings::set_alerts(self.alerts_on);
                // The settings view shows the new value.
                if self.view == View::Settings {
                    self.settings = Some(crate::settings_view::SettingsView::open());
                }
                match saved {
                    Ok(()) => Some(format!("Alerts are {}.", if self.alerts_on { "on" } else { "off" })),
                    Err(e) => Some(format!("Couldn't save the alerts setting: {e}")),
                }
            }
            ("usage.period", _) => {
                if self.view != View::Usage {
                    self.view = View::Usage;
                    self.usage.reload();
                }
                match args.get("period").and_then(|p| crate::usage::Period::named(p)) {
                    Some(p) => {
                        self.usage.set_period(p);
                        Some(format!("The usage of the {}.", p.label()))
                    }
                    None => Some("Which period: week, month, quarter, year or all?".into()),
                }
            }
            ("usage.resync", _) => {
                if self.view != View::Usage {
                    self.view = View::Usage;
                    self.usage.reload();
                }
                self.usage.start_sync();
                Some("Reading new transcripts into the usage history.".into())
            }
            ("disk.caches" | "disk.rescan", _) | ("disk.auto", Some(_)) => {
                if self.view != View::Clean {
                    let _ = self.run_window("view.disk", args, None);
                }
                let key = match action {
                    "disk.caches" => KeyCode::Char('A'),
                    "disk.rescan" => KeyCode::Char('R'),
                    _ => KeyCode::Char('o'),
                };
                let auto_now = self.clean.as_ref().is_some_and(|c| c.auto);
                let wanted = args.get("switch").map(|s| s == "on");
                if (action != "disk.auto" || wanted != Some(auto_now))
                    && let Some(c) = self.clean.as_mut()
                {
                    c.on_key(key);
                }
                match action {
                    "disk.caches" if self.clean.as_ref().is_some_and(|c| c.confirm.is_some()) => Some("The caches are ticked. Press y to remove them, or any other key to keep them.".into()),
                    "disk.caches" => Some("There is nothing to free yet: the scan may still run. Ask again in a moment.".into()),
                    "disk.rescan" => Some("Scanning the disk again.".into()),
                    _ => Some(format!("Automatic cleanup is {}.", if self.clean.as_ref().is_some_and(|c| c.auto) { "on" } else { "off" })),
                }
            }
            ("checks.run" | "branch.update", Some(_)) => {
                let Some(task) = args.get("task").and_then(|t| t.parse::<i64>().ok()) else { return Action::None };
                let tx = self.turn_tx.clone();
                let update = action == "branch.update";
                // The checks take minutes, so they run on a thread, and the reply comes back as a turn.
                std::thread::spawn(move || {
                    let text = if update { crate::jazari::update_branch(task) } else { crate::jazari::check_branch(task) };
                    let _ = tx.send(match text {
                        Ok(text) => Turn::Done { text, choices: Vec::new() },
                        Err(why) => Turn::Refused { why },
                    });
                });
                Some(if update { format!("Updating the branch of #{task}: main is merged in and the checks run. This takes a few minutes.") } else { format!("Running the checks on the branch of #{task}. This takes a few minutes.") })
            }
            ("supervisor.wake" | "service.restart", Some(_)) => {
                let tx = self.turn_tx.clone();
                let wake = action == "supervisor.wake";
                // A restart waits for each service to stop, so both run on a thread.
                std::thread::spawn(move || {
                    let text = if wake { crate::jazari::wake_supervisor() } else { crate::jazari::restart_services() };
                    let _ = tx.send(match text {
                        Ok(text) => Turn::Done { text, choices: Vec::new() },
                        Err(why) => Turn::Refused { why },
                    });
                });
                Some(if wake { "Waking the supervisor." } else { "Restarting the services. This takes a few seconds." }.into())
            }
            ("handoff.resume", Some(_)) => {
                let tx = self.turn_tx.clone();
                // Opening a terminal can take a moment, so it runs on a thread.
                std::thread::spawn(move || {
                    let _ = tx.send(match crate::handoff::resume_newest_in_terminal() {
                        Ok(text) => Turn::Done { text, choices: Vec::new() },
                        Err(why) => Turn::Refused { why },
                    });
                });
                Some("Starting the newest handoff in a new terminal.".into())
            }
            ("supervisor.start" | "supervisor.stop", Some(_)) => {
                // The Build view shows the supervisor's state and its notes, so it opens.
                if self.view != View::Build {
                    self.open_build();
                }
                self.build_board = true;
                let on = action == "supervisor.start";
                match self.build.as_mut().map(|b| b.set_supervisor(on)) {
                    Some(true) if on => Some("Starting the supervisor. Confirm it with Touch ID or your password.".into()),
                    Some(true) => Some("Stopping the supervisor after the running tasks.".into()),
                    _ => Some(format!("The supervisor is already {}, or busy.", if on { "running" } else { "stopped" })),
                }
            }
            ("pin.toggle", Some(_)) => {
                self.toggle_pin();
                None
            }
            ("list.ended", Some(_)) => {
                self.show_ended = !self.show_ended;
                Some(if self.show_ended { "Ended sessions are shown." } else { "Ended sessions are hidden." }.into())
            }
            ("list.jazari", Some(_)) => {
                self.workers_folded = !self.workers_folded;
                self.selected = self.selected_session().map(|s| s.id.clone());
                Some(if self.workers_folded { "jazari's rows are folded." } else { "jazari's rows are shown." }.into())
            }
            ("list.sort", Some(_)) => {
                let key = match args.get("sort").map(String::as_str) {
                    Some("status") => SortKey::Status,
                    Some("project") => SortKey::Project,
                    Some("context") => SortKey::Context,
                    Some("time") => SortKey::Age,
                    Some("tokens") => SortKey::Tokens,
                    _ => self.sort.next(),
                };
                self.set_sort(key, false);
                Some(format!("Sorted by {}.", key.label()))
            }
            ("list.reverse", Some(_)) => {
                self.set_sort(self.sort, !self.sort_reversed);
                Some("The sort is reversed.".into())
            }
            ("notes.list", _) => Some(self.notes_text()),
            ("notes.saved", _) => Some(self.saved_notes(args.get("text").map_or("", String::as_str), crate::note::Mode::Read)),
            // Changes to a note run only with a ticket, that is after the user's yes.
            ("note.add", Some(_)) => Some(self.saved_notes(&format!("add {} {}", args.get("id").map_or("", String::as_str), args.get("text").map_or("", String::as_str)), crate::note::Mode::All)),
            ("note.remove", Some(_)) => Some(self.saved_notes(&format!("rm {}", args.get("id").map_or("", String::as_str)), crate::note::Mode::All)),
            ("note.save", Some(_)) => match self.saved_notes.clone() {
                Some(dir) => Some(match crate::note::save_text(&dir, args.get("text").map_or("", String::as_str), &self.note_folder(), "jazari") {
                    Ok(n) => format!("Saved the note \"{}\" as {}.\n/notes lists your notes.", n.title, n.path.display()),
                    Err(e) => format!("Couldn't save the note: {e:#}"),
                }),
                None => Some("This dashboard reads no saved notes.".into()),
            },
            ("rules.list", _) => Some(self.standing_rules(None)),
            ("rules.remove", Some(_)) => {
                let n = args.get("id").and_then(|n| n.trim().trim_start_matches('#').parse::<usize>().ok());
                Some(match n {
                    Some(n) => self.standing_rules(Some(n)),
                    None => "Which rule? Give its number, as \"remove rule 2\".".into(),
                })
            }
            ("app.quit", _) => return Action::Quit,
            (_, None) => Some("That needs a confirmation first.".into()),
            _ => Some("That works only in another window.".into()),
        };
        match said {
            Some(text) => {
                self.help.replied(&text);
                self.bar.replied(Vec::new());
            }
            // The window opened: the strip closes, so the window has the room.
            None => {
                self.help.replied("Done.");
                self.bar.strip = false;
            }
        }
        Action::None
    }

    /// The session screen of the selected session. A jazari row opens the Build view at its
    /// waiting task.
    pub(crate) fn open_session_screen(&mut self) {
        let Some(s) = self.selected_session() else { return };
        if Group::of(s) == Group::Jazari {
            self.answer_key();
            if self.view != View::Build {
                self.open_build();
            }
            return;
        }
        self.open(View::Session);
        self.session_scroll = None;
    }

    pub(crate) fn scroll_session(&mut self, d: i32) {
        let last = self.session_last.get();
        let top = (i32::from(self.session_scroll.unwrap_or(last)) + d).clamp(0, last.into()) as u16;
        self.session_scroll = (top < last).then_some(top);
    }

    /// The prompt that waits for the selected session, if the dashboard can answer it.
    pub(crate) fn waiting_prompt(&self) -> Option<&crate::answer::Request> {
        let s = self.selected_session()?;
        self.answers.as_ref()?.waiting(&s.id).first().copied()
    }

    /// Text typed on the session screen: an answer to its waiting prompt, a session action, a
    /// request for jazari, or a message to the session. Each one that changes something goes
    /// through the gate.
    pub(crate) fn session_text(&mut self, text: &str) {
        let Some(s) = self.selected_session() else { return self.send_request(text) };
        let ended = s.status == Status::Ended;
        let id = s.id.clone();
        let route = crate::session_view::route(text, self.waiting_prompt(), ended);
        let direct = |app: &mut App, action: &str, args: Args| {
            app.help.asked(text);
            app.bar.strip = true;
            let req = Request { text: text.to_string(), from: From::Dashboard, place: app.request_place(), images: Vec::new() };
            let env = app.request_env();
            let t = request::direct(action, args, &req, &env);
            app.take_turn(t);
        };
        match route {
            crate::session_view::Route::Jazari(t) => self.send_request(&t),
            crate::session_view::Route::OpenAnswer => self.open_answer(),
            crate::session_view::Route::Answer(a) => {
                let reply = serde_json::to_string(&a).unwrap_or_default();
                direct(self, "session.answer", Args::from([("session".to_string(), id), ("reply".to_string(), reply)]));
            }
            crate::session_view::Route::Message(m) => direct(self, "session.message", Args::from([("session".to_string(), id), ("text".to_string(), m)])),
        }
    }

    /// Every note of this dashboard, oldest first, for "what happened?".
    fn notes_text(&self) -> String {
        let Some(watch) = &self.notes else { return "This dashboard reads no build events.".into() };
        let all = watch.strip.all();
        if all.is_empty() {
            return "Nothing happened since the dashboard started.".into();
        }
        all.iter().map(|n| format!("- {}", n.text().replace('\n', "\n  "))).collect::<Vec<_>>().join("\n")
    }

    /// A new note goes to the strip over the input field. A duplicate task or a follow-up that
    /// starts before its milestone task also gets a numbered ask. While a request or a
    /// confirmation waits, the note shows in the footer instead, so it doesn't hide them.
    pub(super) fn show_note(&mut self, note: &control::notes::Note) {
        let text = note.text();
        if self.bar.thinking.is_some() || self.bar.waiting.is_some() || !self.bar_shown() {
            if self.info.is_none() && self.error.is_none() {
                self.info = Some(format!("{} ", text.replace('\n', " · ")));
            }
            return;
        }
        let (asked, choices) = self.note_ask(note).unwrap_or_default();
        self.help.replied(&if asked.is_empty() { text } else { format!("{text}\n{asked}") });
        self.bar.replied(choices);
    }

    /// The numbered ask of a note about a duplicate task or the queue order, added after the asks
    /// that are open. Gives every open ask, numbered again, and yes and no as choices when the new
    /// ask is the only one.
    fn note_ask(&self, note: &control::notes::Note) -> Option<(String, Vec<(String, String)>)> {
        use control::notes::Kind;
        let task = note.task?;
        let (question, action) = match note.kind {
            Kind::Duplicate => (format!("Cancel #{task}? It may repeat an open task."), "cancel"),
            Kind::Order => (format!("Move #{task} to the top of its queue?"), "top"),
            _ => return None,
        };
        if !self.requests_online {
            return None;
        }
        let store = crate::jazari::open().ok()?;
        let now = crate::now();
        let args = Args::from([("task".to_string(), task.to_string())]);
        let (key, args) = request::hold_model(action, &args, &From::Dashboard, false, &self.request_env()).ok()?;
        let asks = add_ask(&store, memory::NewAsk { question, action: action.into(), args, held: Some(key) }, now).ok()?;
        let choices = if asks.len() == 1 { vec![("yes".to_string(), "yes".to_string()), ("no".to_string(), "no".to_string())] } else { Vec::new() };
        let lines: Vec<String> = asks.iter().map(|a| format!("{}. {} (yes/no)", a.number, a.question.lines().next().unwrap_or_default())).collect();
        Some((format!("Waiting for your answer:\n{}", lines.join("\n")), choices))
    }

    /// The chat's standing rules, numbered, after removing the rule `remove` when it is given.
    fn standing_rules(&self, remove: Option<usize>) -> String {
        if !self.requests_online {
            return "The standing rules are in jazari's data, which this dashboard doesn't read.".into();
        }
        let store = match crate::jazari::open() {
            Ok(s) => s,
            Err(e) => return format!("Couldn't open jazari's data: {e:#}"),
        };
        let mut out = Vec::new();
        if let Some(n) = remove {
            match memory::remove_rule(&store, n) {
                Ok(rule) => out.push(format!("Removed rule {n}: {rule}")),
                Err(e) => return format!("{}.", capitalized(&format!("{e:#}"))),
            }
        }
        match memory::rules(&store) {
            Ok(rules) if rules.is_empty() => out.push("There are no standing rules. The chat proposes one when you ask for it, and adds it after your yes.".into()),
            Ok(rules) => {
                out.push(format!("The chat's standing rules ({} of {}):", rules.len(), memory::MAX_RULES));
                out.extend(rules.iter().enumerate().map(|(i, r)| format!("{}. {r}", i + 1)));
                out.push("\"remove rule <number>\" removes one.".into());
            }
            Err(e) => out.push(format!("Couldn't read the rules: {e:#}")),
        }
        out.join("\n")
    }

    /// Answers the selected session's waiting prompt. `reply` is the answer as JSON, from the
    /// session screen; without it, the full answer view opens.
    fn answer_session(&mut self, reply: Option<&str>) -> Option<String> {
        let answer = reply.and_then(|r| serde_json::from_str::<crate::answer::Answer>(r).ok());
        let (Some(answer), Some(req)) = (answer, self.waiting_prompt().cloned()) else {
            self.answer_key();
            return None;
        };
        let confirm = !matches!(answer, crate::answer::Answer::Deny);
        let name = self.selected_session().map(|s| s.project()).unwrap_or_default();
        match self.answers.as_mut().map(|a| a.answer(&req, answer)) {
            Some(Ok(())) if confirm => Some(format!("Sent to {name}: confirm it with Touch ID or your password.")),
            Some(Ok(())) => Some(format!("Denied {name}'s prompt.")),
            Some(Err(e)) => Some(format!("Couldn't answer: {e:#}")),
            None => Some("Another jazari dashboard answers prompts, or this system can't.".into()),
        }
    }
}

/// Adds one ask after the asks that are open, and numbers them all again from 1. Gives the open
/// asks.
fn add_ask(store: &crate::jazari::store::Store, ask: memory::NewAsk, now: f64) -> anyhow::Result<Vec<memory::Ask>> {
    let mut all: Vec<memory::NewAsk> = memory::open_asks(store, now)?.into_iter().map(|a| memory::NewAsk { question: a.question, action: a.action, args: a.args, held: a.held }).collect();
    all.push(ask);
    memory::open(store, &all, now)
}

/// The window action of a session card's action, as `run_window` names it.
fn window_action(action: &str) -> &'static str {
    request::registry::find(action).map_or("session.message", |a| a.name)
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// The chat engine's turn for a request that the sorting call can't place, on jazari's store and
/// the real model. Each step goes to the strip as it happens.
fn engine_turn(req: &Request, env: &request::cli::Local, rows: Vec<sessions::Row>, tx: std::sync::mpsc::Sender<Turn>) -> Turn {
    let live = match control::Live::open(rows.clone()) {
        // The engine reads the conversation that the dashboard shows, so that it follows
        // `/clear` and `/resume`.
        Ok(l) => l.with_thread(control::memory::thread(&env.history)).reporting(Box::new(move |line: &str| {
            let _ = tx.send(Turn::Step(line.to_string()));
        })),
        Err(e) => return Turn::Refused { why: format!("Couldn't open jazari's data: {e:#}") },
    };
    let hands = control::auto::Live::open().ok();
    let keep = control::Keep { store: live.store(), rows: &rows, settings: live.settings(), hands: hands.as_ref().map(|h| h as &dyn control::auto::Hands) };
    control::turn(req, env, &live, &keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_strip_shows_the_engine_step_until_the_answer_comes() {
        let mut app = App::for_tests();
        app.help.asked("why is #119 blocked?");
        app.bar.strip = true;
        app.take_turn(Turn::Step("reading the report of #119…".into()));
        assert!(app.bar.thinking.is_some(), "the engine still works");
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            assert!(s.contains("reading the report of #119…") && s.contains("why is #119 blocked?"), "{w}x{h}:\n{s}");
        }
        app.take_turn(Turn::answer("#119 is blocked: its branch is behind main.\nCause:\n1. The checks of main have 2 new stages."));
        assert_eq!((app.bar.step.as_deref(), app.bar.thinking), (None, None));
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            assert!(s.contains("#119 is blocked: its branch is behind main.") && !s.contains("reading the report"), "{w}x{h}:\n{s}");
        }
    }

    #[test]
    fn offline_the_dashboard_reads_no_asks_and_lists_no_rules() {
        let mut app = App::for_tests();
        assert!(!app.answer_asks("1 yes"), "tests never open jazari's store");
        app.help.asked("standing rules");
        app.run_window("rules.list", &Args::new(), None);
        assert!(app.help.last().and_then(|t| t.answer.clone()).unwrap().contains("doesn't read"));
    }

    #[test]
    fn a_note_shows_in_the_strip_unless_a_request_waits() {
        use crate::control::notes::{Kind, Note};
        let mut app = App::for_tests();
        let note = Note { task: Some(104), ..Note::new(Kind::Duplicate, "14:02 #104 may repeat #97: Add the cart", 1.0) };
        app.show_note(&note);
        assert_eq!(app.help.last().map(|t| (t.question.as_str(), t.answer.as_deref())), Some(("", Some("14:02 #104 may repeat #97: Add the cart"))));
        assert!(app.bar.strip && app.info.is_none(), "offline, the note has no ask");
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&app, w, h);
            // jazari watch shows the note in its conversation, not in a box under it.
            assert!(s.contains("14:02 #104 may repeat #97: Add the cart"), "{w}x{h}:\n{s}");
        }
        // While a request waits for its reply, the note goes to the footer.
        app.help.asked("why is #119 blocked?");
        app.bar.thinking = Some(std::time::Instant::now());
        app.show_note(&Note::new(Kind::Blocked, "14:05 #119 blocked: Add OAuth login", 2.0));
        assert_eq!(app.info.as_deref(), Some("14:05 #119 blocked: Add OAuth login "));
        assert_eq!(app.help.last().map(|t| t.answer.clone()), Some(None), "the request keeps its place in the strip");
    }

    #[test]
    fn what_happened_lists_the_notes_with_no_model_call() {
        let mut app = App::for_tests();
        app.send_request("what happened?");
        assert_eq!(app.help.last().and_then(|t| t.answer.clone()).as_deref(), Some("This dashboard reads no build events."));
        assert!(app.bar.thinking.is_none(), "no model step started");
    }

    #[test]
    fn a_note_s_ask_comes_after_the_open_asks() {
        let store = crate::jazari::store::Store::memory();
        let ask = |q: &str, key: &str| memory::NewAsk { question: q.into(), action: "pause".into(), args: Args::new(), held: Some(key.into()) };
        memory::open(&store, &[ask("Pause?", "k1"), ask("Pause again?", "k2")], 1.0).unwrap();
        let all = add_ask(&store, memory::NewAsk { question: "Cancel #104?".into(), action: "cancel".into(), args: Args::new(), held: Some("k3".into()) }, 2.0).unwrap();
        assert_eq!(all.iter().map(|a| (a.number, a.held.as_deref().unwrap())).collect::<Vec<_>>(), [(1, "k1"), (2, "k2"), (3, "k3")]);
    }

    #[test]
    fn a_card_action_names_its_window_action() {
        assert_eq!(window_action("session.wake"), "session.wake");
        assert_eq!(window_action("session.message"), "session.message");
    }
}
