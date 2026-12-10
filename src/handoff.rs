//! `jazari handoff` saves a handoff prompt from a session that is running out of context, or from a
//! builder task. `jazari resume` starts a fresh Claude Code session from a saved handoff. With
//! `--open`, `jazari handoff` also opens a new terminal for it, and can end the old session once the
//! new one is open. `jazari build handoff` is the old name of all of it, kept for one release.

use crate::terminal::{self, Env, Job, Kind, Opened, Platform};
use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct HandoffArgs {
    #[command(subcommand)]
    cmd: Option<HandoffCmd>,
    /// Read the handoff prompt from this file instead of stdin.
    #[arg(long)]
    file: Option<PathBuf>,
    /// The session handing off (default: the session this command runs in).
    #[arg(long)]
    session: Option<String>,
    /// Open the new session in this terminal only, instead of trying the current terminal, the
    /// default terminal, then tmux.
    #[arg(long, value_enum)]
    terminal: Option<Kind>,
    /// End this session a few seconds after the new one opens.
    #[arg(long, conflicts_with = "keep")]
    close: bool,
    /// Keep this session running, even when closing is on by default.
    #[arg(long)]
    keep: bool,
    /// Save the handoff without opening a terminal.
    #[arg(long)]
    no_launch: bool,
    /// Whether a handoff ends the old session by default: on or off.
    #[arg(long, value_name = "on|off")]
    auto_close: Option<String>,
    /// Whether a small model adds prompts and skills from your library that fit the next step:
    /// on (the default) or off. The old session's set and your ticked defaults are always used.
    #[arg(long, value_name = "on|off")]
    pick: Option<String>,
}

/// `jazari handoff`: save the prompt on stdin (or `--file`) as a handoff.
#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SaveArgs {
    #[command(subcommand)]
    cmd: Option<SaveCmd>,
    /// Read the handoff prompt from this file instead of stdin.
    #[arg(long)]
    file: Option<PathBuf>,
    /// The session handing off (default: the session this command runs in).
    #[arg(long)]
    session: Option<String>,
    /// The builder task handing off (default: `JAZARI_TASK`, when a task's run sets it).
    #[arg(long, value_name = "ID")]
    task: Option<i64>,
    /// Also open a new terminal that starts the handoff, as `jazari resume` does.
    #[arg(long)]
    open: bool,
    /// With --open: open it in this terminal only, instead of trying the current terminal, the
    /// default terminal, then tmux.
    #[arg(long, value_enum, requires = "open")]
    terminal: Option<Kind>,
    /// With --open: end this session a few seconds after the new one opens.
    #[arg(long, requires = "open", conflicts_with = "keep")]
    close: bool,
    /// With --open: keep this session running, even when closing is on by default.
    #[arg(long, requires = "open")]
    keep: bool,
    /// Whether a handoff ends the old session by default: on or off.
    #[arg(long, value_name = "on|off")]
    auto_close: Option<String>,
    /// Whether a small model adds prompts and skills from your library that fit the next step:
    /// on (the default) or off. The old session's set and your ticked defaults are always used.
    #[arg(long, value_name = "on|off")]
    pick: Option<String>,
}

#[derive(Subcommand)]
enum SaveCmd {
    /// Ends the old session after `jazari handoff --open` (started detached by it).
    #[command(hide = true)]
    Close {
        #[arg(long)]
        session: String,
        #[arg(long)]
        tmux_pane: Option<String>,
    },
}

/// `jazari resume`: start a Claude Code session from a saved handoff.
#[derive(Args)]
pub struct ResumeArgs {
    /// The handoff to start (default: the newest one for this folder; a short list when several).
    id: Option<String>,
    /// Choose among the handoffs of every folder, not only this one.
    #[arg(long)]
    all: bool,
    /// Only list the handoffs, newest first, and start none.
    #[arg(long)]
    list: bool,
    /// Start with the old session's prompts and skills and your defaults only.
    #[arg(long)]
    no_pick: bool,
    /// Start on this saved Claude account (its id in `jazari build claude tokens`) instead of
    /// your own login.
    #[arg(long, value_name = "TOKEN")]
    account: Option<String>,
}

#[derive(Subcommand)]
enum HandoffCmd {
    /// Start a Claude Code session from a saved handoff, in the folder it was written for.
    Resume {
        id: String,
        /// Start with the old session's prompts and skills and your defaults only.
        #[arg(long)]
        no_pick: bool,
        /// Start on this saved Claude account (its id in `jazari build claude tokens`) instead of
        /// your own login.
        #[arg(long, value_name = "TOKEN")]
        account: Option<String>,
    },
    /// List saved handoffs, newest first.
    List,
    /// Ends the old session after a handoff (started detached by `jazari handoff --open`).
    #[command(hide = true)]
    Close {
        #[arg(long)]
        session: String,
        #[arg(long)]
        tmux_pane: Option<String>,
    },
}

/// One saved handoff.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Record {
    id: String,
    created: f64,
    cwd: String,
    from_session: Option<String>,
    /// The builder task that handed off, when one did.
    #[serde(default)]
    task: Option<i64>,
    prompt: String,
    /// The prompt and skill keys the old session started with; None when they couldn't be read
    /// (a handoff from outside a session, Windows, or a handoff saved by an older version).
    #[serde(default)]
    inherited: Option<Vec<String>>,
}

/// Seconds the old session gets to finish the tool call that ran `jazari handoff --open`.
const CLOSE_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) const CLOSE_SETTING: &str = "handoff_close";

pub(crate) const PICK_SETTING: &str = "handoff_pick";

/// Whether a small model adds prompts and skills to a session started from a handoff (on unless
/// turned off).
pub fn pick_on() -> bool {
    crate::settings::get(PICK_SETTING).and_then(|v| v.as_bool()).unwrap_or(true)
}

pub(crate) fn dir() -> PathBuf {
    crate::claude_data_dir().join("handoffs")
}

/// Whether a handoff ends the old session by default (on unless turned off), so the session
/// that ran out of context doesn't keep working next to the new one.
pub fn auto_close() -> bool {
    crate::settings::get(CLOSE_SETTING).and_then(|v| v.as_bool()).unwrap_or(true)
}

/// What one save does, whichever command asked for it.
struct Save {
    file: Option<PathBuf>,
    session: Option<String>,
    task: Option<i64>,
    /// Open a new terminal that starts the handoff.
    open: bool,
    terminal: Option<Kind>,
    close: bool,
    keep: bool,
}

/// `jazari build handoff`, the old name: it opens a terminal unless `--no-launch` is given.
pub fn run(a: HandoffArgs) -> anyhow::Result<()> {
    match a.cmd {
        Some(HandoffCmd::Resume { id, no_pick, account }) => return resume(&id, no_pick, account.as_deref()),
        Some(HandoffCmd::List) => return list(),
        Some(HandoffCmd::Close { session, tmux_pane }) => return close_later(&session, tmux_pane.as_deref()),
        None => {}
    }
    if settings_flags(a.pick.as_deref(), a.auto_close.as_deref())? {
        return Ok(());
    }
    save_and_open(Save { file: a.file, session: a.session, task: None, open: !a.no_launch, terminal: a.terminal, close: a.close, keep: a.keep })
}

/// `jazari handoff`.
pub fn save_run(a: SaveArgs) -> anyhow::Result<()> {
    if let Some(SaveCmd::Close { session, tmux_pane }) = a.cmd {
        return close_later(&session, tmux_pane.as_deref());
    }
    if settings_flags(a.pick.as_deref(), a.auto_close.as_deref())? {
        return Ok(());
    }
    save_and_open(Save { file: a.file, session: a.session, task: a.task, open: a.open, terminal: a.terminal, close: a.close, keep: a.keep })
}

/// Waits for the old session to finish its tool call, then ends it. A session can end only itself.
fn close_later(session: &str, tmux_pane: Option<&str>) -> anyhow::Result<()> {
    let by_watcher = crate::context::ancestors().get(1).copied().is_some_and(|parent| crate::watch::status().pid == Some(parent));
    let caller = if by_watcher { None } else { caller() };
    may_name(caller.as_ref().map(|c| c.as_deref()), session)?;
    std::thread::sleep(CLOSE_DELAY);
    let a = crate::act::Action::new(crate::act::Kind::EndSession, session).detail("after a handoff").on_its_own(true);
    crate::act::run(&a, || close(session, tmux_pane))
}

/// Sets the pick or close default when a flag asks for it; true when one did.
fn settings_flags(pick: Option<&str>, auto_close: Option<&str>) -> anyhow::Result<bool> {
    if let Some(v) = pick {
        let on = parse_on_off(v)?;
        crate::settings::set(PICK_SETTING, serde_json::json!(on))?;
        println!("{}", if on { "A session started from a handoff now gets prompts and skills that a small model picks for the next step, as well as the old set." } else { "A session started from a handoff now gets only the old session's prompts and skills and your defaults." });
        return Ok(true);
    }
    if let Some(v) = auto_close {
        let on = parse_on_off(v)?;
        crate::settings::set(CLOSE_SETTING, serde_json::json!(on))?;
        println!("{}", if on { "A handoff now ends the old session once the new one opens (`--keep` keeps it)." } else { "A handoff now keeps the old session running (`--close` ends it)." });
        return Ok(true);
    }
    Ok(false)
}

/// Who runs a handoff command: None for the founder's own terminal, else `Some` with the session's
/// id when the process tree names one. A Claude process above this one, or the `CLAUDECODE`
/// variable, makes the caller a session ([`crate::request::cli_from_here`]).
fn caller() -> Option<Option<String>> {
    match crate::request::cli_from_here(false) {
        crate::request::From::Session(id) => Some(id),
        _ => None,
    }
}

/// Whether a caller may name the session `target` with `--session`. The founder's terminal
/// (`caller` None) may name any session. A session may name only itself, so it can't save a
/// handoff in another session's name or end another session, also when the command check does not
/// see the command (for example, inside a script file). A Claude run that jazari can't name as a
/// session may name none.
fn may_name(caller: Option<Option<&str>>, target: &str) -> anyhow::Result<()> {
    match caller {
        None => Ok(()),
        Some(Some(me)) if me == target => Ok(()),
        Some(_) => bail!("--session names another session than the one that runs this command. A session can hand off and end only itself, so nothing was done"),
    }
}

/// The session that a handoff is saved for. The session that runs this command comes from the
/// process tree and its session file, never from `CLAUDE_CODE_SESSION_ID` alone: any session can
/// set that variable to another session's id, and a handoff in that name would start a fresh session
/// in its place. `caller` is the caller that the process tree gives ([`caller`]). If the variable
/// names another session, the command stops. `--session` (`explicit`) names a session on purpose:
/// the founder's terminal may name any session, and a session only itself ([`may_name`]).
fn session_of<'a>(
    explicit: Option<&str>,
    caller: Option<Option<&str>>,
    env_id: Option<&str>,
    sessions: &'a std::collections::HashMap<String, crate::model::Session>,
    ancestors: &[u32],
) -> anyhow::Result<Option<&'a crate::model::Session>> {
    let own = caller.flatten().and_then(|id| sessions.get(id)).or_else(|| crate::context::find_session(sessions, None, None, ancestors).ok());
    if let (Some(own), Some(env)) = (own, env_id.filter(|e| !e.is_empty()))
        && !own.id.starts_with(env)
    {
        bail!("CLAUDE_CODE_SESSION_ID names another session than the one that runs this command, so no handoff was saved");
    }
    match explicit {
        Some(id) => {
            let named = crate::context::find_session(sessions, Some(id), None, &[])?;
            let me = own.map(|o| o.id.as_str()).or(caller.flatten());
            may_name(caller.map(|_| me), &named.id)?;
            Ok(Some(named))
        }
        None => Ok(own),
    }
}

/// The builder task that a run belongs to: the flag, else the `JAZARI_TASK` variable.
fn task_of(flag: Option<i64>, env: Option<&str>) -> Option<i64> {
    flag.or_else(|| env.and_then(|t| t.trim().trim_start_matches('#').parse().ok()))
}

fn save_and_open(a: Save) -> anyhow::Result<()> {
    let prompt = read_prompt(a.file.as_deref())?;
    let sessions = crate::live::load_sessions(true);
    let env_id = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    let caller = caller();
    let session = session_of(a.session.as_deref(), caller.as_ref().map(|c| c.as_deref()), env_id.as_deref(), &sessions, &crate::context::ancestors())?;
    let here = std::env::current_dir().unwrap_or_default();
    let cwd = session.map(|s| PathBuf::from(&s.cwd)).filter(|p| p.is_dir()).unwrap_or(here);
    let from = session.map(|s| s.id.clone());
    let inherited = session.and_then(|s| s.pid).and_then(old_set);
    let task = task_of(a.task, std::env::var("JAZARI_TASK").ok().as_deref());
    let record = Record { id: new_id(chrono::Local::now(), from.as_deref()), created: crate::now(), cwd: cwd.to_string_lossy().into_owned(), from_session: from, task, prompt, inherited };
    let path = save(&dir(), &record)?;
    println!("Saved the handoff to {}", path.display());

    let exe = std::env::current_exe()?;
    let resume_cmd = format!("{} resume {}", terminal::sh_quote(&exe.to_string_lossy()), record.id);
    if !a.open {
        println!("Start it with: {resume_cmd}");
        return Ok(());
    }
    let env = Env::current();
    let opened = match open_in_terminal(&exe, &record.id, cwd, a.terminal, &env) {
        Ok(o) => o,
        Err(errors) => {
            for e in &errors {
                eprintln!("  {e}");
            }
            bail!("couldn't open a terminal for the new session; start it yourself with: {resume_cmd}");
        }
    };
    println!("{}", opened_text(&opened));

    let close_now = a.close || (auto_close() && !a.keep);
    if !close_now {
        return Ok(());
    }
    // The user must attach to a detached tmux session first, so this one stays as the way back.
    if matches!(opened, Opened::TmuxDetached(_)) {
        println!("Kept this session running, since the new one isn't on screen yet.");
        return Ok(());
    }
    let Some(s) = session else {
        println!("Kept this session running: jazari couldn't tell which session this is.");
        return Ok(());
    };
    if s.pid.is_none() {
        println!("Kept this session running: its process isn't known yet.");
        return Ok(());
    }
    // From inside a session, only that session can be ended this way.
    if let Some(me) = crate::act::origin().session().filter(|me| *me != s.id) {
        println!("Kept {} running: session {} can only end itself after a handoff.", s.project(), &me[..me.len().min(8)]);
        return Ok(());
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["handoff", "close", "--session", &s.id]);
    if env.tmux
        && let Some(pane) = std::env::var("TMUX_PANE").ok().filter(|p| !p.is_empty())
    {
        cmd.args(["--tmux-pane", &pane]);
    }
    crate::hook::detached(&mut cmd).spawn().context("couldn't schedule closing this session")?;
    println!("This session ends in {} seconds. Stop here.", CLOSE_DELAY.as_secs());
    Ok(())
}

/// Opens a new terminal that runs `jazari resume <id>` in `cwd`. The errors name each terminal
/// that was tried.
fn open_in_terminal(exe: &Path, id: &str, cwd: PathBuf, only: Option<Kind>, env: &Env) -> Result<Opened, Vec<String>> {
    let job = Job { argv: vec![exe.to_string_lossy().into_owned(), "resume".into(), id.into()], cwd, title: format!("jazari-{id}") };
    let platform = Platform::current();
    let plans = terminal::plans(env, platform, &job, only, &terminal::warp_dir(platform));
    terminal::open_now(&plans, env)
}

fn opened_text(o: &Opened) -> String {
    match o {
        Opened::In(kind) => format!("Opened the new session in {}.", kind.label()),
        Opened::TmuxDetached(name) => format!("Started the new session in tmux; attach with: tmux attach -t {name}"),
    }
}

/// "resume my last handoff", from the dashboard or `jazari ask`: opens a new terminal that starts
/// the newest handoff of any folder.
pub fn resume_newest_in_terminal() -> Result<String, String> {
    let records = all(&dir());
    let Some(r) = records.first() else { return Err("No handoff is saved yet. A session saves one with `jazari handoff`.".into()) };
    if !Path::new(&r.cwd).is_dir() {
        return Err(format!("The folder of the newest handoff, {}, no longer exists.", r.cwd));
    }
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find the jazari program: {e}"))?;
    let env = Env::current();
    match open_in_terminal(&exe, &r.id, PathBuf::from(&r.cwd), None, &env) {
        Ok(o) => Ok(format!("Started the newest handoff ({}). {}", r.id, opened_text(&o))),
        Err(errors) => Err(format!("Couldn't open a terminal. Start it yourself with `jazari resume {}`. {}", r.id, errors.join(" "))),
    }
}

fn parse_on_off(v: &str) -> anyhow::Result<bool> {
    match v.to_lowercase().as_str() {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => bail!("expected on or off, got {v:?}"),
    }
}

fn read_prompt(file: Option<&Path>) -> anyhow::Result<String> {
    let text = match file {
        Some(f) => std::fs::read_to_string(f).with_context(|| format!("couldn't read {}", f.display()))?,
        None => {
            if std::io::stdin().is_terminal() {
                bail!("pass the handoff prompt on stdin (`jazari handoff <<'EOF' ... EOF`) or with --file");
            }
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            s
        }
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        bail!("the handoff prompt is empty");
    }
    Ok(text)
}

/// A sortable, readable id: the local time, then the start of the session's id.
fn new_id(at: chrono::DateTime<chrono::Local>, session: Option<&str>) -> String {
    let stamp = at.format("%Y%m%d-%H%M%S").to_string();
    match session {
        Some(s) => format!("{stamp}-{}", s.chars().filter(char::is_ascii_alphanumeric).take(8).collect::<String>()),
        None => stamp,
    }
}

fn save(dir: &Path, r: &Record) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", r.id));
    std::fs::write(&path, serde_json::to_vec_pretty(r)?)?;
    Ok(path)
}

fn load(dir: &Path, id: &str) -> anyhow::Result<Record> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        bail!("not a handoff id: {id:?}");
    }
    let path = dir.join(format!("{id}.json"));
    let bytes = std::fs::read(&path).with_context(|| format!("no handoff {id} (`jazari resume --list --all` shows them)"))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{} is not a handoff", path.display()))
}

fn all(dir: &Path) -> Vec<Record> {
    let mut out: Vec<Record> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok())
        .collect();
    out.sort_by(|a, b| b.created.total_cmp(&a.created));
    out
}

fn list() -> anyhow::Result<()> {
    let records = all(&dir());
    if records.is_empty() {
        println!("No handoffs yet.");
        return Ok(());
    }
    for r in records {
        println!("{}  {}  {}", r.id, r.cwd, first_line(&r.prompt));
    }
    Ok(())
}

/// The first line of a prompt that has words, cut to 70 characters.
fn first_line(prompt: &str) -> String {
    prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(70).collect()
}

/// Whether two folders are one: the paths as given, or after links and `..` are resolved. A
/// handoff keeps the folder as Claude Code gave it, which can differ from the shell's.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The handoffs to choose among, newest first: those written for `folder`, or all of them.
fn candidates(records: Vec<Record>, folder: &Path, all_folders: bool) -> Vec<Record> {
    records.into_iter().filter(|r| all_folders || same_folder(Path::new(&r.cwd), folder)).collect()
}

/// How many handoffs the pick list shows.
const PICK_LIST: usize = 5;

/// One line of the pick list.
fn pick_line(n: usize, r: &Record) -> String {
    let at = chrono::DateTime::from_timestamp(r.created as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%b %d %H:%M").to_string()).unwrap_or_default();
    let task = r.task.map(|t| format!(" (task #{t})")).unwrap_or_default();
    format!("{n}. {at}{task}  {}  {}", r.cwd, first_line(&r.prompt))
}

/// The handoff `jazari resume` starts: the one named, else the only or the newest of this folder's.
/// With several, `ask` is shown the list and answers with a line (empty: the newest); None when
/// nobody can answer, which then asks for an id.
fn choose(id: Option<&str>, records: Vec<Record>, folder: &Path, all_folders: bool, ask: &mut dyn FnMut(&str) -> Option<String>) -> anyhow::Result<String> {
    if let Some(id) = id {
        return Ok(id.to_string());
    }
    let any = !records.is_empty();
    let mut found = candidates(records, folder, all_folders);
    match found.len() {
        0 if any => bail!("no handoff for this folder; `jazari resume --all` chooses among every folder, or pass an id"),
        0 => bail!("no handoffs yet; `jazari handoff` saves one"),
        1 => return Ok(found.remove(0).id),
        _ => {}
    }
    found.truncate(PICK_LIST);
    let list: Vec<String> = found.iter().enumerate().map(|(i, r)| pick_line(i + 1, r)).collect();
    let text = format!("{}\nWhich one? [1-{}, Enter for 1] ", list.join("\n"), found.len());
    let Some(answer) = ask(&text) else {
        bail!("several handoffs fit; pass an id:\n{}", found.iter().map(|r| format!("  {}  {}", r.id, first_line(&r.prompt))).collect::<Vec<_>>().join("\n"));
    };
    let answer = answer.trim();
    let n = if answer.is_empty() { 1 } else { answer.parse::<usize>().ok().filter(|n| (1..=found.len()).contains(n)).ok_or_else(|| anyhow::anyhow!("{answer:?} is not one of 1 to {}", found.len()))? };
    Ok(found.remove(n - 1).id)
}

/// `jazari resume`.
pub fn resume_run(a: ResumeArgs) -> anyhow::Result<()> {
    let here = std::env::current_dir().unwrap_or_default();
    if a.list {
        let found = candidates(all(&dir()), &here, a.all);
        if found.is_empty() {
            println!("No handoffs{}.", if a.all { " yet" } else { " for this folder (`--all` shows every folder)" });
        }
        for r in found {
            println!("{}  {}  {}", r.id, r.cwd, first_line(&r.prompt));
        }
        return Ok(());
    }
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let mut ask = |text: &str| -> Option<String> {
        use std::io::Write;
        if !tty {
            return None;
        }
        print!("{text}");
        std::io::stdout().flush().ok()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok()?;
        Some(line)
    };
    let id = choose(a.id.as_deref(), all(&dir()), &here, a.all, &mut ask)?;
    resume(&id, a.no_pick, a.account.as_deref())
}

/// The `claude` program; `JAZARI_CLAUDE` overrides it.
pub(crate) fn claude() -> std::ffi::OsString {
    std::env::var_os("JAZARI_CLAUDE").filter(|p| !p.is_empty()).unwrap_or_else(|| "claude".into())
}

/// The prompt and skill keys the Claude Code process `pid` was started with, read from the name of
/// its `--append-system-prompt-file`. None when its command line can't be read; an empty list when
/// it started without one.
fn old_set(pid: u32) -> Option<Vec<String>> {
    let args = crate::handoff_pick::command_line(pid)?;
    let lib = crate::rules::pickable();
    Some(crate::handoff_pick::launch_file_in(&args).map(|f| crate::handoff_pick::keys_from_launch_file(Path::new(f), &lib)).unwrap_or_default())
}

/// The event that records the prompts and skills a session started with, for the dashboard.
pub const LAUNCH_SET_EVENT: &str = "JazariLaunchSet";

/// The token of the saved Claude account `id`, for a session that starts on it. Only an account
/// with "use" on counts. The token goes only into the new session's environment.
fn account_token(id: &str, tokens: &[crate::jazari::accounts::ClaudeToken], get: &dyn Fn(&str) -> Option<String>) -> anyhow::Result<(String, String)> {
    let t = tokens.iter().find(|t| t.id == id && t.use_it).ok_or_else(|| anyhow::anyhow!("no saved Claude account {id:?} with use on (`jazari build claude tokens` lists them)"))?;
    let token = get(&crate::jazari::secrets::claude_token_service(&t.id)).ok_or_else(|| anyhow::anyhow!("the token of the Claude account {} is not stored", t.name))?;
    Ok((t.name.clone(), token))
}

/// Whether this caller can start a session on the saved account `id`. The founder's terminal can
/// use any saved account with "use" on. Any other caller, such as a session or a script that a
/// session runs, can use only the account that jazari picks itself before a reset (`usable`, from
/// [`crate::jazari::usable_other_account`]). That account needs automatic switching on, and its own
/// usage window and caps must not stop work.
fn may_use_account(founder: bool, id: &str, usable: &dyn Fn() -> Option<String>) -> anyhow::Result<()> {
    if founder || usable().as_deref() == Some(id) {
        return Ok(());
    }
    bail!("only your own terminal can start a session on the Claude account {id:?} now. From a session, jazari uses another account only when automatic switching is on and that account's own usage allows work")
}

fn resume(id: &str, no_pick: bool, account: Option<&str>) -> anyhow::Result<()> {
    use crate::handoff_pick::Pick;
    let r = load(&dir(), id)?;
    let cwd = PathBuf::from(&r.cwd);
    if !cwd.is_dir() {
        bail!("the handoff's folder {} no longer exists", r.cwd);
    }
    if let Some(t) = r.task {
        println!("This handoff comes from builder task #{t}.");
    }
    let token = match account {
        Some(a) => {
            let founder = caller().is_none();
            may_use_account(founder, a, &|| crate::jazari::usable_other_account().map(|u| u.id))?;
            let accounts = crate::jazari::accounts::claude_tokens(&crate::jazari::accounts::settings());
            let (name, token) = account_token(a, &accounts, &crate::jazari::secrets::get)?;
            println!("This session runs on the Claude account {name}.");
            Some(token)
        }
        None => None,
    };
    let lib = crate::rules::pickable();
    // The old session's set, plus the project's set (the global defaults when it has none).
    let data = crate::data_dir();
    let (project, _, base) = crate::project::set_for(&data, &cwd, &crate::project::git_common_dir, &lib, &crate::settings::rules());
    let from_project = base.from == crate::project::Source::Project;
    let mut pick = Pick::base(&lib, r.inherited.as_deref(), &base.keys, from_project);
    if pick_on() && !no_pick {
        println!("Choosing prompts and skills for this session…");
        let project = project.name.clone();
        let log = crate::handoff_pick::add_extras(&mut pick, &r.prompt, &project, &lib, &crate::handoff_pick::claude_runner(&data));
        let a = crate::act::Action::new(crate::act::Kind::Launch, format!("handoff {}", r.id)).detail(log).on_its_own(true);
        crate::act::record(&a, "done", "");
    }
    let chosen = crate::rules::known(&lib, &pick.key_list());
    let file = if chosen.is_empty() {
        None
    } else {
        for report in crate::skills::provide(&chosen).unwrap_or_default() {
            println!("{}", report.message());
        }
        Some(crate::rules::ensure(&chosen, crate::rules::Mode::Session)?)
    };
    let first = pick.first_line();
    println!("{first}");
    let session_id = crate::handoff_pick::new_session_id();
    log_launch_set(&session_id, &pick.log_entries());
    let prompt = format!("Begin your first reply with this line, unchanged:\n{first}\n\n{}", r.prompt);

    let mut args: Vec<std::ffi::OsString> = vec!["--session-id".into(), session_id.into()];
    if let Some(f) = &file {
        args.extend(["--append-system-prompt-file".into(), f.as_os_str().to_owned()]);
    }
    args.push(prompt.into());
    let mut cmd = std::process::Command::new(claude());
    cmd.args(&args).current_dir(&cwd);
    if let Some(t) = &token {
        cmd.env("CLAUDE_CODE_OAUTH_TOKEN", t);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        bail!("couldn't start claude: {e}");
    }
    #[cfg(not(unix))]
    {
        let status = match cmd.status() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut cmd = std::process::Command::new("claude.cmd");
                if let Some(t) = &token {
                    cmd.env("CLAUDE_CODE_OAUTH_TOKEN", t);
                }
                cmd.args(&args).current_dir(&cwd).status()
            }
            other => other,
        }
        .context("couldn't start claude")?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// Logs the set a session starts with, under the id it is started with, so the dashboard shows it
/// from the session's first second.
/// `set` holds each key, where it came from and why it was added (empty unless added).
pub(crate) fn log_launch_set(session: &str, set: &[(String, String, String)]) {
    let set: Vec<serde_json::Value> = set.iter().map(|(k, from, why)| serde_json::json!({ "key": k, "from": from, "why": why })).collect();
    let ev = serde_json::json!({ "ts": crate::now(), "session_id": session, "hook_event_name": LAUNCH_SET_EVENT, "launch_set": set });
    if let Ok(mut line) = serde_json::to_vec(&ev) {
        line.push(b'\n');
        let _ = crate::hook::append(&crate::claude_data_dir(), &line);
    }
}

/// Ends the old session once it has finished its tool call: the tmux pane when it runs in tmux and
/// the pane holds its Claude Code process, otherwise that process. The process and its start are
/// read from jazari's own records now, not from arguments.
fn close(session: &str, tmux_pane: Option<&str>) -> anyhow::Result<()> {
    let sessions = crate::live::load_sessions(false);
    let s = sessions.get(session).ok_or_else(|| anyhow::anyhow!("the session has already ended"))?;
    let pid = s.pid.ok_or_else(|| anyhow::anyhow!("its process isn't known"))?;
    if let Some(pane) = tmux_pane.filter(|p| valid_pane(p))
        && pane_holds(pane, pid)
    {
        let ok = std::process::Command::new("tmux")
            .args(["kill-pane", "-t", pane])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return Ok(());
        }
    }
    anyhow::ensure!(crate::watch::end_session(pid, s.run_started.max(s.started)), "its Claude Code process has changed or ended");
    Ok(())
}

/// A tmux pane id, such as `%12`.
fn valid_pane(p: &str) -> bool {
    p.strip_prefix('%').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether the pane's shell is `pid` or one of its ancestors.
fn pane_holds(pane: &str, pid: u32) -> bool {
    let Ok(out) = std::process::Command::new("tmux").args(["display-message", "-p", "-t", pane, "#{pane_pid}"]).stderr(std::process::Stdio::null()).output() else { return false };
    let Some(shell) = String::from_utf8_lossy(&out.stdout).trim().parse::<u32>().ok() else { return false };
    let mut sys = sysinfo::System::new();
    let mut at = sysinfo::Pid::from_u32(pid);
    for _ in 0..12 {
        if at.as_u32() == shell {
            return true;
        }
        sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&[at]), true, sysinfo::ProcessRefreshKind::nothing());
        match sys.process(at).and_then(|p| p.parent()) {
            Some(parent) => at = parent,
            None => return false,
        }
    }
    false
}

/// The note the context hook adds once a session passes the warning threshold.
pub fn context_note(pct: f64, exe: &str, close: bool, block: Option<u32>) -> String {
    let jazari = terminal::sh_quote(exe);
    let after = if close {
        "jazari opens a new terminal running a fresh session from it and ends this session a few seconds later, so stop once the command reports success."
    } else {
        "jazari opens a new terminal running a fresh session from it. Then tell the user the new session is running and stop working in this one."
    };
    let blocks = match block {
        Some(b) => format!(
            " At {b}% jazari refuses every tool call except reading, searching and the handoff, so hand off \
             before that. If the user asked you to keep going here, mention the handoff option once and continue."
        ),
        None => " If the user asked you to keep going here, mention the handoff option once and continue.".into(),
    };
    format!(
        "[jazari] This session's context is {pct:.0}% full; Claude Code auto-compacts at 100%. \
         Finish or pause the step you are on, then hand off: write a handoff prompt a fresh session \
         can start from with no other context (the goal; what is done; what is left, with the next \
         step first; decisions and why; files changed; dead ends; how to check the work) and run \
         `{jazari} handoff --open <<'EOF'` with the prompt, ending with `EOF`. {after}{blocks}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_founder_names_any_account_and_a_session_only_the_one_jazari_picks() {
        let picks = |id: Option<&'static str>| move || id.map(String::from);
        assert!(may_use_account(true, "work", &picks(None)).is_ok(), "the founder's terminal");
        assert!(may_use_account(false, "work", &picks(Some("work"))).is_ok(), "auto-switch on and the account's usage allows work");
        let e = may_use_account(false, "work", &picks(None)).unwrap_err().to_string();
        assert!(e.contains("only your own terminal"), "auto-switch off, or the account's usage stops work: {e}");
        assert!(may_use_account(false, "work", &picks(Some("home"))).is_err(), "jazari would pick another account");
    }

    #[test]
    fn a_session_starts_only_on_a_saved_account_with_use_on_and_a_stored_token() {
        let token = |id: &str, use_it: bool| crate::jazari::accounts::ClaudeToken { id: id.into(), name: format!("{id} name"), added: 0.0, use_it, plan: None, mine: false, extra: Default::default() };
        let tokens = [token("work", true), token("off", false), token("empty", true)];
        let keychain = |service: &str| (service == crate::jazari::secrets::claude_token_service("work")).then(|| "sk-test".to_string());
        assert_eq!(account_token("work", &tokens, &keychain).unwrap(), ("work name".to_string(), "sk-test".to_string()));
        assert!(account_token("off", &tokens, &keychain).is_err(), "use off");
        assert!(account_token("empty", &tokens, &keychain).unwrap_err().to_string().contains("not stored"));
        assert!(account_token("none", &tokens, &keychain).is_err());
    }

    #[test]
    fn only_a_plain_tmux_pane_id_is_closed() {
        assert!(valid_pane("%12") && valid_pane("%0"));
        for p in ["%", "12", "%1;kill-server", "-t %1", "%1 "] {
            assert!(!valid_pane(p), "{p}");
        }
    }
    use chrono::TimeZone;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jazari-handoff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn ids_sort_by_time_and_name_the_session() {
        let at = chrono::Local.with_ymd_and_hms(2026, 11, 23, 9, 5, 7).unwrap();
        assert_eq!(new_id(at, Some("ab12cd34-ffff")), "20261123-090507-ab12cd34");
        assert_eq!(new_id(at, Some("../x")), "20261123-090507-x", "only safe characters reach the file name");
        assert_eq!(new_id(at, None), "20261123-090507");
    }

    #[test]
    fn saves_loads_and_lists_newest_first() {
        let d = temp("store");
        let rec = |id: &str, created| Record { id: id.into(), created, cwd: "/w".into(), from_session: None, task: None, prompt: "Goal: x".into(), inherited: None };
        save(&d, &rec("a", 1.0)).unwrap();
        save(&d, &rec("b", 2.0)).unwrap();
        std::fs::write(d.join("junk.json"), "not json").unwrap();
        assert_eq!(load(&d, "a").unwrap(), rec("a", 1.0));
        assert!(load(&d, "../a").is_err(), "an id can't leave the folder");
        assert!(load(&d, "zzz").unwrap_err().to_string().contains("resume --list"));
        assert_eq!(all(&d).iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn note_tells_the_session_how_to_hand_off() {
        let keep = context_note(82.4, "/opt/my tools/jazari", false, None);
        assert!(keep.starts_with("[jazari] This session's context is 82% full"), "{keep}");
        assert!(keep.contains("`'/opt/my tools/jazari' handoff --open <<'EOF'`"), "{keep}");
        assert!(keep.contains("stop working in this one"), "{keep}");
        assert!(context_note(90.0, "jazari", true, None).contains("ends this session"));
        assert!(context_note(80.0, "jazari", true, Some(90)).contains("At 90% jazari refuses every tool call"));
    }

    fn rec(id: &str, created: f64, cwd: &str) -> Record {
        Record { id: id.into(), created, cwd: cwd.into(), from_session: Some("abcd1234".into()), task: None, prompt: format!("Goal: {id}"), inherited: None }
    }

    #[test]
    fn a_handoff_keeps_where_it_came_from_and_old_ones_still_load() {
        let d = temp("origin");
        let from_task = Record { task: Some(7), ..rec("t", 1.0, "/w") };
        save(&d, &from_task).unwrap();
        assert_eq!(load(&d, "t").unwrap(), from_task, "the session, folder and task come back");
        let old = r#"{"id":"o","created":1.0,"cwd":"/w","from_session":null,"prompt":"Goal: x"}"#;
        std::fs::write(d.join("o.json"), old).unwrap();
        assert_eq!(load(&d, "o").unwrap().task, None, "a handoff saved before tasks were recorded");
        std::fs::remove_dir_all(d).ok();
    }

    fn known(ids: &[(&str, u32)]) -> std::collections::HashMap<String, crate::model::Session> {
        ids.iter()
            .map(|(id, pid)| {
                let mut s = crate::model::Session::new(id, 0.0);
                s.pid = Some(*pid);
                s.cwd = "/w".into();
                (id.to_string(), s)
            })
            .collect()
    }

    #[test]
    fn the_session_comes_from_the_process_tree_and_a_forged_variable_stops_the_command() {
        let sessions = known(&[("aaaa1111-0000", 100), ("bbbb2222-0000", 200)]);
        let id = |r: anyhow::Result<Option<&crate::model::Session>>| r.map(|s| s.map(|s| s.id.clone()));
        // The verified caller wins, and the variable that agrees with it changes nothing.
        assert_eq!(id(session_of(None, Some(Some("aaaa1111-0000")), Some("aaaa1111-0000"), &sessions, &[])).unwrap().as_deref(), Some("aaaa1111-0000"));
        assert_eq!(id(session_of(None, Some(Some("aaaa1111-0000")), None, &sessions, &[])).unwrap().as_deref(), Some("aaaa1111-0000"));
        // The variable names the other session: one plain error, nothing is saved.
        let e = id(session_of(None, Some(Some("aaaa1111-0000")), Some("bbbb2222-0000"), &sessions, &[])).unwrap_err().to_string();
        assert!(e.contains("CLAUDE_CODE_SESSION_ID names another session") && e.contains("no handoff was saved"), "{e}");
        // The process tree alone (no session file) is just as good, and checks the variable too.
        assert_eq!(id(session_of(None, None, None, &sessions, &[999, 200])).unwrap().as_deref(), Some("bbbb2222-0000"));
        assert!(session_of(None, None, Some("aaaa1111-0000"), &sessions, &[200]).is_err());
        // Without a caller above this process, the variable alone names nothing.
        assert!(session_of(None, None, Some("aaaa1111-0000"), &sessions, &[]).unwrap().is_none());
        // --session names a session on purpose, and an unknown one is an error.
        assert_eq!(id(session_of(Some("bbbb"), None, None, &sessions, &[])).unwrap().as_deref(), Some("bbbb2222-0000"));
        assert!(session_of(Some("zzzz"), None, None, &sessions, &[]).is_err());
    }

    #[test]
    fn a_session_names_only_itself_with_session() {
        let sessions = known(&[("aaaa1111-0000", 100), ("bbbb2222-0000", 200)]);
        let a = Some(Some("aaaa1111-0000"));
        let id = |r: anyhow::Result<Option<&crate::model::Session>>| r.map(|s| s.map(|s| s.id.clone()));
        assert_eq!(id(session_of(Some("aaaa"), a, None, &sessions, &[])).unwrap().as_deref(), Some("aaaa1111-0000"), "a session hands off itself");
        let e = session_of(Some("bbbb"), a, None, &sessions, &[]).unwrap_err().to_string();
        assert!(e.contains("only itself") && e.contains("nothing was done"), "a session can't save a handoff in another session's name: {e}");
        // A Claude run with no session id of its own: the process tree names the session, or none.
        assert!(session_of(Some("bbbb"), Some(None), None, &sessions, &[100]).is_err());
        assert!(session_of(Some("aaaa"), Some(None), None, &sessions, &[100]).is_ok());
        assert!(session_of(Some("aaaa"), Some(None), None, &sessions, &[]).is_err());
        // The founder's terminal names any session.
        assert_eq!(id(session_of(Some("bbbb"), None, None, &sessions, &[])).unwrap().as_deref(), Some("bbbb2222-0000"));
        // `handoff close --session` keeps the same rule.
        assert!(may_name(Some(Some("aaaa1111-0000")), "bbbb2222-0000").is_err());
        assert!(may_name(Some(None), "bbbb2222-0000").is_err());
        assert!(may_name(Some(Some("aaaa1111-0000")), "aaaa1111-0000").is_ok());
        assert!(may_name(None, "bbbb2222-0000").is_ok());
    }

    #[test]
    fn the_task_comes_from_the_flag_or_the_variable() {
        assert_eq!(task_of(Some(4), Some("9")), Some(4));
        assert_eq!(task_of(None, Some("#9")), Some(9));
        assert_eq!(task_of(None, Some("soon")), None);
        assert_eq!(task_of(None, None), None);
    }

    fn no_answer(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn resume_with_an_id_starts_that_handoff_and_asks_nothing() {
        let id = choose(Some("x-1"), vec![rec("a", 2.0, "/w"), rec("b", 1.0, "/w")], Path::new("/w"), false, &mut no_answer).unwrap();
        assert_eq!(id, "x-1");
    }

    #[test]
    fn resume_without_an_id_takes_the_only_handoff_of_the_folder() {
        let records = vec![rec("new", 3.0, "/other"), rec("mine", 2.0, "/w"), rec("old", 1.0, "/other")];
        assert_eq!(choose(None, records, Path::new("/w"), false, &mut no_answer).unwrap(), "mine");
    }

    #[test]
    fn resume_without_an_id_shows_a_short_list_and_the_newest_is_the_default() {
        let records: Vec<Record> = (0..8).map(|i| rec(&format!("h{i}"), 100.0 - i as f64, "/w")).collect();
        let mut shown = String::new();
        let id = choose(None, records.clone(), Path::new("/w"), false, &mut |t| {
            shown = t.to_string();
            Some("\n".into())
        })
        .unwrap();
        assert_eq!(id, "h0", "Enter picks the newest");
        assert_eq!(shown.lines().filter(|l| l.starts_with(char::is_numeric)).count(), PICK_LIST, "{shown}");
        assert!(shown.contains("1. ") && shown.contains("Goal: h0") && !shown.contains("Goal: h5"), "{shown}");
        assert_eq!(choose(None, records.clone(), Path::new("/w"), false, &mut |_| Some("3".into())).unwrap(), "h2");
        for bad in ["0", "6", "x"] {
            assert!(choose(None, records.clone(), Path::new("/w"), false, &mut |_| Some(bad.into())).is_err(), "{bad}");
        }
    }

    #[test]
    fn resume_without_an_id_and_without_a_terminal_names_the_choices() {
        let records = vec![rec("b", 2.0, "/w"), rec("a", 1.0, "/w")];
        let e = choose(None, records, Path::new("/w"), false, &mut no_answer).unwrap_err().to_string();
        assert!(e.contains("pass an id") && e.contains("  b  Goal: b") && e.contains("  a  Goal: a"), "{e}");
    }

    #[test]
    fn the_newest_handoff_of_a_folder_wins_over_a_newer_one_elsewhere() {
        let records = vec![rec("elsewhere", 9.0, "/other"), rec("here-new", 5.0, "/w"), rec("here-old", 4.0, "/w")];
        let found = candidates(records.clone(), Path::new("/w"), false);
        assert_eq!(found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["here-new", "here-old"], "kept in newest-first order");
        let all = candidates(records.clone(), Path::new("/w"), true);
        assert_eq!(all.len(), 3);
        assert_eq!(choose(None, records, Path::new("/w"), false, &mut |_| Some(String::new())).unwrap(), "here-new");
    }

    #[test]
    fn no_handoff_for_the_folder_says_so_and_how_to_look_further() {
        let e = choose(None, vec![rec("a", 1.0, "/other")], Path::new("/w"), false, &mut no_answer).unwrap_err().to_string();
        assert!(e.contains("no handoff for this folder") && e.contains("--all"), "{e}");
        assert!(choose(None, vec![rec("a", 1.0, "/other")], Path::new("/w"), true, &mut no_answer).is_ok());
        let e = choose(None, Vec::new(), Path::new("/w"), true, &mut no_answer).unwrap_err().to_string();
        assert!(e.contains("no handoffs yet") && e.contains("jazari handoff"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_reached_through_a_link_is_the_same_folder() {
        let d = temp("link");
        let real = d.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = d.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(same_folder(&real, &link));
        assert!(same_folder(&link.join("../link"), &real), "`..` is resolved");
        assert!(!same_folder(&real, &d.join("missing")));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn the_new_commands_save_and_resume_and_the_old_name_still_works() {
        use clap::Parser;
        #[derive(Parser)]
        struct Save {
            #[command(flatten)]
            a: SaveArgs,
        }
        #[derive(Parser)]
        struct Resume {
            #[command(flatten)]
            a: ResumeArgs,
        }
        let save = Save::try_parse_from(["handoff", "--task", "12", "--file", "n.md"]).unwrap().a;
        assert_eq!(save.task, Some(12));
        assert!(!save.open, "a plain `jazari handoff` only saves");
        assert!(Save::try_parse_from(["handoff", "--close"]).is_err(), "--close needs --open");
        assert!(Save::try_parse_from(["handoff", "--open", "--close", "--keep"]).is_err());
        assert!(Save::try_parse_from(["handoff", "close", "--session", "s1"]).is_ok());
        let r = Resume::try_parse_from(["resume"]).unwrap().a;
        assert!(r.id.is_none() && !r.all && !r.list);
        let r = Resume::try_parse_from(["resume", "20261123-090507-ab12cd34", "--no-pick", "--account", "work"]).unwrap().a;
        assert_eq!((r.id.as_deref(), r.no_pick, r.account.as_deref()), (Some("20261123-090507-ab12cd34"), true, Some("work")));
        // The old command keeps its subcommands and its default of opening a terminal.
        #[derive(Parser)]
        struct Old {
            #[command(flatten)]
            a: HandoffArgs,
        }
        assert!(!Old::try_parse_from(["handoff"]).unwrap().a.no_launch);
        assert!(Old::try_parse_from(["handoff", "--no-launch"]).unwrap().a.no_launch);
        assert!(matches!(Old::try_parse_from(["handoff", "resume", "x", "--no-pick"]).unwrap().a.cmd, Some(HandoffCmd::Resume { no_pick: true, .. })));
        assert!(matches!(Old::try_parse_from(["handoff", "list"]).unwrap().a.cmd, Some(HandoffCmd::List)));
    }

    #[test]
    fn on_off_values() {
        assert!(parse_on_off("ON").unwrap());
        assert!(!parse_on_off("off").unwrap());
        assert!(parse_on_off("maybe").is_err());
    }
}
