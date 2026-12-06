//! What jazari's build work is connected to, and what runs in the background: the Claude Code
//! accounts, the Telegram bots, the supervisor, and the places where jazari keeps its data.
//!
//! [`build`] is a pure function of its [`Inputs`]. The Build view (`L`) and `jazari build
//! connections` both read the [`Connections`] it returns, so they always agree. [`gather`] collects
//! the real inputs. It reads the secret store, the service manager and the store file, so it can
//! block, and the Build view calls it on a thread.
//!
//! Required and optional come from the product rules:
//! - A Claude token is required. A task runs on a saved token, and with none that can run work,
//!   `schedule::NO_TOKEN` stops every task. jazari's own model calls (sorting your messages,
//!   discussions) use the token in use, and your own Claude Code login when no token is stored
//!   (`accounts::host_token`).
//! - The supervisor is required. No task starts without it.
//! - Docker is required. Every task runs in its product's container.
//! - Telegram is optional. It is off until a bot is saved and a chat is paired, and nothing is sent
//!   before that.

use super::accounts::{self, ClaudeToken, TelegramBot};
use super::service;
pub use super::service::Observed;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Whether a connection must be there for jazari to build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Required,
    Optional,
}

impl Need {
    pub fn word(self) -> &'static str {
        match self {
            Need::Required => "required",
            Need::Optional => "optional",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Ok,
    /// Something is missing. The row says what and how to fix it.
    Missing,
    /// It works in part, or one step is left.
    Check,
}

impl Health {
    pub fn word(self) -> &'static str {
        match self {
            Health::Ok => "OK",
            Health::Missing => "Missing",
            Health::Check => "Check",
        }
    }
}

/// One line of the compact block and of the CLI list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: &'static str,
    pub need: Need,
    pub health: Health,
    pub summary: String,
    /// What to do when it is not OK: one sentence with the exact key or command.
    pub fix: Option<String>,
}

impl Row {
    /// The row's text for one line of `width` characters: what is there when it is OK, and what to
    /// do when it is not.
    pub fn compact(&self, width: usize) -> String {
        let Some(fix) = &self.fix else { return self.summary.clone() };
        let first = self.summary.split_once(". ").map_or(self.summary.as_str(), |(a, _)| a).trim_end_matches('.');
        let both = if self.health == Health::Check { format!("{} · {fix}", self.summary) } else { format!("{first}. {fix}") };
        if both.chars().count() <= width { both } else { fix.clone() }
    }
}

/// How the supervisor runs.
#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// A systemd user unit or a launchd agent, named by `manager`.
    Service,
    /// A process that is not under the service manager.
    Process,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TokenInfo {
    pub id: String,
    pub name: String,
    pub plan: Option<String>,
    /// Skipped with `jazari build claude skip <name> on`.
    pub skipped: bool,
    /// Whether its secret is stored (secret store or environment).
    pub stored: bool,
    /// The one the next task runs on: the first that is not skipped and has a secret.
    pub next: bool,
}

impl TokenInfo {
    pub fn usable(&self) -> bool {
        !self.skipped && self.stored
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeInfo {
    pub tokens: Vec<TokenInfo>,
    pub auto_switch: bool,
}

impl ClaudeInfo {
    pub fn usable(&self) -> usize {
        self.tokens.iter().filter(|t| t.usable()).count()
    }

    pub fn next(&self) -> Option<&TokenInfo> {
        self.tokens.iter().find(|t| t.next)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotInfo {
    pub id: String,
    pub name: String,
    pub username: Option<String>,
    /// The bot jazari talks through.
    pub active: bool,
    pub stored: bool,
    pub paired: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TelegramInfo {
    pub bots: Vec<BotInfo>,
    /// Something takes the messages from the paired chat now: the supervisor or a bridge.
    pub listening: bool,
}

impl TelegramInfo {
    pub fn active(&self) -> Option<&BotInfo> {
        self.bots.iter().find(|b| b.active)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorInfo {
    pub running: bool,
    /// How it runs, when it runs.
    pub how: Option<How>,
    pub pid: Option<u32>,
    /// The service file is there, so the supervisor starts at login.
    pub installed: bool,
    /// The last exit code of the service, when it stopped.
    pub last_exit: Option<String>,
    pub log: PathBuf,
    pub log_exists: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundInfo {
    pub supervisor: SupervisorInfo,
    /// The name of the service manager (`systemd` or `launchd`), when this system has one.
    pub manager: Option<&'static str>,
    /// The name of the supervisor's service, such as `jazari-supervisor.service`.
    pub supervisor_service: String,
    /// The bridge (Telegram only) runs as a service.
    pub bridge_service: bool,
}

/// What `docker version` said.
#[derive(Clone, Debug, PartialEq)]
pub enum DockerState {
    /// The engine answers; its version.
    Ready(String),
    /// No `docker` program on the PATH.
    Missing,
    /// The program is there, but the engine doesn't answer.
    Stopped,
    /// The engine runs, but this user may not use its socket.
    NoAccess,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataInfo {
    pub dir: PathBuf,
    /// The folder comes from `JAZARI_HOME`.
    pub from_env: bool,
    /// Where the secrets live.
    pub secrets: &'static str,
    pub settings_file: PathBuf,
    /// How many of `of` hook events have a jazari hook in Claude Code's settings.
    pub hook_events: usize,
    pub hook_events_of: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connections {
    pub claude: ClaudeInfo,
    pub telegram: TelegramInfo,
    pub background: BackgroundInfo,
    pub docker: DockerState,
    pub data: DataInfo,
}

/// Everything [`build`] needs, as plain values and small functions, so a test can set each one.
pub struct Inputs<'a> {
    /// The `jazari` settings object (`accounts::settings()`).
    pub settings: &'a Value,
    pub token_stored: &'a dyn Fn(&str) -> bool,
    pub bot_stored: &'a dyn Fn(&str) -> bool,
    pub paired: &'a dyn Fn(&str) -> bool,
    /// The supervisor's heartbeat is recent.
    pub heartbeat: bool,
    /// The process that holds the supervisor's lock.
    pub lock_pid: Option<u32>,
    /// A bridge, or the supervisor's Telegram thread, holds the bridge lock.
    pub bridge_lock: bool,
    /// The service manager's name, or None when this system has none.
    pub manager: Option<&'static str>,
    pub supervisor_service: Observed,
    pub supervisor_service_id: String,
    pub bridge_service: Observed,
    pub docker: DockerState,
    pub data_dir: PathBuf,
    pub from_env: bool,
    pub secrets: &'static str,
    /// Claude Code's `settings.json`, when it could be read.
    pub claude_settings: Option<&'a Value>,
    pub claude_settings_file: PathBuf,
    pub hook_events: &'a [&'a str],
}

/// The pure part: builds the picture from the inputs.
pub fn build(i: &Inputs) -> Connections {
    let list: Vec<ClaudeToken> = accounts::claude_tokens(i.settings);
    let mut tokens: Vec<TokenInfo> = list
        .iter()
        .map(|t| TokenInfo { id: t.id.clone(), name: t.name.clone(), plan: t.plan.clone(), skipped: !t.use_it, stored: (i.token_stored)(&t.id), next: false })
        .collect();
    if let Some(t) = tokens.iter_mut().find(|t| t.usable()) {
        t.next = true;
    }
    let claude = ClaudeInfo { tokens, auto_switch: accounts::auto_switch(i.settings) };

    let active = accounts::active_bot(i.settings);
    let bots: Vec<TelegramBot> = accounts::telegram_bots(i.settings);
    let bots = bots
        .iter()
        .map(|b| BotInfo { id: b.id.clone(), name: b.name.clone(), username: b.username.clone(), active: b.id == active, stored: (i.bot_stored)(&b.id), paired: (i.paired)(&b.id) })
        .collect();
    let telegram = TelegramInfo { bots, listening: i.bridge_lock };

    let s = &i.supervisor_service;
    let running = i.heartbeat;
    let how = match (running, s.state.running) {
        (false, _) => None,
        (true, true) => Some(How::Service),
        (true, false) => Some(How::Process),
    };
    let pid = if how == Some(How::Service) { s.state.pid.or(i.lock_pid) } else { i.lock_pid };
    let last_exit = if running { None } else { s.state.last_exit.clone() };
    let supervisor = SupervisorInfo { running, how, pid, installed: s.installed, last_exit, log: s.log.clone(), log_exists: s.log.exists() };
    let background = BackgroundInfo { supervisor, manager: i.manager, supervisor_service: i.supervisor_service_id.clone(), bridge_service: i.bridge_service.state.running };

    let hooks = i.claude_settings.map_or(0, |s| i.hook_events.iter().filter(|e| event_has_jazari_hook(s, e)).count());
    let data = DataInfo {
        dir: i.data_dir.clone(),
        from_env: i.from_env,
        secrets: i.secrets,
        settings_file: i.claude_settings_file.clone(),
        hook_events: hooks,
        hook_events_of: i.hook_events.len(),
    };
    Connections { claude, telegram, background, docker: i.docker.clone(), data }
}

/// Whether a hook command runs a file named `jazari` (`jazari.exe` on Windows), quoted or not.
fn runs_jazari(command: &str) -> bool {
    let c = command.trim_start();
    let program = match c.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or(""),
        None => c.split_whitespace().next().unwrap_or(""),
    };
    let name = program.rsplit(['/', '\\']).next().unwrap_or("");
    name == "jazari" || name.eq_ignore_ascii_case("jazari.exe")
}

fn event_has_jazari_hook(settings: &Value, event: &str) -> bool {
    settings["hooks"][event]
        .as_array()
        .is_some_and(|l| l.iter().any(|e| e["hooks"].as_array().is_some_and(|hs| hs.iter().any(|h| h["command"].as_str().is_some_and(runs_jazari)))))
}

fn short(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

const ADD_TOKEN: &str = "Run `claude setup-token`, then `jazari build claude add <name>`.";
const START_SUPERVISOR: &str = "Press `S` in Build, or run `jazari build service install supervisor`.";
const START_SUPERVISOR_PLAIN: &str = "Press `S` in Build, or run `jazari build supervisor` in a terminal that stays open.";

impl Connections {
    /// Every connection that must be OK for jazari to build is OK.
    pub fn ready(&self) -> bool {
        self.rows().iter().all(|r| r.need == Need::Optional || r.health == Health::Ok)
    }

    /// The lines of the compact block.
    pub fn rows(&self) -> Vec<Row> {
        vec![self.claude_row(), self.telegram_row(), self.background_row(), self.docker_row()]
    }

    fn docker_row(&self) -> Row {
        let row = |health, summary: String, fix: Option<String>| Row { name: "Docker", need: Need::Required, health, summary, fix };
        match &self.docker {
            DockerState::Ready(v) => row(Health::Ok, format!("Running · engine {v}"), None),
            DockerState::Missing => row(
                Health::Missing,
                "Not installed.".into(),
                Some(format!("{}.", super::sandbox::docker_install_hint())),
            ),
            DockerState::Stopped => row(
                Health::Missing,
                "Installed, but not running.".into(),
                Some(if cfg!(target_os = "linux") { "Run `sudo systemctl start docker`.".into() } else { "Open Docker Desktop.".into() }),
            ),
            DockerState::NoAccess => row(
                Health::Missing,
                "Running, but jazari may not use it.".into(),
                Some("Run `sudo usermod -aG docker $USER`, then log out and back in.".into()),
            ),
        }
    }

    fn claude_row(&self) -> Row {
        let c = &self.claude;
        let row = |health, summary: String, fix: Option<String>| Row { name: "Claude Code", need: Need::Required, health, summary, fix };
        let Some(next) = c.next() else {
            let saved = c.tokens.len();
            // A saved token that is skipped, or that has no secret: name the one to fix.
            let fix = if let Some(t) = c.tokens.iter().find(|t| t.skipped && t.stored) {
                format!("Run `jazari build claude skip {} off`.", t.name)
            } else if let Some(t) = c.tokens.iter().find(|t| !t.stored && !t.skipped).filter(|t| t.name != accounts::DEFAULT || saved > 1) {
                format!("Run `jazari build claude add {}` and paste the token from `claude setup-token`.", t.name)
            } else {
                ADD_TOKEN.to_string()
            };
            return row(Health::Missing, "No token can run tasks.".into(), Some(fix));
        };
        let plan = next.plan.as_deref().map(|p| format!(" ({p})")).unwrap_or_default();
        let mut s = format!("{} saved · next task: {}{plan} · auto-switch {}", c.tokens.len(), next.name, if c.auto_switch { "on" } else { "off" });
        let skipped = c.tokens.iter().filter(|t| t.skipped).count();
        let bare = c.tokens.iter().filter(|t| !t.stored && !t.skipped).count();
        if skipped > 0 {
            s.push_str(&format!(" · {skipped} skipped"));
        }
        if bare > 0 {
            s.push_str(&format!(" · {bare} without a token"));
        }
        row(Health::Ok, s, None)
    }

    fn telegram_row(&self) -> Row {
        let t = &self.telegram;
        let row = |health, summary: String, fix: Option<String>| Row { name: "Telegram", need: Need::Optional, health, summary, fix };
        let Some(b) = t.active() else {
            return row(Health::Missing, "Not set up. You can leave it: it only lets you use jazari from your phone.".into(), Some("Run `jazari build telegram add <name>`, then `jazari build telegram pair`.".into()));
        };
        let pair = pair_cmd(b);
        if !b.stored {
            let add = format!("jazari build telegram add {}", b.name);
            return row(Health::Missing, "Not set up. You can leave it: it only lets you use jazari from your phone.".into(), Some(format!("Run `{add}`, then `{pair}`.")));
        }
        let who = bot_label(b);
        if !b.paired {
            return row(Health::Check, format!("{who} · token stored, but no chat is paired"), Some(format!("Run `{pair}`.")));
        }
        let mut s = format!("{who} · paired · {}", count(t.bots.len(), "bot saved", "bots saved"));
        if t.listening {
            s.push_str(" · answering");
        } else {
            s.push_str(if self.background.supervisor.running { " · not answering yet: the supervisor tries again every minute" } else { " · not answering: the supervisor is stopped" });
        }
        row(Health::Ok, s, None)
    }

    fn background_row(&self) -> Row {
        let b = &self.background;
        let s = &b.supervisor;
        let row = |health, summary: String, fix: Option<String>| Row { name: "Background", need: Need::Required, health, summary, fix };
        if !s.running {
            let mut sum = "Stopped, so no task starts and Telegram is silent.".to_string();
            if s.installed {
                sum.push_str(&format!(" Its service is installed (last exit {}).", s.last_exit.as_deref().unwrap_or("unknown")));
            }
            let fix = if b.manager.is_some() { START_SUPERVISOR } else { START_SUPERVISOR_PLAIN };
            return row(Health::Missing, sum, Some(fix.into()));
        }
        let mut sum = format!("Running · {}", self.how_short());
        if let Some(pid) = s.pid {
            sum.push_str(&format!(" · pid {pid}"));
        }
        sum.push_str(&format!(" · log {}", short(&s.log)));
        row(Health::Ok, sum, None)
    }

    /// How the supervisor runs, in two or three words.
    fn how_short(&self) -> &'static str {
        match (&self.background.supervisor.how, self.background.manager) {
            (Some(How::Service), Some("systemd")) => "systemd user unit",
            (Some(How::Service), _) => "launchd agent",
            (Some(How::Process), _) => "plain process",
            (None, _) => "not running",
        }
    }

    /// How the supervisor runs, in words.
    pub fn how_text(&self) -> String {
        let b = &self.background;
        match b.supervisor.how {
            Some(How::Service) => format!("{} {}", self.how_short(), b.supervisor_service),
            _ => self.how_short().to_string(),
        }
    }

    /// The detail text: a heading per group, then short lines.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let rows = self.rows();
        let head = |out: &mut Vec<Line>, title: &str, r: &Row| {
            out.push(Line::new(Tone::Head, format!("{title} · {} · {}", r.need.word(), r.health.word())));
        };

        // Claude Code accounts
        head(&mut out, "Claude Code accounts", &rows[0]);
        let c = &self.claude;
        out.push(Line::new(tone(rows[0].health), format!("  {}", rows[0].summary)));
        for t in &c.tokens {
            let mark = if t.next { "▸" } else { " " };
            let mut notes = Vec::new();
            if t.next {
                notes.push("next task runs on it");
            }
            if t.skipped {
                notes.push("skipped");
            }
            notes.push(if t.stored { "token stored" } else { "no token stored" });
            let tone = if t.usable() { Tone::Plain } else { Tone::Dim };
            out.push(Line::new(tone, format!("  {mark} {:<14} {:<6} {}", t.name, t.plan.as_deref().unwrap_or("-"), notes.join(" · "))));
        }
        out.push(Line::new(
            Tone::Dim,
            if c.auto_switch {
                "  Auto-switch is on: when the first token is full, the next task runs on the next token.".to_string()
            } else {
                "  Auto-switch is off: when the first token is full, jazari waits. Turn it on: `jazari build claude auto-switch on`.".to_string()
            },
        ));
        out.push(Line::new(
            Tone::Dim,
            if c.next().is_some() {
                "  jazari's own calls (sorting your messages, discussions) use the same token.".to_string()
            } else {
                "  jazari's own calls (sorting your messages, discussions) use your own Claude Code login, because no token is stored.".to_string()
            },
        ));
        if let Some(f) = &rows[0].fix {
            out.push(Line::new(Tone::Bad, format!("  Fix: {f}")));
        }
        out.push(Line::new(Tone::Dim, "  Change them: `jazari build claude tokens|add|use|order|skip|remove`.".into()));

        // Telegram
        out.push(Line::new(Tone::Plain, String::new()));
        head(&mut out, "Telegram bots", &rows[1]);
        let t = &self.telegram;
        out.push(Line::new(tone(rows[1].health), format!("  {}", rows[1].summary)));
        for b in &t.bots {
            let mark = if b.active { "▸" } else { " " };
            let state = match (b.stored, b.paired) {
                (false, _) => "no token stored",
                (true, true) => "token stored · paired",
                (true, false) => "token stored · not paired",
            };
            let user = b.username.as_deref().map(|u| format!("@{u}")).unwrap_or_else(|| "-".into());
            out.push(Line::new(if b.stored && b.paired { Tone::Plain } else { Tone::Dim }, format!("  {mark} {:<14} {:<20} {}{}", b.name, user, state, if b.active { " · in use" } else { "" })));
        }
        out.push(Line::new(Tone::Dim, "  Telegram never reaches the sessions you start yourself. Nothing is sent before you set it up.".into()));
        if let Some(f) = &rows[1].fix {
            out.push(Line::new(if rows[1].health == Health::Check { Tone::Warn } else { Tone::Dim }, format!("  To set it up: {f}")));
        }
        if self.background.bridge_service {
            out.push(Line::new(Tone::Dim, "  The Telegram bridge also runs as a service: `jazari build service status`.".into()));
        }

        // Background work
        out.push(Line::new(Tone::Plain, String::new()));
        head(&mut out, "Background work", &rows[2]);
        let b = &self.background;
        let s = &b.supervisor;
        if s.running {
            let pid = s.pid.map(|p| format!(" · pid {p}")).unwrap_or_default();
            out.push(Line::new(tone(rows[2].health), format!("  Supervisor: running · {}{pid}", self.how_text())));
        } else if s.installed {
            out.push(Line::new(tone(rows[2].health), format!("  Supervisor: stopped. Its service is installed, but not running (last exit {}).", s.last_exit.as_deref().unwrap_or("unknown"))));
        } else {
            out.push(Line::new(tone(rows[2].health), "  Supervisor: stopped".to_string()));
        }
        out.push(Line::new(Tone::Plain, format!("  Log: {}{}", s.log.display(), if s.log_exists { "" } else { " (not written yet)" })));
        out.push(Line::new(
            Tone::Dim,
            match b.manager {
                Some(m) => format!("  Starts at login: {}. Service manager: {m}.", if s.installed { "yes" } else { "no" }),
                None => "  This system has no service manager, so the supervisor runs as a plain process and does not start at login.".to_string(),
            },
        ));
        out.push(Line::new(Tone::Dim, "  The supervisor runs the tasks and takes your Telegram messages. `S` starts or stops both. More: `jazari build service status`.".into()));
        if let Some(f) = &rows[2].fix {
            out.push(Line::new(Tone::Bad, format!("  Fix: {f}")));
        }

        // Docker
        out.push(Line::new(Tone::Plain, String::new()));
        head(&mut out, "Docker", &rows[3]);
        out.push(Line::new(tone(rows[3].health), format!("  {}", rows[3].summary)));
        out.push(Line::new(Tone::Dim, "  Each product's tasks run in its own container, so no task starts without Docker.".into()));
        if let Some(f) = &rows[3].fix {
            out.push(Line::new(Tone::Bad, format!("  Fix: {f}")));
        }

        // Where things are kept
        out.push(Line::new(Tone::Plain, String::new()));
        out.push(Line::new(Tone::Head, "Where jazari keeps things".into()));
        let d = &self.data;
        out.push(Line::new(Tone::Plain, format!("  Data: {}{}", d.dir.display(), if d.from_env { " (set by JAZARI_HOME)" } else { "" })));
        out.push(Line::new(Tone::Plain, format!("  Secrets: {}. They are never written to jazari's files.", d.secrets)));
        let hooks = if d.hook_events == 0 {
            format!("not installed in {}. Run `jazari install` to watch your sessions.", short(&d.settings_file))
        } else if d.hook_events == d.hook_events_of {
            format!("installed for all {} events in {}", d.hook_events_of, short(&d.settings_file))
        } else {
            format!("installed for {} of {} events in {}. Run `jazari install` to add the rest.", d.hook_events, d.hook_events_of, short(&d.settings_file))
        };
        out.push(Line::new(Tone::Plain, format!("  Claude Code hooks: {hooks}")));
        out
    }

    /// The same picture for scripts.
    pub fn json(&self) -> Value {
        let rows = self.rows();
        let row = |r: &Row| json!({ "required": r.need == Need::Required, "status": r.health.word().to_lowercase(), "ok": r.health == Health::Ok, "summary": r.summary, "fix": r.fix });
        let c = &self.claude;
        let t = &self.telegram;
        let b = &self.background;
        let s = &b.supervisor;
        let mut claude = row(&rows[0]);
        claude["auto_switch"] = c.auto_switch.into();
        claude["usable"] = c.usable().into();
        claude["next"] = c.next().map(|t| t.name.clone()).into();
        claude["own_calls_use"] = if c.next().is_some() { "the token in use" } else { "your own Claude Code login" }.into();
        claude["tokens"] = c
            .tokens
            .iter()
            .map(|t| json!({ "id": t.id, "name": t.name, "plan": t.plan, "skipped": t.skipped, "token_stored": t.stored, "next": t.next }))
            .collect::<Vec<_>>()
            .into();
        let mut telegram = row(&rows[1]);
        telegram["active"] = t.active().map(|b| b.name.clone()).into();
        telegram["listening"] = t.listening.into();
        telegram["bots"] = t
            .bots
            .iter()
            .map(|b| json!({ "id": b.id, "name": b.name, "username": b.username, "active": b.active, "token_stored": b.stored, "paired": b.paired }))
            .collect::<Vec<_>>()
            .into();
        let mut background = row(&rows[2]);
        background["supervisor"] = json!({
            "running": s.running,
            "how": s.how.as_ref().map(|h| match h {
                How::Service => if b.manager == Some("systemd") { "systemd" } else { "launchd" },
                How::Process => "process",
            }),
            "pid": s.pid,
            "service": b.supervisor_service,
            "service_installed": s.installed,
            "last_exit": s.last_exit,
            "log": s.log,
            "log_exists": s.log_exists,
        });
        background["service_manager"] = b.manager.into();
        background["bridge_service_running"] = b.bridge_service.into();
        let mut docker = row(&rows[3]);
        docker["state"] = match &self.docker {
            DockerState::Ready(_) => "ready",
            DockerState::Missing => "missing",
            DockerState::Stopped => "stopped",
            DockerState::NoAccess => "no_access",
        }
        .into();
        docker["version"] = match &self.docker {
            DockerState::Ready(v) => Some(v.clone()),
            _ => None,
        }
        .into();
        json!({
            "ready": self.ready(),
            "claude": claude,
            "telegram": telegram,
            "background": background,
            "docker": docker,
            "data": {
                "dir": self.data.dir,
                "from_jazari_home": self.data.from_env,
                "secrets": self.data.secrets,
                "claude_hooks": { "events_with_hook": self.data.hook_events, "events": self.data.hook_events_of, "settings": self.data.settings_file },
            },
        })
    }

    /// What `jazari build connections` prints.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for l in self.lines() {
            out.push_str(&l.text);
            out.push('\n');
        }
        out.push_str(if self.ready() { "\nEverything required is OK.\n" } else { "\nSomething required is missing: see Fix above.\n" });
        out
    }
}

fn tone(h: Health) -> Tone {
    match h {
        Health::Ok => Tone::Ok,
        Health::Missing => Tone::Bad,
        Health::Check => Tone::Warn,
    }
}

fn bot_label(b: &BotInfo) -> String {
    b.username.as_deref().map(|u| format!("@{u}")).unwrap_or_else(|| b.name.clone())
}

fn pair_cmd(b: &BotInfo) -> String {
    accounts::AccountCmd::PairBot((b.id != accounts::DEFAULT).then(|| b.name.clone())).cli()
}

/// How the Build view colors a detail line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Head,
    Plain,
    Dim,
    Ok,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub tone: Tone,
    pub text: String,
}

impl Line {
    fn new(tone: Tone, text: String) -> Self {
        Line { tone, text }
    }
}

/// Where the secrets live on this system.
pub fn secrets_place() -> &'static str {
    if cfg!(target_os = "macos") {
        "the macOS Keychain, or an environment variable"
    } else if cfg!(unix) {
        "the Secret Service (GNOME Keyring or KWallet), or an environment variable"
    } else {
        "environment variables"
    }
}

/// Asks the Docker engine for its version.
pub fn docker_state() -> DockerState {
    let out = std::process::Command::new("docker").args(["version", "--format", "{{.Server.Version}}"]).stdin(std::process::Stdio::null()).output();
    match out {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DockerState::Missing,
        Err(_) => DockerState::Stopped,
        Ok(o) if o.status.success() => DockerState::Ready(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Ok(o) if String::from_utf8_lossy(&o.stderr).to_lowercase().contains("permission denied") => DockerState::NoAccess,
        Ok(_) => DockerState::Stopped,
    }
}

/// Collects the real inputs and builds the picture. It reads the secret store, the service manager
/// and the store file, so it can block: call it on a thread.
pub fn gather() -> Connections {
    let j = accounts::settings();
    let token_stored = |id: &str| super::secrets::get(&super::secrets::claude_token_service(id)).is_some();
    let bot_stored = |id: &str| super::secrets::get(&super::secrets::telegram_token_service(id)).is_some();
    let paired = |id: &str| super::chat_of(id).is_ok();
    let data = crate::data_dir();
    let db = super::dir().join("jazari.db");
    let heartbeat = db.exists() && super::store::Store::open(&db).is_ok_and(|s| super::supervisor_running(&s, crate::now()));
    let env = service::Env::real().ok();
    let manager = env.as_ref().filter(|e| service::manager_available(e)).map(|_| service::manager_name());
    let observe = |part| env.as_ref().map(|e| service::observe(e, part)).unwrap_or_default();
    let claude_settings_file = crate::claude_dir().join("settings.json");
    let claude_settings: Option<Value> = std::fs::read_to_string(&claude_settings_file).ok().and_then(|t| serde_json::from_str(&t).ok());
    let events: Vec<&str> = crate::install::EVENTS.to_vec();
    build(&Inputs {
        settings: &j,
        token_stored: &token_stored,
        bot_stored: &bot_stored,
        paired: &paired,
        heartbeat,
        lock_pid: service::lock_holder(&service::lock_path(&data)),
        bridge_lock: service::lock_held(&super::dir().join("bridge.lock")),
        manager,
        supervisor_service: observe(service::Part::Supervisor),
        supervisor_service_id: service::service_id(service::Part::Supervisor),
        bridge_service: observe(service::Part::Bridge),
        docker: docker_state(),
        data_dir: data.clone(),
        from_env: crate::home_override().is_some(),
        secrets: secrets_place(),
        claude_settings: claude_settings.as_ref(),
        claude_settings_file,
        hook_events: &events,
    })
}

/// A picture for tests of the Build view: one token, a paired bot and a running supervisor when
/// `ok`, and nothing set up when not.
#[cfg(test)]
pub fn sample(ok: bool) -> Connections {
    let j = if ok { json!({ "claude_tokens": [{ "id": "work", "name": "work", "plan": "max20" }] }) } else { json!({}) };
    let running = service::State { running: ok, pid: ok.then_some(4321), last_exit: None };
    let on = Observed { installed: ok, loaded: ok, state: running, file: "/u/jazari-supervisor.service".into(), log: "/u/.jazari/logs/supervisor.log".into() };
    build(&Inputs {
        settings: &j,
        token_stored: &|_| ok,
        bot_stored: &|_| ok,
        paired: &|_| ok,
        heartbeat: ok,
        lock_pid: None,
        bridge_lock: ok,
        manager: Some("systemd"),
        supervisor_service: on,
        supervisor_service_id: "jazari-supervisor.service".into(),
        bridge_service: Observed::default(),
        docker: if ok { DockerState::Ready("27.3.1".into()) } else { DockerState::Missing },
        data_dir: "/u/.jazari".into(),
        from_env: false,
        secrets: "the Secret Service",
        claude_settings: None,
        claude_settings_file: "/u/.claude/settings.json".into(),
        hook_events: &["Stop"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(running: bool, installed: bool) -> Observed {
        Observed {
            installed,
            loaded: installed,
            state: service::State { running, pid: running.then_some(4321), last_exit: (!running && installed).then(|| "1".to_string()) },
            file: "/home/u/.config/systemd/user/jazari-supervisor.service".into(),
            log: "/nonexistent/jazari/logs/supervisor.log".into(),
        }
    }

    struct Setup {
        settings: Value,
        stored: Vec<&'static str>,
        bots_stored: Vec<&'static str>,
        paired: Vec<&'static str>,
        heartbeat: bool,
        service: Observed,
        bridge_lock: bool,
        manager: Option<&'static str>,
        claude_settings: Option<Value>,
        docker: DockerState,
    }

    impl Setup {
        fn new() -> Self {
            Setup {
                settings: json!({}),
                stored: vec![],
                bots_stored: vec![],
                paired: vec![],
                heartbeat: false,
                service: observed(false, false),
                bridge_lock: false,
                manager: Some("systemd"),
                claude_settings: None,
                docker: DockerState::Ready("27.3.1".into()),
            }
        }

        fn build(&self) -> Connections {
            let events = ["SessionStart", "Stop"];
            build(&Inputs {
                settings: &self.settings,
                token_stored: &|id| self.stored.contains(&id),
                bot_stored: &|id| self.bots_stored.contains(&id),
                paired: &|id| self.paired.contains(&id),
                heartbeat: self.heartbeat,
                lock_pid: self.heartbeat.then_some(999),
                bridge_lock: self.bridge_lock,
                manager: self.manager,
                supervisor_service: self.service.clone(),
                supervisor_service_id: "jazari-supervisor.service".into(),
                bridge_service: observed(false, false),
                docker: self.docker.clone(),
                data_dir: "/data/.jazari".into(),
                from_env: false,
                secrets: "the Secret Service",
                claude_settings: self.claude_settings.as_ref(),
                claude_settings_file: "/home/u/.claude/settings.json".into(),
                hook_events: &events,
            })
        }
    }

    fn tokens(list: Value) -> Value {
        json!({ "claude_tokens": list })
    }

    #[test]
    fn a_new_setup_shows_what_is_missing_and_how_to_fix_it() {
        let c = Setup::new().build();
        let rows = c.rows();
        assert_eq!((rows[0].need, rows[0].health), (Need::Required, Health::Missing));
        assert_eq!(rows[0].fix.as_deref(), Some(ADD_TOKEN));
        assert_eq!((rows[1].need, rows[1].health), (Need::Optional, Health::Missing));
        assert!(rows[1].fix.as_deref().unwrap().contains("jazari build telegram add default"), "{:?}", rows[1].fix);
        assert_eq!((rows[2].need, rows[2].health), (Need::Required, Health::Missing));
        assert!(rows[2].fix.as_deref().unwrap().contains("`S`") && rows[2].fix.as_deref().unwrap().contains("jazari build service install supervisor"));
        assert!(!c.ready());
        assert!(c.lines().iter().any(|l| l.text.contains("your own Claude Code login")), "the fallback is named");
    }

    #[test]
    fn a_stored_token_makes_the_account_ok_and_names_the_next_one() {
        let mut s = Setup::new();
        s.settings = tokens(json!([
            { "id": "default", "name": "default" },
            { "id": "work", "name": "work", "plan": "max20" },
            { "id": "old", "name": "old", "use": false },
        ]));
        s.stored = vec!["work", "old"];
        let c = s.build();
        let r = &c.rows()[0];
        assert_eq!(r.health, Health::Ok);
        assert!(r.summary.contains("3 saved") && r.summary.contains("next task: work (max20)") && r.summary.contains("auto-switch off"), "{}", r.summary);
        assert!(r.summary.contains("1 skipped") && r.summary.contains("1 without a token"), "{}", r.summary);
        assert_eq!(c.claude.usable(), 1);
        assert_eq!(c.claude.next().map(|t| t.name.as_str()), Some("work"));
        let lines: Vec<String> = c.lines().into_iter().map(|l| l.text).collect();
        assert!(lines.iter().any(|l| l.contains("▸ work") && l.contains("next task runs on it") && l.contains("token stored")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("old") && l.contains("skipped")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("default") && l.contains("no token stored")), "{lines:?}");
    }

    #[test]
    fn the_fix_names_the_token_to_repair() {
        let mut s = Setup::new();
        s.settings = tokens(json!([{ "id": "old", "name": "old", "use": false }]));
        s.stored = vec!["old"];
        assert_eq!(s.build().rows()[0].fix.as_deref(), Some("Run `jazari build claude skip old off`."));
        s.stored = vec![];
        s.settings = tokens(json!([{ "id": "work", "name": "work" }]));
        assert!(s.build().rows()[0].fix.as_deref().unwrap().contains("jazari build claude add work"));
        s.settings = tokens(json!([]));
        assert_eq!(s.build().rows()[0].fix.as_deref(), Some(ADD_TOKEN));
    }

    #[test]
    fn auto_switch_shows() {
        let mut s = Setup::new();
        s.settings = json!({ "claude_auto_switch": true, "claude_tokens": [{ "id": "a", "name": "a" }] });
        s.stored = vec!["a"];
        assert!(s.build().rows()[0].summary.contains("auto-switch on"));
    }

    #[test]
    fn telegram_is_optional_and_goes_from_missing_to_check_to_ok() {
        let mut s = Setup::new();
        assert_eq!(s.build().rows()[1].health, Health::Missing);
        s.bots_stored = vec!["default"];
        let r = s.build().rows()[1].clone();
        assert_eq!(r.health, Health::Check);
        assert!(r.fix.as_deref().unwrap().contains("`jazari build telegram pair`"), "{:?}", r.fix);
        s.paired = vec!["default"];
        let r = s.build().rows()[1].clone();
        assert_eq!(r.health, Health::Ok);
        assert!(r.summary.contains("paired") && r.summary.contains("1 bot saved") && r.summary.contains("not answering"), "{}", r.summary);
        s.bridge_lock = true;
        assert!(s.build().rows()[1].summary.contains("· answering"));
    }

    #[test]
    fn the_active_bot_is_the_one_that_counts() {
        let mut s = Setup::new();
        s.settings = json!({
            "telegram_bot": "alerts",
            "telegram_bots": [{ "id": "default", "name": "default" }, { "id": "alerts", "name": "alerts", "username": "my_alerts_bot" }],
        });
        s.bots_stored = vec!["default", "alerts"];
        s.paired = vec!["default"];
        let c = s.build();
        let r = &c.rows()[1];
        assert_eq!(r.health, Health::Check, "the bot in use is not paired");
        assert!(r.summary.contains("@my_alerts_bot") && r.fix.as_deref().unwrap().contains("jazari build telegram pair alerts"), "{r:?}");
        let lines: Vec<String> = c.lines().into_iter().map(|l| l.text).collect();
        assert!(lines.iter().any(|l| l.contains("▸ alerts") && l.contains("not paired") && l.contains("in use")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("default") && l.contains("token stored · paired")), "{lines:?}");
    }

    #[test]
    fn the_supervisor_runs_as_a_service_or_a_plain_process() {
        let mut s = Setup::new();
        s.heartbeat = true;
        s.service = observed(true, true);
        let c = s.build();
        assert_eq!(c.background.supervisor.how, Some(How::Service));
        assert_eq!(c.background.supervisor.pid, Some(4321));
        assert!(c.how_text() == "systemd user unit jazari-supervisor.service" && c.rows()[2].summary.contains("systemd user unit") && c.rows()[2].summary.contains("pid 4321"), "{}", c.rows()[2].summary);
        assert_eq!(c.rows()[2].health, Health::Ok);

        s.service = observed(false, false);
        let c = s.build();
        assert_eq!(c.background.supervisor.how, Some(How::Process));
        assert_eq!(c.background.supervisor.pid, Some(999), "the pid comes from the lock");
        assert!(c.rows()[2].summary.contains("plain process"));

        s.manager = Some("launchd");
        s.service = observed(true, true);
        assert!(s.build().how_text().starts_with("launchd agent"));
    }

    #[test]
    fn a_stopped_supervisor_names_the_fix_and_an_installed_service() {
        let mut s = Setup::new();
        s.service = observed(false, true);
        let r = s.build().rows()[2].clone();
        assert_eq!(r.health, Health::Missing);
        assert!(r.summary.contains("installed (last exit 1)"), "{}", r.summary);
        s.manager = None;
        assert!(s.build().rows()[2].fix.as_deref().unwrap().contains("jazari build supervisor"));
    }

    #[test]
    fn the_hooks_are_counted_from_claude_codes_settings() {
        let mut s = Setup::new();
        assert_eq!(s.build().data.hook_events, 0);
        s.claude_settings = Some(json!({ "hooks": {
            "SessionStart": [{ "hooks": [{ "type": "command", "command": "\"/home/u/.cargo/bin/jazari\" hook" }] }],
            "Stop": [{ "hooks": [{ "type": "command", "command": "my-script" }] }],
        }}));
        let c = s.build();
        assert_eq!((c.data.hook_events, c.data.hook_events_of), (1, 2));
        assert!(c.lines().iter().any(|l| l.text.contains("installed for 1 of 2 events")));
        assert!(runs_jazari("jazari hook") && runs_jazari("C:\\bin\\jazari.exe hook") && !runs_jazari("echo jazari hook") && !runs_jazari("/bin/jazari-dev hook"));
    }

    #[test]
    fn docker_is_required_and_names_the_fix() {
        let mut s = Setup::new();
        assert_eq!(s.build().rows()[3].health, Health::Ok);
        s.docker = DockerState::Missing;
        let c = s.build();
        let r = &c.rows()[3];
        assert_eq!((r.name, r.need, r.health), ("Docker", Need::Required, Health::Missing));
        assert!(r.fix.as_deref().unwrap().starts_with("Install Docker"), "{r:?}");
        assert!(!c.ready(), "no task starts without Docker");
        assert!(c.text().contains("Docker · required · Missing"), "{}", c.text());
        assert_eq!(c.json()["docker"]["state"], "missing");
        s.docker = DockerState::NoAccess;
        assert!(s.build().rows()[3].fix.as_deref().unwrap().contains("usermod -aG docker"));
    }

    #[test]
    fn the_json_has_the_same_facts() {
        let mut s = Setup::new();
        s.settings = tokens(json!([{ "id": "work", "name": "work", "plan": "max5" }]));
        s.stored = vec!["work"];
        s.heartbeat = true;
        s.service = observed(true, true);
        let j = s.build().json();
        assert_eq!(j["claude"]["status"], "ok");
        assert_eq!((j["claude"]["required"].as_bool(), j["telegram"]["required"].as_bool()), (Some(true), Some(false)));
        assert_eq!(j["claude"]["next"], "work");
        assert_eq!(j["claude"]["tokens"][0]["token_stored"], true);
        assert_eq!(j["telegram"]["status"], "missing");
        assert_eq!(j["background"]["supervisor"]["how"], "systemd");
        assert_eq!(j["background"]["supervisor"]["pid"], 4321);
        assert_eq!(j["ready"], true, "telegram is optional");
        assert_eq!(j["data"]["claude_hooks"]["events"], 2);
    }

    #[test]
    fn the_text_ends_with_the_verdict() {
        let mut s = Setup::new();
        assert!(s.build().text().contains("Something required is missing"));
        s.settings = tokens(json!([{ "id": "work", "name": "work" }]));
        s.stored = vec!["work"];
        s.heartbeat = true;
        assert!(s.build().text().contains("Everything required is OK."));
    }

    #[test]
    fn a_held_lock_is_seen() {
        let dir = std::env::temp_dir().join(format!("jazari-conn-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bridge.lock");
        assert!(!service::lock_held(&path), "no file, no lock");
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).unwrap();
        assert!(!service::lock_held(&path));
        f.try_lock().unwrap();
        assert!(service::lock_held(&path));
        drop(f);
        assert!(!service::lock_held(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
