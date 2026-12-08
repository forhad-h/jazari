//! The dashboard's Build view (`jazari build`): jazari's products and tasks, and the questions and
//! approvals that wait for the founder. The dashboard's input field takes the keys and the slash
//! commands, and its docked box answers a task's question or approval through [`BuildView::answer_docked`].
//! Reads and writes run on a worker thread and report through a channel read in `tick()`.

use crate::jazari::connections::Connections;
use crate::jazari::dashboard::{Action, Db, NO_CHECK, Presence, Snapshot, TaskRow};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// How often the worker reads the store when nothing happens.
const REFRESH: Duration = Duration::from_secs(2);
/// The lines that PageUp, PageDown and Space scroll the connections box.
const PAGE: u16 = 10;
/// How often the connections are read again when nothing changes. The read can start processes
/// (the secret store, `systemctl`), so it runs on its own thread and not every frame.
const CONNECTIONS_EVERY: Duration = Duration::from_secs(20);

pub enum Msg {
    Snapshot(Result<Snapshot, String>),
    Done(Result<String, String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pane {
    Needs,
    Products,
    Tasks,
    /// The requests from founder sessions that wait for a confirmation.
    Sessions,
}

/// Starting or stopping the supervisor (`/supervisor start`, `/supervisor stop`).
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

/// A start or stop that was still in progress when the Build view closed, and its channel. The
/// dashboard opens a new Build view each time, so the job waits here until then.
type ParkedJob = (SupervisorJob, Option<Receiver<SupervisorMsg>>);
static PARKED_JOB: Mutex<Option<ParkedJob>> = Mutex::new(None);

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
    /// Rows scrolled in the open details (`pgup`/`pgdn`).
    pub scroll: u16,
    /// The last row that scrolling can bring to the top of the details, set when they are drawn.
    pub scroll_max: std::cell::Cell<u16>,
    /// A write was sent and its result hasn't come back yet.
    pub busy: Option<String>,
    /// The last write's result, for the status line.
    pub note: Option<Result<String, String>>,
    /// Whether this computer can ask for Touch ID or the Mac password. Without it, approvals are
    /// refused. Answers and picked options are sent without the check and recorded in the actions log.
    pub checks: bool,
    /// What jazari is connected to, as of the last read. None until the first read is done.
    pub conn: Option<Connections>,
    /// The connections box (`/connections`) is open over the panes.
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
    tx: Sender<Action>,
    rx: Receiver<Msg>,
    /// A write from the dashboard's docked question box waits for its result.
    docked_sent: bool,
    /// The result of that write, for the dashboard's status line.
    pub docked_result: Option<Result<String, String>>,
}

impl BuildView {
    pub fn open() -> Self {
        let (atx, arx) = channel();
        let (mtx, mrx) = channel();
        std::thread::spawn(move || worker(arx, mtx));
        let mut v = Self::with(atx, mrx, crate::jazari::dashboard::presence_available());
        v.control = SupervisorControl::real();
        let (ctx, crx) = channel();
        let (poke, poked) = channel();
        std::thread::spawn(move || connections_worker(poked, ctx, &crate::jazari::connections::gather));
        (v.conn_rx, v.conn_poke) = (Some(crx), Some(poke));
        v.unpark();
        v
    }

    fn with(tx: Sender<Action>, rx: Receiver<Msg>, checks: bool) -> Self {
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
            scroll: 0,
            scroll_max: std::cell::Cell::new(0),
            busy: None,
            note: None,
            checks,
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
            tx,
            rx,
            docked_sent: false,
            docked_result: None,
        }
    }

    /// Leaves a start or stop of the supervisor that is still in progress for the next Build view.
    fn park(&mut self) {
        if let Some(job) = self.job.take() {
            *self.parked_job.lock().unwrap_or_else(|e| e.into_inner()) = Some((job, self.job_rx.take()));
        }
    }

    /// Takes the start or stop that an earlier Build view left in progress. It goes on here, and
    /// its result shows when it arrives.
    fn unpark(&mut self) {
        if let Some((job, rx)) = self.parked_job.lock().unwrap_or_else(|e| e.into_inner()).take() {
            (self.job, self.job_rx) = (Some(job), rx);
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
                    self.note = Some(result);
                }
            }
        }
        self.tick_job();
        self.tick_connections();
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

    /// The keys of the open connections box. It takes every key while it is open.
    fn on_connections_key(&mut self, code: KeyCode) {
        let max = self.conn_scroll_max.get();
        let by = |s: u16, d: i32| (i32::from(s) + d).clamp(0, i32::from(max)) as u16;
        match code {
            KeyCode::Esc | KeyCode::Char('q') => (self.conn_open, self.conn_scroll) = (false, 0),
            KeyCode::Down | KeyCode::Char('j') => self.conn_scroll = by(self.conn_scroll, 1),
            KeyCode::Up | KeyCode::Char('k') => self.conn_scroll = by(self.conn_scroll, -1),
            KeyCode::Char('J') => self.conn_scroll = by(self.conn_scroll, crate::keys::SCROLL_STEP),
            KeyCode::Char('K') => self.conn_scroll = by(self.conn_scroll, -crate::keys::SCROLL_STEP),
            KeyCode::PageDown | KeyCode::Char(' ') => self.conn_scroll = by(self.conn_scroll, PAGE.into()),
            KeyCode::PageUp => self.conn_scroll = by(self.conn_scroll, -i32::from(PAGE)),
            KeyCode::Char('g') => self.conn_scroll = 0,
            KeyCode::Char('G') => self.conn_scroll = max,
            KeyCode::Char('r') => self.refresh_connections(),
            _ => {}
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
        let touch_id = a.needs_presence();
        self.busy = Some(if touch_id && self.checks { PRESENCE.into() } else { "Sending…".into() });
        self.note = None;
        let _ = self.tx.send(a);
    }

    /// Opens the connections box over the panes (`/connections`).
    pub fn open_connections(&mut self) {
        (self.conn_open, self.conn_scroll) = (true, 0);
        self.refresh_connections();
    }

    /// Sends the answer, pick, approval or deny of the dashboard's docked question box. The
    /// presence check, the actions log, and "Already answered in Telegram" all apply. False when it can't be sent now; `docked_result` then says why.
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

    /// Whether the supervisor runs, so that a stop is possible.
    pub(crate) fn supervisor_running(&self) -> bool {
        self.supervisor() == SupervisorState::Running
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
        self.scroll = 0;
    }

    fn close_details(&mut self) {
        (self.details, self.shown, self.scroll) = (false, None, 0);
    }

    /// Scrolls the open details by `d` rows. False when no details are open.
    pub fn scroll_details(&mut self, d: i32) -> bool {
        if !self.details {
            return false;
        }
        self.scroll = (i32::from(self.scroll) + d).clamp(0, i32::from(self.scroll_max.get())) as u16;
        true
    }

    /// Opens the details of a task that waits for the founder, selected in Needs you.
    pub fn show_waiting(&mut self, id: i64) {
        if let Some(i) = self.snap.needs_you().iter().position(|t| t.id == id) {
            (self.focus, self.sel_needs) = (Pane::Needs, i);
            self.open_details();
        }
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

    /// Handles a key; false means the view should close. The dashboard's input field takes every
    /// letter, so only esc, enter, ↑, ↓ and shift+tab arrive here, and every key while the connections
    /// box is open.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        if self.conn_open {
            self.on_connections_key(key.code);
            return true;
        }
        match key.code {
            KeyCode::Esc if self.details => self.close_details(),
            // A start or stop of the supervisor that still runs goes on, and the next Build view
            // shows its result.
            KeyCode::Esc => {
                self.park();
                return false;
            }
            // The arrows select, and the open details follow the selected task.
            KeyCode::Down => {
                self.move_by(1);
                if self.details {
                    self.open_details();
                }
            }
            KeyCode::Up => {
                self.move_by(-1);
                if self.details {
                    self.open_details();
                }
            }
            // tab goes to the next item that waits for the user, so shift+tab switches the pane.
            KeyCode::BackTab => {
                // "From sessions" takes the focus only while a request waits there.
                self.focus = match self.focus {
                    Pane::Needs => Pane::Products,
                    Pane::Products => Pane::Tasks,
                    Pane::Tasks if !self.snap.sessions.waiting.is_empty() => Pane::Sessions,
                    Pane::Tasks | Pane::Sessions => Pane::Needs,
                };
                self.close_details();
            }
            // Enter does nothing in the details; esc goes back.
            KeyCode::Enter if !self.details => self.open_details(),
            _ => {}
        }
        true
    }

    /// The line over the footer: an error, a write in progress, or the last result. The bool is
    /// true for an error.
    pub fn status(&self) -> Option<(String, bool)> {
        if let Some(Err(e)) = &self.note {
            return Some((e.clone(), true));
        }
        if let Some(b) = &self.busy {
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
        if self.conn_open {
            return vec![("↑↓ J/K", "scroll"), ("r", "read again"), ("q/esc", "close")];
        }
        let mut keys = vec![("↑↓", "select"), ("shift+tab", "pane")];
        if !self.details && self.task().is_some() {
            keys.push(("enter", "details"));
        }
        keys.push(if self.details { ("esc", "back to the list") } else { ("esc", "back") });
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
        let (atx, arx) = channel();
        let (mtx, mrx) = channel();
        let mut v = Self::with(atx, mrx, checks);
        // Each test has its own place for a parked supervisor job, apart from the dashboard's.
        v.parked_job = Box::leak(Box::new(Mutex::new(None)));
        mtx.send(Msg::Snapshot(Ok(snap))).unwrap();
        v.tick();
        (v, arx, mtx)
    }
}

/// What the supervisor does now, for the "Now" line at the top of the Build view. `checks` says
/// whether `/supervisor start` can start a stopped supervisor here.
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

/// The status line while a write waits for the presence check.
const PRESENCE: &str = "Waiting for Touch ID or the Mac password…";
/// The status line when the supervisor can't start, because this computer can't ask for the
/// presence check.
const NO_START: &str = "Not started: this needs Touch ID or the Mac password. Run `jazari build supervisor` in a terminal that stays open instead.";
/// The status line when the presence check before a start failed or was cancelled.
const NOT_STARTED: &str = "Not started: the presence check failed or was cancelled.";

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
    /// Whether the connections window of the view has the keys, so the dashboard's input field
    /// hides.
    pub fn owns_keys(&self) -> bool {
        self.conn_open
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
    fn open_details_stay_on_their_task_and_the_arrows_select_another() {
        let (mut v, _, tx) = BuildView::for_tests(snap(), true);
        v.on_key(code(KeyCode::Down));
        assert_eq!(v.task().map(|t| t.id), Some(7));
        v.on_key(code(KeyCode::Enter));
        assert!(v.details && v.keys().contains(&("esc", "back to the list")));
        // A reload adds a task that waits and comes first: the details stay on #7.
        let mut more = snap();
        more.tasks.push(row(1, "blocked", Some("Which name?"), None));
        tx.send(Msg::Snapshot(Ok(more))).unwrap();
        v.tick();
        assert_eq!(v.task().map(|t| t.id), Some(7));
        // The arrows select another task, and the details follow it.
        v.on_key(code(KeyCode::Up));
        assert_eq!((v.details, v.task().map(|t| t.id)), (true, Some(3)));
        v.on_key(code(KeyCode::Down));
        v.on_key(code(KeyCode::Esc));
        assert!(!v.details);
        assert_eq!(v.task().map(|t| t.id), Some(7), "the list selection followed the task to its new row");
    }

    #[test]
    fn a_summary_that_is_the_question_shows_once() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut s = snap();
        s.tasks[0].summary = "I added a test for the stderr change.".into();
        s.tasks[0].question = Some(s.tasks[0].summary.clone());
        let (mut v, _, _) = BuildView::for_tests(s.clone(), true);
        v.on_key(code(KeyCode::Down));
        v.on_key(code(KeyCode::Enter));
        let shown = |v: &BuildView| {
            let mut t = Terminal::new(TestBackend::new(110, 33)).unwrap();
            t.draw(|f| crate::build_ui::draw(f, f.area(), v)).unwrap();
            let buf = t.backend().buffer().clone();
            (0..33).map(|y| (0..110).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        assert_eq!(shown(&v).matches("stderr change").count(), 2, "the Needs you row and the question, but no summary");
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
    fn tab_reaches_from_sessions_while_a_request_waits_and_the_footer_has_no_answer_keys() {
        let (mut v, rx, _) = BuildView::for_tests(snap_with_request(), true);
        assert_eq!(v.snap.sessions.halted.len(), 1);
        for _ in 0..3 {
            v.on_key(code(KeyCode::BackTab));
        }
        assert_eq!(v.focus, Pane::Sessions);
        assert_eq!(v.snap.sessions.waiting.len(), 1);
        // The answers and approvals are in the dashboard's docked box, not in this view.
        for k in ['y', 'n', 'a', '1', 'c', 'S', '/'] {
            assert!(v.on_key(key(k)));
        }
        assert!(sent(&rx).is_empty() && v.status().is_none());
        assert_eq!(v.keys(), [("↑↓", "select"), ("shift+tab", "pane"), ("esc", "back")]);
        v.on_key(code(KeyCode::BackTab));
        assert_eq!(v.focus, Pane::Needs);
    }


    #[test]
    fn tab_skips_from_sessions_when_no_request_waits() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        for _ in 0..3 {
            v.on_key(code(KeyCode::BackTab));
        }
        assert_eq!(v.focus, Pane::Needs);
    }

    #[test]
    fn enter_never_closes_the_details_and_esc_goes_back_one_level() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        v.on_key(code(KeyCode::Enter));
        assert!(v.details);
        v.on_key(code(KeyCode::Enter));
        assert!(v.details, "enter does nothing in the details");
        assert!(v.on_key(key('q')) && v.details, "a letter does nothing");
        assert!(v.on_key(code(KeyCode::Esc)));
        assert!(!v.details, "esc closes the details first");
        assert!(!v.on_key(code(KeyCode::Esc)), "then esc leaves the view");
    }

    #[test]
    fn the_footer_lists_only_the_keys_that_work() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        assert_eq!(v.keys(), [("↑↓", "select"), ("shift+tab", "pane"), ("enter", "details"), ("esc", "back")]);
        v.on_key(code(KeyCode::Enter));
        assert_eq!(v.keys(), [("↑↓", "select"), ("shift+tab", "pane"), ("esc", "back to the list")]);
        v.on_key(code(KeyCode::BackTab));
        assert!(!v.details);
        assert_eq!(v.focus, Pane::Products);
        assert_eq!(v.keys(), [("↑↓", "select"), ("shift+tab", "pane"), ("esc", "back")], "no task is selected in Products");
        v.open_connections();
        assert_eq!(v.keys(), [("↑↓ J/K", "scroll"), ("r", "read again"), ("q/esc", "close")]);
    }

    #[test]
    fn a_docked_answer_is_sent_with_the_presence_check_and_its_result_goes_back() {
        let (mut v, rx, tx) = BuildView::for_tests(snap(), true);
        assert!(v.answer_docked(Action::Pick { task: 7, label: "MessageBird".into() }));
        assert_eq!(sent(&rx), vec![Action::Pick { task: 7, label: "MessageBird".into() }]);
        assert_eq!(v.status(), Some((PRESENCE.into(), false)), "then Touch ID confirms it");
        assert!(!v.answer_docked(Action::Deny { task: 3 }), "one answer at a time");
        assert_eq!(v.docked_result.take(), Some(Err("Another answer is still being sent.".into())));
        tx.send(Msg::Done(Ok("Task #7 is back in the queue with your answer.".into()))).unwrap();
        v.tick();
        assert_eq!(v.docked_result.take(), Some(Ok("Task #7 is back in the queue with your answer.".into())));
        assert!(v.busy.is_none());
    }

    #[test]
    fn without_a_presence_check_approvals_are_refused_and_answers_are_sent() {
        let (mut v, rx, tx) = BuildView::for_tests(snap(), false);
        assert!(!v.answer_docked(Action::Approve { task: 3 }));
        assert_eq!(v.docked_result.take(), Some(Err(NO_CHECK.into())));
        assert!(sent(&rx).is_empty());
        assert!(v.answer_docked(Action::Pick { task: 7, label: "Twilio".into() }));
        assert_eq!(sent(&rx), vec![Action::Pick { task: 7, label: "Twilio".into() }]);
        assert_eq!(v.status(), Some(("Sending…".into(), false)), "no Touch ID to wait for");
        tx.send(Msg::Done(Err("this choice crosses a hard line".into()))).unwrap();
        v.tick();
        assert_eq!(v.docked_result.take(), Some(Err("this choice crosses a hard line".into())));
        assert_eq!(v.status(), Some(("this choice crosses a hard line".into(), true)));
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
        let mut v = BuildView::with(atx, mrx, true);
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
        v.on_key(code(KeyCode::BackTab));
        v.on_key(code(KeyCode::BackTab));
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

    /// Fakes for the supervisor: what the presence check answers, and a start that waits for `go`.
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
    fn a_start_asks_the_presence_check_and_shows_each_step() {
        let (mut v, _, mtx) = BuildView::for_tests(stopped(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        assert!(screen(&v, 110, 33).contains("supervisor stopped"));
        assert!(screen(&v, 110, 33).contains("The supervisor is stopped, so no task starts. Type /supervisor start to start it."));
        assert!(v.set_supervisor(true));
        assert_eq!(v.status(), Some((PRESENCE.into(), false)));
        settle(&mut v, |v| v.supervisor() == SupervisorState::Starting);
        assert_eq!(*f.asked.lock().unwrap(), ["start the supervisor"]);
        let text = screen(&v, 182, 37);
        assert!(text.contains("starting the supervisor…") && !text.contains("supervisor stopped"), "{text}");
        assert!(text.contains("Starting the supervisor: it checks the roles and the judges first."), "{text}");
        // A store reading without the heartbeat yet keeps "starting".
        mtx.send(Msg::Snapshot(Ok(stopped()))).unwrap();
        v.tick();
        assert_eq!(v.supervisor(), SupervisorState::Starting);
        assert!(!v.set_supervisor(true));
        f.go.send(Ok("The supervisor runs. Log: /x/logs/supervisor.log".into())).unwrap();
        settle(&mut v, |v| v.job.is_none());
        assert_eq!(*f.started.lock().unwrap(), 1, "a second start while it starts does nothing");
        assert_eq!(v.supervisor(), SupervisorState::Running);
        assert!(screen(&v, 110, 33).contains("supervisor running"));
        assert_eq!(v.status(), Some(("The supervisor runs. Log: /x/logs/supervisor.log".into(), false)));
    }

    #[test]
    fn a_failed_start_shows_the_reason_and_the_log() {
        let (mut v, _, _) = BuildView::for_tests(stopped(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        v.set_supervisor(true);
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
        v.set_supervisor(true);
        settle(&mut v, |v| v.job.is_none());
        assert_eq!(*f.started.lock().unwrap(), 0);
        assert_eq!(v.status(), Some((NOT_STARTED.into(), true)));
        assert_eq!(v.supervisor(), SupervisorState::Stopped);
    }

    #[test]
    fn without_the_presence_check_a_start_gives_the_command_instead() {
        let (mut v, _, _) = BuildView::for_tests(stopped(), false);
        let f = fake_supervisor(&mut v, Presence::Unavailable);
        v.set_supervisor(true);
        assert!(v.job.is_none() && f.asked.lock().unwrap().is_empty());
        assert_eq!(*f.started.lock().unwrap(), 0);
        let (text, error) = v.status().unwrap();
        assert!(error && text.contains("`jazari build supervisor`"), "{text}");
        assert!(screen(&v, 110, 33).contains("Run `jazari build supervisor` to start it."));
    }

    #[test]
    fn a_stop_names_the_running_task_and_waits_for_the_heartbeat_to_end() {
        let mut sn = snap();
        sn.tasks.push(row(42, "running", None, None));
        let (mut v, _, mtx) = BuildView::for_tests(sn.clone(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        assert!(v.supervisor_running());
        assert!(!v.set_supervisor(true), "it already runs");
        assert!(v.set_supervisor(false));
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
    }

    #[test]
    fn esc_leaves_a_start_in_progress_for_the_next_view() {
        let (mut v, _, _) = BuildView::for_tests(stopped(), true);
        let f = fake_supervisor(&mut v, Presence::Confirmed);
        v.set_supervisor(true);
        settle(&mut v, |v| v.supervisor() == SupervisorState::Starting);
        assert!(!v.on_key(code(KeyCode::Esc)), "esc closes the view");
        assert!(v.job.is_none());
        // The dashboard opens a new view; the start's result arrives after that.
        let (mut next, _, _) = BuildView::for_tests(stopped(), true);
        next.parked_job = v.parked_job;
        drop(v);
        next.unpark();
        assert_eq!(next.supervisor(), SupervisorState::Starting);
        f.go.send(Ok("The supervisor runs.".into())).unwrap();
        settle(&mut next, |v| v.job.is_none());
        assert_eq!(next.status(), Some(("The supervisor runs.".into(), false)));
    }

    #[test]
    fn the_connections_box_takes_every_key_and_has_its_own() {
        let (mut v, rx, _) = BuildView::for_tests(snap(), true);
        v.conn = Some(crate::jazari::connections::sample(true));
        assert!(!v.owns_keys());
        v.open_connections();
        assert!(v.conn_open && v.owns_keys());
        // The box scrolls with the same keys as the others, and nothing else acts on a task.
        v.conn_scroll_max.set(5);
        for k in ['1', 'a', 'y', 'n', 'c', 'S', 'L', '/', ':'] {
            assert!(v.on_key(key(k)));
        }
        assert!(v.conn_open && v.status().is_none());
        v.on_key(code(KeyCode::Down));
        v.on_key(key('j'));
        assert_eq!(v.conn_scroll, 2);
        v.on_key(code(KeyCode::PageDown));
        assert_eq!(v.conn_scroll, 5, "scrolling stops at the last row");
        v.on_key(key('g'));
        assert_eq!(v.conn_scroll, 0);
        assert!(sent(&rx).is_empty());
        // `q` and esc close the box and do not leave the view.
        assert!(v.on_key(key('q')));
        assert!(!v.conn_open && v.conn.is_some());
        v.open_connections();
        assert!(v.on_key(code(KeyCode::Esc)));
        assert!(!v.conn_open);
        assert!(!v.on_key(code(KeyCode::Esc)), "then esc leaves the view");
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
        // Opening the box and `r` in it ask for a new read.
        v.open_connections();
        assert!(poked.try_recv().is_ok());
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
    fn capital_j_k_and_g_scroll_the_connections_box() {
        let (mut v, _, _) = BuildView::for_tests(snap(), true);
        v.open_connections();
        v.conn_scroll_max.set(8);
        v.on_key(key('J'));
        assert_eq!(v.conn_scroll, 3);
        v.on_key(key('J'));
        v.on_key(key('J'));
        assert_eq!(v.conn_scroll, 8, "stops at the last row");
        v.on_key(key('K'));
        assert_eq!(v.conn_scroll, 5);
        v.on_key(key('G'));
        assert_eq!(v.conn_scroll, 8);
        v.on_key(key('g'));
        assert_eq!(v.conn_scroll, 0);
    }
}
