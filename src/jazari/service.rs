//! Background services: the Telegram bridge and the supervisor as user-level LaunchAgents on
//! macOS and systemd user units on Linux, so they start at login and come back after a crash or a
//! reboot. Nothing is installed until the founder starts the supervisor (`S` in the Build view) or
//! runs `jazari build service install`.

use std::path::{Path, PathBuf};

/// What can run as a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Part {
    Bridge,
    Supervisor,
}

impl Part {
    pub const ALL: [Part; 2] = [Part::Bridge, Part::Supervisor];

    fn name(self) -> &'static str {
        match self {
            Part::Bridge => "bridge",
            Part::Supervisor => "supervisor",
        }
    }

    pub fn label(self) -> String {
        format!("jazari.{}", self.name())
    }

    /// The `jazari` arguments that run it.
    fn args(self) -> [&'static str; 2] {
        match self {
            Part::Bridge => ["build", "bridge"],
            Part::Supervisor => ["build", "supervisor"],
        }
    }
}

/// Whether services are systemd user units (Linux) rather than LaunchAgents (macOS).
const SYSTEMD: bool = cfg!(target_os = "linux");

/// Where the service files live: `~/Library/LaunchAgents` on macOS, `~/.config/systemd/user` on
/// Linux.
pub fn agents_dir() -> PathBuf {
    if SYSTEMD {
        return dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config")).join("systemd").join("user");
    }
    dirs::home_dir().unwrap_or_default().join("Library").join("LaunchAgents")
}

/// The service file of `part`: `jazari.<part>.plist` on macOS, `jazari-<part>.service` on Linux.
pub fn plist_path(agents: &Path, part: Part) -> PathBuf {
    if SYSTEMD {
        return agents.join(unit_name(part));
    }
    agents.join(format!("{}.plist", part.label()))
}

/// The systemd unit name of `part`: `jazari-supervisor.service`.
pub fn unit_name(part: Part) -> String {
    format!("jazari-{}.service", part.name())
}

/// A value for a systemd unit file: `%` doubled, and `\` and `"` escaped for a quoted string.
fn unit_value(text: &str) -> String {
    text.replace('%', "%%").replace('\\', "\\\\").replace('"', "\\\"")
}

/// The systemd user unit for `part`, the Linux form of [`plist`]. It starts at login, and systemd
/// starts it again 60 seconds after it stops with an error, or after it exits with
/// [`RESTART_CODE`] to run a new binary. A clean exit stays stopped.
pub fn unit(part: Part, exe: &Path, log: &Path, env: &[(String, String)]) -> String {
    let mut exec = format!("\"{}\"", unit_value(&exe.to_string_lossy()));
    for a in part.args() {
        exec.push(' ');
        exec.push_str(a);
    }
    let mut vars = String::new();
    for (k, v) in env {
        vars.push_str(&format!("Environment=\"{}={}\"\n", unit_value(k), unit_value(v)));
    }
    let log = log.to_string_lossy().replace('%', "%%");
    let what = match part {
        Part::Bridge => "jazari Telegram bridge",
        Part::Supervisor => "jazari supervisor: tasks and Telegram",
    };
    format!(
        "[Unit]\nDescription={what}\n\n[Service]\nExecStart={exec}\n{vars}Restart=on-failure\nRestartSec=60\nRestartForceExitStatus={RESTART_CODE}\nTimeoutStopSec={EXIT_TIMEOUT_SECS}\nStandardOutput=append:{log}\nStandardError=append:{log}\n\n[Install]\nWantedBy=default.target\n"
    )
}

/// The text of `part`'s service file on this system.
fn service_file(part: Part, exe: &Path, log: &Path, env: &[(String, String)]) -> String {
    if SYSTEMD { unit(part, exe, log, env) } else { plist(part, exe, log, env) }
}

/// What `systemctl --user show` says about a unit, in the same shape as [`parse_print`].
pub fn parse_show(out: &str) -> State {
    let mut s = State::default();
    let (mut active, mut sub) = ("", "");
    for line in out.lines() {
        match line.split_once('=') {
            Some(("ActiveState", v)) => active = v.trim(),
            Some(("SubState", v)) => sub = v.trim(),
            Some(("MainPID", v)) => s.pid = v.trim().parse().ok().filter(|p| *p != 0),
            Some(("ExecMainStatus", v)) => s.last_exit = Some(v.trim().to_string()),
            _ => {}
        }
    }
    s.running = active == "active" && sub == "running";
    // A unit that stopped with an error, or that waits to be started again after one.
    if active == "failed" || sub == "auto-restart" {
        s.last_exit.get_or_insert_with(|| "1".into());
    } else if active != "inactive" {
        s.last_exit = None;
    }
    s
}

/// The `systemctl --user show` arguments for `part`.
fn show_args(part: Part) -> Vec<String> {
    ["show", "-p", "ActiveState", "-p", "SubState", "-p", "MainPID", "-p", "ExecMainStatus"].iter().map(|a| a.to_string()).chain([unit_name(part)]).collect()
}

/// Where a service's output goes: `<data dir>/logs/<name>.log`.
pub fn log_path(data: &Path, part: Part) -> PathBuf {
    data.join("logs").join(format!("{}.log", part.name()))
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// How long launchd waits after SIGTERM before it kills a service: enough for the supervisor to
/// save the audit head and leave its task to be queued again. A worker run can take 45 minutes,
/// and isn't waited for.
pub const EXIT_TIMEOUT_SECS: u32 = 120;

/// The exit code the supervisor uses when its own binary was replaced by an update: launchd starts
/// it again on the new binary, and `status` treats it as normal.
pub const RESTART_CODE: i32 = 75;

/// The LaunchAgent for `part`. It starts at login, and launchd starts it again 60 seconds after it
/// stops with an error. A clean exit stays stopped. `env` is copied in, because launchd gives a
/// service almost no environment: without PATH, the supervisor can't find `docker` or `git`.
pub fn plist(part: Part, exe: &Path, log: &Path, env: &[(String, String)]) -> String {
    let mut args = format!("        <string>{}</string>\n", xml(&exe.to_string_lossy()));
    for a in part.args() {
        args.push_str(&format!("        <string>{a}</string>\n"));
    }
    let mut vars = String::new();
    for (k, v) in env {
        vars.push_str(&format!("        <key>{}</key>\n        <string>{}</string>\n", xml(k), xml(v)));
    }
    let log = xml(&log.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{args}    </array>
    <key>EnvironmentVariables</key>
    <dict>
{vars}    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>60</integer>
    <key>ExitTimeOut</key>
    <integer>{EXIT_TIMEOUT_SECS}</integer>
    <key>ProcessType</key>
    <string>Background</string>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        label = part.label()
    )
}

/// The environment a service gets: PATH, HOME and JAZARI_HOME (when set) from the shell that
/// installs it.
pub fn service_env() -> Vec<(String, String)> {
    ["PATH", "HOME", "JAZARI_HOME"].iter().filter_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).map(|v| (k.to_string(), v))).collect()
}

/// What `launchctl print` says about a loaded service.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub running: bool,
    pub pid: Option<u32>,
    pub last_exit: Option<String>,
}

/// Only the service's own lines count: they are indented once. Deeper lines describe its parts
/// (sockets, endpoints), which have their own `state = active`.
pub fn parse_print(out: &str) -> State {
    let mut s = State::default();
    let mut state = None;
    for line in out.lines().filter(|l| l.starts_with('\t') && !l.starts_with("\t\t")).map(str::trim) {
        if let Some(v) = line.strip_prefix("state = ") {
            state.get_or_insert(v == "running");
        } else if let Some(v) = line.strip_prefix("pid = ") {
            s.pid = s.pid.or(v.parse().ok());
        } else if let Some(v) = line.strip_prefix("last exit code = ") {
            s.last_exit.get_or_insert(v.to_string());
        }
    }
    s.running = state.unwrap_or(false);
    s
}

/// Runs `launchctl` with these arguments: whether it succeeded, and what it printed.
pub type Launchctl<'a> = &'a dyn Fn(&[String]) -> (bool, String);

pub fn launchctl(args: &[String]) -> (bool, String) {
    let mut cmd = if SYSTEMD {
        let mut c = std::process::Command::new("systemctl");
        c.arg("--user");
        c
    } else {
        std::process::Command::new("launchctl")
    };
    match cmd.args(args).stdin(std::process::Stdio::null()).output() {
        Ok(o) => (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))),
        Err(e) => (false, e.to_string()),
    }
}

fn domain() -> String {
    #[cfg(unix)]
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    format!("gui/{uid}")
}

/// Runs an action through the action gate: the action, then the work to do if it is allowed.
pub type Gate<'a> = &'a dyn Fn(&crate::act::Action, &mut dyn FnMut() -> anyhow::Result<()>) -> anyhow::Result<()>;

/// Everything the service commands touch, so tests can point them at a scratch folder and a fake
/// `launchctl`.
pub struct Env<'a> {
    pub agents: PathBuf,
    pub data: PathBuf,
    pub exe: PathBuf,
    pub env: Vec<(String, String)>,
    pub domain: String,
    pub launchctl: Launchctl<'a>,
    /// Whether a supervisor task is running now.
    pub task_running: &'a dyn Fn() -> bool,
    /// Runs an automatic action through the action gate (`jazari watch pause` holds it, and the
    /// actions log records it).
    pub act: Gate<'a>,
}

fn task_running() -> bool {
    let db = super::dir().join("jazari.db");
    db.exists()
        && super::store::Store::open(&db).and_then(|s| s.counts()).is_ok_and(|c| c.iter().any(|(status, n)| status == "running" && *n > 0))
}

fn act(a: &crate::act::Action, f: &mut dyn FnMut() -> anyhow::Result<()>) -> anyhow::Result<()> {
    crate::act::run(a, f)
}

impl Env<'_> {
    pub fn real() -> anyhow::Result<Env<'static>> {
        Ok(Env {
            agents: agents_dir(),
            data: crate::data_dir(),
            exe: std::env::current_exe()?,
            env: service_env(),
            domain: domain(),
            launchctl: &launchctl,
            task_running: &task_running,
            act: &act,
        })
    }
}

/// Whether this system has a service manager that jazari can use: launchd on macOS, and a running
/// systemd user manager on Linux.
fn supported(e: &Env) -> bool {
    cfg!(target_os = "macos") || (SYSTEMD && (e.launchctl)(&["show-environment".into()]).0)
}

fn unsupported(e: &Env) -> anyhow::Result<()> {
    anyhow::ensure!(supported(e), "background services work only on macOS and on Linux with systemd. Elsewhere, run `jazari build supervisor` in tmux, screen or a terminal that stays open.");
    Ok(())
}

/// Loads the service file of `part`, which is written already, and starts it.
fn load(e: &Env, part: Part, path: &Path) -> anyhow::Result<()> {
    if SYSTEMD {
        let _ = (e.launchctl)(&["daemon-reload".into()]);
        let (ok, said) = (e.launchctl)(&["enable".into(), "--now".into(), unit_name(part)]);
        anyhow::ensure!(ok, "systemctl couldn't start {}: {}", unit_name(part), said.trim());
    } else {
        let (ok, said) = (e.launchctl)(&["bootstrap".into(), e.domain.clone(), path.to_string_lossy().into()]);
        anyhow::ensure!(ok, "launchctl couldn't load {}: {}", path.display(), said.trim());
    }
    Ok(())
}

/// Stops `part` and keeps it from starting at login. `wait` false returns at once, while a
/// running task still finishes.
fn unload(e: &Env, part: Part, wait: bool) -> bool {
    if SYSTEMD {
        let mut args: Vec<String> = vec!["disable".into(), "--now".into()];
        if !wait {
            args.push("--no-block".into());
        }
        args.push(unit_name(part));
        (e.launchctl)(&args).0
    } else {
        (e.launchctl)(&["bootout".into(), format!("{}/{}", e.domain, part.label())]).0
    }
}

/// The state of `part` from its service manager: whether it is loaded, and its state.
fn state(e: &Env, part: Part) -> (bool, State) {
    if SYSTEMD {
        let (ok, said) = (e.launchctl)(&show_args(part));
        let s = parse_show(&said);
        (ok && said.contains("ActiveState=") && !said.contains("LoadState=not-found"), s)
    } else {
        let (ok, said) = (e.launchctl)(&["print".into(), format!("{}/{}", e.domain, part.label())]);
        (ok, parse_print(&said))
    }
}

/// What the service manager says about one part, for the status views. Reading it changes nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Observed {
    /// Whether the service file is there.
    pub installed: bool,
    /// Whether the manager has it loaded.
    pub loaded: bool,
    pub state: State,
    /// The service file.
    pub file: PathBuf,
    /// Where the service writes its output.
    pub log: PathBuf,
}

/// The name of the service manager on this system: `systemd` or `launchd`.
pub fn manager_name() -> &'static str {
    if SYSTEMD { "systemd" } else { "launchd" }
}

/// Whether this system has a service manager that jazari can use.
pub fn manager_available(e: &Env) -> bool {
    supported(e)
}

/// The name the manager knows `part` by: the unit name on Linux, the label on macOS.
pub fn service_id(part: Part) -> String {
    if SYSTEMD { unit_name(part) } else { part.label() }
}

/// Looks at the service file and, when it is there, asks the manager for its state.
pub fn observe(e: &Env, part: Part) -> Observed {
    let file = plist_path(&e.agents, part);
    let log = log_path(&e.data, part);
    let installed = file.exists();
    let (loaded, state) = if installed && supported(e) { state(e, part) } else { (false, State::default()) };
    Observed { installed, loaded, state, file, log }
}

/// Whether a process holds this lock file now.
pub fn lock_held(lock: &Path) -> bool {
    std::fs::OpenOptions::new().read(true).write(true).open(lock).is_ok_and(|f| f.try_lock().is_err())
}

/// How long [`install`] waits for a service that is loaded to exit before it loads the new one.
/// A little longer than the [`EXIT_TIMEOUT_SECS`] that launchd gives it.
pub const GONE_SECS: u32 = 150;

/// Whether `part` is gone from the service manager: not loaded on macOS, not running on Linux
/// (a stopped unit is still known there). The supervisor also has to have let go of its lock.
fn gone(e: &Env, part: Part) -> bool {
    let (loaded, s) = state(e, part);
    let stopped = if SYSTEMD { !s.running && s.pid.is_none() } else { !loaded };
    stopped && (part != Part::Supervisor || lock_holder(&lock_path(&e.data)).is_none())
}

/// Replaces the service of `part` with a new service file, safely: a loaded service is unloaded,
/// and the new one is loaded only when the old one is gone (see [`install_with`]). `wait` pauses
/// for `step_secs` seconds. When the old service does not exit, or the load fails, the service
/// file is removed and the error says that none runs, so no half state is left.
fn reload(e: &Env, part: Part, text: &str, out: &mut dyn FnMut(String), wait: &dyn Fn(), step_secs: u32) -> anyhow::Result<()> {
    let path = plist_path(&e.agents, part);
    let name = part.name();
    let retry = format!("Run `jazari build service install {name}` again to retry.");
    if !gone(e, part) {
        out(format!("The {name} runs: stopping it before it is installed again…"));
        let _ = unload(e, part, true);
        let mut left = (GONE_SECS / step_secs.max(1)).max(1);
        while !gone(e, part) {
            anyhow::ensure!(left > 0, "the {name} is still stopping after {GONE_SECS} seconds, so the new service was not loaded. {retry}");
            left -= 1;
            wait();
        }
    }
    std::fs::write(&path, text)?;
    if let Err(err) = load(e, part, &path) {
        // No half state: not loaded, and no file that the next login would load.
        let _ = unload(e, part, true);
        let _ = std::fs::remove_file(&path);
        if SYSTEMD {
            let _ = (e.launchctl)(&["daemon-reload".into()]);
        }
        anyhow::bail!("{err}. The {name} is not installed and none runs. {retry}");
    }
    Ok(())
}

/// Writes and loads the LaunchAgents for `parts`. A service that is already loaded is replaced, so
/// a new jazari binary or PATH takes effect: it is unloaded, jazari waits until it is gone, and
/// then loads the new one. See [`install_with`].
pub fn install(e: &Env, parts: &[Part], out: &mut dyn FnMut(String)) -> anyhow::Result<()> {
    install_with(e, parts, out, &|| std::thread::sleep(std::time::Duration::from_secs(1)), 1)
}

/// [`install`] with its own clock: `wait` pauses for `step_secs` seconds, and the wait for an old
/// service to exit gives up after [`GONE_SECS`].
///
/// launchd answers `bootout` at once, but the service goes on running until it has finished its
/// task or the exit timeout has passed, and a `bootstrap` in that time fails with "Bootstrap
/// failed: 5". So the new service is loaded only when the old one is gone. When that doesn't
/// happen, or the load fails, the service file is not left behind for the next login to load, and
/// the error says what is left running.
pub fn install_with(e: &Env, parts: &[Part], out: &mut dyn FnMut(String), wait: &dyn Fn(), step_secs: u32) -> anyhow::Result<()> {
    unsupported(e)?;
    std::fs::create_dir_all(&e.agents)?;
    std::fs::create_dir_all(e.data.join("logs"))?;
    for &part in parts {
        let log = log_path(&e.data, part);
        let name = part.name();
        if part == Part::Supervisor {
            // Only one supervisor can run. A copy started by hand holds the lock, and the service
            // would stop at once with "already running".
            if let Some(held) = lock_holder(&lock_path(&e.data)).filter(|h| Some(*h) != state(e, part).1.pid) {
                anyhow::bail!("a supervisor that you started by hand runs (process {held}). Stop it first, then install the service: only one supervisor can run at a time.");
            }
        }
        reload(e, part, &service_file(part, &e.exe, &log, &e.env), out, wait, step_secs)?;
        out(format!("Installed the {name}: it runs now, and again at each login. Log: {}", log.display()));
        out(format!("Stop any {name} you started by hand first: only one can run at a time."));
    }
    Ok(())
}

/// Stops `part` and removes its service file: whether it was stopped, and whether the file went.
fn remove(e: &Env, part: Part) -> (bool, bool) {
    let stopped = unload(e, part, true);
    let removed = std::fs::remove_file(plist_path(&e.agents, part)).is_ok();
    if SYSTEMD {
        let _ = (e.launchctl)(&["daemon-reload".into()]);
    }
    (stopped, removed)
}

/// Stops and removes the LaunchAgents for `parts`. The logs are kept.
pub fn uninstall(e: &Env, parts: &[Part], out: &mut dyn FnMut(String)) -> anyhow::Result<()> {
    unsupported(e)?;
    for &part in parts {
        let (stopped, removed) = remove(e, part);
        out(if stopped || removed { format!("Removed the {}.", part.name()) } else { format!("The {} wasn't installed.", part.name()) });
    }
    Ok(())
}

/// The parts that have a service file now.
pub fn installed(e: &Env) -> Vec<Part> {
    Part::ALL.into_iter().filter(|&p| plist_path(&e.agents, p).exists()).collect()
}

/// Stops and removes every installed service, for `jazari uninstall`. It returns the parts that
/// were removed. It fails, and says why, when the service manager can't be used, or when a service
/// file is still there or a service still runs afterwards.
pub fn remove_installed(e: &Env) -> anyhow::Result<Vec<Part>> {
    let parts = installed(e);
    if parts.is_empty() {
        return Ok(parts);
    }
    unsupported(e)?;
    for &part in &parts {
        let (stopped, removed) = remove(e, part);
        anyhow::ensure!(removed, "couldn't remove {}", plist_path(&e.agents, part).display());
        if !stopped {
            let (loaded, s) = state(e, part);
            anyhow::ensure!(!(loaded && (s.running || s.pid.is_some())), "couldn't stop the {}", part.name());
        }
    }
    Ok(parts)
}

/// After an update: starts each installed service again on this binary. A plist that this version
/// would write differently (a new path, a new key) is written again and reloaded; otherwise
/// `launchctl kickstart -k` restarts the service, which waits for it to exit. A supervisor in the
/// middle of a task is left alone: it notices the new binary after the task and restarts itself.
pub fn refresh(e: &Env, out: &mut dyn FnMut(String)) -> anyhow::Result<()> {
    refresh_with(e, out, &|| std::thread::sleep(std::time::Duration::from_secs(1)), 1)
}

/// [`refresh`] with its own clock, as [`install_with`] has.
pub fn refresh_with(e: &Env, out: &mut dyn FnMut(String), wait: &dyn Fn(), step_secs: u32) -> anyhow::Result<()> {
    if !cfg!(target_os = "macos") && !SYSTEMD {
        return Ok(());
    }
    for part in Part::ALL {
        let path = plist_path(&e.agents, part);
        let Ok(have) = std::fs::read_to_string(&path) else { continue };
        if part == Part::Supervisor && (e.task_running)() {
            out("supervisor: a task is running, so it restarts on the new version when the task ends.".into());
            continue;
        }
        let want = service_file(part, &e.exe, &log_path(&e.data, part), &e.env);
        let target = format!("{}/{}", e.domain, part.label());
        let a = crate::act::Action::new(crate::act::Kind::Install, part.label()).detail("restart on the new version").on_its_own(true);
        let result = (e.act)(&a, &mut || {
            if SYSTEMD {
                if have != want {
                    std::fs::write(&path, &want)?;
                    let _ = (e.launchctl)(&["daemon-reload".into()]);
                }
                // Only a unit that runs now is started again; a stopped one stays stopped.
                let (ok, said) = (e.launchctl)(&["try-restart".into(), unit_name(part)]);
                anyhow::ensure!(ok, "systemctl couldn't restart {}: {}", unit_name(part), said.trim());
            } else if have != want {
                reload(e, part, &want, &mut |_| {}, wait, step_secs)?;
            } else {
                let (ok, said) = (e.launchctl)(&["kickstart".into(), "-k".into(), target.clone()]);
                anyhow::ensure!(ok, "launchctl couldn't restart {}: {}", part.label(), said.trim());
            }
            Ok(())
        });
        match result {
            Ok(()) => out(format!("{}: restarted on the new version.", part.name())),
            Err(err) => out(format!("{}: not restarted ({err}). Run `jazari build service install {}` to restart it.", part.name(), part.name())),
        }
    }
    Ok(())
}

/// The last line with text in a log, from its final 4 KB.
fn last_log_line(log: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(log).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(4096))).ok()?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail).ok()?;
    String::from_utf8_lossy(&tail).lines().rev().map(str::trim).find(|l| !l.is_empty()).map(String::from)
}

/// One line per part: installed or not, running or not, and the log.
pub fn status(e: &Env, out: &mut dyn FnMut(String)) -> anyhow::Result<()> {
    unsupported(e)?;
    for part in Part::ALL {
        if !plist_path(&e.agents, part).exists() {
            out(format!("{}: not installed", part.name()));
            continue;
        }
        let (loaded, s) = state(e, part);
        let state = if !loaded {
            "installed, but not loaded (run `jazari build service install` again)".to_string()
        } else if s.running {
            format!("running (pid {})", s.pid.map_or("?".into(), |p| p.to_string()))
        } else if s.last_exit.as_deref().is_some_and(|c| c.split(':').next().map(str::trim) == Some(&RESTART_CODE.to_string())) {
            "restarting on the new version".to_string()
        } else if last_log_line(&log_path(&e.data, part)).is_some_and(|l| l.contains("is already running")) {
            // The service exits at once because another copy holds the lock, and launchd starts it
            // again every minute.
            format!("keeps stopping, because another {0} is already running. Stop the {0} you started by hand, or run `jazari build service uninstall {0}`", part.name())
        } else {
            format!("stopped (last exit code {})", s.last_exit.as_deref().unwrap_or("unknown"))
        };
        out(format!("{}: {state}. Log: {}", part.name(), log_path(&e.data, part).display()));
    }
    Ok(())
}

// ---------- starting and stopping the supervisor from the dashboard ----------

/// The file that the running supervisor locks. It holds the supervisor's process id.
pub fn lock_path(data: &Path) -> PathBuf {
    data.join("build").join("supervisor.lock")
}

/// How many times [`start_supervisor`] looks for the first heartbeat, one `wait` apart. With the
/// dashboard's 2-second wait, that is 20 minutes: the judges' check can take a while.
pub const START_CHECKS: u32 = 600;

/// How [`start_supervisor`] started the supervisor.
enum Launched {
    Service,
    Process(std::process::Child),
}

/// Starts the supervisor in the background and waits for its first heartbeat (`alive`). On macOS
/// it is the LaunchAgent that `jazari build service install supervisor` writes, so it keeps running
/// after the dashboard closes and starts again at login. Elsewhere it is a detached
/// `jazari build supervisor` that writes to the same log. When the supervisor stops before its
/// first heartbeat, the error gives the last line of its log and the log's path, and the
/// LaunchAgent is removed, so launchd doesn't start it again every minute.
pub fn start_supervisor(e: &Env, alive: &dyn Fn() -> bool, wait: &dyn Fn()) -> anyhow::Result<String> {
    let log = log_path(&e.data, Part::Supervisor);
    let mut launched = if supported(e) {
        // The dashboard's `wait` is 2 seconds long.
        install_with(e, &[Part::Supervisor], &mut |_| {}, wait, 2)?;
        Launched::Service
    } else {
        Launched::Process(spawn_detached(e, &log)?)
    };
    for _ in 0..START_CHECKS {
        if alive() {
            return Ok(format!("The supervisor runs. Log: {}", short(&log)));
        }
        let ended = match &mut launched {
            // `(never exited)` until the first exit.
            Launched::Service => {
                let s = state(e, Part::Supervisor).1;
                !s.running && s.last_exit.as_deref().is_some_and(|c| !c.starts_with('('))
            }
            Launched::Process(child) => child.try_wait().ok().flatten().is_some(),
        };
        if ended {
            if matches!(launched, Launched::Service) {
                let _ = unload(e, Part::Supervisor, true);
                let _ = std::fs::remove_file(plist_path(&e.agents, Part::Supervisor));
                if SYSTEMD {
                    let _ = (e.launchctl)(&["daemon-reload".into()]);
                }
            }
            let why = last_log_line(&log).unwrap_or_else(|| "it stopped".into());
            anyhow::bail!("The supervisor didn't start: {why}. Log: {}", short(&log));
        }
        wait();
    }
    anyhow::bail!("The supervisor wrote no heartbeat in 20 minutes. Log: {}", short(&log))
}

/// A path with the home folder as `~`, to fit the dashboard's status line.
fn short(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Starts `jazari build supervisor` in its own process group, with its output in `log`.
fn spawn_detached(e: &Env, log: &Path) -> anyhow::Result<std::process::Child> {
    std::fs::create_dir_all(e.data.join("logs"))?;
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let mut cmd = std::process::Command::new(&e.exe);
    cmd.args(Part::Supervisor.args());
    crate::hook::detached(&mut cmd).stdout(out.try_clone()?).stderr(out);
    Ok(cmd.spawn()?)
}

/// The process id in the supervisor's lock file, only while a supervisor holds the lock. A stale
/// id from a supervisor that has ended is never returned.
pub fn lock_holder(lock: &Path) -> Option<u32> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(lock).ok()?;
    if f.try_lock().is_ok() {
        return None;
    }
    std::fs::read_to_string(lock).ok()?.trim().parse().ok()
}

/// Sends SIGTERM to `pid`: the supervisor finishes the task it is on, saves the audit head and
/// exits.
pub fn terminate(pid: u32) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        let pid = libc::pid_t::try_from(pid)?;
        anyhow::ensure!(unsafe { libc::kill(pid, libc::SIGTERM) } == 0, "couldn't signal process {pid}: {}", std::io::Error::last_os_error());
        Ok(())
    }
    #[cfg(not(unix))]
    {
        anyhow::bail!("couldn't signal process {pid}: stop the supervisor with Ctrl-C in its terminal")
    }
}

/// Asks the running supervisor to stop. It finishes the task it is on, and no new task starts.
/// When it runs as the LaunchAgent, launchd sends the signal and the agent's file is removed, so
/// it doesn't start again at login (launchd doesn't restart a clean exit). Otherwise the process
/// that holds the lock gets the signal.
pub fn stop_supervisor(e: &Env, signal: &dyn Fn(u32) -> anyhow::Result<()>) -> anyhow::Result<String> {
    let plist = plist_path(&e.agents, Part::Supervisor);
    if SYSTEMD && plist.exists() {
        let (_, s) = state(e, Part::Supervisor);
        // Disabled and stopped without waiting: systemd sends SIGTERM, and a running task finishes
        // first. The unit file goes, so it doesn't start at login.
        let ok = unload(e, Part::Supervisor, false);
        let _ = std::fs::remove_file(&plist);
        let _ = (e.launchctl)(&["daemon-reload".into()]);
        if s.running || s.pid.is_some() {
            anyhow::ensure!(ok, "systemctl couldn't stop {}", unit_name(Part::Supervisor));
            return Ok(format!("{STOPPING} Its background service is removed, so it doesn't start at login."));
        }
    }
    if cfg!(target_os = "macos") && plist.exists() {
        let target = format!("{}/{}", e.domain, Part::Supervisor.label());
        let (loaded, said) = (e.launchctl)(&["print".into(), target.clone()]);
        if loaded && parse_print(&said).running {
            let (ok, said) = (e.launchctl)(&["kill".into(), "SIGTERM".into(), target]);
            anyhow::ensure!(ok, "launchctl couldn't stop {}: {}", Part::Supervisor.label(), said.trim());
            let _ = std::fs::remove_file(&plist);
            return Ok(format!("{STOPPING} Its background service is removed, so it doesn't start at login."));
        }
    }
    let pid = lock_holder(&lock_path(&e.data)).ok_or_else(|| anyhow::anyhow!("couldn't find the supervisor's process. Stop it with Ctrl-C in its terminal"))?;
    signal(pid)?;
    Ok(STOPPING.into())
}

/// What a stop says when the signal was sent.
pub const STOPPING: &str = "The supervisor is stopping: a running task finishes first, and no new task starts.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_runs_jazari_with_the_environment_and_logs() {
        let env = vec![("PATH".to_string(), "/opt/homebrew/bin:/usr/bin".to_string()), ("JAZARI_HOME".to_string(), "/x/a&b".to_string())];
        let p = plist(Part::Supervisor, Path::new("/u/bin/jazari"), Path::new("/x/logs/supervisor.log"), &env);
        assert!(p.contains("<string>jazari.supervisor</string>"));
        assert!(p.contains("<string>/u/bin/jazari</string>\n        <string>build</string>\n        <string>supervisor</string>"), "{p}");
        assert!(p.contains("<key>PATH</key>\n        <string>/opt/homebrew/bin:/usr/bin</string>"));
        assert!(p.contains("<string>/x/a&amp;b</string>"), "values are escaped");
        assert!(p.contains("<key>SuccessfulExit</key>\n        <false/>"), "restarted only after an error");
        assert!(p.contains("<key>ExitTimeOut</key>\n    <integer>120</integer>"), "{p}");
        assert_eq!(p.matches("<string>/x/logs/supervisor.log</string>").count(), 2);
        assert!(plist(Part::Bridge, Path::new("/j"), Path::new("/l"), &[]).contains("<string>build</string>\n        <string>bridge</string>"));
    }

    #[test]
    fn the_systemd_unit_runs_jazari_with_the_environment_and_logs() {
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string()), ("JAZARI_HOME".to_string(), "/x/50% \"a\"".to_string())];
        let u = unit(Part::Supervisor, Path::new("/home/u/.cargo/bin/jazari"), Path::new("/x/logs/supervisor.log"), &env);
        assert!(u.contains("ExecStart=\"/home/u/.cargo/bin/jazari\" build supervisor\n"), "{u}");
        assert!(u.contains("Environment=\"PATH=/usr/bin:/bin\"\n"), "{u}");
        assert!(u.contains("Environment=\"JAZARI_HOME=/x/50%% \\\"a\\\"\"\n"), "% and quotes are escaped: {u}");
        assert!(u.contains("Restart=on-failure\nRestartSec=60\n"), "restarted only after an error");
        assert!(u.contains(&format!("RestartForceExitStatus={RESTART_CODE}\n")), "restarted on a new binary");
        assert!(u.contains(&format!("TimeoutStopSec={EXIT_TIMEOUT_SECS}\n")));
        assert!(u.contains("StandardOutput=append:/x/logs/supervisor.log\nStandardError=append:/x/logs/supervisor.log\n"));
        assert!(u.ends_with("[Install]\nWantedBy=default.target\n"), "starts at login");
        assert!(unit(Part::Bridge, Path::new("/j"), Path::new("/l"), &[]).contains("ExecStart=\"/j\" build bridge\n"));
        assert_eq!(unit_name(Part::Supervisor), "jazari-supervisor.service");
    }

    #[test]
    fn systemctl_show_gives_the_state() {
        let running = "ActiveState=active\nSubState=running\nMainPID=4321\nExecMainStatus=0\n";
        assert_eq!(parse_show(running), State { running: true, pid: Some(4321), last_exit: None });
        let failed = "ActiveState=failed\nSubState=failed\nMainPID=0\nExecMainStatus=1\n";
        assert_eq!(parse_show(failed), State { running: false, pid: None, last_exit: Some("1".into()) });
        let waits = "ActiveState=activating\nSubState=auto-restart\nMainPID=0\nExecMainStatus=1\n";
        assert!(!parse_show(waits).running && parse_show(waits).last_exit.is_some(), "waiting to restart after an error counts as stopped");
        let starting = "ActiveState=activating\nSubState=start\nMainPID=99\nExecMainStatus=0\n";
        assert_eq!(parse_show(starting).last_exit, None, "a unit that is starting has not ended");
    }

    #[test]
    fn launchctl_print_gives_the_state() {
        let out = "gui/501/jazari.bridge = {\n\tactive count = 1\n\tstate = running\n\tpid = 4321\n\tlast exit code = 0\n}";
        assert_eq!(parse_print(out), State { running: true, pid: Some(4321), last_exit: Some("0".into()) });
        let stopped = "\tstate = not running\n\tlast exit code = 1: Operation not permitted";
        assert_eq!(parse_print(stopped), State { running: false, pid: None, last_exit: Some("1: Operation not permitted".into()) });
        // As macOS prints it: the service's parts have their own nested state lines.
        let real = "gui/501/jazari.bridge = {\n\tactive count = 1\n\tstate = running\n\tpid = 30173\n\tlast exit code = (never exited)\n\tendpoints = {\n\t\tstate = active\n\t}\n\tsockets = {\n\t\tstate = active\n\t}\n}";
        assert_eq!(parse_print(real), State { running: true, pid: Some(30173), last_exit: Some("(never exited)".into()) });
    }

    /// The action gate for tests: runs the action, records nothing.
    #[cfg(target_os = "macos")]
    fn pass(_: &crate::act::Action, f: &mut dyn FnMut() -> anyhow::Result<()>) -> anyhow::Result<()> {
        f()
    }

    /// A fake launchd. `bootout` answers at once, but the service stays listed for `lag` more
    /// `print` calls, and a `bootstrap` in that time fails as the real one does.
    #[cfg(target_os = "macos")]
    struct Launchd {
        loaded: std::cell::Cell<bool>,
        stopping: std::cell::Cell<u32>,
        lag: u32,
        /// What `bootstrap` says when it fails, or None to let it succeed.
        refuse: std::cell::RefCell<Option<String>>,
        print: std::cell::RefCell<String>,
        calls: std::cell::RefCell<Vec<String>>,
    }

    #[cfg(target_os = "macos")]
    impl Launchd {
        fn new(loaded: bool, lag: u32) -> Launchd {
            Launchd { loaded: loaded.into(), stopping: 0.into(), lag, refuse: None.into(), print: "\tstate = running\n\tpid = 77\n".to_string().into(), calls: Default::default() }
        }

        fn run(&self, args: &[String]) -> (bool, String) {
            self.calls.borrow_mut().push(args.join(" "));
            match args[0].as_str() {
                "print" if self.stopping.get() > 0 => {
                    self.stopping.set(self.stopping.get() - 1);
                    (true, "\tstate = running\n\tpid = 77\n".into())
                }
                "print" if self.loaded.get() => (true, self.print.borrow().clone()),
                "print" => (false, "Could not find service".into()),
                "bootout" => {
                    let was = self.loaded.replace(false);
                    self.stopping.set(if was { self.lag } else { 0 });
                    (was, String::new())
                }
                "bootstrap" if self.loaded.get() || self.stopping.get() > 0 => (false, "Bootstrap failed: 5: Input/output error".into()),
                "bootstrap" => match self.refuse.borrow().clone() {
                    Some(said) => (false, said),
                    None => {
                        self.loaded.set(true);
                        (true, String::new())
                    }
                },
                _ => (true, String::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn refresh_restarts_services_on_the_new_binary_but_leaves_a_busy_supervisor() {
        let root = std::env::temp_dir().join(format!("jazari-service-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(false, 0);
        let calls = &sim.calls;
        let fake = |args: &[String]| sim.run(args);
        let busy = std::cell::Cell::new(true);
        let task_running = || busy.get();
        let mk = |exe: &str| Env { agents: root.join("LaunchAgents"), data: root.join("data"), exe: exe.into(), env: vec![], domain: "gui/501".into(), launchctl: &fake, task_running: &task_running, act: &pass };
        let old = mk("/old/jazari");
        install_with(&old, &Part::ALL, &mut |_| {}, &|| {}, 1).unwrap();
        calls.borrow_mut().clear();

        // Same binary path: the bridge is restarted in place; the busy supervisor is left alone.
        let mut lines = Vec::new();
        refresh_with(&old, &mut |l| lines.push(l), &|| {}, 1).unwrap();
        assert_eq!(*calls.borrow(), ["kickstart -k gui/501/jazari.bridge"]);
        assert_eq!(lines, ["bridge: restarted on the new version.", "supervisor: a task is running, so it restarts on the new version when the task ends."]);

        // A new binary path: each plist is written again and reloaded.
        calls.borrow_mut().clear();
        busy.set(false);
        let new = mk("/new/jazari");
        refresh_with(&new, &mut |_| {}, &|| {}, 1).unwrap();
        assert!(std::fs::read_to_string(plist_path(&new.agents, Part::Bridge)).unwrap().contains("<string>/new/jazari</string>"));
        let bridge = plist_path(&new.agents, Part::Bridge).display().to_string();
        let bridge_calls: Vec<String> = calls.borrow().iter().filter(|c| c.ends_with("jazari.bridge") || c.ends_with(&bridge)).cloned().collect();
        assert_eq!(bridge_calls, ["print gui/501/jazari.bridge".to_string(), "bootout gui/501/jazari.bridge".into(), "print gui/501/jazari.bridge".into(), format!("bootstrap gui/501 {bridge}")]);
        assert_eq!(calls.borrow().iter().filter(|c| c.starts_with("bootstrap")).count(), 2, "both services");

        // A service that isn't installed is left alone, and a paused gate stops the restart.
        std::fs::remove_file(plist_path(&new.agents, Part::Supervisor)).unwrap();
        calls.borrow_mut().clear();
        let paused = |_: &crate::act::Action, _: &mut dyn FnMut() -> anyhow::Result<()>| -> anyhow::Result<()> { anyhow::bail!("jazari is paused") };
        let held = Env { act: &paused, ..mk("/new/jazari") };
        let mut lines = Vec::new();
        refresh_with(&held, &mut |l| lines.push(l), &|| {}, 1).unwrap();
        assert!(calls.borrow().is_empty());
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("bridge: not restarted (jazari is paused)"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn install_status_and_uninstall_use_launchctl_in_the_user_domain() {
        let root = std::env::temp_dir().join(format!("jazari-service-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(false, 0);
        let fake = |args: &[String]| sim.run(args);
        let e = Env { agents: root.join("LaunchAgents"), data: root.join("data"), exe: "/bin/jazari".into(), env: vec![], domain: "gui/501".into(), launchctl: &fake, task_running: &|| false, act: &pass };
        let mut lines = Vec::new();
        install_with(&e, &[Part::Bridge], &mut |l| lines.push(l), &|| {}, 1).unwrap();
        assert!(plist_path(&e.agents, Part::Bridge).exists() && !plist_path(&e.agents, Part::Supervisor).exists());
        assert!(e.data.join("logs").is_dir());
        let bootstrap = format!("bootstrap gui/501 {}", plist_path(&e.agents, Part::Bridge).display());
        assert_eq!(sim.calls(), ["print gui/501/jazari.bridge".to_string(), bootstrap], "a service that isn't loaded is not unloaded first");

        status(&e, &mut |l| lines.push(l)).unwrap();
        assert!(lines.iter().any(|l| l.starts_with("bridge: running (pid 77)")), "{lines:?}");
        assert!(lines.contains(&"supervisor: not installed".to_string()), "{lines:?}");

        // A second copy that can't get the lock: launchd says it isn't running, and the log says why.
        let stopped = |args: &[String]| if args[0] == "print" { (true, "\tstate = not running\n\tlast exit code = 1\n".to_string()) } else { (true, String::new()) };
        let e2 = Env { launchctl: &stopped, agents: e.agents.clone(), data: e.data.clone(), exe: e.exe.clone(), env: vec![], domain: e.domain.clone(), task_running: &|| false, act: &pass };
        let mut after = Vec::new();
        status(&e2, &mut |l| after.push(l)).unwrap();
        assert!(after[0].starts_with("bridge: stopped (last exit code 1)"), "{after:?}");
        let restarting = |args: &[String]| if args[0] == "print" { (true, "\tstate = not running\n\tlast exit code = 75: Software caused connection abort\n".to_string()) } else { (true, String::new()) };
        let e3 = Env { launchctl: &restarting, agents: e.agents.clone(), data: e.data.clone(), exe: e.exe.clone(), env: vec![], domain: e.domain.clone(), task_running: &|| false, act: &pass };
        after.clear();
        std::fs::write(log_path(&e.data, Part::Bridge), "Error: a jazari bridge is already running\n").unwrap();
        status(&e3, &mut |l| after.push(l)).unwrap();
        assert!(after[0].starts_with("bridge: restarting on the new version"), "exit code 75 is normal, whatever the log says: {after:?}");
        std::fs::write(log_path(&e.data, Part::Bridge), "Listening\nError: a jazari bridge is already running\n\n").unwrap();
        after.clear();
        status(&e2, &mut |l| after.push(l)).unwrap();
        assert!(after[0].starts_with("bridge: keeps stopping, because another bridge is already running."), "{after:?}");
        assert!(lines.iter().any(|l| l.starts_with("Stop any bridge you started by hand first")), "{lines:?}");

        uninstall(&e, &Part::ALL, &mut |l| lines.push(l)).unwrap();
        assert!(!plist_path(&e.agents, Part::Bridge).exists());
        assert!(lines.contains(&"Removed the bridge.".to_string()), "{lines:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A service environment on `root` for the install tests.
    #[cfg(target_os = "macos")]
    fn install_env<'a>(root: &Path, fake: Launchctl<'a>) -> Env<'a> {
        Env { agents: root.join("LaunchAgents"), data: root.join("data"), exe: "/bin/jazari".into(), env: vec![], domain: "gui/501".into(), launchctl: fake, task_running: &|| false, act: &pass }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn installing_a_loaded_service_waits_until_it_is_gone_and_then_loads_it() {
        let root = std::env::temp_dir().join(format!("jazari-service-reinstall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // launchd lists the old service for 4 more checks after `bootout`.
        let sim = Launchd::new(true, 4);
        let fake = |args: &[String]| sim.run(args);
        let e = install_env(&root, &fake);
        let waits = std::cell::Cell::new(0);
        let mut lines = Vec::new();
        install_with(&e, &[Part::Supervisor], &mut |l| lines.push(l), &|| waits.set(waits.get() + 1), 1).unwrap();
        let target = "gui/501/jazari.supervisor";
        let plist = plist_path(&e.agents, Part::Supervisor).display().to_string();
        let calls = sim.calls();
        let first_bootstrap = calls.iter().position(|c| c.starts_with("bootstrap")).unwrap();
        assert_eq!(calls[0], format!("print {target}"));
        assert!(calls.contains(&format!("bootout {target}")), "{calls:?}");
        assert_eq!(calls[first_bootstrap], format!("bootstrap gui/501 {plist}"));
        assert_eq!(calls.iter().filter(|c| c.starts_with("bootstrap")).count(), 1, "one load: {calls:?}");
        assert!(calls[..first_bootstrap].iter().rev().take(2).all(|c| c.starts_with("print")), "the last checks before the load: {calls:?}");
        assert_eq!(waits.get(), 4, "it waited for the 4 checks that still listed the service");
        assert!(sim.loaded.get() && plist_path(&e.agents, Part::Supervisor).exists());
        assert!(lines[0].contains("stopping it") && lines.iter().any(|l| l.starts_with("Installed the supervisor")), "{lines:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn refresh_waits_for_the_old_service_before_it_loads_the_new_file() {
        let root = std::env::temp_dir().join(format!("jazari-service-refresh-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(true, 3);
        let fake = |args: &[String]| sim.run(args);
        let mut e = install_env(&root, &fake);
        std::fs::create_dir_all(&e.agents).unwrap();
        std::fs::write(plist_path(&e.agents, Part::Bridge), "an old service file").unwrap();
        e.exe = "/new/jazari".into();
        let waits = std::cell::Cell::new(0);
        let mut lines = Vec::new();
        refresh_with(&e, &mut |l| lines.push(l), &|| waits.set(waits.get() + 1), 1).unwrap();
        assert_eq!(waits.get(), 3, "it waited while launchd still listed the service");
        assert!(std::fs::read_to_string(plist_path(&e.agents, Part::Bridge)).unwrap().contains("/new/jazari"));
        assert_eq!(lines, ["bridge: restarted on the new version."]);
        assert!(sim.loaded.get());

        // A load that is refused: the file is removed, and the line says what to run.
        let sim = Launchd::new(true, 0);
        *sim.refuse.borrow_mut() = Some("Bootstrap failed: 5: Input/output error".into());
        let fake = |args: &[String]| sim.run(args);
        let mut e = install_env(&root, &fake);
        std::fs::write(plist_path(&e.agents, Part::Bridge), "an old service file").unwrap();
        e.exe = "/newer/jazari".into();
        let mut lines = Vec::new();
        refresh_with(&e, &mut |l| lines.push(l), &|| {}, 1).unwrap();
        assert!(lines[0].starts_with("bridge: not restarted (") && lines[0].contains("jazari build service install bridge"), "{lines:?}");
        assert!(!plist_path(&e.agents, Part::Bridge).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn installing_gives_up_when_the_old_service_does_not_exit_and_loads_nothing() {
        let root = std::env::temp_dir().join(format!("jazari-service-stuck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(true, u32::MAX);
        let fake = |args: &[String]| sim.run(args);
        let e = install_env(&root, &fake);
        let waits = std::cell::Cell::new(0);
        let err = install_with(&e, &[Part::Supervisor], &mut |_| {}, &|| waits.set(waits.get() + 1), 2).unwrap_err().to_string();
        assert!(err.contains("still stopping after 150 seconds") && err.contains("jazari build service install supervisor"), "{err}");
        assert_eq!(waits.get(), GONE_SECS / 2, "the timeout counts the steps");
        assert!(!sim.calls().iter().any(|c| c.starts_with("bootstrap")), "{:?}", sim.calls());
        assert!(!plist_path(&e.agents, Part::Supervisor).exists(), "no service file written");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_failed_load_leaves_no_service_file_and_says_so() {
        let root = std::env::temp_dir().join(format!("jazari-service-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(true, 1);
        *sim.refuse.borrow_mut() = Some("Bootstrap failed: 5: Input/output error".into());
        let fake = |args: &[String]| sim.run(args);
        let e = install_env(&root, &fake);
        let err = install_with(&e, &[Part::Supervisor], &mut |_| {}, &|| {}, 1).unwrap_err().to_string();
        assert!(err.contains("Bootstrap failed: 5") && err.contains("is not installed and none runs") && err.contains("jazari build service install supervisor"), "{err}");
        assert!(!plist_path(&e.agents, Part::Supervisor).exists(), "the next login must not load a service that was refused");
        assert!(!sim.loaded.get());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_supervisor_started_by_hand_blocks_the_install_but_the_services_own_does_not() {
        let root = std::env::temp_dir().join(format!("jazari-service-hand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(false, 0);
        let fake = |args: &[String]| sim.run(args);
        let e = install_env(&root, &fake);
        let lock = lock_path(&e.data);
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, "4242").unwrap();
        let held = std::fs::OpenOptions::new().write(true).open(&lock).unwrap();
        held.try_lock().unwrap();
        // launchd knows no service, so the lock belongs to a copy started by hand.
        let err = install_with(&e, &[Part::Supervisor], &mut |_| {}, &|| {}, 1).unwrap_err().to_string();
        assert!(err.contains("started by hand") && err.contains("4242"), "{err}");
        assert!(!sim.calls().iter().any(|c| c.starts_with("bootstrap")) && !plist_path(&e.agents, Part::Supervisor).exists());
        // The loaded service holds the lock itself (pid 77): it is replaced, once it lets go.
        std::fs::write(&lock, "77").unwrap();
        sim.loaded.set(true);
        let waits = std::cell::Cell::new(0);
        let release = || {
            waits.set(waits.get() + 1);
            let _ = held.unlock();
        };
        install_with(&e, &[Part::Supervisor], &mut |_| {}, &release, 1).unwrap();
        assert!(waits.get() >= 1 && sim.loaded.get());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_hand_started_supervisor_is_found_through_its_lock_and_gets_the_signal() {
        let root = std::env::temp_dir().join(format!("jazari-service-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let none = |_: &[String]| (false, String::new());
        let e = Env { agents: root.join("LaunchAgents"), data: root.join("data"), exe: "/bin/jazari".into(), env: vec![], domain: "gui/501".into(), launchctl: &none, task_running: &|| false, act: &pass_any };
        let lock = lock_path(&e.data);
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, "4242").unwrap();
        let signalled = std::cell::RefCell::new(Vec::new());
        let signal = |pid: u32| {
            signalled.borrow_mut().push(pid);
            Ok(())
        };
        // A stale id from a supervisor that has ended is never signalled.
        assert!(lock_holder(&lock).is_none());
        let err = stop_supervisor(&e, &signal).unwrap_err().to_string();
        assert!(err.contains("Ctrl-C"), "{err}");
        let held = std::fs::OpenOptions::new().write(true).open(&lock).unwrap();
        held.try_lock().unwrap();
        assert_eq!(stop_supervisor(&e, &signal).unwrap(), STOPPING);
        assert_eq!(*signalled.borrow(), [4242]);
        drop(held);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    fn pass_any(_: &crate::act::Action, f: &mut dyn FnMut() -> anyhow::Result<()>) -> anyhow::Result<()> {
        f()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_service_starts_and_waits_for_the_heartbeat_and_stops_with_sigterm() {
        let root = std::env::temp_dir().join(format!("jazari-service-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = Launchd::new(false, 0);
        *sim.print.borrow_mut() = "\tstate = running\n\tlast exit code = (never exited)\n".to_string();
        let calls = &sim.calls;
        let state = &sim.print;
        let fake = |args: &[String]| sim.run(args);
        let e = Env { agents: root.join("LaunchAgents"), data: root.join("data"), exe: "/bin/jazari".into(), env: vec![], domain: "gui/501".into(), launchctl: &fake, task_running: &|| false, act: &pass };
        let beats = std::cell::Cell::new(0);
        let alive = || beats.get() >= 2;
        let wait = || beats.set(beats.get() + 1);
        let said = start_supervisor(&e, &alive, &wait).unwrap();
        assert!(said.starts_with("The supervisor runs. Log: "), "{said}");
        let plist = plist_path(&e.agents, Part::Supervisor);
        assert!(plist.exists());
        assert!(calls.borrow().contains(&format!("bootstrap gui/501 {}", plist.display())));

        // Stop: launchd sends SIGTERM, and the agent's file goes, so login doesn't start it again.
        calls.borrow_mut().clear();
        let no_signal = |_: u32| -> anyhow::Result<()> { panic!("the service is stopped through launchd") };
        let said = stop_supervisor(&e, &no_signal).unwrap();
        assert!(said.starts_with(STOPPING) && said.contains("doesn't start at login"), "{said}");
        assert_eq!(*calls.borrow(), ["print gui/501/jazari.supervisor", "kill SIGTERM gui/501/jazari.supervisor"]);
        assert!(!plist.exists());

        // A supervisor that stops before its first beat: the reason from its log, and no agent
        // left for launchd to start every minute.
        *state.borrow_mut() = "\tstate = not running\n\tlast exit code = 1\n".to_string();
        std::fs::write(log_path(&e.data, Part::Supervisor), "Error: no Claude login token for the workers\n").unwrap();
        let err = start_supervisor(&e, &|| false, &|| {}).unwrap_err().to_string();
        assert!(err.starts_with("The supervisor didn't start: Error: no Claude login token for the workers. Log: "), "{err}");
        assert!(err.ends_with("supervisor.log"), "{err}");
        assert!(!plist.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
