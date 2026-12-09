//! When jazari may start work: the subscription's 5-hour and 7-day windows, as each worker run
//! reports them (`rate_limit_event` in `stream-json`), against the plan's profile.

use super::desk::Ceiling;
use super::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plan {
    Pro,
    Max5,
    Max20,
}

/// How hard jazari works on one plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub plan: Plan,
    /// Percent of each window left for the founder's own sessions.
    pub reserve_5h: f64,
    pub reserve_7d: f64,
    pub max_turns: u32,
    pub build_model: &'static str,
    pub lead_model: &'static str,
}

impl Plan {
    pub const ALL: [Plan; 3] = [Plan::Pro, Plan::Max5, Plan::Max20];

    pub fn key(self) -> &'static str {
        match self {
            Plan::Pro => "pro",
            Plan::Max5 => "max5",
            Plan::Max20 => "max20",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Plan::Pro => "Pro ($20)",
            Plan::Max5 => "Max 5x ($100)",
            Plan::Max20 => "Max 20x ($200)",
        }
    }

    pub fn parse(s: &str) -> Option<Plan> {
        Plan::ALL.into_iter().find(|p| p.key() == s.trim().to_ascii_lowercase())
    }

    pub fn profile(self) -> Profile {
        // Every plan keeps 30% of the 5-hour and 25% of the 7-day window for the founder's own
        // sessions. A founder's own week often reaches 60% to 75% of the 7-day window, so a
        // smaller share would let jazari's work stop the founder's work. Bigger plans get more
        // turns per task and the lead model, not a smaller share.
        let p = |reserve_5h, reserve_7d, max_turns, lead_model| Profile {
            plan: self,
            reserve_5h,
            reserve_7d,
            max_turns,
            build_model: "claude-sonnet-5-5",
            lead_model,
        };
        match self {
            Plan::Pro => p(30.0, 25.0, 15, "claude-sonnet-5-5"),
            Plan::Max5 => p(30.0, 25.0, 30, "claude-opus-5-5"),
            Plan::Max20 => p(30.0, 25.0, 50, "claude-opus-5-5"),
        }
    }
}

/// The most turns that a retry after the turn limit can get, on any plan.
pub const MAX_RETRY_TURNS: u32 = 75;

/// The turns of the one retry that a task gets after a run that reached its turn limit: half as
/// many again as `max_turns`, up to [`MAX_RETRY_TURNS`], and never fewer than `max_turns`.
pub fn retry_turns(max_turns: u32) -> u32 {
    max_turns.saturating_add(max_turns / 2).min(MAX_RETRY_TURNS).max(max_turns)
}

/// The plan from `settings.json` (`jazari.plan`); Pro, the most careful, until one is set.
pub fn plan() -> Plan {
    crate::settings::get("jazari").and_then(|j| j["plan"].as_str().and_then(Plan::parse)).unwrap_or(Plan::Pro)
}

pub fn set_plan(plan: Plan) -> anyhow::Result<()> {
    let mut j = jazari_settings();
    j["plan"] = Value::from(plan.key());
    crate::settings::set("jazari", j)
}

pub(super) fn jazari_settings() -> Value {
    crate::settings::get("jazari").filter(Value::is_object).unwrap_or_else(|| serde_json::json!({}))
}

/// The founder's limits on jazari's use of the subscription. Each one is off until it is set.
///
/// The window percentages that runs report count the whole account: the founder's own sessions
/// and jazari's runs together. So a percent cap limits the total use. A percent cap replaces the
/// plan's reserve for its window. For example, a 5-hour cap of 40 stops work when the account
/// has used 40% of the 5-hour window. A token cap limits only jazari's own use: it adds up the
/// input and output tokens of jazari's task runs and of its own model calls on the host (sorting
/// messages, discussions, the judges' checks, learning, lessons, the retro) in the current window.
/// A run that crashed or timed out counts the usage seen before it stopped, or its estimate when
/// none was seen. The token caps are jazari's budget: before a task starts, the scheduler ([`super::schedule`]) compares the
/// task's estimated cost with the tokens left. A running task is never stopped, so a task that
/// costs more than its estimate can still go past a cap; the overshoot is recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Caps {
    pub max_5h_pct: Option<u32>,
    pub max_7d_pct: Option<u32>,
    pub max_tokens_5h: Option<u64>,
    pub max_tokens_7d: Option<u64>,
    /// The founder turned the weekly pace off (`jazari.weekly_pace` is false): only the hard
    /// limits stop work. It is not a cap: [`set_caps`] leaves it as it is, and
    /// [`set_weekly_pace`] changes it.
    pub pace_off: bool,
}

/// The `jazari` setting that turns the weekly pace on or off. A missing key means on.
pub const PACE_KEY: &str = "weekly_pace";

const CAP_KEYS: [&str; 4] = ["max_5h_pct", "max_7d_pct", "max_tokens_5h", "max_tokens_7d"];

impl Caps {
    pub fn from_settings(j: &Value) -> Caps {
        let pct = |k: &str| j[k].as_u64().filter(|n| (1..=100).contains(n)).map(|n| n as u32);
        let tokens = |k: &str| j[k].as_u64().filter(|n| *n > 0);
        Caps { max_5h_pct: pct("max_5h_pct"), max_7d_pct: pct("max_7d_pct"), max_tokens_5h: tokens("max_tokens_5h"), max_tokens_7d: tokens("max_tokens_7d"), pace_off: j[PACE_KEY].as_bool() == Some(false) }
    }

    fn write(&self, j: &mut Value) {
        let values = [self.max_5h_pct.map(u64::from), self.max_7d_pct.map(u64::from), self.max_tokens_5h, self.max_tokens_7d];
        let Some(map) = j.as_object_mut() else { return };
        for (key, v) in CAP_KEYS.iter().zip(values) {
            match v {
                Some(n) => map.insert((*key).into(), Value::from(n)),
                None => map.remove(*key),
            };
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Caps::default()
    }

    /// The caps on one line, or "no caps".
    pub fn describe(&self) -> String {
        let mut out = Vec::new();
        if let Some(n) = self.max_5h_pct {
            out.push(format!("5-hour window at most {n}%"));
        }
        if let Some(n) = self.max_7d_pct {
            out.push(format!("7-day window at most {n}%"));
        }
        if let Some(n) = self.max_tokens_5h {
            out.push(format!("jazari at most {} tokens per 5 hours", crate::model::fmt_count(n)));
        }
        if let Some(n) = self.max_tokens_7d {
            out.push(format!("jazari at most {} tokens per 7 days", crate::model::fmt_count(n)));
        }
        if self.pace_off {
            out.push("weekly pace off".into());
        }
        if out.is_empty() { "no caps".into() } else { out.join(", ") }
    }
}

/// Reads a percent cap: a whole number from 1 to 100.
pub fn parse_pct(s: &str) -> anyhow::Result<u32> {
    let n: u32 = s.trim().trim_end_matches('%').parse().map_err(|_| anyhow::anyhow!("expected a percent from 1 to 100, got {s}"))?;
    anyhow::ensure!((1..=100).contains(&n), "expected a percent from 1 to 100, got {s}");
    Ok(n)
}

/// Reads a token count such as `500000`, `500k` or `2M`.
pub fn parse_tokens(s: &str) -> anyhow::Result<u64> {
    let t = s.trim().to_ascii_lowercase();
    let (digits, unit) = match t.chars().last() {
        Some('k') => (&t[..t.len() - 1], 1e3),
        Some('m') => (&t[..t.len() - 1], 1e6),
        Some('b') => (&t[..t.len() - 1], 1e9),
        _ => (t.as_str(), 1.0),
    };
    let n = digits.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).map(|n| (n * unit).round() as u64);
    n.filter(|n| *n > 0).ok_or_else(|| anyhow::anyhow!("expected a token count such as 500000, 500k or 2M, got {s}"))
}

/// The caps from `settings.json` (`jazari.max_5h_pct` and the others). A value that is not valid
/// counts as not set.
#[cfg(not(test))]
pub fn caps() -> Caps {
    Caps::from_settings(&jazari_settings())
}

/// No caps in tests, so that a test never reads the real settings file.
#[cfg(test)]
pub fn caps() -> Caps {
    Caps::default()
}

pub fn set_caps(caps: &Caps) -> anyhow::Result<()> {
    let mut j = jazari_settings();
    caps.write(&mut j);
    crate::settings::set("jazari", j)
}

/// Turns the weekly pace on or off. It is stored in the `jazari` settings, so
/// [`budget_fingerprint`] changes with it and the supervisor decides again at once.
pub fn set_weekly_pace(on: bool) -> anyhow::Result<()> {
    let mut j = jazari_settings();
    if let Some(map) = j.as_object_mut() {
        if on {
            map.remove(PACE_KEY);
        } else {
            map.insert(PACE_KEY.into(), Value::Bool(false));
        }
    }
    crate::settings::set("jazari", j)
}

/// What the supervisor's budget decision reads from outside its own runs: the `jazari` settings
/// (the plan, the caps, the saved tokens and whether to switch between them, the desk hours and
/// the desk override) and each product's mode. The supervisor takes it before it decides and compares it while it sleeps, so a change
/// from the CLI, the dashboard or Telegram makes it decide again at once. The `supervisor:wake`
/// key is part of it, so a wake from the chat does the same.
pub fn budget_fingerprint(store: &Store) -> String {
    let modes: Vec<(String, String)> = store.products().unwrap_or_default().into_iter().map(|p| (p.name, p.mode)).collect();
    let wake = store.get(WAKE_KEY).ok().flatten().unwrap_or_default();
    format!("{}|{wake}", fingerprint(&jazari_settings(), &modes))
}

/// The store key that holds the time of the last wake of the supervisor.
pub const WAKE_KEY: &str = "supervisor:wake";

fn fingerprint(settings: &Value, modes: &[(String, String)]) -> String {
    format!("{settings}|{modes:?}")
}

const FIVE_HOURS: f64 = 5.0 * 3600.0;
const SEVEN_DAYS: f64 = 7.0 * 86_400.0;

/// The tokens that jazari's own runs used in the current 5-hour and 7-day windows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spent {
    pub tokens_5h: u64,
    pub tokens_7d: u64,
}

/// When the current window started. A window whose reset time has passed started again at that
/// reset. Without a reading, the window is the last `span` seconds.
fn window_start(w: Option<Window>, span: f64, now: f64) -> f64 {
    match w {
        Some(w) if w.resets_at > now => w.resets_at - span,
        Some(w) => w.resets_at.max(now - span),
        None => now - span,
    }
}

/// The Claude token that work runs on when only one is set up. Runs recorded without a token
/// count as this one.
pub const DEFAULT_TOKEN: &str = "default";

/// [`spent_on`] the default token.
#[cfg(test)]
pub fn spent(store: &Store, l: &Limits, now: f64) -> anyhow::Result<Spent> {
    spent_on(store, l, DEFAULT_TOKEN, now)
}

/// Adds up the input and output tokens that jazari used on one Claude token in each window: its
/// task runs and its own model calls on the host ([`Store::tokens_since_on`]). Cached reads are
/// not counted.
pub fn spent_on(store: &Store, l: &Limits, token: &str, now: f64) -> anyhow::Result<Spent> {
    // A window that was reset early on claude.ai counts jazari's tokens from that reset.
    let start = |w: Option<Window>, span: f64, kind: crate::usage_guard::Kind| {
        let start = window_start(w, span, now);
        match w.and_then(|w| reset_mark(store, token, kind, w.resets_at)) {
            Some(reset) => start.max(reset),
            None => start,
        }
    };
    Ok(Spent {
        tokens_5h: store.tokens_since_on(start(l.five_hour, FIVE_HOURS, crate::usage_guard::Kind::FiveHour), token)?,
        tokens_7d: store.tokens_since_on(start(l.seven_day, SEVEN_DAYS, crate::usage_guard::Kind::SevenDay), token)?,
    })
}

/// A value kept per Claude token: `<name>:<token>`. The default token also reads the key from
/// before there were tokens (`<name>`) while its own key is missing.
fn get_for(store: &Store, name: &str, token: &str) -> Option<String> {
    let own = store.get(&format!("{name}:{token}")).ok().flatten();
    if own.is_some() || token != DEFAULT_TOKEN {
        return own;
    }
    store.get(name).ok().flatten()
}

/// Writes a value kept per Claude token. For the default token the old key is written too, for
/// the readers that know only it.
fn put_for(store: &Store, name: &str, token: &str, value: &str) -> anyhow::Result<()> {
    store.put(&format!("{name}:{token}"), value)?;
    if token == DEFAULT_TOKEN {
        store.put(name, value)?;
    }
    Ok(())
}

/// The usage reading on `token`: the last one that a run on it reported, brought up to date by
/// the live figures of the founder's sessions ([`with_live`]). Only a run updates the saved
/// reading, and no run starts while a window is over its cap, so without the live figures a reset
/// on claude.ai would not reach the scheduler until the old reset time.
pub fn reading_on(store: &Store, token: &str) -> Limits {
    let saved = saved_reading(store, token);
    if cfg!(test) {
        // Tests never read the machine's status line reports.
        return saved;
    }
    with_live(store, token, saved, &crate::usage_guard::windows_now(), crate::now())
}

fn saved_reading(store: &Store, token: &str) -> Limits {
    get_for(store, "limits", token).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Two reset times this close name the same window of the same account. Another account's window
/// resets at another time, so its figures never mix in.
const SAME_RESET_SECS: f64 = 60.0;

/// `saved` with the live figures of each window that has the same reset time: the live figure is
/// newer, because the status line reports after every reply of the founder's sessions. A live
/// figure [`crate::usage_guard::RESET_DROP_PTS`] lower than the saved one means that the usage was
/// reset on claude.ai: the window is allowed again, and jazari's own token budget for it counts
/// from the reset ([`reset_mark`]).
pub fn with_live(store: &Store, token: &str, saved: Limits, live: &[crate::usage_guard::Window], now: f64) -> Limits {
    let update = |w: Option<Window>, kind: crate::usage_guard::Kind| -> Option<Window> {
        let mut w = w?;
        let Some(l) = live.iter().find(|l| l.kind == kind && l.resets_at.is_some_and(|r| (r - w.resets_at).abs() < SAME_RESET_SECS)) else {
            return Some(w);
        };
        if l.used_pct <= w.used_pct - crate::usage_guard::RESET_DROP_PTS {
            w.allowed = true;
            let key = format!("limits_reset:{}:{token}", kind.key());
            if reset_mark(store, token, kind, w.resets_at).is_none() {
                let _ = store.put(&key, &serde_json::json!({ "resets_at": w.resets_at, "at": l.at.min(now) }).to_string());
            }
        }
        w.used_pct = l.used_pct;
        Some(w)
    };
    Limits { five_hour: update(saved.five_hour, crate::usage_guard::Kind::FiveHour), seven_day: update(saved.seven_day, crate::usage_guard::Kind::SevenDay) }
}

/// When the usage of the window that resets at `resets_at` was reset early on claude.ai, as
/// [`with_live`] saw it. None when it was not.
fn reset_mark(store: &Store, token: &str, kind: crate::usage_guard::Kind, resets_at: f64) -> Option<f64> {
    let v: serde_json::Value = serde_json::from_str(&store.get(&format!("limits_reset:{}:{token}", kind.key())).ok()??).ok()?;
    (v["resets_at"].as_f64()? - resets_at).abs().lt(&SAME_RESET_SECS).then(|| v["at"].as_f64()).flatten()
}

pub fn save_reading(store: &Store, token: &str, l: &Limits) -> anyhow::Result<()> {
    put_for(store, "limits", token, &serde_json::to_string(l)?)
}

/// Until when work on `token` waits after a refusal that gave no reset time.
pub fn backoff_until(store: &Store, token: &str) -> Option<f64> {
    get_for(store, "backoff_until", token).and_then(|t| t.parse().ok())
}

pub fn set_backoff(store: &Store, token: &str, until: f64) -> anyhow::Result<()> {
    put_for(store, "backoff_until", token, &until.to_string())
}

/// One window of jazari's own token budget: the founder's token cap, the tokens jazari's runs
/// used in the window, and when the window resets (None: no current reading, so the window is
/// the last 5 hours or 7 days, and tokens leave it bit by bit).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub cap: u64,
    pub used: u64,
    pub resets: Option<f64>,
}

impl Room {
    pub fn left(&self) -> u64 {
        self.cap.saturating_sub(self.used)
    }

    /// The share of the cap that is left, in percent.
    pub fn left_pct(&self) -> f64 {
        if self.cap == 0 { 0.0 } else { self.left() as f64 * 100.0 / self.cap as f64 }
    }
}

/// jazari's token budget in each window. A window without a token cap has no budget: it limits
/// nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Budget {
    pub five_hour: Option<Room>,
    pub seven_day: Option<Room>,
}

impl Budget {
    /// The capped windows, with their names.
    pub fn rooms(&self) -> impl Iterator<Item = (&'static str, Room)> {
        [("5-hour", self.five_hour), ("7-day", self.seven_day)].into_iter().filter_map(|(n, r)| r.map(|r| (n, r)))
    }
}

/// The budget from the caps, what jazari's runs used, and the last reading's reset times.
pub fn budget_of(l: &Limits, caps: &Caps, spent: &Spent, now: f64) -> Budget {
    let resets = |w: Option<Window>| w.filter(|w| w.resets_at > now).map(|w| w.resets_at);
    Budget {
        five_hour: caps.max_tokens_5h.map(|cap| Room { cap, used: spent.tokens_5h, resets: resets(l.five_hour) }),
        seven_day: caps.max_tokens_7d.map(|cap| Room { cap, used: spent.tokens_7d, resets: resets(l.seven_day) }),
    }
}

/// The budget on a Claude token now. Without token caps there is none; when jazari's tokens
/// can't be read, the budget is left out, as [`check_token`] leaves out the token caps.
pub fn budget(store: &Store, caps: &Caps, token: &str, now: f64) -> Budget {
    if caps.max_tokens_5h.is_none() && caps.max_tokens_7d.is_none() {
        return Budget::default();
    }
    let l = reading_on(store, token);
    spent_on(store, &l, token, now).map(|s| budget_of(&l, caps, &s, now)).unwrap_or_default()
}

/// The last usage reading that a run on the default token reported.
pub fn reading(store: &Store) -> Limits {
    reading_on(store, DEFAULT_TOKEN)
}

/// Whether jazari may start work now: the last reading, the plan, the founder's caps and the
/// tokens that jazari's runs used. The supervisor passes [`caps`] on each tick, so a change to
/// the caps takes effect without a restart. When jazari's tokens can't be read, the token caps
/// are left out of this decision.
#[cfg(test)]
pub fn check(store: &Store, p: &Profile, caps: &Caps, now: f64) -> Decision {
    check_token(store, &reading(store), p, caps, DEFAULT_TOKEN, true, None, now)
}

/// [`check`] on one Claude token: its own reading and the tokens of its own runs. `pace`: whether
/// the weekly pace may slow work on this token. It may only when the work can't move to another
/// token, so the pace never makes the work change tokens (see [`super::schedule::Tokens::pace`]).
/// `desk`: what desk hours allow on the founder's own account ([`super::desk::ceiling`]). It
/// replaces the plan's reserve. The weekly pace is left out then, because the share that is kept
/// for the office days left spreads the week already.
/// `l`: the token's reading, from [`reading_on`] or [`super::desk::freshest`].
#[allow(clippy::too_many_arguments)]
pub fn check_token(store: &Store, l: &Limits, p: &Profile, caps: &Caps, token: &str, pace: bool, desk: Option<&Ceiling>, now: f64) -> Decision {
    let l = *l;
    let hard = if caps.max_tokens_5h.is_none() && caps.max_tokens_7d.is_none() {
        decide_hard(&l, p, caps, &Spent::default(), desk, now)
    } else {
        match spent_on(store, &l, token, now) {
            Ok(spent) => decide_hard(&l, p, caps, &spent, desk, now),
            Err(e) => {
                eprintln!("jazari: can't read jazari's own tokens, so the token caps are skipped this time: {e:#}");
                decide_hard(&l, p, &Caps { max_tokens_5h: None, max_tokens_7d: None, ..*caps }, &Spent::default(), desk, now)
            }
        }
    };
    match hard {
        Decision::Go if pace && desk.is_none() => pace_stop(&l, p, caps, now).unwrap_or(Decision::Go),
        d => d,
    }
}

/// The points of the 5-hour window left before work stops on a token (at the cap, where the
/// plan's reserve starts, or at desk hours' stop `desk_stop`), and when the window resets. None
/// without a current reading. `l`: the token's reading.
pub fn room_5h(l: &Limits, p: &Profile, caps: &Caps, desk_stop: Option<f64>, now: f64) -> Option<(f64, f64)> {
    let w = l.five_hour.filter(|w| w.resets_at > now)?;
    let stop = match desk_stop {
        Some(stop) => caps.max_5h_pct.map_or(stop, |c| f64::from(c).min(stop)),
        None => caps.max_5h_pct.map_or(100.0 - p.reserve_5h, f64::from),
    };
    Some((stop - w.used_pct, w.resets_at))
}

/// Whether the key of a stop (the key of a [`Decision::Sleep`], with the token's id in front when
/// the tokens have names) belongs to jazari's own token cap. Only a change of that cap, or the
/// window's reset, ends such a stop: the account's usage has no part in it.
pub fn is_token_cap_key(key: &str) -> bool {
    key.starts_with("tokens-") || key.contains(":tokens-")
}

/// The share of the way to a window's stop at which usage starts to rise toward it, in percent.
pub const RISING_PCT: f64 = 80.0;

/// A window whose usage is on its way to the stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Rising {
    /// `5-hour` or `7-day`.
    pub name: &'static str,
    pub used: f64,
    /// The percent at which work stops.
    pub stop: f64,
    pub resets_at: f64,
}

/// The windows of a token that crossed [`RISING_PCT`] of the way to their stop but did not reach
/// it yet, for the same stops that [`check_token`] uses. A window at its stop is a pause, which
/// has its own note. A window without a current reading is left out.
pub fn rising(l: &Limits, p: &Profile, caps: &Caps, desk: Option<&Ceiling>, now: f64) -> Vec<Rising> {
    let stop = |cap: Option<u32>, reserve: f64, desk_stop: Option<f64>| match desk_stop {
        Some(d) => cap.map_or(d, |c| f64::from(c).min(d)),
        None => cap.map_or(100.0 - reserve, f64::from),
    };
    [
        ("5-hour", l.five_hour, stop(caps.max_5h_pct, p.reserve_5h, desk.map(|d| d.stop_5h))),
        ("7-day", l.seven_day, stop(caps.max_7d_pct, p.reserve_7d, desk.map(|d| d.stop_7d))),
    ]
    .into_iter()
    .filter_map(|(name, w, stop)| {
        let w = w.filter(|w| w.resets_at > now)?;
        (w.used_pct >= stop * RISING_PCT / 100.0 && w.used_pct < stop).then_some(Rising { name, used: w.used_pct, stop, resets_at: w.resets_at })
    })
    .collect()
}

/// One model's share of the 5-hour window. A reading holds only the 5-hour and the 7-day window
/// of the account, so a model's share is what one run of that model takes from the 5-hour
/// window ([`super::model_choice::room`]), next to the points that are left before work stops.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelShare {
    /// `Fable`, `Opus`, `Sonnet` or `Haiku`.
    pub model: &'static str,
    /// The points of the window that one run takes.
    pub run_pct: f64,
    /// The points left before work stops; None without a current reading.
    pub left_pct: Option<f64>,
    /// When the 5-hour window resets; None without a current reading.
    pub resets_at: Option<f64>,
}

impl ModelShare {
    /// Whether a run fits in the points that are left; None without a reading.
    pub fn fits(&self) -> Option<bool> {
        self.left_pct.map(|left| left >= self.run_pct)
    }

    /// `Fable 6% (waits for the reset in 2h 9m, 5% left)`.
    pub fn describe(&self, now: f64) -> String {
        let run = format!("{} {:.0}%", self.model, self.run_pct);
        match (self.fits(), self.left_pct, self.resets_at) {
            (Some(true), ..) => format!("{run} (fits)"),
            (Some(false), Some(left), Some(at)) => format!("{run} (waits for the reset in {}, {:.0}% left)", super::model_choice::wait_text(at - now), left.max(0.0)),
            _ => run,
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({ "model": self.model, "run_pct": self.run_pct, "left_pct": self.left_pct, "fits": self.fits(), "resets_at": self.resets_at })
    }
}

/// The share of the 5-hour window of each model that the token can use. `room`: the points left
/// and the reset time from [`room_5h`].
pub fn model_shares(store: &Store, plan: Plan, token: &str, room: Option<(f64, f64)>, now: f64) -> Vec<ModelShare> {
    super::model_choice::allowed(store, plan, token, now)
        .into_iter()
        .map(|m| ModelShare { model: super::model_choice::short(m), run_pct: super::model_choice::room(store, m), left_pct: room.map(|r| r.0), resets_at: room.map(|r| r.1) })
        .collect()
}

/// One usage window as a run last reported it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub used_pct: f64,
    pub resets_at: f64,
    pub allowed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

impl Limits {
    /// Reads a `rate_limit_event` line; None for any other line.
    pub fn from_event(v: &Value) -> Option<Limits> {
        if v["type"] != "rate_limit_event" {
            return None;
        }
        let info = &v["rate_limit_info"];
        // `allowed_warning` is a warning near the limit: the run went on.
        let allowed = |s: &str| s.starts_with("allowed");
        let window = |key: &str| {
            let w = &info["unifiedWindows"][key];
            let mut out = Window {
                used_pct: w["utilization"].as_f64()? * 100.0,
                resets_at: w["resetsAt"].as_f64()?,
                allowed: w["status"].as_str().is_none_or(allowed),
            };
            // A refusal names the window it is about at the top level.
            if info["rateLimitType"] == key && info["status"].as_str().is_some_and(|s| !allowed(s)) {
                out.allowed = false;
            }
            Some(out)
        };
        Some(Limits { five_hour: window("five_hour"), seven_day: window("seven_day") })
    }

    /// Whether a window refused the run.
    pub fn refused(&self) -> bool {
        [self.five_hour, self.seven_day].iter().flatten().any(|w| !w.allowed)
    }

    /// The reading with its fullest window that has not reset marked as refused, for a run that
    /// the limit stopped without a refusal in its events. Then the next run waits for that
    /// window's reset. None when no window is left to mark.
    pub fn with_fullest_refused(&self, now: f64) -> Option<Limits> {
        let mut out = *self;
        let fullest = [&mut out.five_hour, &mut out.seven_day]
            .into_iter()
            .filter_map(|w| w.as_mut().filter(|w| w.resets_at > now))
            .max_by(|a, b| a.used_pct.total_cmp(&b.used_pct))?;
        fullest.allowed = false;
        Some(out)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Go,
    /// `key` names the sleep, so it is announced once however often it is decided again.
    Sleep { until: f64, reason: String, key: String },
}

/// The week a 7-day window covers, in hours.
const WEEK_HOURS: f64 = 168.0;
/// How far ahead of an even weekly pace jazari may run, in percentage points.
const PACE_SLACK: f64 = 10.0;
/// How long to wait when ahead of the weekly pace.
const PACE_WAIT: f64 = 1800.0;

/// A few minutes after a reset, so not every client retries at the same second.
fn after(reset: f64) -> f64 {
    reset + 60.0 + (reset as u64 % 180) as f64
}

/// The decision without founder caps: only the plan's reserve and the weekly pace.
#[cfg(test)]
fn decide(l: &Limits, p: &Profile, now: f64) -> Decision {
    decide_capped(l, p, &Caps::default(), &Spent::default(), now)
}

/// The 7-day use that the weekly pace allows now, or None without a current reading. The pace
/// spreads the week evenly: by the time a share of the week has passed, about that share of the
/// allowance may be used. None while the founder has turned the weekly pace off.
pub fn pace(l: &Limits, p: &Profile, caps: &Caps, now: f64) -> Option<f64> {
    if caps.pace_off {
        return None;
    }
    let w = l.seven_day.filter(|w| w.resets_at > now)?;
    let allowance_7d = caps.max_7d_pct.map_or(100.0 - p.reserve_7d, f64::from);
    let left = ((w.resets_at - now) / 3600.0).clamp(0.0, WEEK_HOURS);
    Some(allowance_7d * (1.0 - left / WEEK_HOURS) + PACE_SLACK)
}

/// [`decide_hard`], then the weekly pace.
#[cfg(test)]
fn decide_capped(l: &Limits, p: &Profile, caps: &Caps, spent: &Spent, now: f64) -> Decision {
    match decide_hard(l, p, caps, spent, None, now) {
        Decision::Go => pace_stop(l, p, caps, now).unwrap_or(Decision::Go),
        d => d,
    }
}

/// The hard limits of one token: Claude refused a window, a window reached the point where work
/// stops (the plan's reserve, [`super::accounts::FULL_PCT`] on an account that only jazari uses,
/// or the founder's percent cap, or desk hours' stop), or jazari's own tokens reached a token cap.
/// Only these make the work change tokens. With desk hours, a percent cap still counts when it is
/// lower than desk hours' stop.
fn decide_hard(l: &Limits, p: &Profile, caps: &Caps, spent: &Spent, desk: Option<&Ceiling>, now: f64) -> Decision {
    let windows = [
        ("5-hour", l.five_hour, FIVE_HOURS, p.reserve_5h, caps.max_5h_pct, caps.max_tokens_5h, spent.tokens_5h, desk.map(|d| (d.stop_5h, d.why_5h.as_str(), Some(d.recheck)))),
        ("7-day", l.seven_day, SEVEN_DAYS, p.reserve_7d, caps.max_7d_pct, caps.max_tokens_7d, spent.tokens_7d, desk.map(|d| (d.stop_7d, d.why_7d.as_str(), Some(d.recheck)))),
    ];
    // A window whose reset time has passed starts again from zero.
    for (name, w, _, reserve, cap, _, _, desk) in windows {
        let Some(w) = w.filter(|w| w.resets_at > now) else { continue };
        let key = format!("{name}:{:.0}", w.resets_at);
        if !w.allowed {
            return Decision::Sleep { until: after(w.resets_at), reason: format!("the {name} limit is used up"), key };
        }
        let cap = cap.filter(|cap| desk.is_none_or(|(stop, ..)| f64::from(*cap) <= stop));
        // A cap stop has its own key, so a cap set after the reserve's notice is announced too.
        let (reason, key, until) = match (cap, desk) {
            (Some(cap), _) if w.used_pct >= cap as f64 => (format!("{name} usage is {:.0}%, and your {name} cap is {cap}%", w.used_pct), format!("cap-{key}"), after(w.resets_at)),
            // Desk hours' stops change when desk hours start or end, and the 7-day share gets
            // smaller after each office day. So the stop is decided again then.
            (None, Some((stop, why, recheck))) if w.used_pct >= stop => {
                let until = recheck.map_or(after(w.resets_at), |r| r.min(after(w.resets_at)));
                (format!("{name} usage is {:.0}%{why}", w.used_pct), format!("desk-{key}:{stop:.0}"), until)
            }
            (None, None) if w.used_pct >= 100.0 - reserve => (format!("{name} usage is {:.0}%, and {reserve:.0}% is kept for you", w.used_pct), key, after(w.resets_at)),
            _ => continue,
        };
        return Decision::Sleep { until, reason, key };
    }
    for (name, w, span, _, _, max, used, _) in windows {
        let Some(max) = max.filter(|max| used >= *max) else { continue };
        let w = w.filter(|w| w.resets_at > now);
        return Decision::Sleep {
            // Without a reading the reset time is unknown, so check again later.
            until: w.map_or(now + PACE_WAIT, |w| after(w.resets_at)),
            reason: format!(
                "jazari used {} tokens in this {name} window, and your cap is {}",
                crate::model::fmt_count(used),
                crate::model::fmt_count(max)
            ),
            // Without a reading, one notice per window-long stretch of time.
            key: format!("tokens-{name}:{:.0}", w.map_or((now / span).floor() * span, |w| w.resets_at)),
        };
    }
    Decision::Go
}

/// A short wait when the 7-day use is ahead of the weekly pace. It slows work on a token; it is
/// not a limit, so it never moves work to another token.
fn pace_stop(l: &Limits, p: &Profile, caps: &Caps, now: f64) -> Option<Decision> {
    let (w, pace) = (l.seven_day?, pace(l, p, caps, now)?);
    (w.used_pct > pace).then(|| Decision::Sleep {
        until: now + PACE_WAIT,
        reason: format!("ahead of the weekly pace (7-day usage {:.0}%, pace {:.0}%)", w.used_pct, pace.min(100.0)),
        // One notice per week: the pace check repeats every few minutes.
        key: format!("pace:{:.0}", w.resets_at),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(five: f64, seven: f64, status: &str, kind: &str) -> Value {
        json!({"type": "rate_limit_event", "rate_limit_info": {
            "status": status, "rateLimitType": kind,
            "unifiedWindows": {
                "five_hour": {"utilization": five, "resetsAt": 10_000.0, "status": "allowed"},
                "seven_day": {"utilization": seven, "resetsAt": 500_000.0, "status": "allowed"}}}})
    }

    #[test]
    fn events_give_both_windows_and_mark_the_refused_one() {
        let l = Limits::from_event(&event(0.08, 0.45, "allowed", "five_hour")).unwrap();
        assert_eq!(l.five_hour, Some(Window { used_pct: 8.0, resets_at: 10_000.0, allowed: true }));
        assert_eq!(l.seven_day.unwrap().used_pct, 45.0);
        assert!(!l.refused());
        let l = Limits::from_event(&event(1.0, 0.45, "rejected", "five_hour")).unwrap();
        assert!(l.refused() && !l.five_hour.unwrap().allowed && l.seven_day.unwrap().allowed);
        // A warning near the limit is not a refusal: the run goes on.
        let mut warned = event(0.92, 0.45, "allowed_warning", "five_hour");
        warned["rate_limit_info"]["unifiedWindows"]["five_hour"]["status"] = json!("allowed_warning");
        assert!(!Limits::from_event(&warned).unwrap().refused());
        // A run that the limit stopped without a refusal marks its fullest window.
        let marked = Limits::from_event(&warned).unwrap().with_fullest_refused(0.0).unwrap();
        assert!(!marked.five_hour.unwrap().allowed && marked.seven_day.unwrap().allowed);
        assert_eq!(Limits::from_event(&warned).unwrap().with_fullest_refused(1e12), None, "every window has reset");
        assert_eq!(Limits::from_event(&json!({"type": "result"})), None);
    }

    #[test]
    fn plans_parse_and_every_plan_keeps_the_same_share_back() {
        assert_eq!(Plan::parse(" MAX20 "), Some(Plan::Max20));
        assert_eq!(Plan::parse("auto"), None);
        for plan in Plan::ALL {
            let p = plan.profile();
            assert_eq!((p.reserve_5h, p.reserve_7d), (30.0, 25.0), "{plan:?}");
        }
        assert!(Plan::Pro.profile().max_turns < Plan::Max20.profile().max_turns);
        let retry: Vec<u32> = Plan::ALL.iter().map(|p| retry_turns(p.profile().max_turns)).collect();
        assert_eq!(retry, [22, 45, 75], "half as many again, up to the hard maximum");
        assert_eq!((retry_turns(100), retry_turns(0)), (100, 0), "never fewer than the plan's own turns");
    }

    fn limits(five: f64, seven: f64, seven_resets: f64) -> Limits {
        Limits {
            five_hour: Some(Window { used_pct: five, resets_at: 10_000.0, allowed: true }),
            seven_day: Some(Window { used_pct: seven, resets_at: seven_resets, allowed: true }),
        }
    }

    #[test]
    fn work_sleeps_until_a_reset_when_the_reserve_is_reached() {
        let p = Plan::Max5.profile();
        let late_week = 5_000.0 + 3600.0;
        assert_eq!(decide(&limits(50.0, 40.0, late_week), &p, 5_000.0), Decision::Go);
        let Decision::Sleep { until, reason, .. } = decide(&limits(86.0, 40.0, late_week), &p, 5_000.0) else { panic!() };
        assert!(until > 10_000.0 && until < 10_300.0 && reason.contains("5-hour"), "{reason}");
        // After the reset time the old reading no longer counts.
        assert_eq!(decide(&limits(99.0, 40.0, late_week), &p, 10_001.0), Decision::Go);
        let mut refused = limits(10.0, 10.0, late_week);
        refused.seven_day.as_mut().unwrap().allowed = false;
        assert!(matches!(decide(&refused, &p, 5_000.0), Decision::Sleep { reason, .. } if reason.contains("7-day limit is used up")));
        assert_eq!(decide(&Limits::default(), &p, 5_000.0), Decision::Go);
    }

    #[test]
    fn the_week_is_spent_evenly() {
        let p = Plan::Pro.profile();
        let now = 1_000_000.0;
        // A day into the week: about 11% of the 75% allowance, plus slack.
        let day_in = now + 6.0 * 86_400.0;
        assert_eq!(decide(&limits(0.0, 15.0, day_in), &p, now), Decision::Go);
        let Decision::Sleep { until, reason, key } = decide(&limits(0.0, 30.0, day_in), &p, now) else { panic!() };
        assert_eq!(until, now + PACE_WAIT);
        assert!(reason.contains("weekly pace"), "{reason}");
        let Decision::Sleep { key: later, .. } = decide(&limits(0.0, 30.0, day_in), &p, now + 300.0) else { panic!() };
        assert_eq!(key, later, "the same pace sleep keeps its key, so it is announced once");
        // On the last day the whole allowance is open.
        assert_eq!(decide(&limits(0.0, 70.0, now + 3600.0), &p, now), Decision::Go);
    }

    #[test]
    fn the_weekly_pace_is_left_out_when_it_must_not_stop_a_token() {
        let store = Store::memory();
        let p = Plan::Pro.profile();
        let now = 1_000_000.0;
        save_reading(&store, "work", &limits(0.0, 30.0, now + 6.0 * 86_400.0)).unwrap();
        assert!(matches!(check_token(&store, &reading_on(&store, "work"), &p, &Caps::default(), "work", true, None, now), Decision::Sleep { reason, .. } if reason.contains("weekly pace")));
        assert_eq!(check_token(&store, &reading_on(&store, "work"), &p, &Caps::default(), "work", false, None, now), Decision::Go);
        // A hard limit stops the token either way.
        save_reading(&store, "work", &limits(0.0, 80.0, now + 6.0 * 86_400.0)).unwrap();
        assert!(matches!(check_token(&store, &reading_on(&store, "work"), &p, &Caps::default(), "work", false, None, now), Decision::Sleep { reason, .. } if reason.contains("7-day usage is 80%")));
    }

    #[test]
    fn usage_rises_toward_the_stop_only_between_80_percent_of_it_and_the_stop() {
        let p = Plan::Max5.profile();
        let now = 5_000.0;
        let late_week = now + 3600.0;
        // Work stops at 70% in the 5-hour window and at 75% in the 7-day window.
        assert!(rising(&limits(50.0, 40.0, late_week), &p, &Caps::default(), None, now).is_empty());
        let r = rising(&limits(56.0, 61.0, late_week), &p, &Caps::default(), None, now);
        assert_eq!(r.iter().map(|r| (r.name, r.stop)).collect::<Vec<_>>(), [("5-hour", 70.0), ("7-day", 75.0)]);
        assert!(rising(&limits(70.0, 90.0, late_week), &p, &Caps::default(), None, now).is_empty(), "at the stop it is a pause");
        assert!(rising(&limits(60.0, 61.0, late_week), &p, &Caps::default(), None, 10_001.0).iter().all(|r| r.name != "5-hour"), "a window that reset counts for nothing");
        // The founder's cap moves the stop.
        let caps = Caps { max_5h_pct: Some(40), ..Caps::default() };
        assert_eq!(rising(&limits(33.0, 0.0, late_week), &p, &caps, None, now).len(), 1);
    }

    #[test]
    fn only_a_token_cap_stop_is_named_as_one() {
        assert!(is_token_cap_key("tokens-5-hour:10000") && is_token_cap_key("work:tokens-7-day:10000"));
        assert!(!is_token_cap_key("5-hour:10000") && !is_token_cap_key("cap-5-hour:10000") && !is_token_cap_key("pace:1"));
    }

    #[test]
    fn a_models_share_of_the_5_hour_window_shows_its_run_cost_and_reset() {
        let store = Store::memory();
        let (now, p) = (1_000.0, Plan::Max5.profile());
        // 66% used, and work stops at 70%: 4 points are left, and the window resets in 2h 9m.
        let l = Limits { five_hour: Some(Window { used_pct: 66.0, resets_at: now + 7_740.0, allowed: true }), seven_day: None };
        let room = room_5h(&l, &p, &Caps::default(), None, now);
        let shares = model_shares(&store, Plan::Max5, "default", room, now);
        let line: Vec<String> = shares.iter().map(|s| s.describe(now)).collect();
        assert_eq!(line, ["Haiku 1% (fits)", "Sonnet 3% (fits)", "Opus 6% (waits for the reset in 2h 9m, 4% left)", "Fable 6% (waits for the reset in 2h 9m, 4% left)"]);
        let fable = shares.iter().find(|s| s.model == "Fable").unwrap();
        assert_eq!(fable.to_json(), json!({ "model": "Fable", "run_pct": 6.0, "left_pct": 4.0, "fits": false, "resets_at": now + 7_740.0 }));
        // Pro has no Opus and no Fable; without a reading there is nothing to wait for.
        let none: Vec<String> = model_shares(&store, Plan::Pro, "default", None, now).iter().map(|s| s.describe(now)).collect();
        assert_eq!(none, ["Haiku 1%", "Sonnet 3%"]);
    }

    #[test]
    fn the_budget_fingerprint_changes_with_a_cap_the_plan_or_a_mode_and_with_nothing_else() {
        let store = Store::memory();
        let modes = |s: &Store| s.products().unwrap().into_iter().map(|p| (p.name, p.mode)).collect::<Vec<_>>();
        let mut j = json!({"plan": "max5", "max_tokens_5h": 2_000_000});
        let before = fingerprint(&j, &modes(&store));
        assert_eq!(before, fingerprint(&j.clone(), &modes(&store)), "the same inputs give the same print");
        let mut caps = Caps::from_settings(&j);
        caps.max_tokens_5h = Some(4_000_000);
        caps.write(&mut j);
        let raised = fingerprint(&j, &modes(&store));
        assert_ne!(before, raised, "a raised cap");
        j["plan"] = json!("max20");
        let plan = fingerprint(&j, &modes(&store));
        assert_ne!(raised, plan, "a new plan");
        store.add_product("shop", "/tmp/shop", 1.0).unwrap();
        let added = fingerprint(&j, &modes(&store));
        store.set_mode("shop", "autonomous").unwrap();
        assert_ne!(added, fingerprint(&j, &modes(&store)), "a new mode");
    }

    #[test]
    fn the_budget_fingerprint_changes_with_the_desk_hours_and_the_desk_override() {
        use super::super::desk::{Desk, Override};
        let mut j = json!({"plan": "max5"});
        let mut desk = Desk::default();
        desk.write_to(&mut j);
        let off = fingerprint(&j, &[]);
        desk.on = true;
        desk.write_to(&mut j);
        let on = fingerprint(&j, &[]);
        assert_ne!(off, on, "desk hours turned on");
        desk.end += 60;
        desk.write_to(&mut j);
        let longer = fingerprint(&j, &[]);
        assert_ne!(on, longer, "other desk hours");
        desk.over = Override::Until(1_800_000_000.0);
        desk.write_to(&mut j);
        let until = fingerprint(&j, &[]);
        assert_ne!(longer, until, "an override until a time");
        desk.over = Override::Always;
        desk.write_to(&mut j);
        assert_ne!(until, fingerprint(&j, &[]), "an override with no end");
        desk.over = Override::Off;
        desk.write_to(&mut j);
        assert_eq!(longer, fingerprint(&j, &[]), "the override ended: the same print as before it");
    }

    #[test]
    fn caps_parse_and_round_trip_through_settings() {
        assert_eq!(parse_pct("40").unwrap(), 40);
        assert_eq!(parse_pct(" 100% ").unwrap(), 100);
        assert!(parse_pct("0").is_err() && parse_pct("101").is_err() && parse_pct("x").is_err());
        assert_eq!(parse_tokens("500k").unwrap(), 500_000);
        assert_eq!(parse_tokens("2.5M").unwrap(), 2_500_000);
        assert_eq!(parse_tokens("1200").unwrap(), 1200);
        assert!(parse_tokens("0").is_err() && parse_tokens("-3k").is_err() && parse_tokens("lots").is_err());

        let caps = Caps { max_5h_pct: Some(40), max_7d_pct: None, max_tokens_5h: None, max_tokens_7d: Some(9_000_000), pace_off: false };
        let mut j = json!({"plan": "max5", "max_7d_pct": 30});
        caps.write(&mut j);
        assert_eq!(j, json!({"plan": "max5", "max_5h_pct": 40, "max_tokens_7d": 9_000_000}), "a cap that is not set is removed");
        assert_eq!(Caps::from_settings(&j), caps);
        // A value out of range counts as not set.
        assert_eq!(Caps::from_settings(&json!({"max_5h_pct": 0, "max_7d_pct": 250, "max_tokens_5h": "lots"})), Caps::default());
        assert_eq!(Caps::default().describe(), "no caps");
        assert_eq!(caps.describe(), "5-hour window at most 40%, jazari at most 9M tokens per 7 days");
    }

    #[test]
    fn a_percent_cap_replaces_the_reserve_for_its_window() {
        let p = Plan::Max20.profile();
        let now = 5_000.0;
        let late_week = now + 3600.0;
        let none = Spent::default();
        let caps = Caps { max_5h_pct: Some(40), ..Default::default() };
        // The reserve alone allows 41%, and the cap stops it.
        assert_eq!(decide(&limits(41.0, 10.0, late_week), &p, now), Decision::Go);
        let Decision::Sleep { until, reason, .. } = decide_capped(&limits(41.0, 10.0, late_week), &p, &caps, &none, now) else { panic!() };
        assert!(until > 10_000.0 && reason.contains("your 5-hour cap is 40%"), "{reason}");
        // A cap above the reserve's limit lets work go further.
        let high = Caps { max_5h_pct: Some(95), ..Default::default() };
        assert_eq!(decide_capped(&limits(92.0, 10.0, late_week), &p, &high, &none, now), Decision::Go);
        // After the reset the cap counts from zero again.
        assert_eq!(decide_capped(&limits(41.0, 10.0, late_week), &p, &caps, &none, 10_001.0), Decision::Go);
    }

    #[test]
    fn the_weekly_pace_spreads_the_7_day_cap() {
        let p = Plan::Max20.profile();
        let now = 1_000_000.0;
        let day_in = now + 6.0 * 86_400.0;
        let caps = Caps { max_7d_pct: Some(30), ..Default::default() };
        // A day into the week: about 4% of the 30% cap, plus slack.
        assert_eq!(decide(&limits(0.0, 15.0, day_in), &p, now), Decision::Go);
        let Decision::Sleep { reason, .. } = decide_capped(&limits(0.0, 15.0, day_in), &p, &caps, &Spent::default(), now) else { panic!() };
        assert!(reason.contains("weekly pace"), "{reason}");
    }

    #[test]
    fn with_the_weekly_pace_off_only_the_hard_limits_stop_work() {
        let p = Plan::Max20.profile();
        let now = 1_000_000.0;
        let day_in = now + 6.0 * 86_400.0;
        let none = Spent::default();
        let caps = Caps { max_7d_pct: Some(95), ..Default::default() };
        let off = Caps { pace_off: true, ..caps };
        // A day into the week the pace allows about 23%: 65% is ahead of it, and below the cap.
        let l = limits(0.0, 65.0, day_in);
        assert!(matches!(decide_capped(&l, &p, &caps, &none, now), Decision::Sleep { reason, .. } if reason.contains("weekly pace")));
        assert_eq!(pace(&l, &p, &off, now), None);
        assert_eq!(decide_capped(&l, &p, &off, &none, now), Decision::Go);
        assert_eq!(check_token(&Store::memory(), &l, &p, &off, DEFAULT_TOKEN, true, None, now), Decision::Go);
        // The 7-day cap still stops work.
        let Decision::Sleep { reason, .. } = decide_capped(&limits(0.0, 95.0, day_in), &p, &off, &none, now) else { panic!() };
        assert!(reason.contains("your 7-day cap is 95%"), "{reason}");
        // So does the plan's reserve, with no cap: 25% is kept in the 7-day window.
        let reserve = Caps { pace_off: true, ..Default::default() };
        let Decision::Sleep { reason, .. } = decide_capped(&limits(0.0, 76.0, day_in), &p, &reserve, &none, now) else { panic!() };
        assert!(reason.contains("is kept for you"), "{reason}");
        assert_eq!(decide_capped(&limits(0.0, 74.0, day_in), &p, &reserve, &none, now), Decision::Go);
        // A refusal by Claude and a token cap still stop it.
        let refused = Limits { five_hour: None, seven_day: Some(Window { used_pct: 10.0, resets_at: day_in, allowed: false }) };
        assert!(matches!(decide_capped(&refused, &p, &off, &none, now), Decision::Sleep { .. }));
        let tokens = Caps { max_tokens_7d: Some(1_000), pace_off: true, ..Default::default() };
        assert!(matches!(decide_capped(&limits(0.0, 10.0, day_in), &p, &tokens, &Spent { tokens_5h: 0, tokens_7d: 2_000 }, now), Decision::Sleep { .. }));
    }

    #[test]
    fn the_weekly_pace_setting_is_read_written_and_described() {
        let off = json!({"weekly_pace": false});
        assert!(Caps::from_settings(&off).pace_off);
        assert!(!Caps::from_settings(&json!({"weekly_pace": true})).pace_off);
        assert!(!Caps::from_settings(&json!({})).pace_off, "a missing key means on");
        assert_eq!(Caps::from_settings(&off).describe(), "weekly pace off");
        // The caps' own write leaves the pace as it is.
        let mut j = off.clone();
        Caps::default().write(&mut j);
        assert_eq!(j, off);
    }

    #[test]
    fn the_budget_fingerprint_changes_with_the_weekly_pace() {
        let modes: Vec<(String, String)> = Vec::new();
        let mut j = json!({"plan": "max5"});
        let on = fingerprint(&j, &modes);
        j[PACE_KEY] = json!(false);
        let off = fingerprint(&j, &modes);
        assert_ne!(on, off, "turning the pace off wakes the supervisor");
        j.as_object_mut().unwrap().remove(PACE_KEY);
        assert_eq!(on, fingerprint(&j, &modes), "turning it on again restores the print");
    }

    #[test]
    fn a_token_cap_counts_only_jazaris_runs() {
        let p = Plan::Max5.profile();
        let now = 5_000.0;
        let caps = Caps { max_tokens_5h: Some(1_000_000), ..Default::default() };
        let l = limits(10.0, 10.0, now + 3600.0);
        assert_eq!(decide_capped(&l, &p, &caps, &Spent { tokens_5h: 999_999, tokens_7d: 0 }, now), Decision::Go);
        let Decision::Sleep { until, reason, key } = decide_capped(&l, &p, &caps, &Spent { tokens_5h: 1_200_000, tokens_7d: 0 }, now) else { panic!() };
        assert!(until > 10_000.0 && until < 10_300.0, "sleeps until the 5-hour reset");
        assert_eq!(reason, "jazari used 1.2M tokens in this 5-hour window, and your cap is 1M");
        assert_eq!(key, "tokens-5-hour:10000");
        // Without a reading the reset time is unknown, so jazari checks again later.
        let over = Spent { tokens_5h: 2_000_000, tokens_7d: 0 };
        let Decision::Sleep { until, key, .. } = decide_capped(&Limits::default(), &p, &caps, &over, now) else { panic!() };
        assert_eq!(until, now + PACE_WAIT);
        // Its key stays the same through one 5-hour stretch and changes in the next, so each
        // window's stop is announced once.
        let key_of = |l: &Limits, t: f64| match decide_capped(l, &p, &caps, &over, t) {
            Decision::Sleep { key, .. } => key,
            Decision::Go => panic!(),
        };
        assert_eq!(key_of(&Limits::default(), now + 600.0), key);
        assert_ne!(key_of(&Limits::default(), now + FIVE_HOURS), key);
        // A reading whose reset has passed counts as no reading.
        let old = Limits { five_hour: Some(Window { used_pct: 10.0, resets_at: 1_000.0, allowed: true }), seven_day: None };
        assert_eq!(key_of(&old, now), key);
    }

    #[test]
    fn a_cap_stop_has_its_own_key_so_a_new_cap_is_announced() {
        let p = Plan::Max5.profile();
        let now = 5_000.0;
        let l = limits(90.0, 10.0, now + 3600.0);
        let Decision::Sleep { key: reserve, .. } = decide(&l, &p, now) else { panic!() };
        let caps = Caps { max_5h_pct: Some(40), ..Default::default() };
        let Decision::Sleep { key: cap, .. } = decide_capped(&l, &p, &caps, &Spent::default(), now) else { panic!() };
        assert_eq!(reserve, "5-hour:10000");
        assert_eq!(cap, "cap-5-hour:10000");
    }

    fn live(kind: crate::usage_guard::Kind, used: f64, resets: f64, at: f64) -> crate::usage_guard::Window {
        crate::usage_guard::Window { kind, used_pct: used, resets_at: Some(resets), at, rate: None }
    }

    #[test]
    fn a_reset_on_claude_ai_reaches_the_scheduler_through_the_live_figures() {
        use crate::usage_guard::Kind::{FiveHour, SevenDay};
        use super::super::store::{NewTask, Run};
        let store = Store::memory();
        let now = 1_000_000.0;
        let friday = now + 3.0 * 86_400.0;
        // The last run saw 95% of the 7-day window, and it refused nothing yet.
        let saved = Limits {
            five_hour: Some(Window { used_pct: 60.0, resets_at: now + 3600.0, allowed: true }),
            seven_day: Some(Window { used_pct: 95.0, resets_at: friday, allowed: false }),
        };
        // The founder's sessions now show 24% and 4%: the usage was reset early, with the same reset times.
        let l = with_live(&store, "default", saved, &[live(FiveHour, 24.0, now + 3600.0 + 5.0, now - 30.0), live(SevenDay, 4.0, friday, now - 30.0)], now);
        assert_eq!(l.seven_day.unwrap().used_pct, 4.0, "the live figure counts");
        assert!(l.seven_day.unwrap().allowed, "a reset clears the refusal of the old window");
        assert_eq!(l.five_hour.unwrap().used_pct, 24.0);
        // jazari's own tokens count from the reset: the runs before it leave the 7-day budget.
        store.add_product("shop", "/repos/shop", 0.0).unwrap();
        let id = store.add_task(&NewTask { product: "shop", role: "engineer", title: "t", brief: "", ..Default::default() }, 0.0).unwrap();
        store.add_run(&Run { task: id, started: now - 3700.0, ended: now - 3600.0, outcome: "done".into(), input: 5000, output: 0, ..Default::default() }).unwrap();
        store.add_run(&Run { task: id, started: now - 20.0, ended: now - 10.0, outcome: "done".into(), input: 300, output: 0, ..Default::default() }).unwrap();
        assert_eq!(spent(&store, &l, now).unwrap().tokens_7d, 300, "only the run after the reset");
        // A figure of another window, or of another account (another reset time), changes nothing.
        let other = with_live(&store, "work", saved, &[live(SevenDay, 4.0, friday + 7200.0, now)], now);
        assert_eq!(other, saved);
        // A live figure close to the saved one is no reset: it only brings the newer figure.
        let close = with_live(&store, "close", saved, &[live(SevenDay, 96.0, friday, now)], now);
        assert_eq!((close.seven_day.unwrap().used_pct, close.seven_day.unwrap().allowed), (96.0, false));
        assert_eq!(reset_mark(&store, "close", SevenDay, friday), None);
    }

    #[test]
    fn spent_adds_the_runs_that_ended_in_each_window() {
        use super::super::store::{NewTask, Run};
        let store = Store::memory();
        store.add_product("shop", "/repos/shop", 0.0).unwrap();
        let id = store.add_task(&NewTask { product: "shop", role: "engineer", title: "t", brief: "", ..Default::default() }, 0.0).unwrap();
        let now = 1_000_000.0;
        let run = |ended: f64, input: i64, output: i64| {
            store.add_run(&Run { task: id, started: ended - 60.0, ended, outcome: "done".into(), input, output, cache_read: 50_000, ..Default::default() }).unwrap();
        };
        run(now - 600.0, 1000, 200); // in both windows
        run(now - 10.0 * 3600.0, 3000, 400); // in the 7-day window only
        run(now - 8.0 * 86_400.0, 9000, 900); // older than both
        let l = Limits {
            five_hour: Some(Window { used_pct: 20.0, resets_at: now + 3600.0, allowed: true }),
            seven_day: Some(Window { used_pct: 20.0, resets_at: now + 86_400.0, allowed: true }),
        };
        assert_eq!(spent(&store, &l, now).unwrap(), Spent { tokens_5h: 1200, tokens_7d: 4600 });
        // A 5-hour window that reset 5 minutes ago starts again at that reset.
        let reset = Limits { five_hour: Some(Window { used_pct: 90.0, resets_at: now - 300.0, allowed: true }), ..l };
        assert_eq!(spent(&store, &reset, now).unwrap().tokens_5h, 0);

        store.put("limits", &serde_json::to_string(&l).unwrap()).unwrap();
        let caps = Caps { max_tokens_7d: Some(4000), ..Default::default() };
        let Decision::Sleep { reason, .. } = check(&store, &Plan::Max5.profile(), &caps, now) else { panic!() };
        assert!(reason.contains("7-day window"), "{reason}");
        assert_eq!(check(&store, &Plan::Max5.profile(), &Caps::default(), now), Decision::Go);

        // When the runs can't be read, the token caps are skipped and the percent caps still count.
        store.execute_for_tests("DROP TABLE runs");
        assert!(spent(&store, &l, now).is_err());
        assert_eq!(check(&store, &Plan::Max5.profile(), &caps, now), Decision::Go);
        let both = Caps { max_7d_pct: Some(15), ..caps };
        let Decision::Sleep { reason, .. } = check(&store, &Plan::Max5.profile(), &both, now) else { panic!() };
        assert!(reason.contains("your 7-day cap is 15%"), "{reason}");
    }
}
