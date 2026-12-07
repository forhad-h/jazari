//! The Build view's chat view: one discussion as a transcript, with an input box that is always
//! ready to type. `c` opens the discussion about the selected task, `C` the product's discussion,
//! and `/discuss` in the command line opens it too. Each message goes to the chat engine on a
//! thread: it reads jazari's state with its tools, and each tool that runs shows in the status
//! line. The reply comes back through a channel read in `tick()`. The ways to settle under
//! jazari's last reply are numbered buttons. A button runs its command through the same runner
//! as the Build view's command line, so the same presence checks apply.

use crate::build_view::Runner;
use crate::jazari::commands::{self, About, Command, Ctx};
use crate::jazari::dashboard::{NO_CHECK, Snapshot};
use crate::jazari::discuss::{self, Settle, Thread, Turn, Who};
use crate::jazari::shell::Outcome;
use crate::prompt_view::TextBox;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// The rows that PageUp and PageDown scroll.
const PAGE: i32 = 10;
/// The rows that one turn of the mouse wheel scrolls.
const WHEEL: i32 = 3;
/// The most discussions that the thread list shows.
pub const LIST_LEN: usize = 10;
/// The status line while a pick waits for the presence check.
const PRESENCE: &str = "Waiting for Touch ID or the Mac password…";
const THINKING: &str = "jazari is still thinking. Send your next message when the reply is in.";
/// The keys that pick a way to settle, as the footer and the buttons show them.
pub const SETTLE_KEYS: &str = "alt+1-3";
const RUNNING: &str = "A command is still running. Wait for its reply.";

/// What the chat view reads and writes, so tests run without the store or the model.
pub trait Talk: Send + Sync {
    /// The discussion that `about` names, made or used again. `current` is the product that
    /// `About::Current` uses when no discussion is open.
    fn start(&self, about: &About, current: Option<&str>) -> Result<i64, String>;
    fn load(&self, id: i64) -> Result<(Thread, Vec<Turn>), String>;
    /// Records the founder's turn and returns jazari's reply. It can take a few minutes.
    fn say(&self, id: i64, text: &str) -> Result<Turn, String>;
    /// [`Talk::say`], showing each step of the work through `step`.
    fn say_with_steps(&self, id: i64, text: &str, step: crate::control::Progress) -> Result<Turn, String> {
        let _ = step;
        self.say(id, text)
    }
    fn close(&self, id: i64, settled: bool) -> Result<(), String>;
    fn threads(&self) -> Result<Vec<Thread>, String>;
}

/// jazari's store and the real model.
pub struct Live;

fn text(e: anyhow::Error) -> String {
    e.to_string()
}

impl Talk for Live {
    fn start(&self, about: &About, current: Option<&str>) -> Result<i64, String> {
        let store = discuss::live_store().map_err(text)?;
        discuss::pick(&store, about, current, crate::now()).map_err(text)
    }

    fn load(&self, id: i64) -> Result<(Thread, Vec<Turn>), String> {
        let store = discuss::live_store().map_err(text)?;
        Ok((discuss::thread(&store, id).map_err(text)?, discuss::turns(&store, id).map_err(text)?))
    }

    fn say(&self, id: i64, line: &str) -> Result<Turn, String> {
        self.say_with_steps(id, line, Box::new(|_: &str| {}))
    }

    /// The chat engine answers, with the sessions on this computer.
    fn say_with_steps(&self, id: i64, line: &str, step: crate::control::Progress) -> Result<Turn, String> {
        let store = discuss::live_store().map_err(text)?;
        let step = std::sync::Mutex::new(Some(step));
        let engine = |question: &str, place: &crate::request::Place, memory: String| {
            let window = crate::model::auto_compact_window();
            let rows = crate::live::load_sessions(false).values().map(|s| crate::control::sessions::Row::of(s, window)).collect();
            match crate::control::Live::open(rows) {
                Ok(live) => {
                    let live = live.with_memory(memory);
                    let live = match step.lock().ok().and_then(|mut s| s.take()) {
                        Some(f) => live.reporting(f),
                        None => live,
                    };
                    crate::control::read(question, &crate::request::From::Dashboard, place, &live)
                }
                Err(e) => crate::control::Read { answer: crate::control::Answer::code(&format!("Couldn't open jazari's data: {e:#}")), sources: Vec::new() },
            }
        };
        discuss::say_engine(&store, id, line, crate::now(), &engine, &discuss::Git).map_err(text)
    }

    fn close(&self, id: i64, settled: bool) -> Result<(), String> {
        let store = discuss::live_store().map_err(text)?;
        discuss::close(&store, id, settled, crate::now()).map_err(text)
    }

    fn threads(&self) -> Result<Vec<Thread>, String> {
        let store = discuss::live_store().map_err(text)?;
        discuss::threads(&store, LIST_LEN).map_err(text)
    }
}

enum Msg {
    Loaded(Result<(Thread, Vec<Turn>), String>),
    /// jazari's reply to a turn in the discussion with this id.
    Said(i64, Result<Turn, String>),
    /// A step of the work on that reply, such as "reading the report of #119…".
    Step(i64, String),
    /// A command's reply. The label is set when the command was a way to settle.
    Ran(Option<String>, Outcome),
    Closed(Result<String, String>),
    Threads(Result<Vec<Thread>, String>),
}

/// The list of discussions over the transcript.
pub struct ThreadList {
    pub all: Vec<Thread>,
    pub sel: usize,
}

pub struct ChatView {
    /// None until the discussion is loaded.
    pub thread: Option<Thread>,
    pub turns: Vec<Turn>,
    pub input: TextBox,
    /// When the message that waits for jazari's reply was sent.
    pub thinking: Option<Instant>,
    /// The step of the work on that reply, such as "reading the report of #119…".
    pub step: Option<String>,
    /// What the status line says while a command runs.
    pub running: Option<String>,
    /// The last result, for the status line. Err is shown in red.
    pub note: Option<Result<String, String>>,
    /// The transcript row at the top of the pane. None follows the newest turn.
    pub scroll: Option<u16>,
    /// The last row that scrolling can bring to the top, set when the transcript is drawn.
    pub last_row: Cell<u16>,
    pub list: Option<ThreadList>,
    /// The task's state from the Build view's lists, as in "blocked: waits for your answer".
    pub task_state: Option<String>,
    /// The view asks the Build view to close it.
    pub leave: bool,
    /// What the Build view's status line shows after the view closed.
    pub parting: Option<Result<String, String>>,
    /// A message typed before the discussion was loaded. It is sent after the load.
    queued: Option<String>,
    /// The product that a command names when it names none, until the discussion is loaded.
    current: Option<String>,
    products: Vec<String>,
    checks: bool,
    talk: Arc<dyn Talk>,
    run: Runner,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl ChatView {
    /// Opens the discussion that `about` names. `first` is sent as the first message after the
    /// load. `ctx` holds the product names and the product that commands use when they name none.
    pub fn open(about: About, first: Option<String>, ctx: Ctx, checks: bool, talk: Arc<dyn Talk>, run: Runner) -> Self {
        let (tx, rx) = channel();
        let v = ChatView {
            thread: None,
            turns: Vec::new(),
            input: TextBox::default(),
            thinking: None,
            step: None,
            running: None,
            note: None,
            scroll: None,
            last_row: Cell::new(0),
            list: None,
            task_state: None,
            leave: false,
            parting: None,
            queued: first.filter(|t| !t.trim().is_empty()),
            current: ctx.current,
            products: ctx.products,
            checks,
            talk,
            run,
            tx,
            rx,
        };
        let (talk, tx, current) = (v.talk.clone(), v.tx.clone(), v.current.clone());
        std::thread::spawn(move || {
            let loaded = talk.start(&about, current.as_deref()).and_then(|id| talk.load(id));
            let _ = tx.send(Msg::Loaded(loaded));
        });
        v
    }

    /// Reads the replies that came back, and the task's state from the Build view's lists.
    pub fn tick(&mut self, snap: &Snapshot) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded(Ok((thread, turns))) => {
                    let switched = self.thread.as_ref().is_none_or(|t| t.id != thread.id);
                    (self.thread, self.turns) = (Some(thread), turns);
                    if switched {
                        self.scroll = None;
                    }
                    if let Some(first) = self.queued.take() {
                        self.send(first);
                    }
                }
                Msg::Loaded(Err(e)) => self.note = Some(Err(format!("Couldn't open the discussion: {e}"))),
                Msg::Step(id, line) => {
                    if self.thinking.is_some() && self.thread.as_ref().is_some_and(|t| t.id == id) {
                        self.step = Some(line);
                    }
                }
                Msg::Said(id, result) => {
                    (self.thinking, self.step) = (None, None);
                    match result {
                        Ok(turn) if self.thread.as_ref().is_some_and(|t| t.id == id) => self.turns.push(turn),
                        Ok(_) => {}
                        Err(e) => self.note = Some(Err(format!("No reply: {e}"))),
                    }
                }
                Msg::Ran(settle, out) => {
                    self.running = None;
                    self.note = Some(match out {
                        Outcome::Quit => Ok("esc goes back to the Build view.".into()),
                        Outcome::Reply(r) if r.failed => Err(r.text),
                        Outcome::Reply(r) => match settle {
                            Some(label) => Ok(format!("Settled: {label}")),
                            None => Ok(r.text.lines().next().unwrap_or("").to_string()),
                        },
                    });
                    // A settle command marks the discussion as settled: show its new status.
                    self.reload();
                }
                Msg::Closed(Ok(note)) => {
                    self.parting = Some(Ok(note));
                    self.leave = true;
                }
                Msg::Closed(Err(e)) => self.note = Some(Err(e)),
                Msg::Threads(Ok(all)) => {
                    let sel = self.thread.as_ref().and_then(|t| all.iter().position(|x| x.id == t.id)).unwrap_or(0);
                    self.list = Some(ThreadList { all, sel });
                }
                Msg::Threads(Err(e)) => self.note = Some(Err(e)),
            }
        }
        self.task_state = self.thread.as_ref().and_then(|t| t.task).and_then(|id| snap.tasks.iter().find(|r| r.id == id)).map(|r| {
            let waits = match (&r.question, &r.approval) {
                _ if r.status != "blocked" => "",
                (Some(_), _) => ": waits for your answer",
                (None, Some(_)) => ": waits for your approval",
                _ => "",
            };
            format!("{}{waits}", r.status)
        });
    }

    fn reload(&self) {
        let Some(id) = self.thread.as_ref().map(|t| t.id) else { return };
        let (talk, tx) = (self.talk.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Loaded(talk.load(id)));
        });
    }

    /// What the discussion is about, for the view's title.
    pub fn header(&self) -> String {
        let Some(t) = &self.thread else { return "💬 Opening the discussion…".into() };
        let mut out = match t.task {
            Some(id) => {
                let title = t.title.strip_prefix(&format!("#{id} ")).unwrap_or(&t.title);
                format!("💬 #{id} · {title}")
            }
            None => format!("💬 {} · project", t.product),
        };
        if let Some(s) = &self.task_state {
            out.push_str(&format!(" · {s}"));
        }
        out
    }

    /// The ways to settle under jazari's last reply, while the discussion is open.
    pub fn offers(&self) -> &[Settle] {
        match (self.thread.as_ref(), self.turns.last()) {
            (Some(t), Some(last)) if t.status == "open" && last.who == Who::Jazari && self.thinking.is_none() => &last.settle,
            _ => &[],
        }
    }

    /// Every key of the chat view, for the footer. Letters, digits and `?` are always typed, so
    /// every action uses a key that types nothing.
    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        if self.list.is_some() {
            return vec![("↑↓", "select"), ("enter", "open"), ("esc", "close the list")];
        }
        let mut keys = vec![("enter", "send")];
        if !self.offers().is_empty() {
            keys.push((SETTLE_KEYS, "settle"));
        }
        keys.extend([("↑↓ shift+↑↓", "scroll"), ("ctrl+g/ctrl+e", "top/bottom"), ("ctrl+t", "threads"), ("ctrl+d", "close thread"), ("esc", "back")]);
        keys
    }

    /// Scrolls the transcript with the mouse wheel.
    pub fn on_wheel(&mut self, down: bool) {
        self.scroll_by(if down { WHEEL } else { -WHEEL });
    }

    /// The line over the input box. The bool is true for an error.
    pub fn status(&self) -> Option<(String, bool)> {
        if let Some(Err(e)) = &self.note {
            return Some((e.clone(), true));
        }
        if let Some(r) = &self.running {
            return Some((r.clone(), false));
        }
        if let Some(at) = self.thinking {
            let step = self.step.as_deref().map(|s| format!("{s} ")).unwrap_or_default();
            return Some((format!("jazari is thinking… {step}{}s. You can scroll and type your next message.", at.elapsed().as_secs()), false));
        }
        if let Some(Ok(n)) = &self.note {
            return Some((n.clone(), false));
        }
        if self.scroll.is_some_and(|s| s < self.last_row.get()) {
            return Some(("You scrolled up. ctrl+e or ↓ goes back to the newest turn.".into(), false));
        }
        None
    }

    fn busy(&mut self) -> bool {
        if self.running.is_some() {
            self.note = Some(Err(RUNNING.into()));
            return true;
        }
        false
    }

    fn scroll_by(&mut self, d: i32) {
        let last = self.last_row.get();
        let top = (i32::from(self.scroll.unwrap_or(last)) + d).clamp(0, last.into()) as u16;
        self.scroll = (top < last).then_some(top);
    }

    fn ctx(&self) -> Ctx {
        Ctx { products: self.products.clone(), current: self.thread.as_ref().map(|t| t.product.clone()).or_else(|| self.current.clone()) }
    }

    /// Pasted text goes into the input box, on one line.
    pub fn on_paste(&mut self, pasted: &str) {
        for c in pasted.chars() {
            self.input.on_key(KeyEvent::from(KeyCode::Char(if c == '\n' || c == '\r' { ' ' } else { c })));
        }
    }

    /// Handles a key. The view sets `leave` when it should close.
    pub fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if let Some(list) = self.list.as_mut() {
            match key.code {
                KeyCode::Up => list.sel = list.sel.saturating_sub(1),
                KeyCode::Down => list.sel = (list.sel + 1).min(list.all.len().saturating_sub(1)),
                KeyCode::Enter => {
                    let id = list.all.get(list.sel).map(|t| t.id);
                    self.list = None;
                    if let Some(id) = id {
                        self.switch(id);
                    }
                }
                KeyCode::Esc => self.list = None,
                KeyCode::Char('t') if ctrl => self.list = None,
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.note = None;
                self.leave = true;
            }
            KeyCode::Char('d') if ctrl && !alt => self.close(false),
            KeyCode::Char('t') if ctrl && !alt => self.show_threads(),
            // Alt with a digit picks. Ctrl with a digit picks too, where the terminal sends it.
            // Ctrl and Alt together are AltGr on Windows, which types a character.
            KeyCode::Char(c @ '1'..='3') if (ctrl || alt) && !(ctrl && alt) => self.pick(c as usize - '1' as usize),
            KeyCode::Char('g') if ctrl && !alt => self.scroll = (self.last_row.get() > 0).then_some(0),
            KeyCode::Char('e') if ctrl && !alt => self.scroll = None,
            // The box has one line, so the arrows always scroll: one line each, and three with Shift.
            // The page keys stay as an extra.
            KeyCode::Up | KeyCode::Down if crate::keys::shift_scroll(key).is_some() => self.scroll_by(crate::keys::shift_scroll(key).unwrap_or(0)),
            KeyCode::Up => self.scroll_by(-1),
            KeyCode::Down => self.scroll_by(1),
            KeyCode::PageUp => self.scroll_by(-PAGE),
            KeyCode::PageDown => self.scroll_by(PAGE),
            KeyCode::Enter => self.submit(),
            _ => {
                self.input.on_key(key);
            }
        }
    }

    /// Sends the input box: a message, or a command line when it starts with `/`.
    fn submit(&mut self) {
        let typed = self.input.text().trim().to_string();
        if typed.is_empty() {
            return;
        }
        if !typed.starts_with('/') {
            self.send(typed);
            return;
        }
        match commands::parse(&typed, &self.ctx()) {
            Command::Done { settled } => self.close(settled),
            Command::Threads => self.show_threads(),
            Command::Quit => self.leave = true,
            Command::Discuss { about: About::Current, text: Some(t) } => {
                self.send(t);
                return;
            }
            Command::Discuss { about, text } => {
                if self.thinking.is_some() {
                    self.note = Some(Err(THINKING.into()));
                    return;
                }
                self.queued = text;
                self.load_about(about);
            }
            _ => {
                if !self.run_line(typed, None) {
                    return;
                }
            }
        }
        self.input = TextBox::default();
    }

    /// Shows the founder's turn at once and asks jazari on a thread.
    fn send(&mut self, text: String) {
        let Some(t) = &self.thread else {
            // Sent after the load.
            self.queued = Some(text);
            self.input = TextBox::default();
            return;
        };
        if t.status != "open" {
            self.note = Some(Err(format!("This discussion is {}. esc, then c or C, starts a new one.", t.status)));
            return;
        }
        if self.thinking.is_some() {
            self.note = Some(Err(THINKING.into()));
            return;
        }
        let id = t.id;
        self.turns.push(Turn { who: Who::Founder, text: text.clone(), at: crate::now(), settle: Vec::new() });
        self.input = TextBox::default();
        (self.thinking, self.note, self.scroll) = (Some(Instant::now()), None, None);
        let (talk, tx) = (self.talk.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let steps = tx.clone();
            let step: crate::control::Progress = Box::new(move |line: &str| {
                let _ = steps.send(Msg::Step(id, line.to_string()));
            });
            let _ = tx.send(Msg::Said(id, talk.say_with_steps(id, &text, step)));
        });
    }

    /// Runs a way to settle through the Build view's runner.
    fn pick(&mut self, n: usize) {
        let Some(s) = self.offers().get(n).cloned() else { return };
        self.run_line(s.command, Some(s.label));
    }

    /// Runs a command line on a thread, with the same checks as the Build view's command line.
    /// False when it was refused here.
    fn run_line(&mut self, line: String, settle: Option<String>) -> bool {
        if self.busy() {
            return false;
        }
        let ctx = self.ctx();
        let cmd = commands::parse(&line, &ctx);
        if cmd.requires_presence() && !self.checks {
            self.note = Some(Err(NO_CHECK.into()));
            return false;
        }
        self.running = Some(if cmd.needs_presence() && self.checks { PRESENCE.into() } else { format!("Running {}…", crate::hook::truncate(&line, 60)) });
        self.note = None;
        let (run, tx) = (self.run.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let out = run(&line, ctx.current.as_deref());
            let _ = tx.send(Msg::Ran(settle, out));
        });
        true
    }

    fn close(&mut self, settled: bool) {
        let Some(t) = self.thread.clone() else { return };
        if self.busy() {
            return;
        }
        let (talk, tx) = (self.talk.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let done = talk.close(t.id, settled).map(|()| format!("Discussion {} is {}: {}.", t.id, if settled { "settled" } else { "closed" }, t.title));
            let _ = tx.send(Msg::Closed(done));
        });
    }

    fn show_threads(&mut self) {
        let (talk, tx) = (self.talk.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Threads(talk.threads()));
        });
    }

    fn switch(&mut self, id: i64) {
        if self.thinking.is_some() {
            self.note = Some(Err(THINKING.into()));
            return;
        }
        self.note = None;
        let (talk, tx) = (self.talk.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Loaded(talk.load(id)));
        });
    }

    fn load_about(&mut self, about: About) {
        self.note = None;
        let (talk, tx, current) = (self.talk.clone(), self.tx.clone(), self.ctx().current);
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Loaded(talk.start(&about, current.as_deref()).and_then(|id| talk.load(id))));
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::jazari::commands::Reply;
    use crate::jazari::dashboard::TaskRow;
    use std::sync::Mutex;
    use std::time::Duration;

    /// A discussion store in memory. `say` waits for `gate` when it is set, and replies with
    /// `settle` as the ways to settle.
    #[derive(Default)]
    pub(crate) struct FakeTalk {
        pub log: Mutex<Vec<String>>,
        pub thread: Mutex<Option<Thread>>,
        pub turns: Mutex<Vec<Turn>>,
        pub gate: Mutex<Option<Receiver<()>>>,
        pub settle: Vec<Settle>,
    }

    impl Talk for FakeTalk {
        fn start(&self, about: &About, current: Option<&str>) -> Result<i64, String> {
            self.log.lock().unwrap().push(format!("start {about:?} {current:?}"));
            let (task, product, title) = match about {
                About::Task(id) => (Some(*id), "shop".to_string(), format!("#{id} Fix the login")),
                About::Product(p) => (None, p.clone(), format!("{p}, the whole product")),
                About::Current => (None, current.unwrap_or("shop").to_string(), "current".into()),
            };
            let id = task.unwrap_or(100);
            *self.thread.lock().unwrap() = Some(Thread { id, product, task, title, status: "open".into(), updated: 0.0 });
            Ok(id)
        }
        fn load(&self, _: i64) -> Result<(Thread, Vec<Turn>), String> {
            Ok((self.thread.lock().unwrap().clone().ok_or("none")?, self.turns.lock().unwrap().clone()))
        }
        fn say(&self, id: i64, text: &str) -> Result<Turn, String> {
            self.log.lock().unwrap().push(format!("say {id} {text}"));
            if let Some(gate) = self.gate.lock().unwrap().as_ref() {
                gate.recv().unwrap();
            }
            let founder = Turn { who: Who::Founder, text: text.into(), at: 0.0, settle: vec![] };
            let reply = Turn { who: Who::Jazari, text: format!("About {text}: it waits for you."), at: 0.0, settle: self.settle.clone() };
            self.turns.lock().unwrap().extend([founder, reply.clone()]);
            Ok(reply)
        }
        /// The engine's first step, then the reply.
        fn say_with_steps(&self, id: i64, text: &str, step: crate::control::Progress) -> Result<Turn, String> {
            step(&format!("reading #{id}…"));
            self.say(id, text)
        }
        fn close(&self, id: i64, settled: bool) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("close {id} {settled}"));
            if let Some(t) = self.thread.lock().unwrap().as_mut() {
                t.status = if settled { "settled" } else { "closed" }.into();
            }
            Ok(())
        }
        fn threads(&self) -> Result<Vec<Thread>, String> {
            let mut all: Vec<Thread> = self.thread.lock().unwrap().clone().into_iter().collect();
            all.push(Thread { id: 5, product: "cafe".into(), task: None, title: "cafe, the whole product".into(), status: "open".into(), updated: 0.0 });
            Ok(all)
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn typed(v: &mut ChatView, text: &str) {
        for c in text.chars() {
            v.on_key(key(c));
        }
    }

    pub(crate) fn snap() -> Snapshot {
        let task = TaskRow {
            id: 24,
            product: "shop".into(),
            role: "engineer".into(),
            title: "Fix the login".into(),
            status: "blocked".into(),
            summary: String::new(),
            brief: String::new(),
            branch: None,
            question: Some("Which provider?\n1. Stripe\n2. Paddle".into()),
            approval: None,
            answered_by: None,
            answered: None,
            updated: 0.0,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        };
        Snapshot { tasks: vec![task], current: Some("shop".into()), exists: true, ..Default::default() }
    }

    fn ctx() -> Ctx {
        Ctx { products: vec!["shop".into(), "cafe".into()], current: Some("shop".into()) }
    }

    /// A runner that logs each line and its product, and marks the discussion settled.
    fn runner(talk: Arc<FakeTalk>, lines: Arc<Mutex<Vec<String>>>) -> Runner {
        Arc::new(move |line: &str, current: Option<&str>| {
            lines.lock().unwrap().push(format!("{line} [{}]", current.unwrap_or("")));
            if let Some(t) = talk.thread.lock().unwrap().as_mut() {
                t.status = "settled".into();
            }
            Outcome::Reply(Reply::from(format!("Task #24 is back in the queue.\nThis settles discussion {}.", 24)))
        })
    }

    fn open(talk: Arc<FakeTalk>, checks: bool) -> (ChatView, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let v = ChatView::open(About::Task(24), None, ctx(), checks, talk.clone(), runner(talk, lines.clone()));
        let mut v = v;
        until(&mut v, |v| v.thread.is_some());
        (v, lines)
    }

    /// Ticks until `done` holds.
    fn until(v: &mut ChatView, done: impl Fn(&ChatView) -> bool) {
        let start = Instant::now();
        while !done(v) {
            assert!(start.elapsed() < Duration::from_secs(10), "it never happened");
            v.tick(&snap());
            std::thread::yield_now();
        }
    }

    fn stripe() -> Vec<Settle> {
        vec![Settle { label: "Use Stripe".into(), command: "/answer 24 Stripe".into() }, Settle { label: "Add an idea".into(), command: "/idea shop Gift cards".into() }]
    }

    pub(crate) fn screen(v: &ChatView, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::chat_ui::draw(f, f.area(), v)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn it_opens_the_discussion_about_a_task() {
        let talk = Arc::new(FakeTalk::default());
        let (v, _) = open(talk.clone(), true);
        assert_eq!(*talk.log.lock().unwrap(), ["start Task(24) Some(\"shop\")"]);
        assert_eq!(v.header(), "💬 #24 · Fix the login · blocked: waits for your answer");
        let s = screen(&v, 110, 33);
        assert!(s.contains("Nothing is said yet"), "{s}");
        assert!(v.offers().is_empty());
        assert_eq!(v.keys()[0], ("enter", "send"));
    }

    #[test]
    fn sending_shows_the_founder_turn_at_once_and_the_reply_when_it_arrives() {
        let (go, gate) = channel();
        let talk = Arc::new(FakeTalk { gate: Mutex::new(Some(gate)), ..Default::default() });
        let (mut v, _) = open(talk.clone(), true);
        typed(&mut v, "why is it blocked?");
        v.on_key(code(KeyCode::Enter));
        assert_eq!(v.turns.iter().map(|t| (t.who, t.text.as_str())).collect::<Vec<_>>(), [(Who::Founder, "why is it blocked?")]);
        assert!(v.thinking.is_some() && v.input.chars.is_empty());
        assert!(v.status().unwrap().0.starts_with("jazari is thinking"));
        assert!(screen(&v, 110, 33).contains("jazari is thinking"));
        // The view stays usable: the next message can be typed, but it waits for the reply.
        typed(&mut v, "and then?");
        v.on_key(code(KeyCode::Enter));
        assert_eq!(v.input.text(), "and then?", "kept in the box");
        assert_eq!(v.status(), Some((THINKING.into(), true)));
        go.send(()).unwrap();
        until(&mut v, |v| v.thinking.is_none());
        assert_eq!(v.turns.last().map(|t| (t.who, t.text.as_str())), Some((Who::Jazari, "About why is it blocked?: it waits for you.")));
        v.on_key(code(KeyCode::Enter));
        go.send(()).unwrap();
        until(&mut v, |v| v.thinking.is_none() && v.turns.len() == 4);
        assert_eq!(talk.log.lock().unwrap()[1..], ["say 24 why is it blocked?", "say 24 and then?"]);
    }

    #[test]
    fn the_status_line_shows_the_tool_that_runs() {
        let (go, gate) = channel();
        let talk = Arc::new(FakeTalk { gate: Mutex::new(Some(gate)), ..Default::default() });
        let (mut v, _) = open(talk, true);
        typed(&mut v, "why is #24 blocked?");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.step.is_some());
        assert!(v.status().unwrap().0.starts_with("jazari is thinking… reading #24…"), "{:?}", v.status());
        for (w, h) in [(182, 37), (110, 33)] {
            assert!(screen(&v, w, h).contains("reading #24…"), "{w}x{h}");
        }
        go.send(()).unwrap();
        until(&mut v, |v| v.thinking.is_none());
        assert_eq!(v.step, None, "the step ends with the reply");
    }

    #[test]
    fn the_ways_to_settle_are_buttons_and_a_pick_runs_the_command() {
        let talk = Arc::new(FakeTalk { settle: stripe(), ..Default::default() });
        let (mut v, lines) = open(talk.clone(), true);
        typed(&mut v, "ok");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.thinking.is_none());
        assert_eq!(v.offers().len(), 2);
        assert!(v.keys().contains(&("alt+1-3", "settle")));
        let s = screen(&v, 110, 33);
        assert!(s.contains("[1] Use Stripe") && s.contains("[2] Add an idea") && s.contains("/answer 24 Stripe") && s.contains("alt+1-3 picks"), "{s}");
        v.on_key(key('1'));
        assert!(v.running.is_none() && v.input.text() == "1", "a bare digit is typed, even into an empty box");
        v.on_key(code(KeyCode::Backspace));
        v.on_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
        assert!(v.running.is_none(), "no third button");
        v.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(v.status(), Some((PRESENCE.into(), false)), "an answer asks for Touch ID");
        until(&mut v, |v| v.running.is_none() && v.thread.as_ref().is_some_and(|t| t.status == "settled"));
        assert_eq!(*lines.lock().unwrap(), ["/answer 24 Stripe [shop]"]);
        assert_eq!(v.status(), Some(("Settled: Use Stripe".into(), false)));
        assert!(v.offers().is_empty(), "a settled discussion offers nothing");
        assert!(screen(&v, 110, 33).contains("settled"));

        // Ctrl with a digit picks while the box holds text.
        let talk = Arc::new(FakeTalk { settle: stripe(), ..Default::default() });
        let (mut v, lines) = open(talk, true);
        typed(&mut v, "ok");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.thinking.is_none());
        typed(&mut v, "hm");
        v.on_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::CONTROL));
        until(&mut v, |v| v.running.is_none());
        assert_eq!(*lines.lock().unwrap(), ["/idea shop Gift cards [shop]"]);
        assert_eq!(v.input.text(), "hm");
    }

    #[test]
    fn without_a_presence_check_a_pick_that_needs_one_is_refused() {
        let talk = Arc::new(FakeTalk { settle: stripe(), ..Default::default() });
        let (mut v, lines) = open(talk, false);
        typed(&mut v, "ok");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.thinking.is_none());
        v.on_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT));
        assert!(v.running.is_none(), "an idea needs the check");
        assert_eq!(v.status(), Some((NO_CHECK.into(), true)));
        assert!(lines.lock().unwrap().is_empty());
        // An answer goes on to the runner, which sends it and records it in the actions log.
        v.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_ne!(v.running.as_deref(), Some(PRESENCE));
        until(&mut v, |v| v.running.is_none());
        assert_eq!(lines.lock().unwrap().first().map(String::as_str), Some("/answer 24 Stripe [shop]"));
    }

    #[test]
    fn esc_leaves_and_keeps_the_thread_and_ctrl_d_closes_it() {
        let talk = Arc::new(FakeTalk::default());
        let (mut v, _) = open(talk.clone(), true);
        v.on_key(code(KeyCode::Esc));
        assert!(v.leave && v.parting.is_none());
        assert!(!talk.log.lock().unwrap().iter().any(|l| l.starts_with("close")), "esc keeps the thread open");

        let (mut v, _) = open(talk.clone(), true);
        v.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        until(&mut v, |v| v.leave);
        assert_eq!(talk.log.lock().unwrap().last().map(String::as_str), Some("close 24 false"));
        assert_eq!(v.parting, Some(Ok("Discussion 24 is closed: #24 Fix the login.".into())));

        let (mut v, _) = open(talk.clone(), true);
        typed(&mut v, "/done settled");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.leave);
        assert_eq!(talk.log.lock().unwrap().last().map(String::as_str), Some("close 24 true"));
    }

    #[test]
    fn letters_digits_and_question_marks_are_always_typed() {
        let talk = Arc::new(FakeTalk { settle: stripe(), ..Default::default() });
        let (mut v, lines) = open(talk, true);
        typed(&mut v, "ok");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.thinking.is_none());
        v.last_row.set(20);
        for first in ["Go with Stripe", "1 more thing", "? why", "JKgG"] {
            typed(&mut v, first);
            assert_eq!(v.input.text(), first, "typed into the empty box");
            assert!(v.scroll.is_none() && v.running.is_none() && v.list.is_none() && !v.leave, "{first}");
            v.input = TextBox::default();
        }
        assert!(lines.lock().unwrap().is_empty(), "no digit settled anything");
    }

    #[test]
    fn the_arrows_page_keys_wheel_and_ctrl_keys_scroll() {
        let talk = Arc::new(FakeTalk::default());
        let (mut v, _) = open(talk, true);
        v.last_row.set(20);
        typed(&mut v, "half a message");
        v.on_key(code(KeyCode::Up));
        assert_eq!(v.scroll, Some(19), "the arrows scroll while typing");
        assert!(v.status().unwrap().0.contains("scrolled up"));
        v.on_key(code(KeyCode::PageUp));
        assert_eq!(v.scroll, Some(9));
        v.on_wheel(false);
        assert_eq!(v.scroll, Some(6));
        v.on_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert_eq!(v.scroll, Some(0));
        v.on_wheel(true);
        assert_eq!(v.scroll, Some(3));
        v.on_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(v.scroll, None, "ctrl+e follows the newest turn again");
        v.on_key(code(KeyCode::Up));
        v.on_key(code(KeyCode::Down));
        assert_eq!(v.scroll, None, "scrolling back to the bottom follows again");
        assert_eq!(v.input.text(), "half a message", "scrolling keeps the text");
        assert!(v.keys().iter().all(|(k, _)| !k.contains('?')), "the footer lists every key");
    }

    #[test]
    fn the_thread_list_switches_the_discussion() {
        let talk = Arc::new(FakeTalk::default());
        let (mut v, _) = open(talk.clone(), true);
        v.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        until(&mut v, |v| v.list.is_some());
        assert!(screen(&v, 110, 33).contains("cafe, the whole product"));
        v.on_key(code(KeyCode::Esc));
        assert!(v.list.is_none() && !v.leave, "esc closes only the list");
        typed(&mut v, "/discuss cafe");
        v.on_key(code(KeyCode::Enter));
        until(&mut v, |v| v.thread.as_ref().is_some_and(|t| t.product == "cafe"));
        assert_eq!(v.header(), "💬 cafe · project");
    }

    #[test]
    fn shift_arrows_scroll_three_lines_while_typing_and_ctrl_a_moves_to_the_start() {
        let talk = Arc::new(FakeTalk::default());
        let (mut v, _) = open(talk, true);
        v.last_row.set(20);
        typed(&mut v, "JK");
        assert_eq!((v.input.text().as_str(), v.scroll), ("JK", None), "J and K are letters");
        v.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(v.scroll, Some(17));
        v.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(v.scroll, None, "back at the bottom it follows again");
        assert_eq!(v.input.text(), "JK");
        v.on_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        typed(&mut v, ">");
        assert_eq!(v.input.text(), ">JK");
        assert!(v.keys().iter().any(|(k, _)| k.contains("shift+↑↓")));
    }
}
