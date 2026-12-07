//! Small one-shot Claude calls on the host for jazari's own bookkeeping: calibrating the judges,
//! learning the founder's preferences, and drawing lessons from rework. Each call has no tools,
//! saves no session, is hidden from the dashboard, returns structured output and is stopped after
//! a timeout. `--safe-mode` keeps CLAUDE.md files, hooks, plugins and MCP servers out of the call. It runs on jazari's Claude token in use (`accounts.rs`), when one is stored. Each
//! call's input and output tokens are recorded with that token, so they count against jazari's
//! token caps like its task runs.

use super::store::HostCall;
use serde_json::Value;
use std::io::{Read, Write};

/// One call: what it is for, the instructions, the input, the shape of the answer, the model and
/// the effort.
pub struct Ask<'a> {
    /// What the call is for, such as `classify` or `retro`, as it is recorded with its tokens.
    pub kind: &'a str,
    pub system: &'a str,
    pub prompt: &'a str,
    pub schema: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub timeout: std::time::Duration,
}

/// The small model, for cheap bookkeeping.
pub const SMALL: &str = "claude-haiku-5-5";

/// The middle model, for talking with the founder.
pub const MID: &str = "sonnet";

/// The big model, for diagnosing a blocked or failed task.
pub const BIG: &str = "opus";

/// The kind of the chat engine's calls (`control`), as their tokens are recorded.
pub const CONTROL: &str = "control";

/// The tokens of one call, from the `usage` of its JSON reply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: i64,
    pub cache_write: i64,
    pub cache_read: i64,
    pub output: i64,
}

impl Usage {
    pub fn of(reply: &Value) -> Usage {
        let n = |k: &str| reply["usage"][k].as_i64().unwrap_or(0).max(0);
        Usage { input: n("input_tokens"), cache_write: n("cache_creation_input_tokens"), cache_read: n("cache_read_input_tokens"), output: n("output_tokens") }
    }

    /// The tokens that count in jazari's caps: cache reads don't.
    pub fn counted(&self) -> i64 {
        self.input + self.cache_write + self.output
    }
}

pub fn claude(a: &Ask) -> anyhow::Result<Value> {
    claude_with_usage(a).map(|(v, _)| v)
}

/// [`claude`], with the tokens that the call used.
pub fn claude_with_usage(a: &Ask) -> anyhow::Result<(Value, Usage)> {
    let program = std::env::var_os("JAZARI_CLAUDE").filter(|p| !p.is_empty()).unwrap_or_else(|| "claude".into());
    let args = [
        "-p", "--safe-mode", "--no-session-persistence", "--tools", "", "--max-turns", "3", "--model", a.model, "--effort", a.effort, "--output-format", "json",
        "--json-schema", a.schema, "--append-system-prompt", a.system,
    ];
    let mut cmd = std::process::Command::new(program);
    // jazari's own calls run on its Claude token in use, so all of jazari's usage is on its own
    // tokens. With no token stored they use the founder's own Claude Code login.
    let token = super::accounts::host_token().map(|(id, secret)| {
        cmd.env("CLAUDE_CODE_OAUTH_TOKEN", secret);
        id
    });
    let mut child = cmd
        .args(args)
        .env(crate::prompt_gen::MARKER_ENV, "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    child.stdin.take().expect("stdin is piped").write_all(a.prompt.as_bytes())?;
    // Read stdout on a thread so a full pipe can't stall the wait below.
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let started = std::time::Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if started.elapsed() > a.timeout {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Claude took longer than {} seconds", a.timeout.as_secs());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let out = reader.join().unwrap_or_default();
    let v: Value = serde_json::from_slice(&out).map_err(|_| anyhow::anyhow!("Claude gave no JSON (is `claude` installed and logged in?)"))?;
    // A failed call used tokens too.
    record(&host_call(a.kind, token, &v, crate::now()));
    anyhow::ensure!(v["is_error"] != true, "Claude failed: {}", v["result"].as_str().unwrap_or("unknown error"));
    let s = &v["structured_output"];
    anyhow::ensure!(s.is_object(), "Claude gave no structured answer");
    Ok((s.clone(), Usage::of(&v)))
}

/// The tokens one call used, from the `usage` of its JSON reply: the input with the tokens written
/// to the cache, and the output. `token`: the Claude token it ran on; None is the default one.
pub fn host_call(kind: &str, token: Option<String>, reply: &Value, at: f64) -> HostCall {
    let u = Usage::of(reply);
    HostCall { at, kind: kind.to_string(), token, input: u.input + u.cache_write, output: u.output }
}

/// Keeps a call's tokens in jazari's store, for the budget. A failure to record does not fail the
/// call.
#[cfg(not(test))]
fn record(c: &HostCall) {
    if let Err(e) = super::open().and_then(|store| store.add_host_call(c)) {
        eprintln!("jazari: can't record the tokens of a {} call: {e:#}", c.kind);
    }
}

/// Tests never write to the real store.
#[cfg(test)]
fn record(_: &HostCall) {}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::limits::{self, Limits};
    use super::super::store::Store;
    use serde_json::json;

    #[test]
    fn a_host_call_s_usage_counts_in_the_budget_of_its_token() {
        let reply = json!({"is_error": false, "usage": {"input_tokens": 100, "cache_creation_input_tokens": 50, "output_tokens": 30, "cache_read_input_tokens": 9_000}});
        let c = host_call("classify", Some("work".into()), &reply, 1_000.0);
        assert_eq!((c.input, c.output, c.kind.as_str(), c.token.as_deref()), (150, 30, "classify", Some("work")));
        assert_eq!(host_call("retro", None, &json!({}), 0.0).input, 0, "a reply without usage counts nothing");
        let u = Usage::of(&reply);
        assert_eq!((u.cache_read, u.counted()), (9_000, 180), "cache reads are kept but not counted");
        let s = Store::memory();
        s.add_host_call(&c).unwrap();
        s.add_host_call(&host_call("retro", None, &reply, 1_000.0)).unwrap();
        // The call on `work` counts only on `work`; one with no token counts on the default token.
        assert_eq!(limits::spent_on(&s, &Limits::default(), "work", 1_100.0).unwrap().tokens_5h, 180);
        assert_eq!(limits::spent_on(&s, &Limits::default(), limits::DEFAULT_TOKEN, 1_100.0).unwrap().tokens_7d, 180);
        // A call older than the window leaves it.
        assert_eq!(limits::spent_on(&s, &Limits::default(), "work", 1_000.0 + 6.0 * 3600.0).unwrap().tokens_5h, 0);
    }
}
