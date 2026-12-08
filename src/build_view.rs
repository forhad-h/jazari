//! The dashboard's Build view (`B`): jazari's products and tasks, the questions and approvals that
//! wait for the founder, an answer box, and a command line (`/`) that runs the build shell's
//! commands. Reads and writes run on a worker thread, and each command line runs on its own
//! thread. Both report through a channel read in `tick()`.

use crate::jazari::commands::{self, About, Command, Ctx, Reply};
use crate::jazari::connections::Connections;
use crate::jazari::dashboard::{Action, Db, NO_CHECK, Presence, Snapshot, TaskRow};
use crate::jazari::shell::{self, Editor, Key, Outcome, Pick};
use crate::prompt_view::TextBox;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// How often the worker reads the store when nothing happens.
const REFRESH: Duration = Duration::from_secs(2);
/// A reply longer than this, or with more than one line or with buttons, opens the reply box
/// instead of the status line.
const SHORT_REPLY: usize = 100;
/// The lines that PageUp, PageDown and Space scroll the reply box.
const PAGE: u16 = 10;
/// How often the connections are read again when nothing changes. The read can start processes
/// (the secret store, `systemctl`), so it runs on its own thread and not every frame.
const CONNECTIONS_EVERY: Duration = Duration::from_secs(20);

pub enum Msg {
    Snapshot(Result<Snapshot, String>),
    Done(Result<String, String>),
    /// A command line and its reply.
    Reply(String, Outcome),
}

/// Runs one command line and returns its reply. The second argument is the product that commands
/// use when they name none. It can wait for the presence check or a model call, so it runs on its
/// own thread.
pub type Runner = Arc<dyn Fn(&str, Option<&str>) -> Outcome + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pane {
    Needs,
    Products,
    Tasks,
    /// The requests from founder sessions that wait for a confirmation.
    Sessions,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputKind {
    Answer { task: i64 },
    /// The authenticator code that confirms the request `M<id>` from a session.
    Code { id: i64 },
}

impl InputKind {
    /// What Enter does, shown as the box's title.
    pub fn label(&self) -> String {
        match self {
            InputKind::Answer { task } => format!("Your answer to #{task} (start with \"override:\" to pick against a hard line)"),
            InputKind::Code { id } => format!("The code from your authenticator app for M{id}"),
        }
    }
}

pub struct Input {
    pub kind: InputKind,
    pub text: TextBox,
}

/// What `y` confirms.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    Write(Action),
    /// Stops the supervisor after the tasks that run now.
    StopSupervisor { tasks: Vec<i64> },
}

/// A write that waits for `y`. The prompt says what `y` does; any other key cancels it.
pub struct Pending {
    pub what: Confirm,
    pub prompt: String,
}

/// Starting or stopping the supervisor with `S`.
#[derive(Clone, Debug, PartialEq)]
pub enum SupervisorJob {
    /// Waiting for Touch ID or the Mac password.
    Confirming,
    /// Started, and waiting for the first heartbeat.
    Starting,
    /// Asked to stop. The heartbeat goes on until the tasks that ran finish.
    Stopping { tasks: Vec<i64> },
}

/// What the Build view's title and Now line say about the supervisor.
#[derive(Clone, Debug, PartialEq)]
pub enum SupervisorState {
    Running,
    Stopped,
    Starting,
    Stopping { tasks: Vec<i64> },
}

/// What the thread that starts or stops the supervisor reports.
pub enum SupervisorMsg {
    /// The presence check passed, and the start began.
    Confirmed,
    Done(Result<String, String>),
}

/// Starts and stops the supervisor. The real functions start processes, launchd and Touch ID, so
/// tests pass fakes.
#[derive(Clone)]
pub struct SupervisorControl {
    pub presence: Arc<dyn Fn(&str) -> Presence + Send + Sync>,
    /// Starts it in the background and waits for its first heartbeat.
    pub start: Arc<dyn Fn() -> Result<String, String> + Send + Sync>,
    pub stop: Arc<dyn Fn() -> Result<String, String> + Send + Sync>,
}

impl SupervisorControl {
    fn real() -> Self {
        SupervisorControl {
            presence: Arc::new(crate::jazari::dashboard::presence),
            start: Arc::new(crate::jazari::start_supervisor_in_background),
            stop: Arc::new(crate::jazari::stop_supervisor),
        }
    }
}

/// A start or stop that was still in progress when the Build view closed, and its channel.
type ParkedJob = (SupervisorJob, Option<Receiver<SupervisorMsg>>);
static PARKED_JOB: Mutex<Option<ParkedJob>> = Mutex::new(None);

/// A command's reply that doesn't fit the status line. Its buttons are numbered choices.
pub struct ReplyBox {
    /// The command line that it answers.
    pub line: String,
    pub text: String,
    pub buttons: Vec<(String, String)>,
    pub failed: bool,
    pub scroll: u16,
    /// The width of the text when it was last drawn, 0 before that. Long lines wrap, so the
    /// rows that can be scrolled depend on it.
    pub width: std::cell::Cell<u16>,
}

impl ReplyBox {
    /// The text as the box draws it: each line wraps at the box's width.
    pub fn paragraph(&self) -> ratatui::widgets::Paragraph<'_> {
        let lines: Vec<ratatui::text::Line> = self.text.lines().map(ratatui::text::Line::raw).collect();
        ratatui::widgets::Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false })
    }

    /// The last row that scrolling can bring to the top.
    pub fn last_row(&self) -> u16 {
        let rows = match self.width.get() {
            0 => self.text.lines().count(),
            w => self.paragraph().line_count(w),
        };
        rows.saturating_sub(1).min(u16::MAX.into()) as u16
    }

    fn scroll_by(&mut self, d: i32) {
        self.scroll = (i32::from(self.scroll) + d).clamp(0, self.last_row().into()) as u16;
    }
}

/// A command line that still ran when the Build view closed. Its reply keeps arriving on `rx`, and
/// the next Build view shows it.
struct Parked {
    rx: Receiver<Msg>,
    sent: Option<Sent>,
    running: String,
}

/// The command line that the closed Build view left running. The dashboard opens a new Build view
/// each time, so the reply waits here until then.
static PARKED: Mutex<Option<Parked>> = Mutex::new(None);

/// The line that runs now, kept until its reply comes back.
struct Sent {
    /// What the founder typed, or the digit pressed in the reply box.
    typed: String,
    /// The reply's buttons when the line is one of them. A failed button keeps them.
    buttons: Vec<(String, String)>,
}

pub struct BuildView {
    pub snap: Snapshot,
    /// Why the store couldn't be read, if it couldn't.
    pub error: Option<String>,
    pub loaded: bool,
    pub focus: Pane,
    pub sel_needs: usize,
    pub sel_product: usize,
    pub sel_task: usize,
    /// The selected request in "From sessions".
    pub sel_sessions: usize,
    pub details: bool,
    /// The task that the open details show. The details stay on it when the lists reload.
    pub shown: Option<i64>,
    /// The open details show the full question, the summary and the brief.
    pub more: bool,
    /// Rows scrolled in the details.
    pub scroll: u16,
    /// The last row that scrolling can bring to the top of the details, set when they are drawn.
    pub scroll_max: std::cell::Cell<u16>,
    pub input: Option<Input>,
    pub pending: Option<Pending>,
    /// A write was sent and its result hasn't come back yet.
    pub busy: Option<String>,
    /// The last write's result, for the status line.
    pub note: Option<Result<String, String>>,
    /// Whether this computer can ask for Touch ID or the Mac password. Without it, approvals are
    /// refused. Answers and picked options are sent without the check and recorded in the actions log.
    pub checks: bool,
    /// The command line's text and the lines run before. They stay in memory only.
    pub line: Editor,
    pub line_open: bool,
    /// The command line opened with `:`, for a request in plain English, so it starts empty.
    pub line_plain: bool,
    /// The product selected when the command line opened. Commands that name no product use it
    /// in place of the stored current product, which only `/use` changes.
    pub line_product: Option<String>,
    /// What the status line says while a command line runs.
    pub running: Option<String>,
    sent: Option<Sent>,
    pub reply: Option<ReplyBox>,
    /// What jazari is connected to, as of the last read. None until the first read is done.
    pub conn: Option<Connections>,
    /// The connections box (`L`) is open over the panes.
    pub conn_open: bool,
    pub conn_scroll: u16,
    /// The last row that scrolling can bring to the top of the box, set when it is drawn.
    pub conn_scroll_max: std::cell::Cell<u16>,
    conn_rx: Option<Receiver<Connections>>,
    /// Asks the connections thread to read again now.
    conn_poke: Option<Sender<()>>,
    /// The supervisor's heartbeat as of the last tick: a change reads the connections again.
    last_alive: bool,
    /// A start or stop of the supervisor in progress, and where its thread reports.
    pub job: Option<SupervisorJob>,
    job_rx: Option<Receiver<SupervisorMsg>>,
    control: SupervisorControl,
    parked_job: &'static Mutex<Option<ParkedJob>>,
    // chat view: the open discussion, over the whole view, and where it reads and writes.
    pub chat: Option<crate::chat_view::ChatView>,
    pub(crate) talk: Arc<dyn crate::chat_view::Talk>,
    run: Runner,
    tx: Sender<Action>,
    /// Where a command line's thread sends its reply.
    reply_tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Where the reply of a command line from an earlier Build view arrives.
    late: Option<Receiver<Msg>>,
    parked: &'static Mutex<Option<Parked>>,
    /// A write from the dashboard's docked question box waits for its result.
    docked_sent: bool,
    /// The result of that write, for the dashboard's status line.
    pub docked_result: Option<Result<String, String>>,
}

impl BuildView {
    pub fn open() -> Self {
        let (atx, arx) = channel();
        let (mtx, mrx) = channel();
        let reply_tx = mtx.clone();
        std::thread::spawn(move || worker(arx, mtx));
        let run: Runner = Arc::new(|line: &str, current: Option<&str>| {
            shell::run_typed(line, &commands::Machine { current: current.map(String::from) }, &crate::jazari::dashboard::presence, NO_CHECK)
        });
        let mut v = Self::with(atx, mrx, reply_tx, run, crate::jazari::dashboard::presence_available());
        v.control = SupervisorControl::real();
        let (ctx, crx) = channel();
        let (poke, poked) = channel();
        std::thread::spawn(move || connections_worker(poked, ctx, &crate::jazari::connections::gather));
        (v.conn_rx, v.conn_poke) = (Some(crx), Some(poke));
        v.unpark();
        v
    }

    fn with(tx: Sender<Action>, rx: Receiver<Msg>, reply_tx: Sender<Msg>, run: Runner, checks: bool) -> Self {
        BuildView {
            snap: Snapshot::default(),
            error: None,
            loaded: false,
            focus: Pane::Needs,
            sel_needs: 0,
            sel_product: 0,
            sel_task: 0,
            sel_sessions: 0,
            details: false,
            shown: None,
            more: false,
            scroll: 0,
            scroll_max: std::cell::Cell::new(0),
            input: None,
            pending: None,
            busy: None,
            note: None,
            checks,
            line: Editor::default(),
            line_open: false,
            line_plain: false,
            line_product: None,
            running: None,
            sent: None,
            reply: None,
            conn: None,
            conn_open: false,
            conn_scroll: 0,
            conn_scroll_max: std::cell::Cell::new(0),
            conn_rx: None,
            conn_poke: None,
            last_alive: false,
            job: None,
            job_rx: None,
            control: SupervisorControl {
                presence: Arc::new(|_| Presence::Unavailable),
                start: Arc::new(|| Err("no supervisor here".into())),
                stop: Arc::new(|| Err("no supervisor here".into())),
            },
            parked_job: &PARKED_JOB,
            chat: None,
            talk: Arc::new(crate::chat_view::Live),
            run,
            tx,
            reply_tx,
            rx,
            late: None,
            parked: &PARKED,
            docked_sent: false,
            docked_result: None,
        }
    }

    /// Leaves a running command line for the next Build view: its reply channel, what was typed,
    /// and the status line.
    fn park(&mut self) {
        if let Some(job) = self.job.take() {
            *self.parked_job.lock().unwrap_or_else(|e| e.into_inner()) = Some((job, self.job_rx.take()));
        }
        let Some(running) = self.running.take() else { return };
        let rx = self.late.take().unwrap_or_else(|| std::mem::replace(&mut self.rx, channel().1));
        let parked = Parked { rx, sent: self.sent.take(), running };
        *self.parked.lock().unwrap_or_else(|e| e.into_inner()) = Some(parked);
    }

    /// Takes the command line that an earlier Build view left running. It runs on here, and its
    /// reply shows when it arrives.
    fn unpark(&mut self) {
        if let Some((job, rx)) = self.parked_job.lock().unwrap_or_else(|e| e.into_inner()).take() {
            (self.job, self.job_rx) = (Some(job), rx);
        }
        let Some(p) = self.parked.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        (self.late, self.sent, self.running) = (Some(p.rx), p.sent, Some(p.running));
    }

    fn on_command_reply(&mut self, line: String, outcome: Outcome) {
        self.running = None;
        let sent = self.sent.take();
        match outcome {
            Outcome::Quit => self.note = Some(Ok(QUIT.into())),
            Outcome::Reply(r) => self.show_reply(line, r, sent),
        }
    }

    pub fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Snapshot(Ok(s)) => {
                    if !self.loaded && s.needs_you().is_empty() {
                        self.focus = Pane::Products;
                    }
                    // A reload can add, remove or reorder rows: the selection stays on the same
                    // product and task, not on the same row.
                    let needs = self.snap.needs_you().get(self.sel_needs).map(|t| t.id);
                    let product = self.product().map(|p| p.name.clone());
                    let task = self.product_tasks().get(self.sel_task).map(|t| t.id);
                    self.snap = s;
                    self.error = None;
                    self.loaded = true;
                    if let Some(i) = needs.and_then(|id| self.snap.needs_you().iter().position(|t| t.id == id)) {
                        self.sel_needs = i;
                    }
                    if let Some(i) = product.and_then(|name| self.snap.products.iter().position(|p| p.name == name)) {
                        self.sel_product = i;
                    }
                    if let Some(i) = task.and_then(|id| self.product_tasks().iter().position(|t| t.id == id)) {
                        self.sel_task = i;
                    }
                    self.clamp();
                    // A stop is done when the heartbeat ends.
                    if !self.snap.supervisor && matches!(self.job, Some(SupervisorJob::Stopping { .. })) && self.job_rx.is_none() {
                        self.job = None;
                    }
                }
                Msg::Snapshot(Err(e)) => {
                    self.error = Some(e);
                    self.loaded = true;
                }
                Msg::Done(result) => {
                    self.busy = None;
                    if std::mem::take(&mut self.docked_sent) {
                        self.docked_result = Some(result.clone());
                    }
                    if result.is_ok() {
                        self.input = None;
                    }
                    self.note = Some(result);
                }
                Msg::Reply(line, outcome) => self.on_command_reply(line, outcome),
            }
        }
        // The earlier view's channel also carries its old store readings: only the reply counts.
        while let Some(rx) = &self.late {
            match rx.try_recv() {
                Ok(Msg::Reply(line, outcome)) => {
                    self.late = None;
                    self.on_command_reply(line, outcome);
                }
                Ok(_) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    (self.late, self.running, self.sent) = (None, None, None);
                }
            }
        }
        self.tick_job();
        self.tick_connections();
        // chat view: its replies, and the task's state from the lists.
        if let Some(chat) = self.chat.as_mut() {
            chat.tick(&self.snap);
        }
        self.after_chat();
    }

    /// Takes the last reading of the connections, and asks for a new one when the supervisor
    /// started or stopped.
    fn tick_connections(&mut self) {
        if let Some(rx) = &self.conn_rx
            && let Some(c) = rx.try_iter().last()
        {
            self.conn = Some(c);
        }
        if self.snap.supervisor != self.last_alive {
            self.last_alive = self.snap.supervisor;
            self.refresh_connections();
        }
    }

    fn refresh_connections(&self) {
        if let Some(poke) = &self.conn_poke {
            let _ = poke.send(());
        }
    }

    /// The keys of the open connections box. False passes the key on to the view.
    fn on_connections_key(&mut self, code: KeyCode) -> bool {
        let max = self.conn_scroll_max.get();
        let by = |s: u16, d: i32| (i32::from(s) + d).clamp(0, i32::from(max)) as u16;
        match code {
            KeyCode::Esc | KeyCode::Char('q' | 'L') => (self.conn_open, self.conn_scroll) = (false, 0),
            KeyCode::Down | KeyCode::Char('j') => self.conn_scroll = by(self.conn_scroll, 1),
            KeyCode::Up | KeyCode::Char('k') => self.conn_scroll = by(self.conn_scroll, -1),
            KeyCode::Char('J') => self.conn_scroll = by(self.conn_scroll, crate::keys::SCROLL_STEP),
            KeyCode::Char('K') => self.conn_scroll = by(self.conn_scroll, -crate::keys::SCROLL_STEP),
            KeyCode::PageDown | KeyCode::Char(' ') => self.conn_scroll = by(self.conn_scroll, PAGE.into()),
            KeyCode::PageUp => self.conn_scroll = by(self.conn_scroll, -i32::from(PAGE)),
            KeyCode::Char('g') => self.conn_scroll = 0,
            KeyCode::Char('G') => self.conn_scroll = max,
            KeyCode::Char('r') => self.refresh_connections(),
            // These work with the box open. `/` closes it first.
            KeyCode::Char('/') => (self.conn_open, self.conn_scroll) = (false, 0),
            KeyCode::Char('S') => return false,
            _ => {}
        }
        code != KeyCode::Char('/')
    }

    // chat view: opens the discussion that `about` names. `current` is the product that
    // `About::Current` uses.
    fn open_chat(&mut self, about: About, first: Option<String>, current: Option<String>) {
        let ctx = Ctx { products: self.snap.products.iter().map(|p| p.name.clone()).collect(), current };
        self.chat = Some(crate::chat_view::ChatView::open(about, first, ctx, self.checks, self.talk.clone(), self.run.clone()));
        self.note = None;
    }

    // chat view: the mouse wheel scrolls its transcript. True when the chat took the wheel.
    pub fn on_wheel(&mut self, down: bool) -> bool {
        let Some(chat) = self.chat.as_mut() else { return false };
        chat.on_wheel(down);
        true
    }

    // chat view: closes it when it asked to, and shows its last note in the status line.
    fn after_chat(&mut self) {
        if let Some(chat) = self.chat.take_if(|c| c.leave)
            && let Some(note) = chat.parting
        {
            self.note = Some(note);
        }
    }

    fn clamp(&mut self) {
        let last = |n: usize| n.saturating_sub(1);
        self.sel_needs = self.sel_needs.min(last(self.snap.needs_you().len()));
        self.sel_product = self.sel_product.min(last(self.snap.products.len()));
        self.sel_task = self.sel_task.min(last(self.product_tasks().len()));
        self.sel_sessions = self.sel_sessions.min(last(self.snap.sessions.waiting.len()));
        if self.focus == Pane::Sessions && self.snap.sessions.waiting.is_empty() {
            self.focus = Pane::Needs;
        }
    }

    /// The selected request from a session that waits for a confirmation.
    pub fn request(&self) -> Option<&crate::jazari::ledger::Message> {
        (self.focus == Pane::Sessions).then(|| self.snap.sessions.waiting.get(self.sel_sessions)).flatten()
    }

    pub fn product(&self) -> Option<&crate::jazari::dashboard::ProductRow> {
        self.snap.products.get(self.sel_product)
    }

    pub fn product_tasks(&self) -> Vec<&TaskRow> {
        self.product().map(|p| self.snap.tasks_of(&p.name)).unwrap_or_default()
    }

    /// The task the keys act on: the one the open details show, else the selected one in Needs
    /// you or in Tasks.
    pub fn task(&self) -> Option<&TaskRow> {
        if self.details
            && let Some(id) = self.shown
        {
            return self.snap.tasks.iter().find(|t| t.id == id);
        }
        match self.focus {
            Pane::Needs => self.snap.needs_you().get(self.sel_needs).copied(),
            Pane::Tasks => self.product_tasks().get(self.sel_task).copied(),
            Pane::Products | Pane::Sessions => None,
        }
    }

    fn send(&mut self, a: Action) {
        if a.requires_presence() && !self.checks {
            self.note = Some(Err(NO_CHECK.into()));
            return;
        }
        let touch_id = matches!(a, Action::ConfirmRequest { code: None, .. }) || a.needs_presence();
        self.busy = Some(if touch_id && self.checks { PRESENCE.into() } else { "Sending…".into() });
        self.note = None;
        let _ = self.tx.send(a);
    }

    /// Opens the connections box over the panes (`/connections`).
    pub fn open_connections(&mut self) {
        (self.conn_open, self.conn_scroll) = (true, 0);
        self.refresh_connections();
    }

    /// Sends the answer, pick, approval or deny of the dashboard's docked question box, the same
    /// way as the view's own keys: the presence check, the actions log, and "Already answered in
    /// Telegram" all apply. False when it can't be sent now; `docked_result` then says why.
    pub fn answer_docked(&mut self, a: Action) -> bool {
        if self.busy.is_some() {
            self.docked_result = Some(Err("Another answer is still being sent.".into()));
            return false;
        }
        if a.requires_presence() && !self.checks {
            self.docked_result = Some(Err(NO_CHECK.into()));
            return false;
        }
        self.send(a);
        self.docked_sent = true;
        true
    }

    /// Opens an input box.
    fn ask(&mut self, kind: InputKind) {
        self.input = Some(Input { kind, text: TextBox::default() });
        self.note = None;
    }

    fn confirm(&mut self, action: Action, prompt: String) {
        if action.requires_presence() && !self.checks {
            self.note = Some(Err(NO_CHECK.into()));
            return;
        }
        self.pending = Some(Pending { what: Confirm::Write(action), prompt });
    }

    /// What the supervisor does: the heartbeat, or a start or stop in progress.
    pub fn supervisor(&self) -> SupervisorState {
        match &self.job {
            Some(SupervisorJob::Starting) => SupervisorState::Starting,
            Some(SupervisorJob::Stopping { tasks }) if self.snap.supervisor => SupervisorState::Stopping { tasks: tasks.clone() },
            _ if self.snap.supervisor => SupervisorState::Running,
            _ => SupervisorState::Stopped,
        }
    }

    /// Starts the stopped supervisor, which asks for Touch ID, or stops the running one at once.
    /// The dashboard's gate asked before a stop. False when the supervisor is busy starting or
    /// stopping, or is already in the state asked for.
    pub(crate) fn set_supervisor(&mut self, on: bool) -> bool {
        if self.job.is_some() {
            return false;
        }
        match (self.supervisor(), on) {
            (SupervisorState::Stopped, true) => self.start_supervisor(),
            (SupervisorState::Running, false) => {
                let tasks: Vec<i64> = self.snap.tasks.iter().filter(|t| t.status == "running").map(|t| t.id).collect();
                self.stop_supervisor(tasks);
            }
            _ => return false,
        }
        true
    }

    /// Whether the supervisor runs, so `S` asks to stop it.
    pub(crate) fn supervisor_running(&self) -> bool {
        self.supervisor() == SupervisorState::Running
    }

    /// `S`: starts the stopped supervisor, or asks before it stops the running one.
    fn on_supervisor_key(&mut self) {
        if self.job.is_some() {
            return;
        }
        match self.supervisor() {
            SupervisorState::Stopped => self.start_supervisor(),
            SupervisorState::Running => {
                let tasks: Vec<i64> = self.snap.tasks.iter().filter(|t| t.status == "running").map(|t| t.id).collect();
                let prompt = stop_prompt(&tasks);
                self.pending = Some(Pending { what: Confirm::StopSupervisor { tasks }, prompt });
            }
            SupervisorState::Starting | SupervisorState::Stopping { .. } => {}
        }
    }

    /// Asks for Touch ID or the Mac password, then starts the supervisor, on a thread. Without the
    /// check, it starts nothing and gives the command to run instead.
    fn start_supervisor(&mut self) {
        if !self.checks {
            self.note = Some(Err(NO_START.into()));
            return;
        }
        let (tx, rx) = channel();
        (self.job, self.job_rx, self.note) = (Some(SupervisorJob::Confirming), Some(rx), None);
        let control = self.control.clone();
        std::thread::spawn(move || {
            let done = match (control.presence)("start the supervisor") {
                Presence::Confirmed => {
                    let _ = tx.send(SupervisorMsg::Confirmed);
                    (control.start)()
                }
                Presence::Failed => Err(NOT_STARTED.into()),
                Presence::Unavailable => Err(NO_START.into()),
            };
            let _ = tx.send(SupervisorMsg::Done(done));
        });
    }

    /// Sends the stop on a thread. The view shows "stopping" until the heartbeat ends.
    fn stop_supervisor(&mut self, tasks: Vec<i64>) {
        let (tx, rx) = channel();
        (self.job, self.job_rx, self.note) = (Some(SupervisorJob::Stopping { tasks }), Some(rx), None);
        let stop = self.control.stop.clone();
        std::thread::spawn(move || {
            let _ = tx.send(SupervisorMsg::Done(stop()));
        });
    }

    /// Reads what the start or stop thread reported.
    fn tick_job(&mut self) {
        while let Some(rx) = &self.job_rx {
            let msg = match rx.try_recv() {
                Ok(msg) => msg,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                // The thread ended without a result.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    (self.job, self.job_rx) = (None, None);
                    return;
                }
            };
            match msg {
                SupervisorMsg::Confirmed => self.job = Some(SupervisorJob::Starting),
                SupervisorMsg::Done(result) => {
                    self.job_rx = None;
                    match (&self.job, &result) {
                        // The heartbeat is there: no wait for the next store reading.
                        (Some(SupervisorJob::Starting), Ok(_)) => (self.job, self.snap.supervisor) = (None, true),
                        (Some(SupervisorJob::Stopping { .. }), Ok(_)) if self.snap.supervisor => {}
                        _ => self.job = None,
                    }
                    self.note = Some(result);
                }
            }
        }
    }

    /// Opens the details of the selected task, at the top.
    fn open_details(&mut self) {
        // The selected row, not the task that the details show now.
        self.details = false;
        self.shown = self.task().map(|t| t.id);
        self.details = self.shown.is_some();
        (self.scroll, self.more) = (0, false);
    }

    fn close_details(&mut self) {
        (self.details, self.shown, self.scroll, self.more) = (false, None, 0, false);
    }

    /// Opens the details of a task that waits for the founder, selected in Needs you.
    pub fn show_waiting(&mut self, id: i64) {
        if let Some(i) = self.snap.needs_you().iter().position(|t| t.id == id) {
            (self.focus, self.sel_needs) = (Pane::Needs, i);
            self.open_details();
        }
    }

    fn scroll_by(&mut self, d: i32) {
        self.scroll = (i32::from(self.scroll) + d).clamp(0, self.scroll_max.get().into()) as u16;
    }

    fn move_by(&mut self, d: isize) {
        let len = match self.focus {
            Pane::Needs => self.snap.needs_you().len(),
            Pane::Products => self.snap.products.len(),
            Pane::Tasks => self.product_tasks().len(),
            Pane::Sessions => self.snap.sessions.waiting.len(),
        };
        let sel = match self.focus {
            Pane::Needs => &mut self.sel_needs,
            Pane::Products => &mut self.sel_product,
            Pane::Tasks => &mut self.sel_task,
            Pane::Sessions => &mut self.sel_sessions,
        };
        *sel = sel.saturating_add_signed(d).min(len.saturating_sub(1));
        if self.focus == Pane::Products {
            self.sel_task = 0;
        }
    }

    /// The product that the selection points at: the selected task's product, or the selected
    /// product.
    pub(crate) fn selected_product(&self) -> Option<String> {
        self.task().map(|t| t.product.clone()).or_else(|| self.product().map(|p| p.name.clone()))
    }

    /// The selected task's number, for a request that says "this task".
    pub(crate) fn selected_task(&self) -> Option<i64> {
        self.task().map(|t| t.id)
    }

    /// The product that commands use when they name none: the one selected when the command line
    /// opened, or else the stored current product.
    fn line_current(&self) -> Option<String> {
        self.line_product.clone().or_else(|| self.snap.current.clone())
    }

    /// The product names and the current product, as the command line's parser sees them.
    fn ctx(&self) -> Ctx {
        Ctx { products: self.snap.products.iter().map(|p| p.name.clone()).collect(), current: self.line_current() }
    }

    /// The command line's prompt: the product that commands use when they name none.
    pub fn prompt(&self) -> String {
        self.line_current().map(|c| format!("[{c}] ")).unwrap_or_default()
    }

    /// Opens the command line for the selected product. A selected question starts it with
    /// `/answer <task> `.
    fn open_line(&mut self) {
        self.line_product = self.selected_product();
        let start = match self.task().filter(|t| t.waits() && t.question.is_some()) {
            Some(t) => format!("/answer {} ", t.id),
            None => "/".into(),
        };
        self.line.reset(&start);
        self.line_open = true;
        self.line_plain = false;
        self.note = None;
    }

    /// Opens the command line empty, for a request in plain English such as "add my project".
    /// It runs like any line: plain text is read by one model call, and a slash command runs.
    pub fn open_ask(&mut self) {
        self.open_line();
        self.line.reset("");
        self.line_plain = true;
    }

    /// Scrolls what shows over the panes while a text box has the focus, where `J` and `K` are
    /// letters: the reply box, else the details. Shift+↑/↓ does it.
    fn scroll_while_typing(&mut self, key: KeyEvent) -> bool {
        let Some(d) = crate::keys::shift_scroll(key) else { return false };
        match self.reply.as_mut() {
            Some(r) => r.scroll_by(d),
            None if self.details => self.scroll_by(d),
            None => return false,
        }
        true
    }

    fn on_line_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.line_open = false;
            return;
        }
        if self.scroll_while_typing(key) {
            return;
        }
        match self.line.key(key) {
            Key::Submit(typed) => self.submit(typed),
            Key::Quit | Key::Interrupt => self.line_open = false,
            Key::None => {}
        }
    }

    /// Pasted text goes into the command line or the answer box, on one line.
    pub fn on_paste(&mut self, text: &str) {
        if let Some(chat) = self.chat.as_mut() {
            // chat view
            chat.on_paste(text);
        } else if self.line_open {
            self.line.paste(text);
        } else if let Some(input) = self.input.as_mut() {
            for c in text.chars() {
                input.text.on_key(KeyEvent::from(KeyCode::Char(if c == '\n' || c == '\r' { ' ' } else { c })));
            }
        }
    }

    /// Runs a typed line. A number, or y or n, picks a button of the reply box, as in the shell.
    fn submit(&mut self, typed: String) {
        let typed = typed.trim().to_string();
        if typed.is_empty() || typed == "/" {
            self.line_open = false;
            return;
        }
        let buttons = self.reply.as_ref().map(|r| r.buttons.clone()).unwrap_or_default();
        match shell::pick(&typed, &buttons) {
            Pick::AskNumber => {
                self.note = Some(Err("Type the number of your choice.".into()));
                self.line.reset("");
            }
            Pick::AskCode => {
                self.note = Some(Err(shell::CODE_PROMPT.into()));
                self.line.reset("");
            }
            Pick::Button(cmd) => self.run_line(cmd, Sent { typed, buttons }),
            Pick::Other => self.run_line(typed.clone(), Sent { typed, buttons: Vec::new() }),
        }
    }

    /// Sends a line to the runner's thread. A command that needs Touch ID or the Mac password is
    /// refused here when this computer can't ask for them, and the typed line stays to be changed.
    fn run_line(&mut self, line: String, sent: Sent) {
        if self.running.is_some() || self.busy.is_some() {
            self.note = Some(Err(STILL_RUNNING.into()));
            self.line.reset(&sent.typed);
            return;
        }
        let cmd = commands::parse(&line, &self.ctx());
        // chat view: /discuss opens it, and its text is the first message.
        if let Command::Discuss { about, text } = &cmd {
            self.line_open = false;
            let current = self.line_current();
            self.open_chat(about.clone(), text.clone(), current);
            return;
        }
        if cmd == Command::Quit {
            self.line_open = false;
            self.note = Some(Ok(QUIT.into()));
            return;
        }
        if cmd.requires_presence() && !self.checks {
            self.note = Some(Err(NO_CHECK.into()));
            self.line.reset(&sent.typed);
            self.line_open = true;
            return;
        }
        self.running = Some(match cmd {
            _ if cmd.needs_presence() && self.checks => PRESENCE.into(),
            Command::Plain(_) | Command::Ask(_) => "Reading your message. This can take up to 30 seconds…".into(),
            _ => format!("Running {}…", crate::hook::truncate(&line, 60)),
        });
        self.line_open = false;
        self.note = None;
        self.pending = None;
        self.sent = Some(sent);
        let (run, tx, current) = (self.run.clone(), self.reply_tx.clone(), self.line_current());
        std::thread::spawn(move || {
            let out = run(&line, current.as_deref());
            let _ = tx.send(Msg::Reply(line, out));
        });
    }

    /// Shows a reply: a short one in the status line, a long one or one with buttons in the reply
    /// box. After a failed command, what the founder typed comes back in the command line, to be
    /// changed. A failed button keeps the buttons, so the same number picks it again.
    fn show_reply(&mut self, line: String, mut r: Reply, sent: Option<Sent>) {
        let (typed, buttons) = sent.map(|s| (s.typed, s.buttons)).unwrap_or_else(|| (line.clone(), Vec::new()));
        if r.failed {
            self.line.reset(&typed);
            self.line_open = true;
            if r.buttons.is_empty() {
                r.buttons = buttons;
            }
        }
        // A request that waits for the authenticator code: the line opens, empty, for the code.
        let code = r.buttons.iter().any(|(_, cmd)| cmd.contains(crate::request::paths::CODE_SLOT));
        // A request in plain English that asks for a detail: the line opens again, empty, for it.
        if code || (self.line_plain && !r.failed && r.text.trim_end().ends_with('?')) {
            self.line.reset("");
            self.line_open = true;
        }
        if r.buttons.is_empty() && !r.text.contains('\n') && r.text.chars().count() <= SHORT_REPLY {
            self.reply = None;
            self.note = Some(if r.failed { Err(r.text) } else { Ok(r.text) });
        } else {
            self.note = None;
            self.reply = Some(ReplyBox { line, text: r.text, buttons: r.buttons, failed: r.failed, scroll: 0, width: Default::default() });
        }
    }

    /// The keys of the open reply box. False passes the key on to the view. The box covers the
    /// panes, so the keys that act on a selected task do nothing while it is open.
    fn on_reply_key(&mut self, code: KeyCode) -> bool {
        let Some(r) = self.reply.as_mut() else { return false };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => self.reply = None,
            KeyCode::Down | KeyCode::Char('j') => r.scroll_by(1),
            KeyCode::Up | KeyCode::Char('k') => r.scroll_by(-1),
            KeyCode::Char('J') => r.scroll_by(crate::keys::SCROLL_STEP),
            KeyCode::Char('K') => r.scroll_by(-crate::keys::SCROLL_STEP),
            KeyCode::PageDown | KeyCode::Char(' ') => r.scroll_by(PAGE.into()),
            KeyCode::PageUp => r.scroll_by(-i32::from(PAGE)),
            KeyCode::Char('g') => r.scroll = 0,
            KeyCode::Char('G') => r.scroll = r.last_row(),
            KeyCode::Char(c @ '1'..='9') if !shell::choices(&r.buttons).is_empty() => {
                let n = c as usize - '1' as usize;
                if let Some((_, cmd)) = shell::choices(&r.buttons).get(n) {
                    let (cmd, buttons) = (cmd.clone(), r.buttons.clone());
                    self.run_line(cmd, Sent { typed: c.to_string(), buttons });
                }
            }
            KeyCode::Char('0'..='9' | 'a' | 'y' | 'n' | 'd') => {}
            _ => return false,
        }
        true
    }

    /// Handles a key; false means the view should close.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        // chat view: it takes every key while it is open.
        if let Some(chat) = self.chat.as_mut() {
            chat.on_key(key);
            self.after_chat();
            return true;
        }
        if self.line_open {
            self.on_line_key(key);
            return true;
        }
        if self.input.is_some() {
            self.on_input_key(key);
            return true;
        }
        let KeyEvent { code, .. } = key;
        if let Some(p) = self.pending.take() {
            if code == KeyCode::Char('y') && self.busy.is_none() && self.running.is_none() {
                match p.what {
                    Confirm::Write(action) => self.send(action),
                    Confirm::StopSupervisor { tasks } => self.stop_supervisor(tasks),
                }
            }
            return true;
        }
        if self.conn_open && self.on_connections_key(code) {
            return true;
        }
        if self.on_reply_key(code) {
            return true;
        }
        match code {
            // Only esc and q go back; enter does nothing in the details.
            KeyCode::Esc | KeyCode::Char('q') if self.details => self.close_details(),
            KeyCode::Enter if self.details => {}
            // The same keys as session details in the dashboard: the arrows select, and the
            // details follow the selected task; J/K scroll them and g/G jump to the top or bottom.
            KeyCode::Down | KeyCode::Char('j') if self.details => {
                self.move_by(1);
                self.open_details();
            }
            KeyCode::Up | KeyCode::Char('k') if self.details => {
                self.move_by(-1);
                self.open_details();
            }
            KeyCode::Char('J') if self.details => self.scroll_by(crate::keys::SCROLL_STEP),
            KeyCode::Char('K') if self.details => self.scroll_by(-crate::keys::SCROLL_STEP),
            KeyCode::PageDown if self.details => self.scroll_by(PAGE.into()),
            KeyCode::PageUp if self.details => self.scroll_by(-i32::from(PAGE)),
            KeyCode::Char('i') | KeyCode::Right if self.details => (self.more, self.scroll) = (!self.more, 0),
            KeyCode::Char('g') if self.details => self.scroll = 0,
            KeyCode::Char('G') if self.details => self.scroll = self.scroll_max.get(),
            // A command line that still runs goes on, and the next Build view shows its reply.
            KeyCode::Esc | KeyCode::Char('q' | 'B') => {
                self.park();
                return false;
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Tab => {
                // "From sessions" takes the focus only while a request waits there.
                self.focus = match self.focus {
                    Pane::Needs => Pane::Products,
                    Pane::Products => Pane::Tasks,
                    Pane::Tasks if !self.snap.sessions.waiting.is_empty() => Pane::Sessions,
                    Pane::Tasks | Pane::Sessions => Pane::Needs,
                };
                self.close_details();
            }
            KeyCode::Enter => self.open_details(),
            KeyCode::Char('/') => self.open_line(),
            KeyCode::Char(':') => self.open_ask(),
            // chat view: c discusses the selected task, C the product.
            KeyCode::Char('c') => {
                if let Some(t) = self.task() {
                    let (id, product) = (t.id, t.product.clone());
                    self.open_chat(About::Task(id), None, Some(product));
                }
            }
            KeyCode::Char('C') => match self.selected_product().or_else(|| self.snap.current.clone()) {
                Some(p) => self.open_chat(About::Product(p.clone()), None, Some(p)),
                None => self.note = Some(Err("Select a product first.".into())),
            },
            _ if self.busy.is_some() || self.running.is_some() => {}
            KeyCode::Char('S') => self.on_supervisor_key(),
            KeyCode::Char('L') => (self.conn_open, self.conn_scroll) = (true, 0),
            KeyCode::Char('a') => {
                if let Some(t) = self.task().filter(|t| t.waits() && t.question.is_some()) {
                    let task = t.id;
                    self.ask(InputKind::Answer { task });
                }
            }
            // One key picks an option; then Touch ID confirms it, where this computer can ask.
            KeyCode::Char(c @ '1'..='4') => {
                if let Some(t) = self.task().filter(|t| t.waits()) {
                    let n = c as usize - '1' as usize;
                    if let Some(label) = t.options().get(n) {
                        let action = Action::Pick { task: t.id, label: label.clone() };
                        self.send(action);
                    }
                }
            }
            // A request from a session: y confirms it with Touch ID, or with the code where this
            // computer can't ask for Touch ID. n refuses it.
            KeyCode::Char(c @ ('y' | 'n')) if self.request().is_some() => {
                let Some(m) = self.request() else { return true };
                let (id, what) = (m.id, crate::hook::truncate(&m.text, 60));
                match c {
                    'y' if self.checks => self.send(Action::ConfirmRequest { id, code: None }),
                    'y' => self.ask(InputKind::Code { id }),
                    _ => self.pending = Some(Pending { what: Confirm::Write(Action::RefuseRequest { id }), prompt: format!("Refuse M{id}: {what}? y refuses it") }),
                }
            }
            // `d` is the old key for deny, kept for one release.
            KeyCode::Char(c @ ('y' | 'n' | 'd')) => {
                if let Some(t) = self.task().filter(|t| t.waits())
                    && let Some(what) = t.approval.clone()
                {
                    let (verb, action) = if c == 'y' { ("Approve", Action::Approve { task: t.id }) } else { ("Deny", Action::Deny { task: t.id }) };
                    let prompt = format!("{verb} #{}: {what}? y {}s", t.id, verb.to_lowercase());
                    self.confirm(action, prompt);
                }
            }
            _ => {}
        }
        true
    }

    fn on_input_key(&mut self, key: KeyEvent) {
        if self.scroll_while_typing(key) {
            return;
        }
        let Some(input) = self.input.as_mut() else { return };
        match key.code {
            KeyCode::Esc => self.input = None,
            KeyCode::Enter if self.busy.is_none() => {
                let text = input.text.text();
                if text.trim().is_empty() {
                    return;
                }
                let action = match input.kind.clone() {
                    InputKind::Answer { task } => Action::Answer { task, text },
                    InputKind::Code { id } => Action::ConfirmRequest { id, code: Some(text.trim().to_string()) },
                };
                self.send(action);
            }
            _ if self.busy.is_none() => {
                input.text.on_key(key);
            }
            _ => {}
        }
    }

    /// The line over the footer: a second press to confirm, an error, a write or a command in
    /// progress, or the last result. The bool is true for an error.
    pub fn status(&self) -> Option<(String, bool)> {
        if let Some(p) = &self.pending {
            return Some(match p.what {
                Confirm::Write(_) => (format!("{}, any other key cancels", p.prompt), false),
                Confirm::StopSupervisor { .. } => (p.prompt.clone(), false),
            });
        }
        if let Some(Err(e)) = &self.note {
            return Some((e.clone(), true));
        }
        if let Some(b) = self.running.as_ref().or(self.busy.as_ref()) {
            return Some((b.clone(), false));
        }
        if self.job == Some(SupervisorJob::Confirming) {
            return Some((PRESENCE.into(), false));
        }
        match &self.note {
            Some(Ok(t)) => Some((t.clone(), false)),
            Some(Err(e)) => Some((e.clone(), true)),
            None => None,
        }
    }

    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        // chat view
        if let Some(chat) = &self.chat {
            return chat.keys();
        }
        // Over a reply box or the details, Shift+↑/↓ scroll them while the text box has the keys.
        let scrolls = self.reply.is_some() || self.details;
        if self.line_open {
            let mut keys = vec![("enter", if self.line_plain { "send" } else { "run" }), ("↑↓", "earlier lines")];
            if scrolls {
                keys.push(("shift+↑↓", "scroll"));
            }
            keys.push(("esc", "close"));
            return keys;
        }
        if self.input.is_some() {
            let mut keys = vec![("enter", "send")];
            if scrolls {
                keys.push(("shift+↑↓", "scroll"));
            }
            keys.push(("esc", "cancel"));
            return keys;
        }
        if let Some(p) = &self.pending {
            return match p.what {
                Confirm::Write(_) => vec![("y", "confirm"), ("any key", "cancel")],
                Confirm::StopSupervisor { .. } => vec![("y", "stop supervisor"), ("any key", "keep it running")],
            };
        }
        if self.conn_open {
            return vec![("↑↓ J/K", "scroll"), ("r", "read again"), ("S", "supervisor"), ("L/q/esc", "close")];
        }
        if let Some(r) = &self.reply {
            let mut keys = vec![("↑↓ J/K", "scroll")];
            if !shell::choices(&r.buttons).is_empty() {
                keys.push(("1-9", "choose"));
            }
            keys.extend([(":", "ask"), ("/", "command"), ("q/esc", "close")]);
            return keys;
        }
        // `S` comes first while the supervisor is stopped, because no task starts without it. Then
        // the keys that act on a waiting task, so a narrow footer still shows them.
        let mut keys = Vec::new();
        let state = self.supervisor();
        if self.job.is_none() && state == SupervisorState::Stopped {
            keys.push(("S", "start supervisor"));
        }
        if self.request().is_some() {
            keys.extend([("y", "confirm"), ("n", "refuse")]);
        }
        if let Some(t) = self.task().filter(|t| t.waits()) {
            if t.question.is_some() {
                keys.extend([("1-4", "pick"), ("a", "answer")]);
            }
            if t.approval.is_some() {
                if self.checks {
                    keys.push(("y", "approve"));
                }
                keys.push(("n", "deny"));
            }
        }
        keys.push(("c/C", "discuss")); // chat view
        if self.details {
            keys.extend([("↑↓", "select"), ("J/K", "scroll details"), ("g/G", "top/bottom"), ("→", "more"), (":", "ask"), ("/", "command")]);
        } else {
            keys.extend([("↑↓", "select"), ("tab", "pane")]);
            if self.task().is_some() {
                keys.push(("enter", "details"));
            }
            keys.extend([(":", "ask"), ("/", "command")]);
        }
        if self.job.is_none() && state == SupervisorState::Running {
            keys.push(("S", "stop supervisor"));
        }
        keys.push(("L", "connections"));
        keys.push(if self.details { ("q/esc", "back to the list") } else { ("q/esc", "back") });
        keys
    }

    /// A view with one product and a running supervisor, for the drawing tests.
    #[cfg(test)]
    pub(crate) fn for_render() -> Self {
        let products = vec![crate::jazari::dashboard::ProductRow { name: "shop".into(), mode: "normal".into(), running: 0, blocked: 0, queued: 0 }];
        Self::for_tests(Snapshot { products, supervisor: true, exists: true, ..Snapshot::default() }, true).0
    }

    #[cfg(test)]
    pub(crate) fn for_tests(snap: Snapshot, checks: bool) -> (Self, Receiver<Action>, Sender<Msg>) {
        Self::for_tests_with(snap, checks, Arc::new(|_, _| panic!("no command line in this test")))
    }

    #[cfg(test)]
    fn for_tests_with(snap: Snapshot, checks: bool, run: Runner) -> (Self, Receiver<Action>, Sender<Msg>) {
        let (atx, arx) = channel();
        let (mtx, mrx) = channel();
        let mut v = Self::with(atx, mrx, mtx.clone(), run, checks);
        // Each test has its own place for a parked command line, apart from the dashboard's.
        v.parked = Box::leak(Box::new(Mutex::new(None)));
        mtx.send(Msg::Snapshot(Ok(snap))).unwrap();
        v.tick();
        (v, arx, mtx)
    }
}

/// The question before `S` stops the supervisor, naming the tasks that finish first.
pub fn stop_prompt(tasks: &[i64]) -> String {
    let ids: Vec<String> = tasks.iter().map(|id| format!("#{id}")).collect();
    let first = match ids.as_slice() {
        [] => "No task is running, and no new task starts.".to_string(),
        [one] => format!("Task {one} finishes first, and no new task starts."),
        many => format!("Tasks {} finish first, and no new task starts.", many.join(", ")),
    };
    format!("Stop the supervisor? {first} y stops it, any other key keeps it")
}

/// What the supervisor does now, for the "Now" line at the top of the Build view. `checks` says
/// whether `S` can start a stopped supervisor here.
pub fn now_line(snap: &Snapshot, state: &SupervisorState, checks: bool, now: f64) -> String {
    match state {
        SupervisorState::Stopped if checks => return "The supervisor is stopped, so no task starts. Type /supervisor start to start it.".into(),
        SupervisorState::Stopped => return "The supervisor is stopped, so no task starts. Run `jazari build supervisor` to start it.".into(),
        SupervisorState::Starting => return "Starting the supervisor: it checks the roles and the judges first. This can take a few minutes.".into(),
        SupervisorState::Stopping { tasks } => {
            let ids: Vec<String> = tasks.iter().map(|id| format!("#{id}")).collect();
            return match ids.as_slice() {
                [] => "Stopping the supervisor: no new task starts.".into(),
                [one] => format!("Stopping the supervisor: {one} finishes first, and no new task starts."),
                many => format!("Stopping the supervisor: {} finish first, and no new task starts.", many.join(", ")),
            };
        }
        SupervisorState::Running => {}
    }
    let running: Vec<&TaskRow> = snap.tasks.iter().filter(|t| t.status == "running").collect();
    match running.as_slice() {
        [t] => return format!("Working on #{} {} · {}: {} · {}", t.id, t.product, t.role, t.title, task_step(t, now)),
        [] => {}
        many => {
            let ids: Vec<String> = many.iter().map(|t| format!("#{} {}", t.id, t.product)).collect();
            return format!("Working on {} tasks: {}", many.len(), ids.join(", "));
        }
    }
    let queued = snap.tasks.iter().filter(|t| t.status == "queued").count();
    let waiting = snap.needs_you().len();
    // The limits line ends with what jazari would do now: "jazari would wait: <reason>".
    let wait = snap.limits.rsplit(" · ").next().and_then(|l| l.strip_prefix("jazari would wait: "));
    match (queued, wait) {
        (0, _) if waiting > 0 => format!("Waiting for you: {waiting} {} your answer or approval. No other task is queued.", if waiting == 1 { "task needs" } else { "tasks need" }),
        (0, _) => "Idle: no task is queued.".into(),
        (_, Some(reason)) => format!("Waiting before the next of {queued} queued {}: {reason}", if queued == 1 { "task" } else { "tasks" }),
        _ => format!("Starting the next of {queued} queued {}.", if queued == 1 { "task" } else { "tasks" }),
    }
}

/// The current step of a running task, or why a blocked or failed task stopped. Empty for the
/// other tasks.
pub fn task_step(t: &TaskRow, now: f64) -> String {
    let first = |s: &str| s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    match t.status.as_str() {
        "running" => {
            let mut parts: Vec<String> = Vec::new();
            match t.kind.as_str() {
                "work" => parts.push("building".into()),
                "review" => parts.push("reviewing".into()),
                "eval" => parts.push("evaluating".into()),
                "" | "unknown" => {}
                other => parts.push(other.into()),
            }
            if t.round > 0 {
                parts.push(format!("round {}", t.round));
            }
            // A failed run counts one attempt, so this run is the next try.
            if t.attempts > 0 {
                parts.push(format!("try {}", t.attempts + 1));
            }
            if let Some((label, _)) = t.model_why.as_deref().and_then(|w| w.split_once(": ")) {
                parts.push(label.to_string());
            }
            parts.push(format!("running for {}", crate::ui::fmt_duration(now - t.updated)));
            parts.join(", ")
        }
        "blocked" => match (&t.approval, &t.question) {
            (Some(a), _) => format!("waits for your approval: {a}"),
            (None, Some(q)) => format!("waits for your answer: {}", first(q)),
            _ if !t.summary.trim().is_empty() => first(&t.summary),
            _ => "blocked, with no reason given".into(),
        },
        "failed" if !t.summary.trim().is_empty() => first(&t.summary),
        "failed" => "failed, with no reason given".into(),
        // The model the task will run with and why, or why it waits for its model.
        "queued" => t.model_why.clone().unwrap_or_default(),
        _ => String::new(),
    }
}

/// The status line when a key waits for the command line that runs now.
const STILL_RUNNING: &str = "A command is still running. Wait for its reply.";
/// The status line while a write or a command waits for the presence check.
const PRESENCE: &str = "Waiting for Touch ID or the Mac password…";
/// The status line when `S` can't start the supervisor, because this computer can't ask for the
/// presence check.
const NO_START: &str = "Not started: this needs Touch ID or the Mac password. Run `jazari build supervisor` in a terminal that stays open instead.";
/// The status line when the presence check before a start failed or was cancelled.
const NOT_STARTED: &str = "Not started: the presence check failed or was cancelled.";
/// The reply to `/quit` in the Build view.
const QUIT: &str = "/quit leaves the build shell. Esc, q or B leaves the Build view.";

/// Counts the build questions and approvals that wait for the founder, for the List view, and
/// reads Telegram control and the requests from sessions, for the header. It reads the store every
/// [`COUNT_EVERY`] on its own thread, and only when the store exists.
pub struct Watch {
    rx: Receiver<Count>,
    pub waiting: usize,
    /// Away mode and the lock, as of the last reading.
    pub phone: Option<crate::instruct::Phone>,
    /// Requests from sessions that wait for the founder's confirmation.
    pub requests: usize,
}

/// One reading of [`Watch`].
struct Count {
    waiting: usize,
    phone: Option<crate::instruct::Phone>,
    requests: usize,
}

const COUNT_EVERY: Duration = Duration::from_secs(10);

impl Watch {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut db: Option<Db> = None;
            loop {
                if db.is_none() && Db::exists() {
                    db = Db::open().ok();
                }
                // The dashboard also ends temporary setting changes, for when no supervisor runs.
                let _ = crate::request::settings::restore_machine(crate::now());
                let waiting = db.as_ref().and_then(|d| d.waiting().ok()).unwrap_or(0);
                let gate = db.as_ref().and_then(|d| d.gate(crate::now()).ok());
                let count = Count { waiting, requests: gate.as_ref().map_or(0, |g| g.1), phone: gate.map(|g| g.0) };
                if tx.send(count).is_err() {
                    return;
                }
                std::thread::sleep(COUNT_EVERY);
            }
        });
        Watch { rx, waiting: 0, phone: None, requests: 0 }
    }

    pub fn poll(&mut self) {
        if let Some(c) = self.rx.try_iter().last() {
            (self.waiting, self.phone, self.requests) = (c.waiting, c.phone, c.requests);
        }
    }
}

impl BuildView {
    /// Whether the view holds a box, the command line or a second press that a stray key or wheel
    /// scroll shouldn't type into or confirm.
    pub fn asking(&self) -> bool {
        self.input.is_some() || self.pending.is_some() || self.line_open || self.chat.is_some()
    }

    /// Whether a box, the command line, a y/n or the connections window of the view has the keys,
    /// so the dashboard's input field hides.
    pub fn owns_keys(&self) -> bool {
        self.asking() || self.conn_open
    }
}

/// Reads the connections now and then, and again each time `poke` gets a message. It ends when
/// the Build view closes. `gather` can block, which is why this has its own thread.
fn connections_worker(poke: Receiver<()>, out: Sender<Connections>, gather: &dyn Fn() -> Connections) {
    loop {
        if out.send(gather()).is_err() {
            return;
        }
        match poke.recv_timeout(CONNECTIONS_EVERY) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Reads the store every [`REFRESH`] and after each write, and runs the writes. The store is
/// opened only when it exists or a write needs it, so looking at the view creates nothing.
fn worker(actions: Receiver<Action>, out: Sender<Msg>) {
    run_worker(actions, out, &Db::exists, &Db::open, &crate::jazari::dashboard::presence)
}

fn run_worker(actions: Receiver<Action>, out: Sender<Msg>, exists: &dyn Fn() -> bool, open: &dyn Fn() -> anyhow::Result<Db>, presence: &dyn Fn(&str) -> Presence) {
    let mut db: Option<Db> = None;
    loop {
        if db.is_none() && exists() {
            db = open().ok();
        }
        let snap = match &db {
            Some(d) => d.snapshot(crate::now()).map_err(|e| e.to_string()),
            None => Ok(Snapshot::default()),
        };
        if out.send(Msg::Snapshot(snap)).is_err() {
            return;
        }
        match actions.recv_timeout(REFRESH) {
            Ok(a) => {
                if db.is_none() {
                    match open() {
                        Ok(d) => db = Some(d),
                        Err(e) => {
                            let _ = out.send(Msg::Done(Err(e.to_string())));
                            continue;
                        }
                    }
                }
                let result = db.as_ref().map(|d| d.run(&a, presence)).unwrap_or_else(|| Err("jazari's store isn't open".into()));
                if out.send(Msg::Done(result)).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::dashboard::ProductRow;
    use ratatui::crossterm::event::KeyModifiers;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn row(id: i64, status: &str, question: Option<&str>, approval: Option<&str>) -> TaskRow {
        TaskRow {
            id,
            product: "shop".into(),
            role: "engineer".into(),
            title: format!("task {id}"),
            status: status.into(),
            summary: String::new(),
            brief: String::new(),
            branch: None,
            question: question.map(str::to_string),
            approval: approval.map(str::to_string),
            answered_by: None,
            answered: None,
            updated: 0.0,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        }
    }

    fn snap() -> Snapshot {
        Snapshot {
            products: vec![ProductRow { name: "shop".into(), mode: "normal".into(), running: 0, blocked: 2, queued: 1 }],
            tasks: vec![
                row(7, "blocked", Some("Which provider?\n1. Twilio: reliable\n2. MessageBird: cheap\nRecommended: Twilio"), None),
                row(3, "blocked", None, Some("deploy: to production")),
                row(9, "queued", None, None),
            ],
            limits: "5-hour 10% used".into(),
            supervisor: true,
            current: Some("shop".into()),
            exists: true,
            sessions: Default::default(),
        }
    }

    #[test]
    fn the_now_line_says_what_the_supervisor_does() {
        let now_line = |s: &Snapshot, now: f64| now_line(s, &if s.supervisor { SupervisorState::Running } else { SupervisorState::Stopped }, true, now);
        let mut s = snap();
        s.limits = "5-hour 10% used · jazari would wait: the 5-hour limit is used up".into();
        assert_eq!(now_line(&s, 0.0), "Waiting before the next of 1 queued task: the 5-hour limit is used up");
        s.limits = "5-hour 10% used · jazari would start a task now".into();
        assert_eq!(now_line(&s, 0.0), "Starting the next of 1 queued task.");
        s.tasks.retain(|t| t.status != "queued");
        assert!(now_line(&s, 0.0).starts_with("Waiting for you: 2 tasks need"));
        s.tasks.clear();
        assert_eq!(now_line(&s, 0.0), "Idle: no task is queued.");
        s.tasks.push(TaskRow { updated: 100.0, ..row(12, "running", None, None) });
        assert_eq!(now_line(&s, 340.0), "Working on #12 shop · engineer: task 12 · building, running for 4m");
        s.supervisor = false;
        assert!(now_line(&s, 0.0).starts_with("The supervisor is stopped"));
    }

    #[test]
    fn each_task_shows_its_step_or_why_it_stopped() {
        assert_eq!(task_step(&TaskRow { updated: 0.0, ..row(1, "running", None, None) }, 7200.0), "building, running for 2h");
        let review = TaskRow { kind: "review".into(), round: 2, attempts: 1, updated: 60.0, ..row(1, "running", None, None) };
        assert_eq!(task_step(&review, 100.0), "reviewing, round 2, try 2, running for 40s");
        assert_eq!(task_step(&row(2, "blocked", None, Some("deploy: to production")), 0.0), "waits for your approval: deploy: to production");
        assert_eq!(task_step(&row(3, "blocked", Some("\nWhich provider?\n1. Twilio"), None), 0.0), "waits for your answer: Which provider?");
        assert_eq!(task_step(&TaskRow { summary: "tests fail on CI\nlog: …".into(), ..row(4, "failed", None, None) }, 0.0), "tests fail on CI");
        assert_eq!(task_step(&row(5, "failed", None, None), 0.0), "failed, with no reason given");
        assert_eq!(task_step(&TaskRow { summary: "set aside until the founder says how to go on".into(), ..row(6, "blocked", None, None) }, 0.0), "set aside until the founder says how to go on");
        assert_eq!(task_step(&row(7, "queued", None, None), 0.0), "");
        let auth = || Some("Opus · high: touches auth".to_string());
        assert_eq!(task_step(&TaskRow { model_why: auth(), ..row(8, "queued", None, None) }, 0.0), "Opus · high: touches auth");
        let paused = Some("paused: Opus needed, 5h window resets in 1h 20m".to_string());
        assert_eq!(task_step(&TaskRow { model_why: paused, ..row(9, "queued", None, None) }, 0.0), "paused: Opus needed, 5h window resets in 1h 20m");
        assert_eq!(task_step(&TaskRow { model_why: auth(), updated: 0.0, ..row(10, "running", None, None) }, 60.0), "building, Opus · high, running for 1m");
    }

    #[test]
    fn the_build_view_shows_the_now_line_and_the_reasons_at_both_sizes() {
        let mut s = snap();
        s.tasks.push(TaskRow { summary: "tests fail on CI".into(), ..row(11, "failed", None, None) });
        let (mut v, _, _) = BuildView::for_tests(s, true);
        v.focus = Pane::Tasks;
        for (w, h) in [(182, 37), (110, 33)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| crate::build_ui::draw(f, f.area(), &v)).unwrap();
            let buf = term.backend().buffer();
            let rows: Vec<String> = (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect()).collect();
            let all = rows.join("\n");
            assert!(rows[1].contains(" Now Starting the next of 1 queued task."), "{w}x{h}: {}", rows[1]);
            for needle in ["· waits for your approval: deploy", "· waits for your answer: Which", "· tests fail on CI"] {
                assert!(all.contains(needle), "{w}x{h}: {needle} missing\n{all}");
            }
        }
    }

    fn sent(rx: &Receiver<Action>) -> Vec<Action> {
        rx.try_iter().collect()
    }

    #[test]
    fn needs_you_comes_first_and_lists_the_oldest_task_first() {
        let (v, _, _) = BuildView::for_tests(snap(), true);
        assert_eq!(v.focus, Pane::Needs);
        assert_eq!(v.task().map(|t| t.id), Some(3));
    }

    #[test]
    fn open_details_stay_on_their_task_and_capital_j_k_scroll_them() {
        let (mut v, _, tx) = BuildView::for_tests(snap(), true);
        v.on_key(code(KeyCode::Down));
        assert_eq!(v.task().map(|t| t.id), Some(7));
        v.on_key(code(KeyCode::Enter));
        assert!(v.details && v.keys().contains(&("J/K", "scroll details")));
        v.scroll_max.set(5);
        v.on_key(key('J'));
        assert_eq!((v.scroll, v.task().map(|t| t.id)), (3, Some(7)), "J scrolls and keeps the task");
        v.on_key(key('J'));
        assert_eq!(v.scroll, 5, "scrolling stops at the last row");
        v.on_key(key('g'));
        assert_eq!(v.scroll, 0);
        v.on_key(key('G'));
        assert_eq!(v.scroll, 5);
        // A reload adds a task that waits and comes first: the details stay on #7.
        let mut more = snap();
        more.tasks.push(row(1, "blocked", Some("Which name?"), None));
        tx.send(Msg::Snapshot(Ok(more))).unwrap();
        v.tick();
        assert_eq!(v.task().map(|t| t.id), Some(7));
        // The arrows select another task, and the details follow it from the top.
        v.on_key(code(KeyCode::Up));
        assert_eq!((v.details, v.scroll, v.task().map(|t| t.id)), (true, 0, Some(3)));
        v.on_key(code(KeyCode::Down));
        v.on_key(code(KeyCode::Esc));
        assert!(!v.details && v.scroll == 0);
        assert_eq!(v.task().map(|t| t.id), Some(7), "the list selection followed the task to its new row");
    }

    #[test]
    fn a_summary_that_is_the_question_shows_once() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut s = snap();
        s.tasks[0].summary = "I added a test for the stderr change.".into();
        s.tasks[0].question = Some(s.tasks[0].summary.clone());
        let (mut v, _, tx) = BuildView::for_tests(s.clone(), true);
        v.on_key(code(KeyCode::Down));
        v.on_key(code(KeyCode::Enter));
        let shown = |v: &BuildView| {
            let mut t = Terminal::new(TestBackend::new(110, 33)).unwrap();
            t.draw(|f| crate::build_ui::draw(f, f.area(), v)).unwrap();
            let buf = t.backend().buffer().clone();
            (0..33).map(|y| (0..110).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        assert_eq!(shown(&v).matches("stderr change").count(), 2, "the Needs you row and the question, but no summary");
        s.tasks[0].question = Some("Which provider?".into());
        tx.send(Msg::Snapshot(Ok(s))).unwrap();
        v.tick();
        assert_eq!(shown(&v).matches("stderr change").count(), 0, "a different question leaves the summary to the full view");
        v.on_key(key('i'));
        assert_eq!(shown(&v).matches("stderr change").count(), 1, "i shows the summary");
        v.on_key(code(KeyCode::Right));
        assert!(!v.more, "→ hides it again");
    }

    #[test]
    fn an_approval_or_a_deny_asks_and_only_y_confirms() {
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        v.on_key(key('y'));
        assert_eq!(v.status().unwrap().0, "Approve #3: deploy: to production? y approves, any other key cancels");
        assert_eq!(v.keys(), vec![("y", "confirm"), ("any key", "cancel")]);
        v.on_key(key('n'));
        assert!(sent(&rx).is_empty() && v.pending.is_none(), "any other key cancels");
        v.on_key(key('n'));
        assert!(v.status().unwrap().0.starts_with("Deny #3"));
        v.on_key(key('n'));
        assert!(sent(&rx).is_empty(), "the same key again does not confirm");
        v.on_key(key('y'));
        v.on_key(key('y'));
        assert_eq!(sent(&rx), vec![Action::Approve { task: 3 }]);
    }

    /// A snapshot with one request from a session that waits for the founder, and one halted thread.
    fn snap_with_request() -> Snapshot {
        use crate::jazari::ledger::{self, SessionIncoming};
        let store = crate::jazari::store::Store::memory();
        let now = 1_000_000.0;
        let m = SessionIncoming { direction: "in", peer: "3f2a91c0-1111", thread: "task:3", tier: 2, proof: "none", kind: "approval", product: None, task: Some(3), text: "/approve 3", expires: None, reply_to: None };
        let id = ledger::session_message(&store, &m, now).unwrap();
        ledger::awaiting_confirm(&store, id, "waits for your code", now + 900.0, now).unwrap();
        ledger::halt(&store, "task:9", "10 instructions on task:9 in an hour", now).unwrap();
        Snapshot { sessions: crate::jazari::dashboard::FromSessions::read(&store, now).unwrap(), ..snap() }
    }

    #[test]
    fn a_request_from_a_session_is_confirmed_with_touch_id_or_the_code_and_refused_with_n() {
        let (mut v, rx, _) = BuildView::for_tests(snap_with_request(), true);
        assert_eq!(v.snap.sessions.halted.len(), 1);
        let id = v.snap.sessions.waiting[0].id;
        // Tab reaches "From sessions" after the tasks, while a request waits there.
        for _ in 0..3 {
            v.on_key(code(KeyCode::Tab));
        }
        assert_eq!(v.focus, Pane::Sessions);
        assert!(v.keys().contains(&("y", "confirm")) && v.keys().contains(&("n", "refuse")));
        v.on_key(key('y'));
        assert_eq!(sent(&rx), vec![Action::ConfirmRequest { id, code: None }]);
        assert_eq!(v.status().unwrap().0, PRESENCE);
        v.busy = None;
        v.on_key(key('n'));
        assert!(v.status().unwrap().0.starts_with(&format!("Refuse M{id}: /approve 3?")));
        v.on_key(key('y'));
        assert_eq!(sent(&rx), vec![Action::RefuseRequest { id }]);
        // Without Touch ID, y opens a box for the code from the authenticator app.
        let (mut v, rx, _) = BuildView::for_tests(snap_with_request(), false);
        (v.focus, v.sel_sessions) = (Pane::Sessions, 0);
        v.on_key(key('y'));
        assert_eq!(v.input.as_ref().map(|i| i.kind.clone()), Some(InputKind::Code { id }));
        for c in "123456".chars() {
            v.on_key(key(c));
        }
        v.on_key(code(KeyCode::Enter));
        assert_eq!(sent(&rx), vec![Action::ConfirmRequest { id, code: Some("123456".into()) }]);
    }

    #[test]
    fn tab_skips_from_sessions_when_no_request_waits() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        for _ in 0..3 {
            v.on_key(code(KeyCode::Tab));
        }
        assert_eq!(v.focus, Pane::Needs);
    }

    #[test]
    fn d_still_denies_for_one_release() {
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        v.on_key(key('d'));
        v.on_key(key('y'));
        assert_eq!(sent(&rx), vec![Action::Deny { task: 3 }]);
        assert!(!v.keys().iter().any(|(k, _)| *k == "d"), "the footer names only n");
    }

    #[test]
    fn one_digit_picks_an_offered_option() {
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        v.on_key(key('j'));
        assert_eq!(v.keys()[..2], [("1-4", "pick"), ("a", "answer")]);
        v.on_key(key('2'));
        assert_eq!(sent(&rx), vec![Action::Pick { task: 7, label: "MessageBird".into() }]);
        assert_eq!(v.status(), Some((PRESENCE.into(), false)), "then Touch ID confirms it");
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        v.on_key(key('j'));
        v.on_key(key('4'));
        assert!(sent(&rx).is_empty() && v.pending.is_none(), "no fourth option");
    }

    #[test]
    fn enter_never_closes_the_details_and_q_goes_back_one_level() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        v.on_key(code(KeyCode::Enter));
        assert!(v.details);
        v.on_key(code(KeyCode::Enter));
        assert!(v.details, "enter does nothing in the details");
        assert!(v.on_key(key('q')));
        assert!(!v.details, "q closes the details first");
        assert!(!v.on_key(key('q')), "then q leaves the view");
    }

    #[test]
    fn a_typed_answer_stays_in_the_box_until_it_is_accepted() {
        let (mut v, rx, tx) = BuildView::for_tests(snap(), true);
        v.on_key(key('j'));
        v.on_key(key('a'));
        for c in "override: we have a captcha".chars() {
            v.on_key(key(c));
        }
        v.on_key(code(KeyCode::Enter));
        assert_eq!(sent(&rx), vec![Action::Answer { task: 7, text: "override: we have a captcha".into() }]);
        tx.send(Msg::Done(Err("this choice crosses a hard line".into()))).unwrap();
        v.tick();
        assert_eq!(v.input.as_ref().map(|i| i.text.text()).as_deref(), Some("override: we have a captcha"));
        assert_eq!(v.status(), Some(("this choice crosses a hard line".into(), true)));
        v.on_key(code(KeyCode::Enter));
        tx.send(Msg::Done(Ok("Task #7 is back in the queue with your answer.".into()))).unwrap();
        v.tick();
        assert!(v.input.is_none());
    }

    #[test]
    fn without_a_presence_check_approvals_are_refused_and_answers_are_sent() {
        let (mut v, rx, tx) = BuildView::for_tests(snap(), false);
        v.on_key(key('y'));
        assert!(v.pending.is_none() && sent(&rx).is_empty());
        assert_eq!(v.status(), Some((NO_CHECK.into(), true)));
        assert!(!v.keys().contains(&("y", "approve")));
        v.on_key(key('n'));
        v.on_key(key('y'));
        assert_eq!(sent(&rx), vec![Action::Deny { task: 3 }]);
        tx.send(Msg::Done(Ok("Denied.".into()))).unwrap();
        v.tick();
        v.on_key(key('j'));
        v.on_key(key('1'));
        assert_eq!(sent(&rx), vec![Action::Pick { task: 7, label: "Twilio".into() }]);
        assert_eq!(v.status(), Some(("Sending…".into(), false)), "no Touch ID to wait for");
        tx.send(Msg::Done(Ok("sent".into()))).unwrap();
        v.tick();
        v.on_key(key('a'));
        assert!(v.input.is_some(), "a typed answer works too");
    }

    #[test]
    fn the_worker_reports_back_without_blocking_and_creates_nothing_until_a_write() {
        let (atx, arx) = channel();
        let (mtx, mrx) = channel();
        let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = opened.clone();
        let t = std::thread::spawn(move || {
            run_worker(arx, mtx, &|| false, &|| {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                anyhow::bail!("no store in tests")
            }, &|_| Presence::Confirmed)
        });
        let (rtx, _) = channel();
        let mut v = BuildView::with(atx, mrx, rtx, Arc::new(|_, _| panic!("no command line in this test")), true);
        while !v.loaded {
            v.tick();
            std::thread::yield_now();
        }
        assert_eq!(v.snap, Snapshot::default());
        assert!(!opened.load(std::sync::atomic::Ordering::SeqCst));
        v.send(Action::Deny { task: 1 });
        while v.busy.is_some() {
            v.tick();
            std::thread::yield_now();
        }
        assert_eq!(v.status(), Some(("no store in tests".into(), true)));
        assert!(opened.load(std::sync::atomic::Ordering::SeqCst));
        drop(v);
        t.join().unwrap();
    }

    fn typed(v: &mut BuildView, text: &str) {
        for c in text.chars() {
            v.on_key(key(c));
        }
    }

    /// A runner that runs each line through the shared commands with fake ops, and logs what
    /// the ops did and which presence checks were asked for.
    fn fake_runner(presence: Presence) -> (Runner, Arc<std::sync::Mutex<Vec<String>>>) {
        use crate::jazari::commands::tests::{FakeOps, ctx};
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let out = log.clone();
        let run: Runner = Arc::new(move |line: &str, current: Option<&str>| {
            let ops = FakeOps { ctx: ctx(&["shop", "cafe"], current.or(Some("shop"))), ..Default::default() };
            let asked = |why: &str| {
                out.lock().unwrap().push(format!("presence: {why}"));
                presence
            };
            let r = shell::run_typed(line, &ops, &asked, NO_CHECK);
            out.lock().unwrap().extend(ops.log.borrow().iter().cloned());
            r
        });
        (run, log)
    }

    /// Ticks until the running command line's reply is in.
    fn wait(v: &mut BuildView) {
        let start = std::time::Instant::now();
        while v.running.is_some() {
            assert!(start.elapsed() < Duration::from_secs(10), "the reply never came");
            v.tick();
            std::thread::yield_now();
        }
    }

    #[test]
    fn slash_opens_the_command_line_and_esc_closes_it() {
        let (run, _) = fake_runner(Presence::Confirmed);
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        assert_eq!(v.task().map(|t| t.id), Some(3), "an approval is selected");
        assert!(!v.owns_keys(), "the dashboard's input field has the keys");
        assert_eq!(v.selected_task(), Some(3));
        v.on_key(key('/'));
        assert!(v.line_open && v.asking());
        assert!(v.owns_keys(), "the command line hides the dashboard's input field, so one text box shows");
        assert_eq!(v.line.line(), "/");
        assert_eq!(v.prompt(), "[shop] ");
        assert_eq!(v.keys()[0], ("enter", "run"));
        typed(&mut v, "q");
        assert_eq!(v.line.line(), "/q", "q is typed, not a quit");
        assert!(v.on_key(code(KeyCode::Esc)), "esc closes the line, not the view");
        assert!(!v.line_open);
        v.on_key(key('j'));
        v.on_key(key('/'));
        assert_eq!(v.line.line(), "/answer 7 ", "a selected question starts an answer");
        v.on_key(code(KeyCode::Esc));
        v.on_key(code(KeyCode::Tab));
        v.on_key(key('/'));
        v.on_key(code(KeyCode::Enter));
        assert!(!v.line_open && v.running.is_none(), "a bare slash runs nothing and closes");
    }

    #[test]
    fn colon_opens_an_empty_line_for_plain_english_and_a_question_opens_it_again() {
        let (run, _) = fake_runner(Presence::Confirmed);
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        assert!(v.keys().contains(&(":", "ask")));
        v.on_key(key(':'));
        assert!(v.line_open && v.line_plain);
        assert_eq!(v.line.line(), "", "no slash to delete first");
        assert_eq!(v.keys()[0], ("enter", "send"));
        let screen = screen(&v, 182, 37);
        assert!(screen.contains("Ask jazari") && screen.contains("add my project at ~/code/shop"), "{screen}");
        typed(&mut v, "hmm the colours");
        v.on_key(code(KeyCode::Enter));
        assert_eq!(v.status(), Some(("Reading your message. This can take up to 30 seconds…".into(), false)));
        wait(&mut v);
        // The model is not sure, so jazari asks, and the line is open for the reply.
        assert!(v.reply.as_ref().is_some_and(|r| r.text.ends_with('?') && r.buttons.len() == 2));
        assert!(v.line_open && v.line.line().is_empty());
        v.on_key(code(KeyCode::Esc));
        v.on_key(key('/'));
        assert!(!v.line_plain && v.line.line() == "/", "/ still opens a command");
    }

    #[test]
    fn a_command_runs_on_a_thread_through_the_shared_commands() {
        let (run, log) = fake_runner(Presence::Confirmed);
        let (mut v, rx, _) = BuildView::for_tests_with(snap(), true, run);
        v.on_key(key('/'));
        typed(&mut v, "status");
        v.on_key(code(KeyCode::Enter));
        assert_eq!(v.status(), Some(("Running /status…".into(), false)));
        assert!(!v.line_open);
        wait(&mut v);
        assert_eq!(v.status(), Some(("status".into(), false)), "a short reply goes in the status line");
        assert!(v.reply.is_none());

        v.on_key(key('/'));
        typed(&mut v, "deny 3");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        assert_eq!(log.lock().unwrap().last().map(String::as_str), Some("decide 3 false"));
        assert!(sent(&rx).is_empty(), "commands don't go through the view's own writes");

        v.on_key(key('/'));
        typed(&mut v, "help");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        let r = v.reply.as_ref().expect("the help opens the reply box");
        assert!(r.text.contains("/feedback") && !r.failed, "{}", r.text);
        v.on_key(code(KeyCode::Down));
        v.on_key(code(KeyCode::PageDown));
        assert_eq!(v.reply.as_ref().unwrap().scroll, 11);
        assert_eq!(v.task().map(|t| t.id), Some(3), "the box scrolls; the selection stays");
        v.on_key(code(KeyCode::Esc));
        assert!(v.reply.is_none());
        assert!(v.on_key(key('/')), "the view stays open");
        typed(&mut v, "nope");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        assert!(v.line_open && v.line.line() == "/nope", "a failed line comes back to be changed");
        assert!(matches!(v.status(), Some((_, true))));
    }

    #[test]
    fn commands_that_act_for_the_founder_ask_for_touch_id() {
        let (run, log) = fake_runner(Presence::Failed);
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        v.on_key(key('/'));
        typed(&mut v, "approve 3");
        v.on_key(code(KeyCode::Enter));
        assert_eq!(v.status(), Some((PRESENCE.into(), false)));
        wait(&mut v);
        assert_eq!(*log.lock().unwrap(), ["presence: approve the request of build task #3"]);
        assert_eq!(v.status(), Some((crate::jazari::dashboard::NOT_CONFIRMED.into(), true)));
        assert_eq!(v.line.line(), "/approve 3");

        // This computer can't ask: refused at once with the view's message, and nothing runs.
        let (run, log) = fake_runner(Presence::Confirmed);
        let (mut v, _, _) = BuildView::for_tests_with(snap(), false, run);
        for line in ["approve 3", "idea gift cards", "task fix the cart", "new cafe a menu app", "mode autonomous", "autoanswer on", "accept 1"] {
            v.on_key(key('/'));
            typed(&mut v, line);
            v.on_key(code(KeyCode::Enter));
            assert!(v.running.is_none(), "{line}");
            assert_eq!(v.status(), Some((NO_CHECK.into(), true)), "{line}");
            assert!(v.line_open, "{line}");
            v.on_key(code(KeyCode::Esc));
        }
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
        v.on_key(key('/'));
        typed(&mut v, "deny 3");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        assert_eq!(*log.lock().unwrap(), ["decide 3 false"], "a deny needs no check");

        // An answer goes on to the shell's runner, which sends it and records it in the actions log.
        log.lock().unwrap().clear();
        v.on_key(key('/'));
        typed(&mut v, "answer 7 Twilio");
        v.on_key(code(KeyCode::Enter));
        assert_ne!(v.status(), Some((PRESENCE.into(), false)), "no Touch ID line without a check");
        wait(&mut v);
        assert_eq!(log.lock().unwrap().last().map(String::as_str), Some("answer 7 Twilio tapped=false"));
    }

    #[test]
    fn the_keys_that_only_opened_a_prompt_do_nothing() {
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        for focus in [Pane::Needs, Pane::Products, Pane::Tasks] {
            v.focus = focus;
            for k in ['i', 'i', 't', 't', 'N', 'N', 'm', 'm'] {
                assert!(v.on_key(key(k)));
                assert!(v.input.is_none() && v.pending.is_none() && !v.line_open, "{k} in {focus:?}");
            }
        }
        assert!(sent(&rx).is_empty());
        assert!(v.keys().iter().all(|(k, _)| !["i", "t", "N", "m"].contains(k)), "{:?}", v.keys());
    }

    #[test]
    fn up_and_down_recall_earlier_lines() {
        let (run, _) = fake_runner(Presence::Confirmed);
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        for line in ["status", "limits"] {
            v.on_key(key('/'));
            typed(&mut v, line);
            v.on_key(code(KeyCode::Enter));
            wait(&mut v);
        }
        v.on_key(key('/'));
        v.on_key(code(KeyCode::Up));
        assert_eq!(v.line.line(), "/limits");
        v.on_key(code(KeyCode::Up));
        assert_eq!(v.line.line(), "/status");
        v.on_key(code(KeyCode::Down));
        assert_eq!(v.line.line(), "/limits");
        v.on_key(code(KeyCode::Down));
        assert_eq!(v.line.line(), "");
    }

    #[test]
    fn a_number_picks_a_button_of_the_reply() {
        let run: Runner = Arc::new(|line: &str, _: Option<&str>| {
            Outcome::Reply(match line {
                "send the logo" => Reply { text: "Is this an idea for shop?".into(), buttons: vec![("Idea".into(), "/confirm k1 idea".into()), ("No".into(), "/confirm k1 no".into())], failed: false },
                other => format!("ran {other}").into(),
            })
        });
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        v.on_key(key('/'));
        v.on_key(code(KeyCode::Backspace));
        typed(&mut v, "send the logo");
        v.on_key(code(KeyCode::Enter));
        assert!(v.status().unwrap().0.contains("30 seconds"), "{:?}", v.status());
        wait(&mut v);
        assert_eq!(v.reply.as_ref().map(|r| r.buttons.len()), Some(2));
        assert!(v.keys().contains(&("1-9", "choose")));
        v.on_key(key('3'));
        assert!(v.running.is_none(), "no third button");
        v.on_key(key('1'));
        wait(&mut v);
        assert_eq!(v.status(), Some(("ran /confirm k1 idea".into(), false)));
        assert!(v.reply.is_none());
    }

    #[test]
    fn a_failed_button_puts_back_the_number_and_keeps_the_buttons() {
        let run: Runner = Arc::new(|line: &str, _: Option<&str>| {
            Outcome::Reply(match line {
                "send the logo" => Reply { text: "Is this an idea for shop?".into(), buttons: vec![("Idea".into(), "/confirm k1 idea".into()), ("No".into(), "/confirm k1 no".into())], failed: false },
                _ => Err::<String, String>("That message expired.".into()).into(),
            })
        });
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        v.on_key(key('/'));
        v.on_key(code(KeyCode::Backspace));
        typed(&mut v, "send the logo");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        v.on_key(key('1'));
        wait(&mut v);
        assert!(v.line_open);
        assert_eq!(v.line.line(), "1", "the pressed number, not the internal command");
        let r = v.reply.as_ref().expect("the box stays with its choices");
        assert!(r.failed && r.text == "That message expired." && r.buttons.len() == 2, "{}", r.text);
        v.on_key(code(KeyCode::Enter));
        assert!(v.running.is_some(), "1 picks the button again");
        wait(&mut v);
    }

    #[test]
    fn the_command_line_acts_on_the_selected_product() {
        let (run, log) = fake_runner(Presence::Confirmed);
        let mut sn = snap();
        sn.products.push(ProductRow { name: "cafe".into(), mode: "normal".into(), running: 0, blocked: 0, queued: 0 });
        let (mut v, _, _) = BuildView::for_tests_with(sn, true, run);
        v.on_key(key('/'));
        assert_eq!(v.prompt(), "[shop] ", "the selected task's product");
        v.on_key(code(KeyCode::Esc));
        v.on_key(code(KeyCode::Tab));
        v.on_key(key('j'));
        v.on_key(key('/'));
        assert_eq!(v.prompt(), "[cafe] ", "the selected product");
        v.on_key(code(KeyCode::Esc));
        for line in ["idea gift cards", "task fix the menu", "mode autonomous"] {
            v.on_key(key('/'));
            typed(&mut v, line);
            v.on_key(code(KeyCode::Enter));
            wait(&mut v);
        }
        let done: Vec<String> = log.lock().unwrap().iter().filter(|l| !l.starts_with("presence")).cloned().collect();
        assert_eq!(done, ["idea cafe gift cards", "task cafe fix the menu", "mode cafe autonomous"]);
        assert_eq!(v.snap.current.as_deref(), Some("shop"), "the stored current product stays");
        v.on_key(key('k'));
        v.on_key(key('/'));
        assert_eq!(v.prompt(), "[shop] ");
    }

    #[test]
    fn esc_and_b_leave_while_a_command_runs_and_the_next_view_shows_the_reply() {
        let (go, wait_go) = channel::<()>();
        let wait_go = std::sync::Mutex::new(wait_go);
        let run: Runner = Arc::new(move |line: &str, _: Option<&str>| {
            wait_go.lock().unwrap().recv().unwrap();
            Outcome::Reply(format!("ran {line}\nwith a second line").into())
        });
        for leave in [code(KeyCode::Esc), key('B')] {
            let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run.clone());
            v.on_key(key('/'));
            typed(&mut v, "status");
            v.on_key(code(KeyCode::Enter));
            assert!(v.running.is_some());
            assert!(!v.on_key(leave), "the view closes while the command runs");
            assert!(v.running.is_none());

            // The dashboard opens a new view; the reply arrives after that.
            let (mut next, _, _) = BuildView::for_tests_with(snap(), true, run.clone());
            next.parked = v.parked;
            drop(v);
            next.unpark();
            assert_eq!(next.status(), Some(("Running /status…".into(), false)), "the new view says that it still runs");
            go.send(()).unwrap();
            wait(&mut next);
            assert_eq!(next.reply.as_ref().map(|r| r.text.as_str()), Some("ran /status\nwith a second line"), "the reply is kept");
            assert!(next.status().is_none());
            next.on_key(code(KeyCode::Esc));
            assert!(!next.on_key(code(KeyCode::Esc)), "with nothing running, esc closes the view");
        }
    }

    #[test]
    fn a_parked_command_line_ends_when_its_thread_is_gone() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        let (tx, rx) = channel();
        *v.parked.lock().unwrap() = Some(Parked { rx, sent: None, running: "Running /status…".into() });
        v.unpark();
        assert!(v.running.is_some());
        drop(tx);
        v.tick();
        assert!(v.running.is_none() && v.late.is_none(), "a reply that can never come stops blocking the view");
    }

    #[test]
    fn the_reply_box_scrolls_to_the_end_of_wrapped_lines() {
        let long = "word ".repeat(1000);
        let run: Runner = Arc::new(move |_: &str, _: Option<&str>| Outcome::Reply(format!("{long}\nthe last line").into()));
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        let draw = |v: &BuildView| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 33)).unwrap();
            term.draw(|f| crate::build_ui::draw(f, f.area(), v)).unwrap();
            term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
        };
        v.on_key(key('/'));
        typed(&mut v, "status");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        assert!(!draw(&v).contains("the last line"), "the long line fills the box");
        for _ in 0..5 {
            v.on_key(code(KeyCode::PageDown));
        }
        let r = v.reply.as_ref().unwrap();
        assert!(r.scroll > 1 && r.scroll == r.last_row(), "scroll {} of {}", r.scroll, r.last_row());
        assert!(draw(&v).contains("the last line"));
    }

    #[test]
    fn an_open_reply_box_blocks_the_task_keys() {
        let run: Runner = Arc::new(|_: &str, _: Option<&str>| Outcome::Reply(String::from("one\ntwo").into()));
        let (mut v, rx, _) = BuildView::for_tests_with(snap(), true, run);
        let reply = |v: &mut BuildView| {
            v.on_key(key('/'));
            typed(v, "status");
            v.on_key(code(KeyCode::Enter));
            wait(v);
            assert!(v.reply.as_ref().is_some_and(|r| r.buttons.is_empty()));
        };
        reply(&mut v);
        assert_eq!(v.task().map(|t| t.id), Some(3), "an approval is selected");
        for k in ['y', 'y', 'n', 'd'] {
            assert!(v.on_key(key(k)));
            assert!(v.pending.is_none(), "{k}");
        }
        v.on_key(code(KeyCode::Esc));
        v.on_key(key('j'));
        reply(&mut v);
        assert_eq!(v.task().map(|t| t.id), Some(7), "a question is selected");
        for k in ['a', '1', '1', '2'] {
            assert!(v.on_key(key(k)));
            assert!(v.pending.is_none() && v.input.is_none() && v.running.is_none(), "{k}");
        }
        assert!(sent(&rx).is_empty());
        assert!(!v.keys().contains(&("1-9", "choose")));
    }

    #[test]
    fn the_request_build_opens_the_view_and_b_has_no_use() {
        assert!(include_str!("app/requests.rs").contains("(\"view.build\", _) => {"));
        assert_eq!(include_str!("app.rs").matches("Char('B')").count(), 0);
        for other in [include_str!("clean_view.rs"), include_str!("usage.rs"), include_str!("answer_view.rs"), include_str!("prompt_view.rs"), include_str!("share_view.rs")] {
            assert!(!other.contains("Char('B')"));
        }
    }

    #[test]
    fn the_view_never_pushes_to_telegram() {
        // A Windows checkout has CRLF line endings.
        let src = include_str!("build_view.rs").replace("\r\n", "\n");
        let code = &src[..src.find("#[cfg(test)]\nmod tests").expect("the test module")];
        for push in ["tell_founder", "say(", "bot.send", "send_with_buttons", "notify"] {
            assert!(!code.contains(push), "{push}");
        }
    }
    #[test]
    fn a_task_that_jazari_answered_says_so() {
        let mut sn = snap();
        let mut t = row(12, "queued", None, None);
        t.answered_by = Some("jazari".into());
        sn.tasks.push(t);
        let (mut v, _, _) = BuildView::for_tests(sn, true);
        v.on_key(code(KeyCode::Tab));
        v.on_key(code(KeyCode::Tab));
        let text = |v: &BuildView| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 33)).unwrap();
            term.draw(|f| crate::build_ui::draw(f, f.area(), v)).unwrap();
            let buf = term.backend().buffer().clone();
            buf.content().iter().map(|c| c.symbol()).collect::<String>()
        };
        assert!(text(&v).contains("task 12 · answered by jazari"));
        for _ in 0..3 {
            v.on_key(code(KeyCode::Down));
        }
        v.on_key(code(KeyCode::Enter));
        assert!(text(&v).contains("by jazari. It picked the worker's recommended option"));
    }

    // chat view
    #[test]
    fn c_and_slash_discuss_open_the_chat_view_and_esc_comes_back() {
        use crate::chat_view::tests::FakeTalk;
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        let talk = Arc::new(FakeTalk::default());
        v.talk = talk.clone();
        let opened = |v: &mut BuildView| {
            let start = std::time::Instant::now();
            while !v.chat.as_ref().is_some_and(|c| c.thread.is_some()) {
                assert!(start.elapsed() < Duration::from_secs(10));
                v.tick();
                std::thread::yield_now();
            }
        };
        v.on_key(key('j'));
        v.on_key(code(KeyCode::Enter));
        assert!(v.keys().contains(&("c/C", "discuss")));
        v.on_key(key('c'));
        opened(&mut v);
        assert!(v.asking(), "q and ? are typed into the chat");
        assert_eq!(v.keys()[0], ("enter", "send"));
        v.on_key(code(KeyCode::Esc));
        assert!(v.chat.is_none() && v.details && v.task().map(|t| t.id) == Some(7), "back on the details");
        v.on_key(code(KeyCode::Esc));
        v.on_key(key('C'));
        opened(&mut v);
        v.on_key(code(KeyCode::Esc));
        v.on_key(key('/'));
        v.line.reset("/");
        typed(&mut v, "discuss #9 what is left?");
        v.on_key(code(KeyCode::Enter));
        opened(&mut v);
        let start = std::time::Instant::now();
        while !talk.log.lock().unwrap().iter().any(|l| l == "say 9 what is left?") {
            assert!(start.elapsed() < Duration::from_secs(10));
            v.tick();
            std::thread::yield_now();
        }
        assert_eq!(talk.log.lock().unwrap()[..3], ["start Task(7) Some(\"shop\")", "start Product(\"shop\") Some(\"shop\")", "start Task(9) Some(\"shop\")"]);
    }

    /// Fakes for `S`: what the presence check answers, and a start that waits for `go`.
    struct FakeSupervisor {
        asked: Arc<Mutex<Vec<String>>>,
        started: Arc<Mutex<usize>>,
        stopped: Arc<Mutex<usize>>,
        go: Sender<Result<String, String>>,
    }

    fn fake_supervisor(v: &mut BuildView, presence: Presence) -> FakeSupervisor {
        let (asked, started, stopped) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(0)), Arc::new(Mutex::new(0)));
        let (go, wait) = channel::<Result<String, String>>();
        let wait = Mutex::new(wait);
        let (a, st, sp) = (asked.clone(), started.clone(), stopped.clone());
        v.control = SupervisorControl {
            presence: Arc::new(move |reason: &str| {
                a.lock().unwrap().push(reason.to_string());
                presence
            }),
            start: Arc::new(move || {
                *st.lock().unwrap() += 1;
                wait.lock().unwrap().recv().unwrap_or(Err("the test ended".into()))
            }),
            stop: Arc::new(move || {
                *sp.lock().unwrap() += 1;
                Ok("The supervisor is stopping.".into())
            }),
        };
        v.parked_job = Box::leak(Box::new(Mutex::new(None)));
        FakeSupervisor { asked, started, stopped, go }
    }

    fn settle(v: &mut BuildView, done: impl Fn(&BuildView) -> bool) {
        let start = std::time::Instant::now();
        while !done(v) {
            assert!(start.elapsed() < Duration::from_secs(10), "the supervisor's thread never reported");
            v.tick();
            std::thread::yield_now();
        }
    }

    fn screen(v: &BuildView, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::build_ui::draw(f, f.area(), v)).unwrap();
        let buf = term.backend().buffer().clone();
        buf.content().chunks(w as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    fn stopped() -> Snapshot {
        Snapshot { supervisor: false, ..snap() }
    }

    #[test]
    fn s_starts_a_stopped_supervisor_after_the_presence_check() {
        let (mut v, _, mtx) = BuildView::for_tests(stopped(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        assert!(screen(&v, 110, 33).contains("supervisor stopped"));
        assert!(screen(&v, 110, 33).contains("The supervisor is stopped, so no task starts. Type /supervisor start to start it."));
        v.on_key(key('S'));
        assert_eq!(v.status(), Some((PRESENCE.into(), false)));
        settle(&mut v, |v| v.supervisor() == SupervisorState::Starting);
        assert_eq!(*f.asked.lock().unwrap(), ["start the supervisor"]);
        let text = screen(&v, 182, 37);
        assert!(text.contains("starting the supervisor…") && !text.contains("supervisor stopped"), "{text}");
        assert!(text.contains("Starting the supervisor: it checks the roles and the judges first."), "{text}");
        assert!(!v.keys().iter().any(|(k, _)| *k == "S"), "no S while it starts");
        // A store reading without the heartbeat yet keeps "starting".
        mtx.send(Msg::Snapshot(Ok(stopped()))).unwrap();
        v.tick();
        assert_eq!(v.supervisor(), SupervisorState::Starting);
        v.on_key(key('S'));
        f.go.send(Ok("The supervisor runs. Log: /x/logs/supervisor.log".into())).unwrap();
        settle(&mut v, |v| v.job.is_none());
        assert_eq!(*f.started.lock().unwrap(), 1, "a second S while it starts does nothing");
        assert_eq!(v.supervisor(), SupervisorState::Running);
        assert!(screen(&v, 110, 33).contains("supervisor running"));
        assert_eq!(v.status(), Some(("The supervisor runs. Log: /x/logs/supervisor.log".into(), false)));
    }

    #[test]
    fn a_failed_start_shows_the_reason_and_the_log() {
        let (mut v, _, _) = BuildView::for_tests(stopped(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        v.on_key(key('S'));
        f.go.send(Err("The supervisor didn't start: no Claude login token. Log: /x/logs/supervisor.log".into())).unwrap();
        settle(&mut v, |v| v.job.is_none());
        assert_eq!(v.supervisor(), SupervisorState::Stopped);
        let (text, error) = v.status().unwrap();
        assert!(error && text.ends_with("Log: /x/logs/supervisor.log"), "{text}");
    }

    #[test]
    fn a_refused_presence_check_starts_nothing() {
        let (mut v, _, _) = BuildView::for_tests(stopped(), true);
        let f = fake_supervisor(&mut v, Presence::Failed);
        v.on_key(key('S'));
        settle(&mut v, |v| v.job.is_none());
        assert_eq!(*f.started.lock().unwrap(), 0);
        assert_eq!(v.status(), Some((NOT_STARTED.into(), true)));
        assert_eq!(v.supervisor(), SupervisorState::Stopped);
    }

    #[test]
    fn without_the_presence_check_s_gives_the_command_instead() {
        let (mut v, _, _) = BuildView::for_tests(stopped(), false);
        let f = fake_supervisor(&mut v, Presence::Unavailable);
        v.on_key(key('S'));
        assert!(v.job.is_none() && f.asked.lock().unwrap().is_empty());
        assert_eq!(*f.started.lock().unwrap(), 0);
        let (text, error) = v.status().unwrap();
        assert!(error && text.contains("`jazari build supervisor`"), "{text}");
        assert!(screen(&v, 110, 33).contains("Run `jazari build supervisor` to start it."));
    }

    #[test]
    fn s_stops_a_running_supervisor_after_y_and_names_the_running_task() {
        let mut sn = snap();
        sn.tasks.push(row(42, "running", None, None));
        let (mut v, _, mtx) = BuildView::for_tests(sn.clone(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        // Any other key keeps it running.
        v.on_key(key('S'));
        assert_eq!(v.status(), Some(("Stop the supervisor? Task #42 finishes first, and no new task starts. y stops it, any other key keeps it".into(), false)));
        assert_eq!(v.keys(), [("y", "stop supervisor"), ("any key", "keep it running")]);
        v.on_key(key('n'));
        assert!(v.pending.is_none() && v.job.is_none());
        v.on_key(key('S'));
        v.on_key(key('y'));
        settle(&mut v, |v| v.job_rx.is_none());
        assert_eq!(*f.stopped.lock().unwrap(), 1);
        assert!(f.asked.lock().unwrap().is_empty(), "a stop needs no presence check");
        // The heartbeat goes on while #42 finishes.
        assert_eq!(v.supervisor(), SupervisorState::Stopping { tasks: vec![42] });
        let text = screen(&v, 182, 37);
        assert!(text.contains("supervisor stopping…") && text.contains("Stopping the supervisor: #42 finishes first, and no new task starts."), "{text}");
        mtx.send(Msg::Snapshot(Ok(sn.clone()))).unwrap();
        v.tick();
        assert_eq!(v.supervisor(), SupervisorState::Stopping { tasks: vec![42] });
        mtx.send(Msg::Snapshot(Ok(Snapshot { supervisor: false, ..sn }))).unwrap();
        v.tick();
        assert_eq!(v.supervisor(), SupervisorState::Stopped);
        assert!(v.job.is_none());
        assert_eq!(stop_prompt(&[]), "Stop the supervisor? No task is running, and no new task starts. y stops it, any other key keeps it");
        assert!(stop_prompt(&[4, 5]).contains("Tasks #4, #5 finish first"));
    }

    #[test]
    fn s_is_in_the_key_table_first_when_stopped_and_later_when_running() {
        use crate::keys::{footer, ranked};
        let footer_keys = |v: &BuildView| footer(&ranked(v.keys())).0.iter().map(|k| (k.keys.clone(), k.label.clone())).collect::<Vec<_>>();
        let (v, _, _) = BuildView::for_tests(stopped(), true);
        assert_eq!(v.keys()[0], ("S", "start supervisor"));
        assert_eq!(footer_keys(&v)[0], ("S".to_string(), "start supervisor".to_string()));
        let (v, _, _) = BuildView::for_tests(snap(), true);
        let keys = v.keys();
        let s = keys.iter().position(|k| *k == ("S", "stop supervisor")).expect("S stops a running supervisor");
        assert_eq!(keys[s - 1].0, "/", "after the command line");
        assert_eq!(footer_keys(&v).last().map(|k| k.0.clone()), Some("q/esc".to_string()));
        // With no waiting task selected, the footer has room for it.
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        v.on_key(code(KeyCode::Tab));
        assert!(footer_keys(&v).contains(&("S".to_string(), "stop supervisor".to_string())), "{:?}", footer_keys(&v));
    }

    #[test]
    fn l_opens_the_connections_box_and_the_box_has_its_own_keys() {
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        v.conn = Some(crate::jazari::connections::sample(true));
        assert!(v.keys().contains(&("L", "connections")));
        v.on_key(key('L'));
        assert!(v.conn_open);
        assert_eq!(v.keys()[0], ("↑↓ J/K", "scroll"));
        // The box takes the keys that act on a task, and scrolls with the same keys as the others.
        v.conn_scroll_max.set(5);
        for k in ['1', 'a', 'y', 'n', 'c'] {
            v.on_key(key(k));
        }
        assert!(v.input.is_none() && v.pending.is_none() && v.chat.is_none());
        v.on_key(code(KeyCode::Down));
        v.on_key(key('j'));
        assert_eq!(v.conn_scroll, 2);
        v.on_key(code(KeyCode::PageDown));
        assert_eq!(v.conn_scroll, 5, "scrolling stops at the last row");
        v.on_key(key('g'));
        assert_eq!(v.conn_scroll, 0);
        assert!(sent(&rx).is_empty());
        // `q` closes the box and does not leave the view.
        assert!(v.on_key(key('q')));
        assert!(!v.conn_open && v.conn.is_some());
        // `L` again closes it too, and `/` closes it and opens the command line.
        v.on_key(key('L'));
        v.on_key(key('L'));
        assert!(!v.conn_open);
        v.on_key(key('L'));
        v.on_key(key('/'));
        assert!(!v.conn_open && v.line_open);
    }

    #[test]
    fn the_connections_are_read_again_when_the_supervisor_starts_or_stops() {
        let (mut v, _, mtx) = BuildView::for_tests(snap(), true);
        let (poke, poked) = channel();
        let (ctx, crx) = channel();
        (v.conn_poke, v.conn_rx) = (Some(poke), Some(crx));
        // The supervisor ran at the first tick of the test view: a change is what pokes.
        v.tick();
        assert!(poked.try_recv().is_err(), "no change, no new read");
        let mut s = snap();
        s.supervisor = false;
        mtx.send(Msg::Snapshot(Ok(s))).unwrap();
        v.tick();
        assert!(poked.try_recv().is_ok());
        assert!(v.conn.is_none());
        ctx.send(crate::jazari::connections::sample(false)).unwrap();
        ctx.send(crate::jazari::connections::sample(true)).unwrap();
        v.tick();
        assert!(v.conn.as_ref().is_some_and(|c| c.background.supervisor.running), "the newest reading counts");
        // `r` in the box asks for a new read.
        v.on_key(key('L'));
        v.on_key(key('r'));
        assert!(poked.try_recv().is_ok());
    }

    #[test]
    fn the_connections_thread_reads_at_once_and_again_on_a_poke() {
        let (poke, poked) = channel();
        let (out, rx) = channel();
        let n = std::sync::atomic::AtomicUsize::new(0);
        let t = std::thread::spawn(move || {
            connections_worker(poked, out, &|| {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                crate::jazari::connections::sample(n.load(std::sync::atomic::Ordering::SeqCst) > 1)
            })
        });
        assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap().background.supervisor.running);
        poke.send(()).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().background.supervisor.running);
        drop(poke);
        t.join().unwrap();
    }

    #[test]
    fn capital_j_k_and_g_scroll_the_reply_and_connections_boxes_and_shift_arrows_scroll_while_typing() {
        let text = (1..=30).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        let run: Runner = Arc::new(move |_: &str, _: Option<&str>| Outcome::Reply(text.clone().into()));
        let (mut v, _, _) = BuildView::for_tests_with(snap(), true, run);
        v.on_key(key('/'));
        typed(&mut v, "status");
        v.on_key(code(KeyCode::Enter));
        wait(&mut v);
        let scroll = |v: &BuildView| v.reply.as_ref().unwrap().scroll;
        v.on_key(key('J'));
        assert_eq!(scroll(&v), 3);
        v.on_key(key('K'));
        assert_eq!(scroll(&v), 0);
        v.on_key(key('G'));
        assert_eq!(scroll(&v), v.reply.as_ref().unwrap().last_row());
        v.on_key(key('g'));
        assert_eq!(scroll(&v), 0);
        assert!(v.keys().contains(&("↑↓ J/K", "scroll")));

        // In the command line J and K are letters; Shift+↑/↓ scroll the box under it.
        v.on_key(key('/'));
        typed(&mut v, "JK");
        assert_eq!((v.line.line().as_str(), scroll(&v)), ("/JK", 0));
        v.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(scroll(&v), 3);
        v.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!((scroll(&v), v.line.line().as_str()), (0, "/JK"));
        assert!(v.keys().contains(&("shift+↑↓", "scroll")));
        v.on_key(code(KeyCode::Esc));

        v.reply = None;
        (v.conn_open, v.conn_scroll) = (true, 0);
        v.conn_scroll_max.set(8);
        v.on_key(key('J'));
        assert_eq!(v.conn_scroll, 3);
        v.on_key(key('J'));
        v.on_key(key('J'));
        assert_eq!(v.conn_scroll, 8, "stops at the last row");
        v.on_key(key('K'));
        assert_eq!(v.conn_scroll, 5);
    }

    #[test]
    fn shift_arrows_scroll_the_details_while_the_command_line_takes_text() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        v.on_key(code(KeyCode::Down));
        v.on_key(code(KeyCode::Enter));
        v.scroll_max.set(9);
        v.on_key(key('/'));
        typed(&mut v, "JK");
        v.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(v.scroll, 3);
        assert!(v.line.line().ends_with("JK"), "J and K were typed: {}", v.line.line());
        assert!(v.keys().contains(&("shift+↑↓", "scroll")));
    }
}
