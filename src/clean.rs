//! `jazari watch clean`: finds data that can be rebuilt (package caches, build output in idle projects,
//! Docker build cache), measures it, and removes it safely. Every removal is one of a fixed set of
//! actions; nothing here runs a command a model wrote. jazari knows which projects have live
//! sessions and when each was last active, so "idle" comes from that, not from file times.
//!
//! Tiers: A is rebuilt automatically and holds no data, so jazari runs it on its own once the disk
//! reaches the warning level. B is rebuilt but slow to get back and runs only when asked. C holds
//! data and is only reported.
//!
//! Build output stays only while a build uses it: a build tool runs in its project, or something
//! wrote to it in the last few minutes. A session alone doesn't keep it.
//!
//! The plan also measures what jazari can't free: build output a build is using, Docker
//! Desktop's disk image, and a space map of the largest folders it doesn't know. With these, the
//! summary line says how much of the used disk the plan explains.

use crate::report::Format;
use clap::Args;
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

const GB: f64 = 1_000_000_000.0;
/// Smaller items aren't worth listing.
const MIN_BYTES: u64 = 50_000_000;
/// Build output in projects with no session for this long is tier A; in other projects it is tier B.
const BUILD_IDLE_SECS: f64 = 86_400.0;
/// Build output written to this recently counts as in use. A build writes to its folder all the
/// time it compiles, and a build tool between two compiles still shows in the process list; the
/// window covers a link step or a test run that writes nothing for a while.
const BUILD_QUIET: Duration = Duration::from_secs(10 * 60);
const RUST_BUILD: &str = "Rust build output";
/// Processes that write to a Rust build folder.
const RUST_TOOLS: &[&str] = &["cargo", "rustc", "rust-analyzer", "cargo-clippy", "clippy-driver", "rustdoc", "cargo-watch"];
/// Processes that write to `.next`, `.turbo` and `.parcel-cache`, builds and dev servers alike. Most
/// run as `node`, so they are also found by the script `node` runs (see `build_tool`).
/// `next-server` is the name the Next.js dev server gives its own process.
const NODE_TOOLS: &[&str] = &[
    "npm", "npx", "pnpm", "yarn", "bun", "deno", "next", "next-server", "vite", "tsc", "turbo", "parcel", "webpack", "esbuild",
    "rollup", "nuxt", "nuxi", "astro",
];
/// Any of these may write to a folder that only has the standard cache tag.
const BUILD_TOOLS: &[&str] = &[
    "cargo", "rustc", "rust-analyzer", "cargo-clippy", "clippy-driver", "rustdoc", "cargo-watch", "npm", "npx", "pnpm", "yarn",
    "bun", "deno", "next", "next-server", "vite", "tsc", "turbo", "parcel", "webpack", "esbuild", "rollup", "nuxt", "nuxi",
    "astro", "pytest", "mypy", "ruff",
];
/// Interpreters that also run language servers and MCP servers, so they count as a build only by
/// the script they run.
const INTERPRETERS: &[&str] = &["node", "python", "python3"];
/// Scripts that only start another package (`npx next dev`, `npx -y some-mcp-server`). The package
/// they start decides, so they don't count by themselves when `node` runs them.
const LAUNCHERS: &[&str] = &["npm", "npx", "pnpm", "yarn", "npm-cli", "npx-cli"];
/// `node_modules` is offered only for projects idle this long.
const DEPS_IDLE_SECS: f64 = 14.0 * 86_400.0;
/// A week is enough when a lockfile next to `node_modules` gets the same packages back.
const DEPS_LOCKED_IDLE_SECS: f64 = 7.0 * 86_400.0;
/// Downloaded models are offered once nothing in them changed for this many days.
const MODEL_IDLE_DAYS: u64 = 30;
/// A worktree changed more recently than this may have a subagent working in it.
const WORKTREE_QUIET: Duration = Duration::from_secs(3600);
/// An automatic cleanup runs at most this often.
const AUTO_EVERY: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    A,
    B,
    C,
    /// Space jazari leaves to its owner (an app, the system, a version manager): reported with
    /// the command that frees it.
    Info,
    /// The space map: large folders in the home folder that no other item covers.
    Unknown,
}

impl Tier {
    pub fn key(self) -> &'static str {
        match self {
            Tier::A => "A",
            Tier::B => "B",
            Tier::C => "C",
            Tier::Info => "info",
            Tier::Unknown => "unknown",
        }
    }
}

/// What running an item does. Docker arguments are fixed here, never built from input.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Delete a cache or build-output folder (after the checks in `check_remove`).
    RemoveDir { path: PathBuf, kind: DirKind },
    Docker(&'static [&'static str]),
    /// `git worktree remove` (which itself refuses a worktree with changes).
    GitWorktreeRemove { repo: PathBuf, path: PathBuf },
    /// `docker volume rm` of one volume no container uses.
    DockerVolumeRm(String),
    /// `docker rm` of one stopped container, by id.
    DockerContainerRm(String),
    /// `ollama rm` of one model, by a name checked with `valid_ollama_name`.
    OllamaRm(String),
    /// `xcrun` with fixed arguments, such as `simctl delete unavailable`.
    Xcrun(&'static [&'static str]),
    /// Delete an old Claude Code CLI version file (never the current one or the newest other).
    RemoveClaudeVersion(PathBuf),
    /// Report only.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DirKind {
    /// A package or tool cache; skipped while one of `tools` is running.
    Cache { tools: &'static [&'static str] },
    /// Build output or dependencies inside a project folder.
    Project { root: PathBuf },
    /// A backup copy that sits next to the folder it copies.
    Backup { original: PathBuf },
    /// A Claude Code session's scratch folder under `/tmp/claude-<uid>/<project>/`.
    Scratch,
    /// Debug symbols Xcode copied from one OS version of a device; never the newest in its folder.
    DeviceSupport,
    /// Downloaded models (the Hugging Face hub), removed only when nothing in them changed for
    /// `days` days and none of `tools` runs.
    Models { days: u64, tools: &'static [&'static str] },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// `npm-cache`, `docker-build-cache`, or the folder's path for project items.
    pub id: String,
    pub tier: Tier,
    pub what: String,
    pub bytes: u64,
    pub action: Action,
    pub note: String,
}

/// Runs a program (no shell) and returns its stdout when it exits 0 within the time limit.
pub type Runner = Box<dyn Fn(&str, &[&str], Duration) -> Option<String>>;

/// Everything the planner and the runner read from the machine, so tests can fake it.
pub struct Env {
    pub home: PathBuf,
    pub temp: PathBuf,
    pub now: f64,
    /// Folders of sessions still running.
    pub live: Vec<PathBuf>,
    /// Project folders and when a session last ran in each (Unix seconds).
    pub projects: Vec<(PathBuf, f64)>,
    /// Names of running processes, lowercased, without `.exe`.
    pub running: HashSet<String>,
    /// Working folders of running processes, so a subagent busy in a worktree keeps it.
    pub cwds: Vec<PathBuf>,
    /// The running processes, read again at each call, so the last check before a removal sees a
    /// build that started after the plan.
    pub procs: Box<dyn Fn() -> Vec<Proc>>,
    /// Build output written to within this long counts as in use (`BUILD_QUIET`).
    pub build_quiet: Duration,
    /// Claude Code's scratch folder root (`/tmp/claude-<uid>`), when there is one.
    pub scratch: Option<PathBuf>,
    /// Ids of sessions that haven't ended; each one's scratch folder is named after it.
    pub live_ids: HashSet<String>,
    /// How long the space map may walk the home folder; None leaves the space map out.
    pub space_limit: Option<Duration>,
    /// Where the space map is kept for a few hours, so it isn't walked again on each plan.
    pub space_cache: Option<PathBuf>,
    pub run: Runner,
}

impl Env {
    pub fn real() -> Self {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let running: Vec<crate::model::Session> =
            crate::live::load_sessions(false).into_values().filter(|s| s.status != crate::model::Status::Ended).collect();
        let live_ids = running.iter().map(|s| s.id.clone()).collect();
        let live: Vec<PathBuf> = running.into_iter().filter(|s| !s.cwd.is_empty()).flat_map(|s| names(Path::new(&s.cwd))).collect();
        let projects = crate::store::open_readonly()
            .and_then(|c| crate::store::project_activity(&c))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(cwd, at)| {
                let t = chrono::DateTime::parse_from_rfc3339(&at).ok()?;
                Some((PathBuf::from(cwd), t.timestamp() as f64))
            })
            .collect();
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cwd(sysinfo::UpdateKind::Always));
        let running = sys.processes().values().map(process_name).collect();
        let cwds = sys.processes().values().filter_map(|p| p.cwd()).flat_map(names).collect();
        Env {
            home: dirs::home_dir().unwrap_or_default(),
            temp: std::env::temp_dir(),
            now: crate::now(),
            live,
            projects,
            running,
            cwds,
            scratch: scratch_root(),
            live_ids,
            space_limit: None,
            space_cache: None,
            procs: Box::new(processes),
            build_quiet: BUILD_QUIET,
            run: Box::new(run_with_timeout),
        }
    }
}

/// A process's name, lowercased, without `.exe`.
fn process_name(p: &sysinfo::Process) -> String {
    p.name().to_string_lossy().to_lowercase().trim_end_matches(".exe").to_string()
}

/// A running process, for the build check.
#[derive(Clone, Debug, Default)]
pub struct Proc {
    /// Lowercased, without `.exe`.
    pub name: String,
    pub cwd: PathBuf,
    pub args: Vec<String>,
}

/// The running processes with a working folder, read now.
fn processes() -> Vec<Proc> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always).with_cmd(UpdateKind::Always));
    sys.processes()
        .values()
        .filter_map(|p| {
            let args = p.cmd().iter().take(6).map(|a| a.to_string_lossy().into_owned()).collect();
            Some(Proc { name: process_name(p), cwd: p.cwd()?.to_path_buf(), args })
        })
        .collect()
}

/// Which of `tools` a process is: by its name, or for an interpreter, by the script it runs
/// (`node .../next/dist/bin/next dev`). An interpreter alone doesn't count. A process can rename
/// itself (`next-server (v15.1.0)`), so for an argument without a `/` only its first word counts.
fn build_tool(p: &Proc, tools: &[&'static str]) -> Option<&'static str> {
    if let Some(t) = tools.iter().find(|t| **t == p.name) {
        return Some(t);
    }
    if !INTERPRETERS.contains(&p.name.as_str()) {
        return None;
    }
    let script = |a: &String| {
        let word = if a.contains(['/', '\\']) { a.as_str() } else { a.split_whitespace().next()? };
        Path::new(word).file_stem().and_then(|s| s.to_str()).map(str::to_lowercase)
    };
    // `python -m pytest` names the module after the flag.
    p.args.iter().filter_map(script).filter(|s| !LAUNCHERS.contains(&s.as_str())).find_map(|s| tools.iter().find(|t| **t == s).copied())
}

/// Runs `program` with no shell and no stdin, killing it after `limit`.
fn run_with_timeout(program: &str, args: &[&str], limit: Duration) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.join().ok()?;
                return status.success().then_some(text);
            }
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

// ---------- measuring ----------

/// Space a folder takes on disk: allocated blocks, each hard-linked file once, without following
/// symlinks or crossing into other volumes.
pub fn dir_size(path: &Path) -> u64 {
    let mut seen = HashSet::new();
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    let dev = device(&meta);
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() {
                if device(&m) == dev {
                    stack.push(e.path());
                }
                continue;
            }
            total += on_disk(&m, &mut seen);
        }
    }
    total
}

#[cfg(unix)]
fn device(m: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::dev(m)
}

#[cfg(not(unix))]
fn device(_: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(unix)]
fn on_disk(m: &std::fs::Metadata, seen: &mut HashSet<(u64, u64)>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    if m.nlink() > 1 && !seen.insert((m.dev(), m.ino())) {
        return 0;
    }
    m.blocks() * 512
}

#[cfg(not(unix))]
fn on_disk(m: &std::fs::Metadata, _: &mut HashSet<(u64, u64)>) -> u64 {
    m.len()
}

/// Docker's sizes, such as `27.7GB`, `512MB` or `0B` (decimal units).
fn parse_size(s: &str) -> u64 {
    let s = s.split_whitespace().next().unwrap_or("").trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let Ok(n) = num.parse::<f64>() else { return 0 };
    let mult = match unit.to_ascii_lowercase().as_str() {
        "b" | "" => 1.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => return 0,
    };
    (n * mult) as u64
}

pub fn fmt_bytes(n: u64) -> String {
    let n = n as f64;
    if n >= GB { format!("{:.1} GB", n / GB) } else { format!("{:.0} MB", n / 1e6) }
}

// ---------- planning ----------

struct Cache {
    id: &'static str,
    what: &'static str,
    /// Relative to the home folder; the first that exists is used.
    paths: &'static [&'static str],
    tools: &'static [&'static str],
    tier: Tier,
}

const CACHES: &[Cache] = &[
    Cache { id: "npm-cache", what: "npm cache", paths: &[".npm/_cacache"], tools: &["npm", "npx"], tier: Tier::A },
    Cache { id: "npx-cache", what: "npx packages", paths: &[".npm/_npx"], tools: &["npm", "npx"], tier: Tier::A },
    Cache { id: "yarn-cache", what: "Yarn cache", paths: &["Library/Caches/Yarn", ".cache/yarn"], tools: &["yarn"], tier: Tier::A },
    Cache { id: "pip-cache", what: "pip cache", paths: &["Library/Caches/pip", ".cache/pip"], tools: &["pip", "pip3"], tier: Tier::A },
    Cache { id: "uv-cache", what: "uv cache", paths: &[".cache/uv", "Library/Caches/uv"], tools: &["uv", "uvx"], tier: Tier::A },
    Cache { id: "homebrew-cache", what: "Homebrew downloads", paths: &["Library/Caches/Homebrew", ".cache/Homebrew"], tools: &["brew"], tier: Tier::A },
    Cache { id: "go-build-cache", what: "Go build cache", paths: &["Library/Caches/go-build", ".cache/go-build"], tools: &["go"], tier: Tier::A },
    Cache { id: "xcode-derived-data", what: "Xcode DerivedData", paths: &["Library/Developer/Xcode/DerivedData"], tools: &["xcodebuild", "xcode"], tier: Tier::A },
    Cache { id: "cargo-registry-cache", what: "Cargo downloaded crates", paths: &[".cargo/registry/cache"], tools: &["cargo", "rustc"], tier: Tier::A },
    Cache { id: "cargo-registry-src", what: "Cargo unpacked crates", paths: &[".cargo/registry/src"], tools: &["cargo", "rustc", "rust-analyzer"], tier: Tier::A },
    Cache { id: "gradle-cache", what: "Gradle caches", paths: &[".gradle/caches"], tools: &["gradle", "java"], tier: Tier::A },
    Cache { id: "bun-cache", what: "Bun cache", paths: &[".bun/install/cache"], tools: &["bun"], tier: Tier::A },
    Cache { id: "deno-cache", what: "Deno cache", paths: &["Library/Caches/deno", ".cache/deno"], tools: &["deno"], tier: Tier::A },
    Cache { id: "cocoapods-cache", what: "CocoaPods cache", paths: &["Library/Caches/CocoaPods"], tools: &["pod"], tier: Tier::A },
    Cache { id: "swiftpm-cache", what: "Swift package cache", paths: &["Library/Caches/org.swift.swiftpm"], tools: &["swift", "xcodebuild", "xcode"], tier: Tier::A },
    Cache { id: "electron-cache", what: "Electron downloads", paths: &["Library/Caches/electron", ".cache/electron"], tools: &[], tier: Tier::A },
    Cache { id: "sccache", what: "sccache compiler cache", paths: &["Library/Caches/Mozilla.sccache", ".cache/sccache"], tools: &["sccache"], tier: Tier::A },
    Cache { id: "act-cache", what: "act (GitHub Actions runner) actions", paths: &[".cache/act"], tools: &["act"], tier: Tier::A },
    Cache { id: "act-action-cache", what: "act (GitHub Actions runner) cache", paths: &[".cache/actcache"], tools: &["act"], tier: Tier::A },
    Cache { id: "simulator-caches", what: "iOS simulator caches", paths: &["Library/Developer/CoreSimulator/Caches"], tools: &["simulator", "xcodebuild", "xcode"], tier: Tier::A },
    Cache { id: "cargo-git-checkouts", what: "Cargo git checkouts", paths: &[".cargo/git/checkouts"], tools: &["cargo", "rustc", "rust-analyzer"], tier: Tier::A },
    Cache { id: "node-gyp-cache", what: "node-gyp headers", paths: &["Library/Caches/node-gyp", ".cache/node-gyp"], tools: &["npm", "node"], tier: Tier::A },
    Cache { id: "typescript-cache", what: "TypeScript type downloads", paths: &["Library/Caches/typescript", ".cache/typescript"], tools: &[], tier: Tier::A },
    Cache { id: "pre-commit-cache", what: "pre-commit hook environments", paths: &[".cache/pre-commit"], tools: &["pre-commit"], tier: Tier::A },
    Cache { id: "composer-cache", what: "Composer cache", paths: &["Library/Caches/composer", ".cache/composer"], tools: &["composer", "php"], tier: Tier::A },
    Cache { id: "conda-pkgs", what: "conda package downloads", paths: &["miniconda3/pkgs", "anaconda3/pkgs", "miniforge3/pkgs", ".conda/pkgs"], tools: &["conda", "mamba", "python"], tier: Tier::A },
    Cache { id: "puppeteer-browsers", what: "Puppeteer browsers", paths: &[".cache/puppeteer"], tools: &["chrome", "node"], tier: Tier::B },
    Cache { id: "gradle-wrapper", what: "Gradle versions the wrapper downloaded", paths: &[".gradle/wrapper/dists"], tools: &["gradle", "java"], tier: Tier::B },
    Cache { id: "nuget-packages", what: "NuGet packages", paths: &[".nuget/packages"], tools: &["dotnet"], tier: Tier::B },
    Cache { id: "pnpm-store", what: "pnpm store", paths: &["Library/pnpm/store", ".local/share/pnpm/store"], tools: &["pnpm"], tier: Tier::B },
    Cache { id: "maven-repository", what: "Maven repository (also holds artifacts you installed)", paths: &[".m2/repository"], tools: &["mvn", "java"], tier: Tier::B },
];

/// Folder names `RemoveDir` may delete; anything else is refused however it got into a plan.
const REMOVABLE_NAMES: &[&str] = &[
    "_cacache", "_npx", "Yarn", "yarn", "pip", "uv", "Homebrew", "go-build", "DerivedData", "cache", "src", "caches", "store",
    "repository", ".next", ".turbo", ".parcel-cache", "target", "node_modules", ".venv", "venv", "deno", "CocoaPods",
    "org.swift.swiftpm", "electron", "Mozilla.sccache", "sccache", "act", "actcache", "Caches", "checkouts", "node-gyp",
    "typescript", "pre-commit", "composer", "pkgs", "puppeteer", "dists", "packages",
];

/// Whether `path` is one of the cache folders in `CACHES`, in the home folder.
fn is_cache_path(path: &Path, home: &Path) -> bool {
    CACHES.iter().flat_map(|c| c.paths).any(|p| home.join(p) == path)
}

/// Whether a folder carries the standard cache tag, which tools write to say "this can be deleted".
fn is_tagged_cache(path: &Path) -> bool {
    std::fs::read(path.join("CACHEDIR.TAG")).is_ok_and(|b| b.starts_with(b"Signature: 8a477f597d28d172789f06886806bc55"))
}

/// Build output and dependency folders inside a project.
fn project_dir_kind(path: &Path) -> Option<(&'static str, Tier)> {
    let name = path.file_name()?.to_str()?;
    let parent = path.parent()?;
    let has = |f: &str| parent.join(f).exists();
    match name {
        ".next" if has("package.json") => Some(("Next.js build output", Tier::A)),
        ".turbo" if has("package.json") => Some(("Turborepo cache", Tier::A)),
        ".parcel-cache" if has("package.json") => Some(("Parcel cache", Tier::A)),
        // Cargo marks its own target folder; a folder that happens to be called target isn't one.
        "target" if path.join("CACHEDIR.TAG").exists() => Some((RUST_BUILD, Tier::A)),
        "node_modules" if has("package.json") => Some(("node_modules", Tier::B)),
        ".venv" | "venv" if path.join("pyvenv.cfg").exists() => Some(("Python virtual environment", Tier::B)),
        // A shared Cargo target folder (CARGO_TARGET_DIR) or a test tool's cache, by its tag.
        _ if is_tagged_cache(path) && path.join(".rustc_info.json").exists() => Some((RUST_BUILD, Tier::A)),
        _ if is_tagged_cache(path) => Some(("build cache", Tier::A)),
        _ => None,
    }
}

/// The `incremental` folders of a Rust build folder: `<profile>/incremental`, and one level deeper
/// under a target triple (`aarch64-apple-darwin/debug/incremental`).
fn incremental_dirs(target: &Path) -> Vec<PathBuf> {
    let subdirs = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())).map(|e| e.path()).collect()
    };
    let is_inc = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let mut out = Vec::new();
    for dir in subdirs(target) {
        if is_inc(&dir.join("incremental")) {
            out.push(dir.join("incremental"));
        } else {
            out.extend(subdirs(&dir).into_iter().map(|d| d.join("incremental")).filter(|p| is_inc(p)));
        }
    }
    out.sort();
    out
}

/// The Rust build folder that `path` is an `incremental` folder of, when it is one.
fn incremental_of(path: &Path) -> Option<PathBuf> {
    if path.file_name()? != "incremental" {
        return None;
    }
    let target = path.ancestors().skip(2).take(2).find(|t| project_dir_kind(t).is_some_and(|(what, _)| what == RUST_BUILD))?;
    incremental_dirs(target).iter().any(|p| p == path).then(|| target.to_path_buf())
}

/// The processes that write to the build folder `path`.
fn build_tools(path: &Path) -> &'static [&'static str] {
    match project_dir_kind(path) {
        Some((RUST_BUILD, _)) => RUST_TOOLS,
        Some(("Next.js build output" | "Turborepo cache" | "Parcel cache", _)) => NODE_TOOLS,
        _ => BUILD_TOOLS,
    }
}

/// How long ago something changed in `path` or the folders under it, down to `depth` levels. A build
/// adds and replaces files in these folders, which changes their times. Files aren't read one by one.
fn quiet_for(path: &Path, depth: usize) -> Duration {
    let since = |m: std::fs::Metadata| m.modified().ok().map_or(Duration::MAX, |t| t.elapsed().unwrap_or_default());
    let mut age = std::fs::symlink_metadata(path).map_or(Duration::MAX, since);
    if depth > 0 {
        for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
                age = age.min(quiet_for(&e.path(), depth - 1));
            }
        }
    }
    age
}

/// Why a build is using the build folder `path` of the project at `root`, if one is: a build tool
/// works in the project or in the folder, or something wrote to the folder in the last
/// `env.build_quiet`. A build in a folder that holds the project counts too (a monorepo), except
/// the home folder and for a worktree, which has its own build output. A session alone doesn't
/// count. Both names of each folder are compared, as in `in_use`.
fn build_use(path: &Path, root: &Path, procs: &[Proc], env: &Env) -> Option<String> {
    let tools = build_tools(path);
    let places: Vec<PathBuf> = names(root).into_iter().chain(names(path)).collect();
    let home = names(&env.home);
    let worktree = root.parent().is_some_and(|p| p.ends_with(".claude/worktrees"));
    let above = |c: &PathBuf| !worktree && places.iter().any(|p| p.starts_with(c)) && !home.iter().any(|h| h.starts_with(c));
    for pr in procs {
        let Some(tool) = build_tool(pr, tools) else { continue };
        if names(&pr.cwd).iter().any(|c| places.iter().any(|p| c.starts_with(p)) || above(c)) {
            return Some(format!("{tool} runs in this project"));
        }
    }
    let quiet = quiet_for(path, 3);
    (quiet < env.build_quiet).then(|| match quiet.as_secs() / 60 {
        0 => "a build wrote to it in the last minute".to_string(),
        1 => "a build wrote to it 1 minute ago".to_string(),
        m => format!("a build wrote to it {m} minutes ago"),
    })
}

/// The `Cargo.toml` that builds into the Rust build folder `path`: the nearest one from the folder
/// that holds `path` up to the project root. `.claude/team-target` gets the project's own.
fn cargo_manifest(path: &Path, root: &Path) -> Option<PathBuf> {
    if project_dir_kind(path).is_none_or(|(what, _)| what != RUST_BUILD) {
        return None;
    }
    path.parent()?.ancestors().take_while(|d| d.starts_with(root)).map(|d| d.join("Cargo.toml")).find(|m| m.is_file())
}

/// Folders under `root` (three levels deep, for monorepos) that `project_dir_kind` recognises.
fn find_project_dirs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let path = e.path();
            if project_dir_kind(&path).is_some() {
                out.push(path);
                continue;
            }
            let name = e.file_name();
            let name = name.to_string_lossy();
            // Backup copies are items of their own; worktrees are scanned one by one in `worktree_items`.
            let worktrees = name == "worktrees" && dir.file_name().is_some_and(|n| n == ".claude");
            let skip = (name.starts_with('.') && name != ".claude") || backup_base(&name).is_some() || worktrees;
            if depth < 3 && !skip && !matches!(name.as_ref(), "node_modules" | "target" | "vendor") {
                stack.push((path, depth + 1));
            }
        }
    }
    out
}

/// A path and, when it differs, the same path with its links resolved. One folder can have two
/// names (`/tmp` and `/private/tmp` on macOS, or a project reached through a linked folder). A
/// process's folder comes from the kernel with links resolved, but a session's folder and a project
/// folder can keep the link. So a folder in use is looked for under both names.
fn names(p: &Path) -> Vec<PathBuf> {
    let mut out = vec![p.to_path_buf()];
    if let Ok(real) = p.canonicalize() && real != p {
        out.push(real);
    }
    out
}

/// Whether a session is running in or under `root`, or `root` lies inside a session's folder
/// (other than the home folder itself, where people often start Claude Code).
fn is_live(root: &Path, env: &Env) -> bool {
    let home = names(&env.home);
    let roots = names(root);
    env.live.iter().any(|l| roots.iter().any(|r| l.starts_with(r) || (r.starts_with(l) && !home.contains(l))))
}

/// Whether a session is running in or under `path`.
fn live_under(path: &Path, env: &Env) -> bool {
    names(path).iter().any(|p| env.live.iter().any(|l| l.starts_with(p)))
}

/// Whether a session or any process is working inside `path`.
fn in_use(path: &Path, env: &Env) -> bool {
    names(path).iter().any(|p| env.live.iter().chain(&env.cwds).any(|l| l.starts_with(p)))
}

/// Whether git says the folder is ignored, meaning it holds nothing committed.
fn git_ignored(path: &Path, env: &Env) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return false };
    let parent = parent.to_string_lossy();
    (env.run)("git", &["-C", &parent, "check-ignore", "-q", name], Duration::from_secs(5)).is_some()
}

/// The name a backup folder copies, when `name` looks like a backup: `src.bak-1119` → `src`,
/// `app-backup` → `app`, `site_old` → `site`.
fn backup_base(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    let cut = [".bak", "-bak", "_bak", " bak", ".backup", "-backup", "_backup", " backup", "-old", "_old", ".old", " copy"]
        .iter()
        .filter_map(|m| lower.find(m))
        .min()?;
    (cut > 0).then(|| &name[..cut])
}

/// Days since a folder last changed.
fn age_days(path: &Path) -> u64 {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(0, |d| d.as_secs() / 86_400)
}

/// Days since anything in `path`, down to `depth` levels, last changed.
fn newest_age_days(path: &Path, depth: usize) -> u64 {
    let mut age = age_days(path);
    if depth > 0 {
        for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
            let p = e.path();
            let dir = e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink());
            age = age.min(if dir { newest_age_days(&p, depth - 1) } else { age_days(&p) });
        }
    }
    age
}

/// Whether a lockfile next to `node_modules` pins what an install brings back.
fn has_lockfile(node_modules: &Path) -> bool {
    let locks = ["package-lock.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"];
    node_modules.parent().is_some_and(|p| locks.iter().any(|f| p.join(f).is_file()))
}

/// Backup copies next to their original, in project folders and the folders that hold them.
fn backup_items(roots: &[(PathBuf, f64)], env: &Env) -> Vec<Item> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for (root, _) in roots {
        // The project's own subfolders too: tools often keep `src.bak-*` copies in a work folder.
        let subs: Vec<PathBuf> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                !n.starts_with('.') && backup_base(&n).is_none() && !matches!(n.as_str(), "node_modules" | "target" | "vendor")
            })
            .map(|e| e.path())
            .collect();
        for d in [Some(root.clone()), root.parent().map(Path::to_path_buf)].into_iter().flatten().chain(subs) {
            if d != env.home && d.starts_with(&env.home) && !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    let mut found: Vec<(Item, PathBuf, u64)> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(base) = backup_base(&name) else { continue };
            let original = dir.join(base);
            let path = e.path();
            if !original.is_dir() || live_under(&path, env) {
                continue;
            }
            let bytes = dir_size(&path);
            if bytes < MIN_BYTES {
                continue;
            }
            let age = age_days(&path);
            let item = Item {
                id: path.display().to_string(),
                tier: Tier::C,
                what: format!("backup of {base}"),
                bytes,
                action: Action::RemoveDir { path, kind: DirKind::Backup { original: original.clone() } },
                note: format!("changed {age} days ago"),
            };
            found.push((item, original, age));
        }
    }
    // Of several copies of one folder, the newest is marked so it is kept.
    let mut out = Vec::new();
    for (i, (item, original, age)) in found.iter().enumerate() {
        let mut item = item.clone();
        let copies: Vec<&(Item, PathBuf, u64)> = found.iter().filter(|(_, o, _)| o == original).collect();
        let newest = copies.iter().map(|(_, _, a)| *a).min() == Some(*age) && found.iter().position(|(_, o, a)| o == original && a == age) == Some(i);
        if copies.len() > 1 && newest {
            item.note.push_str(" · the newest copy");
        }
        out.push(item);
    }
    out
}

/// Claude Code worktrees under each project's `.claude/worktrees`: merged and clean ones can go
/// (tier B); ones with changes or unmerged commits are reported so they aren't forgotten.
fn worktree_items(roots: &[(PathBuf, f64)], procs: &[Proc], env: &Env) -> Vec<Item> {
    let git = |dir: &Path, args: &[&str]| {
        let d = dir.to_string_lossy();
        let mut a = vec!["-C", d.as_ref()];
        a.extend_from_slice(args);
        (env.run)("git", &a, Duration::from_secs(10)).map(|s| s.trim().to_string())
    };
    let mut out = Vec::new();
    for (root, last) in roots {
        // A session in the repo may have subagents working in its worktrees.
        if is_live(root, env) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root.join(".claude/worktrees")) else { continue };
        let default = git(root, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).filter(|b| !b.is_empty()).unwrap_or_else(|| "main".into());
        for e in entries.flatten() {
            let path = e.path();
            // A subagent working in a worktree is not a session of its own, so recent changes count as use.
            let recent = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a < WORKTREE_QUIET);
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            if recent || in_use(&path, env) {
                let bytes = dir_size(&path);
                if bytes >= MIN_BYTES {
                    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let what = format!("Claude Code worktree in {name}");
                    out.push(Item { id: format!("kept:{}", path.display()), tier: Tier::Info, what, bytes, action: Action::None, note: "in use or changed in the last hour".into() });
                }
                continue;
            }
            let Some(status) = git(&path, &["status", "--porcelain"]) else { continue };
            let branch = match git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default() {
                b if b == "HEAD" || b.is_empty() => "(detached)".to_string(),
                b => format!("branch {b}"),
            };
            let head = git(&path, &["rev-parse", "HEAD"]).unwrap_or_default();
            let merged = !head.is_empty() && git(root, &["merge-base", "--is-ancestor", &head, &default]).is_some();
            let bytes = dir_size(&path);
            if bytes < MIN_BYTES {
                continue;
            }
            let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // Build output inside goes on its own, even when the worktree itself is kept.
            let build = project_items(&path, Some(env.now - last), &format!("a worktree of {name}"), procs, env);
            let bytes = bytes.saturating_sub(build.iter().map(|i| i.bytes).sum());
            let apart = if build.is_empty() { "" } else { "; its build output is listed apart" };
            out.extend(build);
            let (tier, action, note) = if status.is_empty() && merged {
                (Tier::B, Action::GitWorktreeRemove { repo: root.clone(), path: path.clone() }, format!("{branch} is merged into {default}, no changes"))
            } else if !status.is_empty() {
                (Tier::C, Action::None, format!("{branch} has uncommitted changes; kept"))
            } else {
                (Tier::C, Action::None, format!("{branch} has commits not in {default}; kept"))
            };
            out.push(Item { id: path.display().to_string(), tier, what: format!("Claude Code worktree in {name}"), bytes, action, note: format!("{note}{apart}") });
        }
    }
    out
}

/// Docker's reclaimable space by kind, when the daemon answers, and Docker Desktop's disk image.
fn docker_items(env: &Env) -> Vec<Item> {
    let (mut out, used) = docker_engine_items(env);
    let listed: u64 = out.iter().map(|i| i.bytes).sum();
    out.extend(docker_disk_image(env, used, listed));
    out
}

/// Where Docker Desktop on macOS keeps everything Docker stores, as one disk file.
fn docker_raw(home: &Path) -> PathBuf {
    home.join("Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw")
}

/// Docker Desktop's disk image: the part of it the Docker items don't already list. The file
/// grows as Docker stores more but rarely shrinks on its own, so it can be far bigger than what
/// Docker uses.
fn docker_disk_image(env: &Env, used: Option<u64>, listed: u64) -> Option<Item> {
    let meta = std::fs::symlink_metadata(docker_raw(&env.home)).ok().filter(|m| m.is_file())?;
    let real = on_disk(&meta, &mut HashSet::new());
    let note = match used {
        Some(u) if real > u + 2_000_000_000 && real > u + u / 4 => {
            format!("Docker uses {} of its {}; the rest is empty space it hasn't given back", fmt_bytes(u), fmt_bytes(real))
        }
        Some(u) => format!("Docker uses {} of its {}", fmt_bytes(u), fmt_bytes(real)),
        None => format!("{} on disk; Docker isn't running, so jazari can't see what is inside", fmt_bytes(real)),
    };
    let what = if listed > 0 { "Docker Desktop's disk image (besides the Docker items above)" } else { "Docker Desktop's disk image" };
    let bytes = real.saturating_sub(listed);
    (bytes >= MIN_BYTES).then(|| Item { id: "docker-disk-image".into(), tier: Tier::Info, what: what.into(), bytes, action: Action::None, note })
}

/// The Docker items jazari can remove, and the space Docker says it uses (None when it doesn't answer).
fn docker_engine_items(env: &Env) -> (Vec<Item>, Option<u64>) {
    let Some(text) = (env.run)("docker", &["system", "df", "--format", "{{json .}}"], Duration::from_secs(8)) else { return (Vec::new(), None) };
    let mut out = Vec::new();
    let mut used = 0;
    let note = "Docker Desktop's disk image may give the space back only after Docker restarts".to_string();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        used += parse_size(v["Size"].as_str().unwrap_or(""));
        let bytes = parse_size(v["Reclaimable"].as_str().unwrap_or(""));
        let (id, tier, what, action): (&str, Tier, &str, Action) = match v["Type"].as_str().unwrap_or("") {
            "Build Cache" => ("docker-build-cache", Tier::A, "Docker build cache", Action::Docker(&["builder", "prune", "-a", "-f"])),
            "Images" => ("docker-unused-images", Tier::B, "Docker images no container uses", Action::Docker(&["image", "prune", "-a", "-f"])),
            _ => continue,
        };
        if bytes >= MIN_BYTES {
            out.push(Item { id: id.into(), tier, what: what.into(), bytes, action, note: note.clone() });
        }
    }
    out.extend(stopped_containers(env));
    // Each volume no container uses, named, since one may hold a database.
    let Some(text) = (env.run)("docker", &["system", "df", "-v", "--format", "{{json .}}"], Duration::from_secs(15)) else { return (out, Some(used)) };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim()) else { return (out, Some(used)) };
    for vol in v["Volumes"].as_array().into_iter().flatten() {
        let name = vol["Name"].as_str().unwrap_or("");
        let bytes = parse_size(vol["Size"].as_str().unwrap_or(""));
        if vol["Links"].as_str() != Some("0") || !valid_volume_name(name) || bytes < MIN_BYTES {
            continue;
        }
        let labels = vol["Labels"].as_str().unwrap_or("");
        let label = |k: &str| labels.split(',').find_map(|kv| kv.strip_prefix(k)?.strip_prefix('=')).unwrap_or("");
        let (project, short) = (label("com.docker.compose.project"), label("com.docker.compose.volume"));
        let what = if project.is_empty() { format!("Docker volume {name}") } else { format!("Docker volume {short} of {project}") };
        out.push(Item {
            id: format!("docker-volume:{name}"),
            tier: Tier::C,
            what,
            bytes,
            action: Action::DockerVolumeRm(name.to_string()),
            note: "no container uses it; may hold a database".into(),
        });
    }
    (out, Some(used))
}

/// How long a container must have been stopped before it is offered.
const CONTAINER_STOPPED_SECS: f64 = 7.0 * 86_400.0;

/// Each container stopped for over a week, one item apiece: its own writable layer can hold data
/// (a database kept without a volume), so they are never pruned together.
fn stopped_containers(env: &Env) -> Vec<Item> {
    let Some(list) = (env.run)("docker", &["ps", "-a", "--filter", "status=exited", "--size", "--format", "{{json .}}"], Duration::from_secs(15)) else {
        return Vec::new();
    };
    let rows: Vec<serde_json::Value> = list.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let ids: Vec<&str> = rows.iter().filter_map(|r| r["ID"].as_str()).filter(|id| valid_container_id(id)).collect();
    if ids.is_empty() {
        return Vec::new();
    }
    // When each one stopped: `docker ps` only says when it was created.
    let mut args = vec!["inspect", "--format", "{{.Id}} {{.State.FinishedAt}}"];
    args.extend(&ids);
    let finished: Vec<(String, f64)> = (env.run)("docker", &args, Duration::from_secs(15))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (id, at) = l.split_once(' ')?;
            Some((id.to_string(), chrono::DateTime::parse_from_rfc3339(at.trim()).ok()?.timestamp() as f64))
        })
        .collect();
    let mut out = Vec::new();
    for r in rows {
        let Some(id) = r["ID"].as_str().filter(|id| valid_container_id(id)) else { continue };
        let Some((_, at)) = finished.iter().find(|(full, _)| full.starts_with(id)) else { continue };
        let bytes = parse_size(r["Size"].as_str().unwrap_or(""));
        let days = (env.now - at) / 86_400.0;
        if env.now - at < CONTAINER_STOPPED_SECS || bytes < MIN_BYTES {
            continue;
        }
        let (name, image) = (r["Names"].as_str().unwrap_or(id), r["Image"].as_str().unwrap_or(""));
        out.push(Item {
            id: format!("docker-container:{id}"),
            tier: Tier::C,
            what: format!("stopped Docker container {name} ({image})"),
            bytes,
            action: Action::DockerContainerRm(id.to_string()),
            note: format!("stopped {days:.0} days ago; its own files go with it"),
        });
    }
    out
}

/// Container ids as Docker prints them: hex only, so one can never read as a flag.
fn valid_container_id(id: &str) -> bool {
    (12..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// Docker volume names jazari passes to `docker volume rm`: letters, digits, `_`, `.` and `-`.
fn valid_volume_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

// ---------- Xcode, downloaded models ----------

/// Xcode's folders of debug symbols copied from devices, one subfolder per OS version.
const DEVICE_SUPPORT: &[&str] = &["iOS DeviceSupport", "watchOS DeviceSupport", "tvOS DeviceSupport", "visionOS DeviceSupport"];

fn xcode_dir(home: &Path) -> PathBuf {
    home.join("Library/Developer/Xcode")
}

/// The most recently changed subfolder of `dir`: the OS version Xcode used last, which is kept.
fn newest_subfolder(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()
        .map(|(_, p)| p)
}

/// Whether `path` is a device symbols folder jazari may remove: one OS version in a DeviceSupport
/// folder of Xcode, and not the newest there.
fn is_old_device_support(path: &Path, home: &Path) -> bool {
    let Some(parent) = path.parent() else { return false };
    let named = parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| DEVICE_SUPPORT.contains(&n));
    named && parent.parent() == Some(xcode_dir(home).as_path()) && newest_subfolder(parent).as_deref() != Some(path)
}

/// Xcode's device symbols for older OS versions (tier B), simulators whose runtime is gone
/// (tier C), and what only Xcode should remove (report only).
fn xcode_items(env: &Env) -> Vec<Item> {
    let xcode = xcode_dir(&env.home);
    let mut out = Vec::new();
    for folder in DEVICE_SUPPORT {
        let dir = xcode.join(folder);
        let platform = folder.trim_end_matches(" DeviceSupport");
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            if !e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) || !is_old_device_support(&path, &env.home) {
                continue;
            }
            let bytes = dir_size(&path);
            if bytes < MIN_BYTES {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            out.push(Item {
                id: path.display().to_string(),
                tier: Tier::B,
                what: format!("Xcode symbols for {platform} {name}"),
                bytes,
                action: Action::RemoveDir { path, kind: DirKind::DeviceSupport },
                note: "Xcode copies them again when a device with this version connects".into(),
            });
        }
    }
    let archives = xcode.join("Archives");
    let bytes = if archives.is_dir() { dir_size(&archives) } else { 0 };
    if bytes >= MIN_BYTES {
        out.push(Item { id: "xcode-archives".into(), tier: Tier::Info, what: "Xcode archives".into(), bytes, action: Action::None, note: String::new() });
    }
    out.extend(simulator_items(env));
    out
}

/// Simulators: the ones whose runtime is no longer installed as one tier C item, the rest reported.
fn simulator_items(env: &Env) -> Vec<Item> {
    let devices = env.home.join("Library/Developer/CoreSimulator/Devices");
    if !devices.is_dir() {
        return Vec::new();
    }
    let total = dir_size(&devices);
    let listed = (env.run)("xcrun", &["simctl", "list", "devices", "unavailable", "--json"], Duration::from_secs(20));
    let v: serde_json::Value = listed.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut gone = (0, 0u64);
    for d in v["devices"].as_object().into_iter().flat_map(|m| m.values()).flat_map(|l| l.as_array().into_iter().flatten()) {
        let Some(udid) = d["udid"].as_str().filter(|u| is_session_id(u)) else { continue };
        gone.0 += 1;
        gone.1 += dir_size(&devices.join(udid));
    }
    let mut out = Vec::new();
    if gone.1 >= MIN_BYTES {
        out.push(Item {
            id: "ios-simulators-unavailable".into(),
            tier: Tier::C,
            what: format!("{} simulators whose iOS version is no longer installed", gone.0),
            bytes: gone.1,
            action: Action::Xcrun(&["simctl", "delete", "unavailable"]),
            note: "they can't start any more; their apps and data go with them".into(),
        });
    }
    let rest = total.saturating_sub(gone.1);
    if rest >= MIN_BYTES {
        out.push(Item { id: "ios-simulators".into(), tier: Tier::Info, what: "iOS simulators".into(), bytes: rest, action: Action::None, note: String::new() });
    }
    out
}

/// Where the Hugging Face libraries keep downloaded models and datasets.
fn hf_hub(home: &Path) -> PathBuf {
    home.join(".cache/huggingface/hub")
}

/// Programs that may be reading a downloaded model.
const MODEL_TOOLS: &[&str] = &["python", "python3", "hf", "huggingface-cli"];

/// Whether `path` is one model or dataset folder in the Hugging Face cache.
fn is_hf_entry(path: &Path, home: &Path) -> bool {
    let named = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("models--") || n.starts_with("datasets--"));
    named && path.parent() == Some(hf_hub(home).as_path())
}

/// Downloaded models: Hugging Face ones nothing touched for a month (tier B), Ollama models (tier
/// C, since one made with `ollama create` can't be pulled again), and LM Studio's (report only).
fn model_items(env: &Env) -> Vec<Item> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(hf_hub(&env.home)).into_iter().flatten().flatten() {
        let path = e.path();
        if !e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) || !is_hf_entry(&path, &env.home) {
            continue;
        }
        let bytes = dir_size(&path);
        if bytes < MIN_BYTES {
            continue;
        }
        let name = e.file_name().to_string_lossy().replacen("models--", "", 1).replacen("datasets--", "dataset ", 1).replace("--", "/");
        let what = format!("Hugging Face {name}");
        let age = newest_age_days(&path, 3);
        if age < MODEL_IDLE_DAYS {
            let note = format!("used in the last {MODEL_IDLE_DAYS} days");
            out.push(Item { id: format!("kept:{}", path.display()), tier: Tier::Info, what, bytes, action: Action::None, note });
            continue;
        }
        out.push(Item {
            id: path.display().to_string(),
            tier: Tier::B,
            what,
            bytes,
            action: Action::RemoveDir { path, kind: DirKind::Models { days: MODEL_IDLE_DAYS, tools: MODEL_TOOLS } },
            note: format!("unchanged for {age} days; downloaded again when code asks for it"),
        });
    }
    // Some tools keep the downloaded files of every model in one shared folder.
    let shared = hf_hub(&env.home).join("blobs");
    let bytes = if shared.is_dir() { dir_size(&shared) } else { 0 };
    if bytes >= MIN_BYTES {
        out.push(Item { id: "hf-shared-blobs".into(), tier: Tier::Info, what: "Hugging Face downloads shared by several models".into(), bytes, action: Action::None, note: String::new() });
    }
    for dir in [".lmstudio/models", ".cache/lm-studio/models"] {
        let path = env.home.join(dir);
        let bytes = if path.is_dir() { dir_size(&path) } else { 0 };
        if bytes >= MIN_BYTES {
            out.push(Item { id: "lmstudio-models".into(), tier: Tier::Info, what: "LM Studio models".into(), bytes, action: Action::None, note: String::new() });
            break;
        }
    }
    out
}

/// Ollama model names jazari passes to `ollama rm`: letters, digits, `.`, `_`, `:`, `/` and `-`.
fn valid_ollama_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
}

/// Each Ollama model, when Ollama answers; otherwise its folder, reported.
fn ollama_items(env: &Env) -> Vec<Item> {
    let Some(list) = (env.run)("ollama", &["list"], Duration::from_secs(10)) else {
        let path = env.home.join(".ollama/models");
        let bytes = if path.is_dir() { dir_size(&path) } else { 0 };
        if bytes < MIN_BYTES {
            return Vec::new();
        }
        return vec![Item { id: "ollama-models".into(), tier: Tier::Info, what: "Ollama models".into(), bytes, action: Action::None, note: "Ollama isn't running, so jazari can't list them".into() }];
    };
    let mut out = Vec::new();
    // NAME  ID  SIZE  MODIFIED, such as `llama3:latest  365c0bd3c000  4.7 GB  3 weeks ago`.
    for line in list.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let (Some(name), Some(n), Some(unit)) = (cols.first(), cols.get(2), cols.get(3)) else { continue };
        let bytes = parse_size(&format!("{n}{unit}"));
        if !valid_ollama_name(name) || bytes < MIN_BYTES {
            continue;
        }
        out.push(Item {
            id: format!("ollama:{name}"),
            tier: Tier::C,
            what: format!("Ollama model {name}"),
            bytes,
            action: Action::OllamaRm(name.to_string()),
            note: format!("`ollama pull {name}` gets it back, unless you made it with `ollama create`"),
        });
    }
    out
}

// ---------- the space map and the summary ----------

/// How long the space map may walk the home folder.
const SPACE_LIMIT: Duration = Duration::from_secs(120);
/// The space map lists folders that hold at least this much that no item explains.
const SPACE_MIN: u64 = 1_000_000_000;
/// A space map is used again for this long, unless a cleanup ran in between.
const SPACE_KEEP: Duration = Duration::from_secs(6 * 3600);

/// The file that keeps the last space map.
pub fn space_cache_path() -> PathBuf {
    crate::data_dir().join("clean-space-map.json")
}

/// The folder (or file) an item's bytes are in, when there is one in the home folder. Docker's
/// items all live in Docker Desktop's disk image.
fn item_path(i: &Item, home: &Path) -> Option<PathBuf> {
    match &i.action {
        Action::RemoveDir { path, .. } | Action::GitWorktreeRemove { path, .. } | Action::RemoveClaudeVersion(path) => return Some(path.clone()),
        Action::OllamaRm(_) => return Some(home.join(".ollama/models")),
        _ => {}
    }
    if let Some(p) = i.id.strip_prefix("kept:") {
        return Some(PathBuf::from(p));
    }
    if i.id.starts_with("docker") {
        return Some(docker_raw(home));
    }
    if let Some(v) = i.id.strip_prefix("nvm:") {
        return Some(home.join(".nvm/versions/node").join(v));
    }
    if let Some(t) = i.id.strip_prefix("rustup:") {
        return Some(home.join(".rustup/toolchains").join(t));
    }
    if let Some(n) = i.id.strip_prefix("app-cache:") {
        return Some(home.join("Library/Caches").join(n));
    }
    let rel = match i.id.as_str() {
        "claude-vm-bundles" => "Library/Application Support/Claude/vm_bundles",
        "claude-transcripts" => ".claude/projects",
        "ios-simulators" | "ios-simulators-unavailable" => "Library/Developer/CoreSimulator/Devices",
        "trash" => ".Trash",
        "xcode-archives" => "Library/Developer/Xcode/Archives",
        "hf-shared-blobs" => ".cache/huggingface/hub/blobs",
        "ollama-models" => ".ollama/models",
        "lmstudio-models" => return [".lmstudio/models", ".cache/lm-studio/models"].iter().map(|d| home.join(d)).find(|p| p.is_dir()),
        _ => return None,
    };
    Some(home.join(rel))
}

/// The folders of a walk that hold at least `SPACE_MIN`, with their size on disk, and the home
/// folder itself. `complete` is false when the walk ran out of time.
#[derive(Debug, Default, PartialEq)]
struct SpaceWalk {
    nodes: Vec<(PathBuf, u64)>,
    complete: bool,
}

struct Walker {
    deadline: std::time::Instant,
    min: u64,
    dev: u64,
    seen: HashSet<(u64, u64)>,
    nodes: Vec<(PathBuf, u64)>,
    complete: bool,
}

impl Walker {
    fn walk(&mut self, dir: &Path) -> u64 {
        if std::time::Instant::now() > self.deadline {
            self.complete = false;
            return 0;
        }
        let mut total = 0;
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() {
                if device(&m) == self.dev {
                    total += self.walk(&e.path());
                }
            } else {
                total += on_disk(&m, &mut self.seen);
            }
        }
        if total >= self.min {
            self.nodes.push((dir.to_path_buf(), total));
        }
        total
    }
}

/// Walks the home folder once, for `limit` at most, keeping the folders of `min` bytes or more.
fn walk_home(home: &Path, limit: Duration, min: u64) -> SpaceWalk {
    let Ok(meta) = std::fs::symlink_metadata(home) else { return SpaceWalk::default() };
    let mut w = Walker { deadline: std::time::Instant::now() + limit, min, dev: device(&meta), seen: HashSet::new(), nodes: Vec::new(), complete: true };
    let total = w.walk(home);
    if !w.nodes.iter().any(|(p, _)| p == home) {
        w.nodes.push((home.to_path_buf(), total));
    }
    SpaceWalk { nodes: w.nodes, complete: w.complete }
}

/// The last complete walk of `home`, when it is recent enough.
fn load_walk(path: &Path, home: &Path) -> Option<SpaceWalk> {
    let fresh = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a < SPACE_KEEP);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok().filter(|_| fresh)?).ok()?;
    if v["home"].as_str() != Some(&*home.to_string_lossy()) {
        return None;
    }
    let nodes = v["nodes"].as_array()?.iter().filter_map(|n| Some((PathBuf::from(n[0].as_str()?), n[1].as_u64()?))).collect();
    Some(SpaceWalk { nodes, complete: true })
}

fn save_walk(path: &Path, home: &Path, walk: &SpaceWalk) {
    let nodes: Vec<serde_json::Value> = walk.nodes.iter().map(|(p, b)| json!([p.display().to_string(), b])).collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, json!({ "home": home.display().to_string(), "nodes": nodes }).to_string());
}

/// The space map: the largest folders in the home folder that no item explains, each counted once
/// (a folder listed inside another is taken out of the outer one), and what is left in smaller
/// folders. `covered` holds each item's folder and size; a folder is listed from `min` bytes.
fn space_map(env: &Env, covered: &[(PathBuf, u64)], limit: Duration, min: u64) -> Vec<Item> {
    let walk = match env.space_cache.as_deref().and_then(|p| load_walk(p, &env.home)) {
        Some(w) => w,
        None => new_walk(env, limit, min),
    };
    map_from_walk(walk, &env.home, covered, limit, min)
}

/// Walks the home folder and keeps the walk at `env.space_cache` when it finished in time.
fn new_walk(env: &Env, limit: Duration, min: u64) -> SpaceWalk {
    let w = walk_home(&env.home, limit, min);
    if let (true, Some(p)) = (w.complete, env.space_cache.as_deref()) {
        save_walk(p, &env.home, &w);
    }
    w
}

/// Each item's folder and size, for the space map.
fn covered_by(items: &[Item], home: &Path) -> Vec<(PathBuf, u64)> {
    items.iter().filter_map(|i| Some((item_path(i, home)?, i.bytes))).collect()
}

/// The space map for a plan made without one, from the walk kept at `env.space_cache`. None when
/// there is no walk of this home folder from the last few hours.
pub fn cached_space_map(env: &Env, items: &[Item]) -> Option<Vec<Item>> {
    let walk = load_walk(env.space_cache.as_deref()?, &env.home)?;
    Some(map_from_walk(walk, &env.home, &covered_by(items, &env.home), SPACE_LIMIT, SPACE_MIN))
}

/// The space map for a plan made without one, from a new walk of the home folder. This takes up
/// to `SPACE_LIMIT`, so it runs on a worker thread. The walk is kept at `env.space_cache`.
pub fn walk_space_map(env: &Env, items: &[Item]) -> Vec<Item> {
    let walk = new_walk(env, SPACE_LIMIT, SPACE_MIN);
    map_from_walk(walk, &env.home, &covered_by(items, &env.home), SPACE_LIMIT, SPACE_MIN)
}

fn map_from_walk(walk: SpaceWalk, home: &Path, covered: &[(PathBuf, u64)], limit: Duration, min: u64) -> Vec<Item> {
    let mut nodes = walk.nodes;
    // The deepest first, so a folder's listed subfolders are known before the folder itself.
    nodes.sort_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
    let mut below: std::collections::HashMap<PathBuf, u64> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for (path, total) in &nodes {
        // A folder inside an item is explained by it.
        if covered.iter().any(|(c, _)| path.starts_with(c)) {
            continue;
        }
        let explained: u64 = covered.iter().filter(|(c, _)| c.starts_with(path)).map(|(_, b)| b).sum();
        let listed = below.get(path).copied().unwrap_or(0);
        let rest = total.saturating_sub(explained).saturating_sub(listed);
        let shown = path != home && rest >= min;
        if shown {
            out.push(Item { id: format!("space:{}", path.display()), tier: Tier::Unknown, what: home_label(path, home), bytes: rest, action: Action::None, note: String::new() });
        }
        if path == home && (rest >= min / 20 || !walk.complete) {
            let note = if walk.complete { String::new() } else { format!("the walk stopped after {} s, so part of the home folder is missing", limit.as_secs()) };
            out.push(Item { id: "space:other".into(), tier: Tier::Unknown, what: "smaller folders and files in the home folder".into(), bytes: rest, action: Action::None, note });
        }
        if let Some(parent) = path.parent() {
            *below.entry(parent.to_path_buf()).or_default() += listed + if shown { rest } else { 0 };
        }
    }
    out
}

/// `path` as `~/a/b` when it is inside `home`, with `/` between the names on every platform.
fn home_label(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => {
            let names: Vec<_> = rest.components().map(|c| c.as_os_str().to_string_lossy()).collect();
            format!("~/{}", names.join("/"))
        }
        Err(_) => path.display().to_string(),
    }
}

/// One line: the used disk, what the plan's items explain, and the rest. With a space map, the
/// rest is split into the home folder and outside it (macOS, apps, local snapshots).
pub fn summary_line(used: u64, items: &[Item]) -> String {
    let found: u64 = items.iter().filter(|i| i.tier != Tier::Unknown).map(|i| i.bytes).sum();
    let rest = used.saturating_sub(found);
    let mut line = format!("Used {} · found by jazari {} · not explained {}", fmt_bytes(used), fmt_bytes(found), fmt_bytes(rest));
    if items.iter().any(|i| i.tier == Tier::Unknown) {
        let home: u64 = items.iter().filter(|i| i.tier == Tier::Unknown).map(|i| i.bytes).sum::<u64>().min(rest);
        line.push_str(&format!(" ({} in the home folder, {} outside it)", fmt_bytes(home), fmt_bytes(rest - home)));
    }
    line
}

/// Build output and dependencies in a project (or a worktree). `idle` is how long the project has
/// had no session, None while one runs. Build output a build uses is reported as kept; otherwise it
/// is tier A in a project idle for a day, and tier B in a project in use, with Rust's incremental
/// cache apart in tier A. Dependencies wait until the project is idle for days. What is kept is
/// reported, so the summary can account for it.
fn project_items(root: &Path, idle: Option<f64>, name: &str, procs: &[Proc], env: &Env) -> Vec<Item> {
    let mut out = Vec::new();
    let remove = |path: &Path| Action::RemoveDir { path: path.to_path_buf(), kind: DirKind::Project { root: root.to_path_buf() } };
    for path in find_project_dirs(root) {
        let Some((kind, tier)) = project_dir_kind(&path) else { continue };
        // What runs on its own must be provably uncommitted; tier B waits for a confirmation.
        if tier == Tier::A && !(path.join("CACHEDIR.TAG").exists() || git_ignored(&path, env)) {
            continue;
        }
        let bytes = dir_size(&path);
        if bytes < MIN_BYTES {
            continue;
        }
        let what = format!("{kind} in {name}");
        let kept = |note: String| Item { id: format!("kept:{}", path.display()), tier: Tier::Info, what: what.clone(), bytes, action: Action::None, note };
        if tier != Tier::A {
            let enough = if kind == "node_modules" && has_lockfile(&path) { DEPS_LOCKED_IDLE_SECS } else { DEPS_IDLE_SECS };
            match idle {
                None => out.push(kept("kept while a session runs in this project".into())),
                Some(idle) if idle < enough => out.push(kept(format!("kept until the project has no session for {} days", (enough / 86_400.0).round()))),
                Some(idle) => out.push(Item { id: path.display().to_string(), tier, what, bytes, action: remove(&path), note: format!("no session for {} days", (idle / 86_400.0).floor()) }),
            }
            continue;
        }
        if let Some(why) = build_use(&path, root, procs, env) {
            out.push(kept(format!("kept: {why}")));
            continue;
        }
        if let Some(idle) = idle.filter(|i| *i >= BUILD_IDLE_SECS) {
            out.push(Item { id: path.display().to_string(), tier, what, bytes, action: remove(&path), note: format!("no session for {} days", (idle / 86_400.0).floor()) });
            continue;
        }
        // The project is in use but no build is: the build output is slow to get back (tier B).
        // Rust's incremental cache only makes the next build slower, so it goes first (tier A).
        let mut rest = bytes;
        if kind == RUST_BUILD {
            for inc in incremental_dirs(&path) {
                let size = dir_size(&inc);
                if size >= MIN_BYTES {
                    rest = rest.saturating_sub(size);
                    let note = "no build uses it; the next build takes longer".to_string();
                    out.push(Item { id: inc.display().to_string(), tier: Tier::A, what: format!("Rust incremental cache in {name}"), bytes: size, action: remove(&inc), note });
                }
            }
        }
        if rest >= MIN_BYTES {
            let note = if kind == RUST_BUILD { "no build uses it; cargo clean frees it" } else { "no build uses it" };
            out.push(Item { id: path.display().to_string(), tier: Tier::B, what, bytes: rest, action: remove(&path), note: note.into() });
        }
    }
    out
}

/// Everything that could be cleaned, largest first within each tier.
pub fn plan(env: &Env) -> Vec<Item> {
    // Without a real home folder every path check below would pass.
    if !env.home.is_absolute() {
        return Vec::new();
    }
    let mut items = Vec::new();
    for c in CACHES {
        let Some(path) = c.paths.iter().map(|p| env.home.join(p)).find(|p| p.is_dir()) else { continue };
        let bytes = dir_size(&path);
        if bytes < MIN_BYTES {
            continue;
        }
        let busy: Vec<&str> = c.tools.iter().copied().filter(|t| env.running.contains(*t)).collect();
        let note = if busy.is_empty() { String::new() } else { format!("skipped while {} runs", busy.join(", ")) };
        items.push(Item {
            id: c.id.into(),
            tier: c.tier,
            what: c.what.into(),
            bytes,
            action: Action::RemoveDir { path, kind: DirKind::Cache { tools: c.tools } },
            note,
        });
    }

    // Projects: the folders sessions ran in, each scanned once (a folder inside another is covered).
    let mut roots: Vec<(PathBuf, f64)> = Vec::new();
    let mut projects = env.projects.clone();
    projects.sort_by(|a, b| a.0.cmp(&b.0));
    for (dir, at) in projects {
        if dir == env.home || !dir.starts_with(&env.home) || !dir.is_dir() {
            continue;
        }
        match roots.iter_mut().find(|(r, _)| dir.starts_with(r)) {
            Some((_, last)) => *last = last.max(at),
            None => roots.push((dir, at)),
        }
    }
    let procs = (env.procs)();
    for (root, last) in &roots {
        let live = is_live(root, env);
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        items.extend(project_items(root, (!live).then(|| env.now - last), &name, &procs, env));
        // Worktrees of a busy project are left alone (`worktree_items` skips them) but counted.
        // Only build output no build uses comes out of them, as in the project itself.
        let worktrees = root.join(".claude/worktrees");
        if live && worktrees.is_dir() {
            let mut build = Vec::new();
            for e in std::fs::read_dir(&worktrees).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
                    build.extend(project_items(&e.path(), None, &format!("a worktree of {name}"), &procs, env).into_iter().filter(|i| i.action != Action::None));
                }
            }
            let bytes = dir_size(&worktrees).saturating_sub(build.iter().map(|i| i.bytes).sum());
            items.extend(build);
            if bytes >= MIN_BYTES {
                let what = format!("Claude Code worktrees in {name}");
                items.push(Item { id: format!("kept:{}", worktrees.display()), tier: Tier::Info, what, bytes, action: Action::None, note: "kept while a session runs in this project".into() });
            }
        }
    }

    items.extend(worktree_items(&roots, &procs, env));
    items.extend(claude_version_items(env));
    items.extend(scratch_items(env));
    items.extend(report_items(env));
    items.extend(backup_items(&roots, env));
    items.extend(docker_items(env));
    items.extend(xcode_items(env));
    items.extend(model_items(env));
    items.extend(ollama_items(env));
    if let Some(limit) = env.space_limit {
        let covered = covered_by(&items, &env.home);
        items.extend(space_map(env, &covered, limit, SPACE_MIN));
    }
    items.sort_by(|a, b| a.tier.cmp(&b.tier).then(b.bytes.cmp(&a.bytes)).then(a.id.cmp(&b.id)));
    items
}

// ---------- running ----------

/// The last checks right before a folder is deleted. Returns why it must be kept, if it must.
pub fn check_remove(path: &Path, kind: &DirKind, env: &Env) -> Result<(), String> {
    if !env.home.is_absolute() || !path.is_absolute() {
        return Err("the home folder or the path isn't known for certain".into());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| "it no longer exists".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("it is not a plain folder".into());
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let named_right = match kind {
        DirKind::Backup { original } => backup_base(name).is_some_and(|b| path.parent().map(|p| p.join(b)).as_ref() == Some(original)),
        DirKind::Scratch => is_session_id(name),
        DirKind::DeviceSupport => is_old_device_support(path, &env.home),
        DirKind::Models { .. } => is_hf_entry(path, &env.home),
        DirKind::Cache { .. } => REMOVABLE_NAMES.contains(&name) && is_cache_path(path, &env.home),
        DirKind::Project { .. } => REMOVABLE_NAMES.contains(&name) || is_tagged_cache(path) || incremental_of(path).is_some(),
    };
    if !named_right {
        return Err(format!("jazari never removes a folder named {name:?}"));
    }
    if path.components().any(|c| matches!(c.as_os_str().to_str(), Some(".git" | ".ssh" | ".gnupg")) || c.as_os_str().to_string_lossy().starts_with(".env")) {
        return Err("it is inside a protected folder".into());
    }
    // The real location, so a symlinked parent can't point the delete somewhere else.
    let real = path.canonicalize().map_err(|_| "its location can't be resolved".to_string())?;
    let parent_real = path.parent().and_then(|p| p.canonicalize().ok()).map(|p| p.join(name));
    if parent_real.as_deref() != Some(real.as_path()) {
        return Err("its path goes through a link".into());
    }
    let roots = [&env.home, &env.temp].map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf()));
    let in_roots = roots.iter().any(|r| real.starts_with(r) && real.components().count() >= r.components().count() + 2);
    let in_scratch = *kind == DirKind::Scratch && env.scratch.as_ref().is_some_and(|r| real.parent().and_then(Path::parent) == Some(r.as_path()));
    if !in_roots && !in_scratch {
        return Err("it is outside the home and temp folders".into());
    }
    match kind {
        DirKind::Cache { tools } => {
            if let Some(t) = tools.iter().find(|t| env.running.contains(**t)) {
                return Err(format!("{t} is running"));
            }
        }
        DirKind::Project { root } => {
            if !path.starts_with(root) {
                return Err("it is not inside its project".into());
            }
            // Build output (a Rust incremental cache counts as its build folder) stays only while a
            // build uses it, read again now, since a build may have started after the plan.
            // Dependencies stay while a session runs in the project.
            let build = incremental_of(path).or_else(|| project_dir_kind(path).filter(|(_, t)| *t == Tier::A).map(|_| path.to_path_buf()));
            match &build {
                Some(folder) => {
                    if let Some(why) = build_use(folder, root, &(env.procs)(), env) {
                        return Err(why);
                    }
                }
                None if project_dir_kind(path).is_none() => return Err("it no longer looks like build output".into()),
                None if is_live(root, env) => return Err("a session is running in this project".into()),
                None => {}
            }
            // In a worktree, a subagent working anywhere in it keeps its dependencies.
            let worktree = root.parent().is_some_and(|p| p.ends_with(".claude/worktrees"));
            if in_use(if worktree && build.is_none() { root } else { path }, env) {
                return Err("a process is working in it".into());
            }
        }
        DirKind::DeviceSupport => {
            if env.running.contains("xcode") {
                return Err("Xcode is running".into());
            }
        }
        DirKind::Models { days, tools } => {
            if let Some(t) = tools.iter().find(|t| env.running.contains(**t)) {
                return Err(format!("{t} is running"));
            }
            if newest_age_days(path, 3) < *days {
                return Err(format!("it was used in the last {days} days"));
            }
        }
        DirKind::Scratch => {
            if env.live_ids.contains(name) {
                return Err("its session is still running".into());
            }
            if age_days(path) < SCRATCH_DAYS {
                return Err("it changed this week".into());
            }
            if in_use(path, env) {
                return Err("a process is working in it".into());
            }
        }
        DirKind::Backup { original } => {
            if !original.is_dir() {
                return Err("the folder it copies is gone, so it may be the only copy".into());
            }
            if live_under(path, env) {
                return Err("a session is running in it".into());
            }
        }
    }
    Ok(())
}

/// What happened to one item.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done { freed: u64 },
    Kept(String),
    Failed(String),
}

pub fn run_item(item: &Item, env: &Env, measure: &dyn Fn() -> Option<u64>) -> Outcome {
    let before = measure();
    let result = match &item.action {
        Action::None => return Outcome::Kept("report only".into()),
        Action::RemoveDir { path, kind } => match check_remove(path, kind, env) {
            Err(why) => return Outcome::Kept(why),
            Ok(()) => {
                // Cargo removes its own build folder. `--target-dir` names the folder, so a shared
                // one such as `.claude/team-target` (or a CARGO_TARGET_DIR jazari inherited) can't
                // send it elsewhere. Without cargo, or when it fails, the folder is deleted here.
                let root = match kind {
                    DirKind::Project { root } => Some(root),
                    _ => None,
                };
                let manifest = root.and_then(|r| cargo_manifest(path, r));
                let cleaned = manifest.is_some_and(|m| {
                    let (m, t) = (m.to_string_lossy(), path.to_string_lossy());
                    (env.run)("cargo", &["clean", "--manifest-path", &m, "--target-dir", &t], Duration::from_secs(600)).is_some()
                });
                if cleaned { Ok(()) } else { std::fs::remove_dir_all(path).map_err(|e| e.to_string()) }
            }
        },
        Action::Docker(args) => (env.run)("docker", args, Duration::from_secs(600)).map(|_| ()).ok_or_else(|| "docker failed".to_string()),
        Action::DockerVolumeRm(name) => {
            if !valid_volume_name(name) {
                return Outcome::Kept("not a plain volume name".into());
            }
            // Without -f, Docker refuses a volume a container still uses.
            (env.run)("docker", &["volume", "rm", name], Duration::from_secs(60)).map(|_| ()).ok_or_else(|| "docker refused (a container may use it)".to_string())
        }
        Action::RemoveClaudeVersion(path) => match check_claude_version(path, &env.home) {
            Err(why) => return Outcome::Kept(why),
            Ok(()) => std::fs::remove_file(path).map_err(|e| e.to_string()),
        },
        Action::OllamaRm(name) => {
            if !valid_ollama_name(name) {
                return Outcome::Kept("not a plain model name".into());
            }
            (env.run)("ollama", &["rm", name], Duration::from_secs(120)).map(|_| ()).ok_or_else(|| "ollama failed (it may not be running)".to_string())
        }
        Action::Xcrun(args) => (env.run)("xcrun", args, Duration::from_secs(600)).map(|_| ()).ok_or_else(|| "xcrun failed".to_string()),
        Action::DockerContainerRm(id) => {
            if !valid_container_id(id) {
                return Outcome::Kept("not a container id".into());
            }
            // Without -f, Docker refuses a running container.
            (env.run)("docker", &["rm", id], Duration::from_secs(60)).map(|_| ()).ok_or_else(|| "docker refused (it may be running again)".to_string())
        }
        Action::GitWorktreeRemove { repo, path } => {
            if is_live(repo, env) || in_use(path, env) {
                return Outcome::Kept("a session or process is working in it".into());
            }
            let (repo, path) = (repo.to_string_lossy(), path.to_string_lossy());
            // Without --force, git refuses a worktree with changes.
            (env.run)("git", &["-C", &repo, "worktree", "remove", &path], Duration::from_secs(60))
                .map(|_| ())
                .ok_or_else(|| "git refused (the worktree has changes)".to_string())
        }
    };
    match result {
        Ok(()) => Outcome::Done { freed: measure().zip(before).map_or(0, |(after, before)| after.saturating_sub(before)) },
        Err(e) => Outcome::Failed(e),
    }
}

/// Runs one item through jazari's action gate and records it in the usage history when it ran.
pub fn run_and_record(item: &Item, env: &Env, auto: bool) -> Outcome {
    let action = crate::act::Action::new(crate::act::Kind::Clean, item.id.as_str()).detail(item.what.as_str()).on_its_own(auto);
    if let Err(why) = crate::act::check(&action) {
        return Outcome::Kept(why);
    }
    let home = env.home.clone();
    let measure = move || crate::disk::measure(&home).map(|r| r.available);
    let outcome = run_item(item, env, &measure);
    match &outcome {
        Outcome::Done { freed } => crate::act::record(&action, "done", &format!("freed {}", fmt_bytes(*freed))),
        Outcome::Kept(why) => crate::act::record(&action, "kept", why),
        Outcome::Failed(e) => crate::act::record(&action, "failed", e),
    }
    // The space map counted what is now gone; the next plan walks the home folder again.
    if matches!(outcome, Outcome::Done { .. }) {
        let _ = std::fs::remove_file(space_cache_path());
    }
    if let Outcome::Done { freed } = &outcome
        && let Ok(conn) = crate::store::open()
    {
        let path = match &item.action {
            Action::RemoveDir { path, .. } | Action::GitWorktreeRemove { path, .. } | Action::RemoveClaudeVersion(path) => path.display().to_string(),
            Action::DockerVolumeRm(name) | Action::DockerContainerRm(name) | Action::OllamaRm(name) => name.clone(),
            _ => String::new(),
        };
        let c = crate::store::Cleanup { item: &item.id, tier: item.tier.key(), path: &path, estimated: item.bytes, freed: *freed, auto };
        let _ = crate::store::record_cleanup(&conn, crate::now(), &c);
    }
    outcome
}

/// Runs the items one at a time.
fn run_all(items: &[&Item], env: &Env, auto: bool) -> Vec<(String, u64, Outcome)> {
    items.iter().map(|item| (item.what.clone(), item.bytes, run_and_record(item, env, auto))).collect()
}

/// Bytes freed in the last 30 days, from the usage history.
pub fn freed_last_30_days(now: f64) -> Option<u64> {
    crate::store::open_readonly().ok().and_then(|c| crate::store::freed_since(&c, now - 30.0 * 86_400.0).ok())
}

/// Turns automatic tier A cleanup on or off.
pub fn set_auto(on: bool) -> anyhow::Result<()> {
    set_disk("auto_clean", on)
}

/// Turns automatic tier B cleanup on or off.
pub fn set_auto_b(on: bool) -> anyhow::Result<()> {
    set_disk("auto_clean_tier_b", on)
}

/// Sets the disk level at which automatic cleanup starts: the warning level, or the earlier
/// notice level.
pub fn set_auto_from(level: crate::disk::Level) -> anyhow::Result<()> {
    set_disk("auto_clean_from", level.key())
}

fn set_disk(key: &str, value: impl Into<serde_json::Value>) -> anyhow::Result<()> {
    let mut disk = crate::settings::get("disk").and_then(|v| v.as_object().cloned()).unwrap_or_default();
    disk.insert(key.into(), value.into());
    crate::settings::set("disk", serde_json::Value::Object(disk))
}

/// Whether automatic cleanup goes on to tier B when tier A was not enough (on unless turned off).
/// It needs automatic cleanup itself to be on.
pub fn auto_b_enabled() -> bool {
    crate::disk::Config::load().clean_b
}

// ---------- automatic cleanup ----------

/// Whether jazari cleans tier A on its own at the warning level (on unless turned off). At the
/// critical level it does so either way.
pub fn auto_enabled() -> bool {
    crate::settings::get("disk").and_then(|d| d.get("auto_clean").and_then(serde_json::Value::as_bool)).unwrap_or(true)
}

/// The disk level at which automatic cleanup starts: warning unless set to the earlier notice.
pub fn auto_from() -> crate::disk::Level {
    auto_from_setting(crate::settings::get("disk").as_ref())
}

fn auto_from_setting(disk: Option<&serde_json::Value>) -> crate::disk::Level {
    match disk.and_then(|d| d.get("auto_clean_from")).and_then(serde_json::Value::as_str) {
        Some("notice") => crate::disk::Level::Notice,
        _ => crate::disk::Level::Warning,
    }
}

/// Whether automatic cleanup starts at this disk level: from `from` up with auto-clean on, and at
/// the critical level either way.
fn auto_due(level: crate::disk::Level, from: crate::disk::Level, on: bool) -> bool {
    level >= crate::disk::Level::Critical || (on && level >= from)
}

fn stamp_path() -> PathBuf {
    crate::claude_data_dir().join("clean-auto.stamp")
}

/// Called by the guard hook: starts a detached automatic cleanup when the disk is at the level set
/// for it (warning or notice; critical without auto-clean) and none ran in the last half hour. One
/// stat when not due.
pub fn maybe_start(level: crate::disk::Level) {
    if !auto_due(level, auto_from(), auto_enabled()) || crate::act::paused() {
        return;
    }
    let stamp = stamp_path();
    let due = std::fs::metadata(&stamp).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age >= AUTO_EVERY);
    if !due || std::fs::create_dir_all(crate::claude_data_dir()).is_err() || std::fs::write(&stamp, b"").is_err() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = crate::hook::detached(std::process::Command::new(exe).args(["watch", "clean", "--auto"])).spawn();
    }
}

/// Held while a cleanup runs, so two never remove things at once; released when dropped.
pub struct CleanLock(PathBuf);

impl CleanLock {
    pub fn take() -> Option<Self> {
        let lock = crate::claude_data_dir().join("clean.lock");
        // A lock older than an hour was left by a cleanup that died.
        if std::fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(3600)) {
            let _ = std::fs::remove_file(&lock);
        }
        std::fs::create_dir_all(crate::claude_data_dir()).ok()?;
        std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).ok()?;
        Some(CleanLock(lock))
    }
}

impl Drop for CleanLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `jazari watch clean --auto`: tier A, then, while the disk is still at the level set for
/// automatic cleanup (warning or notice) and automatic tier B cleanup is on, the tier B items from
/// the largest down. It stops as soon as the disk is below that level. Then one notification says
/// what was freed.
fn auto() -> anyhow::Result<()> {
    let cfg = crate::disk::Config::load();
    let home = dirs::home_dir().unwrap_or_default();
    let level = crate::disk::measure(&home).map(|r| cfg.thresholds.level(&r)).unwrap_or_default();
    let from = auto_from();
    if !auto_due(level, from, auto_enabled()) {
        return Ok(());
    }
    if crate::act::paused() {
        return Ok(());
    }
    let Some(lock) = CleanLock::take() else { return Ok(()) };
    let env = Env::real();
    let items = plan(&env);
    let tier_a: Vec<&Item> = items.iter().filter(|i| i.tier == Tier::A).collect();
    let mut results = run_all(&tier_a, &env, true);
    if auto_enabled() && cfg.clean_b {
        let still_full = || crate::disk::measure(&home).is_some_and(|r| cfg.thresholds.level(&r) >= from);
        results.extend(tier_b_while(&items, still_full, |item| run_and_record(item, &env, true)));
    }
    drop(lock);
    let done: Vec<String> = results
        .iter()
        .filter(|(_, _, o)| matches!(o, Outcome::Done { .. }))
        .map(|(what, bytes, _)| format!("{what} {}", fmt_bytes(*bytes)))
        .collect();
    if !done.is_empty() {
        let total: u64 = results.iter().filter(|(_, _, o)| matches!(o, Outcome::Done { .. })).map(|(_, b, _)| *b).sum();
        let now = crate::disk::measure(&home).map(|r| format!(" · disk now {:.0}% full", r.used_pct())).unwrap_or_default();
        crate::alerts::notify(&format!("jazari freed about {}", fmt_bytes(total)), &format!("{}{now}", done.join(", ")));
    }
    Ok(())
}

/// Runs the tier B items from the largest down while `full` says the disk still needs space.
fn tier_b_while(items: &[Item], full: impl Fn() -> bool, mut run: impl FnMut(&Item) -> Outcome) -> Vec<(String, u64, Outcome)> {
    let mut b: Vec<&Item> = items.iter().filter(|i| i.tier == Tier::B).collect();
    b.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    let mut out = Vec::new();
    for item in b {
        if !full() {
            break;
        }
        out.push((item.what.clone(), item.bytes, run(item)));
    }
    out
}

// ---------- Claude Code versions, scratch folders, and what jazari only reports ----------

/// Where Claude Code's native installer keeps one file per CLI version.
fn claude_versions_dir(home: &Path) -> PathBuf {
    home.join(".local/share/claude/versions")
}

/// The version `~/.local/bin/claude` runs, and the newest other one, which are always kept.
fn kept_claude_versions(home: &Path) -> Vec<PathBuf> {
    let dir = claude_versions_dir(home);
    let current = std::fs::read_link(home.join(".local/bin/claude")).ok().map(|p| if p.is_absolute() { p } else { home.join(".local/bin").join(p) });
    let mut versions: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let parts: Option<Vec<u64>> = name.split('.').map(|p| p.parse().ok()).collect();
            Some((parts?, e.path()))
        })
        .collect();
    versions.sort();
    let mut keep: Vec<PathBuf> = current.into_iter().collect();
    if let Some((_, newest)) = versions.iter().rev().find(|(_, p)| !keep.contains(p)) {
        keep.push(newest.clone());
    }
    keep
}

fn check_claude_version(path: &Path, home: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| "it no longer exists".to_string())?;
    if !meta.is_file() || path.parent() != Some(claude_versions_dir(home).as_path()) {
        return Err("it is not a Claude Code version file".into());
    }
    if !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.is_empty() && n.split('.').all(|p| p.parse::<u64>().is_ok())) {
        return Err("it is not named like a version".into());
    }
    if kept_claude_versions(home).iter().any(|k| k == path) {
        return Err("it is the current version or the one kept to go back to".into());
    }
    Ok(())
}

/// Old Claude Code CLI versions: everything but the current and the newest other one (tier B).
fn claude_version_items(env: &Env) -> Vec<Item> {
    let keep = kept_claude_versions(&env.home);
    let Ok(entries) = std::fs::read_dir(claude_versions_dir(&env.home)) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && !keep.contains(&e.path()))
        .filter(|e| check_claude_version(&e.path(), &env.home).is_ok())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            Item {
                id: format!("claude-version:{name}"),
                tier: Tier::B,
                what: format!("Claude Code CLI {name}"),
                bytes: e.metadata().map_or(0, |m| on_disk(&m, &mut HashSet::new())),
                action: Action::RemoveClaudeVersion(e.path()),
                note: "an older version; the current one and the newest other are kept".into(),
            }
        })
        .collect()
}

/// Scratch folders untouched this long belong to finished sessions.
const SCRATCH_DAYS: u64 = 7;

/// Where Claude Code makes its per-session scratch folders: `/tmp/claude-<uid>`.
fn scratch_root() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        Path::new("/tmp").canonicalize().ok().map(|t| t.join(format!("claude-{uid}")))
    }
    #[cfg(not(unix))]
    None
}

/// A session id: 36 characters of hex digits and dashes.
fn is_session_id(name: &str) -> bool {
    name.len() == 36 && name.chars().all(|c| c.is_ascii_hexdigit() || c == '-') && name.matches('-').count() == 4
}

/// Session scratch folders untouched for a week (tier B).
fn scratch_items(env: &Env) -> Vec<Item> {
    let Some(root) = &env.scratch else { return Vec::new() };
    let mut out = Vec::new();
    for project in std::fs::read_dir(root).into_iter().flatten().flatten() {
        for session in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
            let path = session.path();
            let name = session.file_name().to_string_lossy().into_owned();
            // A session's folder is named after it, and a long run may leave its top folder unchanged.
            let running = env.live_ids.contains(&name) || in_use(&path, env);
            if !is_session_id(&name) || age_days(&path) < SCRATCH_DAYS || running {
                continue;
            }
            let bytes = dir_size(&path);
            if bytes < MIN_BYTES {
                continue;
            }
            out.push(Item {
                id: path.display().to_string(),
                tier: Tier::B,
                what: "Claude Code session scratch folder".into(),
                bytes,
                action: Action::RemoveDir { path: path.clone(), kind: DirKind::Scratch },
                note: format!("unchanged for {} days", age_days(&path)),
            });
        }
    }
    out
}

/// Space jazari leaves to its owner, with the way to free it.
fn report_items(env: &Env) -> Vec<Item> {
    let home = &env.home;
    let mut out = Vec::new();
    let mut report = |id: &str, what: String, bytes: u64, note: &str| {
        if bytes >= MIN_BYTES || (bytes == 0 && !note.is_empty() && id == "time-machine-snapshots") {
            out.push(Item { id: id.into(), tier: Tier::Info, what, bytes, action: Action::None, note: note.into() });
        }
    };
    let size = |p: PathBuf| if p.is_dir() { dir_size(&p) } else { 0 };
    report("claude-vm-bundles", "Claude desktop's VM image".into(), size(home.join("Library/Application Support/Claude/vm_bundles")), "managed by the Claude app; quit it before you delete it");
    report(
        "claude-transcripts",
        "Claude Code transcripts".into(),
        size(home.join(".claude/projects")),
        "Claude Code removes old ones itself; `cleanupPeriodDays` in ~/.claude/settings.json keeps fewer days",
    );
    report("trash", "the Trash".into(), size(home.join(".Trash")), "empty the Trash in Finder");
    // Node versions other than nvm's default.
    let default = std::fs::read_to_string(home.join(".nvm/alias/default")).unwrap_or_default();
    for v in std::fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().flatten() {
        let name = v.file_name().to_string_lossy().into_owned();
        if !default.trim().is_empty() && name.trim_start_matches('v').starts_with(default.trim().trim_start_matches('v')) {
            continue;
        }
        report(&format!("nvm:{name}"), format!("Node {name} (nvm)"), size(v.path()), &format!("`nvm uninstall {name}` if no project needs it"));
    }
    // Rust toolchains other than the default.
    let rust_default = (env.run)("rustup", &["default"], Duration::from_secs(5)).unwrap_or_default();
    for t in std::fs::read_dir(home.join(".rustup/toolchains")).into_iter().flatten().flatten() {
        let name = t.file_name().to_string_lossy().into_owned();
        if rust_default.is_empty() || rust_default.starts_with(&name) {
            continue;
        }
        report(&format!("rustup:{name}"), format!("Rust toolchain {name}"), size(t.path()), &format!("`rustup toolchain uninstall {name}` if no project pins it"));
    }
    // Time Machine's local snapshots are often the hidden part of "System Data".
    if let Some(list) = (env.run)("tmutil", &["listlocalsnapshots", "/"], Duration::from_secs(10)) {
        let n = list.lines().filter(|l| l.contains("com.apple.TimeMachine")).count();
        if n > 0 {
            report("time-machine-snapshots", format!("{n} Time Machine local snapshots"), 0, "size unknown; `tmutil thinlocalsnapshots / 999999999999 4` asks macOS to thin them");
        }
    }
    // The largest app caches jazari doesn't already list.
    let known = ["Homebrew", "pip", "Yarn", "go-build", "uv", "pnpm"];
    let mut caches: Vec<(String, u64)> = std::fs::read_dir(home.join("Library/Caches"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !known.contains(&n.as_str()))
        .map(|n| {
            let b = size(home.join("Library/Caches").join(&n));
            (n, b)
        })
        .collect();
    caches.sort_by_key(|c| std::cmp::Reverse(c.1));
    for (name, bytes) in caches.into_iter().take(3).filter(|(_, b)| *b >= 500_000_000) {
        report(&format!("app-cache:{name}"), format!("{name} cache"), bytes, "the app rebuilds it; clear it from the app, or quit the app and delete it");
    }
    out
}

/// What to know before freeing a report-only item yourself. jazari never runs any of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Guide {
    /// Whether it is safe to delete: yes, yes with a condition, or no.
    pub safe: String,
    /// What happens after: what comes back on its own and what is lost.
    pub effect: String,
    /// The exact way to free it, all of it or by date.
    pub how: String,
}

/// A path in the home folder as a shell reads it: `~/` and then `rest`. When `rest` holds a space or
/// another character that the shell reads, it is put in double quotes after `~/`, so that it pastes
/// as one word and `~` still expands: `~/"Library/Application Support/Claude/vm_bundles"`.
fn home_path(rest: &str) -> String {
    if rest.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+:@%=".contains(c)) {
        return format!("~/{rest}");
    }
    let mut quoted = String::new();
    for c in rest.chars() {
        // Inside double quotes the shell still reads these four.
        if matches!(c, '"' | '$' | '`' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    format!("~/\"{quoted}\"")
}

/// What `y` copies from a guide's `how`: the commands in backticks (one per line), else the first
/// `~/` path, else the whole line. A backticked part counts as a command when it has a space, so
/// names to check, such as `.nvmrc`, are left out. A path is copied in the form that `home_path`
/// gives, so a path with a space still pastes as one word.
pub fn how_to_copy(how: &str) -> String {
    let cmds: Vec<&str> = how.split('`').skip(1).step_by(2).filter(|c| c.trim().contains(' ')).collect();
    if !cmds.is_empty() {
        return cmds.join("\n");
    }
    if let Some(at) = how.find("~/") {
        let rest = &how[at + 2..];
        // A quoted path ends at its closing quote; one without quotes ends at a comma or a semicolon.
        if let Some(body) = rest.strip_prefix('"') {
            let mut escaped = false;
            for (i, c) in body.char_indices() {
                match c {
                    '"' if !escaped => return format!("~/{}", &rest[..i + 2]),
                    '\\' => escaped = !escaped,
                    _ => escaped = false,
                }
            }
        }
        let end = rest.find([',', ';']).unwrap_or(rest.len());
        return home_path(rest[..end].trim_end());
    }
    how.trim().to_string()
}

/// The guide for a report-only item, by its id.
pub fn guide(id: &str) -> Option<Guide> {
    let g = |safe: &str, effect: &str, how: &str| Some(Guide { safe: safe.into(), effect: effect.into(), how: how.into() });
    if let Some(v) = id.strip_prefix("nvm:") {
        return g(
            &format!("yes, if no project needs Node {v}"),
            &format!("projects that pin {v} fail until `nvm install {v}` puts it back"),
            &format!("check `.nvmrc` and `engines` in package.json of your projects, then `nvm uninstall {v}`"),
        );
    }
    if let Some(t) = id.strip_prefix("rustup:") {
        return g(
            "yes, if no project pins it",
            "a project that pins it downloads it again on its next build",
            &format!("check `rust-toolchain.toml` in your projects, then `rustup toolchain uninstall {t}`"),
        );
    }
    if let Some(name) = id.strip_prefix("app-cache:") {
        if name == "ms-playwright" {
            return g(
                "yes; keep only browsers your tests still use",
                "`npx playwright install` downloads the browsers again (several hundred MB each)",
                "`npx playwright uninstall --all`, or delete old browser folders in ~/Library/Caches/ms-playwright",
            );
        }
        if name.ends_with(".ShipIt") {
            return g(
                "yes, with the app quit",
                "it holds a downloaded update; the app downloads it again",
                &format!("quit the app, then delete {}", home_path(&format!("Library/Caches/{name}"))),
            );
        }
        return g(
            "yes, with the app quit",
            "the app fills it again as it runs; its first start may be slower; no data is lost",
            &format!("clear it in the app's settings, or quit the app and delete {}", home_path(&format!("Library/Caches/{name}"))),
        );
    }
    match id {
        "claude-vm-bundles" => g(
            "yes, with Claude desktop quit; never while it runs",
            "Claude desktop downloads the image again (several GB) when a task needs it; files inside the VM are lost",
            &format!("quit Claude desktop, then delete {}", home_path("Library/Application Support/Claude/vm_bundles")),
        ),
        "claude-transcripts" => g(
            "yes for old ones; recent ones are needed to resume sessions",
            "deleted sessions can't be resumed or read again; nothing rebuilds them",
            "set `cleanupPeriodDays` (default 30) in ~/.claude/settings.json, or `find ~/.claude/projects -name '*.jsonl' -mtime +30 -delete`",
        ),
        "ios-simulators" => g(
            "yes for unavailable ones; the others hold test apps and their data",
            "deleted simulators lose their apps and data; Xcode can create new ones",
            "`xcrun simctl delete unavailable`; Xcode > Settings > Components removes whole runtimes",
        ),
        "xcode-archives" => g(
            "yes for builds you no longer ship or debug",
            "you can't read crash reports from those builds any more; nothing rebuilds them",
            "Xcode > Window > Organizer > Archives, select old ones and delete them",
        ),
        "ollama-models" => g(
            "yes for models you pulled; not for ones made with `ollama create`",
            "`ollama pull <name>` downloads a pulled model again",
            "start Ollama, then `ollama list` and `ollama rm <name>`",
        ),
        "hf-shared-blobs" => g(
            "yes for models you no longer use; not file by file",
            "code that uses a deleted model downloads it again",
            "`hf cache scan` lists the models, and `hf cache delete` removes the ones you pick",
        ),
        "lmstudio-models" => g(
            "yes for models you no longer use",
            "LM Studio downloads a model again when you pick it",
            "LM Studio > My Models, and delete the ones you don't use",
        ),
        "docker-disk-image" => g(
            "no: it holds every image, container and volume Docker keeps",
            "removing the file deletes all of Docker's data at once",
            "remove what Docker doesn't need, then restart Docker; Settings > Resources sets the image's limit",
        ),
        "trash" => g(
            "yes, if nothing in it is still needed",
            "the files are deleted permanently",
            "empty the Trash in Finder; Finder > Settings > Advanced removes items after 30 days",
        ),
        "time-machine-snapshots" => g(
            "yes; backups on the Time Machine disk stay",
            "you can't restore from these local snapshots; macOS makes new ones",
            "`tmutil thinlocalsnapshots / 999999999999 4`, or `tmutil deletelocalsnapshots <date>` for one date",
        ),
        _ => None,
    }
}

// ---------- daily scan ----------

/// The plan is measured on its own at most this often when the dashboard opens.
const DAILY: Duration = Duration::from_secs(86_400);
/// Smaller totals aren't worth a note.
const HINT_BYTES: u64 = 1_000_000_000;

/// Once a day, measures the plan on a thread and reports what tiers A and B could free, when it
/// is worth a note. None when the last scan was under a day ago.
pub fn daily_scan() -> Option<std::sync::mpsc::Receiver<u64>> {
    let stamp = crate::claude_data_dir().join("clean-scan.stamp");
    let due = std::fs::metadata(&stamp).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age >= DAILY);
    if !due || std::fs::create_dir_all(crate::claude_data_dir()).is_err() || std::fs::write(&stamp, b"").is_err() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let total = removable(&plan(&Env::real()));
        if total >= HINT_BYTES {
            let _ = tx.send(total);
        }
    });
    Some(rx)
}

/// What the quick cleanup frees: every tier A item, then every tier B item, in plan order. Never
/// tier C, and never a row that jazari only reports.
pub fn quick_set(items: &[Item]) -> Vec<&Item> {
    let mut set: Vec<&Item> = items.iter().filter(|i| matches!(i.tier, Tier::A | Tier::B) && i.action != Action::None).collect();
    set.sort_by_key(|i| i.tier);
    set
}

/// "12.4 GB: 3 in A (1.1 GB, rebuilds itself), 2 in B (11.3 GB, slow to get back)".
pub fn quick_line(items: &[&Item]) -> String {
    let total: u64 = items.iter().map(|i| i.bytes).sum();
    let parts: Vec<String> = [(Tier::A, "rebuilds itself"), (Tier::B, "slow to get back")]
        .into_iter()
        .filter_map(|(tier, how)| {
            let of: Vec<&&Item> = items.iter().filter(|i| i.tier == tier).collect();
            let bytes: u64 = of.iter().map(|i| i.bytes).sum();
            (!of.is_empty()).then(|| format!("{} in {} ({}, {how})", of.len(), tier.key(), fmt_bytes(bytes)))
        })
        .collect();
    format!("{}: {}", fmt_bytes(total), parts.join(", "))
}

/// One removed, kept or failed line for each item of a run.
fn print_outcomes(results: &[(String, u64, Outcome)]) {
    for (what, bytes, outcome) in results {
        match outcome {
            Outcome::Done { freed } => println!("removed  {what} ({}, disk gained {})", fmt_bytes(*bytes), fmt_bytes(*freed)),
            Outcome::Kept(why) => println!("kept     {what}: {why}"),
            Outcome::Failed(e) => println!("failed   {what}: {e}"),
        }
    }
}

/// "Total: removed 4 items (12.0 GB) · kept 1 · failed 0".
fn total_line(results: &[(String, u64, Outcome)]) -> String {
    let removed: Vec<u64> = results.iter().filter(|(_, _, o)| matches!(o, Outcome::Done { .. })).map(|(_, b, _)| *b).collect();
    let kept = results.iter().filter(|(_, _, o)| matches!(o, Outcome::Kept(_))).count();
    let failed = results.iter().filter(|(_, _, o)| matches!(o, Outcome::Failed(_))).count();
    let plural = if removed.len() == 1 { "item" } else { "items" };
    format!("Total: removed {} {plural} ({}) · kept {kept} · failed {failed}", removed.len(), fmt_bytes(removed.iter().sum()))
}

// ---------- /clean in the build shell and the dashboard ----------

/// What `/clean` says: how full the disk is and what can go. Returns the text and the bytes that
/// [`free_safe`] would free.
pub fn offer() -> (String, u64) {
    let mut env = Env::real();
    env.space_limit = Some(SPACE_LIMIT);
    env.space_cache = Some(space_cache_path());
    let items = plan(&env);
    offer_text(crate::disk::measure(&env.home).map(|r| (r.used_pct(), r.free_gb())), &items)
}

/// The largest items of a list, by name: "Cargo cache 8.0 GB, npm cache 4.0 GB".
fn largest(list: &[&Item], n: usize) -> String {
    let mut list = list.to_vec();
    list.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    let mut names: Vec<String> = list.iter().take(n).map(|i| format!("{} {}", i.what, fmt_bytes(i.bytes))).collect();
    if list.len() > n {
        names.push(format!("{} more", list.len() - n));
    }
    names.join(", ")
}

fn offer_text(disk: Option<(f64, f64)>, items: &[Item]) -> (String, u64) {
    let mut out = Vec::new();
    if let Some((pct, free)) = disk {
        out.push(format!("The disk is {pct:.0}% full, with {free:.1} GB free."));
    }
    let a: Vec<&Item> = items.iter().filter(|i| i.tier == Tier::A).collect();
    let b: Vec<&Item> = items.iter().filter(|i| i.tier == Tier::B).collect();
    let a_bytes: u64 = a.iter().map(|i| i.bytes).sum();
    let b_bytes: u64 = b.iter().map(|i| i.bytes).sum();
    if a.is_empty() {
        out.push("No cache that rebuilds itself is worth removing now.".into());
    } else {
        out.push(format!("{} can go now without losing anything, because it rebuilds itself: {}.", fmt_bytes(a_bytes), largest(&a, 3)));
    }
    if !b.is_empty() {
        out.push(format!("{} more is safe to remove but slow to get back. The disk cleanup view (D in the dashboard) lists it.", fmt_bytes(b_bytes)));
    }
    (out.join(" "), a_bytes)
}

/// `/clean free`: removes every tier A item, the caches that rebuild themselves, as
/// `jazari watch clean --tier-a` does.
pub fn free_safe() -> anyhow::Result<String> {
    let env = Env::real();
    let items = plan(&env);
    let chosen: Vec<&Item> = items.iter().filter(|i| i.tier == Tier::A).collect();
    if chosen.is_empty() {
        return Ok("There was nothing to free: no cache that rebuilds itself is worth removing now.".into());
    }
    let Some(_lock) = CleanLock::take() else { anyhow::bail!("another cleanup is running; try again when it finishes") };
    let results = run_all(&chosen, &env, false);
    let disk = crate::disk::measure(&env.home).map(|r| (r.used_pct(), r.free_gb()));
    Ok(freed_text(&results, disk))
}

fn freed_text(results: &[(String, u64, Outcome)], disk: Option<(f64, f64)>) -> String {
    let done: Vec<&(String, u64, Outcome)> = results.iter().filter(|(_, _, o)| matches!(o, Outcome::Done { .. })).collect();
    let total: u64 = done.iter().map(|(_, b, _)| *b).sum();
    let mut out = vec![if done.is_empty() {
        "I couldn't free anything.".to_string()
    } else {
        format!("Done: I freed {} ({}).", fmt_bytes(total), done.iter().map(|(w, _, _)| w.as_str()).collect::<Vec<_>>().join(", "))
    }];
    for (what, _, o) in results {
        match o {
            Outcome::Kept(why) => out.push(format!("I kept {what}: {why}.")),
            Outcome::Failed(e) => out.push(format!("{what} failed: {e}.")),
            Outcome::Done { .. } => {}
        }
    }
    if let Some((pct, free)) = disk {
        out.push(format!("The disk is now {pct:.0}% full, with {free:.1} GB free."));
    }
    out.join(" ")
}

/// What tiers A and B hold together: what can go without looking inside.
fn removable(items: &[Item]) -> u64 {
    items.iter().filter(|i| matches!(i.tier, Tier::A | Tier::B)).map(|i| i.bytes).sum()
}

// ---------- jazari watch clean ----------

#[derive(Args)]
pub struct CleanArgs {
    /// Show the plan without running anything (what `jazari watch clean` does on its own).
    #[arg(long, conflicts_with_all = ["run", "tier_a", "quick", "judge", "auto_clean", "auto_clean_tier_b", "auto_from"])]
    plan: bool,
    /// Run these items (ids from the plan); tier C is never run.
    #[arg(long, num_args = 1..)]
    run: Vec<String>,
    /// Run every tier A item (data that is rebuilt automatically).
    #[arg(long)]
    tier_a: bool,
    /// Free the safe space now: every tier A and tier B item, never tier C or report-only items.
    #[arg(long, conflicts_with_all = ["run", "tier_a", "judge", "auto_clean", "auto_clean_tier_b", "auto_from"])]
    quick: bool,
    /// Turn automatic tier A cleanup at the warning level on or off.
    #[arg(long, value_parser = ["on", "off"])]
    auto_clean: Option<String>,
    /// Turn automatic tier B cleanup on or off: after tier A, while the disk is still at the
    /// warning level.
    #[arg(long, value_parser = ["on", "off"])]
    auto_clean_tier_b: Option<String>,
    /// The disk level at which automatic cleanup starts: warning (the default) or the earlier
    /// notice level.
    #[arg(long, value_parser = ["notice", "warning"])]
    auto_from: Option<String>,
    /// Ask Claude whether each data-holding item (tier C) can go; it only advises.
    #[arg(long)]
    judge: bool,
    /// Started by the disk guard: clean tier A if the disk is at the warning level.
    #[arg(long, hide = true)]
    auto: bool,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

pub fn run(a: CleanArgs) -> anyhow::Result<()> {
    if a.auto {
        return auto();
    }
    if let Some(on) = a.auto_clean {
        set_auto(on == "on")?;
        println!("{}", auto_label(on == "on", auto_from()));
        return Ok(());
    }
    if let Some(on) = a.auto_clean_tier_b {
        set_auto_b(on == "on")?;
        println!("{}", auto_b_label(on == "on"));
        return Ok(());
    }
    if let Some(from) = a.auto_from {
        let level = if from == "notice" { crate::disk::Level::Notice } else { crate::disk::Level::Warning };
        set_auto_from(level)?;
        println!("{}", auto_label(auto_enabled(), level));
        return Ok(());
    }
    let mut env = Env::real();
    if !a.tier_a && !a.quick && a.run.is_empty() && !a.judge {
        env.space_limit = Some(SPACE_LIMIT);
        env.space_cache = Some(space_cache_path());
    }
    let items = plan(&env);
    if a.quick {
        let chosen = quick_set(&items);
        if chosen.is_empty() {
            println!("Nothing in tier A or B to free.");
            return Ok(());
        }
        println!("Freeing {}", quick_line(&chosen));
        let Some(_lock) = CleanLock::take() else { anyhow::bail!("another cleanup is running; try again when it finishes") };
        let results = run_all(&chosen, &env, false);
        print_outcomes(&results);
        println!("{}", total_line(&results));
        return Ok(());
    }
    if a.tier_a || !a.run.is_empty() {
        let mut chosen: Vec<&Item> = items.iter().filter(|i| (a.tier_a && i.tier == Tier::A) || a.run.contains(&i.id)).collect();
        for id in &a.run {
            match items.iter().find(|i| &i.id == id) {
                None => eprintln!("{id}: not in the plan (run `jazari watch clean` to list items)"),
                Some(i) if i.tier == Tier::C => eprintln!("{id}: holds data; remove it from the dashboard (`D`)"),
                Some(i) if matches!(i.tier, Tier::Info | Tier::Unknown) => {
                    let how = guide(&i.id).map_or(i.note.clone(), |g| g.how);
                    eprintln!("{id}: jazari only reports this; {how}");
                }
                Some(_) => {}
            }
        }
        chosen.retain(|i| matches!(i.tier, Tier::A | Tier::B));
        let Some(_lock) = CleanLock::take() else { anyhow::bail!("another cleanup is running; try again when it finishes") };
        print_outcomes(&run_all(&chosen, &env, false));
        return Ok(());
    }

    if a.judge {
        let ask = crate::clean_judge::candidates(&items);
        if ask.is_empty() {
            println!("No data-holding items to ask about.");
        }
        for (id, v) in crate::clean_judge::judge(&ask).map_err(anyhow::Error::msg)? {
            println!("{:<8} {id}\n         {}", v.call, v.reason);
        }
        return Ok(());
    }
    let freed_30d = freed_last_30_days(env.now);
    let verdicts = crate::clean_judge::load();
    let disk = crate::disk::measure(&env.home);
    let summary = disk.as_ref().map(|r| summary_line(r.total.saturating_sub(r.available), &items));
    match a.format {
        Format::Json => {
            let found: u64 = items.iter().filter(|i| i.tier != Tier::Unknown).map(|i| i.bytes).sum();
            let used = disk.as_ref().map(|r| r.total.saturating_sub(r.available));
            let out = json!({
                "summary": summary,
                "used_bytes": used,
                "found_bytes": found,
                "not_explained_bytes": used.map(|u| u.saturating_sub(found)),
                "auto_clean": auto_enabled(),
                "auto_clean_tier_b": auto_b_enabled(),
                "auto_clean_from": auto_from().key(),
                "freed_last_30_days_bytes": freed_30d,
                "items": items.iter().map(|i| item_json(i, crate::clean_judge::lookup(&verdicts, i))).collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        _ => {
            if let Some(r) = &disk {
                println!("Disk {:.0}% full, {:.1} GB free", r.used_pct(), r.free_gb());
            }
            if let Some(line) = &summary {
                println!("{line}");
            }
            let heads = [
                (Tier::A, "A  safe to remove: it rebuilds itself and no data is lost (`jazari watch clean --tier-a`)"),
                (Tier::B, "B  safe to remove, but slow to get back: it is downloaded or built again (`jazari watch clean --run <id>`; `--quick` frees all of A and B)"),
                (Tier::C, "C  may hold your data: check each one, then remove it from the dashboard (`D`); `--judge` asks Claude"),
                (Tier::Info, "Report only: jazari never removes these; free them in the app that owns them (see how:)"),
                (Tier::Unknown, "Not explained: large folders that no group above covers; jazari only lists them"),
            ];
            for (tier, head) in heads {
                let list: Vec<&Item> = items.iter().filter(|i| i.tier == tier).collect();
                if list.is_empty() {
                    continue;
                }
                let total: u64 = list.iter().map(|i| i.bytes).sum();
                println!("\n{head}: {}", fmt_bytes(total));
                for i in list {
                    let guide = if i.tier == Tier::Info { guide(&i.id) } else { None };
                    let note = if i.note.is_empty() || guide.is_some() { String::new() } else { format!("  ({})", i.note) };
                    println!("  {:>9}  {}  [{}]{note}", fmt_bytes(i.bytes), i.what, i.id);
                    if let Some(g) = guide {
                        println!("             safe? {}\n             if deleted: {}\n             how: {}", g.safe, g.effect, g.how);
                    }
                    if let Some(v) = crate::clean_judge::lookup(&verdicts, i) {
                        println!("             Claude: {} · {}", v.call, v.reason);
                    }
                }
            }
            if items.is_empty() {
                println!("Nothing to clean.");
            }
            println!("\n{}", auto_label(auto_enabled(), auto_from()));
            if let Some(n) = freed_30d.filter(|n| *n > 0) {
                println!("Freed in the last 30 days: {}", fmt_bytes(n));
            }
        }
    }
    Ok(())
}

/// One plan item for `--format json`. Report-only items also carry `safe`, `effect` and `how`.
fn item_json(i: &Item, verdict: Option<crate::clean_judge::Verdict>) -> serde_json::Value {
    let mut v = json!({
        "id": i.id,
        "tier": i.tier.key(),
        "what": i.what,
        "bytes": i.bytes,
        "gb": (i.bytes as f64 / GB * 10.0).round() / 10.0,
        "note": i.note,
        "claude": verdict.map(|v| json!({ "call": v.call, "reason": v.reason })),
        "path": match &i.action {
            Action::RemoveDir { path, .. } => Some(path.display().to_string()),
            _ => i.id.strip_prefix("space:").filter(|p| *p != "other").map(str::to_string),
        },
    });
    if let Some(g) = guide(&i.id).filter(|_| i.tier == Tier::Info) {
        v["safe"] = json!(g.safe);
        v["effect"] = json!(g.effect);
        v["how"] = json!(g.how);
    }
    v
}

pub fn auto_b_label(on: bool) -> String {
    if on {
        "Auto-clean tier B: on. When tier A is not enough, jazari also removes tier B items, the largest first, until the disk is below the warning level (`jazari watch clean --auto-clean-tier-b off`).".into()
    } else {
        "Auto-clean tier B: off. Tier B items are removed only when you run them (`jazari watch clean --auto-clean-tier-b on`).".into()
    }
}

pub fn auto_label(on: bool, from: crate::disk::Level) -> String {
    if on {
        format!("Auto-clean: on. Tier A is cleaned on its own when the disk reaches the {} level (`jazari watch clean --auto-clean off`).", from.key())
    } else {
        "Auto-clean: off. Tier A is still cleaned at the critical level (`jazari watch clean --auto-clean on`).".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quick_item(id: &str, tier: Tier, gb: u64) -> Item {
        let action = Action::RemoveDir { path: "/nowhere/_cacache".into(), kind: DirKind::Cache { tools: &[] } };
        Item { id: id.into(), tier, what: id.into(), bytes: gb * 100_000_000, action, note: String::new() }
    }

    #[test]
    fn slash_clean_offers_only_tier_a_and_says_what_it_freed_in_plain_words() {
        let items = [quick_item("npm cache", Tier::A, 40), quick_item("cargo cache", Tier::A, 80), quick_item("docker images", Tier::B, 300), quick_item("notes", Tier::C, 500)];
        let (text, bytes) = offer_text(Some((91.4, 20.0)), &items);
        assert_eq!(bytes, 12_000_000_000, "only tier A is offered");
        assert_eq!(text, "The disk is 91% full, with 20.0 GB free. 12.0 GB can go now without losing anything, because it rebuilds itself: cargo cache 8.0 GB, npm cache 4.0 GB. 30.0 GB more is safe to remove but slow to get back. The disk cleanup view (D in the dashboard) lists it.");
        let (text, bytes) = offer_text(None, &items[2..]);
        assert_eq!(bytes, 0);
        assert!(text.starts_with("No cache that rebuilds itself"), "{text}");
        let results = vec![("npm cache".to_string(), 4_000_000_000, Outcome::Done { freed: 4_000_000_000 }), ("cargo cache".to_string(), 8, Outcome::Kept("in use".into()))];
        assert_eq!(freed_text(&results, Some((88.0, 24.0))), "Done: I freed 4.0 GB (npm cache). I kept cargo cache: in use. The disk is now 88% full, with 24.0 GB free.");
    }

    #[test]
    fn the_quick_cleanup_takes_tiers_a_and_b_and_nothing_else() {
        let mut report_b = quick_item("report-b", Tier::B, 9);
        report_b.action = Action::None;
        let items = vec![
            quick_item("b1", Tier::B, 50),
            quick_item("c", Tier::C, 80),
            quick_item("a1", Tier::A, 4),
            quick_item("info", Tier::Info, 30),
            quick_item("space", Tier::Unknown, 70),
            report_b,
            quick_item("b2", Tier::B, 63),
            quick_item("a2", Tier::A, 7),
        ];
        let set = quick_set(&items);
        assert_eq!(set.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a1", "a2", "b1", "b2"], "tier A first, then B; never C, report-only or the space map");
        assert_eq!(quick_line(&set), "12.4 GB: 2 in A (1.1 GB, rebuilds itself), 2 in B (11.3 GB, slow to get back)");
        assert_eq!(quick_line(&set[..1]), "400 MB: 1 in A (400 MB, rebuilds itself)");
        assert!(quick_set(&[quick_item("c", Tier::C, 1)]).is_empty());
    }

    #[test]
    fn the_total_line_counts_what_was_removed_kept_and_failed() {
        let results = vec![
            ("a".to_string(), 1_000_000_000, Outcome::Done { freed: 900 }),
            ("b".to_string(), 2_000_000_000, Outcome::Done { freed: 0 }),
            ("c".to_string(), 5, Outcome::Kept("in use".into())),
            ("d".to_string(), 5, Outcome::Failed("denied".into())),
        ];
        assert_eq!(total_line(&results), "Total: removed 2 items (3.0 GB) · kept 1 · failed 1");
    }

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        clean: CleanArgs,
    }

    #[test]
    fn quick_cannot_be_mixed_with_other_actions() {
        use clap::Parser;
        let a = Cli::try_parse_from(["clean", "--quick"]).unwrap().clean;
        assert!(a.quick && a.run.is_empty() && !a.tier_a);
        for other in [&["--plan"][..], &["--run", "x"], &["--tier-a"], &["--judge"], &["--auto-clean", "on"], &["--auto-clean-tier-b", "off"], &["--auto-from", "notice"]] {
            let args = ["clean", "--quick"].into_iter().chain(other.iter().copied());
            assert!(Cli::try_parse_from(args).is_err(), "--quick with {other:?}");
        }
        assert!(Cli::try_parse_from(["clean", "--quick", "--yes"]).is_err(), "it runs at once, with no question to skip");
        assert!(Cli::try_parse_from(["clean", "--auto-from", "soon"]).is_err());
    }

    #[test]
    fn automatic_cleanup_starts_at_the_level_set_for_it() {
        use crate::disk::Level;
        assert_eq!(auto_from_setting(None), Level::Warning, "warning unless set");
        assert_eq!(auto_from_setting(Some(&json!({"auto_clean_from": "notice"}))), Level::Notice);
        assert_eq!(auto_from_setting(Some(&json!({"auto_clean_from": "critical"}))), Level::Warning, "only notice moves it");
        assert!(!auto_due(Level::Notice, Level::Warning, true));
        assert!(auto_due(Level::Warning, Level::Warning, true));
        assert!(auto_due(Level::Notice, Level::Notice, true));
        assert!(!auto_due(Level::Ok, Level::Notice, true));
        assert!(!auto_due(Level::Warning, Level::Notice, false), "auto-clean off waits for critical");
        assert!(auto_due(Level::Critical, Level::Warning, false));
        assert!(auto_label(true, Level::Notice).contains("reaches the notice level"));
    }

    #[test]
    fn y_copies_the_command_else_the_path_else_the_line() {
        assert_eq!(how_to_copy("check `.nvmrc` and `engines`, then `nvm uninstall v18`"), "nvm uninstall v18");
        assert_eq!(how_to_copy("`tmutil thinlocalsnapshots / 1 4`, or `tmutil deletelocalsnapshots <date>`"), "tmutil thinlocalsnapshots / 1 4\ntmutil deletelocalsnapshots <date>");
        // A path with a space is quoted after `~/`, so that it pastes as one word and `~` expands.
        assert_eq!(how_to_copy("quit Claude desktop, then delete ~/Library/Application Support/Claude/vm_bundles"), r#"~/"Library/Application Support/Claude/vm_bundles""#);
        assert_eq!(how_to_copy(r#"delete ~/"Library/Application Support/x", then restart"#), r#"~/"Library/Application Support/x""#);
        assert_eq!(how_to_copy("delete ~/Library/Caches/Google, or not"), "~/Library/Caches/Google");
        assert_eq!(home_path(r#"Caches/a "b" $c"#), r#"~/"Caches/a \"b\" \$c""#);
        assert_eq!(how_to_copy("empty the Trash in Finder"), "empty the Trash in Finder");
    }

    #[test]
    fn automatic_tier_b_goes_from_the_largest_and_stops_when_there_is_room() {
        let item = |id: &str, tier, bytes| Item { id: id.into(), tier, what: id.into(), bytes, action: Action::None, note: String::new() };
        let items = vec![item("small-b", Tier::B, 1), item("a", Tier::A, 99), item("big-b", Tier::B, 50), item("mid-b", Tier::B, 10), item("c", Tier::C, 500)];
        let ran = std::cell::RefCell::new(Vec::new());
        // The disk needs room before the first two items only.
        let out = tier_b_while(&items, || ran.borrow().len() < 2, |i| {
            ran.borrow_mut().push(i.id.clone());
            Outcome::Done { freed: i.bytes }
        });
        assert_eq!(*ran.borrow(), ["big-b", "mid-b"], "tier B only, the largest first, and it stops when there is room");
        assert_eq!(out.len(), 2);
        assert!(tier_b_while(&items, || false, |_| unreachable!()).is_empty());
    }

    struct Tree(PathBuf);
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tree(name: &str) -> Tree {
        let dir = std::env::temp_dir().join(format!("jazari-clean-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Tree(dir.canonicalize().unwrap())
    }

    fn file(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; bytes]).unwrap();
    }

    /// An env whose home is `home`, with git saying every folder is ignored unless `tracked`.
    fn env(home: &Path, now: f64, tracked: &'static [&'static str]) -> Env {
        Env {
            home: home.to_path_buf(),
            temp: home.join("tmp"),
            now,
            live: Vec::new(),
            projects: Vec::new(),
            running: HashSet::new(),
            cwds: Vec::new(),
            scratch: None,
            live_ids: HashSet::new(),
            space_limit: None,
            space_cache: None,
            procs: Box::new(Vec::new),
            // Test folders are all new; a test that checks recent writes sets the real window.
            build_quiet: Duration::ZERO,
            run: Box::new(move |prog, args, _| match prog {
                "git" if !tracked.iter().any(|t| args.contains(t)) => Some(String::new()),
                _ => None,
            }),
        }
    }

    /// A process's folder comes with links resolved, but a project folder can be reached through a
    /// linked folder. The folder is in use under either name.
    #[test]
    #[cfg(unix)]
    fn a_folder_in_use_is_found_through_a_linked_folder() {
        let t = tree("linked");
        let real = t.0.join("ssd/web/target");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(t.0.join("ssd"), t.0.join("code")).unwrap();
        let through_link = t.0.join("code/web/target");
        let mut e = env(&t.0, 0.0, &[]);
        e.cwds = vec![real.join("debug")];
        assert!(in_use(&through_link, &e), "a process in the real folder keeps the linked name");
        e.cwds.clear();
        e.live = vec![real.clone()];
        assert!(live_under(&through_link, &e) && is_live(&t.0.join("code/web"), &e), "and so does a session");
        e.live = vec![t.0.join("code/other")];
        assert!(!in_use(&through_link, &e) && !is_live(&t.0.join("code/web"), &e), "another folder is not in use");
    }

    #[test]
    fn the_daily_note_counts_only_what_can_go_without_looking_inside() {
        let item = |tier, bytes| Item { id: String::new(), tier, what: String::new(), bytes, action: Action::None, note: String::new() };
        assert_eq!(removable(&[item(Tier::A, 3), item(Tier::B, 4), item(Tier::C, 100)]), 7);
    }

    #[test]
    #[cfg(unix)]
    fn old_claude_versions_go_but_the_current_and_one_more_stay() {
        let t = tree("versions");
        let home = &t.0;
        let dir = claude_versions_dir(home);
        for v in ["2.1.9", "2.1.10", "2.1.12", "2.1.11"] {
            file(&dir.join(v), 60_000_000);
        }
        file(&dir.join("notes.txt"), 60_000_000);
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(dir.join("2.1.11"), home.join(".local/bin/claude")).unwrap();
        let e = env(home, 0.0, &[]);
        let mut ids: Vec<String> = claude_version_items(&e).into_iter().map(|i| i.id).collect();
        ids.sort();
        // 2.1.11 runs, 2.1.12 is the newest other: both stay.
        assert_eq!(ids, ["claude-version:2.1.10", "claude-version:2.1.9"]);
        assert!(check_claude_version(&dir.join("2.1.11"), home).is_err());
        assert!(check_claude_version(&dir.join("notes.txt"), home).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn scratch_folders_of_finished_sessions_only() {
        let t = tree("scratch");
        let root = t.0.join("claude-501");
        let old = root.join("-Users-me-web/0123abcd-0000-4000-8000-0123456789ab");
        let fresh = root.join("-Users-me-web/fedcba98-0000-4000-8000-0123456789ab");
        let odd = root.join("-Users-me-web/keep-me");
        for d in [&old, &fresh, &odd] {
            file(&d.join("x"), 60_000_000);
        }
        let week_ago = std::time::SystemTime::now() - Duration::from_secs(8 * 86_400);
        for d in [&old, &odd] {
            std::fs::File::open(d).unwrap().set_modified(week_ago).unwrap();
        }
        let mut e = env(&t.0.join("home"), 0.0, &[]);
        e.scratch = Some(root.clone());
        let items = scratch_items(&e);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(check_remove(&old, &DirKind::Scratch, &e), Ok(()));
        assert!(check_remove(&fresh, &DirKind::Scratch, &e).is_err(), "changed this week");
        e.cwds = vec![old.join("x")];
        assert!(check_remove(&old, &DirKind::Scratch, &e).is_err(), "a process works in it");
        // A session running for over a week still owns its folder, whatever the folder's own time.
        e.cwds.clear();
        e.live_ids.insert("0123abcd-0000-4000-8000-0123456789ab".into());
        assert!(scratch_items(&e).is_empty());
        assert!(check_remove(&old, &DirKind::Scratch, &e).unwrap_err().contains("still running"));
        assert!(!is_session_id("keep-me") && is_session_id("0123abcd-0000-4000-8000-0123456789ab"));
    }

    #[test]
    fn python_virtualenvs_are_recognised_by_their_config() {
        let t = tree("venv");
        file(&t.0.join("app/.venv/pyvenv.cfg"), 10);
        file(&t.0.join("app/venv/readme"), 10);
        assert_eq!(project_dir_kind(&t.0.join("app/.venv")), Some(("Python virtual environment", Tier::B)));
        assert_eq!(project_dir_kind(&t.0.join("app/venv")), None, "a folder that only happens to be called venv");
    }

    #[test]
    fn sizes_parse_like_docker_prints_them() {
        assert_eq!(parse_size("27.7GB (84%)"), 27_700_000_000);
        assert_eq!(parse_size("512MB"), 512_000_000);
        assert_eq!(parse_size("1.5kB"), 1500);
        assert_eq!(parse_size("0B"), 0);
        assert_eq!(parse_size("lots"), 0);
    }

    #[test]
    #[cfg(unix)]
    fn plans_caches_idle_build_output_and_docker_by_tier() {
        let t = tree("plan");
        let home = &t.0;
        file(&home.join(".npm/_cacache/blob"), 70_000_000);
        file(&home.join(".npm/_npx/tiny"), 10);
        // An idle project with build output, deps and a tracked `.turbo` that must stay.
        let web = home.join("Projects/web");
        file(&web.join("package.json"), 2);
        file(&web.join(".next/cache/a"), 60_000_000);
        file(&web.join("node_modules/x/index.js"), 60_000_000);
        file(&web.join(".turbo/log"), 60_000_000);
        // A Rust project with a live session but no build: its build output is tier B.
        let api = home.join("Projects/api");
        file(&api.join("target/CACHEDIR.TAG"), 10);
        file(&api.join("target/debug/big"), 60_000_000);
        // A folder that only happens to be called target.
        file(&home.join("Projects/notes/target/plan.md"), 60_000_000);

        let now = 100.0 * 86_400.0;
        let mut e = env(home, now, &[".turbo"]);
        e.projects = vec![
            (web.clone(), now - 20.0 * 86_400.0),
            (web.join("apps"), now - 30.0 * 86_400.0),
            (api.clone(), now - 30.0 * 86_400.0),
            (home.join("Projects/notes"), now - 30.0 * 86_400.0),
        ];
        e.live = vec![api.join("src")];
        e.run = Box::new(|prog, args, _| match (prog, args.first()) {
            ("git", _) if !args.contains(&".turbo") => Some(String::new()),
            ("docker", Some(&"system")) if !args.contains(&"-v") => Some(
                [
                    r#"{"Type":"Build Cache","Reclaimable":"27.7GB"}"#,
                    r#"{"Type":"Images","Reclaimable":"30.2GB (70%)"}"#,
                    r#"{"Type":"Local Volumes","Reclaimable":"24.5GB (80%)"}"#,
                    r#"{"Type":"Containers","Reclaimable":"0B (0%)"}"#,
                ]
                .join("\n"),
            ),
            ("docker", Some(&"system")) if args.contains(&"-v") => Some(
                r#"{"Volumes":[
                    {"Name":"web_pgdata","Links":"0","Size":"2.1GB","Labels":"com.docker.compose.project=web,com.docker.compose.volume=pgdata"},
                    {"Name":"in_use","Links":"1","Size":"9GB","Labels":""},
                    {"Name":"--evil","Links":"0","Size":"9GB","Labels":""}
                ]}"#
                .into(),
            ),
            _ => None,
        });
        let items = plan(&e);
        let got: Vec<(Tier, String)> = items.iter().map(|i| (i.tier, i.id.replace(&home.display().to_string(), "~"))).collect();
        assert_eq!(got, [
            (Tier::A, "docker-build-cache".to_string()),
            (Tier::A, "npm-cache".into()),
            (Tier::A, "~/Projects/web/.next".into()),
            (Tier::B, "docker-unused-images".into()),
            (Tier::B, "~/Projects/api/target".into()),
            (Tier::B, "~/Projects/web/node_modules".into()),
            (Tier::C, "docker-volume:web_pgdata".into()),
        ]);
        assert_eq!(items[0].action, Action::Docker(&["builder", "prune", "-a", "-f"]));
        assert_eq!(items[6].what, "Docker volume pgdata of web");
        assert_eq!(items[6].action, Action::DockerVolumeRm("web_pgdata".into()), "one named volume, never a flag");
    }

    #[test]
    fn build_output_stays_only_while_a_build_uses_it() {
        let t = tree("recent");
        let web = t.0.join("web");
        file(&web.join("package.json"), 2);
        file(&web.join(".next/a"), 60_000_000);
        file(&web.join("node_modules/x/index.js"), 60_000_000);
        let api = t.0.join("api");
        file(&api.join("Cargo.toml"), 2);
        file(&api.join("target/CACHEDIR.TAG"), 10);
        file(&api.join("target/debug/deps/big"), 70_000_000);
        file(&api.join("target/debug/incremental/api-1/s-1/a"), 60_000_000);
        let now = 1000.0 * 86_400.0;
        let mut e = env(&t.0, now, &[]);
        e.projects = vec![(web.clone(), now - 3600.0), (api.clone(), now - 30.0 * 86_400.0)];
        // A session in both projects keeps node_modules, but not build output: no build runs.
        e.live = vec![web.clone(), api.join("src")];
        let tiers = |items: &[Item]| -> Vec<(Tier, String, String)> {
            // Ids hold platform paths; compare them with `/` so one expected list serves every platform.
            let mut v: Vec<_> = items.iter().map(|i| (i.tier, i.id.replace(&t.0.display().to_string(), "~").replace('\\', "/"), i.note.clone())).collect();
            v.sort();
            v
        };
        assert_eq!(tiers(&plan(&e)), [
            (Tier::A, "~/api/target/debug/incremental".to_string(), "no build uses it; the next build takes longer".to_string()),
            (Tier::B, "~/api/target".into(), "no build uses it; cargo clean frees it".into()),
            (Tier::B, "~/web/.next".into(), "no build uses it".into()),
            (Tier::Info, "kept:~/web/node_modules".into(), "kept while a session runs in this project".into()),
        ]);
        let items = plan(&e);
        let target = items.iter().find(|i| i.id.replace('\\', "/").ends_with("api/target")).unwrap();
        assert!(target.bytes < 75_000_000, "the incremental cache isn't counted twice: {}", target.bytes);
        assert_eq!(target.action, Action::RemoveDir { path: api.join("target"), kind: DirKind::Project { root: api.clone() } });

        // A build tool working in the project keeps its build output, and only that kind's tools count.
        e.procs = Box::new({
            let (api, web) = (api.clone(), web.clone());
            // An MCP server runs as plain node; it is no build.
            move || vec![proc("cargo", api.join("crates/x"), &[]), proc("claude", web.clone(), &[]), proc("node", web.clone(), &["node", "/w/node_modules/.bin/playwright", "mcp"])]
        });
        assert_eq!(tiers(&plan(&e)), [
            (Tier::B, "~/web/.next".to_string(), "no build uses it".to_string()),
            (Tier::Info, "kept:~/api/target".into(), "kept: cargo runs in this project".into()),
            (Tier::Info, "kept:~/web/node_modules".into(), "kept while a session runs in this project".into()),
        ]);
        // Without a session, a project idle for a day has its build output in tier A, and a build
        // still keeps it.
        e.live.clear();
        let items = plan(&e);
        assert!(items.iter().any(|i| i.id == "kept:".to_string() + &api.join("target").display().to_string()), "{items:?}");
        e.procs = Box::new(Vec::new);
        let items = plan(&e);
        let target = items.iter().find(|i| i.id.replace('\\', "/").ends_with("api/target")).unwrap();
        assert_eq!((target.tier, target.note.as_str()), (Tier::A, "no session for 30 days"));
        assert!(!items.iter().any(|i| i.id.ends_with("incremental")), "the whole folder goes at once");

        // Something wrote to the folder a moment ago: a build may be running.
        e.build_quiet = BUILD_QUIET;
        e.live = vec![web.clone()];
        let notes: Vec<String> = plan(&e).iter().filter(|i| i.tier == Tier::Info).map(|i| i.note.clone()).collect();
        assert_eq!(notes, ["kept: a build wrote to it in the last minute", "kept: a build wrote to it in the last minute", "kept while a session runs in this project"]);
    }

    #[test]
    #[cfg(unix)]
    fn writes_older_than_the_window_dont_keep_build_output() {
        let t = tree("quiet");
        let target = t.0.join("api/target");
        file(&target.join("CACHEDIR.TAG"), 10);
        file(&target.join("debug/deps/a"), 10);
        file(&target.join("debug/incremental/api-1/s-1/a"), 10);
        let mut e = env(&t.0, 0.0, &[]);
        e.build_quiet = BUILD_QUIET;
        let at = |secs: u64| std::time::SystemTime::now() - Duration::from_secs(secs);
        for d in ["", "debug", "debug/deps", "debug/incremental", "debug/incremental/api-1", "debug/incremental/api-1/s-1"] {
            std::fs::File::open(target.join(d)).unwrap().set_modified(at(3600)).unwrap();
        }
        assert_eq!(build_use(&target, &t.0.join("api"), &[], &e), None);
        // Cargo starts a new incremental session three levels down.
        std::fs::File::open(target.join("debug/incremental/api-1")).unwrap().set_modified(at(240)).unwrap();
        assert_eq!(build_use(&target, &t.0.join("api"), &[], &e).as_deref(), Some("a build wrote to it 4 minutes ago"));
    }

    #[test]
    fn a_build_that_starts_after_the_plan_stops_the_removal() {
        let t = tree("late-build");
        let root = t.0.join("Projects/app");
        file(&root.join("Cargo.toml"), 2);
        std::fs::create_dir_all(root.join(".claude/team-target")).unwrap();
        std::fs::write(root.join(".claude/team-target/CACHEDIR.TAG"), TAG).unwrap();
        file(&root.join(".claude/team-target/.rustc_info.json"), 2);
        file(&root.join(".claude/team-target/debug/deps/big"), 70_000_000);
        file(&root.join(".claude/team-target/aarch64-apple-darwin/debug/incremental/app-1/a"), 60_000_000);
        let now = 1000.0 * 86_400.0;
        let mut e = env(&t.0, now, &[]);
        e.projects = vec![(root.clone(), now)];
        e.live = vec![root.clone()];
        let procs = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Proc>::new()));
        e.procs = Box::new({
            let p = procs.clone();
            move || p.borrow().clone()
        });
        let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        e.run = Box::new({
            let c = calls.clone();
            move |prog, args, _| {
                c.borrow_mut().push(format!("{prog} {}", args.join(" ")));
                // cargo clean removes the folder it is given.
                (prog == "cargo").then(|| std::fs::remove_dir_all(args.last().unwrap()).ok()).flatten().map(|_| String::new())
            }
        });
        let items = plan(&e);
        let team = root.join(".claude/team-target");
        let inc = team.join("aarch64-apple-darwin/debug/incremental");
        let got: Vec<(Tier, &str)> = items.iter().map(|i| (i.tier, i.id.as_str())).collect();
        assert_eq!(got, [(Tier::A, inc.to_str().unwrap()), (Tier::B, team.to_str().unwrap())], "a shared target folder outside target/ is found");
        let measure = || None;
        calls.borrow_mut().clear();

        // A build starts in a worktree between the plan and the removal: nothing is removed.
        procs.borrow_mut().push(proc("rustc", root.join(".claude/worktrees/x"), &[]));
        for item in &items {
            assert_eq!(run_item(item, &e, &measure), Outcome::Kept("rustc runs in this project".into()));
        }
        assert!(inc.exists() && team.exists() && calls.borrow().is_empty());

        // Once it ends, the incremental cache goes on its own, and cargo cleans the whole folder.
        procs.borrow_mut().clear();
        assert_eq!(run_item(&items[0], &e, &measure), Outcome::Done { freed: 0 });
        assert!(!inc.exists() && team.join("debug/deps/big").exists() && calls.borrow().is_empty(), "only the incremental folder");
        assert_eq!(run_item(&items[1], &e, &measure), Outcome::Done { freed: 0 });
        let manifest = root.join("Cargo.toml");
        assert_eq!(*calls.borrow(), [format!("cargo clean --manifest-path {} --target-dir {}", manifest.display(), team.display())]);
        assert!(!team.exists());

        // Without cargo the folder is deleted all the same, and an incremental path that isn't
        // one is refused.
        file(&root.join("target/CACHEDIR.TAG"), 10);
        file(&root.join("target/debug/a"), 10);
        e.run = Box::new(|_, _, _| None);
        let item = Item { id: "t".into(), tier: Tier::B, what: "t".into(), bytes: 1, action: Action::RemoveDir { path: root.join("target"), kind: DirKind::Project { root: root.clone() } }, note: String::new() };
        assert_eq!(run_item(&item, &e, &measure), Outcome::Done { freed: 0 });
        assert!(!root.join("target").exists());
        file(&root.join("src/incremental/x"), 10);
        assert!(check_remove(&root.join("src/incremental"), &DirKind::Project { root: root.clone() }, &e).unwrap_err().contains("never removes"));
    }

    #[test]
    fn removal_is_rechecked_right_before_it_runs() {
        let t = tree("check");
        let home = &t.0;
        let mut e = env(home, 0.0, &[]);
        let cache = home.join(".npm/_cacache");
        file(&cache.join("blob"), 10);
        let npm = DirKind::Cache { tools: &["npm"] };
        e.running.insert("npm".into());
        assert_eq!(check_remove(&cache, &npm, &e), Err("npm is running".into()));
        e.running.clear();
        assert_eq!(check_remove(&cache, &npm, &e), Ok(()));

        // Only the fixed folder names, never protected folders, never outside home and temp.
        let secrets = home.join(".ssh/cache");
        file(&secrets.join("k"), 1);
        assert!(check_remove(&secrets, &npm, &e).is_err());
        let docs = home.join("Documents");
        file(&docs.join("cv.pdf"), 1);
        assert!(check_remove(&docs, &npm, &e).unwrap_err().contains("never removes"));
        assert!(check_remove(&home.join("gone/_cacache"), &npm, &e).is_err());
        let outside = std::env::temp_dir().join(format!("jazari-outside-{}/_cacache", std::process::id()));
        file(&outside.join("x"), 1);
        assert!(check_remove(&outside, &npm, &e).is_err());
        let project = DirKind::Project { root: outside.parent().unwrap().to_path_buf() };
        assert!(check_remove(&outside, &project, &e).unwrap_err().contains("outside"));
        std::fs::remove_dir_all(outside.parent().unwrap()).ok();

        // A link that points a removable name somewhere else is refused.
        #[cfg(unix)]
        {
            let real = home.join("Precious");
            file(&real.join("thesis.tex"), 1);
            let link = home.join("Library/Caches");
            std::fs::create_dir_all(&link).unwrap();
            std::os::unix::fs::symlink(&real, link.join("pip")).unwrap();
            assert!(check_remove(&link.join("pip"), &npm, &e).is_err());
            assert!(real.join("thesis.tex").exists());
        }

        // A project folder: build output is refused while a build runs there; a session alone
        // keeps only dependencies.
        let web = home.join("web");
        file(&web.join("package.json"), 2);
        file(&web.join(".next/a"), 1);
        file(&web.join("node_modules/a"), 1);
        let kind = DirKind::Project { root: web.clone() };
        assert_eq!(check_remove(&web.join(".next"), &kind, &e), Ok(()));
        e.live = vec![web.clone()];
        assert_eq!(check_remove(&web.join(".next"), &kind, &e), Ok(()));
        assert!(check_remove(&web.join("node_modules"), &kind, &e).unwrap_err().contains("session"));
        e.procs = Box::new({
            let web = web.clone();
            move || vec![proc("node", web.clone(), &["node", "--inspect"])]
        });
        assert_eq!(check_remove(&web.join(".next"), &kind, &e), Ok(()), "node alone may be a language or MCP server");
        e.procs = Box::new({
            let web = web.clone();
            move || vec![proc("node", web.join("src"), &["node", "/w/node_modules/.bin/next", "build"])]
        });
        assert_eq!(check_remove(&web.join(".next"), &kind, &e), Err("next runs in this project".into()));
        e.procs = Box::new(Vec::new);
        // Without a home folder nothing is planned or removed.
        let mut lost = env(Path::new(""), 0.0, &[]);
        lost.temp = PathBuf::new();
        assert!(check_remove(&cache, &npm, &lost).is_err());
        assert!(plan(&lost).is_empty());
        // A session in the home folder itself doesn't make every project live.
        e.live = vec![home.clone()];
        assert_eq!(check_remove(&web.join(".next"), &kind, &e), Ok(()));
    }

    #[test]
    fn running_an_item_deletes_only_after_the_checks() {
        let t = tree("run");
        let home = &t.0;
        let mut e = env(home, 0.0, &[]);
        let cache = home.join(".npm/_cacache");
        file(&cache.join("blob"), 10);
        let item = Item {
            id: "npm-cache".into(),
            tier: Tier::A,
            what: "npm cache".into(),
            bytes: 10,
            action: Action::RemoveDir { path: cache.clone(), kind: DirKind::Cache { tools: &["npm"] } },
            note: String::new(),
        };
        let counter = std::cell::Cell::new(100u64);
        let measure = || {
            counter.set(counter.get() + 50);
            Some(counter.get())
        };
        e.running.insert("npm".into());
        assert_eq!(run_item(&item, &e, &measure), Outcome::Kept("npm is running".into()));
        assert!(cache.exists());
        e.running.clear();
        assert_eq!(run_item(&item, &e, &measure), Outcome::Done { freed: 50 });
        assert!(!cache.exists() && home.join(".npm").exists());
        let report = Item { action: Action::None, ..item };
        assert!(matches!(run_item(&report, &e, &measure), Outcome::Kept(_)));
    }

    #[test]
    fn backups_are_found_next_to_their_original_and_the_newest_is_marked() {
        assert_eq!(backup_base("src.bak-1119"), Some("src"));
        assert_eq!(backup_base("App-Backup"), Some("App"));
        assert_eq!(backup_base("site_old"), Some("site"));
        assert_eq!(backup_base("bakery"), None);
        assert_eq!(backup_base(".bak"), None);

        let t = tree("backup");
        let web = t.0.join("Projects/web");
        file(&web.join("src/main.ts"), 10);
        file(&web.join("src.bak-1119/main.ts"), 60_000_000);
        file(&web.join("src.bak-1120/main.ts"), 60_000_000);
        file(&web.join("lib.bak/x"), 60_000_000); // no `lib` next to it: maybe the only copy
        let e = env(&t.0, 0.0, &[]);
        let items = backup_items(&[(web.clone(), 0.0)], &e);
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(items.iter().all(|i| i.tier == Tier::C && i.what == "backup of src"));
        assert_eq!(items.iter().filter(|i| i.note.contains("newest")).count(), 1);

        let path = web.join("src.bak-1119");
        let kind = DirKind::Backup { original: web.join("src") };
        assert_eq!(check_remove(&path, &kind, &e), Ok(()));
        let wrong = DirKind::Backup { original: web.join("other") };
        assert!(check_remove(&path, &wrong, &e).is_err(), "the original must be the folder it is named after");
        std::fs::remove_dir_all(web.join("src")).unwrap();
        assert!(check_remove(&path, &kind, &e).unwrap_err().contains("only copy"));
    }

    #[test]
    #[cfg(unix)]
    fn only_merged_clean_worktrees_can_be_removed() {
        let t = tree("worktrees");
        let repo = t.0.join("Projects/app");
        for w in ["done", "dirty", "ahead", "live", "fresh"] {
            file(&repo.join(format!(".claude/worktrees/{w}/f")), 60_000_000);
            if w != "fresh" {
                let old = std::time::SystemTime::now() - Duration::from_secs(7200);
                std::fs::File::open(repo.join(format!(".claude/worktrees/{w}"))).unwrap().set_modified(old).unwrap();
            }
        }
        let mut e = env(&t.0, 0.0, &[]);
        // A subagent's process works in one; it is no session of its own.
        e.cwds = vec![repo.join(".claude/worktrees/live/src")];
        e.run = Box::new(|prog, args, _| {
            if prog != "git" {
                return None;
            }
            let dir = args[1];
            let wt = dir.rsplit('/').next().unwrap_or("");
            match &args[2..] {
                ["symbolic-ref", ..] => Some("origin/main\n".into()),
                ["status", ..] => Some(if wt == "dirty" { " M f\n".into() } else { String::new() }),
                ["rev-parse", "--abbrev-ref", ..] => Some(format!("{wt}-branch\n")),
                ["rev-parse", "HEAD"] => Some(format!("sha-{wt}\n")),
                ["merge-base", "--is-ancestor", sha, _] => (*sha != "sha-ahead").then(String::new),
                _ => None,
            }
        });
        let mut items = worktree_items(&[(repo.clone(), 0.0)], &[], &e);
        // The busy ones are only reported, so the summary counts them.
        let kept: Vec<Item> = items.iter().filter(|i| i.id.starts_with("kept:")).cloned().collect();
        assert_eq!(kept.len(), 2, "fresh and live");
        assert!(kept.iter().all(|i| i.tier == Tier::Info && i.action == Action::None));
        items.retain(|i| !i.id.starts_with("kept:"));
        items.sort_by(|a, b| a.id.cmp(&b.id));
        let got: Vec<(String, Tier, bool)> =
            items.iter().map(|i| (i.id.rsplit('/').next().unwrap().to_string(), i.tier, i.action != Action::None)).collect();
        assert_eq!(got, [("ahead".to_string(), Tier::C, false), ("dirty".into(), Tier::C, false), ("done".into(), Tier::B, true)]);
        assert!(items[0].note.contains("not in origin/main"));
        assert!(items[2].note.starts_with("branch done-branch is merged"), "{}", items[2].note);
        // A session in the repo may have subagents in any of its worktrees: none is offered.
        e.live = vec![repo.clone()];
        assert!(worktree_items(&[(repo.clone(), 0.0)], &[], &e).is_empty());
        let item = Item { id: "w".into(), tier: Tier::B, what: "w".into(), bytes: 1, action: Action::GitWorktreeRemove { repo: repo.clone(), path: repo.join(".claude/worktrees/done") }, note: String::new() };
        assert!(matches!(run_item(&item, &e, &|| None), Outcome::Kept(_)), "rechecked before removing");
    }

    #[test]
    fn containers_are_offered_one_by_one_by_when_they_stopped() {
        let t = tree("containers");
        let mut e = env(&t.0, 30.0 * 86_400.0, &[]);
        e.run = Box::new(|prog, args, _| match (prog, args.first()) {
            ("docker", Some(&"ps")) => Some(
                [
                    r#"{"ID":"aaaaaaaaaaaa","Names":"pg","Image":"postgres:16","Size":"900MB (virtual 1.3GB)"}"#,
                    r#"{"ID":"bbbbbbbbbbbb","Names":"fresh","Image":"redis","Size":"200MB (virtual 300MB)"}"#,
                    r#"{"ID":"--rm-all","Names":"x","Image":"x","Size":"9GB"}"#,
                ]
                .join("\n"),
            ),
            // Created long ago both, but `fresh` stopped only yesterday.
            ("docker", Some(&"inspect")) => Some("aaaaaaaaaaaa11 1970-01-02T00:00:00.5Z\nbbbbbbbbbbbb22 1970-01-30T00:00:00Z\n".into()),
            _ => None,
        });
        let items = stopped_containers(&e);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!((items[0].tier, items[0].what.as_str()), (Tier::C, "stopped Docker container pg (postgres:16)"));
        assert_eq!(items[0].action, Action::DockerContainerRm("aaaaaaaaaaaa".into()));
        assert!(!valid_container_id("--rm-all") && !valid_container_id("abc"));
    }

    #[test]
    fn volume_names_are_checked_before_docker_sees_them() {
        assert!(valid_volume_name("web_pgdata-1.2"));
        assert!(!valid_volume_name("-f"));
        assert!(!valid_volume_name("a b"));
        assert!(!valid_volume_name("x;rm"));
        let t = tree("volume");
        let e = env(&t.0, 0.0, &[]);
        let item = Item { id: "v".into(), tier: Tier::C, what: "v".into(), bytes: 1, action: Action::DockerVolumeRm("--all".into()), note: String::new() };
        assert!(matches!(run_item(&item, &e, &|| None), Outcome::Kept(_)));
    }

    #[test]
    fn dir_size_counts_hard_links_once_and_skips_symlinks() {
        let t = tree("size");
        file(&t.0.join("d/a"), 100_000);
        #[cfg(unix)]
        {
            std::fs::hard_link(t.0.join("d/a"), t.0.join("d/b")).unwrap();
            std::os::unix::fs::symlink(std::env::temp_dir(), t.0.join("d/link")).unwrap();
        }
        let n = dir_size(&t.0.join("d"));
        assert!((100_000..200_000).contains(&n), "{n}");
    }

    /// Every guide that names a folder with a space shows and copies it quoted, so that it works when
    /// it is typed or pasted into a shell.
    #[test]
    fn every_guide_quotes_a_path_with_a_space() {
        let home = Path::new("/h");
        let ids = [
            "claude-vm-bundles", "claude-transcripts", "ios-simulators", "trash", "time-machine-snapshots", "app-cache:Google",
            "app-cache:ms-playwright", "app-cache:com.microsoft.VSCode.ShipIt", "app-cache:Adobe Media Cache", "app-cache:My App.ShipIt",
            "xcode-archives", "ollama-models", "lmstudio-models", "docker-disk-image", "hf-shared-blobs",
        ];
        let mut spaced = 0;
        for id in ids {
            let item = Item { id: id.into(), tier: Tier::Info, what: String::new(), bytes: 1, action: Action::None, note: String::new() };
            let (Some(g), Some(path)) = (guide(id), item_path(&item, home)) else { continue };
            // The guides write macOS folders with `/`; a joined path on Windows mixes in `\`.
            let rest = &path.strip_prefix(home).unwrap().to_str().unwrap().replace('\\', "/");
            if !rest.contains(' ') {
                continue;
            }
            spaced += 1;
            let quoted = home_path(rest);
            assert!(quoted.starts_with("~/\"") && quoted.ends_with('"'), "{quoted}");
            assert!(g.how.contains(&quoted) && !g.how.contains(&format!("~/{rest}")), "{id}: {}", g.how);
            let copied = how_to_copy(&g.how);
            assert!(copied.contains(&quoted), "{id} copies {copied:?}");
            // In a backticked command too: no part of the copy names the path without quotes.
            assert!(!copied.contains(&format!("~/{rest}")), "{id} copies {copied:?}");
        }
        assert_eq!(spaced, 3, "the VM image and the two app caches with a space");
        assert_eq!(how_to_copy(&guide("claude-vm-bundles").unwrap().how), r#"~/"Library/Application Support/Claude/vm_bundles""#);
    }

    #[test]
    fn every_report_only_kind_has_a_short_guide() {
        let ids = [
            "claude-vm-bundles", "claude-transcripts", "ios-simulators", "trash", "time-machine-snapshots",
            "nvm:v18.20.4", "rustup:nightly-aarch64-apple-darwin", "app-cache:Google", "app-cache:ms-playwright",
            "app-cache:com.microsoft.VSCode.ShipIt", "xcode-archives", "ollama-models", "lmstudio-models", "docker-disk-image",
            "hf-shared-blobs",
        ];
        for id in ids {
            let g = guide(id).unwrap_or_else(|| panic!("{id} has no guide"));
            for part in [&g.safe, &g.effect, &g.how] {
                assert!(!part.is_empty() && part.len() <= 130, "{id}: {part:?} is not one short line");
            }
            assert!(g.safe.starts_with("yes") || g.safe.starts_with("no"), "{id}: {}", g.safe);
        }
        assert!(guide("nvm:v18.20.4").unwrap().how.contains("nvm uninstall v18.20.4"));
        assert!(guide("nvm:v18.20.4").unwrap().how.contains(".nvmrc"));
        assert!(guide("claude-transcripts").unwrap().how.contains("cleanupPeriodDays"));
        assert!(guide("claude-transcripts").unwrap().how.contains("-mtime +30"));
        assert!(guide("app-cache:ms-playwright").unwrap().how.contains("npx playwright uninstall --all"));
        assert!(guide("app-cache:Google").unwrap().safe.contains("quit"));
        assert_eq!(guide("npm-cache"), None);
    }

    fn proc(name: &str, cwd: PathBuf, args: &[&str]) -> Proc {
        Proc { name: name.into(), cwd, args: args.iter().map(|a| a.to_string()).collect() }
    }

    #[test]
    fn a_build_counts_in_its_project_and_above_it_but_not_from_the_main_checkout_into_a_worktree() {
        let t = tree("build-use");
        let repo = t.0.join("Projects/mono");
        let app = repo.join("apps/web");
        let wt = repo.join(".claude/worktrees/x");
        for p in [&app, &wt] {
            file(&p.join("package.json"), 2);
            file(&p.join(".next/a"), 1);
        }
        let e = env(&t.0, 0.0, &[]);
        let turbo = |cwd: &Path| [proc("node", cwd.to_path_buf(), &["node", "/m/node_modules/turbo/bin/turbo.js", "build"])];
        assert_eq!(build_use(&app.join(".next"), &app, &turbo(&repo), &e).as_deref(), Some("turbo runs in this project"), "a monorepo build");
        assert_eq!(build_use(&wt.join(".next"), &wt, &turbo(&repo), &e), None, "the main checkout builds into its own folders");
        assert_eq!(build_use(&wt.join(".next"), &wt, &turbo(&wt.join("src")), &e).as_deref(), Some("turbo runs in this project"));
        assert_eq!(build_use(&app.join(".next"), &app, &turbo(&t.0), &e), None, "the home folder holds every project");
        // A Rust tool doesn't use a Next.js folder; a pytest run is found by its module.
        assert_eq!(build_use(&app.join(".next"), &app, &[proc("cargo", app.clone(), &[])], &e), None);
        let py = proc("python3", app.clone(), &["python3", "-m", "pytest"]);
        assert_eq!(build_tool(&py, BUILD_TOOLS), Some("pytest"));
        assert_eq!(build_tool(&proc("python3", app.clone(), &["python3", "server.py"]), BUILD_TOOLS), None);
    }

    #[test]
    fn a_dev_server_keeps_build_output_like_a_build() {
        let t = tree("dev-server");
        let web = t.0.join("web");
        file(&web.join("package.json"), 2);
        file(&web.join(".next/a"), 1);
        let e = env(&t.0, 0.0, &[]);
        let next = web.join(".next");
        let keeps = |name: &str, args: &[&str]| build_use(&next, &web, &[proc(name, web.join("src"), args)], &e);
        let bin = web.join("node_modules/next/dist/bin/next");
        let bin = bin.to_str().unwrap();
        assert_eq!(keeps("node", &["node", bin, "dev"]).as_deref(), Some("next runs in this project"));
        assert_eq!(keeps("node", &["node", "/w/node_modules/vite/bin/vite.js"]).as_deref(), Some("vite runs in this project"));
        assert_eq!(keeps("node", &["node", "/w/node_modules/.bin/nuxi", "dev"]).as_deref(), Some("nuxi runs in this project"));
        assert_eq!(keeps("node", &["node", "/w/node_modules/.bin/webpack", "serve"]).as_deref(), Some("webpack runs in this project"));
        assert_eq!(keeps("node", &["node", "/w/node_modules/typescript/bin/tsc", "--watch"]).as_deref(), Some("tsc runs in this project"));
        assert_eq!(keeps("node", &["next-server (v15.1.0)"]).as_deref(), Some("next-server runs in this project"), "the server renames itself");
        assert_eq!(keeps("node", &["node", "/opt/homebrew/bin/npx", "next", "dev"]).as_deref(), Some("next runs in this project"));
        // npx starting an MCP server is no build.
        assert_eq!(keeps("node", &["node", "/opt/homebrew/bin/npx", "-y", "@playwright/mcp"]), None);
        assert_eq!(keeps("node", &["npm exec playwright run-test-mcp-server --headless"]), None);
        // `cargo watch` runs as cargo-watch under cargo.
        let rust = proc("cargo-watch", web.clone(), &["cargo-watch", "watch", "-x", "test"]);
        assert_eq!(build_tool(&rust, RUST_TOOLS), Some("cargo-watch"));
        // A running dev server stops the removal.
        let mut e = e;
        e.procs = Box::new({
            let (web, bin) = (web.clone(), bin.to_string());
            move || vec![proc("node", web.clone(), &["node", &bin, "dev"])]
        });
        assert_eq!(check_remove(&next, &DirKind::Project { root: web.clone() }, &e), Err("next runs in this project".into()));
    }

    #[cfg(unix)]
    fn set_age(path: &Path, days: u64) {
        let at = std::time::SystemTime::now() - Duration::from_secs(days * 86_400);
        std::fs::File::open(path).unwrap().set_modified(at).unwrap();
    }

    const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n";

    #[test]
    #[cfg(unix)]
    fn build_output_in_an_old_worktree_goes_even_when_the_worktree_is_kept() {
        let t = tree("wt-build");
        let repo = t.0.join("Projects/app");
        let wt = repo.join(".claude/worktrees/ahead");
        file(&wt.join("src/main.rs"), 60_000_000);
        file(&wt.join("target/CACHEDIR.TAG"), 10);
        file(&wt.join("target/debug/big"), 80_000_000);
        set_age(&wt, 1);
        let mut e = env(&t.0, 10.0 * 86_400.0, &[]);
        e.run = Box::new(|prog, args, _| match (prog, &args[2..]) {
            ("git", ["status", ..]) => Some(String::new()),
            ("git", ["rev-parse", "HEAD"]) => Some("sha\n".into()),
            ("git", ["rev-parse", ..]) => Some("ahead\n".into()),
            _ => None,
        });
        let items = worktree_items(&[(repo.clone(), 0.0)], &[], &e);
        let target = items.iter().find(|i| i.id.ends_with("ahead/target")).expect("the worktree's target folder");
        assert_eq!(target.tier, Tier::A);
        assert_eq!(check_remove(&wt.join("target"), &DirKind::Project { root: wt.clone() }, &e), Ok(()));
        let kept = items.iter().find(|i| i.id.ends_with("worktrees/ahead")).unwrap();
        assert_eq!(kept.tier, Tier::C, "the worktree has commits not in main");
        assert!(kept.bytes < 70_000_000, "its build output isn't counted twice: {}", kept.bytes);
        assert!(kept.note.contains("listed apart"));
        // A process in the worktree keeps both, and the worktree is reported as kept.
        e.cwds = vec![wt.join("src")];
        let items = worktree_items(&[(repo.clone(), 0.0)], &[], &e);
        assert_eq!(items.len(), 1);
        assert!(items[0].id.starts_with("kept:") && items[0].action == Action::None);
        // Only a build in the worktree keeps its build output when it is removed.
        assert_eq!(check_remove(&wt.join("target"), &DirKind::Project { root: wt.clone() }, &e), Ok(()));
        e.procs = Box::new({
            let wt = wt.clone();
            move || vec![proc("cargo", wt.join("src"), &[])]
        });
        assert_eq!(check_remove(&wt.join("target"), &DirKind::Project { root: wt.clone() }, &e), Err("cargo runs in this project".into()));
    }

    #[test]
    fn a_folder_with_the_cache_tag_is_build_output_and_backups_are_not_searched() {
        let t = tree("tagged");
        let root = t.0.join("Projects/app");
        std::fs::create_dir_all(root.join(".claude/team-target")).unwrap();
        std::fs::write(root.join(".claude/team-target/CACHEDIR.TAG"), TAG).unwrap();
        file(&root.join(".claude/team-target/.rustc_info.json"), 2);
        std::fs::create_dir_all(root.join(".pytest_cache")).unwrap();
        std::fs::write(root.join(".pytest_cache/CACHEDIR.TAG"), TAG).unwrap();
        file(&root.join("data/CACHEDIR.TAG"), 10); // not the real tag
        file(&root.join("src.bak-1/package.json"), 2);
        file(&root.join("src.bak-1/node_modules/x"), 2);
        file(&root.join("src/package.json"), 2);
        let mut found: Vec<PathBuf> = find_project_dirs(&root).iter().map(|p| p.strip_prefix(&root).unwrap().to_path_buf()).collect();
        found.sort();
        assert_eq!(found, [Path::new(".claude").join("team-target"), PathBuf::from(".pytest_cache")]);
        assert_eq!(project_dir_kind(&root.join(".claude/team-target")), Some(("Rust build output", Tier::A)));
        assert_eq!(project_dir_kind(&root.join(".pytest_cache")), Some(("build cache", Tier::A)));
        let e = env(&t.0, 0.0, &[]);
        assert_eq!(check_remove(&root.join(".claude/team-target"), &DirKind::Project { root: root.clone() }, &e), Ok(()));
        assert!(check_remove(&root.join("data"), &DirKind::Project { root: root.clone() }, &e).is_err());
    }

    #[test]
    fn a_cache_is_removed_only_at_its_own_place() {
        let t = tree("cache-place");
        let e = env(&t.0, 0.0, &[]);
        let npm = DirKind::Cache { tools: &[] };
        let real = t.0.join("Library/Developer/CoreSimulator/Caches");
        file(&real.join("dyld/x"), 10);
        assert_eq!(check_remove(&real, &npm, &e), Ok(()));
        // The same name somewhere else, even the user's own Library/Caches, is refused.
        let other = t.0.join("Library/Caches");
        file(&other.join("x"), 10);
        assert!(check_remove(&other, &npm, &e).unwrap_err().contains("never removes"));
        let moved = t.0.join("work/_cacache");
        file(&moved.join("x"), 10);
        assert!(check_remove(&moved, &npm, &e).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn xcode_keeps_the_newest_device_symbols_and_names_gone_simulators() {
        let t = tree("xcode");
        let home = &t.0;
        let ds = home.join("Library/Developer/Xcode/iOS DeviceSupport");
        for (v, age) in [("16.4 (20E247)", 300), ("17.2 (21C62)", 90), ("18.1 (22B83)", 5)] {
            file(&ds.join(v).join("Symbols/dyld"), 60_000_000);
            set_age(&ds.join(v), age);
        }
        file(&home.join("Library/Developer/Xcode/Archives/2026/App.xcarchive/x"), 60_000_000);
        let devices = home.join("Library/Developer/CoreSimulator/Devices");
        let gone = "A1B2C3D4-0000-4000-8000-0123456789AB";
        file(&devices.join(gone).join("data/x"), 70_000_000);
        file(&devices.join("B1B2C3D4-0000-4000-8000-0123456789AB/data/x"), 60_000_000);
        let mut e = env(home, 0.0, &[]);
        e.run = Box::new(move |prog, args, _| {
            (prog == "xcrun" && args.contains(&"unavailable")).then(|| {
                format!(r#"{{"devices":{{"com.apple.CoreSimulator.SimRuntime.iOS-16-4":[{{"udid":"{gone}","isAvailable":false}},{{"udid":"../../x"}}]}}}}"#)
            })
        });
        let items = xcode_items(&e);
        let mut got: Vec<(Tier, String)> = items.iter().map(|i| (i.tier, i.what.clone())).collect();
        got.sort();
        assert_eq!(got, [
            (Tier::B, "Xcode symbols for iOS 16.4 (20E247)".to_string()),
            (Tier::B, "Xcode symbols for iOS 17.2 (21C62)".into()),
            (Tier::C, "1 simulators whose iOS version is no longer installed".into()),
            (Tier::Info, "Xcode archives".into()),
            (Tier::Info, "iOS simulators".into()),
        ]);
        let sims = items.iter().find(|i| i.id == "ios-simulators").unwrap();
        assert!(sims.bytes < 70_000_000, "the gone ones aren't counted twice");
        assert_eq!(items.iter().find(|i| i.tier == Tier::C).unwrap().action, Action::Xcrun(&["simctl", "delete", "unavailable"]));
        let old = ds.join("16.4 (20E247)");
        assert_eq!(check_remove(&old, &DirKind::DeviceSupport, &e), Ok(()));
        assert!(check_remove(&ds.join("18.1 (22B83)"), &DirKind::DeviceSupport, &e).is_err(), "the newest stays");
        e.running.insert("xcode".into());
        assert!(check_remove(&old, &DirKind::DeviceSupport, &e).unwrap_err().contains("Xcode"));
    }

    #[test]
    #[cfg(unix)]
    fn models_unused_for_a_month_can_go_and_ollama_names_are_checked() {
        let t = tree("models");
        let home = &t.0;
        let hub = hf_hub(home);
        let old = hub.join("models--org--old");
        let new = hub.join("models--org--new");
        for m in [&old, &new] {
            file(&m.join("blobs/abc"), 60_000_000);
        }
        for p in [old.join("blobs/abc"), old.join("blobs"), old.clone()] {
            set_age(&p, 40);
        }
        file(&hub.join("blobs/41/x"), 60_000_000);
        let mut e = env(home, 0.0, &[]);
        let items = model_items(&e);
        let mut got: Vec<(Tier, String)> = items.iter().map(|i| (i.tier, i.what.clone())).collect();
        got.sort();
        assert_eq!(got, [
            (Tier::B, "Hugging Face org/old".to_string()),
            (Tier::Info, "Hugging Face downloads shared by several models".into()),
            (Tier::Info, "Hugging Face org/new".into()),
        ]);
        let kind = DirKind::Models { days: MODEL_IDLE_DAYS, tools: MODEL_TOOLS };
        assert_eq!(check_remove(&old, &kind, &e), Ok(()));
        assert!(check_remove(&new, &kind, &e).unwrap_err().contains("used in the last"));
        e.running.insert("python3".into());
        assert!(check_remove(&old, &kind, &e).unwrap_err().contains("python3 is running"));

        e.run = Box::new(|prog, _, _| {
            (prog == "ollama").then(|| "NAME            ID              SIZE      MODIFIED\nllama3:latest   365c0bd3c000    4.7 GB    3 weeks ago\n--all   1    9 GB    x\ntiny:1b   2    20 MB    x\n".into())
        });
        let items = ollama_items(&e);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!((items[0].tier, items[0].bytes), (Tier::C, 4_700_000_000));
        assert_eq!(items[0].action, Action::OllamaRm("llama3:latest".into()));
        assert!(valid_ollama_name("library/qwen2.5:7b-instruct") && !valid_ollama_name("-f") && !valid_ollama_name("a b"));
        let bad = Item { id: "o".into(), tier: Tier::C, what: "o".into(), bytes: 1, action: Action::OllamaRm("--all".into()), note: String::new() };
        assert!(matches!(run_item(&bad, &e, &|| None), Outcome::Kept(_)));
    }

    #[test]
    fn the_space_map_lists_each_unexplained_byte_once() {
        const MB: u64 = 1_000_000;
        let t = tree("space");
        let home = &t.0;
        file(&home.join("Big/a/x"), 1_200_000);
        file(&home.join("Big/b/x"), 600_000);
        file(&home.join("Big/c/x"), 600_000);
        file(&home.join("Known/inner/x"), 1_500_000);
        file(&home.join("small/x"), 100_000);
        let mut e = env(home, 0.0, &[]);
        let cache = home.join("data/space.json");
        e.space_cache = Some(cache.clone());
        let covered = vec![(home.join("Known"), 1_500_000)];
        let items = space_map(&e, &covered, Duration::from_secs(60), MB);
        let got: Vec<(String, u64)> = items.iter().map(|i| (i.what.clone(), i.bytes / 100_000)).collect();
        // Big/a on its own, Big for what is left in b and c, nothing inside Known.
        assert!(got.contains(&("~/Big/a".into(), 12)), "{got:?}");
        assert!(got.contains(&("~/Big".into(), 12)), "{got:?}");
        assert!(!got.iter().any(|(w, _)| w.contains("Known")), "{got:?}");
        let other = items.iter().find(|i| i.id == "space:other").unwrap();
        assert!((100_000..200_000).contains(&other.bytes), "{}", other.bytes);
        assert!(items.iter().all(|i| i.tier == Tier::Unknown && i.action == Action::None));
        // The walk is kept, and used again while it is fresh.
        assert!(cache.exists());
        std::fs::remove_dir_all(home.join("Big")).unwrap();
        assert_eq!(space_map(&e, &covered, Duration::from_secs(60), MB), items);
        std::fs::remove_file(&cache).unwrap();
        assert!(!space_map(&e, &covered, Duration::from_secs(60), MB).iter().any(|i| i.what.contains("Big")));
        // A walk that runs out of time says so.
        let items = space_map(&env(home, 0.0, &[]), &covered, Duration::ZERO, MB);
        assert!(items.iter().any(|i| i.id == "space:other" && i.note.contains("stopped")));
    }

    #[test]
    fn the_space_map_matches_folders_by_name_not_by_text() {
        const MB: u64 = 1_000_000;
        let t = tree("space-names");
        let home = &t.0;
        file(&home.join("Known/x"), 1_500_000);
        file(&home.join("Known2/x"), 1_200_000);
        file(&home.join("Deep/inner/x"), 1_100_000);
        let covered = vec![(home.join("Known"), 1_500_000)];
        let items = space_map(&env(home, 0.0, &[]), &covered, Duration::from_secs(60), MB);
        let got: Vec<(String, u64)> = items.iter().map(|i| (i.what.clone(), i.bytes / 100_000)).collect();
        // Known2 only starts with the same letters as the covered Known, so it is listed.
        assert!(got.contains(&("~/Known2".into(), 12)), "{got:?}");
        assert!(!got.iter().any(|(w, _)| w == "~/Known"), "{got:?}");
        // Deep/inner holds all of Deep, so Deep is not listed again.
        assert!(got.contains(&("~/Deep/inner".into(), 11)), "{got:?}");
        assert!(!got.iter().any(|(w, _)| w == "~/Deep"), "{got:?}");
        assert_eq!(home_label(&home.join("Deep").join("inner"), home), "~/Deep/inner");
        assert_eq!(home_label(Path::new("/elsewhere"), home), Path::new("/elsewhere").display().to_string());
    }

    #[test]
    fn the_dashboard_reads_a_kept_walk_or_walks_on_request() {
        const G: u64 = 1_000_000_000;
        let t = tree("space-view");
        let home = &t.0;
        file(&home.join("small/x"), 1000);
        let mut e = env(home, 0.0, &[]);
        let cache = home.join("data/space.json");
        e.space_cache = Some(cache.clone());
        assert_eq!(cached_space_map(&e, &[]), None, "no walk kept yet");
        assert_eq!(walk_space_map(&e, &[]), Vec::new(), "nothing of 1 GB here");
        assert_eq!(cached_space_map(&e, &[]), Some(Vec::new()), "the new walk is kept");
        // A kept walk with large folders; an item's folder is taken out of the map.
        let at = |p: &str| home.join(p).display().to_string();
        let nodes = json!([[at("Big"), 5 * G], [at("Known"), 3 * G], [home.display().to_string(), 9 * G]]);
        std::fs::write(&cache, json!({ "home": home.display().to_string(), "nodes": nodes }).to_string()).unwrap();
        let known = Item { id: "kept:x".into(), tier: Tier::Info, what: "x".into(), bytes: 3 * G, action: Action::None, note: String::new() };
        let known = Item { id: format!("kept:{}", at("Known")), ..known };
        let map = cached_space_map(&e, &[known]).unwrap();
        let got: Vec<(&str, u64)> = map.iter().map(|i| (i.what.as_str(), i.bytes / G)).collect();
        assert_eq!(got, vec![("~/Big", 5), ("smaller folders and files in the home folder", 1)]);
        e.space_cache = None;
        assert_eq!(cached_space_map(&e, &[]), None, "no cache file, no map");
    }

    #[test]
    fn the_summary_splits_what_no_item_explains() {
        let item = |tier, bytes| Item { id: String::new(), tier, what: String::new(), bytes, action: Action::None, note: String::new() };
        let g = 1_000_000_000;
        let items = [item(Tier::A, 10 * g), item(Tier::C, 20 * g), item(Tier::Info, 70 * g)];
        assert_eq!(summary_line(200 * g, &items), "Used 200.0 GB · found by jazari 100.0 GB · not explained 100.0 GB");
        let mut with_map = items.to_vec();
        with_map.push(item(Tier::Unknown, 30 * g));
        assert_eq!(
            summary_line(200 * g, &with_map),
            "Used 200.0 GB · found by jazari 100.0 GB · not explained 100.0 GB (30.0 GB in the home folder, 70.0 GB outside it)"
        );
        assert!(summary_line(50 * g, &with_map).contains("not explained 0 MB (0 MB in the home folder, 0 MB outside it)"));
    }

    #[test]
    fn every_item_kind_points_at_its_folder_for_the_space_map() {
        let home = Path::new("/h");
        let item = |id: &str| Item { id: id.into(), tier: Tier::Info, what: String::new(), bytes: 1, action: Action::None, note: String::new() };
        assert_eq!(item_path(&item("kept:/h/p/target"), home), Some(PathBuf::from("/h/p/target")));
        assert_eq!(item_path(&item("docker-unused-images"), home), Some(docker_raw(home)));
        assert_eq!(item_path(&item("nvm:v20.1.0"), home), Some(PathBuf::from("/h/.nvm/versions/node/v20.1.0")));
        assert_eq!(item_path(&item("claude-vm-bundles"), home), Some(PathBuf::from("/h/Library/Application Support/Claude/vm_bundles")));
        assert_eq!(item_path(&item("time-machine-snapshots"), home), None);
    }

    #[test]
    fn json_gives_report_only_items_their_guide() {
        let item = |id: &str, tier| Item { id: id.into(), tier, what: id.into(), bytes: 2_000_000_000, action: Action::None, note: "n".into() };
        let info = item_json(&item("nvm:v20.1.0", Tier::Info), None);
        assert_eq!(info["safe"], "yes, if no project needs Node v20.1.0");
        assert!(info["effect"].as_str().unwrap().contains("nvm install v20.1.0"));
        assert!(info["how"].as_str().unwrap().contains("nvm uninstall v20.1.0"));
        assert_eq!((info["tier"].as_str(), info["note"].as_str(), info["gb"].as_f64()), (Some("info"), Some("n"), Some(2.0)));
        let a = item_json(&item("npm-cache", Tier::A), None);
        assert!(a.get("safe").is_none() && a.get("how").is_none(), "only report-only items carry a guide");
    }
}
