//! Self-update: checks GitHub releases for a newer version and installs it with the release's
//! own installer script (the same one the README tells people to pipe into `sh`).
//!
//! Network access goes through `curl`, which the installer needs anyway, so jazari carries no
//! HTTP or TLS dependency. Hooks and the status line never touch this module.

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};

const REPO: &str = "forhad-h/jazari";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// The dashboard asks GitHub at most this often (unauthenticated API: 60 requests/hour/IP).
const CHECK_EVERY_SECS: f64 = 24.0 * 3600.0;
/// "What's new" stays short: at most this many lines across all releases shown.
const MAX_NOTE_LINES: usize = 8;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Toggle {
    On,
    Off,
}

#[derive(clap::Args)]
pub struct UpdateArgs {
    /// Only show whether a newer version exists; don't install it.
    #[arg(long)]
    check: bool,
    /// Turn automatic updates on or off (the dashboard installs new versions in the background).
    #[arg(long, value_name = "on|off")]
    auto: Option<Toggle>,
}

/// Persisted in `<data dir>/update.json`: the auto-update setting and the last check's result.
#[derive(Serialize, Deserialize, Default)]
struct State {
    #[serde(default)]
    auto: bool,
    #[serde(default)]
    checked_at: f64,
    #[serde(default)]
    latest: Option<String>,
}

fn state_path() -> PathBuf {
    crate::data_dir().join("update.json")
}

fn load_state() -> State {
    std::fs::read_to_string(state_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_state(state: &State) -> anyhow::Result<()> {
    let path = state_path();
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, serde_json::to_string_pretty(state)?)?;
    Ok(())
}

/// `(major, minor, patch)` from "v1.2.3" or "1.2.3"; pre-release suffixes are ignored.
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

fn is_newer(candidate: &str, than: &str) -> bool {
    matches!((parse_version(candidate), parse_version(than)), (Some(a), Some(b)) if a > b)
}

struct Release {
    version: String,
    notes: Vec<String>,
}

/// The release notes part of a release body. `dist` puts the CHANGELOG section first and its
/// install instructions after, under "## Install …".
fn release_notes(body: &str) -> Vec<String> {
    let notes = body.split("\n## Install ").next().unwrap_or_default();
    let notes = if notes.trim_start().starts_with("## Install ") { "" } else { notes };
    notes
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| match l.trim_start().strip_prefix("* ") {
            Some(rest) => format!("- {rest}"),
            None => l.to_string(),
        })
        .collect()
}

/// The asset every jazari release carries. The repository also holds the releases of the project
/// it grew out of, whose version numbers are higher than jazari's first ones; they have no such
/// asset, so they are never offered as an update or listed as news.
const INSTALLER_ASSET: &str = "jazari-installer.sh";

/// Published jazari releases, newest first (drafts, pre-releases and other releases skipped).
fn parse_releases(json: &Value) -> Vec<Release> {
    let mut releases: Vec<Release> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !r["prerelease"].as_bool().unwrap_or(false))
        .filter(|r| r["assets"].as_array().is_some_and(|a| a.iter().any(|x| x["name"] == INSTALLER_ASSET)))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            parse_version(tag)?;
            Some(Release {
                version: tag.trim_start_matches('v').to_string(),
                notes: release_notes(r["body"].as_str().unwrap_or_default()),
            })
        })
        .collect();
    releases.sort_by_key(|r| std::cmp::Reverse(parse_version(&r.version)));
    releases
}

fn curl(url: &str) -> anyhow::Result<Vec<u8>> {
    curl_with(&["-L", "-H", "Accept: application/vnd.github+json"], url)
}

fn curl_with(extra: &[&str], url: &str) -> anyhow::Result<Vec<u8>> {
    let out = Command::new("curl")
        .args(["--proto", "=https", "--tlsv1.2", "-fsS", "--max-time", "15"])
        .args(extra)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .context("couldn't run curl (is it installed?)")?;
    if !out.status.success() {
        bail!("couldn't reach {url}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

fn fetch_releases() -> anyhow::Result<Vec<Release>> {
    let api = (|| {
        let body = curl(&format!("https://api.github.com/repos/{REPO}/releases?per_page=20"))?;
        let json: Value = serde_json::from_slice(&body).context("GitHub returned an unexpected response")?;
        anyhow::Ok(parse_releases(&json))
    })();
    // Without a token, the GitHub API allows 60 requests an hour for each IP address, and a
    // shared network can use them all up (HTTP 403). The release pages are not under that limit.
    match api {
        Ok(releases) if !releases.is_empty() => Ok(releases),
        Ok(_) => fetch_releases_from_pages(),
        Err(api_err) => fetch_releases_from_pages().map_err(|e| {
            anyhow::anyhow!(
                "{api_err:#}\n(GitHub allows 60 API requests an hour for each IP address; try again later)\n\
                 The release pages failed too: {e:#}"
            )
        }),
    }
}

/// The latest release from its page's redirect (`/releases/latest` → `/releases/tag/vX.Y.Z`), and
/// the notes from CHANGELOG.md at that tag.
fn fetch_releases_from_pages() -> anyhow::Result<Vec<Release>> {
    let target = curl_with(&["-w", "\\n%{redirect_url}"], &format!("https://github.com/{REPO}/releases/latest"))?;
    let target = String::from_utf8_lossy(&target);
    let Some(tag) = latest_tag(target.lines().last().unwrap_or_default()) else { bail!("GitHub returned no latest release") };
    // Same check as the API path: only a release with jazari's installer counts.
    curl_with(&["-I", "-L"], &format!("https://github.com/{REPO}/releases/download/{tag}/{INSTALLER_ASSET}"))
        .with_context(|| format!("release {tag} has no {INSTALLER_ASSET}"))?;
    let changelog = curl_with(&[], &format!("https://raw.githubusercontent.com/{REPO}/{tag}/CHANGELOG.md")).unwrap_or_default();
    Ok(changelog_releases(&String::from_utf8_lossy(&changelog), tag.trim_start_matches('v')))
}

/// `vX.Y.Z` from a `…/releases/tag/vX.Y.Z` URL.
fn latest_tag(url: &str) -> Option<&str> {
    let tag = url.trim().rsplit_once("/releases/tag/")?.1;
    parse_version(tag).map(|_| tag)
}

/// Releases up to `latest` from CHANGELOG.md's `## X.Y.Z - date` sections, newest first.
/// `latest` is always first, with no notes if the changelog lacks it.
fn changelog_releases(changelog: &str, latest: &str) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    for line in changelog.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            let version = head.split_whitespace().next().unwrap_or_default().trim_start_matches('v');
            if parse_version(version).is_some() && !is_newer(version, latest) {
                releases.push(Release { version: version.to_string(), notes: Vec::new() });
                continue;
            }
            // `## Unreleased` and unknown headings end the section before them.
            releases.push(Release { version: String::new(), notes: Vec::new() });
        } else if let Some(r) = releases.last_mut()
            && !r.version.is_empty()
            && !line.trim().is_empty()
        {
            r.notes.push(line.trim_end().to_string());
        }
    }
    releases.retain(|r| !r.version.is_empty());
    if !releases.iter().any(|r| r.version == latest) {
        releases.push(Release { version: latest.to_string(), notes: Vec::new() });
    }
    releases.sort_by_key(|r| std::cmp::Reverse(parse_version(&r.version)));
    releases
}

/// The newest release, after recording the check.
fn check_now(state: &mut State) -> anyhow::Result<Vec<Release>> {
    let releases = fetch_releases()?;
    state.checked_at = crate::now();
    state.latest = releases.first().map(|r| r.version.clone());
    let _ = save_state(state);
    Ok(releases)
}

/// Where the installer should put the new binary so it replaces the one running now.
/// The installer writes to `$JAZARI_INSTALL_DIR/bin`, so the binary must live in a `bin` dir;
/// anything else (a `cargo build` in `target/`) wasn't installed by the installer.
fn install_root(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    (bin.file_name()? == "bin").then(|| bin.parent().map(Path::to_path_buf)).flatten()
}

fn current_exe() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("can't locate the jazari binary")?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

/// Downloads and runs the installer for `version`. With `quiet`, nothing is printed (the
/// dashboard is on screen); otherwise the installer's output streams to the terminal.
fn install(version: &str, quiet: bool) -> anyhow::Result<PathBuf> {
    let exe = current_exe()?;
    let Some(root) = install_root(&exe) else {
        bail!(
            "{} wasn't installed by the jazari installer, so it can't update itself.\n\
             Rebuild it, or install with: cargo install --git https://github.com/{REPO}",
            exe.display()
        );
    };
    let (script, ext) = if cfg!(windows) { ("jazari-installer.ps1", "ps1") } else { ("jazari-installer.sh", "sh") };
    let url = format!("https://github.com/{REPO}/releases/download/v{version}/{script}");
    let tmp = std::env::temp_dir().join(format!("jazari-installer-{}.{ext}", std::process::id()));
    let script_body = curl(&url)?;
    // create_new refuses an existing path, so a file or symlink planted in a shared temp dir
    // can't redirect the write.
    let _ = std::fs::remove_file(&tmp);
    std::io::Write::write_all(
        &mut std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).context("couldn't create the installer file")?,
        &script_body,
    )?;

    // Windows can't overwrite a running .exe but can rename it, so move it out of the way.
    let parked = exe.with_extension("old.exe");
    if cfg!(windows) {
        let _ = std::fs::remove_file(&parked);
        std::fs::rename(&exe, &parked).context("couldn't move the running jazari.exe aside")?;
    }

    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&tmp);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg(&tmp);
        c
    };
    cmd.env("JAZARI_INSTALL_DIR", &root).env("JAZARI_NO_MODIFY_PATH", "1").stdin(Stdio::null());
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let status = cmd.status();
    let _ = std::fs::remove_file(&tmp);

    let ok = matches!(status, Ok(s) if s.success()) && installed_version(&exe).as_deref() == Some(version);
    if !ok {
        if cfg!(windows) && !exe.exists() {
            let _ = std::fs::rename(&parked, &exe);
        }
        bail!("the installer didn't finish installing v{version}");
    }
    Ok(exe)
}

/// The version the binary at `exe` reports ("jazari 1.2.3" → "1.2.3").
fn installed_version(exe: &Path) -> Option<String> {
    let out = Command::new(exe).arg("--version").stdin(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).split_whitespace().nth(1).map(str::to_string)
}

/// "What's new" for every release newer than the running one, capped to a few lines.
fn whats_new(releases: &[Release]) -> Vec<String> {
    let newer: Vec<&Release> = releases.iter().filter(|r| is_newer(&r.version, CURRENT)).collect();
    let mut lines = Vec::new();
    let mut hidden = 0;
    for r in &newer {
        let header = if newer.len() > 1 { 1 } else { 0 };
        if r.notes.is_empty() {
            continue;
        }
        let room = MAX_NOTE_LINES.saturating_sub(lines.len() + header);
        if room == 0 {
            hidden += r.notes.len();
            continue;
        }
        if header == 1 {
            lines.push(format!("v{}", r.version));
        }
        lines.extend(r.notes.iter().take(room).map(|n| format!("  {n}")));
        hidden += r.notes.len().saturating_sub(room);
    }
    if hidden > 0 {
        lines.push(format!("  … and {hidden} more"));
    }
    lines
}

/// Terminal styles for `jazari update`, empty when stdout isn't a terminal.
struct Paint {
    yellow: &'static str,
    green: &'static str,
    bold: &'static str,
    dim: &'static str,
    reset: &'static str,
}

impl Paint {
    fn new() -> Self {
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() {
            Self { yellow: "\x1b[33m", green: "\x1b[32m", bold: "\x1b[1m", dim: "\x1b[38;5;247m", reset: "\x1b[0m" }
        } else {
            Self { yellow: "", green: "", bold: "", dim: "", reset: "" }
        }
    }
}

fn auto_hint(auto: bool) -> String {
    let Paint { dim, reset, .. } = Paint::new();
    if auto {
        format!("{dim}Automatic updates are on (turn off: jazari update --auto off){reset}")
    } else {
        format!("{dim}Automatic updates are off (turn on: jazari update --auto on){reset}")
    }
}

/// `jazari update`.
pub fn run(args: UpdateArgs) -> anyhow::Result<()> {
    let Paint { yellow, green, bold, dim, reset } = Paint::new();
    let mut state = load_state();
    if let Some(toggle) = args.auto {
        state.auto = matches!(toggle, Toggle::On);
        let a = crate::act::Action::new(crate::act::Kind::Setting, "update.auto").detail(if state.auto { "on" } else { "off" });
        crate::act::run(&a, || save_state(&state))?;
        let word = if state.auto { "on" } else { "off" };
        println!("Automatic updates are {word}.");
        if state.auto {
            println!("{dim}The dashboard checks once a day and installs new versions in the background.{reset}");
        }
        return Ok(());
    }

    println!("Checking for updates…");
    let releases = check_now(&mut state)?;
    let Some(latest) = releases.first().map(|r| r.version.clone()) else { bail!("no published releases found") };

    println!();
    println!("  Current  {bold}v{CURRENT}{reset}");
    println!("  Latest   {bold}v{latest}{reset}");
    println!();

    if !is_newer(&latest, CURRENT) {
        println!("{green}✓ You're on the latest version.{reset}");
        // `--check` only shows the versions, so it changes no settings.
        if !args.check {
            refresh_hooks_here();
        }
        println!("{}", auto_hint(state.auto));
        return Ok(());
    }

    println!("{bold}What's new{reset}");
    let notes = whats_new(&releases);
    if notes.is_empty() {
        println!("  {dim}See https://github.com/{REPO}/releases/tag/v{latest}{reset}");
    }
    for line in notes {
        println!("  {line}");
    }
    println!();

    if args.check {
        println!("{yellow}Run `jazari update` to install v{latest}.{reset}");
        return Ok(());
    }

    println!("Installing v{latest}…");
    let exe = crate::act::run(&crate::act::Action::new(crate::act::Kind::Update, format!("v{latest}")), || install(&latest, false))?;
    println!();
    println!("{green}✓ Updated v{CURRENT} → v{latest}{reset}  {dim}{}{reset}", exe.display());
    refresh_hooks(&exe, false);
    restart_services(&exe, false);
    println!("{dim}Restart any open jazari dashboards to use the new version.{reset}");
    println!("{}", auto_hint(state.auto));
    Ok(())
}

/// Has the newly installed binary register its own hooks in Claude Code's settings, so the hooks a
/// release adds reach users who only ever update. The new binary does it because only it knows
/// that release's hooks. It changes nothing when jazari's hooks aren't installed.
fn refresh_hooks(exe: &Path, quiet: bool) {
    let mut cmd = Command::new(exe);
    cmd.args(["install", "--refresh", "--exe"]).arg(exe).stdin(Stdio::null());
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    if !matches!(cmd.status(), Ok(s) if s.success()) && !quiet {
        eprintln!("warning: couldn't update the Claude Code hooks; run `jazari install` to add them again.");
    }
}

/// Has the newly installed binary start the installed background services (the bridge, the
/// supervisor) again, so they run the new version without a manual reinstall. Only the new
/// binary knows how its own services should look. Without services, it changes nothing.
fn restart_services(exe: &Path, quiet: bool) {
    let mut cmd = Command::new(exe);
    cmd.args(["build", "service", "refresh"]).stdin(Stdio::null());
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    if !matches!(cmd.status(), Ok(s) if s.success()) && !quiet {
        eprintln!("warning: couldn't restart the background services; run `jazari build service install` again.");
    }
}

/// On the latest version already: this binary is the new one, so it refreshes its own hooks.
fn refresh_hooks_here() {
    let a = crate::act::Action::new(crate::act::Kind::Install, "~/.claude/settings.json").detail("refresh hooks");
    let me = std::env::current_exe().ok();
    if let Err(e) = crate::act::run(&a, || crate::install::refresh_cli(me.as_deref())) {
        eprintln!("warning: couldn't update the Claude Code hooks: {e:#}");
    }
}

/// What the dashboard shows in its footer.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Available(String),
    Installed(String),
}

/// Starts a background check for the dashboard (at most once a day; otherwise the last result is
/// reused). With automatic updates on, a newer version is installed silently. Set
/// `JAZARI_NO_UPDATE_CHECK` to skip all of it.
pub fn background() -> Receiver<Notice> {
    let (tx, rx) = mpsc::channel();
    if std::env::var_os("JAZARI_NO_UPDATE_CHECK").is_some() {
        return rx;
    }
    std::thread::spawn(move || {
        let mut state = load_state();
        let mut latest = state.latest.clone();
        if crate::now() - state.checked_at >= CHECK_EVERY_SECS {
            // Record the attempt even if offline, so we don't retry on every launch.
            state.checked_at = crate::now();
            let _ = save_state(&state);
            if let Ok(releases) = check_now(&mut state) {
                latest = releases.first().map(|r| r.version.clone());
            }
        }
        let Some(latest) = latest.filter(|v| is_newer(v, CURRENT)) else { return };
        let auto_ok = state.auto && current_exe().ok().and_then(|e| install_root(&e)).is_some();
        let a = crate::act::Action::new(crate::act::Kind::Update, format!("v{latest}")).on_its_own(true);
        let notice = if auto_ok && let Ok(exe) = crate::act::run(&a, || install(&latest, true)) {
            refresh_hooks(&exe, true);
            restart_services(&exe, true);
            Notice::Installed(latest)
        } else {
            Notice::Available(latest)
        };
        let _ = tx.send(notice);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("v0.10.2"), Some((0, 10, 2)));
        assert_eq!(parse_version("1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v1.0.0", "0.99.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn notes_stop_at_install_section() {
        let body = "## What's new\n\n- Add auto update\n* Fix sort\n\n## Install jazari 0.3.0\n\n```sh\ncurl …\n```";
        assert_eq!(release_notes(body), vec!["- Add auto update", "- Fix sort"]);
        // dist's body with no CHANGELOG section has no notes.
        assert!(release_notes(" ## Install jazari 0.2.0\n\n### Install prebuilt binaries").is_empty());
    }

    #[test]
    fn releases_skip_drafts_and_prereleases_and_sort_newest_first() {
        let ours = json!([{"name": "jazari-installer.sh"}, {"name": "jazari-installer.ps1"}]);
        let json = json!([
            {"tag_name": "v0.2.0", "body": "- b\n## Install x", "draft": false, "prerelease": false, "assets": ours},
            {"tag_name": "v0.10.0", "body": "- c", "draft": false, "prerelease": false, "assets": ours},
            {"tag_name": "v0.11.0-rc.1", "body": "", "draft": false, "prerelease": true, "assets": ours},
            {"tag_name": "v0.12.0", "body": "", "draft": true, "prerelease": false, "assets": ours},
            {"tag_name": "nightly", "body": "", "draft": false, "prerelease": false, "assets": ours},
        ]);
        let versions: Vec<String> = parse_releases(&json).into_iter().map(|r| r.version).collect();
        assert_eq!(versions, vec!["0.10.0", "0.2.0"]);
    }

    #[test]
    fn releases_of_the_earlier_project_are_never_offered_even_with_higher_versions() {
        let json = json!([
            {"tag_name": "v0.24.0", "body": "- old news", "draft": false, "prerelease": false,
             "assets": [{"name": "marsad-installer.sh"}, {"name": "marsad-installer.ps1"}]},
            {"tag_name": "v0.23.0", "body": "- older news", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "v1.0.0", "body": "- first jazari", "draft": false, "prerelease": false,
             "assets": [{"name": "jazari-installer.sh"}]},
        ]);
        let releases = parse_releases(&json);
        assert_eq!(releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), vec!["1.0.0"]);
        assert!(!whats_new(&releases).iter().any(|l| l.contains("old news")));
    }

    #[test]
    fn whats_new_is_capped() {
        let rel = |v: &str, n: usize| Release { version: v.into(), notes: (0..n).map(|i| format!("- {v} {i}")).collect() };
        let lines = whats_new(&[rel("99.1.0", 6), rel("99.0.0", 6), rel("0.0.1", 3)]);
        assert_eq!(lines[0], "v99.1.0");
        assert!(lines.len() <= MAX_NOTE_LINES + 1);
        assert_eq!(lines.last().unwrap(), "  … and 6 more");
        assert!(!lines.iter().any(|l| l.contains("0.0.1")));
        // A single newer release has no version header.
        assert_eq!(whats_new(&[rel("99.0.0", 1)]), vec!["  - 99.0.0 0"]);
    }

    #[test]
    fn release_pages_give_the_latest_tag_and_changelog_notes() {
        assert_eq!(latest_tag("https://github.com/o/r/releases/tag/v1.2.3\n"), Some("v1.2.3"));
        assert_eq!(latest_tag("https://github.com/o/r/releases"), None);
        assert_eq!(latest_tag(""), None);
        let changelog = "# Changelog\n\nIntro line\n\n## Unreleased\n\n- not out yet\n\n## 1.2.0 - 2026-01-02\n\n- b one\n- b two\n\n## 1.1.0 - 2026-01-01\n\n- a\n";
        let releases = changelog_releases(changelog, "1.2.0");
        assert_eq!(releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), vec!["1.2.0", "1.1.0"]);
        assert_eq!(releases[0].notes, vec!["- b one", "- b two"]);
        assert!(!releases.iter().any(|r| r.notes.iter().any(|n| n.contains("not out yet") || n.contains("Intro"))));
        // A latest release missing from the changelog still comes first, without notes.
        let releases = changelog_releases("", "2.0.0");
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].version, "2.0.0");
        // Versions newer than the latest release are not offered.
        assert_eq!(changelog_releases(changelog, "1.1.0")[0].version, "1.1.0");
    }

    #[test]
    fn install_root_requires_bin_dir() {
        assert_eq!(install_root(Path::new("/home/u/.cargo/bin/jazari")), Some(PathBuf::from("/home/u/.cargo")));
        assert_eq!(install_root(Path::new("/src/jazari/target/release/jazari")), None);
    }
}
