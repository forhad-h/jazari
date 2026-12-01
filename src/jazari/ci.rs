//! CI on GitHub, for a product that turns it on (`jazari build ci <product> on`).
//!
//! Workers can't reach GitHub: they have no credentials, and the proxy limits their network. So
//! the harness runs the product's own GitHub workflows for them:
//! - After a branch passes the local gates, the host pushes that one task branch to `origin`, with
//!   an explicit refspec and a lease on that ref only. Nothing else is pushed, merged or opened on
//!   GitHub, and no worker ever sees a token.
//! - The supervisor reads the workflow runs for that branch and commit with `gh` on later ticks,
//!   so the tick loop never waits for them.
//! - After the merge, the host deletes that remote branch, and only while it is still at the
//!   commit that jazari pushed.

use std::path::Path;
use std::process::{Command, Stdio};

/// How long CI may take before it counts as timed out.
pub const TIMEOUT_SECS: f64 = 45.0 * 60.0;
/// How long to wait for the first workflow run before the push counts as starting none.
pub const NO_RUN_SECS: f64 = 10.0 * 60.0;
/// How often the runs of one branch are read.
pub const POLL_SECS: f64 = 60.0;
/// The most log text a fix task gets from a failed run.
const LOG_CHARS: usize = 3000;

/// One workflow run on GitHub.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub id: i64,
    pub name: String,
    /// `queued`, `in_progress`, `completed`, and so on.
    pub status: String,
    /// When completed: `success`, `failure`, `cancelled`, `skipped`, and so on.
    pub conclusion: String,
}

/// GitHub as the supervisor uses it, so tests run without git remotes, `gh` or a network.
pub trait GitHub {
    /// The `owner/name` of the repo's `origin`, when `origin` is on GitHub.
    fn origin(&self, repo: &Path) -> Option<String>;
    /// Why `gh` can't be used now (missing, or not logged in). None when it is ready.
    fn gh_problem(&self) -> Option<String>;
    /// Pushes `refs/heads/<branch>` to `origin` (see [`super::git::push_args`]). `lease` is the
    /// commit that the remote branch must have now; None means it must not exist yet.
    fn push(&self, repo: &Path, branch: &str, lease: Option<&str>) -> anyhow::Result<()>;
    /// Deletes the remote branch, only while it still points at `sha`.
    fn delete(&self, repo: &Path, branch: &str, sha: &str) -> anyhow::Result<()>;
    /// The workflow runs for a branch at one commit.
    fn runs(&self, repo: &Path, slug: &str, branch: &str, sha: &str) -> anyhow::Result<Vec<Run>>;
    /// The names of a run's failed jobs, and the end of their log.
    fn failure(&self, repo: &Path, slug: &str, run: i64) -> (Vec<String>, String);
}

/// The real GitHub: `git` for the push and `gh` for the runs, both on the host.
pub struct Gh;

impl GitHub for Gh {
    fn origin(&self, repo: &Path) -> Option<String> {
        super::git::origin_url(repo).and_then(|u| slug(&u))
    }

    fn gh_problem(&self) -> Option<String> {
        match gh(Path::new("."), &["auth", "status", "--hostname", "github.com"]) {
            Ok(_) => None,
            Err(e) if e.to_string().contains("not found") => Some("the GitHub CLI (`gh`) is not installed".into()),
            Err(_) => Some("the GitHub CLI (`gh`) is not logged in. Run `gh auth login`".into()),
        }
    }

    fn push(&self, repo: &Path, branch: &str, lease: Option<&str>) -> anyhow::Result<()> {
        super::git::push_branch(repo, branch, lease)
    }

    fn delete(&self, repo: &Path, branch: &str, sha: &str) -> anyhow::Result<()> {
        super::git::delete_remote_branch(repo, branch, sha)
    }

    fn runs(&self, repo: &Path, slug: &str, branch: &str, sha: &str) -> anyhow::Result<Vec<Run>> {
        let out = gh(repo, &["run", "list", "--repo", slug, "--branch", branch, "--commit", sha, "--limit", "50", "--json", "databaseId,workflowName,status,conclusion"])?;
        parse_runs(&out)
    }

    fn failure(&self, repo: &Path, slug: &str, run: i64) -> (Vec<String>, String) {
        let id = run.to_string();
        let jobs = gh(repo, &["run", "view", &id, "--repo", slug, "--json", "jobs"]).map(|o| failed_jobs(&o)).unwrap_or_default();
        let log = gh(repo, &["run", "view", &id, "--repo", slug, "--log-failed"]).unwrap_or_default();
        (jobs, tail(&log, LOG_CHARS))
    }
}

/// Runs `gh` without prompts and returns its output.
fn gh(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("gh")
        .current_dir(dir)
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow::anyhow!("gh not found: {e}"))?;
    anyhow::ensure!(out.status.success(), "gh {} failed: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&out.stderr).trim());
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `owner/name` from a GitHub remote URL (https or ssh), or None for any other host.
pub fn slug(url: &str) -> Option<String> {
    let url = url.trim();
    let path = ["https://github.com/", "http://github.com/", "ssh://git@github.com/", "git@github.com:"].iter().find_map(|p| url.strip_prefix(p))?;
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = path.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(o), Some(n), None) if !o.is_empty() && !n.is_empty() => Some(format!("{o}/{n}")),
        _ => None,
    }
}

fn parse_runs(json: &str) -> anyhow::Result<Vec<Run>> {
    let v: serde_json::Value = serde_json::from_str(json)?;
    let text = |r: &serde_json::Value, k: &str| r[k].as_str().unwrap_or("").to_string();
    Ok(v.as_array()
        .map(|a| a.iter().map(|r| Run { id: r["databaseId"].as_i64().unwrap_or(0), name: text(r, "workflowName"), status: text(r, "status"), conclusion: text(r, "conclusion") }).collect())
        .unwrap_or_default())
}

fn failed_jobs(json: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let bad = |c: &str| !matches!(c, "success" | "skipped" | "neutral" | "");
    v["jobs"].as_array().map(|a| a.iter().filter(|j| bad(j["conclusion"].as_str().unwrap_or(""))).filter_map(|j| j["name"].as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The last `max` characters of a text, so a fix task gets the end of a log, where errors are.
pub fn tail(text: &str, max: usize) -> String {
    let text = text.trim();
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    format!("…{}", text.chars().skip(n - max).collect::<String>())
}

/// Where CI stands for one pushed commit.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Runs are queued or running, or none started yet.
    Waiting,
    /// Every run finished well. The workflows' names.
    Passed(Vec<String>),
    /// This run failed.
    Failed(Run),
    /// No run started for the branch within [`NO_RUN_SECS`].
    NoRun,
    /// Runs still not finished after [`TIMEOUT_SECS`]. The unfinished workflows' names.
    TimedOut(Vec<String>),
}

/// Judges the runs of a commit that was pushed `waited` seconds ago. A failed run counts at once,
/// even while other runs still go on.
pub fn state(runs: &[Run], waited: f64) -> State {
    let ok = |c: &str| matches!(c, "success" | "skipped" | "neutral");
    if let Some(r) = runs.iter().find(|r| r.status == "completed" && !ok(&r.conclusion)) {
        return State::Failed(r.clone());
    }
    let open: Vec<String> = runs.iter().filter(|r| r.status != "completed").map(|r| r.name.clone()).collect();
    match (runs.is_empty(), open.is_empty()) {
        (true, _) if waited >= NO_RUN_SECS => State::NoRun,
        (true, _) => State::Waiting,
        (false, true) => State::Passed(runs.iter().map(|r| r.name.clone()).collect()),
        (false, false) if waited >= TIMEOUT_SECS => State::TimedOut(open),
        (false, false) => State::Waiting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, status: &str, conclusion: &str) -> Run {
        Run { id: 1, name: name.into(), status: status.into(), conclusion: conclusion.into() }
    }

    #[test]
    fn only_a_github_origin_has_a_slug() {
        for url in ["https://github.com/acme/shop.git", "git@github.com:acme/shop.git", "ssh://git@github.com/acme/shop", "https://github.com/acme/shop/"] {
            assert_eq!(slug(url).as_deref(), Some("acme/shop"), "{url}");
        }
        for url in ["https://gitlab.com/acme/shop.git", "/repos/shop", "https://github.com/acme", "https://github.com.evil.io/acme/shop"] {
            assert_eq!(slug(url), None, "{url}");
        }
    }

    #[test]
    fn runs_pass_fail_wait_or_time_out() {
        assert_eq!(state(&[], 60.0), State::Waiting);
        assert_eq!(state(&[], NO_RUN_SECS), State::NoRun);
        assert_eq!(state(&[run("CI", "in_progress", "")], 60.0), State::Waiting);
        assert_eq!(state(&[run("CI", "completed", "success"), run("Lint", "completed", "skipped")], 60.0), State::Passed(vec!["CI".into(), "Lint".into()]));
        assert_eq!(state(&[run("CI", "queued", ""), run("Lint", "completed", "failure")], 60.0), State::Failed(run("Lint", "completed", "failure")), "a failure counts at once");
        assert_eq!(state(&[run("CI", "in_progress", "")], TIMEOUT_SECS), State::TimedOut(vec!["CI".into()]));
        assert!(matches!(state(&[run("CI", "completed", "cancelled")], 60.0), State::Failed(_)));
    }

    #[test]
    fn gh_output_is_read_into_runs_and_failed_jobs() {
        let runs = parse_runs(r#"[{"databaseId": 42, "workflowName": "CI", "status": "completed", "conclusion": "failure"}]"#).unwrap();
        assert_eq!(runs, vec![Run { id: 42, name: "CI".into(), status: "completed".into(), conclusion: "failure".into() }]);
        let jobs = failed_jobs(r#"{"jobs": [{"name": "test (ubuntu-latest)", "conclusion": "success"}, {"name": "test (windows-latest)", "conclusion": "failure"}]}"#);
        assert_eq!(jobs, vec!["test (windows-latest)"]);
        assert_eq!(tail("abcdef", 3), "…def");
        assert_eq!(tail("abc", 3), "abc");
    }
}
