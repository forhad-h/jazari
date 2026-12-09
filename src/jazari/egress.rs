//! The only way out of a product's worker container: an egress proxy. It has two modes
//! (`jazari.egress` in `settings.json`):
//! - `open`, the default: every host on port 443, except the hosts of the hard lines in
//!   [`BLOCKED`] (payment, mail and messages to people, deploy and cloud control, and sites that
//!   take anonymous uploads). A host in `team/EGRESS` is taken off that block list.
//! - `allowlist`: only [`BASE_HOSTS`] and the hosts in `team/EGRESS`.
//!
//! Each product has its own internal Docker network (`jazari-net-<product>`), which has no route
//! out, and its own proxy container (`jazari-egress-<product>`), which is on that network and on
//! Docker's default bridge. The worker container is only on the internal network. Its proxy
//! variables name the proxy, and its DNS server is set to an address where nothing answers, so
//! it can't resolve outside names or send data out in DNS queries. Container names still resolve
//! through Docker's own DNS.
//!
//! jazari reads `team/EGRESS` from the base branch, so a worker's branch can't add a host before
//! it is reviewed. The proxy logs each host it refuses; the supervisor reads them after a run.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The product's own list of extra hosts, one per line; `*.example.com` allows its subdomains.
pub const FILE: &str = "team/EGRESS";
pub const IMAGE: &str = "jazari-egress:1";
const DOCKERFILE: &str = include_str!("../../assets/jazari/egress.Dockerfile");
const PORT: u16 = 8888;
/// Where the proxy finds its config and allow list inside its container.
const CONFIG_DIR: &str = "/etc/jazari-egress";

/// Hosts that every product's workers can reach: Claude, the package registries and GitHub.
pub const BASE_HOSTS: &[&str] = &[
    "api.anthropic.com",
    "registry.npmjs.org",
    "pypi.org",
    "files.pythonhosted.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
];

/// The hosts of the hard lines, which the open mode still refuses: a worker needs the founder to
/// spend money, contact people or deploy, and a site that takes anonymous uploads could carry
/// data out. Each line is a tinyproxy `fnmatch` pattern, matched against the whole host name.
pub const BLOCKED: &[&str] = &[
    // Payment.
    "api.stripe.com", "connect.stripe.com", "checkout.stripe.com", "api.paypal.com", "api-m.paypal.com", "api.braintreegateway.com",
    "connect.squareup.com", "api.lemonsqueezy.com", "api.paddle.com",
    // Mail, text messages and chat messages to people.
    "api.sendgrid.com", "api.mailgun.net", "api.eu.mailgun.net", "api.postmarkapp.com", "api.resend.com", "api.brevo.com",
    "api.sparkpost.com", "api.mailchimp.com", "mandrillapp.com", "email.*.amazonaws.com", "api.twilio.com", "hooks.slack.com",
    // Deploy and cloud control.
    "api.vercel.com", "api.netlify.com", "api.heroku.com", "api.fly.io", "api.machines.dev", "api.render.com", "api.railway.app",
    "backboard.railway.app", "api.cloudflare.com", "api.digitalocean.com", "management.azure.com", "cloudformation.*.amazonaws.com",
    "ec2.*.amazonaws.com", "lambda.*.amazonaws.com", "ecs.*.amazonaws.com", "iam.amazonaws.com", "run.googleapis.com",
    "compute.googleapis.com", "cloudbuild.googleapis.com", "appengine.googleapis.com",
    // Sites that take anonymous uploads or catch requests.
    "pastebin.com", "paste.ee", "transfer.sh", "file.io", "0x0.st", "webhook.site", "requestbin.com", "*.requestcatcher.com",
    "*.m.pipedream.net", "*.ngrok.io", "*.ngrok-free.app",
];

/// How the proxy decides which hosts a worker reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every host except [`BLOCKED`].
    Open,
    /// Only [`BASE_HOSTS`] and `team/EGRESS`.
    AllowList,
}

impl Mode {
    /// `jazari.egress` in `settings.json`: `allowlist` for the strict list. Anything else is open.
    pub fn from_settings() -> Mode {
        Mode::parse(crate::settings::get("jazari").and_then(|j| j["egress"].as_str().map(str::to_string)).as_deref())
    }

    fn parse(value: Option<&str>) -> Mode {
        if value.is_some_and(|v| v.trim().eq_ignore_ascii_case("allowlist")) { Mode::AllowList } else { Mode::Open }
    }
}

/// Whether the open mode refuses `host`: it matches a pattern of [`BLOCKED`].
pub fn blocked(host: &str) -> bool {
    BLOCKED.iter().any(|p| matches(p, host))
}

/// tinyproxy's `fnmatch` for these patterns: `*` stands for one or more labels.
fn matches(pattern: &str, host: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == host,
        Some((head, tail)) => host.len() > head.len() + tail.len() && host.starts_with(head) && host.ends_with(tail),
    }
}

pub fn network(product: &str) -> String {
    format!("jazari-net-{product}")
}

pub fn proxy(product: &str) -> String {
    format!("jazari-egress-{product}")
}

/// Whether `host` is a host name, or `*.` and a host name. Anything else in the file is ignored,
/// so a line can't add a tinyproxy pattern that matches more than it says.
fn valid_host(host: &str) -> bool {
    let name = host.strip_prefix("*.").unwrap_or(host);
    name.len() <= 253
        && name.contains('.')
        && name.split('.').all(|label| {
            !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// The allow list: the base hosts and the valid lines of `team/EGRESS`, without duplicates.
pub fn hosts(file: Option<&str>) -> Vec<String> {
    let extra = file.unwrap_or("").lines().map(|l| l.split('#').next().unwrap_or("").trim().to_ascii_lowercase());
    let mut all: Vec<String> = BASE_HOSTS.iter().map(|h| h.to_string()).chain(extra.filter(|h| valid_host(h))).collect();
    all.sort();
    all.dedup();
    all
}

/// tinyproxy's config. With the allow list it refuses every host that the filter doesn't list;
/// in the open mode the filter lists the hosts that it refuses. It tunnels only to port 443.
fn config(mode: Mode) -> String {
    let deny = if mode == Mode::AllowList { "Yes" } else { "No" };
    format!(
        "Port {PORT}\nListen 0.0.0.0\nTimeout 600\nMaxClients 50\nLogLevel Notice\nFilter \"{CONFIG_DIR}/filter\"\nFilterType fnmatch\n\
         FilterDefaultDeny {deny}\nConnectPort 443\nDisableViaHeader Yes\n"
    )
}

/// The filter file: one host or `*.` pattern per line, each matched against the whole host name.
/// With the allow list, these are the allowed hosts. In the open mode, they are the hosts of
/// [`BLOCKED`] that `hosts` (the base hosts and `team/EGRESS`) does not allow.
fn filter(mode: Mode, hosts: &[String]) -> String {
    match mode {
        Mode::AllowList => hosts.iter().map(|h| format!("{h}\n")).collect(),
        Mode::Open => BLOCKED.iter().filter(|b| !hosts.iter().any(|h| h == *b)).map(|b| format!("{b}\n")).collect(),
    }
}

/// The environment of a product's worker container: the proxy for every tool that reads these
/// variables, and no Claude Code traffic beyond the API. A tool that ignores them has no route out.
pub fn worker_env(product: &str) -> Vec<String> {
    let url = format!("http://{}:{PORT}", proxy(product));
    let mut env = Vec::new();
    for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        env.push(format!("{name}={url}"));
    }
    env.extend(["NO_PROXY=localhost,127.0.0.1", "no_proxy=localhost,127.0.0.1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"].map(String::from));
    env
}

/// The `docker run` arguments that create the product's proxy around its config folder.
fn run_args(product: &str, dir: &str) -> Vec<String> {
    let mut a: Vec<String> = ["run", "--detach", "--name"].map(String::from).to_vec();
    a.push(proxy(product));
    a.push("--network".into());
    a.push(network(product));
    a.extend(
        [
            "--memory", "64m", "--pids-limit", "64", "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--restart", "unless-stopped",
            "--label", "jazari.jazari=1", "--volume",
        ]
        .map(String::from),
    );
    a.push(format!("{dir}:{CONFIG_DIR}:ro"));
    a.push(IMAGE.into());
    a
}

/// The hosts that the proxy refused, from its log, once each.
fn parse_denied(log: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(rest) = line.split("Proxying refused on filtered domain \"").nth(1) else { continue };
        let Some(host) = rest.split('"').next().map(str::to_ascii_lowercase) else { continue };
        if valid_host(&host) && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

fn config_dir(product: &str) -> PathBuf {
    let dir = super::dir().join("egress").join(product);
    std::path::absolute(&dir).unwrap_or(dir)
}

fn docker(args: &[&str]) -> anyhow::Result<std::process::Output> {
    Command::new("docker").args(args).stdin(Stdio::null()).output().map_err(super::sandbox::docker_error)
}

/// Writes `text` to `path` when it differs; returns whether it changed.
fn write_if_changed(path: &Path, text: &str) -> anyhow::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    std::fs::write(path, text)?;
    Ok(true)
}

fn ensure_image() -> anyhow::Result<()> {
    if docker(&["image", "inspect", IMAGE])?.status.success() {
        return Ok(());
    }
    use std::io::Write;
    let mut child = Command::new("docker").args(["build", "--quiet", "--tag", IMAGE, "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
    child.stdin.take().expect("stdin is piped").write_all(DOCKERFILE.as_bytes())?;
    anyhow::ensure!(child.wait()?.success(), "building {IMAGE} failed");
    Ok(())
}

/// Makes sure the product's internal network and its proxy run with `hosts` (the base hosts and
/// `team/EGRESS`), in the mode of the settings. A changed list or mode restarts the proxy, which
/// reads it again.
pub fn ensure(product: &str, hosts: &[String]) -> anyhow::Result<()> {
    let dir = config_dir(product);
    std::fs::create_dir_all(&dir)?;
    let mode = Mode::from_settings();
    let changed = write_if_changed(&dir.join("tinyproxy.conf"), &config(mode))? | write_if_changed(&dir.join("filter"), &filter(mode, hosts))?;
    let net = network(product);
    if !docker(&["network", "inspect", &net])?.status.success() {
        let out = docker(&["network", "create", "--internal", "--label", "jazari.jazari=1", &net])?;
        anyhow::ensure!(out.status.success(), "couldn't create the network {net}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let name = proxy(product);
    let state = docker(&["inspect", "--format", "{{.State.Running}}\t{{.Config.Image}}", &name])?;
    let text = String::from_utf8_lossy(&state.stdout).trim().to_string();
    match text.split_once('\t') {
        Some((running, image)) if state.status.success() && image == IMAGE => {
            if changed || running != "true" {
                anyhow::ensure!(docker(&["restart", "--time", "2", &name])?.status.success(), "couldn't restart the proxy {name}");
            }
            return Ok(());
        }
        _ if state.status.success() => {
            anyhow::ensure!(docker(&["rm", "--force", &name])?.status.success(), "couldn't replace the proxy {name}");
        }
        _ => {}
    }
    ensure_image()?;
    let out = Command::new("docker").args(run_args(product, &dir.to_string_lossy())).stdin(Stdio::null()).output()?;
    anyhow::ensure!(out.status.success(), "couldn't start the proxy {name}: {}", String::from_utf8_lossy(&out.stderr).trim());
    // The proxy's own way out: the default bridge, which the workers aren't on.
    let out = docker(&["network", "connect", "bridge", &name])?;
    anyhow::ensure!(out.status.success(), "couldn't connect the proxy {name} to the bridge network: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(())
}

/// The hosts the product's proxy refused since `since` (a Unix time).
pub fn denied(product: &str, since: f64) -> Vec<String> {
    let since = (since.max(0.0) as i64).to_string();
    match docker(&["logs", "--since", &since, &proxy(product)]) {
        // tinyproxy writes its log to stderr.
        Ok(out) => parse_denied(&format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allow_list_takes_only_host_names_from_the_file() {
        let file = "# Payment sandbox\napi.stripe.com\n*.sentry.io  # errors\nAPI.Example.COM\n\n.*\n*\nexample.com:8080\nbad host.com\n-x.com\nlocalhost\napi.stripe.com\n";
        let h = hosts(Some(file));
        for want in ["api.stripe.com", "*.sentry.io", "api.example.com", "api.anthropic.com", "registry.npmjs.org"] {
            assert!(h.contains(&want.to_string()), "{want} missing from {h:?}");
        }
        for bad in [".*", "*", "example.com:8080", "bad host.com", "-x.com", "localhost"] {
            assert!(!h.contains(&bad.to_string()), "{bad} must be ignored");
        }
        assert_eq!(h.iter().filter(|x| *x == "api.stripe.com").count(), 1);
        assert_eq!(hosts(None).len(), BASE_HOSTS.len());
    }

    #[test]
    fn the_allow_list_refuses_unlisted_hosts_and_tunnels_only_to_443() {
        let c = config(Mode::AllowList);
        assert!(c.contains("FilterDefaultDeny Yes") && c.contains("FilterType fnmatch") && c.contains("ConnectPort 443\n"));
        assert!(c.contains(&format!("Filter \"{CONFIG_DIR}/filter\"")));
        assert_eq!(filter(Mode::AllowList, &["a.com".into(), "*.b.io".into()]), "a.com\n*.b.io\n");
    }

    #[test]
    fn the_open_mode_refuses_only_the_hard_line_hosts_that_team_egress_does_not_allow() {
        let c = config(Mode::Open);
        assert!(c.contains("FilterDefaultDeny No") && c.contains("ConnectPort 443\n"), "{c}");
        let f = filter(Mode::Open, &hosts(Some("api.stripe.com\n")));
        assert!(f.contains("api.vercel.com\n") && f.contains("hooks.slack.com\n") && f.contains("paste.ee\n"));
        assert!(!f.contains("api.stripe.com\n"), "a host in team/EGRESS is allowed");
        assert!(!f.contains("registry.npmjs.org") && !f.contains("github.com\n"));
        assert!(blocked("api.vercel.com") && blocked("email.us-east-1.amazonaws.com") && blocked("abc.ngrok-free.app"));
        assert!(!blocked("docs.rs") && !blocked("s3.amazonaws.com") && !blocked("ngrok-free.app") && !blocked("dl.k6.io"));
        assert!(BLOCKED.iter().all(|b| b.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-.*".contains(c))), "plain fnmatch patterns only");
    }

    #[test]
    fn the_mode_is_open_unless_the_settings_ask_for_the_allow_list() {
        assert_eq!(Mode::parse(None), Mode::Open);
        assert_eq!(Mode::parse(Some("open")), Mode::Open);
        assert_eq!(Mode::parse(Some(" AllowList ")), Mode::AllowList);
        assert_eq!(Mode::parse(Some("strict")), Mode::Open);
    }

    #[test]
    fn workers_reach_the_proxy_by_name_and_send_no_extra_claude_traffic() {
        let env = worker_env("shop");
        assert!(env.contains(&"HTTPS_PROXY=http://jazari-egress-shop:8888".to_string()) && env.contains(&"http_proxy=http://jazari-egress-shop:8888".to_string()));
        assert!(env.contains(&"CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".to_string()));
        let a = run_args("shop", "/data/egress/shop");
        let has = |k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
        assert!(has("--name", "jazari-egress-shop") && has("--network", "jazari-net-shop") && has("--volume", "/data/egress/shop:/etc/jazari-egress:ro"));
        assert!(has("--cap-drop", "ALL") && has("--restart", "unless-stopped") && a.last().unwrap() == IMAGE);
        assert!(DOCKERFILE.contains("USER nobody") && DOCKERFILE.contains("tinyproxy"));
    }

    #[test]
    fn refused_hosts_are_read_from_the_proxy_log_once_each() {
        let log = "NOTICE    Nov 29 04:40:18.313 [1]: Initializing tinyproxy ...\n\
                   NOTICE    Nov 29 04:40:20.801 [1]: Proxying refused on filtered domain \"example.com\"\n\
                   NOTICE    Nov 29 04:40:20.806 [1]: Proxying refused on filtered domain \"example.com\"\n\
                   NOTICE    Nov 29 04:40:21.000 [1]: Proxying refused on filtered domain \"Paste.EE\"\n\
                   NOTICE    Nov 29 04:40:22.000 [1]: Proxying refused on filtered domain \"bad host\"\n";
        assert_eq!(parse_denied(log), vec!["example.com", "paste.ee"]);
    }
}
