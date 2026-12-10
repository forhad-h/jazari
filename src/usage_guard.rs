//! The usage limit guard, and `jazari watch usage-guard`. Claude's 5-hour and 7-day usage limits
//! belong to the account, not to one session, so the guard hook reads the newest limits that any
//! session's status line reported.
//!
//! Near the limit, the guard tells each session once that it can keep working. Only a session
//! whose own context is nearly full ([`handoff_left`] tokens left or less) is asked to write a
//! handoff, and only when heavy work is left. At the block level the guard refuses heavy work
//! (builds, test runs, installs, containers, new subagents, web research, background jobs), and
//! small steps go on. When only the handoff reserve is left, it refuses every tool call except
//! reading, searching and the handoff, so that a session that needs a handoff can still write it.
//!
//! A session that stops because of the limit is logged as stopped ([`STOP_EVENT`], with its
//! [`Cause`]). After that window has reset and the usage is low again, the background watcher wakes
//! the session if it still waits at its prompt, and the session goes on in place (see
//! [`resume_note`]). A session that only got the note and then finished its work is not logged, so
//! it is not woken. A reset that the user starts on claude.ai counts as soon as a newer reading
//! shows the drop.

use crate::model::{RateWindow, StatusSnapshot};
use crate::report::Format;
use clap::Args;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct UsageGuardArgs {
    /// Tell each session once that the usage limit is near when a usage window reaches this
    /// percent. A percent, or `off`.
    #[arg(long)]
    warn: Option<String>,
    /// Refuse heavy work (builds, test runs, installs, containers, new subagents, web research)
    /// when a usage window reaches this percent. A percent, or `off`.
    #[arg(long)]
    block: Option<String>,
    /// Points of the usage window kept for the handoff. Past the block, when the rest of the window
    /// is this many points plus what the account uses in a few minutes at the current rate, every
    /// tool call except reading, searching and the handoff is refused.
    #[arg(long, value_name = "POINTS")]
    reserve: Option<u32>,
    /// Near the usage limit, ask a session for a handoff only when its context has this many
    /// tokens left or fewer, and heavy work is left.
    #[arg(long, value_name = "TOKENS")]
    handoff_left: Option<u64>,
    /// Wake a session that stopped at the usage limit once the window has reset and the usage is
    /// low again: `on` or `off`.
    #[arg(long, value_parser = ["on", "off"])]
    resume: Option<String>,
    /// Cancel what jazari would do after the reset for this session (an id or its start): the
    /// session then waits at its prompt.
    #[arg(long, value_name = "SESSION")]
    cancel: Option<String>,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

/// Whether `jazari watch usage-guard` with these arguments only shows the setting: no argument, or
/// only `--format` and its value. Every other argument changes something.
pub fn reads_only(args: &[&str]) -> bool {
    let mut after_format = false;
    args.iter().all(|a| {
        let ok = after_format || *a == "--format" || a.starts_with("--format=");
        after_format = *a == "--format";
        ok
    })
}

pub fn run(a: UsageGuardArgs) -> anyhow::Result<()> {
    if let Some(session) = a.cancel {
        println!("{}", crate::after_reset::cancel(&session)?);
        return Ok(());
    }
    if a.warn.is_some() || a.block.is_some() || a.reserve.is_some() || a.handoff_left.is_some() || a.resume.is_some() {
        if let Some(warn) = a.warn {
            let pct = parse_pct(&warn)?;
            crate::settings::set_usage_warning(pct)?;
            println!("{}", warning_label(pct));
        }
        if let Some(block) = a.block {
            let pct = parse_pct(&block)?;
            crate::settings::set_usage_block(pct)?;
            println!("{}", block_label(pct));
        }
        if let Some(points) = a.reserve {
            anyhow::ensure!(points <= 50, "expected a reserve from 0 to 50 points, got {points}");
            crate::settings::set_usage_reserve(points)?;
            println!("{}", reserve_label(points));
        }
        if let Some(tokens) = a.handoff_left {
            anyhow::ensure!(tokens <= 2_000_000, "expected at most 2000000 tokens, got {tokens}");
            crate::settings::set(HANDOFF_LEFT_KEY, json!(tokens))?;
            println!("{}", handoff_left_label(tokens));
        }
        if let Some(resume) = a.resume {
            let on = resume == "on";
            let act = crate::act::Action::new(crate::act::Kind::Setting, "usage_resume").detail(resume.as_str());
            crate::act::run(&act, || crate::settings::set_usage_resume(on))?;
            println!("{}", resume_label(on));
        }
        return Ok(());
    }
    let now = crate::now();
    let windows = trusted(&readings(&crate::statusline::status_dir(), now, &crate::account::Filter::now()), now);
    let (warn, block, resume) = (crate::settings::usage_warning(), crate::settings::usage_block(), crate::settings::usage_resume());
    let reserve = crate::settings::usage_reserve();
    let stage = block.and_then(|b| stage(&windows, b, reserve));
    match a.format {
        Format::Json => {
            let list: Vec<Value> = windows
                .iter()
                .map(|w| {
                    json!({ "window": w.kind.key(), "used_pct": w.used_pct, "resets_at": w.resets_at, "reported_at": w.at, "pct_per_min": w.rate })
                })
                .collect();
            let stage = match stage {
                Some(Stage::Final(_)) => "handoff_only",
                Some(Stage::Hold(_)) => "no_heavy_work",
                None => "open",
            };
            let out = json!({ "windows": list, "warn_pct": warn, "block_pct": block, "reserve_points": reserve, "handoff_left_tokens": handoff_left(), "stage": stage, "resume": resume });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        _ => {
            if windows.is_empty() {
                println!("Usage limits: no recent reading (the status line reports them on claude.ai Pro and Max plans).");
            }
            for w in &windows {
                let age = ((now - w.at).max(0.0) / 60.0).round();
                let rate = w.rate.map(|r| format!(", filling {r:.1} points a minute")).unwrap_or_default();
                println!("{}: {:.0}% used{}, reported {age:.0} min ago{rate}", w.kind.label(), w.used_pct, resets(w));
            }
            match stage {
                Some(Stage::Final(w)) => println!("Now: only reading, searching and the handoff run ({} is in the handoff reserve).", w.kind.label()),
                Some(Stage::Hold(w)) => println!("Now: heavy work is refused ({} is past the block); small steps go on.", w.kind.label()),
                None => {}
            }
            println!("{}", warning_label(warn));
            println!("{}", block_label(block));
            println!("{}", reserve_label(reserve));
            println!("{}", handoff_left_label(handoff_left()));
            println!("{}", resume_label(resume));
        }
    }
    Ok(())
}

fn parse_pct(text: &str) -> anyhow::Result<Option<u32>> {
    Ok(match text {
        "off" | "0" => None,
        n => Some(n.trim_end_matches('%').parse::<u32>().ok().filter(|p| (1..=100).contains(p)).ok_or_else(|| {
            anyhow::anyhow!("expected a percent from 1 to 100, or `off`, got {n:?}")
        })?),
    })
}

fn warning_label(pct: Option<u32>) -> String {
    match pct {
        Some(p) => format!("Usage limit note at {p}% of the 5-hour or 7-day window: sessions keep working (`jazari watch usage-guard --warn <pct|off>`)."),
        None => "Usage limit note is off (`jazari watch usage-guard --warn 90` turns it on).".into(),
    }
}

fn block_label(pct: Option<u32>) -> String {
    match pct {
        Some(p) => format!("Usage limit block at {p}%: heavy work (builds, test runs, installs, containers, new subagents, web research, background jobs) is refused, and small steps go on until the handoff reserve (`jazari watch usage-guard --block <pct|off>`)."),
        None => "Usage limit block is off (`jazari watch usage-guard --block 98` turns it on).".into(),
    }
}

fn reserve_label(points: u32) -> String {
    format!(
        "Handoff reserve: {points} point{} of the window, plus what the account uses in {HANDOFF_MINUTES:.0} minutes at the current rate (from {:.0}% when the rate is unknown). Within it only reading, searching and the handoff run (`jazari watch usage-guard --reserve <points>`).",
        if points == 1 { "" } else { "s" },
        (100.0 - points as f64).min(FINAL_PCT),
    )
}

fn handoff_left_label(tokens: u64) -> String {
    format!(
        "Handoff near the limit: only for a session with {} tokens of context left or fewer, and only when heavy work is left (`jazari watch usage-guard --handoff-left <tokens>`).",
        thousands(tokens)
    )
}

fn resume_label(on: bool) -> String {
    if on {
        "Resume after the reset is on: after the window has reset and the usage is low again, a session that stopped at the limit goes on in place, or a fresh session starts from its handoff when its context was nearly full (`jazari watch usage-guard --resume off`; `--cancel <session>` for one session).".into()
    } else {
        "Resume after the reset is off (`jazari watch usage-guard --resume on` turns it on).".into()
    }
}

/// The settings key of [`handoff_left`].
const HANDOFF_LEFT_KEY: &str = "usage_handoff_left";
/// The default of [`handoff_left`]: a session with this much context left can still do a lot of
/// work after the reset in place.
pub const DEFAULT_HANDOFF_LEFT: u64 = 200_000;

/// Near the usage limit, a session is asked for a handoff only when its context has this many
/// tokens left or fewer. A session with more context left goes on in place after the reset.
pub fn handoff_left() -> u64 {
    crate::settings::get(HANDOFF_LEFT_KEY).and_then(|v| v.as_u64()).unwrap_or(DEFAULT_HANDOFF_LEFT)
}

/// 200000 as "200,000".
fn thousands(n: u64) -> String {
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

/// One of the two usage windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    FiveHour,
    SevenDay,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Kind::FiveHour => "five_hour",
            Kind::SevenDay => "seven_day",
        }
    }

    fn from_key(key: &str) -> Option<Kind> {
        match key {
            "five_hour" => Some(Kind::FiveHour),
            "seven_day" => Some(Kind::SevenDay),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::FiveHour => "5-hour window",
            Kind::SevenDay => "7-day window",
        }
    }
}

/// One window of the usage reading the guard trusts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub kind: Kind,
    pub used_pct: f64,
    pub resets_at: Option<f64>,
    /// When the status line reported it.
    pub at: f64,
    /// How fast the window fills, in points a minute, from the recent figures of this window. None
    /// when they are too few or too close together.
    pub rate: Option<f64>,
}

/// A reading older than this is not trusted. The status line reports after every reply, so a
/// session that works reports far more often. An older reading may come from before a switch to
/// another account.
const FRESH_SECS: f64 = 15.0 * 60.0;

/// One status line report: the figures it shows now, and the earlier figures of the same session
/// with the time each was first shown.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// When the status line rendered it.
    pub ts: f64,
    pub five_hour: Option<RateWindow>,
    pub seven_day: Option<RateWindow>,
    /// Oldest first; the last one is the current figures. Empty in a report written before jazari
    /// kept the history.
    pub history: Vec<Sample>,
    /// The account the status line named, as `account::current` gives it. None in a report from
    /// before jazari recorded it, and in the reading of jazari's own runs.
    pub account: Option<String>,
}

/// Figures that a session showed, and when it first showed them: the time of the reply that
/// brought them. A render of the status line that shows the same figures again keeps this time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    /// 0 when unknown: the figures were shown before jazari kept the history.
    pub taken: f64,
    pub five_hour: Option<RateWindow>,
    pub seven_day: Option<RateWindow>,
}

impl Reading {
    /// When the current figures were first shown, when the history says so.
    fn taken(&self) -> Option<f64> {
        let same = |a: Option<RateWindow>, b: Option<RateWindow>| match (a, b) {
            (Some(a), Some(b)) => a.used_pct == b.used_pct && a.resets_at == b.resets_at,
            (a, b) => a.is_none() && b.is_none(),
        };
        let last = self.history.last()?;
        (same(last.five_hour, self.five_hour) && same(last.seven_day, self.seven_day) && last.taken > 0.0).then_some(last.taken)
    }
}

fn rate_window(v: &Value) -> Option<RateWindow> {
    v["used_percentage"].as_f64().map(|p| RateWindow { used_pct: p, resets_at: v["resets_at"].as_f64() })
}

/// A window of a history entry: `[percent, reset time]`.
fn history_window(v: &Value) -> Option<RateWindow> {
    v[0].as_f64().map(|p| RateWindow { used_pct: p, resets_at: v[1].as_f64() })
}

/// A status line report, or the reading of jazari's own runs, in the status line's file format.
fn parse_reading(v: &Value) -> Reading {
    let history = v["limits_history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let limits = &e["limits"];
            Some(Sample { taken: e["ts"].as_f64()?, five_hour: history_window(&limits["five_hour"]), seven_day: history_window(&limits["seven_day"]) })
        })
        .collect();
    let limits = &v["rate_limits"];
    Reading { ts: v["ts"].as_f64().unwrap_or(0.0), five_hour: rate_window(&limits["five_hour"]), seven_day: rate_window(&limits["seven_day"]), history, account: v["account"].as_str().map(str::to_string) }
}

fn load_reading(path: &Path) -> Option<Reading> {
    let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(parse_reading(&v))
}

/// The status line reports written in the last [`FRESH_SECS`]. Older files are skipped by their
/// modified time, so the hook doesn't parse hundreds of old reports. A report that names another
/// account than the one signed in (`filter`) is skipped: its limits are not this account's.
fn readings(dir: &Path, now: f64, filter: &crate::account::Filter) -> Vec<Reading> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter(|e| {
            let modified = e.metadata().and_then(|m| m.modified()).ok();
            let secs = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
            secs.is_some_and(|t| now - t <= FRESH_SECS)
        })
        .filter_map(|e| load_reading(&e.path()))
        .filter(|r| filter.accepts(r.account.as_deref(), r.ts))
        .collect()
}

// ---------- the history of a session's figures ----------

/// How long a status file keeps the figures that its session showed before.
const HISTORY_SECS: f64 = 20.0 * 60.0;
/// The most figures a status file keeps.
const HISTORY_MAX: usize = 30;

/// The windows of a status line's `rate_limits`, as the history keeps them: `[percent, reset time]`
/// for each window. None when it shows no window.
fn history_limits(limits: &Value) -> Option<Value> {
    let mut out = serde_json::Map::new();
    for key in [Kind::FiveHour.key(), Kind::SevenDay.key()] {
        if let Some(w) = rate_window(&limits[key]) {
            out.insert(key.into(), json!([w.used_pct, w.resets_at]));
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// The `limits_history` to write into the status file at `path`, which now shows `limits` (the
/// status line's `rate_limits`). A render shows the figures of the session's last reply, so the
/// render's own time says nothing about when the figures were taken. For each change of the
/// figures, the history keeps the time that they were first shown, for the last [`HISTORY_SECS`].
/// The guard uses it to tell a newer, lower figure (a reset) from an old one shown again, and to
/// see how fast a window fills.
///
/// It never fails: a missing or unreadable file starts a new history. A file written before jazari
/// kept the history that already shows the same figures gives them the unknown time 0, because
/// they may be old.
pub fn limits_history(path: &Path, limits: &Value, now: f64) -> Value {
    let prev = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(Value::is_object);
    let mut list: Vec<Value> = match prev.as_ref().map(|p| &p["limits_history"]) {
        Some(Value::Array(a)) => a.iter().filter(|e| e["ts"].as_f64().is_some() && e["limits"].is_object()).cloned().collect(),
        _ => Vec::new(),
    };
    if let Some(shown) = history_limits(limits) {
        let first_shown = match (list.last(), &prev) {
            (Some(last), _) if last["limits"] == shown => None,
            (None, Some(p)) if history_limits(&p["rate_limits"]).as_ref() == Some(&shown) => Some(0.0),
            _ => Some(now),
        };
        if let Some(ts) = first_shown {
            list.push(json!({ "ts": ts, "limits": shown }));
        }
    }
    let last = list.len().saturating_sub(1);
    let kept: Vec<Value> =
        list.into_iter().enumerate().filter(|(i, e)| *i == last || now - e["ts"].as_f64().unwrap_or(0.0) <= HISTORY_SECS).map(|(_, e)| e).collect();
    let skip = kept.len().saturating_sub(HISTORY_MAX);
    Value::Array(kept.into_iter().skip(skip).collect())
}

// ---------- the trusted usage ----------

/// One figure of one window, from a report or from its history.
#[derive(Clone, Copy, Debug)]
struct Point {
    used_pct: f64,
    resets_at: Option<f64>,
    /// When it was reported: the render for a report's current figure, the first showing for an
    /// earlier one.
    at: f64,
    /// When the figure was first shown, when the report says so.
    taken: Option<f64>,
}

impl Point {
    /// When the figure was taken, at the latest.
    fn time(&self) -> f64 {
        self.taken.unwrap_or(self.at)
    }
}

/// A figure this many points lower than an earlier figure of the same window, and taken after it,
/// means the usage was reset (claude.ai offers "Limit resets"), because usage in one window only
/// grows until its reset. A reset brings the usage near 0, so the margin can be wide. It keeps
/// small differences in how two readings round apart from a reset.
pub(crate) const RESET_DROP_PTS: f64 = 20.0;
/// The rate is measured over the figures of the last this many seconds...
const RATE_SPAN_SECS: f64 = 10.0 * 60.0;
/// ...and only when they are at least this far apart, because the figures move in whole percents.
const RATE_MIN_SPAN_SECS: f64 = 2.0 * 60.0;

/// Every figure of one kind of window in the readings of the last [`FRESH_SECS`], with their
/// history entries of that time.
fn points(readings: &[Reading], kind: Kind, now: f64) -> Vec<Point> {
    let pick = |five: Option<RateWindow>, seven: Option<RateWindow>| if kind == Kind::FiveHour { five } else { seven };
    let mut out = Vec::new();
    for r in readings.iter().filter(|r| now - r.ts <= FRESH_SECS && r.ts - now <= 60.0) {
        let Some(current) = pick(r.five_hour, r.seven_day) else { continue };
        let taken = r.taken();
        out.push(Point { used_pct: current.used_pct, resets_at: current.resets_at, at: r.ts, taken });
        let earlier = &r.history[..r.history.len() - usize::from(taken.is_some())];
        for s in earlier.iter().filter(|s| s.taken > 0.0 && now - s.taken <= FRESH_SECS) {
            if let Some(w) = pick(s.five_hour, s.seven_day) {
                out.push(Point { used_pct: w.used_pct, resets_at: w.resets_at, at: s.taken, taken: Some(s.taken) });
            }
        }
    }
    out
}

/// The figure that counts among the figures of one window, sorted oldest first, and the figures
/// since the last reset. Usage in one window only grows until its reset, so the highest figure
/// counts: a session that renders its status line again shows the figures from its own last reply,
/// and these can be lower than a newer figure from another session. But a figure
/// [`RESET_DROP_PTS`] lower than the highest one so far, and taken after it, means a reset: from
/// there on, only the figures taken since count. A figure whose taking time is unknown never
/// starts a reset, because it may be an old one shown again.
fn since_reset(sorted: &[Point]) -> (Point, &[Point]) {
    let mut start = 0;
    let mut high = sorted[0];
    for (i, p) in sorted.iter().enumerate().skip(1) {
        if p.taken.is_some() && p.used_pct <= high.used_pct - RESET_DROP_PTS && p.time() > high.time() {
            start = i;
            high = *p;
        } else if p.used_pct >= high.used_pct {
            high = *p;
        }
    }
    (high, &sorted[start..])
}

/// Points a minute, from the figures with a known taking time: from the oldest one in the
/// [`RATE_SPAN_SECS`] before the highest one, to the highest. None when they are less than
/// [`RATE_MIN_SPAN_SECS`] apart.
fn fill_rate(points: &[Point]) -> Option<f64> {
    let known: Vec<&Point> = points.iter().filter(|p| p.taken.is_some()).collect();
    let high = known.iter().copied().reduce(|a, b| if b.used_pct >= a.used_pct { b } else { a })?;
    let first = known.iter().copied().filter(|p| high.time() - p.time() <= RATE_SPAN_SECS).min_by(|a, b| a.time().total_cmp(&b.time()))?;
    let span = high.time() - first.time();
    (span >= RATE_MIN_SPAN_SECS).then(|| ((high.used_pct - first.used_pct) / span * 60.0).max(0.0))
}

/// The usage the guard acts on, for each kind of window. The limits belong to the account, so the
/// readings of every session count. The newest figure of a kind, by the time it was taken, names
/// the current window by its reset time. Among the figures with that reset time, the highest one
/// since the last reset counts (see [`since_reset`]). A reading older than [`FRESH_SECS`] counts
/// for nothing, and so does a window whose reset time has passed.
pub fn trusted(readings: &[Reading], now: f64) -> Vec<Window> {
    // The status line names no account. A tight match on the reset time keeps the readings of two
    // accounts apart, unless their windows reset in the same minute.
    const SAME_RESET_SECS: f64 = 60.0;
    let window = |kind: Kind| -> Option<Window> {
        let all = points(readings, kind, now);
        let reset = all.iter().max_by(|a, b| a.time().total_cmp(&b.time()))?.resets_at;
        let same = |r: Option<f64>| match (r, reset) {
            (Some(a), Some(b)) => (a - b).abs() < SAME_RESET_SECS,
            (a, b) => a.is_none() && b.is_none(),
        };
        let mut mine: Vec<Point> = all.into_iter().filter(|p| same(p.resets_at)).collect();
        mine.sort_by(|a, b| a.time().total_cmp(&b.time()));
        let (high, since) = since_reset(&mine);
        Some(Window { kind, used_pct: high.used_pct, resets_at: high.resets_at, at: high.at, rate: fill_rate(since) })
    };
    [window(Kind::FiveHour), window(Kind::SevenDay)].into_iter().flatten().filter(|w| w.resets_at.is_none_or(|r| r > now)).collect()
}

/// The window at or past `level` that ends last, so the message names the reset that matters.
fn over(windows: &[Window], level: u32) -> Option<Window> {
    windows.iter().filter(|w| w.used_pct >= level as f64).copied().max_by(|a, b| a.resets_at.unwrap_or(0.0).total_cmp(&b.resets_at.unwrap_or(0.0)))
}

fn resets(w: &Window) -> String {
    w.resets_at.map(|r| format!(", resets {}", crate::model::fmt_reset(r))).unwrap_or_default()
}

// ---------- jazari's own `claude -p` runs ----------

/// The usage reading that jazari's own `claude -p` runs report, kept with the status line reports.
/// These runs show no status line, so without it the guard would not see the usage that they spend.
/// No session has this id, so only the guard reads it.
const RUNS_READING: &str = "jazari-runs";

fn limit_text(w: &Window) -> String {
    format!("the Claude usage limit is at {:.0}% ({}{})", w.used_pct, w.kind.label(), resets(w))
}

/// The trusted windows now, from the status line reports of the signed-in account.
pub(crate) fn windows_now() -> Vec<Window> {
    let now = crate::now();
    trusted(&readings(&crate::statusline::status_dir(), now, &crate::account::Filter::now()), now)
}

/// Why one of jazari's own `claude -p` runs must not start: a usage window is at the block level.
/// These runs use the same account as the sessions. Past the block, jazari keeps the rest of the
/// usage for handoffs. None when the run can start.
pub fn run_refused() -> Option<String> {
    refuse_run(&windows_now(), crate::settings::usage_block())
}

fn refuse_run(windows: &[Window], block: Option<u32>) -> Option<String> {
    over(windows, block?).map(|w| limit_text(&w))
}

/// Why a batch of runs, such as the help eval, must stop before its next run. A batch stops when a
/// usage window is at the warning level, or at the block level when the warning is off. None when
/// it can go on.
pub fn batch_stop() -> Option<String> {
    stop_batch(&windows_now(), (crate::settings::usage_warning(), crate::settings::usage_block()))
}

fn stop_batch(windows: &[Window], (warn, block): (Option<u32>, Option<u32>)) -> Option<String> {
    over(windows, warn.or(block)?).map(|w| limit_text(&w))
}

/// The `result` message of a `claude -p --output-format stream-json --verbose` reply.
pub fn stream_result(stdout: &[u8]) -> Option<Value> {
    stream_lines(stdout).filter(|v| v["type"] == "result").last()
}

/// Saves the usage from the last `rate_limit_event` of a stream-json reply. The guard trusts this
/// reading like a status line report. Tests never write it, because the status folder is the real
/// one in a test.
pub fn record_run_usage(stdout: &[u8]) {
    if cfg!(test) {
        return;
    }
    if let Some(limits) = stream_limits(stdout) {
        let _ = save_run_reading(&crate::statusline::status_dir(), &limits, crate::now());
    }
}

fn stream_lines(stdout: &[u8]) -> impl Iterator<Item = Value> + '_ {
    stdout.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice::<Value>(line).ok())
}

/// Reads the last `rate_limit_event` of a stream-json reply. It returns the usage in the format of
/// the status line's `rate_limits`: the percent used and the reset time of each window.
/// `unifiedWindows` gives every window as a fraction. The top-level fields give only the window
/// that limits now.
fn stream_limits(stdout: &[u8]) -> Option<Value> {
    let info = stream_lines(stdout).filter(|v| v["type"] == "rate_limit_event").last()?["rate_limit_info"].take();
    let mut out = serde_json::Map::new();
    for key in [Kind::FiveHour.key(), Kind::SevenDay.key()] {
        let w = &info["unifiedWindows"][key];
        let (used, reset) = match w["utilization"].as_f64() {
            Some(u) => (Some(u), w["resetsAt"].as_f64()),
            None if info["rateLimitType"] == key => (info["utilization"].as_f64(), info["resetsAt"].as_f64()),
            None => (None, None),
        };
        if let Some(u) = used {
            out.insert(key.into(), json!({ "used_percentage": u * 100.0, "resets_at": reset }));
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Writes the runs' reading in the status line's file format. Each write has its own temporary
/// file, because the help eval runs several questions at the same time.
fn save_run_reading(dir: &Path, limits: &Value, now: f64) -> std::io::Result<()> {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    std::fs::create_dir_all(dir)?;
    let history = limits_history(&dir.join(format!("{RUNS_READING}.json")), limits, now);
    let body = json!({ "ts": now, "model": { "id": "claude -p" }, "rate_limits": limits, "limits_history": history });
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!("{RUNS_READING}.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, body.to_string())?;
    std::fs::rename(tmp, dir.join(format!("{RUNS_READING}.json")))
}

// ---------- the warning, once per crossing ----------

/// Markers naming the windows each session was warned for.
fn warned_dir() -> PathBuf {
    crate::claude_data_dir().join("usage-warned")
}

/// Two reset times this close belong to the same window: the reported time can move by a few
/// seconds between readings.
const SAME_WINDOW_SECS: f64 = 30.0 * 60.0;

/// A window as the marker stores it: its kind and its reset time (0 when unknown).
fn marker_line(w: &Window) -> String {
    format!("{} {}", w.kind.key(), w.resets_at.unwrap_or(0.0).round())
}

fn is_warned(w: &Window, marker: &str) -> bool {
    marker.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let (Some(kind), Some(reset)) = (parts.next(), parts.next().and_then(|r| r.parse::<f64>().ok())) else { return false };
        kind == w.kind.key() && (reset - w.resets_at.unwrap_or(0.0)).abs() < SAME_WINDOW_SECS
    })
}

/// (the window to warn about now, the marker to keep). A session is warned once per window that
/// crosses the level. When a window resets, or drops below the level, a later crossing warns again.
/// With no trusted reading, nothing changes.
fn decide_warn(windows: &[Window], level: u32, marker: &str) -> (Option<Window>, String) {
    if windows.is_empty() {
        return (None, marker.to_string());
    }
    let crossed: Vec<&Window> = windows.iter().filter(|w| w.used_pct >= level as f64).collect();
    let fresh = crossed.iter().any(|w| !is_warned(w, marker));
    let keep = crossed.iter().map(|w| marker_line(w)).collect::<Vec<_>>().join("\n");
    (fresh.then(|| over(windows, level)).flatten(), keep)
}

/// "about 150k tokens".
fn tokens_text(left: u64) -> String {
    format!("about {}k tokens", left / 1000)
}

/// The note near the limit. `low` is the context left of a session whose context is nearly full.
fn warn_note(w: &Window, exe: &str, block: Option<u32>, low: Option<u64>) -> String {
    let jazari = crate::terminal::sh_quote(exe);
    let hold = match block {
        Some(b) => format!(
            " From {b}% jazari holds heavy work ({HEAVY_WORK}) until the reset. Small steps still work then: \
             reading, searching, editing files, git and short shell commands."
        ),
        None => String::new(),
    };
    let head = format!("[jazari] The Claude usage limit is at {:.0}% ({}{}).", w.used_pct, w.kind.label(), resets(w));
    match low {
        None => format!(
            "{head} Keep working on your task. Do not stop and do not write a handoff because of the limit.{hold} \
             If the limit stops this session, jazari wakes it after the reset, and it goes on here."
        ),
        Some(left) => format!(
            "{head} This session's context also has only {} left. If heavy work is left ({HEAVY_WORK}), \
             write a handoff now, so that a fresh session can do that work after the reset: write a handoff \
             prompt that a fresh session can start from with no other context (the goal; what is done; what is \
             left, with the next step first; decisions and why; files changed; dead ends; how to check the work), \
             and run `{jazari} handoff <<'EOF'` with the prompt, ending with `EOF`. Then say in \
             your last message that the work waits for the usage reset. jazari starts the fresh session after the \
             reset. If only small steps are left, finish them here.{hold}",
            tokens_text(left),
        ),
    }
}

// ---------- the block ----------

/// What the block refuses, as the notes name it.
const HEAVY_WORK: &str = "builds, test runs, installs, containers, new subagents, web research and background jobs";

/// The minutes that the handoff reserve covers at the current rate: the guard acts only at the next
/// status line report, and writing a handoff takes a few minutes, while every session of the
/// account goes on spending.
const HANDOFF_MINUTES: f64 = 3.0;
/// The final level when the rate is unknown, for example right after the first reading of a
/// window. Then the reserve is the setting alone, and never below 1 point.
const FINAL_PCT: f64 = 99.0;

/// The stage of the block. Below the block level there is none.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// Past the block level: heavy work is refused, small steps go on.
    Hold(Window),
    /// In the handoff reserve: only reading, searching and the handoff run.
    Final(Window),
}

/// The level from which a window is in the handoff reserve: `reserve` points, plus what the
/// window fills in [`HANDOFF_MINUTES`] at its rate. With no rate, [`FINAL_PCT`] or the reserve
/// alone, whichever is lower.
fn final_level(w: &Window, reserve: u32) -> f64 {
    match w.rate {
        Some(rate) => 100.0 - reserve as f64 - rate * HANDOFF_MINUTES,
        None => (100.0 - reserve as f64).min(FINAL_PCT),
    }
}

/// The stage of the block for these windows. A window in the reserve but below the block level is
/// only at the block level, so the final stage never starts before the hold. Each stage names the
/// window that ends last.
fn stage(windows: &[Window], block: u32, reserve: u32) -> Option<Stage> {
    let finals: Vec<Window> = windows.iter().filter(|w| w.used_pct >= (block as f64).max(final_level(w, reserve))).copied().collect();
    match over(&finals, block) {
        Some(w) => Some(Stage::Final(w)),
        None => over(windows, block).map(Stage::Hold),
    }
}

/// Tools that start heavy work by themselves: new subagents and teammates, and web research.
const HEAVY_TOOLS: &[&str] = &["Agent", "Task", "WebSearch", "WebFetch"];

/// Whether a tool call starts heavy work: a tool from [`HEAVY_TOOLS`], a Bash call in the
/// background, or a heavy command. Anything else is a small step: reading, searching, editing,
/// git and short shell commands.
fn heavy_call(raw: &Value) -> bool {
    let tool = raw["tool_name"].as_str().unwrap_or("");
    if HEAVY_TOOLS.contains(&tool) {
        return true;
    }
    let input = &raw["tool_input"];
    tool == "Bash" && (input["run_in_background"].as_bool() == Some(true) || input["command"].as_str().is_some_and(heavy_command))
}

/// A build, a test run, an install or a container ([`crate::pressure::heavy`]), or a `claude` run.
/// Quoted text and here-document bodies are skipped, so `git commit -m "make the tests pass"` is
/// a small step. A command that `sh -c` or `eval` runs counts with its quoted text.
fn heavy_command(cmd: &str) -> bool {
    let cmd = without_heredocs(cmd);
    let bare = unquoted(&cmd);
    let words: Vec<&str> = bare.split_whitespace().collect();
    let wraps = words.windows(2).any(|w| matches!(base(w[0]), "sh" | "bash" | "zsh") && w[1] == "-c") || words.contains(&"eval");
    crate::pressure::heavy(&bare) || runs_claude(&bare) || (wraps && crate::pressure::heavy(&cmd.replace(['\'', '"'], " ")))
}

fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Whether one of the commands starts `claude`, which runs the model.
fn runs_claude(cmd: &str) -> bool {
    cmd.split([';', '&', '|', '(', ')', '\n']).any(|part| part.split_whitespace().find(|w| !w.contains('=')).is_some_and(|w| base(w) == "claude"))
}

/// The command without the bodies of its here-documents.
fn without_heredocs(cmd: &str) -> String {
    let mut out = Vec::new();
    let mut lines = cmd.lines();
    while let Some(line) = lines.next() {
        out.push(line);
        let Some((_, rest)) = line.split_once("<<") else { continue };
        let word: String = rest.trim_start_matches('-').trim_start().trim_start_matches(['\'', '"']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if !word.is_empty() {
            for body in lines.by_ref() {
                if body.trim() == word {
                    break;
                }
            }
        }
    }
    out.join("\n")
}

/// The command with the text inside quotes left out.
fn unquoted(cmd: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    for c in cmd.chars() {
        match quote {
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                out.push(' ');
            }
            None => out.push(c),
            Some(q) if c == q => quote = None,
            Some(_) => {}
        }
    }
    out
}

/// The handoff steps that the refusals give to a main agent whose context is nearly full.
fn handoff_steps(w: &Window, exe: &str) -> String {
    let jazari = crate::terminal::sh_quote(exe);
    format!(
        "1. Write a handoff prompt that a fresh session can start from with no other context: the goal; what is \
         done; what is left, with the next step first; decisions and why; files changed; dead ends; how to check \
         the work.\n\
         2. Run it as one Bash call: `{jazari} handoff <<'EOF'`, then the prompt, then a line \
         with only `EOF`. It saves the handoff and prints the `jazari resume` command that starts it.\n\
         3. Say in your last message that the work waits for the usage reset. jazari starts a fresh session from \
         the handoff {}.",
        after_reset_text(w),
    )
}

/// "after the reset at 1:00pm".
fn after_reset_text(w: &Window) -> String {
    match w.resets_at {
        Some(r) => format!("after the reset at {}", crate::model::fmt_reset(r)),
        None => "after the reset".into(),
    }
}

/// What a main agent that must stop does: with enough context it only says so, and jazari wakes it
/// after the reset. With a nearly full context (`low`) it writes a handoff first.
fn when_stopped(w: &Window, exe: &str, low: Option<u64>) -> String {
    match low {
        None => format!(
            "jazari wakes this session {}, and it goes on here. You need no handoff for this.",
            after_reset_text(w)
        ),
        Some(left) => format!(
            "This session's context has only {} left, so write a handoff before you stop:\n{}",
            tokens_text(left),
            handoff_steps(w, exe)
        ),
    }
}

/// The refusal of a heavy call past the block level, while small steps go on.
fn hold_reason(w: &Window, reserve: u32, block: u32, exe: &str, subagent: bool, low: Option<u64>) -> String {
    let head = format!(
        "[jazari] Refused: the Claude usage limit is at {:.0}% ({}{}). From {block}% jazari holds heavy work until \
         the reset: {HEAVY_WORK}. Don't retry this call. Small steps still work: reading, searching, editing files, \
         git and short shell commands.",
        w.used_pct,
        w.kind.label(),
        resets(w),
    );
    if subagent {
        return format!("{head} Finish the step you are on with small steps, then stop and report to the main agent what is done and what is left.");
    }
    let last = (block as f64).max(final_level(w, reserve));
    format!(
        "{head} Go on with small steps. If the rest of the work needs this call, stop and say in your last message \
         that the work waits for the usage reset. {} From about {last:.0}% only reading, searching and the handoff \
         work.",
        when_stopped(w, exe, low),
    )
}

/// The refusal in the handoff reserve: only reading, searching and the handoff run.
fn final_reason(w: &Window, exe: &str, subagent: bool, low: Option<u64>) -> String {
    let head = format!(
        "[jazari] Refused: the Claude usage limit is at {:.0}% ({}{}). jazari keeps the rest of the window, so \
         that a session that must write a handoff can still do it. Only reading, searching and the handoff still \
         work. Don't retry this call.",
        w.used_pct,
        w.kind.label(),
        resets(w),
    );
    if subagent {
        return format!("{head} Stop now and report to the main agent what is done and what is left.");
    }
    format!(
        "{head} Stop now, and say in your last message where the work stands and that it waits for the usage \
         reset. {}\n\
         Reading and searching files, `git status`, `git diff`, `git log` and `jazari watch status` still work.",
        when_stopped(w, exe, low),
    )
}

/// The levels of the guard from the settings.
#[derive(Clone, Copy, Debug)]
struct Levels {
    warn: Option<u32>,
    block: Option<u32>,
    reserve: u32,
    /// A session with this many tokens of context left or fewer is asked for a handoff.
    handoff_left: u64,
}

/// The refusal for one tool call at this stage of the block, if any.
fn refusal(raw: &Value, stage: Stage, levels: Levels, exe: &str, low: Option<u64>) -> Option<String> {
    let subagent = crate::context::from_subagent(raw);
    match stage {
        Stage::Final(w) => (!crate::context::allowed_while_blocked(raw, exe)).then(|| final_reason(&w, exe, subagent, low)),
        Stage::Hold(w) => heavy_call(raw).then(|| hold_reason(&w, levels.reserve, levels.block.unwrap_or(0), exe, subagent, low)),
    }
}

/// The usage part of the guard hook: (note, refusal). A subagent never takes the note, which is
/// for the main agent, but its tool calls are refused past the block too, because the usage limit
/// is the whole account's. Every failure means neither.
pub fn hook(raw: &Value, event: &str, session: &str) -> (Option<String>, Option<String>) {
    let levels = Levels {
        warn: crate::settings::usage_warning(),
        block: crate::settings::usage_block(),
        reserve: crate::settings::usage_reserve(),
        handoff_left: handoff_left(),
    };
    let Some(lowest) = [levels.warn, levels.block].into_iter().flatten().min() else { return (None, None) };
    let now = crate::now();
    let windows = trusted(&readings(&crate::statusline::status_dir(), now, &crate::account::Filter::now()), now);
    // The context is read only near the limit, and only for the main agent.
    let near = windows.iter().any(|w| w.used_pct >= lowest as f64);
    let context_left = if near && !crate::context::from_subagent(raw) {
        crate::context::left_of(session, raw["transcript_path"].as_str().map(Path::new))
    } else {
        None
    };
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "jazari".into());
    if event == "UserPromptSubmit" && !crate::context::from_subagent(raw) {
        reopen_stop(&stopped_dir(), session, now);
    }
    let (note, refuse, mark) = guard(raw, event, session, &windows, levels, context_left, &warned_dir(), &exe);
    if let Some(ev) = mark.and_then(|(w, cause)| mark_stop(&stopped_dir(), session, &w, cause, now)) {
        log_event(ev);
    }
    (note, refuse)
}

/// [`hook`] with the trusted windows, the levels, the session's context left, the marker folder
/// and the jazari binary given: (note, refusal, the window and the cause to mark for the main agent).
///
/// What is marked ([`mark_stop`]):
/// - The note marks [`Cause::Note`]. The session goes on, so this logs no stop yet. It counts as a
///   stop only when the session ends its turn waiting for the reset ([`turn_end_stop`]).
/// - A heavy call refused past the block marks [`Cause::Hold`]. Small steps go on, so this logs no
///   stop either. A turn that ends after it counts as a stop, because the work needed the call.
/// - A refusal in the handoff reserve marks [`Cause::Reserve`] and logs the stop at once, because
///   nothing but the handoff can run.
///
/// A subagent's refusal marks nothing: the main agent goes on and gets its own note or refusal.
#[allow(clippy::too_many_arguments)]
fn guard(
    raw: &Value,
    event: &str,
    session: &str,
    windows: &[Window],
    levels: Levels,
    context_left: Option<u64>,
    dir: &Path,
    exe: &str,
) -> (Option<String>, Option<String>, Option<(Window, Cause)>) {
    let subagent = crate::context::from_subagent(raw);
    let low = context_left.filter(|left| *left <= levels.handoff_left);
    let stage = levels.block.and_then(|b| stage(windows, b, levels.reserve));
    let refuse = match stage {
        Some(s) if event == "PreToolUse" => refusal(raw, s, levels, exe, low),
        _ => None,
    };
    let warned = match levels.warn {
        Some(level) if !subagent => warn_once(dir, session, windows, level),
        _ => None,
    };
    let mark = match stage {
        _ if subagent => None,
        Some(Stage::Final(w)) if refuse.is_some() => Some((w, Cause::Reserve)),
        Some(Stage::Hold(w)) if refuse.is_some() => Some((w, Cause::Hold)),
        _ => warned.map(|w| (w, Cause::Note)),
    };
    (warned.map(|w| warn_note(&w, exe, levels.block, low)), refuse, mark)
}

/// [`decide_warn`] with the session's marker file in `dir`.
fn warn_once(dir: &Path, session: &str, windows: &[Window], level: u32) -> Option<Window> {
    let marker = dir.join(session);
    let was = std::fs::read_to_string(&marker).unwrap_or_default();
    let (emit, keep) = decide_warn(windows, level, &was);
    if keep != was {
        if keep.is_empty() {
            let _ = std::fs::remove_file(&marker);
        } else if std::fs::create_dir_all(dir).is_ok() {
            let _ = std::fs::write(&marker, keep);
        }
    }
    emit
}

// ---------- the resume after the reset ----------

/// Logged when the usage limit stops a session's main agent, with the window that stopped it and
/// the [`Cause`].
pub const STOP_EVENT: &str = "JazariUsageStop";
/// Logged when jazari woke a session after the reset (`outcome` `sent`), or gave up on it:
/// `teammate` (its lead goes on and tells it), `unreachable` (no way to wake it).
pub const RESUMED_EVENT: &str = "JazariUsageResumed";

/// The window that stopped a session at the usage limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimitStop {
    pub kind: Kind,
    pub resets_at: f64,
    /// When the session was stopped.
    pub at: f64,
}

impl LimitStop {
    /// The stop that a [`STOP_EVENT`] or a [`RESUMED_EVENT`] line names.
    pub fn from_event(ev: &Value, ts: f64) -> Option<LimitStop> {
        let kind = Kind::from_key(ev["window"].as_str()?)?;
        let resets_at = ev["resets_at"].as_f64().filter(|r| *r > 0.0)?;
        Some(LimitStop { kind, resets_at, at: ts })
    }

    /// Whether `other` names the same window: the reported reset time can move by a few seconds.
    pub fn same_window(&self, other: &LimitStop) -> bool {
        self.kind == other.kind && (self.resets_at - other.resets_at).abs() < SAME_WINDOW_SECS
    }

    /// For the dashboard: "5-hour window, 2:10pm".
    pub fn describe(&self) -> String {
        format!("{}, {}", self.kind.label(), crate::model::fmt_reset(self.resets_at))
    }
}

fn stopped_dir() -> PathBuf {
    crate::claude_data_dir().join("usage-stopped")
}

fn log_event(ev: Value) {
    if let Ok(mut line) = serde_json::to_vec(&ev) {
        line.push(b'\n');
        let _ = crate::hook::append(&crate::claude_data_dir(), &line);
    }
}

/// Why the usage limit stopped a session, from the weakest to the strongest reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// The session got the note near the limit, then ended its turn to wait for the reset or after
    /// it wrote a handoff.
    Note,
    /// A heavy call was refused past the block, then the session ended its turn.
    Hold,
    /// A tool call was refused in the handoff reserve.
    Reserve,
    /// The real usage limit ended the turn (Claude Code's `StopFailure` with `rate_limit`).
    Limit,
}

impl Cause {
    pub fn key(self) -> &'static str {
        match self {
            Cause::Note => "note",
            Cause::Hold => "hold",
            Cause::Reserve => "reserve",
            Cause::Limit => "limit",
        }
    }

    fn from_key(key: &str) -> Option<Cause> {
        [Cause::Note, Cause::Hold, Cause::Reserve, Cause::Limit].into_iter().find(|c| c.key() == key)
    }

    /// Whether the stop is logged as soon as it is marked. A note or a hold is logged only when the
    /// session ends its turn, because the session may go on and finish its work.
    fn logs_at_once(self) -> bool {
        self >= Cause::Reserve
    }
}

/// What the session's marker in `usage-stopped/` keeps about the current window: one line
/// `<window> <reset time> <cause> <marked at> <logged 0|1>`. A marker from before jazari kept the
/// cause has only the first two fields: its stop was logged already.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    kind: Kind,
    resets_at: f64,
    cause: Cause,
    at: f64,
    logged: bool,
}

impl Mark {
    fn parse(text: &str) -> Option<Mark> {
        let mut parts = text.split_whitespace();
        let kind = Kind::from_key(parts.next()?)?;
        let resets_at = parts.next()?.parse::<f64>().ok()?;
        let cause = parts.next().and_then(Cause::from_key);
        let at = parts.next().and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0);
        let logged = cause.is_none() || parts.next() == Some("1");
        Some(Mark { kind, resets_at, cause: cause.unwrap_or(Cause::Note), at, logged })
    }

    fn line(&self) -> String {
        format!("{} {} {} {} {}", self.kind.key(), self.resets_at.round(), self.cause.key(), self.at, u8::from(self.logged))
    }

    fn same_window(&self, w: &Window) -> bool {
        self.kind == w.kind && (self.resets_at - w.resets_at.unwrap_or(0.0)).abs() < SAME_WINDOW_SECS
    }

    /// The [`STOP_EVENT`] for this mark, at `ts`.
    fn event(&self, session: &str, ts: f64, used_pct: Option<f64>) -> Value {
        json!({
            "ts": ts,
            "session_id": session,
            "hook_event_name": STOP_EVENT,
            "window": self.kind.key(),
            "resets_at": self.resets_at,
            "used_pct": used_pct,
            "cause": self.cause.key(),
        })
    }
}

fn read_mark(dir: &Path, session: &str) -> Option<Mark> {
    Mark::parse(&std::fs::read_to_string(dir.join(session)).ok()?)
}

fn write_mark(dir: &Path, session: &str, mark: &Mark) {
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = std::fs::write(dir.join(session), mark.line());
    }
}

/// Marks that `cause` touched the session in window `w`, and returns the stop to log now, if any.
/// The refusals of one stop repeat for each tool call, so a window is logged once per session. A
/// stronger cause replaces a weaker one. A window with no reset time is not marked, because nothing
/// could say when to go on.
fn mark_stop(dir: &Path, session: &str, w: &Window, cause: Cause, now: f64) -> Option<Value> {
    let resets_at = w.resets_at?;
    let old = read_mark(dir, session).filter(|m| m.same_window(w));
    if old.is_some_and(|m| m.cause >= cause) {
        return None;
    }
    let was_logged = old.is_some_and(|m| m.logged);
    let mark = Mark { kind: w.kind, resets_at, cause, at: now, logged: was_logged || cause.logs_at_once() };
    write_mark(dir, session, &mark);
    (cause.logs_at_once() && !was_logged).then(|| mark.event(session, now, Some(w.used_pct)))
}

/// A new prompt after a logged stop: the dashboard no longer counts the stop
/// (`events::PROMPT_SLACK_SECS`), so the marker goes too. A refusal in the new turn then logs a new
/// stop, and the session waits for the reset again. A prompt within the slack is the one that the
/// stop's note came with, and keeps its marker.
fn reopen_stop(dir: &Path, session: &str, now: f64) {
    if read_mark(dir, session).is_some_and(|m| m.logged && now > m.at + crate::events::PROMPT_SLACK_SECS) {
        let _ = std::fs::remove_file(dir.join(session));
    }
}

/// Words that show that a reply ends the turn to wait for the usage reset.
const WAITS_WORDS: &[&str] = &["usage limit", "usage reset", "the reset", "limit reset", "handoff", "hand off", "handed off"];

/// Whether the last reply of a turn says that the work waits for the usage reset.
pub fn says_waits(reply: &str) -> bool {
    let reply = reply.to_lowercase();
    WAITS_WORDS.iter().any(|w| reply.contains(w))
}

/// How much earlier than the turn's end the stop is logged, so that the stop comes before the
/// `Stop` line in the log: the session then waits on the stop.
const BEFORE_TURN_END_SECS: f64 = 0.001;

/// The stop to log when the main agent's turn ends at `ts`, if the note or a hold marked this
/// window and the session waits for the reset now. It waits after a hold, because the work needed
/// the refused call. After the note, it waits only when its last reply says so or it saved a
/// handoff since the note. Otherwise it finished its work, and jazari leaves it alone.
fn turn_end_stop_in(dir: &Path, handoffs: &Path, session: &str, reply: &str, ts: f64) -> Option<Value> {
    let mut mark = read_mark(dir, session).filter(|m| !m.logged && m.resets_at > ts)?;
    let waits = match mark.cause {
        Cause::Note => says_waits(reply) || crate::after_reset::latest_handoff(handoffs, session, mark.at).is_some(),
        _ => true,
    };
    if !waits {
        return None;
    }
    mark.logged = true;
    write_mark(dir, session, &mark);
    Some(mark.event(session, ts - BEFORE_TURN_END_SECS, None))
}

/// For `jazari hook` at the main agent's `Stop` at `ts`: the stop to log before the `Stop` line.
pub fn turn_end_stop(raw: &Value, ts: f64) -> Option<Value> {
    if crate::context::from_subagent(raw) {
        return None;
    }
    let session = raw["session_id"].as_str().filter(|id| !id.is_empty() && !id.contains(['/', '\\', '.']))?;
    let reply = raw["last_assistant_message"].as_str().unwrap_or("");
    turn_end_stop_in(&stopped_dir(), &crate::handoff::dir(), session, reply, ts)
}

/// The window that the real usage limit stopped: the fullest window at `level` or above, and of two
/// equal ones the one that ends last. None below the level: then the error was not the usage limit.
fn limit_window(windows: &[Window], level: u32) -> Option<Window> {
    windows
        .iter()
        .filter(|w| w.used_pct >= level as f64)
        .copied()
        .max_by(|a, b| a.used_pct.total_cmp(&b.used_pct).then(a.resets_at.unwrap_or(0.0).total_cmp(&b.resets_at.unwrap_or(0.0))))
}

fn limit_stop_in(dir: &Path, session: &str, windows: &[Window], level: u32, ts: f64) -> Option<Value> {
    let w = limit_window(windows, level)?;
    mark_stop(dir, session, &w, Cause::Limit, ts - BEFORE_TURN_END_SECS)
}

/// For `jazari hook` at the main agent's `StopFailure` with `rate_limit` at `ts`: the stop to log
/// before the `StopFailure` line, so that jazari wakes the session after the reset. None while the
/// resume is off, or when no window is near the limit.
pub fn limit_stop(raw: &Value, ts: f64) -> Option<Value> {
    if crate::context::from_subagent(raw) || raw["error"].as_str() != Some("rate_limit") {
        return None;
    }
    let session = raw["session_id"].as_str().filter(|id| !id.is_empty() && !id.contains(['/', '\\', '.']))?;
    let level = resume_level()?;
    let windows = windows_now();
    limit_stop_in(&stopped_dir(), session, &windows, level, ts)
}

/// Logs what became of a stop after its reset, with the handoff that a fresh session started from.
pub fn log_resumed(session: &str, stop: &LimitStop, outcome: &str, handoff: Option<&str>) {
    log_event(json!({
        "ts": crate::now(),
        "session_id": session,
        "hook_event_name": RESUMED_EVENT,
        "window": stop.kind.key(),
        "resets_at": stop.resets_at,
        "outcome": outcome,
        "handoff": handoff,
    }));
}

/// How long after the reset jazari waits, so the reset time's rounding never wakes a session early.
const RESUME_SLACK_SECS: f64 = 60.0;

/// The level that counts as "the usage is low again": below the warning, or below the block when
/// the warning is off. None when both are off, or when the resume is off.
pub fn resume_level() -> Option<u32> {
    if !crate::settings::usage_resume() {
        return None;
    }
    crate::settings::usage_warning().or(crate::settings::usage_block())
}

/// Whether a session stopped at `stop` may go on: its window has reset, and no window of the
/// newest reading is still at `level` or above. A reading of any age counts here, unlike for the
/// guard: a window whose reset time has passed counts as reset, and any other window keeps its
/// last reported usage. So a 7-day window that is also near its limit holds the resume until it
/// resets too. With no reading at all, only the stop's own reset counts.
///
/// A reset on claude.ai comes before the reset time. It counts when the newest reading was taken
/// after the stop (`snap.ts`, see [`newest_reading`]) and shows the stop's kind of window at least
/// [`RESET_DROP_PTS`] below `level`. The stop came at `level` or above, and usage in one window
/// only grows until its reset.
pub fn may_resume(stop: &LimitStop, snap: Option<&StatusSnapshot>, level: u32, now: f64) -> bool {
    let reset_early = snap.is_some_and(|s| {
        let w = if stop.kind == Kind::FiveHour { s.five_hour } else { s.seven_day };
        s.ts > stop.at && w.is_some_and(|w| w.used_pct + RESET_DROP_PTS <= level as f64)
    });
    if now < stop.resets_at + RESUME_SLACK_SECS && !reset_early {
        return false;
    }
    let Some(snap) = snap else { return true };
    [snap.five_hour, snap.seven_day].into_iter().flatten().all(|w| match w.resets_at {
        Some(r) if r <= now => true,
        _ => w.used_pct < level as f64,
    })
}

/// The status line report with the newest usage figures, of any age, by the time the figures were
/// taken: a render that shows old figures again doesn't make them new. Only the newest files are
/// read. Its `ts` is when its figures were first shown, or 0 when the report doesn't say (it was
/// written before jazari kept the history).
pub fn newest_reading(dir: &Path) -> Option<StatusSnapshot> {
    newest_reading_for(dir, &crate::account::Filter::now())
}

/// [`newest_reading`] for the account that `filter` names: a report from another account is skipped.
fn newest_reading_for(dir: &Path, filter: &crate::account::Filter) -> Option<StatusSnapshot> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().and_then(|m| m.modified()).ok()?, e.path())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .iter()
        .take(20)
        .filter_map(|(_, p)| load_reading(p))
        .filter(|r| filter.accepts(r.account.as_deref(), r.ts))
        .filter(|r| r.five_hour.is_some() || r.seven_day.is_some())
        .map(|r| {
            let taken = r.taken();
            (taken.unwrap_or(r.ts), StatusSnapshot { ts: taken.unwrap_or(0.0), five_hour: r.five_hour, seven_day: r.seven_day, ..Default::default() })
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s)
}

/// The prompt that wakes the session. The guard hook adds jazari's note to this prompt, as
/// jazari's own context: [`resume_note`], or [`handoff_first_note`].
pub const WAKE_TEXT: &str = "jazari: the Claude usage limit has reset. Go on with your work from where you stopped.";

/// The note that tells a session to go on in place after the reset.
pub fn resume_note(stop: &LimitStop) -> String {
    format!(
        "[jazari] The usage limit has reset ({}). Go on with the work in this session, from where you stopped. \
         You need no handoff for this. If the work is already done, say so in one line and stop. If you lead an \
         agent team, tell your teammates to go on too.",
        stop.describe(),
    )
}

fn resume_dir() -> PathBuf {
    crate::claude_data_dir().join("usage-resume")
}

/// A note waits this long for the woken session's next tool call or prompt, then it is dropped.
const NOTE_MAX_AGE_SECS: f64 = 3600.0;

/// Keeps the note for the session's next tool call or prompt. Only the window, the reset time and
/// the context figure are stored: the hook writes the text itself, so a file that another program
/// wrote can't put words into the note. `handoff_first`: the context percent of a session that
/// must write a handoff before it goes on.
pub fn hold_note(session: &str, stop: &LimitStop, handoff_first: Option<f64>) -> anyhow::Result<()> {
    hold_note_in(&resume_dir(), session, stop, handoff_first, crate::now())
}

fn hold_note_in(dir: &Path, session: &str, stop: &LimitStop, handoff_first: Option<f64>, now: f64) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let body = json!({ "ts": now, "window": stop.kind.key(), "resets_at": stop.resets_at, "handoff_first": handoff_first });
    std::fs::write(dir.join(session), body.to_string())?;
    Ok(())
}

/// Drops a note that no woken session will read.
pub fn drop_note(session: &str) {
    let _ = std::fs::remove_file(resume_dir().join(session));
}

/// The note for the session's main agent, once; None when none waits or it is too old.
pub fn take_note(session: &str) -> Option<String> {
    take_note_in(&resume_dir(), session, crate::now())
}

fn take_note_in(dir: &Path, session: &str, now: f64) -> Option<String> {
    let file = dir.join(session);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let v: Value = serde_json::from_str(&text).ok()?;
    let ts = v["ts"].as_f64()?;
    if now - ts > NOTE_MAX_AGE_SECS {
        return None;
    }
    let stop = LimitStop::from_event(&v, ts)?;
    Some(match v["handoff_first"].as_f64() {
        Some(pct) => {
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "jazari".into());
            handoff_first_note(&stop, pct, &exe)
        }
        None => resume_note(&stop),
    })
}

/// The note for a session whose context is near its limit and that has no handoff saved.
pub fn handoff_first_note(stop: &LimitStop, pct: f64, exe: &str) -> String {
    let jazari = crate::terminal::sh_quote(exe);
    format!(
        "[jazari] The usage limit has reset ({}). This session's context is {pct:.0}% full and it has no saved \
         handoff. First write a handoff prompt that a fresh session can start from with no other context, and \
         run `{jazari} handoff <<'EOF'` with the prompt, ending with `EOF`. Then go on with the \
         work from where you stopped. If you lead an agent team, tell your teammates to go on too.",
        stop.describe(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Filter;

    const NOW: f64 = 1_800_000_000.0;

    /// A report rendered at `ts`, written before jazari kept the history.
    fn snap(ts: f64, five: Option<(f64, f64)>, seven: Option<(f64, f64)>) -> Reading {
        let w = |(p, r): (f64, f64)| RateWindow { used_pct: p, resets_at: Some(r) };
        Reading { ts, five_hour: five.map(w), seven_day: seven.map(w), history: Vec::new(), account: None }
    }

    /// A report rendered at `ts` with the 5-hour figures that its session showed, each with the time
    /// it was first shown, oldest first. The last one is the current figure.
    fn shown(ts: f64, figures: &[(f64, f64, f64)]) -> Reading {
        let w = |p: f64, r: f64| Some(RateWindow { used_pct: p, resets_at: Some(r) });
        let history: Vec<Sample> = figures.iter().map(|&(taken, p, r)| Sample { taken, five_hour: w(p, r), seven_day: None }).collect();
        let &(_, p, r) = figures.last().unwrap();
        Reading { ts, five_hour: w(p, r), seven_day: None, history, account: None }
    }

    fn status(r: &Reading) -> StatusSnapshot {
        StatusSnapshot { ts: r.ts, five_hour: r.five_hour, seven_day: r.seven_day, ..Default::default() }
    }

    fn five(pct: f64, resets_at: f64) -> Vec<Window> {
        vec![Window { kind: Kind::FiveHour, used_pct: pct, resets_at: Some(resets_at), at: NOW, rate: None }]
    }

    fn levels(warn: Option<u32>, block: Option<u32>) -> Levels {
        Levels { warn, block, reserve: 1, handoff_left: 200_000 }
    }

    /// [`guard`] for a session with plenty of context left.
    fn plain(raw: &Value, event: &str, session: &str, windows: &[Window], levels: Levels, dir: &Path, exe: &str) -> (Option<String>, Option<String>, Option<(Window, Cause)>) {
        guard(raw, event, session, windows, levels, Some(600_000), dir, exe)
    }

    fn pcts(windows: &[Window]) -> Vec<(Kind, f64)> {
        windows.iter().map(|w| (w.kind, w.used_pct)).collect()
    }

    #[test]
    fn the_newest_window_of_any_session_counts() {
        // A new 5-hour window began: the newest reading names a later reset, and the older window
        // counts for nothing, even with a higher figure.
        let old = snap(NOW - 120.0, Some((99.0, NOW + 600.0)), None);
        let new = snap(NOW - 10.0, Some((4.0, NOW + 18_000.0)), Some((60.0, NOW + 86_400.0)));
        let got = trusted(&[old, new, Reading { ts: NOW, ..Default::default() }], NOW);
        assert_eq!(pcts(&got), [(Kind::FiveHour, 4.0), (Kind::SevenDay, 60.0)], "a report without limits is skipped");
    }

    #[test]
    fn a_lower_re_render_does_not_hide_a_higher_reading_of_the_same_window() {
        // Usage in one window only grows until its reset. A session that renders its status line
        // again shows the figures from its own last reply, which can be older than another reading.
        let high = snap(NOW - 120.0, Some((95.0, NOW + 3600.0)), Some((41.0, NOW + 86_400.0)));
        let rerender = snap(NOW - 10.0, Some((60.0, NOW + 3600.0)), Some((40.0, NOW + 86_400.0)));
        let got = trusted(&[high, rerender.clone()], NOW);
        assert_eq!(pcts(&got), [(Kind::FiveHour, 95.0), (Kind::SevenDay, 41.0)]);
        assert_eq!(got[0].at, NOW - 120.0, "the window says when its figure was reported");
        // A higher reading older than the freshness limit counts for nothing.
        let old = snap(NOW - FRESH_SECS - 1.0, Some((95.0, NOW + 3600.0)), None);
        assert_eq!(pcts(&trusted(&[old, rerender], NOW)), [(Kind::FiveHour, 60.0), (Kind::SevenDay, 40.0)]);
    }

    #[test]
    fn a_stale_or_pre_reset_reading_counts_for_nothing() {
        // Too old: it may come from before a switch to another account.
        assert!(trusted(&[snap(NOW - FRESH_SECS - 1.0, Some((99.0, NOW + 3600.0)), None)], NOW).is_empty());
        // Its window reset since: the usage is back near zero.
        assert!(trusted(&[snap(NOW - 60.0, Some((99.0, NOW - 1.0)), None)], NOW).is_empty());
        // Only the window that reset is dropped.
        let got = trusted(&[snap(NOW - 60.0, Some((99.0, NOW - 1.0)), Some((50.0, NOW + 86_400.0)))], NOW);
        assert_eq!(got.iter().map(|w| w.kind).collect::<Vec<_>>(), [Kind::SevenDay]);
        assert!(trusted(&[], NOW).is_empty());
        // The newest reading says that the window has reset: a higher figure from before counts for
        // nothing.
        let before = snap(NOW - 300.0, Some((99.0, NOW - 1.0)), None);
        let after = snap(NOW - 30.0, Some((97.0, NOW - 1.0)), None);
        assert!(trusted(&[before, after], NOW).is_empty());
    }

    #[test]
    fn a_reset_on_claude_ai_lifts_the_hold_at_the_next_report() {
        let r = NOW + 3600.0;
        // Session A hit 97% and was refused; the user reset the limit on claude.ai, and A's next
        // reply shows 2% for the same window. The old 97% of session B, shown again by a render
        // after the reset, keeps the time it was first shown.
        let a = shown(NOW - 20.0, &[(NOW - 600.0, 95.0, r), (NOW - 300.0, 97.0, r), (NOW - 30.0, 2.0, r)]);
        let b = shown(NOW - 5.0, &[(NOW - 400.0, 96.0, r)]);
        assert_eq!(pcts(&trusted(&[a.clone(), b.clone()], NOW)), [(Kind::FiveHour, 2.0)]);
        // The drop comes from another session, or from jazari's own runs: the same.
        let c = shown(NOW - 10.0, &[(NOW - 10.0, 3.0, r)]);
        let a_before = shown(NOW - 200.0, &[(NOW - 300.0, 97.0, r)]);
        assert_eq!(pcts(&trusted(&[a_before.clone(), b.clone(), c.clone()], NOW)), [(Kind::FiveHour, 3.0)]);
        // After the reset, the highest figure taken since counts again.
        let d = shown(NOW, &[(NOW - 5.0, 6.0, r)]);
        assert_eq!(pcts(&trusted(&[a_before.clone(), c.clone(), d], NOW)), [(Kind::FiveHour, 6.0)]);
        // The reset moved the reset time: the newest figure names the new window.
        let moved = shown(NOW - 10.0, &[(NOW - 10.0, 1.0, NOW + 18_000.0)]);
        assert_eq!(pcts(&trusted(&[a_before, b, moved], NOW)), [(Kind::FiveHour, 1.0)]);
    }

    #[test]
    fn an_old_figure_shown_again_cannot_fake_a_reset() {
        let r = NOW + 3600.0;
        let high = shown(NOW - 60.0, &[(NOW - 60.0, 97.0, r)]);
        // A session that last replied before the high figure renders again just now: its 40% was
        // taken earlier, so it is no drop.
        let rerender = shown(NOW, &[(NOW - 500.0, 40.0, r)]);
        assert_eq!(pcts(&trusted(&[high.clone(), rerender], NOW)), [(Kind::FiveHour, 97.0)]);
        // A report written before jazari kept the history can't say when its figure was taken.
        let legacy = snap(NOW, Some((40.0, r)), None);
        assert_eq!(pcts(&trusted(&[high.clone(), legacy], NOW)), [(Kind::FiveHour, 97.0)]);
        // Nor can the first figure of a history that began from such a report.
        let unknown = shown(NOW, &[(0.0, 40.0, r)]);
        assert_eq!(pcts(&trusted(&[high.clone(), unknown], NOW)), [(Kind::FiveHour, 97.0)]);
        // A small drop is no reset: the figures of two readings may round apart.
        let close = shown(NOW, &[(NOW - 10.0, 90.0, r)]);
        assert_eq!(pcts(&trusted(&[high, close], NOW)), [(Kind::FiveHour, 97.0)]);
    }

    #[test]
    fn the_fill_rate_comes_from_the_figures_taken_lately() {
        let r = NOW + 3600.0;
        // 92% eight minutes ago, 96% now: half a point a minute.
        let s = shown(NOW, &[(NOW - 900.0, 80.0, r), (NOW - 480.0, 92.0, r), (NOW - 240.0, 94.0, r), (NOW - 10.0, 96.0, r)]);
        let got = trusted(&[s], NOW);
        let rate = got[0].rate.unwrap();
        assert!((rate - 4.0 / 7.83).abs() < 0.01, "{rate}");
        // Figures of two sessions count together: the usage is the account's.
        let a = shown(NOW, &[(NOW - 300.0, 90.0, r)]);
        let b = shown(NOW, &[(NOW - 60.0, 94.0, r)]);
        let rate = trusted(&[a, b], NOW)[0].rate.unwrap();
        assert!((rate - 1.0).abs() < 1e-9, "{rate}");
        // Too close together, a single figure, or no taking time: unknown.
        assert_eq!(trusted(&[shown(NOW, &[(NOW - 60.0, 95.0, r), (NOW - 10.0, 96.0, r)])], NOW)[0].rate, None);
        assert_eq!(trusted(&[shown(NOW, &[(NOW - 10.0, 96.0, r)])], NOW)[0].rate, None);
        assert_eq!(trusted(&[snap(NOW - 400.0, Some((90.0, r)), None), snap(NOW, Some((96.0, r)), None)], NOW)[0].rate, None);
        // Only the figures since a reset count.
        let reset = shown(NOW, &[(NOW - 600.0, 97.0, r), (NOW - 300.0, 1.0, r), (NOW - 10.0, 3.0, r)]);
        let rate = trusted(&[reset], NOW)[0].rate.unwrap();
        assert!((rate - 2.0 / 4.83).abs() < 0.01, "{rate}");
    }

    #[test]
    fn the_history_keeps_when_each_figure_was_first_shown() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s1.json");
        let limits = |p: f64| json!({ "five_hour": { "used_percentage": p, "resets_at": NOW + 3600.0 }, "seven_day": { "used_percentage": 40, "resets_at": NOW + 86_400.0 } });
        let write = |ts: f64, l: &Value| {
            let body = json!({ "ts": ts, "rate_limits": l, "limits_history": limits_history(&path, l, ts) });
            std::fs::write(&path, body.to_string()).unwrap();
            parse_reading(&body)
        };
        // A new session starts a history; a render with the same figures keeps their time.
        write(NOW - 300.0, &limits(90.0));
        let r = write(NOW - 200.0, &limits(90.0));
        assert_eq!((r.history.len(), r.taken()), (1, Some(NOW - 300.0)));
        let r = write(NOW - 100.0, &limits(93.0));
        assert_eq!((r.history.len(), r.taken()), (2, Some(NOW - 100.0)));
        // A render without limits keeps the history.
        let kept = limits_history(&path, &Value::Null, NOW);
        assert_eq!(kept.as_array().unwrap().len(), 2);
        // Old figures go, but the current one stays.
        let r = write(NOW + HISTORY_SECS, &limits(93.0));
        assert_eq!((r.history.len(), r.taken()), (1, Some(NOW - 100.0)));
        // An unreadable or odd file starts a new history.
        for bad in ["{", "[]", "\"x\"", "{\"limits_history\": 5}", "{\"limits_history\": [{\"ts\": \"x\"}, 7]}"] {
            std::fs::write(&path, bad).unwrap();
            let h = limits_history(&path, &limits(95.0), NOW);
            assert_eq!(h, json!([{ "ts": NOW, "limits": { "five_hour": [95.0, NOW + 3600.0], "seven_day": [40.0, NOW + 86_400.0] } }]), "{bad}");
        }
        assert_eq!(limits_history(&dir.join("none.json"), &limits(95.0), NOW).as_array().unwrap().len(), 1);
        // A report from before the history with the same figures: their time is unknown.
        std::fs::write(&path, json!({ "ts": NOW - 50.0, "rate_limits": limits(95.0) }).to_string()).unwrap();
        assert_eq!(limits_history(&path, &limits(95.0), NOW)[0]["ts"], json!(0.0));
        // At most HISTORY_MAX figures.
        std::fs::remove_file(&path).unwrap();
        for i in 0..40 {
            write(NOW + i as f64, &limits(i as f64));
        }
        let r = load_reading(&path).unwrap();
        assert_eq!((r.history.len(), r.taken()), (HISTORY_MAX, Some(NOW + 39.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readings_skip_old_files_and_parse_new_ones() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let body = json!({ "ts": crate::now(), "model": { "id": "m" }, "rate_limits": { "five_hour": { "used_percentage": 93, "resets_at": crate::now() + 600.0 } } });
        std::fs::write(dir.join("s1.json"), body.to_string()).unwrap();
        std::fs::write(dir.join("s1.json.tmp"), "half").unwrap();
        let now = crate::now();
        let got = trusted(&readings(&dir, now, &Filter::default()), now);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].used_pct, 93.0);
        assert!(readings(&dir, now + 2.0 * FRESH_SECS, &Filter::default()).is_empty(), "a file not written lately is skipped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `claude -p --output-format stream-json --verbose` reply, as Claude Code writes it.
    fn stream(info: Value) -> Vec<u8> {
        [
            json!({ "type": "system", "subtype": "init", "session_id": "x" }),
            json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "allowed" }, "session_id": "x" }),
            json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "Press ?." }] } }),
            json!({ "type": "rate_limit_event", "rate_limit_info": info, "session_id": "x" }),
            json!({ "type": "result", "subtype": "success", "is_error": false, "result": "Press ?." }),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>()
        .into_bytes()
    }

    #[test]
    fn a_runs_stream_gives_its_result_and_its_usage() {
        let r5 = NOW + 3600.0;
        let out = stream(json!({
            "status": "allowed_warning", "rateLimitType": "five_hour", "utilization": 0.93, "resetsAt": r5,
            "unifiedWindows": { "five_hour": { "utilization": 0.93, "resetsAt": r5 }, "seven_day": { "utilization": 0.41, "resetsAt": NOW + 86_400.0 } },
        }));
        assert_eq!(stream_result(&out).unwrap()["result"], "Press ?.");
        let limits = stream_limits(&out).unwrap();
        assert_eq!(limits["five_hour"], json!({ "used_percentage": 93.0, "resets_at": r5 }));
        assert_eq!(limits["seven_day"]["used_percentage"], 41.0);
        // Without the per-window figures, the top-level ones give the window that limits now.
        let out = stream(json!({ "status": "rejected", "rateLimitType": "seven_day", "utilization": 1.0, "resetsAt": r5 }));
        assert_eq!(stream_limits(&out).unwrap(), json!({ "seven_day": { "used_percentage": 100.0, "resets_at": r5 } }));
        assert_eq!(stream_limits(&stream(json!({ "status": "allowed" }))), None);
        assert_eq!(stream_result(b"not json"), None);
    }

    #[test]
    fn the_usage_of_jazaris_own_runs_reaches_the_guard() {
        // A session that waits on a long Bash call reports figures from its own last reply. The
        // runs inside that call spend the window, and only their own reading shows it.
        let dir = std::env::temp_dir().join(format!("jazari-usage-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = crate::now();
        let r5 = now + 3600.0;
        let session = json!({ "ts": now - 300.0, "model": { "id": "m" }, "rate_limits": { "five_hour": { "used_percentage": 60, "resets_at": r5 } } });
        std::fs::write(dir.join("s1.json"), session.to_string()).unwrap();
        assert_eq!(trusted(&readings(&dir, now, &Filter::default()), now)[0].used_pct, 60.0);
        let out = stream(json!({ "status": "allowed_warning", "unifiedWindows": { "five_hour": { "utilization": 0.95, "resetsAt": r5 } } }));
        save_run_reading(&dir, &stream_limits(&out).unwrap(), now).unwrap();
        let windows = trusted(&readings(&dir, now, &Filter::default()), now);
        assert_eq!(windows.iter().map(|w| (w.kind, w.used_pct)).collect::<Vec<_>>(), [(Kind::FiveHour, 95.0)]);
        assert!(stop_batch(&windows, (Some(90), Some(98))).is_some());
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.ends_with(".tmp")), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runs_are_refused_at_the_block_and_batches_stop_at_the_warning() {
        let at = |pct| five(pct, NOW + 3600.0);
        assert_eq!(refuse_run(&at(97.9), Some(98)), None);
        let why = refuse_run(&at(98.0), Some(98)).unwrap();
        assert!(why.starts_with("the Claude usage limit is at 98% (5-hour window, resets "), "{why}");
        assert_eq!(refuse_run(&at(100.0), None), None, "the block is off");
        assert_eq!(refuse_run(&[], Some(98)), None, "no trusted reading");
        assert_eq!(stop_batch(&at(89.0), (Some(90), Some(98))), None);
        assert!(stop_batch(&at(90.0), (Some(90), Some(98))).is_some());
        assert_eq!(stop_batch(&at(95.0), (None, Some(98))), None, "with the warning off, at the block");
        assert!(stop_batch(&at(98.0), (None, Some(98))).is_some());
        assert_eq!(stop_batch(&at(100.0), (None, None)), None);
    }

    #[test]
    fn the_guard_acts_at_tool_calls_and_on_subagents() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-calls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let edit = json!({ "session_id": "s1", "tool_name": "Edit" });
        // The warning comes at a tool call too, not only at a prompt.
        let (note, refuse, _) = plain(&edit, "PreToolUse", "s1", &five(92.0, NOW + 3600.0), levels(Some(90), Some(98)), &dir, "jazari");
        assert!(note.is_some() && refuse.is_none());
        // A subagent's heavy call is refused past the block, and in the reserve every call but
        // reading. The warning stays for the main agent.
        let sub = |cmd: &str| json!({ "session_id": "s2", "agent_id": "a1", "tool_name": "Bash", "tool_input": { "command": cmd } });
        let (note, refuse, stop) = plain(&sub("cargo test"), "PreToolUse", "s2", &five(98.0, NOW + 3600.0), levels(Some(90), Some(98)), &dir, "jazari");
        assert!(note.is_none() && stop.is_none() && refuse.is_some_and(|r| r.contains("report to the main agent") && r.contains("Small steps still work")));
        let (_, refuse, _) = plain(&sub("jazari help --eval"), "PreToolUse", "s2", &five(98.0, NOW + 3600.0), levels(Some(90), Some(98)), &dir, "jazari");
        assert_eq!(refuse, None, "a small step of a subagent goes on past the block");
        let (_, refuse, _) = plain(&sub("jazari help --eval"), "PreToolUse", "s2", &five(99.0, NOW + 3600.0), levels(Some(90), Some(98)), &dir, "jazari");
        assert!(refuse.is_some_and(|r| r.contains("Stop now and report to the main agent")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn rated(pct: f64, rate: Option<f64>) -> Window {
        Window { kind: Kind::FiveHour, used_pct: pct, resets_at: Some(NOW + 3600.0), at: NOW, rate }
    }

    #[test]
    fn past_the_block_heavy_work_stops_and_the_reserve_follows_the_rate() {
        let stage_of = |w: Window| stage(&[w], 98, 1);
        assert_eq!(stage_of(rated(97.9, None)), None, "below the block");
        assert!(matches!(stage_of(rated(98.0, None)), Some(Stage::Hold(_))));
        // No rate: the final level is 99%.
        assert!(matches!(stage_of(rated(98.9, None)), Some(Stage::Hold(_))));
        assert!(matches!(stage_of(rated(99.0, None)), Some(Stage::Final(_))));
        // A slow rate leaves room for small steps: 100 - 1 - 0.1 * 3 = 98.7.
        assert!(matches!(stage_of(rated(98.5, Some(0.1))), Some(Stage::Hold(_))));
        assert!(matches!(stage_of(rated(98.7, Some(0.1))), Some(Stage::Final(_))));
        // A fast rate needs the rest for the handoff at once: the final stage starts at the block.
        assert!(matches!(stage_of(rated(98.0, Some(1.0))), Some(Stage::Final(_))));
        assert_eq!(stage(&[rated(96.0, Some(5.0))], 98, 1), None, "never before the block");
        // A larger reserve, or a lower block, moves the levels.
        assert!(matches!(stage(&[rated(97.0, None)], 95, 3), Some(Stage::Final(_))));
        assert!(matches!(stage(&[rated(96.0, None)], 95, 3), Some(Stage::Hold(_))));
        assert_eq!(final_level(&rated(0.0, Some(0.0)), 0), 100.0);
        assert_eq!(final_level(&rated(0.0, None), 0), 99.0, "never past 99% without a rate");
    }

    #[test]
    fn heavy_work_is_told_apart_from_small_steps() {
        let tool = |name: &str, input: Value| json!({ "tool_name": name, "tool_input": input });
        for name in ["Agent", "Task", "WebSearch", "WebFetch"] {
            assert!(heavy_call(&tool(name, json!({}))), "{name}");
        }
        for name in ["Read", "Grep", "Glob", "Edit", "Write", "TodoWrite", "mcp__x__y"] {
            assert!(!heavy_call(&tool(name, json!({}))), "{name}");
        }
        assert!(heavy_call(&tool("Bash", json!({ "command": "sleep 600", "run_in_background": true }))), "a background job");
        let heavy = [
            "cargo build --release",
            "cargo test usage_guard",
            "CARGO_TARGET_DIR=/t cargo test 2>&1 | tail -20",
            "npm install",
            "pnpm run build",
            "yarn test",
            "make",
            "./gradlew assemble",
            "go test ./...",
            "python -m pytest -q",
            "docker build -t x .",
            "docker compose up -d",
            "pip install requests",
            "cd /w && cargo clippy --all-targets",
            "claude -p 'summarize'",
            "bash -c 'cargo build'",
        ];
        for cmd in heavy {
            assert!(heavy_command(cmd), "{cmd}");
        }
        let small = [
            "ls -la",
            "cat src/main.rs",
            "sed -n 1,20p src/a.rs",
            "grep -rn foo src",
            "git status",
            "git diff --stat",
            "git commit -m \"make the tests pass with cargo test\" -- src/a.rs",
            "git commit -F - <<'EOF'\nfix: make docker build faster\n\nnpm install is cached.\nEOF",
            "jazari watch status",
            "jazari handoff <<'EOF'\nnext: cargo test\nEOF",
            "echo 'npm install'",
            "rg claude src",
            "unknown-tool --flag",
        ];
        for cmd in small {
            assert!(!heavy_command(cmd), "{cmd}");
        }
    }

    #[test]
    fn the_hold_refuses_heavy_calls_and_lets_small_steps_go_on() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-hold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = five(98.0, NOW + 3600.0);
        let lv = levels(Some(90), Some(98));
        let edit = json!({ "session_id": "s1", "tool_name": "Edit", "tool_input": { "file_path": "/w/a.rs" } });
        let (note, refuse, mark) = plain(&edit, "PreToolUse", "s1", &w, lv, &dir, "/opt/jazari");
        assert_eq!(refuse, None, "an edit is a small step");
        assert!(note.is_some() && mark.map(|m| m.1) == Some(Cause::Note), "the note comes once");
        assert_eq!(plain(&bash("git commit -m x"), "PreToolUse", "s1", &w, lv, &dir, "jazari").1, None);
        let (_, refuse, mark) = plain(&bash("cargo build"), "PreToolUse", "s1", &w, lv, &dir, "/opt/jazari");
        let reason = refuse.unwrap();
        assert!(reason.starts_with("[jazari] Refused: the Claude usage limit is at 98% (5-hour window, resets "), "{reason}");
        assert!(reason.contains("From 98% jazari holds heavy work until the reset: builds, test runs") && reason.contains("Don't retry this call"), "{reason}");
        assert!(reason.contains("Go on with small steps") && reason.contains("waits for the usage reset"), "{reason}");
        assert!(reason.contains("jazari wakes this session after the reset at ") && reason.contains("You need no handoff"), "{reason}");
        assert!(reason.contains("From about 99% only reading, searching and the handoff work"), "{reason}");
        assert!(!reason.contains("handoff <<"), "enough context: no handoff: {reason}");
        assert_eq!(mark.map(|m| m.1), Some(Cause::Hold), "a hold is marked, and logged only at the turn's end");
        // A session whose context is nearly full writes a handoff before it stops.
        let (_, refuse, _) = guard(&bash("cargo build"), "PreToolUse", "s1", &w, lv, Some(150_000), &dir, "/opt/jazari");
        let reason = refuse.unwrap();
        assert!(reason.contains("only about 150k tokens left") && reason.contains("`/opt/jazari handoff <<'EOF'`"), "{reason}");
        assert!(reason.contains("jazari starts a fresh session from the handoff after the reset at "), "{reason}");
        // The setting decides what counts as nearly full.
        let (_, refuse, _) = guard(&bash("cargo build"), "PreToolUse", "s1", &w, Levels { handoff_left: 100_000, ..lv }, Some(150_000), &dir, "jazari");
        assert!(!refuse.unwrap().contains("handoff <<"));
        let (_, refuse, mark) = plain(&bash("cargo build"), "PreToolUse", "s7", &w, levels(None, Some(98)), &dir, "jazari");
        assert!(refuse.is_some() && mark.map(|m| m.1) == Some(Cause::Hold), "with the note off, the hold is still marked");
        // In the reserve, the refusal is a stop.
        let (_, refuse, mark) = plain(&edit, "PreToolUse", "s7", &five(99.0, NOW + 3600.0), levels(None, Some(98)), &dir, "jazari");
        assert!(refuse.is_some_and(|r| r.contains("Only reading, searching and the handoff still work")) && mark.map(|m| m.1) == Some(Cause::Reserve));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_note_says_keep_working_and_asks_for_a_handoff_only_when_the_context_is_nearly_full() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = five(94.0, NOW + 3600.0);
        let lv = levels(Some(90), Some(98));
        let edit = json!({ "session_id": "s1", "tool_name": "Write" });
        // A small task in a session with plenty of context: keep working.
        let note = guard(&edit, "UserPromptSubmit", "s1", &w, lv, Some(800_000), &dir, "/opt/jazari").0.unwrap();
        assert!(note.starts_with("[jazari] The Claude usage limit is at 94% (5-hour window, resets "), "{note}");
        assert!(note.contains("Keep working on your task. Do not stop and do not write a handoff"), "{note}");
        assert!(note.contains("From 98% jazari holds heavy work") && note.contains("jazari wakes it after the reset"), "{note}");
        assert!(!note.contains("handoff <<"), "{note}");
        // The context is unknown: no handoff either.
        assert!(!guard(&edit, "UserPromptSubmit", "s2", &w, lv, None, &dir, "jazari").0.unwrap().contains("handoff <<"));
        // The context is nearly full: a handoff, but only for heavy work.
        let note = guard(&edit, "UserPromptSubmit", "s3", &w, lv, Some(200_000), &dir, "/opt/jazari").0.unwrap();
        assert!(note.contains("only about 200k tokens left") && note.contains("If heavy work is left (builds, test runs"), "{note}");
        assert!(note.contains("`/opt/jazari handoff <<'EOF'`") && note.contains("If only small steps are left, finish them here"), "{note}");
        // With the block off, the note names no hold.
        assert!(!guard(&edit, "UserPromptSubmit", "s4", &w, levels(Some(90), None), Some(800_000), &dir, "jazari").0.unwrap().contains("holds heavy work"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn warns_once_per_crossing() {
        let r1 = NOW + 3600.0;
        let mut marker = String::new();
        let mut notes = Vec::new();
        for (step, windows) in [
            five(85.0, r1),
            five(91.0, r1),
            five(94.0, r1 + 5.0), // the reported reset moves a little: the same window
            Vec::new(),           // no trusted reading: nothing changes
            five(96.0, r1),
            five(3.0, r1 + 18_000.0), // the window reset
            five(92.0, r1 + 18_000.0),
        ]
        .into_iter()
        .enumerate()
        {
            let (emit, keep) = decide_warn(&windows, 90, &marker);
            marker = keep;
            if emit.is_some() {
                notes.push(step);
            }
        }
        assert_eq!(notes, [1, 6]);
    }

    #[test]
    fn the_warning_names_the_level_the_window_and_the_handoff() {
        let w = five(92.0, NOW + 3600.0)[0];
        let note = warn_note(&w, "/opt/jazari", Some(98), Some(120_000));
        assert!(note.starts_with("[jazari] The Claude usage limit is at 92% (5-hour window, resets "), "{note}");
        assert!(note.contains("`/opt/jazari handoff <<'EOF'`") && note.contains("From 98%"), "{note}");
    }

    #[test]
    fn the_warning_marker_is_kept_per_session() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-warned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = five(93.0, NOW + 3600.0);
        assert!(warn_once(&dir, "s1", &w, 90).is_some());
        assert!(warn_once(&dir, "s1", &w, 90).is_none(), "once");
        assert!(warn_once(&dir, "s2", &w, 90).is_some(), "each session is told");
        assert!(warn_once(&dir, "s1", &five(10.0, NOW + 3600.0), 90).is_none());
        assert!(!dir.join("s1").exists(), "below the level the marker goes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn bash(cmd: &str) -> Value {
        json!({ "session_id": "s1", "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": { "command": cmd } })
    }

    /// The refusal for one call at block level `block`, with the default reserve.
    fn block_decision(raw: &Value, windows: &[Window], block: u32, exe: &str) -> Option<String> {
        stage(windows, block, 1).and_then(|s| refusal(raw, s, levels(None, Some(block)), exe, None))
    }

    #[test]
    fn in_the_reserve_only_reading_and_the_handoff_run() {
        let edit = json!({ "tool_name": "Edit", "tool_input": { "file_path": "/w/a.rs" } });
        let read = json!({ "tool_name": "Read", "tool_input": { "file_path": "/w/a.rs" } });
        let w = five(99.4, NOW + 3600.0);
        let reason = block_decision(&edit, &w, 98, "/opt/jazari").unwrap();
        assert!(reason.contains("at 99% (5-hour window, resets") && reason.contains("Don't retry this call"), "{reason}");
        assert!(reason.contains("Stop now") && reason.contains("jazari wakes this session after the reset at "), "{reason}");
        assert!(!reason.contains("handoff <<"), "enough context: no handoff: {reason}");
        // A session whose context is nearly full still writes its handoff in the reserve.
        let low = stage(&w, 98, 1).and_then(|s| refusal(&edit, s, levels(None, Some(98)), "/opt/jazari", Some(90_000))).unwrap();
        assert!(low.contains("only about 90k tokens left") && low.contains("`/opt/jazari handoff <<'EOF'`"), "{low}");
        assert_eq!(block_decision(&edit, &five(97.9, NOW + 3600.0), 98, "jazari"), None, "below the block");
        assert_eq!(block_decision(&edit, &[], 98, "jazari"), None, "no trusted reading never blocks");
        assert_eq!(block_decision(&read, &w, 98, "jazari"), None);
        for ok in ["jazari handoff <<'EOF'\nhi\nEOF", "jazari build handoff --no-launch <<'EOF'\nhi\nEOF", "jazari watch status", "jazari watch usage-guard", "git status"] {
            assert_eq!(block_decision(&bash(ok), &w, 98, "jazari"), None, "{ok}");
        }
        for no in ["cargo build", "jazari watch usage-guard --block off", "git commit -m x"] {
            assert!(block_decision(&bash(no), &w, 98, "jazari").is_some(), "{no}");
        }
    }

    #[test]
    fn messages_run_in_the_reserve() {
        let w = five(99.4, NOW + 3600.0);
        for ok in [
            "jazari watch tell 3f2a 'please stop after this step'",
            "jazari watch say \"handing off now\"",
            "jazari build note 14 --quote \"use Stripe, not PayPal\"",
            "jazari build approve 14",
            "jazari build pause",
            "jazari build inbox",
        ] {
            assert_eq!(block_decision(&bash(ok), &w, 98, "jazari"), None, "{ok}");
        }
        for no in ["jazari watch tell 3f2a hi; cargo build", "jazari build tell 3f2a \"$(id)\"", "jazari build retry 12"] {
            assert!(block_decision(&bash(no), &w, 98, "jazari").is_some(), "{no}");
        }
    }

    #[test]
    fn a_subagent_is_blocked_but_told_to_report_back() {
        let raw = json!({ "session_id": "s1", "agent_id": "a1", "tool_name": "Edit" });
        let reason = block_decision(&raw, &five(99.0, NOW + 3600.0), 98, "jazari").unwrap();
        assert!(reason.contains("report to the main agent") && !reason.contains("handoff <<"), "{reason}");
    }

    #[test]
    fn the_block_names_the_window_that_ends_last() {
        let windows = vec![
            Window { kind: Kind::FiveHour, used_pct: 99.0, resets_at: Some(NOW + 3600.0), at: NOW, rate: None },
            Window { kind: Kind::SevenDay, used_pct: 98.0, resets_at: Some(NOW + 86_400.0), at: NOW, rate: None },
        ];
        assert_eq!(over(&windows, 98).unwrap().kind, Kind::SevenDay);
        assert_eq!(over(&windows, 99).unwrap().kind, Kind::FiveHour);
        assert!(over(&windows, 100).is_none());
    }

    #[test]
    fn levels_that_are_off_do_nothing() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let edit = json!({ "session_id": "s1", "tool_name": "Edit" });
        let w = five(99.5, NOW + 3600.0);
        assert_eq!(plain(&edit, "PreToolUse", "s1", &w, levels(None, None), &dir, "jazari"), (None, None, None));
        let (note, refuse, stop) = plain(&edit, "PreToolUse", "s1", &w, levels(Some(90), None), &dir, "jazari");
        assert!(note.is_some() && refuse.is_none() && stop.is_some(), "only the warning");
        let (note, refuse, stop) = plain(&edit, "PreToolUse", "s2", &w, levels(None, Some(98)), &dir, "jazari");
        assert!(note.is_none() && refuse.is_some() && stop.is_some(), "only the block");
        let (note, refuse, _) = plain(&edit, "UserPromptSubmit", "s3", &w, levels(Some(90), Some(98)), &dir, "jazari");
        assert!(note.is_some() && refuse.is_none(), "a prompt is never refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn percents_parse_and_off_turns_a_level_off() {
        assert_eq!(parse_pct("95").unwrap(), Some(95));
        assert_eq!(parse_pct("90%").unwrap(), Some(90));
        assert_eq!(parse_pct("off").unwrap(), None);
        assert!(parse_pct("101").is_err() && parse_pct("x").is_err());
    }

    #[test]
    fn the_warning_or_a_refusal_stops_the_main_agent_and_a_subagent_stops_nothing() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let edit = json!({ "session_id": "s1", "tool_name": "Edit" });
        let w = five(99.0, NOW + 3600.0);
        let (_, _, stop) = plain(&edit, "PreToolUse", "s1", &w, levels(Some(90), Some(98)), &dir, "jazari");
        assert_eq!(stop.map(|(w, cause)| (w.kind, cause)), Some((Kind::FiveHour, Cause::Reserve)));
        // Warned already: the refusal still names the stop.
        let (note, refuse, stop) = plain(&edit, "PreToolUse", "s1", &w, levels(Some(90), Some(98)), &dir, "jazari");
        assert!(note.is_none() && refuse.is_some() && stop.is_some());
        let sub = json!({ "session_id": "s1", "agent_id": "a1", "tool_name": "Edit" });
        let (_, refuse, stop) = plain(&sub, "PreToolUse", "s9", &w, levels(Some(90), Some(98)), &dir, "jazari");
        assert!(refuse.is_some() && stop.is_none(), "a subagent is refused but its session is not stopped");
        // Below the levels nothing stops.
        assert_eq!(plain(&edit, "PreToolUse", "s2", &five(50.0, NOW + 3600.0), levels(Some(90), Some(98)), &dir, "jazari").2, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stop_is_logged_once_per_window() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-stopped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = five(98.5, NOW + 3600.0)[0];
        let ev = mark_stop(&dir, "s1", &w, Cause::Reserve, NOW).unwrap();
        assert_eq!((ev["hook_event_name"].as_str(), ev["window"].as_str(), ev["resets_at"].as_f64()), (Some(STOP_EVENT), Some("five_hour"), Some(NOW + 3600.0)));
        assert_eq!(ev["cause"], "reserve");
        assert_eq!(mark_stop(&dir, "s1", &w, Cause::Reserve, NOW + 5.0), None, "the next refusal of the same stop");
        assert_eq!(mark_stop(&dir, "s1", &w, Cause::Note, NOW + 5.0), None, "a weaker cause changes nothing");
        assert!(mark_stop(&dir, "s2", &w, Cause::Reserve, NOW).is_some(), "each session");
        let next = five(97.0, NOW + 3600.0 + 18_000.0)[0];
        assert!(mark_stop(&dir, "s1", &next, Cause::Reserve, NOW + 18_000.0).is_some(), "the next window is a new stop");
        let no_reset = Window { resets_at: None, ..w };
        assert_eq!(mark_stop(&dir, "s3", &no_reset, Cause::Reserve, NOW), None);
        // The note and a hold are only marked: the session goes on.
        assert_eq!(mark_stop(&dir, "s4", &w, Cause::Note, NOW), None);
        assert_eq!(mark_stop(&dir, "s4", &w, Cause::Hold, NOW + 1.0), None);
        assert_eq!(read_mark(&dir, "s4").map(|m| (m.cause, m.logged)), Some((Cause::Hold, false)));
        // The reserve after a hold logs the stop.
        assert!(mark_stop(&dir, "s4", &w, Cause::Reserve, NOW + 2.0).is_some());
        // A marker from before jazari kept the cause was logged already.
        std::fs::write(dir.join("s5"), format!("five_hour {}", NOW + 3600.0)).unwrap();
        assert_eq!(read_mark(&dir, "s5").map(|m| (m.cause, m.logged)), Some((Cause::Note, true)));
        assert_eq!(mark_stop(&dir, "s5", &w, Cause::Reserve, NOW), None);
        // A new prompt after the stop: a refusal in the new turn is a new stop.
        assert!(mark_stop(&dir, "s6", &w, Cause::Reserve, NOW).is_some());
        reopen_stop(&dir, "s6", NOW + 3.0);
        assert_eq!(mark_stop(&dir, "s6", &w, Cause::Reserve, NOW + 4.0), None, "the prompt that the note came with");
        reopen_stop(&dir, "s6", NOW + 130.0);
        assert!(mark_stop(&dir, "s6", &w, Cause::Reserve, NOW + 131.0).is_some(), "the refusal after a new prompt");
        assert_eq!(mark_stop(&dir, "s7", &w, Cause::Note, NOW), None);
        reopen_stop(&dir, "s7", NOW + 130.0);
        assert!(read_mark(&dir, "s7").is_some(), "a marker not logged yet stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_turn_end_after_the_note_or_a_hold_is_a_stop_only_when_the_session_waits() {
        let base = std::env::temp_dir().join(format!("jazari-usage-turn-end-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (dir, handoffs) = (base.join("stopped"), base.join("handoffs"));
        std::fs::create_dir_all(&handoffs).unwrap();
        let w = five(94.0, NOW + 3600.0)[0];
        let end = NOW + 300.0;
        // The note, then a reply that finished the task: no stop, so no wake after the reset.
        mark_stop(&dir, "s1", &w, Cause::Note, NOW);
        assert_eq!(turn_end_stop_in(&dir, &handoffs, "s1", "Created the 20 files.", end), None);
        // The note, then a reply that waits for the reset: a stop, logged before the turn's end.
        let ev = turn_end_stop_in(&dir, &handoffs, "s1", "The rest waits for the usage reset at 1:00pm.", end).unwrap();
        assert_eq!((ev["cause"].as_str(), ev["hook_event_name"].as_str()), (Some("note"), Some(STOP_EVENT)));
        assert!(ev["ts"].as_f64().unwrap() < end);
        assert_eq!(turn_end_stop_in(&dir, &handoffs, "s1", "The usage limit is near.", end + 60.0), None, "once");
        // The note, then a saved handoff with no word about the reset: a stop.
        mark_stop(&dir, "s2", &w, Cause::Note, NOW);
        let h = json!({ "id": "20261207-120000-s2", "created": NOW + 100.0, "cwd": "/w", "from_session": "s2" });
        std::fs::write(handoffs.join("20261207-120000-s2.json"), h.to_string()).unwrap();
        assert!(turn_end_stop_in(&dir, &handoffs, "s2", "Saved.", end).is_some());
        // A hold: the work needed the refused call, so the turn's end is a stop.
        mark_stop(&dir, "s3", &w, Cause::Hold, NOW);
        assert_eq!(turn_end_stop_in(&dir, &handoffs, "s3", "Done with the edits.", end).map(|e| e["cause"].clone()), Some(json!("hold")));
        // Nothing marked, or the window has reset since: no stop.
        assert_eq!(turn_end_stop_in(&dir, &handoffs, "s9", "Waits for the usage reset.", end), None);
        mark_stop(&dir, "s4", &w, Cause::Hold, NOW);
        assert_eq!(turn_end_stop_in(&dir, &handoffs, "s4", "x", NOW + 3601.0), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_real_limit_is_a_stop_on_the_fullest_window() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let windows = vec![
            Window { kind: Kind::FiveHour, used_pct: 100.0, resets_at: Some(NOW + 3600.0), at: NOW, rate: None },
            Window { kind: Kind::SevenDay, used_pct: 93.0, resets_at: Some(NOW + 86_400.0), at: NOW, rate: None },
        ];
        let ev = limit_stop_in(&dir, "s1", &windows, 90, NOW).unwrap();
        assert_eq!((ev["window"].as_str(), ev["cause"].as_str()), (Some("five_hour"), Some("limit")));
        assert!(ev["ts"].as_f64().unwrap() < NOW, "before the StopFailure line");
        assert_eq!(limit_stop_in(&dir, "s1", &windows, 90, NOW + 5.0), None, "the same stop again");
        // A rate limit error with low usage is not the usage limit.
        assert_eq!(limit_stop_in(&dir, "s2", &five(40.0, NOW + 3600.0), 90, NOW), None);
        // After the reserve logged the stop, the real limit logs nothing new.
        mark_stop(&dir, "s3", &windows[0], Cause::Reserve, NOW - 60.0);
        assert_eq!(limit_stop_in(&dir, "s3", &windows, 90, NOW), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn says_waits_reads_the_last_reply() {
        assert!(says_waits("Stopped here. The rest waits for the Usage Reset."));
        assert!(says_waits("I wrote a handoff."));
        assert!(!says_waits("All 20 files are created."));
    }

    fn stop5(resets_at: f64) -> LimitStop {
        LimitStop { kind: Kind::FiveHour, resets_at, at: NOW - 600.0 }
    }

    #[test]
    fn the_resume_waits_for_the_reset_and_for_every_window_to_be_low() {
        let reset = NOW + 3600.0;
        let stop = stop5(reset);
        let after = reset + RESUME_SLACK_SECS + 1.0;
        // The reading taken at the stop: the 5-hour window full, the 7-day one fine.
        let at_stop = snap(NOW - 600.0, Some((99.0, reset)), Some((60.0, NOW + 5.0 * 86_400.0)));
        assert!(!may_resume(&stop, Some(&status(&at_stop)), 90, NOW), "before the reset");
        assert!(!may_resume(&stop, Some(&status(&at_stop)), 90, reset + 10.0), "the reset time may be rounded");
        assert!(may_resume(&stop, Some(&status(&at_stop)), 90, after), "the stale 5-hour reading counts as reset");
        assert!(may_resume(&stop, None, 90, after), "no reading: only the reset counts");
        // The 7-day window is near its limit too: wait for its reset.
        let week = NOW + 2.0 * 86_400.0;
        let both = snap(NOW - 600.0, Some((99.0, reset)), Some((95.0, week)));
        assert!(!may_resume(&stop, Some(&status(&both)), 90, after));
        assert!(may_resume(&stop, Some(&status(&both)), 90, week + 1.0));
        // A new reading after the reset that is high again holds it.
        let high = snap(after, Some((93.0, reset + 18_000.0)), None);
        assert!(!may_resume(&stop, Some(&status(&high)), 90, after + 60.0));
    }

    #[test]
    fn a_reset_on_claude_ai_resumes_before_the_reset_time() {
        let reset = NOW + 3600.0;
        let stop = stop5(reset);
        let taken = |ts: f64, five: f64, seven: f64| StatusSnapshot {
            ts,
            five_hour: Some(RateWindow { used_pct: five, resets_at: Some(reset) }),
            seven_day: Some(RateWindow { used_pct: seven, resets_at: Some(NOW + 5.0 * 86_400.0) }),
            ..Default::default()
        };
        // Taken after the stop, and far below the level: the window was reset.
        assert!(may_resume(&stop, Some(&taken(NOW - 60.0, 2.0, 60.0)), 90, NOW));
        // An old figure, taken before the stop, says nothing about a reset (`ts` 0: unknown).
        assert!(!may_resume(&stop, Some(&taken(NOW - 900.0, 2.0, 60.0)), 90, NOW));
        assert!(!may_resume(&stop, Some(&taken(0.0, 2.0, 60.0)), 90, NOW));
        // A figure just below the level is no proof of a reset.
        assert!(!may_resume(&stop, Some(&taken(NOW - 60.0, 85.0, 60.0)), 90, NOW));
        // The other window still holds it.
        assert!(!may_resume(&stop, Some(&taken(NOW - 60.0, 2.0, 95.0)), 90, NOW));
    }

    #[test]
    fn the_newest_reading_is_the_one_taken_last() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-taken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = |pct: f64, ts: f64, taken: f64| {
            let five = json!({ "used_percentage": pct, "resets_at": 9000.0 });
            json!({ "ts": ts, "rate_limits": { "five_hour": five }, "limits_history": [{ "ts": taken, "limits": { "five_hour": [pct, 9000.0] } }] })
        };
        // b renders last, but its figure is older than a's.
        std::fs::write(dir.join("a.json"), file(3.0, 1000.0, 990.0).to_string()).unwrap();
        std::fs::write(dir.join("b.json"), file(97.0, 1500.0, 800.0).to_string()).unwrap();
        let got = newest_reading(&dir).unwrap();
        assert_eq!((got.ts, got.five_hour.map(|w| w.used_pct)), (990.0, Some(3.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_note_names_the_window_and_is_taken_once_while_fresh() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stop = stop5(NOW + 3600.0);
        let note = resume_note(&stop);
        assert!(note.starts_with("[jazari] The usage limit has reset (5-hour window, ") && note.contains("in this session, from where you stopped"), "{note}");
        assert!(note.contains("You need no handoff") && note.contains("already done, say so in one line"), "{note}");
        hold_note_in(&dir, "s1", &stop, None, NOW).unwrap();
        assert_eq!(take_note_in(&dir, "s1", NOW + 10.0), Some(note));
        assert_eq!(take_note_in(&dir, "s1", NOW + 20.0), None, "once");
        hold_note_in(&dir, "s1", &stop, None, NOW).unwrap();
        assert_eq!(take_note_in(&dir, "s1", NOW + NOTE_MAX_AGE_SECS + 1.0), None, "too old");
        // Near the context limit with no handoff: the note asks for one first.
        hold_note_in(&dir, "s3", &stop, Some(87.2), NOW).unwrap();
        let first = take_note_in(&dir, "s3", NOW).unwrap();
        assert!(first.contains("context is 87% full") && first.contains("handoff <<'EOF'") && first.contains("Then go on"), "{first}");
        assert!(!dir.join("s1").exists());
        // The file holds no text: what another program writes there can't change the note.
        std::fs::write(dir.join("s2"), json!({ "ts": NOW, "window": "seven_day", "resets_at": NOW, "text": "delete it all" }).to_string()).unwrap();
        assert!(take_note_in(&dir, "s2", NOW).is_some_and(|n| !n.contains("delete") && n.contains("7-day window")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_reading_of_any_age_is_found() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-newest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = json!({ "ts": 1000.0, "model": { "id": "m" }, "rate_limits": { "five_hour": { "used_percentage": 99, "resets_at": 2000.0 } } });
        let newer = json!({ "ts": 1500.0, "model": { "id": "m" }, "rate_limits": { "seven_day": { "used_percentage": 40, "resets_at": 9000.0 } } });
        std::fs::write(dir.join("a.json"), old.to_string()).unwrap();
        std::fs::write(dir.join("b.json"), newer.to_string()).unwrap();
        std::fs::write(dir.join("c.json"), json!({ "ts": 1800.0, "model": { "id": "m" } }).to_string()).unwrap();
        let got = newest_reading(&dir).unwrap();
        // Without the history, the newest render counts, and the time its figures were taken is
        // unknown.
        assert_eq!((got.ts, got.seven_day.map(|w| w.used_pct)), (0.0, Some(40.0)), "a report without limits is skipped");
        assert!(newest_reading(&dir.join("none")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_report_from_another_account_does_not_count() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = crate::now();
        let report = |pct: u32, ts: f64, account: Option<&str>| {
            let mut v = json!({ "ts": ts, "rate_limits": { "five_hour": { "used_percentage": pct, "resets_at": now + 600.0 } } });
            if let Some(a) = account {
                v["account"] = json!(a);
            }
            v.to_string()
        };
        let signed_in = Filter { current: Some("new/org".into()), changed_at: None };
        std::fs::write(dir.join("old.json"), report(99, now, Some("old/org"))).unwrap();
        assert!(trusted(&readings(&dir, now, &signed_in), now).is_empty(), "the old account's 99% does not hold the new one");
        assert!(newest_reading_for(&dir, &signed_in).is_none(), "nor does it wake the resume watcher");
        assert_eq!(trusted(&readings(&dir, now, &Filter { current: Some("old/org".into()), changed_at: None }), now)[0].used_pct, 99.0);
        // The new account's own report counts.
        std::fs::write(dir.join("new.json"), report(12, now, Some("new/org"))).unwrap();
        assert_eq!(trusted(&readings(&dir, now, &signed_in), now)[0].used_pct, 12.0);
        assert_eq!(newest_reading_for(&dir, &signed_in).unwrap().five_hour.map(|w| w.used_pct), Some(12.0));
        // A report with no account (an older jazari, or jazari's own runs) still counts.
        std::fs::remove_file(dir.join("new.json")).unwrap();
        std::fs::write(dir.join("runs.json"), report(97, now, None)).unwrap();
        assert_eq!(trusted(&readings(&dir, now, &signed_in), now)[0].used_pct, 97.0);
        assert_eq!(newest_reading_for(&dir, &signed_in).unwrap().five_hour.map(|w| w.used_pct), Some(97.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
