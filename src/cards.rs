//! Cards: the result of a read-only `/` command, shown in the conversation of the selected row,
//! the same way as Claude Code shows the result of `/cost`. A card holds the state at the time of
//! the command. The one exception is the newest `/system` card in jazari's chat: it updates after
//! each new reading of the machine while it is the last message (`App::refresh_live_system`).
//! - `/info` on a session: its name, project, status, model, context, tokens, subagents, the last
//!   reply in short, and what waits for the user.
//! - `/system` on jazari watch: disk, memory, CPU, the account's usage, and the dashboard's own
//!   settings that change what it shows.
//! - `/sessions` on jazari watch: every session in a short table.

use crate::model::{RateWindow, Session, Status, fmt_tokens};

/// The lines of the last reply that `/info` shows.
const REPLY_LINES: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// When the card was made, as an ISO-8601 UTC time, so that it sorts with transcript events.
    pub at: String,
    /// The command that made it, such as `/info`.
    pub title: String,
    pub lines: Vec<String>,
}

impl Card {
    fn new(title: &str, lines: Vec<String>) -> Card {
        Card { at: now_iso(), title: title.to_string(), lines }
    }

    /// The card as plain text, for jazari's chat.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}

pub fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Approve => "waits for your approval",
        Status::Question => "waits for your answer",
        Status::Error => "stopped with an error",
        Status::Active => "working",
        Status::Idle => "idle",
        Status::Ended => "ended",
    }
}

fn ago(secs: f64) -> String {
    crate::ui::fmt_duration(secs)
}

/// `/info`: one session's state. `waiting` names what waits for the user, if anything.
pub fn info(s: &Session, compact_window: Option<u64>, waiting: Option<&str>, now: f64) -> Card {
    let mut lines = vec![
        format!("Session   {}", s.name()),
        format!("Project   {} ({})", s.project(), s.cwd),
        format!("Status    {} for {}", status_word(s.status), ago(now - s.status_since)),
    ];
    if let Some(m) = &s.model {
        lines.push(format!("Model     {m}"));
    }
    if let Some(c) = s.context(compact_window) {
        let approx = if c.estimated { "about " } else { "" };
        lines.push(format!("Context   {approx}{:.0}% used, {} left before auto-compact", c.used_ratio() * 100.0, fmt_tokens(c.left())));
    }
    let t = s.total_tokens();
    lines.push(format!("Tokens    {} in this session", fmt_tokens(t.total())));
    if !s.subagents.is_empty() {
        let running = s.subagents.values().filter(|a| a.running).count();
        lines.push(format!("Subagents {} ({running} running)", s.subagents.len()));
    }
    if let Some(w) = waiting {
        lines.push(format!("Waits     {w}"));
    }
    if let Some(crate::model::EventKind::Response(text)) = s.last_reply().map(|e| &e.kind) {
        lines.push("Last reply".to_string());
        let reply: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        lines.extend(reply.iter().take(REPLY_LINES).map(|l| format!("  {}", crate::hook::truncate(l, 120))));
        if reply.len() > REPLY_LINES {
            lines.push(format!("  … {} more lines; /reply shows all", reply.len() - REPLY_LINES));
        }
    }
    Card::new("/info", lines)
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

fn limit(label: &str, w: Option<RateWindow>) -> Option<String> {
    let w = w?;
    let reset = w.resets_at.map(|t| format!(", resets {}", crate::model::fmt_reset(t))).unwrap_or_default();
    Some(format!("{label:<10}{:.0}% used{reset}", w.used_pct))
}

/// What `/system` shows besides the machine's figures.
pub struct Dashboard {
    pub alerts_on: bool,
    pub attention: crate::attention::Mode,
}

/// `/system`: the machine, the account's usage and jazari itself now, in three groups with a
/// blank line between them.
pub fn system(snap: Option<&crate::system::Snapshot>, limits: Option<(Option<RateWindow>, Option<RateWindow>)>, d: &Dashboard) -> Card {
    let mut lines = vec!["This computer".to_string()];
    match snap {
        Some(s) => {
            if let Some((_, r)) = &s.disk {
                lines.push(format!("Disk      {:.0}% full, {:.1} GB free", r.used_pct(), r.free_gb()));
            }
            lines.push(format!("Memory    {:.0}% used, {} of {} free", s.mem_used_ratio() * 100.0, gib(s.mem_available), gib(s.mem_total)));
            if s.swap_total > 0 {
                lines.push(format!("Swap      {} of {} used", gib(s.swap_used), gib(s.swap_total)));
            }
            if let Some(cpu) = s.cpu_pct {
                lines.push(format!("CPU       {cpu:.0}% on {} cores, load {:.1}", s.cores, s.load[0]));
            }
        }
        None => lines.push("No reading yet; it comes in a second.".to_string()),
    }
    lines.extend([String::new(), "Claude usage".to_string()]);
    match limits {
        Some((five, seven)) => {
            let parts: Vec<String> = [limit("5 hours", five), limit("7 days", seven)].into_iter().flatten().collect();
            if parts.is_empty() {
                lines.push("No session has reported it yet.".to_string());
            }
            lines.extend(parts);
        }
        None => lines.push("No session has reported it yet.".to_string()),
    }
    lines.extend([String::new(), "jazari".to_string()]);
    if let Some(s) = snap {
        let cpu = s.own_cpu.map_or_else(|| "measuring".to_string(), |c| format!("{c:.1}% of one core"));
        lines.push(format!("CPU       {cpu}"));
        lines.push(format!("Memory    {}", crate::clean::fmt_bytes(s.own_mem)));
        if let Some(data) = s.own_data {
            lines.push(format!("Data      {} in its data folder", crate::clean::fmt_bytes(data)));
        }
    }
    let on = |b: bool| if b { "on" } else { "off" };
    lines.push(format!("Alerts    {} · attention {}", on(d.alerts_on), d.attention.as_str()));
    Card::new("/system", lines)
}

/// `/sessions`: every listed session in one line each.
pub fn sessions(list: &[&Session], compact_window: Option<u64>, now: f64) -> Card {
    if list.is_empty() {
        return Card::new("/sessions", vec!["No sessions.".to_string()]);
    }
    let width = list.iter().map(|s| s.name().chars().count()).max().unwrap_or(0).min(32);
    let lines = list
        .iter()
        .map(|s| {
            let name = crate::hook::truncate(&s.name(), width);
            let ctx = s.context(compact_window).map_or_else(|| "    ".to_string(), |c| format!("{:>3.0}%", c.used_ratio() * 100.0));
            format!("{name:<width$}  {ctx}  {:<22} {}", status_word(s.status), ago(now - s.status_since))
        })
        .collect();
    Card::new("/sessions", lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_names_the_session_its_state_and_what_waits() {
        let mut s = Session::new("abc", 1.0);
        s.cwd = "/p/shop".into();
        s.status = Status::Question;
        s.status_since = 100.0;
        s.model = Some("claude-opus-5-5".into());
        let card = info(&s, None, Some("a question"), 160.0);
        assert_eq!(card.title, "/info");
        let text = card.text();
        assert!(text.contains("waits for your answer for 1m"), "{text}");
        assert!(text.contains("Model     claude-opus-5-5"));
        assert!(text.contains("Waits     a question"));
        assert!(card.at.ends_with('Z') && card.at.contains('T'));
    }

    #[test]
    fn system_says_when_nothing_is_known_yet() {
        let d = Dashboard { alerts_on: true, attention: crate::attention::Mode::Frame };
        let text = system(None, None, &d).text();
        assert!(text.contains("No reading yet"));
        assert!(text.contains("No session has reported"));
        assert!(text.contains("attention frame"));
        let limits = Some((Some(RateWindow { used_pct: 80.4, resets_at: None }), Some(RateWindow { used_pct: 22.0, resets_at: None })));
        let text = system(None, limits, &d).text();
        assert!(text.contains("5 hours   80% used\n7 days    22% used"), "{text}");
    }

    #[test]
    fn system_groups_the_machine_the_usage_and_jazari_with_a_blank_line_between() {
        let d = Dashboard { alerts_on: true, attention: crate::attention::Mode::Tint };
        let snap = crate::system::Snapshot { mem_total: 16 << 30, mem_available: 4 << 30, cores: 10, cpu_pct: Some(15.0), own_cpu: Some(0.4), own_mem: 38_000_000, own_data: Some(12_000_000), ..Default::default() };
        let text = system(Some(&snap), None, &d).text();
        let groups: Vec<&str> = text.split("\n\n").collect();
        assert_eq!(groups.len(), 3, "{text}");
        assert!(groups[0].starts_with("This computer\n") && groups[0].contains("CPU       15% on 10 cores"));
        assert!(groups[1].starts_with("Claude usage\n"));
        assert!(groups[2].starts_with("jazari\n") && groups[2].contains("CPU       0.4% of one core") && groups[2].contains("Memory    38 MB") && groups[2].contains("Data      12 MB"), "{text}");
    }

    #[test]
    fn sessions_lists_one_line_each() {
        let mut a = Session::new("a", 1.0);
        a.title = Some("fix login".into());
        a.status = Status::Active;
        let b = Session::new("b", 1.0);
        let card = sessions(&[&a, &b], None, 10.0);
        assert_eq!(card.lines.len(), 2);
        assert!(card.lines[0].starts_with("fix login") && card.lines[0].contains("working"));
        assert_eq!(sessions(&[], None, 0.0).lines, vec!["No sessions."]);
    }
}
