//! A task branch compared with the base branch, the product's checks on a branch, and the one
//! way that jazari writes to a task branch outside a worker: an update from the base branch.
//!
//! An update is mechanical and can be undone. The audit record keeps the old commit. jazari
//! updates a branch only when all of these are true:
//! - no worker of the product runs, because the checks restart the product's container;
//! - the branch does not change `team/checks.sh` or `team/EGRESS`;
//! - the base branch merges into the branch with no conflicts;
//! - the base branch's checks pass on the merged result, in the product's container;
//! - the branch still points at the commit that the caller expects.
//!
//! No model writes branch content here. The merge is a commit that git builds from two trees.

use super::git::{self, MergeTree};
use super::supervisor::{self, Checks, Deps, CHECKS};
use serde_json::json;
use std::path::PathBuf;

/// Where a branch stands compared with the base branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub base: String,
    /// The commits of the base branch that the branch does not have.
    pub behind: usize,
    /// The commits of the branch that the base branch does not have.
    pub ahead: usize,
    /// The files that conflict when the base branch is merged into the branch.
    pub conflicts: Vec<String>,
}

impl Standing {
    /// One line for each fact that needs attention, such as "behind main by 2 commits".
    pub fn flags(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.behind > 0 {
            out.push(format!("behind {} by {} commit{}", self.base, self.behind, if self.behind == 1 { "" } else { "s" }));
        }
        if !self.conflicts.is_empty() {
            out.push(format!("conflicts with {}: {}", self.base, self.conflicts.join(", ")));
        }
        out
    }
}

/// Compares `rev` with the base branch `base` in the repo at `repo`.
pub fn standing(repo: &std::path::Path, base: &str, rev: &str) -> anyhow::Result<Standing> {
    let base_head = git::head(repo, base).ok_or_else(|| anyhow::anyhow!("{base} isn't a branch of {}", repo.display()))?;
    let head = git::head(repo, rev).ok_or_else(|| anyhow::anyhow!("{rev} isn't in {}", repo.display()))?;
    let ahead = git::commits_ahead(repo, &base_head, &head);
    if git::is_ancestor(repo, &base_head, &head) {
        return Ok(Standing { base: base.into(), behind: 0, ahead, conflicts: Vec::new() });
    }
    let behind = git::commits_ahead(repo, &head, &base_head);
    let conflicts = match git::merge_tree(repo, &head, &base_head)? {
        MergeTree::Clean { .. } => Vec::new(),
        MergeTree::Conflict { files } => files,
    };
    Ok(Standing { base: base.into(), behind, ahead, conflicts })
}

/// The most newer commits of the base branch that [`conflict`] looks at.
const LOOKED_AT: usize = 200;

/// Why a branch can't take the base branch, with what the founder needs to choose how to go on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conflict {
    /// The branch's commit and the base branch's commit that were compared.
    pub head: String,
    pub base_head: String,
    /// The base branch's commits that the branch does not have.
    pub behind: usize,
    /// The files that conflict.
    pub files: Vec<String>,
    /// The newer commits of the base branch that change a conflicting file, `<sha> <subject>`,
    /// newest first.
    pub touching: Vec<String>,
    /// The branch's own commits, `<sha> <subject>`, newest first.
    pub tried: Vec<String>,
    /// The files that the branch changes.
    pub changed: Vec<String>,
}

/// The conflict between `rev` and the base branch `base`, or None when the base branch merges
/// into `rev` cleanly. Reads git only.
pub fn conflict(repo: &std::path::Path, base: &str, rev: &str) -> anyhow::Result<Option<Conflict>> {
    let s = standing(repo, base, rev)?;
    if s.conflicts.is_empty() {
        return Ok(None);
    }
    let base_head = git::head(repo, base).ok_or_else(|| anyhow::anyhow!("{base} isn't a branch of {}", repo.display()))?;
    let head = git::head(repo, rev).ok_or_else(|| anyhow::anyhow!("{rev} isn't in {}", repo.display()))?;
    let touching = git::log(repo, &head, &base_head)
        .into_iter()
        .take(LOOKED_AT)
        .filter(|line| {
            let sha = line.split(' ').next().unwrap_or_default();
            git::changed_files(repo, &format!("{sha}^"), sha).iter().any(|f| s.conflicts.contains(f))
        })
        .collect();
    Ok(Some(Conflict { tried: git::log(repo, &base_head, &head), changed: git::changed_files(repo, &base_head, &head), head, base_head, behind: s.behind, files: s.conflicts, touching }))
}

/// The files whose change on a branch keeps jazari from updating or retrying it on its own.
pub const PROTECTED: [&str; 2] = [CHECKS, super::egress::FILE];

/// The task's repo, base branch and branch.
struct Place {
    product: String,
    repo: PathBuf,
    base: String,
    branch: String,
}

fn place(d: &Deps, task: i64) -> anyhow::Result<(super::store::Task, Place)> {
    let t = d.store.task(task)?.ok_or_else(|| anyhow::anyhow!("no task #{task}"))?;
    let product = d.store.product(&t.product)?.ok_or_else(|| anyhow::anyhow!("no product called {}", t.product))?;
    let repo = PathBuf::from(&product.repo);
    let base = git::default_branch(&repo)?;
    let branch = super::worker::branch(&t);
    let p = Place { product: t.product.clone(), repo, base, branch };
    Ok((t, p))
}

/// A task of the product that runs now. The checks restart the product's container, so they
/// would stop that task's worker.
fn running(d: &Deps, product: &str) -> anyhow::Result<Option<i64>> {
    Ok(d.store.tasks(Some(product), 10_000)?.into_iter().find(|t| t.status == "running").map(|t| t.id))
}

/// The merge of `base_head` into `rev`, as a commit that no branch points at yet. The branch is
/// the first parent, so the commit looks like a merge of the base branch into the branch.
fn merge_commit(p: &Place, rev: &str, base_head: &str) -> anyhow::Result<Result<String, Vec<String>>> {
    match git::merge_tree(&p.repo, rev, base_head)? {
        MergeTree::Conflict { files } => Ok(Err(files)),
        MergeTree::Clean { tree } => Ok(Ok(git::commit_tree(&p.repo, &tree, &[rev, base_head], &format!("Merge {} into {}", p.base, p.branch))?)),
    }
}

/// Runs the base branch's checks on `commit`, in the product's container, from a fresh clone.
fn checks_at(d: &Deps, p: &Place, task: i64, commit: &str) -> anyhow::Result<Checks> {
    let (script, _) = supervisor::checks_script(d, &p.repo, &p.base, commit);
    let work = (d.work)(&p.product);
    let hosts = super::egress::hosts(git::show(&p.repo, &p.base, super::egress::FILE).as_deref());
    let container = (d.ensure)(&p.product, &work.to_string_lossy(), &hosts)?;
    let (checks, _) = supervisor::checks_on(d, &container, &work, &format!("branch-check-{task}"), |dir| git::clone_at(&p.repo, dir, commit), script.as_deref(), &[]);
    Ok(checks)
}

/// The result of a check as the founder reads it: passed or failed, and the end of the log.
pub fn checked_text(c: &Checked) -> String {
    let on = match &c.merged_with {
        Some(base) => format!("{} ({}) with {} merged in", c.branch, git_short(&c.rev), git_short(base)),
        None => format!("{} ({})", c.branch, git_short(&c.rev)),
    };
    let verdict = match (c.checks.passed, c.checks.missing) {
        (_, true) => "No team/checks.sh on main or on the branch, so nothing ran".to_string(),
        (true, _) => "The checks passed".to_string(),
        (false, _) => "The checks failed".to_string(),
    };
    let tail: Vec<&str> = c.checks.log.lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect();
    if tail.is_empty() { format!("{verdict} on {on}.") } else { format!("{verdict} on {on}. The last lines:\n{}", tail.join("\n")) }
}

fn git_short(rev: &str) -> &str {
    &rev[..rev.len().min(9)]
}

/// What [`check_branch`] found.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub branch: String,
    /// The branch's commit that was checked.
    pub rev: String,
    /// With a merged check: the base branch's commit that was merged into `rev` for the checks.
    pub merged_with: Option<String>,
    pub checks: Checks,
}

/// Runs the base branch's `team/checks.sh` on a task's branch in the product's container, the
/// same way as the supervisor does. With `merged`, the checks run on the merge of the base branch
/// into the branch. Nothing is written to the branch.
pub fn check_branch(d: &Deps, task: i64, merged: bool) -> anyhow::Result<Checked> {
    let (_, p) = place(d, task)?;
    if let Some(id) = running(d, &p.product)? {
        anyhow::bail!("task #{id} of {} runs now. The checks restart the product's container, so try again after it ends.", p.product);
    }
    let rev = git::head(&p.repo, &format!("refs/heads/{}", p.branch)).ok_or_else(|| anyhow::anyhow!("task #{task} has no branch yet"))?;
    let (target, merged_with) = if merged {
        let base_head = git::head(&p.repo, &format!("refs/heads/{}", p.base)).ok_or_else(|| anyhow::anyhow!("{} isn't a branch", p.base))?;
        match merge_commit(&p, &rev, &base_head)? {
            Ok(commit) => (commit, Some(base_head)),
            Err(files) => anyhow::bail!("{} conflicts with {}: {}. The merged checks can't run.", p.branch, p.base, files.join(", ")),
        }
    } else {
        (rev.clone(), None)
    };
    let checks = checks_at(d, &p, task, &target)?;
    (d.audit)("branch.checks", json!({ "task": task, "branch": p.branch, "rev": rev, "merged_with": merged_with, "passed": checks.passed, "missing": checks.missing }));
    Ok(Checked { branch: p.branch, rev, merged_with, checks })
}

/// What [`update`] did.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The branch moved from `old` to `new`, the merge of `base_head` into `old`.
    Updated { branch: String, old: String, new: String, base: String, base_head: String, checks: Checks },
    /// The branch already has every commit of the base branch.
    UpToDate,
    /// The task has no branch yet.
    NoBranch,
    /// This task of the product runs now.
    Running(i64),
    /// The branch changes these protected files, so only the founder decides.
    Protected(Vec<String>),
    /// These files conflict, so a worker must merge them.
    Conflict(Vec<String>),
    /// The checks failed on the merged result.
    ChecksFailed(Checks),
    /// The branch does not point at the expected commit. `found` is where it points now.
    Changed { found: Option<String> },
}

/// Merges the base branch into a task's branch and moves the branch, but only from `expected`.
/// See the module notes for every condition. A refusal writes nothing.
pub fn update(d: &Deps, task: i64, expected: &str) -> anyhow::Result<Update> {
    let (t, p) = place(d, task)?;
    anyhow::ensure!(git::valid_branch(&p.branch), "refusing to update {:?}: not a jazari task branch", p.branch);
    if t.status == "running" {
        return Ok(Update::Running(t.id));
    }
    if let Some(id) = running(d, &p.product)? {
        return Ok(Update::Running(id));
    }
    let branch_ref = format!("refs/heads/{}", p.branch);
    let Some(now) = git::head(&p.repo, &branch_ref) else {
        return Ok(if t.branch.is_some() { Update::Changed { found: None } } else { Update::NoBranch });
    };
    if now != expected {
        return Ok(Update::Changed { found: Some(now) });
    }
    let base_head = git::head(&p.repo, &format!("refs/heads/{}", p.base)).ok_or_else(|| anyhow::anyhow!("{} isn't a branch", p.base))?;
    let touched: Vec<String> = git::try_changed_files(&p.repo, &base_head, expected)?.into_iter().filter(|f| PROTECTED.contains(&f.as_str())).collect();
    if !touched.is_empty() {
        return Ok(Update::Protected(touched));
    }
    if git::is_ancestor(&p.repo, &base_head, expected) {
        return Ok(Update::UpToDate);
    }
    let new = match merge_commit(&p, expected, &base_head)? {
        Ok(commit) => commit,
        Err(files) => return Ok(Update::Conflict(files)),
    };
    let checks = checks_at(d, &p, task, &new)?;
    if !checks.passed && !checks.missing {
        return Ok(Update::ChecksFailed(checks));
    }
    // The checks take minutes, and a worker can start in that time. Its own result would then
    // replace this update, so jazari does not move the branch.
    if let Some(id) = running(d, &p.product)? {
        return Ok(Update::Running(id));
    }
    if let Err(e) = git::move_branch(&p.repo, &p.branch, &new, expected) {
        let found = git::head(&p.repo, &branch_ref);
        if found.as_deref() != Some(expected) {
            return Ok(Update::Changed { found });
        }
        return Err(e);
    }
    (d.audit)("branch.update", json!({ "task": task, "branch": p.branch, "old": expected, "new": new, "base": p.base, "base_head": base_head, "checks_missing": checks.missing }));
    Ok(Update::Updated { branch: p.branch, old: expected.into(), new, base: p.base, base_head, checks })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use super::super::git::tests::{commit, repo};
    use super::super::limits::{Caps, Plan};
    use super::super::schedule;
    use super::super::store::{NewTask, Store};
    use super::super::supervisor::Button;
    use super::super::worker::Runner;
    use std::cell::RefCell;
    use std::path::Path;

    /// Answers each checks run with the next exit code (0 when none is left), and keeps the
    /// folder and command of each run.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) codes: RefCell<Vec<i32>>,
        pub(crate) runs: RefCell<Vec<(String, Vec<String>)>>,
    }

    impl Runner for Fake {
        fn run(&self, _c: &str, dir: &str, command: &[String], _t: bool, line: &mut dyn FnMut(&str)) -> anyhow::Result<i32> {
            self.runs.borrow_mut().push((dir.into(), command.to_vec()));
            line("checks ran");
            let mut c = self.codes.borrow_mut();
            Ok(if c.is_empty() { 0 } else { c.remove(0) })
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A product repo with a checks script on main, and task #1 with its branch made from main.
    pub(crate) struct World {
        pub(crate) repo: PathBuf,
        work: PathBuf,
        pub(crate) store: Store,
        pub(crate) runner: Fake,
        audit: RefCell<Vec<(String, serde_json::Value)>>,
    }

    impl World {
        pub(crate) fn new(name: &str) -> Self {
            let repo = repo(&format!("branch-{name}"));
            commit(&repo, "team/checks.sh", "#!/bin/sh\nmake test\n");
            git(&repo, &["branch", "jazari/task-1"]);
            let store = Store::memory();
            store.add_product("shop", &repo.to_string_lossy(), 0.0).unwrap();
            let id = store.add_task(&NewTask { product: "shop", role: "backend-engineer", title: "Rate-limit login", ..Default::default() }, 0.0).unwrap();
            store.set_status(id, "blocked", None, Some("jazari/task-1"), 1.0).unwrap();
            let work = repo.with_extension("work");
            World { repo, work, store, runner: Fake::default(), audit: RefCell::default() }
        }

        /// A commit on the task branch, with main checked out again afterwards.
        pub(crate) fn on_branch(&self, file: &str, text: &str) {
            git(&self.repo, &["switch", "-q", "jazari/task-1"]);
            commit(&self.repo, file, text);
            git(&self.repo, &["switch", "-q", "main"]);
        }

        pub(crate) fn head(&self, rev: &str) -> String {
            git::head(&self.repo, rev).unwrap()
        }

        pub(crate) fn with<R>(&self, f: impl FnOnce(&Deps) -> R) -> R {
            self.with_runner(&self.runner, f)
        }

        fn with_runner<R>(&self, runner: &dyn Runner, f: impl FnOnce(&Deps) -> R) -> R {
            let tokens = || schedule::Tokens::single(Caps::default(), Plan::Max5.profile());
            let secret = |_id: &str| -> Option<String> { None };
            let now = || 2.0;
            let paused = || false;
            let work = |_p: &str| self.work.clone();
            let ensure = |p: &str, _w: &str, _h: &[String]| Ok(format!("jazari-{p}"));
            let denied = |_p: &str, _s: f64| Vec::new();
            let reset = |_c: &str| Ok(());
            let skills = |_w: &Path| Ok(());
            let llm = |_s: &str, _p: &str, _sc: &str| Ok(json!({}));
            let calibrate = || Ok(None);
            let profile_file = |_t: &str| {};
            let notify = |_t: &str, _b: &[Button]| {};
            let audit = |k: &str, v: serde_json::Value| self.audit.borrow_mut().push((k.to_string(), v));
            let d = Deps {
                store: &self.store,
                runner,
                repo: &supervisor::Git,
                github: &super::super::ci::Gh,
                profile: Plan::Max5.profile(),
                tokens: &tokens,
                secret: &secret,
                now: &now,
                paused: &paused,
                work: &work,
                ensure: &ensure,
                denied: &denied,
                reset: &reset,
                skills: &skills,
                llm: &llm,
                retro_llm: &llm,
                calibrate: &calibrate,
                profile_file: &profile_file,
                notify: &notify,
                audit: &audit,
                build_dir: None,
            };
            f(&d)
        }

        fn audited(&self, kind: &str) -> Vec<serde_json::Value> {
            self.audit.borrow().iter().filter(|(k, _)| k == kind).map(|(_, v)| v.clone()).collect()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.repo);
            let _ = std::fs::remove_dir_all(&self.work);
        }
    }

    #[test]
    fn the_standing_says_behind_ahead_and_conflicts() {
        let w = World::new("standing");
        let s = standing(&w.repo, "main", "jazari/task-1").unwrap();
        assert_eq!((s.behind, s.ahead, s.flags()), (0, 0, Vec::<String>::new()), "a new branch is up to date");
        w.on_branch("task.txt", "task\n");
        let s = standing(&w.repo, "main", "jazari/task-1").unwrap();
        assert_eq!((s.behind, s.ahead), (0, 1));
        assert!(s.flags().is_empty(), "a branch that is only ahead needs no attention");
        commit(&w.repo, "a.txt", "a\n");
        commit(&w.repo, "b.txt", "b\n");
        let s = standing(&w.repo, "main", "jazari/task-1").unwrap();
        assert_eq!((s.behind, s.ahead, s.conflicts.clone()), (2, 1, Vec::<String>::new()));
        assert_eq!(s.flags(), vec!["behind main by 2 commits"]);
        w.on_branch("README.md", "# task side\n");
        commit(&w.repo, "README.md", "# main side\n");
        let s = standing(&w.repo, "main", "jazari/task-1").unwrap();
        assert_eq!(s.flags(), vec!["behind main by 3 commits", "conflicts with main: README.md"]);
        assert!(standing(&w.repo, "main", "jazari/task-9").is_err());
    }

    #[test]
    fn a_conflict_names_its_files_the_main_commits_that_change_them_and_what_the_branch_tried() {
        let w = World::new("conflict");
        w.on_branch("package.json", "{\"name\": \"task\"}\n");
        assert_eq!(conflict(&w.repo, "main", "jazari/task-1").unwrap(), None, "a branch that is only ahead has no conflict");
        commit(&w.repo, "docs.md", "docs\n");
        assert_eq!(conflict(&w.repo, "main", "jazari/task-1").unwrap(), None, "a branch that is only behind has no conflict");
        commit(&w.repo, "package.json", "{\"name\": \"main\"}\n");
        commit(&w.repo, "other.md", "other\n");
        let c = conflict(&w.repo, "main", "jazari/task-1").unwrap().expect("a conflict");
        assert_eq!((c.files.clone(), c.behind, c.changed.clone()), (vec!["package.json".to_string()], 3, vec!["package.json".to_string()]));
        assert_eq!(c.touching.len(), 1, "only the main commit that changes the file: {:?}", c.touching);
        assert!(c.touching[0].ends_with(" package.json"), "{:?}", c.touching);
        assert_eq!(c.tried.len(), 1);
        assert_eq!((c.head, c.base_head), (w.head("jazari/task-1"), w.head("main")));
    }

    #[test]
    fn an_update_merges_main_runs_the_checks_and_moves_the_branch() {
        let w = World::new("update");
        w.on_branch("task.txt", "task\n");
        commit(&w.repo, "main.txt", "main\n");
        let old = w.head("jazari/task-1");
        let main = w.head("main");
        let Update::Updated { old: o, new, base_head, checks, .. } = w.with(|d| update(d, 1, &old)).unwrap() else { panic!("updated") };
        assert_eq!((o.as_str(), base_head.as_str(), checks.passed), (old.as_str(), main.as_str(), true));
        assert_eq!(w.head("jazari/task-1"), new);
        assert!(git::is_ancestor(&w.repo, &main, &new) && git::is_ancestor(&w.repo, &old, &new));
        let runs = w.runner.runs.borrow();
        assert_eq!(runs.len(), 1, "the checks ran one time");
        assert!(runs[0].0.ends_with("branch-check-1") && runs[0].1.iter().any(|a| a.contains("make test")), "{runs:?}");
        assert!(!w.work.join("branch-check-1").exists(), "the scratch clone is removed");
        let a = w.audited("branch.update");
        assert_eq!((a[0]["old"].as_str(), a[0]["new"].as_str()), (Some(old.as_str()), Some(new.as_str())), "the audit record keeps the old commit");
        drop(runs);
        assert_eq!(w.with(|d| update(d, 1, &new)).unwrap(), Update::UpToDate);
    }

    #[test]
    fn an_update_refuses_a_conflict_and_failed_checks_and_writes_nothing() {
        let w = World::new("refuse");
        w.on_branch("README.md", "# task side\n");
        commit(&w.repo, "README.md", "# main side\n");
        let old = w.head("jazari/task-1");
        assert_eq!(w.with(|d| update(d, 1, &old)).unwrap(), Update::Conflict(vec!["README.md".into()]));
        assert!(w.runner.runs.borrow().is_empty(), "no checks run for a conflict");
        let w = World::new("failing");
        w.on_branch("task.txt", "task\n");
        commit(&w.repo, "main.txt", "main\n");
        let old = w.head("jazari/task-1");
        w.runner.codes.borrow_mut().push(1);
        let Update::ChecksFailed(c) = w.with(|d| update(d, 1, &old)).unwrap() else { panic!("the checks failed") };
        assert!(!c.passed && c.log.contains("exit code 1"));
        assert_eq!(w.head("jazari/task-1"), old);
        assert!(w.audited("branch.update").is_empty());
    }

    #[test]
    fn an_update_refuses_a_running_task_and_a_change_to_the_checks_or_the_hosts() {
        let w = World::new("running");
        w.on_branch("task.txt", "task\n");
        commit(&w.repo, "main.txt", "main\n");
        let old = w.head("jazari/task-1");
        w.store.set_status(1, "running", None, None, 2.0).unwrap();
        assert_eq!(w.with(|d| update(d, 1, &old)).unwrap(), Update::Running(1));
        w.store.set_status(1, "blocked", None, None, 3.0).unwrap();
        let other = w.store.add_task(&NewTask { product: "shop", role: "designer", title: "Logo", ..Default::default() }, 0.0).unwrap();
        w.store.set_status(other, "running", None, None, 3.0).unwrap();
        assert_eq!(w.with(|d| update(d, 1, &old)).unwrap(), Update::Running(other), "the checks would restart the other worker's container");
        assert!(w.with(|d| check_branch(d, 1, false)).unwrap_err().to_string().contains(&format!("task #{other}")));
        assert!(w.runner.runs.borrow().is_empty());

        for (i, file) in PROTECTED.iter().enumerate() {
            let w = World::new(&format!("protected-{i}"));
            w.on_branch(file, "changed\n");
            commit(&w.repo, "main.txt", "main\n");
            let old = w.head("jazari/task-1");
            assert_eq!(w.with(|d| update(d, 1, &old)).unwrap(), Update::Protected(vec![file.to_string()]));
            assert_eq!(w.head("jazari/task-1"), old);
        }
    }

    #[test]
    fn an_update_refuses_a_rename_of_the_checks_and_a_git_failure() {
        let w = World::new("rename");
        git(&w.repo, &["switch", "-q", "jazari/task-1"]);
        git(&w.repo, &["mv", "team/checks.sh", "team/checks.old"]);
        git(&w.repo, &["commit", "-qm", "move the checks"]);
        git(&w.repo, &["switch", "-q", "main"]);
        commit(&w.repo, "main.txt", "main\n");
        let old = w.head("jazari/task-1");
        assert_eq!(w.with(|d| update(d, 1, &old)).unwrap(), Update::Protected(vec![CHECKS.to_string()]), "a rename names the old path too");
        assert_eq!(w.head("jazari/task-1"), old);
        // When git can't list the changed files, nothing moves.
        assert!(git::try_changed_files(&w.repo, "main", "no-such-rev").is_err());
    }

    #[test]
    fn an_update_moves_the_branch_only_from_the_expected_commit() {
        let w = World::new("cas");
        w.on_branch("task.txt", "task\n");
        let seen = w.head("jazari/task-1");
        w.on_branch("more.txt", "more\n");
        commit(&w.repo, "main.txt", "main\n");
        let now = w.head("jazari/task-1");
        assert_eq!(w.with(|d| update(d, 1, &seen)).unwrap(), Update::Changed { found: Some(now.clone()) });
        assert_eq!(w.head("jazari/task-1"), now);
        assert!(w.runner.runs.borrow().is_empty());

        // The branch moves while the checks run: the compare-and-swap refuses to overwrite it.
        struct Moves<'a>(&'a World);
        impl Runner for Moves<'_> {
            fn run(&self, _c: &str, _d: &str, _cmd: &[String], _t: bool, _l: &mut dyn FnMut(&str)) -> anyhow::Result<i32> {
                self.0.on_branch("late.txt", "late\n");
                Ok(0)
            }
        }
        let moves = Moves(&w);
        let late = w.with_runner(&moves, |d| update(d, 1, &now)).unwrap();
        let after = w.head("jazari/task-1");
        assert_ne!(after, now);
        assert_eq!(late, Update::Changed { found: Some(after) });
        assert!(w.audited("branch.update").is_empty());
    }

    #[test]
    fn the_checks_run_on_the_branch_or_on_its_merge_with_main() {
        let w = World::new("checks");
        w.on_branch("task.txt", "task\n");
        commit(&w.repo, "main.txt", "main\n");
        let rev = w.head("jazari/task-1");
        let c = w.with(|d| check_branch(d, 1, false)).unwrap();
        assert_eq!((c.rev.as_str(), c.merged_with.as_ref(), c.checks.passed), (rev.as_str(), None, true));
        w.runner.codes.borrow_mut().push(2);
        let c = w.with(|d| check_branch(d, 1, true)).unwrap();
        assert_eq!(c.merged_with, Some(w.head("main")));
        assert!(!c.checks.passed && c.checks.log.contains("exit code 2"));
        assert_eq!(w.head("jazari/task-1"), rev, "a check never moves the branch");
        assert_eq!(w.runner.runs.borrow().len(), 2);
        assert_eq!(w.audited("branch.checks").len(), 2);
        w.on_branch("README.md", "# task side\n");
        commit(&w.repo, "README.md", "# main side\n");
        assert!(w.with(|d| check_branch(d, 1, true)).unwrap_err().to_string().contains("conflicts with main: README.md"));
        let w = World::new("nobranch");
        git(&w.repo, &["branch", "-D", "jazari/task-1"]);
        assert!(w.with(|d| check_branch(d, 1, false)).unwrap_err().to_string().contains("no branch yet"));
    }
}
