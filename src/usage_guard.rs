//! The usage limit guard, and `jazari watch usage-guard`. Claude's 5-hour and 7-day usage limits
//! belong to the account, not to one session, so the guard hook reads the newest limits that any
//! session's status line reported. Near the limit it tells each session once to write a handoff, and
//! closer to it refuses tool calls other than reading, searching and the handoff, as the context
//! block does.

use crate::model::{RateWindow, StatusSnapshot};
use crate::report::Format;
use clap::Args;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct UsageGuardArgs {
    /// Tell each session once to write a handoff when a usage window reaches this percent. A
    /// percent, or `off`.
    #[arg(long)]
    warn: Option<String>,
    /// Refuse tool calls other than reading, searching and the handoff when a usage window reaches
    /// this percent. A percent, or `off`.
    #[arg(long)]
    block: Option<String>,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

pub fn run(a: UsageGuardArgs) -> anyhow::Result<()> {
    if a.warn.is_some() || a.block.is_some() {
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
        return Ok(());
    }
    let now = crate::now();
    let windows = trusted(&readings(&crate::statusline::status_dir(), now), now);
    let (warn, block) = (crate::settings::usage_warning(), crate::settings::usage_block());
    match a.format {
        Format::Json => {
            let list: Vec<Value> = windows
                .iter()
                .map(|w| json!({ "window": w.kind.key(), "used_pct": w.used_pct, "resets_at": w.resets_at, "reported_at": w.at }))
                .collect();
            let out = json!({ "windows": list, "warn_pct": warn, "block_pct": block });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        _ => {
            if windows.is_empty() {
                println!("Usage limits: no recent reading (the status line reports them on claude.ai Pro and Max plans).");
            }
            for w in &windows {
                let age = ((now - w.at).max(0.0) / 60.0).round();
                println!("{}: {:.0}% used{}, reported {age:.0} min ago", w.kind.label(), w.used_pct, resets(w));
            }
            println!("{}", warning_label(warn));
            println!("{}", block_label(block));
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
        Some(p) => format!("Usage limit warning at {p}% of the 5-hour or 7-day window (`jazari watch usage-guard --warn <pct|off>`)."),
        None => "Usage limit warning is off (`jazari watch usage-guard --warn 90` turns it on).".into(),
    }
}

fn block_label(pct: Option<u32>) -> String {
    match pct {
        Some(p) => format!("Usage limit block at {p}%: tool calls other than reading, searching and the handoff are refused (`jazari watch usage-guard --block <pct|off>`)."),
        None => "Usage limit block is off (`jazari watch usage-guard --block 98` turns it on).".into(),
    }
}

/// One of the two usage windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    FiveHour,
    SevenDay,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Kind::FiveHour => "five_hour",
            Kind::SevenDay => "seven_day",
        }
    }

    fn label(self) -> &'static str {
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
}

/// A reading older than this is not trusted. The status line reports after every reply, so a
/// session that works reports far more often. An older reading may come from before a switch to
/// another account.
const FRESH_SECS: f64 = 15.0 * 60.0;

/// The status line reports written in the last [`FRESH_SECS`]. Older files are skipped by their
/// modified time, so the hook doesn't parse hundreds of old reports.
fn readings(dir: &Path, now: f64) -> Vec<StatusSnapshot> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter(|e| {
            let modified = e.metadata().and_then(|m| m.modified()).ok();
            let secs = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
            secs.is_some_and(|t| now - t <= FRESH_SECS)
        })
        .filter_map(|e| crate::statusline::load(&e.path()))
        .collect()
}

/// The usage the guard acts on, for each kind of window. The limits belong to the account, so the
/// readings of every session count. The newest reading of a kind names the current window, by its
/// reset time. Usage in one window only grows until its reset. So the window's figure is the
/// highest one among the readings with that reset time. A session that renders its status line
/// again shows the figures from its own last reply, and these can be lower than a newer figure
/// from another session. A reading older than [`FRESH_SECS`] counts for nothing, and so does a
/// window whose reset time has passed.
pub fn trusted(snaps: &[StatusSnapshot], now: f64) -> Vec<Window> {
    // The status line names no account. A tight match on the reset time keeps the readings of two
    // accounts apart, unless their windows reset in the same minute.
    const SAME_RESET_SECS: f64 = 60.0;
    let fresh: Vec<&StatusSnapshot> = snaps.iter().filter(|s| now - s.ts <= FRESH_SECS && s.ts - now <= 60.0).collect();
    let window = |kind: Kind, get: fn(&StatusSnapshot) -> Option<RateWindow>| -> Option<Window> {
        let all: Vec<(f64, RateWindow)> = fresh.iter().filter_map(|s| get(s).map(|w| (s.ts, w))).collect();
        let reset = all.iter().max_by(|a, b| a.0.total_cmp(&b.0))?.1.resets_at;
        let same = |r: Option<f64>| match (r, reset) {
            (Some(a), Some(b)) => (a - b).abs() < SAME_RESET_SECS,
            (a, b) => a.is_none() && b.is_none(),
        };
        let (at, w) = all.iter().filter(|(_, w)| same(w.resets_at)).max_by(|a, b| a.1.used_pct.total_cmp(&b.1.used_pct))?;
        Some(Window { kind, used_pct: w.used_pct, resets_at: w.resets_at, at: *at })
    };
    [window(Kind::FiveHour, |s| s.five_hour), window(Kind::SevenDay, |s| s.seven_day)]
        .into_iter()
        .flatten()
        .filter(|w| w.resets_at.is_none_or(|r| r > now))
        .collect()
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

fn windows_now() -> Vec<Window> {
    let now = crate::now();
    trusted(&readings(&crate::statusline::status_dir(), now), now)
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
    let body = json!({ "ts": now, "model": { "id": "claude -p" }, "rate_limits": limits });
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

fn warn_note(w: &Window, exe: &str, block: Option<u32>) -> String {
    let jazari = crate::terminal::sh_quote(exe);
    let blocks = match block {
        Some(b) => format!(" At {b}% jazari refuses every tool call except reading, searching and the handoff."),
        None => String::new(),
    };
    format!(
        "[jazari] The Claude usage limit is at {:.0}% ({}{}). Finish the current step and write a handoff now, \
         so the work can continue after the reset or on another account. Write a handoff prompt that a fresh \
         session can start from with no other context (the goal; what is done; what is left, with the next step \
         first; decisions and why; files changed; dead ends; how to check the work), and run \
         `{jazari} build handoff --no-launch <<'EOF'` with the prompt, ending with `EOF`. It saves the handoff \
         and prints the command that starts it later. Then tell the user where the work stands.{blocks}",
        w.used_pct,
        w.kind.label(),
        resets(w),
    )
}

// ---------- the block ----------

fn block_reason(w: &Window, exe: &str, subagent: bool) -> String {
    let when = match w.resets_at {
        Some(r) => format!("wait for the reset at {}", crate::model::fmt_reset(r)),
        None => "wait for the reset".into(),
    };
    let head = format!(
        "[jazari] Refused: the Claude usage limit is at {:.0}% ({}{}), and jazari keeps the rest for writing a \
         handoff. Don't retry this call.",
        w.used_pct,
        w.kind.label(),
        resets(w),
    );
    if subagent {
        return format!("{head} Stop now and report to the main agent what is done and what is left.");
    }
    let jazari = crate::terminal::sh_quote(exe);
    format!(
        "{head} Do this next:\n\
         1. Write a handoff prompt that a fresh session can start from with no other context: the goal; what is \
         done; what is left, with the next step first; decisions and why; files changed; dead ends; how to check \
         the work.\n\
         2. Run it as one Bash call: `{jazari} build handoff --no-launch <<'EOF'`, then the prompt, then a line \
         with only `EOF`. It saves the handoff and prints the command that starts it.\n\
         3. Tell the user the work is saved. To go on, {when}, or switch to another Claude account (`/login`). \
         The block ends by itself when a new reading shows the usage below the limit.\n\
         Reading and searching files, `git status`, `git diff`, `git log` and `jazari watch status` still work."
    )
}

fn block_decision(raw: &Value, windows: &[Window], level: u32, exe: &str) -> Option<String> {
    let w = over(windows, level)?;
    if crate::context::allowed_while_blocked(raw, exe) {
        return None;
    }
    Some(block_reason(&w, exe, crate::context::from_subagent(raw)))
}

/// The usage part of the guard hook: (note, refusal). A subagent never takes the warning, which is
/// for the main agent, but its tool calls are refused past the block too, because the usage limit
/// is the whole account's. Every failure means neither.
pub fn hook(raw: &Value, event: &str, session: &str) -> (Option<String>, Option<String>) {
    let (warn, block) = (crate::settings::usage_warning(), crate::settings::usage_block());
    if warn.is_none() && block.is_none() {
        return (None, None);
    }
    let now = crate::now();
    let windows = trusted(&readings(&crate::statusline::status_dir(), now), now);
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "jazari".into());
    guard(raw, event, session, &windows, (warn, block), &warned_dir(), &exe)
}

/// [`hook`] with the trusted windows, the (warn, block) levels, the marker folder and the jazari
/// binary given.
fn guard(raw: &Value, event: &str, session: &str, windows: &[Window], (warn, block): (Option<u32>, Option<u32>), dir: &Path, exe: &str) -> (Option<String>, Option<String>) {
    let refuse = match block {
        Some(b) if event == "PreToolUse" => block_decision(raw, windows, b, exe),
        _ => None,
    };
    let note = match warn {
        Some(level) if !crate::context::from_subagent(raw) => warn_once(dir, session, windows, level).map(|w| warn_note(&w, exe, block)),
        _ => None,
    };
    (note, refuse)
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

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000.0;

    fn snap(ts: f64, five: Option<(f64, f64)>, seven: Option<(f64, f64)>) -> StatusSnapshot {
        let w = |(p, r): (f64, f64)| RateWindow { used_pct: p, resets_at: Some(r) };
        StatusSnapshot { ts, five_hour: five.map(w), seven_day: seven.map(w), ..Default::default() }
    }

    fn five(pct: f64, resets_at: f64) -> Vec<Window> {
        vec![Window { kind: Kind::FiveHour, used_pct: pct, resets_at: Some(resets_at), at: NOW }]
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
        let got = trusted(&[old, new, StatusSnapshot { ts: NOW, ..Default::default() }], NOW);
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
    fn readings_skip_old_files_and_parse_new_ones() {
        let dir = std::env::temp_dir().join(format!("jazari-usage-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let body = json!({ "ts": crate::now(), "model": { "id": "m" }, "rate_limits": { "five_hour": { "used_percentage": 93, "resets_at": crate::now() + 600.0 } } });
        std::fs::write(dir.join("s1.json"), body.to_string()).unwrap();
        std::fs::write(dir.join("s1.json.tmp"), "half").unwrap();
        let now = crate::now();
        let got = trusted(&readings(&dir, now), now);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].used_pct, 93.0);
        assert!(readings(&dir, now + 2.0 * FRESH_SECS).is_empty(), "a file not written lately is skipped");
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
        assert_eq!(trusted(&readings(&dir, now), now)[0].used_pct, 60.0);
        let out = stream(json!({ "status": "allowed_warning", "unifiedWindows": { "five_hour": { "utilization": 0.95, "resetsAt": r5 } } }));
        save_run_reading(&dir, &stream_limits(&out).unwrap(), now).unwrap();
        let windows = trusted(&readings(&dir, now), now);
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
        let (note, refuse) = guard(&edit, "PreToolUse", "s1", &five(92.0, NOW + 3600.0), (Some(90), Some(98)), &dir, "jazari");
        assert!(note.is_some() && refuse.is_none());
        // A subagent's tool call is refused past the block. The warning stays for the main agent.
        let sub = json!({ "session_id": "s2", "agent_id": "a1", "tool_name": "Bash", "tool_input": { "command": "jazari help --eval" } });
        let (note, refuse) = guard(&sub, "PreToolUse", "s2", &five(98.0, NOW + 3600.0), (Some(90), Some(98)), &dir, "jazari");
        assert!(note.is_none() && refuse.is_some_and(|r| r.contains("report to the main agent")));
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
        let note = warn_note(&w, "/opt/jazari", Some(98));
        assert!(note.starts_with("[jazari] The Claude usage limit is at 92% (5-hour window, resets "), "{note}");
        assert!(note.contains("`/opt/jazari build handoff --no-launch <<'EOF'`") && note.contains("At 98%"), "{note}");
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

    #[test]
    fn past_the_block_only_reading_and_the_handoff_run() {
        let edit = json!({ "tool_name": "Edit", "tool_input": { "file_path": "/w/a.rs" } });
        let read = json!({ "tool_name": "Read", "tool_input": { "file_path": "/w/a.rs" } });
        let w = five(98.5, NOW + 3600.0);
        let reason = block_decision(&edit, &w, 98, "/opt/jazari").unwrap();
        assert!(reason.contains("at 98% (5-hour window, resets") && reason.contains("Don't retry this call"), "{reason}");
        assert!(reason.contains("`/opt/jazari build handoff --no-launch <<'EOF'`") && reason.contains("wait for the reset at"), "{reason}");
        assert!(reason.contains("another Claude account"), "{reason}");
        assert_eq!(block_decision(&edit, &five(97.9, NOW + 3600.0), 98, "jazari"), None, "below the block");
        assert_eq!(block_decision(&edit, &[], 98, "jazari"), None, "no trusted reading never blocks");
        assert_eq!(block_decision(&read, &w, 98, "jazari"), None);
        for ok in ["jazari build handoff --no-launch <<'EOF'\nhi\nEOF", "jazari watch status", "jazari watch usage-guard", "git status"] {
            assert_eq!(block_decision(&bash(ok), &w, 98, "jazari"), None, "{ok}");
        }
        for no in ["cargo build", "jazari watch usage-guard --block off", "git commit -m x"] {
            assert!(block_decision(&bash(no), &w, 98, "jazari").is_some(), "{no}");
        }
    }

    #[test]
    fn a_subagent_is_blocked_but_told_to_report_back() {
        let raw = json!({ "session_id": "s1", "agent_id": "a1", "tool_name": "Edit" });
        let reason = block_decision(&raw, &five(99.0, NOW + 3600.0), 98, "jazari").unwrap();
        assert!(reason.contains("report to the main agent") && !reason.contains("build handoff"), "{reason}");
    }

    #[test]
    fn the_block_names_the_window_that_ends_last() {
        let windows = vec![
            Window { kind: Kind::FiveHour, used_pct: 99.0, resets_at: Some(NOW + 3600.0), at: NOW },
            Window { kind: Kind::SevenDay, used_pct: 98.0, resets_at: Some(NOW + 86_400.0), at: NOW },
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
        assert_eq!(guard(&edit, "PreToolUse", "s1", &w, (None, None), &dir, "jazari"), (None, None));
        let (note, refuse) = guard(&edit, "PreToolUse", "s1", &w, (Some(90), None), &dir, "jazari");
        assert!(note.is_some() && refuse.is_none(), "only the warning");
        let (note, refuse) = guard(&edit, "PreToolUse", "s2", &w, (None, Some(98)), &dir, "jazari");
        assert!(note.is_none() && refuse.is_some(), "only the block");
        let (note, refuse) = guard(&edit, "UserPromptSubmit", "s3", &w, (Some(90), Some(98)), &dir, "jazari");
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
}
