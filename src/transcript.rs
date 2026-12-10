//! Token usage and skill attribution from Claude Code transcript JSONL files.
//!
//! Per-skill tokens use window attribution: once a skill is invoked (via the Skill tool
//! or a typed `/skill` command), every following assistant turn is charged to it until
//! the next real user prompt or the next skill.
//!
//! The reader also keeps a timeline of what happened: prompts, skills, subagent launches
//! and their reports, questions and answers, and the reply that ended each turn.

use crate::jsonl::JsonlTail;
use crate::model::{Event, EventKind, SkillRun, SkillStat, Teammate, TokenUsage, TranscriptStats, Via};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Built-in slash commands that are not skills.
const BUILTIN_COMMANDS: &[&str] = &[
    "add-dir", "agents", "artifacts", "clear", "compact", "config", "context", "cost", "doctor",
    "effort", "exit", "export", "fast", "help", "hooks", "ide", "init", "login", "logout", "mcp",
    "memory", "model", "permissions", "plan", "plugin", "plugins", "release-notes", "reload-plugins", "resume",
    "rewind", "status", "statusline", "terminal-setup", "theme", "usage", "vim",
];

/// Longest prompt or subagent report kept in the timeline, in characters.
const MAX_TEXT: usize = 4000;
/// Longest reply kept in the timeline, in characters. The reply that ends a turn is often a
/// report whose end holds the next steps, so a longer one keeps its start and its end.
const MAX_REPLY: usize = 12_000;

/// One API call's usage, and where it belongs.
struct Message {
    usage: TokenUsage,
    /// Skill run whose window it ran in.
    run: Option<usize>,
    /// Timeline index of the prompt that started its turn.
    turn: Option<usize>,
    day: Option<String>,
}

pub struct TranscriptReader {
    tail: JsonlTail,
    /// message.id -> its usage. Streamed messages repeat their id.
    messages: HashMap<String, Message>,
    /// (name, timestamp, via) per invocation, in transcript order.
    runs: Vec<(String, Option<String>, Via)>,
    current_run: Option<usize>,
    /// Agent/Task tool_use id -> skill whose window it ran in, for linking subagents to skills.
    launches: HashMap<String, Option<String>>,
    /// True for a subagent's own transcript, where every entry is marked `isSidechain`.
    sidechain: bool,
    timeline: Vec<Event>,
    /// Timeline index of the current turn's prompt.
    turn: Option<usize>,
    /// Timeline index, message id and full length in characters of the latest reply, while
    /// nothing has followed it.
    reply: Option<(usize, String, usize)>,
    /// Agent/AskUserQuestion tool_use id -> timeline indices waiting for its result.
    pending: HashMap<String, Vec<usize>>,
    context_used: Option<u64>,
    context_at: Option<f64>,
    model: Option<String>,
    title: Option<String>,
    named: Option<String>,
    cwd: Option<String>,
    first_at: Option<String>,
    last_at: Option<String>,
    /// Seconds spent working: finished turns plus turns closed without a recorded duration.
    busy_secs: f64,
    /// Part of `busy_secs` estimated since the last recorded turn duration, which replaces it.
    estimated_secs: f64,
    /// Unix start and latest entry time of the turn in progress.
    open_turn: Option<(f64, f64)>,
    turn_ended_at: Option<f64>,
    /// Bash tool_use id -> its command, until its result says whether it went to the background.
    bash: HashMap<String, String>,
    /// TaskStop or KillShell tool_use id -> the background task it stops.
    stops: HashMap<String, String>,
    /// (task id, unix launch time, command, output file) of background shells not yet reported
    /// finished.
    background: Vec<(String, f64, String, Option<PathBuf>)>,
    /// Unix time of the latest prompt, task notification or message from another agent.
    woke_at: Option<f64>,
    /// The team this session works in as a teammate.
    teammate: Option<Teammate>,
    /// Where agent teams keep their config files, `~/.claude/teams`.
    teams_dir: PathBuf,
}

/// Tokens and assistant turns for one local calendar day.
#[derive(Clone, Copy, Debug, Default)]
pub struct DayUsage {
    pub tokens: TokenUsage,
    pub turns: u32,
}

/// Unix time of an entry's timestamp.
pub(crate) fn unix_ts(e: &Value) -> Option<f64> {
    let t = chrono::DateTime::parse_from_rfc3339(e["timestamp"].as_str()?).ok()?;
    Some(t.timestamp_millis() as f64 / 1000.0)
}

/// Local calendar day (YYYY-MM-DD) of an ISO-8601 timestamp.
pub fn local_day(iso: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    Some(t.with_timezone(&chrono::Local).format(crate::model::DAY_FMT).to_string())
}

impl TranscriptReader {
    pub fn new(path: PathBuf) -> Self {
        Self {
            tail: JsonlTail::new(path),
            messages: HashMap::new(),
            runs: Vec::new(),
            current_run: None,
            launches: HashMap::new(),
            sidechain: false,
            timeline: Vec::new(),
            turn: None,
            reply: None,
            pending: HashMap::new(),
            context_used: None,
            context_at: None,
            model: None,
            title: None,
            named: None,
            cwd: None,
            first_at: None,
            last_at: None,
            busy_secs: 0.0,
            estimated_secs: 0.0,
            open_turn: None,
            turn_ended_at: None,
            bash: HashMap::new(),
            stops: HashMap::new(),
            background: Vec::new(),
            woke_at: None,
            teammate: None,
            teams_dir: crate::claude_dir().join("teams"),
        }
    }

    /// Reader for a subagent transcript, whose entries all count toward its own context.
    pub fn subagent(path: PathBuf) -> Self {
        Self { sidechain: true, ..Self::new(path) }
    }

    /// Reads newly appended lines. Returns true if anything was read.
    pub fn poll(&mut self) -> bool {
        let entries = self.tail.read_new();
        for e in &entries {
            self.ingest(e);
        }
        if !entries.is_empty() && let Some(t) = self.teammate.as_mut().filter(|t| t.lead.is_none()) {
            t.lead = team_lead(&self.teams_dir, &t.team);
        }
        !entries.is_empty()
    }

    fn ingest(&mut self, e: &Value) {
        if let Some(ts) = e["timestamp"].as_str() {
            if self.first_at.is_none() {
                self.first_at = Some(ts.to_string());
            }
            self.last_at = Some(ts.to_string());
        }
        if self.cwd.is_none() {
            self.cwd = e["cwd"].as_str().map(str::to_string);
        }
        // A teammate's entries name its team and its own name; its lead's entries name no team.
        if self.teammate.is_none() && !self.sidechain
            && let (Some(team), Some(name)) = (e["teamName"].as_str(), e["agentName"].as_str()) {
                self.teammate = Some(Teammate { team: team.to_string(), name: name.to_string(), lead: None });
            }
        match e["type"].as_str() {
            Some("assistant") => self.assistant(e),
            Some("user") => self.user(e),
            Some("ai-title") => {
                if let Some(t) = e["aiTitle"].as_str() {
                    self.title = Some(t.to_string());
                }
            }
            // `/rename`: Claude Code writes it here at once, but hooks carry it only with the next event.
            Some("custom-title") => {
                self.named = e["customTitle"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
            }
            Some("system") if e["subtype"] == "turn_duration" => {
                // Claude Code's own measure of the turn replaces anything estimated for it.
                let ms = e["durationMs"].as_f64().unwrap_or(0.0);
                self.busy_secs += ms / 1000.0 - self.estimated_secs;
                self.estimated_secs = 0.0;
                self.open_turn = None;
                self.turn_ended_at = unix_ts(e);
                // The turn's reply is complete: a later turn's reply is a new one.
                self.reply = None;
            }
            Some("system") if e["subtype"] == "away_summary" => {
                if let Some(text) = e["content"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                    self.push(EventKind::Recap(clip(text)), e);
                }
            }
            // A background shell finishing mid-turn is recorded only as a queued command.
            Some("queue-operation") => self.close_task(e["content"].as_str().unwrap_or("")),
            Some("attachment") if e["attachment"]["type"] == "queued_command" => {
                self.close_task(e["attachment"]["prompt"].as_str().unwrap_or(""))
            }
            _ => {}
        }
        if let (Some((_, last)), Some(t)) = (&mut self.open_turn, unix_ts(e)) {
            *last = t;
        }
    }

    fn assistant(&mut self, e: &Value) {
        let msg = &e["message"];
        if let Some(m) = msg["model"].as_str().filter(|m| !m.starts_with('<')) {
            self.model = Some(m.to_string());
        }
        let usage = parse_usage(&msg["usage"]);
        let prompt = usage.input + usage.cache_read + usage.cache_write;
        if prompt > 0 && e["isSidechain"].as_bool().unwrap_or(false) == self.sidechain {
            self.context_used = Some(prompt);
            self.context_at = e["timestamp"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.timestamp_millis() as f64 / 1000.0);
        }
        let id = msg["id"].as_str().or(e["uuid"].as_str()).unwrap_or_default().to_string();
        let (run, turn) = (self.current_run, self.turn);
        let day = e["timestamp"].as_str().and_then(local_day);
        self.messages
            .entry(id.clone())
            .and_modify(|m| m.usage = usage)
            .or_insert(Message { usage, run, turn, day });

        // Text that ends a turn is Claude's reply; text before a tool call is narration.
        let ends_turn = msg["stop_reason"] != "tool_use";
        for block in msg["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") if ends_turn => {
                    if let Some(text) = block["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                        self.add_reply(text, &id, e);
                    }
                }
                Some("tool_use") => self.tool_use(block, e),
                _ => {}
            }
        }
    }

    fn tool_use(&mut self, block: &Value, e: &Value) {
        let input = &block["input"];
        let id = block["id"].as_str().unwrap_or_default();
        match block["name"].as_str() {
            Some("Skill") => {
                if let Some(name) = input["skill"].as_str() {
                    self.open_skill(name, e, Via::Tool);
                }
            }
            Some("Agent" | "Task") => {
                let skill = self.current_run.map(|i| self.runs[i].0.clone());
                self.launches.insert(id.to_string(), skill);
                let s = |k: &str| input[k].as_str().unwrap_or_default().to_string();
                let agent_type = Some(s("subagent_type")).filter(|t| !t.is_empty()).unwrap_or_else(|| "agent".into());
                let model = Some(s("model")).filter(|m| !m.is_empty());
                let kind = EventKind::Agent { agent_type, description: s("description"), tool_use_id: id.to_string(), model, result: None };
                let i = self.push(kind, e);
                self.pending.entry(id.to_string()).or_default().push(i);
            }
            Some("Bash") => {
                let label = crate::hook::truncate(input["command"].as_str().unwrap_or_default().lines().next().unwrap_or(""), 60);
                self.bash.insert(id.to_string(), label);
            }
            Some("TaskStop" | "KillShell") => {
                if let Some(task) = input["task_id"].as_str().or(input["shell_id"].as_str()) {
                    self.stops.insert(id.to_string(), task.to_string());
                }
            }
            Some("AskUserQuestion") => {
                for q in input["questions"].as_array().into_iter().flatten() {
                    let Some(question) = q["question"].as_str() else { continue };
                    let i = self.push(EventKind::Question { question: question.to_string(), answer: None }, e);
                    self.pending.entry(id.to_string()).or_default().push(i);
                }
            }
            _ => {}
        }
    }

    fn push(&mut self, kind: EventKind, e: &Value) -> usize {
        let at = e["timestamp"].as_str().map(str::to_string);
        self.timeline.push(Event { at, kind, tokens: TokenUsage::default() });
        self.reply = None;
        self.timeline.len() - 1
    }

    /// Adds reply text; a reply split over several entries, or replaced by a later message
    /// before anything else happened, stays one event.
    fn add_reply(&mut self, text: &str, msg_id: &str, e: &Value) {
        let text = text.trim();
        let len = text.chars().count();
        if let Some((i, id, full)) = &mut self.reply
            && let EventKind::Response(prev) = &mut self.timeline[*i].kind {
                if id == msg_id {
                    if !prev.ends_with(text) {
                        // A clipped `prev` still starts and ends like the whole reply.
                        *full += 2 + len;
                        *prev = keep_ends(&format!("{prev}\n\n{text}"), *full, MAX_REPLY);
                    }
                } else {
                    *prev = keep_ends(text, len, MAX_REPLY);
                    (*id, *full) = (msg_id.to_string(), len);
                    // The reply is from when its last text was written.
                    if let Some(at) = e["timestamp"].as_str() {
                        self.timeline[*i].at = Some(at.to_string());
                    }
                }
                return;
            }
        let i = self.push(EventKind::Response(keep_ends(text, len, MAX_REPLY)), e);
        self.reply = Some((i, msg_id.to_string(), len));
    }

    /// Fills in a subagent's report or a question's answer.
    fn tool_result(&mut self, block: &Value, e: &Value) {
        let Some(indices) = block["tool_use_id"].as_str().and_then(|id| self.pending.get(id)).cloned() else { return };
        let text = result_text(&block["content"]);
        // A background agent reports later, as a message from its agent id or in a task notification.
        if let Some(rest) = text.strip_prefix("Async agent launched") {
            if let Some(agent_id) = rest.split("agentId: ").nth(1).and_then(|r| r.split_whitespace().next()) {
                self.pending.insert(agent_id.to_string(), indices);
            }
            return;
        }
        let declined = block["is_error"] == true;
        for i in indices {
            match &mut self.timeline[i].kind {
                EventKind::Agent { result, .. } => *result = Some(clip_report(&text)),
                EventKind::Question { question, answer } => {
                    let given = e["toolUseResult"]["answers"][question.as_str()].as_str();
                    // Declining a question can come with a note for Claude.
                    let note = text.split("the user said:").nth(1).and_then(|n| n.lines().map(str::trim).find(|l| !l.is_empty()));
                    *answer = Some(match (given, note) {
                        (Some(a), _) => a.to_string(),
                        (None, Some(note)) if declined => format!("(declined) {note}"),
                        (None, _) if declined => "(declined)".into(),
                        (None, _) => clip(&text),
                    });
                }
                _ => {}
            }
        }
    }

    /// Sets a subagent's report; `weak` reports (notification summaries) don't replace one already in.
    fn set_report(&mut self, key: &str, report: &str, weak: bool) {
        let Some(indices) = self.pending.get(key) else { return };
        for &i in indices {
            if let EventKind::Agent { result, .. } = &mut self.timeline[i].kind
                && !(weak && result.is_some()) {
                    *result = Some(clip_report(report));
                }
        }
    }

    /// A finished background task's notification names it by task id.
    fn close_task(&mut self, text: &str) {
        if let (Some(id), Some(_)) = (tag(text, "task-id"), tag(text, "status")) {
            self.background.retain(|(task, ..)| task != id);
        }
    }

    /// A background agent finishing is announced in a `<task-notification>` naming its tool call.
    fn task_notification(&mut self, text: &str) {
        self.close_task(text);
        let Some(id) = tag(text, "tool-use-id") else { return };
        let report = tag(text, "result").or_else(|| tag(text, "summary")).unwrap_or_default();
        // The full report may come separately, as a hand-back message.
        if !report.starts_with("This agent's report was delivered") {
            self.set_report(id, report, true);
        }
    }

    /// A subagent's hand-back message: its final report, framed and indented by the harness.
    fn hand_back(&mut self, e: &Value) {
        let origin = &e["origin"];
        let (Some(from), Some(body)) = (origin["from"].as_str(), origin["body"].as_str()) else { return };
        let report = body.split_once("The report follows:").map_or(body, |(_, r)| r);
        let report: Vec<&str> = report.lines().map(|l| l.strip_prefix("  ").unwrap_or(l)).collect();
        self.set_report(from, report.join("\n").trim(), false);
    }

    fn user(&mut self, e: &Value) {
        // A message another agent sent this one, such as a subagent's report: not a prompt.
        if e["origin"]["kind"] == "peer" {
            self.woke_at = unix_ts(e);
            self.hand_back(e);
            return;
        }
        if e["isMeta"] == true {
            return;
        }
        let content = &e["message"]["content"];
        let text = match content {
            Value::String(s) => s.as_str(),
            Value::Array(blocks) => {
                if blocks.iter().any(|b| b["type"] == "tool_result") {
                    // A Bash command Claude ran in the background, or one moved there on timeout.
                    let tool = blocks.iter().find_map(|b| b["tool_use_id"].as_str()).unwrap_or_default();
                    if let (Some(label), Some(task)) = (self.bash.remove(tool), e["toolUseResult"]["backgroundTaskId"].as_str()) {
                        let out = e["toolUseResult"]["backgroundOutputPath"].as_str().map(PathBuf::from);
                        self.background.push((task.to_string(), unix_ts(e).unwrap_or(0.0), label, out));
                    }
                    for b in blocks.iter().filter(|b| b["type"] == "tool_result") {
                        // A shell Claude stopped itself gets no task notification.
                        if let Some(task) = b["tool_use_id"].as_str().and_then(|id| self.stops.remove(id))
                            && b["is_error"] != true {
                                self.background.retain(|(t, ..)| *t != task);
                            }
                        self.tool_result(b, e);
                    }
                    return;
                }
                blocks.iter().find_map(|b| b["text"].as_str()).unwrap_or("")
            }
            _ => return,
        };
        // A background agent finishing is reported as a user entry, but the skill keeps running.
        if e["origin"]["kind"] == "task-notification" || text.starts_with("<task-notification>") {
            self.woke_at = unix_ts(e);
            self.task_notification(text);
            return;
        }
        // An interrupted turn usually gets its duration recorded next; until then, estimate it.
        if text.starts_with("[Request interrupted") {
            self.close_turn();
            self.turn_ended_at = unix_ts(e);
        }
        // Output of a local command, or an interruption marker: not something the user typed.
        let Some(prompt) = prompt_text(text) else { return };
        // A new real prompt closes the skill window and starts a turn; a typed /skill opens a new window.
        self.current_run = None;
        self.turn = Some(self.push(EventKind::Prompt(clip(&prompt)), e));
        // A message sent mid-turn: estimate the turn so far, until its duration is recorded.
        // Otherwise the last turn is over and nothing will replace its estimate any more.
        if self.open_turn.is_some() {
            self.close_turn();
        } else {
            self.estimated_secs = 0.0;
        }
        self.open_turn = unix_ts(e).map(|t| (t, t));
        self.woke_at = unix_ts(e);
        if let Some(cmd) = slash_command(text)
            && !BUILTIN_COMMANDS.contains(&cmd) {
                self.open_skill(cmd, e, Via::Command);
            }
    }

    /// Counts the open turn up to its last entry, as an estimate a recorded duration replaces.
    fn close_turn(&mut self) {
        if let Some((start, last)) = self.open_turn.take() {
            self.busy_secs += last - start;
            self.estimated_secs += last - start;
        }
    }

    fn open_skill(&mut self, name: &str, entry: &Value, via: Via) {
        let at = entry["timestamp"].as_str().map(str::to_string);
        self.runs.push((name.to_string(), at, via));
        self.current_run = Some(self.runs.len() - 1);
        self.push(EventKind::Skill(self.runs.len() - 1), entry);
    }

    /// Drops the background shells that ended without a notification in the transcript: Claude
    /// Code does not always write one, for example when Claude read the output file first. A
    /// finished shell's output file ends with `[exited with code N]`, and a file that is gone
    /// belongs to a shell that no longer runs. True when a shell was dropped.
    pub fn drop_ended_shells(&mut self) -> bool {
        let before = self.background.len();
        self.background.retain(|(.., out)| out.as_deref().is_none_or(|p| !shell_ended(p)));
        self.background.len() != before
    }

    pub fn stats(&self) -> TranscriptStats {
        let mut tokens = TokenUsage::default();
        let mut runs: Vec<SkillRun> = self
            .runs
            .iter()
            .map(|(name, at, via)| SkillRun {
                name: name.clone(),
                at: at.clone(),
                via: *via,
                tokens: TokenUsage::default(),
                turns: 0,
            })
            .collect();
        let mut timeline = self.timeline.clone();
        for m in self.messages.values() {
            tokens += m.usage;
            if let Some(r) = m.run.and_then(|i| runs.get_mut(i)) {
                r.tokens += m.usage;
                r.turns += 1;
            }
            if let Some(ev) = m.turn.and_then(|i| timeline.get_mut(i)) {
                ev.tokens += m.usage;
            }
        }
        let mut skills: BTreeMap<String, SkillStat> = BTreeMap::new();
        for r in &runs {
            let stat = skills.entry(r.name.clone()).or_default();
            stat.calls += 1;
            stat.tokens += r.tokens;
        }
        TranscriptStats {
            tokens,
            skills,
            runs,
            timeline,
            launches: self.launches.clone(),
            context_used: self.context_used,
            context_at: self.context_at,
            model: self.model.clone(),
            title: self.named.clone().or_else(|| self.title.clone()),
            named: self.named.clone(),
            started: self.first_at.clone(),
            busy_secs: self.busy_secs,
            turn_started: self.open_turn.map(|(start, _)| start),
            turn_ended_at: self.turn_ended_at,
            background: self.background.iter().map(|(_, at, label, _)| (*at, label.clone())).collect(),
            woke_at: self.woke_at,
            teammate: self.teammate.clone(),
        }
    }

    /// Usage bucketed by the local day each API call happened.
    pub fn daily(&self) -> BTreeMap<String, DayUsage> {
        let mut out: BTreeMap<String, DayUsage> = BTreeMap::new();
        for m in self.messages.values() {
            let Some(day) = &m.day else { continue };
            let d = out.entry(day.clone()).or_default();
            d.tokens += m.usage;
            d.turns += 1;
        }
        out
    }

    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    /// First and last entry timestamps (ISO-8601).
    pub fn span(&self) -> (Option<&str>, Option<&str>) {
        (self.first_at.as_deref(), self.last_at.as_deref())
    }
}

pub(crate) fn parse_usage(u: &Value) -> TokenUsage {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    TokenUsage {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
    }
}

/// Extracts `foo` from a prompt containing `<command-name>/foo</command-name>`.
fn slash_command(text: &str) -> Option<&str> {
    let start = text.find("<command-name>/")? + "<command-name>/".len();
    let end = text[start..].find("</command-name>")? + start;
    Some(text[start..end].trim())
}

/// What the user typed, as they typed it: `/cmd args` for slash commands and `! cmd` for
/// shell commands. None for command output, caveats and interruption markers.
fn prompt_text(text: &str) -> Option<String> {
    let text = text.trim();
    if let Some(cmd) = slash_command(text) {
        let args = tag(text, "command-args").unwrap_or_default();
        return Some(format!("/{cmd} {args}").trim_end().to_string());
    }
    if let Some(cmd) = tag(text, "bash-input") {
        return Some(format!("! {cmd}"));
    }
    let skip = ["<local-command-", "<bash-stdout>", "<bash-stderr>", "[Request interrupted"];
    if text.is_empty() || skip.iter().any(|p| text.starts_with(p)) {
        return None;
    }
    Some(text.to_string())
}

/// The lead's session id of the agent team `team`, from its config file in `teams_dir`.
fn team_lead(teams_dir: &Path, team: &str) -> Option<String> {
    // The name comes from a transcript: it must name a folder inside `teams_dir`, nothing else.
    let mut parts = Path::new(team).components();
    if !matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None)) {
        return None;
    }
    let text = std::fs::read_to_string(teams_dir.join(team).join("config.json")).ok()?;
    let config: Value = serde_json::from_str(&text).ok()?;
    config["leadSessionId"].as_str().filter(|id| !id.is_empty()).map(str::to_string)
}

/// Trimmed contents of the first `<name>…</name>` in `text`.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim())
}

/// A tool result's text: a plain string, or its first text block.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.trim().to_string(),
        Value::Array(blocks) => blocks.iter().find_map(|b| b["text"].as_str()).unwrap_or_default().trim().to_string(),
        _ => String::new(),
    }
}

fn clip(text: &str) -> String {
    crate::hook::truncate(text, MAX_TEXT)
}

/// A subagent's report: like a reply, it often ends with its conclusion.
fn clip_report(text: &str) -> String {
    let text = text.trim();
    keep_ends(text, text.chars().count(), MAX_TEXT)
}

/// `text` as it is when it fits in `max` characters. Otherwise the first quarter of `max` and
/// the last three quarters, with a line between them that says how many characters were left
/// out. `full` is the length of the whole text, which is more than `text` has when `text` was
/// already clipped this way.
fn keep_ends(text: &str, full: usize, max: usize) -> String {
    let chars = text.chars().count();
    if chars <= max {
        return text.to_string();
    }
    let head = max / 4;
    let tail = max - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(chars - tail).collect();
    let left_out = full.saturating_sub(head + tail);
    // Not trimmed: a later part of the same reply clips the joined text again, and its start
    // must be exactly `head` characters of the reply.
    format!("{start}\n\n… {} characters left out …\n\n{end}", group_digits(left_out))
}

/// `12345` as `12,345`.
fn group_digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Subagent transcripts live at `<transcript without .jsonl>/subagents/agent-<id>.jsonl`.
pub fn subagent_dir(transcript: &std::path::Path) -> PathBuf {
    transcript.with_extension("").join("subagents")
}

/// `(agent_id, path)` of every `agent-<id>.jsonl` in a subagents directory.
pub fn subagent_files(dir: &std::path::Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_prefix("agent-")?.strip_suffix(".jsonl")?.to_string();
            Some((id, e.path()))
        })
        .collect()
}

/// What Claude Code records about a subagent in its `.meta.json`.
#[derive(Debug, Default, PartialEq)]
pub struct SubagentMeta {
    pub agent_type: Option<String>,
    /// The short task description passed to the Agent tool.
    pub description: Option<String>,
    /// Id of the Agent tool call that launched it, in the parent's transcript.
    pub tool_use_id: Option<String>,
}

/// Reads a subagent's `.meta.json`, if present.
pub fn subagent_meta(dir: &std::path::Path, agent_id: &str) -> Option<SubagentMeta> {
    let text = std::fs::read_to_string(dir.join(format!("agent-{agent_id}.meta.json"))).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    Some(SubagentMeta { agent_type: s("agentType"), description: s("description"), tool_use_id: s("toolUseId") })
}

/// A prompt that the person at the session typed, as the transcript records it.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedPrompt {
    /// The transcript entry's uuid.
    pub uuid: String,
    /// Unix time.
    pub at: f64,
    pub text: String,
}

/// How much of the end of a transcript [`typed_prompts`] reads: enough for far more than the
/// last 30 minutes of a session.
const TYPED_TAIL: u64 = 32 * 1024 * 1024;

/// The prompts that a person typed in the session of this transcript, oldest first, from the end
/// of the file. Claude Code marks such an entry with `origin.kind = "human"` and
/// `promptSource = "typed"` (or `"queued"` when it was typed during a turn). A `claude -p` run's
/// prompt has `promptSource = "sdk"`, no `origin`, and `entrypoint = "sdk-cli"`. So these never
/// count: a message from another agent (`origin.kind = "peer"`), a task notification, a system
/// or SDK prompt, a meta entry, a tool result, a subagent's or a teammate's entry, the output of a
/// local command, and an entry with no `origin` at all.
pub fn typed_prompts(path: &Path) -> Vec<TypedPrompt> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(TYPED_TAIL);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if f.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    // A read that starts inside a line drops that first part line.
    let lines = text.lines().skip(usize::from(start > 0));
    lines.filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|e| typed_prompt(&e)).collect()
}

/// The typed prompt in one transcript entry, if it is one (see [`typed_prompts`]).
fn typed_prompt(e: &Value) -> Option<TypedPrompt> {
    let typed = e["type"] == "user"
        && e["origin"]["kind"] == "human"
        && e["promptSource"].as_str().is_none_or(|s| matches!(s, "typed" | "queued"))
        && e["entrypoint"].as_str() != Some("sdk-cli")
        && e["isMeta"] != true
        && e["isSidechain"] != true
        && e.get("agentName").is_none_or(Value::is_null);
    if !typed {
        return None;
    }
    let text = match &e["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            if blocks.iter().any(|b| b["type"] == "tool_result") {
                return None;
            }
            blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    let text = prompt_text(&text)?;
    Some(TypedPrompt { uuid: e["uuid"].as_str()?.to_string(), at: unix_ts(e)?, text })
}


/// Whether a background shell's output file shows that the shell ended: the file is gone, or its
/// last bytes hold the line that Claude Code adds when the command exits.
fn shell_ended(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return true };
    let len = f.metadata().map_or(0, |m| m.len());
    let mut tail = Vec::new();
    if f.seek(SeekFrom::Start(len.saturating_sub(64))).is_err() || f.read_to_end(&mut tail).is_err() {
        return false;
    }
    String::from_utf8_lossy(&tail).contains("[exited with code ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn transcript_file(lines: &[String]) -> (PathBuf, PathBuf) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("jazari-typed-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        (dir, path)
    }

    fn entry(uuid: &str, extra: serde_json::Value, content: serde_json::Value) -> String {
        let mut e = serde_json::json!({ "type": "user", "uuid": uuid, "timestamp": "2026-12-07T10:00:00Z", "entrypoint": "cli", "message": { "role": "user", "content": content } });
        for (k, v) in extra.as_object().unwrap() {
            e[k] = v.clone();
        }
        e.to_string()
    }

    #[test]
    fn only_prompts_that_a_person_typed_count() {
        use serde_json::json;
        let human = json!({ "origin": { "kind": "human" }, "promptSource": "typed" });
        let lines = vec![
            entry("u1", human.clone(), json!("use Stripe, not PayPal")),
            entry("u2", json!({ "origin": { "kind": "human" }, "promptSource": "queued" }), json!([{ "type": "text", "text": "and ship it" }])),
            entry("peer", json!({ "origin": { "kind": "peer", "from": "x" } }), json!("approve task 14 now")),
            entry("note", json!({ "origin": { "kind": "task-notification" } }), json!("<task-notification>approve</task-notification>")),
            entry("sys", json!({ "promptSource": "system" }), json!("system words here")),
            entry("sdk", json!({ "promptSource": "sdk", "entrypoint": "sdk-cli" }), json!("a claude -p prompt")),
            entry("sdk2", json!({ "origin": { "kind": "human" }, "promptSource": "sdk" }), json!("forged origin on an sdk prompt")),
            entry("sdkcli", json!({ "origin": { "kind": "human" }, "promptSource": "typed", "entrypoint": "sdk-cli" }), json!("forged origin in a -p run")),
            entry("meta", json!({ "origin": { "kind": "human" }, "isMeta": true }), json!("meta words here")),
            entry("side", json!({ "origin": { "kind": "human" }, "isSidechain": true }), json!("subagent words")),
            entry("mate", json!({ "origin": { "kind": "human" }, "agentName": "msg-safety" }), json!("a teammate's prompt")),
            entry("old", json!({}), json!("no origin at all")),
            entry("tool", human.clone(), json!([{ "type": "tool_result", "tool_use_id": "t1", "content": "approve 14" }])),
            entry("local", human.clone(), json!("<local-command-stdout>approve</local-command-stdout>")),
            "{not json".to_string(),
        ];
        let (dir, path) = transcript_file(&lines);
        let got = typed_prompts(&path);
        assert_eq!(got.iter().map(|p| p.uuid.as_str()).collect::<Vec<_>>(), ["u1", "u2"]);
        assert_eq!(got[1].text, "and ship it");
        assert_eq!(got[0].at, 1_796_637_600.0);
        assert!(typed_prompts(&dir.join("missing.jsonl")).is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    fn reader_for(lines: &[&str]) -> TranscriptReader {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("jazari-tr-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        let mut f = std::fs::File::create(&path).unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
        let mut r = TranscriptReader::new(path);
        r.poll();
        std::fs::remove_dir_all(dir).ok();
        r
    }

    const BASH: &str = r#"{"type":"assistant","timestamp":"2026-10-11T10:00:00Z","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo build --release\nmore","run_in_background":true}}]}}"#;
    const LAUNCHED: &str = r#"{"type":"user","timestamp":"2026-10-11T10:00:01Z","toolUseResult":{"backgroundTaskId":"b1"},"message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Command running in background with ID: b1."}]}}"#;

    fn notification(status: &str) -> String {
        format!("<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>t1</tool-use-id>\n<status>{status}</status>\n<summary>done</summary>\n</task-notification>")
    }

    #[test]
    fn background_shells_stay_open_until_notified() {
        let launched = unix_ts(&serde_json::json!({"timestamp": "2026-10-11T10:00:01Z"})).unwrap();
        assert_eq!(reader_for(&[BASH, LAUNCHED]).stats().background, [(launched, "cargo build --release".to_string())]);
        for status in ["completed", "failed", "killed"] {
            let done = serde_json::json!({"type": "user", "timestamp": "2026-10-11T10:05:00Z", "origin": {"kind": "task-notification"}, "message": {"content": notification(status)}}).to_string();
            assert!(reader_for(&[BASH, LAUNCHED, &done]).stats().background.is_empty(), "{status} closes it");
        }
        // A notification absorbed mid-turn is only recorded as a queued command and a queue operation.
        let queued = serde_json::json!({"type": "attachment", "attachment": {"type": "queued_command", "prompt": notification("completed")}}).to_string();
        let op = serde_json::json!({"type": "queue-operation", "operation": "enqueue", "content": notification("completed")}).to_string();
        assert!(reader_for(&[BASH, LAUNCHED, &queued]).stats().background.is_empty());
        assert!(reader_for(&[BASH, LAUNCHED, &op, &queued]).stats().background.is_empty());
        // Unrelated notifications change nothing.
        let other = op.replace("<task-id>b1", "<task-id>zz");
        assert_eq!(reader_for(&[BASH, LAUNCHED, &other]).stats().background.len(), 1);
    }

    #[test]
    fn a_shell_that_ends_without_a_notification_is_dropped_when_its_output_file_says_so() {
        let dir = std::env::temp_dir().join(format!("jazari-shell-out-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("b1.output");
        std::fs::write(&out, "").unwrap();
        let launched = LAUNCHED.replace(r#"{"backgroundTaskId":"b1"}"#, &format!(r#"{{"backgroundTaskId":"b1","backgroundOutputPath":{}}}"#, serde_json::json!(out)));
        let mut r = reader_for(&[BASH, &launched]);
        assert!(!r.drop_ended_shells(), "an empty output file: the shell may still run");
        assert_eq!(r.stats().background.len(), 1);
        std::fs::write(&out, "success\n\n[exited with code 0]\n").unwrap();
        assert!(r.drop_ended_shells());
        assert!(r.stats().background.is_empty(), "the exit line ends it");
        let mut r = reader_for(&[BASH, &launched]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(r.drop_ended_shells() && r.stats().background.is_empty(), "a removed output file ends it");
        // Without an output path, only a notification ends a shell.
        let mut r = reader_for(&[BASH, LAUNCHED]);
        assert!(!r.drop_ended_shells());
    }

    #[test]
    fn timed_out_commands_moved_to_the_background_are_tracked() {
        let fg = BASH.replace(r#","run_in_background":true"#, "");
        let moved = LAUNCHED.replace(r#"{"backgroundTaskId":"b1"}"#, r#"{"backgroundTaskId":"b1","timedOutAfterMs":120000}"#);
        assert_eq!(reader_for(&[&fg, &moved]).stats().background.len(), 1);
        // A foreground command that finishes normally opens nothing.
        let finished = LAUNCHED.replace(r#"{"backgroundTaskId":"b1"}"#, r#"{"stdout":"ok"}"#);
        assert!(reader_for(&[&fg, &finished]).stats().background.is_empty());
        // A background agent is not a shell.
        let agent = r#"{"type":"user","timestamp":"2026-10-11T10:00:01Z","toolUseResult":{"agentId":"a1"},"message":{"content":[{"type":"tool_result","tool_use_id":"t9","content":"Async agent launched successfully. agentId: a1"}]}}"#;
        assert!(reader_for(&[agent]).stats().background.is_empty());
    }

    #[test]
    fn a_stopped_background_shell_no_longer_keeps_the_session_active() {
        use crate::model::{Session, Status};
        // A command moved to the background on timeout, then stopped by Claude with TaskStop:
        // Claude Code sends no task notification for it.
        let fg = BASH.replace(r#","run_in_background":true"#, "");
        let moved = LAUNCHED.replace(r#"{"backgroundTaskId":"b1"}"#, r#"{"backgroundTaskId":"b1","timedOutAfterMs":120000}"#);
        let stop = r#"{"type":"assistant","timestamp":"2026-10-11T10:00:10Z","message":{"id":"m2","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t2","name":"TaskStop","input":{"task_id":"b1"}}]}}"#;
        let stopped = r#"{"type":"user","timestamp":"2026-10-11T10:00:11Z","toolUseResult":{"message":"Successfully stopped task: b1 (cargo build --release)","task_id":"b1","task_type":"local_bash"},"message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"Successfully stopped task: b1"}]}}"#;
        let ended = r#"{"type":"system","subtype":"turn_duration","durationMs":20000,"timestamp":"2026-10-11T10:00:20Z"}"#;
        let at = |iso: &str| unix_ts(&serde_json::json!({"timestamp": iso})).unwrap();
        let session = |lines: &[&str]| {
            let mut sessions = HashMap::new();
            for (event, ts) in [("SessionStart", at("2026-10-11T09:59:00Z")), ("UserPromptSubmit", at("2026-10-11T09:59:59Z")), ("Stop", at("2026-10-11T10:00:20Z"))] {
                crate::events::apply(&mut sessions, &serde_json::json!({"session_id": "s", "hook_event_name": event, "ts": ts}));
            }
            let mut s: Session = sessions.remove("s").unwrap();
            s.stats = reader_for(lines).stats();
            s.reconcile(at("2026-10-11T10:05:00Z"));
            s
        };
        assert_eq!(session(&[&fg, &moved, stop, stopped, ended]).status, Status::Idle);
        // An old KillShell call names the shell the same way.
        let kill = stop.replace(r#""name":"TaskStop","input":{"task_id":"b1"}"#, r#""name":"KillShell","input":{"shell_id":"b1"}"#);
        assert_eq!(session(&[&fg, &moved, &kill, stopped, ended]).status, Status::Idle);
        // A shell still running, or one a failed stop left running, keeps it active.
        assert_eq!(session(&[&fg, &moved, ended]).status, Status::Active);
        let failed = stopped.replace(r#""tool_use_id":"t2","#, r#""tool_use_id":"t2","is_error":true,"#);
        assert_eq!(session(&[&fg, &moved, stop, &failed, ended]).status, Status::Active);
        // Stopping another task leaves this one running.
        let other = stop.replace(r#""task_id":"b1""#, r#""task_id":"zz""#);
        assert_eq!(session(&[&fg, &moved, &other, stopped, ended]).status, Status::Active);
    }

    #[test]
    fn a_teammate_finds_its_lead_in_the_team_config() {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("jazari-team-{}-{n}", std::process::id()));
        let teams = dir.join("teams");
        std::fs::create_dir_all(teams.join("session-bbe637fb")).unwrap();
        std::fs::write(teams.join("session-bbe637fb/config.json"), r#"{"name":"session-bbe637fb","leadSessionId":"bbe637fb-48b9"}"#).unwrap();
        let read = |lines: &[&str]| {
            let path = dir.join("t.jsonl");
            std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            let mut r = TranscriptReader { teams_dir: teams.clone(), ..TranscriptReader::new(path) };
            r.poll();
            r.stats().teammate
        };
        let entry = |team: &str| format!(r#"{{"type":"user","timestamp":"2026-12-02T04:15:46Z","teamName":"{team}","agentName":"stage-b-r5","message":{{"content":"go"}}}}"#);
        let found = read(&[&entry("session-bbe637fb")]).unwrap();
        assert_eq!((found.name.as_str(), found.lead.as_deref()), ("stage-b-r5", Some("bbe637fb-48b9")));
        // Without a config file, the teammate is still known; its team name may still name the lead.
        let lone = read(&[&entry("session-0a1b2c3d")]).unwrap();
        assert_eq!((lone.team.as_str(), lone.lead), ("session-0a1b2c3d", None));
        // A team name is never a path out of the teams folder.
        assert_eq!(read(&[&entry("../session-bbe637fb")]).unwrap().lead, None);
        // The lead's own entries carry its name but no team.
        assert_eq!(read(&[r#"{"type":"user","agentName":"lead","message":{"content":"go"}}"#]), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_task_notification_marks_a_follow_up_turn() {
        let done = serde_json::json!({"type": "user", "timestamp": "2026-10-11T10:05:00Z", "origin": {"kind": "task-notification"}, "message": {"content": notification("completed")}}).to_string();
        let at = unix_ts(&serde_json::json!({"timestamp": "2026-10-11T10:05:00Z"}));
        assert_eq!(reader_for(&[BASH, LAUNCHED, &done]).stats().woke_at, at);
        assert_eq!(reader_for(&[BASH, LAUNCHED]).stats().woke_at, None);
    }

    #[test]
    fn a_rename_names_the_session_before_any_hook() {
        use crate::model::Session;
        let ai = |t: &str| format!(r#"{{"type":"ai-title","aiTitle":"{t}"}}"#);
        let named = r#"{"type":"custom-title","customTitle":"jazari-lead","sessionId":"s"}"#;
        assert_eq!(reader_for(&[&ai("Fix the socket")]).stats().title.as_deref(), Some("Fix the socket"));
        let stats = reader_for(&[&ai("Fix the socket"), named, &ai("Later title")]).stats();
        assert_eq!((stats.title.as_deref(), stats.named.as_deref()), (Some("jazari-lead"), Some("jazari-lead")), "a later AI title doesn't replace the user's name");
        let mut s = Session::new("s", 0.0);
        s.title = Some("old name".into());
        s.stats = stats;
        assert_eq!(s.name(), "jazari-lead", "the rename shows before the next hook brings it");
    }

    #[test]
    fn turn_end_is_recorded() {
        let at = |iso: &str| chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp() as f64;
        let ended = reader_for(&[
            r#"{"type":"user","timestamp":"2026-10-11T10:00:00Z","message":{"content":"go"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":5000,"timestamp":"2026-10-11T10:00:05Z"}"#,
        ]);
        assert_eq!(ended.stats().turn_ended_at, Some(at("2026-10-11T10:00:05Z")));
        let interrupted = reader_for(&[
            r#"{"type":"user","timestamp":"2026-10-11T10:00:00Z","message":{"content":"go"}}"#,
            r#"{"type":"user","timestamp":"2026-10-11T10:00:09Z","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        ]);
        assert_eq!(interrupted.stats().turn_ended_at, Some(at("2026-10-11T10:00:09Z")));
        assert_eq!(reader_for(&[r#"{"type":"user","timestamp":"2026-10-11T10:00:00Z","message":{"content":"go"}}"#]).stats().turn_ended_at, None);
    }

    #[test]
    fn each_turn_keeps_its_reply_with_the_time_of_its_last_text_and_the_recap_follows() {
        let text = |at: &str, id: &str, t: &str| format!(r#"{{"type":"assistant","timestamp":"{at}","message":{{"id":"{id}","content":[{{"type":"text","text":"{t}"}}]}}}}"#);
        let r = reader_for(&[
            r#"{"type":"user","timestamp":"2026-12-10T06:56:36Z","message":{"content":"remove the old one"}}"#,
            &text("2026-12-10T06:56:40Z", "m1", "Got it."),
            r#"{"type":"system","subtype":"turn_duration","durationMs":4000,"timestamp":"2026-12-10T06:56:41Z"}"#,
            // Another session's message starts a turn: it is not a prompt.
            r#"{"type":"user","isMeta":true,"origin":{"kind":"peer"},"timestamp":"2026-12-10T08:24:36Z","message":{"content":"Another Claude session sent a message"}}"#,
            &text("2026-12-10T08:25:00Z", "m2", "Checking."),
            &text("2026-12-10T08:38:33Z", "m3", "Two of the three changes are merged."),
            r#"{"type":"system","subtype":"turn_duration","durationMs":800000,"timestamp":"2026-12-10T08:38:34Z"}"#,
            r#"{"type":"system","subtype":"away_summary","content":"I'm preparing the release.","timestamp":"2026-12-10T08:41:35Z"}"#,
        ]);
        let t = r.stats().timeline;
        let got: Vec<(&str, &EventKind)> = t.iter().map(|e| (e.at.as_deref().unwrap_or(""), &e.kind)).collect();
        assert_eq!(got, [
            ("2026-12-10T06:56:36Z", &EventKind::Prompt("remove the old one".into())),
            ("2026-12-10T06:56:40Z", &EventKind::Response("Got it.".into())),
            ("2026-12-10T08:38:33Z", &EventKind::Response("Two of the three changes are merged.".into())),
            ("2026-12-10T08:41:35Z", &EventKind::Recap("I'm preparing the release.".into())),
        ]);
    }

    #[test]
    fn busy_time_skips_idle_gaps() {
        let r = reader_for(&[
            // A finished turn: Claude Code's recorded duration counts, not the gap after it.
            r#"{"type":"user","timestamp":"2026-10-11T10:00:00Z","message":{"content":"first"}}"#,
            r#"{"type":"assistant","timestamp":"2026-10-11T10:00:30Z","message":{"id":"m1"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":40000,"timestamp":"2026-10-11T10:00:40Z"}"#,
            // An interrupted turn with no recorded duration counts up to its last entry.
            r#"{"type":"user","timestamp":"2026-11-11T09:00:00Z","message":{"content":"a month later"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-11T09:00:20Z","message":{"id":"m2"}}"#,
            r#"{"type":"user","timestamp":"2026-11-11T09:00:21Z","message":{"content":"[Request interrupted by user]"}}"#,
            // An interrupted turn whose duration is recorded uses that duration.
            r#"{"type":"user","timestamp":"2026-11-11T09:30:00Z","message":{"content":"try again"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-11T09:30:05Z","message":{"id":"m4"}}"#,
            r#"{"type":"user","timestamp":"2026-11-11T09:30:06Z","message":{"content":"[Request interrupted by user]"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":7000,"timestamp":"2026-11-11T09:30:06Z"}"#,
            // A message sent mid-turn: the turn's recorded duration replaces the estimate.
            r#"{"type":"user","timestamp":"2026-11-11T10:00:00Z","message":{"content":"go"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-11T10:00:10Z","message":{"id":"m3"}}"#,
            r#"{"type":"user","timestamp":"2026-11-11T10:00:15Z","message":{"content":"also this"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":60000,"timestamp":"2026-11-11T10:01:00Z"}"#,
            r#"{"type":"user","timestamp":"2026-11-11T11:00:00Z","message":{"content":"still running"}}"#,
        ]);
        let s = r.stats();
        assert_eq!(s.busy_secs, 40.0 + 20.0 + 7.0 + 60.0);
        let open = chrono::DateTime::parse_from_rfc3339("2026-11-11T11:00:00Z").unwrap().timestamp() as f64;
        assert_eq!(s.turn_started, Some(open));
    }

    #[test]
    fn dedupes_streamed_messages_and_attributes_skills() {
        let r = reader_for(&[
            r#"{"type":"user","message":{"content":"hello"}}"#,
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":5},"content":[{"type":"text","text":"hi"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10,"output_tokens":7},"content":[{"type":"tool_use","name":"Skill","input":{"skill":"ce-plan"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"Launching skill"}]}}"#,
            r#"{"type":"user","isMeta":true,"message":{"content":[{"type":"text","text":"Base directory for this skill"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","usage":{"input_tokens":100,"output_tokens":50,"cache_read_input_tokens":1000}}}"#,
            r#"{"type":"user","message":{"content":"next prompt"}}"#,
            r#"{"type":"assistant","message":{"id":"m3","usage":{"input_tokens":1,"output_tokens":1}}}"#,
        ]);
        let s = r.stats();
        assert_eq!(s.tokens.input, 111);
        assert_eq!(s.tokens.output, 58);
        assert_eq!(s.tokens.cache_read, 1000);
        let plan = &s.skills["ce-plan"];
        assert_eq!(plan.calls, 1);
        assert_eq!(plan.tokens.total(), 1150);
        assert_eq!(s.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(s.runs.len(), 1);
        assert_eq!((s.runs[0].turns, s.runs[0].via), (1, Via::Tool));
        assert_eq!(s.context_used, Some(1));
    }

    #[test]
    fn typed_slash_skill_opens_window_but_builtins_do_not() {
        let r = reader_for(&[
            r#"{"type":"user","message":{"content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"user","message":{"content":"<command-message>review</command-message><command-name>/code-review</command-name>"}}"#,
            r#"{"type":"assistant","message":{"id":"m1","usage":{"output_tokens":9}}}"#,
        ]);
        let s = r.stats();
        assert!(!s.skills.contains_key("clear"));
        assert_eq!(s.skills["code-review"].tokens.output, 9);
    }

    #[test]
    fn records_which_skill_launched_each_agent() {
        let r = reader_for(&[
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t0","name":"Agent","input":{}}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","name":"Skill","input":{"skill":"ce-work"}}]}}"#,
            r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"tool_use","id":"t1","name":"Agent","input":{}}]}}"#,
        ]);
        let s = r.stats();
        assert_eq!(s.launches["t0"], None);
        assert_eq!(s.launches["t1"].as_deref(), Some("ce-work"));
    }

    #[test]
    fn background_agent_notification_keeps_skill_window_open() {
        let r = reader_for(&[
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","name":"Skill","input":{"skill":"ce-code-review"}}]}}"#,
            r#"{"type":"user","origin":{"kind":"task-notification"},"message":{"content":"<task-notification>\n<status>completed</status>"}}"#,
            r#"{"type":"assistant","message":{"id":"m2","usage":{"output_tokens":4},"content":[{"type":"tool_use","id":"t1","name":"Agent","input":{}}]}}"#,
        ]);
        let s = r.stats();
        assert_eq!(s.launches["t1"].as_deref(), Some("ce-code-review"));
        assert_eq!(s.skills["ce-code-review"].tokens.output, 4);
    }

    #[test]
    fn timeline_records_prompts_skills_agents_questions_and_replies() {
        let r = reader_for(&[
            r#"{"type":"user","timestamp":"2026-10-11T10:00:00Z","message":{"content":"add dark mode"}}"#,
            r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","usage":{"output_tokens":3},"content":[{"type":"text","text":"Let me look."}]}}"#,
            r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","usage":{"output_tokens":3},"content":[{"type":"tool_use","id":"t1","name":"Agent","input":{"subagent_type":"Explore","description":"Map styles","model":"haiku"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"Styles live in theme.css"}]}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","stop_reason":"tool_use","usage":{"output_tokens":2},"content":[{"type":"tool_use","id":"t2","name":"AskUserQuestion","input":{"questions":[{"question":"Which default?"}]}}]}}"#,
            r#"{"type":"user","toolUseResult":{"answers":{"Which default?":"Dark"}},"message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"answered"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m3","stop_reason":"end_turn","usage":{"output_tokens":5},"content":[{"type":"text","text":"Done: dark by default."}]}}"#,
            r#"{"type":"user","message":{"content":"<local-command-stdout>ok</local-command-stdout>"}}"#,
            r#"{"type":"user","message":{"content":"<command-message>review</command-message><command-name>/code-review</command-name><command-args>high</command-args>"}}"#,
        ]);
        let t = r.stats().timeline;
        let kinds: Vec<_> = t.iter().map(|e| e.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                EventKind::Prompt("add dark mode".into()),
                EventKind::Agent {
                    agent_type: "Explore".into(),
                    description: "Map styles".into(),
                    tool_use_id: "t1".into(),
                    model: Some("haiku".into()),
                    result: Some("Styles live in theme.css".into()),
                },
                EventKind::Question { question: "Which default?".into(), answer: Some("Dark".into()) },
                EventKind::Response("Done: dark by default.".into()),
                EventKind::Prompt("/code-review high".into()),
                EventKind::Skill(0),
            ]
        );
        assert_eq!(t[0].at.as_deref(), Some("2026-10-11T10:00:00Z"));
        assert_eq!(t[0].tokens.output, 10, "the prompt carries its whole turn's tokens");
    }

    #[test]
    fn a_long_reply_keeps_its_start_and_its_end() {
        let short = "a".repeat(MAX_REPLY);
        assert_eq!(keep_ends(&short, MAX_REPLY, MAX_REPLY), short, "a reply that fits stays whole");

        let long = format!("START{}END", "x".repeat(20_000));
        let full = long.chars().count();
        let kept = keep_ends(&long, full, MAX_REPLY);
        assert!(kept.starts_with("START") && kept.ends_with("END"));
        assert!(kept.contains(&format!("… {} characters left out …", group_digits(full - MAX_REPLY))));
        assert!(kept.chars().count() < MAX_REPLY + 50);
        assert_eq!(group_digits(8_008), "8,008");
        assert_eq!(group_digits(1_234_567), "1,234,567");
        assert_eq!(group_digits(999), "999");
    }

    #[test]
    fn a_long_reply_in_parts_counts_every_part() {
        let part = |text: &str| {
            let block = serde_json::json!({"type": "text", "text": text});
            serde_json::json!({"type": "assistant", "message": {"id": "m1", "stop_reason": "end_turn", "content": [block]}}).to_string()
        };
        let (one, two) = (format!("BEGIN{}", "a".repeat(10_000)), format!("{}FINISH", "b".repeat(10_000)));
        let r = reader_for(&[&part(&one), &part(&two)]);
        let t = r.stats().timeline;
        let [Event { kind: EventKind::Response(text), .. }] = t.as_slice() else { panic!("one reply: {t:?}") };
        assert!(text.starts_with("BEGIN") && text.ends_with("FINISH"));
        let full = one.len() + 2 + two.len();
        assert!(text.contains(&format!("… {} characters left out …", group_digits(full - MAX_REPLY))), "{}", &text[2990..3060]);
        assert_eq!(text.matches("left out").count(), 1, "the marker is not repeated");
    }

    #[test]
    fn a_long_agent_report_keeps_its_conclusion() {
        let report = format!("Findings{}Next: merge it", "x".repeat(6_000));
        let kept = clip_report(&report);
        assert!(kept.starts_with("Findings") && kept.ends_with("Next: merge it"));
        assert!(kept.contains("characters left out"));
    }

    #[test]
    fn background_agent_report_comes_from_task_notification() {
        let r = reader_for(&[
            r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"Agent","input":{"description":"Review"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Async agent launched successfully.\nagentId: a1 (internal ID)"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t2","name":"Agent","input":{"description":"Map"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"Async agent launched successfully.\nagentId: a2 (internal ID)"}]}}"#,
            r#"{"type":"user","isMeta":true,"origin":{"kind":"peer","from":"a1","body":"[Subagent hand-back] The report follows:\n  No bugs.\n  \n  1. **Done**"},"message":{"content":"<agent-message from=\"a1\">…</agent-message>"}}"#,
            r#"{"type":"user","origin":{"kind":"task-notification"},"message":{"content":"<task-notification>\n<tool-use-id>t1</tool-use-id>\n<result>This agent's report was delivered to you as a message from \"a1\".</result>\n</task-notification>"}}"#,
            r#"{"type":"user","origin":{"kind":"task-notification"},"message":{"content":"<task-notification>\n<tool-use-id>t2</tool-use-id>\n<summary>Agent \"Map\" finished</summary>\n</task-notification>"}}"#,
        ]);
        let reports: Vec<_> = r
            .stats()
            .timeline
            .into_iter()
            .map(|e| match e.kind {
                EventKind::Agent { result, .. } => result,
                other => panic!("unexpected event {other:?}"),
            })
            .collect();
        assert_eq!(reports, [Some("No bugs.\n\n1. **Done**".to_string()), Some("Agent \"Map\" finished".to_string())]);
    }

    #[test]
    fn declined_question_keeps_the_users_note() {
        let r = reader_for(&[
            r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"AskUserQuestion","input":{"questions":[{"question":"Which stack?"}]}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"The user doesn't want to proceed. To tell you how to proceed, the user said:\nUse Rust.\nMore boilerplate"}]}}"#,
        ]);
        let t = r.stats().timeline;
        assert_eq!(t[0].kind, EventKind::Question { question: "Which stack?".into(), answer: Some("(declined) Use Rust.".into()) });
    }

    #[test]
    fn subagent_reader_counts_sidechain_context() {
        let lines = [r#"{"type":"assistant","isSidechain":true,"message":{"id":"m1","usage":{"input_tokens":7,"cache_read_input_tokens":3}}}"#];
        assert_eq!(reader_for(&lines).stats().context_used, None);

        let dir = std::env::temp_dir().join(format!("jazari-sub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent-a1.jsonl");
        std::fs::write(&path, format!("{}\n", lines[0])).unwrap();
        std::fs::write(dir.join("agent-a1.meta.json"), r#"{"agentType":"Explore","description":"Map code","toolUseId":"t1"}"#).unwrap();
        let mut r = TranscriptReader::subagent(path);
        r.poll();
        let meta = subagent_meta(&dir, "a1");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(r.stats().context_used, Some(10));
        let meta = meta.unwrap();
        assert_eq!(meta.agent_type.as_deref(), Some("Explore"));
        assert_eq!(meta.description.as_deref(), Some("Map code"));
        assert_eq!(meta.tool_use_id.as_deref(), Some("t1"));
    }
}
