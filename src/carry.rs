//! `jazari watch carry`: a copy of a session's transcript without its thinking, so the
//! conversation continues cleanly after `/login` switched Claude Code to another account.
//!
//! Thinking blocks are bound to the account (organization) that wrote them. After a switch,
//! Claude Code shows the warning [`WARNING`] and the API drops the old blocks on every request.
//! The copy has a new session id, sits beside the original in the same project folder, and
//! has every `thinking` and `redacted_thinking` block removed. So `claude --resume <new id>`
//! sends a history that holds only the new account's thinking. The original is never changed.
//!
//! Each copy is recorded in jazari's data folder. The background watcher removes a recorded
//! copy 7 days after it was made, but only when no live session uses it ([`prune_in`]). It
//! also tells the user when a live session shows the warning ([`Watch`]).

use anyhow::Context;
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The first line of the warning that Claude Code writes into the transcript after an account
/// switch, as a `system` entry with the subtype `informational`.
pub const WARNING: &str = "Claude can't use thinking from another organization";
/// A recorded copy is removed this long after it was made.
const KEEP_SECS: f64 = 7.0 * 86400.0;
/// A copy whose file changed in this time may belong to a session that still runs.
const QUIET_SECS: f64 = 3600.0;
/// The list of copies, in Claude Code's part of jazari's data folder.
const RECORD: &str = "carried.jsonl";
/// The sessions that already got the note, one id per line.
const NOTED: &str = "carry-noted.txt";
/// How much of a transcript's end is read to find the warning.
const TAIL_BYTES: u64 = 4 << 20;
/// How often the watcher looks for the warning, and how often it removes old copies.
const SCAN_SECS: f64 = 60.0;
const PRUNE_SECS: f64 = 3600.0;

/// Entries that the copy leaves out. `session-owner` names the old account. The `api-request`
/// entries hold request bodies with the old thinking, and `cost-state` holds the cost of the old session.
const DROP_TYPES: [&str; 6] = ["session-owner", "api-request", "api-request-blob", "api-request-shape", "api-request-route", "cost-state"];
/// Fields that hold the `uuid` of another entry.
const LINK_KEYS: [&str; 6] = ["parentUuid", "logicalParentUuid", "leafUuid", "sourceToolAssistantUUID", "messageId", "snapshotMessageId"];

#[derive(Args)]
pub struct CarryArgs {
    /// Session id or the start of it (`jazari watch status --all` lists them).
    session: String,
    /// Make the copy and print the command that resumes it, without opening a terminal.
    #[arg(long)]
    no_launch: bool,
}

/// What the copy left out.
#[derive(Debug, Default, PartialEq)]
pub struct Counts {
    /// Thinking and redacted thinking blocks.
    pub thinking: usize,
    /// Whole entries: lines that aren't JSON, the warning, failed replies at the end, the
    /// entries in [`DROP_TYPES`], and entries that held only thinking.
    pub entries: usize,
}

/// One copy that jazari made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The copy's session id.
    pub id: String,
    /// The session it was copied from.
    pub from: String,
    pub path: PathBuf,
    /// Unix seconds.
    pub created: f64,
}

/// A copy that was just made.
pub struct Copied {
    pub id: String,
    pub path: PathBuf,
    /// Where to start `claude --resume`, so that Claude Code finds the copy in its project folder.
    pub cwd: Option<PathBuf>,
    pub counts: Counts,
}

fn is_warning(e: &Value) -> bool {
    e["type"] == "system" && e["content"].as_str().is_some_and(|c| c.starts_with(WARNING))
}

fn is_api_error(e: &Value) -> bool {
    e["type"] == "assistant" && e["isApiErrorMessage"] == true
}

/// A reply from the model of the main conversation that didn't fail.
fn is_reply(e: &Value) -> bool {
    e["type"] == "assistant" && !is_api_error(e) && e["isSidechain"] != true
}

/// Sets every number in `v` to 0 and keeps its shape.
fn zero(v: &mut Value) {
    match v {
        Value::Number(_) => *v = json!(0),
        Value::Array(items) => items.iter_mut().for_each(zero),
        Value::Object(map) => map.values_mut().for_each(zero),
        _ => {}
    }
}

/// The transcript `text` as the copy's text, under the session id `new_id`.
///
/// - Every `thinking` and `redacted_thinking` block goes. An assistant entry that held only
///   thinking goes too.
/// - The warning goes, and so do failed replies at the end of the conversation.
/// - Each kept entry gets a new `uuid` from `new_uuid`. A link to a removed entry moves to
///   that entry's parent, so the chain of `parentUuid` stays whole.
/// - The `usage` of copied replies becomes 0, because the usage history counts tokens per
///   transcript file and would count the old replies a second time.
///
/// The API accepts a history without any thinking blocks, also when its last assistant turn
/// waits for a tool result: removing every block keeps the rest of the history valid.
pub fn strip(text: &str, new_id: &str, new_uuid: &mut dyn FnMut() -> String) -> (String, Counts) {
    let mut counts = Counts::default();
    let mut entries: Vec<(Value, bool)> = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(mut e) = serde_json::from_str::<Value>(line) else {
            counts.entries += 1;
            continue;
        };
        let ty = e["type"].as_str().unwrap_or_default().to_string();
        let mut keep = !DROP_TYPES.contains(&ty.as_str()) && !is_warning(&e);
        if let Some(blocks) = e.pointer_mut("/message/content").and_then(Value::as_array_mut) {
            let before = blocks.len();
            blocks.retain(|b| !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")));
            counts.thinking += before - blocks.len();
            if ty == "assistant" && before > 0 && blocks.is_empty() {
                keep = false;
            }
        }
        entries.push((e, keep));
    }
    // Failed replies after the last message that went through: resuming starts after them.
    for (e, keep) in entries.iter_mut().rev().filter(|(_, keep)| *keep) {
        if is_api_error(e) {
            *keep = false;
        } else if matches!(e["type"].as_str(), Some("user" | "assistant")) {
            break;
        }
    }
    let gone: HashMap<String, Value> = entries
        .iter()
        .filter(|(_, keep)| !keep)
        .filter_map(|(e, _)| Some((e["uuid"].as_str()?.to_string(), e["parentUuid"].clone())))
        .collect();
    let mut ids: HashMap<String, String> = HashMap::new();
    for (e, _) in entries.iter().filter(|(_, keep)| *keep) {
        if let Some(u) = e["uuid"].as_str() {
            ids.entry(u.to_string()).or_insert_with(&mut *new_uuid);
        }
    }
    // A removed entry's place goes to its nearest kept ancestor; the hop limit stops a loop.
    let link = |v: &Value| -> Value {
        let mut v = v.clone();
        for _ in 0..=gone.len() {
            match v.as_str().and_then(|u| gone.get(u)) {
                Some(parent) => v = parent.clone(),
                None => break,
            }
        }
        match v.as_str().and_then(|u| ids.get(u)) {
            Some(new) => json!(new),
            None => v,
        }
    };
    let mut out = String::new();
    for (mut e, keep) in entries {
        if !keep {
            counts.entries += 1;
            continue;
        }
        let Some(obj) = e.as_object_mut() else { continue };
        for key in ["sessionId", "session_id"] {
            if obj.contains_key(key) {
                obj.insert(key.into(), json!(new_id));
            }
        }
        if let Some(new) = obj.get("uuid").and_then(Value::as_str).and_then(|u| ids.get(u)) {
            obj.insert("uuid".into(), json!(new));
        }
        for key in LINK_KEYS {
            if let Some(v) = obj.get(key).map(link) {
                obj.insert(key.into(), v);
            }
        }
        if let Some(snap) = obj.get_mut("snapshot").and_then(Value::as_object_mut)
            && let Some(v) = snap.get("messageId").map(link)
        {
            snap.insert("messageId".into(), v);
        }
        if obj.get("type").and_then(Value::as_str) == Some("assistant")
            && let Some(usage) = obj.get_mut("message").and_then(|m| m.get_mut("usage"))
        {
            zero(usage);
        }
        if let Ok(line) = serde_json::to_string(&e) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    (out, counts)
}

/// The name of the project folder that Claude Code keeps a folder's sessions in: every character
/// other than a letter or a digit becomes `-`.
fn project_dir_name(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The folder to resume the copy in: the first `cwd` of the transcript that belongs to its
/// project folder `dir_name`, or else the first `cwd`.
fn launch_cwd(text: &str, dir_name: &str) -> Option<PathBuf> {
    let cwds: Vec<String> = text
        .lines()
        .filter(|l| l.contains("\"cwd\""))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok()?["cwd"].as_str().map(str::to_string))
        .collect();
    cwds.iter().find(|c| project_dir_name(c) == dir_name).or(cwds.first()).map(PathBuf::from)
}

/// The main transcript under `projects` whose session id starts with `query`.
fn find_transcript(projects: &Path, query: &str) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(!query.is_empty() && !query.contains(['/', '\\', '.']), "give a session id or the start of one");
    let mut found = Vec::new();
    for dir in std::fs::read_dir(projects).with_context(|| format!("reading {}", projects.display()))?.flatten() {
        for file in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let path = file.path();
            let name = file.file_name().to_string_lossy().into_owned();
            if name.starts_with(query) && name.ends_with(".jsonl") && path.is_file() {
                found.push(path);
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => anyhow::bail!("no Claude Code session starts with {query:?}"),
        n => anyhow::bail!("{n} sessions start with {query:?}; give more of the id"),
    }
}

fn session_id(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Copies the transcript at `path` under a new session id and records the copy in `data`. The
/// record is written before the file, so that no copy exists that cleanup doesn't know of.
pub fn carry(path: &Path, data: &Path, now: f64) -> anyhow::Result<Copied> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let dir = path.parent().context("the transcript has no folder")?;
    let id = crate::handoff_pick::new_session_id();
    let (copy, counts) = strip(&text, &id, &mut crate::handoff_pick::new_session_id);
    anyhow::ensure!(!copy.is_empty(), "{} holds no conversation to copy", path.display());
    let dest = dir.join(format!("{id}.jsonl"));
    record(data, &Record { id: id.clone(), from: session_id(path), path: dest.clone(), created: now })?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&dest).with_context(|| format!("creating {}", dest.display()))?;
    file.write_all(copy.as_bytes()).with_context(|| format!("writing {}", dest.display()))?;
    let cwd = launch_cwd(&text, &dir.file_name().unwrap_or_default().to_string_lossy());
    Ok(Copied { id, path: dest, cwd, counts })
}

fn record(data: &Path, r: &Record) -> anyhow::Result<()> {
    std::fs::create_dir_all(data)?;
    let mut line = serde_json::to_vec(r)?;
    line.push(b'\n');
    std::fs::OpenOptions::new().create(true).append(true).open(data.join(RECORD))?.write_all(&line)?;
    Ok(())
}

fn records(data: &Path) -> Vec<Record> {
    std::fs::read_to_string(data.join(RECORD)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Whether the record names a file that jazari may remove: `<id>.jsonl` with a session id for a
/// name, in a project folder under `projects`.
fn safe_target(r: &Record, projects: &Path) -> bool {
    let id_ok = r.id.len() == 36 && r.id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    id_ok && r.path.file_name().is_some_and(|n| n.to_string_lossy() == format!("{}.jsonl", r.id)) && r.path.parent().and_then(Path::parent) == Some(projects)
}

/// Whether a copy is due for removal: made at least [`KEEP_SECS`] ago, its session isn't
/// live, and its file hasn't changed for [`QUIET_SECS`].
fn due(r: &Record, now: f64, modified: f64, live: &HashSet<String>) -> bool {
    now - r.created >= KEEP_SECS && !live.contains(&r.id) && now - modified >= QUIET_SECS
}

fn modified(path: &Path) -> Option<f64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64())
}

/// Removes the recorded copies that are due, and drops records whose file is gone or that
/// name a file outside `projects`. Only files on the record are ever removed. Returns how many
/// files went.
pub fn prune_in(data: &Path, projects: &Path, now: f64, live: &HashSet<String>) -> usize {
    let all = records(data);
    if all.is_empty() {
        return 0;
    }
    let mut removed = 0;
    let mut kept = Vec::new();
    for r in all {
        if !safe_target(&r, projects) {
            continue;
        }
        let Some(changed) = modified(&r.path) else { continue };
        if due(&r, now, changed, live) && std::fs::remove_file(&r.path).is_ok() {
            removed += 1;
            continue;
        }
        kept.push(r);
    }
    let text: String = kept.iter().filter_map(|r| serde_json::to_string(r).ok()).map(|l| l + "\n").collect();
    let tmp = data.join(format!("{RECORD}.tmp"));
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, data.join(RECORD));
    }
    removed
}

/// Whether the end of the transcript `text` shows the warning with no reply since: the newest
/// informational system entry is the warning, and no reply of the main conversation came after it.
fn ends_with_warning(text: &str) -> bool {
    for line in text.lines().rev() {
        if !line.contains("\"assistant\"") && !line.contains("\"informational\"") {
            continue;
        }
        let Ok(e) = serde_json::from_str::<Value>(line) else { continue };
        if e["isSidechain"] == true {
            continue;
        }
        if is_reply(&e) {
            return false;
        }
        if e["type"] == "system" && e["subtype"] == "informational" {
            return is_warning(&e);
        }
    }
    false
}

/// [`ends_with_warning`] on the last [`TAIL_BYTES`] of the transcript at `path`.
pub fn dropped_thinking(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);
    // A read that starts inside the file starts inside a line.
    let text = if start > 0 { text.split_once('\n').map_or("", |(_, rest)| rest) } else { &text };
    ends_with_warning(text)
}

fn note_text(session: &str) -> String {
    let short = &session[..session.len().min(8)];
    format!("Claude dropped this session's thinking from the other Claude account. To go on from a clean copy without that thinking, run: jazari watch carry {short}")
}

/// The note for `jazari watch status`, when the session's transcript ends with the warning.
pub fn note(s: &crate::model::Session) -> Option<String> {
    s.transcript_path.as_deref().filter(|p| dropped_thinking(p)).map(|_| note_text(&s.id))
}

/// The watcher's part: it posts the note on each live session that shows the warning, one time
/// per session, and removes old copies.
#[derive(Default)]
pub struct Watch {
    state: Option<WatchState>,
    last_scan: f64,
    last_prune: f64,
}

struct WatchState {
    sessions: HashMap<String, crate::model::Session>,
    tail: crate::jsonl::JsonlTail,
    sys: sysinfo::System,
    noted: HashSet<String>,
    /// Each transcript's size at the last read, so an unchanged file isn't read again.
    sizes: HashMap<String, u64>,
}

impl WatchState {
    fn new() -> Self {
        let dir = crate::claude_data_dir();
        let mut sessions = HashMap::new();
        for ev in crate::jsonl::JsonlTail::new(dir.join("events.1.jsonl")).read_new() {
            crate::events::apply(&mut sessions, &ev);
        }
        let noted = std::fs::read_to_string(dir.join(NOTED)).unwrap_or_default().lines().map(str::to_string).collect();
        WatchState { sessions, tail: crate::jsonl::JsonlTail::new(dir.join("events.jsonl")), sys: sysinfo::System::new(), noted, sizes: HashMap::new() }
    }
}

impl Watch {
    /// One check. It never panics and returns quickly when nothing is due, so the disk
    /// watcher that calls it keeps its pace.
    pub fn tick(&mut self, now: f64) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.step(now)));
    }

    fn step(&mut self, now: f64) {
        if now - self.last_scan < SCAN_SECS {
            return;
        }
        self.last_scan = now;
        let st = self.state.get_or_insert_with(WatchState::new);
        for ev in st.tail.read_new() {
            crate::events::apply(&mut st.sessions, &ev);
        }
        crate::app::mark_exited(&mut st.sessions, &mut st.sys);
        let live: Vec<&crate::model::Session> = st.sessions.values().filter(|s| s.status != crate::model::Status::Ended).collect();
        for s in &live {
            let Some(path) = s.transcript_path.as_deref() else { continue };
            if st.noted.contains(&s.id) {
                continue;
            }
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if st.sizes.insert(s.id.clone(), size) == Some(size) || !dropped_thinking(path) {
                continue;
            }
            post_note(&s.id);
            st.noted.insert(s.id.clone());
        }
        if now - self.last_prune >= PRUNE_SECS {
            self.last_prune = now;
            let ids: HashSet<String> = live.iter().map(|s| s.id.clone()).collect();
            prune_in(&crate::claude_data_dir(), &crate::claude_dir().join("projects"), now, &ids);
        }
    }
}

/// Shows the note on the session in the dashboard, as `jazari watch say` would, and remembers
/// that the session got it.
fn post_note(session: &str) {
    let dir = crate::claude_data_dir();
    let ev = json!({
        "ts": crate::now(),
        "session_id": session,
        "hook_event_name": crate::channel::SAID_EVENT,
        "message": note_text(session),
        "attention": false,
    });
    if let Ok(mut line) = serde_json::to_vec(&ev) {
        line.push(b'\n');
        let _ = crate::hook::append(&dir, &line);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(NOTED)) {
        let _ = writeln!(f, "{session}");
    }
}

/// The shell line that resumes the copy.
fn resume_line(cwd: Option<&Path>, id: &str) -> String {
    let claude = crate::terminal::sh_quote(&crate::handoff::claude().to_string_lossy());
    match cwd {
        Some(dir) => format!("cd {} && {claude} --resume {id}", crate::terminal::sh_quote(&dir.to_string_lossy())),
        None => format!("{claude} --resume {id}"),
    }
}

/// `jazari watch carry <session>`: makes the copy, then opens it in a new terminal, or with
/// `--no-launch` prints the command that resumes it.
pub fn run(a: CarryArgs) -> anyhow::Result<()> {
    let projects = crate::claude_dir().join("projects");
    let path = find_transcript(&projects, &a.session)?;
    let from = session_id(&path);
    let short = &from[..from.len().min(8)];
    let act = crate::act::Action::new(crate::act::Kind::Launch, from.clone()).detail(format!("a copy of {short} without its thinking, to resume on the current Claude account"));
    crate::act::check(&act).map_err(anyhow::Error::msg)?;
    let data = crate::claude_data_dir();
    let now = crate::now();
    let c = match carry(&path, &data, now) {
        Ok(c) => c,
        Err(e) => {
            crate::act::record(&act, "failed", &format!("{e:#}"));
            return Err(e);
        }
    };
    let live: HashSet<String> = crate::live::load_sessions(false).into_keys().collect();
    prune_in(&data, &projects, now, &live);
    println!("Copied session {short} to {} without {} thinking block(s); {} other entries were left out.", c.path.display(), c.counts.thinking, c.counts.entries);
    println!("The original transcript is unchanged. jazari removes the copy 7 days from now, when no session uses it.");
    let line = resume_line(c.cwd.as_deref(), &c.id);
    let Some(cwd) = c.cwd.clone().filter(|d| d.is_dir() && !a.no_launch) else {
        crate::act::record(&act, "done", "copied; the resume command was printed");
        println!("Resume it with:\n  {line}");
        return Ok(());
    };
    let job = crate::terminal::Job { argv: vec![crate::handoff::claude().to_string_lossy().into_owned(), "--resume".into(), c.id.clone()], cwd, title: format!("jazari-carry-{}", &c.id[..8]) };
    let env = crate::terminal::Env::current();
    let platform = crate::terminal::Platform::current();
    let plans = crate::terminal::plans(&env, platform, &job, None, &crate::terminal::warp_dir(platform));
    match crate::terminal::open_now(&plans, &env) {
        Ok(crate::terminal::Opened::In(kind)) => {
            crate::act::record(&act, "done", "");
            println!("Opened the copy in a new {} tab or window.", kind.label());
        }
        Ok(crate::terminal::Opened::TmuxDetached(name)) => {
            crate::act::record(&act, "done", "");
            println!("Started the copy in the tmux session {name}. Open it with: tmux attach -t {name}");
        }
        Err(errors) => {
            crate::act::record(&act, "failed", &errors.join("; "));
            println!("No terminal could be opened ({}). Resume the copy with:\n  {line}", errors.join("; "));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session that thought, ran a tool, then hit the warning and a failed reply after the
    /// account switch.
    fn transcript() -> String {
        [
            json!({"type": "session-owner", "organizationUuid": "org-a", "sessionId": "old"}),
            json!({"type": "file-history-snapshot", "messageId": "u1", "snapshot": {"messageId": "u1"}}),
            json!({"type": "user", "uuid": "u1", "parentUuid": null, "sessionId": "old", "session_id": "old", "cwd": "/p/web",
                   "message": {"role": "user", "content": "fix the build"}}),
            json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "sessionId": "old", "cwd": "/p/web",
                   "message": {"id": "m1", "role": "assistant", "content": [{"type": "thinking", "thinking": "", "signature": "sig"}],
                               "usage": {"input_tokens": 5, "cache_read_input_tokens": 900, "output_tokens": 40}}}),
            json!({"type": "assistant", "uuid": "a2", "parentUuid": "a1", "sessionId": "old",
                   "message": {"id": "m1", "role": "assistant", "content": [{"type": "redacted_thinking", "data": "x"},
                               {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo build"}}],
                               "usage": {"input_tokens": 5, "cache_read_input_tokens": 900, "output_tokens": 40}}}),
            json!({"type": "user", "uuid": "u2", "parentUuid": "a2", "sessionId": "old", "sourceToolAssistantUUID": "a2",
                   "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "ok"}]}}),
            json!({"type": "api-request-blob", "sessionId": "old", "message": {"content": [{"type": "thinking", "thinking": ""}]}}),
            json!({"type": "system", "subtype": "informational", "level": "warning", "uuid": "w1", "parentUuid": "u2", "sessionId": "old",
                   "content": format!("{WARNING}\nClaude's earlier thinking was written while you were signed in to another organization")}),
            json!({"type": "assistant", "uuid": "e1", "parentUuid": "w1", "sessionId": "old", "isApiErrorMessage": true,
                   "message": {"role": "assistant", "content": [{"type": "text", "text": "API Error"}]}}),
            json!({"type": "last-prompt", "leafUuid": "e1", "sessionId": "old"}),
        ]
        .iter()
        .map(|v| v.to_string() + "\n")
        .collect::<String>()
            + "not json\n"
    }

    fn numbered() -> impl FnMut() -> String {
        let mut n = 0;
        move || {
            n += 1;
            format!("new-{n}")
        }
    }

    fn parse(text: &str) -> Vec<Value> {
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn carry_removes_thinking_and_the_failed_end_and_keeps_the_chain() {
        let (copy, counts) = strip(&transcript(), "fresh", &mut numbered());
        assert!(!copy.contains("thinking"), "{copy}");
        assert!(!copy.contains(WARNING) && !copy.contains("API Error") && !copy.contains("org-a"), "{copy}");
        assert_eq!(counts, Counts { thinking: 3, entries: 6 });
        let e = parse(&copy);
        let types: Vec<&str> = e.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["file-history-snapshot", "user", "assistant", "user", "last-prompt"]);
        let (u1, a2, u2) = (&e[1], &e[2], &e[3]);
        assert!(e.iter().all(|e| e.get("sessionId").is_none_or(|s| s == "fresh")));
        assert_eq!(u1["session_id"], "fresh");
        assert_eq!(e[0]["messageId"], u1["uuid"]);
        assert_eq!(e[0]["snapshot"]["messageId"], u1["uuid"]);
        assert_eq!(a2["parentUuid"], u1["uuid"], "the thinking-only entry's child moves to its parent");
        assert_eq!(a2["message"]["content"][0]["type"], "tool_use");
        assert_eq!((u2["parentUuid"].clone(), u2["sourceToolAssistantUUID"].clone()), (a2["uuid"].clone(), a2["uuid"].clone()));
        assert_eq!(e[4]["leafUuid"], u2["uuid"], "the leaf skips the warning and the failed reply");
        assert!(e.iter().filter_map(|e| e["uuid"].as_str()).all(|u| u.starts_with("new-")));
    }

    #[test]
    fn carry_sets_the_usage_of_copied_replies_to_zero() {
        let (copy, _) = strip(&transcript(), "fresh", &mut numbered());
        let reply = parse(&copy).into_iter().find(|e| e["type"] == "assistant").unwrap();
        assert_eq!(reply["message"]["usage"], json!({"input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 0}));
        let mut reader = crate::transcript::TranscriptReader::new({
            let dir = scratch("usage");
            let p = dir.join("fresh.jsonl");
            std::fs::write(&p, &copy).unwrap();
            p
        });
        reader.poll();
        assert_eq!(reader.stats().tokens.total(), 0, "the history isn't counted twice");
    }

    #[test]
    fn carry_keeps_a_failed_reply_that_the_user_answered() {
        let lines = [
            json!({"type": "user", "uuid": "u1", "parentUuid": null, "message": {"content": "go"}}),
            json!({"type": "assistant", "uuid": "e1", "parentUuid": "u1", "isApiErrorMessage": true, "message": {"content": [{"type": "text", "text": "limit"}]}}),
            json!({"type": "user", "uuid": "u2", "parentUuid": "e1", "message": {"content": "continue"}}),
        ]
        .map(|v| v.to_string())
        .join("\n");
        let (copy, counts) = strip(&lines, "fresh", &mut numbered());
        assert_eq!((parse(&copy).len(), counts.entries), (3, 0));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-carry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn carry_writes_a_new_file_beside_the_original_and_records_it() {
        let root = scratch("copy");
        let project = root.join("projects").join("-p-web");
        std::fs::create_dir_all(&project).unwrap();
        let original = project.join("0ld5e55i-0000-4000-8000-000000000000.jsonl");
        std::fs::write(&original, transcript()).unwrap();
        let data = root.join("data");
        let c = carry(&original, &data, 1000.0).unwrap();
        assert_eq!(std::fs::read_to_string(&original).unwrap(), transcript(), "the original is unchanged");
        assert_eq!(c.path, project.join(format!("{}.jsonl", c.id)));
        assert_eq!(c.cwd.as_deref(), Some(Path::new("/p/web")));
        let copy = std::fs::read_to_string(&c.path).unwrap();
        assert!(copy.contains(&c.id) && !copy.contains("thinking"));
        let recs = records(&data);
        assert_eq!(recs, vec![Record { id: c.id.clone(), from: session_id(&original), path: c.path.clone(), created: 1000.0 }]);
        assert!(safe_target(&recs[0], &root.join("projects")));
    }

    #[test]
    fn find_transcript_takes_an_id_or_its_start() {
        let root = scratch("find");
        for (dir, id) in [("-p-web", "abc12345-1"), ("-p-api", "abd99999-2")] {
            std::fs::create_dir_all(root.join(dir).join(id).join("subagents")).unwrap();
            std::fs::write(root.join(dir).join(format!("{id}.jsonl")), "{}").unwrap();
        }
        assert_eq!(find_transcript(&root, "abc").unwrap(), root.join("-p-web").join("abc12345-1.jsonl"));
        assert!(find_transcript(&root, "ab").unwrap_err().to_string().contains("2 sessions"));
        assert!(find_transcript(&root, "zzz").is_err());
        assert!(find_transcript(&root, "../x").is_err());
    }

    #[test]
    fn the_resume_folder_is_the_one_the_project_folder_is_named_after() {
        let text = [json!({"cwd": "/p/web/sub"}), json!({"cwd": "/p/web.app"})].map(|v| v.to_string()).join("\n");
        assert_eq!(launch_cwd(&text, "-p-web-app"), Some(PathBuf::from("/p/web.app")));
        assert_eq!(launch_cwd(&text, "-other"), Some(PathBuf::from("/p/web/sub")));
        assert_eq!(launch_cwd("", "-p"), None);
    }

    #[test]
    fn cleanup_removes_only_recorded_copies_that_are_due() {
        let root = scratch("prune");
        let projects = root.join("projects");
        let project = projects.join("-p-web");
        std::fs::create_dir_all(&project).unwrap();
        let data = root.join("data");
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
        let file = |n: u32| project.join(format!("{}.jsonl", id(n)));
        for n in 1..=4 {
            std::fs::write(file(n), "{}").unwrap();
        }
        let other = project.join("someone-elses.jsonl");
        std::fs::write(&other, "{}").unwrap();
        let now = modified(&file(1)).unwrap() + KEEP_SECS + QUIET_SECS;
        let rec = |n: u32, created: f64| Record { id: id(n), from: "s".into(), path: file(n), created };
        for r in [rec(1, 0.0), rec(2, now - 3600.0), rec(3, 0.0), rec(4, 0.0)] {
            record(&data, &r).unwrap();
        }
        // A record that names a file it doesn't own is dropped, and the file stays.
        record(&data, &Record { id: id(5), from: "s".into(), path: other.clone(), created: 0.0 }).unwrap();
        let live = HashSet::from([id(3)]);
        assert_eq!(prune_in(&data, &projects, now, &live), 2);
        assert!(!file(1).exists() && !file(4).exists());
        assert!(file(2).exists(), "too young");
        assert!(file(3).exists(), "its session is live");
        assert!(other.exists());
        assert_eq!(records(&data).iter().map(|r| r.id.clone()).collect::<Vec<_>>(), [id(2), id(3)]);
    }

    #[test]
    fn a_copy_that_still_changes_is_kept() {
        let r = Record { id: "x".into(), from: "s".into(), path: "x".into(), created: 0.0 };
        let none = HashSet::new();
        assert!(due(&r, KEEP_SECS + QUIET_SECS, KEEP_SECS, &none));
        assert!(!due(&r, KEEP_SECS + 60.0, KEEP_SECS, &none), "written a minute ago");
        assert!(!due(&r, KEEP_SECS - 1.0, 0.0, &none));
    }

    #[test]
    fn carry_note_shows_only_while_no_reply_came_after_the_warning() {
        let text = transcript();
        assert!(ends_with_warning(&text), "the failed reply doesn't count");
        let reply = json!({"type": "assistant", "uuid": "a9", "message": {"content": [{"type": "text", "text": "done"}]}});
        assert!(!ends_with_warning(&format!("{text}{reply}\n")));
        let side = json!({"type": "assistant", "isSidechain": true, "message": {"content": []}});
        assert!(ends_with_warning(&format!("{text}{side}\n")), "a subagent's reply is not the session's");
        let later = json!({"type": "system", "subtype": "informational", "content": "Usage limit reached"});
        assert!(!ends_with_warning(&format!("{text}{later}\n")), "a newer notice replaces it");
        assert!(!ends_with_warning(""));
    }

    #[test]
    fn carry_note_reads_the_end_of_a_large_transcript() {
        let dir = scratch("tail");
        let p = dir.join("s.jsonl");
        let filler = json!({"type": "user", "message": {"content": "x".repeat(1 << 20)}}).to_string();
        let mut text = String::new();
        for _ in 0..5 {
            text += &filler;
            text.push('\n');
        }
        std::fs::write(&p, text + &transcript()).unwrap();
        assert!(dropped_thinking(&p));
        assert!(note_text("abcdef1234").ends_with("jazari watch carry abcdef12"));
    }

    #[test]
    fn the_resume_line_quotes_the_folder() {
        assert!(resume_line(Some(Path::new("/p/my web")), "id1").ends_with("--resume id1"));
        assert!(resume_line(Some(Path::new("/p/my web")), "id1").starts_with("cd '/p/my web' && "));
    }
}
