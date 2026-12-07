//! The build shell that `jazari build` opens. The supervisor's messages scroll in the terminal.
//! A status line and an input line stay at the bottom, and the founder types the same commands as
//! in Telegram.
//!
//! The supervisor runs as a child process (`jazari build supervisor`), and a thread reads its output.
//! So its messages print above the input line, and its own stop on SIGINT lets the running task
//! finish. When another supervisor already runs (the background service or another terminal),
//! the shell starts none. It then shows the work and takes commands, and the commands reach that
//! supervisor through the shared store.

use super::commands::{self, Command, Ops, Surface};
use super::dashboard::Presence;
use super::store;
use crate::request::gate::Proof;
use crate::request::paths;
use ratatui::crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    queue,
    style::Print,
    terminal::{self, Clear, ClearType},
};
use std::collections::HashSet;
use std::io::{BufRead, IsTerminal, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const PROMPT: &str = "› ";
/// How often the status line reads the store again.
const STATUS_EVERY: Duration = Duration::from_secs(2);

const NO_CHECK: &str = "Not sent: this needs Touch ID or the Mac password, and this computer can't ask for them. Run it as a command line instead, for example `jazari build approve 14`.";

// ---------- the input line ----------

/// What one key does to the input line.
#[derive(Debug, PartialEq)]
pub enum Key {
    None,
    /// Enter: the line to run.
    Submit(String),
    /// Ctrl-D on an empty line.
    Quit,
    /// Ctrl-C on an empty line.
    Interrupt,
}

/// The input line: its text, the cursor, and the lines sent before.
#[derive(Default)]
pub struct Editor {
    text: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    /// The history line shown now, while the founder moves through it.
    back: Option<usize>,
}

impl Editor {
    pub fn line(&self) -> String {
        self.text.iter().collect()
    }

    fn set(&mut self, line: &str) {
        self.text = line.chars().collect();
        self.cursor = self.text.len();
    }

    /// Starts a new line with `line` in it, after the last history line.
    pub fn reset(&mut self, line: &str) {
        self.back = None;
        self.set(line);
    }

    pub fn key(&mut self, k: KeyEvent) -> Key {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Enter => {
                let line = self.line();
                self.set("");
                self.back = None;
                if !line.trim().is_empty() && self.history.last() != Some(&line) {
                    self.history.push(line.clone());
                }
                return Key::Submit(line);
            }
            KeyCode::Char('d') if ctrl && self.text.is_empty() => return Key::Quit,
            KeyCode::Char('c') if ctrl && self.text.is_empty() => return Key::Interrupt,
            KeyCode::Char('c') if ctrl => self.set(""),
            KeyCode::Char('d') if ctrl => self.delete(),
            KeyCode::Char('u') if ctrl => {
                self.text.drain(..self.cursor);
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let mut start = self.cursor;
                while start > 0 && self.text[start - 1] == ' ' {
                    start -= 1;
                }
                while start > 0 && self.text[start - 1] != ' ' {
                    start -= 1;
                }
                self.text.drain(start..self.cursor);
                self.cursor = start;
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.text.len(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Char(c) if !ctrl => {
                self.text.insert(self.cursor, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
            }
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.text.len()),
            KeyCode::Up if !self.history.is_empty() => {
                let i = self.back.map_or(self.history.len() - 1, |i| i.saturating_sub(1));
                self.back = Some(i);
                let line = self.history[i].clone();
                self.set(&line);
            }
            KeyCode::Down => match self.back {
                Some(i) if i + 1 < self.history.len() => {
                    self.back = Some(i + 1);
                    let line = self.history[i + 1].clone();
                    self.set(&line);
                }
                _ => {
                    self.back = None;
                    self.set("");
                }
            },
            _ => {}
        }
        Key::None
    }

    fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    /// Pasted text goes in as one line.
    pub fn paste(&mut self, s: &str) {
        for c in s.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }) {
            self.text.insert(self.cursor, c);
            self.cursor += 1;
        }
    }

    /// The part of the line that fits in `width` columns, and the cursor's column in it.
    pub fn view(&self, width: usize) -> (String, usize) {
        self.view_with(PROMPT, width)
    }

    /// [`Editor::view`] with another prompt.
    pub fn view_with(&self, prompt: &str, width: usize) -> (String, usize) {
        let room = width.saturating_sub(prompt.chars().count() + 1).max(1);
        let start = self.cursor.saturating_sub(room);
        let shown: String = self.text[start..].iter().take(room).collect();
        (format!("{prompt}{shown}"), prompt.chars().count() + self.cursor - start)
    }
}

// ---------- running a line ----------

/// What a line does.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Reply(commands::Reply),
    Quit,
}

/// Runs one line through the shared commands. A command that approves, answers or starts work
/// asks for Touch ID or the Mac password first, like the Build view.
pub fn run_line(line: &str, ops: &dyn Ops, presence: &dyn Fn(&str) -> Presence) -> Outcome {
    run_typed(line, ops, presence, NO_CHECK)
}

/// [`run_line`] for a typed line, with the reply for a computer that can't ask for Touch ID or
/// the Mac password. The dashboard's Build view runs its command line through it.
pub fn run_typed(line: &str, ops: &dyn Ops, presence: &dyn Fn(&str) -> Presence, no_check: &str) -> Outcome {
    // A change of a setting, as the Build chat's Run it sends it, goes through the gate.
    if crate::request::settings::parse_line(line).is_some()
        && let Some(r) = paths::quick(line, crate::request::From::Shell { tty: true }, ops)
    {
        return Outcome::Reply(r);
    }
    // The authenticator code for an action that the request layer held.
    if let Some((key, code)) = code_tap(line) {
        return Outcome::Reply(match ops.take(key) {
            Ok(Some(h)) => paths::confirmed_code(&h.text, Surface::Terminal, ops, code),
            Ok(None) => "That choice is too old or was already used. Ask again.".to_string().into(),
            Err(e) => Err::<String, String>(format!("Couldn't: {e}")).into(),
        });
    }
    // "Run it" for an action that the request layer held: the gate asks for Touch ID here.
    if let Some(key) = request_tap(line) {
        let held = match ops.take(key) {
            Ok(Some(h)) => h,
            Ok(None) => return Outcome::Reply("That choice is too old or was already used. Ask again.".to_string().into()),
            Err(e) => return Outcome::Reply(Err::<String, String>(format!("Couldn't: {e}")).into()),
        };
        let check = |reason: &str| match presence(reason) {
            Presence::Confirmed => Proof::Presence(true),
            Presence::Failed => Proof::Presence(false),
            Presence::Unavailable => Proof::NoPresence,
        };
        return Outcome::Reply(paths::confirmed(&held.text, Surface::Terminal, ops, Some(&check)));
    }
    let cmd = commands::parse(line, &ops.context());
    if cmd == Command::Quit {
        return Outcome::Quit;
    }
    if cmd.needs_presence() {
        let refused = |why: &str| Outcome::Reply(Err::<String, String>(why.to_string()).into());
        match presence(&cmd.reason()) {
            Presence::Confirmed => {}
            Presence::Failed => return refused(super::dashboard::NOT_CONFIRMED),
            // A tier 2 command asks for the authenticator code there, through the request layer.
            Presence::Unavailable if cmd.requires_presence() && asks_code(&cmd, line, ops) => {
                if let Some(r) = paths::quick(line, crate::request::From::Shell { tty: true }, ops) {
                    return Outcome::Reply(r);
                }
                return refused(no_check);
            }
            Presence::Unavailable if cmd.requires_presence() => return refused(no_check),
            // An answer is sent without the check there, and the actions log records it.
            Presence::Unavailable => return Outcome::Reply(commands::reply_without_check(cmd, ops, no_check, &crate::act::check, &crate::act::record)),
        }
    }
    Outcome::Reply(commands::reply(cmd, Surface::Terminal, ops, false))
}

/// Whether a typed command is tier 2 and this computer has the authenticator code for it.
fn asks_code(cmd: &Command, line: &str, ops: &dyn Ops) -> bool {
    use crate::request::{Args, gate, registry};
    if ops.second_factor() != gate::Factor::Code {
        return false;
    }
    let Some(spec) = cmd.spec().and_then(|s| registry::find(s.name)) else { return false };
    let args: Args = [("line".to_string(), line.to_string())].into_iter().collect();
    gate::floor(spec, &args, ops.tasks_waiting()) == gate::Tier::Two
}

/// Runs one line that came through a pipe, not from the keyboard. A Claude Code session can
/// send such a line. So a command that pauses or resumes jazari or sets the plan is refused here,
/// and the reply names its command line, which the command check asks the founder about.
pub fn run_piped_line(line: &str, ops: &dyn Ops, presence: &dyn Fn(&str) -> Presence) -> Outcome {
    if request_tap(line).is_some() || code_tap(line).is_some() {
        return Outcome::Reply(Err::<String, String>("Not done: a held request runs only when you confirm it at the keyboard.".into()).into());
    }
    // Plain text through a pipe reads only: a change gets its command line instead.
    if (!line.trim_start().starts_with('/') || crate::request::settings::parse_line(line).is_some())
        && let Some(r) = paths::quick(line, crate::request::From::Shell { tty: false }, ops)
    {
        return Outcome::Reply(r);
    }
    if let Some(cli) = commands::parse(line, &ops.context()).acting_cli() {
        return Outcome::Reply(format!("Not done: the build shell runs this command only when you type it. Run `{cli}` instead.").into());
    }
    run_line(line, ops, presence)
}

/// What the shell and the Build view say when a request waits for the authenticator code.
pub const CODE_PROMPT: &str = "Type the 6-digit code from your authenticator app.";

/// The key of a "Run it" tap on an action that the request layer held: `/confirm <key> request`.
fn request_tap(line: &str) -> Option<&str> {
    match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["/confirm", key, choice] if *choice == paths::CHOICE => Some(key),
        _ => None,
    }
}

/// The authenticator code for a held action: `/confirm <key> code <6 digits>`.
fn code_tap(line: &str) -> Option<(&str, &str)> {
    match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["/confirm", key, "code", code] => Some((key, code)),
        _ => None,
    }
}

/// The buttons that a list of choices shows: every one but the hidden slot for a code.
pub fn choices(buttons: &[(String, String)]) -> Vec<&(String, String)> {
    buttons.iter().filter(|(_, cmd)| !cmd.contains(paths::CODE_SLOT)).collect()
}

/// The reply as the shell prints it: the buttons become numbered choices.
pub fn show(r: &commands::Reply) -> String {
    let shown = choices(&r.buttons);
    if shown.is_empty() {
        return r.text.clone();
    }
    let choices: Vec<String> = shown.iter().enumerate().map(|(i, (label, _))| format!("{}: {label}", i + 1)).collect();
    format!("{}\n{}. Type the number.", r.text, choices.join(" · "))
}

/// What a typed line picks from the last reply's buttons.
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// The command of the button that the line picks.
    Button(String),
    /// A yes or a no, but the buttons have no clear No: the founder types the number.
    AskNumber,
    /// A yes to a request that waits for the authenticator code: the founder types the code.
    AskCode,
    /// The line picks no button: it runs as a new line.
    Other,
}

/// The button for a typed choice: its number. When the reply has two buttons and one of them is
/// No, n or no picks that button, and y or yes picks the other one.
/// A request that waits for the authenticator code takes a typed 6-digit line as the code.
pub fn pick(line: &str, buttons: &[(String, String)]) -> Pick {
    let typed = line.trim().to_ascii_lowercase();
    let code = buttons.iter().find(|(_, cmd)| cmd.contains(paths::CODE_SLOT));
    if let Some((_, cmd)) = code {
        if typed.len() == 6 && typed.chars().all(|c| c.is_ascii_digit()) {
            return Pick::Button(cmd.replace(paths::CODE_SLOT, &typed));
        }
        if matches!(typed.as_str(), "y" | "yes") {
            return Pick::AskCode;
        }
    }
    let buttons = choices(buttons);
    let yes_no = matches!(typed.as_str(), "y" | "yes" | "n" | "no");
    let no = buttons.iter().position(|(label, cmd)| label.eq_ignore_ascii_case("no") || cmd.ends_with(" no"));
    let n = match (typed.as_str(), no) {
        ("n" | "no", Some(no)) if buttons.len() == 2 || code.is_some() => Some(no),
        ("y" | "yes", Some(no)) if buttons.len() == 2 => Some(1 - no),
        _ if yes_no => return if buttons.is_empty() { Pick::Other } else { Pick::AskNumber },
        (other, _) => other.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
    };
    match n.and_then(|n| buttons.get(n)) {
        Some((_, cmd)) => Pick::Button(cmd.clone()),
        None => Pick::Other,
    }
}

// ---------- what the shell shows ----------

/// Where the supervisor runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Supervisor {
    /// A child of this shell.
    Here,
    /// The background service or another terminal.
    Elsewhere,
    /// This shell asked its supervisor to stop after the running task.
    Stopping,
    None,
}

/// The status line: the current product, the supervisor, the running task, what waits for the
/// founder, and the usage at the last run.
pub fn status_line(store: &store::Store, supervisor: Supervisor, paused: bool) -> String {
    let mut parts = vec!["jazari build".to_string()];
    let products = store.products().unwrap_or_default();
    if let Some(c) = commands::current_product(store)
        && let Some(p) = products.iter().find(|p| p.name == c)
    {
        parts.push(format!("{} ({})", p.name, p.mode));
    }
    parts.push(
        match supervisor {
            Supervisor::Here => "supervisor running",
            Supervisor::Elsewhere => "supervisor running elsewhere",
            Supervisor::Stopping => "stopping after the running task",
            Supervisor::None => "supervisor off",
        }
        .into(),
    );
    if paused {
        parts.push("paused".into());
    }
    let tasks = store.tasks(None, 200).unwrap_or_default();
    if let Some(t) = tasks.iter().find(|t| t.status == "running") {
        parts.push(format!("#{} {}: {}", t.id, t.role, crate::hook::truncate(&t.title, 40)));
    }
    let waiting = tasks.iter().filter(|t| waits(t)).count();
    if waiting > 0 {
        parts.push(format!("{waiting} wait for you"));
    }
    let l = super::limits::reading(store);
    let pct = |w: Option<super::limits::Window>| w.map_or("-".into(), |w| format!("{:.0}%", w.used_pct));
    parts.push(format!("5h {} · 7d {}", pct(l.five_hour), pct(l.seven_day)));
    parts.join(" · ")
}

fn waits(t: &store::Task) -> bool {
    t.status == "blocked" && (t.question.is_some() || t.approval.is_some())
}

/// A line for each task that started to wait for the founder since the last call. `seen` keeps
/// the waiting tasks, so a task that waits again later shows again.
pub fn news(seen: &mut HashSet<i64>, tasks: &[store::Task]) -> Vec<String> {
    let waiting: Vec<&store::Task> = tasks.iter().filter(|t| waits(t)).collect();
    let mut out = Vec::new();
    for t in &waiting {
        if seen.insert(t.id) {
            let (what, how) = match (&t.question, &t.approval) {
                (Some(q), _) => (q.lines().next().unwrap_or(q).to_string(), format!("/answer {} …", t.id)),
                (None, Some(a)) => (a.clone(), format!("/approve {0} or /deny {0}", t.id)),
                (None, None) => continue,
            };
            out.push(format!("⏸ #{} {} waits for you: {} ({how})", t.id, t.product, crate::hook::truncate(&what, 100)));
        }
    }
    seen.retain(|id| waiting.iter().any(|t| t.id == *id));
    out
}

// ---------- the terminal ----------

/// The terminal in raw mode, with the status line and the input line at the bottom.
struct Term {
    out: std::io::Stdout,
    /// Whether the two bottom lines are on screen now.
    drawn: bool,
}

impl Term {
    fn new() -> anyhow::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut out = std::io::stdout();
        let _ = ratatui::crossterm::execute!(out, event::EnableBracketedPaste);
        Ok(Term { out, drawn: false })
    }

    fn clear_bottom(&mut self) {
        if self.drawn {
            let _ = queue!(self.out, cursor::MoveToColumn(0), cursor::MoveUp(1), Clear(ClearType::FromCursorDown));
            self.drawn = false;
        }
    }

    /// Prints text over the bottom lines; they are drawn again after it.
    fn print(&mut self, text: &str) {
        self.clear_bottom();
        for line in text.lines() {
            let _ = queue!(self.out, Print(line), Print("\r\n"));
        }
    }

    fn draw(&mut self, status: &str, editor: &Editor) {
        self.clear_bottom();
        let width = terminal::size().ok().map(|(w, _)| usize::from(w)).filter(|w| *w > 0).unwrap_or(80);
        let (line, col) = editor.view(width);
        // One row each: a wrapped line can't be cleared from the input line.
        let status = fit(status, width.saturating_sub(1).max(10));
        let _ = queue!(self.out, Print(status), Print("\r\n"), Print(line), cursor::MoveToColumn(col as u16));
        let _ = self.out.flush();
        self.drawn = true;
    }
}

/// The start of `s` that fits in `width` columns, with "…" at the end when it was cut. A wide
/// character, such as a CJK character or an emoji, takes two columns.
fn fit(s: &str, width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if s.width() <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

impl Drop for Term {
    fn drop(&mut self) {
        self.clear_bottom();
        let _ = ratatui::crossterm::execute!(self.out, event::DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
        let _ = self.out.flush();
    }
}

// ---------- the supervisor ----------

enum Msg {
    /// A line that the supervisor printed.
    Line(String),
    /// The reply to the founder's line.
    Done(Outcome),
}

/// Whether a supervisor holds the lock now: the background service or another terminal.
fn supervisor_elsewhere() -> bool {
    let path = super::dir().join("supervisor.lock");
    match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path) {
        // The lock is released when the file closes, at the end of this function.
        Ok(f) => f.try_lock().is_err(),
        Err(_) => false,
    }
}

/// Starts `jazari build supervisor` as a child, and reads its output on two threads.
fn start_supervisor(tx: &Sender<Msg>) -> anyhow::Result<std::process::Child> {
    std::fs::create_dir_all(super::dir())?;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .args(["build", "supervisor"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let out: Box<dyn std::io::Read + Send> = Box::new(child.stdout.take().expect("stdout is piped"));
    let err: Box<dyn std::io::Read + Send> = Box::new(child.stderr.take().expect("stderr is piped"));
    for pipe in [out, err] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
                if tx.send(Msg::Line(line)).is_err() {
                    break;
                }
            }
        });
    }
    Ok(child)
}

/// Asks the supervisor to stop. The first ask lets the running task finish; a second one stops
/// it at once, and the task goes back in the queue at the next start.
#[cfg(unix)]
fn ask_to_stop(child: &mut std::process::Child) {
    // SAFETY: a signal to this shell's own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
}

/// Windows has no SIGINT for a child, so the supervisor stops at once, and the running task goes
/// back in the queue.
#[cfg(not(unix))]
fn ask_to_stop(child: &mut std::process::Child) {
    let _ = child.kill();
}

// ---------- the loop ----------

#[cfg(unix)]
const LEAVING: &str = "Leaving after the running task finishes. Press Ctrl-D again to stop now: the task then goes back in the queue.";
#[cfg(not(unix))]
const LEAVING: &str = "Leaving now. The running task stops and goes back in the queue.";

const INTRO: &str = "jazari build shell. Type /help for the commands. /quit or Ctrl-D leaves.";

/// Opens the shell. When the input is not a terminal, each line runs as a command, and the
/// shell starts no supervisor.
pub fn run() -> anyhow::Result<()> {
    // A session that gets a terminal (with `script`, for example) still counts as a pipe.
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if crate::request::cli_from_here(tty) != (crate::request::From::Cli { tty: true }) {
        for line in std::io::stdin().lock().lines() {
            match run_piped_line(&line?, &commands::Machine::default(), &super::dashboard::presence) {
                Outcome::Reply(r) => println!("{}", show(&r)),
                Outcome::Quit => break,
            }
        }
        return Ok(());
    }
    let (tx, rx) = channel();
    let mut child = None;
    let mut supervisor = Supervisor::None;
    let mut notes = vec![INTRO.to_string()];
    if supervisor_elsewhere() {
        supervisor = Supervisor::Elsewhere;
        notes.push("A supervisor already runs (the background service or another terminal). Your commands reach it.".into());
    } else {
        match start_supervisor(&tx) {
            Ok(c) => {
                child = Some(c);
                supervisor = Supervisor::Here;
            }
            Err(e) => notes.push(format!("Couldn't start the supervisor: {e}. Your commands still work.")),
        }
    }
    let result = shell_loop(&tx, &rx, &mut child, &mut supervisor, &notes);
    if let Some(c) = child.as_mut() {
        // An error left the loop: ask the supervisor to stop, as /quit does.
        if c.try_wait().ok().flatten().is_none() {
            ask_to_stop(c);
            let _ = c.wait();
        }
    }
    result
}

fn shell_loop(tx: &Sender<Msg>, rx: &Receiver<Msg>, child: &mut Option<std::process::Child>, supervisor: &mut Supervisor, notes: &[String]) -> anyhow::Result<()> {
    let mut term = Term::new()?;
    for n in notes {
        term.print(n);
    }
    let mut editor = Editor::default();
    let mut busy = false;
    // The buttons of the last reply, which a typed number picks.
    let mut buttons: Vec<(String, String)> = Vec::new();
    let mut leaving = false;
    let mut seen = HashSet::new();
    let mut status = String::new();
    let mut read_at: Option<Instant> = None;
    loop {
        let mut dirty = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Line(line) => term.print(&line),
                Msg::Done(Outcome::Reply(r)) => {
                    busy = false;
                    term.print(&show(&r));
                    buttons = r.buttons;
                }
                Msg::Done(Outcome::Quit) => {}
            }
            dirty = true;
        }
        if let Some(c) = child.as_mut()
            && let Ok(Some(code)) = c.try_wait()
        {
            // Lines still in the pipes come first.
            std::thread::sleep(Duration::from_millis(50));
            while let Ok(Msg::Line(line)) = rx.try_recv() {
                term.print(&line);
            }
            if !leaving {
                term.print(&format!("The supervisor stopped ({code}). Your commands still work. `jazari build supervisor` starts it again."));
            }
            *child = None;
            *supervisor = if supervisor_elsewhere() { Supervisor::Elsewhere } else { Supervisor::None };
            dirty = true;
        }
        if leaving && child.is_none() {
            return Ok(());
        }
        if read_at.is_none_or(|t| t.elapsed() >= STATUS_EVERY) {
            read_at = Some(Instant::now());
            if let Ok(store) = super::open() {
                // Cards from a supervisor elsewhere: this shell's own supervisor prints its own.
                if *supervisor != Supervisor::Here
                    && let Ok(tasks) = store.tasks(None, 200)
                {
                    for line in news(&mut seen, &tasks) {
                        term.print(&line);
                    }
                }
                let paused = super::supervisor_paused() || crate::act::paused();
                let s = status_line(&store, *supervisor, paused);
                dirty |= s != status;
                status = s;
            }
        }
        if dirty {
            term.draw(&status, &editor);
        }
        if !event::poll(Duration::from_millis(200))? {
            continue;
        }
        let quit = match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => match editor.key(k) {
                Key::Submit(line) if line.trim().is_empty() => false,
                Key::Submit(line) => {
                    term.print(&format!("{PROMPT}{line}"));
                    if busy {
                        term.print("Wait: the last command is still running.");
                        false
                    } else {
                        let (line, ask) = match pick(&line, &buttons) {
                            Pick::AskNumber => (String::new(), "Type the number of your choice."),
                            Pick::AskCode => (String::new(), CODE_PROMPT),
                            Pick::Button(cmd) => (cmd, ""),
                            Pick::Other => (line, ""),
                        };
                        if line.is_empty() {
                            term.print(ask);
                            false
                        } else if commands::parse(&line, &commands::Ctx::default()) == Command::Quit {
                            true
                        } else {
                            buttons.clear();
                            busy = true;
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(Msg::Done(run_line(&line, &commands::Machine::default(), &super::dashboard::presence)));
                            });
                            false
                        }
                    }
                }
                Key::Quit => true,
                Key::Interrupt => {
                    term.print("Type /quit or press Ctrl-D to leave.");
                    false
                }
                Key::None => false,
            },
            Event::Paste(s) => {
                editor.paste(&s);
                false
            }
            _ => false,
        };
        if quit {
            match child.as_mut() {
                None => return Ok(()),
                Some(c) if !leaving => {
                    leaving = true;
                    *supervisor = Supervisor::Stopping;
                    term.print(LEAVING);
                    ask_to_stop(c);
                    read_at = None;
                }
                Some(c) => {
                    term.print("Stopping now.");
                    ask_to_stop(c);
                }
            }
        }
        term.draw(&status, &editor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::commands::tests::{FakeOps, ctx};

    fn press(e: &mut Editor, keys: &str) -> Vec<Key> {
        keys.chars().map(|c| e.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))).filter(|k| *k != Key::None).collect()
    }

    fn special(e: &mut Editor, code: KeyCode, ctrl: bool) -> Key {
        e.key(KeyEvent::new(code, if ctrl { KeyModifiers::CONTROL } else { KeyModifiers::NONE }))
    }

    #[test]
    fn the_input_line_edits_sends_and_remembers() {
        let mut e = Editor::default();
        press(&mut e, "/statsu");
        special(&mut e, KeyCode::Backspace, false);
        special(&mut e, KeyCode::Backspace, false);
        press(&mut e, "us");
        assert_eq!(special(&mut e, KeyCode::Enter, false), Key::Submit("/status".into()));
        press(&mut e, "hello world");
        special(&mut e, KeyCode::Char('w'), true);
        assert_eq!(e.line(), "hello ");
        special(&mut e, KeyCode::Char('u'), true);
        assert_eq!(e.line(), "");
        special(&mut e, KeyCode::Up, false);
        assert_eq!(e.line(), "/status", "the last line comes back");
        special(&mut e, KeyCode::Down, false);
        assert_eq!(e.line(), "");
        e.paste("two\nlines");
        assert_eq!(e.line(), "two lines");
        assert_eq!(special(&mut e, KeyCode::Char('c'), true), Key::None, "Ctrl-C clears a line");
        assert_eq!(e.line(), "");
        assert_eq!(special(&mut e, KeyCode::Char('c'), true), Key::Interrupt);
        assert_eq!(special(&mut e, KeyCode::Char('d'), true), Key::Quit);
        press(&mut e, "abcdefghij");
        let (line, col) = e.view(8);
        assert_eq!((line.as_str(), col), ("› fghij", 7), "a long line shows its end, where the cursor is");
    }

    #[test]
    fn approvals_and_answers_ask_for_presence_and_deny_does_not() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        let asked = std::cell::RefCell::new(Vec::new());
        let failing = |why: &str| {
            asked.borrow_mut().push(why.to_string());
            Presence::Failed
        };
        for line in ["/approve 3", "/answer 3 Stripe", "/idea Add search", "/task Fix login", "/new notes An app", "/mode autonomous", "/autoanswer on", "/accept 1"] {
            assert_eq!(run_line(line, &ops, &failing), Outcome::Reply(Err::<String, String>(crate::jazari::dashboard::NOT_CONFIRMED.into()).into()), "{line}");
        }
        assert!(ops.log.borrow().is_empty(), "nothing ran without the check: {:?}", ops.log.borrow());
        assert_eq!(asked.borrow()[0], "approve the request of build task #3");
        assert_eq!(run_line("/approve 3", &ops, &|_| Presence::Unavailable), Outcome::Reply(Err::<String, String>(NO_CHECK.into()).into()));
        for line in ["/deny 3", "/ignore 1", "/status", "/feedback shorter", "/use shop", "/pause 2h"] {
            run_line(line, &ops, &|_| panic!("{line} needs no check"));
        }
        assert_eq!(run_line("/approve 3", &ops, &|_| Presence::Confirmed), Outcome::Reply("ok".to_string().into()));
        assert_eq!(ops.log.borrow().last().unwrap(), "decide 3 true");
        assert_eq!(run_line("/quit", &ops, &|_| panic!()), Outcome::Quit);
        let Outcome::Reply(r) = run_line("/tell abcd hi", &ops, &|_| panic!()) else { panic!() };
        assert!(r.text.contains("jazari watch tell"), "{r:?}");
    }

    #[test]
    fn a_typed_number_picks_a_button_of_the_last_reply() {
        let r = commands::Reply { text: "Is this your answer to task #39?".into(), buttons: vec![("Yes, send it".into(), "/confirm k1 answer".into()), ("No".into(), "/confirm k1 no".into())], failed: false };
        assert_eq!(show(&r), "Is this your answer to task #39?\n1: Yes, send it · 2: No. Type the number.");
        let button = |c: &str| Pick::Button(c.to_string());
        assert_eq!(pick("1", &r.buttons), button("/confirm k1 answer"));
        assert_eq!(pick(" Y ", &r.buttons), button("/confirm k1 answer"));
        assert_eq!(pick("no", &r.buttons), button("/confirm k1 no"));
        assert_eq!(pick("3", &r.buttons), Pick::Other);
        assert_eq!(pick("0", &r.buttons), Pick::Other);
        assert_eq!(pick("yes please", &r.buttons), Pick::Other, "other text is a new message");
        assert_eq!(pick("1", &[]), Pick::Other);
        assert_eq!(pick("yes", &[]), Pick::Other, "with no buttons, yes is a new message");

        let no_first = [("No".to_string(), "/confirm k2 no".to_string()), ("Send it".to_string(), "/confirm k2 answer".to_string())];
        assert_eq!(pick("n", &no_first), button("/confirm k2 no"), "no picks the No button wherever it is");
        assert_eq!(pick("y", &no_first), button("/confirm k2 answer"));
        let kinds = [("Feedback".to_string(), "/confirm k3 feedback".to_string()), ("Idea".to_string(), "/confirm k3 idea".to_string())];
        assert_eq!(pick("yes", &kinds), Pick::AskNumber, "no button means No");
        assert_eq!(pick("no", &kinds), Pick::AskNumber);
        assert_eq!(pick("2", &kinds), button("/confirm k3 idea"));
        let three = [("Answer".to_string(), "/confirm k4 answer".to_string()), ("Idea".to_string(), "/confirm k4 idea".to_string()), ("No".to_string(), "/confirm k4 no".to_string())];
        assert_eq!(pick("y", &three), Pick::AskNumber, "yes is unclear among three buttons");
    }

    #[test]
    fn the_status_line_is_cut_by_columns() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("abcdefghijkl", 6), "abcde…");
        // Each of these characters takes two columns.
        assert_eq!(fit("日本語のテキスト", 7), "日本語…");
        assert_eq!(unicode_width::UnicodeWidthStr::width(fit("📦 shop 📦 shop", 8).as_str()), 8);
    }

    #[test]
    fn piped_lines_cannot_pause_resume_or_set_the_plan() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        for (line, cli) in [("/pause 1d", "jazari build pause 1d"), ("/pause", "jazari build pause"), ("/resume", "jazari build resume"), ("/plan max5", "jazari build plan max5")] {
            let Outcome::Reply(r) = run_piped_line(line, &ops, &|_| panic!("{line} needs no check")) else { panic!() };
            assert!(r.text.starts_with("Not done") && r.text.contains(&format!("`{cli}`")), "{line}: {r:?}");
        }
        assert!(ops.log.borrow().is_empty(), "nothing ran: {:?}", ops.log.borrow());
        assert_eq!(run_piped_line("/status", &ops, &|_| panic!()), Outcome::Reply("status".to_string().into()));
        assert!(matches!(run_piped_line("/plan", &ops, &|_| panic!()), Outcome::Reply(r) if !r.text.starts_with("Not done")), "reading the plan works");
        assert_eq!(run_line("/pause 1d", &ops, &|_| panic!()), Outcome::Reply("ok".to_string().into()), "typed in the shell, /pause runs");
    }

    #[test]
    fn the_status_line_and_the_news_show_the_work() {
        let s = store::Store::memory();
        assert_eq!(status_line(&s, Supervisor::None, false), "jazari build · supervisor off · 5h - · 7d -");
        s.add_product("shop", "/r", 0.0).unwrap();
        let t = |title: &str| s.add_task(&store::NewTask { product: "shop", role: "qa-engineer", title, ..Default::default() }, 0.0).unwrap();
        let (a, b) = (t("Test the search box"), t("Pick a provider"));
        s.wait_for_founder(b, Some("Which payment provider?\n1. Stripe\n2. Paddle"), None, 0.0).unwrap();
        let line = status_line(&s, Supervisor::Here, true);
        assert_eq!(line, "jazari build · shop (normal) · supervisor running · paused · 1 wait for you · 5h - · 7d -");
        let _ = a;

        let mut seen = HashSet::new();
        let tasks = s.tasks(None, 50).unwrap();
        assert_eq!(news(&mut seen, &tasks), [format!("⏸ #{b} shop waits for you: Which payment provider? (/answer {b} …)")]);
        assert!(news(&mut seen, &tasks).is_empty(), "each wait shows once");
        let c = t("Deploy");
        s.wait_for_founder(c, None, Some("deploy: v1 to fly.io"), 0.0).unwrap();
        assert_eq!(news(&mut seen, &s.tasks(None, 50).unwrap()), [format!("⏸ #{c} shop waits for you: deploy: v1 to fly.io (/approve {c} or /deny {c})")]);
    }

    #[test]
    fn run_it_for_a_held_request_asks_for_touch_id_at_the_keyboard() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        let held = || paths::plain("approve task 14", Surface::Terminal, &ops).unwrap().buttons[0].1.clone();
        let tap = held();
        assert!(tap.ends_with(" request"), "{tap}");
        let Outcome::Reply(r) = run_typed(&tap, &ops, &|_| Presence::Failed, NO_CHECK) else { panic!() };
        assert!(r.failed && r.text == crate::instruct::NOT_CONFIRMED, "{r:?}");
        assert!(ops.log.borrow().is_empty());
        let tap = held();
        let Outcome::Reply(r) = run_typed(&tap, &ops, &|_| Presence::Confirmed, NO_CHECK) else { panic!() };
        assert!(!r.failed, "{r:?}");
        assert_eq!(*ops.log.borrow(), ["decide 14 true"]);
        // A tap works once.
        let Outcome::Reply(r) = run_typed(&tap, &ops, &|_| Presence::Confirmed, NO_CHECK) else { panic!() };
        assert!(r.text.contains("too old or was already used"));
    }

    #[test]
    fn without_touch_id_a_tier_two_request_takes_the_authenticator_code_as_the_next_line() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), factor: Some(crate::instruct::Factor::Code), ..Default::default() };
        let none = |_: &str| Presence::Unavailable;
        for line in ["close the product shop", "/close shop"] {
            let Outcome::Reply(r) = run_typed(line, &ops, &none, NO_CHECK) else { panic!() };
            assert!(r.text.contains("6-digit code"), "{line}: {r:?}");
            assert!(show(&r).ends_with("1: No. Type the number."), "only No is a numbered choice: {}", show(&r));
            assert_eq!(pick("y", &r.buttons), Pick::AskCode);
            let Pick::Button(wrong) = pick("000000", &r.buttons) else { panic!() };
            let Outcome::Reply(w) = run_typed(&wrong, &ops, &none, NO_CHECK) else { panic!() };
            assert!(w.failed && ops.log.borrow().is_empty(), "{w:?}");
            // The held request was used by the wrong code, so ask again.
            let Outcome::Reply(r) = run_typed(line, &ops, &none, NO_CHECK) else { panic!() };
            let Pick::Button(right) = pick("123456", &r.buttons) else { panic!() };
            assert!(run_piped_line(&right, &ops, &none) != Outcome::Reply("ok".to_string().into()), "never through a pipe");
            let Outcome::Reply(done) = run_typed(&right, &ops, &none, NO_CHECK) else { panic!() };
            assert!(!done.failed, "{line}: {done:?}");
            assert_eq!(ops.log.borrow_mut().drain(..).collect::<Vec<_>>(), ["close shop"]);
        }
        // An approval keeps today's rule: no Touch ID, no approval, and no code is asked.
        let Outcome::Reply(r) = run_typed("/approve 3", &ops, &none, NO_CHECK) else { panic!() };
        assert_eq!(r.text, NO_CHECK);
    }

    #[test]
    fn a_pipe_runs_no_change_from_plain_text_and_confirms_nothing() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        let Outcome::Reply(r) = run_piped_line("pause 2h", &ops, &|_| Presence::Confirmed) else { panic!() };
        assert!(r.failed && r.text.contains("`jazari build pause 2h`"), "{r:?}");
        let tap = paths::plain("suspend the work", Surface::Terminal, &ops).unwrap().buttons[0].1.clone();
        let Outcome::Reply(r) = run_piped_line(&tap, &ops, &|_| Presence::Confirmed) else { panic!() };
        assert!(r.failed, "{r:?}");
        assert!(ops.log.borrow().is_empty());
        // A read through a pipe still runs.
        let Outcome::Reply(r) = run_piped_line("status", &ops, &|_| Presence::Confirmed) else { panic!() };
        assert_eq!(r.text, "status");
    }
}
