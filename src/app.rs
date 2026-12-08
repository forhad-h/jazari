use crate::events;
use crate::jsonl::JsonlTail;
use crate::model::{EventKind, Group, RateWindow, Session, SortKey, Status, Subagent, TimelineEntry};
use crate::transcript::{self, TranscriptReader};
use crate::badges::Badges;
use crate::share_view::{Outcome, ShareView};
use ratatui::crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::backend::Backend;
use ratatui::crossterm::execute;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

mod requests;
mod rows;
mod slash_run;
pub(crate) mod workers;

/// Marks sessions whose Claude Code process is gone (crash, closed terminal) as ended. A jazari
/// worker's status comes from its task instead.
pub fn mark_exited(sessions: &mut HashMap<String, Session>, sys: &mut System) {
    let now = crate::now();
    let mut pids: Vec<Pid> = sessions
        .values()
        .filter(|s| s.status != Status::Ended)
        .filter_map(|s| s.pid.map(Pid::from_u32))
        .collect();
    pids.sort();
    pids.dedup();
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, ProcessRefreshKind::nothing());
    for s in sessions.values_mut().filter(|s| s.status != Status::Ended && s.worker().is_none()) {
        let gone = match s.pid {
            Some(pid) => sys.process(Pid::from_u32(pid)).is_none(),
            None => now - s.last_event > STALE_SECS,
        };
        if gone {
            s.set_status(Status::Ended, now);
            s.detail = "process exited".into();
            for a in s.subagents.values_mut() {
                a.running = false;
            }
        }
    }
}

/// The child processes of each Claude Code process in `pids`, with their command lines. It reads
/// the process table only when some session waits for approval of a Bash command.
pub fn tool_shells(sys: &mut System, pids: &[u32]) -> HashMap<u32, Vec<crate::model::ChildProcess>> {
    let mut out: HashMap<u32, Vec<crate::model::ChildProcess>> = HashMap::new();
    if pids.is_empty() {
        return out;
    }
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always));
    for p in sys.processes().values() {
        let Some(parent) = p.parent().map(Pid::as_u32).filter(|parent| pids.contains(parent)) else { continue };
        let cmd = p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
        out.entry(parent).or_default().push(crate::model::ChildProcess { started: p.start_time() as f64, cmd });
    }
    out
}

/// Attaches the latest status line report (exact context window, rate limits) to each session.
/// A report that names another account than the one signed in loses its limits.
pub fn load_snapshots(sessions: &mut HashMap<String, Session>) {
    load_snapshots_for(sessions, &crate::account::Filter::now());
}

/// [`load_snapshots`] for the account that `filter` describes. The limits are checked again on
/// every call, so a session that ended before a switch of account also loses its old limits.
pub fn load_snapshots_for(sessions: &mut HashMap<String, Session>, filter: &crate::account::Filter) {
    load_snapshots_in(sessions, &crate::statusline::status_dir(), filter);
}

fn load_snapshots_in(sessions: &mut HashMap<String, Session>, dir: &std::path::Path, filter: &crate::account::Filter) {
    for s in sessions.values_mut() {
        let wanted = s.status != Status::Ended || s.snapshot.is_none();
        if let Some(snap) = wanted.then(|| crate::statusline::load(&dir.join(format!("{}.json", s.id)))).flatten() {
            s.snapshot = Some(snap);
        }
        if let Some(snap) = s.snapshot.as_mut() {
            filter.clean(snap);
        }
    }
}

/// Account-wide 5-hour and 7-day usage, from the most recent status line report.
pub fn latest_rate_limits(sessions: &HashMap<String, Session>) -> Option<(Option<RateWindow>, Option<RateWindow>)> {
    sessions
        .values()
        .filter_map(|s| s.snapshot.as_ref())
        .filter(|snap| snap.five_hour.is_some() || snap.seven_day.is_some())
        .max_by(|a, b| a.ts.total_cmp(&b.ts))
        .map(|snap| (snap.five_hour, snap.seven_day))
}

/// Ended sessions stay visible this long unless `a` is toggled.
const ENDED_GRACE_SECS: f64 = 10.0 * 60.0;
/// Sessions with no known process and no events for this long are treated as gone.
const STALE_SECS: f64 = 12.0 * 3600.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    List,
    /// One session's screen: its conversation, what waits for the founder, and the input field.
    Session,
    History,
    Usage,
    /// The shared AGENT-BOARD.md of the selected session's repo.
    Board,
    /// Caches, build output and Docker data that can be removed (`D`).
    Clean,
    /// jazari's sandbox work: products, tasks, and what waits for the founder (`B`).
    Build,
    /// jazari's settings, grouped by area, with their values (`,`).
    Settings,
}

/// Which events the history shows; `f` cycles through them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryFilter {
    #[default]
    All,
    Prompts,
    Replies,
    Skills,
    Agents,
    Questions,
}

impl HistoryFilter {
    pub fn next(self) -> Self {
        match self {
            HistoryFilter::All => HistoryFilter::Prompts,
            HistoryFilter::Prompts => HistoryFilter::Replies,
            HistoryFilter::Replies => HistoryFilter::Skills,
            HistoryFilter::Skills => HistoryFilter::Agents,
            HistoryFilter::Agents => HistoryFilter::Questions,
            HistoryFilter::Questions => HistoryFilter::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HistoryFilter::All => "all",
            HistoryFilter::Prompts => "prompts",
            HistoryFilter::Replies => "replies",
            HistoryFilter::Skills => "skills",
            HistoryFilter::Agents => "subagents",
            HistoryFilter::Questions => "questions",
        }
    }

    pub fn matches(self, kind: &EventKind) -> bool {
        match self {
            HistoryFilter::All => true,
            HistoryFilter::Prompts => matches!(kind, EventKind::Prompt(_) | EventKind::Message { .. }),
            HistoryFilter::Replies => matches!(kind, EventKind::Response(_)),
            HistoryFilter::Skills => matches!(kind, EventKind::Skill(_)),
            HistoryFilter::Agents => matches!(kind, EventKind::Agent { .. }),
            HistoryFilter::Questions => matches!(kind, EventKind::Question { .. }),
        }
    }
}

pub struct App {
    pub sessions: HashMap<String, Session>,
    pub selected: Option<String>,
    pub show_ended: bool,
    /// jazari's worker sessions are hidden under their group header (`w`).
    pub workers_folded: bool,
    pub sort: SortKey,
    pub sort_reversed: bool,
    pub view: View,
    pub history_scroll: usize,
    pub history_filter: HistoryFilter,
    /// Lines scrolled in the selected history event's detail pane.
    pub detail_scroll: u16,
    /// Lines scrolled in a team's Roles box in session details.
    pub roles_scroll: u16,
    /// `J`/`K` scroll a team's Roles box, not the event's details (`tab` switches).
    pub roles_focus: bool,
    pub compact_window: Option<u64>,
    pub tick: u64,
    pub hooks_installed: bool,
    pub usage: crate::usage::Usage,
    pub update: Option<crate::update::Notice>,
    /// Sounds and notifications for sessions that need the user or finish; `m` toggles.
    pub alerts_on: bool,
    /// Whether the dashboard captures the mouse so the wheel scrolls it; `M` toggles. Off, the
    /// terminal selects text with a drag.
    pub mouse_wheel: bool,
    /// A failure to show in the footer, such as settings that couldn't be saved; the next key clears it.
    pub error: Option<String>,
    /// A success to show in the footer; the next key or `INFO_FOR` clears it.
    pub info: Option<String>,
    /// The footer note on screen and when it first showed, so it can expire.
    note_shown: Option<(String, Instant)>,
    /// The launch command to copy by hand when the clipboard couldn't be reached; the next key clears it.
    pub copy_note: Option<CopyNote>,
    /// The conversation with jazari: each request and its reply. "show the chat" opens it over the
    /// window, with every key of the window; it stays until the dashboard quits.
    pub help: crate::help_view::HelpView,
    /// The input field at the bottom of every window.
    pub bar: crate::input_bar::InputBar,
    /// The request layer's open draft and held actions.
    requests: std::sync::Arc<std::sync::Mutex<crate::request::cli::State>>,
    /// Requests reach jazari's store and the model. `run()` turns it on, so tests stay offline.
    requests_online: bool,
    /// Turns that come back from a thread: the model step and confirmations with Touch ID.
    turn_tx: std::sync::mpsc::Sender<crate::request::Turn>,
    turn_rx: std::sync::mpsc::Receiver<crate::request::Turn>,
    /// The `c` picker for which rules the copied command loads, drawn over the current view while open.
    pub rules_picker: Option<RulesPicker>,
    /// Each session folder's project set, read for the history view's "started" line.
    pub project_sets: HashMap<String, ProjectSet>,
    /// Writing or revising a prompt from the picker, drawn over it and given its keys while open.
    pub prompt_view: Option<crate::prompt_view::PromptView>,
    /// The prompt writer hidden with `m` while Claude works. It keeps ticking, and `n` opens it again.
    pub prompt_hidden: Option<crate::prompt_view::PromptView>,
    /// The share view hidden with `m` while Claude drafts. It keeps ticking, and `p` opens it again.
    pub share_hidden: Option<ShareView>,
    /// `q` was pressed while a hidden writer or share holds unsaved work; a second `q` quits.
    quit_armed: bool,
    pub board: BoardState,
    /// The rank and achievements for the badge view, refreshed after each sync.
    pub badges: Option<Badges>,
    /// Sharing to LinkedIn, drawn over the current view and given its keys while open.
    pub share: Option<ShareView>,
    /// A terminal cell's height over its width in pixels, so the badge art can be drawn square.
    pub cell_aspect: f64,
    pub announcement: Option<Announcement>,
    alerts: crate::alerts::Detector,
    update_rx: std::sync::mpsc::Receiver<crate::update::Notice>,
    /// Bytes the daily cleanup scan found removable, reported once by its thread.
    clean_hint_rx: Option<std::sync::mpsc::Receiver<u64>>,
    log: JsonlTail,
    readers: HashMap<PathBuf, TranscriptReader>,
    sys: System,
    last_slow_refresh: Instant,
    /// The signed-in Claude account. `/login` in a running session changes it.
    account: crate::account::Watcher,
    pub counter: Counter,
    /// Disk, memory and CPU for the header meters, sampled once a second.
    pub system: Option<crate::system::Snapshot>,
    /// A message being typed to a session (`t`), drawn over the list while open.
    pub compose: Option<Compose>,
    /// A stop (`x`) or interrupt (`X`) of a session waiting for `y`.
    pub control: Option<Control>,
    /// The socket server that receives sessions' permission prompts and questions; started by
    /// [`run`] only, so tests never open a socket.
    pub answers: Option<crate::answer::server::Server>,
    /// A session's waiting prompt being answered (`r`), drawn over the list while open.
    pub answer_view: Option<crate::answer_view::AnswerView>,
    /// The cleanup view's state while it is open.
    pub clean: Option<crate::clean_view::CleanView>,
    /// The Build view's state while it is open.
    pub build: Option<crate::build_view::BuildView>,
    pub settings: Option<crate::settings_view::SettingsView>,
    /// The count of build questions for the List view. Started in `run()` only, so tests never
    /// read jazari's store.
    pub build_watch: Option<crate::build_view::Watch>,
    /// Notes about build events and sessions that wait for the founder. Started in `run()` only,
    /// so tests never read jazari's store.
    pub notes: Option<crate::control::notes::Watch>,
    /// Reads the runs of jazari's workers for the session list. Started in `run()` only, so tests
    /// never read jazari's data.
    pub workers: Option<workers::Watch>,
    /// The last reading of the workers' runs and jazari's store.
    workers_found: Option<workers::Found>,
    /// One row per product of jazari's, standing for its workers in the session list.
    pub teams: Vec<Session>,
    /// The worker task whose question or approval the Build view should select once it has loaded.
    build_select: Option<i64>,
    /// The result of stopping a worker, from the thread that restarts its container.
    stop_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    sampler: crate::system::Sampler,
    /// The always-on-top window while it is open (`P`).
    pub pin: Option<crate::pin::Pin>,
    /// The selected session's last reply on the whole screen (`o`).
    pub reply: Option<crate::reply_view::ReplyView>,
    /// The session screen's top row. None follows the newest line.
    pub session_scroll: Option<u16>,
    /// The last row that scrolling can bring to the top, set when the screen is drawn.
    pub session_last: std::cell::Cell<u16>,
    /// The selected sidebar row: jazari watch, a session (`selected`) or jazari build.
    pub row: crate::sidebar::Row,
    /// Whether the sidebar shows; `ctrl+b` toggles it. A narrow window hides it anyway.
    pub sidebar_open: bool,
    /// Each sidebar line's screen row, set when the sidebar is drawn, for mouse clicks.
    pub sidebar_hits: std::cell::RefCell<Vec<(u16, crate::sidebar::Entry)>>,
    /// The sidebar's area on screen, set when it is drawn; empty while it is hidden.
    pub sidebar_area: std::cell::Cell<ratatui::layout::Rect>,
    /// How the dashboard shows that something waits for the user (the `attention` setting).
    pub attention: crate::attention::Mode,
    /// The terminal changes that show that something waits: the tint and the window title.
    signals: crate::attention::Signals,
    /// The cards of `/` commands run on each session, by session id, oldest first.
    pub cards: HashMap<String, Vec<crate::cards::Card>>,
    /// The waiting prompt that the user closed with esc, as (session, when it opened), so that it
    /// does not dock again until another prompt comes.
    answer_dismissed: Option<(String, f64)>,
    /// The exchanges with jazari typed on each session's row: (when, index into `help.turns`),
    /// so that the session's conversation shows them.
    pub session_turns: HashMap<String, Vec<(String, usize)>>,
}

/// A message being typed to one session.
pub struct Compose {
    pub session: String,
    pub name: String,
    pub text: String,
    /// The images in the message, by number. Each one shows in `text` as its chip.
    pub images: Vec<(usize, PathBuf)>,
    next_image: usize,
    /// Under the text: a clipboard read in progress, or why a paste was refused.
    pub note: Option<String>,
    /// The clipboard read that `ctrl+v` started, on a thread.
    reading: Option<std::sync::mpsc::Receiver<crate::attach::Clip>>,
    /// Where images are saved.
    attachments: PathBuf,
    read_clipboard: std::sync::Arc<crate::attach::ReadFn>,
}

/// What a key in the message box leads to.
#[derive(Debug, PartialEq)]
enum ComposeKey {
    Stay,
    Close,
    Send,
}

impl Compose {
    pub fn open(session: String, name: String) -> Self {
        Compose {
            session,
            name,
            text: String::new(),
            images: Vec::new(),
            next_image: 1,
            note: None,
            reading: None,
            attachments: crate::attach::dir(),
            read_clipboard: std::sync::Arc::new(crate::attach::read_clipboard),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> ComposeKey {
        if key.code == KeyCode::Char('v') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.paste_clipboard();
            return ComposeKey::Stay;
        }
        self.note = None;
        match key.code {
            KeyCode::Esc => {
                self.discard_images();
                return ComposeKey::Close;
            }
            KeyCode::Backspace => self.backspace(),
            KeyCode::Char(ch) => self.text.push(ch),
            KeyCode::Enter if self.text.trim().is_empty() => {}
            KeyCode::Enter => return ComposeKey::Send,
            _ => {}
        }
        ComposeKey::Stay
    }

    /// Starts reading the clipboard on a thread; [`Compose::poll`] takes the result.
    fn paste_clipboard(&mut self) {
        if self.reading.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let read = self.read_clipboard.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read());
        });
        self.reading = Some(rx);
        self.note = Some("reading the clipboard…".into());
    }

    /// Takes in a finished clipboard read.
    pub fn poll(&mut self) {
        let Some(rx) = &self.reading else { return };
        let clip = match rx.try_recv() {
            Ok(clip) => clip,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => crate::attach::Clip::Empty("couldn't read the clipboard"),
        };
        self.reading = None;
        self.note = None;
        match clip {
            crate::attach::Clip::Image(bytes) => self.attach(Ok(bytes)),
            crate::attach::Clip::Text(text) => self.paste(&text),
            crate::attach::Clip::Empty(why) => self.note = Some(why.into()),
        }
    }

    /// Pasted text: a path to an image file attaches that image; other text goes in on one line.
    pub fn paste(&mut self, text: &str) {
        match crate::attach::pasted_path(text) {
            Some(path) => self.attach(crate::attach::read_image(&path)),
            None => self.text.push_str(&text.replace(['\r', '\n'], " ")),
        }
    }

    /// Saves an image and puts its chip at the end of the text, or notes why it can't.
    fn attach(&mut self, bytes: Result<Vec<u8>, String>) {
        if self.images.len() >= crate::attach::MAX_IMAGES {
            self.note = Some(format!("a message takes at most {} images", crate::attach::MAX_IMAGES));
            return;
        }
        let saved = bytes.and_then(|b| crate::attach::save(&self.attachments, &self.session, &b).map_err(|e| format!("{e:#}")));
        match saved {
            Ok(path) => {
                let id = self.next_image;
                self.next_image += 1;
                if !self.text.is_empty() && !self.text.ends_with(' ') {
                    self.text.push(' ');
                }
                self.text.push_str(&crate::attach::chip(id));
                self.text.push(' ');
                self.images.push((id, path));
            }
            Err(why) => self.note = Some(format!("couldn't attach the image: {why}")),
        }
    }

    /// Deletes the last character, or the whole chip of an image that ends the text, and with it
    /// the image.
    fn backspace(&mut self) {
        let end = self.text.trim_end_matches(' ');
        let at = self.images.iter().position(|(id, _)| end.ends_with(&crate::attach::chip(*id)));
        match at {
            // The space after a chip goes with it.
            Some(i) if self.text.len() - end.len() <= 1 => {
                let (id, path) = self.images.remove(i);
                let keep = end.len() - crate::attach::chip(id).len();
                self.text.truncate(keep);
                let _ = std::fs::remove_file(path);
            }
            _ => {
                self.text.pop();
            }
        }
    }

    /// Removes the saved images of a message that isn't sent.
    fn discard_images(&mut self) {
        for (_, path) in self.images.drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Stopping or interrupting one session, once confirmed.
pub struct Control {
    pub session: String,
    pub name: String,
    /// SIGINT now, rather than a stop before the next tool call.
    pub interrupt: bool,
    /// A jazari worker, which is stopped by restarting its product's container.
    pub worker: Option<crate::model::Worker>,
}

/// Shown above the footer when `c` couldn't put the launch command on a clipboard it can confirm.
pub struct CopyNote {
    pub headline: &'static str,
    pub command: String,
    pub path: String,
    /// The `jazari build rules …` command that prints the same launch command.
    pub cli: String,
}

/// The `c` picker: first the prompts to tick, then whether they start a session or a team.
pub struct RulesPicker {
    pub library: Vec<crate::rules::Rule>,
    /// One per library entry.
    pub ticked: Vec<bool>,
    /// The highlighted prompt.
    pub cursor: usize,
    /// The highlighted choice once the prompts are chosen; None while ticking them.
    pub mode: Option<crate::rules::Choice>,
    /// The prompt waiting for `y` to be deleted.
    pub deleting: Option<usize>,
    /// The earlier versions of a prompt being browsed, opened with `v`.
    pub versions: Option<VersionList>,
    /// The prompt or skill deleted last, which `u` brings back.
    pub restorable: Option<(String, crate::rules::Kind)>,
    /// The project of the selected session's folder, which `s` saves the ticked set for.
    pub project: Option<PickerProject>,
}

/// The project the `c` picker can save a set for, and what is saved for it now.
pub struct PickerProject {
    pub project: crate::project::Project,
    pub saved: Option<crate::project::Saved>,
}

impl PickerProject {
    /// The project of `dir` and the keys to tick at the start: its saved set, else `defaults` as
    /// they are.
    fn find(data: &Path, dir: &Path, git: crate::project::Git, library: &[crate::rules::Rule], defaults: &[String]) -> (PickerProject, Vec<String>) {
        let (project, saved, res) = crate::project::set_for(data, dir, git, library, defaults);
        let keys = if saved.is_some() { res.keys } else { defaults.to_vec() };
        (PickerProject { project, saved }, keys)
    }

    /// Saves `keys` as the project's set, keeping its teammates' set.
    fn save(&mut self, data: &Path, keys: Vec<String>) -> anyhow::Result<()> {
        let saved = crate::project::Saved { keys, ..self.saved.clone().unwrap_or_default() };
        crate::project::save_in(data, &self.project, &saved)?;
        self.saved = Some(saved);
        Ok(())
    }
}

/// Keeps the ticks of a copied launch command for the next `c`: in the project's saved set when
/// it has one (keeping its teammates' set), else in the global defaults through `set_global`. A
/// project's own set never becomes the defaults of every other folder.
fn remember_ticks(data: &Path, project: Option<PickerProject>, keys: Vec<String>, set_global: impl FnOnce(&[&str]) -> anyhow::Result<()>) -> anyhow::Result<()> {
    match project {
        Some(mut p) if p.saved.is_some() => p.save(data, keys),
        _ => set_global(&keys.iter().map(String::as_str).collect::<Vec<_>>()),
    }
}

/// A project's saved set, for the "started" line of a session that jazari didn't start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSet {
    pub name: String,
    /// None when the project has no saved set.
    pub keys: Option<Vec<String>>,
    read: Instant,
}

/// How long a project's set is reused before its file and git are read again.
const PROJECT_SET_FOR: Duration = Duration::from_secs(30);

/// The earlier versions of one of the user's prompts, newest first.
pub struct VersionList {
    pub key: String,
    pub kind: crate::rules::Kind,
    pub title: String,
    pub list: Vec<crate::rules::Version>,
    pub cursor: usize,
}

impl RulesPicker {
    pub fn chosen(&self) -> Vec<&crate::rules::Rule> {
        self.library.iter().zip(&self.ticked).filter(|(_, t)| **t).map(|(r, _)| r).collect()
    }

    fn toggle(&mut self, i: usize) {
        if let Some(t) = self.ticked.get_mut(i) {
            *t = !*t;
        }
    }

    /// Re-reads the library, keeping the ticks, and highlights `select` when given, ticking it
    /// when `tick`.
    fn reload(&mut self, library: Vec<crate::rules::Rule>, select: Option<&str>, tick: bool) {
        let keep: Vec<String> = self.chosen().iter().map(|r| r.key.clone()).collect();
        self.ticked = library.iter().map(|r| keep.contains(&r.key) || (tick && Some(r.key.as_str()) == select)).collect();
        self.cursor = select.and_then(|k| library.iter().position(|r| r.key == k)).unwrap_or(self.cursor).min(library.len().saturating_sub(1));
        self.library = library;
    }
}

/// The project of `dir` and its saved set.
fn project_set_of(data: &Path, dir: &Path, git: crate::project::Git) -> ProjectSet {
    let p = crate::project::find(dir, git);
    let keys = crate::project::load_in(data, &p).map(|s| s.keys.into_iter().filter(|k| k != crate::rules::ALWAYS).collect());
    ProjectSet { name: p.name, keys, read: Instant::now() }
}

/// How long a success note stays in the footer. Errors stay until a key, so one isn't missed.
const INFO_FOR: Duration = Duration::from_secs(4);

/// Clears the info once it has been on screen for `INFO_FOR`; while an error covers it, it waits.
/// `shown` remembers which text is on screen and since when; a new text restarts the clock.
fn expire_info(error: &Option<String>, info: &mut Option<String>, shown: &mut Option<(String, Instant)>, now: Instant) {
    let Some(text) = info.as_deref().filter(|_| error.is_none()) else {
        *shown = None;
        return;
    };
    match shown {
        Some((on_screen, since)) if on_screen == text => {
            if now.duration_since(*since) >= INFO_FOR {
                *info = None;
                *shown = None;
            }
        }
        _ => *shown = Some((text.to_string(), now)),
    }
}

/// The board view's state: which board, its last good parse, and when the file was read.
#[derive(Default)]
pub struct BoardState {
    /// The session whose repo the board belongs to.
    pub session: String,
    /// The cwd the path was resolved from, and when.
    cwd: String,
    resolved: Option<Instant>,
    pub path: Option<PathBuf>,
    /// Modified time and length of the file last parsed, so it is re-read only when it changes.
    key: Option<(std::time::SystemTime, u64)>,
    pub board: Option<crate::board::Board>,
    pub truncated: bool,
    /// No board file exists yet.
    pub missing: bool,
    /// The last read failed; `board` still holds the last good parse, if any.
    pub read_error: Option<String>,
    pub scroll: usize,
    /// The furthest the view can scroll, set while drawing.
    pub max_scroll: std::cell::Cell<usize>,
}

/// How long a resolved board path is reused before git is asked again (a repo may be created meanwhile).
const BOARD_RESOLVE: Duration = Duration::from_secs(30);

impl BoardState {
    /// Re-resolves the board path when the session moved or the cached one is old, then re-reads
    /// the file if it changed.
    fn refresh(&mut self, cwd: &str) -> Result<(), &'static str> {
        if self.path.is_none() || self.cwd != cwd || self.resolved.is_none_or(|t| t.elapsed() >= BOARD_RESOLVE) {
            self.cwd = cwd.to_string();
            self.resolved = Some(Instant::now());
            let path = match crate::board::resolve(cwd) {
                crate::board::Root::Board(path) => path,
                crate::board::Root::NoCwd => return Err("this session has no working directory yet"),
                crate::board::Root::Gone => return Err("this session's directory no longer exists"),
            };
            if self.path.as_ref() != Some(&path) {
                self.path = Some(path);
                self.key = None;
                self.board = None;
                self.scroll = 0;
            }
        }
        self.reload();
        Ok(())
    }

    fn reload(&mut self) {
        let Some(path) = &self.path else { return };
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (self.missing, self.board, self.key, self.read_error) = (true, None, None, None);
                return;
            }
            Err(e) => {
                self.read_error = Some(e.to_string());
                return;
            }
        };
        self.missing = false;
        let key = (meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len());
        if self.key == Some(key) && self.read_error.is_none() {
            return;
        }
        // Agents edit the board in place, so a read can land mid-edit; keep the last good parse then.
        match crate::board::read(path) {
            Ok((text, truncated)) => {
                self.board = Some(crate::board::parse(&text));
                self.truncated = truncated;
                self.key = Some(key);
                self.read_error = None;
            }
            Err(e) => self.read_error = Some(e.to_string()),
        }
    }

    fn scroll(&mut self, delta: isize) {
        self.scroll = self.scroll.saturating_add_signed(delta).min(self.max_scroll.get());
    }
}

/// How long a badge announcement stays in the footer once it has been drawn.
const ANNOUNCE_FOR: Duration = Duration::from_secs(10);

/// A footer note for badge levels that rose. It waits while the share view is open, stays
/// `ANNOUNCE_FOR` once drawn (or until Esc) rather than clearing on the next key, and the levels
/// count as announced only once it has been drawn.
pub struct Announcement {
    pub text: String,
    badges: Badges,
    drawn: Option<Instant>,
}

impl Announcement {
    fn new(text: String, badges: Badges) -> Self {
        Announcement { text, badges, drawn: None }
    }

    /// The views whose footer shows the note.
    pub fn shows_in(view: View) -> bool {
        view == View::List
    }

    /// After a frame: whether the note was on screen for the first time, so its levels are announced now.
    fn on_drawn(&mut self, visible: bool, now: Instant) -> bool {
        let first = visible && self.drawn.is_none();
        if first {
            self.drawn = Some(now);
        }
        first
    }

    fn expired(&self, now: Instant) -> bool {
        self.drawn.is_some_and(|t| now.duration_since(t) >= ANNOUNCE_FOR)
    }
}

/// The note the footer shows, by priority: an error, a success, a badge level-up, an update.
pub enum FooterNote<'a> {
    Error(&'a str),
    Info(&'a str),
    Badge(&'a str),
    Update(&'a crate::update::Notice),
}

/// What a key asks of the run loop.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    None,
    Quit,
    /// Suspend the terminal and edit this post text in the user's editor.
    EditPost(String),
    /// Suspend the terminal and edit this prompt text (an idea or a draft) in the user's editor.
    EditPrompt(String),
}

/// Indexed (session, agent) key -> tokens.
type DayTotals = HashMap<(String, String), i64>;

/// Today's and all-time tokens for the header: the indexed counter, topped up with live usage
/// the background sync hasn't indexed yet.
#[derive(Default)]
pub struct Counter {
    conn: Option<rusqlite::Connection>,
    loaded: Option<Instant>,
    /// Local day the indexed figures below are for.
    day: String,
    indexed: DayTotals,
    all_time: i64,
    /// Live readers' tokens per (session, agent), with the day they were counted for.
    live: HashMap<(String, String), (String, i64)>,
}

/// How often the header re-reads the indexed counter.
const COUNTER_RELOAD: Duration = Duration::from_secs(10);

impl Counter {
    fn reload_if_due(&mut self) {
        let today = crate::store::day_n_ago(1);
        if self.loaded.is_some_and(|t| t.elapsed() < COUNTER_RELOAD) && self.day == today {
            return;
        }
        self.loaded = Some(Instant::now());
        if self.conn.is_none() {
            self.conn = crate::store::open_readonly().ok();
        }
        let Some(conn) = &self.conn else { return };
        if let (Ok(rows), Ok(all)) = (crate::store::day_rows(conn, &today), crate::store::lifetime(conn)) {
            self.indexed = rows;
            self.all_time = all.total;
            self.day = today;
        }
    }

    fn set_live(&mut self, session: &str, agent: &str, reader: &TranscriptReader) {
        let today = crate::store::day_n_ago(1);
        let tokens = reader.daily().get(&today).map_or(0, |d| d.tokens.total() as i64);
        self.live.insert((session.to_string(), agent.to_string()), (today, tokens));
    }

    /// (today, all time).
    pub fn totals(&self) -> (i64, i64) {
        merge_live(&self.indexed, self.all_time, &self.day, &self.live)
    }
}

/// Adds live usage that is ahead of the index, per (session, agent), to both totals.
fn merge_live(indexed: &DayTotals, all_time: i64, day: &str, live: &HashMap<(String, String), (String, i64)>) -> (i64, i64) {
    let extra: i64 = live
        .iter()
        .filter(|(_, (d, _))| d == day)
        .map(|(key, (_, tokens))| (tokens - indexed.get(key).copied().unwrap_or(0)).max(0))
        .sum();
    (indexed.values().sum::<i64>() + extra, all_time + extra)
}

/// What a new [`App`] starts from, so a test can give it nothing of this machine's.
struct Sources {
    sessions: HashMap<String, Session>,
    hooks_installed: bool,
    compact_window: Option<u64>,
    alerts_on: bool,
    mouse_wheel: bool,
    log: JsonlTail,
    account: crate::account::Watcher,
    update_rx: std::sync::mpsc::Receiver<crate::update::Notice>,
    clean_hint_rx: Option<std::sync::mpsc::Receiver<u64>>,
}

impl App {
    fn new() -> Self {
        let dir = crate::claude_data_dir();
        // Generated prompt files nobody has copied a command for in a while.
        let _ = crate::rules::prune();
        crate::attach::sweep_in_background();
        let mut sessions = HashMap::new();
        // Replay the rotated log first so long-running sessions keep their history.
        for ev in JsonlTail::new(dir.join("events.1.jsonl")).read_new() {
            events::apply(&mut sessions, &ev);
        }
        let hooks_installed = std::fs::read_to_string(crate::claude_dir().join("settings.json"))
            .is_ok_and(|s| s.contains("jazari") && s.contains(" hook"));
        Self::assemble(Sources {
            sessions,
            hooks_installed,
            compact_window: crate::model::auto_compact_window(),
            alerts_on: crate::settings::alerts(),
            mouse_wheel: crate::settings::mouse_wheel(),
            log: JsonlTail::new(dir.join("events.jsonl")),
            account: crate::account::Watcher::new(crate::account::config_path()),
            update_rx: crate::update::background(),
            clean_hint_rx: crate::clean::daily_scan(),
        })
    }

    /// An app that reads nothing from this machine: no sessions, no settings, no account file, no
    /// update check, no store. Tests build their app from here.
    #[cfg(test)]
    fn for_tests() -> Self {
        Self::for_tests_in(&std::env::temp_dir().join("jazari-app-for-tests-never-created"))
    }

    /// [`App::for_tests`] beside a data folder that it must not read, so a test can fill that
    /// folder and check that nothing of it shows up. The paths the app watches are in `nowhere`.
    #[cfg(test)]
    fn for_tests_in(_data: &Path) -> Self {
        let nowhere = std::env::temp_dir().join("jazari-app-for-tests-never-created");
        Self::assemble(Sources {
            sessions: HashMap::new(),
            hooks_installed: false,
            compact_window: None,
            alerts_on: true,
            mouse_wheel: false,
            log: JsonlTail::new(nowhere.join("events.jsonl")),
            account: crate::account::Watcher::new(nowhere.join(".claude.json")),
            update_rx: std::sync::mpsc::channel().1,
            clean_hint_rx: None,
        })
    }

    fn assemble(src: Sources) -> Self {
        let (turn_tx, turn_rx) = std::sync::mpsc::channel();
        Self {
            sessions: src.sessions,
            selected: None,
            show_ended: false,
            workers_folded: false,
            sort: SortKey::default(),
            sort_reversed: false,
            view: View::List,
            history_scroll: 0,
            history_filter: HistoryFilter::default(),
            detail_scroll: 0,
            roles_scroll: 0,
            roles_focus: false,
            compact_window: src.compact_window,
            tick: 0,
            hooks_installed: src.hooks_installed,
            usage: crate::usage::Usage::new(),
            update: None,
            alerts_on: src.alerts_on,
            mouse_wheel: src.mouse_wheel,
            error: None,
            info: None,
            note_shown: None,
            copy_note: None,
            help: crate::help_view::HelpView::default(),
            bar: crate::input_bar::InputBar::default(),
            requests: Default::default(),
            requests_online: false,
            turn_tx,
            turn_rx,
            rules_picker: None,
            project_sets: HashMap::new(),
            prompt_view: None,
            prompt_hidden: None,
            share_hidden: None,
            quit_armed: false,
            board: BoardState::default(),
            badges: None,
            share: None,
            cell_aspect: crate::ui::DEFAULT_CELL_ASPECT,
            announcement: None,
            alerts: crate::alerts::Detector::default(),
            update_rx: src.update_rx,
            clean_hint_rx: src.clean_hint_rx,
            log: src.log,
            readers: HashMap::new(),
            sys: System::new(),
            last_slow_refresh: Instant::now() - Duration::from_secs(60),
            account: src.account,
            counter: Counter::default(),
            system: None,
            clean: None,
            build: None,
            settings: None,
            build_watch: None,
            notes: None,
            workers: None,
            workers_found: None,
            teams: Vec::new(),
            build_select: None,
            stop_rx: None,
            compose: None,
            control: None,
            answers: None,
            answer_view: None,
            sampler: crate::system::Sampler::default(),
            pin: None,
            reply: None,
            session_scroll: None,
            session_last: std::cell::Cell::new(0),
            row: crate::sidebar::Row::default(),
            sidebar_open: true,
            sidebar_hits: std::cell::RefCell::new(Vec::new()),
            sidebar_area: std::cell::Cell::new(ratatui::layout::Rect::default()),
            attention: crate::attention::Mode::default(),
            signals: crate::attention::Signals::default(),
            cards: HashMap::new(),
            answer_dismissed: None,
            session_turns: HashMap::new(),
        }
    }

    /// Sessions in the list, folded group included: the user's own sessions first, then one team
    /// row per product of jazari's, each group in the chosen sort order (working sessions on top by
    /// default). A team row stands for the product's workers, so their runs are not listed.
    pub fn listed(&self) -> Vec<&Session> {
        let mut list: Vec<&Session> = self.shown().filter(|s| s.worker().is_none()).chain(&self.teams).collect();
        crate::model::sort_sessions(&mut list, self.sort, self.sort_reversed, self.compact_window);
        crate::model::group_sessions(&mut list);
        list
    }

    /// The sessions that are not ended, or ended lately (every one with `a`), workers' runs included.
    fn shown(&self) -> impl Iterator<Item = &Session> {
        let now = crate::now();
        self.sessions.values().filter(move |s| self.show_ended || s.status != Status::Ended || now - s.status_since < ENDED_GRACE_SECS)
    }

    /// Sessions that can be selected: [`App::listed`] without the folded group.
    pub fn visible(&self) -> Vec<&Session> {
        let mut list = self.listed();
        list.retain(|s| !(self.workers_folded && Group::of(s) == Group::Jazari));
        list
    }

    pub fn selected_session(&self) -> Option<&Session> {
        let visible = self.visible();
        self.selected
            .as_ref()
            .and_then(|id| visible.iter().find(|s| &s.id == id).copied())
            .or_else(|| visible.first().copied())
    }

    /// The session that `x`, `o` and `y` act on: the selected session, or for a team row the run
    /// it shows. None for a team with no run now.
    pub fn selected_run(&self) -> Option<&Session> {
        let s = self.selected_session()?;
        match s.team() {
            Some(t) => t.lead.as_ref().and_then(|id| self.sessions.get(id)),
            None => Some(s),
        }
    }

    /// Says that the selected team row has no run for a key to act on.
    fn no_run(&mut self) {
        if let Some(t) = self.selected_session().and_then(|s| s.team()) {
            self.info = Some(format!("no worker of {} runs now; /tasks shows its tasks ", t.product));
        }
    }

    /// `C`: jazari does nothing for the selected session after the usage reset, so it waits at its
    /// prompt until the user writes to it.
    fn cancel_resume(&mut self) {
        let Some((id, project, stop)) = self.selected_session().and_then(|s| Some((s.id.clone(), s.project(), *s.waits_for_reset()?))) else {
            self.info = Some("this session doesn't wait for the usage reset ".into());
            return;
        };
        match crate::after_reset::cancel_stop(&id, &stop) {
            Ok(()) => self.info = Some(format!("cancelled: {project} waits at its prompt after the usage reset ")),
            Err(e) => self.error = Some(format!("couldn't cancel: {e}")),
        }
    }

    /// Account-wide 5-hour and 7-day usage, from the most recent status line report.
    pub fn rate_limits(&self) -> Option<(Option<RateWindow>, Option<RateWindow>)> {
        latest_rate_limits(&self.sessions)
    }

    /// Opens a full-screen view of the highlighted session, scrolled to the top.
    fn open(&mut self, view: View) {
        if let Some(id) = self.selected_session().map(|s| s.id.clone()) {
            self.selected = Some(id);
            self.row = crate::sidebar::Row::Session;
            self.view = view;
            self.history_scroll = 0;
            self.detail_scroll = 0;
            self.roles_scroll = 0;
            self.roles_focus = false;
        }
    }

    /// Opens the board of the selected session's repo, or says why there is none.
    fn open_board(&mut self) {
        let Some((id, cwd)) = self.selected_session().map(|s| (s.id.clone(), s.cwd.clone())) else { return };
        self.selected = Some(id.clone());
        let mut board = BoardState { session: id, ..BoardState::default() };
        match board.refresh(&cwd) {
            Ok(()) => {
                self.board = board;
                self.view = View::Board;
            }
            Err(why) => self.error = Some(why.into()),
        }
    }

    fn refresh_board(&mut self) {
        // A session that moved somewhere without a board keeps showing the last one.
        if let Some(cwd) = self.sessions.get(&self.board.session).map(|s| s.cwd.clone()) {
            let _ = self.board.refresh(&cwd);
        }
    }

    /// Opens the `c` picker with the selected session's project set ticked, or without one the
    /// prompts chosen last time.
    fn open_rules_picker(&mut self) {
        let library = crate::rules::pickable();
        let defaults = crate::settings::rules();
        let dir = self.selected_session().map(|s| PathBuf::from(&s.cwd)).filter(|d| !d.as_os_str().is_empty() && d.is_dir());
        let (project, keys) = match dir {
            Some(dir) => {
                let (p, keys) = PickerProject::find(&crate::data_dir(), &dir, &crate::project::git_common_dir, &library, &defaults);
                (Some(p), keys)
            }
            None => (None, defaults),
        };
        let ticked = library.iter().map(|r| keys.contains(&r.key)).collect();
        self.rules_picker = Some(RulesPicker { library, ticked, cursor: 0, mode: None, deleting: None, versions: None, restorable: None, project });
    }

    /// `s` in the picker: the ticked prompts and skills become the project's set.
    fn save_picker_for_project(&mut self) {
        let Some(picker) = self.rules_picker.as_mut() else { return };
        let keys: Vec<String> = picker.chosen().iter().map(|r| r.key.clone()).collect();
        let Some(p) = picker.project.as_mut() else {
            self.error = Some("no session folder selected, so there is no project to save for ".into());
            return;
        };
        match p.save(&crate::data_dir(), keys) {
            Ok(()) => {
                let name = p.project.name.clone();
                self.project_sets.clear();
                self.info = Some(format!("saved for {name}: c and jazari claude start with this set there "));
            }
            Err(e) => self.error = Some(format!("couldn't save the set for the project: {e:#} ")),
        }
    }

    /// Reads the project set of the history view's session again when it is old.
    fn refresh_project_set(&mut self) {
        let Some(cwd) = self.selected_session().filter(|s| s.launch_set.is_empty()).map(|s| s.cwd.clone()) else { return };
        if cwd.is_empty() || self.project_sets.get(&cwd).is_some_and(|p| p.read.elapsed() < PROJECT_SET_FOR) {
            return;
        }
        let set = project_set_of(&crate::data_dir(), Path::new(&cwd), &crate::project::git_common_dir);
        self.project_sets.insert(cwd, set);
    }

    /// Routes a key to the prompt writer; a saved prompt joins the picker's library, ticked.
    fn on_prompt_key(&mut self, key: KeyEvent) -> Action {
        use crate::prompt_view::Outcome;
        let Some(view) = self.prompt_view.as_mut() else { return Action::None };
        match view.on_key(key) {
            Outcome::Stay => {}
            Outcome::Close => self.prompt_view = None,
            Outcome::Edit(text) => return Action::EditPrompt(text),
            Outcome::Hide => {
                let noun = view.kind().noun();
                hide_prompt(&mut self.prompt_view, &mut self.prompt_hidden);
                self.info = Some(format!("Claude keeps writing the {noun} · n opens it "));
            }
            Outcome::Saved { key, replaced } => {
                let kind = view.kind();
                self.prompt_view = None;
                let noun = kind.noun();
                // An edited skill also reaches the copy jazari installed for Claude Code, unless
                // someone changed that copy by hand.
                let installed = match (kind == crate::rules::Kind::Skill).then(|| crate::skills::sync_installed(&key)).flatten() {
                    Some(Ok(report)) => format!(" · {}", report.message()),
                    Some(Err(e)) => format!(" · couldn't update the installed copy: {e:#}"),
                    None => String::new(),
                };
                match self.rules_picker.as_mut() {
                    Some(picker) => {
                        // A new entry or a copy is ticked; an edit or rename keeps the tick it had.
                        let tick = replaced.is_none_or(|old| picker.chosen().iter().any(|r| r.key == old));
                        picker.reload(crate::rules::pickable(), Some(&key), tick);
                        let ticked = if tick { " and ticked it" } else { "" };
                        self.info = Some(format!("saved {key} to your {noun}s{ticked}{installed} "));
                    }
                    None => self.info = Some(format!("saved {key} to your {noun}s{installed} · c to start a session with it ")),
                }
            }
        }
        Action::None
    }

    /// `y` deletes the prompt waiting for it; any other key keeps it.
    fn on_delete_key(&mut self, code: KeyCode) {
        let Some(picker) = self.rules_picker.as_mut() else { return };
        let Some(i) = picker.deleting.take() else { return };
        if code != KeyCode::Char('y') {
            return;
        }
        let (key, kind) = (picker.library[i].key.clone(), picker.library[i].kind);
        let removed = match kind {
            crate::rules::Kind::Prompt => crate::rules::remove_own(&key),
            crate::rules::Kind::Skill => crate::skills::remove_own(&key),
        };
        match removed {
            Ok(_) => {
                picker.reload(crate::rules::pickable(), None, false);
                picker.restorable = Some((key.clone(), kind));
                self.info = Some(format!("deleted {key} · u brings it back "));
            }
            Err(e) => self.error = Some(format!("{e:#} ")),
        }
    }

    /// Makes version `number` of `key` (the newest when None) the prompt or skill again and
    /// highlights it.
    fn restore_prompt(&mut self, key: &str, kind: crate::rules::Kind, number: Option<u32>) {
        let Some(picker) = self.rules_picker.as_mut() else { return };
        let restored = match kind {
            crate::rules::Kind::Prompt => crate::rules::restore_own(key, number),
            crate::rules::Kind::Skill => crate::skills::restore_own(key, number),
        };
        match restored {
            Ok(v) => {
                picker.reload(crate::rules::pickable(), Some(key), false);
                (picker.versions, picker.restorable) = (None, None);
                self.info = Some(format!("restored {key} to v{} from {} · the text it replaced is kept as a version ", v.number, v.when()));
            }
            Err(e) => self.error = Some(format!("{e:#} ")),
        }
    }

    /// Keys while browsing a prompt's earlier versions: `enter` restores the highlighted one.
    fn on_versions_key(&mut self, code: KeyCode) {
        let Some(list) = self.rules_picker.as_mut().and_then(|p| p.versions.as_mut()) else { return };
        let last = list.list.len().saturating_sub(1);
        match code {
            KeyCode::Esc | KeyCode::Char('q' | 'v') => {
                if let Some(p) = self.rules_picker.as_mut() {
                    p.versions = None;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => list.cursor = (list.cursor + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => list.cursor = list.cursor.saturating_sub(1),
            KeyCode::Enter => {
                let (key, kind, number) = (list.key.clone(), list.kind, list.list.get(list.cursor).map(|v| v.number));
                self.restore_prompt(&key, kind, number);
            }
            _ => {}
        }
    }

    fn on_picker_key(&mut self, code: KeyCode) {
        use crate::rules::Choice;
        let Some(picker) = self.rules_picker.as_mut() else { return };
        if let Some(mode) = picker.mode {
            match code {
                KeyCode::Esc | KeyCode::Char('q') => picker.mode = None,
                KeyCode::Char('c') => self.rules_picker = None,
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => picker.mode = Some(mode.step(1)),
                KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => picker.mode = Some(mode.step(-1)),
                KeyCode::Char(d) if Choice::numbered(d).is_some() => picker.mode = Choice::numbered(d),
                KeyCode::Char('s') => self.save_picker_for_project(),
                KeyCode::Enter => {
                    let keys: Vec<String> = picker.chosen().iter().map(|r| r.key.clone()).collect();
                    let library = std::mem::take(&mut picker.library);
                    let project = picker.project.take();
                    self.rules_picker = None;
                    let chosen = crate::rules::known(&library, &keys);
                    if self.copy_launch_command(&chosen, mode) {
                        let saved = remember_ticks(&crate::data_dir(), project, keys, crate::settings::set_rules);
                        self.project_sets.clear();
                        if let Err(e) = saved.and_then(|()| crate::settings::set_launch_mode(mode)) {
                            self.error = Some(format!("couldn't save the chosen prompts: {e:#}"));
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if picker.deleting.is_some() {
            self.on_delete_key(code);
            return;
        }
        if picker.versions.is_some() {
            self.on_versions_key(code);
            return;
        }
        let last = picker.library.len().saturating_sub(1);
        let highlighted = picker.library.get(picker.cursor);
        match code {
            KeyCode::Esc | KeyCode::Char('q' | 'c') => self.rules_picker = None,
            // A hidden writer opens again instead of a new one, so its run or draft is never dropped.
            KeyCode::Char('n' | 'e') if self.prompt_hidden.is_some() => {
                if let Some(noun) = reopen_prompt(&mut self.prompt_view, &mut self.prompt_hidden) {
                    self.info = Some(format!("this {noun} is still open: save or close it to start another "));
                }
            }
            // A new entry of the highlighted group: a prompt among the prompts, a skill among the skills.
            KeyCode::Char('n') => {
                let kind = highlighted.map(|r| r.kind).unwrap_or_default();
                self.prompt_view = Some(crate::prompt_view::PromptView::new(crate::prompt_view::Env::real(kind)));
            }
            KeyCode::Char('e') => {
                match highlighted.map(|rule| (rule, crate::rules::copy_problem(rule))) {
                    Some((_, Some(why))) => self.error = Some(format!("{why} ")),
                    Some((rule, None)) => self.prompt_view = Some(crate::prompt_view::PromptView::revise(crate::prompt_view::Env::real(rule.kind), rule)),
                    None => {}
                }
            }
            KeyCode::Char('d') => match highlighted {
                Some(rule) if rule.own => picker.deleting = Some(picker.cursor),
                Some(rule) => self.error = Some(format!("{} is built in and can't be deleted; e saves a copy you can change ", rule.title)),
                None => {}
            },
            KeyCode::Char('v') => match highlighted {
                Some(rule) if rule.own => {
                    let list = match rule.kind {
                        crate::rules::Kind::Prompt => crate::rules::versions(&rule.key),
                        crate::rules::Kind::Skill => crate::skills::versions(&rule.key),
                    };
                    if list.is_empty() {
                        self.info = Some(format!("{} has no earlier versions yet; one is kept each time it changes ", rule.title));
                    } else {
                        picker.versions = Some(VersionList { key: rule.key.clone(), kind: rule.kind, title: rule.title.clone(), list, cursor: 0 });
                    }
                }
                Some(rule) => self.error = Some(format!("{} is built in, so it has no versions ", rule.title)),
                None => {}
            },
            KeyCode::Char('u') => match picker.restorable.clone() {
                Some((key, kind)) => self.restore_prompt(&key, kind, None),
                None => self.error = Some("nothing deleted to bring back ".into()),
            },
            KeyCode::Down | KeyCode::Char('j') => picker.cursor = (picker.cursor + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => picker.cursor = picker.cursor.saturating_sub(1),
            KeyCode::Char(' ' | 'x') => picker.toggle(picker.cursor),
            KeyCode::Char(d @ '1'..='9') => picker.toggle(d as usize - '1' as usize),
            KeyCode::Char('s') => self.save_picker_for_project(),
            KeyCode::Enter if picker.chosen().is_empty() => self.error = Some("tick at least one with space ".into()),
            KeyCode::Enter => picker.mode = Some(crate::settings::launch_mode()),
            _ => {}
        }
    }

    /// Copies the command that starts `choice` with the prompts in `chosen`, or only their file's
    /// path, writing the files first. False when a file couldn't be written, so nothing was copied.
    fn copy_launch_command(&mut self, chosen: &[&crate::rules::Rule], choice: crate::rules::Choice) -> bool {
        let mode = choice.mode();
        // A ticked skill must be where Claude Code loads skills before a session is told to use it.
        let installed = match crate::skills::provide(chosen) {
            Ok(reports) => reports.iter().map(|r| format!(" · {}", r.message())).collect::<String>(),
            Err(e) => {
                self.error = Some(format!("{e:#} "));
                return false;
            }
        };
        let path = match crate::rules::ensure(chosen, mode) {
            Ok(path) => path,
            Err(e) => {
                self.error = Some(format!("{e:#} "));
                return false;
            }
        };
        let path_only = choice == crate::rules::Choice::Path;
        let command = if path_only { path.to_string_lossy().into_owned() } else { crate::rules::launch_command(&path) };
        let headline = match crate::clipboard::copy(&command) {
            crate::clipboard::Copied::Native(_) if path_only => {
                self.info = Some(format!("copied: the path of {} · paste it into a running session{installed} ", crate::rules::titles(chosen)));
                return true;
            }
            crate::clipboard::Copied::Native(_) => {
                let lead = if mode == crate::rules::Mode::Team { " as a team lead" } else { "" };
                self.info = Some(format!("copied: claude{lead} with {} · it applies to new conversations{installed} ", crate::rules::titles(chosen)));
                return true;
            }
            crate::clipboard::Copied::Terminal => "Sent to your terminal's clipboard, if it allows that. To copy it by hand:",
            crate::clipboard::Copied::Failed => "Couldn't reach a clipboard. Copy this command by hand:",
        };
        let path = crate::rules::quote_arg(&path.to_string_lossy());
        let cli = crate::rules::cli_command(chosen, mode) + if path_only { " --path" } else { "" };
        self.copy_note = Some(CopyNote { headline, command, path, cli });
        true
    }

    /// Opens or closes the always-on-top window with the sessions' statuses.
    fn toggle_pin(&mut self) {
        if self.pin.take().is_some() {
            self.info = Some("closed the window on top ".into());
            return;
        }
        match crate::pin::Pin::open(&self.pin_text()) {
            Ok(pin) => {
                self.pin = Some(pin);
                self.info = Some("opened a window that stays on top of other apps · P closes it ".into());
            }
            Err(e) => self.error = Some(format!("{e:#} ")),
        }
    }

    fn pin_text(&self) -> String {
        let ctx = self.selected_session().and_then(|s| s.context(self.compact_window));
        crate::pin::text(&self.listed(), ctx, self.rate_limits(), self.system.as_ref())
    }

    /// Keeps the window on top current, and notices when the user closed it.
    fn refresh_pin(&mut self) {
        if self.pin.is_none() {
            return;
        }
        let text = self.pin_text();
        let Some(pin) = self.pin.as_mut() else { return };
        if pin.is_open() {
            pin.show(&text);
        } else {
            self.pin = None;
        }
    }

    /// Copies the selected session's full id, for `claude --resume` or a bug report.
    fn copy_session_id(&mut self) {
        let Some(text) = self.selected_run().map(|s| s.mention()) else { return self.no_run() };
        match crate::clipboard::copy(&text) {
            crate::clipboard::Copied::Native(_) => self.info = Some(format!("copied {text} ")),
            crate::clipboard::Copied::Terminal => self.info = Some(format!("sent {text} to your terminal's clipboard ")),
            crate::clipboard::Copied::Failed => self.error = Some(format!("couldn't reach a clipboard; the session is {text} ")),
        }
    }

    fn open_build(&mut self) {
        self.build = Some(crate::build_view::BuildView::open());
        self.row = crate::sidebar::Row::Build;
        self.view = View::Build;
    }

    /// Opens the Build view on a worker task's question or approval, where it is answered with
    /// the same presence check as anywhere else in jazari.
    fn open_build_at(&mut self, task: i64) {
        self.open_build();
        self.build_select = Some(task);
    }

    /// Opens the selected session's last reply on the whole screen, or says it has none yet.
    fn open_reply(&mut self) {
        // A team row stays selected while its run's reply is open.
        let row = self.selected_session().map(|s| s.id.clone());
        let Some(s) = self.selected_run() else { return self.no_run() };
        match crate::reply_view::ReplyView::open(s) {
            Some(view) => {
                self.selected = row;
                self.reply = Some(view);
            }
            None => self.info = Some(format!("{} hasn't finished a reply yet ", s.project())),
        }
    }

    fn on_reply_key(&mut self, code: KeyCode) {
        use crate::reply_view::Key;
        let Some(view) = self.reply.as_mut() else { return };
        match view.on_key(code) {
            Key::Stay => {}
            Key::Close => self.reply = None,
            // On this thread: the terminal's clipboard is written through stdout.
            Key::Copy => match crate::clipboard::copy(&view.text) {
                crate::clipboard::Copied::Native(_) => self.info = Some("copied the reply ".into()),
                crate::clipboard::Copied::Terminal => self.info = Some("sent the reply to your terminal's clipboard ".into()),
                crate::clipboard::Copied::Failed => self.error = Some("couldn't reach a clipboard ".into()),
            },
            Key::Message if view.ended => self.info = Some(format!("{} has ended, so it can't get a message ", view.name)),
            Key::Message if self.sessions.get(&view.session).is_some_and(|s| s.worker().is_some()) => {
                self.info = Some("a jazari worker runs headless and takes no messages: answer its questions with /answer ".into());
            }
            Key::Message => self.compose = Some(Compose::open(view.session.clone(), view.name.clone())),
        }
    }

    /// The rank and achievements now, with the header's all-time figure as the rank total.
    fn load_badges(&self) -> anyhow::Result<Badges> {
        let conn = crate::store::open_readonly()?;
        Ok(crate::badges::badges(&crate::badges::shown(&conn, self.counter.totals().1)?))
    }

    /// After a background sync that changed something: the badges from the stats it recorded, and a
    /// note for any level that rose.
    fn after_sync(&mut self, mut stats: crate::badges::Stats) {
        // The header's figure also counts live usage the index hasn't caught up with.
        let rank = stats.0.entry(crate::badges::RANK_KEY).or_default();
        *rank = (*rank).max(self.counter.totals().1);
        self.announce(crate::badges::badges(&stats));
    }

    /// Shows `b` in the badge view, with a note for any level that rose since the last announcement.
    fn announce(&mut self, b: Badges) {
        match crate::badges::pending_announcement(&b) {
            Ok(Some(text)) => self.announcement = Some(Announcement::new(text, b.clone())),
            Ok(None) => {}
            Err(e) => self.error = Some(format!("couldn't save the announced badges: {e:#}")),
        }
        self.badges = Some(b);
    }

    fn open_share(&mut self) {
        // A hidden share opens again instead of a new one, so its run or line is never dropped.
        if reopen_share(&mut self.share, &mut self.share_hidden) {
            return;
        }
        // The badges show beside the post while the share syncs and freezes its own.
        if self.badges.is_none() {
            self.badges = self.load_badges().ok();
        }
        self.share = Some(ShareView::start(crate::share_view::Env::real(self.counter.totals().1)));
    }

    /// The footer's note now. A badge note shows only in its views and waits while a share is open.
    pub fn footer_note(&self) -> Option<FooterNote<'_>> {
        if let Some(e) = &self.error {
            return Some(FooterNote::Error(e));
        }
        if let Some(i) = &self.info {
            return Some(FooterNote::Info(i));
        }
        let badge = self.announcement.as_ref().filter(|_| self.share.is_none() && Announcement::shows_in(self.view));
        if let Some(a) = badge {
            return Some(FooterNote::Badge(&a.text));
        }
        self.update.as_ref().map(FooterNote::Update)
    }

    fn announcing(&self) -> bool {
        matches!(self.footer_note(), Some(FooterNote::Badge(_)))
    }

    /// After each frame: records a badge note the first time it was drawn, and lets it expire.
    fn after_draw(&mut self) {
        let now = Instant::now();
        expire_info(&self.error, &mut self.info, &mut self.note_shown, now);
        let shown = self.announcing();
        let Some(a) = self.announcement.as_mut() else { return };
        if a.on_drawn(shown, now)
            && let Err(e) = crate::badges::mark_announced(&a.badges)
        {
            self.error = Some(format!("couldn't save the announced badges: {e:#}"));
        }
        if a.expired(now) {
            self.announcement = None;
        }
    }

    /// Changes the sort order while keeping the highlighted session selected.
    fn set_sort(&mut self, key: SortKey, reversed: bool) {
        self.selected = self.selected_session().map(|s| s.id.clone());
        self.sort = key;
        self.sort_reversed = reversed;
    }

    /// The selected session's history events that pass the filter, newest first.
    pub fn history<'a>(&self, s: &'a Session) -> Vec<TimelineEntry<'a>> {
        history_of(s, self.history_filter)
    }

    /// Scrolls the detail pane, stopping near the end of the selected event's text.
    fn scroll_detail(&mut self, delta: i32) {
        let lines = self.selected_session().map_or(0, |s| {
            let events = self.history(s);
            events.get(self.history_scroll.min(events.len().saturating_sub(1))).map_or(0, |e| match &e.event.kind {
                EventKind::Prompt(t) | EventKind::Response(t) => t.lines().count(),
                EventKind::Agent { result, .. } => result.as_deref().map_or(0, |r| r.lines().count()) + 6,
                EventKind::Question { question, answer } => question.lines().count() + answer.as_deref().map_or(1, |a| a.lines().count()) + 3,
                EventKind::Message { text, .. } => text.lines().count() + 2,
                EventKind::Skill(_) => 0,
            })
        });
        self.detail_scroll = (self.detail_scroll as i32 + delta).clamp(0, lines as i32) as u16;
    }

    /// Whether `J`/`K` scroll the selected team's Roles box: always when the team has no run, and
    /// so no history, else after `tab`.
    pub fn scrolls_roles(&self) -> bool {
        self.selected_session().and_then(|s| s.team()).is_some_and(|t| t.lead.is_none() || self.roles_focus)
    }

    /// Scrolls a team's Roles box, stopping at its last line.
    fn scroll_roles(&mut self, delta: i32) {
        let lines = self.selected_session().and_then(|s| s.team()).map_or(0, |t| t.roles.len().max(1) + t.queued.len().max(1) + t.blocked.len().max(1));
        self.roles_scroll = (self.roles_scroll as i32 + delta).clamp(0, lines.saturating_sub(1) as i32) as u16;
    }

    fn scroll(&mut self, delta: isize) {
        let len = self.selected_session().map_or(0, |s| self.history(s).len());
        let max = len.saturating_sub(1) as isize;
        self.history_scroll = (self.history_scroll as isize + delta).clamp(0, max) as usize;
        self.detail_scroll = 0;
    }

    /// Takes a finished run of the hidden prompt writer and says so in the footer. The status row
    /// keeps showing it until `n` opens the writer.
    fn tick_hidden_prompt(&mut self) {
        match tick_hidden_prompt(&mut self.prompt_hidden) {
            Some(Ok(note)) => self.info = Some(note),
            Some(Err(note)) => self.error = Some(note),
            None => {}
        }
    }

    /// Takes a finished run of the hidden share and says so in the footer. The status row keeps
    /// showing it until `p` opens the share.
    fn tick_hidden_share(&mut self) {
        match tick_hidden_share(&mut self.share_hidden) {
            Some(Ok(note)) => self.info = Some(note),
            Some(Err(note)) => self.error = Some(note),
            None => {}
        }
    }

    /// Whether `q` waits for a second press: a hidden prompt writer or share holds a draft that
    /// isn't saved or posted, and `armed` says `q` was not just pressed. Otherwise it stops the
    /// hidden runs, as `esc` would, so the dashboard can quit.
    fn quit_held(&mut self, armed: bool) -> bool {
        if let Some(note) = unsaved_note(self.prompt_hidden.as_ref(), self.share_hidden.as_ref()).filter(|_| !armed) {
            self.quit_armed = true;
            self.error = Some(note);
            return true;
        }
        if let Some(view) = self.prompt_hidden.as_mut() {
            view.stop(Duration::from_secs(2));
        }
        if let Some(view) = self.share_hidden.as_mut() {
            view.stop(Duration::from_secs(2));
        }
        false
    }

    fn refresh(&mut self) {
        if let Some(stats) = self.usage.tick() {
            self.after_sync(stats);
        }
        // A turn that a thread finished: the model step, or a confirmation with Touch ID.
        while let Ok(turn) = self.turn_rx.try_recv() {
            self.take_turn(turn);
        }
        if let Some(view) = self.prompt_view.as_mut() {
            view.tick();
        }
        self.tick_hidden_prompt();
        self.tick_hidden_share();
        // A hidden share syncs too, so its badges are taken the same way.
        let prepared = self.share.as_mut().and_then(|share| {
            share.tick();
            share.take_prepared()
        });
        let prepared = prepared.or_else(|| self.share_hidden.as_mut().and_then(ShareView::take_prepared));
        // The share synced on its own thread, so the dashboard's next sync finds nothing new: take its
        // rows and any badge level they raised here.
        if let Some(b) = prepared {
            self.usage.reload();
            self.announce(b);
        }
        if let Some(clean) = self.clean.as_mut() {
            clean.tick();
        }
        if let Some(build) = self.build.as_mut() {
            build.tick();
            match build.docked_result.take() {
                Some(Ok(text)) => self.info = Some(format!("{text} ")),
                Some(Err(e)) => self.error = Some(format!("{e} ")),
                None => {}
            }
            if build.loaded
                && let Some(task) = self.build_select.take()
            {
                build.show_waiting(task);
            }
        }
        if let Some(found) = self.workers.as_mut().and_then(workers::Watch::poll) {
            workers::apply(&mut self.sessions, &found, crate::now());
            self.workers_found = Some(found);
        }
        if let Some(Ok(result)) = self.stop_rx.as_ref().map(|rx| rx.try_recv()) {
            self.stop_rx = None;
            match result {
                Ok(text) => self.info = Some(text),
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(settings) = self.settings.as_mut() {
            settings.tick();
            self.alerts_on = settings.snap.alerts;
            self.mouse_wheel = settings.snap.mouse_wheel;
        }
        if let Some(watch) = self.build_watch.as_mut() {
            watch.poll();
        }
        let waiting = crate::control::notes::waiting(self.sessions.values());
        if let Some(note) = self.notes.as_mut().and_then(|w| w.poll(&waiting, crate::now())) {
            self.show_note(&note);
        }
        if let Some(Ok(bytes)) = self.clean_hint_rx.as_ref().map(|rx| rx.try_recv()) {
            self.clean_hint_rx = None;
            if self.info.is_none() && self.error.is_none() {
                self.info = Some(format!("{} can be freed · type /disk ", crate::clean::fmt_bytes(bytes)));
            }
        }
        if let Ok(notice) = self.update_rx.try_recv() {
            self.update = Some(notice);
        }
        for ev in self.log.read_new() {
            events::apply(&mut self.sessions, &ev);
        }
        if self.last_slow_refresh.elapsed() >= Duration::from_secs(1) {
            self.last_slow_refresh = Instant::now();
            self.check_processes();
            let pids = crate::model::awaiting_bash_approval(&self.sessions);
            if !pids.is_empty() {
                let shells = tool_shells(&mut self.sys, &pids);
                crate::model::mark_approved(&mut self.sessions, |pid| shells.get(&pid).cloned().unwrap_or_default(), crate::now());
            }
            self.refresh_transcripts();
            self.refresh_snapshots();
            self.counter.reload_if_due();
            self.sample_system();
            self.refresh_pin();
            if self.view == View::Board {
                self.refresh_board();
            }
            if self.view == View::History {
                self.refresh_project_set();
            }
        }
        // Every refresh, so a Stop that leaves a background shell never shows as idle.
        crate::model::reconcile_all(&mut self.sessions, crate::now());
        if let Some(found) = &self.workers_found {
            self.teams = workers::teams(&self.sessions, found);
        }
        // A worker's questions reach the founder through jazari's own notices (Telegram, the B count).
        let alerts = self.alerts.observe(self.sessions.values().filter(|s| s.worker().is_none()));
        if self.alerts_on {
            alerts.fire();
        }
    }

    fn on_compose_key(&mut self, key: KeyEvent) {
        let Some(c) = self.compose.as_mut() else { return };
        match c.on_key(key) {
            ComposeKey::Stay => {}
            ComposeKey::Close => self.compose = None,
            ComposeKey::Send => {
                let c = self.compose.take().unwrap();
                match crate::channel::tell_and_wake_with(&c.session, &c.text, &c.images) {
                    Ok(true) => self.info = Some(format!("queued for {}, and sent a wake-up to the idle session ", c.name)),
                    Ok(false) => self.info = Some(format!("queued for {}: Claude reads it at the next tool call or when the turn ends ", c.name)),
                    Err(e) => self.error = Some(format!("couldn't queue the message: {e:#} ")),
                }
            }
        }
    }

    /// Says so when a session took a message from this dashboard but couldn't check that the
    /// dashboard is the user's, so the message reached it marked as not confirmed.
    fn poll_unconfirmed(&mut self) {
        if let Some(id) = crate::channel::unconfirmed_deliveries().pop() {
            let name = self.sessions.get(&id).map_or_else(|| id.chars().take(8).collect(), |s| s.project());
            self.error = Some(format!("{name} got the message, but marked as not confirmed: its hook couldn't check this dashboard's process "));
        }
    }

    /// Takes in new prompts, and closes the answer box when its prompt was answered at the
    /// terminal or timed out.
    fn poll_answers(&mut self) {
        let Some(server) = self.answers.as_mut() else { return };
        server.poll(crate::now());
        if !server.intact() {
            self.error = Some("another process replaced jazari's answer socket: prompts no longer reach this dashboard; restart it ".into());
            self.answers = None;
            self.answer_view = None;
            return;
        }
        // A worker's question comes from jazari's store, not from a session's hook.
        if let Some(v) = &self.answer_view
            && v.task.is_none()
            && !server.waiting(&v.session).contains(&&v.req)
        {
            self.info = Some(format!("{}'s prompt was answered at the terminal or has closed ", v.name));
            self.answer_view = None;
        }
    }

    /// Opens the answer box for the selected session's waiting prompt.
    fn open_answer(&mut self) {
        let Some(s) = self.selected_session() else { return };
        let Some(answers) = self.answers.as_ref() else {
            self.info = Some("another jazari dashboard answers prompts, or this system can't (macOS and Linux only) ".into());
            return;
        };
        let waiting = answers.waiting(&s.id);
        match waiting.first() {
            Some(req) => {
                let view = crate::answer_view::AnswerView::open(&s.id, s.project(), (*req).clone(), waiting.len(), crate::presence::available());
                self.answer_view = Some(view);
            }
            None if !crate::answer::enabled() => self.info = Some("answering from the dashboard is off: turn it on with `jazari watch answering on` ".into()),
            None if !crate::install::answer_hook_present() => {
                self.error = Some("answering needs jazari's PermissionRequest hook: run `jazari watch answering on` in a terminal ".into());
            }
            None => {
                self.info = Some(format!("{} has no prompt waiting for jazari. A prompt that opened before answering was on can't be answered here ", s.project()));
            }
        }
    }

    fn on_answer_key(&mut self, code: KeyCode) {
        let Some(v) = self.answer_view.as_mut() else { return };
        match v.on_key(code) {
            crate::answer_view::Key::Stay => {}
            crate::answer_view::Key::Close => {
                self.answer_dismissed = self.answer_view.take().map(|v| (v.session, v.req.opened));
            }
            crate::answer_view::Key::Send(answer) => {
                let v = self.answer_view.take().unwrap();
                if let Some(task) = v.task {
                    // The store still lists the task until its next reading: the box stays closed.
                    self.answer_dismissed = Some((v.session, v.req.opened));
                    return self.send_task_answer(task, answer);
                }
                let confirm = !matches!(answer, crate::answer::Answer::Deny);
                match self.answers.as_mut().map(|a| a.answer(&v.req, answer)) {
                    Some(Ok(())) if confirm => self.info = Some(format!("sent to {}: confirm it with Touch ID or your password ", v.name)),
                    Some(Ok(())) => self.info = Some(format!("denied {}'s prompt ", v.name)),
                    Some(Err(e)) => self.error = Some(format!("couldn't answer: {e:#} ")),
                    None => {}
                }
            }
        }
    }

    /// Sends the answer of a worker's docked box through the Build view, which asks for the
    /// presence check where it applies. Its result shows in the status line.
    fn send_task_answer(&mut self, task: i64, answer: crate::answer::Answer) {
        let Some(action) = crate::answer_view::task_action(task, answer) else { return };
        let Some(build) = self.build.as_mut() else {
            self.error = Some(format!("couldn't answer task #{task}: jazari's store isn't open "));
            return;
        };
        let touch_id = action.needs_presence() && build.checks;
        if build.answer_docked(action) {
            self.info = Some(if touch_id { format!("task #{task}: confirm it with Touch ID or your password ") } else { format!("sending the answer to task #{task}… ") });
        }
    }

    /// Text pasted while composing goes into the message, on one line. A pasted path to an image
    /// file attaches the image.
    pub fn on_compose_paste(&mut self, text: &str) -> bool {
        let Some(c) = self.compose.as_mut() else { return false };
        c.paste(text);
        true
    }

    fn apply_control(&mut self, c: &Control) {
        if let Some(w) = c.worker.clone() {
            // The run can change while the confirmation is open, so the checks of `x` run again.
            let Some(s) = self.sessions.get(&c.session) else {
                self.error = Some(format!("couldn't stop {}: the session is gone ", c.name));
                return;
            };
            if let Some(why) = workers::stop_refusal(s, self.stop_rx.is_some()) {
                self.info = Some(why);
                return;
            }
            // `docker restart` takes a few seconds, so it runs on a thread.
            let (tx, rx) = std::sync::mpsc::channel();
            let (session, name, log) = (c.session.clone(), c.name.clone(), s.transcript_path.clone().unwrap_or_default());
            std::thread::spawn(move || {
                let result = workers::stop(&workers::logs_dir(), &w, &session, &log, &workers::docker_restart, workers::STOP_WAIT)
                    .map(|()| format!("stopped {name}: task #{} now waits for your reply in B ", w.task))
                    .map_err(|e| format!("couldn't stop {name}: {e:#} "));
                let _ = tx.send(result);
            });
            self.stop_rx = Some(rx);
            self.info = Some(format!("stopping {}… ", c.name));
            return;
        }
        if c.interrupt {
            let sent = self.sessions.get(&c.session).map(crate::channel::interrupt);
            match sent {
                Some(Ok(())) => self.info = Some(format!("interrupted {} ", c.name)),
                Some(Err(e)) => self.error = Some(format!("couldn't interrupt {}: {e:#} ", c.name)),
                None => self.error = Some(format!("couldn't interrupt {}: the session is gone ", c.name)),
            }
        } else {
            match crate::channel::request_stop(&c.session) {
                Ok(()) => self.info = Some(format!("{} stops before its next tool call ", c.name)),
                Err(e) => self.error = Some(format!("couldn't request the stop: {e:#} ")),
            }
        }
    }

    /// Statfs, memory counters, CPU ticks and one Finder free-space call (about 5 ms): cheap enough
    /// to stay on this thread.
    fn sample_system(&mut self) {
        let cwds = self.sessions.values().filter(|s| s.status != Status::Ended).map(|s| s.cwd.clone());
        let paths = crate::system::watched_paths(cwds);
        let t = crate::disk::Config::load().thresholds;
        self.system = Some(self.sampler.sample(paths.iter().map(PathBuf::as_path), &t));
    }

    /// Marks sessions whose Claude Code process is gone (crash, closed terminal) as ended.
    fn check_processes(&mut self) {
        mark_exited(&mut self.sessions, &mut self.sys);
    }

    fn refresh_snapshots(&mut self) {
        if self.account.poll(crate::now()) {
            self.info = Some("the Claude account changed: usage limits show again with its next report ".into());
        }
        load_snapshots_for(&mut self.sessions, &self.account.filter);
    }

    fn refresh_transcripts(&mut self) {
        let ids: Vec<String> = self.shown().map(|s| s.id.clone()).collect();
        for id in ids {
            let Some(session) = self.sessions.get_mut(&id) else { continue };
            let Some(path) = session.transcript_path.clone() else { continue };

            // Keyed like the indexer: the transcript's file name and the agent id.
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            // A worker's run log is not in the usage index, so its tokens stay out of the header's
            // totals too. Otherwise the header and the usage history (`u`) would disagree.
            let live = session.worker().is_none();
            let reader = self.readers.entry(path.clone()).or_insert_with(|| TranscriptReader::new(path.clone()));
            // A shell can end without a line in the transcript: its output file then says so.
            if reader.poll() | reader.drop_ended_shells() {
                if live {
                    self.counter.set_live(&stem, crate::model::MAIN_AGENT, reader);
                }
                session.stats = reader.stats();
                if session.model.is_none() {
                    session.model = session.stats.model.clone();
                }
            }

            let dir = transcript::subagent_dir(&path);
            for (agent_id, file) in transcript::subagent_files(&dir) {
                let agent = session.subagents.entry(agent_id.clone()).or_insert_with(Subagent::default);
                if !agent.meta_loaded
                    && let Some(meta) = transcript::subagent_meta(&dir, &agent_id) {
                        agent.meta_loaded = true;
                        if let Some(t) = meta.agent_type {
                            agent.agent_type = t;
                        }
                        agent.description = meta.description.unwrap_or_default();
                        agent.tool_use_id = meta.tool_use_id;
                    }
                if agent.agent_type.is_empty() {
                    agent.agent_type = "agent".into();
                }
                let reader = self.readers.entry(file.clone()).or_insert_with(|| TranscriptReader::subagent(file));
                if reader.poll() {
                    if live {
                        self.counter.set_live(&stem, &agent_id, reader);
                    }
                    agent.stats = reader.stats();
                }
            }
        }
    }
}

impl App {
    /// Scrolls the wheel as ↓/↑ would, except over a text box or a waiting y/n question, which a
    /// stray scroll shouldn't type into or answer.
    fn on_wheel(&mut self, down: bool) {
        if self.help.open {
            self.help.on_wheel(down);
            return;
        }
        // chat view: the wheel scrolls its transcript, although its input box has the keys.
        if self.view == View::Build && self.build.as_mut().is_some_and(|b| b.on_wheel(down)) {
            return;
        }
        if self.wheel_conversation(down) {
            return;
        }
        let asking = self.compose.is_some()
            || self.control.is_some()
            || self.answer_view.is_some()
            || self.prompt_view.is_some()
            || self.share.as_ref().is_some_and(|s| s.editing())
            || self.rules_picker.as_ref().is_some_and(|p| p.deleting.is_some())
            || (self.view == View::Clean && self.clean.as_ref().is_some_and(|c| c.confirm.is_some()))
            || (self.view == View::Build && self.build.as_ref().is_some_and(|b| b.asking()));
        if !asking {
            let code = if down { KeyCode::Down } else { KeyCode::Up };
            self.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    }

    /// Switches between selecting text with a drag and scrolling with the wheel, saves the choice
    /// with `save`, and says what happened. The run loop applies it to the terminal.
    fn switch_mouse(&mut self, save: impl FnOnce(bool) -> anyhow::Result<()>) {
        let (wheel, result) = mouse_switched(self.mouse_wheel, save);
        self.mouse_wheel = wheel;
        match result {
            Ok(note) => self.info = Some(note.into()),
            Err(e) => self.error = Some(e),
        }
    }

    /// Where the user is, in words, for the Help window's model: the window or view on top.
    fn place(&self) -> &'static str {
        if self.share.is_some() {
            return "the share view (p)";
        }
        if self.prompt_view.is_some() {
            return "the prompt writer (n)";
        }
        if self.rules_picker.is_some() {
            return "the launch command picker (c)";
        }
        if self.reply.is_some() {
            return "a session's last reply (o)";
        }
        match self.view {
            View::List => "the session list, the dashboard's main view",
            View::Session => "a session's screen (enter on a session)",
            View::History => "session details (→ on a session)",
            View::Usage => "the usage history (u)",
            View::Board => "the board (b)",
            View::Clean => "disk cleanup (D)",
            View::Build => "the Build view (B)",
            View::Settings => "the settings view (,)",
        }
    }

    /// Handles one key press. The share view gets keys first, so `q` there cancels the share;
    /// then a window's own box or question, then the input field.
    fn on_key(&mut self, key: KeyEvent) -> Action {
        if let Some(share) = self.share.as_mut() {
            match share.on_key(key) {
                Outcome::Stay => {}
                Outcome::Close => self.share = None,
                Outcome::EditPost(text) => return Action::EditPost(text),
                Outcome::Hide => {
                    hide_share(&mut self.share, &mut self.share_hidden);
                    self.info = Some("Claude keeps drafting your line · p opens it ".into());
                }
            }
            return Action::None;
        }
        if self.prompt_view.is_some() {
            (self.error, self.info, self.note_shown) = (None, None, None);
            return self.on_prompt_key(key);
        }
        if self.rules_picker.is_some() {
            (self.error, self.info, self.note_shown) = (None, None, None);
            self.on_picker_key(key.code);
            return Action::None;
        }
        if self.compose.is_some() {
            self.on_compose_key(key);
            return Action::None;
        }
        // alt+↑↓ and ctrl+b still move between rows while a question is docked.
        let docked = self.view == View::Session || self.answer_view.as_ref().is_some_and(|v| v.task.is_some());
        if self.answer_view.is_some() && docked && self.nav_key(key) {
            return Action::None;
        }
        if self.answer_view.is_some() {
            self.on_answer_key(key.code);
            return Action::None;
        }
        if let Some(c) = self.control.take() {
            if matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                self.apply_control(&c);
            }
            return Action::None;
        }
        if self.nav_key(key) {
            return Action::None;
        }
        if self.reply.is_some() {
            (self.error, self.info, self.note_shown) = (None, None, None);
            self.on_reply_key(key.code);
            return Action::None;
        }
        // A window's own text box or question gets every key while it is open.
        if !self.bar_shown() {
            return self.view_key(key);
        }
        // Esc dismisses a badge note before it does anything else.
        if key.code == KeyCode::Esc && self.announcing() {
            self.announcement = None;
            return Action::None;
        }
        (self.error, self.info, self.note_shown, self.copy_note) = (None, None, None, None);
        // The open conversation scrolls with the arrows, and esc closes it, while the field is empty.
        if self.help.open && self.bar.is_empty() && self.help.on_key(key) {
            return Action::None;
        }
        self.bar.kind = self.slash_kind();
        let k = self.bar.on_key(key);
        let before = self.help.turns.len();
        let action = self.on_bar_key(k);
        self.keep_session_turns(before);
        action
    }

    /// A key for the open window itself: its own keys in window focus, or every key while its own
    /// text box or question is open.
    fn view_key(&mut self, key: KeyEvent) -> Action {
        // `S` starts or stops the supervisor through the gate, which asks first.
        if self.view == View::Build
            && key.code == KeyCode::Char('S')
            && self.build.as_ref().is_some_and(|b| !b.owns_keys())
        {
            let running = self.build.as_ref().is_some_and(|b| b.supervisor_running());
            // A stop from one key asks y/n first; a start asks for Touch ID anyway.
            if running {
                self.key_action("supervisor.stop", crate::request::Args::new(), "stop the supervisor");
            } else {
                self.send_request("start the supervisor");
            }
            return Action::None;
        }
        // The Build view gets every key first, so its input box can take `q` and the other letters.
        if self.view == View::Build
            && let Some(build) = self.build.as_mut()
        {
            if !build.on_key(key) {
                if self.row != crate::sidebar::Row::Build {
                    self.build = None;
                }
                self.back_to_row();
            }
            return Action::None;
        }
        // A form in the settings view gets every key, so a name or a token can hold `q` and `?`.
        if self.view == View::Settings
            && let Some(settings) = self.settings.as_mut().filter(|s| s.popup_open())
        {
            settings.on_key_event(key);
            return Action::None;
        }
        match (self.view, key.code) {
            // Enter opens; it never goes back from a session's runs.
            (View::Usage, KeyCode::Enter) if self.usage.drill.is_some() => {}
            (View::Usage, code) => {
                let code = if code == KeyCode::Char('q') { KeyCode::Esc } else { code };
                if !self.usage.on_key(code) {
                    self.back_to_row();
                }
            }
            (View::Clean, code) => {
                if !self.clean.as_mut().is_some_and(|c| c.on_key(code)) {
                    self.back_to_row();
                }
            }
            (View::Settings, code) => {
                if !self.settings.as_mut().is_some_and(|s| s.on_key(code)) {
                    self.settings = None;
                    self.back_to_row();
                }
            }
            (View::Board, KeyCode::Esc | KeyCode::Char('q' | 'b') | KeyCode::Left | KeyCode::Char('h')) => self.back_to_row(),
            (View::Board, KeyCode::Down | KeyCode::Char('j')) => self.board.scroll(1),
            (View::Board, KeyCode::Up | KeyCode::Char('k')) => self.board.scroll(-1),
            (View::Board, KeyCode::Char('J')) => self.board.scroll(crate::keys::SCROLL_STEP as isize),
            (View::Board, KeyCode::Char('K')) => self.board.scroll(-(crate::keys::SCROLL_STEP as isize)),
            (View::Board, KeyCode::PageDown | KeyCode::Char(' ')) => self.board.scroll(10),
            (View::Board, KeyCode::PageUp) => self.board.scroll(-10),
            (View::Board, KeyCode::Home | KeyCode::Char('g')) => self.board.scroll(isize::MIN / 2),
            (View::Board, KeyCode::End | KeyCode::Char('G')) => self.board.scroll(isize::MAX / 2),
            (View::History, KeyCode::Char('f')) => {
                self.history_filter = self.history_filter.next();
                self.history_scroll = 0;
                self.detail_scroll = 0;
            }
            (View::History, KeyCode::Char('J')) if self.scrolls_roles() => self.scroll_roles(3),
            (View::History, KeyCode::Char('K')) if self.scrolls_roles() => self.scroll_roles(-3),
            (View::History, KeyCode::Char('J')) => self.scroll_detail(3),
            (View::History, KeyCode::Char('K')) => self.scroll_detail(-3),
            (View::History, KeyCode::Tab) if self.selected_session().and_then(|s| s.team()).is_some_and(|t| t.lead.is_some()) => {
                self.roles_focus = !self.roles_focus;
            }
            (View::History, KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left | KeyCode::Char('h')) => self.back_to_row(),
            (View::History, KeyCode::Down | KeyCode::Char('j')) => self.scroll(1),
            (View::History, KeyCode::Up | KeyCode::Char('k')) => self.scroll(-1),
            (View::History, KeyCode::PageDown | KeyCode::Char(' ')) => self.scroll(10),
            (View::History, KeyCode::PageUp) => self.scroll(-10),
            (View::History, KeyCode::Home | KeyCode::Char('g')) => self.scroll(isize::MIN / 2),
            (View::History, KeyCode::End | KeyCode::Char('G')) => self.scroll(isize::MAX / 2),
            _ => {}
        }
        Action::None
    }
}

/// Hides the open prompt writer while Claude works; its run goes on.
fn hide_prompt(open: &mut Option<crate::prompt_view::PromptView>, hidden: &mut Option<crate::prompt_view::PromptView>) {
    if let Some(view) = open.take() {
        *hidden = Some(view);
    }
}

/// Opens the hidden prompt writer again, in whatever state it is in, and returns its noun. Nothing
/// happens when none is hidden.
fn reopen_prompt(open: &mut Option<crate::prompt_view::PromptView>, hidden: &mut Option<crate::prompt_view::PromptView>) -> Option<&'static str> {
    let view = hidden.take()?;
    let noun = view.kind().noun();
    *open = Some(view);
    Some(noun)
}

/// Ticks a hidden share that is still drafting. When its run has just finished, returns the footer
/// note: `Ok` for a line that is ready, `Err` for a failure.
fn tick_hidden_share(hidden: &mut Option<ShareView>) -> Option<Result<String, String>> {
    use crate::share_view::Background;
    let view = hidden.as_mut().filter(|v| v.drafting())?;
    view.tick();
    match view.background() {
        Background::Running { .. } => None,
        Background::Ready => Some(Ok("your share line is ready · p opens it ".into())),
        Background::Failed => Some(Err("Claude couldn't draft the share line · p shows why".into())),
    }
}

/// Hides the open share while Claude drafts; its run goes on.
fn hide_share(open: &mut Option<ShareView>, hidden: &mut Option<ShareView>) {
    if let Some(view) = open.take() {
        *hidden = Some(view);
    }
}

/// Opens the hidden share again, in whatever state it is in. False when none is hidden.
fn reopen_share(open: &mut Option<ShareView>, hidden: &mut Option<ShareView>) -> bool {
    let Some(view) = hidden.take() else { return false };
    *open = Some(view);
    true
}

/// What `q` says before it quits while a hidden prompt writer's draft or a hidden share's line is
/// ready and not saved or posted. None when nothing waits.
fn unsaved_note(prompt: Option<&crate::prompt_view::PromptView>, share: Option<&ShareView>) -> Option<String> {
    let prompt = prompt.filter(|v| v.background() == crate::prompt_view::Background::Ready).map(|v| v.kind().noun());
    let share = share.is_some_and(|v| v.background() == crate::share_view::Background::Ready);
    Some(match (prompt, share) {
        (Some(noun), true) => format!("the {noun} draft and the share line aren't saved: n and p open them, q again quits"),
        (Some(noun), false) => format!("the {noun} draft isn't saved: n opens it, q again quits"),
        (None, true) => "the share line isn't posted: p opens it, q again quits".into(),
        (None, false) => return None,
    })
}

/// Ticks a hidden prompt writer that is still running. When its run has just finished, returns
/// the footer note: `Ok` for a draft that is ready, `Err` for a failure.
fn tick_hidden_prompt(hidden: &mut Option<crate::prompt_view::PromptView>) -> Option<Result<String, String>> {
    use crate::prompt_view::Background;
    let view = hidden.as_mut().filter(|v| v.generating())?;
    view.tick();
    let noun = view.kind().noun();
    match view.background() {
        Background::Running { .. } => None,
        Background::Ready => Some(Ok(format!("the {noun} draft is ready · n opens it "))),
        Background::Failed => Some(Err(format!("Claude couldn't write the {noun} · n shows why"))),
    }
}

/// A session's history events that pass `filter`, newest first, so the details view opens on the
/// newest one at the top.
fn history_of(s: &Session, filter: HistoryFilter) -> Vec<TimelineEntry<'_>> {
    let mut list = s.timeline();
    list.retain(|e| filter.matches(&e.event.kind));
    list.reverse();
    list
}

type Tui = ratatui::Terminal<crate::term::Aligned<ratatui::backend::CrosstermBackend<std::io::Stdout>>>;

/// ratatui's terminal setup (raw mode, alternate screen, panic hook), drawing through
/// `term::Aligned` so complex-script text can't shift a row's columns. With `wheel`, mouse capture
/// sends the wheel to jazari; without it, the terminal selects text with a drag and most terminals
/// turn the wheel into ↑/↓ keys on the alternate screen.
fn init_terminal(wheel: bool) -> std::io::Result<Tui> {
    drop(ratatui::init());
    static RELEASE_MOUSE_ON_PANIC: std::sync::Once = std::sync::Once::new();
    RELEASE_MOUSE_ON_PANIC.call_once(|| {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
            hook(info);
        }));
    });
    if wheel {
        let _ = execute!(std::io::stdout(), EnableMouseCapture);
    }
    ratatui::Terminal::new(crate::term::Aligned::new(ratatui::backend::CrosstermBackend::new(std::io::stdout())))
}

/// The ANSI escape codes that undo `init_terminal` and the bracketed paste that `run` turns on:
/// mouse capture off, bracketed paste off, back to the main screen, cursor shown. Raw mode is a
/// terminal setting, not an escape code, so the caller turns it off. These are the plain codes on
/// every platform; `restore_terminal` sends the same commands through crossterm, which uses the
/// console API instead on a Windows console that doesn't take ANSI.
#[cfg_attr(not(unix), allow(dead_code))]
fn restore_codes() -> String {
    use ratatui::crossterm::{Command, cursor::Show, terminal::LeaveAlternateScreen};
    let mut codes = String::new();
    let _ = DisableMouseCapture.write_ansi(&mut codes);
    let _ = DisableBracketedPaste.write_ansi(&mut codes);
    let _ = LeaveAlternateScreen.write_ansi(&mut codes);
    let _ = Show.write_ansi(&mut codes);
    codes.push_str(&crate::attention::restore(crate::attention::in_tmux()));
    codes
}

/// The mouse mode after `M` and the status line for it. The mode changes even when `save` fails,
/// so the key always does what it says now.
fn mouse_switched(wheel: bool, save: impl FnOnce(bool) -> anyhow::Result<()>) -> (bool, Result<&'static str, String>) {
    let wheel = !wheel;
    let note = if wheel { "mouse: the wheel scrolls, a drag no longer selects text (M to select text) " } else { "mouse: select text with a drag (M for wheel scrolling) " };
    (wheel, save(wheel).map(|()| note).map_err(|e| format!("couldn't save mouse setting: {e}")))
}

/// Brings the terminal's mouse capture in line with `want`, calling `switch` only on a change.
/// `on` is what the terminal has now. A failed switch leaves `on` as it was, so the next call tries
/// again.
fn sync_mouse(on: &mut bool, want: bool, switch: impl FnOnce(bool) -> std::io::Result<()>) {
    if *on == want {
        return;
    }
    if switch(want).is_ok() {
        *on = want;
    }
}

/// Turns the terminal's mouse capture on or off. crossterm writes escape codes, or on an old
/// Windows console calls the console API.
fn set_mouse_capture(want: bool) -> std::io::Result<()> {
    let mut out = std::io::stdout();
    if want { execute!(out, EnableMouseCapture) } else { execute!(out, DisableMouseCapture) }
}

/// Undoes `init_terminal`.
fn restore_terminal() {
    use ratatui::crossterm::{cursor::Show, terminal::LeaveAlternateScreen};
    let _ = ratatui::crossterm::terminal::disable_raw_mode();
    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen, Show);
    write_codes(&crate::attention::restore(crate::attention::in_tmux()));
}

/// Writes escape codes straight to the terminal, between two frames.
fn write_codes(codes: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(codes.as_bytes());
    let _ = out.flush();
}

/// Restores the terminal when the dashboard is stopped by SIGTERM, SIGHUP (its tab was closed),
/// SIGINT or SIGQUIT, then exits with 128 + the signal number. Without this, the terminal stays in
/// raw mode with mouse capture on, and every mouse move is typed into the shell.
///
/// The handler only calls `write`, `tcsetattr` and `_exit`, which are safe in a signal handler.
/// So the escape codes and the terminal settings from before raw mode are prepared here.
#[cfg(unix)]
mod on_signal {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI32, Ordering};

    static CODES: OnceLock<Vec<u8>> = OnceLock::new();
    static SETTINGS: OnceLock<libc::termios> = OnceLock::new();
    static TTY: AtomicI32 = AtomicI32::new(-1);

    /// Call before raw mode is turned on, so the saved settings are the user's own.
    pub fn install() {
        let _ = CODES.set(super::restore_codes().into_bytes());
        // The same terminal that crossterm puts in raw mode: stdin, or /dev/tty when stdin isn't one.
        let fd = unsafe {
            if libc::isatty(libc::STDIN_FILENO) == 1 { libc::STDIN_FILENO } else { libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) }
        };
        if fd >= 0 {
            let mut t: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(fd, &mut t) } == 0 && SETTINGS.set(t).is_ok() {
                TTY.store(fd, Ordering::SeqCst);
            } else if fd != libc::STDIN_FILENO {
                // A second call, or /dev/tty has no settings: the handler doesn't use this fd.
                unsafe { libc::close(fd) };
            }
        }
        let handler = handle as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT] {
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
    }

    extern "C" fn handle(sig: libc::c_int) {
        unsafe {
            let fd = TTY.load(Ordering::SeqCst);
            if fd >= 0 && let Some(t) = SETTINGS.get() {
                libc::tcsetattr(fd, libc::TCSANOW, t);
            }
            if let Some(codes) = CODES.get() {
                libc::write(libc::STDOUT_FILENO, codes.as_ptr().cast(), codes.len());
            }
            libc::_exit(128 + sig);
        }
    }
}

/// Windows has no such signals. Closing the console window ends the console, and with it the
/// console modes that jazari changed.
#[cfg(not(unix))]
mod on_signal {
    pub fn install() {}
}

/// Hands the terminal to the user's editor for `text`, then takes it back: a fresh terminal and what
/// was saved.
fn edit_suspended(text: &str, kind: &str, ext: &str, wheel: bool) -> std::io::Result<(Tui, Result<String, String>)> {
    restore_terminal();
    let edited = crate::share_view::edit_in_editor(text, kind, ext);
    let terminal = init_terminal(wheel)?;
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    Ok((terminal, edited))
}

pub fn run() -> anyhow::Result<()> {
    let mut app = App::new();
    app.requests_online = true;
    app.answers = crate::answer::server::start();
    app.build_watch = Some(crate::build_view::Watch::start());
    app.notes = Some(crate::control::notes::Watch::start());
    app.workers = Some(workers::Watch::start());
    app.attention = crate::settings::attention();
    app.refresh();
    on_signal::install();
    let mut terminal = init_terminal(app.mouse_wheel)?;
    // What the terminal has now; `sync_mouse` follows `app.mouse_wheel` from it.
    let mut mouse_on = app.mouse_wheel;
    app.cell_aspect = crate::ui::cell_aspect(terminal.backend_mut().window_size().ok());
    // Bracketed paste, so a pasted newline while editing the share line doesn't confirm it.
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    // The window title from before, so that quitting brings it back.
    write_codes(crate::attention::save_title());
    let result = (|| -> anyhow::Result<()> {
        loop {
            sync_mouse(&mut mouse_on, app.mouse_wheel, set_mouse_capture);
            terminal.draw(|f| crate::ui::draw(f, &app))?;
            app.after_draw();
            app.update_signals(&mut |codes| write_codes(codes));
            if event::poll(Duration::from_millis(250))? {
                match event::read()? {
                    Event::Paste(text) => {
                        if app.bar_shown() {
                            app.bar.paste(&text);
                        } else if app.on_compose_paste(&text) {
                        } else if let Some(share) = app.share.as_mut() {
                            share.on_paste(&text);
                        } else if let Some(view) = app.prompt_view.as_mut() {
                            view.on_paste(&text);
                        } else if app.view == View::Build
                            && let Some(build) = app.build.as_mut()
                        {
                            build.on_paste(&text);
                        } else if app.view == View::Settings
                            && let Some(settings) = app.settings.as_mut()
                        {
                            settings.on_paste(&text);
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => match app.on_key(key) {
                        Action::None => {}
                        Action::Quit => return Ok(()),
                        Action::EditPost(text) => {
                            let edited;
                            (terminal, edited) = edit_suspended(&text, "post", ".txt", app.mouse_wheel)?;
                            mouse_on = app.mouse_wheel;
                            app.signals.reset();
                            if let Some(share) = app.share.as_mut() {
                                share.edited_post(edited);
                            }
                        }
                        Action::EditPrompt(text) => {
                            let edited;
                            (terminal, edited) = edit_suspended(&text, "prompt", ".md", app.mouse_wheel)?;
                            mouse_on = app.mouse_wheel;
                            app.signals.reset();
                            if let Some(view) = app.prompt_view.as_mut() {
                                view.edited(edited);
                            }
                        }
                    },
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::ScrollDown => app.on_wheel(true),
                        MouseEventKind::ScrollUp => app.on_wheel(false),
                        MouseEventKind::Down(event::MouseButton::Left) => app.on_click(mouse.column, mouse.row),
                        _ => {}
                    },
                    Event::Resize(..) => app.cell_aspect = crate::ui::cell_aspect(terminal.backend_mut().window_size().ok()),
                    _ => {}
                }
            }
            app.tick = app.tick.wrapping_add(1);
            app.poll_answers();
            app.dock_answer();
            app.poll_unconfirmed();
            if let Some(c) = app.compose.as_mut() {
                c.poll();
            }
            app.bar.poll();
            app.refresh();
        }
    })();
    restore_terminal();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

/// The session `delta` rows away from `current` in `visible`, stopping at either end. Group headers
/// are not in `visible`, so moving never lands on one. A `current` that is not shown counts as the
/// first session, as [`App::selected_session`] does.
fn step_selection(visible: &[&Session], current: Option<&str>, delta: isize) -> Option<String> {
    let last = visible.len().checked_sub(1)? as isize;
    let cur = current.and_then(|id| visible.iter().position(|s| s.id == id)).unwrap_or(0) as isize;
    Some(visible[cur.saturating_add(delta).clamp(0, last) as usize].id.clone())
}

    #[test]
    fn a_test_app_reads_nothing_from_the_data_folder() {
        let home = std::env::temp_dir().join(format!("jazari-guard-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let event = r#"{"session_id":"real-one","hook_event_name":"SessionStart","ts":1.0,"cwd":"/x/real"}"#;
        for log in ["events.1.jsonl", "events.jsonl"] {
            std::fs::write(home.join(log), format!("{event}\n")).unwrap();
        }
        let mut test = App::for_tests_in(&home);
        assert!(test.sessions.is_empty() && !test.hooks_installed && test.update.is_none(), "App::for_tests reads no session, settings or update state");
        assert!(test.log.read_new().is_empty(), "the test app's event log is not the data folder's");
        std::fs::remove_dir_all(&home).ok();
    }

    /// A session in folder `/x/<project>`; a `role` makes it a jazari worker of that product.
    fn listed_session(id: &str, project: &str, status: Status, started: f64, role: Option<&str>) -> Session {
        let mut s = Session::new(id, started);
        s.cwd = format!("/x/{project}");
        s.status = status;
        if let Some(role) = role {
            s.origin = crate::model::Origin::Worker(crate::model::Worker { product: project.into(), task: 1, role: role.into(), title: id.into() });
        }
        s
    }

    fn report(dir: &std::path::Path, id: &str, ts: f64, five: f64, account: Option<&str>) {
        let v = serde_json::json!({
            "ts": ts,
            "model": {"id": "claude-opus-5-5"},
            "context_window": {"context_window_size": 200000, "used_percentage": 10},
            "rate_limits": {"five_hour": {"used_percentage": five, "resets_at": 5000.0}},
            "account": account,
        });
        std::fs::write(dir.join(format!("{id}.json")), v.to_string()).unwrap();
    }

    #[test]
    fn a_switch_of_account_drops_the_old_accounts_limits_without_a_restart() {
        let dir = std::env::temp_dir().join(format!("jazari-app-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join(".claude.json");
        let login = |account: &str| std::fs::write(&config, serde_json::json!({"oauthAccount": {"accountUuid": account, "organizationUuid": "o"}}).to_string()).unwrap();
        let mut sessions: HashMap<String, Session> = ["a", "b", "ended"].into_iter().map(|id| (id.to_string(), Session::new(id, 0.0))).collect();
        sessions.get_mut("ended").unwrap().status = Status::Ended;
        let used = |s: &HashMap<String, Session>| latest_rate_limits(s).and_then(|(five, _)| five).map(|w| w.used_pct);

        login("old");
        let mut watcher = crate::account::Watcher::new(config.clone());
        report(&dir, "a", 100.0, 80.0, Some("old/o"));
        report(&dir, "ended", 90.0, 70.0, Some("old/o"));
        load_snapshots_in(&mut sessions, &dir, &watcher.filter);
        assert_eq!(used(&sessions), Some(80.0));

        // /login switches the account. Session "b" has not answered since, so it reports no limits.
        login("new-account");
        assert!(watcher.poll(200.0));
        std::fs::write(dir.join("b.json"), serde_json::json!({"ts": 210.0, "model": {"id": "m"}, "account": "new-account/o"}).to_string()).unwrap();
        load_snapshots_in(&mut sessions, &dir, &watcher.filter);
        assert_eq!(used(&sessions), None, "the old account's 80% and 70% no longer show");
        assert!(sessions["a"].snapshot.as_ref().is_some_and(|s| s.window.is_some()), "the context figures stay");

        // The new account's first report brings its own figures.
        report(&dir, "b", 220.0, 5.0, Some("new-account/o"));
        load_snapshots_in(&mut sessions, &dir, &watcher.filter);
        assert_eq!(used(&sessions), Some(5.0));

        // Back on the first account, its reports count again.
        login("old");
        assert!(watcher.poll(300.0));
        load_snapshots_in(&mut sessions, &dir, &watcher.filter);
        assert_eq!(used(&sessions), Some(80.0));
    }

    /// `sessions` sorted by `key` and put in group order, as the session list shows them.
    fn in_list_order(sessions: &[Session], key: SortKey) -> Vec<&Session> {
        let mut list: Vec<&Session> = sessions.iter().collect();
        crate::model::sort_sessions(&mut list, key, false, None);
        crate::model::group_sessions(&mut list);
        list
    }

    #[test]
    fn selection_moves_over_group_headers_and_stays_on_its_session() {
        let mut sessions = vec![
            listed_session("mine-idle", "alpha", Status::Idle, 1.0, None),
            listed_session("w-active", "shop", Status::Active, 2.0, Some("tester")),
            listed_session("mine-active", "beta", Status::Active, 3.0, None),
            listed_session("w-idle", "shop", Status::Idle, 4.0, Some("tester")),
        ];
        let list = in_list_order(&sessions, SortKey::Status);
        let step = |current: Option<&str>, delta| step_selection(&list, current, delta);
        // The last of the user's sessions steps down to jazari's first, past its header.
        assert_eq!(step(Some("mine-idle"), 1).as_deref(), Some("w-active"));
        assert_eq!(step(Some("w-active"), -1).as_deref(), Some("mine-idle"));
        assert_eq!(step(Some("w-idle"), 1).as_deref(), Some("w-idle"), "the end holds");
        assert_eq!(step(Some("mine-active"), isize::MIN / 2).as_deref(), Some("mine-active"));
        assert_eq!(step(Some("mine-active"), isize::MAX / 2).as_deref(), Some("w-idle"));
        assert_eq!(step(Some("gone"), 1).as_deref(), Some("mine-idle"), "a session no longer shown counts as the first");
        assert_eq!(step_selection(&[], Some("mine-idle"), 1), None);

        // The selection is a session id, so a re-sort moves the row but not the session.
        let by_project = in_list_order(&sessions, SortKey::Project);
        assert_eq!(by_project.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["mine-idle", "mine-active", "w-active", "w-idle"]);
        assert_eq!(step_selection(&by_project, Some("w-active"), 0).as_deref(), Some("w-active"));
        assert_eq!(step_selection(&by_project, Some("mine-active"), 1).as_deref(), Some("w-active"));

        // When the selected session leaves the list, moving starts from the top again.
        sessions.retain(|s| s.id != "w-active");
        let after = in_list_order(&sessions, SortKey::Status);
        assert_eq!(step_selection(&after, Some("w-active"), 0).as_deref(), Some("mine-active"));
    }

    /// A prompt writer whose Claude run waits until `release` is set or the run is cancelled.
    fn writer(release: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> crate::prompt_view::PromptView {
        use std::sync::Arc;
        use std::sync::atomic::Ordering;
        let r = release.clone();
        let env = crate::prompt_view::Env {
            generate: Arc::new(move |_, cancel| {
                while !r.load(Ordering::SeqCst) {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("cancelled".into());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(crate::prompt_gen::Draft { key: "short".into(), title: "Short".into(), body: "# Short\n\nShort.\n".into(), ..Default::default() })
            }),
            save: Arc::new(|k, _, _, _| Ok(PathBuf::from(k))),
            library: Arc::new(Vec::new),
            files: Arc::new(|_| Vec::new()),
            model: "fable".into(),
            kind: crate::rules::Kind::Prompt,
        };
        let mut view = crate::prompt_view::PromptView::new(env);
        for c in "idea".chars() {
            view.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        view.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        view
    }

    #[test]
    fn a_hidden_prompt_writer_runs_on_and_opens_again_ready() {
        use crate::prompt_view::{Background, Outcome as Prompt};
        use std::sync::atomic::{AtomicBool, Ordering};
        let release = std::sync::Arc::new(AtomicBool::new(false));
        let (mut open, mut hidden) = (Some(writer(&release)), None);
        assert_eq!(open.as_mut().unwrap().on_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)), Prompt::Hide);
        hide_prompt(&mut open, &mut hidden);
        assert!(open.is_none() && hidden.as_ref().is_some_and(|v| v.generating()), "hidden, still running");
        assert_eq!(tick_hidden_prompt(&mut hidden), None, "no note while it runs");

        release.store(true, Ordering::SeqCst);
        let start = Instant::now();
        let note = loop {
            if let Some(note) = tick_hidden_prompt(&mut hidden) {
                break note;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "the hidden run never finished");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(note, Ok("the prompt draft is ready · n opens it ".to_string()));
        assert_eq!(tick_hidden_prompt(&mut hidden), None, "the note is posted once");
        assert_eq!(hidden.as_ref().unwrap().background(), Background::Ready);

        assert_eq!(reopen_prompt(&mut open, &mut hidden), Some("prompt"));
        assert!(hidden.is_none());
        assert!(matches!(open.as_ref().unwrap().screen(), crate::prompt_view::Screen::Review { .. }), "it opens on the draft");
        assert_eq!(reopen_prompt(&mut open, &mut hidden), None, "with none hidden, nothing changes");
        assert!(open.is_some());
    }

    #[test]
    fn a_reopened_prompt_writer_still_cancels_with_esc() {
        use std::sync::atomic::AtomicBool;
        let release = std::sync::Arc::new(AtomicBool::new(false));
        let (mut open, mut hidden) = (Some(writer(&release)), None);
        hide_prompt(&mut open, &mut hidden);
        reopen_prompt(&mut open, &mut hidden);
        let view = open.as_mut().unwrap();
        assert!(view.generating(), "it opens in the state it is in");
        view.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!view.generating());
        assert_eq!(view.notice.as_deref(), Some("Cancelled."));
    }

    #[test]
    fn a_new_prompt_writer_opens_the_hidden_one_instead() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let release = std::sync::Arc::new(AtomicBool::new(false));
        let (mut open, mut hidden) = (Some(writer(&release)), None);
        hide_prompt(&mut open, &mut hidden);
        // The picker's `n` and `e` and the dashboard's `n` reopen before they make a writer.
        assert_eq!(reopen_prompt(&mut open, &mut hidden), Some("prompt"));
        assert!(open.as_ref().is_some_and(|v| v.generating()), "the run that was hidden, not a new writer");
        release.store(true, Ordering::SeqCst);
    }

    /// A share view whose draft takes `wait`, or ends early when cancelled.
    fn share(name: &str, wait: Duration) -> ShareView {
        use crate::share_view::tests::{env, scratch};
        let (e, _) = env(&scratch(name), "A line drafted while hidden.", wait, crate::clipboard::Copied::Native("pbcopy"));
        ShareView::start(e)
    }

    /// Ticks a hidden share until its run has finished, and returns the footer note.
    fn finished(hidden: &mut Option<ShareView>) -> Result<String, String> {
        let start = Instant::now();
        loop {
            if let Some(note) = tick_hidden_share(hidden) {
                return note;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "the hidden share never finished");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_hidden_share_drafts_on_and_opens_again_ready() {
        let (mut open, mut hidden) = (Some(share("app-hide", Duration::from_millis(200))), None);
        assert_eq!(open.as_mut().unwrap().on_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)), Outcome::Hide);
        hide_share(&mut open, &mut hidden);
        assert!(open.is_none() && hidden.as_ref().is_some_and(|v| v.drafting()), "hidden, still drafting");
        assert_eq!(tick_hidden_share(&mut hidden), None, "no note while it drafts");

        assert_eq!(finished(&mut hidden), Ok("your share line is ready · p opens it ".to_string()));
        assert_eq!(tick_hidden_share(&mut hidden), None, "the note is posted once");
        assert!(hidden.as_mut().unwrap().take_prepared().is_some(), "the share's badges still reach the dashboard");

        assert!(reopen_share(&mut open, &mut hidden));
        assert!(hidden.is_none());
        assert!(matches!(open.as_ref().unwrap().screen(), crate::share_view::Screen::Preview { .. }), "it opens on the line");
        assert!(!reopen_share(&mut open, &mut hidden), "with none hidden, nothing changes");
        assert!(open.is_some());
    }

    #[test]
    fn a_reopened_share_still_cancels_and_p_never_drops_it() {
        let (mut open, mut hidden) = (Some(share("app-reopen", Duration::from_secs(20))), None);
        hide_share(&mut open, &mut hidden);
        // `p` on the list reopens before it starts a share.
        assert!(reopen_share(&mut open, &mut hidden));
        let view = open.as_mut().unwrap();
        assert!(view.drafting(), "the run that was hidden, not a new share");
        assert_eq!(view.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), Outcome::Close, "esc cancels as before");
    }

    #[test]
    fn quit_names_every_hidden_draft_that_waits_and_stops_hidden_runs() {
        let release = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut prompt = Some(writer(&release));
        let start = Instant::now();
        while prompt.as_ref().unwrap().generating() {
            tick_hidden_prompt(&mut prompt);
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut ready = Some(share("app-quit", Duration::ZERO));
        finished(&mut ready).unwrap();

        assert_eq!(unsaved_note(prompt.as_ref(), ready.as_ref()).as_deref(), Some("the prompt draft and the share line aren't saved: n and p open them, q again quits"));
        assert_eq!(unsaved_note(None, ready.as_ref()).as_deref(), Some("the share line isn't posted: p opens it, q again quits"));
        assert_eq!(unsaved_note(prompt.as_ref(), None).as_deref(), Some("the prompt draft isn't saved: n opens it, q again quits"));

        // A share still drafting has nothing to lose, so q quits at once and stops the run.
        let mut running = share("app-quit-running", Duration::from_secs(20));
        assert_eq!(unsaved_note(None, Some(&running)), None);
        running.stop(Duration::from_secs(5));
        assert!(!running.drafting());
    }

    #[test]
    fn the_restore_codes_turn_off_mouse_paste_and_the_alternate_screen() {
        let text = restore_codes();
        for code in ["?1000l", "?1002l", "?1003l", "?1006l", "?2004l", "?1049l", "?25h"] {
            assert!(text.contains(code), "{code} missing from {text:?}");
        }
        let at = |code: &str| text.find(code).unwrap();
        assert!(at("?1000l") < at("?1049l") && at("?2004l") < at("?1049l"), "the alternate screen is left last");
        assert!(text.contains("]111") && text.contains("\x1b[23;0t"), "the background and the window title come back");
    }

    #[test]
    fn m_switches_the_mouse_mode_and_saves_it() {
        let saved = std::cell::RefCell::new(Vec::new());
        let save = |on: bool| {
            saved.borrow_mut().push(on);
            Ok(())
        };
        let (wheel, note) = mouse_switched(false, save);
        assert!(wheel, "the default is to select text, so the first M turns the wheel on");
        assert!(note.unwrap().contains("wheel scrolls"));
        let (wheel, note) = mouse_switched(wheel, save);
        assert!(!wheel);
        assert!(note.unwrap().starts_with("mouse: select text with a drag (M for wheel scrolling)"));
        assert_eq!(*saved.borrow(), [true, false]);
        let (wheel, note) = mouse_switched(false, |_| anyhow::bail!("disk full"));
        assert!(wheel, "a failed save still switches the mode");
        assert!(note.unwrap_err().contains("disk full"));
    }

    #[test]
    fn the_terminal_follows_the_mouse_mode_and_switches_only_on_a_change() {
        let mut calls = Vec::new();
        let mut on = false;
        let mut step = |on: &mut bool, want: bool| sync_mouse(on, want, |w| {
            calls.push(w);
            Ok(())
        });
        step(&mut on, false);
        assert!(!on, "select text is already what the terminal has");
        step(&mut on, true);
        assert!(on);
        step(&mut on, true);
        step(&mut on, false);
        assert!(!on);
        assert_eq!(calls, [true, false]);
    }

    #[test]
    fn a_failed_switch_leaves_the_mouse_mode_to_be_tried_again() {
        let mut on = false;
        sync_mouse(&mut on, true, |_| Err(std::io::Error::other("closed")));
        assert!(!on);
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    /// A message box whose clipboard holds `clip` and whose images go under a fresh temp folder.
    fn compose_with(name: &str, clip: fn() -> crate::attach::Clip) -> Compose {
        let root = std::env::temp_dir().join(format!("jazari-compose-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut c = Compose::open("s-1".into(), "shop".into());
        c.attachments = root;
        c.read_clipboard = std::sync::Arc::new(clip);
        c
    }

    fn press(c: &mut Compose, code: KeyCode) -> ComposeKey {
        c.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// `ctrl+v`, then waits for the clipboard thread.
    fn ctrl_v(c: &mut Compose) {
        c.on_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
        let until = Instant::now() + Duration::from_secs(5);
        while c.reading.is_some() && Instant::now() < until {
            c.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn ctrl_v_pastes_a_clipboard_image_as_a_chip_and_a_private_file() {
        let mut c = compose_with("image", || crate::attach::Clip::Image(PNG.to_vec()));
        for ch in "see".chars() {
            press(&mut c, KeyCode::Char(ch));
        }
        ctrl_v(&mut c);
        ctrl_v(&mut c);
        assert_eq!(c.text, "see [Image #1] [Image #2] ");
        assert_eq!(c.images.len(), 2);
        let path = &c.images[0].1;
        assert!(path.is_absolute() && path.starts_with(std::path::absolute(c.attachments.join("s-1")).unwrap()));
        assert_eq!(std::fs::read(path).unwrap(), PNG);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(c.attachments.join("s-1")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(c.note, None);

        // What Claude gets names each path; what the log shows keeps the chips.
        let (shown, full) = crate::channel::message_texts_for_tests(&c.text, &c.images);
        assert_eq!(shown, "see [Image #1] [Image #2]");
        assert!(full.starts_with(&format!("see [Image #1: {}] [Image #2: {}]\n", c.images[0].1.display(), c.images[1].1.display())), "{full}");
        assert!(full.contains("Read tool"));
        let _ = std::fs::remove_dir_all(&c.attachments);
    }

    #[test]
    fn ctrl_v_without_an_image_pastes_the_text_or_says_why() {
        let mut c = compose_with("text", || crate::attach::Clip::Text("hello\nthere".into()));
        ctrl_v(&mut c);
        assert_eq!((c.text.as_str(), c.images.len(), c.note.as_deref()), ("hello there", 0, None));

        let mut c = compose_with("empty", || crate::attach::Clip::Empty("the clipboard has no image or text"));
        ctrl_v(&mut c);
        assert_eq!((c.text.as_str(), c.note.as_deref()), ("", Some("the clipboard has no image or text")));
        press(&mut c, KeyCode::Char('a'));
        assert_eq!(c.note, None, "the next key clears the note");
    }

    #[test]
    fn a_pasted_image_path_becomes_an_attachment() {
        let mut c = compose_with("path", || crate::attach::Clip::Empty("unused"));
        std::fs::create_dir_all(&c.attachments).unwrap();
        let shot = c.attachments.join("Screen Shot.png");
        std::fs::write(&shot, PNG).unwrap();
        c.paste(&format!("'{}'", shot.display()));
        assert_eq!(c.text, "[Image #1] ");
        assert_ne!(c.images[0].1, shot, "a copy under the attachments folder");
        assert_eq!(std::fs::read(&c.images[0].1).unwrap(), PNG);
        c.paste("plain words");
        assert_eq!(c.text, "[Image #1] plain words");
        let _ = std::fs::remove_dir_all(&c.attachments);
    }

    #[test]
    fn backspace_removes_a_chip_and_its_file_as_one() {
        let mut c = compose_with("chip", || crate::attach::Clip::Image(PNG.to_vec()));
        press(&mut c, KeyCode::Char('a'));
        ctrl_v(&mut c);
        let path = c.images[0].1.clone();
        assert_eq!(c.text, "a [Image #1] ");
        press(&mut c, KeyCode::Backspace);
        assert_eq!((c.text.as_str(), c.images.len(), path.exists()), ("a ", 0, false));
        press(&mut c, KeyCode::Backspace);
        assert_eq!(c.text, "a");

        // A new image takes the next number, and Esc removes the files of an unsent message.
        ctrl_v(&mut c);
        assert_eq!(c.text, "a [Image #2] ");
        let path = c.images[0].1.clone();
        assert_eq!(press(&mut c, KeyCode::Esc), ComposeKey::Close);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&c.attachments);
    }

    #[test]
    fn a_message_takes_limited_images() {
        let mut c = compose_with("limits", || crate::attach::Clip::Image(PNG.to_vec()));
        for _ in 0..crate::attach::MAX_IMAGES {
            ctrl_v(&mut c);
        }
        ctrl_v(&mut c);
        assert_eq!(c.images.len(), crate::attach::MAX_IMAGES);
        assert_eq!(c.note.as_deref(), Some("a message takes at most 5 images"));
        let _ = std::fs::remove_dir_all(&c.attachments);

        let mut c = compose_with("too-big", || {
            let mut big = PNG.to_vec();
            big.resize(crate::attach::MAX_BYTES + 1, 0);
            crate::attach::Clip::Image(big)
        });
        ctrl_v(&mut c);
        assert!(c.images.is_empty() && c.text.is_empty());
        assert!(c.note.as_deref().unwrap().contains("the limit is 10 MB"), "{:?}", c.note);
        assert!(!c.attachments.exists(), "nothing saved");
    }

    fn rule(key: &str) -> crate::rules::Rule {
        crate::rules::Rule::new(key.into(), format!("{key} title"), "summary".into(), "body".into(), false, crate::rules::Kind::Prompt)
    }

    #[test]
    fn the_picker_ticks_the_project_set_and_s_saves_it() {
        let root = std::env::temp_dir().join(format!("jazari-app-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (data, dir) = (root.join("data"), root.join("shop"));
        std::fs::create_dir_all(&dir).unwrap();
        let no_git = |_: &Path| None;
        let library = vec![rule("coordination"), rule("output-hygiene"), rule("easy-english")];
        let defaults = vec!["coordination".to_string()];

        // Without a saved set, the defaults are ticked as they are.
        let (mut p, keys) = PickerProject::find(&data, &dir, &no_git, &library, &defaults);
        assert_eq!((keys, p.saved.is_none()), (defaults.clone(), true));
        assert_eq!(project_set_of(&data, &dir, &no_git).keys, None, "nothing to show on the started line");

        // `s` saves the ticks and keeps the teammates' set.
        crate::project::save_in(&data, &p.project, &crate::project::Saved { teammates: Some(vec!["easy-english".into()]), ..Default::default() }).unwrap();
        p.saved = crate::project::load_in(&data, &p.project);
        p.save(&data, vec!["output-hygiene".into(), "easy-english".into()]).unwrap();
        let saved = crate::project::load_in(&data, &p.project).unwrap();
        assert_eq!(saved.keys, ["output-hygiene", "easy-english"]);
        assert_eq!(saved.teammates, Some(vec!["easy-english".to_string()]));

        // The next picker for that folder, in any mode, starts from the project's set.
        let (p, keys) = PickerProject::find(&data, &dir, &no_git, &library, &defaults);
        assert!(p.saved.is_some());
        assert_eq!(keys, ["output-hygiene", "easy-english"]);
        let set = project_set_of(&data, &dir, &no_git);
        assert_eq!((set.name.as_str(), set.keys), ("shop", Some(vec!["output-hygiene".to_string(), "easy-english".to_string()])));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copied_command_keeps_its_ticks_for_the_next_picker() {
        let root = std::env::temp_dir().join(format!("jazari-app-ticks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (data, dir) = (root.join("data"), root.join("shop"));
        std::fs::create_dir_all(&dir).unwrap();
        let no_git = |_: &Path| None;
        let library = vec![rule("coordination"), rule("output-hygiene"), rule("mine")];
        let defaults = vec!["coordination".to_string(), "output-hygiene".to_string()];
        let global = std::cell::RefCell::new(Vec::<String>::new());
        let set_global = |keys: &[&str]| -> anyhow::Result<()> {
            *global.borrow_mut() = keys.iter().map(|k| k.to_string()).collect();
            Ok(())
        };

        // Without a saved set, the ticks become the global defaults and the project gets no set.
        let (p, _) = PickerProject::find(&data, &dir, &no_git, &library, &defaults);
        remember_ticks(&data, Some(p), vec!["output-hygiene".into()], set_global).unwrap();
        assert_eq!(*global.borrow(), ["output-hygiene"]);
        assert!(crate::project::load_in(&data, &crate::project::find(&dir, &no_git)).is_none());

        // A saved set without coordination: ticking it at launch is kept for the next picker.
        let (mut p, _) = PickerProject::find(&data, &dir, &no_git, &library, &defaults);
        p.saved = Some(crate::project::Saved { teammates: Some(vec!["mine".into()]), ..Default::default() });
        p.save(&data, vec!["output-hygiene".into(), "mine".into()]).unwrap();
        let (p, keys) = PickerProject::find(&data, &dir, &no_git, &library, &defaults);
        assert_eq!(keys, ["output-hygiene", "mine"], "a built-in left out of a saved set stays out");
        global.borrow_mut().clear();
        remember_ticks(&data, Some(p), vec!["coordination".into(), "output-hygiene".into(), "mine".into()], |_: &[&str]| -> anyhow::Result<()> {
            panic!("a project's set never becomes the global defaults")
        })
        .unwrap();
        let (_, keys) = PickerProject::find(&data, &dir, &no_git, &library, &defaults);
        assert_eq!(keys, ["coordination", "output-hygiene", "mine"], "the tick made at launch comes back");
        let saved = crate::project::load_in(&data, &crate::project::find(&dir, &no_git)).unwrap();
        assert_eq!(saved.teammates, Some(vec!["mine".to_string()]), "the teammates' set is kept");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn key(s: &str, a: &str) -> (String, String) {
        (s.to_string(), a.to_string())
    }

    #[test]
    fn live_usage_tops_up_the_indexed_counter() {
        let day = "2026-10-23";
        let indexed: DayTotals = HashMap::from([(key("s1", "main"), 1_000), (key("s2", "main"), 500)]);
        let live = HashMap::from([
            // Covers AE3: ahead of the index by 200.
            (key("s1", "main"), (day.to_string(), 1_200)),
            // Not indexed yet at all.
            (key("s3", "a1"), (day.to_string(), 50)),
            // Behind the index: the index wins.
            (key("s2", "main"), (day.to_string(), 400)),
            // Yesterday's figure from a reader that hasn't polled since midnight.
            (key("s4", "main"), ("2026-10-22".to_string(), 999)),
        ]);
        assert_eq!(merge_live(&indexed, 10_000, day, &live), (1_500 + 250, 10_000 + 250));
        assert_eq!(merge_live(&DayTotals::new(), 0, day, &HashMap::new()), (0, 0));
    }

    const ONE_AGENT: &str = "## Agents\n| agent | task | branch/worktree | status | started | last seen |\n|---|---|---|---|---|---|\n| agent-a | fix | a | active | 2026-10-23 10:00 | 2026-10-23 10:00 |\n";

    fn agents(state: &BoardState) -> Vec<String> {
        state.board.as_ref().map(|b| b.agents.iter().map(|a| a.name.clone()).collect()).unwrap_or_default()
    }

    #[test]
    fn the_board_view_follows_the_file() {
        let root = std::env::temp_dir().join(format!("jazari-app-board-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cwd = root.to_str().unwrap();
        let mut state = BoardState::default();

        state.refresh(cwd).unwrap();
        let path = state.path.clone().unwrap();
        assert!(state.missing && state.board.is_none(), "no file yet");

        std::fs::write(&path, ONE_AGENT).unwrap();
        state.refresh(cwd).unwrap();
        assert!(!state.missing);
        assert_eq!(agents(&state), ["agent-a"]);

        std::fs::write(&path, format!("{ONE_AGENT}| agent-bb | docs | b | active | 2026-10-23 10:00 | 2026-10-23 10:00 |\n")).unwrap();
        state.refresh(cwd).unwrap();
        assert_eq!(agents(&state), ["agent-a", "agent-bb"], "a changed file is re-read");

        // Same modified time and length: the parse is reused, not re-read.
        state.board = None;
        state.refresh(cwd).unwrap();
        assert!(state.board.is_none());
        state.key = None;
        state.refresh(cwd).unwrap();
        assert_eq!(agents(&state).len(), 2);

        // A failed read keeps the last good parse.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        state.refresh(cwd).unwrap();
        assert!(state.read_error.is_some());
        assert_eq!(agents(&state).len(), 2);

        std::fs::remove_dir(&path).unwrap();
        state.refresh(cwd).unwrap();
        assert!(state.missing && state.board.is_none() && state.read_error.is_none(), "deleted again");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn the_board_view_resets_when_the_session_moves() {
        let root = std::env::temp_dir().join(format!("jazari-app-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join(crate::board::FILE), ONE_AGENT).unwrap();
        let mut state = BoardState::default();
        state.refresh(a.to_str().unwrap()).unwrap();
        state.max_scroll.set(50);
        state.scroll(10);
        assert_eq!((state.scroll, agents(&state).len()), (10, 1));
        state.refresh(b.to_str().unwrap()).unwrap();
        assert_eq!(state.scroll, 0);
        assert!(state.missing && state.board.is_none());

        assert_eq!(state.refresh(""), Err("this session has no working directory yet"));
        assert_eq!(state.refresh(root.join("gone").to_str().unwrap()), Err("this session's directory no longer exists"));
        std::fs::remove_dir_all(root).ok();
    }

    fn badges() -> Badges {
        crate::badges::badges(&crate::badges::Stats::default())
    }

    #[test]
    fn an_announcement_waits_for_its_view_and_is_recorded_once_drawn() {
        let mut a = Announcement::new("rank up: Expert · new: gold streak".into(), badges());
        let start = Instant::now();
        // Arrives while a share is open: not on screen, so not recorded.
        assert!(!a.on_drawn(false, start));
        assert_eq!(a.drawn, None);
        assert!(!a.expired(start + ANNOUNCE_FOR * 2), "a note never drawn never expires");
        // The share closes over the list: drawn, recorded once.
        assert!(a.on_drawn(Announcement::shows_in(View::List), start), "both levels in one note");
        assert!(!a.on_drawn(Announcement::shows_in(View::List), start), "recorded once");
        assert!(!a.expired(start + ANNOUNCE_FOR / 2), "it outlives the next key press");
        assert!(a.expired(start + ANNOUNCE_FOR));
        for view in [View::History, View::Usage, View::Board] {
            assert!(!Announcement::shows_in(view));
        }
    }

    #[test]
    fn info_notes_expire_after_their_time_on_screen() {
        let (mut info, mut shown) = (Some("copied".to_string()), None);
        let start = Instant::now();
        expire_info(&None, &mut info, &mut shown, start);
        expire_info(&None, &mut info, &mut shown, start + INFO_FOR / 2);
        assert!(info.is_some(), "still within its time");
        expire_info(&None, &mut info, &mut shown, start + INFO_FOR);
        assert!(info.is_none() && shown.is_none());

        // An error covers the info and never expires; the info's clock starts once it shows.
        let error = Some("failed".to_string());
        info = Some("copied".into());
        expire_info(&error, &mut info, &mut shown, start);
        expire_info(&error, &mut info, &mut shown, start + INFO_FOR * 3);
        assert!(info.is_some() && shown.is_none());
        expire_info(&None, &mut info, &mut shown, start + INFO_FOR * 3);
        expire_info(&None, &mut info, &mut shown, start + INFO_FOR * 4);
        assert!(info.is_none());

        // A new text restarts the clock.
        info = Some("one".into());
        expire_info(&None, &mut info, &mut shown, start);
        info = Some("two".into());
        expire_info(&None, &mut info, &mut shown, start + INFO_FOR);
        assert_eq!(info.as_deref(), Some("two"));
    }

    #[test]
    fn history_lists_the_newest_event_first() {
        use crate::model::{Event, TokenUsage};
        let event = |kind, at: &str| Event { at: Some(at.into()), kind, tokens: TokenUsage::default() };
        let mut s = Session::new("s1", 0.0);
        s.stats.timeline = vec![
            event(EventKind::Prompt("start".into()), "2026-11-29T10:00:00Z"),
            event(EventKind::Response("first".into()), "2026-11-29T10:01:00Z"),
            event(EventKind::Prompt("more".into()), "2026-11-29T10:02:00Z"),
            event(EventKind::Response("report".into()), "2026-11-29T10:03:00Z"),
            event(EventKind::Skill(0), "2026-11-29T10:04:00Z"),
        ];
        // Row 0 is selected when the details open, so it is the newest event.
        let all = history_of(&s, HistoryFilter::All);
        assert_eq!(all[0].event.kind, EventKind::Skill(0));
        assert_eq!(all[4].event.kind, EventKind::Prompt("start".into()));
        let replies = history_of(&s, HistoryFilter::Replies);
        assert_eq!(replies[0].event.kind, EventKind::Response("report".into()));
        assert!(std::ptr::eq(replies[0].event, s.last_reply().unwrap()), "the top reply is the last reply");
    }

    #[test]
    fn board_scrolling_is_clamped() {
        let mut state = BoardState::default();
        state.max_scroll.set(7);
        state.scroll(isize::MAX / 2);
        assert_eq!(state.scroll, 7);
        state.scroll(isize::MIN / 2);
        assert_eq!(state.scroll, 0);
    }
}

