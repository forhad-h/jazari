//! `jazari watch focus`: free memory by closing apps that the work does not need. Nothing closes
//! without the founder, at the desk, in the terminal. Telegram may act only on jazari's sandbox,
//! so its card only names the apps and where to close them (`instruct::telegram_may`). Each close
//! is a polite Quit request, as ⌘Q sends, so an app with unsaved work asks to save and stays
//! open.
//!
//! Some apps are never offered: the app in front, call apps, terminals, Claude, container
//! engines, apps that run a Claude Code session, and the founder's keep list. A browser or Slack can hold a call that
//! jazari cannot see, so "Close all" leaves them out, and they are not offered at all while the
//! microphone is in use. An app's memory counts its helper processes too.
//!
//! The app list, the quit request and the actions log go through [`Sys`], so tests never close
//! a real app.

// Apps are listed and closed on macOS only; elsewhere the parsing helpers serve the tests.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// How long the founder has to answer a request.
pub const ANSWER_SECS: f64 = 600.0;
/// A new request comes at most this often.
pub const ASK_EVERY_SECS: f64 = 3600.0;
/// A session that called a browser tool this recently still needs Chrome.
const BROWSER_USE_SECS: f64 = 600.0;
/// Apps that use less memory than this are not worth a button.
const MIN_BYTES: u64 = 10_000_000;
/// At most this many apps are offered, largest first.
const MAX_APPS: usize = 8;
/// The prefix of every Claude in Chrome tool.
pub const BROWSER_TOOL: &str = "mcp__claude-in-chrome__";
const CHROME: &str = "com.google.Chrome";

/// Terminals, Claude, and macOS's own apps. Matched against the bundle id.
const KEEP: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "dev.warp.Warp",
    "com.mitchellh.ghostty",
    "com.github.wez.wezterm",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "io.alacritty",
    "co.zeit.hyper",
    "com.anthropic.claudefordesktop",
    "com.apple.finder",
    "com.apple.dock",
    "com.apple.systemuiserver",
    "com.apple.loginwindow",
    "com.apple.ActivityMonitor",
    // Container engines: quitting one stops every container, jazari's own workers too.
    // Entries that end with a dot match every bundle id that starts with them.
    "com.docker.",
    "com.electron.dockerdesktop",
    "dev.kdrag0n.MacVirt",
    "io.podman_desktop.PodmanDesktop",
];

/// Apps made for calls. jazari never closes them, because it cannot tell whether a call is
/// running. Each entry matches any bundle id that starts with it, so new versions of an app
/// (such as `com.microsoft.teams2`) match too.
const CALL_APPS: &[&str] = &[
    "us.zoom.",
    "com.microsoft.teams",
    "com.apple.FaceTime",
    "com.cisco.webex",
    "com.webex.",
    "Cisco-Systems.Spark",
    "com.skype.",
    "com.hnc.Discord",
    "net.whatsapp.WhatsApp",
    "desktop.WhatsApp",
    "org.whispersystems.signal-desktop",
    "ru.keepcoder.Telegram",
    "com.tdesktop.Telegram",
    "com.ringcentral.",
    "com.gotomeeting.",
    "com.logmein.GoToMeeting",
    "com.bluejeans.",
    "com.amazon.Amazon-Chime",
    "co.teamport.around",
];

/// Apps that can hold a call in a tab or a huddle: browsers (Meet and other web calls) and
/// Slack. Each one closes only through its own button, and never while the microphone is in use.
const MAYBE_CALL: &[&str] = &[
    "com.google.Chrome",
    "com.apple.Safari",
    "company.thebrowser.Browser",
    "org.mozilla.firefox",
    "com.microsoft.edgemac",
    "com.brave.Browser",
    "com.vivaldi.Vivaldi",
    "com.operasoftware.Opera",
    "com.tinyspeck.slackmacgap",
];

/// Words in an app's name that suggest calls. An app with such a name counts as a call app, so
/// a call app that is missing from [`CALL_APPS`] still stays open.
const CALL_WORDS: &[&str] = &["zoom", "teams", "facetime", "webex", "skype", "discord", "whatsapp", "signal", "telegram", "meet", "call", "phone"];

fn is_call_app(a: &App) -> bool {
    let name = a.name.to_lowercase();
    CALL_APPS.iter().any(|b| a.bundle.starts_with(b)) || CALL_WORDS.iter().any(|w| name.contains(w))
}

fn matches(list: &[&str], bundle: &str) -> bool {
    list.iter().any(|b| if b.ends_with('.') { bundle.starts_with(b) } else { bundle == *b || bundle.starts_with(&format!("{b}.")) })
}

// ---------- the running apps ----------

/// One running app, with the memory of all its processes.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    pub bundle: String,
    pub bytes: u64,
    /// The app the founder is using right now.
    pub front: bool,
    /// A Claude Code session runs inside it, for example in its built-in terminal.
    pub session: bool,
}

/// One app from `lsappinfo list`.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub bundle: String,
    pub path: String,
    pub pid: u32,
    pub front: bool,
}

/// The start of an app's entry in `lsappinfo list` output: `12) "Name" ASN:…:`, followed by
/// `(in front)` on the app in front. Returns the rest of the line after the number.
fn entry_head(line: &str) -> Option<&str> {
    let (num, rest) = line.trim_start().split_once(") \"")?;
    (!num.is_empty() && num.bytes().all(|b| b.is_ascii_digit())).then_some(rest)
}

/// The regular apps in `lsappinfo list` output, or None when no app is marked as the app in
/// front. jazari decides this before it leaves any app out. So when the app in front is a system
/// app that is never offered, jazari still knows that every listed app is not in front.
pub fn listing(text: &str) -> Option<Vec<Listed>> {
    text.lines().filter_map(entry_head).any(|rest| rest.contains("(in front)")).then(|| parse_lsappinfo(text))
}

/// The regular apps (those with a Dock icon) in `lsappinfo list` output. Menu bar helpers and
/// background-only processes are left out, and so are macOS's own services in `/System/Library`
/// (Finder, the Dock, loginwindow). Apps in `/System/Applications`, such as TextEdit and
/// Preview, stay in.
pub fn parse_lsappinfo(text: &str) -> Vec<Listed> {
    let mut out = Vec::new();
    let mut cur: Option<(Listed, bool)> = None;
    let field = |line: &str, key: &str| line.trim().strip_prefix(key).and_then(|v| v.strip_prefix('"')).and_then(|v| v.split('"').next()).map(String::from);
    let finish = |cur: Option<(Listed, bool)>, out: &mut Vec<Listed>| {
        if let Some((a, regular)) = cur
            && regular
            && a.pid > 0
            && !a.bundle.is_empty()
            && !a.path.starts_with("/System/Library/")
        {
            out.push(a);
        }
    };
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = entry_head(t) {
            finish(cur.take(), &mut out);
            let name = rest.split('"').next().unwrap_or("").to_string();
            cur = Some((Listed { name, bundle: String::new(), path: String::new(), pid: 0, front: rest.contains("(in front)") }, false));
            continue;
        }
        let Some((a, regular)) = cur.as_mut() else { continue };
        if let Some(b) = field(t, "bundleID=") {
            a.bundle = b;
        } else if let Some(p) = field(t, "bundle path=") {
            a.path = p;
        } else if let Some(rest) = t.strip_prefix("pid = ") {
            a.pid = rest.split_whitespace().next().and_then(|p| p.parse().ok()).unwrap_or(0);
            *regular = rest.contains("type=\"Foreground\"");
        }
    }
    finish(cur, &mut out);
    // An app inside another app's bundle, such as Docker Desktop's window inside Docker.app, is
    // part of that app: it gets no button of its own, and its memory counts toward the outer app.
    // Every bundle counts here, menu bar helpers and background apps too.
    let paths: Vec<String> = text.lines().filter_map(|l| field(l.trim_start(), "bundle path=")).filter(|p| p.ends_with(".app")).map(|p| format!("{p}/")).collect();
    out.retain(|a| !paths.iter().any(|p| a.path.starts_with(p.as_str())));
    out
}

/// One process, as the app list needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub parent: Option<u32>,
    pub exe: Option<PathBuf>,
    pub bytes: u64,
    /// The process is Claude Code.
    pub claude: bool,
}

/// Joins the listed apps with the processes. Each process counts toward the app whose bundle
/// holds its executable, so the helper processes of a browser or an Electron app count too.
pub fn group(listed: &[Listed], procs: &[Proc]) -> Vec<App> {
    let owner = |exe: &Path| listed.iter().position(|l| exe.starts_with(&l.path));
    let mut bytes = vec![0u64; listed.len()];
    let mut by_pid = std::collections::HashMap::new();
    for p in procs {
        let i = p.exe.as_deref().and_then(owner).or_else(|| listed.iter().position(|l| l.pid == p.pid));
        if let Some(i) = i {
            bytes[i] += p.bytes;
        }
        by_pid.insert(p.pid, (p.parent, i));
    }
    // An app runs a session when a Claude Code process has one of the app's processes among its
    // parents.
    let mut session = vec![false; listed.len()];
    for p in procs.iter().filter(|p| p.claude) {
        let mut next = p.parent;
        for _ in 0..64 {
            let Some(pid) = next.filter(|pid| *pid > 1) else { break };
            let Some((parent, owner)) = by_pid.get(&pid) else { break };
            if let Some(i) = owner {
                session[*i] = true;
            }
            next = *parent;
        }
    }
    listed.iter().enumerate().map(|(i, l)| App { name: l.name.clone(), bundle: l.bundle.clone(), bytes: bytes[i], front: l.front, session: session[i] }).collect()
}

// ---------- what to offer ----------

/// One app in a request, and what happened to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub bundle: String,
    pub bytes: u64,
    /// It can hold a call, so only its own button closes it.
    pub alone: bool,
    #[serde(default)]
    pub state: State,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Open,
    Closed,
    /// It got the Quit request and is still running, most often because of unsaved work.
    StillOpen,
    /// jazari did not ask it to quit, for this reason.
    Left(String),
}

/// An app that is not offered, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Skipped {
    pub name: String,
    pub bundle: String,
    pub why: &'static str,
}

/// What jazari needs to know besides the app list to decide what it may offer.
#[derive(Clone, Debug, Default)]
pub struct Rules {
    /// App names or bundle ids that the founder wants kept.
    pub keep: Vec<String>,
    /// Whether the microphone is in use; None when jazari cannot tell, which counts as in use.
    pub mic: Option<bool>,
    /// A session called a browser tool in the last 10 minutes.
    pub browser_used: bool,
}

/// The apps that may be offered, largest first, and the apps left out with the reason.
pub fn offer(apps: &[App], rules: &Rules) -> (Vec<Item>, Vec<Skipped>) {
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    let kept = |a: &App| rules.keep.iter().any(|k| k.eq_ignore_ascii_case(&a.name) || k.eq_ignore_ascii_case(&a.bundle));
    for a in apps {
        let maybe_call = matches(MAYBE_CALL, &a.bundle);
        let why = if a.front {
            Some("it is the app in front")
        } else if is_call_app(a) {
            Some("it is a call app")
        } else if matches(KEEP, &a.bundle) || kept(a) {
            Some("it is on the keep list")
        } else if a.session {
            Some("a Claude Code session runs in it")
        } else if maybe_call && rules.mic != Some(false) {
            Some("the microphone is in use, so it might hold a call")
        } else if a.bundle == CHROME && rules.browser_used {
            Some("a session used it in the last 10 minutes")
        } else if a.bytes < MIN_BYTES {
            Some("it uses little memory")
        } else {
            None
        };
        match why {
            Some(why) => skipped.push(Skipped { name: a.name.clone(), bundle: a.bundle.clone(), why }),
            None => items.push(Item { name: a.name.clone(), bundle: a.bundle.clone(), bytes: a.bytes, alone: maybe_call, state: State::Open }),
        }
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    for i in items.drain(MAX_APPS.min(items.len())..) {
        skipped.push(Skipped { name: i.name, bundle: i.bundle, why: "it is not among the largest apps" });
    }
    (items, skipped)
}

// ---------- the machine ----------

/// Everything focus reads from or does to the machine, so tests can replace it.
pub trait Sys {
    fn now(&self) -> f64;
    /// The running apps; None when jazari cannot tell which app is in front, or on a system
    /// where it cannot close apps.
    fn apps(&mut self) -> Option<Vec<App>>;
    fn rules(&mut self) -> Rules;
    /// Sends each app the Quit request, waits a little, and returns the bundles still running.
    fn quit(&mut self, bundles: &[String]) -> Vec<String>;
    /// Adds a line to the actions log.
    fn record(&mut self, what: &str, target: &str, outcome: &str, detail: &str);
    /// Remembers an app that jazari closed, so it may open it again.
    fn closed(&mut self, item: &Item);
}

// ---------- a request ----------

/// One question to the founder: the apps, the one-time code that the buttons carry, and the
/// answers so far. It lives in `focus-request.json`, and the Telegram bridge reads it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub code: String,
    pub created: f64,
    pub expires: f64,
    /// `memory 91% used, swap 5.2 GiB`
    pub load: String,
    pub apps: Vec<Item>,
    /// The Telegram message that shows the request, after the bridge sent it.
    #[serde(default)]
    pub message: Option<i64>,
    /// The saved Telegram bot that sent that message; None for `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default)]
    pub end: Option<End>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    All,
    NotNow,
    Expired,
}

/// A button press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tap {
    App(usize),
    All,
    NotNow,
}

/// `fc:7f3a9c21:3` → the code and the tap. Button data holds the app's number, never its name,
/// because Telegram allows at most 64 bytes.
pub fn parse_tap(data: &str) -> Option<(&str, Tap)> {
    let mut parts = data.strip_prefix("fc:")?.splitn(2, ':');
    let code = parts.next().filter(|c| !c.is_empty())?;
    let tap = match parts.next()? {
        "all" => Tap::All,
        "no" => Tap::NotNow,
        n => Tap::App(n.parse().ok()?),
    };
    Some((code, tap))
}

impl Request {
    pub fn new(code: String, now: f64, load: String, apps: Vec<Item>) -> Self {
        Request { code, created: now, expires: now + ANSWER_SECS, load, apps, message: None, bot: None, end: None }
    }

    /// Still waiting for the founder.
    pub fn live(&self, now: f64) -> bool {
        self.end.is_none() && now < self.expires
    }

    /// Ends a request that got no answer in time; true when it changed.
    pub fn expire(&mut self, now: f64) -> bool {
        let due = self.end.is_none() && now >= self.expires;
        if due {
            self.end = Some(End::Expired);
        }
        due
    }

    /// Acts on a button press; true when the request changed. An unknown code, a request that
    /// ended or expired, and an app that was already handled all change nothing.
    pub fn tap(&mut self, code: &str, tap: Tap, sys: &mut dyn Sys) -> bool {
        if code != self.code || !self.live(sys.now()) {
            return false;
        }
        let picks: Vec<usize> = match tap {
            Tap::NotNow => {
                self.end = Some(End::NotNow);
                sys.record("ask", "apps", "not-now", "");
                return true;
            }
            Tap::App(i) if self.apps.get(i).is_some_and(|a| a.state == State::Open) => vec![i],
            Tap::App(_) => return false,
            Tap::All => {
                self.end = Some(End::All);
                (0..self.apps.len()).filter(|i| self.apps[*i].state == State::Open && !self.apps[*i].alone).collect()
            }
        };
        self.close(&picks, sys);
        true
    }

    /// Asks the picked apps to quit. Each one is checked again first: an app that came to the
    /// front, or that the rules now leave out, stays open.
    fn close(&mut self, picks: &[usize], sys: &mut dyn Sys) {
        let Some(apps) = sys.apps() else {
            for &i in picks {
                self.apps[i].state = State::Left("jazari can't tell which app is in front".into());
            }
            return;
        };
        let (allowed, skipped) = offer(&apps, &sys.rules());
        let mut quit = Vec::new();
        for &i in picks {
            let bundle = &self.apps[i].bundle;
            if allowed.iter().any(|a| &a.bundle == bundle) {
                quit.push(i);
            } else {
                let why = skipped.iter().find(|s| &s.bundle == bundle).map_or("it is no longer running", |s| s.why);
                self.apps[i].state = State::Left(why.into());
                sys.record("quit-app", &self.apps[i].name, "kept", why);
            }
        }
        if quit.is_empty() {
            return;
        }
        let bundles: Vec<String> = quit.iter().map(|&i| self.apps[i].bundle.clone()).collect();
        let still = sys.quit(&bundles);
        for i in quit {
            let item = &mut self.apps[i];
            if still.contains(&item.bundle) {
                item.state = State::StillOpen;
                sys.record("quit-app", &item.name, "failed", "still open; it might have unsaved work");
            } else {
                item.state = State::Closed;
                sys.record("quit-app", &item.name, "done", &crate::clean::fmt_bytes(item.bytes));
                sys.closed(item);
            }
        }
    }

    /// The Telegram card: its text and its rows of buttons (label, callback data). It holds app
    /// names and sizes only, never window titles.
    pub fn card(&self) -> (String, Vec<Vec<(String, String)>>) {
        let total: u64 = self.apps.iter().map(|a| a.bytes).sum();
        let mut load = self.load.split(" · ").next().unwrap_or("").to_string();
        if let Some(first) = load.get(..1) {
            load = first.to_uppercase() + &load[1..];
        }
        let mut lines = vec![format!("{load}. Close apps to free about {}?", crate::clean::fmt_bytes(total))];
        let alone: Vec<&str> = self.apps.iter().filter(|a| a.alone).map(|a| a.name.as_str()).collect();
        if !alone.is_empty() {
            lines.push(format!("Close all leaves out {}, because a call might run there.", join(&alone)));
        }
        for a in &self.apps {
            match &a.state {
                State::Open => {}
                State::Closed => lines.push(format!("✅ {} closed.", a.name)),
                State::StillOpen => lines.push(format!("⚠️ {} is still open. It might have unsaved work.", a.name)),
                State::Left(why) => lines.push(format!("{} stays open: {why}.", a.name)),
            }
        }
        match self.end {
            Some(End::NotNow) => lines.push("Not now: jazari closes nothing more.".into()),
            Some(End::Expired) => lines.push("No answer in 10 minutes: jazari closes nothing more.".into()),
            Some(End::All) | None => {}
        }
        let mut rows = Vec::new();
        if self.end.is_none() {
            let open: Vec<(String, String)> = self
                .apps
                .iter()
                .enumerate()
                .filter(|(_, a)| a.state == State::Open)
                .map(|(i, a)| (format!("Close {} ({})", a.name, crate::clean::fmt_bytes(a.bytes)), format!("fc:{}:{i}", self.code)))
                .collect();
            rows.extend(open.chunks(2).map(<[_]>::to_vec));
            let mut last = Vec::new();
            if self.apps.iter().any(|a| a.state == State::Open && !a.alone) {
                last.push(("Close all".to_string(), format!("fc:{}:all", self.code)));
            }
            last.push(("Not now".to_string(), format!("fc:{}:no", self.code)));
            rows.push(last);
        }
        (lines.join("\n"), rows)
    }
}

fn join(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Whether a new request may be made: none was made in the last 60 minutes, and none is waiting.
pub fn may_ask(last: Option<&Request>, now: f64) -> bool {
    last.is_none_or(|r| !r.live(now) && now - r.created >= ASK_EVERY_SECS)
}

/// Makes a request for the apps that may be closed now; None when there is nothing to offer.
pub fn build(sys: &mut dyn Sys, code: String, load: String) -> Option<Request> {
    let apps = sys.apps()?;
    let (items, _) = offer(&apps, &sys.rules());
    (!items.is_empty()).then(|| Request::new(code, sys.now(), load, items))
}

// ---------- files ----------

fn request_path() -> PathBuf {
    crate::claude_data_dir().join("focus-request.json")
}

fn closed_path() -> PathBuf {
    crate::claude_data_dir().join("focus-closed.json")
}

fn write_json(path: &Path, v: &impl Serialize) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written beside it and renamed over it, so a reader never sees half a file.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

pub fn load_request() -> Option<Request> {
    serde_json::from_str(&std::fs::read_to_string(request_path()).ok()?).ok()
}

pub fn save_request(r: &Request) -> anyhow::Result<()> {
    write_json(&request_path(), r)
}

/// An app that jazari closed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Closed {
    pub name: String,
    pub bundle: String,
    pub at: f64,
}

fn load_closed() -> Vec<Closed> {
    std::fs::read_to_string(closed_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_closed(list: &[Closed]) -> anyhow::Result<()> {
    write_json(&closed_path(), &list)
}

/// A random one-time code of 8 hex digits.
fn code() -> String {
    let mut buf = [0u8; 4];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut buf)).is_err() {
        use std::hash::{BuildHasher, Hasher};
        buf.copy_from_slice(&std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes()[..4]);
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------- settings ----------

/// The `focus` settings: whether the watcher asks on its own, and the founder's keep list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub auto: bool,
    pub keep: Vec<String>,
}

impl Settings {
    pub fn from_value(v: Option<&Value>) -> Self {
        let auto = v.and_then(|v| v.get("auto")).and_then(Value::as_bool).unwrap_or(false);
        let keep = v.and_then(|v| v.get("keep")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
        Settings { auto, keep }
    }

    pub fn load() -> Self {
        Self::from_value(crate::settings::get("focus").as_ref())
    }

    pub(crate) fn save(&self) -> anyhow::Result<()> {
        crate::settings::set("focus", json!({ "auto": self.auto, "keep": self.keep }))
    }
}

// ---------- the real machine ----------

/// The real machine. Apps can be listed and closed on macOS only.
pub struct Machine;

impl Sys for Machine {
    fn now(&self) -> f64 {
        crate::now()
    }

    fn apps(&mut self) -> Option<Vec<App>> {
        real_apps()
    }

    fn rules(&mut self) -> Rules {
        Rules { keep: Settings::load().keep, mic: mic_in_use(), browser_used: browser_used(crate::now()) }
    }

    fn quit(&mut self, bundles: &[String]) -> Vec<String> {
        real_quit(bundles)
    }

    fn record(&mut self, what: &str, target: &str, outcome: &str, detail: &str) {
        let kind = match what {
            "quit-app" => crate::act::Kind::QuitApp,
            "open-app" => crate::act::Kind::OpenApp,
            _ => crate::act::Kind::Setting,
        };
        let target = if kind == crate::act::Kind::Setting { format!("focus-{what}:{target}") } else { target.to_string() };
        let a = crate::act::Action::new(kind, target).detail(detail);
        crate::act::record(&a, outcome, "");
    }

    fn closed(&mut self, item: &Item) {
        let mut list = load_closed();
        list.retain(|c| c.bundle != item.bundle);
        list.push(Closed { name: item.name.clone(), bundle: item.bundle.clone(), at: crate::now() });
        let _ = save_closed(&list);
    }
}

#[cfg(target_os = "macos")]
fn real_apps() -> Option<Vec<App>> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let out = std::process::Command::new("lsappinfo").arg("list").output().ok()?;
    // Without the app in front, every app might be the one the founder is using.
    let listed = listing(&String::from_utf8_lossy(&out.stdout))?;
    let mut sys = System::new();
    let what = ProcessRefreshKind::nothing().with_memory().with_exe(UpdateKind::OnlyIfNotSet).with_cmd(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
    let procs: Vec<Proc> = sys
        .processes()
        .iter()
        .map(|(pid, p)| {
            let cmd = p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
            Proc {
                pid: pid.as_u32(),
                parent: p.parent().map(|p| p.as_u32()),
                exe: p.exe().map(Path::to_path_buf),
                bytes: p.memory(),
                claude: is_session_process(&p.name().to_string_lossy(), p.exe(), &cmd),
            }
        })
        .collect();
    Some(group(&listed, &procs))
}

/// A Claude Code session's process. The Claude in Chrome extension starts Claude Code as its
/// helper (`--chrome-native-host`) under Chrome; that helper is no session.
fn is_session_process(name: &str, exe: Option<&Path>, cmd: &str) -> bool {
    crate::watch::looks_like_claude(name, exe, cmd) && !cmd.contains("--chrome-native-host")
}

#[cfg(not(target_os = "macos"))]
fn real_apps() -> Option<Vec<App>> {
    None
}

/// The JavaScript for Automation that asks one app to quit, through AppKit's
/// `NSRunningApplication.terminate`: the same polite Quit as ⌘Q. It acts only on running apps,
/// so it never starts one. It sends no Apple Event of its own, so macOS shows no Automation
/// permission dialog, which nobody could answer while the founder is away. A bundle id holds
/// only letters, digits, dots, dashes and underscores.
fn quit_script(bundle: &str) -> String {
    let id: String = bundle.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    format!("ObjC.import('AppKit'); var a = $.NSRunningApplication.runningApplicationsWithBundleIdentifier('{id}'); for (var i = 0; i < a.count; i++) {{ a.objectAtIndex(i).terminate; }}")
}

#[cfg(target_os = "macos")]
fn real_quit(bundles: &[String]) -> Vec<String> {
    use std::time::{Duration, Instant};
    for b in bundles {
        let child = std::process::Command::new("osascript")
            .args(["-l", "JavaScript", "-e", &quit_script(b)])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        // osascript returns at once; the limit only keeps a stuck one from holding the bridge.
        if let Ok(mut child) = child {
            let start = Instant::now();
            while child.try_wait().ok().flatten().is_none() {
                if start.elapsed() > Duration::from_secs(5) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    // Apps take a moment to quit; an app that shows a save dialog stays.
    let running = |b: &String| real_apps_any().is_some_and(|apps| apps.iter().any(|a| &a.bundle == b));
    let mut still: Vec<String> = bundles.to_vec();
    for _ in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        still.retain(running);
        if still.is_empty() {
            break;
        }
    }
    still
}

/// The running apps, also when none is in front.
#[cfg(target_os = "macos")]
fn real_apps_any() -> Option<Vec<Listed>> {
    let out = std::process::Command::new("lsappinfo").arg("list").output().ok()?;
    Some(parse_lsappinfo(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(target_os = "macos"))]
fn real_quit(bundles: &[String]) -> Vec<String> {
    bundles.to_vec()
}

/// Whether any app uses the microphone now, from CoreAudio; None when it cannot be read.
#[cfg(target_os = "macos")]
fn mic_in_use() -> Option<bool> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }
    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
    }
    let code = |s: &[u8; 4]| u32::from_be_bytes(*s);
    let read = |object: u32, selector: u32| -> Option<u32> {
        let address = Address { selector, scope: code(b"glob"), element: 0 };
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: both properties are one UInt32, and `size` says how much room `value` has.
        let status = unsafe { AudioObjectGetPropertyData(object, &address, 0, std::ptr::null(), &mut size, (&mut value as *mut u32).cast()) };
        (status == 0).then_some(value)
    };
    // The system object (1): its default input device, then whether any process uses it.
    let device = read(1, code(b"dIn ")).filter(|d| *d != 0)?;
    read(device, code(b"gone")).map(|running| running != 0)
}

#[cfg(not(target_os = "macos"))]
fn mic_in_use() -> Option<bool> {
    None
}

/// Whether any session called a Claude in Chrome tool in the last 10 minutes.
fn browser_used(now: f64) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(crate::claude_data_dir().join("events.jsonl")) else { return false };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(4 << 20)));
    let mut text = String::new();
    let _ = f.take(4 << 20).read_to_string(&mut text);
    used_browser_in(&text, now)
}

fn used_browser_in(events: &str, now: f64) -> bool {
    events.lines().rev().filter(|l| l.contains(BROWSER_TOOL)).filter_map(|l| serde_json::from_str::<Value>(l).ok()).any(|v| {
        v["tool_name"].as_str().is_some_and(|t| t.starts_with(BROWSER_TOOL)) && v["ts"].as_f64().is_some_and(|ts| now - ts < BROWSER_USE_SECS)
    })
}

/// Opens an app by its bundle id, without waiting for it.
fn open_app(bundle: &str) -> anyhow::Result<()> {
    anyhow::ensure!(cfg!(target_os = "macos"), "opening apps works only on macOS");
    crate::hook::detached(std::process::Command::new("open").args(["-b", bundle])).spawn()?;
    Ok(())
}

// ---------- entry points ----------

/// Called by the watcher on each check while memory or CPU is strained. With `--auto on`, at the
/// warning level for memory, it writes a request for the Telegram bridge, at most once an hour.
pub fn maybe_ask() {
    if !cfg!(target_os = "macos") || !Settings::load().auto || crate::act::paused() {
        return;
    }
    let Some(load) = crate::pressure::Load::read() else { return };
    if load.mem_pct() < crate::pressure::Limits::load().mem_strained_pct || !may_ask(load_request().as_ref(), crate::now()) {
        return;
    }
    let mut sys = Machine;
    if let Some(r) = build(&mut sys, code(), load.describe()) {
        let names: Vec<&str> = r.apps.iter().map(|a| a.name.as_str()).collect();
        sys.record("ask", "apps", if save_request(&r).is_ok() { "done" } else { "failed" }, &names.join(", "));
    }
}

/// The text that refuses a browser tool call while jazari opens Chrome again.
pub const CHROME_RETRY: &str = "jazari is opening Google Chrome, which it closed to free memory. Wait 15 seconds, then make the same call again.";

/// For the guard hook: a browser tool call while Chrome is closed because jazari closed it. Starts
/// Chrome and returns the refusal for this one call. Chrome that the founder closed stays closed.
pub fn reopen_for_tool(tool: &str) -> Option<&'static str> {
    if !tool.starts_with(BROWSER_TOOL) {
        return None;
    }
    let mut list = load_closed();
    let before = list.len();
    let refusal = reopen_core(tool, &mut list, real_apps_running, open_app);
    if list.len() != before {
        let _ = save_closed(&list);
    }
    if refusal.is_some() {
        Machine.record("open-app", "Google Chrome", "done", "a session called a browser tool");
    }
    refusal
}

/// The decision behind [`reopen_for_tool`]. Chrome leaves the closed list when it is running
/// again or when jazari starts it, so only the first browser call is refused.
fn reopen_core(tool: &str, closed: &mut Vec<Closed>, running: impl Fn(&str) -> bool, open: impl FnOnce(&str) -> anyhow::Result<()>) -> Option<&'static str> {
    if !tool.starts_with(BROWSER_TOOL) {
        return None;
    }
    let i = closed.iter().position(|c| c.bundle == CHROME)?;
    if running(CHROME) {
        closed.remove(i);
        return None;
    }
    open(CHROME).ok()?;
    closed.remove(i);
    Some(CHROME_RETRY)
}

#[cfg(target_os = "macos")]
fn real_apps_running(bundle: &str) -> bool {
    real_apps_any().is_some_and(|apps| apps.iter().any(|a| a.bundle == bundle))
}

#[cfg(not(target_os = "macos"))]
fn real_apps_running(_: &str) -> bool {
    false
}

/// The entry in the closed list that `name` (an app name or bundle id) refers to.
fn find_closed<'a>(list: &'a [Closed], name: &str) -> Option<&'a Closed> {
    list.iter().find(|c| c.name.eq_ignore_ascii_case(name) || c.bundle.eq_ignore_ascii_case(name))
}

#[derive(clap::Args)]
pub struct FocusArgs {
    /// Ask on Telegram when memory reaches the warning level (off by default).
    #[arg(long, value_parser = ["on", "off"])]
    auto: Option<String>,
    /// Never offer this app (its name, as the list shows it).
    #[arg(long, value_name = "APP")]
    keep: Option<String>,
    /// Take this app off the keep list.
    #[arg(long, value_name = "APP")]
    unkeep: Option<String>,
    /// Open an app again that jazari closed.
    #[arg(long, value_name = "APP")]
    reopen: Option<String>,
    /// Only list the apps and their memory.
    #[arg(long)]
    list: bool,
    /// Ask on Telegram, also from a terminal.
    #[arg(long)]
    telegram: bool,
}

/// `jazari watch focus`.
pub fn run(a: FocusArgs) -> anyhow::Result<()> {
    if let Some(on) = a.auto.as_deref() {
        let mut s = Settings::load();
        s.auto = on == "on";
        s.save()?;
        println!("{}", if s.auto { "jazari now tells you on Telegram which apps use the most memory when memory reaches the warning level. You close them at your computer with `jazari watch focus`." } else { "jazari no longer tells you on its own which apps to close." });
        return Ok(());
    }
    if a.keep.is_some() || a.unkeep.is_some() {
        let mut s = Settings::load();
        if let Some(k) = &a.keep
            && !s.keep.iter().any(|x| x.eq_ignore_ascii_case(k))
        {
            s.keep.push(k.clone());
        }
        if let Some(k) = &a.unkeep {
            s.keep.retain(|x| !x.eq_ignore_ascii_case(k));
        }
        s.save()?;
        println!("Keep list: {}", if s.keep.is_empty() { "empty".to_string() } else { s.keep.join(", ") });
        return Ok(());
    }
    if let Some(name) = &a.reopen {
        let mut list = load_closed();
        let c = find_closed(&list, name).cloned().ok_or_else(|| anyhow::anyhow!("jazari did not close {name:?}, so it does not open it. Closed by jazari: {}", names_of(&list)))?;
        open_app(&c.bundle)?;
        list.retain(|x| x.bundle != c.bundle);
        save_closed(&list)?;
        Machine.record("open-app", &c.name, "done", "");
        println!("Opening {}.", c.name);
        return Ok(());
    }
    anyhow::ensure!(cfg!(target_os = "macos"), "closing apps works only on macOS");
    let mut sys = Machine;
    let apps = sys.apps().ok_or_else(|| anyhow::anyhow!("jazari can't tell which app is in front, so it closes nothing"))?;
    let (items, skipped) = offer(&apps, &sys.rules());
    let load = crate::pressure::Load::read().map(|l| l.describe()).unwrap_or_default();
    use std::io::IsTerminal;
    let at_desk = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if a.list || items.is_empty() || at_desk && !a.telegram {
        print_list(&load, &items, &skipped);
        if a.list || items.is_empty() {
            return Ok(());
        }
        let r = Request::new("here".into(), sys.now(), load, items);
        return ask_here(&mut sys, r);
    }
    // From a session, or with --telegram: the founder answers on Telegram.
    let now = crate::now();
    let last = load_request();
    if !may_ask(last.as_ref(), now) {
        let ago = last.map_or(0.0, |r| (now - r.created) / 60.0);
        println!("jazari asked {ago:.0} minutes ago. It asks again 60 minutes after the last time.");
        return Ok(());
    }
    let r = Request::new(code(), now, load, items);
    save_request(&r)?;
    let names: Vec<&str> = r.apps.iter().map(|a| a.name.as_str()).collect();
    sys.record("ask", "apps", "done", &names.join(", "));
    println!("Told the user on Telegram that closing {} would free memory. Nothing closes from Telegram: the user closes apps at the computer with `jazari watch focus`.", join(&names));
    Ok(())
}

fn names_of(list: &[Closed]) -> String {
    if list.is_empty() { "none".into() } else { list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ") }
}

fn print_list(load: &str, items: &[Item], skipped: &[Skipped]) {
    if !load.is_empty() {
        println!("{load}");
    }
    if items.is_empty() {
        println!("No app can be closed now.");
    }
    for (i, it) in items.iter().enumerate() {
        let note = if it.alone { "  (a call might run here: only its own number closes it)" } else { "" };
        println!("{:>2}. {:<28} {:>8}{note}", i + 1, it.name, crate::clean::fmt_bytes(it.bytes));
    }
    if !skipped.is_empty() {
        println!("\nLeft out:");
        for s in skipped {
            println!("    {}: {}", s.name, s.why);
        }
    }
}

/// Asks in the terminal which apps to close: numbers, `all`, or nothing.
fn ask_here(sys: &mut dyn Sys, mut r: Request) -> anyhow::Result<()> {
    use std::io::Write;
    print!("\nClose which apps? Numbers separated by spaces, \"all\", or Enter for none: ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let code = r.code.clone();
    for tap in parse_answer(&line, r.apps.len()) {
        r.tap(&code, tap, sys);
    }
    for a in &r.apps {
        match &a.state {
            State::Open => {}
            State::Closed => println!("{} closed.", a.name),
            State::StillOpen => println!("{} is still open. It might have unsaved work.", a.name),
            State::Left(why) => println!("{} stays open: {why}.", a.name),
        }
    }
    Ok(())
}

/// `1 3`, `all` or an empty line, as taps. Numbers start at 1; unknown words are ignored.
fn parse_answer(line: &str, n: usize) -> Vec<Tap> {
    if line.trim().eq_ignore_ascii_case("all") {
        return vec![Tap::All];
    }
    line.split(|c: char| c.is_whitespace() || c == ',').filter_map(|w| w.parse::<usize>().ok()).filter(|i| (1..=n).contains(i)).map(|i| Tap::App(i - 1)).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn app(name: &str, bundle: &str, gb: f64) -> App {
        App { name: name.into(), bundle: bundle.into(), bytes: (gb * 1e9) as u64, front: false, session: false }
    }

    /// A machine with a fixed app list, which records quits instead of sending them.
    pub struct Fake {
        pub now: f64,
        pub apps: Option<Vec<App>>,
        pub rules: Rules,
        /// Apps that refuse to quit.
        pub stubborn: Vec<String>,
        pub quits: Vec<String>,
        pub log: Vec<String>,
        pub closed: Vec<String>,
    }

    impl Fake {
        pub fn new(apps: Vec<App>) -> Self {
            Fake { now: 1000.0, apps: Some(apps), rules: Rules { mic: Some(false), ..Rules::default() }, stubborn: vec![], quits: vec![], log: vec![], closed: vec![] }
        }
    }

    impl Sys for Fake {
        fn now(&self) -> f64 {
            self.now
        }
        fn apps(&mut self) -> Option<Vec<App>> {
            self.apps.clone()
        }
        fn rules(&mut self) -> Rules {
            self.rules.clone()
        }
        fn quit(&mut self, bundles: &[String]) -> Vec<String> {
            self.quits.extend(bundles.iter().cloned());
            if let Some(apps) = &mut self.apps {
                apps.retain(|a| !bundles.contains(&a.bundle) || self.stubborn.contains(&a.bundle));
            }
            bundles.iter().filter(|b| self.stubborn.contains(b)).cloned().collect()
        }
        fn record(&mut self, what: &str, target: &str, outcome: &str, _: &str) {
            self.log.push(format!("{what} {target} {outcome}"));
        }
        fn closed(&mut self, item: &Item) {
            self.closed.push(item.name.clone());
        }
    }

    fn desk() -> Vec<App> {
        let mut front = app("Xcode", "com.apple.dt.Xcode", 2.0);
        front.front = true;
        vec![
            app("Google Chrome", CHROME, 1.4),
            app("Slack", "com.tinyspeck.slackmacgap", 0.9),
            app("Spotify", "com.spotify.client", 0.5),
            app("Preview", "com.apple.Preview", 0.3),
            front,
            app("zoom.us", "us.zoom.xos", 0.8),
            app("FaceTime", "com.apple.FaceTime", 0.2),
            app("Microsoft Teams", "com.microsoft.teams2", 0.7),
            app("Around", "co.teamport.around", 0.6),
            app("Google Meet", "com.example.meet-wrapper", 0.6),
            app("iTerm2", "com.googlecode.iterm2", 0.4),
            app("Docker Desktop", "com.docker.docker", 1.0),
            app("Notes", "com.apple.Notes", 0.005),
        ]
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn the_front_app_call_apps_and_the_keep_list_are_never_offered() {
        let (items, skipped) = offer(&desk(), &Rules { mic: Some(false), ..Rules::default() });
        assert_eq!(names(&items), ["Google Chrome", "Slack", "Spotify", "Preview"], "largest first");
        assert_eq!(items.iter().filter(|i| i.alone).count(), 2, "Chrome and Slack close only through their own button");
        let why = |n: &str| skipped.iter().find(|s| s.name == n).map(|s| s.why);
        assert_eq!(why("Xcode"), Some("it is the app in front"));
        for call in ["zoom.us", "FaceTime", "Microsoft Teams", "Around", "Google Meet"] {
            assert_eq!(why(call), Some("it is a call app"), "{call}");
        }
        assert_eq!(why("iTerm2"), Some("it is on the keep list"));
        assert_eq!(why("Docker Desktop"), Some("it is on the keep list"));
        assert_eq!(why("Notes"), Some("it uses little memory"));

        // The founder's own keep list, by name in any case or by bundle id.
        let rules = Rules { keep: vec!["spotify".into(), "com.apple.Preview".into()], mic: Some(false), ..Rules::default() };
        assert_eq!(names(&offer(&desk(), &rules).0), ["Google Chrome", "Slack"]);
    }

    #[test]
    fn browsers_and_slack_stay_while_the_microphone_is_in_use_or_unknown() {
        for mic in [Some(true), None] {
            let (items, skipped) = offer(&desk(), &Rules { mic, ..Rules::default() });
            assert_eq!(names(&items), ["Spotify", "Preview"], "{mic:?}");
            assert!(skipped.iter().any(|s| s.name == "Slack" && s.why.contains("microphone")));
        }
        // A session that used browser tools recently keeps Chrome, but not Slack.
        let (items, _) = offer(&desk(), &Rules { mic: Some(false), browser_used: true, ..Rules::default() });
        assert_eq!(names(&items), ["Slack", "Spotify", "Preview"]);
    }

    #[test]
    fn an_app_that_runs_a_session_is_not_offered() {
        let mut apps = desk();
        apps[2].session = true;
        assert!(!names(&offer(&apps, &Rules { mic: Some(false), ..Rules::default() }).0).contains(&"Spotify"));
    }

    #[test]
    fn helper_processes_count_toward_their_app_and_sessions_are_found_through_parents() {
        let listed = vec![
            Listed { name: "Google Chrome".into(), bundle: CHROME.into(), path: "/Applications/Google Chrome.app".into(), pid: 10, front: false },
            Listed { name: "Cursor".into(), bundle: "com.todesktop.cursor".into(), path: "/Applications/Cursor.app".into(), pid: 20, front: true },
        ];
        let p = |pid, parent, exe: &str, mb: u64, claude| Proc { pid, parent: Some(parent), exe: Some(exe.into()), bytes: mb * 1_000_000, claude };
        let procs = vec![
            p(10, 1, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", 300, false),
            p(11, 10, "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)", 700, false),
            p(12, 10, "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (GPU).app/Contents/MacOS/Google Chrome Helper (GPU)", 400, false),
            p(20, 1, "/Applications/Cursor.app/Contents/MacOS/Cursor", 500, false),
            p(21, 20, "/bin/zsh", 5, false),
            p(22, 21, "/Users/x/.local/share/claude/versions/2.1.0", 400, true),
            p(30, 1, "/usr/sbin/cfprefsd", 900, false),
        ];
        let apps = group(&listed, &procs);
        assert_eq!(apps[0].bytes, 1_400_000_000, "the helpers count");
        assert!(!apps[0].session);
        assert!(apps[1].session && apps[1].front);
        assert_eq!(apps[1].bytes, 500_000_000, "a shell and Claude Code outside the bundle don't count toward its memory");
    }

    #[test]
    fn the_chrome_extension_helper_is_not_a_session() {
        assert!(!is_session_process("claude", None, "/Users/x/.local/bin/claude --chrome-native-host"));
        assert!(is_session_process("claude", None, "claude --resume"));
    }

    /// `lsappinfo list` output with Terminal in front, as on a Mac where jazari runs in Terminal.
    const TERMINAL_IN_FRONT: &str = r#" 1) "Finder" ASN:0x0-0x1001:
    bundleID="com.apple.finder"
    bundle path="/System/Library/CoreServices/Finder.app"
    pid = 621 type="Foreground" flavor=3
 8) "Terminal" ASN:0x0-0x10010: (in front)
    bundleID="com.apple.Terminal"
    bundle path="/System/Applications/Utilities/Terminal.app"
    executable path="/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"
    pid = 700 type="Foreground" flavor=3
 9) "TextEdit" ASN:0x0-0x20020:
    bundleID="com.apple.TextEdit"
    bundle path="/System/Applications/TextEdit.app"
    pid = 710 type="Foreground" flavor=3
10) "Preview" ASN:0x0-0x21021:
    bundleID="com.apple.Preview"
    bundle path="/System/Applications/Preview.app"
    pid = 720 type="Foreground" flavor=3
"#;

    #[test]
    fn with_terminal_in_front_textedit_and_preview_are_offered() {
        let listed = listing(TERMINAL_IN_FRONT).expect("Terminal is marked as the app in front");
        let names: Vec<&str> = listed.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Terminal", "TextEdit", "Preview"], "Finder in /System/Library stays out");
        assert!(listed[0].front);
        let procs: Vec<Proc> = listed.iter().map(|l| Proc { pid: l.pid, parent: Some(1), exe: None, bytes: 60_000_000, claude: false }).collect();
        let (items, skipped) = offer(&group(&listed, &procs), &Rules { mic: Some(false), ..Rules::default() });
        assert_eq!(names_of_items(&items), ["TextEdit", "Preview"]);
        assert_eq!(skipped.iter().find(|s| s.name == "Terminal").map(|s| s.why), Some("it is the app in front"));
    }

    #[test]
    fn a_front_app_that_is_left_out_still_counts_as_known() {
        // Finder is in front: it is never listed, but every listed app is known to be behind it.
        let text = TERMINAL_IN_FRONT.replace(" (in front)", "").replace(" 1) \"Finder\" ASN:0x0-0x1001:", " 1) \"Finder\" ASN:0x0-0x1001: (in front)");
        let listed = listing(&text).expect("the app in front is known");
        assert!(listed.iter().all(|l| !l.front) && listed.iter().any(|l| l.name == "TextEdit"));
        // No app marked in front: jazari can't tell, so it lists nothing to close.
        assert!(listing(&TERMINAL_IN_FRONT.replace(" (in front)", "")).is_none());
        // "(in front)" in a field, not on an entry's first line, does not count.
        let in_a_field = TERMINAL_IN_FRONT.replace(" (in front)", "").replace("flavor=3\n 9)", "flavor=3 (in front)\n 9)");
        assert!(in_a_field.contains("(in front)"));
        assert!(listing(&in_a_field).is_none());
    }

    fn names_of_items(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn lsappinfo_output_gives_regular_apps_and_the_one_in_front() {
        let text = r#" 1) "loginwindow" ASN:0x0-0x2002:
    bundleID="com.apple.loginwindow"
    bundle path="/System/Library/CoreServices/loginwindow.app"
    pid = 417 token=[sess=100021 pid=417] type="UIElement" flavor=3
 2) "Finder" ASN:0x0-0x1001:
    bundleID="com.apple.finder"
    bundle path="/System/Library/CoreServices/Finder.app"
    pid = 621 type="Foreground" flavor=3
 3) "Warp" ASN:0x0-0xe00e: (in front)
    bundleID="dev.warp.Warp-Stable"
    bundle path="/Applications/Warp.app"
    executable path="/Applications/Warp.app/Contents/MacOS/stable"
    pid = 641 token=[sess=100021 pid=641] type="Foreground" flavor=3 Version="0.2026"
 4) "universalaccessd" ASN:0x0-0xb00b:
    bundleID=[ NULL ]
    bundle path="/usr/sbin/universalaccessd"
    pid = 619 type="BackgroundOnly" flavor=3
 6) "Docker Desktop" ASN:0x0-0x3c03c:
    bundleID="com.electron.dockerdesktop"
    bundle path="/Applications/Docker.app/Contents/MacOS/Docker Desktop.app"
    pid = 950 type="Foreground" flavor=3
 7) "Docker" ASN:0x0-0x38038:
    bundleID="com.docker.docker"
    bundle path="/Applications/Docker.app"
    pid = 940 type="UIElement" flavor=3
 5) "Slack" ASN:0x0-0x5005:
    bundleID="com.tinyspeck.slackmacgap"
    bundle path="/Applications/Slack.app"
    pid = 900 type="Foreground" flavor=3
"#;
        let apps = parse_lsappinfo(text);
        assert_eq!(apps, vec![
            Listed { name: "Warp".into(), bundle: "dev.warp.Warp-Stable".into(), path: "/Applications/Warp.app".into(), pid: 641, front: true },
            Listed { name: "Slack".into(), bundle: "com.tinyspeck.slackmacgap".into(), path: "/Applications/Slack.app".into(), pid: 900, front: false },
        ], "the window app inside Docker.app is part of Docker, also when Docker itself is a menu bar app");
    }

    fn request(sys: &mut Fake) -> Request {
        build(sys, "7f3a9c21".into(), "memory 91% used, swap 5.2 GiB · load 3.0 on 10 cores".into()).unwrap()
    }

    #[test]
    fn a_tap_on_one_app_closes_that_app_only() {
        let mut sys = Fake::new(desk());
        let mut r = request(&mut sys);
        assert!(r.tap("7f3a9c21", Tap::App(2), &mut sys));
        assert_eq!(sys.quits, ["com.spotify.client"]);
        assert_eq!(r.apps[2].state, State::Closed);
        assert_eq!(sys.closed, ["Spotify"], "remembered so it may be opened again");
        assert!(r.live(sys.now), "the other buttons stay");
        assert!(!r.tap("7f3a9c21", Tap::App(2), &mut sys), "a second tap does nothing");
        assert_eq!(sys.quits.len(), 1);
    }

    #[test]
    fn close_all_leaves_out_chrome_slack_and_an_app_that_came_to_the_front() {
        let mut sys = Fake::new(desk());
        let mut r = request(&mut sys);
        // Preview came to the front after the card was sent.
        sys.apps.as_mut().unwrap().iter_mut().for_each(|a| a.front = a.name == "Preview");
        assert!(r.tap("7f3a9c21", Tap::All, &mut sys));
        assert_eq!(sys.quits, ["com.spotify.client"]);
        assert_eq!(r.apps[3].state, State::Left("it is the app in front".into()));
        assert_eq!(r.apps[0].state, State::Open, "Chrome is not part of Close all");
        assert_eq!(r.end, Some(End::All));
        assert!(!r.tap("7f3a9c21", Tap::App(0), &mut sys), "the request is over");
        assert!(sys.log.contains(&"quit-app Preview kept".to_string()));
    }

    #[test]
    fn chrome_closes_only_through_its_own_button_and_not_while_the_microphone_is_in_use() {
        let mut sys = Fake::new(desk());
        let mut r = request(&mut sys);
        sys.rules.mic = Some(true);
        assert!(r.tap("7f3a9c21", Tap::App(0), &mut sys));
        assert!(sys.quits.is_empty());
        assert!(matches!(&r.apps[0].state, State::Left(w) if w.contains("microphone")));
        sys.rules.mic = Some(false);
        assert!(r.tap("7f3a9c21", Tap::App(1), &mut sys));
        assert_eq!(sys.quits, ["com.tinyspeck.slackmacgap"]);
    }

    #[test]
    fn old_codes_expired_requests_and_not_now_close_nothing() {
        let mut sys = Fake::new(desk());
        let mut r = request(&mut sys);
        assert!(!r.tap("00000000", Tap::App(2), &mut sys), "an old card's code");
        sys.now += ANSWER_SECS;
        assert!(!r.tap("7f3a9c21", Tap::App(2), &mut sys), "no answer in 10 minutes");
        assert!(r.expire(sys.now) && !r.expire(sys.now));
        assert_eq!(r.end, Some(End::Expired));
        assert!(sys.quits.is_empty());

        let mut sys = Fake::new(desk());
        let mut r = request(&mut sys);
        assert!(r.tap("7f3a9c21", Tap::NotNow, &mut sys));
        assert!(!r.tap("7f3a9c21", Tap::All, &mut sys));
        assert!(sys.quits.is_empty());
        let (text, rows) = r.card();
        assert!(rows.is_empty() && text.contains("Not now"), "{text}");
    }

    #[test]
    fn an_app_that_refuses_to_quit_is_reported_still_open() {
        let mut sys = Fake::new(desk());
        sys.stubborn.push("com.apple.Preview".into());
        let mut r = request(&mut sys);
        r.tap("7f3a9c21", Tap::All, &mut sys);
        assert_eq!(r.apps[3].state, State::StillOpen);
        assert_eq!(r.apps[2].state, State::Closed);
        assert!(r.card().0.contains("Preview is still open"));
        assert_eq!(sys.closed, ["Spotify"]);
    }

    #[test]
    fn without_knowing_the_front_app_nothing_closes() {
        let mut sys = Fake::new(desk());
        let mut r = request(&mut sys);
        sys.apps = None;
        r.tap("7f3a9c21", Tap::All, &mut sys);
        assert!(sys.quits.is_empty());
        assert!(build(&mut sys, "x".into(), String::new()).is_none());
    }

    #[test]
    fn the_card_holds_names_and_sizes_with_short_button_data() {
        let mut sys = Fake::new(desk());
        let r = request(&mut sys);
        let (text, rows) = r.card();
        assert!(text.starts_with("Memory 91% used, swap 5.2 GiB. Close apps to free about 3.1 GB?"), "{text}");
        assert!(text.contains("Close all leaves out Google Chrome and Slack"));
        assert!(!text.contains("load"), "{text}");
        let all: Vec<&(String, String)> = rows.iter().flatten().collect();
        assert_eq!(all[0], &("Close Google Chrome (1.4 GB)".to_string(), "fc:7f3a9c21:0".to_string()));
        assert_eq!(all.iter().map(|b| b.0.as_str()).rev().take(2).collect::<Vec<_>>(), ["Not now", "Close all"]);
        assert!(rows.iter().all(|r| r.len() <= 2));

        // 50 apps with long names: every button's data still fits Telegram's 64 bytes.
        let many: Vec<Item> = (0..50).map(|i| Item { name: format!("An app with a very long name number {i}"), bundle: format!("com.example.{i}"), bytes: 1, alone: false, state: State::Open }).collect();
        let r = Request::new(code(), 0.0, String::new(), many);
        assert!(r.card().1.iter().flatten().all(|(_, data)| data.len() <= 64 && !data.contains("example")));
    }

    #[test]
    fn taps_parse_from_button_data() {
        assert_eq!(parse_tap("fc:7f3a9c21:3"), Some(("7f3a9c21", Tap::App(3))));
        assert_eq!(parse_tap("fc:7f3a9c21:all"), Some(("7f3a9c21", Tap::All)));
        assert_eq!(parse_tap("fc:7f3a9c21:no"), Some(("7f3a9c21", Tap::NotNow)));
        for bad in ["/approve 3", "fc::1", "fc:abc", "fc:abc:x"] {
            assert_eq!(parse_tap(bad), None, "{bad}");
        }
        assert_eq!(parse_answer("1 3, 9", 4), [Tap::App(0), Tap::App(2)]);
        assert_eq!(parse_answer(" ALL\n", 4), [Tap::All]);
        assert!(parse_answer("\n", 4).is_empty());
    }

    #[test]
    fn a_new_request_comes_at_most_once_an_hour_and_never_while_one_waits() {
        let mut sys = Fake::new(desk());
        assert!(may_ask(None, 0.0));
        let mut r = request(&mut sys);
        assert!(!may_ask(Some(&r), sys.now + 60.0), "one is waiting");
        r.tap("7f3a9c21", Tap::NotNow, &mut sys);
        assert!(!may_ask(Some(&r), sys.now + 600.0));
        assert!(may_ask(Some(&r), sys.now + ASK_EVERY_SECS));
    }

    #[test]
    fn browser_tool_use_is_read_from_the_event_log() {
        let line = |ts: f64, tool: &str| json!({"ts": ts, "hook_event_name": "PreToolUse", "tool_name": tool}).to_string();
        let log = [line(100.0, "mcp__claude-in-chrome__navigate"), line(900.0, "Bash")].join("\n");
        assert!(used_browser_in(&log, 650.0));
        assert!(!used_browser_in(&log, 700.0), "more than 10 minutes ago");
        assert!(!used_browser_in(&line(650.0, "Read"), 650.0));
    }

    #[test]
    fn the_quit_script_only_asks_running_apps_and_takes_a_clean_bundle_id() {
        let s = quit_script("com.spotify.client\"; do shell script \"x");
        assert!(s.contains("runningApplicationsWithBundleIdentifier('com.spotify.clientdoshellscriptx')"), "{s}");
        assert!(!s.contains("activate") && !s.contains("launch"), "{s}");
        assert_eq!(find_closed(&[Closed { name: "Google Chrome".into(), bundle: CHROME.into(), at: 0.0 }], "google chrome").map(|c| c.bundle.as_str()), Some(CHROME));
        assert!(find_closed(&[], "Slack").is_none(), "--reopen opens only an app that jazari closed");
        assert!(reopen_for_tool("Bash").is_none());
    }

    #[test]
    fn a_browser_call_with_chrome_closed_by_jazari_starts_it_and_is_refused_once() {
        let chrome = || vec![Closed { name: "Google Chrome".into(), bundle: CHROME.into(), at: 0.0 }];
        let mut list = chrome();
        let mut opened = Vec::new();
        assert_eq!(reopen_core("Bash", &mut list, |_| false, |b| {
            opened.push(b.to_string());
            Ok(())
        }), None, "other tools are not affected");
        assert_eq!(reopen_core("Read", &mut list, |_| false, |_| Ok(())), None);
        assert_eq!(list.len(), 1);
        assert_eq!(reopen_core("mcp__claude-in-chrome__navigate", &mut list, |_| false, |b| {
            opened.push(b.to_string());
            Ok(())
        }), Some(CHROME_RETRY));
        assert_eq!(opened, [CHROME]);
        assert!(CHROME_RETRY.contains("Wait 15 seconds, then make the same call again"));
        assert_eq!(reopen_core("mcp__claude-in-chrome__navigate", &mut list, |_| false, |_| panic!("opened twice")), None, "only the first call is refused");

        // Chrome that the founder closed, or that is running again, is left alone.
        assert_eq!(reopen_core("mcp__claude-in-chrome__find", &mut Vec::new(), |_| false, |_| panic!("not jazari's to open")), None);
        let mut list = chrome();
        assert_eq!(reopen_core("mcp__claude-in-chrome__find", &mut list, |_| true, |_| panic!("already running")), None);
        assert!(list.is_empty());
        // When Chrome cannot be started, the call goes through and says nothing.
        let mut list = chrome();
        assert_eq!(reopen_core("mcp__claude-in-chrome__find", &mut list, |_| false, |_| anyhow::bail!("no open")), None);
        assert_eq!(list.len(), 1);
    }
}
