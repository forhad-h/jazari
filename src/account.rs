//! Which Claude account is signed in. Claude Code keeps the signed-in account in `.claude.json`
//! (`oauthAccount`); jazari only reads it. `/login` inside a running session rewrites it, so the
//! dashboard can see a switch without a restart.

use crate::model::StatusSnapshot;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Claude Code's config file: `$CLAUDE_CONFIG_DIR/.claude.json`, else `~/.claude.json`.
pub fn config_path() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(".claude.json"),
        None => dirs::home_dir().unwrap_or_default().join(".claude.json"),
    }
}

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "oauthAccount")]
    oauth_account: Option<Login>,
}

#[derive(Deserialize)]
struct Login {
    #[serde(rename = "accountUuid")]
    account: Option<String>,
    #[serde(rename = "organizationUuid")]
    organization: Option<String>,
}

/// What `path` says about the signed-in account. `None` means the file can't be read or parsed
/// right now (missing, or caught mid-write), so the caller keeps what it knew. `Some(None)` means
/// it holds no signed-in account, as with an API key. The id joins the account and organization,
/// because a switch of organization changes the limits too.
pub fn read(path: &Path) -> Option<Option<String>> {
    let config: Config = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(config.oauth_account.and_then(|l| l.account.map(|a| format!("{a}/{}", l.organization.unwrap_or_default()))))
}

/// The id of the account signed in now, or `None` when there is none or it can't be read.
pub fn current() -> Option<String> {
    read(&config_path()).flatten()
}

/// Which readings belong to the signed-in account.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// The account signed in now, when known.
    pub current: Option<String>,
    /// When a switch of account was seen. Reports with no account named, which an older jazari
    /// wrote, count only if they came after it.
    pub changed_at: Option<f64>,
}

impl Filter {
    /// A filter for the account signed in now, with no switch seen.
    pub fn now() -> Filter {
        Filter { current: current(), changed_at: None }
    }

    /// Whether a report written at `ts` for `account` (as the status line named it) belongs to the
    /// signed-in account. A report is kept when nothing says it is from another account.
    pub fn accepts(&self, account: Option<&str>, ts: f64) -> bool {
        match (account, self.current.as_deref()) {
            (Some(a), Some(c)) => a == c,
            _ => self.changed_at.is_none_or(|at| ts >= at),
        }
    }

    /// Drops the usage limits of a report that belongs to another account. Its context window and
    /// model stay, because they don't depend on the account.
    pub fn clean(&self, snap: &mut StatusSnapshot) {
        if !self.accepts(snap.account.as_deref(), snap.ts) {
            snap.five_hour = None;
            snap.seven_day = None;
        }
    }
}

/// Watches the config file for a switch of account. A poll costs one `stat`; the file is read
/// again only when its modified time or size changed.
pub struct Watcher {
    path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    pub filter: Filter,
}

impl Watcher {
    pub fn new(path: PathBuf) -> Watcher {
        let filter = Filter { current: read(&path).flatten(), changed_at: None };
        let stamp = stamp(&path);
        Watcher { path, stamp, filter }
    }

    /// Looks at the file at time `now`. True when the signed-in account changed since the last poll.
    pub fn poll(&mut self, now: f64) -> bool {
        let seen = stamp(&self.path);
        if seen == self.stamp {
            return false;
        }
        let Some(account) = read(&self.path) else { return false };
        self.stamp = seen;
        if account == self.filter.current {
            return false;
        }
        self.filter = Filter { current: account, changed_at: Some(now) };
        true
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, account: &str, org: &str, extra: usize) {
        let config = serde_json::json!({
            "projects": "x".repeat(extra),
            "oauthAccount": {"accountUuid": account, "organizationUuid": org, "emailAddress": "a@b.c"},
        });
        std::fs::write(path, config.to_string()).unwrap();
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jazari-account-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_account_and_organization() {
        let d = dir("read");
        let p = d.join(".claude.json");
        assert_eq!(read(&p), None, "a missing file is unknown");
        write(&p, "acc-1", "org-1", 0);
        assert_eq!(read(&p), Some(Some("acc-1/org-1".into())));
        std::fs::write(&p, r#"{"projects":{}}"#).unwrap();
        assert_eq!(read(&p), Some(None), "no signed-in account");
        std::fs::write(&p, r#"{"oauthAccount": {"acc"#).unwrap();
        assert_eq!(read(&p), None, "a half-written file is unknown");
    }

    #[test]
    fn watcher_sees_a_switch_and_ignores_other_writes() {
        let d = dir("watch");
        let p = d.join(".claude.json");
        write(&p, "acc-1", "org-1", 0);
        let mut w = Watcher::new(p.clone());
        assert!(!w.poll(10.0), "nothing changed");
        // Claude Code rewrites the file for other reasons all the time.
        write(&p, "acc-1", "org-1", 50);
        assert!(!w.poll(11.0));
        assert_eq!(w.filter.changed_at, None);
        // A half-written file is not a switch.
        std::fs::write(&p, "{").unwrap();
        assert!(!w.poll(12.0));
        assert_eq!(w.filter.current.as_deref(), Some("acc-1/org-1"));
        // The switch.
        write(&p, "acc-2", "org-2", 100);
        assert!(w.poll(13.0));
        assert_eq!(w.filter.current.as_deref(), Some("acc-2/org-2"));
        assert_eq!(w.filter.changed_at, Some(13.0));
        assert!(!w.poll(14.0), "seen once");
        // The same account in another organization changes the limits too.
        write(&p, "acc-2", "org-3", 150);
        assert!(w.poll(15.0));
    }

    #[test]
    fn a_report_of_the_old_account_loses_its_limits() {
        let w = report(40.0);
        let filter = Filter { current: Some("new".into()), changed_at: Some(100.0) };
        // Named for the old account.
        let mut old = StatusSnapshot { ts: 150.0, account: Some("old".into()), ..w.clone() };
        filter.clean(&mut old);
        assert!(old.five_hour.is_none() && old.window.is_some(), "limits go, context stays");
        // Named for the new account, even if written before the switch was seen.
        let mut new = StatusSnapshot { ts: 90.0, account: Some("new".into()), ..w.clone() };
        filter.clean(&mut new);
        assert!(new.five_hour.is_some());
        // Not named: kept only when written after the switch.
        let mut before = StatusSnapshot { ts: 99.0, ..w.clone() };
        filter.clean(&mut before);
        assert!(before.five_hour.is_none());
        let mut after = StatusSnapshot { ts: 101.0, ..w.clone() };
        filter.clean(&mut after);
        assert!(after.five_hour.is_some());
        // No switch seen: a report with no account is kept.
        let mut quiet = StatusSnapshot { ts: 1.0, ..w };
        Filter { current: Some("new".into()), changed_at: None }.clean(&mut quiet);
        assert!(quiet.five_hour.is_some());
    }

    fn report(pct: f64) -> StatusSnapshot {
        StatusSnapshot {
            window: Some(200_000),
            five_hour: Some(crate::model::RateWindow { used_pct: pct, resets_at: None }),
            ..Default::default()
        }
    }
}
