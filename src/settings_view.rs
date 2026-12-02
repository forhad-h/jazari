//! The dashboard's settings view (`,`): jazari's settings grouped by area, each with its current
//! value and a line about what it does.
//!
//! A session can type keys into the dashboard, so a change that turns a protection off or makes it
//! looser first asks for Touch ID or the Mac password, which a session cannot pass. A change that
//! keeps jazari as safe, or makes it safer, is saved at once. Settings that only the user may
//! change, from a terminal outside Claude Code, are shown with the command to run. Writes run on a
//! worker thread that reports through a channel read in `tick()`.

use crate::rules::Choice;
use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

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
    /// The saved Claude tokens, the one in use first.
    pub claude_tokens: String,
    pub auto_switch: bool,
    /// The Telegram bot in use.
    pub telegram_bot: String,
}

impl Snapshot {
    pub fn load() -> Self {
        let risk = crate::risk::Config::load();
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
            claude_tokens: crate::jazari::accounts::tokens_line(&crate::jazari::accounts::settings()),
            auto_switch: crate::jazari::accounts::auto_switch(&crate::jazari::accounts::settings()),
            telegram_bot: crate::jazari::accounts::bot_line(&crate::jazari::accounts::settings()),
        }
    }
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
    Row { id: Id::UsageBlock, area: "Usage limit", name: "Usage limit block", help: "Refuses tool calls except reading, searching and the handoff when a usage window reaches this percent, until it resets. Each press makes it earlier, then off. Turning it off asks for Touch ID or your password." },
    Row { id: Id::UsageResume, area: "Usage limit", name: "Resume after the reset", help: "A session that stopped at the usage limit and still waits at its prompt is told to go on once the window has reset and the usage is below the warning again. For an agent team, only the lead is told; it tells its teammates. It works while the dashboard is closed." },
    Row { id: Id::SkillCheck, area: "Skills", name: "Skill timing check", help: "A skill can list the steps that it must be loaded before: a commit, a PR, a .md file or a long final reply. jazari refuses such a step until the session has loaded the skill. Turning it off asks for Touch ID or your password." },
    Row { id: Id::AutoClean, area: "Disk", name: "Auto-clean tier A", help: "Removes caches that rebuild on their own when the disk reaches the warning level. At the critical level jazari removes them either way. Turning it on asks for Touch ID or your password." },
    Row { id: Id::AutoCleanB, area: "Disk", name: "Auto-clean tier B", help: "When tier A is not enough, also removes items that are slow to get back but hold no data, such as unused Docker images and the node_modules of idle projects. It goes from the largest and stops when the disk is below the warning level. It needs auto-clean tier A. Turning it on asks for Touch ID or your password." },
    Row { id: Id::AutoCleanFrom, area: "Disk", name: "Auto-clean starts at", help: "The disk level at which auto-clean starts: the warning level (by default 90% used or 15 GB free) or the earlier notice level (by default 80% used or 30 GB free). Auto-clean removes only tiers A and B, and it stops once the disk is below this level. Making it start earlier asks for Touch ID or your password." },
    Row { id: Id::DiskLimits, area: "Disk", name: "Disk limits", help: "The warning and critical levels, the reserve file and the ntfy and webhook addresses. Edit the `disk` key in settings.json." },
    Row { id: Id::FocusAuto, area: "Focus", name: "Ask to close apps", help: "When memory reaches the warning level, jazari asks on Telegram which apps to close (macOS)." },
    Row { id: Id::Answer, area: "Answering from the dashboard", name: "Answer prompts here", help: "Lets the `r` key answer a session's permission prompt or question. Only you can change it, from a terminal outside Claude Code." },
    Row { id: Id::AnswerWait, area: "Answering from the dashboard", name: "Wait for an answer", help: "How long a prompt waits for an answer from the dashboard. Only you can change it, from a terminal outside Claude Code." },
    Row { id: Id::Retention, area: "History", name: "Keep usage history", help: "How long jazari keeps usage history. A shorter time deletes older history, so it is set from a terminal." },
    Row { id: Id::GeneratorModel, area: "Models", name: "Prompt writer", help: "The model that writes a prompt from a rough idea (`n`). Edit `generator_model` in settings.json." },
    Row { id: Id::JudgeModel, area: "Models", name: "Cleanup advice", help: "The model that `J` asks about data in the disk view. Edit `models.clean_judge` in settings.json." },
    Row { id: Id::Plan, area: "Build", name: "Claude plan", help: "Your Claude plan. jazari's workers keep part of the usage window free for you, based on it." },
    Row { id: Id::ClaudeTokens, area: "Build", name: "Claude tokens", help: "The Claude login tokens that jazari's work runs on, in the order of use. The first one runs the next task. A running task keeps its token." },
    Row { id: Id::AutoSwitch, area: "Build", name: "Auto-switch tokens", help: "When the first token's usage window is full, the next task runs on the next token, and the work goes back once the window resets. Turning it on asks for Touch ID or your password." },
    Row { id: Id::AutoAnswer, area: "Build", name: "Auto-answer", help: "Per product: jazari answers a worker's routine question with the worker's recommended option." },
    Row { id: Id::Telegram, area: "Build", name: "Telegram bridge", help: "Lets you give commands from your paired Telegram chat. Pair a chat first, then run the bridge." },
    Row { id: Id::TelegramBot, area: "Build", name: "Telegram bot", help: "The saved bot that jazari talks through. A switch moves the open cards to the new bot." },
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
    UsageResume(bool),
    HandoffPick(bool),
    HandoffClose(bool),
    SkillCheck(bool),
    AutoClean(bool),
    AutoCleanB(bool),
    AutoCleanFrom(crate::disk::Level),
    FocusAuto(bool),
    AutoSwitch(bool),
}

/// The handoff warning's steps, each one earlier than the one before it.
const WARN_STEPS: &[u32] = &[90, 80, 70];
/// The context block's steps, each one earlier than the one before it.
const BLOCK_STEPS: &[u32] = &[95, 90, 80];
/// The usage limit warning's steps.
const USAGE_WARN_STEPS: &[u32] = &[95, 90, 80];
/// The usage limit block's steps.
const USAGE_BLOCK_STEPS: &[u32] = &[99, 98, 95];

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
        Id::ClaudeTokens => s.claude_tokens.clone(),
        Id::AutoSwitch => on_off(s.auto_switch).into(),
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
        Id::UsageResume => Write::UsageResume(!s.usage_resume),
        Id::HandoffPick => Write::HandoffPick(!s.handoff_pick),
        Id::HandoffClose => Write::HandoffClose(!s.handoff_close),
        Id::SkillCheck => Write::SkillCheck(!s.skill_check),
        Id::AutoClean => Write::AutoClean(!s.auto_clean),
        Id::AutoCleanB => Write::AutoCleanB(!s.auto_clean_b),
        Id::AutoCleanFrom => Write::AutoCleanFrom(if s.auto_clean_from == crate::disk::Level::Notice { crate::disk::Level::Warning } else { crate::disk::Level::Notice }),
        Id::FocusAuto => Write::FocusAuto(!s.focus_auto),
        Id::AutoSwitch => Write::AutoSwitch(!s.auto_switch),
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
        Write::Warn(p) => later(s.warn, p),
        Write::Block(p) => later(s.block, p),
        Write::UsageWarn(p) => later(s.usage_warn, p),
        Write::UsageBlock(p) => later(s.usage_block, p),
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
        Write::UsageResume(on) => format!("jazari watch usage-guard --resume {}", on_off(on)),
        Write::HandoffPick(on) => format!("jazari build handoff --pick {}", on_off(on)),
        Write::HandoffClose(on) => format!("jazari build handoff --auto-close {}", on_off(on)),
        Write::AutoClean(on) => format!("press o in the disk view to turn auto-clean {}", on_off(on)),
        Write::AutoCleanB(on) => format!("jazari watch clean --auto-clean-tier-b {}", on_off(on)),
        Write::AutoCleanFrom(level) => format!("jazari watch clean --auto-from {}", level.key()),
        Write::FocusAuto(on) => format!("jazari watch focus --auto {}", on_off(on)),
        Write::AutoSwitch(on) => format!("jazari build claude auto-switch {}", on_off(on)),
        Write::Alerts(_) => "press m in the list".into(),
        Write::MouseWheel(_) => "press M in the list".into(),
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
        Id::ClaudeTokens => "jazari build claude tokens|use|order",
        Id::TelegramBot => "jazari build telegram bots|use",
        Id::AutoAnswer => "jazari build auto-answer <product> on|off",
        Id::Telegram => "jazari build telegram pair, then jazari build bridge",
        _ => return None,
    })
}

/// What the view reads, writes and asks, replaced in tests.
#[derive(Clone)]
pub struct Env {
    pub load: Arc<dyn Fn() -> Snapshot + Send + Sync>,
    pub write: Arc<dyn Fn(Write) -> anyhow::Result<()> + Send + Sync>,
    /// Asks for Touch ID or the password with this reason; blocks until the user answers.
    pub confirm: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// Whether this machine can ask for Touch ID or the password at all.
    pub presence: bool,
}

impl Env {
    pub fn real() -> Self {
        Env { load: Arc::new(Snapshot::load), write: Arc::new(apply), confirm: Arc::new(crate::presence::confirm), presence: crate::presence::available() }
    }
}

/// Saves one change through the same functions as the matching command, so the action log
/// records it.
fn apply(w: Write) -> anyhow::Result<()> {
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
    }
}

enum Msg {
    /// The write's result and the values read after it.
    Done(Result<String, String>, Box<Snapshot>),
}

pub struct SettingsView {
    pub snap: Snapshot,
    pub selected: usize,
    /// What is being saved right now, shown while the worker runs.
    pub pending: Option<String>,
    /// The last result or hint.
    pub note: Option<String>,
    env: Env,
    rx: Option<Receiver<Msg>>,
}

impl SettingsView {
    pub fn open() -> Self {
        Self::with(Env::real())
    }

    pub fn with(env: Env) -> Self {
        SettingsView { snap: (env.load)(), selected: 0, pending: None, note: None, env, rx: None }
    }

    pub fn row(&self) -> &'static Row {
        &ROWS[self.selected.min(ROWS.len() - 1)]
    }

    /// Handles a key; false closes the view.
    pub fn on_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Esc | KeyCode::Char('q' | ',') | KeyCode::Left | KeyCode::Char('h') => return false,
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(ROWS.len() - 1),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = ROWS.len() - 1,
            KeyCode::Enter | KeyCode::Char(' ') => self.change(),
            _ => {}
        }
        true
    }

    fn change(&mut self) {
        if self.pending.is_some() {
            return;
        }
        let row = self.row();
        let Some(w) = next(row.id, &self.snap) else {
            self.note = command(row.id).map(|c| format!("Change it from a terminal: {c}"));
            return;
        };
        let presence = needs_presence(w, &self.snap);
        if presence && !self.env.presence {
            self.note = Some(format!("This change needs Touch ID, which this computer can't ask for. Run: {}", write_command(w)));
            return;
        }
        let what = format!("{}: {}", row.name, after(row.id, w, &self.snap));
        self.pending = Some(if presence { format!("{what} · confirm with Touch ID or your password") } else { format!("{what} · saving") });
        self.note = None;
        let env = self.env.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = if presence && !(env.confirm)(&format!("change the jazari setting {what}")) {
                Err(format!("Not changed: {what}. Touch ID or the password was not confirmed."))
            } else {
                (env.write)(w).map(|()| format!("Saved: {what}")).map_err(|e| format!("Couldn't save {what}: {e}"))
            };
            let _ = tx.send(Msg::Done(result, Box::new((env.load)())));
        });
        self.rx = Some(rx);
    }

    /// Takes the worker's result, if it has one.
    pub fn tick(&mut self) {
        if let Some(Ok(Msg::Done(result, snap))) = self.rx.as_ref().map(|rx| rx.try_recv()) {
            self.rx = None;
            self.pending = None;
            self.snap = *snap;
            self.note = Some(result.unwrap_or_else(|e| e));
        }
    }

    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        vec![("↑↓", "select"), ("enter", "change"), ("g/G", "top/bottom"), ("q/esc", "back")]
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
        Write::UsageResume(v) => s.usage_resume = v,
        Write::HandoffPick(v) => s.handoff_pick = v,
        Write::HandoffClose(v) => s.handoff_close = v,
        Write::SkillCheck(v) => s.skill_check = v,
        Write::AutoClean(v) => s.auto_clean = v,
        Write::AutoCleanB(v) => s.auto_clean_b = v,
        Write::AutoCleanFrom(v) => s.auto_clean_from = v,
        Write::FocusAuto(v) => s.focus_auto = v,
        Write::AutoSwitch(v) => s.auto_switch = v,
    }
    value(id, &s)
}

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);
const FRAME: Style = Style::new().fg(Color::Indexed(240));

/// The short hint at the end of a row: how enter changes it.
fn hint(id: Id, s: &Snapshot, presence: bool) -> String {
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
    f.render_widget(Paragraph::new(lines).scroll((top as u16, 0)), list);

    let row = v.row();
    let status = match (&v.pending, &v.note) {
        (Some(p), _) => Span::styled(format!(" {p}"), Style::new().fg(Color::Yellow)),
        (None, Some(n)) => Span::styled(format!(" {n}"), Style::new().fg(ACCENT)),
        (None, None) => Span::raw(""),
    };
    let text = vec![Line::from(Span::styled(format!(" {}", row.help), Style::new().fg(MUTED))), Line::from(status)];
    f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(Block::new().borders(ratatui::widgets::Borders::TOP).border_style(FRAME)), detail);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A fake machine: the settings live in memory, and every write and every Touch ID question is
    /// recorded.
    struct Fake {
        snap: Arc<Mutex<Snapshot>>,
        writes: Arc<Mutex<Vec<Write>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    fn fake(start: Snapshot, presence: bool, confirms: bool) -> (SettingsView, Fake) {
        let snap = Arc::new(Mutex::new(start));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (s, w, a) = (snap.clone(), writes.clone(), asked.clone());
        let s2 = snap.clone();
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
                    _ => {}
                }
                Ok(())
            }),
            confirm: Arc::new(move |reason| {
                a.lock().unwrap().push(reason.to_string());
                confirms
            }),
            presence,
        };
        (SettingsView::with(env), Fake { snap, writes, asked })
    }

    fn safe() -> Snapshot {
        Snapshot { alerts: true, command_check: true, osv: false, disk_guard: true, resources_guard: true, warn: Some(80), block: Some(90), usage_warn: Some(90), usage_block: Some(98), ..Snapshot::default() }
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
        assert_eq!(next(Id::ClaudeTokens, &safe()), None, "tokens are chosen from a terminal");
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
            assert!(next(row.id, &s).is_some() != command(row.id).is_some(), "{:?}", row.id);
        }
    }
}
