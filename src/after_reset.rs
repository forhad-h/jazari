//! What jazari does for a session that stopped at the Claude usage limit, after the window resets.
//!
//! Only a session that waits for the reset counts as stopped (see [`crate::usage_guard::Cause`]):
//! the real limit or a refusal ended its turn, or it ended its turn after the usage note to wait
//! for the reset. A session that got the note and finished its work is not stopped, and jazari
//! leaves it alone.
//!
//! The background watcher chooses for each stopped session as soon as it waits at its prompt, and
//! logs that choice ([`PLAN_EVENT`]), so the dashboard and the Build view show it before it happens.
//! The context is nearly full when it has [`crate::usage_guard::handoff_left`] tokens left or fewer
//! (200,000 by default):
//! - The context is nearly full and the session saved a handoff: jazari starts a new session from
//!   that handoff, as `jazari resume <id>` does, and ends the old one when "Handoff
//!   ends old session" is on ([`How::Fresh`]).
//! - The context is nearly full and no handoff is saved: the session goes on, and its note asks it
//!   to write a handoff first ([`How::HandoffFirst`]).
//! - Otherwise the session goes on in place with a short prompt ([`How::Continue`]). A saved
//!   handoff stays as a fallback.
//!
//! A fresh session does not wait for the reset when automatic switching is on and another saved
//! Claude account can take work now: it starts at once on that account ([`Plan::account`]). A
//! session that goes on in place always waits for the reset, because its process stays on the
//! account that hit the limit.
//!
//! The lead of an agent team always goes on in place, because a new session would leave its
//! teammates without a lead. `jazari watch usage-guard --cancel <session>` or `C` on the session
//! in the dashboard cancels the plan.

use crate::usage_guard::LimitStop;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Logged by the watcher when it chooses what to do for a stopped session after the reset.
pub const PLAN_EVENT: &str = "JazariUsagePlan";

/// A handoff that is older than the stop by more than this was written before the work that came
/// after it, so it does not say where the work stands now.
const HANDOFF_SLACK_SECS: f64 = 600.0;

/// How a stopped session goes on after the reset.
#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// The same session goes on with a short note.
    Continue,
    /// The same session goes on, and its note asks it to write a handoff first.
    HandoffFirst,
    /// A new session starts from this saved handoff, and the old session ends.
    Fresh(String),
}

impl How {
    fn key(&self) -> &'static str {
        match self {
            How::Continue => "continue",
            How::HandoffFirst => "handoff_first",
            How::Fresh(_) => "fresh",
        }
    }

    fn handoff(&self) -> Option<&str> {
        match self {
            How::Fresh(h) => Some(h),
            _ => None,
        }
    }
}

/// What the watcher knows about a stopped session when it chooses how the session goes on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// How full the context is, in percent of the auto-compact point. Only the dashboard shows it.
    pub context_pct: Option<f64>,
    /// The tokens that the context has left before the auto-compact point.
    pub context_left: Option<u64>,
    /// The context is nearly full with this many tokens left or fewer: the setting
    /// [`crate::usage_guard::handoff_left`].
    pub handoff_left: u64,
    /// The handoff that the session saved for the stop.
    pub handoff: Option<String>,
    /// The session leads an agent team.
    pub lead: bool,
}

impl Facts {
    /// Whether the context is nearly full. An unknown context is not: the session goes on in place.
    pub fn low(&self) -> bool {
        self.context_left.is_some_and(|left| left <= self.handoff_left)
    }
}

/// The facts for session `id` and its stop, from its status line report or its transcript, the
/// settings and the saved handoffs.
pub fn facts(id: &str, transcript: Option<&Path>, lead: bool, stop: &LimitStop) -> Facts {
    Facts {
        context_pct: crate::context::pct_of(id, transcript),
        context_left: crate::context::left_of(id, transcript),
        handoff_left: crate::usage_guard::handoff_left(),
        handoff: handoff_for(id, stop).map(|h| h.id),
        lead,
    }
}

/// Chooses how a stopped session goes on. Only a session whose context is nearly full starts
/// fresh from its handoff, and never the lead of a team. Every other session goes on in place.
pub fn choose(f: &Facts) -> How {
    match &f.handoff {
        Some(h) if f.low() && !f.lead => How::Fresh(h.clone()),
        Some(_) => How::Continue,
        None if f.low() => How::HandoffFirst,
        None => How::Continue,
    }
}

/// A saved Claude account that a fresh session can start on before the reset.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    /// The token's id, which `jazari resume --account` takes. Not a secret.
    pub id: String,
    pub name: String,
}

/// The account for a fresh session before the reset: the first saved account, in the order of use,
/// that the user's own sessions don't use and that can take work now. None while automatic
/// switching is off. Each entry: (id, name, used by the user's own sessions, can take work now).
pub fn pick_account(tokens: &[(String, String, bool, bool)], auto_switch: bool) -> Option<Account> {
    if !auto_switch {
        return None;
    }
    tokens.iter().find(|(id, _, mine, usable)| !mine && *usable && valid_id(id)).map(|(id, name, ..)| Account { id: id.clone(), name: name.clone() })
}

/// The choice for one stop, as the dashboard shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub stop: LimitStop,
    pub how: How,
    pub context_pct: Option<f64>,
    /// Only for a fresh session: the account that it starts on at once, before the reset.
    pub account: Option<Account>,
}

impl Plan {
    /// Whether the plan acts now, before the reset.
    pub fn now(&self) -> bool {
        self.account.is_some() && matches!(self.how, How::Fresh(_))
    }

    /// The event that records the plan for `session`.
    pub fn event(&self, session: &str, now: f64) -> Value {
        json!({
            "ts": now,
            "session_id": session,
            "hook_event_name": PLAN_EVENT,
            "window": self.stop.kind.key(),
            "resets_at": self.stop.resets_at,
            "how": self.how.key(),
            "handoff": self.how.handoff(),
            "context_pct": self.context_pct,
            "account": self.account.as_ref().map(|a| json!({ "id": a.id, "name": a.name })),
        })
    }

    /// The plan that a [`PLAN_EVENT`] line names. The stop's own time is not in the event, so
    /// `at` comes from the session's stop.
    pub fn from_event(ev: &Value, at: f64) -> Option<Plan> {
        let stop = LimitStop { at, ..LimitStop::from_event(ev, at)? };
        let how = match ev["how"].as_str()? {
            "continue" => How::Continue,
            "handoff_first" => How::HandoffFirst,
            "fresh" => How::Fresh(ev["handoff"].as_str().filter(|h| valid_id(h))?.to_string()),
            _ => return None,
        };
        let account = ev["account"]["id"].as_str().filter(|id| valid_id(id)).map(|id| Account { id: id.to_string(), name: ev["account"]["name"].as_str().unwrap_or(id).to_string() });
        Some(Plan { stop, how, context_pct: ev["context_pct"].as_f64(), account })
    }

    /// What jazari will do, for `name`: "continues api at 2:10pm". The time and the context come
    /// before the handoff's long id, so that a narrow screen still shows them.
    pub fn describe(&self, name: &str) -> String {
        let at = crate::model::fmt_reset(self.stop.resets_at);
        let ctx = self.context_pct.map(|p| format!(" (context {p:.0}%)")).unwrap_or_default();
        match &self.how {
            How::Continue => format!("continues {name} at {at}"),
            How::HandoffFirst => format!("continues {name} at {at} and asks it for a handoff first{ctx}"),
            How::Fresh(h) => match &self.account {
                Some(a) => format!("starts a fresh session for {name} now on {}{ctx} from {h}", a.name),
                None => format!("starts a fresh session for {name} at {at}{ctx} from {h}"),
            },
        }
    }
}

/// The plan that the dashboard shows for the session: none while "Resume after the reset" is off
/// (`on`), because jazari then does nothing after the reset.
pub fn shown(s: &crate::model::Session, on: bool) -> Option<&Plan> {
    s.resume_plan().filter(|_| on)
}

/// Whether "Resume after the reset" is on. The dashboard asks at each frame, so the setting is read
/// again at most every 2 seconds.
pub fn resume_on() -> bool {
    static CACHE: std::sync::Mutex<Option<(f64, bool)>> = std::sync::Mutex::new(None);
    let now = crate::now();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match *cache {
        Some((at, on)) if (0.0..2.0).contains(&(now - at)) => on,
        _ => {
            let on = crate::settings::usage_resume();
            *cache = Some((now, on));
            on
        }
    }
}

/// What became of a stop after its reset, for the dashboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// jazari woke the session.
    Continued,
    /// jazari started a new session from this handoff.
    Fresh(String),
    /// The user cancelled the plan.
    Cancelled,
}

/// A stop and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub stop: LimitStop,
    pub outcome: Outcome,
}

impl Done {
    /// The outcome that a `JazariUsageResumed` line names. None for an outcome that the dashboard
    /// does not show (`teammate`, `unreachable`).
    pub fn from_event(ev: &Value, stop: LimitStop) -> Option<Done> {
        let outcome = match ev["outcome"].as_str()? {
            "sent" => Outcome::Continued,
            "fresh" => Outcome::Fresh(ev["handoff"].as_str().filter(|h| valid_id(h))?.to_string()),
            "cancelled" => Outcome::Cancelled,
            _ => return None,
        };
        Some(Done { stop, outcome })
    }

    pub fn describe(&self) -> String {
        let at = crate::model::fmt_reset(self.stop.resets_at);
        match &self.outcome {
            Outcome::Continued => format!("resumed after the usage reset at {at}"),
            Outcome::Fresh(h) => format!("went on in a fresh session from {h} after the usage reset at {at}"),
            Outcome::Cancelled => format!("the plan for after the usage reset at {at} was cancelled"),
        }
    }
}

/// A handoff id as `jazari handoff` makes it: digits, letters and `-` only.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A saved handoff: its id and the folder that it was written for.
#[derive(Clone, Debug, PartialEq)]
pub struct Handoff {
    pub id: String,
    pub cwd: PathBuf,
}

/// The newest handoff in `dir` that `session` saved at `since` or later.
pub fn latest_handoff(dir: &Path, session: &str, since: f64) -> Option<Handoff> {
    // A handoff's id ends with the first 8 letters and digits of its session's id, so only those
    // files are read.
    let tail: String = session.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.ends_with(&format!("-{tail}.json"))))
        .filter_map(|e| serde_json::from_slice::<Value>(&std::fs::read(e.path()).ok()?).ok())
        .filter(|v| v["from_session"].as_str() == Some(session) && v["created"].as_f64().is_some_and(|c| c >= since))
        .filter_map(|v| {
            let id = v["id"].as_str().filter(|id| valid_id(id))?.to_string();
            Some((v["created"].as_f64()?, Handoff { id, cwd: PathBuf::from(v["cwd"].as_str()?) }))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, h)| h)
}

/// The handoff `id` in `dir`, when `session` saved it.
pub fn handoff_by_id(dir: &Path, session: &str, id: &str) -> Option<Handoff> {
    if !valid_id(id) {
        return None;
    }
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.json"))).ok()?).ok()?;
    (v["from_session"].as_str() == Some(session) && v["id"].as_str() == Some(id)).then(|| Handoff { id: id.to_string(), cwd: PathBuf::from(v["cwd"].as_str().unwrap_or_default()) })
}

/// The handoff that `session` saved for this stop, if any.
pub fn handoff_for(session: &str, stop: &LimitStop) -> Option<Handoff> {
    latest_handoff(&crate::handoff::dir(), session, stop.at - HANDOFF_SLACK_SECS)
}

/// Logs the plan for the dashboard.
pub fn log_plan(session: &str, plan: &Plan) {
    log_event(plan.event(session, crate::now()));
}

fn log_event(ev: Value) {
    if let Ok(mut line) = serde_json::to_vec(&ev) {
        line.push(b'\n');
        let _ = crate::hook::append(&crate::claude_data_dir(), &line);
    }
}

/// Another saved Claude account that a fresh session can start on now, before the reset.
pub fn usable_account() -> Option<Account> {
    crate::jazari::usable_other_account()
}

/// The command that starts the handoff `id` in the new terminal.
fn resume_argv(exe: &str, id: &str, account: Option<&str>) -> Vec<String> {
    let mut argv = vec![exe.to_string(), "resume".into(), id.to_string()];
    if let Some(a) = account.filter(|a| valid_id(a)) {
        argv.extend(["--account".into(), a.to_string()]);
    }
    argv
}

/// The arguments of the command that ends the old session once the new one is open.
fn close_args(session: &str) -> [&str; 4] {
    ["handoff", "close", "--session", session]
}

/// Starts a new session from the handoff in a new terminal, then ends the old session when
/// "Handoff ends old session" is on. With `account`, the new session runs on that saved Claude
/// account: its id goes on the command line, and `jazari resume` reads the token
/// itself. False when no terminal could be opened.
pub fn start_fresh(session: &str, handoff: &str, account: Option<&str>) -> bool {
    let Some(h) = handoff_by_id(&crate::handoff::dir(), session, handoff) else { return false };
    if !h.cwd.is_dir() {
        return false;
    }
    let short = &session[..session.len().min(8)];
    let on = account.map(|id| format!(" on the Claude account {id}")).unwrap_or_default();
    let a = crate::act::Action::new(crate::act::Kind::Launch, format!("handoff {}", h.id))
        .detail(format!("a fresh session at the usage limit{on}, in place of {short}"))
        .on_its_own(true);
    if crate::act::check(&a).is_err() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = exe.to_string_lossy().into_owned();
    let job = crate::terminal::Job {
        argv: resume_argv(&exe, &h.id, account),
        cwd: h.cwd.clone(),
        title: format!("jazari-{}", h.id),
    };
    let env = crate::terminal::Env::current();
    let platform = crate::terminal::Platform::current();
    let plans = crate::terminal::plans(&env, platform, &job, None, &crate::terminal::warp_dir(platform));
    let opened = match crate::terminal::open_now(&plans, &env) {
        Ok(o) => o,
        Err(errors) => {
            crate::act::record(&a, "failed", &errors.join("; "));
            return false;
        }
    };
    crate::act::record(&a, "done", "");
    // A new session in a detached tmux session is not on screen yet, so the old one stays, as
    // after `jazari handoff --open`.
    if crate::handoff::auto_close() && matches!(opened, crate::terminal::Opened::In(_)) {
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(close_args(session));
        let _ = crate::hook::detached(&mut cmd).spawn();
    }
    true
}

/// `jazari watch usage-guard --cancel <session>`: jazari does nothing for the session after the
/// reset. The session waits at its prompt until the user writes to it.
pub fn cancel(query: &str) -> anyhow::Result<String> {
    let sessions = crate::live::load_sessions(false);
    let found: Vec<&crate::model::Session> = sessions.values().filter(|s| s.id.starts_with(query) && s.waits_for_reset().is_some()).collect();
    let s = match found.as_slice() {
        [s] => *s,
        [] => anyhow::bail!("no session that starts with {query:?} waits for the usage reset"),
        _ => anyhow::bail!("{} sessions start with {query:?}; give more of the id", found.len()),
    };
    let stop = *s.waits_for_reset().expect("filtered above");
    cancel_stop(&s.id, &stop)?;
    Ok(format!("Cancelled: jazari does nothing for {} after the usage reset at {}.", s.project(), crate::model::fmt_reset(stop.resets_at)))
}

/// Records the cancel, so the watcher and the dashboard drop the plan.
pub fn cancel_stop(session: &str, stop: &LimitStop) -> anyhow::Result<()> {
    let a = crate::act::Action::new(crate::act::Kind::Setting, session).detail(format!("cancel the plan for after the usage reset ({})", stop.describe()));
    crate::act::run(&a, || {
        crate::usage_guard::log_resumed(session, stop, "cancelled", None);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage_guard::Kind;

    fn stop() -> LimitStop {
        LimitStop { kind: Kind::FiveHour, resets_at: 10_000.0, at: 5_000.0 }
    }

    #[test]
    fn the_choice_follows_the_context_left_and_the_handoff() {
        let h = Some("20261205-101010-abcd1234".to_string());
        let f = |left: Option<u64>, handoff: Option<String>, lead: bool| Facts { context_pct: None, context_left: left, handoff_left: 200_000, handoff, lead };
        let fresh = How::Fresh("20261205-101010-abcd1234".into());
        // The real limit stopped a session with plenty of context: it goes on in place.
        assert_eq!(choose(&f(Some(800_000), None, false)), How::Continue);
        assert_eq!(choose(&f(Some(800_000), h.clone(), false)), How::Continue, "a saved handoff stays a fallback");
        // The context is nearly full.
        assert_eq!(choose(&f(Some(150_000), h.clone(), false)), fresh);
        assert_eq!(choose(&f(Some(200_000), h.clone(), false)), fresh, "at the level counts");
        assert_eq!(choose(&f(Some(200_001), h.clone(), false)), How::Continue);
        assert_eq!(choose(&f(Some(150_000), None, false)), How::HandoffFirst);
        // The level comes from the settings.
        assert_eq!(choose(&Facts { handoff_left: 100_000, ..f(Some(150_000), h.clone(), false) }), How::Continue);
        assert_eq!(choose(&f(None, h.clone(), false)), How::Continue, "the context unknown");
        assert_eq!(choose(&f(Some(50_000), h, true)), How::Continue, "a team's lead goes on in place");
    }

    #[test]
    fn a_plan_goes_through_its_event_and_names_what_happens() {
        let plan = Plan { stop: stop(), how: How::Fresh("20261205-101010-abcd1234".into()), context_pct: Some(87.4), account: None };
        let ev = plan.event("s1", 6_000.0);
        assert_eq!(ev["hook_event_name"], PLAN_EVENT);
        assert_eq!(Plan::from_event(&ev, 5_000.0), Some(plan.clone()));
        let text = plan.describe("api");
        assert!(text.starts_with("starts a fresh session for api at ") && text.ends_with(" (context 87%) from 20261205-101010-abcd1234"), "{text}");
        let cont = Plan { how: How::Continue, ..plan.clone() };
        assert!(cont.describe("api").starts_with("continues api at "));
        assert!(Plan { how: How::HandoffFirst, ..plan.clone() }.describe("api").contains("asks it for a handoff first (context 87%)"));
        // On another account it starts now.
        let other = Plan { account: Some(Account { id: "work".into(), name: "Work".into() }), ..plan.clone() };
        assert_eq!(Plan::from_event(&other.event("s1", 6_000.0), 5_000.0), Some(other.clone()));
        assert!(other.now() && !plan.now() && !Plan { how: How::Continue, ..other.clone() }.now());
        assert_eq!(other.describe("api"), "starts a fresh session for api now on Work (context 87%) from 20261205-101010-abcd1234");
        // A handoff id that could be a path or a flag is refused.
        let mut bad = ev.clone();
        bad["handoff"] = json!("../x");
        assert_eq!(Plan::from_event(&bad, 5_000.0), None);
    }

    #[test]
    fn the_fresh_session_starts_with_resume_and_the_old_one_ends_with_handoff_close() {
        assert_eq!(resume_argv("/opt/jazari", "20261205-101010-abcd1234", None), ["/opt/jazari", "resume", "20261205-101010-abcd1234"]);
        assert_eq!(resume_argv("/opt/jazari", "h1", Some("work")), ["/opt/jazari", "resume", "h1", "--account", "work"]);
        assert_eq!(resume_argv("/opt/jazari", "h1", Some("../x")), ["/opt/jazari", "resume", "h1"], "an account id that is not plain is dropped");
        assert_eq!(close_args("s1"), ["handoff", "close", "--session", "s1"]);
    }

    #[test]
    fn another_account_counts_only_with_switching_on_and_never_the_users_own() {
        let t = |id: &str, mine, usable| (id.to_string(), format!("{id} name"), mine, usable);
        let tokens = [t("default", true, true), t("spent", false, false), t("work", false, true), t("later", false, true)];
        assert_eq!(pick_account(&tokens, true), Some(Account { id: "work".into(), name: "work name".into() }), "the first usable one in the order of use");
        assert_eq!(pick_account(&tokens, false), None, "automatic switching off");
        assert_eq!(pick_account(&tokens[..2], true), None, "only the user's own account, and one at its limit");
    }

    #[test]
    fn an_outcome_names_what_happened() {
        let ev = |o: &str| json!({"outcome": o, "handoff": "20261205-101010-abcd1234"});
        assert_eq!(Done::from_event(&ev("sent"), stop()).map(|d| d.outcome), Some(Outcome::Continued));
        assert_eq!(Done::from_event(&ev("fresh"), stop()).map(|d| d.outcome), Some(Outcome::Fresh("20261205-101010-abcd1234".into())));
        assert_eq!(Done::from_event(&ev("cancelled"), stop()).map(|d| d.outcome), Some(Outcome::Cancelled));
        assert_eq!(Done::from_event(&ev("teammate"), stop()), None);
        assert!(Done::from_event(&ev("fresh"), stop()).unwrap().describe().starts_with("went on in a fresh session from 20261205-101010-abcd1234"));
    }

    #[test]
    fn the_handoff_is_the_newest_one_the_session_saved_for_this_stop() {
        let dir = std::env::temp_dir().join(format!("jazari-after-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let session = "abcd1234-0000-1111";
        let save = |id: &str, from: &str, created: f64| {
            let r = json!({"id": id, "created": created, "cwd": "/w", "from_session": from, "prompt": "Goal: x"});
            std::fs::write(dir.join(format!("{id}.json")), r.to_string()).unwrap();
        };
        save("20261205-090000-abcd1234", session, 1_000.0);
        save("20261205-100000-abcd1234", session, 4_900.0);
        save("20261205-110000-abcd1234", "abcd1234-other", 6_000.0);
        save("20261205-120000-ffff0000", "ffff0000-x", 7_000.0);
        let got = latest_handoff(&dir, session, 4_400.0).unwrap();
        assert_eq!((got.id.as_str(), got.cwd), ("20261205-100000-abcd1234", PathBuf::from("/w")), "another session with the same start is skipped");
        assert_eq!(latest_handoff(&dir, session, 5_000.0), None, "older than the stop");
        assert_eq!(latest_handoff(&dir.join("none"), session, 0.0), None);
        // The planned handoff is found by its id, also when a newer one exists.
        assert_eq!(handoff_by_id(&dir, session, "20261205-090000-abcd1234").map(|h| h.id), Some("20261205-090000-abcd1234".to_string()));
        assert_eq!(handoff_by_id(&dir, "ffff0000-x", "20261205-090000-abcd1234"), None, "another session's handoff");
        assert_eq!(handoff_by_id(&dir, session, "../20261205-090000-abcd1234"), None);
        // A handoff saved with no session, or in another session's name, never starts a fresh session.
        std::fs::write(dir.join("20261205-130000.json"), json!({"id": "20261205-130000", "created": 6_000.0, "cwd": "/w", "from_session": null, "prompt": "x"}).to_string()).unwrap();
        assert_eq!(handoff_by_id(&dir, session, "20261205-130000"), None, "no recorded session");
        assert_eq!(handoff_by_id(&dir, session, "20261205-110000-abcd1234"), None, "recorded for another session with the same start");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
