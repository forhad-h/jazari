//! One Docker container per product. It sees only the product's work folder in jazari's data
//! (the task clones the host makes), never the product's repo or its `.git`. The folder is
//! mounted at [`WORK`] inside the container, so no host path (a Windows `C:\…` path, or the
//! founder's home folder) reaches the container. The container runs as a normal user with no Linux
//! capabilities and fixed CPU, memory and process limits. Workers are `docker exec`'d into it,
//! one task at a time, and it is restarted before each task and each check run, so nothing a
//! worker starts outlives it.
//!
//! The container is only on the product's internal network, so its one way out is the product's
//! egress proxy (see [`super::egress`]).
//!
//! The image carries jazari's own Linux binary from the release with the supervisor's version, so
//! that a hook checks each tool call of a worker (see `worker::RISK_HOOK`). A version with no
//! release (a development build) gets the image without it, and the workers run unchecked.

use std::io::Write;
use std::process::{Command, Stdio};

/// The image with the risk check, for this jazari version. A new version builds a new image, which
/// reuses every layer but the one that installs jazari.
pub fn image() -> String {
    format!("jazari-worker:4-{}", env!("CARGO_PKG_VERSION"))
}

/// The image without the risk check, for a jazari version that has no release.
const UNCHECKED_IMAGE: &str = "jazari-worker:4-unchecked";
/// Where the product's work folder is inside the container.
pub const WORK: &str = "/work";
/// The label that records which host folder a container mounts.
const WORK_LABEL: &str = "jazari.jazari.work";

/// A path inside the container for an item of the work folder: always `/`-joined.
pub fn inside(item: &str) -> String {
    format!("{WORK}/{item}")
}
const DOCKERFILE: &str = include_str!("../../assets/jazari/Dockerfile");

pub fn container(product: &str) -> String {
    format!("jazari-{product}")
}

/// The `docker run` arguments that create a product's container around its work folder.
pub fn run_args(product: &str, repo: &str, image: &str) -> Vec<String> {
    let mut a: Vec<String> = ["run", "--detach", "--name"].map(String::from).to_vec();
    a.push(container(product));
    a.extend(
        [
            "--memory", "2g", "--cpus", "2", "--pids-limit", "512", "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
            "--label", "jazari.jazari=1", "--label",
        ]
        .map(String::from),
    );
    a.push(format!("{WORK_LABEL}={repo}"));
    a.push("--volume".into());
    a.push(format!("{repo}:{WORK}"));
    // Docker's own DNS still resolves the proxy's name; outside names go to an address where
    // nothing answers.
    a.extend(["--network".to_string(), super::egress::network(product), "--dns".to_string(), "127.0.0.1".to_string()]);
    for env in super::egress::worker_env(product) {
        a.push("--env".into());
        a.push(env);
    }
    a.push(image.into());
    a
}

fn docker(args: &[&str]) -> anyhow::Result<std::process::Output> {
    Command::new("docker").args(args).stdin(Stdio::null()).output().map_err(docker_error)
}

/// Why the `docker` command couldn't start, with the fix. A missing program is told apart from
/// one that fails, because on Linux Docker is often simply not installed.
pub fn docker_error(e: std::io::Error) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        anyhow::anyhow!("Docker is not installed, or `docker` is not on the PATH. {}.", docker_install_hint())
    } else {
        anyhow::anyhow!("docker couldn't run ({e}). Check that Docker is running: `docker info`")
    }
}

/// How to install Docker on this system.
pub fn docker_install_hint() -> &'static str {
    if cfg!(target_os = "linux") {
        "Install Docker Engine (https://docs.docker.com/engine/install/) and add yourself to the docker group"
    } else {
        "Install Docker Desktop (https://docs.docker.com/get-docker/) and start it"
    }
}

fn exists(image: &str) -> anyhow::Result<bool> {
    Ok(docker(&["image", "inspect", image])?.status.success())
}

/// The `docker build` arguments for `image`; the checked image installs jazari `version`.
fn build_args(image: &str, version: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["build", "--quiet", "--tag", image].map(String::from).to_vec();
    if let Some(v) = version {
        a.push("--build-arg".into());
        a.push(format!("JAZARI_VERSION={v}"));
    }
    a.push("-".into());
    a
}

fn build(image: &str, version: Option<&str>) -> anyhow::Result<bool> {
    let mut child = Command::new("docker").args(build_args(image, version)).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    child.stdin.take().expect("stdin is piped").write_all(DOCKERFILE.as_bytes())?;
    Ok(child.wait()?.success())
}

/// The worker image to use, built if needed: the one with the risk check, or, when this version
/// has no release to install, the one without it. The choice is made once per process.
fn ensure_image() -> anyhow::Result<String> {
    static CHOSEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(image) = CHOSEN.get() {
        return Ok(image.clone());
    }
    let image = choose_image()?;
    Ok(CHOSEN.get_or_init(|| image).clone())
}

fn choose_image() -> anyhow::Result<String> {
    let checked = image();
    if exists(&checked)? {
        return Ok(checked);
    }
    super::spinner::line(&format!("Building the worker image {checked} (a few minutes the first time)…"));
    if build(&checked, Some(env!("CARGO_PKG_VERSION")))? {
        return Ok(checked);
    }
    super::spinner::line(&format!(
        "jazari {} has no release to install in the worker image, so workers run without the risk check.",
        env!("CARGO_PKG_VERSION")
    ));
    if !exists(UNCHECKED_IMAGE)? {
        anyhow::ensure!(build(UNCHECKED_IMAGE, None)?, "building {UNCHECKED_IMAGE} failed");
    }
    Ok(UNCHECKED_IMAGE.to_string())
}

/// Restarts a container: every process a worker left behind ends.
pub fn reset(name: &str) -> anyhow::Result<()> {
    anyhow::ensure!(docker(&["restart", "--time", "2", name])?.status.success(), "couldn't restart the container {name}");
    Ok(())
}

/// Starts the product's proxy with the allow list `hosts`, then the product's container around
/// `repo` (its work folder) if it isn't running, creating it the first time. Returns its name.
pub fn ensure(product: &str, repo: &str, hosts: &[String]) -> anyhow::Result<String> {
    super::egress::ensure(product, hosts)?;
    let name = container(product);
    let format = format!(
        "{{{{.State.Running}}}}\t{{{{.Config.Image}}}}\t{{{{range .Mounts}}}}{{{{.Destination}}}}{{{{end}}}}\t{{{{.HostConfig.NetworkMode}}}}\t{{{{index .Config.Labels \"{WORK_LABEL}\"}}}}"
    );
    let wanted = ensure_image()?;
    let state = docker(&["inspect", "--format", &format, &name])?;
    if state.status.success() {
        let text = String::from_utf8_lossy(&state.stdout).trim().to_string();
        let mut parts = text.splitn(5, '\t');
        let mut next = || parts.next().unwrap_or("");
        let (running, image, mount, net, source) = (next(), next(), next(), next(), next());
        if mount == WORK && source == repo && image == wanted && net == super::egress::network(product) {
            if running != "true" {
                anyhow::ensure!(docker(&["start", &name])?.status.success(), "couldn't start the container {name}");
            }
            return Ok(name);
        }
        // Made by an older jazari (another image, mount or network): the repo is on the host, so
        // nothing is lost.
        anyhow::ensure!(docker(&["rm", "--force", &name])?.status.success(), "couldn't replace the container {name}");
    }
    std::fs::create_dir_all(repo)?;
    let args = run_args(product, repo, &wanted);
    let out = Command::new("docker").args(&args).stdin(Stdio::null()).output()?;
    anyhow::ensure!(out.status.success(), "couldn't create the container {name}: {}", String::from_utf8_lossy(&out.stderr).trim());
    remove_old_images(&wanted);
    Ok(name)
}

/// The worker image tags in `listed` (one `repository:tag` per line) other than `keep`.
fn old_images(listed: &str, keep: &str) -> Vec<String> {
    listed.lines().map(str::trim).filter(|t| t.starts_with("jazari-worker:") && !t.ends_with(":<none>") && *t != keep).map(String::from).collect()
}

/// Removes the worker images of earlier jazari versions, so that each update doesn't leave a
/// gigabyte behind. An image that a container still uses stays until that container is replaced.
fn remove_old_images(keep: &str) {
    let Ok(out) = docker(&["image", "ls", "--format", "{{.Repository}}:{{.Tag}}", "jazari-worker"]) else { return };
    for old in old_images(&String::from_utf8_lossy(&out.stdout), keep) {
        let _ = docker(&["image", "rm", &old]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_sees_only_the_repo_and_has_limits() {
        let a = run_args("shop", r"C:\Users\me\.jazari\jazari\work\shop", "jazari-worker:3-1.2.3");
        let has = |k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
        assert!(has("--name", "jazari-shop") && has("--volume", r"C:\Users\me\.jazari\jazari\work\shop:/work") && has("--label", r"jazari.jazari.work=C:\Users\me\.jazari\jazari\work\shop") && has("--cap-drop", "ALL"));
        assert!(has("--memory", "2g") && has("--pids-limit", "512") && has("--security-opt", "no-new-privileges"));
        assert_eq!(a.iter().filter(|x| *x == "--volume").count(), 1);
        assert!(has("--network", "jazari-net-shop") && has("--dns", "127.0.0.1") && has("--env", "HTTPS_PROXY=http://jazari-egress-shop:8888"));
        assert!(!a.iter().any(|x| x == "bridge" || x.starts_with("--network=")), "the worker is only on the internal network");
        assert_eq!(a.last().unwrap(), "jazari-worker:3-1.2.3");
        assert!(DOCKERFILE.contains("USER node"));
        assert_eq!(inside("task-7"), "/work/task-7", "container paths are /-joined on every host");
    }

    #[test]
    fn only_the_worker_images_of_other_versions_are_old() {
        let listed = "jazari-worker:3-1.0.10\njazari-worker:3-1.0.9\njazari-worker:3-unchecked\njazari-worker:2\njazari-worker:<none>\njazari-egress:1\nnode:22-slim\n";
        assert_eq!(old_images(listed, "jazari-worker:3-1.0.10"), ["jazari-worker:3-1.0.9", "jazari-worker:3-unchecked", "jazari-worker:2"]);
    }

    #[test]
    fn the_checked_image_installs_this_jazari_version_and_the_other_installs_none() {
        assert_eq!(image(), format!("jazari-worker:4-{}", env!("CARGO_PKG_VERSION")));
        assert_eq!(build_args("jazari-worker:3-1.2.3", Some("1.2.3")), ["build", "--quiet", "--tag", "jazari-worker:3-1.2.3", "--build-arg", "JAZARI_VERSION=1.2.3", "-"]);
        assert_eq!(build_args(UNCHECKED_IMAGE, None), ["build", "--quiet", "--tag", UNCHECKED_IMAGE, "-"]);
        // The binary is installed as root, before the image switches to the worker's user for the rest of the build.
        let install = DOCKERFILE.find("install -m 0755").unwrap();
        assert!(DOCKERFILE[..install].rfind("USER ").is_some_and(|u| DOCKERFILE[u..].starts_with("USER root")));
        assert!(install < DOCKERFILE.rfind("USER node").unwrap() && DOCKERFILE.contains("sha256sum -c"));
        // Rust is installed for the worker's user, so cargo can write to ~/.cargo during a task.
        let rust = DOCKERFILE.find("rustup-init").unwrap();
        assert!(DOCKERFILE[..rust].rfind("USER ").is_some_and(|u| DOCKERFILE[u..].starts_with("USER node")));
    }
}
