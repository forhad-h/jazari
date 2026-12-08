//! Settings as actions. Each setting that the Settings view can change, the usage caps and desk
//! hours are actions of the request layer (`Run::Setting`). Only the computer reaches them, never
//! Telegram. A change goes through the gate like any other action: a change that makes a
//! protection looser asks for Touch ID or the password, as the Settings view does.
//!
//! A change can be temporary: "95% until 13:00", "for 2h", or "until the window resets". jazari
//! keeps what to restore in `<data>/temporary-settings.json`. The supervisor's tick and the
//! dashboard put the old value back when the time comes. The Settings view and `/limits` show a
//! temporary value as "95% until 13:00, then 98%".
//!
//! The Build chat proposes a change as a structured `change`. jazari shows it as a card
//! ("Usage limit block: 98% → 95% until 13:00") with a Run it button, which runs
//! `/setting <key> <value> [until <when>]` through the gate.

use super::registry::{ActionSpec, Reach, Risk, Run, Slot};
use super::{Args, View};
use crate::jazari::desk::Step;

/// How a setting's value is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `on` or `off`.
    Switch,
    /// A percent from 1 to 100, or `off`.
    Pct,
    /// Whole points of a usage window.
    Points,
    /// A disk level: `warning` or `notice`.
    Level,
    /// Desk hours: `off`, `on`, `today` (an override until today's desk hours end) or `always`.
    Desk,
    /// A number of tokens, such as `2M`, or `off`.
    Tokens,
}

/// Which change makes a setting looser, so that it asks for Touch ID or the password first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looser {
    /// Turning it off.
    Off,
    /// Turning it on: it lets jazari delete files or move work on its own.
    On,
    /// Every change: it decides whether jazari ends sessions.
    Any,
    /// No change is looser.
    Never,
    /// Off, or a higher number.
    Later,
    /// A smaller number.
    Smaller,
    /// The earlier disk level (`notice`): auto-clean deletes more on its own.
    Earlier,
    /// Anything but plain `on`: desk hours keep the founder's usage windows free.
    NotOn,
}

/// One setting that a request can change.
#[derive(Debug)]
pub struct Setting {
    /// The action's name, `setting.<key>`.
    pub action: &'static str,
    /// The name that the Settings view and the cards show.
    pub name: &'static str,
    pub kind: Kind,
    looser: Looser,
}

impl Setting {
    /// The key in `/setting <key> <value>`.
    pub fn key(&self) -> &'static str {
        self.action.trim_start_matches("setting.")
    }
}

const fn s(action: &'static str, name: &'static str, kind: Kind, looser: Looser) -> Setting {
    Setting { action, name, kind, looser }
}

use Kind::*;

/// Every setting that a request can change, in the order of the Settings view.
pub const SETTINGS: &[Setting] = &[
    s("setting.command_check", "Command check", Switch, Looser::Off),
    s("setting.osv", "OSV package lookups", Switch, Looser::Off),
    s("setting.disk_guard", "Disk guard", Switch, Looser::Off),
    s("setting.resources_guard", "Memory and CPU guard", Switch, Looser::Off),
    s("setting.handoff_warning", "Handoff warning", Pct, Looser::Later),
    s("setting.context_block", "Context block", Pct, Looser::Later),
    s("setting.handoff_pick", "Handoff picks skills", Switch, Looser::Never),
    s("setting.handoff_close", "Handoff ends old session", Switch, Looser::Any),
    s("setting.usage_warning", "Usage limit warning", Pct, Looser::Later),
    s("setting.usage_block", "Usage limit block", Pct, Looser::Later),
    s("setting.handoff_reserve", "Handoff reserve", Points, Looser::Smaller),
    s("setting.usage_resume", "Resume after the reset", Switch, Looser::Never),
    s("setting.skill_check", "Skill timing check", Switch, Looser::Off),
    s("setting.auto_clean", "Auto-clean tier A", Switch, Looser::On),
    s("setting.auto_clean_b", "Auto-clean tier B", Switch, Looser::On),
    s("setting.auto_clean_from", "Auto-clean starts at", Level, Looser::Earlier),
    s("setting.focus_auto", "Ask to close apps", Switch, Looser::Never),
    s("setting.auto_switch", "Auto-switch tokens", Switch, Looser::On),
    s("setting.desk", "Desk hours", Desk, Looser::NotOn),
    s("setting.max_5h", "5-hour cap", Pct, Looser::Later),
    s("setting.max_7d", "7-day cap", Pct, Looser::Later),
    s("setting.weekly_pace", "Weekly pace", Switch, Looser::Off),
    s("setting.max_tokens_5h", "5-hour token cap", Tokens, Looser::Later),
    s("setting.max_tokens_7d", "7-day token cap", Tokens, Looser::Later),
    s("setting.chat_budget_5h", "Chat budget per 5 hours", Tokens, Looser::Later),
    s("setting.chat_budget_7d", "Chat budget per 7 days", Tokens, Looser::Later),
    s("setting.chat_auto", "Chat fixes on its own", Switch, Looser::On),
];

const fn a(name: &'static str, summary: &'static str, phrases: &'static [&'static str]) -> ActionSpec {
    ActionSpec { name, summary, phrases, views: &[View::Settings], slots: &[Slot::Value], extra: &[Slot::Duration], risk: Risk::Change, reach: Reach::Computer, run: Run::Setting }
}

/// The actions of [`SETTINGS`], for the registry. Each name is a row of `SETTINGS`.
pub const ACTIONS: &[ActionSpec] = &[
    a("setting.command_check", "turn the command check on or off", &["command check", "set command check", "risk check"]),
    a("setting.osv", "turn the OSV package lookups on or off", &["osv", "osv lookups", "package lookups"]),
    a("setting.disk_guard", "turn the disk guard on or off", &["disk guard", "set disk guard"]),
    a("setting.resources_guard", "turn the memory and CPU guard on or off", &["memory guard", "cpu guard", "resources guard"]),
    a("setting.handoff_warning", "set the handoff warning, a percent of the context, or off", &["handoff warning", "context warning", "set handoff warning"]),
    a("setting.context_block", "set the context block, a percent of the context, or off", &["context block", "set context block"]),
    a("setting.handoff_pick", "let a small model pick skills for a handoff, on or off", &["handoff picks skills", "handoff skills"]),
    a("setting.handoff_close", "let a handoff end the old session, on or off", &["handoff ends old session", "handoff close", "close old session"]),
    a("setting.usage_warning", "set the usage limit warning, a percent, or off", &["usage warning", "usage limit warning", "set usage warning"]),
    a("setting.usage_block", "set the usage limit block, a percent, or off", &["usage block", "usage limit block", "set usage block"]),
    a("setting.handoff_reserve", "set the points of the usage window kept for the handoff", &["handoff reserve", "usage reserve", "set handoff reserve"]),
    a("setting.usage_resume", "resume sessions after the usage reset, on or off", &["resume after reset", "usage resume", "resume after the reset"]),
    a("setting.skill_check", "turn the skill timing check on or off", &["skill check", "skill timing check"]),
    a("setting.auto_clean", "turn auto-clean tier A on or off", &["auto clean tier a", "auto-clean tier a", "automatic cleanup tier a"]),
    a("setting.auto_clean_b", "turn auto-clean tier B on or off", &["auto clean tier b", "auto-clean tier b", "automatic cleanup tier b"]),
    a("setting.auto_clean_from", "start auto-clean at the warning or the notice level", &["auto clean starts", "auto-clean level", "auto clean from"]),
    a("setting.focus_auto", "tell you in Telegram which apps to close when memory is low, on or off", &["ask to close apps", "close apps", "focus auto"]),
    a("setting.auto_switch", "switch to the next Claude token when a window is full, on or off", &["auto switch", "auto-switch tokens", "switch tokens"]),
    a("setting.desk", "desk hours: off, on, today (an override until today's end) or always", &["desk hours", "desk", "office hours", "desk override"]),
    a("setting.max_5h", "cap jazari's share of the 5-hour window, a percent, or off", &["5-hour cap", "5h cap", "five hour cap", "cap 5h"]),
    a("setting.max_7d", "cap jazari's share of the 7-day window, a percent, or off", &["7-day cap", "7d cap", "seven day cap", "weekly cap", "cap 7d"]),
    a("setting.weekly_pace", "turn the weekly pace on or off; off lets jazari use the 7-day window up to its cap", &["weekly pace", "7-day pace", "weekly rate"]),
    a("setting.max_tokens_5h", "cap jazari's tokens per 5 hours, such as 4M, or off", &["5-hour token cap", "tokens per 5 hours", "5h token cap"]),
    a("setting.max_tokens_7d", "cap jazari's tokens per 7 days, such as 15M, or off", &["7-day token cap", "tokens per 7 days", "tokens per week"]),
    a("setting.chat_budget_5h", "cap the chat's own tokens per 5 hours, such as 400k, or off", &["chat budget 5h", "chat 5-hour budget", "chat tokens per 5 hours"]),
    a("setting.chat_budget_7d", "cap the chat's own tokens per 7 days, such as 1.5M, or off", &["chat budget 7d", "chat 7-day budget", "chat weekly budget"]),
    a("setting.chat_auto", "let the chat run its small, undoable fixes on its own, on or off", &["chat auto", "chat auto fixes", "chat fixes on its own"]),
];

/// The setting of an action, or of a key.
pub fn find(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.action == name || s.key() == name)
}

/// A setting's value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Switch(bool),
    Pct(Option<u32>),
    Points(u32),
    Level(crate::disk::Level),
    Desk(Step),
    Tokens(Option<u64>),
}

impl Value {
    /// The value as the cards and the Settings view show it, and as `/setting` reads it back.
    pub fn label(&self) -> String {
        match self {
            Value::Switch(on) => if *on { "on" } else { "off" }.into(),
            Value::Pct(p) => p.map_or("off".into(), |p| format!("{p}%")),
            Value::Points(p) => format!("{p} point{}", if *p == 1 { "" } else { "s" }),
            Value::Level(l) => l.key().into(),
            Value::Desk(step) => desk_key(*step).into(),
            Value::Tokens(n) => n.map_or("off".into(), crate::model::fmt_count),
        }
    }

    /// The value in the form that `/setting` takes.
    pub fn arg(&self) -> String {
        match self {
            Value::Points(p) => p.to_string(),
            other => other.label(),
        }
    }
}

fn desk_key(step: Step) -> &'static str {
    match step {
        Step::Off => "off",
        Step::On => "on",
        Step::Today => "today",
        Step::Always => "always",
    }
}

/// Reads a value for a setting, or says why it can't be one.
pub fn parse(s: &Setting, text: &str) -> Result<Value, String> {
    let t = text.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
    let off = matches!(t.as_str(), "off" | "none" | "no cap");
    let bad = |what: &str| format!("'{text}' is not {what} for {}.", s.name);
    match s.kind {
        Kind::Switch => match t.as_str() {
            "on" | "yes" | "true" => Ok(Value::Switch(true)),
            "off" | "no" | "false" => Ok(Value::Switch(false)),
            _ => Err(bad("on or off")),
        },
        Kind::Pct if off => Ok(Value::Pct(None)),
        Kind::Pct => crate::jazari::limits::parse_pct(&t).map(|p| Value::Pct(Some(p))).map_err(|_| bad("a percent from 1 to 100, or off")),
        Kind::Points => t.trim_end_matches("points").trim_end_matches("point").trim().parse::<u32>().ok().filter(|p| (1..=50).contains(p)).map(Value::Points).ok_or_else(|| bad("a number of points from 1 to 50")),
        Kind::Level => match t.as_str() {
            "warning" => Ok(Value::Level(crate::disk::Level::Warning)),
            "notice" => Ok(Value::Level(crate::disk::Level::Notice)),
            _ => Err(bad("warning or notice")),
        },
        Kind::Desk => match t.as_str() {
            "off" => Ok(Value::Desk(Step::Off)),
            "on" => Ok(Value::Desk(Step::On)),
            "today" => Ok(Value::Desk(Step::Today)),
            "always" => Ok(Value::Desk(Step::Always)),
            _ => Err(bad("off, on, today or always")),
        },
        Kind::Tokens if off => Ok(Value::Tokens(None)),
        Kind::Tokens => crate::jazari::limits::parse_tokens(&t).map(|n| Value::Tokens(Some(n))).map_err(|_| bad("a token count such as 4M, or off")),
    }
}

/// The question for a setting's missing value, with buttons for a fixed set of values.
pub fn question(action: &str) -> (String, Vec<(String, String)>) {
    let Some(s) = find(action) else { return ("What is the value?".into(), Vec::new()) };
    let buttons = |v: &[&str]| v.iter().map(|v| (v.to_string(), v.to_string())).collect();
    match s.kind {
        Kind::Switch => (format!("{}: on or off?", s.name), buttons(&["on", "off"])),
        Kind::Pct => (format!("What should {} be? Type a percent, such as 90%, or off.", s.name), Vec::new()),
        Kind::Points => (format!("How many points should {} keep?", s.name), Vec::new()),
        Kind::Level => (format!("{}: the warning level or the earlier notice level?", s.name), buttons(&["warning", "notice"])),
        Kind::Desk => ("Desk hours: off, on, today (an override until today's end) or always?".into(), buttons(&["off", "on", "today", "always"])),
        Kind::Tokens => (format!("What should {} be? Type a token count, such as 4M, or off.", s.name), Vec::new()),
    }
}

/// Whether going from `from` to `to` makes the setting looser, so that it asks for Touch ID or
/// the password first.
///
/// `plan_stop` is where the plan's reserve stops work, for the two percent caps. A cap that is
/// removed falls back to it, so removing a cap above it is stricter. See [`cap_looser`].
pub fn looser(s: &Setting, from: &Value, to: &Value, plan_stop: Option<u64>) -> bool {
    let num = |v: &Value| match v {
        Value::Pct(p) => p.map(u64::from),
        Value::Tokens(n) => *n,
        _ => None,
    };
    match (s.looser, to) {
        (Looser::Off, Value::Switch(on)) => !on,
        (Looser::On, Value::Switch(on)) => *on,
        (Looser::Any, _) => from != to,
        (Looser::Never, _) => false,
        // Off is looser than any number, and a higher number is looser than a lower one.
        (Looser::Later, _) => cap_looser(num(from), num(to), plan_stop),
        (Looser::Smaller, Value::Points(p)) => matches!(from, Value::Points(f) if p < f),
        (Looser::Earlier, Value::Level(l)) => *l == crate::disk::Level::Notice,
        (Looser::NotOn, Value::Desk(step)) => *step != Step::On,
        _ => false,
    }
}

/// Whether a new number (`None` is off) lets jazari use more than the old one. The Settings view
/// and the requests both ask this, so Touch ID is asked in the same cases.
///
/// With a `plan_stop` (a percent cap), off means the plan's reserve, so each side is compared as
/// the point where work stops. Without one, off is no limit: it is looser than any number, and
/// the first number set is stricter.
pub fn cap_looser(from: Option<u64>, to: Option<u64>, plan_stop: Option<u64>) -> bool {
    match plan_stop {
        Some(stop) => to.unwrap_or(stop) > from.unwrap_or(stop),
        None => match (from, to) {
            (_, None) => from.is_some(),
            (None, Some(_)) => false,
            (Some(a), Some(b)) => b > a,
        },
    }
}

/// The longest temporary change that needs no Touch ID: 7 days.
pub const TEMP_MAX: f64 = 7.0 * 86_400.0;

/// Whether a change asks for Touch ID or the password. The requests and the Settings view both
/// ask this, so the rule is the same in both places. A change asks when:
///
/// 1. it is looser than the value now ([`looser`]);
/// 2. it is temporary and ends more than [`TEMP_MAX`] from `now`;
/// 3. a temporary change of the same setting runs (in `temps`), the new value is looser than the
///    value that comes back after it, and the new change ends later or never ends. Without this
///    step, the same looser value with no end would make a temporary value permanent with one tap.
pub fn needs_touch_id(s: &Setting, from: &Value, to: &Value, until: Option<f64>, temps: &[Temp], plan_stop: Option<u64>, now: f64) -> bool {
    if looser(s, from, to, plan_stop) || until.is_some_and(|u| u - now > TEMP_MAX) {
        return true;
    }
    // A value to put back that jazari can't read counts as the strictest.
    temps.iter().find(|t| t.action == s.action).is_some_and(|t| until.is_none_or(|u| u > t.until) && parse(s, &t.restore).map_or(true, |r| looser(s, &r, to, plan_stop)))
}

/// A change that puts the old value back at `until`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Temp {
    /// The setting's action, `setting.<key>`.
    pub action: String,
    /// The temporary value, as `/setting` takes it.
    pub value: String,
    /// The value to put back.
    pub restore: String,
    pub until: f64,
}

/// Where settings are read and written. [`Real`] is the machine's; tests pass a fake.
pub trait Backend {
    fn get(&self, s: &Setting) -> anyhow::Result<Value>;
    fn set(&self, s: &Setting, v: &Value) -> anyhow::Result<()>;
    /// The temporary changes that wait to be undone.
    fn temporary(&self) -> Vec<Temp>;
    fn save_temporary(&self, all: &[Temp]) -> anyhow::Result<()>;
    /// When the 5-hour usage window resets, when jazari knows it.
    fn window_reset(&self) -> Option<f64>;
    /// Where the plan's reserve stops work for a percent cap, as a percent of its window.
    fn plan_stop(&self, _s: &Setting) -> Option<u64> {
        None
    }
}

/// When a temporary change ends, from the words after "until" or "for": a clock time (`13:00`,
/// `6pm`), a day (`tomorrow`, or a weekday such as `friday`: the start of that day, 00:00 local
/// time, the next time it comes), a time from now (`2h`, `30m`, `1d`), or the reset of the usage
/// window (`reset`).
pub fn parse_until(text: &str, now: f64, reset: Option<f64>) -> Result<f64, String> {
    let t = text.trim().to_ascii_lowercase();
    let t = t.trim_start_matches("until ").trim_start_matches("for ").trim();
    if t.contains("reset") {
        return reset.filter(|r| *r > now).ok_or_else(|| "jazari doesn't know when the usage window resets yet. Name a time, such as 13:00 or 2h.".into());
    }
    let unit = t.chars().last().and_then(|c| match c {
        'm' => Some(60.0),
        'h' => Some(3600.0),
        'd' => Some(86_400.0),
        _ => None,
    });
    if let Some(per) = unit
        && let Ok(n) = t[..t.len() - 1].parse::<f64>()
        && n > 0.0
    {
        return Ok(now + n * per);
    }
    use chrono::{Datelike, TimeZone};
    let local = chrono::DateTime::from_timestamp(now as i64, 0).map(|d| d.with_timezone(&chrono::Local)).ok_or("the clock is wrong")?;
    let on = |date: chrono::NaiveDate, h: u32, m: u32| date.and_hms_opt(h, m, 0).and_then(|d| chrono::Local.from_local_datetime(&d).earliest()).map(|d| d.timestamp() as f64);
    // A clock time that has passed today means tomorrow.
    let clock_at = |h: u32, m: u32| -> Result<f64, String> {
        let ts = on(local.date_naive(), h, m).ok_or("that time doesn't exist today")?;
        Ok(if ts <= now { ts + 86_400.0 } else { ts })
    };
    let spaced = t.replace(" am", "am").replace(" pm", "pm");
    if let Some((digits, pm)) = spaced.strip_suffix("pm").map(|d| (d, true)).or_else(|| spaced.strip_suffix("am").map(|d| (d, false))) {
        let (h, m) = digits.split_once(':').map_or((digits, "0"), |(h, m)| (h, m));
        if let (Ok(h), Ok(m)) = (h.trim().parse::<u32>(), m.trim().parse::<u32>())
            && (1..=12).contains(&h)
            && m < 60
        {
            return clock_at(h % 12 + if pm { 12 } else { 0 }, m);
        }
    }
    if let Some((h, m)) = t.split_once(':')
        && let (Ok(h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>())
        && h < 24
        && m < 60
    {
        return clock_at(h, m);
    }
    // A day means its start, 00:00 local time: tomorrow, or the next time that weekday starts.
    let today = local.date_naive();
    let day = if t == "tomorrow" {
        today.succ_opt()
    } else {
        WEEKDAYS.iter().position(|(full, short)| t == *full || t == *short).and_then(|i| {
            let ahead = (i as i64 - i64::from(today.weekday().num_days_from_monday())).rem_euclid(7);
            today.checked_add_days(chrono::Days::new(if ahead == 0 { 7 } else { ahead as u64 }))
        })
    };
    if let Some(day) = day {
        return on(day, 0, 0).ok_or_else(|| "that day doesn't start at 00:00 here".to_string());
    }
    Err(format!("'{text}' is not a time: say 13:00, 6pm, Friday, tomorrow, 2h or the reset."))
}

/// The weekdays, by their full and their short name, from Monday.
pub const WEEKDAYS: [(&str, &str); 7] = [("monday", "mon"), ("tuesday", "tue"), ("wednesday", "wed"), ("thursday", "thu"), ("friday", "fri"), ("saturday", "sat"), ("sunday", "sun")];

/// A time as 13:00, or with the weekday, such as Fri 00:00, when it is not today. A time more
/// than 6 days away also shows its date, such as Tue 2027-01-12 14:00, so a far end is clear.
pub fn clock(ts: f64) -> String {
    clock_at(ts, crate::now())
}

fn clock_at(ts: f64, now: f64) -> String {
    let local = |t: f64| chrono::DateTime::from_timestamp(t as i64, 0).map(|t| t.with_timezone(&chrono::Local));
    let (Some(at), Some(today)) = (local(ts), local(now)) else { return String::new() };
    let format = if (ts - now).abs() > 6.0 * 86_400.0 {
        "%a %Y-%m-%d %H:%M"
    } else if at.date_naive() == today.date_naive() {
        "%H:%M"
    } else {
        "%a %H:%M"
    };
    at.format(format).to_string()
}

/// The value as the Settings view and `/limits` show it: "95% until 13:00, then 98%" while a
/// temporary change runs.
pub fn shown(action: &str, value: &str, temps: &[Temp]) -> String {
    match temps.iter().find(|t| t.action == action) {
        Some(t) => format!("{value} until {}, then {}", clock(t.until), shown_value(action, &t.restore)),
        None => value.to_string(),
    }
}

/// A stored value as its label: "3 points", not "3".
fn shown_value(action: &str, value: &str) -> String {
    find(action).and_then(|s| parse(s, value).ok()).map_or_else(|| value.to_string(), |v| v.label())
}

/// What a change would do, for the confirmation and the Build chat's card:
/// "Usage limit block: 98% → 95% until 13:00".
pub fn card(s: &Setting, from: Option<&Value>, to: &Value, until: Option<f64>) -> String {
    let from = from.map_or(String::new(), |f| format!("{} → ", f.label()));
    let until = until.map_or(String::new(), |u| format!(" until {}", clock(u)));
    format!("{}: {from}{}{until}", s.name, to.label())
}

/// The details of a request to change a setting: its value and, when given, when it ends.
fn change_of(s: &Setting, args: &Args, now: f64, backend: Option<&dyn Backend>) -> Result<(Value, Option<f64>), String> {
    let value = parse(s, args.get("value").map_or("", String::as_str))?;
    let until = match (args.get("until"), args.get("duration")) {
        (Some(u), _) => Some(parse_until(u, now, backend.and_then(|b| b.window_reset()))?),
        (None, Some(d)) => Some(parse_until(d, now, None)?),
        (None, None) => None,
    };
    Ok((value, until))
}

/// The confirmation text of a request to change a setting.
pub fn what(spec: &ActionSpec, args: &Args, now: f64, backend: Option<&dyn Backend>) -> String {
    let Some(s) = find(spec.name) else { return spec.summary.into() };
    match change_of(s, args, now, backend) {
        Ok((to, until)) => {
            let from = backend.and_then(|b| b.get(s).ok());
            format!("change {}", card(s, from.as_ref(), &to, until))
        }
        Err(_) => spec.summary.into(),
    }
}

/// How much a change asks for: a change that [`needs_touch_id`] is an act, and any other change is
/// a small change.
pub fn risk(spec: &ActionSpec, args: &Args, now: f64, backend: Option<&dyn Backend>) -> Risk {
    let (Some(s), Some(b)) = (find(spec.name), backend) else { return spec.risk };
    match (change_of(s, args, now, backend), b.get(s)) {
        (Ok((to, until)), Ok(from)) if needs_touch_id(s, &from, &to, until, &b.temporary(), b.plan_stop(s), now) => Risk::Act,
        _ => spec.risk,
    }
}

/// Whether a change asks for Touch ID or the password: it makes a protection looser.
pub fn needs_presence(spec: &ActionSpec, args: &Args, now: f64, backend: Option<&dyn Backend>) -> bool {
    risk(spec, args, now, backend) == Risk::Act
}

/// Makes a change that the gate allowed. A temporary change records the value to put back; a
/// change for good ends a temporary change of the same setting. Gives what changed.
pub fn apply(b: &dyn Backend, spec: &ActionSpec, args: &Args, now: f64) -> Result<String, String> {
    let s = find(spec.name).ok_or("That setting is not known.")?;
    let (to, until) = change_of(s, args, now, Some(b))?;
    change(b, s, to, until)
}

/// Makes a change to a value that is already read. `until` is when a temporary change ends; see
/// [`apply`].
pub fn change(b: &dyn Backend, s: &Setting, to: Value, until: Option<f64>) -> Result<String, String> {
    let from = b.get(s).map_err(|e| format!("Couldn't read {}: {e:#}", s.name))?;
    let mut temps = b.temporary();
    // The value to put back is the one from before the first temporary change.
    let restore = temps.iter().find(|t| t.action == s.action).map_or_else(|| from.arg(), |t| t.restore.clone());
    temps.retain(|t| t.action != s.action);
    if let Some(until) = until {
        temps.push(Temp { action: s.action.into(), value: to.arg(), restore: restore.clone(), until });
    }
    b.set(s, &to).map_err(|e| format!("Couldn't change {}: {e:#}", s.name))?;
    b.save_temporary(&temps).map_err(|e| format!("Changed {}, but couldn't keep when to change it back: {e:#}", s.name))?;
    Ok(match until {
        Some(u) => format!("{}, then {}.", card(s, Some(&from), &to, Some(u)), shown_value(s.action, &restore)),
        None => format!("{}.", card(s, Some(&from), &to, None)),
    })
}

/// Puts back the settings whose temporary change has ended. Gives one line for each.
pub fn restore_due(b: &dyn Backend, now: f64) -> Vec<String> {
    let temps = b.temporary();
    let (due, keep): (Vec<Temp>, Vec<Temp>) = temps.into_iter().partition(|t| t.until <= now);
    if due.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut keep = keep;
    for t in due {
        let Some(s) = find(&t.action) else { continue };
        match parse(s, &t.restore).map_err(anyhow::Error::msg).and_then(|v| b.set(s, &v)) {
            Ok(()) => out.push(format!("{} is back to {}.", s.name, shown_value(s.action, &t.restore))),
            // Try again at the next tick.
            Err(e) => {
                out.push(format!("Couldn't put {} back to {}: {e:#}", s.name, t.restore));
                keep.push(t);
            }
        }
    }
    if let Err(e) = b.save_temporary(&keep) {
        out.push(format!("Couldn't save the temporary settings: {e:#}"));
    }
    out
}

/// `/setting <key> <value> [until <when>]`: the action and its details, or None for another line.
pub fn parse_line(line: &str) -> Option<Result<(&'static ActionSpec, Args), String>> {
    let rest = line.trim().strip_prefix("/setting")?;
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let Some((key, rest)) = words.split_first() else {
        return Some(Err(format!("Name a setting: /setting <key> <value> [until 13:00]. The keys: {}.", SETTINGS.iter().map(Setting::key).collect::<Vec<_>>().join(", "))));
    };
    let Some(spec) = find(key).and_then(|s| ACTIONS.iter().find(|a| a.name == s.action)) else {
        return Some(Err(format!("There is no setting called {key}.")));
    };
    let (value, until) = match rest.iter().position(|w| w.eq_ignore_ascii_case("until") || w.eq_ignore_ascii_case("for")) {
        Some(i) => (rest[..i].join(" "), Some(rest[i + 1..].join(" "))),
        None => (rest.join(" "), None),
    };
    let mut args = Args::new();
    args.insert("value".into(), value);
    if let Some(u) = until.filter(|u| !u.is_empty()) {
        args.insert("until".into(), u);
    }
    Some(Ok((spec, args)))
}

/// The command line of a change: `/setting usage_block 95% until 13:00`.
pub fn line(spec: &ActionSpec, args: &Args) -> String {
    let key = find(spec.name).map_or(spec.name, Setting::key);
    let value = args.get("value").map_or("", String::as_str);
    match args.get("until").or(args.get("duration")) {
        // A value such as "until friday" keeps its own word, so the line never says it twice.
        Some(u) if u.starts_with("until ") || u.starts_with("for ") => format!("/setting {key} {value} {u}"),
        Some(u) => format!("/setting {key} {value} until {u}"),
        None => format!("/setting {key} {value}"),
    }
}

// ---------- the machine's settings ----------

/// The settings of this machine: `settings.json`, the risk and disk configs, desk hours and the
/// caps. The temporary changes live in `<data>/temporary-settings.json`.
pub struct Real;

impl Real {
    fn temp_path() -> std::path::PathBuf {
        crate::data_dir().join("temporary-settings.json")
    }
}

/// The Settings view's change for a setting with this value, or None for the caps.
fn write_of(s: &Setting, v: &Value) -> Option<crate::settings_view::Write> {
    use crate::settings_view::Write as W;
    Some(match (s.key(), *v) {
        ("command_check", Value::Switch(on)) => W::CommandCheck(on),
        ("osv", Value::Switch(on)) => W::Osv(on),
        ("disk_guard", Value::Switch(on)) => W::DiskGuard(on),
        ("resources_guard", Value::Switch(on)) => W::ResourcesGuard(on),
        ("handoff_warning", Value::Pct(p)) => W::Warn(p),
        ("context_block", Value::Pct(p)) => W::Block(p),
        ("handoff_pick", Value::Switch(on)) => W::HandoffPick(on),
        ("handoff_close", Value::Switch(on)) => W::HandoffClose(on),
        ("usage_warning", Value::Pct(p)) => W::UsageWarn(p),
        ("usage_block", Value::Pct(p)) => W::UsageBlock(p),
        ("handoff_reserve", Value::Points(p)) => W::UsageReserve(p),
        ("usage_resume", Value::Switch(on)) => W::UsageResume(on),
        ("skill_check", Value::Switch(on)) => W::SkillCheck(on),
        ("auto_clean", Value::Switch(on)) => W::AutoClean(on),
        ("auto_clean_b", Value::Switch(on)) => W::AutoCleanB(on),
        ("auto_clean_from", Value::Level(l)) => W::AutoCleanFrom(l),
        ("focus_auto", Value::Switch(on)) => W::FocusAuto(on),
        ("auto_switch", Value::Switch(on)) => W::AutoSwitch(on),
        ("desk", Value::Desk(step)) => W::DeskHours(step),
        _ => return None,
    })
}

impl Backend for Real {
    fn get(&self, s: &Setting) -> anyhow::Result<Value> {
        let caps = crate::jazari::limits::caps();
        let v = crate::settings_view::Snapshot::load();
        Ok(match s.key() {
            "command_check" => Value::Switch(v.command_check),
            "osv" => Value::Switch(v.osv),
            "disk_guard" => Value::Switch(v.disk_guard),
            "resources_guard" => Value::Switch(v.resources_guard),
            "handoff_warning" => Value::Pct(v.warn),
            "context_block" => Value::Pct(v.block),
            "handoff_pick" => Value::Switch(v.handoff_pick),
            "handoff_close" => Value::Switch(v.handoff_close),
            "usage_warning" => Value::Pct(v.usage_warn),
            "usage_block" => Value::Pct(v.usage_block),
            "handoff_reserve" => Value::Points(v.usage_reserve),
            "usage_resume" => Value::Switch(v.usage_resume),
            "skill_check" => Value::Switch(v.skill_check),
            "auto_clean" => Value::Switch(v.auto_clean),
            "auto_clean_b" => Value::Switch(v.auto_clean_b),
            "auto_clean_from" => Value::Level(v.auto_clean_from),
            "focus_auto" => Value::Switch(v.focus_auto),
            "auto_switch" => Value::Switch(v.auto_switch),
            "desk" => Value::Desk(v.desk.step(crate::now())),
            "max_5h" => Value::Pct(caps.max_5h_pct),
            "max_7d" => Value::Pct(caps.max_7d_pct),
            "weekly_pace" => Value::Switch(!caps.pace_off),
            "max_tokens_5h" => Value::Tokens(caps.max_tokens_5h),
            "max_tokens_7d" => Value::Tokens(caps.max_tokens_7d),
            "chat_budget_5h" => Value::Tokens(crate::control::chat_settings().budget_5h),
            "chat_budget_7d" => Value::Tokens(crate::control::chat_settings().budget_7d),
            "chat_auto" => Value::Switch(crate::control::chat_settings().auto),
            other => anyhow::bail!("no setting {other}"),
        })
    }

    fn set(&self, s: &Setting, v: &Value) -> anyhow::Result<()> {
        if let Some(w) = write_of(s, v) {
            return crate::settings_view::apply(w);
        }
        let chat = crate::control::chat_settings();
        let chat = match (s.key(), *v) {
            ("chat_budget_5h", Value::Tokens(n)) => Some(crate::control::ChatSettings { budget_5h: n, ..chat }),
            ("chat_budget_7d", Value::Tokens(n)) => Some(crate::control::ChatSettings { budget_7d: n, ..chat }),
            ("chat_auto", Value::Switch(on)) => Some(crate::control::ChatSettings { auto: on, ..chat }),
            _ => None,
        };
        if let Some(chat) = chat {
            return crate::control::set_chat_settings(&chat);
        }
        if let ("weekly_pace", Value::Switch(on)) = (s.key(), *v) {
            return crate::jazari::limits::set_weekly_pace(on);
        }
        let mut caps = crate::jazari::limits::caps();
        match (s.key(), *v) {
            ("max_5h", Value::Pct(p)) => caps.max_5h_pct = p,
            ("max_7d", Value::Pct(p)) => caps.max_7d_pct = p,
            ("max_tokens_5h", Value::Tokens(n)) => caps.max_tokens_5h = n,
            ("max_tokens_7d", Value::Tokens(n)) => caps.max_tokens_7d = n,
            (key, _) => anyhow::bail!("{key} doesn't take {}", v.label()),
        }
        crate::jazari::limits::set_caps(&caps)
    }

    fn temporary(&self) -> Vec<Temp> {
        temporary_at(&Self::temp_path())
    }

    fn save_temporary(&self, all: &[Temp]) -> anyhow::Result<()> {
        let path = Self::temp_path();
        if all.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(all)?)?;
        Ok(())
    }

    fn plan_stop(&self, s: &Setting) -> Option<u64> {
        let profile = crate::jazari::limits::plan().profile();
        match s.key() {
            "max_5h" => Some(u64::from(crate::settings_view::plan_stop(profile.reserve_5h))),
            "max_7d" => Some(u64::from(crate::settings_view::plan_stop(profile.reserve_7d))),
            _ => None,
        }
    }

    fn window_reset(&self) -> Option<f64> {
        let store = crate::jazari::open().ok()?;
        let now = crate::now();
        crate::jazari::limits::reading_on(&store, "default").five_hour.map(|w| w.resets_at).filter(|r| *r > now)
    }
}

/// The temporary changes in a file; none when it is missing or broken.
pub fn temporary_at(path: &std::path::Path) -> Vec<Temp> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The machine's temporary changes, for the Settings view and `/limits`. None in tests, which
/// never read jazari's data folder.
pub fn temporary() -> Vec<Temp> {
    if cfg!(test) { Vec::new() } else { Real.temporary() }
}

/// Puts back the machine's settings whose temporary change has ended. The supervisor's tick and
/// the dashboard call it.
pub fn restore_machine(now: f64) -> Vec<String> {
    if cfg!(test) {
        return Vec::new();
    }
    restore_due(&Real, now)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Settings in memory.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub values: RefCell<HashMap<&'static str, Value>>,
        pub temps: RefCell<Vec<Temp>>,
        pub reset: Option<f64>,
        /// The plan's stop point for both percent caps.
        pub plan_stop: Option<u64>,
    }

    impl Fake {
        pub(crate) fn with(pairs: &[(&'static str, Value)]) -> Self {
            Fake { values: RefCell::new(pairs.iter().copied().collect()), ..Default::default() }
        }
    }

    impl Backend for Fake {
        fn get(&self, s: &Setting) -> anyhow::Result<Value> {
            self.values.borrow().get(s.action).copied().ok_or_else(|| anyhow::anyhow!("no value for {}", s.action))
        }
        fn set(&self, s: &Setting, v: &Value) -> anyhow::Result<()> {
            self.values.borrow_mut().insert(s.action, *v);
            Ok(())
        }
        fn temporary(&self) -> Vec<Temp> {
            self.temps.borrow().clone()
        }
        fn save_temporary(&self, all: &[Temp]) -> anyhow::Result<()> {
            *self.temps.borrow_mut() = all.to_vec();
            Ok(())
        }
        fn window_reset(&self) -> Option<f64> {
            self.reset
        }
        fn plan_stop(&self, s: &Setting) -> Option<u64> {
            self.plan_stop.filter(|_| matches!(s.key(), "max_5h" | "max_7d"))
        }
    }

    const NOW: f64 = 1_796_600_000.0;

    fn args(pairs: &[(&str, &str)]) -> Args {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn spec(name: &str) -> &'static ActionSpec {
        ACTIONS.iter().find(|a| a.name == name).unwrap()
    }

    #[test]
    fn every_setting_has_an_action_and_every_action_a_setting() {
        assert_eq!(SETTINGS.len(), ACTIONS.len());
        for (s, a) in SETTINGS.iter().zip(ACTIONS) {
            assert_eq!(s.action, a.name);
            assert_eq!((a.reach, a.run), (Reach::Computer, Run::Setting), "{}", a.name);
            assert!(find(s.key()).is_some());
        }
    }

    #[test]
    fn values_are_read_and_shown() {
        let block = find("usage_block").unwrap();
        assert_eq!(parse(block, "95%").unwrap(), Value::Pct(Some(95)));
        assert_eq!(parse(block, "off").unwrap(), Value::Pct(None));
        assert!(parse(block, "150").unwrap_err().contains("percent"));
        assert_eq!(parse(find("max_tokens_5h").unwrap(), "4M").unwrap().label(), "4M");
        assert_eq!(parse(find("desk").unwrap(), "today").unwrap(), Value::Desk(Step::Today));
        assert_eq!(parse(find("handoff_reserve").unwrap(), "3").unwrap().label(), "3 points");
        assert!(parse(find("disk_guard").unwrap(), "maybe").is_err());
    }

    #[test]
    fn a_looser_change_asks_for_touch_id_and_a_stricter_one_does_not() {
        let b = Fake::with(&[("setting.usage_block", Value::Pct(Some(98))), ("setting.disk_guard", Value::Switch(true)), ("setting.max_5h", Value::Pct(Some(70))), ("setting.desk", Value::Desk(Step::On))]);
        let asks = |name: &str, value: &str| needs_presence(spec(name), &args(&[("value", value)]), NOW, Some(&b));
        assert!(asks("setting.usage_block", "off") && asks("setting.usage_block", "99%"));
        assert!(!asks("setting.usage_block", "95%"), "an earlier block is stricter");
        assert!(asks("setting.disk_guard", "off") && !asks("setting.disk_guard", "on"));
        assert!(asks("setting.max_5h", "85%") && !asks("setting.max_5h", "60%"), "a higher cap is looser");
        assert!(asks("setting.desk", "today") && !asks("setting.desk", "on"));
    }

    #[test]
    fn turning_the_weekly_pace_off_asks_for_touch_id_and_turning_it_on_does_not() {
        let b = Fake::with(&[("setting.weekly_pace", Value::Switch(true))]);
        let asks = |pairs: &[(&str, &str)]| needs_presence(spec("setting.weekly_pace"), &args(pairs), NOW, Some(&b));
        assert!(asks(&[("value", "off")]), "off lets jazari use more of the week");
        assert!(asks(&[("value", "off"), ("until", "friday")]), "a temporary off is looser too");
        assert!(!asks(&[("value", "on")]));
        let off = Fake::with(&[("setting.weekly_pace", Value::Switch(false))]);
        assert!(!needs_presence(spec("setting.weekly_pace"), &args(&[("value", "on")]), NOW, Some(&off)));
        assert_eq!(what(spec("setting.weekly_pace"), &args(&[("value", "off"), ("until", "2h")]), NOW, Some(&b)), format!("change Weekly pace: on → off until {}", clock(NOW + 7200.0)));
    }

    #[test]
    fn a_temporary_weekly_pace_off_ends_and_the_pace_returns() {
        let b = Fake::with(&[("setting.weekly_pace", Value::Switch(true))]);
        apply(&b, spec("setting.weekly_pace"), &args(&[("value", "off"), ("until", "8h")]), NOW).unwrap();
        assert_eq!(b.values.borrow()["setting.weekly_pace"], Value::Switch(false));
        assert_eq!(shown("setting.weekly_pace", "off", &b.temporary()), format!("off until {}, then on", clock(NOW + 8.0 * 3600.0)));
        assert!(restore_due(&b, NOW + 3600.0).is_empty(), "not yet");
        assert_eq!(b.values.borrow()["setting.weekly_pace"], Value::Switch(false));
        let lines = restore_due(&b, NOW + 8.0 * 3600.0 + 1.0);
        assert_eq!(lines, ["Weekly pace is back to on."]);
        assert_eq!(b.values.borrow()["setting.weekly_pace"], Value::Switch(true));
        assert!(b.temporary().is_empty());
    }

    #[test]
    fn off_for_a_percent_cap_is_the_plan_reserve_so_it_is_looser_only_below_the_reserve() {
        let mut b = Fake::with(&[("setting.max_5h", Value::Pct(Some(90))), ("setting.max_7d", Value::Pct(Some(60)))]);
        b.plan_stop = Some(70);
        let asks = |name: &str, value: &str| needs_presence(spec(name), &args(&[("value", value)]), NOW, Some(&b));
        assert!(!asks("setting.max_5h", "off"), "a 90% cap above the 70% reserve: off is stricter");
        assert!(asks("setting.max_7d", "off"), "a 60% cap below the 70% reserve: off is looser");
        // The same rule as the Settings view uses.
        assert!(!cap_looser(Some(90), None, Some(70)) && cap_looser(Some(60), None, Some(70)));
        assert!(cap_looser(None, Some(85), Some(70)) && !cap_looser(None, Some(50), Some(70)));
        // A token cap has no reserve: off is the loosest, and the first cap is stricter.
        assert!(cap_looser(Some(2_000_000), None, None) && !cap_looser(None, Some(2_000_000), None));
    }

    #[test]
    fn during_a_looser_temporary_value_a_change_that_keeps_it_longer_asks_for_touch_id() {
        let b = Fake::with(&[("setting.max_7d", Value::Pct(Some(60)))]);
        apply(&b, spec("setting.max_7d"), &args(&[("value", "95"), ("until", "2h")]), NOW).unwrap();
        let asks = |pairs: &[(&str, &str)]| needs_presence(spec("setting.max_7d"), &args(pairs), NOW, Some(&b));
        assert!(asks(&[("value", "95%")]), "the same value with no end makes the temporary value permanent");
        assert!(asks(&[("value", "90%")]), "a stricter value with no end still stays above the 60% that comes back");
        assert!(asks(&[("value", "95%"), ("until", "5h")]), "the same value, ending later");
        assert!(asks(&[("value", "90%"), ("until", "3d")]), "a stricter value that still keeps 60% away for longer");
        assert!(!asks(&[("value", "95%"), ("until", "1h")]), "an earlier end is stricter");
        assert!(!asks(&[("value", "60%")]), "the value that comes back, for good");
        assert!(!asks(&[("value", "50%"), ("until", "3d")]), "stricter than both values");
    }

    #[test]
    fn a_temporary_change_of_more_than_7_days_asks_for_touch_id_and_shows_its_date() {
        let b = Fake::with(&[("setting.max_7d", Value::Pct(Some(60)))]);
        let asks = |pairs: &[(&str, &str)]| needs_presence(spec("setting.max_7d"), &args(pairs), NOW, Some(&b));
        assert!(asks(&[("value", "50%"), ("until", "400d")]), "even a stricter value");
        assert!(asks(&[("value", "50%"), ("until", "8d")]));
        assert!(!asks(&[("value", "50%"), ("until", "6d")]));
        let far = parse_until("for 400d", NOW, None).unwrap();
        let date = chrono::DateTime::from_timestamp(far as i64, 0).unwrap().with_timezone(&chrono::Local).format("%Y-%m-%d").to_string();
        assert!(clock_at(far, NOW).contains(&date), "a far end shows its date: {}", clock_at(far, NOW));
        assert!(!clock_at(NOW + 5.0 * 86_400.0, NOW).contains('-'), "a near end keeps the weekday only");
    }

    #[test]
    fn a_time_on_another_day_names_the_weekday() {
        let day = parse_until("until friday", NOW, None).unwrap();
        assert!(clock_at(day, NOW).ends_with(" 00:00") && clock_at(day, NOW).len() == "Fri 00:00".len(), "{}", clock_at(day, NOW));
        assert!(!clock_at(NOW, NOW).contains(' '), "a time today has no weekday");
    }

    #[test]
    fn an_end_time_can_be_a_clock_time_a_day_or_the_reset() {
        use chrono::{Datelike, TimeZone, Timelike};
        let local = |ts: f64| chrono::DateTime::from_timestamp(ts as i64, 0).unwrap().with_timezone(&chrono::Local);
        let now = local(NOW);
        let at = |text: &str| local(parse_until(text, NOW, Some(NOW + 900.0)).unwrap());
        // Clock times: later today, or tomorrow when it has passed.
        let t = at("until 6pm");
        assert_eq!((t.hour(), t.minute()), (18, 0));
        assert!(t.timestamp() as f64 > NOW && t.timestamp() as f64 <= NOW + 86_400.0);
        assert_eq!((at("until 6:30pm").hour(), at("until 6:30pm").minute()), (18, 30));
        assert_eq!((at("until 12am").hour(), at("until 12pm").hour(), at("until 6 am").hour()), (0, 12, 6));
        assert_eq!(at("until 13:00").hour(), 13);
        assert_eq!(parse_until("until reset", NOW, Some(NOW + 900.0)), Ok(NOW + 900.0));
        assert_eq!(parse_until("for 2h", NOW, None), Ok(NOW + 7200.0));
        // Days start at 00:00 local time.
        let tomorrow = at("until tomorrow");
        assert_eq!((tomorrow.hour(), tomorrow.minute()), (0, 0));
        assert_eq!(tomorrow.date_naive(), now.date_naive().succ_opt().unwrap());
        for (name, short, i) in [("friday", "fri", 4u32), ("monday", "mon", 0), ("sunday", "sun", 6)] {
            for word in [name, short] {
                let d = at(&format!("until {word}"));
                assert_eq!((d.weekday().num_days_from_monday(), d.hour(), d.minute()), (i, 0, 0), "{word}");
                let days = (d.date_naive() - now.date_naive()).num_days();
                assert!((1..=7).contains(&days), "the next one, even when today is that day: {word} {days}");
            }
        }
        assert!(chrono::Local.from_local_datetime(&at("until friday").naive_local()).earliest().is_some());
        assert!(parse_until("until someday", NOW, None).unwrap_err().contains("Friday"));
        assert!(parse_until("until 25:00", NOW, None).is_err() && parse_until("until 13pm", NOW, None).is_err());
    }

    #[test]
    fn a_typed_request_changes_the_weekly_cap_and_the_settings_row_shows_it() {
        use crate::request::tests::{Fake as Machine, req};
        use crate::request::{From, View, confirm, gate, handle};
        let mut f = Machine::new(&["shop"]);
        f.settings = Fake::with(&[("setting.max_7d", Value::Pct(Some(60)))]);
        f.settings.plan_stop = Some(75);
        let t = handle(&req("set the weekly cap to 90% until Friday", From::Dashboard, View::Settings), &f);
        let crate::request::Turn::Confirm { key, .. } = t else { panic!("a higher cap asks first: {t:?}") };
        let done = confirm(&key, gate::Proof::Presence(true), &f);
        assert!(matches!(done, crate::request::Turn::Done { .. }), "{done:?}");
        assert_eq!(f.settings.values.borrow()["setting.max_7d"], Value::Pct(Some(90)));
        let temps = f.settings.temps.borrow().clone();
        assert_eq!((temps[0].action.as_str(), temps[0].restore.as_str()), ("setting.max_7d", "60%"));
        assert_eq!(temps[0].until, parse_until("until friday", crate::request::Env::now(&f), None).unwrap(), "the day starts at 00:00 local time");
        let snap = crate::settings_view::Snapshot { caps: crate::jazari::limits::Caps { max_7d_pct: Some(90), ..Default::default() }, plan_stop_7d: 75, temporary: temps.clone(), ..Default::default() };
        assert_eq!(crate::settings_view::value(crate::settings_view::Id::Cap7d, &snap), format!("90% until {}, then 60%", clock(temps[0].until)));
    }

    #[test]
    fn a_typed_request_turns_the_weekly_pace_off_until_friday_and_the_row_shows_it() {
        use crate::request::tests::{Fake as Machine, req};
        use crate::request::{From, View, confirm, gate, handle};
        let mut f = Machine::new(&["shop"]);
        f.settings = Fake::with(&[("setting.weekly_pace", Value::Switch(true))]);
        let t = handle(&req("turn off the weekly pace until Friday", From::Dashboard, View::Settings), &f);
        let crate::request::Turn::Confirm { key, .. } = t else { panic!("turning it off asks first: {t:?}") };
        let done = confirm(&key, gate::Proof::Presence(true), &f);
        assert!(matches!(done, crate::request::Turn::Done { .. }), "{done:?}");
        assert_eq!(f.settings.values.borrow()["setting.weekly_pace"], Value::Switch(false));
        let temps = f.settings.temps.borrow().clone();
        assert_eq!((temps[0].action.as_str(), temps[0].restore.as_str()), ("setting.weekly_pace", "on"));
        let snap = crate::settings_view::Snapshot { caps: crate::jazari::limits::Caps { pace_off: true, ..Default::default() }, temporary: temps.clone(), ..Default::default() };
        assert_eq!(crate::settings_view::value(crate::settings_view::Id::WeeklyPace, &snap), format!("off until {}, then on", clock(temps[0].until)));
        let plain = crate::settings_view::Snapshot { caps: crate::jazari::limits::Caps { pace_off: true, ..Default::default() }, ..Default::default() };
        assert_eq!(crate::settings_view::value(crate::settings_view::Id::WeeklyPace, &plain), "off");
    }

    #[test]
    fn a_bigger_chat_budget_or_chat_auto_on_asks_for_touch_id() {
        let b = Fake::with(&[("setting.chat_budget_5h", Value::Tokens(Some(400_000))), ("setting.chat_budget_7d", Value::Tokens(Some(1_500_000))), ("setting.chat_auto", Value::Switch(false))]);
        let asks = |name: &str, value: &str| needs_presence(spec(name), &args(&[("value", value)]), NOW, Some(&b));
        assert!(asks("setting.chat_budget_5h", "1M") && asks("setting.chat_budget_5h", "off"));
        assert!(!asks("setting.chat_budget_5h", "200k"), "a smaller budget is stricter");
        assert!(asks("setting.chat_budget_7d", "2M") && !asks("setting.chat_budget_7d", "1M"));
        assert!(asks("setting.chat_auto", "on") && !asks("setting.chat_auto", "off"));
        let (spec, args) = parse_line("/setting chat_budget_5h 300k").unwrap().unwrap();
        assert_eq!(apply(&b, spec, &args, NOW).unwrap(), "Chat budget per 5 hours: 400k → 300k.");
    }

    #[test]
    fn a_temporary_change_says_until_when_and_is_put_back_on_time() {
        let b = Fake::with(&[("setting.max_5h", Value::Pct(Some(70)))]);
        let done = apply(&b, spec("setting.max_5h"), &args(&[("value", "85"), ("until", "2h")]), NOW).unwrap();
        assert_eq!(done, format!("5-hour cap: 70% → 85% until {}, then 70%.", clock(NOW + 7200.0)));
        assert_eq!(b.get(find("max_5h").unwrap()).unwrap(), Value::Pct(Some(85)));
        assert_eq!(shown("setting.max_5h", "85%", &b.temporary()), format!("85% until {}, then 70%", clock(NOW + 7200.0)));
        // A second temporary change keeps the first value to put back.
        apply(&b, spec("setting.max_5h"), &args(&[("value", "90"), ("until", "1h")]), NOW).unwrap();
        assert_eq!(b.temporary()[0].restore, "70%");
        assert!(restore_due(&b, NOW + 1800.0).is_empty(), "not yet");
        assert_eq!(restore_due(&b, NOW + 3600.0), ["5-hour cap is back to 70%."]);
        assert_eq!(b.get(find("max_5h").unwrap()).unwrap(), Value::Pct(Some(70)));
        assert!(b.temporary().is_empty());
        // A change for good ends a temporary one.
        apply(&b, spec("setting.max_5h"), &args(&[("value", "80"), ("until", "1h")]), NOW).unwrap();
        apply(&b, spec("setting.max_5h"), &args(&[("value", "75")]), NOW).unwrap();
        assert!(b.temporary().is_empty());
        assert!(restore_due(&b, NOW + 7200.0).is_empty());
    }

    #[test]
    fn until_reads_a_clock_time_a_span_or_the_reset() {
        assert_eq!(parse_until("2h", NOW, None).unwrap(), NOW + 7200.0);
        assert_eq!(parse_until("for 30m", NOW, None).unwrap(), NOW + 1800.0);
        let at = parse_until("13:00", NOW, None).unwrap();
        assert!(at > NOW && at <= NOW + 86_400.0 && { use chrono::Timelike; chrono::DateTime::from_timestamp(at as i64, 0).unwrap().with_timezone(&chrono::Local).hour() == 13 }, "the next 13:00");
        assert_eq!(parse_until("the window resets", NOW, Some(NOW + 600.0)).unwrap(), NOW + 600.0);
        assert!(parse_until("reset", NOW, None).unwrap_err().contains("doesn't know"));
        assert!(parse_until("soon", NOW, None).is_err());
    }

    #[test]
    fn the_setting_line_names_the_key_the_value_and_the_end() {
        let Some(Ok((spec, a))) = parse_line("/setting usage_block 95% until 13:00") else { panic!() };
        assert_eq!((spec.name, a.get("value").map(String::as_str), a.get("until").map(String::as_str)), ("setting.usage_block", Some("95%"), Some("13:00")));
        assert_eq!(line(spec, &a), "/setting usage_block 95% until 13:00");
        assert!(matches!(parse_line("/setting nothing 1"), Some(Err(_))));
        assert!(parse_line("/settings").is_none() && parse_line("/status").is_none());
    }
}
