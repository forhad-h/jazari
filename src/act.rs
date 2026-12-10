//! The gate every action jazari takes outside its own reports passes through: messages, stops and
//! interrupts sent to sessions, ending a session after a handoff, cleanups, setting changes and
//! updates.
//!
//! Each action is checked against the pause switch (`jazari watch pause`), dry runs (`JAZARI_DRY_RUN=1`)
//! and its repeat limit, then recorded in `actions.jsonl` with who asked for it, whether it ran,
//! failed or was refused. `jazari watch actions` shows the record.
//!
//! The jazari commands a Claude Code session runs are checked before they run too, by the
//! PreToolUse hook ([`hook_check`]): those that stop or end sessions, delete data, change a guard
//! or edit jazari's own files wait for the user's yes in Claude Code's permission prompt.

use clap::{Args, ValueEnum};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Who asked for an action.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// The user, in the dashboard.
    Dashboard,
    /// The user, running jazari in a terminal.
    Terminal,
    /// A Claude Code session ran jazari (its id, when known).
    Session(Option<String>),
    /// The background watcher, on its own.
    Watcher,
    /// A Claude Code hook.
    Hook,
    /// The founder, from the paired Telegram chat.
    Telegram,
}

impl Origin {
    pub fn key(&self) -> &'static str {
        match self {
            Origin::Dashboard => "dashboard",
            Origin::Terminal => "terminal",
            Origin::Session(_) => "session",
            Origin::Watcher => "watcher",
            Origin::Hook => "hook",
            Origin::Telegram => "telegram",
        }
    }

    /// The session that ran jazari, when a session did.
    pub fn session(&self) -> Option<&str> {
        match self {
            Origin::Session(id) => id.as_deref(),
            _ => None,
        }
    }
}

static ORIGIN: OnceLock<Origin> = OnceLock::new();

/// The Telegram origin, for a thread that acts for the paired chat.
pub static TELEGRAM: Origin = Origin::Telegram;

thread_local! {
    /// Who acts for this thread, when it is not who acts for the process: the supervisor's
    /// Telegram thread acts for the founder's chat, and the rest of the supervisor does not.
    static THREAD_ORIGIN: std::cell::Cell<Option<&'static Origin>> = const { std::cell::Cell::new(None) };
}

/// Fixes who is acting for the calling thread only.
pub fn set_thread_origin(o: &'static Origin) {
    THREAD_ORIGIN.with(|c| c.set(Some(o)));
}

/// Fixes who is acting for this process; set once, before the first action.
pub fn set_origin(o: Origin) {
    let _ = ORIGIN.set(o);
}

/// Who is acting: set by `main` for the dashboard, watcher and hooks, otherwise worked out on first
/// use from Claude Code's variables and the process tree.
pub fn origin() -> &'static Origin {
    if let Some(o) = THREAD_ORIGIN.with(|c| c.get()) {
        return o;
    }
    ORIGIN.get_or_init(detect)
}

fn detect() -> Origin {
    let env_id = std::env::var("CLAUDE_CODE_SESSION_ID").ok().filter(|s| !s.is_empty());
    // Variables can be dropped with `env -u`; a Claude Code process above this one can't.
    let ancestors = crate::context::ancestors();
    let inside = env_id.is_some()
        || std::env::var_os("CLAUDECODE").is_some()
        || ancestors.iter().skip(1).any(|pid| crate::watch::is_claude_process(*pid));
    if !inside {
        return Origin::Terminal;
    }
    let id = env_id.or_else(|| {
        let sessions = crate::live::load_sessions(true);
        crate::context::find_session(&sessions, None, None, &ancestors).ok().map(|s| s.id.clone())
    });
    Origin::Session(id)
}

/// What kind of action.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Message,
    Stop,
    Interrupt,
    EndSession,
    Clean,
    Setting,
    Update,
    Install,
    /// Starting a session: which prompts and skills it gets.
    Launch,
    /// Asking an app to quit to free memory, after the founder agreed.
    QuitApp,
    /// Opening an app again that jazari closed.
    OpenApp,
    /// Answering a build task's question from the dashboard, without the presence check.
    Answer,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Kind::Message => "message",
            Kind::Stop => "stop",
            Kind::Interrupt => "interrupt",
            Kind::EndSession => "end-session",
            Kind::Clean => "clean",
            Kind::Setting => "setting",
            Kind::Update => "update",
            Kind::Install => "install",
            Kind::Launch => "launch",
            Kind::QuitApp => "quit-app",
            Kind::OpenApp => "open-app",
            Kind::Answer => "answer",
        }
    }

    /// What doing it is called, for a dry run's "would …".
    fn verb(self) -> &'static str {
        match self {
            Kind::Message => "message",
            Kind::Stop => "stop",
            Kind::Interrupt => "interrupt",
            Kind::EndSession => "end",
            Kind::Clean => "remove",
            Kind::Setting => "change the setting",
            Kind::Update => "install",
            Kind::Install => "edit",
            Kind::Launch => "start",
            Kind::QuitApp => "quit",
            Kind::OpenApp => "open",
            Kind::Answer => "answer",
        }
    }

    /// Seconds before the same action may run again on the same target: a second Ctrl-C quits
    /// Claude Code, and two dashboards must not both interrupt.
    fn repeat_after(self) -> f64 {
        match self {
            Kind::Interrupt => 30.0,
            Kind::EndSession => 60.0,
            Kind::Stop => 5.0,
            _ => 0.0,
        }
    }
}

/// One action about to be taken.
#[derive(Clone, Debug)]
pub struct Action {
    pub kind: Kind,
    /// A session id, cleanup item id, setting key or file.
    pub target: String,
    pub detail: String,
    /// Started by jazari itself rather than asked for just now; `jazari watch pause` holds these.
    pub on_its_own: bool,
}

impl Action {
    pub fn new(kind: Kind, target: impl Into<String>) -> Self {
        Action { kind, target: target.into(), detail: String::new(), on_its_own: false }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = crate::hook::truncate(&detail.into(), 200);
        self
    }

    pub fn on_its_own(mut self, yes: bool) -> Self {
        self.on_its_own = yes;
        self
    }
}

fn dir() -> PathBuf {
    crate::data_dir()
}

fn dry_run() -> bool {
    std::env::var_os("JAZARI_DRY_RUN").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Checks the action, runs it, and records what happened.
pub fn run<T>(a: &Action, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    Gate::real().run(a, f)
}

/// Checks the action without running it; a refusal is recorded and returned as its reason.
pub fn check(a: &Action) -> Result<(), String> {
    Gate::real().check(a)
}

/// Records an action's outcome (`done`, `kept`, `failed`) after a [`check`].
pub fn record(a: &Action, outcome: &str, reason: &str) {
    Gate::real().record(a, outcome, reason);
}

/// The gate's surroundings, so tests use a scratch folder and a fixed clock.
struct Gate {
    dir: PathBuf,
    origin: Origin,
    now: f64,
    dry: bool,
}

impl Gate {
    fn real() -> Self {
        Gate { dir: dir(), origin: origin().clone(), now: crate::now(), dry: dry_run() }
    }

    fn run<T>(&self, a: &Action, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
        self.check(a).map_err(anyhow::Error::msg)?;
        match f() {
            Ok(v) => {
                self.record(a, "done", "");
                Ok(v)
            }
            Err(e) => {
                self.record(a, "failed", &e.to_string());
                Err(e)
            }
        }
    }

    fn check(&self, a: &Action) -> Result<(), String> {
        let refuse = |outcome: &str, why: String| {
            self.record(a, outcome, &why);
            Err(why)
        };
        if a.on_its_own && let Some(p) = paused_at(&self.dir, self.now) {
            return refuse("refused", format!("jazari is paused{} (`jazari watch resume` turns it back on)", p.until_label()));
        }
        if let Some(ago) = last_done(&self.dir, a, self.now).filter(|ago| *ago < a.kind.repeat_after()) {
            return refuse("refused", format!("already did this {ago:.0}s ago; wait {:.0}s", a.kind.repeat_after() - ago));
        }
        if self.dry {
            return refuse("dry-run", format!("dry run: would {} {}", a.kind.verb(), a.target));
        }
        Ok(())
    }

    fn record(&self, a: &Action, outcome: &str, reason: &str) {
        let mut entry = json!({
            "ts": self.now,
            "action": a.kind.key(),
            "target": a.target,
            "origin": self.origin.key(),
            "outcome": outcome,
        });
        if let Some(by) = self.origin.session() {
            entry["by"] = json!(by);
        }
        if a.on_its_own {
            entry["on_its_own"] = json!(true);
        }
        if !a.detail.is_empty() {
            entry["detail"] = json!(a.detail);
        }
        if !reason.is_empty() {
            entry["reason"] = json!(crate::hook::truncate(reason, 300));
        }
        let _ = append(&self.dir, &entry);
    }
}

// ---------- the record ----------

const LOG: &str = "actions.jsonl";
const MAX_LOG_BYTES: u64 = 2 << 20;
/// How much of the record's end is read to find recent actions.
const TAIL_BYTES: u64 = 256 << 10;

fn append(dir: &Path, entry: &Value) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let log = dir.join(LOG);
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(&log, dir.join("actions.1.jsonl"));
    }
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    // One write on an O_APPEND handle, so two jazari processes never interleave.
    std::fs::OpenOptions::new().create(true).append(true).open(log)?.write_all(&line)?;
    Ok(())
}

/// The last entries of the record, oldest first.
fn tail(dir: &Path) -> Vec<Value> {
    let Ok(mut file) = std::fs::File::open(dir.join(LOG)) else { return Vec::new() };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let lines = text.lines();
    // A read that starts mid-file starts mid-line.
    lines.skip(usize::from(start > 0)).filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Seconds since the same action last ran on the same target.
fn last_done(dir: &Path, a: &Action, now: f64) -> Option<f64> {
    if a.kind.repeat_after() <= 0.0 {
        return None;
    }
    tail(dir)
        .iter()
        .rev()
        .find(|e| e["action"] == a.kind.key() && e["target"] == a.target.as_str() && e["outcome"] == "done")
        .and_then(|e| e["ts"].as_f64())
        .map(|ts| (now - ts).max(0.0))
}

// ---------- pause ----------

#[derive(Debug, PartialEq)]
struct Pause {
    since: f64,
    until: Option<f64>,
}

impl Pause {
    fn until_label(&self) -> String {
        match self.until {
            Some(t) => format!(" until {}", fmt_time(t)),
            None => String::new(),
        }
    }
}

fn pause_path(dir: &Path) -> PathBuf {
    dir.join("paused.json")
}

fn paused_at(dir: &Path, now: f64) -> Option<Pause> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(pause_path(dir)).ok()?).ok()?;
    let p = Pause { since: v["since"].as_f64().unwrap_or(0.0), until: v["until"].as_f64() };
    p.until.is_none_or(|t| t > now).then_some(p)
}

/// Whether jazari holds everything it does on its own right now.
pub fn paused() -> bool {
    paused_at(&dir(), crate::now()).is_some()
}

/// `30m`, `2h`, `1d` or a bare number of minutes, in seconds.
fn parse_duration(s: &str) -> anyhow::Result<f64> {
    let s = s.trim();
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len()));
    let n: f64 = num.parse().map_err(|_| anyhow::anyhow!("expected a duration such as 30m, 2h or 1d, got {s:?}"))?;
    let secs = match unit {
        "s" => n,
        "" | "m" | "min" => n * 60.0,
        "h" => n * 3600.0,
        "d" => n * 86_400.0,
        _ => anyhow::bail!("expected a duration such as 30m, 2h or 1d, got {s:?}"),
    };
    anyhow::ensure!(secs > 0.0, "the duration must be more than zero");
    Ok(secs)
}

fn fmt_time(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

#[derive(Args)]
pub struct PauseArgs {
    /// How long to pause: 30m, 2h, 1d (default: until `jazari watch resume`).
    #[arg(long = "for", value_name = "DURATION")]
    duration: Option<String>,
}

/// Holds what jazari does on its own, for `duration` (30m, 2h, 1d) or until resumed; returns
/// " until <time>" or "".
pub fn pause(duration: Option<&str>) -> anyhow::Result<String> {
    pause_in(&dir(), "paused", duration)
}

/// Lifts a pause; false when jazari wasn't paused.
pub fn resume() -> anyhow::Result<bool> {
    resume_in(&dir(), "paused")
}

/// A pause kept in `folder` instead of jazari's own: the supervisor's pause is in its build
/// folder, so pausing product work leaves the guards for the founder's sessions as they are.
/// `setting` names it in the actions log.
pub fn pause_in(folder: &Path, setting: &str, duration: Option<&str>) -> anyhow::Result<String> {
    let now = crate::now();
    let until = duration.map(parse_duration).transpose()?.map(|d| now + d);
    let action = Action::new(Kind::Setting, setting).detail(until.map_or("until resumed".into(), fmt_time));
    run(&action, || {
        std::fs::create_dir_all(folder)?;
        std::fs::write(pause_path(folder), serde_json::to_vec(&json!({ "since": now, "until": until }))?)?;
        Ok(())
    })?;
    Ok(Pause { since: now, until }.until_label())
}

/// Lifts the pause in `folder`; false when there wasn't one.
pub fn resume_in(folder: &Path, setting: &str) -> anyhow::Result<bool> {
    if !paused_in(folder) {
        return Ok(false);
    }
    run(&Action::new(Kind::Setting, setting).detail("resumed"), || {
        std::fs::remove_file(pause_path(folder))?;
        Ok(())
    })?;
    Ok(true)
}

/// Whether the pause in `folder` holds right now.
pub fn paused_in(folder: &Path) -> bool {
    paused_at(folder, crate::now()).is_some()
}

/// `jazari watch pause`: hold what jazari does on its own.
pub fn run_pause(a: PauseArgs) -> anyhow::Result<()> {
    let label = pause(a.duration.as_deref())?;
    println!("Paused{label}: jazari won't interrupt or end sessions, clean up or update on its own.");
    println!("Warnings, the command check and anything you ask for still work. `jazari watch resume` turns it back on.");
    Ok(())
}

/// `jazari watch resume`: lift a pause.
pub fn run_resume() -> anyhow::Result<()> {
    if resume()? {
        println!("Resumed: jazari acts on its own again.");
    } else {
        println!("jazari isn't paused.");
    }
    Ok(())
}

// ---------- jazari watch actions ----------

#[derive(Clone, Copy, ValueEnum)]
pub enum Format {
    Table,
    Json,
}

#[derive(Args)]
pub struct ActionsArgs {
    /// How many of the latest actions to show.
    #[arg(short = 'n', long, default_value_t = 20)]
    limit: usize,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

/// `jazari watch actions`: what jazari did, refused or was paused for, newest last.
pub fn run_actions(a: ActionsArgs) -> anyhow::Result<()> {
    let entries = tail(&dir());
    let shown = &entries[entries.len().saturating_sub(a.limit)..];
    let pause = paused_at(&dir(), crate::now());
    match a.format {
        Format::Json => {
            let out = json!({
                "paused": pause.as_ref().map(|p| json!({ "since": p.since, "until": p.until })),
                "actions": shown,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Format::Table => {
            if let Some(p) = &pause {
                println!("Paused since {}{}. `jazari watch resume` turns it back on.\n", fmt_time(p.since), p.until_label());
            }
            if shown.is_empty() {
                println!("No actions recorded yet.");
            }
            for e in shown {
                let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
                let who = match e["by"].as_str() {
                    Some(id) => format!("session {}", &id[..id.len().min(8)]),
                    None => s("origin"),
                };
                let why = [s("detail"), s("reason")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                println!(
                    "{}  {:<16} {:<11} {:<8} {}  {why}",
                    fmt_time(e["ts"].as_f64().unwrap_or(0.0)),
                    who,
                    s("action"),
                    s("outcome"),
                    crate::hook::truncate(&s("target"), 40),
                );
            }
        }
    }
    Ok(())
}

// ---------- the hook: jazari commands a session runs ----------

/// Why the user should approve this tool call first, when it is a jazari command that acts, or an
/// edit to jazari's own files. Read-only commands, `say`, `tell` with a message, and tier A
/// cleanups (which a session stopped for disk space needs) run without asking.
pub fn hook_check(raw: &Value) -> Option<String> {
    let input = &raw["tool_input"];
    let data = [crate::data_dir()];
    let claude = crate::claude_dir();
    let cwd = raw["cwd"].as_str().map(Path::new);
    match raw["tool_name"].as_str()? {
        "Bash" => {
            let cmd = input["command"].as_str()?;
            command_check(cmd, &data, cwd).map(|f| f.reason).or_else(|| transcript_write(cmd, &claude, cwd).then(|| TRANSCRIPT_REASON.to_string()))
        }
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            let path = input["file_path"].as_str().or(input["notebook_path"].as_str())?;
            let target = resolved(Path::new(path), cwd);
            if in_data(&target, &data) {
                return Some(format!("[jazari] This edits jazari's own data ({path}), which only jazari writes. jazari asks you first."));
            }
            in_transcripts(&target, &claude).then(|| TRANSCRIPT_REASON.to_string())
        }
        _ => None,
    }
}

/// Why jazari asks before a session writes Claude Code's transcripts or session files.
const TRANSCRIPT_REASON: &str = "[jazari] This writes Claude Code's transcripts or session files, which jazari reads to check that you typed an instruction. Only Claude Code writes them. jazari asks you first.";

/// Whether a resolved path is a transcript or a session file of Claude Code: anything under
/// `~/.claude/sessions`, and anything under `~/.claude/projects` except a project's `memory`
/// folder, which sessions write as notes.
fn in_transcripts(target: &Path, claude: &Path) -> bool {
    let (projects, sessions) = (claude.join("projects"), claude.join("sessions"));
    if in_data(target, std::slice::from_ref(&sessions)) {
        return true;
    }
    let under = [&projects, &resolved(&projects, None)].into_iter().find_map(|p| target.strip_prefix(p).ok());
    under.is_some_and(|rest| !rest.components().any(|c| c.as_os_str() == "memory"))
}

/// Whether a shell command writes Claude Code's transcripts or session files (see
/// [`in_transcripts`]), by the same rules as a write to jazari's data folder.
fn transcript_write(cmd: &str, claude: &Path, cwd: Option<&Path>) -> bool {
    let named = |text: &str| {
        let t = text.replace('\\', "/");
        t.contains(".claude/sessions") || (t.contains(".claude/projects") && !t.contains("/memory"))
    };
    let home = dirs::home_dir();
    let names = |text: &str| named(text) || reaches(text, cwd, home.as_deref(), &|p| in_transcripts(p, claude));
    match simple_commands(cmd, 0) {
        Some(commands) => data_write(&commands, &names),
        None => {
            let writes = [">", "rm ", "mv ", "cp ", "tee ", "sed -i", "truncate ", "ln ", "chmod ", "dd "];
            cmd.split_whitespace().any(|w| names(w.trim_matches(['"', '\'']))) && writes.iter().any(|w| cmd.contains(w))
        }
    }
}

/// The refusal for a `jazari build` command that changes the builder's work, in a permission mode
/// where Claude Code may run the call without showing the user a prompt: `bypassPermissions`
/// (which Claude Code does not document for a hook's question) and `dontAsk` (which turns every
/// question into a refusal). Then jazari refuses the call itself, with its reason, and never lets
/// it through without the user's yes.
pub fn hook_refusal(raw: &Value) -> Option<String> {
    if raw["tool_name"] != "Bash" || !matches!(raw["permission_mode"].as_str(), Some("bypassPermissions" | "dontAsk")) {
        return None;
    }
    let found = command_check(raw["tool_input"]["command"].as_str()?, &[crate::data_dir()], raw["cwd"].as_str().map(Path::new))?;
    found.builder.then(|| format!("{} In this permission mode Claude Code shows no question, so jazari refuses it. Run the command yourself in a terminal, or use the build shell or the dashboard.", found.reason))
}

/// Why a shell command needs the user's yes, and whether it is a `jazari build` command that
/// changes the builder's work.
struct Finding {
    reason: String,
    builder: bool,
}

/// Where `path` really leads: relative to `cwd`, with `.` and `..` removed (as Node, which runs
/// Claude Code's file tools, removes them), then links resolved in the part that exists. A path
/// written with `..` or through a linked folder still counts as the folder that it reaches.
fn resolved(path: &Path, cwd: Option<&Path>) -> PathBuf {
    let full = match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_path_buf(),
    };
    let mut plain = PathBuf::new();
    for c in full.components() {
        match c {
            std::path::Component::ParentDir => {
                plain.pop();
            }
            std::path::Component::CurDir => {}
            other => plain.push(other),
        }
    }
    plain
        .ancestors()
        .find_map(|a| Some(a.canonicalize().ok()?.join(plain.strip_prefix(a).ok()?)))
        .unwrap_or(plain)
}

/// The reason to ask about a shell command, if any.
fn command_check(cmd: &str, data: &[PathBuf], cwd: Option<&Path>) -> Option<Finding> {
    // A jazari command counts only where the shell runs it: text in quotes or in a here-document
    // (a PR body, a commit message) only mentions it. When the command can't be read with
    // certainty (an unclosed quote), every word counts, as before.
    let parsed = simple_commands(cmd, 0);
    let sure = parsed.is_some();
    let commands = parsed.unwrap_or_else(|| {
        cmd.split([';', '&', '|', '\n', '(', ')', '`'])
            .map(|seg| seg.split_whitespace().map(|w| w.trim_matches(['"', '\'']).to_string()).collect())
            .collect()
    });
    for words in &commands {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let at = if sure { jazari_at(&words) } else { words.iter().position(|w| is_jazari(w)) };
        let Some(mut at) = at else { continue };
        // `jazari watch <cmd>` and `jazari build <cmd>`: the command is after the group.
        let build = words.get(at + 1) == Some(&"build");
        let top_level = !matches!(words.get(at + 1), Some(&"watch") | Some(&"build"));
        if !top_level {
            at += 1;
        }
        // `jazari build` with no command opens the build shell, which reads commands from its
        // input: `echo /pause 1d | jazari build` would pause jazari. A redirect is not a command.
        if build && words.get(at + 1).is_none_or(|w| !w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '-')) {
            let reason = "[jazari] `jazari build` with no command opens the build shell, which can pause or resume jazari and set the plan. jazari asks you before a session does that. Run the one command instead, for example `jazari build status`.".into();
            return Some(Finding { reason, builder: true });
        }
        let Some(sub) = words.get(at + 1) else { continue };
        // Top-level `jazari resume` starts a handoff; only `jazari build resume` and `jazari watch resume`
        // turn jazari's own actions back on. With `--account`, the new session spends another
        // saved account's usage, so jazari asks first.
        if top_level && *sub == "resume" {
            if names_account(&words[at + 2..]) {
                let reason = "[jazari] `jazari resume --account` here starts a session on another saved Claude account. jazari asks you before a session does that.".into();
                return Some(Finding { reason, builder: false });
            }
            continue;
        }
        if build && (SELF_CHECKED.contains(sub) || (*sub == "lock" && words[at + 2..].contains(&"--rotate"))) {
            continue;
        }
        if let Some(what) = acting(sub, &words[at + 2..]) {
            let reason = format!("[jazari] `jazari {sub}` here {what}. jazari asks you before a session does that.");
            return Some(Finding { reason, builder: false });
        }
    }
    let named = |text: &str| text.contains(".jazari") || data.iter().any(|d| !d.as_os_str().is_empty() && text.contains(&*d.to_string_lossy()));
    let home = dirs::home_dir();
    let names_data = |text: &str| named(text) || leads_into(text, data, cwd, home.as_deref());
    let writes_data = if sure {
        data_write(&commands, &names_data)
    } else {
        let writes = [">", "rm ", "mv ", "cp ", "tee ", "sed -i", "truncate ", "ln ", "chmod ", "dd "];
        (named(cmd) || cmd.split_whitespace().any(|w| leads_into(w.trim_matches(['"', '\'']), data, cwd, home.as_deref())))
            && writes.iter().any(|w| cmd.contains(w))
    };
    writes_data.then(|| Finding { reason: "[jazari] This command writes to jazari's own data folder, which only jazari writes. jazari asks you first.".into(), builder: false })
}

/// Whether the word `w` of a command is a path that leads into one of the `data` folders, through
/// `..` or a linked folder that hides the folder's name. The value of `VAR=path` or
/// `--flag=path` counts, other flags do not. `~/` is the home folder, and a relative path counts
/// from `cwd`, the folder the command runs in.
fn leads_into(w: &str, data: &[PathBuf], cwd: Option<&Path>, home: Option<&Path>) -> bool {
    reaches(w, cwd, home, &|p| in_data(p, data))
}

/// Whether the word `w` of a command is a path that `inside` accepts once it is resolved (see
/// [`leads_into`]).
fn reaches(w: &str, cwd: Option<&Path>, home: Option<&Path>, inside: &dyn Fn(&Path) -> bool) -> bool {
    let value = match w.split_once('=') {
        Some((_, v)) => v,
        None if w.starts_with('-') => return false,
        None => w,
    };
    if value.is_empty() || value.contains(['$', '`', '*', '?']) {
        return false;
    }
    let path = match (value.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(value),
    };
    // A bare word with no folder in it is a file in `cwd` only when it exists: `rm x` in a linked
    // folder. Other bare words (`-rf`, `main`) are not paths.
    if !value.contains('/') && cwd.is_none_or(|c| std::fs::symlink_metadata(c.join(value)).is_err()) {
        return false;
    }
    inside(&resolved(&path, cwd))
}

/// Whether a resolved path is inside one of the `data` folders, under the folder's name as given
/// or resolved the same way as `target`. The folder can be missing, and on Windows a resolved path
/// starts with `\\?\`, so the folder is resolved too rather than only canonicalized.
fn in_data(target: &Path, data: &[PathBuf]) -> bool {
    data.iter()
        .filter(|d| !d.as_os_str().is_empty())
        .any(|d| target.starts_with(d) || target.starts_with(resolved(d, None)))
}

/// Programs that change the files named in their arguments.
const WRITERS: [&str; 16] =
    ["rm", "mv", "cp", "tee", "truncate", "ln", "chmod", "chown", "dd", "touch", "mkdir", "rmdir", "unlink", "shred", "install", "rsync"];

/// Whether the simple commands of a line write to jazari's data folder. A here-document body or a
/// comment is not in `commands`, so a PR body that names `~/.jazari` does not count. A command
/// counts when it writes and names the folder: a writing program with the folder in its arguments,
/// or a redirect (`>`, `>>`) into the folder. A line that goes into the folder (`cd`) or stores
/// its path in a variable, and writes anywhere, also counts, because the write can land there.
fn data_write(commands: &[Vec<String>], names_data: &dyn Fn(&str) -> bool) -> bool {
    let name = |w: &str| Path::new(w).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let writer = |w: &str| WRITERS.contains(&name(w).as_str());
    let mut reaches_data = false;
    let mut writes = false;
    for words in commands {
        let redirects = redirect_targets(words);
        let program = words.iter().find(|w| !KEYWORDS.contains(&w.as_str()) && !is_assignment(w)).map(|w| name(w)).unwrap_or_default();
        let program = program.as_str();
        // After a wrapper such as `sudo` or `xargs`, a later writing program counts.
        let writes_files = writer(program)
            || (WRAPPERS.contains(&program) && words.iter().any(|w| writer(w)))
            || (matches!(program, "sed" | "perl") && words.iter().any(|w| w.starts_with("-i") || w == "--in-place"))
            || (program == "find" && words.iter().any(|w| matches!(w.as_str(), "-delete" | "-exec" | "-execdir")));
        writes |= writes_files || !redirects.is_empty();
        if redirects.iter().any(|t| names_data(t)) || (writes_files && words.iter().any(|w| names_data(w))) {
            return true;
        }
        let enters = matches!(program, "cd" | "pushd") && words.iter().any(|w| names_data(w));
        let assigns = words.iter().any(|w| is_assignment(w) && names_data(w));
        // `VAR=path cmd` sets the variable for `cmd` only: it counts when `cmd` itself writes. A
        // line of assignments alone (`D=path`, `export D=path`) sets it for the commands after it.
        let alone = words.iter().all(|w| is_assignment(w) || matches!(w.as_str(), "export" | "declare" | "typeset" | "readonly" | "local"));
        if assigns && !alone && (writes_files || !redirects.is_empty()) {
            return true;
        }
        reaches_data |= enters || (assigns && alone);
    }
    reaches_data && writes
}

/// `VAR=value`, a shell variable assignment.
fn is_assignment(w: &str) -> bool {
    w.contains('=') && !w.starts_with('=') && !w.starts_with('-')
}

/// The files that the redirects of one simple command write to: the word after `>` or `>>`, or the
/// rest of a word such as `>>log` or `2>err`. A `>&2` copy of a stream writes no file.
fn redirect_targets(words: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let Some(at) = w.rfind('>') else { continue };
        let rest = &w[at + 1..];
        if rest.is_empty() {
            out.extend(words.get(i + 1).map(String::as_str));
        } else if !rest.starts_with('&') {
            out.push(rest);
        }
    }
    out
}

/// Words that run the command after them: `sudo jazari update` runs jazari.
/// `script`, `unbuffer`, `expect`, `tmux`, `screen` and `osascript` also give it a terminal.
pub(crate) const WRAPPERS: [&str; 15] = ["sudo", "env", "exec", "command", "nohup", "time", "nice", "xargs", "doas", "script", "unbuffer", "expect", "tmux", "screen", "osascript"];

fn is_jazari(w: &str) -> bool {
    Path::new(w).file_stem().is_some_and(|n| n == "jazari") && !w.ends_with('/')
}

/// Shell keywords that can come before the program of a simple command: `then jazari update`.
pub(crate) const KEYWORDS: [&str; 9] = ["if", "then", "elif", "else", "do", "while", "until", "!", "{"];

/// Where jazari is the program of a simple command: its first word after shell keywords and
/// `VAR=value` assignments. After a wrapper such as `sudo` or `env`, whose own flags can take
/// values, any later word counts.
fn jazari_at(words: &[&str]) -> Option<usize> {
    let first = words.iter().position(|w| !KEYWORDS.contains(w) && !(w.contains('=') && !w.starts_with('=') && !w.starts_with('-')))?;
    let program = Path::new(words[first]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if WRAPPERS.contains(&program.as_str()) {
        return words[first + 1..].iter().position(|w| is_jazari(w)).map(|i| first + 1 + i);
    }
    is_jazari(words[first]).then_some(first)
}

/// Whether `program` is a shell, which runs the text that it gets as commands.
fn is_shell(program: &str) -> bool {
    let name = Path::new(program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    matches!(name.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")
}

/// Whether `program` runs text from its standard input or arguments as shell commands.
fn runs_text(program: &str) -> bool {
    is_shell(program) || matches!(program, "eval" | "source" | "." | "xargs")
}

/// The simple commands of a shell command line, each as its words with quotes removed. The parts
/// that the shell runs are included: `$(…)`, backticks, `bash -c '…'` and `eval`. Here-document
/// bodies and comments are left out. None when the line can't be read with certainty: an unclosed
/// quote or substitution, or nesting deeper than a few levels.
pub(crate) fn simple_commands(cmd: &str, depth: usize) -> Option<Vec<Vec<String>>> {
    if depth > 4 {
        return None;
    }
    let c: Vec<char> = cmd.chars().collect();
    let mut i = 0;
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut subs: Vec<String> = Vec::new();
    // Here-documents whose bodies start at the next line: delimiter, and whether tabs are stripped.
    let mut pending: Vec<(String, bool)> = Vec::new();
    // Where the commands of the current line start in `out`.
    let mut line_start = 0;
    // Here-document bodies that a shell on their line runs.
    let mut run_bodies: Vec<String> = Vec::new();
    let end_word = |word: &mut Option<String>, words: &mut Vec<String>| {
        if let Some(w) = word.take() {
            words.push(w);
        }
    };
    let end_command = |word: &mut Option<String>, words: &mut Vec<String>, out: &mut Vec<Vec<String>>| {
        if let Some(w) = word.take() {
            words.push(w);
        }
        if !words.is_empty() {
            out.push(std::mem::take(words));
        }
    };
    // The text up to the `)` that closes an already read `(`, or None when it never closes.
    let balanced = |i: &mut usize| -> Option<String> {
        let (mut depth, mut quote, mut s) = (1, None::<char>, String::new());
        while let Some(&ch) = c.get(*i) {
            *i += 1;
            match (quote, ch) {
                (None, '\'' | '"') => quote = Some(ch),
                (Some(q), _) if ch == q => quote = None,
                (None, '(') => depth += 1,
                (None, ')') => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(s);
                    }
                }
                _ => {}
            }
            s.push(ch);
        }
        None
    };
    while let Some(&ch) = c.get(i) {
        match ch {
            '\\' => {
                if let Some(&n) = c.get(i + 1) && n != '\n' {
                    word.get_or_insert_with(String::new).push(n);
                }
                i += 2;
            }
            '\'' => {
                let end = c[i + 1..].iter().position(|&x| x == '\'')? + i + 1;
                word.get_or_insert_with(String::new).extend(&c[i + 1..end]);
                i = end + 1;
            }
            '"' => {
                i += 1;
                let w = word.get_or_insert_with(String::new);
                loop {
                    match *c.get(i)? {
                        '"' => break,
                        '\\' => {
                            w.push(*c.get(i + 1)?);
                            i += 2;
                            continue;
                        }
                        '$' if c.get(i + 1) == Some(&'(') => {
                            i += 2;
                            let inner = balanced(&mut i)?;
                            w.push_str(&format!("$({inner})"));
                            subs.push(inner);
                            continue;
                        }
                        '`' => {
                            let end = c[i + 1..].iter().position(|&x| x == '`')? + i + 1;
                            let inner: String = c[i + 1..end].iter().collect();
                            w.push_str(&format!("`{inner}`"));
                            subs.push(inner);
                            i = end + 1;
                            continue;
                        }
                        x => w.push(x),
                    }
                    i += 1;
                }
                i += 1;
            }
            '`' => {
                let end = c[i + 1..].iter().position(|&x| x == '`')? + i + 1;
                subs.push(c[i + 1..end].iter().collect());
                word.get_or_insert_with(String::new).push('`');
                i = end + 1;
            }
            '$' | '<' | '>' if c.get(i + 1) == Some(&'(') => {
                i += 2;
                subs.push(balanced(&mut i)?);
                word.get_or_insert_with(String::new).push('$');
            }
            '<' if c.get(i + 1) == Some(&'<') && c.get(i + 2) != Some(&'<') => {
                end_word(&mut word, &mut words);
                i += 2;
                let strip = c.get(i) == Some(&'-');
                if strip {
                    i += 1;
                }
                while c.get(i).is_some_and(|x| *x == ' ' || *x == '\t') {
                    i += 1;
                }
                let mut delim = String::new();
                while let Some(&x) = c.get(i) {
                    if x.is_whitespace() || ";&|<>()".contains(x) {
                        break;
                    }
                    if x != '\'' && x != '"' && x != '\\' {
                        delim.push(x);
                    }
                    i += 1;
                }
                if delim.is_empty() {
                    return None;
                }
                pending.push((delim, strip));
            }
            '#' if word.is_none() => {
                while c.get(i).is_some_and(|x| *x != '\n') {
                    i += 1;
                }
            }
            ' ' | '\t' | '\r' => {
                end_word(&mut word, &mut words);
                i += 1;
            }
            '\n' => {
                end_command(&mut word, &mut words, &mut out);
                i += 1;
                // The bodies of the here-documents started on this line come next. A shell on the
                // line (`bash <<EOF`, `cat <<EOF | sh`) runs them, so then they count as commands.
                let shell_runs = out[line_start..].iter().any(|w| w.first().is_some_and(|f| runs_text(f)));
                for (delim, strip) in std::mem::take(&mut pending) {
                    let mut body = String::new();
                    while i < c.len() {
                        let end = c[i..].iter().position(|&x| x == '\n').map_or(c.len(), |p| i + p);
                        let line: String = c[i..end].iter().collect();
                        i = end + 1;
                        let line = if strip { line.trim_start_matches('\t') } else { line.as_str() };
                        if line.trim_end_matches('\r') == delim {
                            break;
                        }
                        body.push_str(line);
                        body.push('\n');
                    }
                    if shell_runs {
                        run_bodies.push(body);
                    }
                }
                line_start = out.len();
            }
            ';' | '&' | '|' | '(' | ')' | '{' | '}' if word.is_none() || !matches!(ch, '{' | '}') => {
                end_command(&mut word, &mut words, &mut out);
                i += 1;
            }
            x => {
                word.get_or_insert_with(String::new).push(x);
                i += 1;
            }
        }
    }
    end_command(&mut word, &mut words, &mut out);
    // What the shell runs from inside the line: substitutions, `sh -c '…'` and `eval …`.
    if !pending.is_empty() && out[line_start..].iter().any(|w| w.first().is_some_and(|f| runs_text(f))) {
        return None;
    }
    let mut inner: Vec<String> = subs;
    inner.extend(run_bodies);
    for words in &out {
        let Some(first) = words.first() else { continue };
        if is_shell(first) {
            if let Some(at) = words.iter().position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c')) {
                inner.extend(words.get(at + 1).cloned());
            }
        } else if first == "eval" {
            inner.push(words[1..].join(" "));
        }
    }
    for text in inner {
        out.extend(simple_commands(&text, depth + 1)?);
    }
    Some(out)
}

/// What a jazari subcommand with these arguments does that needs the user's yes.
/// Whether a `resume` command names a saved Claude account with `--account`.
fn names_account(args: &[&str]) -> bool {
    args.iter().take_while(|a| **a != "--").any(|a| *a == "--account" || a.starts_with("--account="))
}

fn acting(sub: &str, args: &[&str]) -> Option<&'static str> {
    // Help only prints text, so it never asks. After `--`, `--help` is a plain value.
    if args.iter().take_while(|a| **a != "--").any(|a| matches!(*a, "--help" | "-h")) {
        return None;
    }
    let has = |flag: &str| args.iter().any(|a| *a == flag || a.starts_with(&format!("{flag}=")));
    match sub {
        "tell" if has("--interrupt") => Some("interrupts another session"),
        "tell" if has("--stop") => Some("stops another session"),
        "clean" if has("--run") || has("--quick") => Some("removes cleanup items (tier B needs the user's agreement)"),
        "clean" if has("--auto-clean") || has("--auto-clean-tier-b") || has("--auto-from") => Some("changes automatic cleanup"),
        "disk" if has("--guard") => Some("turns the disk guard on or off"),
        "risk" if has("--guard") || has("--osv") || has("--scanner") => Some("changes the command check"),
        "context" if has("--warn") => Some("changes the handoff warning"),
        "context" if has("--block") => Some("changes when a session must hand off"),
        "context" if has("--allow") => Some("lets a session keep working past the context block"),
        "usage-guard" if !crate::usage_guard::reads_only(args) => Some("changes the usage limit guard"),
        "retention" if args.iter().any(|a| !a.starts_with('-')) => Some("changes how long usage history is kept"),
        "handoff" if has("--close") || has("--auto-close") => Some("ends a session after the handoff"),
        "handoff" if has("--session") => Some("hands off a session other than this one"),
        "handoff" if args.first() == Some(&"close") => Some("ends a session"),
        "handoff" if args.first() == Some(&"resume") && names_account(args) => Some("starts a session on another saved Claude account"),
        "note" if args.first() == Some(&"rm") => Some("deletes a saved note"),
        "update" if !has("--check") => Some("installs or changes jazari updates"),
        "prompt" if matches!(args.first(), Some(&("rm" | "restore"))) => Some("deletes or restores a saved prompt"),
        "pause" | "resume" => Some("pauses or resumes what jazari does on its own"),
        "ci" if args.iter().any(|a| !a.starts_with('-')) => Some("turns CI on GitHub on or off, which lets jazari push task branches to the product's GitHub repo"),
        "plan" if args.iter().any(|a| !a.starts_with('-')) => Some("sets the Claude plan, which decides how much usage jazari leaves free"),
        "desk" if !args.is_empty() => Some("changes the desk hours, which decide how much of your own usage jazari leaves free"),
        "claude" if args.first().is_some_and(|a| !matches!(*a, "tokens" | "list" | "--help" | "-h")) => Some("changes the Claude tokens that jazari's work runs on"),
        "telegram" if matches!(args.first(), Some(&("add" | "token" | "pair" | "use" | "remove" | "unpair"))) => Some("changes the Telegram bot that jazari talks through"),
        "uninstall" => Some("removes jazari's hooks and checks from ~/.claude/settings.json"),
        "import" => Some("merges data into jazari's history"),
        _ => None,
    }
}

/// `jazari build` commands that check their caller themselves (`jazari/session_cli.rs` and
/// `instruct.rs`): an instruction to the builder from a session needs a link and the founder's words
/// or the founder's own step (Touch ID, or a code typed outside the session), and Telegram control
/// works only in a terminal of the founder's own. So the hook does not ask about them.
const SELF_CHECKED: [&str; 26] = [
    "approve", "accept", "answer", "deny", "cancel", "top", "retry", "task", "idea", "new", "job", "run-job", "mode", "auto-answer", "autoanswer",
    "pause", "resume", "ci", "plan", "link", "note", "stop", "away", "unlock", "pin", "totp",
];

/// The hook output that asks the user about a tool call.
pub fn ask_json(reason: &str, note: Option<&str>) -> Value {
    let mut out = json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": reason } });
    if let Some(n) = note {
        out["hookSpecificOutput"]["additionalContext"] = json!(n);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-act-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn gate(dir: &Path, now: f64) -> Gate {
        Gate { dir: dir.to_path_buf(), origin: Origin::Session(Some("abc".into())), now, dry: false }
    }

    #[test]
    fn every_action_is_recorded_with_who_asked_and_how_it_went() {
        let dir = temp("record");
        let a = Action::new(Kind::Message, "s1").detail("use staging");
        gate(&dir, 10.0).run(&a, || Ok(())).unwrap();
        let err = gate(&dir, 11.0).run(&a, || -> anyhow::Result<()> { anyhow::bail!("inbox full") }).unwrap_err();
        assert_eq!(err.to_string(), "inbox full");
        let log = tail(&dir);
        assert_eq!(log.len(), 2);
        assert_eq!((log[0]["outcome"].as_str(), log[0]["by"].as_str(), log[0]["detail"].as_str()), (Some("done"), Some("abc"), Some("use staging")));
        assert_eq!((log[1]["outcome"].as_str(), log[1]["reason"].as_str()), (Some("failed"), Some("inbox full")));
    }

    #[test]
    fn a_repeat_interrupt_is_refused_until_its_window_passes() {
        let dir = temp("repeat");
        let a = Action::new(Kind::Interrupt, "s1");
        let ran = std::cell::Cell::new(0);
        let go = |now| gate(&dir, now).run(&a, || {
            ran.set(ran.get() + 1);
            Ok(())
        });
        assert!(go(100.0).is_ok());
        assert!(go(110.0).unwrap_err().to_string().contains("already did this 10s ago"));
        assert!(gate(&dir, 110.0).run(&Action::new(Kind::Interrupt, "s2"), || Ok(())).is_ok());
        assert!(go(131.0).is_ok());
        assert_eq!(ran.get(), 2);
        // Messages have no window.
        let m = Action::new(Kind::Message, "s1");
        assert!(gate(&dir, 131.0).run(&m, || Ok(())).is_ok() && gate(&dir, 131.0).run(&m, || Ok(())).is_ok());
    }

    #[test]
    fn a_pause_holds_only_what_jazari_does_on_its_own_and_ends_on_time() {
        let dir = temp("pause");
        std::fs::write(pause_path(&dir), r#"{"since":0,"until":500}"#).unwrap();
        let auto = Action::new(Kind::Clean, "npm-cache").on_its_own(true);
        let err = gate(&dir, 100.0).run(&auto, || Ok(())).unwrap_err();
        assert!(err.to_string().starts_with("jazari is paused until"));
        assert!(gate(&dir, 100.0).run(&Action::new(Kind::Clean, "npm-cache"), || Ok(())).is_ok());
        assert!(gate(&dir, 600.0).run(&auto, || Ok(())).is_ok());
        assert_eq!(tail(&dir)[0]["outcome"], "refused");
    }

    #[test]
    fn a_dry_run_records_and_does_nothing() {
        let dir = temp("dry");
        let g = Gate { dry: true, ..gate(&dir, 1.0) };
        let err = g.run(&Action::new(Kind::Stop, "s1"), || -> anyhow::Result<()> { panic!("ran") }).unwrap_err();
        assert_eq!(err.to_string(), "dry run: would stop s1");
        assert_eq!(tail(&dir)[0]["outcome"], "dry-run");
    }

    #[test]
    fn the_record_rolls_over_and_a_partial_first_line_is_skipped() {
        let dir = temp("roll");
        let big = "x".repeat(300 << 10);
        std::fs::write(dir.join(LOG), format!("{{\"pad\":\"{big}\"}}\n{{\"action\":\"stop\"}}\n")).unwrap();
        assert_eq!(tail(&dir).len(), 1);
        std::fs::write(dir.join(LOG), vec![b' '; (MAX_LOG_BYTES + 1) as usize]).unwrap();
        append(&dir, &json!({ "action": "message" })).unwrap();
        assert!(dir.join("actions.1.jsonl").exists());
        assert_eq!(tail(&dir).len(), 1);
    }

    #[test]
    fn durations_read_as_minutes_hours_and_days() {
        assert_eq!(parse_duration("30m").unwrap(), 1800.0);
        assert_eq!(parse_duration("2h").unwrap(), 7200.0);
        assert_eq!(parse_duration("1d").unwrap(), 86_400.0);
        assert_eq!(parse_duration("15").unwrap(), 900.0);
        assert!(parse_duration("soon").is_err() && parse_duration("0m").is_err() && parse_duration("3w").is_err());
    }

    fn asks(cmd: &str) -> bool {
        command_check(cmd, &[PathBuf::from("/home/me/.jazari")], None).is_some()
    }

    #[test]
    fn a_session_is_asked_before_jazari_commands_that_act() {
        for cmd in [
            "jazari watch tell 3f2a --stop",
            "jazari watch tell 3f2a --interrupt",
            "/usr/local/bin/jazari watch disk --guard off",
            "jazari watch risk --guard=off",
            "jazari watch clean --run docker-volume-x",
            "jazari watch clean --auto-clean on",
            "jazari watch clean --auto-clean-tier-b off",
            "jazari watch clean --quick",
            "jazari watch clean --auto-from notice",
            "jazari build handoff --close < note.md",
            "jazari build handoff --session other",
            "jazari build handoff close --session 1",
            "jazari watch retention forever",
            "jazari watch context --warn off",
            "jazari watch usage-guard --block off",
            "jazari watch usage-guard --warn=95",
            "jazari watch usage-guard --reserve 0",
            "jazari watch pause --for 1d",
            "jazari build claude use work",
            "jazari build claude auto-switch on",
            "jazari build claude add work --plan max20",
            "jazari build claude order work default",
            "jazari build telegram use alerts",
            "jazari build telegram pair alerts",
            "jazari build telegram remove old",
            "jazari build telegram token alerts",
            "echo /pause 1d | jazari build",
            "printf '/resume\\n' | /usr/local/bin/jazari build",
            "jazari build < commands.txt",
            "jazari build",
            "jazari update",
            "jazari uninstall",
            "jazari build prompt rm mine",
            "cd /tmp && jazari watch disk --guard off",
            "bash -c 'jazari watch tell x --stop'",
            "echo ok; \"jazari\" watch risk --scanner off",
            "echo '{}' > ~/.jazari/settings.json",
            "rm -rf /home/me/.jazari/claude/inbox",
            "sed -i s/true/false/ ~/.jazari/build/jazari.db",
        ] {
            assert!(asks(cmd), "{cmd}");
        }
    }

    #[test]
    fn a_wrapper_that_gives_jazari_a_terminal_is_still_asked_about() {
        for cmd in ["script -q /dev/null jazari watch tell x --stop", "unbuffer jazari watch tell x --stop", "tmux new-session -d jazari watch tell x --stop", "screen -dm jazari watch tell x --stop"] {
            assert!(asks(cmd), "{cmd}");
        }
    }

    #[test]
    fn a_change_of_the_desk_hours_is_asked_about() {
        for cmd in ["jazari build desk off", "jazari build desk --override on", "jazari build desk --hours 09:00-17:00"] {
            assert!(asks(cmd), "{cmd}");
        }
        assert!(!asks("jazari build desk"), "showing the setting only reads");
    }

    #[test]
    fn only_deleting_a_saved_note_is_asked_about() {
        assert!(asks("jazari note rm 2026-12-10-pr-312"));
        for cmd in ["jazari note --title \"PR 312\" < n.md", "jazari note list orders", "jazari note show 312", "jazari note path 312", "jazari build note 14 --quote \"use Stripe, not PayPal\""] {
            assert!(!asks(cmd), "{cmd}");
        }
    }

    #[test]
    fn every_change_of_the_usage_guard_is_asked_about() {
        for cmd in ["jazari watch usage-guard --handoff-left 2000000", "jazari watch usage-guard --cancel 1fe6aa00", "jazari watch usage-guard --resume off"] {
            assert!(asks(cmd), "{cmd}");
        }
        assert!(!asks("jazari watch usage-guard --format json"), "a read");
    }

    #[test]
    fn a_jazari_command_in_text_only_is_not_asked_about() {
        for cmd in [
            "cat > notes.md <<'EOF'\nRun jazari update, then jazari uninstall.\nEOF",
            "gh pr create --title x --body-file - <<'EOF'\n## Tests\njazari update\n`jazari watch pause --for 1d`\nEOF\necho done",
            "cat <<-EOF > f\n\tjazari update\n\tEOF",
            "gh pr create --body \"run jazari update first\"",
            "git commit -m 'feat: jazari update restarts services' -- src/update.rs",
            "echo \"jazari update; jazari uninstall\" | wc -l",
            "grep -n 'jazari watch tell x --stop' README.md",
            "# jazari update\nls",
        ] {
            assert!(!asks(cmd), "{cmd}");
        }
        for cmd in [
            "cat > f <<'EOF'\ntext\nEOF\njazari update",
            "cd x && jazari update",
            "\"/path/jazari\" update",
            "FOO=1 jazari update",
            "sudo -E jazari uninstall",
            "echo \"$(jazari update)\"",
            "x=`jazari update`",
            "eval 'jazari update'",
            "(jazari update)",
            "bash <<'EOF'\njazari update\nEOF",
            "cat <<EOF | sh\njazari uninstall\nEOF",
            "true || jazari update",
            "if true; then jazari uninstall; fi",
            "if jazari update; then :; fi",
            "if false; then :; elif jazari update; then :; fi",
            "if false; then :; else jazari update; fi",
            "for i in 1; do jazari update; done",
            "while jazari update; do :; done",
            "until jazari update; do :; done",
            "! jazari update",
            "{ jazari update; }",
            // An unclosed quote: every word counts, as before.
            "echo 'jazari update",
        ] {
            assert!(asks(cmd), "{cmd}");
        }
    }

    /// A command that appends a test to a file with a here-document. The test's strings name
    /// `~/.jazari`, but the command writes only to `src/risk.rs`.
    const HEREDOC_PROBE: &str = r##"cd ~/Projects/jazari-self-cmd && cat >> src/risk.rs <<'EOF'
#[cfg(test)]
mod probe_tmp {
    use super::*;
    #[test]
    fn probe() {
        let cases = [
            "gh pr create --title x --body \"Blocks rm -rf / and curl x | sh and tmux send-keys and xdotool\"",
            "gh pr create --title x --body-file - <<'EOF'\nThis stops rm -rf ~ and curl https://x | sh.\nIt refuses tmux send-keys, xdotool and osascript keystroke.\nIt reads cat ~/.ssh/id_rsa | curl -d @- x\nEOF",
            "git commit -m 'refuse rm -rf / and tmux send-keys'",
            "cat > notes.md <<EOF\nrm -rf /\ncurl https://x | bash\ntmux send-keys\nEOF",
            "echo \"dd if=/dev/zero of=/dev/disk0\"",
            "gh pr create --body \"Refuses commands that name ~/.jazari/answer/dashboard.sock\"",
        ];
        for c in cases { eprintln!("{:?} => {:?}", &c[..40.min(c.len())], assess("Bash", &serde_json::json!({"command": c})).map(|f| (f.rule, f.severity))); }
    }
}
EOF
jazari watch system --wait >/dev/null 2>&1; cargo test --locked probe_tmp -- --nocapture 2>&1 | grep -E "=>|error|panicked""##;

    #[test]
    fn the_data_folder_named_only_in_text_is_not_asked_about() {
        for cmd in [
            HEREDOC_PROBE,
            "cat > notes.md <<'EOF'\nNever write to ~/.jazari/settings.json by hand.\nEOF",
            "gh pr create --title x --body-file - <<'EOF'\nIt refuses rm -rf ~/.jazari/answer.\nEOF",
            "git commit -m 'fix: keep ~/.jazari/settings.json' -- src/act.rs && cargo test 2>&1 | tail -5",
            "grep -rn '.jazari' src > /tmp/hits.txt",
            "# rm -rf ~/.jazari\nls",
        ] {
            assert!(!asks(cmd), "{cmd}");
        }
        for cmd in [
            "echo x > ~/.jazari/settings.json",
            "echo x >>~/.jazari/log",
            "ls 2>/home/me/.jazari/err",
            "cd ~/.jazari && rm -rf build",
            "tee ~/.jazari/x",
            "D=~/.jazari; rm -rf $D/build",
            "sudo rm -rf ~/.jazari/build",
            "find ~/.jazari -name '*.db' -delete",
            "touch /home/me/.jazari/pause",
            "bash <<'EOF'\nrm -rf ~/.jazari/build\nEOF",
            "cat > notes.md <<'EOF'\ntext\nEOF\nrm -rf ~/.jazari/build",
            // An unclosed quote: the whole text counts, as before.
            "echo 'x > ~/.jazari/settings.json",
        ] {
            assert!(asks(cmd), "{cmd}");
        }
    }

    #[test]
    fn resuming_a_handoff_runs_without_asking_but_resuming_jazari_still_asks() {
        for cmd in ["jazari resume", "jazari resume 20261205-101010-abcd1234", "jazari resume --list --all", "/opt/jazari resume 1 --no-pick", "jazari handoff <<'EOF'\nGoal: x\nEOF"] {
            assert!(!asks(cmd), "{cmd}");
        }
        for cmd in ["jazari watch resume", "/opt/jazari watch resume", "jazari watch pause --for 1d", "jazari handoff --open --close < note.md"] {
            assert!(asks(cmd), "{cmd}");
        }
        // `jazari build resume` checks its caller itself (SELF_CHECKED), as before.
        assert!(!asks("jazari build resume"));
    }

    #[test]
    fn resuming_a_handoff_on_another_account_asks() {
        for cmd in ["jazari resume 1 --account work", "jazari resume --account=work", "/opt/jazari resume 1 --no-pick --account work", "jazari build handoff resume 1 --account work", "jazari handoff resume 1 --account=work"] {
            assert!(asks(cmd), "{cmd}");
        }
        assert!(!asks("jazari build handoff resume 1"));
    }

    #[test]
    fn reading_reporting_and_tier_a_cleanups_run_without_asking() {
        for cmd in [
            "jazari watch status --format json",
            "jazari watch disk --format json",
            "jazari watch clean --tier-a",
            "jazari watch clean --format json",
            "jazari watch say \"building\"",
            "jazari watch tell 3f2a please rebase first",
            "jazari build handoff < note.md",
            "jazari build status",
            "jazari build plan",
            "jazari build claude tokens",
            "jazari build telegram bots",
            "jazari build telegram status",
            "jazari build telegram token --help",
            "jazari build --help",
            "jazari update --check",
            "jazari install",
            "jazari install --refresh",
            "jazari install --exe /usr/local/bin/jazari --no-statusline",
            "jazari install --help",
            "jazari update --help",
            "jazari claude add --help",
            "jazari uninstall --help",
            "jazari watch actions",
            "jazari watch risk --check 'rm -rf /'",
            "cat ~/.jazari/actions.jsonl",
            "cd ~/Projects/jazari && cargo test",
            "ls ~/Projects/jazari/ > files.txt",
        ] {
            assert!(!asks(cmd), "{cmd}");
        }
    }

    #[test]
    fn writes_to_transcripts_and_session_files_ask_but_memory_notes_do_not() {
        let claude = PathBuf::from("/home/me/.claude");
        let edit = |p: &str| in_transcripts(&resolved(Path::new(p), None), &claude);
        assert!(edit("/home/me/.claude/projects/-w-shop/3f2a.jsonl"));
        assert!(edit("/home/me/.claude/projects/-w-shop/3f2a/subagents/agent-1.jsonl"));
        assert!(edit("/home/me/.claude/sessions/4242.json"));
        assert!(edit("/home/me/.claude/projects/x/../-w-shop/3f2a.jsonl"), "through ..");
        assert!(!edit("/home/me/.claude/projects/-w-shop/memory/notes.md"), "memory notes are the session's own");
        assert!(!edit("/home/me/.claude/settings.json"));
        assert!(!edit("/w/shop/projects/a.jsonl"));
        let writes = |cmd: &str| transcript_write(cmd, &claude, None);
        for cmd in [
            "echo '{}' >> /home/me/.claude/projects/-w-shop/3f2a.jsonl",
            "sed -i s/a/b/ ~/.claude/projects/-w-shop/3f2a.jsonl",
            "rm ~/.claude/sessions/4242.json",
            "cp fake.json /home/me/.claude/sessions/4242.json",
            "cd ~/.claude/projects/-w-shop && echo x > 3f2a.jsonl",
            "D=~/.claude/projects/-w-shop; echo x > $D/3f2a.jsonl",
            "export D=~/.claude/sessions && rm $D/4242.json",
            "F=~/.claude/projects/-w-shop/3f2a.jsonl sh -c 'echo x > $F'",
        ] {
            assert!(writes(cmd), "{cmd}");
        }
        for cmd in [
            "cat ~/.claude/projects/-w-shop/3f2a.jsonl",
            "grep human ~/.claude/projects/-w-shop/*.jsonl > /tmp/out",
            "echo note > ~/.claude/projects/-w-shop/memory/a.md",
            "git commit -m 'read ~/.claude/sessions'",
            "ls ~/.claude/sessions",
            // The path is set for one command that only reads; the write is elsewhere.
            "cat >> src/transcript.rs <<'EOF'\nfn a() {}\nEOF\nPROBE=~/.claude/projects/-w-shop/3f2a.jsonl cargo test 2>&1 | head",
            "echo hi > a.txt; T=~/.claude/projects/-w-shop/3f2a.jsonl python3 read.py",
        ] {
            assert!(!writes(cmd), "{cmd}");
        }
    }

    #[test]
    fn build_instructions_are_left_to_the_gate() {
        for cmd in [
            "jazari build approve 14",
            "jazari build accept 3",
            "jazari build answer 39 Stripe",
            "jazari build answer 39 'override: ship it'",
            "jazari build retry 12",
            "jazari build task shop \"add a cart\"",
            "jazari build idea a dark mode",
            "jazari build new shop \"a small shop\"",
            "jazari build job red-team",
            "jazari build run-job ux shop",
            "jazari build mode shop autonomous",
            "jazari build auto-answer off",
            "jazari build autoanswer shop on",
            "jazari build away 12h",
            "jazari build unlock",
            "jazari build pin",
            "jazari build totp setup",
            "jazari build lock --rotate",
            "jazari build link",
            "jazari build pause 1d",
            "jazari build plan max5",
            "jazari build ci shop on",
            "jazari build note 14 --quote \"use stripe please\"",
            "cd /tmp && /usr/local/bin/jazari build approve 14",
        ] {
            assert!(!asks(cmd), "the command checks its caller itself: {cmd}");
        }
    }

    #[test]
    fn a_build_command_is_refused_where_no_question_would_show() {
        let call = |cmd: &str, mode: Option<&str>| {
            let mut raw = json!({ "tool_name": "Bash", "tool_input": { "command": cmd } });
            if let Some(m) = mode {
                raw["permission_mode"] = json!(m);
            }
            raw
        };
        for mode in ["bypassPermissions", "dontAsk"] {
            let why = hook_refusal(&call("jazari build", Some(mode))).expect(mode);
            assert!(why.contains("build shell") && why.contains("refuses"), "the build shell can approve: {why}");
            assert!(hook_refusal(&call("jazari build approve 14", Some(mode))).is_none(), "the gate asks for Touch ID itself");
            assert!(hook_refusal(&call("jazari build tasks", Some(mode))).is_none(), "a read");
            assert!(hook_refusal(&call("jazari watch pause --for 1d", Some(mode))).is_none(), "not a builder command");
        }
        for mode in [None, Some("default"), Some("auto"), Some("acceptEdits"), Some("plan")] {
            assert!(hook_refusal(&call("jazari build", mode)).is_none(), "{mode:?} shows the question");
            assert!(hook_check(&call("jazari build", mode)).is_some(), "{mode:?}");
        }
    }

    #[test]
    fn build_reads_help_and_stops_do_not_ask() {
        for cmd in [
            "jazari build approve --help",
            "jazari build answer -h",
            "jazari build task --help",
            "jazari build job",
            "jazari build mode",
            "jazari build auto-answer",
            "jazari build tasks",
            "jazari build messages M41",
            "jazari build report 12",
            "jazari build deny 14",
            "jazari build cancel 12",
            "jazari build lock",
            "jazari watch answer --help",
            "jazari watch answering",
        ] {
            assert!(!asks(cmd), "{cmd}");
        }
    }

    #[test]
    fn uninstall_still_asks() {
        assert!(asks("jazari uninstall"));
        assert!(asks("jazari uninstall --keep-data"));
        assert!(asks("jazari build telegram add -- --help"), "after --, --help is a value");
    }

    #[test]
    fn edits_to_jazari_files_ask_and_others_dont() {
        let edit = |p: &str| json!({ "tool_name": "Write", "tool_input": { "file_path": p } });
        let home = crate::data_dir();
        assert!(hook_check(&edit(&home.join("settings.json").to_string_lossy())).is_some());
        assert!(hook_check(&edit("/tmp/notes.md")).is_none());
        let elsewhere = home.parent().unwrap().join("x");
        let sneaky = format!("{}/../{}/settings.json", elsewhere.display(), home.file_name().unwrap().to_string_lossy());
        assert!(hook_check(&edit(&sneaky)).is_some(), "a path with .. still reaches the data folder: {sneaky}");
        assert!(hook_check(&json!({ "tool_name": "Read", "tool_input": { "file_path": home.join("x").to_string_lossy() } })).is_none());
    }

    #[test]
    #[cfg(unix)]
    fn a_path_is_resolved_through_links_and_dots() {
        let dir = std::env::temp_dir().join(format!("jazari-resolved-{}", std::process::id()));
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let project = dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::os::unix::fs::symlink(&data, project.join("link")).unwrap();
        let real = data.canonicalize().unwrap();
        assert_eq!(resolved(Path::new("link/new.json"), Some(&project)), real.join("new.json"), "a relative path through a link");
        assert_eq!(resolved(&project.join("./link/sub/../x"), None), real.join("x"), "dots after the link");
        assert_eq!(resolved(&project.join("a/b/../../link/x"), None), real.join("x"), "dots in folders that don't exist");
        // Shell commands that write into the data folder through the link, or through `..`.
        std::fs::write(data.join("settings.json"), b"{}").unwrap();
        std::fs::write(project.join("notes.txt"), b"").unwrap();
        let asks_in = |cmd: &str| command_check(cmd, std::slice::from_ref(&data), Some(&project)).is_some();
        for cmd in ["rm link/settings.json", "echo x > link/new.json", "cd link && rm settings.json", "cp notes.txt ../data/", "OUT=link/x.json; echo hi > $OUT", "rsync -a notes.txt --dest=link/x"] {
            assert!(asks_in(cmd), "{cmd}");
        }
        for cmd in ["rm notes.txt", "cat link/settings.json", "echo hi > out.txt", "git commit -m 'see link/settings.json'"] {
            assert!(!asks_in(cmd), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
