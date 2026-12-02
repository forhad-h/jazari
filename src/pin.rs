//! An always-on-top window listing the sessions, so they stay in view over a browser or editor.
//! The dashboard writes a small status file each second; the window shows it and closes when the
//! file goes stale, so a crashed dashboard never leaves it behind.

use crate::model::{ContextInfo, Level, RateWindow, Session, Status};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

const SCRIPT: &str = include_str!("../assets/pin.js");

/// At most this many sessions are listed, most urgent first.
const MAX_ROWS: usize = 12;

pub struct Pin {
    child: Child,
    status: PathBuf,
}

impl Pin {
    /// Opens the floating window showing `text`. macOS only: elsewhere it says so.
    pub fn open(text: &str) -> anyhow::Result<Pin> {
        if !cfg!(target_os = "macos") {
            anyhow::bail!("the always-on-top window needs macOS; most terminals have their own 'always on top' setting");
        }
        let dir = crate::data_dir().join("pin");
        std::fs::create_dir_all(&dir)?;
        let (script, status) = (dir.join("pin.js"), dir.join("status.txt"));
        std::fs::write(&script, SCRIPT)?;
        std::fs::write(&status, text)?;
        let child = Command::new("osascript")
            .arg("-l")
            .arg("JavaScript")
            .arg(&script)
            .arg(&status)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| anyhow::anyhow!("couldn't start osascript: {e}"))?;
        Ok(Pin { child, status })
    }

    /// Updates the window; it also keeps the file fresh so the window stays open.
    pub fn show(&self, text: &str) {
        let _ = std::fs::write(&self.status, text);
    }

    /// False once the user closed the window.
    pub fn is_open(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The window's text: a title line, one line per session that works or needs the user, then at the
/// bottom the machine, jazari's share and the dashboard's status row (the selected session's
/// context and the 5-hour limit). Idle and ended
/// sessions are left out, because the window is for what needs attention now. With a system
/// reading, two short lines show the machine (CPU, memory, disk) and jazari's own share.
pub fn text(sessions: &[&Session], ctx: Option<ContextInfo>, limits: Option<(Option<RateWindow>, Option<RateWindow>)>, sys: Option<&crate::system::Snapshot>) -> String {
    let idle = sessions.iter().filter(|s| matches!(s.status, Status::Idle)).count();
    let live: Vec<&&Session> = sessions.iter().filter(|s| s.status == Status::Active || s.status.needs_user() || s.status == Status::Error).collect();
    let waiting = live.iter().filter(|s| s.status.needs_user()).count();
    let active = live.iter().filter(|s| s.status == Status::Active).count();
    let mut out = match (waiting, active) {
        (0, 0) => format!("jazari · {idle} idle"),
        (0, n) => format!("jazari · {n} working"),
        (n, _) => format!("jazari · {n} need{} you", if n == 1 { "s" } else { "" }),
    };
    out.push('\n');
    // Same columns as the dashboard: session, project, then the status at the right edge, which
    // the window colors by its label.
    for s in live.iter().take(MAX_ROWS) {
        let (label, glyph) = match s.status {
            Status::Approve => ("APPROVE", "●"),
            Status::Question => ("QUESTION", "?"),
            Status::Error => ("ERROR", "✗"),
            Status::Active => ("ACTIVE", "◐"),
            _ => ("IDLE", "○"),
        };
        out.push_str(&format!("{:<28}  {:<14}  {label:>8} {glyph}\n", clip(&s.name(), 28), clip(&s.project(), 14)));
    }
    if live.len() > MAX_ROWS {
        out.push_str(&format!("+{} more\n", live.len() - MAX_ROWS));
    }
    if live.is_empty() {
        out.push_str(if idle > 0 { "no session works now\n" } else { "no live sessions\n" });
    }
    // At the bottom, as in the dashboard: the machine, jazari's share, then context and the limit,
    // after an empty line so they stand apart from the sessions.
    let mut info = String::new();
    if let Some(s) = sys {
        info.push_str(&system_lines(s));
    }
    let mut gauges = Vec::new();
    if let Some(ctx) = ctx {
        let approx = if ctx.estimated { "≈" } else { "" };
        gauges.push(format!("{} · {} left", gauge(&format!("ctx {approx}{:.0}%", ctx.used_ratio() * 100.0), ctx.used_ratio()), crate::model::fmt_tokens(ctx.left())));
    }
    if let Some(w) = limits.and_then(|(five, _)| five) {
        let reset = w.resets_at.map(|t| format!(" ↻{}", crate::model::fmt_reset(t))).unwrap_or_default();
        gauges.push(format!("{}{reset}", gauge(&format!("5h {:.0}%", w.used_pct), w.used_pct / 100.0)));
    }
    if !gauges.is_empty() {
        // A small gap between the machine lines and the session's context and limit.
        if !info.is_empty() {
            info.push('\n');
        }
        info.push_str(&gauges.join(" · "));
        info.push('\n');
    }
    if !info.is_empty() {
        out.push('\n');
        out.push_str(&info);
    }
    out
}

/// The machine on one line and jazari's own share on the next, as in the dashboard's System panel:
/// `system cpu 42% · mem 78% 3.6G free · disk 91% 23G free`, then `jazari cpu 1.2% · mem 85 MB · data 1.3 GB`.
fn system_lines(s: &crate::system::Snapshot) -> String {
    let mut parts = Vec::new();
    if let Some(cpu) = s.cpu_pct {
        parts.push(gauge(&format!("cpu {cpu:.0}%"), f64::from(cpu) / 100.0));
    }
    if s.mem_total > 0 {
        let used = s.mem_used_ratio();
        parts.push(format!("{} {:.1}G free", gauge(&format!("mem {:.0}%", used * 100.0), used), s.mem_available as f64 / (1u64 << 30) as f64));
    }
    if let Some((_, r)) = &s.disk {
        parts.push(format!("{} {:.0}G free", gauge(&format!("disk {:.0}%", r.used_pct()), r.used_pct() / 100.0), r.free_gb()));
    }
    let mut out = String::new();
    if !parts.is_empty() {
        out.push_str(&format!("system {}\n", parts.join(" · ")));
    }
    let mut own = vec![];
    if let Some(cpu) = s.own_cpu {
        own.push(format!("cpu {cpu:.1}%"));
    }
    own.push(format!("mem {:.0} MB", s.own_mem as f64 / 1e6));
    if let Some(n) = s.own_data {
        own.push(format!("data {}", crate::clean::fmt_bytes(n)));
    }
    out.push_str(&format!("jazari {}\n", own.join(" · ")));
    out
}

/// `[ok]ctx 18%[/]`: the window shows the text bold in the dashboard's color for how full it is,
/// and dims the rest of the line.
fn gauge(text: &str, ratio: f64) -> String {
    let level = match Level::of(ratio) {
        Level::Ok => "ok",
        Level::Warn => "warn",
        Level::Critical => "crit",
    };
    format!("[{level}]{text}[/]")
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_string() } else { format!("{}…", text.chars().take(max - 1).collect::<String>().trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, title: &str, status: Status) -> Session {
        let mut s = Session::new(id, 0.0);
        s.cwd = "/p/web".into();
        s.title = Some(title.into());
        s.status = status;
        s
    }

    #[test]
    fn the_window_lists_live_sessions_under_a_summary() {
        let (a, b, c) = (
            session("a", "Which database should we use for the new reporting service", Status::Question),
            session("b", "Dark mode", Status::Active),
            session("c", "Old work", Status::Ended),
        );
        let d = session("d", "Waiting", Status::Idle);
        let limits = Some((Some(RateWindow { used_pct: 64.2, resets_at: None }), Some(RateWindow { used_pct: 38.0, resets_at: None })));
        let ctx = ContextInfo { used: 18_000, window: 200_000, limit: 100_000, estimated: false };
        let text = text(&[&a, &b, &c, &d], Some(ctx), limits, None);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "jazari · 1 needs you");
        assert_eq!(lines[1], "Which database should we us…  web             QUESTION ?");
        assert_eq!(lines[2], "Dark mode                     web               ACTIVE ◐");
        assert_eq!(lines[3], "", "an empty line between the sessions and the info");
        assert_eq!(lines[4], "[ok]ctx 18%[/] · 82.0k left · [warn]5h 64%[/]", "context and the limit at the bottom; the 7-day limit is left out");
        assert_eq!(lines.len(), 5, "idle and ended sessions are left out");
        assert_eq!(super::text(&[&d], None, None, None), "jazari · 1 idle\nno session works now\n");
    }

    #[test]
    fn the_window_shows_the_machine_and_jazari_in_two_short_lines() {
        let sys = crate::system::Snapshot {
            cpu_pct: Some(42.0),
            mem_total: 16 << 30,
            mem_available: 4 << 30,
            own_cpu: Some(1.25),
            own_mem: 85_000_000,
            own_data: Some(1_300_000_000),
            ..Default::default()
        };
        let ctx = ContextInfo { used: 18_000, window: 200_000, limit: 100_000, estimated: false };
        let both = super::text(&[], Some(ctx), None, Some(&sys));
        let both: Vec<&str> = both.lines().collect();
        assert_eq!(both[5], "", "a gap between the machine lines and the context line");
        assert!(both[6].starts_with("[ok]ctx 18%[/]"), "{both:?}");
        let text = super::text(&[], None, None, Some(&sys));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "no live sessions");
        assert_eq!(lines[2], "");
        assert_eq!(lines[3], "system [ok]cpu 42%[/] · [warn]mem 75%[/] 4.0G free");
        assert!(lines[4].starts_with("jazari cpu 1.2% · mem 85 MB · data "), "{}", lines[4]);
        assert_eq!(super::text(&[], None, None, None), "jazari · 0 idle\nno live sessions\n");
    }

    /// The `MIN_COLS` and `MIN_ROWS` the window script keeps its size above.
    fn script_minimum() -> (usize, usize) {
        let at = SCRIPT.find("const MIN_COLS = ").expect("the script sets a minimum size");
        let nums: Vec<usize> = SCRIPT[at..].lines().next().unwrap().split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
        (nums[0], nums[1])
    }

    /// A line's width once the `[ok]…[/]` marks are removed.
    fn shown_width(line: &str) -> usize {
        let mut plain = line.to_string();
        for mark in ["[ok]", "[warn]", "[crit]", "[/]"] {
            plain = plain.replace(mark, "");
        }
        plain.chars().count()
    }

    #[test]
    fn the_windows_minimum_size_holds_the_longest_lines_and_a_typical_set_of_rows() {
        let (cols, rows) = script_minimum();
        // Every number at its widest.
        let sys = crate::system::Snapshot {
            cpu_pct: Some(100.0),
            mem_total: 128 << 30,
            mem_available: 99 << 30,
            disk: Some((crate::disk::Level::Critical, crate::disk::Reading { path: "/".into(), total: 10 << 40, available: 999 << 30, system: true })),
            own_cpu: Some(100.0),
            own_mem: 9_999_000_000,
            own_data: Some(999_900_000_000),
            ..Default::default()
        };
        let mut s = session("a", "A very long name that is cut at the column", Status::Approve);
        s.cwd = "/p/a-project-with-a-long-name".into();
        let ctx = ContextInfo { used: 999_000, window: 1_000_000, limit: 1_000_000, estimated: true };
        let limits = Some((Some(RateWindow { used_pct: 100.0, resets_at: Some(chrono::Local::now().timestamp() as f64 + 3.0 * 86_400.0) }), None));
        let text = text(&[&s], Some(ctx), limits, Some(&sys));
        let lines: Vec<&str> = text.lines().skip(1).collect();
        for line in &lines {
            assert!(shown_width(line) <= cols, "{} columns: {line:?}", shown_width(line));
        }
        assert!(lines.iter().any(|l| l.starts_with("system ") && shown_width(l) >= 55), "the longest line is close to the minimum: {lines:?}");
        assert!(lines.iter().any(|l| l.contains("QUESTION") || l.contains("APPROVE")));
        // One session, the machine, jazari and the context line is the typical smallest window.
        assert_eq!(lines.len(), rows, "{lines:?}");
    }
}
