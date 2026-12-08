//! `jazari guard`: a background watcher that checks the disk every 20 seconds while Claude Code
//! sessions run, whether or not the dashboard is open. It sends a desktop notification (and, when
//! set, a phone notification) once per level crossing, interrupts sessions at the emergency level,
//! and keeps an optional ballast file that it deletes to give a full disk room to recover.
//! The first `SessionStart` hook starts it; it exits on its own once no session has run for
//! ten minutes.
//!
//! It also wakes each session that stopped at the usage limit and still waits at its prompt, once
//! the window has reset and the usage is low again (see [`Watcher::resume`]). A session that waits
//! at its prompt is a live session, so the watcher runs as long as one waits.

use crate::disk::{Level, Reading, Thresholds};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(20);
/// With no live session for this long the watcher exits.
const IDLE_EXIT_SECS: f64 = 600.0;
const GB: f64 = 1_000_000_000.0;
/// The ballast is written in chunks of this size.
const CHUNK: usize = 1 << 20;

/// The watcher's settings, under `disk` beside the thresholds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// Bytes of ballast to keep, 0 for none.
    pub ballast: u64,
    /// An ntfy topic URL, such as `https://ntfy.sh/<topic>`.
    pub ntfy: Option<String>,
    /// A URL that gets a JSON POST.
    pub webhook: Option<String>,
    /// `disk.guard` is off: sessions are warned but never interrupted.
    pub guard_off: bool,
}

impl Settings {
    pub fn from_settings(disk: Option<&Value>) -> Self {
        let url = |key: &str| {
            disk.and_then(|d| d.get(key))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| (u.starts_with("https://") || u.starts_with("http://")) && !u.contains(char::is_whitespace))
                .map(String::from)
        };
        let gb = disk.and_then(|d| d.get("ballast_gb")).and_then(Value::as_f64).filter(|g| g.is_finite() && *g > 0.0).unwrap_or(0.0);
        let guard_off = disk.and_then(|d| d.get("guard")).and_then(Value::as_bool) == Some(false);
        Settings { ballast: (gb.min(1000.0) * GB) as u64, ntfy: url("ntfy"), webhook: url("webhook"), guard_off }
    }

    pub fn load() -> Self {
        Self::from_settings(crate::settings::get("disk").as_ref())
    }
}

/// A live session the watcher can interrupt.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    pub id: String,
    pub cwd: String,
    pub pid: Option<u32>,
    /// When this run of the session started (Unix seconds); its process can't be younger.
    pub since: f64,
    /// The stop at the usage limit that the session waits on at its prompt.
    pub limit: Option<crate::usage_guard::LimitStop>,
    /// The plan for that stop that the event log already shows.
    pub plan: Option<crate::after_reset::Plan>,
    pub transcript: Option<PathBuf>,
    /// The session leads an agent team that works now.
    pub lead: bool,
}

type Measure = Box<dyn Fn(&Path) -> Option<Reading>>;
type Alert = Box<dyn FnMut(&str, &str)>;
type Curl = Box<dyn FnMut(&[String])>;
type Halted = Box<dyn FnMut(&str, &Reading)>;
type Interrupt = Box<dyn FnMut(u32, &str) -> bool>;
type Resume = Box<dyn FnMut(&str, &crate::usage_guard::LimitStop, Option<f64>) -> crate::channel::Woke>;
type Resumed = Box<dyn FnMut(&str, &crate::usage_guard::LimitStop, &str, Option<&str>)>;
type Facts = Box<dyn FnMut(&Live, &crate::usage_guard::LimitStop) -> crate::after_reset::Facts>;
type Planned = Box<dyn FnMut(&str, &crate::after_reset::Plan)>;
type Fresh = Box<dyn FnMut(&str, &str, Option<&str>) -> bool>;

/// Everything the watcher reads from or does to the machine, so tests can replace it.
pub struct Env {
    pub now: Box<dyn FnMut() -> f64>,
    /// The thresholds and the watcher settings, read on every check.
    pub settings: Box<dyn FnMut() -> (Thresholds, Settings)>,
    /// Sessions whose process is still running.
    pub sessions: Box<dyn FnMut() -> Vec<Live>>,
    pub measure: Measure,
    /// A desktop notification with a sound.
    pub alert: Alert,
    /// Starts `curl` with these arguments, without waiting for it.
    pub curl: Curl,
    /// Starts a cleanup of rebuildable data at this level.
    pub clean: Box<dyn FnMut(Level)>,
    /// Memory and CPU pressure now, with a description for the notification.
    pub pressure: Box<dyn FnMut() -> Option<(crate::pressure::Level, String)>>,
    /// Called on each check while memory or CPU is strained: may ask the founder to close apps.
    pub focus: Box<dyn FnMut()>,
    /// The largest items `jazari watch clean` could remove (tiers A and B), largest first.
    pub suggest: Box<dyn FnMut() -> Vec<(String, u64)>>,
    /// Whether this pid is still a process that looks like Claude Code.
    /// Whether the pid is still a Claude Code process that started by the given time, so a reused
    /// pid never gets the signal.
    pub is_claude: Box<dyn Fn(u32, f64) -> bool>,
    /// Sends SIGINT to the session's process; true when it was delivered.
    pub interrupt: Interrupt,
    /// Records that a session was stopped, so the dashboard marks it.
    pub halted: Halted,
    /// The ballast file.
    pub ballast: PathBuf,
    /// The usage below which a session that stopped at the limit may go on; None while the resume
    /// is off or jazari is paused.
    pub resume_level: Box<dyn FnMut() -> Option<u32>>,
    /// The newest usage reading, of any age.
    pub usage: Box<dyn FnMut() -> Option<crate::model::StatusSnapshot>>,
    /// Whether the session is a teammate of an agent team: its lead goes on and tells it.
    pub is_teammate: Box<dyn Fn(&Live) -> bool>,
    /// Holds the note for the session and wakes it. The figure is the context percent of a
    /// session that must write a handoff first.
    pub resume: Resume,
    /// Records what became of a stop: `sent`, `fresh` (with the handoff), `teammate` or
    /// `unreachable`.
    pub resumed: Resumed,
    /// What the plan for a stop depends on: the session's context, the handoff level from the
    /// settings and the handoff that the session saved for the stop.
    pub facts: Facts,
    /// Records the plan for the dashboard.
    pub planned: Planned,
    /// Starts a new session from the handoff, on the saved account when one is given, and ends the
    /// old one; false when it couldn't start.
    pub fresh: Fresh,
    /// Another saved Claude account that a fresh session can start on before the reset.
    pub account: Box<dyn FnMut() -> Option<crate::after_reset::Account>>,
    /// Wakes the idle linked sessions that a message from jazari's builder waits for
    /// ([`crate::channel::builder_round`]).
    pub builder: Box<dyn FnMut()>,
}

/// What the watcher remembers between checks.
#[derive(Default)]
pub struct Watcher {
    announced: Level,
    /// The memory and CPU level last announced; back to normal re-arms it.
    pressure_announced: crate::pressure::Level,
    /// Pids interrupted during the current emergency crossing.
    interrupted: HashSet<u32>,
    idle_since: Option<f64>,
    /// Stops already handled, by session and reset time, until the event log shows it.
    resumed: HashSet<(String, i64)>,
    /// The plan for each stop, chosen once: None for a teammate, which its lead tells to go on.
    plans: std::collections::HashMap<(String, i64), Option<crate::after_reset::Plan>>,
    /// Stops whose new session couldn't start: they go on in place after the reset.
    fresh_failed: HashSet<(String, i64)>,
}

impl Watcher {
    /// One check of the disk. Returns false once no session has run for the idle timeout.
    pub fn tick(&mut self, env: &mut Env) -> bool {
        let now = (env.now)();
        let (t, settings) = (env.settings)();
        let sessions = (env.sessions)();
        let mut paths = crate::system::watched_paths(sessions.iter().map(|s| s.cwd.clone()));
        if let Some(dir) = env.ballast.parent() {
            paths.push(dir.to_path_buf());
        }
        if let Some((level, reading)) = crate::disk::worst(paths.iter().map(PathBuf::as_path), &t, &env.measure) {
            // Space first, so stopping sessions cleanly and cleaning up have room to write. The
            // ballast sits on the home volume, so only freeing that one helps.
            if level == Level::Emergency && reading.system {
                let _ = std::fs::remove_file(&env.ballast);
            }
            let (announce, announced) = t.step(&reading, self.announced);
            self.announced = announced;
            if let Some(l) = announce {
                // From the warning level, name what can be freed, so the note says what to do.
                let free = if l >= Level::Warning { (env.suggest)() } else { Vec::new() };
                let (title, body) = alert_text(l, &reading, &free);
                (env.alert)(&title, &body);
                if l >= Level::Warning {
                    for args in phone_requests(&settings, l, &reading) {
                        (env.curl)(&args);
                    }
                }
            }
            if level >= Level::Warning {
                (env.clean)(level);
            }
            if self.announced < Level::Emergency {
                self.interrupted.clear();
            }
            if level == Level::Emergency && !settings.guard_off {
                let hit: Vec<Live> = on_full_volume(&sessions, &reading, &t, &env.measure).into_iter().cloned().collect();
                self.interrupt(env, &hit, &reading);
            }
            keep_ballast(env, level, &t, &settings);
        }
        if let Some((level, what)) = (env.pressure)() {
            use crate::pressure::Level as P;
            if level >= P::Strained {
                (env.focus)();
            }
            if level == P::Ok {
                self.pressure_announced = P::Ok;
            } else if level > self.pressure_announced {
                self.pressure_announced = level;
                let body = if level == P::Critical {
                    format!("{what}. Sessions are refused heavy work until it eases.")
                } else {
                    format!("{what}. Sessions are told to hold off heavy work.")
                };
                (env.alert)(&format!("jazari · machine {}", level.key()), &body);
            }
        }
        self.resume(env, &sessions, now);
        if !sessions.is_empty() {
            (env.builder)();
        }
        if sessions.is_empty() {
            let since = *self.idle_since.get_or_insert(now);
            now - since < IDLE_EXIT_SECS
        } else {
            self.idle_since = None;
            true
        }
    }

    /// Goes on with each session that stopped at the usage limit and still waits at its prompt,
    /// once its window has reset and the usage is low again: one action per stop, as its plan says
    /// (see [`crate::after_reset`]). The plan is chosen and logged as soon as the session waits, so
    /// the dashboard shows it before the reset. Only a fresh session on another saved account starts
    /// before the reset. A teammate is left to its lead. A session that works again is tried at the
    /// next check; one that can't be reached is recorded and left for the user. A new session that
    /// can't start falls back to waking the old one after the reset.
    fn resume(&mut self, env: &mut Env, sessions: &[Live], now: f64) {
        let waiting: Vec<(&Live, crate::usage_guard::LimitStop)> = sessions.iter().filter_map(|s| Some((s, s.limit?))).collect();
        if waiting.is_empty() {
            return;
        }
        let Some(level) = (env.resume_level)() else { return };
        let usage = (env.usage)();
        for (s, stop) in waiting {
            let key = (s.id.clone(), stop.resets_at.round() as i64);
            if self.resumed.contains(&key) {
                continue;
            }
            let plan = self.plan(env, s, &stop, &key);
            let reset = crate::usage_guard::may_resume(&stop, usage.as_ref(), level, now);
            let Some(plan) = plan else {
                if reset {
                    self.resumed.insert(key);
                    (env.resumed)(&s.id, &stop, "teammate", None);
                }
                continue;
            };
            let mut handoff = None;
            let mut outcome = None;
            if let crate::after_reset::How::Fresh(h) = &plan.how
                && !self.fresh_failed.contains(&key)
                && (reset || plan.now())
            {
                // After the reset the user's own account works again.
                let account = plan.account.as_ref().filter(|_| !reset).map(|a| a.id.as_str());
                if (env.fresh)(&s.id, h, account) {
                    handoff = Some(h.clone());
                    outcome = Some("fresh");
                } else {
                    self.fresh_failed.insert(key.clone());
                }
            }
            let outcome = match outcome {
                Some(o) => o,
                None if !reset => continue,
                None => {
                    let first = if plan.how == crate::after_reset::How::HandoffFirst { plan.context_pct } else { None };
                    match (env.resume)(&s.id, &stop, first) {
                        crate::channel::Woke::Sent => "sent",
                        crate::channel::Woke::NotIdle => continue,
                        crate::channel::Woke::Unreachable => "unreachable",
                    }
                }
            };
            self.resumed.insert(key);
            (env.resumed)(&s.id, &stop, outcome, handoff.as_deref());
        }
    }

    /// The plan for a stop, chosen once and logged when the event log doesn't show it yet.
    fn plan(&mut self, env: &mut Env, s: &Live, stop: &crate::usage_guard::LimitStop, key: &(String, i64)) -> Option<crate::after_reset::Plan> {
        if let Some(plan) = self.plans.get(key) {
            return plan.clone();
        }
        let plan = if (env.is_teammate)(s) {
            None
        } else {
            let facts = (env.facts)(s, stop);
            let how = crate::after_reset::choose(&facts);
            let account = if matches!(how, crate::after_reset::How::Fresh(_)) { (env.account)() } else { None };
            Some(crate::after_reset::Plan { stop: *stop, how, context_pct: facts.context_pct, account })
        };
        if let Some(p) = plan.as_ref().filter(|p| s.plan.as_ref() != Some(*p)) {
            (env.planned)(&s.id, p);
        }
        self.plans.insert(key.clone(), plan.clone());
        plan
    }

    /// SIGINT to each session's Claude Code process, once per emergency crossing.
    fn interrupt(&mut self, env: &mut Env, sessions: &[Live], reading: &Reading) {
        for s in sessions {
            let Some(pid) = s.pid.filter(|p| *p > 1 && *p != std::process::id()) else { continue };
            if self.interrupted.contains(&pid) || !(env.is_claude)(pid, s.since) {
                continue;
            }
            self.interrupted.insert(pid);
            if (env.interrupt)(pid, &s.id) {
                (env.halted)(&s.id, reading);
            }
        }
    }
}

fn alert_text(level: Level, r: &Reading, free: &[(String, u64)]) -> (String, String) {
    let what = match level {
        Level::Notice => "",
        Level::Warning => " Sessions are told to wrap up.",
        Level::Critical => " Sessions stop before their next tool call until space is freed.",
        _ => " Running sessions are being interrupted so the machine doesn't hang.",
    };
    let free = if free.is_empty() {
        String::new()
    } else {
        let top: Vec<String> = free.iter().take(2).map(|(what, n)| format!("{what} {}", crate::clean::fmt_bytes(*n))).collect();
        format!(" Can be freed: {}; open jazari, key D.", top.join(", "))
    };
    (format!("jazari · disk {}", level.key()), format!("The disk is {}.{what}{free}", crate::disk::fmt_reading(r)))
}

// ---------- phone notifications ----------

/// The text a phone notification carries: no project names or paths.
fn phone_text(level: Level, r: &Reading) -> String {
    format!("jazari: disk {}, {:.0}% full, {:.1} GB free", level.key(), r.used_pct(), r.free_gb())
}

/// The `curl` argument lists for this level's phone notifications; none below warning.
fn phone_requests(s: &Settings, level: Level, r: &Reading) -> Vec<Vec<String>> {
    if level < Level::Warning {
        return Vec::new();
    }
    let base = |url: &str, extra: Vec<String>| {
        let mut args: Vec<String> = ["--silent", "--show-error", "--max-time", "10", "--proto", "=https,http"].map(String::from).to_vec();
        args.extend(extra);
        args.extend(["--url".to_string(), url.to_string()]);
        args
    };
    let text = phone_text(level, r);
    let mut out = Vec::new();
    if let Some(url) = &s.ntfy {
        let priority = if level >= Level::Critical { "urgent" } else { "high" };
        out.push(base(url, vec![
            "--header".into(), format!("Title: jazari: disk {}", level.key()),
            "--header".into(), format!("Priority: {priority}"),
            "--data-raw".into(), text.clone(),
        ]));
    }
    if let Some(url) = &s.webhook {
        let body = json!({
            "level": level.key(),
            "used_pct": (r.used_pct() * 10.0).round() / 10.0,
            "free_gb": (r.free_gb() * 10.0).round() / 10.0,
            "text": text,
        });
        out.push(base(url, vec!["--header".into(), "Content-Type: application/json".into(), "--data-raw".into(), body.to_string()]));
    }
    out
}

// ---------- ballast ----------

/// Deletes the ballast at the emergency level or when it is turned off, and writes it when it is
/// set and space stays under the warning level with it in place.
fn keep_ballast(env: &Env, level: Level, t: &Thresholds, s: &Settings) {
    let have = std::fs::metadata(&env.ballast).map(|m| m.len()).ok();
    if level == Level::Emergency || (s.ballast == 0 && have.is_some()) {
        let _ = std::fs::remove_file(&env.ballast);
        return;
    }
    if s.ballast == 0 || have == Some(s.ballast) || level >= Level::Warning {
        return;
    }
    if have.is_some() {
        let _ = std::fs::remove_file(&env.ballast);
    }
    let Some(dir) = env.ballast.parent() else { return };
    let Some(r) = (env.measure)(dir) else { return };
    let after = Reading { available: r.available.saturating_sub(s.ballast), ..r };
    if t.level(&after) < Level::Warning {
        let _ = write_ballast(&env.ballast, s.ballast);
    }
}

/// Writes `bytes` of pseudo-random data, so the blocks are really allocated: not sparse, and not
/// shrunk by a compressing file system. Written under a temporary name, then renamed.
fn write_ballast(path: &Path, bytes: u64) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        let mut buf = vec![0u8; CHUNK];
        let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ u64::from(std::process::id());
        let mut left = bytes;
        while left > 0 {
            for word in buf.as_chunks_mut::<8>().0 {
                // xorshift64: never zero, so no block is all zeros.
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *word = state.to_le_bytes();
            }
            let n = left.min(CHUNK as u64) as usize;
            f.write_all(&buf[..n])?;
            left -= n as u64;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Where the ballast lives.
pub fn ballast_path() -> PathBuf {
    crate::data_dir().join("ballast")
}

// ---------- one watcher at a time ----------

fn pid_path(dir: &Path) -> PathBuf {
    dir.join("guard.pid")
}

/// Held while the watcher runs. The lock is on its own file, because Windows blocks reading a
/// locked file and `jazari watch disk` reads the pid file.
pub struct Lock {
    _file: std::fs::File,
    pid_file: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let ours = std::fs::read_to_string(&self.pid_file).ok().is_some_and(|s| s.trim() == std::process::id().to_string());
        if ours {
            let _ = std::fs::remove_file(&self.pid_file);
        }
    }
}

/// Takes the watcher lock in `dir` and writes this process's pid, replacing a stale pid file.
/// None when another watcher holds it.
pub fn acquire(dir: &Path) -> Option<Lock> {
    std::fs::create_dir_all(dir).ok()?;
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("guard.lock")).ok()?;
    file.try_lock().ok()?;
    let pid_file = pid_path(dir);
    std::fs::write(&pid_file, std::process::id().to_string()).ok()?;
    Some(Lock { _file: file, pid_file })
}

/// The running watcher's pid: the pid file's, when that process is still a jazari.
pub fn running_pid(dir: &Path, is_jazari: impl Fn(u32) -> bool) -> Option<u32> {
    std::fs::read_to_string(pid_path(dir)).ok()?.trim().parse().ok().filter(|p| is_jazari(*p))
}

/// The sessions to stop for an emergency on `full`: all of them when it is the home volume, whose
/// filling hangs the machine; otherwise only those working on a volume at the emergency level.
fn on_full_volume<'a>(sessions: &'a [Live], full: &Reading, t: &Thresholds, measure: &Measure) -> Vec<&'a Live> {
    sessions
        .iter()
        .filter(|s| full.system || measure(Path::new(&s.cwd)).is_some_and(|r| t.level(&r) == Level::Emergency))
        .collect()
}

/// Hooks fire after the process starts; this covers a slow start and clock rounding.
const START_SLACK_SECS: f64 = 120.0;

/// A process's name, executable and start time (Unix seconds).
/// A process's name, executable, command line and start time (Unix seconds).
struct Proc {
    name: String,
    exe: Option<PathBuf>,
    cmd: String,
    started: u64,
}

fn process(pid: u32) -> Option<Proc> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    let pid = Pid::from_u32(pid);
    let what = ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet).with_cmd(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, what);
    let p = sys.process(pid)?;
    let cmd = p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
    Some(Proc { name: p.name().to_string_lossy().into_owned(), exe: p.exe().map(Path::to_path_buf), cmd, started: p.start_time() })
}

impl Proc {
    fn is_claude(&self) -> bool {
        looks_like_claude(&self.name, self.exe.as_deref(), &self.cmd)
    }

    /// Claude Code, already running when the session's run started; a pid reused by a newer
    /// process fails this.
    fn is_session(&self, since: f64) -> bool {
        self.is_claude() && self.started as f64 <= since + START_SLACK_SECS
    }
}

/// Whether the pid is a Claude Code process.
pub(crate) fn is_claude_process(pid: u32) -> bool {
    process(pid).is_some_and(|p| p.is_claude())
}

fn is_jazari(pid: u32) -> bool {
    process(pid).is_some_and(|p| p.name.to_lowercase().contains("jazari"))
}

/// Claude Code runs as `claude`, as `node` running Claude Code's script (npm installs), or as a
/// binary named after its version inside a `claude` folder (native installs).
pub(crate) fn looks_like_claude(name: &str, exe: Option<&Path>, cmd: &str) -> bool {
    let name = name.to_lowercase();
    let name = name.trim_end_matches(".exe");
    name.contains("claude")
        || (name == "node" && cmd.to_lowercase().contains("claude"))
        || exe.is_some_and(|e| e.to_string_lossy().to_lowercase().contains("claude"))
}

/// Ends the session's Claude Code process if it is still that process; true when it was told to.
pub(crate) fn end_session(pid: u32, since: f64) -> bool {
    pid > 1 && pid != std::process::id() && process(pid).is_some_and(|p| p.is_session(since)) && terminate(pid)
}

#[cfg(unix)]
fn terminate(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: kill only sends a signal; the pid was checked to be a Claude Code process.
    pid > 1 && unsafe { libc::kill(pid, libc::SIGTERM) } == 0
}

#[cfg(not(unix))]
fn terminate(pid: u32) -> bool {
    std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Sends SIGINT to the session's Claude Code process if it is still that process; true when sent.
pub(crate) fn interrupt_session(pid: u32, since: f64) -> bool {
    pid > 1 && pid != std::process::id() && process(pid).is_some_and(|p| p.is_session(since)) && sigint(pid)
}

/// Starts the watcher, detached, unless one is already running.
pub fn ensure_running() {
    if running_pid(&crate::claude_data_dir(), is_jazari).is_some() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = crate::hook::detached(std::process::Command::new(exe).arg("guard")).spawn();
    }
}

#[cfg(unix)]
fn sigint(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: kill only sends a signal; the pid was checked to be a Claude Code process.
    pid > 1 && unsafe { libc::kill(pid, libc::SIGINT) } == 0
}

/// Elsewhere sessions are only warned.
#[cfg(not(unix))]
fn sigint(_: u32) -> bool {
    false
}

impl Env {
    fn real() -> Self {
        let dir = crate::claude_data_dir();
        let mut sessions = std::collections::HashMap::new();
        for ev in crate::jsonl::JsonlTail::new(dir.join("events.1.jsonl")).read_new() {
            crate::events::apply(&mut sessions, &ev);
        }
        let mut tail = crate::jsonl::JsonlTail::new(dir.join("events.jsonl"));
        let mut sys = sysinfo::System::new();
        Env {
            now: Box::new(crate::now),
            settings: Box::new(|| (crate::disk::Config::load().thresholds, Settings::load())),
            sessions: Box::new(move || {
                for ev in tail.read_new() {
                    crate::events::apply(&mut sessions, &ev);
                }
                crate::app::mark_exited(&mut sessions, &mut sys);
                sessions.retain(|_, s| s.status != crate::model::Status::Ended);
                live_sessions(&sessions)
            }),
            measure: Box::new(crate::disk::measure),
            alert: Box::new(|title, body| {
                crate::alerts::attention_sound();
                crate::alerts::notify(title, body);
            }),
            curl: Box::new(|args| {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let _ = crate::alerts::detached("curl", &args);
            }),
            clean: Box::new(crate::clean::maybe_start),
            pressure: Box::new(|| {
                let load = crate::pressure::Load::read()?;
                Some((crate::pressure::Limits::load().level(&load), load.describe()))
            }),
            focus: Box::new(crate::focus::maybe_ask),
            suggest: Box::new(|| {
                let items = crate::clean::plan(&crate::clean::Env::real());
                let mut out: Vec<(String, u64)> = items.into_iter().filter(|i| matches!(i.tier, crate::clean::Tier::A | crate::clean::Tier::B)).map(|i| (i.what, i.bytes)).collect();
                out.sort_by_key(|i| std::cmp::Reverse(i.1));
                out
            }),
            is_claude: Box::new(|pid, since| process(pid).is_some_and(|p| p.is_session(since))),
            interrupt: Box::new(|pid, id| {
                let a = crate::act::Action::new(crate::act::Kind::Interrupt, id).detail("disk at the emergency level").on_its_own(true);
                crate::act::run(&a, || if sigint(pid) { Ok(()) } else { anyhow::bail!("the signal wasn't delivered") }).is_ok()
            }),
            halted: Box::new(crate::disk::log_halt),
            ballast: ballast_path(),
            resume_level: Box::new(|| if crate::act::paused() { None } else { crate::usage_guard::resume_level() }),
            usage: Box::new(|| crate::usage_guard::newest_reading(&crate::statusline::status_dir())),
            is_teammate: Box::new(|s| {
                s.transcript.as_ref().is_some_and(|p| {
                    let mut r = crate::transcript::TranscriptReader::new(p.clone());
                    r.poll();
                    r.stats().teammate.is_some()
                })
            }),
            resume: Box::new(resume_session),
            resumed: Box::new(crate::usage_guard::log_resumed),
            facts: Box::new(|s, stop| crate::after_reset::facts(&s.id, s.transcript.as_deref(), s.lead, stop)),
            planned: Box::new(crate::after_reset::log_plan),
            fresh: Box::new(crate::after_reset::start_fresh),
            account: Box::new(crate::after_reset::usable_account),
            builder: Box::new(crate::channel::builder_round_now),
        }
    }
}

/// The sessions that have not ended, as the watcher sees them. The watcher builds them from the
/// whole hook log when it starts, so a stop at the usage limit whose reset passed while no watcher
/// ran is still found, and one that the log shows as resumed is not woken again.
fn live_sessions(sessions: &std::collections::HashMap<String, crate::model::Session>) -> Vec<Live> {
    sessions
        .values()
        .filter(|s| s.status != crate::model::Status::Ended)
        .map(|s| Live {
            id: s.id.clone(),
            cwd: s.cwd.clone(),
            pid: s.pid,
            since: s.run_started.max(s.started),
            limit: s.waits_for_reset().copied(),
            plan: s.resume_plan().cloned(),
            transcript: s.transcript_path.clone(),
            lead: !s.teammates.is_empty(),
        })
        .collect()
}

/// Holds the note for the session, then wakes it; the note goes when the wake-up didn't reach
/// it. The action log records each wake-up.
fn resume_session(id: &str, stop: &crate::usage_guard::LimitStop, handoff_first: Option<f64>) -> crate::channel::Woke {
    use crate::channel::Woke;
    let a = crate::act::Action::new(crate::act::Kind::Message, id).detail(format!("go on after the usage reset ({})", stop.describe())).on_its_own(true);
    if crate::act::check(&a).is_err() {
        return Woke::Unreachable;
    }
    if let Err(e) = crate::usage_guard::hold_note(id, stop, handoff_first) {
        crate::act::record(&a, "failed", &format!("couldn't keep the note: {e}"));
        return Woke::Unreachable;
    }
    let woke = crate::channel::wake_with(id, crate::usage_guard::WAKE_TEXT);
    match woke {
        Woke::Sent => crate::act::record(&a, "done", ""),
        Woke::NotIdle => crate::usage_guard::drop_note(id),
        Woke::Unreachable => {
            crate::usage_guard::drop_note(id);
            crate::act::record(&a, "failed", "no idle session with a socket to wake");
        }
    }
    woke
}

/// `jazari guard`: runs the watcher until no session has run for ten minutes.
pub fn run() -> anyhow::Result<()> {
    let Some(_lock) = acquire(&crate::claude_data_dir()) else { return Ok(()) };
    let mut env = Env::real();
    let mut w = Watcher::default();
    let mut carry = crate::carry::Watch::default();
    let exe = std::env::current_exe().ok();
    let built = exe.as_deref().and_then(binary_stamp);
    while w.tick(&mut env) {
        carry.tick(crate::now());
        std::thread::sleep(EVERY);
        // After an update, the next hook starts the watcher again from the new binary.
        if replaced(built, exe.as_deref().and_then(binary_stamp)) {
            break;
        }
    }
    Ok(())
}

/// The modified time and the size of the binary at `path`.
fn binary_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Whether the binary changed since the watcher started. A watcher runs as long as any session
/// runs, so without this check it would keep the code of the version that started it. A binary
/// that can't be read now (in the middle of an update) is no change yet.
fn replaced(started: Option<(std::time::SystemTime, u64)>, now: Option<(std::time::SystemTime, u64)>) -> bool {
    matches!((started, now), (Some(a), Some(b)) if a != b)
}

/// What `jazari watch disk` shows about the watcher.
pub struct Status {
    pub pid: Option<u32>,
    pub settings: Settings,
    /// The ballast file's size now.
    pub ballast_on_disk: Option<u64>,
}

pub fn status() -> Status {
    Status {
        pid: running_pid(&crate::claude_data_dir(), is_jazari),
        settings: Settings::load(),
        ballast_on_disk: std::fs::metadata(ballast_path()).map(|m| m.len()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// A 1 TB disk at `p` percent full.
    fn pct(p: f64) -> Reading {
        let total = 1_000_000_000_000u64;
        Reading { system: true, path: "/x".into(), total, available: (total as f64 * (100.0 - p) / 100.0) as u64 }
    }

    /// What a fake environment saw the watcher do.
    #[derive(Default)]
    struct Seen {
        alerts: Vec<String>,
        curls: Vec<Vec<String>>,
        cleans: Vec<Level>,
        interrupts: Vec<u32>,
        halted: Vec<String>,
        /// Checks that may ask the founder to close apps.
        focus: usize,
        /// Sessions woken after the usage reset.
        woken: Vec<String>,
        /// (session, outcome) of each stop handled after its reset.
        resumed: Vec<(String, String)>,
        /// The context figure of each woken session's handoff-first note.
        firsts: Vec<Option<f64>>,
        /// (session, plan) of each plan logged.
        planned: Vec<(String, String)>,
        /// (old session, handoff, account) of each new session started.
        fresh: Vec<(String, String, Option<String>)>,
        /// The handoff of each `fresh` outcome.
        handoffs: Vec<Option<String>>,
    }

    struct Fake {
        now: Rc<Cell<f64>>,
        disk: Rc<RefCell<Reading>>,
        sessions: Rc<RefCell<Vec<Live>>>,
        settings: Rc<RefCell<Settings>>,
        seen: Rc<RefCell<Seen>>,
        /// Pressure readings still to come, last first.
        pressure: Rc<RefCell<Vec<(crate::pressure::Level, String)>>>,
        /// The resume's level; None is off.
        resume_level: Rc<Cell<Option<u32>>>,
        usage: Rc<RefCell<Option<crate::model::StatusSnapshot>>>,
        /// What a wake-up does.
        woke: Rc<Cell<crate::channel::Woke>>,
        /// The handoff level from the settings: tokens of context left.
        handoff_left: Rc<Cell<u64>>,
        /// Each session's context percent, of a 1,000,000-token window.
        context: Rc<RefCell<std::collections::HashMap<String, f64>>>,
        /// Each session's saved handoff.
        saved: Rc<RefCell<std::collections::HashMap<String, String>>>,
        /// Whether a new session can start.
        fresh_ok: Rc<Cell<bool>>,
        /// Another saved account that can take work now.
        account: Rc<RefCell<Option<crate::after_reset::Account>>>,
        /// How often the builder's round ran.
        builder: Rc<Cell<usize>>,
    }

    fn fake(ballast: PathBuf) -> (Fake, Env) {
        let f = Fake {
            now: Rc::new(Cell::new(0.0)),
            disk: Rc::new(RefCell::new(pct(50.0))),
            sessions: Rc::new(RefCell::new(Vec::new())),
            settings: Rc::new(RefCell::new(Settings::default())),
            seen: Rc::new(RefCell::new(Seen::default())),
            pressure: Rc::new(RefCell::new(Vec::new())),
            resume_level: Rc::new(Cell::new(Some(90))),
            usage: Rc::new(RefCell::new(None)),
            woke: Rc::new(Cell::new(crate::channel::Woke::Sent)),
            handoff_left: Rc::new(Cell::new(200_000)),
            context: Rc::new(RefCell::new(std::collections::HashMap::new())),
            saved: Rc::new(RefCell::new(std::collections::HashMap::new())),
            fresh_ok: Rc::new(Cell::new(true)),
            account: Rc::new(RefCell::new(None)),
            builder: Rc::new(Cell::new(0)),
        };
        let builder = f.builder.clone();
        let (handoff_left, context, saved, fresh_ok, account) = (f.handoff_left.clone(), f.context.clone(), f.saved.clone(), f.fresh_ok.clone(), f.account.clone());
        let (s9, s10) = (f.seen.clone(), f.seen.clone());
        let p = f.pressure.clone();
        let (level, usage, woke, s7, s8) = (f.resume_level.clone(), f.usage.clone(), f.woke.clone(), f.seen.clone(), f.seen.clone());
        let names = |pid: u32| match pid {
            100 => Some("claude"),
            200 => Some("node"),
            300 => Some("python3"),
            400 => Some("2.1.0"),
            500 => Some("claude"),
            _ => None,
        };
        let (now, disk, sessions, settings) = (f.now.clone(), f.disk.clone(), f.sessions.clone(), f.settings.clone());
        let (s1, s2, s3, s4, s5, s6) = (f.seen.clone(), f.seen.clone(), f.seen.clone(), f.seen.clone(), f.seen.clone(), f.seen.clone());
        let env = Env {
            now: Box::new(move || now.get()),
            settings: Box::new(move || (Thresholds::default(), settings.borrow().clone())),
            sessions: Box::new(move || sessions.borrow().clone()),
            measure: Box::new(move |p| Some(Reading { system: true, path: p.to_path_buf(), ..disk.borrow().clone() })),
            alert: Box::new(move |title, _| s1.borrow_mut().alerts.push(title.to_string())),
            curl: Box::new(move |args| s2.borrow_mut().curls.push(args.to_vec())),
            clean: Box::new(move |l| s3.borrow_mut().cleans.push(l)),
            pressure: Box::new(move || p.borrow_mut().pop()),
            focus: Box::new(move || s6.borrow_mut().focus += 1),
            suggest: Box::new(|| vec![("Docker build cache".into(), 30_000_000_000), ("npm cache".into(), 7_200_000_000)]),
            is_claude: Box::new(move |pid, since| since >= 0.0 && names(pid).is_some_and(|n| looks_like_claude(n, None, "node /usr/local/bin/claude"))),
            interrupt: Box::new(move |pid, _| {
                s4.borrow_mut().interrupts.push(pid);
                true
            }),
            halted: Box::new(move |id, _| s5.borrow_mut().halted.push(id.to_string())),
            ballast,
            resume_level: Box::new(move || level.get()),
            usage: Box::new(move || usage.borrow().clone()),
            is_teammate: Box::new(|s| s.id.starts_with("mate")),
            resume: Box::new(move |id, _, first| {
                let w = woke.get();
                if w == crate::channel::Woke::Sent {
                    s7.borrow_mut().woken.push(id.to_string());
                    s7.borrow_mut().firsts.push(first);
                }
                w
            }),
            resumed: Box::new(move |id, _, outcome, handoff| {
                let mut seen = s8.borrow_mut();
                seen.resumed.push((id.to_string(), outcome.to_string()));
                if outcome == "fresh" {
                    seen.handoffs.push(handoff.map(String::from));
                }
            }),
            facts: Box::new(move |s, _| {
                let pct = context.borrow().get(&s.id).copied();
                crate::after_reset::Facts {
                    context_pct: pct,
                    context_left: pct.map(|p| ((100.0 - p) * 10_000.0) as u64),
                    handoff_left: handoff_left.get(),
                    handoff: saved.borrow().get(&s.id).cloned(),
                    lead: s.lead,
                }
            }),
            planned: Box::new(move |id, p| s9.borrow_mut().planned.push((id.to_string(), p.describe(id)))),
            fresh: Box::new(move |id, h, account| {
                if fresh_ok.get() {
                    s10.borrow_mut().fresh.push((id.to_string(), h.to_string(), account.map(String::from)));
                }
                fresh_ok.get()
            }),
            account: Box::new(move || account.borrow().clone()),
            builder: Box::new(move || builder.set(builder.get() + 1)),
        };
        (f, env)
    }

    #[test]
    fn the_builder_round_runs_while_sessions_run() {
        let dir = std::env::temp_dir().join(format!("jazari-watch-builder-{}", std::process::id()));
        let (f, mut env) = fake(dir.join("ballast"));
        let mut w = Watcher::default();
        w.tick(&mut env);
        assert_eq!(f.builder.get(), 0, "no session, no round");
        f.sessions.borrow_mut().push(live("s1", Some(10)));
        w.tick(&mut env);
        assert_eq!(f.builder.get(), 1);
    }

    #[test]
    fn the_watcher_stops_after_its_binary_changed() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        let later = t + std::time::Duration::from_secs(60);
        assert!(!replaced(Some((t, 10)), Some((t, 10))));
        assert!(replaced(Some((t, 10)), Some((later, 10))), "a newer binary");
        assert!(replaced(Some((t, 10)), Some((t, 11))), "another size");
        assert!(!replaced(Some((t, 10)), None), "in the middle of an update");
        assert!(!replaced(None, Some((t, 10))));
    }

    fn live(id: &str, pid: Option<u32>) -> Live {
        Live { id: id.into(), cwd: format!("/p/{id}"), pid, since: 0.0, limit: None, plan: None, transcript: None, lead: false }
    }

    /// A session that stopped at the 5-hour window resetting at `reset` and waits at its prompt.
    fn stopped(id: &str, reset: f64) -> Live {
        let limit = crate::usage_guard::LimitStop { kind: crate::usage_guard::Kind::FiveHour, resets_at: reset, at: reset - 3600.0 };
        Live { limit: Some(limit), ..live(id, Some(100)) }
    }

    fn usage(five: (f64, f64), seven: (f64, f64)) -> Option<crate::model::StatusSnapshot> {
        let w = |(p, r): (f64, f64)| crate::model::RateWindow { used_pct: p, resets_at: Some(r) };
        Some(crate::model::StatusSnapshot { ts: 0.0, five_hour: Some(w(five)), seven_day: Some(w(seven)), ..Default::default() })
    }

    #[test]
    fn a_watcher_that_starts_after_the_reset_finds_the_stop_in_the_log_and_skips_ended_sessions() {
        let stop = json!({"hook_event_name": crate::usage_guard::STOP_EVENT, "window": "five_hour", "resets_at": 10_000.0});
        let log = |id: &str, tail: &[Value]| {
            let mut evs = vec![json!({"hook_event_name": "SessionStart", "source": "startup", "pid": 100}), json!({"hook_event_name": "UserPromptSubmit"}), stop.clone(), json!({"hook_event_name": "Stop"})];
            evs.extend(tail.iter().cloned());
            evs.into_iter().enumerate().map(|(i, mut e)| {
                e["session_id"] = json!(id);
                e["ts"] = json!(1000.0 + i as f64 * 10.0);
                e
            }).collect::<Vec<Value>>()
        };
        let resumed = json!({"hook_event_name": crate::usage_guard::RESUMED_EVENT, "window": "five_hour", "resets_at": 10_000.0, "outcome": "sent"});
        let mut map = std::collections::HashMap::new();
        for ev in [log("waiting", &[]), log("ended", &[json!({"hook_event_name": "SessionEnd"})]), log("done", &[resumed])].concat() {
            crate::events::apply(&mut map, &ev);
        }
        let live = live_sessions(&map);
        let ids = |f: fn(&Live) -> bool| { let mut v: Vec<String> = live.iter().filter(|s| f(s)).map(|s| s.id.clone()).collect(); v.sort(); v };
        assert_eq!(ids(|_| true), ["done", "waiting"], "an ended session is skipped");
        assert_eq!(ids(|s| s.limit.is_some()), ["waiting"], "a stop already handled is not handled again");

        // A fresh watcher, long after the reset, wakes it once.
        let (f, mut env) = fake(temp("resume-restart").join("ballast"));
        f.sessions.borrow_mut().extend(live);
        f.now.set(50_000.0);
        let mut w = Watcher::default();
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().woken, ["waiting"]);
    }

    #[test]
    fn near_the_context_limit_a_saved_handoff_starts_a_fresh_session_after_the_reset() {
        let (f, mut env) = fake(temp("resume-fresh").join("ballast"));
        let reset = 10_000.0;
        f.sessions.borrow_mut().extend([stopped("full", reset), stopped("nohandoff", reset), stopped("light", reset)]);
        f.context.borrow_mut().extend([("full".to_string(), 87.0), ("nohandoff".to_string(), 85.0), ("light".to_string(), 40.0)]);
        f.saved.borrow_mut().extend([("full".to_string(), "h-full".to_string()), ("light".to_string(), "h-light".to_string())]);
        let mut w = Watcher::default();
        // Before the reset: each plan is chosen and logged once, and nothing happens yet.
        f.now.set(reset - 600.0);
        w.tick(&mut env);
        w.tick(&mut env);
        {
            let seen = f.seen.borrow();
            let mut planned: Vec<String> = seen.planned.iter().map(|(id, p)| format!("{id}: {p}")).collect();
            planned.sort();
            assert_eq!(planned.len(), 3, "{planned:?}");
            assert!(planned[0].starts_with("full: starts a fresh session for full at ") && planned[0].ends_with("(context 87%) from h-full"), "{planned:?}");
            assert!(planned[1].starts_with("light: continues light at "), "{planned:?}");
            assert!(planned[2].starts_with("nohandoff: continues nohandoff at ") && planned[2].contains("handoff first (context 85%)"), "{planned:?}");
            assert!(seen.woken.is_empty() && seen.fresh.is_empty());
        }
        f.now.set(reset + 120.0);
        w.tick(&mut env);
        w.tick(&mut env);
        let seen = f.seen.borrow();
        assert_eq!(seen.fresh, [("full".to_string(), "h-full".to_string(), None)], "one new session, from the saved handoff, on the user's own account");
        assert_eq!(seen.handoffs, [Some("h-full".to_string())]);
        let mut woken: Vec<(String, Option<f64>)> = seen.woken.iter().cloned().zip(seen.firsts.iter().copied()).collect();
        woken.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(woken, [("light".to_string(), None), ("nohandoff".to_string(), Some(85.0))], "the handoff stays a fallback; without one the note asks for it");
        let mut outcomes: Vec<String> = seen.resumed.iter().map(|(id, o)| format!("{id} {o}")).collect();
        outcomes.sort();
        assert_eq!(outcomes, ["full fresh", "light sent", "nohandoff sent"]);
    }

    #[test]
    fn with_another_account_only_a_fresh_session_starts_before_the_reset() {
        let (f, mut env) = fake(temp("resume-account").join("ballast"));
        let reset = 10_000.0;
        *f.account.borrow_mut() = Some(crate::after_reset::Account { id: "work".into(), name: "Work".into() });
        f.sessions.borrow_mut().extend([stopped("full", reset), stopped("light", reset)]);
        f.context.borrow_mut().extend([("full".to_string(), 87.0), ("light".to_string(), 40.0)]);
        f.saved.borrow_mut().extend([("full".to_string(), "h-full".to_string()), ("light".to_string(), "h-light".to_string())]);
        let mut w = Watcher::default();
        f.now.set(reset - 3000.0);
        w.tick(&mut env);
        w.tick(&mut env);
        let seen = f.seen.borrow();
        assert!(seen.planned.iter().any(|(id, p)| id == "full" && p == "starts a fresh session for full now on Work (context 87%) from h-full"), "{:?}", seen.planned);
        assert_eq!(seen.fresh, [("full".to_string(), "h-full".to_string(), Some("work".to_string()))]);
        assert!(seen.woken.is_empty(), "a session that continues in place waits for the reset");
    }

    #[test]
    fn a_fresh_session_on_another_account_that_cannot_start_waits_for_the_reset() {
        let (f, mut env) = fake(temp("resume-account-fail").join("ballast"));
        let reset = 10_000.0;
        *f.account.borrow_mut() = Some(crate::after_reset::Account { id: "work".into(), name: "Work".into() });
        f.sessions.borrow_mut().push(stopped("full", reset));
        f.context.borrow_mut().insert("full".into(), 92.0);
        f.saved.borrow_mut().insert("full".into(), "h-full".into());
        f.fresh_ok.set(false);
        let mut w = Watcher::default();
        f.now.set(reset - 3000.0);
        w.tick(&mut env);
        assert!(f.seen.borrow().woken.is_empty() && f.seen.borrow().resumed.is_empty(), "no wake-up before the reset");
        f.fresh_ok.set(true);
        f.now.set(reset + 120.0);
        w.tick(&mut env);
        let seen = f.seen.borrow();
        assert!(seen.fresh.is_empty(), "a failed start is not tried again");
        assert_eq!(seen.woken, ["full"]);
    }

    #[test]
    fn the_handoff_level_from_the_settings_decides_and_a_team_lead_stays() {
        let (f, mut env) = fake(temp("resume-level").join("ballast"));
        let reset = 10_000.0;
        f.handoff_left.set(100_000);
        let lead = Live { lead: true, ..stopped("lead", reset) };
        f.sessions.borrow_mut().extend([stopped("s1", reset), lead]);
        f.context.borrow_mut().extend([("s1".to_string(), 87.0), ("lead".to_string(), 95.0)]);
        f.saved.borrow_mut().extend([("s1".to_string(), "h1".to_string()), ("lead".to_string(), "h2".to_string())]);
        let mut w = Watcher::default();
        f.now.set(reset + 120.0);
        w.tick(&mut env);
        let seen = f.seen.borrow();
        assert!(seen.fresh.is_empty(), "130,000 tokens left is more than the level, and a lead keeps its team");
        let mut woken = seen.woken.clone();
        woken.sort();
        assert_eq!(woken, ["lead", "s1"]);
    }

    #[test]
    fn a_fresh_session_that_cannot_start_falls_back_to_waking_the_old_one() {
        let (f, mut env) = fake(temp("resume-nofresh").join("ballast"));
        f.sessions.borrow_mut().push(stopped("full", 10_000.0));
        f.context.borrow_mut().insert("full".into(), 92.0);
        f.saved.borrow_mut().insert("full".into(), "h-full".into());
        f.fresh_ok.set(false);
        f.woke.set(crate::channel::Woke::NotIdle);
        let mut w = Watcher::default();
        f.now.set(20_000.0);
        w.tick(&mut env);
        f.fresh_ok.set(true);
        f.woke.set(crate::channel::Woke::Sent);
        w.tick(&mut env);
        let seen = f.seen.borrow();
        assert!(seen.fresh.is_empty(), "a failed start is not tried again");
        assert_eq!((seen.woken.as_slice(), seen.firsts.as_slice()), (["full".to_string()].as_slice(), [None].as_slice()));
        assert_eq!(seen.resumed, [("full".to_string(), "sent".to_string())]);
    }

    #[test]
    fn a_plan_that_the_log_shows_is_not_logged_again() {
        let (f, mut env) = fake(temp("resume-logged").join("ballast"));
        let stop = stopped("s1", 10_000.0);
        let plan = crate::after_reset::Plan { stop: stop.limit.unwrap(), how: crate::after_reset::How::Continue, context_pct: None, account: None };
        f.sessions.borrow_mut().push(Live { plan: Some(plan), ..stop });
        let mut w = Watcher::default();
        f.now.set(5_000.0);
        w.tick(&mut env);
        assert!(f.seen.borrow().planned.is_empty());
    }

    #[test]
    fn a_session_stopped_at_the_limit_is_woken_once_after_the_reset() {
        let (f, mut env) = fake(temp("resume-once").join("ballast"));
        let reset = 10_000.0;
        *f.usage.borrow_mut() = usage((99.0, reset), (50.0, 900_000.0));
        f.sessions.borrow_mut().extend([stopped("lead", reset), live("other", Some(100))]);
        let mut w = Watcher::default();
        f.now.set(reset - 60.0);
        w.tick(&mut env);
        assert!(f.seen.borrow().woken.is_empty(), "before the reset");
        for t in [reset + 120.0, reset + 140.0, reset + 160.0] {
            f.now.set(t);
            w.tick(&mut env);
        }
        let seen = f.seen.borrow();
        assert_eq!(seen.woken, ["lead"], "one wake-up per stop, and none for a session that didn't stop");
        assert_eq!(seen.resumed, [("lead".to_string(), "sent".to_string())]);
    }

    #[test]
    fn no_wake_up_while_the_usage_is_still_high() {
        let (f, mut env) = fake(temp("resume-high").join("ballast"));
        let (reset, week) = (10_000.0, 50_000.0);
        // The 7-day window is near its limit too.
        *f.usage.borrow_mut() = usage((99.0, reset), (95.0, week));
        f.sessions.borrow_mut().push(stopped("lead", reset));
        let mut w = Watcher::default();
        f.now.set(reset + 600.0);
        w.tick(&mut env);
        assert!(f.seen.borrow().woken.is_empty());
        f.now.set(week + 120.0);
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().woken, ["lead"], "after the 7-day reset too");
    }

    #[test]
    fn a_teams_lead_is_woken_and_its_teammates_are_left_to_it() {
        let (f, mut env) = fake(temp("resume-team").join("ballast"));
        let reset = 10_000.0;
        f.sessions.borrow_mut().extend([stopped("lead", reset), stopped("mate-1", reset), stopped("mate-2", reset)]);
        let mut w = Watcher::default();
        f.now.set(reset + 120.0);
        w.tick(&mut env);
        w.tick(&mut env);
        let seen = f.seen.borrow();
        assert_eq!(seen.woken, ["lead"]);
        let mut outcomes: Vec<String> = seen.resumed.iter().map(|(id, o)| format!("{id} {o}")).collect();
        outcomes.sort();
        assert_eq!(outcomes, ["lead sent", "mate-1 teammate", "mate-2 teammate"]);
    }

    #[test]
    fn the_setting_turns_the_wake_up_off() {
        let (f, mut env) = fake(temp("resume-off").join("ballast"));
        f.resume_level.set(None);
        f.sessions.borrow_mut().push(stopped("lead", 10_000.0));
        let mut w = Watcher::default();
        f.now.set(20_000.0);
        w.tick(&mut env);
        assert!(f.seen.borrow().woken.is_empty() && f.seen.borrow().resumed.is_empty());
    }

    #[test]
    fn a_working_session_is_tried_again_and_an_unreachable_one_is_given_up() {
        let (f, mut env) = fake(temp("resume-busy").join("ballast"));
        f.sessions.borrow_mut().push(stopped("lead", 10_000.0));
        let mut w = Watcher::default();
        f.now.set(20_000.0);
        f.woke.set(crate::channel::Woke::NotIdle);
        w.tick(&mut env);
        assert!(f.seen.borrow().resumed.is_empty(), "not idle: tried at the next check");
        f.woke.set(crate::channel::Woke::Sent);
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().woken, ["lead"]);

        let (f, mut env) = fake(temp("resume-gone").join("ballast"));
        f.sessions.borrow_mut().push(stopped("lead", 10_000.0));
        let mut w = Watcher::default();
        f.now.set(20_000.0);
        f.woke.set(crate::channel::Woke::Unreachable);
        w.tick(&mut env);
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().resumed, [("lead".to_string(), "unreachable".to_string())], "recorded once, never faked as sent");
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_level_is_announced_once_per_crossing_and_the_phone_only_from_warning() {
        let (f, mut env) = fake(temp("levels").join("ballast"));
        *f.settings.borrow_mut() = Settings { ntfy: Some("https://ntfy.sh/t".into()), ..Settings::default() };
        f.sessions.borrow_mut().push(live("a", None));
        let mut w = Watcher::default();
        for p in [70.0, 80.0, 85.0, 90.0, 91.0, 95.0, 98.0, 98.5, 97.0, 95.5, 98.0] {
            *f.disk.borrow_mut() = pct(p);
            assert!(w.tick(&mut env));
        }
        let seen = f.seen.borrow();
        assert_eq!(seen.alerts, [
            "jazari · disk notice",
            "jazari · disk warning",
            "jazari · disk critical",
            "jazari · disk emergency",
            // 97 stays within 2 points of 98; 95.5 re-arms it.
            "jazari · disk emergency",
        ]);
        let phone: Vec<&str> = seen.curls.iter().map(|a| a.iter().find(|x| x.starts_with("Title:")).unwrap().as_str()).collect();
        assert_eq!(phone, ["Title: jazari: disk warning", "Title: jazari: disk critical", "Title: jazari: disk emergency", "Title: jazari: disk emergency"]);
        assert_eq!(seen.cleans.first(), Some(&Level::Warning), "cleanup starts from warning");
        assert_eq!(seen.cleans.len(), 8);
    }

    #[test]
    fn the_emergency_interrupts_live_claude_processes_once_per_crossing() {
        let (f, mut env) = fake(temp("stop").join("ballast"));
        *f.sessions.borrow_mut() = vec![
            live("claude", Some(100)),
            live("node", Some(200)),
            live("python", Some(300)),
            live("versioned-no-exe", Some(400)),
            live("no-pid", None),
            live("gone", Some(999)),
        ];
        let mut w = Watcher::default();
        *f.disk.borrow_mut() = pct(96.0);
        w.tick(&mut env);
        assert!(f.seen.borrow().interrupts.is_empty(), "critical only stops sessions through the hook");
        *f.disk.borrow_mut() = pct(98.5);
        w.tick(&mut env);
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().interrupts, [100, 200]);
        assert_eq!(f.seen.borrow().halted, ["claude", "node"]);
        // A session that starts during the emergency is interrupted once too.
        f.sessions.borrow_mut().push(live("late", Some(500)));
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().interrupts, [100, 200, 500]);
        // Within the hysteresis it is the same crossing; well below it, the next one interrupts again.
        *f.disk.borrow_mut() = pct(97.0);
        w.tick(&mut env);
        *f.disk.borrow_mut() = pct(98.5);
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().interrupts.len(), 3);
        *f.disk.borrow_mut() = pct(90.0);
        w.tick(&mut env);
        *f.disk.borrow_mut() = pct(98.5);
        w.tick(&mut env);
        assert_eq!(f.seen.borrow().interrupts, [100, 200, 500, 100, 200, 500]);
    }

    #[test]
    fn with_the_guard_off_the_emergency_warns_but_interrupts_nothing() {
        let (f, mut env) = fake(temp("guard-off").join("ballast"));
        *f.settings.borrow_mut() = Settings { guard_off: true, ..Settings::default() };
        *f.sessions.borrow_mut() = vec![live("claude", Some(100))];
        *f.disk.borrow_mut() = pct(98.5);
        Watcher::default().tick(&mut env);
        assert!(f.seen.borrow().interrupts.is_empty());
        assert!(!f.seen.borrow().alerts.is_empty());
        assert!(Settings::from_settings(Some(&serde_json::json!({ "guard": false }))).guard_off);
        assert!(!Settings::from_settings(Some(&serde_json::json!({}))).guard_off);
    }

    #[test]
    fn plausible_claude_code_process_names() {
        assert!(looks_like_claude("claude", None, ""));
        assert!(looks_like_claude("node.exe", None, "node C:\\npm\\node_modules\\@anthropic-ai\\claude-code\\cli.js"));
        assert!(!looks_like_claude("node", None, "node server.js"));
        assert!(looks_like_claude("2.1.0", Some(Path::new("/Users/me/.local/share/claude/versions/2.1.0")), ""));
        assert!(!looks_like_claude("2.1.0", None, ""));
        assert!(!looks_like_claude("python3", Some(Path::new("/usr/bin/python3")), ""));
    }

    #[test]
    fn the_ballast_is_deleted_at_emergency_and_written_again_below_warning() {
        let dir = temp("ballast");
        let path = dir.join("ballast");
        let (f, mut env) = fake(path.clone());
        let mut w = Watcher::default();
        f.sessions.borrow_mut().push(live("a", None));
        w.tick(&mut env);
        assert!(!path.exists(), "off by default");

        f.settings.borrow_mut().ballast = 3 * CHUNK as u64 + 5;
        w.tick(&mut env);
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len() as u64, 3 * CHUNK as u64 + 5);
        assert!(data.chunks(4096).all(|block| block.iter().any(|b| *b != 0)), "no block is all zeros");
        assert_ne!(data[..CHUNK / 2], data[CHUNK / 2..CHUNK], "not a repeated pattern");

        *f.disk.borrow_mut() = pct(98.5);
        w.tick(&mut env);
        assert!(!path.exists(), "deleted at emergency");
        *f.disk.borrow_mut() = pct(92.0);
        w.tick(&mut env);
        assert!(!path.exists(), "not written back at warning");
        *f.disk.borrow_mut() = pct(85.0);
        w.tick(&mut env);
        assert!(path.exists(), "written back below warning");

        // Not written when it would itself push the disk to warning.
        std::fs::remove_file(&path).unwrap();
        let total = 1_000_000_000_000u64;
        *f.disk.borrow_mut() = Reading { system: true, path: "/x".into(), total, available: 100_000_000_000 + 1_000_000 };
        w.tick(&mut env);
        assert!(!path.exists());

        // Turning it off deletes it.
        *f.disk.borrow_mut() = pct(50.0);
        w.tick(&mut env);
        assert!(path.exists());
        f.settings.borrow_mut().ballast = 0;
        w.tick(&mut env);
        assert!(!path.exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn one_watcher_holds_the_lock_and_a_stale_pid_file_is_replaced() {
        let dir = temp("lock");
        std::fs::write(pid_path(&dir), "999999").unwrap();
        // A pid that is gone or isn't jazari doesn't count as running.
        assert_eq!(running_pid(&dir, |_| false), None);
        assert_eq!(running_pid(&dir, |p| p == 999999), Some(999999));

        let lock = acquire(&dir).expect("the lock is free");
        let me = std::process::id();
        assert_eq!(running_pid(&dir, |p| p == me), Some(me), "the stale pid was replaced");
        assert!(acquire(&dir).is_none(), "a second watcher doesn't start");
        drop(lock);
        assert!(!pid_path(&dir).exists(), "the pid file goes with the watcher");
        assert!(acquire(&dir).is_some(), "free again");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn phone_payloads_carry_the_level_and_space_but_no_paths() {
        let s = Settings { ballast: 0, ntfy: Some("https://ntfy.sh/topic".into()), webhook: Some("https://example.com/hook".into()), guard_off: false };
        let r = Reading { system: true, path: "/Users/me/secret-project".into(), ..pct(91.04) };
        assert!(phone_requests(&s, Level::Notice, &r).is_empty());
        let reqs = phone_requests(&s, Level::Warning, &r);
        assert_eq!(reqs.len(), 2);
        let ntfy = &reqs[0];
        assert_eq!(ntfy[ntfy.len() - 2..], ["--url".to_string(), "https://ntfy.sh/topic".to_string()]);
        assert!(ntfy.contains(&"Priority: high".to_string()));
        let text = &ntfy[ntfy.iter().position(|a| a == "--data-raw").unwrap() + 1];
        assert_eq!(text, "jazari: disk warning, 91% full, 89.6 GB free");
        let hook = &reqs[1];
        let body: Value = serde_json::from_str(&hook[hook.iter().position(|a| a == "--data-raw").unwrap() + 1]).unwrap();
        assert_eq!(body, json!({ "level": "warning", "used_pct": 91.0, "free_gb": 89.6, "text": "jazari: disk warning, 91% full, 89.6 GB free" }));
        assert!(reqs.iter().flatten().all(|a| !a.contains("secret-project")));
        assert!(phone_requests(&s, Level::Emergency, &r)[0].contains(&"Priority: urgent".to_string()));
    }

    #[test]
    fn settings_parse_the_ballast_and_only_web_urls() {
        let s = Settings::from_settings(Some(&json!({ "ballast_gb": 2.5, "ntfy": "https://ntfy.sh/x", "webhook": "file:///etc/passwd" })));
        assert_eq!(s, Settings { ballast: 2_500_000_000, ntfy: Some("https://ntfy.sh/x".into()), webhook: None, guard_off: false });
        assert_eq!(Settings::from_settings(Some(&json!({ "ballast_gb": -1 }))), Settings::default());
        assert_eq!(Settings::from_settings(None), Settings::default());
    }

    #[test]
    fn the_watcher_exits_after_ten_idle_minutes() {
        let (f, mut env) = fake(temp("idle").join("ballast"));
        let mut w = Watcher::default();
        let at = |t: f64, w: &mut Watcher, env: &mut Env| {
            f.now.set(t);
            w.tick(env)
        };
        assert!(at(0.0, &mut w, &mut env));
        f.sessions.borrow_mut().push(live("a", None));
        assert!(at(300.0, &mut w, &mut env));
        f.sessions.borrow_mut().clear();
        assert!(at(600.0, &mut w, &mut env), "idle starts again when the last session ends");
        assert!(at(1199.0, &mut w, &mut env));
        assert!(!at(1200.0, &mut w, &mut env));
    }

    #[test]
    fn a_reused_pid_is_never_interrupted() {
        let p = |name: &str, started| Proc { name: name.into(), exe: None, cmd: format!("{name} /usr/local/lib/claude-code/cli.js"), started };
        assert!(p("claude", 1_000).is_session(1_010.0));
        assert!(p("node", 1_100).is_session(1_010.0), "within the start slack");
        assert!(!p("node", 5_000).is_session(1_010.0), "a newer process took the pid");
        assert!(!p("python", 1_000).is_session(1_010.0));
    }

    #[test]
    fn an_emergency_on_another_volume_stops_only_the_sessions_there() {
        let t = Thresholds::default();
        let sessions = vec![live("home", Some(1)), live("usb", Some(2))];
        let measure: Measure = Box::new(|p| {
            let full = p.ends_with("usb");
            let total = 500_000_000_000u64;
            Some(Reading { system: !full, path: p.to_path_buf(), total, available: if full { total / 100 } else { total / 2 } })
        });
        let usb = Reading { system: false, path: "/p/usb".into(), total: 500_000_000_000, available: 5_000_000_000 };
        let ids: Vec<&str> = on_full_volume(&sessions, &usb, &t, &measure).iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["usb"]);
        let home = Reading { system: true, ..usb };
        assert_eq!(on_full_volume(&sessions, &home, &t, &measure).len(), 2, "a full home volume stops every session");
    }

    #[test]
    fn a_warning_names_the_largest_things_to_free() {
        let r = pct(91.0);
        let free = vec![("Docker build cache".to_string(), 30_000_000_000), ("npm cache".to_string(), 7_200_000_000), ("Yarn cache".to_string(), 1)];
        let (_, body) = alert_text(Level::Warning, &r, &free);
        assert!(body.ends_with("Can be freed: Docker build cache 30.0 GB, npm cache 7.2 GB; open jazari, key D."), "{body}");
        assert!(!alert_text(Level::Notice, &r, &[]).1.contains("freed"));
    }

    #[test]
    fn memory_and_cpu_pressure_is_announced_once_per_rise() {
        use crate::pressure::Level as P;
        let dir = temp("pressure");
        let (f, mut env) = fake(dir.join("ballast"));
        let mut w = Watcher::default();
        let readings = [P::Strained, P::Strained, P::Critical, P::Critical, P::Ok, P::Strained];
        f.pressure.borrow_mut().extend(readings.iter().rev().map(|l| (*l, "memory 96% used".to_string())));
        for _ in readings {
            w.tick(&mut env);
        }
        let alerts = f.seen.borrow().alerts.clone();
        assert_eq!(alerts, ["jazari · machine strained", "jazari · machine critical", "jazari · machine strained"]);
        assert_eq!(f.seen.borrow().focus, 5, "every strained or critical check may ask to close apps; ok does not");
        std::fs::remove_dir_all(dir).ok();
    }
}
