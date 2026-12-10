use std::collections::{BTreeMap, HashMap};
use std::ops::AddAssign;
use std::path::PathBuf;

/// Ordered by urgency: sessions that need the user sort first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Approve,
    Question,
    Error,
    Active,
    Idle,
    Ended,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Approve => "approve",
            Status::Question => "question",
            Status::Error => "error",
            Status::Active => "active",
            Status::Idle => "idle",
            Status::Ended => "ended",
        }
    }

    /// 0 while the session is at work or waiting on the user, 1 when idle, 2 once ended.
    pub fn group(self) -> u8 {
        match self {
            Status::Idle => 1,
            Status::Ended => 2,
            _ => 0,
        }
    }

    pub fn needs_user(self) -> bool {
        matches!(self, Status::Approve | Status::Question)
    }
}

/// Why a session last went idle; only a finished turn plays the done sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IdleCause {
    /// Session start or an idle notification.
    #[default]
    Other,
    /// Claude finished its turn (Stop) with no background shell left running.
    Finished,
    /// The user pressed Esc or interrupted the turn, which fires no hook.
    Interrupted,
}

/// How long a turn end with no later hook waits for a late Stop before it counts as an interrupt.
const INTERRUPT_GRACE_SECS: f64 = 2.0;

/// A subagent or teammate that has sent no hook for this long no longer counts as running work:
/// its stop may never have reached jazari.
const SILENT_WORK_SECS: f64 = 15.0 * 60.0;

/// The start of the `now` line while the main agent waits and other work still runs.
pub const WAITING: &str = "waiting for your prompt";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenUsage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

impl AddAssign for TokenUsage {
    fn add_assign(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }
}

#[derive(Clone, Debug, Default)]
pub struct SkillStat {
    pub calls: u32,
    /// Tokens of assistant turns that ran inside this skill's window (approximate).
    pub tokens: TokenUsage,
}

/// Agent id/type used for a session's main agent (as opposed to a subagent).
pub const MAIN_AGENT: &str = "main";

/// Date format for local calendar days, e.g. `2026-10-09`.
pub const DAY_FMT: &str = "%Y-%m-%d";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Claude invoked the Skill tool.
    Tool,
    /// The user typed `/skill`.
    Command,
}

impl Via {
    /// Inverse of `as_str`; anything unrecognized is treated as a tool call.
    pub fn parse(s: &str) -> Self {
        if s == "command" { Via::Command } else { Via::Tool }
    }

    /// Stored form in the usage database.
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Tool => "tool",
            Via::Command => "command",
        }
    }
}

/// One skill invocation and the tokens of the turns that ran inside its window.
#[derive(Clone, Debug)]
pub struct SkillRun {
    pub name: String,
    /// ISO-8601 UTC timestamp from the transcript.
    pub at: Option<String>,
    pub via: Via,
    pub tokens: TokenUsage,
    pub turns: u32,
}

/// What happened at one point of a session, for the history timeline.
#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    /// Something the user typed: a prompt, a `/command` or a `!` shell command.
    Prompt(String),
    /// A skill invocation; index into `TranscriptStats::runs`.
    Skill(usize),
    /// A subagent launch, with its final report once it has returned. `model` is the
    /// override the launch asked for (`sonnet`, `opus`, ...), if any.
    Agent { agent_type: String, description: String, tool_use_id: String, model: Option<String>, result: Option<String> },
    /// One AskUserQuestion question, with the user's answer once given.
    Question { question: String, answer: Option<String> },
    /// Claude's reply that ended a turn.
    Response(String),
    /// Claude Code's recap of the session, written while the user was away.
    Recap(String),
    /// A message sent to the session from jazari, and whether the session has read it.
    Message { text: String, state: MessageState },
}

/// Where a message sent from jazari is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageState {
    /// It waits for the session's next tool call, prompt or turn end.
    Waiting,
    /// A hook handed it to Claude.
    Read,
    /// It was dropped before the session read it.
    Dropped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// ISO-8601 UTC timestamp from the transcript.
    pub at: Option<String>,
    pub kind: EventKind,
    /// Tokens of the turn a prompt started; zero for other events.
    pub tokens: TokenUsage,
}

/// Token and skill figures derived from one transcript file.
#[derive(Clone, Debug, Default)]
pub struct TranscriptStats {
    pub tokens: TokenUsage,
    pub skills: BTreeMap<String, SkillStat>,
    /// Skill invocations in transcript order.
    pub runs: Vec<SkillRun>,
    /// Prompts, skills, subagents, questions and replies in transcript order.
    pub timeline: Vec<Event>,
    /// Agent/Task tool_use id -> skill whose window launched it (None outside any skill).
    pub launches: HashMap<String, Option<String>>,
    /// Prompt size of the latest API call (input + cache read + cache write).
    pub context_used: Option<u64>,
    /// Unix time of the API call `context_used` came from.
    pub context_at: Option<f64>,
    pub model: Option<String>,
    /// The name the user gave the session with `/rename`, or else Claude Code's own title.
    pub title: Option<String>,
    /// The name the user gave the session with `/rename`, if any.
    pub named: Option<String>,
    /// ISO-8601 timestamp of the first transcript entry.
    pub started: Option<String>,
    /// Seconds of finished work, idle time between turns excluded.
    pub busy_secs: f64,
    /// Unix time the turn in progress started, if one is open.
    pub turn_started: Option<f64>,
    /// Unix time the latest turn ended, interrupted or not.
    pub turn_ended_at: Option<f64>,
    /// Background shells still running, oldest first, as (unix launch time, command).
    pub background: Vec<(f64, String)>,
    /// Unix time of the latest entry that starts work without a prompt hook: a background task's
    /// notification, or a message from another agent.
    pub woke_at: Option<f64>,
    /// The agent team this session works in as a teammate, if it is one.
    pub teammate: Option<Teammate>,
}

/// A teammate of an agent team: its own Claude Code process, which its lead started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Teammate {
    /// The team's name, such as `session-bbe637fb`.
    pub team: String,
    /// The teammate's name in the team.
    pub name: String,
    /// The lead's session id, from the team's config file.
    pub lead: Option<String>,
}

impl Teammate {
    /// Whether `session` is this teammate's lead. Without the team's config file, a team that the
    /// lead made on its own spawn is named `session-` and the start of the lead's session id.
    pub fn led_by(&self, session: &str) -> bool {
        match &self.lead {
            Some(lead) => lead == session,
            None => self.team.strip_prefix("session-").is_some_and(|p| p.len() >= 8 && session.starts_with(p)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RateWindow {
    pub used_pct: f64,
    pub resets_at: Option<f64>,
}

/// What the status line last reported for a session (exact context window and rate limits).
#[derive(Clone, Debug, Default)]
pub struct StatusSnapshot {
    pub ts: f64,
    pub window: Option<u64>,
    pub used: Option<u64>,
    pub model: Option<String>,
    pub five_hour: Option<RateWindow>,
    pub seven_day: Option<RateWindow>,
    /// The account that was signed in when the status line wrote the report (`account::current`).
    /// None in reports from before jazari recorded it.
    pub account: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct ContextInfo {
    pub used: u64,
    pub window: u64,
    /// Token count at which auto-compact triggers.
    pub limit: u64,
    /// True when the window size is guessed from the model id rather than reported.
    pub estimated: bool,
}

impl ContextInfo {
    pub fn left(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    pub fn used_ratio(&self) -> f64 {
        if self.limit == 0 { 0.0 } else { self.used as f64 / self.limit as f64 }
    }
}

/// How full a gauge is: green below 60%, yellow below 85%, red above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Critical,
}

impl Level {
    pub fn of(ratio: f64) -> Self {
        match ratio {
            r if r >= 0.85 => Level::Critical,
            r if r >= 0.6 => Level::Warn,
            _ => Level::Ok,
        }
    }
}

/// Compact token count: `950`, `12.3k`, `1.2M`, `15.9B`. Each unit starts where the one below
/// would round up to `1000.0`, so 999.96k reads `1.0M`.
pub fn fmt_tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..999_950 => format!("{:.1}k", n as f64 / 1e3),
        999_950..999_950_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}B", n as f64 / 1e9),
    }
}

/// A token count in short form: `fmt_tokens`, with billions and trillions so big totals stay short, and no `.0`.
pub fn fmt_count(n: u64) -> String {
    // Each unit starts where the one below would round up to `1000.0`, so 999.96M reads 1B.
    let s = match n {
        0..999_950 => fmt_tokens(n),
        999_950..999_950_000 => format!("{:.1}M", n as f64 / 1e6),
        999_950_000..999_950_000_000 => format!("{:.1}B", n as f64 / 1e9),
        _ => format!("{:.1}T", n as f64 / 1e12),
    };
    match s.find(".0") {
        Some(i) if i + 3 == s.len() => format!("{}{}", &s[..i], &s[i + 2..]),
        _ => s,
    }
}

/// Local wall-clock time a rate-limit window resets, on a 12-hour clock: `4:30pm` today,
/// `Tue 9:00am` within the week, `Oct 21 9:00am` beyond.
pub fn fmt_reset(ts: f64) -> String {
    use chrono::{Local, TimeZone};
    let Some(t) = Local.timestamp_opt(ts as i64, 0).single() else { return "—".into() };
    let days = (t.date_naive() - Local::now().date_naive()).num_days();
    let clock = t.format("%-I:%M%P");
    match days {
        ..=0 => clock.to_string(),
        1..7 => format!("{} {clock}", t.format("%a")),
        _ => format!("{} {clock}", t.format("%b %-d")),
    }
}

/// The user's auto-compact window, from `CLAUDE_CODE_AUTO_COMPACT_WINDOW` or the
/// `autoCompactWindow` setting. Accepts `200000`, `500k`, `1M` or a bare `200` (thousands).
pub fn auto_compact_window() -> Option<u64> {
    let parse = |v: &str| -> Option<u64> {
        let v = v.trim().to_ascii_lowercase();
        let n = if let Some(k) = v.strip_suffix('k') {
            k.parse::<f64>().ok()? * 1e3
        } else if let Some(m) = v.strip_suffix('m') {
            m.parse::<f64>().ok()? * 1e6
        } else {
            let n: f64 = v.parse().ok()?;
            if n <= 1000.0 { n * 1e3 } else { n }
        };
        Some((n as u64).clamp(100_000, 1_000_000))
    };
    if let Some(v) = std::env::var("CLAUDE_CODE_AUTO_COMPACT_WINDOW").ok().and_then(|v| parse(&v)) {
        return Some(v);
    }
    let text = std::fs::read_to_string(crate::claude_dir().join("settings.json")).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
    match &settings["autoCompactWindow"] {
        serde_json::Value::Number(n) => n.as_u64().and_then(|n| parse(&n.to_string())),
        serde_json::Value::String(s) => parse(s),
        _ => None,
    }
}

/// Context used per whichever source reported most recently: the transcript's latest
/// `(used, unix time)` or the status line snapshot.
pub fn fresher_used(transcript: Option<(u64, f64)>, snap: Option<&StatusSnapshot>) -> Option<u64> {
    let from_snapshot = snap.and_then(|s| s.used.map(|u| (u, s.ts)));
    match (transcript, from_snapshot) {
        (Some(t), Some(s)) => Some(if s.1 > t.1 { s.0 } else { t.0 }),
        (t, s) => Some(t.or(s)?.0),
    }
}

/// Context fill relative to the auto-compact point, given the prompt size of the latest
/// API call. `reported_window` is the exact size from the status line, when known.
pub fn context_info(used: u64, model: Option<&str>, reported_window: Option<u64>, compact_window: Option<u64>) -> ContextInfo {
    let window = reported_window.unwrap_or_else(|| model_window(model.unwrap_or(""), used));
    let limit = match compact_window {
        Some(w) => w.min(window),
        None if window >= 1_000_000 => NATIVE_1M_COMPACT_AT,
        None => window,
    };
    ContextInfo { used, window, limit, estimated: reported_window.is_none() }
}

/// Native 1M windows compact early, at about this many tokens.
const NATIVE_1M_COMPACT_AT: u64 = 967_000;

/// Context window size implied by a model id, per the Claude Code model docs.
pub fn model_window(model: &str, used: u64) -> u64 {
    let m = model.to_ascii_lowercase();
    let version = |family: &str| -> Option<(u32, u32)> {
        let rest = &m[m.find(family)? + family.len()..];
        let mut nums = rest.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty() && p.len() <= 2);
        Some((nums.next()?.parse().ok()?, nums.next().and_then(|n| n.parse().ok()).unwrap_or(0)))
    };
    let native_1m = m.contains("[1m]")
        || m.contains("fable")
        || version("sonnet-").is_some_and(|(maj, _)| maj >= 5)
        || version("haiku-").is_some_and(|(maj, _)| maj >= 5)
        || version("opus-").is_some_and(|(maj, min)| maj >= 5 || (maj == 4 && min >= 7));
    if native_1m || used > 200_000 { 1_000_000 } else { 200_000 }
}

#[derive(Clone, Debug, Default)]
pub struct Subagent {
    pub agent_type: String,
    /// The task description it was launched with.
    pub description: String,
    /// Id of the Agent tool call that launched it.
    pub tool_use_id: Option<String>,
    /// Whether its `.meta.json` has been read; it can appear after the transcript does.
    pub meta_loaded: bool,
    pub running: bool,
    /// Unix time of its latest hook.
    pub last_seen: f64,
    pub stats: TranscriptStats,
}

impl Subagent {
    /// Context fill relative to the auto-compact point, from its own transcript.
    pub fn context(&self, compact_window: Option<u64>) -> Option<ContextInfo> {
        let used = self.stats.context_used?;
        Some(context_info(used, self.stats.model.as_deref(), None, compact_window))
    }
}

/// One event of a session's history, with the agent and transcript it came from.
pub struct TimelineEntry<'a> {
    pub agent: &'a str,
    /// The agent's transcript figures, which a `Skill` event indexes into.
    pub stats: &'a TranscriptStats,
    pub event: &'a Event,
}

impl TimelineEntry<'_> {
    pub fn skill_run(&self) -> Option<&SkillRun> {
        match self.event.kind {
            EventKind::Skill(i) => self.stats.runs.get(i),
            _ => None,
        }
    }
}

/// Who runs a session.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Origin {
    /// Claude Code that the user started.
    #[default]
    You,
    /// A worker of `jazari build supervisor`: headless `claude -p` in a product's container, for one task.
    Worker(Worker),
    /// jazari's team for one product: the row that stands for all of the product's workers.
    Team(Team),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Worker {
    pub product: String,
    pub task: i64,
    pub role: String,
    pub title: String,
}

/// A product's team: its roles, what they work on, and the tasks that wait.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Team {
    pub product: String,
    /// The run the row shows: the newest working run, else the newest run that waits for the
    /// founder. Its session id, in the dashboard's sessions.
    pub lead: Option<String>,
    /// Each role that has run or runs now, working roles first.
    pub roles: Vec<Role>,
    /// Tasks that wait for a worker, in the order the store lists them.
    pub queued: Vec<TeamTask>,
    /// Tasks that wait for the founder or are stuck.
    pub blocked: Vec<TeamTask>,
}

impl Team {
    /// Whether a worker of the team works now.
    pub fn working(&self) -> bool {
        self.roles.iter().any(|r| r.active)
    }

    /// The first task that waits for the founder's answer or approval.
    pub fn waiting(&self) -> Option<&TeamTask> {
        self.blocked.iter().find(|t| t.waits)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Role {
    pub name: String,
    /// A run of this role works now.
    pub active: bool,
    /// The task it works on now, else the task it worked on last.
    pub task: Option<TeamTask>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TeamTask {
    pub id: i64,
    pub role: String,
    pub title: String,
    /// The task's status in jazari's store, such as `queued`, `running` or `done`.
    pub status: String,
    /// For a blocked task: what it waits for.
    pub note: String,
    /// It waits for the founder's answer or approval.
    pub waits: bool,
}

/// A role's name to show; a run whose task is not in jazari's store has none.
pub fn role_name(name: &str) -> &str {
    if name.is_empty() { "a worker" } else { name }
}

/// A group of the session list: the user's own sessions come first, then jazari's workers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    You,
    Jazari,
}

impl Group {
    pub fn of(s: &Session) -> Group {
        if s.origin == Origin::You { Group::You } else { Group::Jazari }
    }

    /// The group header's name.
    pub fn name(self) -> &'static str {
        match self {
            Group::You => "Your sessions",
            Group::Jazari => "jazari",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub origin: Origin,
    pub cwd: String,
    pub transcript_path: Option<PathBuf>,
    pub status: Status,
    pub status_since: f64,
    /// When jazari first saw the session; a stable tie-breaker for sorting.
    pub started: f64,
    pub last_event: f64,
    /// Time of the latest hook event from the main agent (not a subagent).
    pub last_hook: f64,
    pub idle_cause: IdleCause,
    /// True after the main agent's Stop or SessionStart until its next hook: the turn closed with a
    /// hook, so a transcript turn end landing just after it is not an interrupt.
    pub stopped: bool,
    /// Time of the latest SessionStart from a new process (not a compaction); background shells
    /// launched before it belonged to an earlier process and never report finishing.
    pub run_started: f64,
    /// What the session is doing right now, e.g. "Bash: cargo test".
    pub detail: String,
    pub permission_mode: Option<String>,
    pub model: Option<String>,
    pub title: Option<String>,
    pub pid: Option<u32>,
    /// Why jazari's guard stopped the session and how to resume it, until it is resumed.
    pub halted: Option<String>,
    /// The command check's latest finding in this turn, e.g. "asked (download-exec): …".
    pub flag: Option<String>,
    /// The latest status line the session posted with `jazari watch say`.
    pub said: Option<String>,
    /// The prompts and skills jazari started the session with after a handoff: key, then the
    /// reason when a model added it.
    pub launch_set: Vec<(String, Option<String>)>,
    /// Messages queued with `jazari watch tell` that the session hasn't picked up yet.
    pub waiting: usize,
    /// Messages sent from jazari, oldest first. They come from jazari's event log, so the history
    /// shows them; a hook hands them to Claude as context, which the transcript does not show.
    pub messages: Vec<Event>,
    /// A stop request from jazari waits for the session's next tool call.
    pub stop_requested: bool,
    /// The usage window that stopped the session, until it is resumed, gets a new prompt, is
    /// stopped from jazari or ends.
    pub limit_stop: Option<crate::usage_guard::LimitStop>,
    /// What became of the stop after the reset, until the next prompt.
    pub limit_resumed: Option<crate::after_reset::Done>,
    /// What jazari will do for the stop after the reset. It counts only while the session waits
    /// on that same stop ([`Session::resume_plan`]).
    pub limit_plan: Option<crate::after_reset::Plan>,
    pub subagents: BTreeMap<String, Subagent>,
    /// Names of the teammates that work now: separate sessions that this one started as their lead.
    pub teammates: Vec<String>,
    /// True while the session shows ACTIVE only because work it started still runs (or a follow-up
    /// turn without a hook does), although its main agent waits for a prompt.
    pub held: bool,
    /// When that work was last seen running.
    work_seen: f64,
    /// The first line of the Bash command that waits for approval, while one does.
    pub approve_command: Option<String>,
    pub stats: TranscriptStats,
    pub snapshot: Option<StatusSnapshot>,
}

impl Session {
    pub fn new(id: &str, ts: f64) -> Self {
        Self {
            id: id.to_string(),
            origin: Origin::You,
            cwd: String::new(),
            transcript_path: None,
            status: Status::Idle,
            status_since: ts,
            started: ts,
            last_event: ts,
            last_hook: ts,
            idle_cause: IdleCause::Other,
            stopped: false,
            run_started: 0.0,
            detail: String::new(),
            permission_mode: None,
            model: None,
            title: None,
            pid: None,
            halted: None,
            flag: None,
            said: None,
            launch_set: Vec::new(),
            waiting: 0,
            messages: Vec::new(),
            stop_requested: false,
            limit_stop: None,
            limit_resumed: None,
            limit_plan: None,
            subagents: BTreeMap::new(),
            teammates: Vec::new(),
            held: false,
            work_seen: 0.0,
            approve_command: None,
            stats: TranscriptStats::default(),
            snapshot: None,
        }
    }

    pub fn set_status(&mut self, status: Status, ts: f64) {
        if self.status != status {
            self.status = status;
            self.status_since = ts;
        }
    }

    pub fn set_idle(&mut self, cause: IdleCause, ts: f64) {
        self.set_status(Status::Idle, ts);
        self.idle_cause = cause;
    }

    /// Corrects the hook-driven status with what only the transcript knows: a turn that ended
    /// without a Stop was interrupted. While the main agent waits for a prompt, work it started
    /// keeps the session ACTIVE: teammates, subagents and background shells. Call it through
    /// [`reconcile_all`], which tells each lead which of its teammates work.
    pub fn reconcile(&mut self, now: f64) {
        // A worker sends no hooks: its status comes from jazari's task store.
        if self.status == Status::Ended || self.worker().is_some() {
            return;
        }
        // Only a status entered before the turn ended can be its interruption: the transcript's turn
        // end lands just after Stop, so later background-agent work or approvals are not undone.
        let interrupted = !self.stopped && self.stats.turn_ended_at.is_some_and(|t| {
            t > self.last_hook && self.status_since <= t && now - t >= INTERRUPT_GRACE_SECS
        });
        // A session kept active by background work has no hook newer than its last turn end.
        let waiting = self.status.needs_user() || (self.status == Status::Active && !self.held);
        if interrupted && waiting {
            self.set_idle(IdleCause::Interrupted, now);
            self.detail.clear();
            // Esc stops the subagents of the turn, which may send no SubagentStop. A background
            // agent that goes on sends hooks after the turn's end, and its next hook marks it running.
            let end = self.stats.turn_ended_at.unwrap_or(now);
            for a in self.subagents.values_mut().filter(|a| a.last_seen <= end) {
                a.running = false;
            }
        }
        let work = self.work(now);
        if work.is_some() {
            self.work_seen = now;
        }
        // Subagent hooks after the main agent's Stop make the session active, but the main agent
        // still waits.
        let agents_after_stop = self.stopped && self.last_event > self.last_hook && self.status == Status::Active;
        if !(self.status == Status::Idle || self.held || agents_after_stop) || !matches!(self.status, Status::Idle | Status::Active) {
            return;
        }
        // A task notification or a message from another agent starts a turn that sends no
        // UserPromptSubmit; its Stop comes later.
        let woke = self.stats.woke_at.is_some_and(|t| t > self.last_hook && self.stats.turn_ended_at.is_none_or(|end| t > end));
        if work.is_some() || woke {
            self.held = true;
            self.set_status(Status::Active, now);
            self.detail = match (work, woke) {
                (Some(w), true) => format!("working · {w}"),
                (Some(w), false) => format!("{WAITING} · {w}"),
                (None, _) => String::new(),
            };
        } else if self.status == Status::Active && now - self.work_seen >= INTERRUPT_GRACE_SECS && now - self.last_event >= INTERRUPT_GRACE_SECS {
            // The last work ended and the hooks settled: the session is done.
            self.held = false;
            self.set_idle(IdleCause::Finished, now);
            self.detail.clear();
        }
    }

    /// What still runs that this session started, for its `now` line: teammates and subagents
    /// that work, then background shells. None when nothing runs.
    pub fn work(&self, now: f64) -> Option<String> {
        let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let agents = self.subagents.values().filter(|a| a.running && now - a.last_seen < SILENT_WORK_SECS).count();
        let mut parts = Vec::new();
        match (self.teammates.len(), agents) {
            (0, 0) => {}
            (t, 0) => parts.push(format!("{} running", count(t, "teammate"))),
            (0, a) => parts.push(format!("{} running", count(a, "subagent"))),
            (t, a) => parts.push(format!("{} and {} running", count(t, "teammate"), count(a, "subagent"))),
        }
        let shells: Vec<&str> = self.shells().collect();
        match shells.as_slice() {
            [] => {}
            [one] => parts.push(format!("background shell: {one}")),
            [first, rest @ ..] => parts.push(format!("background shells: {first} +{}", rest.len())),
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// Background shells this process launched that are still running, oldest first.
    fn shells(&self) -> impl Iterator<Item = &str> {
        self.stats.background.iter().filter(|(launched, _)| *launched >= self.run_started).map(|(_, cmd)| cmd.as_str())
    }

    /// Time spent working across the whole session, including earlier runs of a resumed one.
    /// Idle time between turns doesn't count; the turn in progress counts while it runs.
    pub fn running_secs(&self, now: f64) -> f64 {
        let live = match (self.status, self.stats.turn_started) {
            (Status::Idle | Status::Ended, _) | (_, None) => 0.0,
            (_, Some(start)) => (now - start).max(0.0),
        };
        self.stats.busy_secs + live
    }

    /// The stop at the usage limit that the session waits on: the turn that the stop came in ended
    /// with a Stop hook, and no hook of the main agent came after it. A subagent's hook after the
    /// Stop shows the session ACTIVE, but its main agent still waits. An interrupt (Esc) fires no
    /// Stop, so a session that the user stopped never waits here.
    pub fn waits_for_reset(&self) -> Option<&crate::usage_guard::LimitStop> {
        let stop = self.limit_stop.as_ref()?;
        let waits = self.stopped
            && matches!(self.status, Status::Idle | Status::Active)
            && self.idle_cause == IdleCause::Finished
            && self.last_hook >= stop.at;
        waits.then_some(stop)
    }

    /// What jazari will do after the reset for the stop that the session waits on.
    pub fn resume_plan(&self) -> Option<&crate::after_reset::Plan> {
        let stop = self.waits_for_reset()?;
        self.limit_plan.as_ref().filter(|p| p.stop.same_window(stop))
    }

    /// The jazari worker behind the session, if a worker runs it.
    pub fn worker(&self) -> Option<&Worker> {
        match &self.origin {
            Origin::Worker(w) => Some(w),
            Origin::You | Origin::Team(_) => None,
        }
    }

    /// The team behind the row, if the row stands for a product's team.
    pub fn team(&self) -> Option<&Team> {
        match &self.origin {
            Origin::Team(t) => Some(t),
            _ => None,
        }
    }

    /// Whether the session works now. A team works while any of its workers does, even when the
    /// row shows that a task waits for the founder.
    pub fn working(&self) -> bool {
        self.status == Status::Active || self.team().is_some_and(Team::working)
    }

    pub fn project(&self) -> String {
        if let Some(w) = self.worker() {
            return w.product.clone();
        }
        if let Some(t) = self.team() {
            return t.product.clone();
        }
        std::path::Path::new(&self.cwd)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.id.chars().take(8).collect())
    }

    /// The session's name: its title from Claude Code, else the start of its id.
    pub fn name(&self) -> String {
        self.title_text()
            .unwrap_or_else(|| format!("session {}", self.id.chars().take(8).collect::<String>()))
    }

    fn title_text(&self) -> Option<String> {
        if let Some(w) = self.worker() {
            return Some(if w.title.is_empty() { format!("task #{}", w.task) } else { format!("#{} {}", w.task, w.title) });
        }
        if let Some(t) = self.team() {
            return Some(format!("{} team", t.product));
        }
        // A `/rename` reaches the transcript at once, and the hooks' title only with the next event,
        // so the transcript's name is never older than the hooks' title.
        self.stats.named.clone().or_else(|| self.title.clone()).or_else(|| self.stats.title.clone()).filter(|t| !t.trim().is_empty())
    }

    /// The session as `y` copies it: its title in quotes and its full id, so a pasted reference
    /// shows which session it names and where the name ends in a sentence. Just the id when the
    /// session has no title yet.
    pub fn mention(&self) -> String {
        match self.title_text() {
            Some(title) => format!("\"{title}\" ({})", self.id),
            None => self.id.clone(),
        }
    }

    /// Main agent plus all subagents.
    pub fn total_tokens(&self) -> TokenUsage {
        let mut t = self.stats.tokens;
        for a in self.subagents.values() {
            t += a.stats.tokens;
        }
        t
    }

    /// Context fill relative to the auto-compact point. `compact_window` is the
    /// user's `autoCompactWindow` setting, if any.
    pub fn context(&self, compact_window: Option<u64>) -> Option<ContextInfo> {
        let snap = self.snapshot.as_ref();
        let from_transcript = self.stats.context_used.map(|u| (u, self.stats.context_at.unwrap_or(0.0)));
        let used = fresher_used(from_transcript, snap)?;
        let model = snap.and_then(|s| s.model.clone()).or(self.model.clone()).or(self.stats.model.clone());
        Some(context_info(used, model.as_deref(), snap.and_then(|s| s.window), compact_window))
    }

    /// The session's history, oldest first, each event with the agent that produced it.
    /// Subagents contribute their skills and questions; their prompts and replies are
    /// already on the main agent's launch event.
    pub fn timeline(&self) -> Vec<TimelineEntry<'_>> {
        let mut list: Vec<TimelineEntry> = self
            .stats
            .timeline
            .iter()
            .chain(&self.messages)
            .map(|event| TimelineEntry { agent: MAIN_AGENT, stats: &self.stats, event })
            .collect();
        for a in self.subagents.values() {
            list.extend(
                a.stats
                    .timeline
                    .iter()
                    .filter(|e| matches!(e.kind, EventKind::Skill(_) | EventKind::Question { .. }))
                    .map(|event| TimelineEntry { agent: &a.agent_type, stats: &a.stats, event }),
            );
        }
        list.sort_by(|a, b| a.event.at.cmp(&b.event.at));
        list
    }

    /// The main agent's latest reply: what it wrote when its last turn ended, usually its report.
    pub fn last_reply(&self) -> Option<&Event> {
        self.stats.timeline.iter().rev().find(|e| matches!(e.kind, EventKind::Response(_)))
    }

    /// The subagent an Agent tool call launched.
    pub fn subagent_for(&self, tool_use_id: &str) -> Option<&Subagent> {
        self.subagents.values().find(|a| a.tool_use_id.as_deref() == Some(tool_use_id))
    }

    /// Subagents oldest first, each with the skill whose window launched it. Nested
    /// subagents are launched from another subagent's transcript, so all are searched.
    pub fn subagents_by_start(&self) -> Vec<(&Subagent, Option<&str>)> {
        let mut list: Vec<(&Subagent, Option<&str>)> = self
            .subagents
            .values()
            .map(|a| {
                let skill = a.tool_use_id.as_deref().and_then(|id| {
                    std::iter::once(&self.stats)
                        .chain(self.subagents.values().map(|o| &o.stats))
                        .find_map(|st| st.launches.get(id))
                        .and_then(|s| s.as_deref())
                });
                (a, skill)
            })
            .collect();
        // Not-yet-written transcripts have no start time; keep them last.
        list.sort_by(|a, b| match (&a.0.stats.started, &b.0.stats.started) {
            (Some(x), Some(y)) => x.cmp(y),
            (x, y) => y.is_some().cmp(&x.is_some()),
        });
        list
    }

    /// Skills across the main agent and its subagents, by name.
    pub fn all_skills(&self) -> BTreeMap<String, SkillStat> {
        let mut out = self.stats.skills.clone();
        for a in self.subagents.values() {
            for (name, s) in &a.stats.skills {
                let e = out.entry(name.clone()).or_default();
                e.calls += s.calls;
                e.tokens += s.tokens;
            }
        }
        out
    }
}

/// A child process of a Claude Code process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChildProcess {
    /// Unix time it started, in whole seconds.
    pub started: f64,
    /// Its command line.
    pub cmd: String,
}

impl Session {
    /// Whether the Bash command that waits for approval runs now in one of `children`. Claude Code
    /// runs an approved command in a shell that sources its shell snapshot and contains the command.
    /// Hooks can rewrite a command, for example with a prefix, so each word of the command's first
    /// line must be a word of the shell's command line. A word with a single quote is skipped,
    /// because the shell's command line escapes it. When no word is left, the match is unsure, and
    /// the prompt stays: a false ACTIVE would hide a prompt that waits for the user.
    fn runs_approved_command(&self, children: &[ChildProcess]) -> bool {
        let Some(command) = &self.approve_command else { return false };
        // A summary cut at its end loses part of its last word.
        let (text, cut) = match command.strip_suffix('…') {
            Some(t) => (t, true),
            None => (command.as_str(), false),
        };
        let mut words: Vec<&str> = text.split_whitespace().collect();
        if cut {
            words.pop();
        }
        words.retain(|w| !w.contains('\''));
        let bare = |w: &str| w.trim_matches(|c| c == '\'' || c == '"').to_string();
        let words: Vec<String> = words.into_iter().map(bare).filter(|w| !w.is_empty()).collect();
        !words.is_empty()
            && children.iter().any(|c| {
                let shell: std::collections::HashSet<String> = c.cmd.split_whitespace().map(bare).collect();
                c.started >= self.status_since.floor() && c.cmd.contains("shell-snapshots") && words.iter().all(|w| shell.contains(w))
            })
    }
}

/// Pids of the Claude Code processes whose session waits for approval of a Bash command.
pub fn awaiting_bash_approval(sessions: &HashMap<String, Session>) -> Vec<u32> {
    sessions.values().filter(|s| s.status == Status::Approve && s.approve_command.is_some()).filter_map(|s| s.pid).collect()
}

/// Claude Code fires no hook between an approval at the terminal and the end of the tool. An
/// approved Bash command runs in a shell that Claude Code starts as its own child, so that shell
/// shows the approval at once. `children` lists the child processes of a Claude Code pid.
pub fn mark_approved(sessions: &mut HashMap<String, Session>, children: impl Fn(u32) -> Vec<ChildProcess>, now: f64) {
    for s in sessions.values_mut().filter(|s| s.status == Status::Approve) {
        if let Some(pid) = s.pid
            && s.runs_approved_command(&children(pid))
        {
            s.approve_command = None;
            s.set_status(Status::Active, now);
        }
    }
}

/// Reconciles every session's status. An agent team's teammate is its own Claude Code session, and
/// its lead counts it as running work while it works. So teammates go first, then their leads.
/// A teammate whose process is gone has ended, and one that has sent no hook for a long time
/// no longer counts.
pub fn reconcile_all(sessions: &mut HashMap<String, Session>, now: f64) {
    for s in sessions.values_mut().filter(|s| s.stats.teammate.is_some()) {
        s.reconcile(now);
    }
    let working: Vec<&Teammate> = sessions
        .values()
        .filter(|s| s.status.group() == 0 && now - s.last_event < SILENT_WORK_SECS)
        .filter_map(|s| s.stats.teammate.as_ref())
        .collect();
    let mut teammates: HashMap<String, Vec<String>> = HashMap::new();
    for id in sessions.keys() {
        let mut names: Vec<String> = working.iter().filter(|t| t.led_by(id)).map(|t| t.name.clone()).collect();
        if !names.is_empty() {
            names.sort();
            teammates.insert(id.clone(), names);
        }
    }
    for s in sessions.values_mut().filter(|s| s.stats.teammate.is_none()) {
        s.teammates = teammates.remove(&s.id).unwrap_or_default();
        s.reconcile(now);
    }
}

/// Column the live session list is sorted by; `s` cycles through them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    /// Sessions at work (active or waiting on the user) on top, the rest below; each group keeps
    /// first-seen order, so rows don't move as sessions send events.
    #[default]
    Status,
    /// Alphabetical; stays put while sessions work, which keeps selection steady.
    Project,
    /// Least context left first.
    Context,
    /// Least time worked first.
    Age,
    /// Most tokens first.
    Tokens,
}

impl SortKey {
    pub fn next(self) -> Self {
        match self {
            SortKey::Status => SortKey::Project,
            SortKey::Project => SortKey::Context,
            SortKey::Context => SortKey::Age,
            SortKey::Age => SortKey::Tokens,
            SortKey::Tokens => SortKey::Status,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Status => "status",
            SortKey::Project => "project",
            SortKey::Context => "context",
            SortKey::Age => "time",
            SortKey::Tokens => "tokens",
        }
    }
}

/// Sorts sessions by `key` (reversed if asked). Sessions without a context reading
/// always go last; ties fall back to first-seen order so rows don't shuffle.
pub fn sort_sessions(list: &mut [&Session], key: SortKey, reversed: bool, compact_window: Option<u64>) {
    let left = |s: &Session| s.context(compact_window).map(|c| c.left());
    let now = crate::now();
    list.sort_by(|a, b| {
        let ord = match key {
            SortKey::Status => a.status.group().cmp(&b.status.group()),
            SortKey::Project => a.project().to_lowercase().cmp(&b.project().to_lowercase()),
            SortKey::Context => match (left(a), left(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (x, y) => x.is_none().cmp(&y.is_none()),
            },
            SortKey::Age => a.running_secs(now).total_cmp(&b.running_secs(now)),
            SortKey::Tokens => b.total_tokens().total().cmp(&a.total_tokens().total()),
        };
        let unknown_last = key == SortKey::Context && left(a).is_none() != left(b).is_none();
        let ord = if reversed && !unknown_last { ord.reverse() } else { ord };
        ord.then(a.started.total_cmp(&b.started)).then_with(|| a.id.cmp(&b.id))
    });
}

/// Puts the user's own sessions before jazari's workers. The sort is stable, so each group keeps
/// the order [`sort_sessions`] gave it.
pub fn group_sessions(list: &mut [&Session]) {
    list.sort_by_key(|s| Group::of(s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_switch_to_billions_and_trillions() {
        assert_eq!(fmt_count(0), "0");
        assert_eq!(fmt_count(11_300_000), "11.3M");
        assert_eq!(fmt_tokens(15_876_300_000), "15.9B");
        assert_eq!(fmt_tokens(999_960), "1.0M");
        assert_eq!(fmt_count(344_000_000), "344M");
        assert_eq!(fmt_count(2_000), "2k");
        assert_eq!(fmt_count(10_050_000), "10.1M");
        assert_eq!(fmt_count(12_300_000_000), "12.3B");
        assert_eq!(fmt_count(4_200_000_000_000), "4.2T");
        assert_eq!(fmt_count(999_960), "1M", "no 1000k");
        assert_eq!(fmt_count(999_960_000), "1B", "no 1000M");
        assert_eq!(fmt_count(999_960_000_000), "1T", "no 1000B");
        assert_eq!(fmt_count(999_900), "999.9k");
    }

    #[test]
    fn reset_times_use_a_12_hour_clock() {
        use chrono::{Local, TimeZone};
        let today = Local::now().date_naive();
        let at = |days: i64, h: u32, m: u32| Local.from_local_datetime(&(today + chrono::Days::new(days as u64)).and_hms_opt(h, m, 0).unwrap()).unwrap().timestamp() as f64;
        assert_eq!(fmt_reset(at(0, 16, 30)), "4:30pm");
        assert_eq!(fmt_reset(at(0, 0, 5)), "12:05am");
        let tue = Local.timestamp_opt(at(2, 9, 0) as i64, 0).unwrap().format("%a").to_string();
        assert_eq!(fmt_reset(at(2, 9, 0)), format!("{tue} 9:00am"));
        assert!(fmt_reset(at(20, 12, 0)).ends_with(" 12:00pm"));
    }

    #[test]
    fn model_windows() {
        assert_eq!(model_window("claude-opus-5-5", 0), 1_000_000);
        assert_eq!(model_window("claude-opus-4-7", 0), 1_000_000);
        assert_eq!(model_window("claude-opus-4-6", 0), 200_000);
        assert_eq!(model_window("claude-opus-4-6[1m]", 0), 1_000_000);
        assert_eq!(model_window("claude-sonnet-4-5-20250929", 0), 200_000);
        assert_eq!(model_window("claude-sonnet-4-5-20250929", 250_000), 1_000_000);
        assert_eq!(model_window("claude-fable-5-1", 0), 1_000_000);
        assert_eq!(model_window("claude-haiku-4-5", 0), 200_000);
    }

    #[test]
    fn compact_limit() {
        let mut s = Session::new("s", 0.0);
        s.stats.context_used = Some(500_000);
        s.model = Some("claude-opus-5-5".into());
        let c = s.context(None).unwrap();
        assert_eq!((c.window, c.limit, c.left()), (1_000_000, 967_000, 467_000));
        assert!(c.estimated);
        assert_eq!(s.context(Some(600_000)).unwrap().limit, 600_000);
        s.snapshot = Some(StatusSnapshot { window: Some(200_000), ..Default::default() });
        let c = s.context(None).unwrap();
        assert_eq!((c.limit, c.left(), c.estimated), (200_000, 0, false));
    }

    #[test]
    fn sorting() {
        let mk = |id: &str, cwd: &str, status: Status, started: f64, used: Option<u64>| {
            let mut s = Session::new(id, started);
            s.cwd = cwd.into();
            s.status = status;
            s.model = Some("claude-haiku-4-5".into());
            s.stats.context_used = used;
            s
        };
        let a = mk("a", "/x/beta", Status::Idle, 1.0, Some(50_000));
        let b = mk("b", "/x/Alpha", Status::Approve, 2.0, None);
        let c = mk("c", "/x/gamma", Status::Active, 3.0, Some(150_000));
        let order = |key, reversed| {
            let mut list = vec![&a, &b, &c];
            sort_sessions(&mut list, key, reversed, None);
            list.iter().map(|s| s.id.as_str()).collect::<String>()
        };
        assert_eq!(order(SortKey::Status, false), "bca");
        // Newer events don't reorder a group: first-seen order holds.
        let (mut d, mut e) = (mk("d", "/x/d", Status::Idle, 4.0, None), mk("e", "/x/e", Status::Active, 5.0, None));
        d.last_event = 100.0;
        e.last_event = 1.0;
        let mut list = vec![&d, &a, &e, &b, &c];
        sort_sessions(&mut list, SortKey::Status, false, None);
        assert_eq!(list.iter().map(|s| s.id.as_str()).collect::<String>(), "bcead");
        assert_eq!(order(SortKey::Project, false), "bac", "case-insensitive");
        assert_eq!(order(SortKey::Project, true), "cab");
        assert_eq!(order(SortKey::Context, false), "cab", "least left first, unknown last");
        assert_eq!(order(SortKey::Context, true), "acb", "unknown stays last when reversed");
        assert_eq!(order(SortKey::Tokens, false), "abc", "ties keep first-seen order");
        assert_eq!(order(SortKey::Age, false), "abc", "ties keep first-seen order");
    }

    #[test]
    fn running_time_counts_only_work() {
        let mut s = Session::new("s", 0.0);
        s.stats.busy_secs = 100.0;
        s.stats.turn_started = Some(1_000.0);
        s.set_status(Status::Active, 1_000.0);
        assert_eq!(s.running_secs(1_030.0), 130.0, "the turn in progress counts live");
        s.set_status(Status::Approve, 1_030.0);
        assert_eq!(s.running_secs(1_050.0), 150.0);
        for idle in [Status::Idle, Status::Ended] {
            s.set_status(idle, 1_060.0);
            assert_eq!(s.running_secs(9_999.0), 100.0, "{idle:?} adds nothing");
        }
    }

    /// A session in `status` since the hook at `hook`, whose transcript recorded a turn end at `ended`.
    fn reconciling(status: Status, hook: f64, ended: Option<f64>, background: &[&str]) -> Session {
        let mut s = Session::new("s", 0.0);
        s.set_status(status, hook);
        s.last_hook = hook;
        s.stats.turn_ended_at = ended;
        s.stats.background = background.iter().map(|b| (hook, b.to_string())).collect();
        s
    }

    #[test]
    fn mention_names_the_session_with_its_id() {
        let mut s = Session::new("1234abcd-ef", 0.0);
        assert_eq!(s.mention(), "1234abcd-ef");
        s.title = Some("fix login".into());
        assert_eq!(s.mention(), "\"fix login\" (1234abcd-ef)");
    }

    #[test]
    fn interrupts_go_idle_after_a_grace_period() {
        for status in [Status::Question, Status::Approve, Status::Active] {
            let mut s = reconciling(status, 10.0, Some(12.0), &[]);
            s.reconcile(13.0);
            assert_eq!(s.status, status, "{status:?}: within the grace period, Stop may still arrive");
            s.reconcile(15.0);
            assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Interrupted), "{status:?}");
        }
        // A turn end from before the latest hook belongs to an earlier turn.
        let mut s = reconciling(Status::Active, 13.0, Some(12.0), &[]);
        s.reconcile(20.0);
        assert_eq!(s.status, Status::Active);
        // Ended sessions are left alone.
        let mut s = reconciling(Status::Ended, 10.0, Some(12.0), &["cargo build"]);
        s.reconcile(20.0);
        assert_eq!(s.status, Status::Ended);
    }

    #[test]
    fn background_shells_keep_a_session_active() {
        let mut s = reconciling(Status::Idle, 10.0, Some(10.0), &["cargo build", "npm test"]);
        s.idle_cause = IdleCause::Finished;
        s.reconcile(11.0);
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "waiting for your prompt · background shells: cargo build +1"));
        // It stays active while they run, even though the turn ended without a later hook.
        s.reconcile(30.0);
        assert_eq!(s.status, Status::Active);
        // Escaping a question while a shell runs still leaves the question, then shows the shell.
        let mut s = reconciling(Status::Question, 10.0, Some(12.0), &["cargo build"]);
        s.reconcile(15.0);
        assert_eq!(s.status, Status::Active);
        assert_eq!(s.idle_cause, IdleCause::Interrupted);
    }

    #[test]
    fn subagents_link_to_launching_skill() {
        let mut s = Session::new("s", 0.0);
        s.stats.launches.insert("t1".into(), Some("ce-work".into()));
        s.stats.launches.insert("t2".into(), None);
        let agent = |tool: &str, started: Option<&str>| {
            let mut a = Subagent { tool_use_id: Some(tool.into()), ..Default::default() };
            a.stats.started = started.map(str::to_string);
            a
        };
        s.subagents.insert("a".into(), agent("t2", Some("2026-10-11T10:05:00Z")));
        s.subagents.insert("b".into(), agent("t1", Some("2026-10-11T10:00:00Z")));
        s.subagents.insert("c".into(), agent("t3", None));
        // A nested subagent, launched from inside subagent "b" while it ran ce-debug.
        s.subagents.get_mut("b").unwrap().stats.launches.insert("t3".into(), Some("ce-debug".into()));

        let list: Vec<_> = s.subagents_by_start().into_iter().map(|(a, k)| (a.tool_use_id.clone().unwrap(), k)).collect();
        assert_eq!(
            list,
            [("t1".to_string(), Some("ce-work")), ("t2".to_string(), None), ("t3".to_string(), Some("ce-debug"))]
        );
    }

    #[test]
    fn subagent_context_uses_its_own_model() {
        let mut a = Subagent::default();
        assert!(a.context(None).is_none());
        a.stats.context_used = Some(50_000);
        a.stats.model = Some("claude-haiku-4-5".into());
        let ctx = a.context(None).unwrap();
        assert_eq!((ctx.limit, ctx.left()), (200_000, 150_000));
    }
}
