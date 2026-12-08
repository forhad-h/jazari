//! Desk hours: the hours when the founder works at the desk, on office days.
//!
//! On the founder's own Claude account ("mine"), jazari starts no new work in desk hours. Only
//! urgent work can start then, and only up to [`URGENT_5H_PCT`] of the 5-hour window. Outside desk hours, jazari
//! works up to [`NIGHT_PCT`] of each usage window. The rest stays for help chat, Telegram replies
//! and jazari's own model calls. jazari also times its night work so that the 5-hour window
//! resets at about desk start, and it keeps enough of the 7-day window for the office days that
//! are left before that window resets. The share for one office day is learned from the
//! founder's own past use in desk hours ([`Tracker`]).
//!
//! An override lets jazari work in desk hours too, until a set time or always. Then only
//! [`NIGHT_PCT`] and jazari's own token caps limit the work.
//!
//! The time math here takes `now` as unix seconds and never reads the clock.

use super::limits::{Limits, Window};
use super::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The percent of each window at which jazari's work stops outside desk hours.
pub const NIGHT_PCT: f64 = 95.0;
/// The percent of the 5-hour window at which urgent work stops in desk hours. The rest of the
/// window is the founder's.
pub const URGENT_5H_PCT: f64 = 30.0;
const DAY: f64 = 86_400.0;
const FIVE_HOURS: f64 = 5.0 * 3600.0;
const SEVEN_DAYS: f64 = 7.0 * DAY;
/// A 5-hour window that resets at most this long after desk start still counts as lined up.
const LINE_UP_SLACK: f64 = 15.0 * 60.0;
/// How long a new task is expected to run. A window that resets in this time can be opened again
/// by the task itself.
const RUN_GUESS: f64 = 30.0 * 60.0;
/// The share of the 7-day window kept for one office day while there is too little history.
pub const DEFAULT_PER_DAY: f64 = 15.0;
/// Office days measured before the estimate uses them.
const MIN_DAYS: usize = 5;
/// How many of the newest office days the estimate reads.
const KEEP_DAYS: usize = 30;
/// The estimate is this percentile of the measured days...
const QUANTILE: f64 = 0.9;
/// ...plus this many points.
const MARGIN: f64 = 3.0;
const SETTINGS_KEY: &str = "desk_hours";
const TRACKER_KEY: &str = "desk:tracker";
const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Whether jazari may work in desk hours.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Override {
    #[default]
    Off,
    /// Until this unix time; after it, desk hours count again.
    Until(f64),
    Always,
}

/// The desk-hours setting (`jazari.desk_hours` in `settings.json`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Desk {
    pub on: bool,
    /// Minutes after local midnight.
    pub start: u32,
    /// Minutes after local midnight. An end at or before the start is on the next day.
    pub end: u32,
    /// The local time's offset from UTC, in minutes.
    pub offset: i32,
    /// The office days, Sunday first.
    pub days: [bool; 7],
    pub over: Override,
}

impl Default for Desk {
    /// Off; when it is turned on, 09:00 to 18:00 at UTC+6, Sunday to Thursday.
    fn default() -> Desk {
        Desk { on: false, start: 9 * 60, end: 18 * 60, offset: 6 * 60, days: [true, true, true, true, true, false, false], over: Override::Off }
    }
}

/// The states that the Settings view steps through.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Off,
    On,
    /// On, with an override until today's desk hours end.
    Today,
    /// On, with an override that does not end.
    Always,
}

impl Step {
    pub fn next(self) -> Step {
        match self {
            Step::Off => Step::On,
            Step::On => Step::Today,
            Step::Today => Step::Always,
            Step::Always => Step::Off,
        }
    }
}

fn weekday(day: i64) -> usize {
    // 1970-01-01, day 0, was a Thursday.
    (day + 4).rem_euclid(7) as usize
}

fn clock_text(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

impl Desk {
    pub fn from_settings(v: &Value) -> Desk {
        let d = Desk::default();
        let time = |k: &str, or: u32| v[k].as_str().and_then(|s| parse_time(s).ok()).unwrap_or(or);
        let days = v["days"].as_str().and_then(|s| parse_days(s).ok()).unwrap_or(d.days);
        let over = match &v["override"] {
            Value::String(s) if s == "always" => Override::Always,
            Value::Number(n) => n.as_f64().map_or(Override::Off, Override::Until),
            _ => Override::Off,
        };
        Desk {
            on: v["on"].as_bool().unwrap_or(false),
            start: time("start", d.start),
            end: time("end", d.end),
            offset: v["utc_offset"].as_str().and_then(|s| parse_offset(s).ok()).unwrap_or(d.offset),
            days,
            over,
        }
    }

    pub fn settings_json(&self) -> Value {
        let over = match self.over {
            Override::Off => Value::from("off"),
            Override::Until(t) => Value::from(t.round()),
            Override::Always => Value::from("always"),
        };
        json!({
            "on": self.on,
            "start": clock_text(self.start),
            "end": clock_text(self.end),
            "utc_offset": format!("{}{}:{:02}", if self.offset < 0 { '-' } else { '+' }, self.offset.abs() / 60, self.offset.abs() % 60),
            "days": self.days_text().to_ascii_lowercase(),
            "override": over,
        })
    }

    /// Puts this setting into the `jazari` settings object, at the key that [`settings`] reads.
    pub fn write_to(&self, j: &mut Value) {
        j[SETTINGS_KEY] = self.settings_json();
    }

    fn day_of(&self, t: f64) -> i64 {
        ((t + f64::from(self.offset) * 60.0) / DAY).floor() as i64
    }

    /// The desk hours that start on local day `day`, or None on a day off.
    fn period(&self, day: i64) -> Option<(f64, f64)> {
        if !self.days[weekday(day)] {
            return None;
        }
        let end = if self.end > self.start { self.end } else { self.end + 24 * 60 };
        let midnight = day as f64 * DAY - f64::from(self.offset) * 60.0;
        Some((midnight + f64::from(self.start) * 60.0, midnight + f64::from(end) * 60.0))
    }

    /// The desk hours that `now` is in: their start and end.
    pub fn current(&self, now: f64) -> Option<(f64, f64)> {
        let d = self.day_of(now);
        [d - 1, d].into_iter().filter_map(|d| self.period(d)).find(|(s, e)| *s <= now && now < *e)
    }

    /// The next desk hours that start after `now`.
    pub fn next(&self, now: f64) -> Option<(f64, f64)> {
        let d = self.day_of(now);
        (d..d + 9).filter_map(|d| self.period(d)).find(|(s, _)| *s > now)
    }

    /// The office days between `now` and `until`. A day that is only partly in that time counts
    /// as the part of its desk hours that is in it.
    pub fn office_days(&self, now: f64, until: f64) -> f64 {
        (self.day_of(now) - 1..=self.day_of(until))
            .filter_map(|d| self.period(d))
            .map(|(s, e)| (e.min(until) - s.max(now)).max(0.0) / (e - s))
            .sum()
    }

    /// The override's end while it is active: `Some(None)` when it does not end.
    pub fn overridden(&self, now: f64) -> Option<Option<f64>> {
        match self.over {
            Override::Always => Some(None),
            Override::Until(t) if t > now => Some(Some(t)),
            _ => None,
        }
    }

    /// The end of today's desk hours, or of the next ones when today has none left.
    pub fn today_end(&self, now: f64) -> f64 {
        self.current(now).or_else(|| self.next(now)).map_or(now + DAY, |p| p.1)
    }

    /// A time in the desk's own time zone: `18:00` today, `Sun 18:00` on another day.
    pub fn at(&self, t: f64, now: f64) -> String {
        let minutes = ((t + f64::from(self.offset) * 60.0) / 60.0).floor() as i64;
        let hhmm = clock_text(minutes.rem_euclid(24 * 60) as u32);
        if self.day_of(t) == self.day_of(now) { hhmm } else { format!("{} {hhmm}", DAY_NAMES[weekday(self.day_of(t))]) }
    }

    /// `UTC+6`, `UTC+5:30`, `UTC-3` or `UTC`.
    pub fn zone(&self) -> String {
        let (sign, m) = if self.offset < 0 { ('-', -self.offset) } else { ('+', self.offset) };
        match (m / 60, m % 60) {
            (0, 0) => "UTC".into(),
            (h, 0) => format!("UTC{sign}{h}"),
            (h, mm) => format!("UTC{sign}{h}:{mm:02}"),
        }
    }

    /// `09:00–18:00 (UTC+6)`.
    pub fn hours(&self) -> String {
        format!("{}–{} ({})", clock_text(self.start), clock_text(self.end), self.zone())
    }

    /// `Sun-Thu`, a list such as `Mon,Wed`, or `every day`.
    fn days_text(&self) -> String {
        let n = self.days.iter().filter(|d| **d).count();
        if n == 7 {
            return "Sun-Sat".into();
        }
        let starts: Vec<usize> = (0..7).filter(|&i| self.days[i] && !self.days[(i + 6) % 7]).collect();
        match starts.as_slice() {
            [s] if n > 1 => format!("{}-{}", DAY_NAMES[*s], DAY_NAMES[(s + n - 1) % 7]),
            _ => (0..7).filter(|&i| self.days[i]).map(|i| DAY_NAMES[i]).collect::<Vec<_>>().join(","),
        }
    }

    /// `09:00–18:00 (UTC+6), Sun–Thu`.
    pub fn describe(&self) -> String {
        format!("{}, {}", self.hours(), self.days_text().replace('-', "–"))
    }

    /// The setting in one line: `off`, the hours, and the override when it is active.
    pub fn label(&self, now: f64) -> String {
        if !self.on {
            return "off".into();
        }
        match self.overridden(now) {
            None => self.describe(),
            Some(None) => format!("{}, overridden", self.describe()),
            Some(Some(t)) => format!("{}, overridden until {}", self.describe(), self.at(t, now)),
        }
    }

    /// The setting in a few words, for the Settings view: `on, 09:00–18:00`, or the override.
    pub fn short(&self, now: f64) -> String {
        match (self.on, self.overridden(now)) {
            (false, _) => "off".into(),
            (true, None) => format!("on, {}–{}", clock_text(self.start), clock_text(self.end)),
            (true, Some(Some(t))) => format!("overridden until {}", self.at(t, now)),
            (true, Some(None)) => "overridden, no end".into(),
        }
    }

    pub fn step(&self, now: f64) -> Step {
        match (self.on, self.overridden(now)) {
            (false, _) => Step::Off,
            (true, None) => Step::On,
            (true, Some(Some(_))) => Step::Today,
            (true, Some(None)) => Step::Always,
        }
    }

    pub fn with_step(self, step: Step, now: f64) -> Desk {
        let (on, over) = match step {
            Step::Off => (false, Override::Off),
            Step::On => (true, Override::Off),
            Step::Today => (true, Override::Until(self.today_end(now))),
            Step::Always => (true, Override::Always),
        };
        Desk { on, over, ..self }
    }
}

/// Reads `9`, `09:00` or `9:30` as minutes after midnight.
pub fn parse_time(s: &str) -> anyhow::Result<u32> {
    let bad = || anyhow::anyhow!("expected a time such as 09:00, got {s}");
    let (h, m) = s.trim().split_once(':').unwrap_or((s.trim(), "0"));
    let (h, m): (u32, u32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    anyhow::ensure!(h < 24 && m < 60, bad());
    Ok(h * 60 + m)
}

/// Reads an offset from UTC such as `+6`, `UTC+6`, `+06:00`, `5:30` or `-3`, in minutes. It must
/// be in steps of 15 minutes, from -12:00 to +14:00.
pub fn parse_offset(s: &str) -> anyhow::Result<i32> {
    let bad = || anyhow::anyhow!("expected an offset from UTC such as +6 or +5:30, got {s}");
    let t = s.trim().trim_start_matches("UTC").trim_start_matches("GMT").trim();
    let (sign, rest) = match t.chars().next() {
        Some('-') => (-1, &t[1..]),
        Some('+') => (1, &t[1..]),
        _ => (1, t),
    };
    let (h, m) = rest.split_once(':').unwrap_or((rest, "0"));
    let (h, m): (i32, i32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    let minutes = sign * (h * 60 + m);
    anyhow::ensure!((0..60).contains(&m) && m % 15 == 0 && (-12 * 60..=14 * 60).contains(&minutes), bad());
    Ok(minutes)
}

fn day_index(s: &str) -> Option<usize> {
    let s = s.trim().to_ascii_lowercase();
    let short = s.get(..3)?;
    DAY_NAMES.iter().position(|d| d.eq_ignore_ascii_case(short))
}

/// Reads office days such as `sun-thu`, `mon,wed,fri` or `fri-sun`. A range can go past Saturday.
pub fn parse_days(s: &str) -> anyhow::Result<[bool; 7]> {
    let bad = || anyhow::anyhow!("expected days such as sun-thu or mon,wed,fri, got {s}");
    let mut out = [false; 7];
    for part in s.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let (a, b) = (day_index(a).ok_or_else(bad)?, day_index(b).ok_or_else(bad)?);
        let mut i = a;
        loop {
            out[i] = true;
            if i == b {
                break;
            }
            i = (i + 1) % 7;
        }
    }
    Ok(out)
}

/// What desk hours allow on the founder's own account now.
#[derive(Clone, Debug, PartialEq)]
pub struct Ceiling {
    /// The percent of each window at which work stops.
    pub stop_5h: f64,
    pub stop_7d: f64,
    /// The end of a stop's reason, after `5-hour usage is 96%`: for example `, and 5% is kept for
    /// chat and replies`.
    pub why_5h: String,
    pub why_7d: String,
    /// When the 7-day stop can move: the end of the current or next desk hours, or the end of
    /// the override.
    pub recheck: f64,
    /// New work that is not urgent waits until this time, for this reason.
    pub hold: Option<(f64, String)>,
    /// One line on what desk hours do now, for `/limits`.
    pub line: String,
}

/// What desk hours allow now, from the setting, the last reading of the founder's account, the
/// estimated share of the 7-day window for one office day, and the plan's reserve for the 5-hour
/// and 7-day windows. None when desk hours are off: then nothing changes.
///
/// - With the override active: up to [`NIGHT_PCT`] of each window, at any hour.
/// - In desk hours on an office day: only urgent work starts. It stops at [`URGENT_5H_PCT`] of the
///   5-hour window, and at the plan's reserve or the 7-day share of the 7-day window.
/// - Outside desk hours: up to [`NIGHT_PCT`] of the 5-hour window. Of the 7-day window, up to
///   [`NIGHT_PCT`] or less, so that the office days before its reset keep their share.
/// - A 5-hour window that would still be open at desk start + [`LINE_UP_SLACK`] gets no new
///   work. That rule also holds a start when no window is open and a new one would reach desk
///   start, and when the open window resets within [`RUN_GUESS`] and the task can open the next one.
pub fn ceiling(desk: &Desk, now: f64, l: &Limits, per_day: f64, reserve: (f64, f64)) -> Option<Ceiling> {
    if !desk.on {
        return None;
    }
    let top = format!(", and {:.0}% is kept for chat and replies", 100.0 - NIGHT_PCT);
    if let Some(until) = desk.overridden(now) {
        let when = until.map_or(String::new(), |t| format!(" until {}", desk.at(t, now)));
        return Some(Ceiling {
            stop_5h: NIGHT_PCT,
            stop_7d: NIGHT_PCT,
            why_5h: top.clone(),
            why_7d: top,
            recheck: until.unwrap_or(now + DAY),
            hold: None,
            line: format!("Desk hours {} are overridden{when}: jazari works in desk hours too, up to {NIGHT_PCT:.0}% of each window.", desk.describe()),
        });
    }
    let reset_7d = l.seven_day.filter(|w| w.resets_at > now).map(|w| w.resets_at);
    let days = desk.office_days(now, reset_7d.unwrap_or(now + SEVEN_DAYS));
    let kept = (per_day * days).min(100.0);
    let n = days.ceil() as usize;
    let kept_days = format!(", and {kept:.0}% is kept for your {n} office day{} before the 7-day window resets", if n == 1 { "" } else { "s" });
    let recheck = desk.today_end(now);
    Some(match desk.current(now) {
        Some((_, end)) => {
            let plan_7d = 100.0 - reserve.1;
            let (stop_7d, why_7d) = if 100.0 - kept < plan_7d { (100.0 - kept, kept_days) } else { (plan_7d, format!(", and {:.0}% is kept for you in desk hours", reserve.1)) };
            let after = desk.at(end, now);
            Ceiling {
                stop_5h: URGENT_5H_PCT,
                stop_7d,
                why_5h: format!("; in desk hours urgent work stops at {URGENT_5H_PCT:.0}%"),
                why_7d,
                recheck,
                hold: Some((end, format!("desk hours {}: new work starts after {after}", desk.hours()))),
                line: format!("Desk hours {}: now only urgent work starts on your own account, until {after}.", desk.describe()),
            }
        }
        None => {
            let (stop_7d, why_7d) = if 100.0 - kept < NIGHT_PCT { (100.0 - kept, kept_days) } else { (NIGHT_PCT, top.clone()) };
            let hold = line_up(desk, now, l);
            let mut line = format!(
                "Desk hours {}: outside them, jazari works up to {NIGHT_PCT:.0}% of the 5-hour window and {stop_7d:.0}% of the 7-day window.",
                desk.describe()
            );
            if stop_7d < NIGHT_PCT {
                line.push_str(&format!(" It keeps 7-day room for {n} office day{}.", if n == 1 { "" } else { "s" }));
            }
            if let Some((_, why)) = &hold {
                line.push_str(&format!(" Now {why}."));
            }
            Ceiling { stop_5h: NIGHT_PCT, stop_7d, why_5h: top, why_7d, recheck, hold, line }
        }
    })
}

/// A hold when new work now would leave the 5-hour window open at the next desk start.
fn line_up(desk: &Desk, now: f64, l: &Limits) -> Option<(f64, String)> {
    let (start, end) = desk.next(now)?;
    let limit = start + LINE_UP_SLACK;
    let spans = match l.five_hour.filter(|w| w.resets_at > now) {
        Some(w) => w.resets_at > limit || (w.resets_at <= now + RUN_GUESS && w.resets_at + FIVE_HOURS > limit),
        None => now + FIVE_HOURS > limit,
    };
    spans.then(|| {
        let why = format!("the 5-hour window is kept fresh for desk hours at {} ({}): new work starts after {}", desk.at(start, now), desk.zone(), desk.at(end, now));
        (end, why)
    })
}

/// The share of the 7-day window to keep for one office day, from the founder's measured office
/// days (newest last), and what it is based on. A high percentile is used, so that a busy day is
/// covered. With fewer than [`MIN_DAYS`] days, [`DEFAULT_PER_DAY`].
pub fn estimate(days: &[f64]) -> (f64, String) {
    if days.len() < MIN_DAYS {
        return (DEFAULT_PER_DAY, format!("the default, because only {} of {MIN_DAYS} office days are measured", days.len()));
    }
    let mut v: Vec<f64> = days.iter().rev().take(KEEP_DAYS).copied().collect();
    v.sort_by(f64::total_cmp);
    let rank = ((QUANTILE * v.len() as f64).ceil() as usize).clamp(1, v.len());
    let pct = (v[rank - 1] + MARGIN).clamp(2.0, 50.0);
    (pct, format!("the 90th percentile of your last {} office days, plus {MARGIN:.0} points", v.len()))
}

/// Measures the founder's use of the 7-day window in each office day's desk hours, from the
/// readings that jazari sees: its own runs on the founder's account, and the status line of the
/// founder's sessions. Within one window the use only grows, so the highest reading is the newest.
/// A day counts only when a reading showed new use, and not when the override was on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracker {
    /// The local day of the desk hours being measured.
    day: Option<i64>,
    /// Use in earlier 7-day windows of the same desk hours.
    done: f64,
    /// The window's use when the measurement started, its highest use since, and its reset time.
    low: f64,
    high: f64,
    reset: Option<f64>,
    used: bool,
    overridden: bool,
    /// The highest reading outside desk hours, and its window's reset: where the next desk hours
    /// start from.
    before: Option<(f64, f64)>,
    /// The measured office days, newest last.
    pub days: Vec<f64>,
}

/// Two reset times of the same window. The reported reset can move by a few seconds.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 3600.0
}

impl Tracker {
    pub fn observe(&mut self, desk: &Desk, readings: &[Window], now: f64) {
        if !desk.on {
            return;
        }
        let cur = desk.current(now);
        let cur_day = cur.map(|(s, _)| desk.day_of(s));
        if self.day.is_some() && self.day != cur_day {
            self.finish();
        }
        let readings = readings.iter().filter(|w| w.resets_at > now);
        let Some((start, _)) = cur else {
            for w in readings {
                self.before = match self.before {
                    Some((p, r)) if same(r, w.resets_at) => Some((p.max(w.used_pct), r)),
                    Some((_, r)) if r > w.resets_at => self.before,
                    _ => Some((w.used_pct, w.resets_at)),
                };
            }
            return;
        };
        if self.day.is_none() {
            self.day = cur_day;
            (self.done, self.used, self.overridden, self.reset) = (0.0, false, false, None);
            if let Some((p, r)) = self.before.take().filter(|(_, r)| *r > start) {
                (self.low, self.high, self.reset) = (p, p, Some(r));
            }
        }
        if desk.overridden(now).is_some() {
            self.overridden = true;
        }
        for w in readings {
            match self.reset {
                None => (self.low, self.high, self.reset) = (w.used_pct, w.used_pct, Some(w.resets_at)),
                Some(r) if same(r, w.resets_at) => {
                    if w.used_pct > self.high {
                        (self.high, self.used) = (w.used_pct, true);
                    }
                }
                // A new window: the old one's use is done, and the new one started from zero.
                Some(r) if w.resets_at > r => {
                    self.done += (self.high - self.low).max(0.0);
                    (self.low, self.high, self.reset) = (0.0, w.used_pct, Some(w.resets_at));
                    self.used |= w.used_pct > 0.0;
                }
                // A reading of an older window is out of date.
                Some(_) => {}
            }
        }
    }

    fn finish(&mut self) {
        if self.used && !self.overridden {
            self.days.push(self.done + (self.high - self.low).max(0.0));
            let extra = self.days.len().saturating_sub(KEEP_DAYS);
            self.days.drain(..extra);
        }
        self.before = self.reset.map(|r| (self.high, r));
        (self.day, self.done, self.low, self.high, self.reset, self.used, self.overridden) = (None, 0.0, 0.0, 0.0, None, false, false);
    }
}

pub fn tracker(store: &Store) -> Tracker {
    store.get(TRACKER_KEY).ok().flatten().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// [`Tracker::observe`] on the tracker in the store.
pub fn observe(store: &Store, desk: &Desk, readings: &[Window], now: f64) -> anyhow::Result<()> {
    let mut t = tracker(store);
    let old = t.clone();
    t.observe(desk, readings, now);
    if t != old {
        store.put(TRACKER_KEY, &serde_json::to_string(&t)?)?;
    }
    Ok(())
}

/// [`estimate`] from the measured days in the store.
pub fn per_day(store: &Store) -> (f64, String) {
    estimate(&tracker(store).days)
}

/// The newest status line report of the founder's sessions: its windows, when the figures were
/// taken, and the account it belongs to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub limits: Limits,
    pub ts: f64,
    pub account: Option<String>,
}

/// The newest status line report. [`crate::usage_guard::newest_reading`] keeps only reports of
/// the account that is signed in now ([`crate::account::Filter`]), so the report's account is
/// that one.
#[cfg(not(test))]
pub fn founder_seen() -> Option<Seen> {
    let snap = crate::usage_guard::newest_reading(&crate::statusline::status_dir())?;
    let window = |r: Option<crate::model::RateWindow>| r.and_then(|r| Some(Window { used_pct: r.used_pct, resets_at: r.resets_at?, allowed: true }));
    let limits = Limits { five_hour: window(snap.five_hour), seven_day: window(snap.seven_day) };
    Some(Seen { limits, ts: snap.ts, account: crate::account::current() })
}

#[cfg(test)]
thread_local! {
    static TEST_SEEN: std::cell::RefCell<Option<Seen>> = const { std::cell::RefCell::new(None) };
}

/// The report that a test chose with [`set_seen_for_tests`]; none by default.
#[cfg(test)]
pub fn founder_seen() -> Option<Seen> {
    TEST_SEEN.with(|s| s.borrow().clone())
}

#[cfg(test)]
pub fn set_seen_for_tests(seen: Option<Seen>) {
    TEST_SEEN.with(|s| *s.borrow_mut() = seen);
}

fn account_key(token: &str) -> String {
    format!("desk:account:{token}")
}

/// jazari's own last reading on the founder's token (`own`), with the founder's status line
/// report (`seen`) where that report is newer. jazari doesn't run in desk hours, so its own
/// reading gets out of date while the founder works.
///
/// The report counts only when it belongs to the token's account. jazari knows that in two ways:
/// - The report's 7-day window is the same window as in jazari's own reading: it resets at the
///   same time. Then jazari remembers the report's account for this token.
/// - The report names the account that jazari remembered for this token, as
///   [`crate::account::Filter`] checks it.
///
/// Within one window, the higher use is the newer one, because use only grows until the reset.
/// A window that resets later is a newer window.
pub fn freshest(store: &Store, token: &str, own: &Limits, seen: Option<&Seen>, now: f64) -> Limits {
    let Some(seen) = seen else { return *own };
    let open = |w: Option<Window>| w.filter(|w| w.resets_at > now);
    let same_week = matches!((open(own.seven_day), open(seen.limits.seven_day)), (Some(a), Some(b)) if same(a.resets_at, b.resets_at));
    let key = account_key(token);
    let known = store.get(&key).ok().flatten();
    if same_week
        && let Some(account) = &seen.account
        && known.as_deref() != Some(account.as_str())
    {
        let _ = store.put(&key, account);
    }
    let named = seen.account.is_some() && known.is_some_and(|k| crate::account::Filter { current: Some(k), changed_at: None }.accepts(seen.account.as_deref(), seen.ts));
    if !same_week && !named {
        return *own;
    }
    let newer = |o: Option<Window>, s: Option<Window>| match (open(o), open(s)) {
        (Some(o), Some(s)) if same(o.resets_at, s.resets_at) => Some(Window { used_pct: o.used_pct.max(s.used_pct), ..o }),
        (Some(o), Some(s)) => Some(if s.resets_at > o.resets_at { s } else { o }),
        (None, Some(s)) => Some(s),
        _ => o,
    };
    Limits { five_hour: newer(own.five_hour, seen.limits.five_hour), seven_day: newer(own.seven_day, seen.limits.seven_day) }
}

/// The setting from `settings.json`.
#[cfg(not(test))]
pub fn settings() -> Desk {
    Desk::from_settings(&super::limits::jazari_settings()[SETTINGS_KEY])
}

#[cfg(test)]
thread_local! {
    static TEST_DESK: std::cell::Cell<Desk> = std::cell::Cell::new(Desk::default());
}

/// The setting that a test chose with [`set_for_tests`], so that a test never reads the real
/// settings file. Off by default.
#[cfg(test)]
pub fn settings() -> Desk {
    TEST_DESK.with(|d| d.get())
}

#[cfg(test)]
pub fn set_for_tests(desk: Desk) {
    TEST_DESK.with(|d| d.set(desk));
}

pub fn save(desk: &Desk) -> anyhow::Result<()> {
    let mut j = super::limits::jazari_settings();
    desk.write_to(&mut j);
    crate::settings::set("jazari", j)
}

/// The Settings view's step: saves the setting with the next state.
pub fn set_step(step: Step, now: f64) -> anyhow::Result<()> {
    save(&settings().with_step(step, now))
}

/// The options of `jazari build desk`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    pub state: Option<String>,
    pub hours: Option<String>,
    pub utc: Option<String>,
    pub days: Option<String>,
    pub override_: Option<String>,
}

impl Args {
    fn is_empty(&self) -> bool {
        *self == Args::default()
    }
}

/// The setting with the command's options applied.
pub fn apply(mut desk: Desk, a: &Args, now: f64) -> anyhow::Result<Desk> {
    if let Some(utc) = &a.utc {
        desk.offset = parse_offset(utc)?;
    }
    if let Some(hours) = &a.hours {
        let (s, e) = hours.split_once(['-', '–']).ok_or_else(|| anyhow::anyhow!("expected hours such as 09:00-18:00, got {hours}"))?;
        let (s, e) = (parse_time(s)?, parse_time(e)?);
        anyhow::ensure!(s != e, "the desk hours must not start and end at the same time");
        (desk.start, desk.end) = (s, e);
    }
    if let Some(days) = &a.days {
        desk.days = parse_days(days)?;
    }
    match a.state.as_deref().map(str::trim) {
        None => {}
        Some("on") => desk.on = true,
        Some("off") => (desk.on, desk.over) = (false, Override::Off),
        Some(s) => anyhow::bail!("expected on or off, got {s}"),
    }
    if let Some(o) = &a.override_ {
        desk.over = match o.trim() {
            "off" => Override::Off,
            "on" | "always" => Override::Always,
            "today" => Override::Until(desk.today_end(now)),
            t => {
                // A time such as 15:00: the next time the desk's clock shows it.
                let minutes = parse_time(t).map_err(|_| anyhow::anyhow!("expected today, on, off or a time such as 15:00, got {t}"))?;
                let midnight = desk.day_of(now) as f64 * DAY - f64::from(desk.offset) * 60.0;
                let at = midnight + f64::from(minutes) * 60.0;
                Override::Until(if at > now { at } else { at + DAY })
            }
        };
    }
    Ok(desk)
}

/// The setting and what it does now, for `jazari build desk`. `reading`: the last reading of the
/// founder's own account.
pub fn show(desk: &Desk, store: &Store, reading: &Limits, reserve: (f64, f64), now: f64) -> String {
    if !desk.on {
        return format!(
            "Desk hours: off. jazari keeps the plan's reserve for you at any hour.\nWhen they are on: {} (`jazari build desk on`).",
            desk.describe()
        );
    }
    let (per_day, basis) = per_day(store);
    let mut out = vec![format!("Desk hours: {}.", desk.label(now))];
    if let Some(c) = ceiling(desk, now, reading, per_day, reserve) {
        out.push(c.line);
    }
    out.push(format!("Your use per office day: about {per_day:.0}% of the 7-day window ({basis})."));
    out.join("\n")
}

/// `jazari build desk`: shows the setting, or changes it and then shows it.
pub fn command(store: &Store, a: Args, now: f64) -> anyhow::Result<String> {
    let mut desk = settings();
    if !a.is_empty() {
        desk = apply(desk, &a, now)?;
        save(&desk)?;
    }
    // The founder's own account: its last reading and its plan's reserve.
    let tokens = super::schedule::saved();
    let mine = tokens.list.iter().find(|t| t.mine());
    let reading = mine.map(|t| super::limits::reading_on(store, &t.id)).unwrap_or_default();
    let p = mine.map_or_else(|| super::limits::plan().profile(), |t| t.profile);
    let mut out = show(&desk, store, &reading, (p.reserve_5h, p.reserve_7d), now);
    if a.override_.is_some() && !desk.on {
        out.push_str("\nDesk hours are off, so the override changes nothing.");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BDT: i64 = 6 * 3600;

    /// Unix time of a local time at UTC+6 in December 2026. 2026-12-06 is a Sunday.
    fn t(day: u32, h: u32, m: u32) -> f64 {
        let local = chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(h, m, 0).unwrap();
        (local.and_utc().timestamp() - BDT) as f64
    }

    fn on() -> Desk {
        Desk { on: true, ..Desk::default() }
    }

    fn five(resets_at: f64) -> Limits {
        Limits { five_hour: Some(Window { used_pct: 20.0, resets_at, allowed: true }), seven_day: None }
    }

    fn week(used_pct: f64, resets_at: f64) -> Limits {
        Limits { five_hour: None, seven_day: Some(Window { used_pct, resets_at, allowed: true }) }
    }

    const PLAN: (f64, f64) = (30.0, 25.0);

    #[test]
    fn desk_hours_count_on_office_days_only() {
        let d = on();
        assert_eq!(d.current(t(6, 10, 0)), Some((t(6, 9, 0), t(6, 18, 0))), "Sunday 10:00");
        assert_eq!(d.current(t(6, 8, 59)), None);
        assert_eq!(d.current(t(6, 18, 0)), None, "the end is not in desk hours");
        assert_eq!(d.current(t(10, 17, 59)).map(|p| p.0), Some(t(10, 9, 0)), "Thursday");
        assert_eq!(d.current(t(11, 10, 0)), None, "Friday is a day off");
        assert_eq!(d.current(t(12, 10, 0)), None, "Saturday is a day off");
    }

    #[test]
    fn the_utc_offset_moves_the_hours() {
        let d = on();
        // 09:00 at UTC+6 is 03:00 UTC.
        let utc = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap().and_hms_opt(3, 0, 0).unwrap().and_utc().timestamp() as f64;
        assert_eq!(d.current(utc).map(|p| p.0), Some(utc));
        assert_eq!(d.at(utc, utc), "09:00");
        let india = Desk { offset: parse_offset("+5:30").unwrap(), ..d };
        assert_eq!(india.current(utc), None, "09:00 at UTC+6 is 08:30 at UTC+5:30");
        assert_eq!(india.current(utc + 1800.0).map(|p| p.0), Some(utc + 1800.0));
        assert_eq!(india.zone(), "UTC+5:30");
        assert_eq!(Desk { offset: -180, ..d }.zone(), "UTC-3");
    }

    #[test]
    fn hours_that_end_after_midnight_belong_to_the_day_they_start() {
        let d = Desk { start: 22 * 60, end: 6 * 60, days: parse_days("mon").unwrap(), ..on() };
        assert_eq!(d.current(t(7, 23, 0)), Some((t(7, 22, 0), t(8, 6, 0))), "Monday night");
        assert_eq!(d.current(t(8, 5, 0)).map(|p| p.0), Some(t(7, 22, 0)), "Tuesday morning is still Monday's");
        assert_eq!(d.current(t(8, 7, 0)), None);
        assert_eq!(d.current(t(8, 23, 0)), None, "Tuesday is a day off");
        assert_eq!(d.next(t(8, 7, 0)).map(|p| p.0), Some(t(14, 22, 0)), "the next Monday");
    }

    #[test]
    fn the_next_desk_hours_skip_the_weekend() {
        let d = on();
        assert_eq!(d.next(t(10, 19, 0)), Some((t(13, 9, 0), t(13, 18, 0))), "Thursday evening to Sunday");
        assert_eq!(d.next(t(12, 23, 0)).map(|p| p.0), Some(t(13, 9, 0)));
        assert_eq!(d.next(t(13, 9, 0)).map(|p| p.0), Some(t(14, 9, 0)), "a start that is now is not next");
        assert_eq!(d.at(t(13, 18, 0), t(12, 23, 0)), "Sun 18:00");
    }

    #[test]
    fn work_waits_in_desk_hours_with_the_reason() {
        let c = ceiling(&on(), t(7, 10, 0), &week(10.0, t(8, 12, 0)), 15.0, PLAN).unwrap();
        assert_eq!(c.hold, Some((t(7, 18, 0), "desk hours 09:00–18:00 (UTC+6): new work starts after 18:00".to_string())));
        assert_eq!((c.stop_5h, c.stop_7d), (30.0, 75.0), "urgent work keeps most of the 5-hour window free");
        assert_eq!(c.why_5h, "; in desk hours urgent work stops at 30%");
        // Friday is a day off: no hold, and the night stop all day.
        let c = ceiling(&on(), t(11, 10, 0), &Limits::default(), 15.0, PLAN).unwrap();
        assert_eq!((c.hold, c.stop_5h), (None, 95.0));
    }

    #[test]
    fn the_5_hour_window_lines_up_with_desk_start() {
        let d = on();
        let hold = |now: f64, l: &Limits| ceiling(&d, now, l, 15.0, PLAN).unwrap().hold;
        // A window that began at 04:00 resets at 09:00, so work may start in it.
        assert_eq!(hold(t(7, 5, 0), &five(t(7, 9, 0))), None);
        // One that began at 04:30 would still be open at 09:00.
        let (until, why) = hold(t(7, 5, 0), &five(t(7, 9, 30))).unwrap();
        assert_eq!(until, t(7, 18, 0));
        assert_eq!(why, "the 5-hour window is kept fresh for desk hours at 09:00 (UTC+6): new work starts after 18:00");
        // With no window open, a task opens one: at 03:30 it resets by 08:30, at 04:30 it would not.
        assert_eq!(hold(t(7, 3, 30), &Limits::default()), None);
        assert!(hold(t(7, 4, 30), &Limits::default()).is_some());
        // A window that resets while the task runs lets the task open the next one.
        assert!(hold(t(7, 7, 45), &five(t(7, 8, 0))).is_some());
        assert_eq!(hold(t(7, 3, 0), &five(t(7, 3, 20))), None, "the next one resets by 08:20");
        // Late in the evening nothing is near desk start.
        assert_eq!(hold(t(7, 22, 0), &Limits::default()), None);
        // Early on Sunday, the window lines up with Sunday's desk start.
        assert!(hold(t(13, 5, 0), &Limits::default()).is_some());
        assert_eq!(hold(t(11, 5, 0), &Limits::default()), None, "Friday morning: Sunday is far");
    }

    #[test]
    fn the_7_day_window_keeps_a_share_for_each_office_day_left() {
        let d = on();
        let stop = |now: f64, reset: f64, per_day: f64| ceiling(&d, now, &week(10.0, reset), per_day, PLAN).unwrap();
        // Tuesday night, reset on Friday: Wednesday and Thursday are left.
        let c = stop(t(8, 20, 0), t(11, 12, 0), 15.0);
        assert_eq!(c.stop_7d, 70.0);
        assert_eq!(c.why_7d, ", and 30% is kept for your 2 office days before the 7-day window resets");
        assert!(c.line.contains("70% of the 7-day window. It keeps 7-day room for 2 office days."), "{}", c.line);
        assert_eq!(c.recheck, t(9, 18, 0), "the share shrinks after Wednesday's desk hours");
        // Reset on Sunday at 12:00: a third of Sunday's desk hours counts too.
        assert!((stop(t(8, 20, 0), t(13, 12, 0), 15.0).stop_7d - 65.0).abs() < 1e-6);
        // Reset on Thursday at 13:30: half of Thursday.
        assert!((stop(t(8, 20, 0), t(10, 13, 30), 15.0).stop_7d - 77.5).abs() < 1e-6);
        // Thursday night, reset on Saturday: no office day is left, so the night stop.
        let c = stop(t(10, 20, 0), t(12, 12, 0), 15.0);
        assert_eq!((c.stop_7d, c.why_7d.as_str()), (95.0, ", and 5% is kept for chat and replies"));
        // In desk hours, the rest of today counts, and the lower stop wins.
        let c = stop(t(9, 12, 0), t(11, 12, 0), 20.0);
        assert!((c.stop_7d - (100.0 - 20.0 * (6.0 / 9.0 + 1.0))).abs() < 1e-6, "{}", c.stop_7d);
    }

    #[test]
    fn the_estimate_uses_a_high_percentile_and_falls_back_without_history() {
        assert_eq!(estimate(&[]).0, DEFAULT_PER_DAY);
        let (pct, basis) = estimate(&[12.0, 13.0, 30.0, 11.0]);
        assert_eq!(pct, DEFAULT_PER_DAY);
        assert!(basis.contains("only 4 of 5"), "{basis}");
        let days = [8.0, 9.0, 10.0, 11.0, 12.0, 12.0, 13.0, 13.0, 14.0, 30.0];
        let (pct, basis) = estimate(&days);
        assert_eq!(pct, 17.0, "the 90th percentile (14) plus 3 points: one very busy day does not count");
        assert!(basis.contains("last 10 office days"), "{basis}");
        // Only the newest days count.
        let mut many = vec![40.0; 30];
        many.extend([10.0; 30]);
        assert_eq!(estimate(&many).0, 13.0);
    }

    #[test]
    fn the_override_lets_work_go_on_in_desk_hours_until_it_ends() {
        let now = t(7, 10, 0);
        let always = Desk { over: Override::Always, ..on() };
        let c = ceiling(&always, now, &week(10.0, t(11, 12, 0)), 15.0, PLAN).unwrap();
        assert_eq!((c.hold, c.stop_5h, c.stop_7d), (None, 95.0, 95.0), "no hold, no line-up and no 7-day share");
        assert!(c.line.ends_with("are overridden: jazari works in desk hours too, up to 95% of each window."), "{}", c.line);
        let today = on().with_step(Step::Today, now);
        assert_eq!(today.over, Override::Until(t(7, 18, 0)));
        let c = ceiling(&today, now, &Limits::default(), 15.0, PLAN).unwrap();
        assert!(c.hold.is_none() && c.line.contains("are overridden until 18:00"), "{}", c.line);
        // After it runs out, desk hours count again.
        let expired = Desk { over: Override::Until(t(7, 9, 30)), ..on() };
        assert!(ceiling(&expired, now, &Limits::default(), 15.0, PLAN).unwrap().hold.is_some());
        assert_eq!(expired.step(now), Step::On);
        // Off: nothing changes, override or not.
        assert_eq!(ceiling(&Desk { on: false, ..always }, now, &Limits::default(), 15.0, PLAN), None);
    }

    #[test]
    fn the_settings_view_steps_through_every_state() {
        let now = t(7, 10, 0);
        let mut d = Desk::default();
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(d.label(now));
            d = d.with_step(d.step(now).next(), now);
        }
        assert_eq!(seen, ["off", "09:00–18:00 (UTC+6), Sun–Thu", "09:00–18:00 (UTC+6), Sun–Thu, overridden until 18:00", "09:00–18:00 (UTC+6), Sun–Thu, overridden"]);
        assert_eq!(d.step(now), Step::Off);
        let shorts: Vec<String> = [Step::Off, Step::On, Step::Today, Step::Always].iter().map(|s| d.with_step(*s, now).short(now)).collect();
        assert_eq!(shorts, ["off", "on, 09:00–18:00", "overridden until 18:00", "overridden, no end"]);
    }

    #[test]
    fn the_setting_parses_and_round_trips() {
        assert_eq!(parse_time("9").unwrap(), 540);
        assert_eq!(parse_time("09:30").unwrap(), 570);
        assert!(parse_time("24:00").is_err() && parse_time("9:60").is_err() && parse_time("x").is_err());
        assert_eq!(parse_offset("+6").unwrap(), 360);
        assert_eq!(parse_offset("UTC+06:00").unwrap(), 360);
        assert_eq!(parse_offset("5:30").unwrap(), 330);
        assert_eq!(parse_offset("-3").unwrap(), -180);
        assert!(parse_offset("+6:10").is_err() && parse_offset("+15").is_err());
        assert_eq!(parse_days("sun-thu").unwrap(), [true, true, true, true, true, false, false]);
        assert_eq!(parse_days("Friday-Sun").unwrap(), [true, false, false, false, false, true, true]);
        assert_eq!(parse_days("mon,wed").unwrap(), [false, true, false, true, false, false, false]);
        assert!(parse_days("someday").is_err());

        let now = t(7, 10, 0);
        let a = Args { state: Some("on".into()), hours: Some("08:30-17:00".into()), utc: Some("+5:30".into()), days: Some("mon,wed".into()), override_: Some("15:00".into()) };
        let d = apply(Desk::default(), &a, now).unwrap();
        assert_eq!(d.describe(), "08:30–17:00 (UTC+5:30), Mon,Wed");
        let Override::Until(until) = d.over else { panic!("{:?}", d.over) };
        assert_eq!(d.at(until, now), "15:00");
        assert_eq!(Desk::from_settings(&d.settings_json()), Desk { over: Override::Until(until.round()), ..d });
        assert_eq!(Desk::from_settings(&on().settings_json()), on());
        assert_eq!(Desk::from_settings(&Value::Null), Desk::default(), "no setting: off");
        let off = apply(d, &Args { state: Some("off".into()), ..Default::default() }, now).unwrap();
        assert_eq!((off.on, off.over), (false, Override::Off));
        assert!(apply(on(), &Args { hours: Some("09:00-09:00".into()), ..Default::default() }, now).is_err());
        assert!(apply(on(), &Args { override_: Some("soon".into()), ..Default::default() }, now).is_err());
    }

    fn w(used_pct: f64, resets_at: f64) -> Window {
        Window { used_pct, resets_at, allowed: true }
    }

    #[test]
    fn the_tracker_measures_each_office_day_s_use() {
        let d = on();
        let reset = t(11, 12, 0);
        let mut tr = Tracker::default();
        // jazari's night work ends at 40%.
        tr.observe(&d, &[w(35.0, reset)], t(7, 2, 0));
        tr.observe(&d, &[w(40.0, reset)], t(7, 8, 0));
        // In desk hours the founder's sessions report 45% and 52%; an out-of-date 38% changes nothing.
        tr.observe(&d, &[w(45.0, reset)], t(7, 10, 0));
        tr.observe(&d, &[w(52.0, reset), w(38.0, reset)], t(7, 15, 0));
        tr.observe(&d, &[], t(7, 19, 0));
        assert_eq!(tr.days, [12.0]);
        // A day with the override on is not measured.
        tr.observe(&d, &[w(60.0, reset)], t(8, 8, 0));
        let over = Desk { over: Override::Always, ..d };
        tr.observe(&over, &[w(70.0, reset)], t(8, 12, 0));
        tr.observe(&d, &[], t(8, 19, 0));
        assert_eq!(tr.days, [12.0]);
        // A day without new use is not measured: there may have been no readings.
        tr.observe(&d, &[w(70.0, reset)], t(9, 12, 0));
        tr.observe(&d, &[], t(9, 19, 0));
        assert_eq!(tr.days, [12.0]);
        // A 7-day reset in desk hours: the use before it and after it add up.
        let (r2, r3) = (t(13, 11, 0), t(13, 11, 0) + SEVEN_DAYS);
        tr.observe(&d, &[w(80.0, r2)], t(12, 20, 0));
        tr.observe(&d, &[w(88.0, r2)], t(13, 10, 0));
        tr.observe(&d, &[w(3.0, r3)], t(13, 12, 0));
        tr.observe(&d, &[w(7.0, r3)], t(13, 16, 0));
        tr.observe(&d, &[], t(13, 18, 30));
        assert_eq!(tr.days, [12.0, 15.0], "88 - 80 before the reset, then 7");
        // Off: nothing is measured.
        let before = tr.clone();
        tr.observe(&Desk::default(), &[w(99.0, r3)], t(14, 12, 0));
        assert_eq!(tr, before);
    }

    #[test]
    fn the_status_line_reading_counts_only_for_the_same_account() {
        let s = Store::memory();
        let (now, reset) = (t(7, 18, 30), t(11, 12, 0));
        // jazari's own reading is from its last night run: 40% of the 7-day window, and an old
        // 5-hour window.
        let own = Limits { five_hour: Some(w(90.0, t(7, 4, 0))), seven_day: Some(w(40.0, reset)) };
        let seen = |account: &str, five: Option<Window>, seven: Window| Seen { limits: Limits { five_hour: five, seven_day: Some(seven) }, ts: now - 60.0, account: Some(account.into()) };
        let founder = seen("acct-a", Some(w(30.0, t(7, 21, 0))), w(80.0, reset));
        let l = freshest(&s, super::super::limits::DEFAULT_TOKEN, &own, Some(&founder), now);
        assert_eq!((l.five_hour.unwrap().used_pct, l.seven_day.unwrap().used_pct), (30.0, 80.0), "the same 7-day window: the newer figures count");
        // A report from another account, with another 7-day window, is ignored.
        let other = seen("acct-b", Some(w(70.0, t(7, 20, 0))), w(85.0, t(9, 3, 0)));
        assert_eq!(freshest(&s, super::super::limits::DEFAULT_TOKEN, &own, Some(&other), now), own);
        // After a 7-day reset, jazari's reading is old, and the account it learned still matches.
        let next_week = seen("acct-a", None, w(5.0, reset + SEVEN_DAYS));
        let after = t(11, 13, 0);
        assert_eq!(freshest(&s, super::super::limits::DEFAULT_TOKEN, &own, Some(&next_week), after).seven_day.unwrap().used_pct, 5.0);
        let stranger = seen("acct-b", None, w(5.0, reset + SEVEN_DAYS));
        assert_eq!(freshest(&s, super::super::limits::DEFAULT_TOKEN, &own, Some(&stranger), after), own);
        // An older report of the same window never lowers jazari's figure.
        let older = seen("acct-a", None, w(35.0, reset));
        assert_eq!(freshest(&s, super::super::limits::DEFAULT_TOKEN, &own, Some(&older), now).seven_day.unwrap().used_pct, 40.0);
        assert_eq!(freshest(&s, super::super::limits::DEFAULT_TOKEN, &own, None, now), own);
    }

    #[test]
    fn the_tracker_keeps_its_state_in_the_store() {
        let s = Store::memory();
        let d = on();
        let reset = t(11, 12, 0);
        for (now, pct) in [(t(7, 8, 0), 40.0), (t(7, 12, 0), 50.0), (t(7, 19, 0), 50.0)] {
            observe(&s, &d, &[w(pct, reset)], now).unwrap();
        }
        assert_eq!(tracker(&s).days, [10.0]);
        assert_eq!(per_day(&s).0, DEFAULT_PER_DAY);
    }
}
