//! The dashboard's settings view (`,`): jazari's settings grouped by area, each with its current
//! value and a line about what it does.
//!
//! A session can type keys into the dashboard, so a change that turns a protection off or makes it
//! looser first asks for Touch ID or the Mac password, which a session cannot pass. A change that
//! keeps jazari as safe, or makes it safer, is saved at once. Settings that only the user may
//! change, from a terminal outside Claude Code, are shown with the command to run. Writes run on a
//! worker thread that reports through a channel read in `tick()`.
//!
//! The Claude token and Telegram rows open small forms: one saves a token with the typing hidden,
//! one chooses the token or bot in use, and one pairs a Telegram chat. They run the same code as
//! `jazari build claude|telegram`, and they ask for Touch ID or the password where that command
//! does. A pasted token is never drawn and never put in a message.

use crate::jazari::accounts::AccountCmd;
use crate::rules::Choice;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// The current value of every setting the view shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub alerts: bool,
    /// The mouse wheel scrolls the dashboard; off, a drag selects text.
    pub mouse_wheel: bool,
    pub launch_mode: Choice,
    pub command_check: bool,
    pub osv: bool,
    pub scanner: Option<String>,
    pub disk_guard: bool,
    pub resources_guard: bool,
    pub paused: bool,
    pub warn: Option<u32>,
    pub block: Option<u32>,
    pub usage_warn: Option<u32>,
    pub usage_block: Option<u32>,
    /// Points of a usage window kept for the handoff.
    pub usage_reserve: u32,
    pub usage_resume: bool,
    pub handoff_pick: bool,
    pub handoff_close: bool,
    pub skill_check: bool,
    pub auto_clean: bool,
    pub auto_clean_b: bool,
    /// The disk level at which automatic cleanup starts: warning, or the earlier notice.
    pub auto_clean_from: crate::disk::Level,
    pub focus_auto: bool,
    pub answer_on: bool,
    pub answer_wait: u64,
    /// Days of usage history to keep; 0 keeps it forever, None is the default.
    pub retention: Option<u64>,
    pub generator_model: String,
    pub judge_model: Option<String>,
    pub plan: String,
    /// The usage caps that are set; a cap that is not set is None.
    pub caps: crate::jazari::limits::Caps,
    /// Where the plan's reserve stops work, as a percent of the 5-hour and the 7-day window.
    pub plan_stop_5h: u32,
    pub plan_stop_7d: u32,
    pub desk: crate::jazari::desk::Desk,
    /// The saved Claude tokens, the one in use first.
    pub claude_tokens: String,
    pub auto_switch: bool,
    /// The Telegram bot in use.
    pub telegram_bot: String,
    /// The saved Claude tokens in the order of use: each one's name, and false when jazari skips it.
    pub tokens: Vec<(String, bool)>,
    /// The saved Telegram bots: each one's name and @username.
    pub bots: Vec<(String, Option<String>)>,
    /// The name of the bot in use.
    pub bot_in_use: String,
    /// The temporary changes that wait to be undone (`request::settings`).
    pub temporary: Vec<crate::request::settings::Temp>,
}

impl Snapshot {
    pub fn load() -> Self {
        use crate::jazari::accounts;
        let risk = crate::risk::Config::load();
        let j = accounts::settings();
        let bots = accounts::telegram_bots(&j);
        let active = accounts::active_bot(&j);
        Snapshot {
            alerts: crate::settings::alerts(),
            mouse_wheel: crate::settings::mouse_wheel(),
            launch_mode: crate::settings::launch_mode(),
            command_check: risk.enabled,
            osv: risk.osv,
            scanner: risk.scanner.map(String::from),
            disk_guard: crate::disk::Config::load().guard,
            resources_guard: crate::pressure::Limits::load().guard,
            paused: crate::act::paused(),
            warn: crate::settings::context_warning(),
            block: crate::settings::context_block(),
            usage_warn: crate::settings::usage_warning(),
            usage_block: crate::settings::usage_block(),
            usage_reserve: crate::settings::usage_reserve(),
            usage_resume: crate::settings::usage_resume(),
            handoff_pick: crate::handoff::pick_on(),
            handoff_close: crate::handoff::auto_close(),
            skill_check: crate::settings::skill_check(),
            auto_clean: crate::clean::auto_enabled(),
            auto_clean_b: crate::clean::auto_b_enabled(),
            auto_clean_from: crate::clean::auto_from(),
            focus_auto: crate::focus::Settings::load().auto,
            answer_on: crate::answer::enabled(),
            answer_wait: crate::answer::wait_secs(),
            retention: crate::settings::retention_days(),
            generator_model: crate::settings::generator_model(),
            judge_model: crate::settings::get("models").and_then(|m| m["clean_judge"].as_str().map(str::to_string)).filter(|m| !m.trim().is_empty()),
            plan: crate::jazari::plan_label().to_string(),
            caps: crate::jazari::limits::caps(),
            plan_stop_5h: plan_stop(crate::jazari::limits::plan().profile().reserve_5h),
            plan_stop_7d: plan_stop(crate::jazari::limits::plan().profile().reserve_7d),
            desk: crate::jazari::desk::settings(),
            claude_tokens: accounts::tokens_line(&j),
            auto_switch: accounts::auto_switch(&j),
            telegram_bot: accounts::bot_line(&j),
            tokens: accounts::claude_tokens(&j).into_iter().map(|t| (t.name, t.use_it)).collect(),
            bot_in_use: bots.iter().find(|b| b.id == active).map_or(active.clone(), |b| b.name.clone()),
            bots: bots.into_iter().map(|b| (b.name, b.username)).collect(),
            temporary: crate::request::settings::temporary(),
        }
    }
}

/// The percent of a window at which the plan's reserve stops work.
pub(crate) fn plan_stop(reserve: f64) -> u32 {
    (100.0 - reserve).round().clamp(0.0, 100.0) as u32
}

/// One setting the view lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Id {
    Alerts,
    Mouse,
    LaunchMode,
    CommandCheck,
    Osv,
    Scanner,
    DiskGuard,
    ResourcesGuard,
    Pause,
    Warn,
    Block,
    UsageWarn,
    UsageBlock,
    UsageReserve,
    UsageResume,
    HandoffPick,
    HandoffClose,
    SkillCheck,
    AutoClean,
    AutoCleanB,
    AutoCleanFrom,
    DiskLimits,
    FocusAuto,
    Answer,
    AnswerWait,
    Retention,
    GeneratorModel,
    JudgeModel,
    Plan,
    Cap5h,
    Cap7d,
    WeeklyPace,
    Tokens5h,
    Tokens7d,
    DeskHours,
    ClaudeTokens,
    AutoSwitch,
    AutoAnswer,
    Telegram,
    TelegramBot,
}

pub struct Row {
    pub id: Id,
    pub area: &'static str,
    pub name: &'static str,
    pub help: &'static str,
}

/// The rows in the order shown. Rows of one area stay together.
pub const ROWS: &[Row] = &[
    Row { id: Id::Alerts, area: "Dashboard", name: "Alerts", help: "Sounds and notifications when a session needs you or the machine is in trouble. The `m` key in the list does the same." },
    Row { id: Id::Mouse, area: "Dashboard", name: "Mouse (M)", help: "Select text: a drag selects text and Cmd+C copies it; most terminals turn the wheel into ↑/↓. Wheel scrolling: jazari captures the mouse so the wheel scrolls it, and a drag no longer selects (hold Shift, or Option in macOS Terminal and iTerm2, in terminals that allow it). The `M` key in the list does the same." },
    Row { id: Id::LaunchMode, area: "Dashboard", name: "Launch command (c)", help: "What `c` copies: a command for one session, a command for an agent team, or only the path of the prompts file." },
    Row { id: Id::CommandCheck, area: "Safety", name: "Command check", help: "Checks each tool call before it runs and stops risky commands. Turning it off asks for Touch ID or your password." },
    Row { id: Id::Osv, area: "Safety", name: "OSV package lookups", help: "Looks up the names of packages that a session installs in the OSV database of known bad packages. Turning it off asks for Touch ID or your password." },
    Row { id: Id::Scanner, area: "Safety", name: "File scanner", help: "Scans files that a session downloaded before they run. It needs ClamAV, so it is set from a terminal." },
    Row { id: Id::DiskGuard, area: "Safety", name: "Disk guard", help: "Stops sessions when the disk is almost full. When it is off, sessions only get a warning. Turning it off asks for Touch ID or your password." },
    Row { id: Id::ResourcesGuard, area: "Safety", name: "Memory and CPU guard", help: "Refuses heavy commands, such as builds, when memory or CPU is at the critical level. Turning it off asks for Touch ID or your password." },
    Row { id: Id::Pause, area: "Safety", name: "Pause jazari", help: "When paused, jazari does not interrupt or end sessions, clean up or update on its own. Warnings and the command check still work. Pausing asks for Touch ID or your password." },
    Row { id: Id::Warn, area: "Context and handoff", name: "Handoff warning", help: "Tells a session to hand off when its context reaches this share of the auto-compact point. Each press makes it earlier, then off. Turning it off asks for Touch ID or your password." },
    Row { id: Id::Block, area: "Context and handoff", name: "Context block", help: "Refuses a session's tool calls at this share of the auto-compact point until it hands off. Each press makes it earlier, then off. Turning it off asks for Touch ID or your password." },
    Row { id: Id::HandoffPick, area: "Context and handoff", name: "Handoff picks skills", help: "A small model adds prompts and skills for the next step to a session that starts from a handoff." },
    Row { id: Id::HandoffClose, area: "Context and handoff", name: "Handoff ends old session", help: "A handoff ends the old session after the new one opens. Any change asks for Touch ID or your password, because it decides whether jazari ends sessions." },
    Row { id: Id::UsageWarn, area: "Usage limit", name: "Usage limit warning", help: "Tells each session once to write a handoff when the 5-hour or 7-day usage window reaches this percent. Each press makes it earlier, then off. Turning it off asks for Touch ID or your password." },
    Row { id: Id::UsageBlock, area: "Usage limit", name: "Usage limit block", help: "Refuses heavy work (builds, test runs, installs, containers, new subagents, web research) when a usage window reaches this percent, until it resets. Each press makes it earlier, then off. Turning it off asks for Touch ID or your password." },
    Row { id: Id::UsageReserve, area: "Usage limit", name: "Handoff reserve", help: "Points of the usage window kept for the handoff, plus what the account uses in 3 minutes at the current rate. In the reserve only reading, searching and the handoff run; before it, small steps go on. Each press makes it larger, then back to the default. A smaller reserve asks for Touch ID or your password." },
    Row { id: Id::UsageResume, area: "Usage limit", name: "Resume after the reset", help: "After the usage window resets, jazari goes on with each session that stopped at the limit and still waits at its prompt. If its context is at the handoff warning or above and it saved a handoff, a fresh session starts from the handoff and the old one ends. Otherwise the session is told to go on. The session list shows the plan before the reset, and C cancels it. For an agent team, only the lead is told; it tells its teammates. It works while the dashboard is closed." },
    Row { id: Id::SkillCheck, area: "Skills", name: "Skill timing check", help: "A skill can list the steps that it must be loaded before: a commit, a PR, a .md file or a long final reply. jazari refuses such a step until the session has loaded the skill. Turning it off asks for Touch ID or your password." },
    Row { id: Id::AutoClean, area: "Disk", name: "Auto-clean tier A", help: "Removes caches that rebuild on their own when the disk reaches the warning level. At the critical level jazari removes them either way. Turning it on asks for Touch ID or your password." },
    Row { id: Id::AutoCleanB, area: "Disk", name: "Auto-clean tier B", help: "When tier A is not enough, also removes items that are slow to get back but hold no data, such as unused Docker images and the node_modules of idle projects. It goes from the largest and stops when the disk is below the warning level. It needs auto-clean tier A. Turning it on asks for Touch ID or your password." },
    Row { id: Id::AutoCleanFrom, area: "Disk", name: "Auto-clean starts at", help: "The disk level at which auto-clean starts: the warning level (by default 90% used or 15 GB free) or the earlier notice level (by default 80% used or 30 GB free). Auto-clean removes only tiers A and B, and it stops once the disk is below this level. Making it start earlier asks for Touch ID or your password." },
    Row { id: Id::DiskLimits, area: "Disk", name: "Disk limits", help: "The warning and critical levels, the reserve file and the ntfy and webhook addresses. Edit the `disk` key in settings.json." },
    Row { id: Id::FocusAuto, area: "Focus", name: "Ask to close apps", help: "When memory reaches the warning level, jazari tells you on Telegram which apps use the most memory. You close them at your computer with `jazari watch focus` (macOS)." },
    Row { id: Id::Answer, area: "Answering from the dashboard", name: "Answer prompts here", help: "Lets the `r` key answer a session's permission prompt or question. Only you can change it, from a terminal outside Claude Code." },
    Row { id: Id::AnswerWait, area: "Answering from the dashboard", name: "Wait for an answer", help: "How long a prompt waits for an answer from the dashboard. Only you can change it, from a terminal outside Claude Code." },
    Row { id: Id::Retention, area: "History", name: "Keep usage history", help: "How long jazari keeps usage history. A shorter time deletes older history, so it is set from a terminal." },
    Row { id: Id::GeneratorModel, area: "Models", name: "Prompt writer", help: "The model that writes a prompt from a rough idea (`n`). Edit `generator_model` in settings.json." },
    Row { id: Id::JudgeModel, area: "Models", name: "Cleanup advice", help: "The model that `J` asks about data in the disk view. Edit `models.clean_judge` in settings.json." },
    Row { id: Id::Plan, area: "Build", name: "Claude plan", help: "Your Claude plan. jazari's workers keep part of the usage window free for you, based on it." },
    Row { id: Id::Cap5h, area: "Build", name: "5-hour cap (%)", help: "The most of the 5-hour usage window that the account may use, your own sessions included, before jazari's workers stop. Type 1 to 100, or off to go back to the plan's reserve. Add `until 13:00` or `for 2h` to make it temporary. A higher cap asks for Touch ID or your password." },
    Row { id: Id::Cap7d, area: "Build", name: "7-day cap (%)", help: "The most of the 7-day usage window that the account may use before jazari's workers stop. Type 1 to 100, or off to go back to the plan's reserve. Add `until 13:00` or `for 2h` to make it temporary. A higher cap asks for Touch ID or your password." },
    Row { id: Id::WeeklyPace, area: "Build", name: "Weekly pace", help: "On: jazari slows down early in the week, to about the 7-day cap times the share of the week gone, plus 10 points. Off: it may use the 7-day window up to the cap. The caps and refusals still stop it. Turning it off asks for Touch ID. For a temporary off, ask the chat: until Friday." },
    Row { id: Id::Tokens5h, area: "Build", name: "Tokens per 5 hours", help: "The most tokens that jazari's own work may use in a 5-hour window, such as 500k or 2M. Type off for no cap. Add `until 13:00` or `for 2h` to make it temporary. A higher cap, or off, asks for Touch ID or your password." },
    Row { id: Id::Tokens7d, area: "Build", name: "Tokens per 7 days", help: "The most tokens that jazari's own work may use in a 7-day window, such as 4M or 15M. Type off for no cap. Add `until 13:00` or `for 2h` to make it temporary. A higher cap, or off, asks for Touch ID or your password." },
    Row { id: Id::DeskHours, area: "Build", name: "Desk hours", help: "On your own Claude account, jazari starts only urgent fixes in your desk hours, and at night it works up to 95% of each window. Enter steps through off, on, an override until today's desk hours end, and an override with no end. `jazari build desk` sets the hours." },
    Row { id: Id::ClaudeTokens, area: "Build", name: "Claude tokens", help: "The Claude login tokens that jazari's work runs on, in order. The first one runs the next task. Press a to save a new token from `claude setup-token`, or enter to choose the token in use." },
    Row { id: Id::AutoSwitch, area: "Build", name: "Auto-switch tokens", help: "When the first token's usage window is full, the next task runs on the next token, and the work goes back once the window resets. Turning it on asks for Touch ID or your password." },
    Row { id: Id::AutoAnswer, area: "Build", name: "Auto-answer", help: "Per product: jazari answers a worker's routine question with the worker's recommended option." },
    Row { id: Id::Telegram, area: "Build", name: "Telegram bridge", help: "Lets you give commands from your paired Telegram chat. Press enter to pair a chat with the bot in use. After pairing, Telegram works while the supervisor runs (S in the Build view)." },
    Row { id: Id::TelegramBot, area: "Build", name: "Telegram bot", help: "The saved bot that jazari talks through. Press a to save a new bot from @BotFather, p to pair a chat with the bot in use, or enter to choose the bot. A switch moves the open cards." },
];

/// A change the view saves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Write {
    Alerts(bool),
    MouseWheel(bool),
    LaunchMode(Choice),
    CommandCheck(bool),
    Osv(bool),
    DiskGuard(bool),
    ResourcesGuard(bool),
    Pause,
    Resume,
    Warn(Option<u32>),
    Block(Option<u32>),
    UsageWarn(Option<u32>),
    UsageBlock(Option<u32>),
    UsageReserve(u32),
    UsageResume(bool),
    HandoffPick(bool),
    HandoffClose(bool),
    SkillCheck(bool),
    AutoClean(bool),
    AutoCleanB(bool),
    AutoCleanFrom(crate::disk::Level),
    FocusAuto(bool),
    AutoSwitch(bool),
    WeeklyPace(bool),
    DeskHours(crate::jazari::desk::Step),
    /// A usage cap: its new value (a percent or a token count; None removes it) and, for a
    /// temporary change, when it ends.
    Cap(Cap, Option<u64>, Option<f64>),
}

/// The four usage caps that the Build area lets you type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cap {
    Pct5h,
    Pct7d,
    Tokens5h,
    Tokens7d,
}

impl Cap {
    fn of(id: Id) -> Option<Cap> {
        Some(match id {
            Id::Cap5h => Cap::Pct5h,
            Id::Cap7d => Cap::Pct7d,
            Id::Tokens5h => Cap::Tokens5h,
            Id::Tokens7d => Cap::Tokens7d,
            _ => return None,
        })
    }

    fn id(self) -> Id {
        match self {
            Cap::Pct5h => Id::Cap5h,
            Cap::Pct7d => Id::Cap7d,
            Cap::Tokens5h => Id::Tokens5h,
            Cap::Tokens7d => Id::Tokens7d,
        }
    }

    /// The action of the request layer that changes this cap.
    fn action(self) -> &'static str {
        match self {
            Cap::Pct5h => "setting.max_5h",
            Cap::Pct7d => "setting.max_7d",
            Cap::Tokens5h => "setting.max_tokens_5h",
            Cap::Tokens7d => "setting.max_tokens_7d",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Cap::Pct5h => "--max-5h",
            Cap::Pct7d => "--max-7d",
            Cap::Tokens5h => "--max-tokens-5h",
            Cap::Tokens7d => "--max-tokens-7d",
        }
    }

    fn setting(self) -> &'static crate::request::settings::Setting {
        crate::request::settings::find(self.action()).expect("every cap is a setting")
    }

    fn is_pct(self) -> bool {
        matches!(self, Cap::Pct5h | Cap::Pct7d)
    }

    /// The cap that is set now, if any.
    fn set_now(self, s: &Snapshot) -> Option<u64> {
        match self {
            Cap::Pct5h => s.caps.max_5h_pct.map(u64::from),
            Cap::Pct7d => s.caps.max_7d_pct.map(u64::from),
            Cap::Tokens5h => s.caps.max_tokens_5h,
            Cap::Tokens7d => s.caps.max_tokens_7d,
        }
    }

    /// Where the plan's reserve stops work, for a percent cap.
    fn plan_stop(self, s: &Snapshot) -> Option<u64> {
        match self {
            Cap::Pct5h => Some(u64::from(s.plan_stop_5h)),
            Cap::Pct7d => Some(u64::from(s.plan_stop_7d)),
            _ => None,
        }
    }

    /// The value as the row and the messages show it.
    fn label(self, v: Option<u64>) -> String {
        match (v, self.is_pct()) {
            (Some(n), true) => format!("{n}%"),
            (Some(n), false) => crate::model::fmt_count(n),
            (None, true) => "plan reserve".into(),
            (None, false) => "no cap".into(),
        }
    }

    /// The caps with this one changed.
    fn put(self, caps: &mut crate::jazari::limits::Caps, v: Option<u64>) {
        match self {
            Cap::Pct5h => caps.max_5h_pct = v.map(|n| n as u32),
            Cap::Pct7d => caps.max_7d_pct = v.map(|n| n as u32),
            Cap::Tokens5h => caps.max_tokens_5h = v,
            Cap::Tokens7d => caps.max_tokens_7d = v,
        }
    }
}

/// Whether a new cap asks for Touch ID: the rule that requests use too
/// ([`crate::request::settings::needs_touch_id`]). It counts a temporary cap that runs now and the
/// cap that comes back after it.
fn cap_needs_touch_id(cap: Cap, new: Option<u64>, until: Option<f64>, s: &Snapshot, now: f64) -> bool {
    use crate::request::settings::{Value, needs_touch_id};
    let value = |v: Option<u64>| if cap.is_pct() { Value::Pct(v.map(|n| n as u32)) } else { Value::Tokens(v) };
    needs_touch_id(cap.setting(), &value(cap.set_now(s)), &value(new), until, &s.temporary, cap.plan_stop(s), now)
}

/// Reads what is typed in a cap form: a value, and for a temporary change `until 13:00` or
/// `for 2h` after it. It checks the value as `jazari build limits` does.
fn parse_cap(cap: Cap, text: &str, now: f64) -> Result<(Option<u64>, Option<f64>), String> {
    use crate::request::settings::{Value, parse, parse_until};
    let lower = text.to_ascii_lowercase();
    let split = [" until ", " for "].iter().filter_map(|k| lower.find(k)).min();
    let (value, until) = match split {
        Some(i) => (text[..i].trim(), Some(text[i..].trim())),
        None => (text.trim(), None),
    };
    if value.is_empty() {
        return Err(if cap.is_pct() { "Type a percent from 1 to 100, or off." } else { "Type a token count, such as 500k or 2M, or off." }.into());
    }
    let to = match parse(cap.setting(), value)? {
        Value::Pct(p) => p.map(u64::from),
        Value::Tokens(n) => n,
        _ => return Err("That is not a cap.".into()),
    };
    let until = until.map(|u| parse_until(u, now, None)).transpose()?;
    Ok((to, until))
}

/// The handoff warning's steps, each one earlier than the one before it.
const WARN_STEPS: &[u32] = &[90, 80, 70];
/// The context block's steps, each one earlier than the one before it.
const BLOCK_STEPS: &[u32] = &[95, 90, 80];
/// The usage limit warning's steps.
const USAGE_WARN_STEPS: &[u32] = &[95, 90, 80];
/// The usage limit block's steps.
const USAGE_BLOCK_STEPS: &[u32] = &[99, 98, 95];
/// The handoff reserve's steps in points, each one larger (stricter) than the one before it.
const USAGE_RESERVE_STEPS: &[u32] = &[1, 2, 3, 5, 10];

/// The next reserve: the next larger step, then back to the smallest.
fn next_reserve(now: u32) -> u32 {
    USAGE_RESERVE_STEPS.iter().copied().find(|s| *s > now).unwrap_or(USAGE_RESERVE_STEPS[0])
}

/// The next step of a percent setting: off, then each step from the latest to the earliest, then
/// off again. Every move is stricter except the one back to off.
fn next_pct(now: Option<u32>, steps: &[u32]) -> Option<u32> {
    match now {
        None => Some(steps[0]),
        Some(p) => steps.iter().copied().find(|s| *s < p),
    }
}

/// The mouse setting as shown here and in the list's status line.
pub fn mouse_label(wheel: bool) -> &'static str {
    if wheel { "scroll with the wheel" } else { "select text" }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn pct_label(p: Option<u32>) -> String {
    p.map_or("off".into(), |p| format!("{p}%"))
}

/// The value shown for a row.
pub fn value(id: Id, s: &Snapshot) -> String {
    let plain = plain_value(id, s);
    // A temporary change shows when it ends and what comes back: "95% until 13:00, then 98%".
    match setting_of(id) {
        Some(action) => crate::request::settings::shown(action, &plain, &s.temporary),
        None => plain,
    }
}

/// The setting action of a row, for the rows that a request can change.
fn setting_of(id: Id) -> Option<&'static str> {
    Some(match id {
        Id::CommandCheck => "setting.command_check",
        Id::Osv => "setting.osv",
        Id::DiskGuard => "setting.disk_guard",
        Id::ResourcesGuard => "setting.resources_guard",
        Id::Warn => "setting.handoff_warning",
        Id::Block => "setting.context_block",
        Id::HandoffPick => "setting.handoff_pick",
        Id::HandoffClose => "setting.handoff_close",
        Id::UsageWarn => "setting.usage_warning",
        Id::UsageBlock => "setting.usage_block",
        Id::UsageReserve => "setting.handoff_reserve",
        Id::UsageResume => "setting.usage_resume",
        Id::SkillCheck => "setting.skill_check",
        Id::AutoClean => "setting.auto_clean",
        Id::AutoCleanB => "setting.auto_clean_b",
        Id::AutoCleanFrom => "setting.auto_clean_from",
        Id::FocusAuto => "setting.focus_auto",
        Id::AutoSwitch => "setting.auto_switch",
        Id::WeeklyPace => "setting.weekly_pace",
        Id::DeskHours => "setting.desk",
        Id::Cap5h => "setting.max_5h",
        Id::Cap7d => "setting.max_7d",
        Id::Tokens5h => "setting.max_tokens_5h",
        Id::Tokens7d => "setting.max_tokens_7d",
        _ => return None,
    })
}

fn plain_value(id: Id, s: &Snapshot) -> String {
    match id {
        Id::Alerts => on_off(s.alerts).into(),
        Id::Mouse => mouse_label(s.mouse_wheel).into(),
        Id::LaunchMode => s.launch_mode.title().into(),
        Id::CommandCheck => on_off(s.command_check).into(),
        Id::Osv => on_off(s.osv).into(),
        Id::Scanner => s.scanner.clone().unwrap_or_else(|| "off".into()),
        Id::DiskGuard => if s.disk_guard { "on" } else { "off (warn only)" }.into(),
        Id::ResourcesGuard => if s.resources_guard { "on" } else { "off (warn only)" }.into(),
        Id::Pause => if s.paused { "paused" } else { "running" }.into(),
        Id::Warn => pct_label(s.warn),
        Id::Block => pct_label(s.block),
        Id::UsageWarn => pct_label(s.usage_warn),
        Id::UsageBlock => pct_label(s.usage_block),
        Id::UsageReserve => format!("{} point{}", s.usage_reserve, if s.usage_reserve == 1 { "" } else { "s" }),
        Id::UsageResume => on_off(s.usage_resume).into(),
        Id::HandoffPick => on_off(s.handoff_pick).into(),
        Id::HandoffClose => on_off(s.handoff_close).into(),
        Id::SkillCheck => on_off(s.skill_check).into(),
        Id::AutoClean => on_off(s.auto_clean).into(),
        Id::AutoCleanB => on_off(s.auto_clean_b).into(),
        Id::AutoCleanFrom => if s.auto_clean_from == crate::disk::Level::Notice { "notice level (earlier)" } else { "warning level" }.into(),
        Id::DiskLimits => "settings.json".into(),
        Id::FocusAuto => on_off(s.focus_auto).into(),
        Id::Answer => if !cfg!(unix) { "macOS and Linux only" } else { on_off(s.answer_on) }.into(),
        Id::AnswerWait => format!("{} s", s.answer_wait),
        Id::Retention => match s.retention {
            Some(0) => "forever".into(),
            Some(d) => format!("{d} days"),
            None => "30 days".into(),
        },
        Id::GeneratorModel => s.generator_model.clone(),
        Id::JudgeModel => s.judge_model.clone().unwrap_or_else(|| "default".into()),
        Id::Plan => s.plan.clone(),
        Id::DeskHours => s.desk.short(crate::now()),
        Id::Cap5h | Id::Cap7d | Id::Tokens5h | Id::Tokens7d => {
            let cap = Cap::of(id).expect("a cap row");
            match (cap.set_now(s), cap.plan_stop(s)) {
                (Some(n), _) => cap.label(Some(n)),
                (None, Some(stop)) => format!("{stop}% (plan reserve)"),
                (None, None) => cap.label(None),
            }
        }
        Id::ClaudeTokens => s.claude_tokens.clone(),
        Id::AutoSwitch => on_off(s.auto_switch).into(),
        Id::WeeklyPace => on_off(!s.caps.pace_off).into(),
        Id::TelegramBot => s.telegram_bot.clone(),
        Id::AutoAnswer => "per product".into(),
        Id::Telegram => String::new(),
    }
}

/// The change that enter makes on a row, or None for a row that only shows a command.
pub fn next(id: Id, s: &Snapshot) -> Option<Write> {
    Some(match id {
        Id::Alerts => Write::Alerts(!s.alerts),
        Id::Mouse => Write::MouseWheel(!s.mouse_wheel),
        Id::LaunchMode => Write::LaunchMode(s.launch_mode.step(1)),
        Id::CommandCheck => Write::CommandCheck(!s.command_check),
        Id::Osv => Write::Osv(!s.osv),
        Id::DiskGuard => Write::DiskGuard(!s.disk_guard),
        Id::ResourcesGuard => Write::ResourcesGuard(!s.resources_guard),
        Id::Pause => if s.paused { Write::Resume } else { Write::Pause },
        Id::Warn => Write::Warn(next_pct(s.warn, WARN_STEPS)),
        Id::Block => Write::Block(next_pct(s.block, BLOCK_STEPS)),
        Id::UsageWarn => Write::UsageWarn(next_pct(s.usage_warn, USAGE_WARN_STEPS)),
        Id::UsageBlock => Write::UsageBlock(next_pct(s.usage_block, USAGE_BLOCK_STEPS)),
        Id::UsageReserve => Write::UsageReserve(next_reserve(s.usage_reserve)),
        Id::UsageResume => Write::UsageResume(!s.usage_resume),
        Id::HandoffPick => Write::HandoffPick(!s.handoff_pick),
        Id::HandoffClose => Write::HandoffClose(!s.handoff_close),
        Id::SkillCheck => Write::SkillCheck(!s.skill_check),
        Id::AutoClean => Write::AutoClean(!s.auto_clean),
        Id::AutoCleanB => Write::AutoCleanB(!s.auto_clean_b),
        Id::AutoCleanFrom => Write::AutoCleanFrom(if s.auto_clean_from == crate::disk::Level::Notice { crate::disk::Level::Warning } else { crate::disk::Level::Notice }),
        Id::FocusAuto => Write::FocusAuto(!s.focus_auto),
        Id::AutoSwitch => Write::AutoSwitch(!s.auto_switch),
        Id::WeeklyPace => Write::WeeklyPace(s.caps.pace_off),
        Id::DeskHours => Write::DeskHours(s.desk.step(crate::now()).next()),
        _ => return None,
    })
}

/// Whether a percent change makes the setting looser: off, or later than now.
fn later(now: Option<u32>, new: Option<u32>) -> bool {
    match (now, new) {
        (_, None) => now.is_some(),
        (None, Some(_)) => false,
        (Some(a), Some(b)) => b > a,
    }
}

/// Whether a change needs Touch ID or the password first: it turns a protection off, makes it
/// looser, pauses jazari, decides whether jazari ends sessions, or lets jazari delete files on its
/// own.
pub fn needs_presence(w: Write, s: &Snapshot) -> bool {
    match w {
        Write::CommandCheck(on) | Write::Osv(on) | Write::DiskGuard(on) | Write::ResourcesGuard(on) | Write::SkillCheck(on) => !on,
        Write::Pause | Write::HandoffClose(_) => true,
        // Auto-clean deletes files on its own, so turning it on is the change that needs the check.
        Write::AutoClean(on) | Write::AutoCleanB(on) => on,
        // Starting earlier lets it delete more on its own, so that is the change that needs the check.
        Write::AutoCleanFrom(level) => level == crate::disk::Level::Notice,
        // It can move jazari's work to another account, so turning it on needs the check.
        Write::AutoSwitch(on) => on,
        // Off lets jazari use more of the week, so it is the looser change.
        Write::WeeklyPace(on) => !on,
        // Desk hours keep your usage windows free, so turning them off or overriding them is the
        // looser change.
        Write::DeskHours(step) => step != crate::jazari::desk::Step::On,
        Write::Cap(cap, v, until) => cap_needs_touch_id(cap, v, until, s, crate::now()),
        Write::Warn(p) => later(s.warn, p),
        Write::Block(p) => later(s.block, p),
        Write::UsageWarn(p) => later(s.usage_warn, p),
        Write::UsageBlock(p) => later(s.usage_block, p),
        // A smaller reserve hands off later, so it is the looser change.
        Write::UsageReserve(p) => p < s.usage_reserve,
        Write::Alerts(_) | Write::MouseWheel(_) | Write::LaunchMode(_) | Write::Resume | Write::HandoffPick(_) | Write::FocusAuto(_) | Write::UsageResume(_) => false,
    }
}

/// The terminal command that makes the same change, for a machine without Touch ID.
pub fn write_command(w: Write) -> String {
    match w {
        Write::CommandCheck(on) => format!("jazari watch risk --guard {}", on_off(on)),
        Write::Osv(on) => format!("jazari watch risk --osv {}", on_off(on)),
        Write::DiskGuard(on) => format!("jazari watch disk --guard {}", on_off(on)),
        Write::ResourcesGuard(on) => format!("set \"resources\": {{ \"guard\": {on} }} in {}", crate::settings::path().display()),
        Write::SkillCheck(on) => format!("set \"skill_check\": {on} in {}", crate::settings::path().display()),
        Write::Pause => "jazari watch pause".into(),
        Write::Resume => "jazari watch resume".into(),
        Write::Warn(p) => format!("jazari watch context --warn {}", p.map_or("off".into(), |p| p.to_string())),
        Write::Block(p) => format!("jazari watch context --block {}", p.map_or("off".into(), |p| p.to_string())),
        Write::UsageWarn(p) => format!("jazari watch usage-guard --warn {}", p.map_or("off".into(), |p| p.to_string())),
        Write::UsageBlock(p) => format!("jazari watch usage-guard --block {}", p.map_or("off".into(), |p| p.to_string())),
        Write::UsageReserve(p) => format!("jazari watch usage-guard --reserve {p}"),
        Write::UsageResume(on) => format!("jazari watch usage-guard --resume {}", on_off(on)),
        Write::HandoffPick(on) => format!("jazari handoff --pick {}", on_off(on)),
        Write::HandoffClose(on) => format!("jazari handoff --auto-close {}", on_off(on)),
        Write::AutoClean(on) => format!("type /disk, then press o in the disk view to turn auto-clean {}", on_off(on)),
        Write::AutoCleanB(on) => format!("jazari watch clean --auto-clean-tier-b {}", on_off(on)),
        Write::AutoCleanFrom(level) => format!("jazari watch clean --auto-from {}", level.key()),
        Write::FocusAuto(on) => format!("jazari watch focus --auto {}", on_off(on)),
        Write::AutoSwitch(on) => format!("jazari build claude auto-switch {}", on_off(on)),
        Write::WeeklyPace(on) => format!("set \"weekly_pace\": {on} in the \"jazari\" object of {}", crate::settings::path().display()),
        Write::DeskHours(step) => match step {
            crate::jazari::desk::Step::Off => "jazari build desk off".into(),
            crate::jazari::desk::Step::On => "jazari build desk on --override off".into(),
            crate::jazari::desk::Step::Today => "jazari build desk on --override today".into(),
            crate::jazari::desk::Step::Always => "jazari build desk on --override on".into(),
        },
        Write::Cap(cap, v, until) => {
            let value = v.map_or("off".into(), |n| n.to_string());
            match until {
                // The terminal command has no temporary form.
                Some(_) => format!("jazari build limits {} {value} (and put the old cap back yourself)", cap.flag()),
                None => format!("jazari build limits {} {value}", cap.flag()),
            }
        }
        Write::Alerts(_) => "type /alerts on or /alerts off".into(),
        Write::MouseWheel(_) => "type /mouse".into(),
        Write::LaunchMode(_) => "choose it in the c picker".into(),
    }
}

/// The command or file that changes a read-only row.
pub fn command(id: Id) -> Option<&'static str> {
    Some(match id {
        Id::Scanner => "jazari watch risk --scanner clamdscan|clamscan|off",
        Id::DiskLimits => "jazari watch disk (shows the limits)",
        Id::Answer => "jazari watch answering on|off",
        Id::AnswerWait => "jazari watch answering --wait <10-600>",
        Id::Retention => "jazari watch retention <days>|forever",
        Id::GeneratorModel => "\"generator_model\" in settings.json",
        Id::JudgeModel => "\"models\": { \"clean_judge\": ... } in settings.json",
        Id::Plan => "jazari build plan pro|max5|max20",
        Id::AutoAnswer => "jazari build auto-answer <product> on|off",
        _ => return None,
    })
}

/// Runs a change to the saved tokens or bots, with the pasted token; see [`Env::account`].
type AccountFn = dyn Fn(&AccountCmd, Option<String>) -> anyhow::Result<String> + Send + Sync;
/// Pairs a chat with a saved bot; see [`Env::pair`].
type PairFn = dyn Fn(&str, &mut dyn FnMut(&str, &str), &mut dyn FnMut(&str), &dyn Fn() -> bool) -> anyhow::Result<String> + Send + Sync;

/// What the view reads, writes and asks, replaced in tests.
#[derive(Clone)]
pub struct Env {
    pub load: Arc<dyn Fn() -> Snapshot + Send + Sync>,
    pub write: Arc<dyn Fn(Write) -> anyhow::Result<()> + Send + Sync>,
    /// Asks for Touch ID or the password with this reason; blocks until the user answers.
    pub confirm: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// Whether this machine can ask for Touch ID or the password at all.
    pub presence: bool,
    /// Runs a change to the saved Claude tokens or Telegram bots as `jazari build claude|telegram`
    /// does, with the pasted token in place of the terminal.
    pub account: Arc<AccountFn>,
    /// Pairs a chat with the saved bot of this name: the first callback gets the bot's @username
    /// and the code, the second each wrong code, and the last says when to stop waiting.
    pub pair: Arc<PairFn>,
    /// Whether the saved entry called `default` of this kind has no token yet, so a new one can
    /// take that name.
    pub default_free: Arc<dyn Fn(Kind) -> bool + Send + Sync>,
}

impl Env {
    pub fn real() -> Self {
        Env {
            load: Arc::new(Snapshot::load),
            write: Arc::new(apply),
            confirm: Arc::new(crate::presence::confirm),
            presence: crate::presence::available(),
            account: Arc::new(|cmd: &AccountCmd, secret: Option<String>| crate::jazari::run_account_given(cmd, crate::jazari::Given { secret, pairing: None })),
            pair: Arc::new(crate::jazari::pair_bot),
            default_free: Arc::new(default_free),
        }
    }
}

/// Whether the saved `default` token or bot has no token in the secret store, or there is none.
fn default_free(kind: Kind) -> bool {
    use crate::jazari::{accounts, secrets};
    let j = accounts::settings();
    let is_default = |id: &str, name: &str| id == accounts::DEFAULT || name.eq_ignore_ascii_case(accounts::DEFAULT);
    let service = match kind {
        Kind::Token => accounts::claude_tokens(&j).into_iter().find(|t| is_default(&t.id, &t.name)).map(|t| secrets::claude_token_service(&t.id)),
        Kind::Bot => accounts::telegram_bots(&j).into_iter().find(|b| is_default(&b.id, &b.name)).map(|b| secrets::telegram_token_service(&b.id)),
    };
    service.is_none_or(|s| secrets::get(&s).is_none())
}

/// Saves one change through the same functions as the matching command, so the action log
/// records it.
pub(crate) fn apply(w: Write) -> anyhow::Result<()> {
    use serde_json::json;
    match w {
        Write::Alerts(on) => crate::settings::set_alerts(on),
        Write::MouseWheel(on) => crate::settings::set_mouse_wheel(on),
        Write::LaunchMode(c) => crate::settings::set_launch_mode(c),
        Write::CommandCheck(on) => crate::risk::set_field("enabled", json!(on)),
        Write::Osv(on) => crate::risk::set_field("osv", json!(on)),
        Write::DiskGuard(on) => crate::disk::set_guard(on),
        Write::ResourcesGuard(on) => crate::pressure::set_guard(on),
        Write::Pause => crate::act::pause(None).map(|_| ()),
        Write::Resume => crate::act::resume().map(|_| ()),
        Write::Warn(p) => crate::settings::set_context_warning(p),
        Write::Block(p) => crate::settings::set_context_block(p),
        Write::UsageWarn(p) => crate::settings::set_usage_warning(p),
        Write::UsageBlock(p) => crate::settings::set_usage_block(p),
        Write::UsageReserve(p) => crate::settings::set_usage_reserve(p),
        Write::UsageResume(on) => crate::settings::set_usage_resume(on),
        Write::HandoffPick(on) => crate::settings::set(crate::handoff::PICK_SETTING, json!(on)),
        Write::HandoffClose(on) => crate::settings::set(crate::handoff::CLOSE_SETTING, json!(on)),
        Write::SkillCheck(on) => crate::settings::set_skill_check(on),
        Write::AutoClean(on) => crate::clean::set_auto(on),
        Write::AutoCleanB(on) => crate::clean::set_auto_b(on),
        Write::AutoCleanFrom(level) => crate::clean::set_auto_from(level),
        Write::FocusAuto(on) => {
            let mut s = crate::focus::Settings::load();
            s.auto = on;
            s.save()
        }
        Write::AutoSwitch(on) => {
            let mut j = crate::jazari::accounts::settings();
            j["claude_auto_switch"] = json!(on);
            crate::jazari::accounts::save(j)
        }
        Write::DeskHours(step) => crate::jazari::desk::set_step(step, crate::now()),
        // The request layer's own change, so that a change for good ends a temporary one.
        Write::WeeklyPace(on) => {
            use crate::request::settings::{Real, Value, change, find};
            let s = find("weekly_pace").expect("the weekly pace is a setting");
            change(&Real, s, Value::Switch(on), None).map(|_| ()).map_err(anyhow::Error::msg)
        }
        // The request layer's own change, so a temporary value is recorded and put back as it is
        // for `/setting`.
        Write::Cap(cap, v, until) => {
            use crate::request::settings::{Real, Value, change};
            let to = if cap.is_pct() { Value::Pct(v.map(|n| n as u32)) } else { Value::Tokens(v) };
            change(&Real, cap.setting(), to, until).map(|_| ()).map_err(anyhow::Error::msg)
        }
    }
}

enum Msg {
    /// The write's result and the values read after it.
    Done(Result<String, String>, Box<Snapshot>),
    /// Telegram answered during pairing: the bot's @username and the code to send it.
    Code(String, String),
    /// A wrong code came during pairing.
    Note(String),
    /// Whether the `default` entry of this kind has no token yet.
    DefaultFree(Kind, bool),
}

/// What a form saves: a Claude token or a Telegram bot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Token,
    Bot,
}

/// A field of the form that saves a token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Name,
    Plan,
    Secret,
}

/// The Claude plans the form offers; the empty one leaves the plan unset.
const PLANS: &[&str] = &["", "pro", "max5", "max20"];

/// What a key does to the form.
#[derive(Debug, PartialEq)]
enum FormKey {
    Stay,
    Cancel,
    Save,
}

/// The form that saves a Claude token or a Telegram bot. The token stays here, and in the worker
/// that saves it. It is drawn as dots, and it never goes into a message.
pub struct Form {
    pub kind: Kind,
    pub name: String,
    /// The plan, as an index into [`PLANS`].
    pub plan: usize,
    secret: String,
    pub field: Field,
    /// The name was typed, so the suggested `default` doesn't replace it.
    named: bool,
    /// Why the last try to save was refused.
    pub error: Option<String>,
    /// A new token for the saved bot `name`, such as after `/revoke` in @BotFather. Only the token
    /// field is asked.
    pub replace: bool,
}

impl Form {
    pub fn new(kind: Kind) -> Self {
        Form { kind, name: String::new(), plan: 0, secret: String::new(), field: Field::Name, named: false, error: None, replace: false }
    }

    /// The form that saves a new token for the saved bot `name`.
    pub fn new_token(name: String) -> Self {
        Form { name, field: Field::Secret, named: true, replace: true, ..Form::new(Kind::Bot) }
    }

    fn fields(&self) -> &'static [Field] {
        match self.kind {
            _ if self.replace => &[Field::Secret],
            Kind::Token => &[Field::Name, Field::Plan, Field::Secret],
            Kind::Bot => &[Field::Name, Field::Secret],
        }
    }

    fn step(&mut self, delta: isize) {
        let fields = self.fields();
        let i = fields.iter().position(|f| *f == self.field).unwrap_or(0) as isize;
        self.field = fields[(i + delta).clamp(0, fields.len() as isize - 1) as usize];
    }

    fn last(&self) -> bool {
        self.fields().last() == Some(&self.field)
    }

    /// The token as drawn: one dot for each character, at most 40.
    pub fn dots(&self) -> String {
        "•".repeat(self.secret.chars().count().min(40))
    }

    fn on_key(&mut self, key: KeyEvent) -> FormKey {
        let ctrl = key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => return FormKey::Cancel,
            KeyCode::Enter if self.last() => return FormKey::Save,
            KeyCode::Enter | KeyCode::Tab | KeyCode::Down => self.step(1),
            KeyCode::BackTab | KeyCode::Up => self.step(-1),
            KeyCode::Left if self.field == Field::Plan => self.plan = (self.plan + PLANS.len() - 1) % PLANS.len(),
            KeyCode::Right | KeyCode::Char(' ') if self.field == Field::Plan => self.plan = (self.plan + 1) % PLANS.len(),
            KeyCode::Char('u') if ctrl => match self.field {
                Field::Name => self.name.clear(),
                Field::Secret => self.secret.clear(),
                Field::Plan => self.plan = 0,
            },
            KeyCode::Backspace => match self.field {
                Field::Name => {
                    self.name.pop();
                    self.named = true;
                }
                Field::Secret => {
                    self.secret.pop();
                }
                Field::Plan => self.plan = 0,
            },
            KeyCode::Char(c) if !ctrl && !c.is_whitespace() => match self.field {
                Field::Name => {
                    self.name.push(c);
                    self.named = true;
                }
                Field::Secret => self.secret.push(c),
                Field::Plan => {}
            },
            _ => {}
        }
        FormKey::Stay
    }

    /// A paste goes into the field it lands on. A pasted token loses the spaces and the line
    /// break around it.
    fn on_paste(&mut self, text: &str) {
        match self.field {
            Field::Name => {
                self.name.extend(text.chars().filter(|c| !c.is_whitespace()));
                self.named = true;
            }
            Field::Secret => self.secret.push_str(text.trim()),
            Field::Plan => {}
        }
    }

    /// The command that saves the form, with its token; or what is missing.
    fn command(&self) -> Result<(AccountCmd, String), String> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err("Type a name, such as work.".into());
        }
        let secret = self.secret.trim().to_string();
        if secret.is_empty() {
            return Err(match self.kind {
                Kind::Token => "Paste the token from `claude setup-token`.".into(),
                Kind::Bot => "Paste the token that @BotFather gave you.".into(),
            });
        }
        let cmd = match self.kind {
            Kind::Token => AccountCmd::AddToken { name, plan: Some(PLANS[self.plan]).filter(|p| !p.is_empty()).map(String::from), mine: false },
            Kind::Bot if self.replace => AccountCmd::BotToken(name),
            Kind::Bot => AccountCmd::AddBot(name),
        };
        Ok((cmd, secret))
    }
}

/// The form that types a usage cap.
pub struct CapForm {
    pub cap: Cap,
    pub text: String,
    /// Why the last try to save was refused.
    pub error: Option<String>,
}

/// The list that chooses the token or the bot in use.
pub struct Choose {
    pub kind: Kind,
    pub selected: usize,
}

/// Pairing a Telegram chat with a saved bot, while it runs and after it ends.
pub struct Pair {
    /// The saved bot's name.
    pub bot: String,
    /// The bot's @username and the code to send it, once Telegram answered.
    pub code: Option<(String, String)>,
    code_at: Option<Instant>,
    /// The wrong codes that came.
    pub notes: Vec<String>,
    /// How it ended.
    pub result: Option<Result<String, String>>,
    stop: Arc<AtomicBool>,
}

/// How long the code is good for, as `bridge::pair` waits.
const PAIR_SECS: u64 = 600;

impl Pair {
    /// What is left of the 10 minutes, as `9:41`.
    fn left(&self) -> Option<String> {
        let secs = PAIR_SECS.saturating_sub(self.code_at?.elapsed().as_secs());
        Some(format!("{}:{:02}", secs / 60, secs % 60))
    }
}

/// A form or a list over the view.
pub enum Popup {
    Add(Form),
    Cap(CapForm),
    Choose(Choose),
    Pair(Pair),
}

pub struct SettingsView {
    pub snap: Snapshot,
    pub selected: usize,
    /// What is being saved right now, shown while the worker runs.
    pub pending: Option<String>,
    /// The last result or hint.
    pub note: Option<String>,
    /// The form or list that is open.
    pub popup: Option<Popup>,
    env: Env,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl SettingsView {
    pub fn open() -> Self {
        Self::with(Env::real())
    }

    pub fn with(env: Env) -> Self {
        let (tx, rx) = channel();
        SettingsView { snap: (env.load)(), selected: 0, pending: None, note: None, popup: None, env, tx, rx }
    }

    pub fn row(&self) -> &'static Row {
        &ROWS[self.selected.min(ROWS.len() - 1)]
    }

    /// Whether a form or a list is open. It takes every key, so a name or a token can hold any
    /// letter.
    pub fn popup_open(&self) -> bool {
        self.popup.is_some()
    }

    /// Handles a key; false closes the view.
    pub fn on_key(&mut self, code: KeyCode) -> bool {
        self.on_key_event(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// Handles a key with its modifiers; false closes the view.
    pub fn on_key_event(&mut self, key: KeyEvent) -> bool {
        if self.popup.is_some() {
            self.on_popup_key(key);
            return true;
        }
        let id = self.row().id;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | ',') | KeyCode::Left | KeyCode::Char('h') => return false,
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(ROWS.len() - 1),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = ROWS.len() - 1,
            KeyCode::Enter | KeyCode::Char(' ') => self.change(),
            KeyCode::Char('a') if id == Id::ClaudeTokens => self.open_add(Kind::Token),
            KeyCode::Char('a') if id == Id::TelegramBot => self.open_add(Kind::Bot),
            KeyCode::Char('p') if matches!(id, Id::TelegramBot | Id::Telegram) => self.start_pair(self.snap.bot_in_use.clone()),
            _ => {}
        }
        true
    }

    /// A paste goes into the open form.
    pub fn on_paste(&mut self, text: &str) {
        match self.popup.as_mut() {
            Some(Popup::Add(form)) => form.on_paste(text),
            Some(Popup::Cap(form)) => form.text.push_str(text.lines().next().unwrap_or("").trim()),
            _ => {}
        }
    }

    fn change(&mut self) {
        if self.pending.is_some() {
            return;
        }
        let row = self.row();
        match row.id {
            Id::ClaudeTokens => return self.open_choose(Kind::Token),
            Id::TelegramBot => return self.open_choose(Kind::Bot),
            Id::Telegram => return self.start_pair(self.snap.bot_in_use.clone()),
            id if Cap::of(id).is_some() => {
                self.popup = Some(Popup::Cap(CapForm { cap: Cap::of(id).expect("a cap row"), text: String::new(), error: None }));
                self.note = None;
                return;
            }
            _ => {}
        }
        let Some(w) = next(row.id, &self.snap) else {
            self.note = command(row.id).map(|c| format!("Change it from a terminal: {c}"));
            return;
        };
        self.run_write(w, row.id);
    }

    /// Saves a change on the worker, after Touch ID or the password where it makes jazari looser.
    fn run_write(&mut self, w: Write, id: Id) {
        if self.pending.is_some() {
            self.note = Some("Wait until the change that is running ends.".into());
            return;
        }
        let row = ROWS.iter().find(|r| r.id == id).expect("a listed row");
        let presence = needs_presence(w, &self.snap);
        if presence && !self.env.presence {
            self.note = Some(format!("This change needs Touch ID, which this computer can't ask for. Run: {}", write_command(w)));
            return;
        }
        let what = format!("{}: {}", row.name, after(row.id, w, &self.snap));
        self.pending = Some(if presence { format!("{what} · confirm with Touch ID or your password") } else { format!("{what} · saving") });
        self.note = None;
        let env = self.env.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = if presence && !(env.confirm)(&format!("change the jazari setting {what}")) {
                Err(format!("Not changed: {what}. Touch ID or the password was not confirmed."))
            } else {
                (env.write)(w).map(|()| format!("Saved: {what}")).map_err(|e| format!("Couldn't save {what}: {e}"))
            };
            let _ = tx.send(Msg::Done(result, Box::new((env.load)())));
        });
    }

    /// The message for a change that needs Touch ID on a computer that can't ask for it.
    fn no_presence(cmd: &AccountCmd) -> String {
        format!("This needs Touch ID or your password, which this computer can't ask for, so nothing was changed. Run it in a terminal: {}", cmd.cli())
    }

    /// Opens the form that saves a token or a bot. Where saving needs Touch ID and this computer
    /// can't ask for it, it shows the command instead, before a token is pasted for nothing.
    fn open_add(&mut self, kind: Kind) {
        if self.pending.is_some() {
            return;
        }
        let probe = match kind {
            Kind::Token => AccountCmd::AddToken { name: "<name>".into(), plan: None, mine: false },
            Kind::Bot => AccountCmd::AddBot("<name>".into()),
        };
        if probe.needs_presence() && !self.env.presence {
            self.note = Some(Self::no_presence(&probe));
            return;
        }
        self.popup = Some(Popup::Add(Form::new(kind)));
        self.note = None;
        let (env, tx) = (self.env.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::DefaultFree(kind, (env.default_free)(kind)));
        });
    }

    /// Opens the form that saves a new token for the saved bot `name`. Where that needs Touch ID
    /// and this computer can't ask for it, it shows the command instead.
    fn open_token(&mut self, name: String) {
        if self.pending.is_some() {
            return;
        }
        let cmd = AccountCmd::BotToken(name.clone());
        if cmd.needs_presence() && !self.env.presence {
            self.note = Some(Self::no_presence(&cmd));
            return;
        }
        self.popup = Some(Popup::Add(Form::new_token(name)));
        self.note = None;
    }

    fn open_choose(&mut self, kind: Kind) {
        let selected = match kind {
            Kind::Token => self.snap.tokens.iter().position(|(_, on)| *on).unwrap_or(0),
            Kind::Bot => self.snap.bots.iter().position(|(n, _)| *n == self.snap.bot_in_use).unwrap_or(0),
        };
        self.popup = Some(Popup::Choose(Choose { kind, selected }));
        self.note = None;
    }

    /// The names the list of this kind shows.
    fn names(&self, kind: Kind) -> Vec<String> {
        match kind {
            Kind::Token => self.snap.tokens.iter().map(|(n, _)| n.clone()).collect(),
            Kind::Bot => self.snap.bots.iter().map(|(n, _)| n.clone()).collect(),
        }
    }

    fn on_popup_key(&mut self, key: KeyEvent) {
        match self.popup.as_mut() {
            Some(Popup::Add(form)) => match form.on_key(key) {
                FormKey::Stay => {}
                FormKey::Cancel => self.popup = None,
                FormKey::Save => match form.command() {
                    Err(e) => form.error = Some(e),
                    Ok((cmd, secret)) => {
                        // The form, and the token in it, go away here.
                        self.popup = None;
                        self.run_account(cmd, Some(secret));
                    }
                },
            },
            Some(Popup::Cap(form)) => match key.code {
                KeyCode::Esc => self.popup = None,
                KeyCode::Enter => {
                    let (cap, text) = (form.cap, form.text.clone());
                    match parse_cap(cap, &text, crate::now()) {
                        Err(e) => form.error = Some(e),
                        Ok((v, until)) => {
                            self.popup = None;
                            self.run_write(Write::Cap(cap, v, until), cap.id());
                        }
                    }
                }
                KeyCode::Backspace => {
                    form.text.pop();
                    form.error = None;
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => form.text.clear(),
                KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                    form.text.push(c);
                    form.error = None;
                }
                _ => {}
            },
            Some(Popup::Choose(choose)) => {
                let (kind, selected) = (choose.kind, choose.selected);
                self.on_choose_key(kind, selected, key.code);
            }
            Some(Popup::Pair(pair)) => match (&pair.result, key.code) {
                (None, KeyCode::Esc | KeyCode::Char('q')) => {
                    // The worker stops at its next poll of Telegram, so it can take a while.
                    pair.stop.store(true, Ordering::Relaxed);
                    self.popup = None;
                    self.pending = Some("Stopping the pairing · this can take up to 25 seconds".into());
                }
                (Some(_), KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter) => self.popup = None,
                _ => {}
            },
            None => {}
        }
    }

    fn on_choose_key(&mut self, kind: Kind, selected: usize, code: KeyCode) {
        let names = self.names(kind);
        let picked = names.get(selected).cloned();
        let moved = match code {
            KeyCode::Down | KeyCode::Char('j') => (selected + 1).min(names.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => selected.saturating_sub(1),
            _ => selected,
        };
        if let Some(Popup::Choose(choose)) = self.popup.as_mut() {
            choose.selected = moved;
        }
        match (code, picked) {
            (KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left, _) => self.popup = None,
            (KeyCode::Char('a'), _) => {
                self.popup = None;
                self.open_add(kind);
            }
            (KeyCode::Char('p'), Some(name)) if kind == Kind::Bot => {
                self.popup = None;
                self.start_pair(name);
            }
            (KeyCode::Char('t'), Some(name)) if kind == Kind::Bot => {
                self.popup = None;
                self.open_token(name);
            }
            (KeyCode::Enter, Some(name)) => {
                self.popup = None;
                self.run_account(if kind == Kind::Token { AccountCmd::UseToken(name) } else { AccountCmd::UseBot(name) }, None);
            }
            _ => {}
        }
    }

    /// Runs a change to the saved tokens or bots on the worker, after Touch ID or the password
    /// where the same command at a terminal asks for it.
    fn run_account(&mut self, cmd: AccountCmd, secret: Option<String>) {
        if self.pending.is_some() {
            self.note = Some("Wait until the change that is running ends.".into());
            return;
        }
        let presence = cmd.needs_presence();
        if presence && !self.env.presence {
            self.note = Some(Self::no_presence(&cmd));
            return;
        }
        let what = doing(&cmd);
        self.pending = Some(if presence { format!("{what} · confirm with Touch ID or your password") } else { format!("{what}…") });
        self.note = None;
        let (env, tx) = (self.env.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let result = if presence && !(env.confirm)(&cmd.reason()) {
                Err("Not changed: Touch ID or the password was not confirmed.".to_string())
            } else {
                (env.account)(&cmd, secret.clone()).map(|text| done(&cmd, &text)).map_err(|e| format!("Not changed: {e}"))
            };
            // A message never holds the token, even when an error quotes it.
            let hide = |text: String| match secret.as_deref().filter(|s| !s.is_empty()) {
                Some(s) => text.replace(s, "•••"),
                None => text,
            };
            let _ = tx.send(Msg::Done(result.map(hide).map_err(hide), Box::new((env.load)())));
        });
    }

    /// Starts pairing a chat with the saved bot `bot` on the worker. The code shows in the
    /// dashboard as soon as Telegram answers.
    fn start_pair(&mut self, bot: String) {
        if self.pending.is_some() {
            self.note = Some("Wait until the change that is running ends.".into());
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.popup = Some(Popup::Pair(Pair { bot: bot.clone(), code: None, code_at: None, notes: Vec::new(), result: None, stop: stop.clone() }));
        self.pending = Some(format!("Pairing a Telegram chat with the bot {bot}"));
        self.note = None;
        let (env, tx) = (self.env.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let (code_tx, note_tx) = (tx.clone(), tx.clone());
            let result = (env.pair)(
                &bot,
                &mut |username, code| {
                    let _ = code_tx.send(Msg::Code(username.to_string(), code.to_string()));
                },
                &mut |note| {
                    let _ = note_tx.send(Msg::Note(note.to_string()));
                },
                &|| stop.load(Ordering::Relaxed),
            );
            let result = match result {
                Ok(text) => Ok(format!("{bot}: {text}")),
                Err(_) if stop.load(Ordering::Relaxed) => Err("Pairing stopped. Nothing was changed.".to_string()),
                Err(e) => Err(format!("Pairing failed: {e}")),
            };
            let _ = tx.send(Msg::Done(result, Box::new((env.load)())));
        });
    }

    /// Takes the workers' results and steps.
    pub fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Done(result, snap) => {
                    self.pending = None;
                    self.snap = *snap;
                    if let Some(Popup::Pair(pair)) = self.popup.as_mut() {
                        pair.result = Some(result.clone());
                    }
                    self.note = Some(result.unwrap_or_else(|e| e));
                }
                Msg::Code(username, code) => {
                    if let Some(Popup::Pair(pair)) = self.popup.as_mut() {
                        pair.code = Some((username, code));
                        pair.code_at = Some(Instant::now());
                    }
                }
                Msg::Note(note) => {
                    if let Some(Popup::Pair(pair)) = self.popup.as_mut() {
                        pair.notes.push(note);
                    }
                }
                Msg::DefaultFree(kind, free) => {
                    if let Some(Popup::Add(form)) = self.popup.as_mut()
                        && form.kind == kind
                        && free
                        && !form.named
                        && form.name.is_empty()
                    {
                        form.name = crate::jazari::accounts::DEFAULT.into();
                    }
                }
            }
        }
    }

    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        match &self.popup {
            Some(Popup::Add(form)) => {
                let mut keys = if form.replace { vec![] } else { vec![("tab/↑↓", "next field")] };
                if form.field == Field::Plan {
                    keys.push(("←→", "plan"));
                }
                keys.extend([("enter", if form.last() { "save" } else { "next" }), ("esc", "cancel")]);
                keys
            }
            Some(Popup::Cap(_)) => vec![("enter", "save"), ("esc", "cancel")],
            Some(Popup::Choose(choose)) => {
                let mut keys = vec![("↑↓", "select"), ("enter", "use it")];
                if choose.kind == Kind::Bot {
                    keys.extend([("p", "pair"), ("t", "new token")]);
                }
                keys.extend([("a", "add"), ("esc", "back")]);
                keys
            }
            Some(Popup::Pair(pair)) if pair.result.is_none() => vec![("esc", "stop")],
            Some(Popup::Pair(_)) => vec![("enter/esc", "close")],
            None => {
                let mut keys = vec![("↑↓", "select")];
                match self.row().id {
                    Id::ClaudeTokens => keys.extend([("enter", "choose"), ("a", "add")]),
                    Id::TelegramBot => keys.extend([("enter", "choose"), ("a", "add"), ("p", "pair")]),
                    Id::Telegram => keys.push(("enter", "pair")),
                    _ => keys.push(("enter", "change")),
                }
                keys.extend([("g/G", "top/bottom"), ("q/esc", "back")]);
                keys
            }
        }
    }
}

impl Drop for SettingsView {
    /// Closing the view stops a pairing that still waits for its code.
    fn drop(&mut self) {
        if let Some(Popup::Pair(pair)) = &self.popup {
            pair.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// What the worker shows while it runs a change to the tokens or bots.
fn doing(cmd: &AccountCmd) -> String {
    match cmd {
        AccountCmd::AddToken { name, .. } => format!("Saving the Claude token {name}"),
        AccountCmd::UseToken(name) => format!("Choosing the Claude token {name}"),
        AccountCmd::AddBot(name) => format!("Checking the token with Telegram and saving the bot {name}"),
        AccountCmd::BotToken(name) => format!("Checking the new token with Telegram and saving it for the bot {name}"),
        AccountCmd::UseBot(name) => format!("Choosing the Telegram bot {name}"),
        _ => cmd.cli(),
    }
}

/// What the view shows once a change to the tokens or bots is saved: the command's own words,
/// with the next step in the dashboard in place of the terminal command.
fn done(cmd: &AccountCmd, text: &str) -> String {
    match cmd {
        AccountCmd::AddToken { name, .. } => format!("Saved the Claude token {name}. Press enter on this row to choose the token in use."),
        AccountCmd::AddBot(name) => {
            let saved = text.split(" Next:").next().unwrap_or(text);
            format!("{saved} Next: press enter on this row, select {name} and press p to pair a chat with it.")
        }
        _ => text.to_string(),
    }
}

/// The value a row has after a write, for the messages.
fn after(id: Id, w: Write, s: &Snapshot) -> String {
    let mut s = s.clone();
    match w {
        Write::Alerts(v) => s.alerts = v,
        Write::MouseWheel(v) => s.mouse_wheel = v,
        Write::LaunchMode(v) => s.launch_mode = v,
        Write::CommandCheck(v) => s.command_check = v,
        Write::Osv(v) => s.osv = v,
        Write::DiskGuard(v) => s.disk_guard = v,
        Write::ResourcesGuard(v) => s.resources_guard = v,
        Write::Pause => s.paused = true,
        Write::Resume => s.paused = false,
        Write::Warn(v) => s.warn = v,
        Write::Block(v) => s.block = v,
        Write::UsageWarn(v) => s.usage_warn = v,
        Write::UsageBlock(v) => s.usage_block = v,
        Write::UsageReserve(v) => s.usage_reserve = v,
        Write::UsageResume(v) => s.usage_resume = v,
        Write::HandoffPick(v) => s.handoff_pick = v,
        Write::HandoffClose(v) => s.handoff_close = v,
        Write::SkillCheck(v) => s.skill_check = v,
        Write::AutoClean(v) => s.auto_clean = v,
        Write::AutoCleanB(v) => s.auto_clean_b = v,
        Write::AutoCleanFrom(v) => s.auto_clean_from = v,
        Write::FocusAuto(v) => s.focus_auto = v,
        Write::AutoSwitch(v) => s.auto_switch = v,
        Write::WeeklyPace(v) => s.caps.pace_off = !v,
        Write::DeskHours(step) => s.desk = s.desk.with_step(step, crate::now()),
        Write::Cap(cap, v, _) => cap.put(&mut s.caps, v),
    }
    value(id, &s)
}

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));

/// The short hint at the end of a row: how enter changes it.
fn hint(id: Id, s: &Snapshot, presence: bool) -> String {
    match id {
        Id::ClaudeTokens if presence => return "enter · choose · a · add · asks for Touch ID".into(),
        Id::ClaudeTokens => return "needs Touch ID · run: jazari build claude add|use".into(),
        Id::TelegramBot if presence => return "enter · choose · a · add · p · pair".into(),
        Id::TelegramBot => return "a · add · p · pair · choose: jazari build telegram use".into(),
        Id::Telegram => return "enter · pair a chat".into(),
        Id::Cap5h | Id::Cap7d | Id::Tokens5h | Id::Tokens7d => return "enter · type a value".into(),
        _ => {}
    }
    match next(id, s) {
        None => command(id).unwrap_or("").to_string(),
        Some(w) if needs_presence(w, s) && !presence => format!("needs Touch ID · run: {}", write_command(w)),
        Some(w) if needs_presence(w, s) => "enter · asks for Touch ID".into(),
        Some(_) => "enter".into(),
    }
}

/// A path with the home folder written as `~`.
fn home_short(path: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(|p| p.to_path_buf())) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

pub fn draw(f: &mut Frame, area: Rect, v: &SettingsView) {
    let dim = |t: String| Span::styled(t, Style::new().fg(MUTED));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(FRAME)
        .title(Span::styled(" Settings ", Style::new().fg(ACCENT).bold()))
        .title(Line::from(dim(format!(" {} ", home_short(&crate::settings::path())))).alignment(Alignment::Right));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [list, detail] = Layout::vertical([Constraint::Min(3), Constraint::Length(4)]).areas(inner);

    let name_w = ROWS.iter().map(|r| r.name.chars().count()).max().unwrap_or(0) + 2;
    let values: Vec<String> = ROWS.iter().map(|r| value(r.id, &v.snap)).collect();
    let value_w = values.iter().map(|s| s.chars().count()).max().unwrap_or(0).min(28) + 2;
    let mut lines = Vec::new();
    let mut selected_line = 0;
    let mut area_name = "";
    for (i, (row, val)) in ROWS.iter().zip(&values).enumerate() {
        if row.area != area_name {
            if !area_name.is_empty() {
                lines.push(Line::default());
            }
            area_name = row.area;
            lines.push(Line::from(Span::styled(format!(" {}", row.area), Style::new().fg(ACCENT).bold())));
        }
        if i == v.selected {
            selected_line = lines.len();
        }
        let style = if i == v.selected { Style::new().reversed() } else { Style::new() };
        let color = match val.as_str() {
            "on" | "running" => Color::Green,
            v if v == "paused" || v.starts_with("off") => Color::Yellow,
            _ => Color::Reset,
        };
        lines.push(Line::from(vec![
            Span::styled(format!("   {:<name_w$}", row.name), style),
            Span::styled(format!("{:<value_w$}", crate::hook::truncate(val, value_w - 2)), Style::new().fg(color)),
            dim(hint(row.id, &v.snap, v.env.presence)),
        ]));
    }
    // Scrolls only when the selected row would leave the list, with one line of room below it.
    let height = list.height as usize;
    let top = (selected_line + 2).saturating_sub(height).min(lines.len().saturating_sub(height));
    let total = lines.len();
    f.render_widget(Paragraph::new(lines).scroll((top as u16, 0)), list);
    crate::ui::scrollbar_beside(f, list, total, top, height);

    let row = v.row();
    let status = match (&v.pending, &v.note) {
        (Some(p), _) => Span::styled(format!(" {p}"), Style::new().fg(Color::Yellow)),
        (None, Some(n)) => Span::styled(format!(" {n}"), Style::new().fg(ACCENT)),
        (None, None) => Span::raw(""),
    };
    let text = vec![Line::from(Span::styled(format!(" {}", row.help), Style::new().fg(MUTED))), Line::from(status)];
    f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(Block::new().borders(ratatui::widgets::Borders::TOP).border_style(FRAME)), detail);

    let keys = crate::keys::ranked(v.keys());
    match &v.popup {
        Some(Popup::Add(form)) => draw_form(f, area, form, &keys),
        Some(Popup::Cap(form)) => draw_cap_form(f, area, v, form, &keys),
        Some(Popup::Choose(choose)) => draw_choose(f, area, v, choose, &keys),
        Some(Popup::Pair(pair)) => draw_pair(f, area, pair, &keys),
        None => {}
    }
}

/// A box of this size in the middle of `area`, cleared, with a title and a space on each side, and
/// the window's `keys` on its bottom border.
fn popup(f: &mut Frame, area: Rect, width: u16, height: u16, title: &str, keys: &[crate::keys::Key]) -> Rect {
    let (w, h) = (width.min(area.width.saturating_sub(4)), height.min(area.height.saturating_sub(2)));
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .padding(ratatui::widgets::Padding::horizontal(1))
        .title(Span::styled(format!(" {title} "), Style::new().fg(ACCENT).bold()))
        .title_bottom(crate::ui::window_keys(keys, rect.width));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    inner
}

fn draw_form(f: &mut Frame, area: Rect, form: &Form, keys: &[crate::keys::Key]) {
    let (title, height) = match form.kind {
        _ if form.replace => (format!("New token for the bot {}", form.name), 11),
        Kind::Token => ("Save a Claude token".to_string(), 13),
        Kind::Bot => ("Save a Telegram bot".to_string(), 11),
    };
    let inner = popup(f, area, 80, height, &title, keys);
    let dim = |t: &str| Span::styled(t.to_string(), Style::new().fg(MUTED));
    let cursor = |on: bool| Span::styled(if on { "▏" } else { "" }, Style::new().fg(ACCENT));
    let label = |field: Field, name: &str| {
        let on = form.field == field;
        Span::styled(format!("{} {name:<7}", if on { "▸" } else { " " }), if on { Style::new().fg(ACCENT).bold() } else { Style::new() })
    };
    let mut lines = vec![Line::default()];
    let name = if form.name.is_empty() && form.field != Field::Name { dim("(none)") } else { Span::raw(form.name.clone()) };
    lines.push(Line::from(vec![label(Field::Name, "Name"), name, cursor(form.field == Field::Name)]));
    if form.kind == Kind::Token {
        let mut spans = vec![label(Field::Plan, "Plan")];
        for (i, p) in PLANS.iter().enumerate() {
            let word = if p.is_empty() { "not set" } else { p };
            let style = if i == form.plan { Style::new().fg(ACCENT).reversed() } else { Style::new().fg(MUTED) };
            spans.extend([Span::styled(format!(" {word} "), style), Span::raw(" ")]);
        }
        if form.field == Field::Plan {
            spans.push(dim(" ←→ changes it"));
        }
        lines.push(Line::from(spans));
    }
    let dots = form.dots();
    let secret = if dots.is_empty() { dim("paste it here; it is never shown") } else { Span::raw(dots) };
    lines.push(Line::from(vec![label(Field::Secret, "Token"), secret, cursor(form.field == Field::Secret)]));
    lines.push(Line::default());
    let help = match form.kind {
        _ if form.replace => "Send /revoke to @BotFather, choose the bot and copy the new token. jazari checks that the token is for the same bot, and the paired chat stays paired. Saving asks for Touch ID or your password.",
        Kind::Token => "Run `claude setup-token` in a terminal and copy the token it shows. Choose any name, such as work. Saving asks for Touch ID or your password.",
        Kind::Bot => "Make a bot with @BotFather in Telegram and copy the token it gives you. jazari checks the token with Telegram before it saves it.",
    };
    lines.push(Line::from(dim(help)));
    if let Some(e) = &form.error {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(e.clone(), Style::new().fg(Color::Red))));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_cap_form(f: &mut Frame, area: Rect, v: &SettingsView, form: &CapForm, keys: &[crate::keys::Key]) {
    let row = ROWS.iter().find(|r| r.id == form.cap.id()).expect("a listed row");
    let inner = popup(f, area, 80, 13, row.name, keys);
    let dim = |t: &str| Span::styled(t.to_string(), Style::new().fg(MUTED));
    let typed = if form.text.is_empty() { dim("a value, or off") } else { Span::raw(form.text.clone()) };
    let example = if form.cap.is_pct() { "85, 85 until 13:00, 70 for 2h, off" } else { "2M, 500k, 4M for 2h, off" };
    let mut lines = vec![
        Line::default(),
        Line::from(format!("  Now    {}", value(form.cap.id(), &v.snap))),
        Line::from(vec![Span::styled("▸ New    ", Style::new().fg(ACCENT).bold()), typed, Span::styled("▏", Style::new().fg(ACCENT))]),
        Line::default(),
        Line::from(dim(&format!("For example: {example}. Off removes the cap."))),
        Line::from(dim(if v.env.presence { "A higher cap asks for Touch ID or your password." } else { "A higher cap needs Touch ID, which this computer can't ask for." })),
    ];
    if let Some(e) = &form.error {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(e.clone(), Style::new().fg(Color::Red))));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_choose(f: &mut Frame, area: Rect, v: &SettingsView, choose: &Choose, keys: &[crate::keys::Key]) {
    let (title, rows): (&str, Vec<(String, &str)>) = match choose.kind {
        Kind::Token => {
            let first = v.snap.tokens.iter().position(|(_, on)| *on);
            ("Choose the Claude token in use", v.snap.tokens.iter().enumerate().map(|(i, (n, on))| (n.clone(), if Some(i) == first { "in use" } else if *on { "" } else { "skipped" })).collect())
        }
        Kind::Bot => (
            "Choose the Telegram bot in use",
            v.snap.bots.iter().map(|(n, u)| (u.as_ref().map_or(n.clone(), |u| format!("{n} (@{u})")), if *n == v.snap.bot_in_use { "in use" } else { "" })).collect(),
        ),
    };
    let inner = popup(f, area, 72, rows.len().max(1) as u16 + 7, title, keys);
    let mut lines = vec![Line::default()];
    if rows.is_empty() {
        lines.push(Line::from(Span::styled("None is saved yet. Press a to add one.", Style::new().fg(MUTED))));
    }
    let width = rows.iter().map(|(n, _)| n.chars().count()).max().unwrap_or(0) + 2;
    for (i, (name, state)) in rows.iter().enumerate() {
        let style = if i == choose.selected { Style::new().reversed() } else { Style::new() };
        lines.push(Line::from(vec![Span::styled(format!("{} {name:<width$}", if i == choose.selected { "▸" } else { " " }), style), Span::styled(format!(" {state}"), Style::new().fg(Color::Green))]));
    }
    lines.push(Line::default());
    let help = match choose.kind {
        Kind::Token => "The token you choose runs the next task. Choosing asks for Touch ID or your password.",
        Kind::Bot => "Pair a chat with a bot (p) before you choose it. Choosing asks for Touch ID or your password.",
    };
    lines.push(Line::from(Span::styled(help, Style::new().fg(MUTED))));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_pair(f: &mut Frame, area: Rect, pair: &Pair, keys: &[crate::keys::Key]) {
    let Some((username, code)) = &pair.code else {
        let inner = popup(f, area, 96, 8, "Pair a Telegram chat", keys);
        let text = match &pair.result {
            None => format!("Asking Telegram about the bot {}…", pair.bot),
            Some(_) => format!("Pairing a chat with the bot {} has ended.", pair.bot),
        };
        let mut lines = vec![Line::default(), Line::from(text)];
        lines.extend(result_lines(pair));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    };
    let inner = popup(f, area, 96, 13 + 2 * pair.notes.len().min(3) as u16, "Pair a Telegram chat", keys);
    let [top, code_area, rest] = Layout::vertical([Constraint::Length(3), Constraint::Length(3), Constraint::Min(1)]).areas(inner);
    let ask = format!("Send this code to @{username} in a private chat within 10 minutes: {code}");
    f.render_widget(Paragraph::new(vec![Line::default(), Line::from(ask)]).wrap(Wrap { trim: false }), top);
    // The code alone, in a box of its own, so it is easy to read and type.
    let w = (code.chars().count() as u16 + 8).min(code_area.width);
    let boxed = Rect::new(code_area.x + (code_area.width - w) / 2, code_area.y, w, code_area.height);
    let code_block = Block::bordered().border_type(BorderType::Thick).border_style(Style::new().fg(Color::Yellow));
    f.render_widget(Paragraph::new(Span::styled(code.clone(), Style::new().fg(Color::Yellow).bold())).alignment(Alignment::Center).block(code_block), boxed);
    let mut lines = vec![Line::default()];
    if pair.result.is_none() {
        let left = pair.left().map_or(String::new(), |l| format!(" · {l} left"));
        lines.push(Line::from(Span::styled(format!("Waiting for the code{left}"), Style::new().fg(ACCENT))));
        lines.push(Line::from(Span::styled("Open Telegram, start a private chat with the bot, and send the code. Spaces and small letters are fine.", Style::new().fg(MUTED))));
    }
    for note in pair.notes.iter().rev().take(3).rev() {
        lines.push(Line::from(Span::styled(note.clone(), Style::new().fg(Color::Yellow))));
    }
    lines.extend(result_lines(pair));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rest);
}

/// How the pairing ended, in green or red.
fn result_lines(pair: &Pair) -> Vec<Line<'static>> {
    match &pair.result {
        None => Vec::new(),
        Some(Ok(text)) => vec![Line::default(), Line::from(Span::styled(format!("✓ {text}"), Style::new().fg(Color::Green)))],
        Some(Err(text)) => vec![Line::default(), Line::from(Span::styled(text.clone(), Style::new().fg(Color::Red)))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A fake machine: the settings live in memory, and every write and every Touch ID question is
    /// recorded.
    /// Each change to the tokens or bots: its command and the token it was given.
    type Calls = Arc<Mutex<Vec<(AccountCmd, Option<String>)>>>;

    struct Fake {
        snap: Arc<Mutex<Snapshot>>,
        writes: Arc<Mutex<Vec<Write>>>,
        asked: Arc<Mutex<Vec<String>>>,
        accounts: Calls,
    }

    fn fake(start: Snapshot, presence: bool, confirms: bool) -> (SettingsView, Fake) {
        let snap = Arc::new(Mutex::new(start));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (s, w, a) = (snap.clone(), writes.clone(), asked.clone());
        let s2 = snap.clone();
        let accounts = Arc::new(Mutex::new(Vec::new()));
        let acc = accounts.clone();
        let env = Env {
            load: Arc::new(move || s2.lock().unwrap().clone()),
            write: Arc::new(move |write| {
                w.lock().unwrap().push(write);
                let mut snap = s.lock().unwrap();
                match write {
                    Write::Alerts(v) => snap.alerts = v,
                    Write::MouseWheel(v) => snap.mouse_wheel = v,
                    Write::CommandCheck(v) => snap.command_check = v,
                    Write::Warn(v) => snap.warn = v,
                    Write::Pause => snap.paused = true,
                    Write::Resume => snap.paused = false,
                    Write::Cap(cap, v, _) => cap.put(&mut snap.caps, v),
                    _ => {}
                }
                Ok(())
            }),
            confirm: Arc::new(move |reason| {
                a.lock().unwrap().push(reason.to_string());
                confirms
            }),
            presence,
            // A token that starts with `bad` is refused, with the token in the error, as an
            // error from another program might quote it.
            account: Arc::new(move |cmd: &AccountCmd, secret: Option<String>| {
                acc.lock().unwrap().push((cmd.clone(), secret.clone()));
                match secret.filter(|s| s.starts_with("bad")) {
                    Some(s) => anyhow::bail!("the token {s} was refused"),
                    None => Ok(format!("ran {}", cmd.cli())),
                }
            }),
            pair: Arc::new(|bot: &str, code: &mut dyn FnMut(&str, &str), note: &mut dyn FnMut(&str), _stop: &dyn Fn() -> bool| {
                code(&format!("{bot}_bot"), "ABCDE-FGHJK");
                note("A wrong code came from Telegram chat 77 (1 so far).");
                Ok("Paired with your chat.".into())
            }),
            default_free: Arc::new(|kind| kind == Kind::Token),
        };
        (SettingsView::with(env), Fake { snap, writes, asked, accounts })
    }

    fn safe() -> Snapshot {
        Snapshot {
            alerts: true,
            command_check: true,
            osv: false,
            disk_guard: true,
            resources_guard: true,
            warn: Some(80),
            block: Some(90),
            usage_warn: Some(90),
            usage_block: Some(98),
            usage_reserve: 1,
            tokens: vec![("default".into(), true), ("work".into(), true)],
            bots: vec![("default".into(), Some("jazari_bot".into())), ("spare".into(), None)],
            bot_in_use: "default".into(),
            ..Snapshot::default()
        }
    }

    #[test]
    fn a_temporary_change_shows_when_it_ends_and_what_comes_back() {
        use crate::request::settings::{Temp, clock};
        let until = 1_796_600_000.0;
        let mut s = Snapshot { usage_block: Some(95), ..Snapshot::default() };
        assert_eq!(value(Id::UsageBlock, &s), "95%");
        s.temporary = vec![Temp { action: "setting.usage_block".into(), value: "95%".into(), restore: "98%".into(), until }];
        assert_eq!(value(Id::UsageBlock, &s), format!("95% until {}, then 98%", clock(until)));
        assert_eq!(value(Id::UsageWarn, &s), "off", "another row is not changed");
    }

    fn select(v: &mut SettingsView, id: Id) {
        v.selected = ROWS.iter().position(|r| r.id == id).unwrap();
    }

    /// Ticks until the worker reports, for at most two seconds.
    fn settle(v: &mut SettingsView) {
        for _ in 0..200 {
            v.tick();
            if v.pending.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the worker never reported");
    }

    #[test]
    fn enter_toggles_a_free_setting_without_touch_id() {
        let (mut v, f) = fake(safe(), true, false);
        select(&mut v, Id::Alerts);
        assert!(v.on_key(KeyCode::Enter));
        assert!(v.pending.is_some(), "the write runs on the worker");
        settle(&mut v);
        assert_eq!(*f.writes.lock().unwrap(), vec![Write::Alerts(false)]);
        assert!(f.asked.lock().unwrap().is_empty());
        assert!(!v.snap.alerts, "the view shows the value read after the write");
        assert_eq!(v.note.as_deref(), Some("Saved: Alerts: off"));
    }

    #[test]
    fn the_mouse_row_starts_on_select_text_and_switches_without_touch_id() {
        let (mut v, f) = fake(safe(), true, false);
        select(&mut v, Id::Mouse);
        assert_eq!(value(Id::Mouse, &v.snap), "select text");
        assert!(v.on_key(KeyCode::Enter));
        settle(&mut v);
        assert_eq!(*f.writes.lock().unwrap(), vec![Write::MouseWheel(true)]);
        assert!(f.asked.lock().unwrap().is_empty());
        assert_eq!(value(Id::Mouse, &v.snap), "scroll with the wheel");
        assert_eq!(v.note.as_deref(), Some("Saved: Mouse (M): scroll with the wheel"));
    }

    #[test]
    fn turning_a_protection_off_asks_first_and_a_refusal_writes_nothing() {
        let (mut v, f) = fake(safe(), true, false);
        select(&mut v, Id::CommandCheck);
        v.on_key(KeyCode::Char(' '));
        settle(&mut v);
        assert_eq!(f.asked.lock().unwrap().len(), 1);
        assert!(f.writes.lock().unwrap().is_empty());
        assert!(v.snap.command_check);
        assert!(v.note.as_deref().unwrap().starts_with("Not changed"));
    }

    #[test]
    fn a_confirmed_change_is_saved_and_turning_it_back_on_needs_no_check() {
        let (mut v, f) = fake(safe(), true, true);
        select(&mut v, Id::CommandCheck);
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert!(!f.snap.lock().unwrap().command_check);
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert_eq!(*f.writes.lock().unwrap(), vec![Write::CommandCheck(false), Write::CommandCheck(true)]);
        assert_eq!(f.asked.lock().unwrap().len(), 1, "only the change that turned it off asked");
    }

    #[test]
    fn without_touch_id_a_loosening_change_shows_the_command_and_writes_nothing() {
        let (mut v, f) = fake(safe(), false, true);
        select(&mut v, Id::DiskGuard);
        v.on_key(KeyCode::Enter);
        assert!(v.pending.is_none());
        assert!(v.note.as_deref().unwrap().contains("jazari watch disk --guard off"));
        assert!(f.writes.lock().unwrap().is_empty() && f.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_terminal_only_setting_shows_its_command_and_writes_nothing() {
        let (mut v, f) = fake(Snapshot { answer_on: false, ..safe() }, true, true);
        select(&mut v, Id::Answer);
        v.on_key(KeyCode::Enter);
        assert!(v.pending.is_none());
        assert_eq!(v.note.as_deref(), Some("Change it from a terminal: jazari watch answering on|off"));
        assert!(f.writes.lock().unwrap().is_empty() && f.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn the_warning_gets_earlier_for_free_and_only_off_asks() {
        let (mut v, f) = fake(Snapshot { warn: Some(90), ..safe() }, true, true);
        select(&mut v, Id::Warn);
        for _ in 0..4 {
            v.on_key(KeyCode::Enter);
            settle(&mut v);
        }
        assert_eq!(*f.writes.lock().unwrap(), vec![Write::Warn(Some(80)), Write::Warn(Some(70)), Write::Warn(None), Write::Warn(Some(90))]);
        assert_eq!(f.asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_usage_block_gets_earlier_for_free_and_only_off_or_later_asks() {
        let s = safe();
        assert_eq!(next(Id::UsageBlock, &s), Some(Write::UsageBlock(Some(95))));
        assert_eq!(next(Id::UsageWarn, &s), Some(Write::UsageWarn(Some(80))));
        assert!(!needs_presence(Write::UsageBlock(Some(95)), &s));
        assert!(needs_presence(Write::UsageBlock(Some(99)), &s) && needs_presence(Write::UsageBlock(None), &s));
        assert!(needs_presence(Write::UsageWarn(None), &s) && !needs_presence(Write::UsageWarn(Some(90)), &Snapshot { usage_warn: None, ..s.clone() }));
        assert_eq!(write_command(Write::UsageBlock(None)), "jazari watch usage-guard --block off");
    }

    #[test]
    fn the_handoff_reserve_grows_for_free_and_only_a_smaller_one_asks() {
        let s = safe();
        assert_eq!(next(Id::UsageReserve, &s), Some(Write::UsageReserve(2)));
        assert_eq!(next_reserve(10), 1, "past the largest step it goes back to the default");
        assert_eq!(next_reserve(0), 1);
        assert!(!needs_presence(Write::UsageReserve(2), &s));
        assert!(needs_presence(Write::UsageReserve(0), &s) && needs_presence(Write::UsageReserve(1), &Snapshot { usage_reserve: 5, ..s.clone() }));
        assert_eq!(write_command(Write::UsageReserve(3)), "jazari watch usage-guard --reserve 3");
        assert_eq!(value(Id::UsageReserve, &s), "1 point");
        assert_eq!(value(Id::UsageReserve, &Snapshot { usage_reserve: 3, ..s }), "3 points");
    }

    #[test]
    fn the_resume_after_the_reset_toggles_without_asking() {
        let s = Snapshot { usage_resume: true, ..safe() };
        assert_eq!(next(Id::UsageResume, &s), Some(Write::UsageResume(false)));
        assert!(!needs_presence(Write::UsageResume(false), &s) && !needs_presence(Write::UsageResume(true), &s));
        assert_eq!(write_command(Write::UsageResume(false)), "jazari watch usage-guard --resume off");
        assert_eq!(after(Id::UsageResume, Write::UsageResume(false), &s), "off");
    }

    #[test]
    fn pausing_asks_and_resuming_does_not() {
        assert!(needs_presence(Write::Pause, &safe()));
        assert!(!needs_presence(Write::Resume, &safe()));
        assert!(needs_presence(Write::HandoffClose(true), &safe()) && needs_presence(Write::HandoffClose(false), &safe()));
        assert!(!needs_presence(Write::Block(Some(80)), &safe()));
        assert!(needs_presence(Write::Block(Some(95)), &safe()));
        assert!(!needs_presence(Write::Osv(true), &safe()));
        assert!(needs_presence(Write::SkillCheck(false), &safe()) && !needs_presence(Write::SkillCheck(true), &safe()));
        assert!(needs_presence(Write::AutoClean(true), &safe()), "auto-clean deletes files on its own");
        assert!(needs_presence(Write::AutoSwitch(true), &safe()), "automatic switching moves work to another account");
        assert!(!needs_presence(Write::AutoSwitch(false), &safe()));
        assert_eq!(write_command(Write::AutoSwitch(true)), "jazari build claude auto-switch on");
        assert_eq!(next(Id::AutoSwitch, &safe()), Some(Write::AutoSwitch(true)));
        assert_eq!(next(Id::ClaudeTokens, &safe()), None, "tokens are chosen in a list of their own");
        assert!(!needs_presence(Write::AutoClean(false), &safe()));
        assert!(needs_presence(Write::AutoCleanB(true), &safe()) && !needs_presence(Write::AutoCleanB(false), &safe()));
        use crate::disk::Level;
        assert_eq!(next(Id::AutoCleanFrom, &safe()), Some(Write::AutoCleanFrom(Level::Notice)));
        assert!(needs_presence(Write::AutoCleanFrom(Level::Notice), &safe()), "starting earlier deletes more on its own");
        assert!(!needs_presence(Write::AutoCleanFrom(Level::Warning), &safe()));
        assert_eq!(write_command(Write::AutoCleanFrom(Level::Notice)), "jazari watch clean --auto-from notice");
        let early = Snapshot { auto_clean_from: Level::Notice, ..safe() };
        assert_eq!(value(Id::AutoCleanFrom, &early), "notice level (earlier)");
        assert_eq!(next(Id::AutoCleanFrom, &early), Some(Write::AutoCleanFrom(Level::Warning)));
    }

    #[test]
    fn keys_move_close_and_a_second_change_waits_for_the_first() {
        let (mut v, f) = fake(safe(), true, true);
        v.on_key(KeyCode::Up);
        assert_eq!(v.selected, 0);
        v.on_key(KeyCode::Char('G'));
        assert_eq!(v.selected, ROWS.len() - 1);
        v.on_key(KeyCode::Char('g'));
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert_eq!(f.writes.lock().unwrap().len(), 1);
        assert!(!v.on_key(KeyCode::Esc));
        assert!(!v.on_key(KeyCode::Char(',')));
    }

    #[test]
    fn every_changeable_row_has_a_command_or_a_change() {
        let s = safe();
        for row in ROWS {
            let form = matches!(row.id, Id::ClaudeTokens | Id::TelegramBot | Id::Telegram | Id::Cap5h | Id::Cap7d | Id::Tokens5h | Id::Tokens7d);
            assert!(form || next(row.id, &s).is_some() != command(row.id).is_some(), "{:?}", row.id);
            assert!(!form || (next(row.id, &s).is_none() && command(row.id).is_none()), "{:?}", row.id);
        }
    }

    #[test]
    fn desk_hours_turn_on_freely_and_ask_before_they_are_turned_off_or_overridden() {
        use crate::jazari::desk::{Desk, Step};
        let off = safe();
        assert_eq!(next(Id::DeskHours, &off), Some(Write::DeskHours(Step::On)));
        assert!(!needs_presence(Write::DeskHours(Step::On), &off));
        let on = Snapshot { desk: Desk { on: true, ..Desk::default() }, ..safe() };
        assert_eq!(value(Id::DeskHours, &on), "on, 09:00–18:00");
        assert_eq!(next(Id::DeskHours, &on), Some(Write::DeskHours(Step::Today)));
        for step in [Step::Today, Step::Always, Step::Off] {
            assert!(needs_presence(Write::DeskHours(step), &on), "{step:?}");
        }
        assert_eq!(write_command(Write::DeskHours(Step::Today)), "jazari build desk on --override today");
    }

    fn with_plan_caps(caps: crate::jazari::limits::Caps) -> Snapshot {
        Snapshot { caps, plan_stop_5h: 70, plan_stop_7d: 75, ..safe() }
    }

    fn type_cap(v: &mut SettingsView, id: Id, text: &str) {
        select(v, id);
        v.on_key(KeyCode::Enter);
        for c in text.chars() {
            v.on_key(KeyCode::Char(c));
        }
        v.on_key(KeyCode::Enter);
    }

    fn cap_error(v: &SettingsView) -> Option<String> {
        match &v.popup {
            Some(Popup::Cap(form)) => form.error.clone(),
            _ => None,
        }
    }

    #[test]
    fn the_cap_rows_show_the_value_in_effect_and_the_plan_default() {
        use crate::jazari::limits::Caps;
        let none = with_plan_caps(Caps::default());
        assert_eq!(value(Id::Cap5h, &none), "70% (plan reserve)");
        assert_eq!(value(Id::Cap7d, &none), "75% (plan reserve)");
        assert_eq!(value(Id::Tokens5h, &none), "no cap");
        assert_eq!(value(Id::Tokens7d, &none), "no cap");
        let set = with_plan_caps(Caps { max_5h_pct: Some(90), max_7d_pct: Some(60), max_tokens_5h: Some(8_000_000), max_tokens_7d: Some(25_000_000), pace_off: false });
        assert_eq!((value(Id::Cap5h, &set).as_str(), value(Id::Cap7d, &set).as_str()), ("90%", "60%"));
        assert_eq!((value(Id::Tokens5h, &set).as_str(), value(Id::Tokens7d, &set).as_str()), ("8M", "25M"));
    }

    #[test]
    fn a_temporary_cap_shows_when_it_ends_and_what_comes_back() {
        use crate::request::settings::{Temp, clock};
        let until = 1_796_600_000.0;
        let mut s = with_plan_caps(crate::jazari::limits::Caps { max_5h_pct: Some(95), ..Default::default() });
        s.temporary = vec![Temp { action: "setting.max_5h".into(), value: "95%".into(), restore: "80%".into(), until }];
        assert_eq!(value(Id::Cap5h, &s), format!("95% until {}, then 80%", clock(until)));
        assert_eq!(value(Id::Cap7d, &s), "75% (plan reserve)", "another cap is not changed");
    }

    #[test]
    fn during_a_looser_temporary_cap_making_it_permanent_or_longer_asks_for_touch_id() {
        use crate::request::settings::Temp;
        let now = crate::now();
        let mut s = with_plan_caps(crate::jazari::limits::Caps { max_7d_pct: Some(95), ..Default::default() });
        s.temporary = vec![Temp { action: "setting.max_7d".into(), value: "95%".into(), restore: "60%".into(), until: now + 3600.0 }];
        assert!(needs_presence(Write::Cap(Cap::Pct7d, Some(95), None), &s), "the same cap with no end");
        assert!(needs_presence(Write::Cap(Cap::Pct7d, Some(90), Some(now + 86_400.0)), &s), "a stricter cap that ends later");
        assert!(!needs_presence(Write::Cap(Cap::Pct7d, Some(95), Some(now + 600.0)), &s), "an earlier end");
        assert!(!needs_presence(Write::Cap(Cap::Pct7d, Some(60), None), &s), "the cap that comes back");
        assert!(needs_presence(Write::Cap(Cap::Pct7d, Some(50), Some(now + 30.0 * 86_400.0)), &s), "more than 7 days");
    }

    #[test]
    fn a_cap_form_checks_its_value_like_the_command() {
        let (mut v, f) = fake(with_plan_caps(Default::default()), true, true);
        for bad in ["0", "101", "abc", "-5", ""] {
            type_cap(&mut v, Id::Cap5h, bad);
            assert!(cap_error(&v).is_some(), "{bad:?} is refused");
            v.on_key(KeyCode::Esc);
        }
        for bad in ["0", "lots", "-3k", ""] {
            type_cap(&mut v, Id::Tokens5h, bad);
            assert!(cap_error(&v).is_some(), "{bad:?} is refused");
            v.on_key(KeyCode::Esc);
        }
        type_cap(&mut v, Id::Cap7d, "60 until never");
        assert!(cap_error(&v).is_some(), "a bad end time is refused");
        assert!(f.writes.lock().unwrap().is_empty(), "nothing was saved");
        assert_eq!(parse_cap(Cap::Tokens7d, "2M", 0.0), Ok((Some(2_000_000), None)));
        assert_eq!(parse_cap(Cap::Tokens7d, "500k", 0.0), Ok((Some(500_000), None)));
        assert_eq!(parse_cap(Cap::Pct5h, "85%", 0.0), Ok((Some(85), None)));
        assert_eq!(parse_cap(Cap::Pct5h, "70 for 2h", 1000.0), Ok((Some(70), Some(8200.0))));
    }

    #[test]
    fn a_stricter_cap_saves_at_once_and_off_removes_it() {
        use crate::jazari::limits::Caps;
        let (mut v, f) = fake(with_plan_caps(Caps { max_5h_pct: Some(90), ..Default::default() }), true, false);
        type_cap(&mut v, Id::Cap5h, "60");
        assert!(v.popup.is_none());
        settle(&mut v);
        assert_eq!(*f.writes.lock().unwrap(), vec![Write::Cap(Cap::Pct5h, Some(60), None)]);
        assert!(f.asked.lock().unwrap().is_empty(), "a stricter cap needs no Touch ID");
        assert_eq!(value(Id::Cap5h, &v.snap), "60%");
        assert_eq!(v.note.as_deref(), Some("Saved: 5-hour cap (%): 60%"));
        // A token cap that was not set: any value is stricter.
        type_cap(&mut v, Id::Tokens7d, "4M");
        settle(&mut v);
        assert_eq!(value(Id::Tokens7d, &v.snap), "4M");
        assert!(f.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_looser_cap_asks_for_touch_id_and_off_is_looser_than_a_cap() {
        use crate::jazari::limits::Caps;
        let s = with_plan_caps(Caps { max_5h_pct: Some(60), max_tokens_5h: Some(2_000_000), ..Default::default() });
        assert!(needs_presence(Write::Cap(Cap::Pct5h, Some(85), None), &s));
        assert!(!needs_presence(Write::Cap(Cap::Pct5h, Some(50), None), &s));
        assert!(needs_presence(Write::Cap(Cap::Pct5h, None, None), &s), "off falls back to the plan's 70%, above the 60% cap");
        let high = with_plan_caps(Caps { max_5h_pct: Some(90), ..Default::default() });
        assert!(!needs_presence(Write::Cap(Cap::Pct5h, None, None), &high), "off falls back to the plan's 70%, below the 90% cap");
        assert!(needs_presence(Write::Cap(Cap::Tokens5h, Some(3_000_000), None), &s));
        assert!(needs_presence(Write::Cap(Cap::Tokens5h, None, None), &s), "no token cap is the loosest");
        assert!(!needs_presence(Write::Cap(Cap::Tokens5h, Some(1_000_000), None), &s));
        // A cap above the plan's reserve is looser than the default, and below it stricter.
        let plain = with_plan_caps(Caps::default());
        assert!(needs_presence(Write::Cap(Cap::Pct7d, Some(90), None), &plain));
        assert!(!needs_presence(Write::Cap(Cap::Pct7d, Some(60), None), &plain));
        assert!(!needs_presence(Write::Cap(Cap::Tokens7d, Some(5_000_000), None), &plain), "a first token cap limits more");

        let (mut v, f) = fake(s.clone(), true, true);
        type_cap(&mut v, Id::Cap5h, "85");
        assert!(v.pending.as_deref().unwrap().contains("Touch ID"));
        settle(&mut v);
        assert_eq!(f.asked.lock().unwrap().len(), 1);
        assert_eq!(*f.writes.lock().unwrap(), vec![Write::Cap(Cap::Pct5h, Some(85), None)]);

        // Declined: nothing is saved.
        let (mut v, f) = fake(s.clone(), true, false);
        type_cap(&mut v, Id::Tokens5h, "off");
        settle(&mut v);
        assert!(f.writes.lock().unwrap().is_empty());
        assert!(v.note.as_deref().unwrap().starts_with("Not changed"));

        // No Touch ID on this computer: the command is shown and nothing runs.
        let (mut v, f) = fake(s, false, true);
        type_cap(&mut v, Id::Cap5h, "85");
        assert!(f.writes.lock().unwrap().is_empty());
        assert!(v.note.as_deref().unwrap().contains("jazari build limits --max-5h 85"), "{:?}", v.note);
    }

    #[test]
    fn the_cap_form_has_no_way_to_clear_every_cap() {
        for cap in [Cap::Pct5h, Cap::Pct7d, Cap::Tokens5h, Cap::Tokens7d] {
            assert!(!write_command(Write::Cap(cap, None, None)).contains("--clear"));
        }
        assert!(ROWS.iter().all(|r| !r.help.contains("--clear")));
    }

    #[test]
    fn the_weekly_pace_row_turns_the_pace_off_with_touch_id_and_back_on_without() {
        let on = safe();
        assert_eq!(value(Id::WeeklyPace, &on), "on");
        assert_eq!(next(Id::WeeklyPace, &on), Some(Write::WeeklyPace(false)));
        assert!(needs_presence(Write::WeeklyPace(false), &on) && !needs_presence(Write::WeeklyPace(true), &on));
        let off = Snapshot { caps: crate::jazari::limits::Caps { pace_off: true, ..Default::default() }, ..safe() };
        assert_eq!(value(Id::WeeklyPace, &off), "off");
        assert_eq!(next(Id::WeeklyPace, &off), Some(Write::WeeklyPace(true)));
        assert!(write_command(Write::WeeklyPace(false)).contains("\"weekly_pace\": false"));
        assert!(ROWS.iter().any(|r| r.id == Id::WeeklyPace && r.area == "Build"));
    }

    fn press(v: &mut SettingsView, keys: &str) {
        for c in keys.chars() {
            v.on_key(KeyCode::Char(c));
        }
    }

    fn form(v: &SettingsView) -> &Form {
        match &v.popup {
            Some(Popup::Add(form)) => form,
            _ => panic!("no form is open"),
        }
    }

    /// Everything the view draws at this size, as text.
    fn screen(v: &SettingsView, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, f.area(), v)).unwrap();
        let buf = term.backend().buffer();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_token_form_moves_between_fields_and_cycles_the_plan() {
        let mut f = Form::new(Kind::Token);
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        for c in "work".chars() {
            f.on_key(key(KeyCode::Char(c)));
        }
        f.on_key(key(KeyCode::Char(' ')));
        assert_eq!(f.name, "work", "a name has no spaces");
        assert_eq!(f.on_key(key(KeyCode::Enter)), FormKey::Stay, "enter on a field that is not the last moves on");
        assert_eq!(f.field, Field::Plan);
        f.on_key(key(KeyCode::Right));
        f.on_key(key(KeyCode::Right));
        assert_eq!(PLANS[f.plan], "max5");
        f.on_key(key(KeyCode::Left));
        f.on_key(key(KeyCode::Left));
        f.on_key(key(KeyCode::Left));
        assert_eq!(PLANS[f.plan], "max20", "the plan wraps around");
        f.on_key(key(KeyCode::Tab));
        assert_eq!(f.field, Field::Secret);
        f.on_key(key(KeyCode::Tab));
        assert_eq!(f.field, Field::Secret, "the last field stays");
        assert_eq!(f.command().unwrap_err(), "Paste the token from `claude setup-token`.");
        f.on_paste("  sk-ant-oat01-secret\n");
        f.on_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
        assert_eq!(f.dots(), "•".repeat("sk-ant-oat01-secret".len()), "ctrl keys are not typed");
        assert_eq!(f.on_key(key(KeyCode::Enter)), FormKey::Save);
        let (cmd, secret) = f.command().unwrap();
        assert_eq!(cmd, AccountCmd::AddToken { name: "work".into(), plan: Some("max20".into()), mine: false });
        assert_eq!(secret, "sk-ant-oat01-secret");
        f.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(f.dots(), "", "ctrl+u clears the field");
        f.on_key(key(KeyCode::BackTab));
        f.on_key(key(KeyCode::BackTab));
        f.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(f.command().unwrap_err(), "Type a name, such as work.");

        let mut bot = Form::new(Kind::Bot);
        bot.on_key(key(KeyCode::Tab));
        assert_eq!(bot.field, Field::Secret, "a bot has no plan");
        assert_eq!(bot.on_key(key(KeyCode::Esc)), FormKey::Cancel);
    }

    #[test]
    fn the_pasted_token_is_never_drawn() {
        let (mut v, _) = fake(safe(), true, true);
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Char('a'));
        press(&mut v, "work");
        v.on_key(KeyCode::Tab);
        v.on_key(KeyCode::Tab);
        v.on_paste("sk-ant-oat01-VERYSECRET");
        assert_eq!(form(&v).field, Field::Secret);
        for (w, h) in [(182, 37), (110, 33), (60, 20)] {
            let text = screen(&v, w, h);
            assert!(!text.contains("VERYSECRET") && !text.contains("sk-ant"), "{text}");
            assert!(text.contains("•••••"), "{text}");
        }
    }

    #[test]
    fn saving_a_token_asks_first_and_gives_the_pasted_token_to_the_command() {
        let (mut v, f) = fake(safe(), true, true);
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Char('a'));
        assert!(v.popup_open());
        v.on_key(KeyCode::Char('q'));
        assert!(v.popup_open(), "q is typed into the name, not a close");
        v.on_key(KeyCode::Backspace);
        press(&mut v, "work");
        v.on_key(KeyCode::Tab);
        v.on_key(KeyCode::Right);
        v.on_key(KeyCode::Tab);
        v.on_paste("sk-ant-oat01-abc\n");
        v.on_key(KeyCode::Enter);
        assert!(!v.popup_open(), "the form and its token are gone");
        settle(&mut v);
        let calls = f.accounts.lock().unwrap().clone();
        assert_eq!(calls, vec![(AccountCmd::AddToken { name: "work".into(), plan: Some("pro".into()), mine: false }, Some("sk-ant-oat01-abc".into()))]);
        assert_eq!(*f.asked.lock().unwrap(), vec!["save the Claude token work".to_string()], "the same reason as the CLI");
        assert_eq!(v.note.as_deref(), Some("Saved the Claude token work. Press enter on this row to choose the token in use."));
    }

    #[test]
    fn a_refusal_or_an_error_never_shows_the_token() {
        let (mut v, f) = fake(safe(), true, false);
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Char('a'));
        press(&mut v, "x");
        v.on_key(KeyCode::Tab);
        v.on_key(KeyCode::Tab);
        v.on_paste("sk-1");
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert!(f.accounts.lock().unwrap().is_empty(), "nothing is saved without Touch ID");
        assert!(v.note.as_deref().unwrap().starts_with("Not changed"));

        let (mut v, f) = fake(safe(), true, true);
        select(&mut v, Id::TelegramBot);
        v.on_key(KeyCode::Char('a'));
        press(&mut v, "spare");
        v.on_key(KeyCode::Tab);
        v.on_paste("bad:SECRET");
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert_eq!(f.accounts.lock().unwrap()[0].0, AccountCmd::AddBot("spare".into()));
        assert!(f.asked.lock().unwrap().is_empty(), "adding a bot needs no check, as at the terminal");
        let note = v.note.clone().unwrap();
        assert!(note.contains("was refused") && !note.contains("SECRET"), "{note}");
    }

    #[test]
    fn without_touch_id_a_token_is_not_asked_for_and_nothing_changes() {
        let (mut v, f) = fake(safe(), false, true);
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Char('a'));
        assert!(!v.popup_open(), "no token is pasted for nothing");
        assert!(v.note.as_deref().unwrap().contains("jazari build claude add <name>"), "{:?}", v.note);
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Enter);
        assert!(v.pending.is_none() && !v.popup_open());
        assert!(v.note.as_deref().unwrap().contains("nothing was changed") && v.note.as_deref().unwrap().contains("jazari build claude use default"), "{:?}", v.note);
        // Adding a bot needs no check, so its form opens.
        select(&mut v, Id::TelegramBot);
        v.on_key(KeyCode::Char('a'));
        assert!(v.popup_open());
        assert!(f.accounts.lock().unwrap().is_empty() && f.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn the_name_starts_as_default_only_while_that_entry_has_no_token() {
        let (mut v, _) = fake(safe(), true, true);
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Char('a'));
        for _ in 0..200 {
            v.tick();
            if form(&v).name == "default" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(form(&v).name, "default");

        // In the fake, the bot `default` has a token, so the name stays empty.
        select(&mut v, Id::TelegramBot);
        v.popup = None;
        v.on_key(KeyCode::Char('a'));
        std::thread::sleep(std::time::Duration::from_millis(50));
        v.tick();
        assert_eq!(form(&v).name, "");

        // A name typed before the answer is kept.
        let mut f = Form::new(Kind::Token);
        f.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        f.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        v.popup = Some(Popup::Add(f));
        v.tx.send(Msg::DefaultFree(Kind::Token, true)).unwrap();
        v.tick();
        assert_eq!(form(&v).name, "", "the user emptied it on purpose");
    }

    #[test]
    fn the_list_chooses_the_token_or_bot_in_use() {
        let (mut v, f) = fake(safe(), true, true);
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Enter);
        assert!(matches!(&v.popup, Some(Popup::Choose(c)) if c.kind == Kind::Token && c.selected == 0));
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert_eq!(f.accounts.lock().unwrap().pop().unwrap(), (AccountCmd::UseToken("work".into()), None));
        assert_eq!(f.asked.lock().unwrap().pop().unwrap(), "run its work on the Claude token work");
        assert_eq!(v.note.as_deref(), Some("ran jazari build claude use work"));

        select(&mut v, Id::TelegramBot);
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('j'));
        v.on_key(KeyCode::Enter);
        settle(&mut v);
        assert_eq!(f.accounts.lock().unwrap().pop().unwrap(), (AccountCmd::UseBot("spare".into()), None));
        assert_eq!(f.asked.lock().unwrap().pop().unwrap(), "talk through the Telegram bot spare");

        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Esc);
        assert!(!v.popup_open());
        assert!(v.on_key(KeyCode::Down), "the view stays open after the list closes");
    }

    #[test]
    fn t_in_the_bot_list_saves_a_new_token_for_the_selected_bot() {
        let (mut v, f) = fake(safe(), true, true);
        select(&mut v, Id::TelegramBot);
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Char('t'));
        assert!(matches!(&v.popup, Some(Popup::Add(form)) if form.replace && form.name == "spare" && form.field == Field::Secret));
        assert_eq!(v.keys(), vec![("enter", "save"), ("esc", "cancel")], "the token is the only field");
        v.on_key(KeyCode::Tab);
        v.on_paste("123:NEW\n");
        v.on_key(KeyCode::Enter);
        assert!(!v.popup_open(), "the form and its token are gone");
        settle(&mut v);
        assert_eq!(f.accounts.lock().unwrap().clone(), vec![(AccountCmd::BotToken("spare".into()), Some("123:NEW".into()))]);
        assert_eq!(*f.asked.lock().unwrap(), vec!["replace the token of the Telegram bot spare".to_string()], "the same reason as the CLI");

        // Without Touch ID, no token is asked for, and the note gives the command.
        let (mut v, f) = fake(safe(), false, true);
        select(&mut v, Id::TelegramBot);
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Char('t'));
        assert!(!v.popup_open());
        assert!(v.note.as_deref().unwrap().contains("jazari build telegram token default"), "{:?}", v.note);
        assert!(f.accounts.lock().unwrap().is_empty());
    }

    #[test]
    fn pairing_shows_the_code_the_notes_and_the_end() {
        let (mut v, f) = fake(safe(), false, false);
        select(&mut v, Id::TelegramBot);
        v.on_key(KeyCode::Enter);
        v.on_key(KeyCode::Down);
        v.on_key(KeyCode::Char('p'));
        let Some(Popup::Pair(pair)) = &v.popup else { panic!("pairing is not shown") };
        assert_eq!(pair.bot, "spare");
        assert!(v.pending.is_some(), "pairing runs on the worker");
        settle(&mut v);
        let Some(Popup::Pair(pair)) = &v.popup else { panic!("pairing is not shown") };
        assert_eq!(pair.code, Some(("spare_bot".into(), "ABCDE-FGHJK".into())));
        assert_eq!(pair.notes.len(), 1);
        assert_eq!(pair.result, Some(Ok("spare: Paired with your chat.".into())));
        assert!(f.asked.lock().unwrap().is_empty(), "pairing needs no check, as at the terminal");
        let text = screen(&v, 110, 33);
        assert!(text.contains("Send this code to @spare_bot in a private chat within 10 minutes"), "{text}");
        assert!(text.contains("ABCDE-FGHJK") && text.contains("Paired with your chat"), "{text}");
        assert_eq!(v.keys(), vec![("enter/esc", "close")]);
        v.on_key(KeyCode::Enter);
        assert!(!v.popup_open());

        // Enter on the bridge row pairs the bot in use.
        select(&mut v, Id::Telegram);
        v.on_key(KeyCode::Enter);
        assert!(matches!(&v.popup, Some(Popup::Pair(p)) if p.bot == "default"));
        settle(&mut v);
    }

    #[test]
    fn esc_stops_a_pairing_that_waits_for_its_code() {
        let (mut v, _) = fake(safe(), true, true);
        v.env.pair = Arc::new(|_: &str, code: &mut dyn FnMut(&str, &str), _: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool| {
            code("jazari_bot", "ABCDE-FGHJK");
            for _ in 0..200 {
                if stop() {
                    anyhow::bail!("pairing stopped");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            anyhow::bail!("never stopped")
        });
        select(&mut v, Id::Telegram);
        v.on_key(KeyCode::Char('p'));
        assert_eq!(v.keys(), vec![("esc", "stop")]);
        v.on_key(KeyCode::Esc);
        assert!(!v.popup_open());
        assert!(v.pending.as_deref().unwrap().starts_with("Stopping"));
        v.on_key(KeyCode::Enter);
        assert!(!v.popup_open(), "nothing new starts while it stops");
        settle(&mut v);
        assert_eq!(v.note.as_deref(), Some("Pairing stopped. Nothing was changed."));
    }

    #[test]
    fn the_footer_names_the_keys_of_each_row_and_form() {
        let (mut v, _) = fake(safe(), true, true);
        select(&mut v, Id::ClaudeTokens);
        assert_eq!(v.keys(), vec![("↑↓", "select"), ("enter", "choose"), ("a", "add"), ("g/G", "top/bottom"), ("q/esc", "back")]);
        select(&mut v, Id::TelegramBot);
        assert!(v.keys().contains(&("p", "pair")));
        select(&mut v, Id::Alerts);
        assert!(v.keys().contains(&("enter", "change")));
        select(&mut v, Id::ClaudeTokens);
        v.on_key(KeyCode::Char('a'));
        assert_eq!(v.keys(), vec![("tab/↑↓", "next field"), ("enter", "next"), ("esc", "cancel")]);
        v.on_key(KeyCode::Tab);
        assert!(v.keys().contains(&("←→", "plan")));
        v.on_key(KeyCode::Tab);
        assert!(v.keys().contains(&("enter", "save")));
    }

    #[test]
    fn every_popup_shows_its_keys_on_its_bottom_border_at_the_narrow_size() {
        let border = |text: &str, needle: &str| text.lines().any(|r| r.contains('╰') && r.contains(needle));
        for (w, h) in [(182, 37), (110, 33)] {
            let (mut v, _) = fake(safe(), true, true);
            select(&mut v, Id::ClaudeTokens);
            v.on_key(KeyCode::Char('a'));
            let text = screen(&v, w, h);
            assert!(border(&text, "tab/↑↓ next field") && border(&text, "esc cancel"), "{w}x{h}\n{text}");
            v.on_key(KeyCode::Esc);
            v.on_key(KeyCode::Enter);
            let text = screen(&v, w, h);
            assert!(border(&text, "↑↓ select") && border(&text, "enter use it") && border(&text, "esc back"), "{w}x{h}\n{text}");
            v.on_key(KeyCode::Esc);
            select(&mut v, Id::TelegramBot);
            v.on_key(KeyCode::Enter);
            let text = screen(&v, w, h);
            assert!(border(&text, "p pair") && border(&text, "t new token") && border(&text, "esc back"), "{w}x{h}\n{text}");
            v.on_key(KeyCode::Char('t'));
            let text = screen(&v, w, h);
            assert!(text.contains("New token for the bot default") && border(&text, "enter save") && border(&text, "esc cancel"), "{w}x{h}\n{text}");
            v.on_key(KeyCode::Esc);
            v.popup = Some(Popup::Pair(Pair { bot: "main".into(), code: None, code_at: None, notes: Vec::new(), result: None, stop: Default::default() }));
            let text = screen(&v, w, h);
            assert!(border(&text, "esc stop"), "{w}x{h}\n{text}");
        }
    }
}
