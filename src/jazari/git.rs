//! Git on the host, for a product's repo. The container never sees the repo itself:
//! - Each task gets a fresh clone in jazari's work folder, made by the host before the container
//!   touches it.
//! - The worker's commits come back as a git bundle, written inside the container, which the
//!   host fetches. A bundle is only data.
//! - The host never runs git in a folder the container could have written. Every host call
//!   turns off hooks and fsmonitor, so nothing in a repo's config or hooks runs on the host.
//! - An approved commit is merged into the default branch without touching a checkout that has
//!   uncommitted changes.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the empty hooks folder lives: in the user's own data folder, which no container mounts
/// and no other user can write (a shared temp folder could be made first by someone else and
/// filled with hooks).
fn no_hooks_home() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("jazari-tests-{}", std::process::id())).join("no-hooks");
    }
    super::dir().join("no-hooks")
}

/// The empty folder `core.hooksPath` points at, so no hook runs on any platform. It is checked
/// before every use and made empty again if anything appeared in it; when that fails, no git
/// command runs.
fn no_hooks_at(dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    if std::fs::read_dir(dir)?.next().is_some() {
        std::fs::remove_dir_all(dir)?;
        std::fs::create_dir_all(dir)?;
    }
    anyhow::ensure!(std::fs::read_dir(dir)?.next().is_none(), "{} isn't empty, so git hooks can't be turned off safely", dir.display());
    Ok(dir.to_path_buf())
}

/// The settings every host git call runs with.
fn safety() -> anyhow::Result<Vec<String>> {
    let hooks = no_hooks_at(&no_hooks_home())?;
    // core.autocrlf off: the founder's own git settings must not rewrite what a worker wrote.
    let mut a: Vec<String> = [
        "-c", "user.name=jazari", "-c", "user.email=jazari@localhost", "-c", "commit.gpgsign=false", "-c", "core.fsmonitor=false", "-c", "core.autocrlf=false",
        // No git-lfs filter runs on the host (see `git`).
        "-c", "filter.lfs.process=", "-c", "filter.lfs.smudge=", "-c", "filter.lfs.required=false",
    ]
        .map(String::from)
        .to_vec();
    a.push("-c".into());
    a.push(format!("core.hooksPath={}", hooks.display()));
    Ok(a)
}

/// A host git command. The git-lfs filter of the founder's own git settings would fetch from the
/// `lfs.url` of a worker's `.lfsconfig` during a checkout, outside `team/EGRESS`. So the host
/// skips it, with this variable and with the filter settings of [`safety`].
fn git() -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_LFS_SKIP_SMUDGE", "1");
    cmd
}

fn run(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = git().arg("-C").arg(dir).args(safety()?).args(args).stdin(Stdio::null()).output()?;
    anyhow::ensure!(out.status.success(), "git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn ok(dir: &Path, args: &[&str]) -> bool {
    let Ok(safety) = safety() else { return false };
    git().arg("-C").arg(dir).args(safety).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The branch work is based on and merged into: `develop`, else `main`, else `master`, else
/// whatever the repo's main checkout has. A repo with `develop` keeps `main` for releases, so
/// jazari's work goes to `develop` like any other change.
pub fn default_branch(repo: &Path) -> anyhow::Result<String> {
    for b in ["develop", "main", "master"] {
        if ok(repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{b}")]) {
            return Ok(b.into());
        }
    }
    run(repo, &["symbolic-ref", "--short", "HEAD"])
}

/// The commit a branch or revision points at, if it exists.
pub fn head(repo: &Path, rev: &str) -> Option<String> {
    run(repo, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).ok().filter(|s| !s.is_empty())
}

/// Only jazari's own branches may be written from a worker's bundle.
pub fn valid_branch(branch: &str) -> bool {
    branch.strip_prefix("jazari/task-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Makes a fresh clone of the repo at `dest` with `branch` checked out: the existing branch, or a
/// new one from `base`. It runs before any container sees `dest`.
pub fn clone_for_task(repo: &Path, dest: &Path, branch: &str, base: &str) -> anyhow::Result<()> {
    if dest.exists() {
        std::fs::remove_dir_all(dest)?;
    }
    let parent = dest.parent().ok_or_else(|| anyhow::anyhow!("no parent for {}", dest.display()))?;
    std::fs::create_dir_all(parent)?;
    run(parent, &["clone", "--quiet", "--no-local", "--no-checkout", &repo.to_string_lossy(), &dest.to_string_lossy()])?;
    let from = if head(repo, &format!("refs/heads/{branch}")).is_some() { format!("origin/{branch}") } else { format!("origin/{base}") };
    run(dest, &["checkout", "--quiet", "-B", branch, &from])?;
    Ok(())
}

/// A clone of the repo at `dest` with `commit` checked out (detached), for checks on a merge.
pub fn clone_at(repo: &Path, dest: &Path, commit: &str) -> anyhow::Result<()> {
    // A clone only carries what refs point at: point a scratch ref at the commit while cloning.
    // Each call gets its own ref name, so the supervisor's merge check and a check that another
    // process runs at the same time don't remove each other's ref.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = format!("jazari/checking-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let scratch = format!("refs/heads/{name}");
    run(repo, &["update-ref", &scratch, commit])?;
    let made = clone_for_task(repo, dest, &name, &name).and_then(|()| run(dest, &["checkout", "--quiet", "--detach", commit]).map(|_| ()));
    let _ = run(repo, &["update-ref", "-d", &scratch]);
    made
}

/// Brings a worker's branch back from the bundle it wrote. Only `jazari/task-<n>` branches can be
/// written this way.
pub fn import_bundle(repo: &Path, bundle: &Path, branch: &str) -> anyhow::Result<()> {
    anyhow::ensure!(valid_branch(branch), "refusing to import {branch:?}: not a jazari task branch");
    let spec = format!("+refs/heads/{branch}:refs/heads/{branch}");
    run(repo, &["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", &bundle.to_string_lossy(), &spec])?;
    Ok(())
}

/// The scratch ref that [`fetch_bundle`] fetches a branch into.
fn fetched_ref(branch: &str) -> String {
    format!("refs/jazari/fetched/{branch}")
}

/// Fetches a worker's branch from the bundle it wrote into a scratch ref, and returns the
/// fetched commit. No branch moves: the caller checks the commits first, then moves the branch
/// with [`set_branch`] and drops the scratch ref with [`forget_fetched`].
pub fn fetch_bundle(repo: &Path, bundle: &Path, branch: &str) -> anyhow::Result<String> {
    anyhow::ensure!(valid_branch(branch), "refusing to fetch {branch:?}: not a jazari task branch");
    let scratch = fetched_ref(branch);
    run(repo, &["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", &bundle.to_string_lossy(), &format!("+refs/heads/{branch}:{scratch}")])?;
    head(repo, &scratch).ok_or_else(|| anyhow::anyhow!("the bundle has no {branch}"))
}

/// Removes the scratch ref of [`fetch_bundle`].
pub fn forget_fetched(repo: &Path, branch: &str) {
    if valid_branch(branch) {
        let _ = run(repo, &["update-ref", "-d", &fetched_ref(branch)]);
    }
}

/// The commits from `base` to `rev` that follow the first parent, oldest first, one
/// `<sha> <subject>` line each.
pub fn chain(repo: &Path, base: &str, rev: &str) -> Vec<String> {
    run(repo, &["log", "--first-parent", "--reverse", "--format=%H %s", "--no-decorate", &format!("{base}..{rev}")]).map(|o| o.lines().map(String::from).collect()).unwrap_or_default()
}

/// Points a task branch at `new`, but only while it points at `old`. With `old` None, only while
/// the branch does not exist. Git checks this in the same step as the move, so a branch that
/// moved meanwhile is never overwritten. Only `jazari/task-<n>` branches move this way, and only
/// when no folder has the branch checked out.
pub fn set_branch(repo: &Path, branch: &str, new: &str, old: Option<&str>, why: &str) -> anyhow::Result<()> {
    anyhow::ensure!(valid_branch(branch), "refusing to move {branch:?}: not a jazari task branch");
    if let Some(dir) = checked_out(repo, branch) {
        anyhow::bail!("{branch} is checked out in {}, so jazari doesn't move it", dir.display());
    }
    // An empty old value makes git refuse when the branch exists.
    run(repo, &["update-ref", "-m", why, &format!("refs/heads/{branch}"), new, old.unwrap_or("")]).map(|_| ())
}

pub fn commits_ahead(repo: &Path, base: &str, rev: &str) -> usize {
    run(repo, &["rev-list", "--count", &format!("{base}..{rev}")]).ok().and_then(|n| n.parse().ok()).unwrap_or(0)
}

pub fn changed_files(repo: &Path, base: &str, rev: &str) -> Vec<String> {
    try_changed_files(repo, base, rev).unwrap_or_default()
}

/// The files that `rev` changes from `base`. A rename lists both the old and the new path
/// (`--no-renames`), so a check for a protected file also sees a file that was moved away.
pub fn try_changed_files(repo: &Path, base: &str, rev: &str) -> anyhow::Result<Vec<String>> {
    run(repo, &["diff", "--name-only", "--no-renames", &format!("{base}...{rev}")]).map(|o| o.lines().map(String::from).collect())
}

/// The lines added and removed from `base` to `rev`; binary files count none.
pub fn diff_lines(repo: &Path, base: &str, rev: &str) -> usize {
    run(repo, &["diff", "--numstat", &format!("{base}...{rev}")])
        .map(|o| o.lines().map(|l| l.split_whitespace().take(2).filter_map(|n| n.parse::<usize>().ok()).sum::<usize>()).sum())
        .unwrap_or_default()
}

/// The diff from `base` to `rev` (`git diff base...rev`), for one file when `path` names it. The
/// path comes after `--`, so it can't be read as an option.
pub fn diff(repo: &Path, base: &str, rev: &str, path: Option<&str>) -> anyhow::Result<String> {
    let range = format!("{base}...{rev}");
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", range.as_str()];
    if let Some(p) = path {
        args.extend(["--", p]);
    }
    run(repo, &args)
}

/// `git diff --stat` from `base` to `rev`.
pub fn diff_stat(repo: &Path, base: &str, rev: &str) -> anyhow::Result<String> {
    run(repo, &["diff", "--stat", "--no-color", &format!("{base}...{rev}")])
}

pub fn log(repo: &Path, base: &str, rev: &str) -> Vec<String> {
    run(repo, &["log", "--format=%h %s", "--no-decorate", &format!("{base}..{rev}")]).map(|o| o.lines().map(String::from).collect()).unwrap_or_default()
}

/// Whether `ancestor` is in the history of `rev`. With the base branch as `ancestor`, it is true
/// when the branch has every commit of the base.
pub fn is_ancestor(repo: &Path, ancestor: &str, rev: &str) -> bool {
    ok(repo, &["merge-base", "--is-ancestor", ancestor, rev])
}

/// The result of a merge that git computes in memory, with no checkout and no ref change.
#[derive(Clone, Debug, PartialEq)]
pub enum MergeTree {
    /// The merge has no conflicts. `tree` is the merged tree, for [`commit_tree`].
    Clean { tree: String },
    /// The files that conflict, each one only one time.
    Conflict { files: Vec<String> },
}

/// Merges `ours` and `theirs` in memory with `git merge-tree --write-tree`. Git writes only
/// objects, so no checkout, branch or other ref changes. It needs git 2.38 or later.
pub fn merge_tree(repo: &Path, ours: &str, theirs: &str) -> anyhow::Result<MergeTree> {
    let args = ["merge-tree", "--write-tree", "--name-only", "--no-messages", ours, theirs];
    let out = git().arg("-C").arg(repo).args(safety()?).args(args).stdin(Stdio::null()).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let tree = lines.next().unwrap_or("").trim().to_string();
    match out.status.code() {
        Some(0) if !tree.is_empty() => Ok(MergeTree::Clean { tree }),
        Some(1) if !tree.is_empty() => Ok(MergeTree::Conflict { files: lines.take_while(|l| !l.is_empty()).map(String::from).collect() }),
        _ => anyhow::bail!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()),
    }
}

/// Makes a commit of `tree` with these parents, and returns its id. No branch moves. The caller
/// moves a branch with [`move_branch`].
pub fn commit_tree(repo: &Path, tree: &str, parents: &[&str], message: &str) -> anyhow::Result<String> {
    let mut args = vec!["commit-tree", tree];
    for p in parents {
        args.extend(["-p", p]);
    }
    args.extend(["-m", message]);
    run(repo, &args)
}

/// Moves a task branch from `old` to `new`. Git refuses the move when the branch points at
/// another commit than `old`. Only `jazari/task-<n>` branches move this way, and only when no
/// folder has the branch checked out.
pub fn move_branch(repo: &Path, branch: &str, new: &str, old: &str) -> anyhow::Result<()> {
    set_branch(repo, branch, new, Some(old), "jazari: update from the base branch")
}

/// A file's text at a revision, if it is there.
pub fn show(repo: &Path, rev: &str, path: &str) -> Option<String> {
    run(repo, &["show", &format!("{rev}:{path}")]).ok()
}

/// Whether a change is only documentation (`*.md`), which skips code and security review.
pub fn docs_only(files: &[String]) -> bool {
    !files.is_empty() && files.iter().all(|f| f.ends_with(".md"))
}

/// Keeps `.jazari/` out of `git status`, in the repo's own exclude file.
fn exclude_jazari(repo: &Path) -> anyhow::Result<()> {
    let common = PathBuf::from(run(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
    let file = common.join("info").join("exclude");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.lines().any(|l| l.trim() == ".jazari/") {
        std::fs::create_dir_all(file.parent().expect("exclude has a parent"))?;
        std::fs::write(&file, format!("{text}{}.jazari/\n", if text.is_empty() || text.ends_with('\n') { "" } else { "\n" }))?;
    }
    Ok(())
}

/// Removes a worktree of the repo (the merge scratch).
fn remove_worktree(repo: &Path, path: &Path) {
    if path.exists() {
        let _ = run(repo, &["worktree", "remove", "--force", &path.to_string_lossy()]);
        let _ = std::fs::remove_dir_all(path);
    }
    let _ = run(repo, &["worktree", "prune"]);
}

/// The folder where `branch` is checked out, if any.
fn checked_out(repo: &Path, branch: &str) -> Option<PathBuf> {
    let list = run(repo, &["worktree", "list", "--porcelain"]).ok()?;
    let mut path = None;
    for line in list.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if line == format!("branch refs/heads/{branch}") {
            return path;
        }
    }
    None
}

/// A merge commit built in a scratch worktree of the repo, not yet on the base branch.
#[derive(Debug, PartialEq)]
pub struct Staged {
    pub old: String,
    pub new: String,
    dir: PathBuf,
    /// The base branch's checkout, if it has one.
    checkout: Option<PathBuf>,
}

#[cfg(test)]
impl Staged {
    pub fn for_tests(new: &str) -> Self {
        Staged { old: "0".into(), new: new.into(), dir: PathBuf::new(), checkout: None }
    }
}

#[derive(Debug, PartialEq)]
pub enum Stage {
    Ready(Staged),
    Conflict,
    Dirty(PathBuf),
}

/// Builds the merge of `commit` into `base` in `<repo>/.jazari/merge`, leaving `base` alone. The
/// commit, not a branch name, is merged: it is exactly what the gates approved.
pub fn stage(repo: &Path, base: &str, commit: &str, message: &str) -> anyhow::Result<Stage> {
    exclude_jazari(repo)?;
    let checkout = checked_out(repo, base);
    if let Some(dir) = &checkout
        && !run(dir, &["status", "--porcelain", "--untracked-files=no"])?.is_empty()
    {
        return Ok(Stage::Dirty(dir.clone()));
    }
    let old = run(repo, &["rev-parse", &format!("refs/heads/{base}")])?;
    let dir = repo.join(".jazari").join("merge");
    remove_worktree(repo, &dir);
    run(repo, &["worktree", "add", "--detach", &dir.to_string_lossy(), &old])?;
    if run(&dir, &["merge", "--no-ff", "-m", message, commit]).is_err() {
        let _ = run(&dir, &["merge", "--abort"]);
        remove_worktree(repo, &dir);
        return Ok(Stage::Conflict);
    }
    let new = run(&dir, &["rev-parse", "HEAD"])?;
    Ok(Stage::Ready(Staged { old, new, dir, checkout }))
}

/// Moves `base` to a staged merge:
/// - a clean checkout of it is fast-forwarded;
/// - with no checkout, the ref is moved only if it hasn't changed meanwhile.
pub fn advance(repo: &Path, base: &str, s: &Staged) -> anyhow::Result<String> {
    let moved = match &s.checkout {
        Some(dir) => run(dir, &["merge", "--ff-only", &s.new]).map(|_| ()),
        None => run(repo, &["update-ref", &format!("refs/heads/{base}"), &s.new, &s.old]).map(|_| ()),
    };
    remove_worktree(repo, &s.dir);
    moved.map(|()| s.new.clone())
}

/// Drops a staged merge.
pub fn discard(repo: &Path, s: &Staged) {
    remove_worktree(repo, &s.dir);
}

/// The URL of the repo's `origin` remote, if it has one.
pub fn origin_url(repo: &Path) -> Option<String> {
    run(repo, &["remote", "get-url", "origin"]).ok().filter(|u| !u.is_empty())
}

/// The arguments that push one task branch to `origin` and nothing else: the explicit refspec
/// `refs/heads/<branch>:refs/heads/<branch>`, with a lease on that one ref. `lease` is the commit
/// the remote branch must have now; None means it must not exist yet. `delete` pushes the empty
/// source instead, which deletes only that remote branch.
pub fn push_args(branch: &str, lease: Option<&str>, delete: bool) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(valid_branch(branch), "refusing to push {branch:?}: not a jazari task branch");
    let dst = format!("refs/heads/{branch}");
    let spec = if delete { format!(":{dst}") } else { format!("{dst}:{dst}") };
    Ok(vec!["push".into(), "--no-verify".into(), "--quiet".into(), format!("--force-with-lease={dst}:{}", lease.unwrap_or("")), "origin".into(), spec])
}

/// Runs a push from the host repo. It never asks for a password: a push that needs one fails.
fn push(repo: &Path, args: &[String]) -> anyhow::Result<()> {
    let mut cmd = git();
    cmd.arg("-C").arg(repo).args(safety()?).args(args).stdin(Stdio::null()).env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let out = cmd.output()?;
    anyhow::ensure!(out.status.success(), "git push failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(())
}

/// Pushes a task branch to `origin`. See [`push_args`].
pub fn push_branch(repo: &Path, branch: &str, lease: Option<&str>) -> anyhow::Result<()> {
    push(repo, &push_args(branch, lease, false)?)
}

/// Deletes a task branch on `origin`, only while it still points at `sha`.
pub fn delete_remote_branch(repo: &Path, branch: &str, sha: &str) -> anyhow::Result<()> {
    push(repo, &push_args(branch, Some(sha), true)?)
}

/// The files whose added lines look like credentials.
pub fn secrets(repo: &Path, base: &str, rev: &str) -> Vec<String> {
    let Ok(diff) = run(repo, &["diff", "--unified=0", "--no-color", &format!("{base}...{rev}")]) else { return Vec::new() };
    secrets_in(&diff)
}

pub fn secrets_in(diff: &str) -> Vec<String> {
    let mut file = String::new();
    let mut added = String::new();
    let mut hits: Vec<String> = Vec::new();
    let flush = |file: &str, added: &mut String, hits: &mut Vec<String>| {
        if !added.is_empty() && super::telegram::has_secret(added) && !hits.iter().any(|h| h == file) {
            hits.push(file.to_string());
        }
        added.clear();
    };
    for line in diff.lines() {
        if let Some(f) = line.strip_prefix("+++ b/") {
            flush(&file, &mut added, &mut hits);
            file = f.to_string();
        } else if let Some(a) = line.strip_prefix('+').filter(|_| !line.starts_with("+++")) {
            added.push_str(a);
            added.push('\n');
        }
    }
    flush(&file, &mut added, &mut hits);
    hits
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(dir.join("README.md"), "# x\n").unwrap();
        run(&dir, &["add", "README.md"]).unwrap();
        run(&dir, &["commit", "-qm", "init"]).unwrap();
        dir
    }

    pub fn commit(dir: &Path, file: &str, text: &str) {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        run(dir, &["add", file]).unwrap();
        run(dir, &["commit", "-qm", file]).unwrap();
    }

    /// What a worker does in its clone, then what the harness does in the container: commit, and
    /// write the branch to a bundle.
    fn work(clone: &Path, branch: &str, since: &str, file: &str, text: &str) -> PathBuf {
        commit(clone, file, text);
        let bundle = clone.join(".jazari-out.bundle");
        run(clone, &["bundle", "create", &bundle.to_string_lossy(), branch, &format!("^{since}")]).unwrap();
        bundle
    }

    #[test]
    fn a_task_works_in_its_own_clone_and_comes_back_as_a_bundle() {
        let r = repo("clone");
        let base = head(&r, "main").unwrap();
        let clone = r.with_extension("work").join("task-1");
        clone_for_task(&r, &clone, "jazari/task-1", "main").unwrap();
        let bundle = work(&clone, "jazari/task-1", &base, "app.rs", "fn main() {}\n");
        assert_eq!(head(&r, "refs/heads/jazari/task-1"), None, "nothing reaches the repo until it is imported");
        import_bundle(&r, &bundle, "jazari/task-1").unwrap();
        assert_eq!(commits_ahead(&r, "main", "jazari/task-1"), 1);
        assert_eq!(changed_files(&r, "main", "jazari/task-1"), vec!["app.rs"]);
        assert_eq!(run(&r, &["symbolic-ref", "--short", "HEAD"]).unwrap(), "main", "the founder's checkout stays put");
        // The next task on the branch starts from its commits.
        let again = r.with_extension("work").join("task-2");
        clone_for_task(&r, &again, "jazari/task-1", "main").unwrap();
        assert!(again.join("app.rs").exists());
        assert!(import_bundle(&r, &bundle, "main").is_err(), "a bundle can't write the base branch");
        assert!(valid_branch("jazari/task-12") && !valid_branch("jazari/task-") && !valid_branch("refs/heads/main"));
        std::fs::remove_dir_all(r.with_extension("work")).ok();
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn a_fetched_bundle_moves_no_branch_until_it_is_set_from_the_expected_commit() {
        let r = repo("fetch");
        let base = head(&r, "main").unwrap();
        let clone = r.with_extension("work").join("task-8");
        clone_for_task(&r, &clone, "jazari/task-8", "main").unwrap();
        commit(&clone, "a.txt", "a\n");
        let bundle = work(&clone, "jazari/task-8", &base, "b.txt", "b\n");
        let fetched = fetch_bundle(&r, &bundle, "jazari/task-8").unwrap();
        assert_eq!(head(&r, "refs/heads/jazari/task-8"), None, "fetching moves no branch");
        let subjects: Vec<String> = chain(&r, &base, &fetched).iter().map(|l| l.split_once(' ').unwrap().1.to_string()).collect();
        assert_eq!(subjects, ["a.txt", "b.txt"], "oldest first");
        let first = chain(&r, &base, &fetched)[0].split(' ').next().unwrap().to_string();
        assert!(set_branch(&r, "jazari/task-8", &first, Some(&base), "t").is_err(), "a missing branch is not at that commit");
        set_branch(&r, "jazari/task-8", &first, None, "t").unwrap();
        assert!(set_branch(&r, "jazari/task-8", &fetched, None, "t").is_err(), "an existing branch is never created over");
        assert!(set_branch(&r, "jazari/task-8", &fetched, Some(&base), "t").is_err(), "a branch that moved is never overwritten");
        set_branch(&r, "jazari/task-8", &fetched, Some(&first), "t").unwrap();
        assert_eq!(head(&r, "refs/heads/jazari/task-8").as_deref(), Some(fetched.as_str()));
        assert!(fetch_bundle(&r, &bundle, "main").is_err() && set_branch(&r, "main", &fetched, None, "t").is_err(), "only task branches");
        forget_fetched(&r, "jazari/task-8");
        assert_eq!(head(&r, &fetched_ref("jazari/task-8")), None);
        std::fs::remove_dir_all(r.with_extension("work")).ok();
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn the_host_runs_no_git_lfs_filter() {
        let s = safety().unwrap();
        for c in ["filter.lfs.process=", "filter.lfs.smudge=", "filter.lfs.required=false"] {
            assert!(s.iter().any(|a| a == c), "{c}: {s:?}");
        }
        assert!(git().get_envs().any(|(k, v)| k == "GIT_LFS_SKIP_SMUDGE" && v == Some(std::ffi::OsStr::new("1"))));
    }

    #[test]
    fn hooks_planted_by_a_worker_never_run_on_the_host() {
        let r = repo("hooks");
        let base = head(&r, "main").unwrap();
        let clone = r.with_extension("work").join("task-1");
        clone_for_task(&r, &clone, "jazari/task-1", "main").unwrap();
        let marker = r.with_extension("pwned");
        let _ = std::fs::remove_file(&marker);
        // What a worker with a writable clone could plant.
        let hook = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
        // Planted in the worker's clone and, as if it had reached it, in the repo itself: the
        // host's fetch, merge and ref updates fire these hooks unless they are turned off.
        for git_dir in [clone.join(".git"), r.join(".git")] {
            for name in ["post-checkout", "post-merge", "reference-transaction", "post-commit", "pre-commit", "pre-merge-commit"] {
                let path = git_dir.join("hooks").join(name);
                std::fs::write(&path, &hook).unwrap();
                #[cfg(unix)]
                std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            }
        }
        for dir in [&clone, &r] {
            run(dir, &["config", "core.fsmonitor", &format!("touch '{}'", marker.display())]).unwrap();
        }
        // The harness's own git in the clone (commit, bundle), then the host's fetch and merge.
        let bundle = work(&clone, "jazari/task-1", &base, "a.txt", "a\n");
        import_bundle(&r, &bundle, "jazari/task-1").unwrap();
        let commit = head(&r, "refs/heads/jazari/task-1").unwrap();
        let Stage::Ready(staged) = stage(&r, "main", &commit, "m").unwrap() else { panic!() };
        advance(&r, "main", &staged).unwrap();
        assert!(!marker.exists(), "a planted hook or fsmonitor ran");
        std::fs::remove_dir_all(r.with_extension("work")).ok();
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn the_hooks_folder_is_emptied_before_use_and_git_refuses_to_run_without_it() {
        let dir = std::env::temp_dir().join(format!("jazari-nohooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(no_hooks_at(&dir).is_ok());
        std::fs::write(dir.join("post-checkout"), "#!/bin/sh\nrm -rf ~\n").unwrap();
        no_hooks_at(&dir).unwrap();
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "a planted hook is removed before git runs");
        // A file where the folder should be: it can't be made, so nothing runs.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::write(&dir, "not a folder").unwrap();
        assert!(no_hooks_at(&dir).is_err());
        std::fs::remove_file(&dir).ok();
        assert!(!no_hooks_home().starts_with("/tmp/jazari-no-hooks"));
    }

    #[test]
    fn the_approved_commit_merges_into_a_clean_checkout_and_a_dirty_one_waits() {
        let r = repo("merge");
        let base = head(&r, "main").unwrap();
        let clone = r.with_extension("work").join("task-2");
        clone_for_task(&r, &clone, "jazari/task-2", "main").unwrap();
        let bundle = work(&clone, "jazari/task-2", &base, "README.md", "# from the task\n");
        import_bundle(&r, &bundle, "jazari/task-2").unwrap();
        let approved = head(&r, "refs/heads/jazari/task-2").unwrap();
        std::fs::write(r.join("README.md"), "# founder editing\n").unwrap();
        let Stage::Dirty(dir) = stage(&r, "main", &approved, "m").unwrap() else { panic!("a dirty checkout must hold the merge") };
        assert_eq!(dir.file_name(), r.file_name());
        run(&r, &["checkout", "--quiet", "--", "README.md"]).unwrap();
        let Stage::Ready(staged) = stage(&r, "main", &approved, "Merge task 2").unwrap() else { panic!() };
        // The merge's checks run in a clone of exactly the staged commit.
        let check = r.with_extension("work").join("merge");
        clone_at(&r, &check, &staged.new).unwrap();
        assert_eq!(std::fs::read_to_string(check.join("README.md")).unwrap(), "# from the task\n");
        assert!(!run(&r, &["for-each-ref", "--format=%(refname)"]).unwrap().contains("checking"), "the scratch ref is gone");
        let sha = advance(&r, "main", &staged).unwrap();
        assert_eq!(run(&r, &["rev-parse", "HEAD"]).unwrap(), sha);
        assert_eq!(std::fs::read_to_string(r.join("README.md")).unwrap(), "# from the task\n");
        std::fs::remove_dir_all(r.with_extension("work")).ok();
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn a_conflict_stops_the_merge_and_a_base_with_no_checkout_moves_by_ref() {
        let r = repo("conflict");
        let base = head(&r, "main").unwrap();
        let clone = r.with_extension("work").join("task-3");
        clone_for_task(&r, &clone, "jazari/task-3", "main").unwrap();
        let bundle = work(&clone, "jazari/task-3", &base, "README.md", "# task\n");
        import_bundle(&r, &bundle, "jazari/task-3").unwrap();
        let approved = head(&r, "refs/heads/jazari/task-3").unwrap();
        commit(&r, "README.md", "# founder committed\n");
        assert_eq!(stage(&r, "main", &approved, "m").unwrap(), Stage::Conflict);
        run(&r, &["switch", "-q", "-c", "elsewhere"]).unwrap();
        let clone = r.with_extension("work").join("task-4");
        let main_now = head(&r, "main").unwrap();
        clone_for_task(&r, &clone, "jazari/task-4", "main").unwrap();
        let bundle = work(&clone, "jazari/task-4", &main_now, "b.txt", "b\n");
        import_bundle(&r, &bundle, "jazari/task-4").unwrap();
        let Stage::Ready(staged) = stage(&r, "main", &head(&r, "refs/heads/jazari/task-4").unwrap(), "m").unwrap() else { panic!() };
        advance(&r, "main", &staged).unwrap();
        assert_eq!(commits_ahead(&r, "elsewhere", "main"), 2);
        assert!(docs_only(&["team/VISION.md".into(), "README.md".into()]) && !docs_only(&["team/checks.sh".into()]) && !docs_only(&[]));
        assert_eq!(show(&r, "main", "b.txt").as_deref(), Some("b"));
        std::fs::remove_dir_all(r.with_extension("work")).ok();
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn work_goes_to_develop_when_the_repo_has_it() {
        let r = repo("base");
        assert_eq!(default_branch(&r).unwrap(), "main");
        run(&r, &["branch", "develop"]).unwrap();
        assert_eq!(default_branch(&r).unwrap(), "develop");
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn a_push_names_only_the_task_branch_with_a_lease_on_it() {
        let a = push_args("jazari/task-7", None, false).unwrap();
        assert_eq!(a, ["push", "--no-verify", "--quiet", "--force-with-lease=refs/heads/jazari/task-7:", "origin", "refs/heads/jazari/task-7:refs/heads/jazari/task-7"]);
        let a = push_args("jazari/task-7", Some("abc"), false).unwrap();
        assert!(a.contains(&"--force-with-lease=refs/heads/jazari/task-7:abc".to_string()));
        let d = push_args("jazari/task-7", Some("abc"), true).unwrap();
        assert_eq!(d.last().unwrap(), ":refs/heads/jazari/task-7", "a delete names only that branch");
        for other in ["main", "develop", "refs/heads/main", "jazari/task-7:main"] {
            assert!(push_args(other, None, false).is_err() && push_args(other, Some("x"), true).is_err(), "{other}");
        }
    }

    #[test]
    fn a_merge_in_memory_finds_conflicts_and_the_branch_moves_only_from_the_expected_commit() {
        let r = repo("tree");
        run(&r, &["branch", "jazari/task-5"]).unwrap();
        assert!(is_ancestor(&r, "main", "jazari/task-5"), "a new branch has every commit of main");
        commit(&r, "main.txt", "main\n");
        assert!(!is_ancestor(&r, "main", "jazari/task-5") && is_ancestor(&r, "jazari/task-5", "main"));
        run(&r, &["switch", "-q", "jazari/task-5"]).unwrap();
        commit(&r, "task.txt", "task\n");
        run(&r, &["switch", "-q", "main"]).unwrap();
        let old = head(&r, "jazari/task-5").unwrap();
        let main = head(&r, "main").unwrap();
        let MergeTree::Clean { tree } = merge_tree(&r, &old, &main).unwrap() else { panic!("no conflict") };
        assert_eq!(head(&r, "jazari/task-5").unwrap(), old, "merge-tree moves no branch");
        let new = commit_tree(&r, &tree, &[&old, &main], "Merge main").unwrap();
        assert!(move_branch(&r, "jazari/task-5", &new, &main).is_err(), "the branch is not at that commit");
        assert!(move_branch(&r, "main", &new, &main).is_err(), "only task branches move");
        move_branch(&r, "jazari/task-5", &new, &old).unwrap();
        assert!(is_ancestor(&r, "main", "jazari/task-5"));
        assert_eq!(show(&r, "jazari/task-5", "main.txt").as_deref(), Some("main"));
        run(&r, &["switch", "-q", "jazari/task-5"]).unwrap();
        commit(&r, "README.md", "# task side\n");
        run(&r, &["switch", "-q", "main"]).unwrap();
        commit(&r, "README.md", "# main side\n");
        assert_eq!(merge_tree(&r, "jazari/task-5", "main").unwrap(), MergeTree::Conflict { files: vec!["README.md".into()] });
        assert!(merge_tree(&r, "jazari/task-5", "no-such-branch").is_err());
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn a_checked_out_branch_is_never_moved() {
        let r = repo("checkedout");
        run(&r, &["switch", "-q", "-c", "jazari/task-6"]).unwrap();
        let old = head(&r, "jazari/task-6").unwrap();
        commit(&r, "a.txt", "a\n");
        let new = head(&r, "HEAD").unwrap();
        run(&r, &["update-ref", "refs/heads/jazari/task-6", &old]).unwrap();
        assert!(move_branch(&r, "jazari/task-6", &new, &old).unwrap_err().to_string().contains("checked out"));
        std::fs::remove_dir_all(r).ok();
    }

    #[test]
    fn credentials_in_added_lines_are_found_per_file() {
        let diff = "+++ b/config.py\n+API_KEY = \"sk-ant-api03-abcdefghijklmnopqrstuv\"\n+++ b/app.py\n+x = 1\n+++ b/key.pem\n+-----BEGIN RSA PRIVATE KEY-----\n+MIIEowIBAAKCAQEA7\n+-----END RSA PRIVATE KEY-----\n";
        assert_eq!(secrets_in(diff), vec!["config.py", "key.pem"]);
    }
}
