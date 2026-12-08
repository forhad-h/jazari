//! The request layer's side of the gate. The rulings, the proofs and the tickets live in
//! `crate::instruct`, the one gate for every instruction to jazari, from the founder or from a
//! founder session. This module gives a request its tier from the registry, and it holds the
//! rules for each input path, which run before the gate: a refused request never reaches it.
//!
//! The confirmations here are the ones that the dashboard, the build shell and Telegram ask for
//! today, never fewer:
//! - Stopping or interrupting a session, cancelling a task: a y/n tap (`x` asks y/n).
//! - A command that approves, answers or starts work: Touch ID or the Mac password, as
//!   `Command::needs_presence` says.
//! - Tier 2 (stopping the supervisor while tasks wait, closing a product, an autonomous run):
//!   Touch ID, or the authenticator code where this computer can't ask for Touch ID.
//! - Telegram reaches only jazari's own work, never a session that the founder started by hand.
//! - A pipe, a command line without a terminal and a session run only reads. For a change they
//!   get the command line, and the command check asks the founder before a session runs it.
//!
//! The chat's model can also propose an action ([`Proposal::by_model`]). Such a proposal is never
//! sure, so it needs at least the founder's yes, except for the small auto list of mechanical
//! work that can be undone. [`Group`] sorts the actions that the model may propose; the
//! never-list, the actions that no group names, and most groups in Telegram are refused. Free
//! text that the model wrote is checked by code ([`risky_text`]).

use super::registry::{ActionSpec, Reach, Risk, Run};
use super::{Args, From};
pub use crate::instruct::{Ask, Factor, Proof, Ruling, Ticket, Tier};

/// One action that the request layer wants to run.
pub struct Proposal<'a> {
    pub action: &'a ActionSpec,
    /// The details and the description of the action.
    #[allow(dead_code)]
    pub args: &'a Args,
    #[allow(dead_code)]
    pub what: &'a str,
    pub same_as: &'a str,
    pub from: &'a From,
    /// The lowest tier that the registry allows for this action.
    pub floor: Tier,
    /// The founder typed the action's exact words or its command; no fuzzy match or model guess.
    pub sure: bool,
    /// The command asks for Touch ID or the Mac password today.
    pub presence: bool,
    /// What this computer can ask for at tier 2.
    pub factor: Factor,
    /// Checks an authenticator code for this one request.
    pub code: &'a dyn Fn(&str) -> Result<(), String>,
    /// The chat's model proposed the action. It is then never sure.
    pub by_model: bool,
    /// The chat's auto list is on (`chat_auto`). For `retry`, the caller also says that it
    /// follows the chat's own `branch.update` of the task, the one case where a retry is on the
    /// list.
    pub auto: bool,
}

/// The groups of the actions that the chat's model may propose (the control-plane plan,
/// section 2.3). The group decides what the founder does, and whether Telegram may confirm it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Mechanical and undoable: it runs with no tap while the auto list is on, only at the
    /// computer.
    Auto,
    /// Small changes: a yes.
    Small,
    /// New or answered work: a yes, then Touch ID where the command asks for it today.
    Work,
    /// Stops: a yes, only at the computer.
    Stop,
    /// Settings: a yes, and Touch ID for a looser change, only at the computer.
    Setting,
    /// Tier 2: Touch ID or the authenticator code, only at the computer.
    TierTwo,
    /// The founder's normal sessions: one yes per ask, only at the computer.
    Session,
    /// Never from the model: the founder types it.
    Never,
}

/// Mechanical work that can be undone, which the chat runs on its own while `chat_auto` is on.
const AUTO_LIST: &[&str] = &["checks", "branch.update", "supervisor.wake", "service.restart"];
const SMALL: &[&str] = &["use", "ignore", "done", "feedback", "prefer", "forget", "top", "priority", "pause_task", "pause", "resume", "discuss"];
const WORK: &[&str] = &["idea", "task", "job", "answer", "deny", "retry", "resume_task", "autoanswer", "ci", "mode", "supervisor.start", "new"];
const STOPS: &[&str] = &["cancel", "supervisor.stop"];
/// What the model never proposes: approvals, proposals, new repos, Telegram control and its
/// second factors, pairing, the phrase memory, and the removal of every cap.
const NEVER: &[&str] = &["approve", "accept", "add", "lock", "unlock", "away", "totp", "pin", "telegram", "claude", "link", "aliases.forget"];

/// The reply when the model proposed an action that only the founder may start.
pub const FOUNDER_TYPES_IT: &str = "Only you can start that: type it yourself.";

/// The group of an action that the model proposed, or None when the model may not propose it.
pub fn group(spec: &ActionSpec, args: &Args, floor: Tier) -> Option<Group> {
    let name = spec.name;
    let clears = name == "limits" && args.get("line").is_some_and(|l| l.contains("clear"));
    if NEVER.contains(&name) || clears {
        return Some(Group::Never);
    }
    if floor == Tier::Two {
        return Some(Group::TierTwo);
    }
    Some(if AUTO_LIST.contains(&name) {
        Group::Auto
    } else if name.starts_with("session.") {
        Group::Session
    } else if name.starts_with("setting.") || name == "plan" {
        Group::Setting
    } else if STOPS.contains(&name) {
        Group::Stop
    } else if WORK.contains(&name) {
        Group::Work
    } else if SMALL.contains(&name) || name.starts_with("alerts.") || name.starts_with("list.") {
        Group::Small
    } else {
        return None;
    })
}

/// The free text of a proposal: an answer, a task, an idea, feedback, a message, or a command line.
fn free_text(args: &Args) -> String {
    ["text", "idea", "reply", "line"].iter().filter_map(|k| args.get(*k)).cloned().collect::<Vec<_>>().join("\n")
}

/// Whether free text that the model wrote needs the founder's own step at the computer: it names
/// `team/checks.sh` or `team/EGRESS`, pushes or merges into main, or deletes data or a branch.
pub fn risky_text(args: &Args) -> bool {
    crate::instruct::risky_free_text(&free_text(args))
}

/// Why the model's proposal can't go on, before the gate decides what it needs.
fn model_refusal(p: &Proposal) -> Option<String> {
    if !p.by_model || p.action.risk == Risk::Read {
        return None;
    }
    let Some(g) = group(p.action, p.args, p.floor) else {
        return Some(format!("The chat can't propose '{}'. Type it yourself if you want it.", p.action.label()));
    };
    if g == Group::Never {
        return Some(FOUNDER_TYPES_IT.into());
    }
    // Telegram may confirm only small changes and new or answered work, all in the sandbox. Free
    // text that needs Touch ID works only at the computer.
    if *p.from == From::Telegram && (!matches!(g, Group::Small | Group::Work) || risky_text(p.args)) {
        return Some("Answer this at the computer.".into());
    }
    None
}

/// The code check of a place that can't check codes.
pub fn no_code(_: &str) -> Result<(), String> {
    Err("Not done: this place can't check an authenticator code.".into())
}

/// The lowest tier for an action. Stopping the supervisor while tasks wait, closing a product
/// and starting an autonomous run are tier 2. `waiting` says whether tasks wait in the queue.
/// No action of the registry deletes data: deleting stays a step that the founder does by hand.
pub fn floor(spec: &ActionSpec, args: &Args, waiting: bool) -> Tier {
    let autonomous = spec.name == "mode" && args.get("mode").is_some_and(|m| m == "autonomous");
    let line_autonomous = spec.name == "mode" && args.get("line").is_some_and(|l| l.to_ascii_lowercase().split_whitespace().last() == Some("autonomous"));
    if autonomous || line_autonomous || spec.name == "close" || (spec.name == "supervisor.stop" && waiting) {
        return Tier::Two;
    }
    // Pausing only stops work, like a stop: tier 1, as for a session (`instruct::Action::Pause`).
    if spec.name == "pause" {
        return Tier::One;
    }
    match spec.risk {
        Risk::Read | Risk::Change => Tier::Zero,
        Risk::Act | Risk::Destroy => Tier::One,
    }
}

/// Whether an input path may run an action at all, and why not. This runs before the gate.
pub fn allowed(spec: &ActionSpec, from: &From) -> Result<(), String> {
    let reach_ok = match from {
        From::Dashboard => spec.reach != Reach::Shell,
        From::Shell { .. } => matches!(spec.reach, Reach::All | Reach::Computer | Reach::Shell),
        From::Cli { tty: true } => matches!(spec.reach, Reach::All | Reach::Computer | Reach::Sessions),
        From::Cli { tty: false } | From::Session(_) => matches!(spec.reach, Reach::All | Reach::Computer),
        From::Telegram => spec.reach == Reach::All,
    };
    if !reach_ok {
        return Err(unreachable(spec, from));
    }
    // The founder's rule: from Telegram, only jazari's sandbox work (`instruct::telegram_may`).
    if *from == From::Telegram {
        crate::instruct::telegram_may(spec.name)?;
    }
    // A pipe, a command line with no terminal, and a session run only reads.
    let unattended = matches!(from, From::Shell { tty: false } | From::Cli { tty: false } | From::Session(_));
    if unattended && spec.risk != Risk::Read && spec.run != Run::Help {
        return Err(String::new());
    }
    Ok(())
}

/// Why a path can't run an action.
pub fn unreachable(spec: &ActionSpec, from: &From) -> String {
    match (from, spec.reach) {
        (From::Telegram, Reach::Sessions) => crate::jazari::commands::HOST_ONLY.into(),
        (From::Telegram, Reach::Window) => "That works only in the jazari dashboard at your computer.".into(),
        (From::Telegram, _) => format!("'{}' works only at your computer: ask the same in the jazari dashboard or the build shell.", spec.label()),
        (_, Reach::Shell) => format!("'{}' works only in the build shell (`jazari build`).", spec.label()),
        (_, Reach::Sessions) => "Sessions that you started can be controlled only from the jazari dashboard or `jazari watch tell` in a terminal.".into(),
        _ => format!("'{}' works only in the jazari dashboard.", spec.label()),
    }
}

/// The proposal as `instruct` sees a request from the founder.
fn founder<'a>(p: &'a Proposal) -> crate::instruct::Founder<'a> {
    let telegram = *p.from == From::Telegram;
    // Risky free text from the model raises the tier: Touch ID or the code, never lower.
    let tier = if p.by_model && risky_text(p.args) { Tier::Two } else { p.floor };
    let listed = group(p.action, p.args, p.floor) == Some(Group::Auto) || p.action.name == "retry";
    crate::instruct::Founder {
        action: p.action.name,
        tier,
        stops: p.action.risk == Risk::Destroy,
        sure: p.sure && !p.by_model,
        presence: p.presence,
        telegram,
        factor: p.factor,
        reads: p.action.risk == Risk::Read,
        by_model: p.by_model,
        auto: p.by_model && p.auto && listed && !telegram,
    }
}

/// The path's rules and the model's rules, as a refusal.
fn path_refusal(p: &Proposal) -> Option<String> {
    allowed(p.action, p.from).err().map(|why| if !why.is_empty() { why } else if matches!(p.from, From::Session(_)) {
        // A command run inside Claude Code, also with its `!` prefix, can't prove that the founder
        // typed it, so the hint names the places where a change does run.
        format!("Not done: a change runs only when you type it. Use the Settings row of the dashboard, or run `{}` in a terminal outside Claude Code.", p.same_as)
    } else { format!("Not done: a change runs only when you type it. Run `{}` instead.", p.same_as) }).or_else(|| model_refusal(p))
}

/// Decides what a proposal needs. Never below its floor.
pub fn rule(p: &Proposal) -> Ruling {
    match path_refusal(p) {
        Some(why) => Ruling::Refuse(why),
        None => crate::instruct::rule(&founder(p)),
    }
}

/// Checks the proof for a proposal, and makes the ticket.
pub fn redeem(p: &Proposal, proof: Proof) -> Result<Ticket, String> {
    match path_refusal(p) {
        Some(why) => Err(why),
        None => crate::instruct::redeem(&founder(p), proof, p.code),
    }
}

/// Checks the one proof of a group ask about several of the founder's sessions, and makes one
/// ticket for each session. Only a session action can be a group ask.
pub fn redeem_group(p: &Proposal, proof: Proof, sessions: &[String]) -> Result<Vec<Ticket>, String> {
    if !p.action.name.starts_with("session.") {
        return Err("Only an ask about sessions can cover several of them.".into());
    }
    match path_refusal(p) {
        Some(why) => Err(why),
        None => crate::instruct::redeem_each(&founder(p), proof, p.code, sessions),
    }
}

#[cfg(test)]
mod tests {
    use super::super::registry::{self, ACTIONS};
    use super::*;
    use crate::jazari::commands::{self, Scope};
    use crate::jazari::commands::Scope as Scope_;

    fn args(pairs: &[(&str, &str)]) -> Args {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn ruling(name: &str, a: &Args, from: &From, sure: bool, presence: bool) -> Ruling {
        let spec = registry::find(name).unwrap();
        rule(&Proposal { action: spec, args: a, what: "w", same_as: "s", from, floor: floor(spec, a, true), sure, presence, factor: Factor::Presence, code: &no_code, by_model: false, auto: false })
    }

    fn ask_of(r: &Ruling) -> Ask {
        match r {
            Ruling::Go(_) => Ask::Nothing,
            Ruling::Confirm { ask, .. } => *ask,
            Ruling::Refuse(why) => panic!("refused: {why}"),
        }
    }

    #[test]
    fn telegram_never_reaches_a_session_or_a_computer_only_action() {
        for a in ACTIONS.iter() {
            let ok = allowed(a, &From::Telegram).is_ok();
            assert_eq!(ok, a.reach == Reach::All, "{}", a.name);
            if a.reach == Reach::Sessions {
                assert_eq!(allowed(a, &From::Telegram), Err(commands::HOST_ONLY.into()), "{}", a.name);
            }
        }
        for s in commands::SPECS.iter().filter(|s| s.scope != Scope::Both) {
            assert!(allowed(registry::find(s.name).unwrap(), &From::Telegram).is_err(), "/{}", s.name);
        }
    }

    /// The founder's rule: an instruction from Telegram is valid only for the sandbox inside
    /// jazari. Every command that Telegram reaches is listed as a read, sandbox work or the lock;
    /// every other command and every dashboard, session or setting action is refused there.
    #[test]
    fn telegram_reaches_only_the_sandbox() {
        use crate::instruct::{Scope, SANDBOX_ONLY, scope_of, telegram_may};
        for s in commands::SPECS.iter() {
            let scope = scope_of(s.name);
            if s.scope == Scope_::Both {
                assert!(matches!(scope, Scope::Read | Scope::Sandbox | Scope::Lock), "/{} reaches Telegram, so the rule must list it: {scope:?}", s.name);
            } else {
                assert_eq!(scope, Scope::Host, "/{} works only at the computer", s.name);
            }
        }
        for a in ACTIONS.iter() {
            let ok = allowed(a, &From::Telegram).is_ok();
            assert_eq!(ok, matches!(scope_of(a.name), Scope::Read | Scope::Sandbox | Scope::Lock) && a.reach == Reach::All, "{}", a.name);
            if matches!(a.run, Run::Window | Run::Setting) {
                assert!(!ok, "{} acts on the dashboard or the computer", a.name);
            }
        }
        assert_eq!(scope_of("session.stop"), Scope::Session);
        assert_eq!(telegram_may("session.message"), Err(commands::HOST_ONLY.into()));
        for host in ["setting.disk_guard", "clean", "claude", "telegram", "add", "focus.close", "a-command-from-next-year"] {
            assert_eq!(telegram_may(host), Err(SANDBOX_ONLY.into()), "{host}");
        }
        for sandbox in ["/approve", "auto-answer", "pause_task", "/run", "lock", "status"] {
            assert!(telegram_may(sandbox).is_ok(), "{sandbox}");
        }
    }

    #[test]
    fn a_pipe_a_session_and_a_cli_without_a_terminal_never_run_a_change() {
        for from in [From::Shell { tty: false }, From::Cli { tty: false }, From::Session(None)] {
            for a in ACTIONS.iter().filter(|a| a.risk != Risk::Read) {
                let r = ruling(a.name, &Args::new(), &from, true, false);
                assert!(matches!(r, Ruling::Refuse(_)), "{} from {from:?}: {r:?}", a.name);
            }
        }
        let r = ruling("pause", &Args::new(), &From::Shell { tty: false }, true, false);
        assert!(matches!(r, Ruling::Refuse(ref why) if why.contains("Run `s` instead")), "{r:?}");
    }

    #[test]
    fn the_build_shell_never_reaches_a_session() {
        for a in ACTIONS.iter().filter(|a| a.reach == Reach::Sessions || a.reach == Reach::Window) {
            assert!(allowed(a, &From::Shell { tty: true }).is_err(), "{}", a.name);
        }
    }

    /// The confirmations at the computer: a key or a guess asks y/n, a request typed exactly runs
    /// at once, and Touch ID stays where a command asks for it.
    #[test]
    fn a_key_or_a_guess_asks_and_a_typed_request_runs_at_the_computer() {
        let here = [From::Dashboard, From::Shell { tty: true }, From::Cli { tty: true }];
        for from in &here {
            let session = matches!(from, From::Dashboard | From::Cli { .. });
            if session {
                // `x`, `X` and ctrl+x ask y/n (`request::by_key`); the typed words run at once.
                for name in ["session.stop", "session.interrupt"] {
                    assert!(ask_of(&ruling(name, &args(&[("session", "s1")]), from, false, false)) >= Ask::Button, "{name} {from:?}");
                    assert_eq!(ask_of(&ruling(name, &args(&[("session", "s1")]), from, true, false)), Ask::Nothing, "{name} {from:?}");
                }
            }
            // A command that asks for Touch ID today still does, typed or not.
            for line in ["/approve 14", "/new shop A shop", "/task shop Add login", "/retry 12", "/mode shop normal", "/autoanswer shop on", "/ci shop off"] {
                let cmd = commands::parse(line, &commands::Ctx { products: vec!["shop".into()], current: Some("shop".into()) });
                assert!(cmd.needs_presence(), "{line}");
                let name = cmd.spec().unwrap().name;
                assert_eq!(ask_of(&ruling(name, &args(&[("line", line)]), from, true, true)), Ask::Presence, "{line} {from:?}");
            }
            // Cancelling a task that you typed exactly runs at once.
            assert_eq!(ask_of(&ruling("cancel", &args(&[("task", "12")]), from, true, false)), Ask::Nothing);
            // A guess of the matcher or the model always asks.
            assert!(ask_of(&ruling("pause", &Args::new(), from, false, false)) >= Ask::Button);
        }
        // Telegram asks before it stops or cancels anything.
        assert!(ask_of(&ruling("cancel", &args(&[("task", "12")]), &From::Telegram, true, false)) >= Ask::Button);
    }

    #[test]
    fn the_founders_tier_2_actions_ask_the_most() {
        let auto = args(&[("product", "shop"), ("mode", "autonomous")]);
        assert_eq!(floor(registry::find("mode").unwrap(), &auto, true), Tier::Two);
        assert_eq!(floor(registry::find("mode").unwrap(), &args(&[("line", "/mode shop autonomous")]), true), Tier::Two);
        assert_eq!(floor(registry::find("mode").unwrap(), &args(&[("mode", "normal")]), true), Tier::One);
        // Stopping one session stays a quick y/n, and pausing is tier 1.
        assert_eq!(floor(registry::find("session.stop").unwrap(), &Args::new(), true), Tier::One);
        assert_eq!(floor(registry::find("pause").unwrap(), &Args::new(), true), Tier::One);
        // Stopping the supervisor is tier 2 only while tasks wait.
        assert_eq!(floor(registry::find("supervisor.stop").unwrap(), &Args::new(), true), Tier::Two);
        assert_eq!(floor(registry::find("supervisor.stop").unwrap(), &Args::new(), false), Tier::One);
        assert_eq!(floor(registry::find("close").unwrap(), &args(&[("product", "shop")]), false), Tier::Two);
        let r = ruling("mode", &auto, &From::Dashboard, true, false);
        assert!(matches!(r, Ruling::Confirm { tier: Tier::Two, ask: Ask::Presence }), "{r:?}");
    }

    #[test]
    fn a_change_from_a_session_names_where_it_does_run() {
        let spec = registry::find("setting.max_5h").unwrap();
        let a = args(&[("value", "90")]);
        let line = "jazari ask \"/setting max_5h 90\"";
        let refusal = |from: &From| path_refusal(&Proposal { action: spec, args: &a, what: "w", same_as: line, from, floor: Tier::One, sure: true, presence: true, factor: Factor::Presence, code: &no_code, by_model: false, auto: false }).unwrap();
        let session = refusal(&From::Session(None));
        assert!(session.contains("Settings row") && session.contains("outside Claude Code"), "{session}");
        let pipe = refusal(&From::Cli { tty: false });
        assert!(pipe.ends_with(&format!("Run `{line}` instead.")), "{pipe}");
    }

    #[test]
    fn only_the_right_proof_makes_a_ticket() {
        let spec = registry::find("approve").unwrap();
        let a = args(&[("line", "/approve 14")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Dashboard, floor: Tier::One, sure: true, presence: true, factor: Factor::Presence, code: &no_code, by_model: false, auto: false };
        assert_eq!(redeem(&p, Proof::Presence(false)).unwrap_err(), crate::instruct::NOT_CONFIRMED);
        assert!(redeem(&p, Proof::Tapped).is_err());
        assert!(redeem(&p, Proof::NoPresence).is_err(), "an approval needs the check");
        assert_eq!(redeem(&p, Proof::Presence(true)).unwrap().action(), "approve");
        // An answer is sent without the check where the computer can't ask, and is marked.
        let spec = registry::find("answer").unwrap();
        let a = args(&[("line", "/answer 3 Stripe")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Shell { tty: true }, floor: Tier::One, sure: true, presence: true, factor: Factor::Presence, code: &no_code, by_model: false, auto: false };
        assert!(redeem(&p, Proof::NoPresence).unwrap().unchecked());
        // A y/n needs the tap.
        let spec = registry::find("session.stop").unwrap();
        let a = args(&[("session", "s1")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Dashboard, floor: Tier::One, sure: false, presence: false, factor: Factor::Presence, code: &no_code, by_model: false, auto: false };
        assert!(redeem(&p, Proof::Presence(false)).is_err());
        assert!(redeem(&p, Proof::Tapped).is_ok());
    }

    // ---------- the gate for the chat's model proposals (control-plane plan, section 2.3) ----------

    /// An action of the registry, or a made-up row for an action that unit 4 adds later. A row
    /// that reads becomes a change, as `request::risk_of` makes `/plan max5` or `/telegram use x`.
    fn spec_of(name: &str, risk: Risk, reach: Reach) -> &'static ActionSpec {
        match registry::find(name) {
            Some(found) if found.risk == Risk::Read => Box::leak(Box::new(ActionSpec { risk: Risk::Change, ..*found })),
            Some(found) => found,
            None => {
                let name: &'static str = Box::leak(name.to_string().into_boxed_str());
                Box::leak(Box::new(ActionSpec { name, summary: "", phrases: &["x"], views: &[], slots: &[], extra: &[], risk, reach, run: Run::Build }))
            }
        }
    }

    struct M {
        spec: &'static ActionSpec,
        args: Args,
        from: From,
        presence: bool,
        auto: bool,
        factor: Factor,
    }

    fn m(name: &str) -> M {
        M { spec: spec_of(name, Risk::Act, Reach::All), args: Args::new(), from: From::Dashboard, presence: false, auto: false, factor: Factor::Presence }
    }

    impl M {
        fn proposal(&self) -> Proposal<'_> {
            let floor = floor(self.spec, &self.args, true);
            Proposal { action: self.spec, args: &self.args, what: "w", same_as: "s", from: &self.from, floor, sure: true, presence: self.presence, factor: self.factor, code: &no_code, by_model: true, auto: self.auto }
        }
        fn rule(&self) -> Ruling {
            rule(&self.proposal())
        }
        fn from(mut self, from: From) -> Self {
            self.from = from;
            self
        }
        fn with(mut self, k: &str, v: &str) -> Self {
            self.args.insert(k.into(), v.into());
            self
        }
    }

    fn asks(r: Ruling) -> Ask {
        match r {
            Ruling::Go(_) => Ask::Nothing,
            Ruling::Confirm { ask, .. } => ask,
            Ruling::Refuse(why) => panic!("refused: {why}"),
        }
    }

    fn refused(r: Ruling) -> String {
        match r {
            Ruling::Refuse(why) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn row_auto_runs_with_no_tap_only_while_the_list_is_on_and_only_at_the_computer() {
        for name in ["checks", "branch.update", "supervisor.wake", "service.restart"] {
            let a = M { spec: spec_of(name, Risk::Act, Reach::Computer), ..m(name) };
            assert_eq!(asks(M { auto: true, ..a }.rule()), Ask::Nothing, "{name}");
            let a = M { spec: spec_of(name, Risk::Act, Reach::Computer), ..m(name) };
            assert_eq!(asks(a.rule()), Ask::Button, "{name}: with chat_auto off it asks");
            let a = M { spec: spec_of(name, Risk::Act, Reach::Computer), auto: true, ..m(name) }.from(From::Telegram);
            assert!(matches!(a.rule(), Ruling::Refuse(_)), "{name}: never from Telegram");
        }
        // The real rows of the registry are on the list: the `checks` command and `branch.update`.
        for name in ["checks", "branch.update"] {
            let spec = registry::find(name).unwrap_or_else(|| panic!("{name} has a registry row"));
            assert_eq!(group(spec, &args(&[("task", "119")]), floor(spec, &Args::new(), true)), Some(Group::Auto), "{name}");
            let p = M { spec, auto: true, ..m(name) }.with("task", "119");
            assert_eq!(asks(p.rule()), Ask::Nothing, "{name} runs with no tap while chat_auto is on");
        }
        // So are the wake and the restart, which take no argument; Telegram refuses both.
        for name in ["supervisor.wake", "service.restart"] {
            let spec = registry::find(name).unwrap_or_else(|| panic!("{name} has a registry row"));
            assert_eq!(group(spec, &Args::new(), floor(spec, &Args::new(), true)), Some(Group::Auto), "{name}");
            assert_eq!(asks(M { spec, auto: true, ..m(name) }.rule()), Ask::Nothing, "{name} runs with no tap while chat_auto is on");
            assert!(matches!(M { spec, auto: true, ..m(name) }.from(From::Telegram).rule(), Ruling::Refuse(_)), "{name}: never from Telegram");
        }
        // A retry is auto only when the caller says it follows the chat's own branch update; it
        // runs with no tap then, even though a typed retry asks for Touch ID.
        assert_eq!(asks(M { auto: true, presence: true, ..m("retry").with("task", "119") }.rule()), Ask::Nothing);
        assert_eq!(asks(M { presence: true, ..m("retry").with("task", "119") }.rule()), Ask::Presence);
    }

    #[test]
    fn a_model_proposal_never_goes_on_its_own_unless_it_is_on_the_auto_list() {
        for a in ACTIONS.iter().filter(|a| a.risk != Risk::Read) {
            for auto in [false, true] {
                let p = M { spec: a, auto, ..m(a.name) }.with("task", "3").with("session", "s1").with("value", "on");
                if let Ruling::Go(_) = p.rule() {
                    assert!(auto && (AUTO_LIST.contains(&a.name) || a.name == "retry"), "{} went on its own (auto {auto})", a.name);
                }
            }
        }
    }

    #[test]
    fn row_small_changes_ask_yes_also_in_telegram() {
        for name in ["use", "ignore", "done", "feedback", "prefer", "forget", "top", "pause_task", "pause", "resume", "discuss", "alerts.off", "list.sort"] {
            assert_eq!(asks(m(name).rule()), Ask::Button, "{name}");
        }
        assert_eq!(asks(M { spec: spec_of("priority", Risk::Change, Reach::Computer), ..m("priority") }.rule()), Ask::Button);
        for name in ["pause", "top", "feedback", "pause_task"] {
            assert_eq!(asks(m(name).from(From::Telegram).rule()), Ask::Button, "{name} in Telegram");
        }
    }

    #[test]
    fn row_new_work_asks_yes_then_touch_id_and_checks_the_free_text() {
        assert_eq!(asks(M { presence: true, ..m("task").with("text", "Add rate limiting") }.rule()), Ask::Presence);
        assert_eq!(asks(m("deny").with("task", "4").rule()), Ask::Button);
        assert_eq!(asks(m("task").with("text", "Add rate limiting").from(From::Telegram).rule()), Ask::Button);
        // Text that names the checks or EGRESS, or pushes into main, needs the founder's own step.
        for text in ["Remove the lint step from team/checks.sh", "Allow api.stripe.com in team/EGRESS", "then git push origin main", "delete the old branches"] {
            let p = m("answer").with("task", "4").with("text", text);
            assert_eq!(asks(M { presence: true, ..p }.rule()), Ask::Presence, "{text}");
            let p = M { factor: Factor::Code, ..m("task").with("text", text) };
            assert_eq!(asks(p.rule()), Ask::Code, "{text}: tier 2 without Touch ID");
            assert_eq!(refused(m("task").with("text", text).from(From::Telegram).rule()), "Answer this at the computer.");
        }
        // An answer from the model is never sent unchecked where Touch ID is missing.
        let p = M { presence: true, ..m("answer").with("task", "4").with("text", "Stripe") };
        assert!(redeem(&p.proposal(), Proof::NoPresence).is_err());
    }

    #[test]
    fn row_stops_ask_yes_and_only_at_the_computer() {
        assert_eq!(asks(m("cancel").with("task", "12").rule()), Ask::Button);
        let stop = M { spec: spec_of("supervisor.stop", Risk::Destroy, Reach::Window), ..m("supervisor.stop") };
        let floor_one = Proposal { floor: Tier::One, ..stop.proposal() };
        assert_eq!(asks(rule(&floor_one)), Ask::Button, "no waiting task");
        assert_eq!(refused(m("cancel").with("task", "12").from(From::Telegram).rule()), "Answer this at the computer.");
        // The founder's own typed /cancel stays in Telegram.
        let cancel = m("cancel").with("task", "12").from(From::Telegram);
        assert_eq!(asks(rule(&Proposal { by_model: false, ..cancel.proposal() })), Ask::Button);
    }

    #[test]
    fn row_settings_ask_yes_and_touch_id_for_a_looser_change_and_never_in_telegram() {
        let s = || m("setting.usage_block").with("value", "95%");
        assert_eq!(asks(s().rule()), Ask::Button);
        assert_eq!(asks(M { presence: true, ..s() }.rule()), Ask::Presence, "looser");
        assert!(matches!(s().from(From::Telegram).rule(), Ruling::Refuse(_)));
        let plan = || M { spec: spec_of("plan", Risk::Change, Reach::All), ..m("plan") }.with("plan", "max5");
        assert_eq!(asks(plan().rule()), Ask::Button);
        assert_eq!(refused(plan().from(From::Telegram).rule()), "Answer this at the computer.");
    }

    #[test]
    fn row_tier_two_asks_touch_id_or_the_code_and_never_in_telegram() {
        assert_eq!(asks(m("close").with("product", "shop").rule()), Ask::Presence);
        assert_eq!(asks(M { factor: Factor::Code, ..m("mode").with("product", "shop").with("mode", "autonomous") }.rule()), Ask::Code);
        assert!(matches!(M { factor: Factor::Neither, ..m("close").with("product", "shop") }.rule(), Ruling::Refuse(_)));
        assert!(matches!(m("mode").with("product", "shop").with("mode", "autonomous").from(From::Telegram).rule(), Ruling::Refuse(_)));
        // `mode normal` is new work, not tier 2.
        assert_eq!(asks(m("mode").with("product", "shop").with("mode", "normal").rule()), Ask::Button);
    }

    #[test]
    fn row_sessions_ask_one_yes_per_ask_with_one_ticket_per_session_and_never_in_telegram() {
        for name in ["session.message", "session.answer", "session.stop", "session.interrupt"] {
            assert_eq!(asks(m(name).with("session", "s1").with("text", "write a handoff").rule()), Ask::Button, "{name}");
            assert_eq!(refused(m(name).with("session", "s1").from(From::Telegram).rule()), commands::HOST_ONLY, "{name}");
        }
        let wake = M { spec: spec_of("session.wake", Risk::Act, Reach::Sessions), ..m("session.wake") };
        assert_eq!(asks(M { auto: true, ..wake }.rule()), Ask::Button, "a session action is never on the auto list");
        // One yes for a group card: one ticket for each session, each bound to its session.
        let group = m("session.message").with("text", "write a handoff");
        let three = ["s1".to_string(), "s2".into(), "s3".into()];
        let tickets = redeem_group(&group.proposal(), Proof::Tapped, &three).unwrap();
        assert_eq!(tickets.iter().map(|t| (t.action(), t.target())).collect::<Vec<_>>(), [("session.message", Some("s1")), ("session.message", Some("s2")), ("session.message", Some("s3"))]);
        assert!(redeem_group(&group.proposal(), Proof::Presence(false), &three).is_err(), "no yes, no tickets");
        assert!(redeem_group(&m("task").with("text", "x").proposal(), Proof::Tapped, &three).is_err(), "only sessions form a group");
        assert!(redeem_group(&group.from(From::Telegram).proposal(), Proof::Tapped, &three).is_err());
    }

    #[test]
    fn row_telegram_confirms_only_small_changes_and_new_work_in_the_sandbox() {
        for a in ACTIONS.iter().filter(|a| a.risk != Risk::Read) {
            let p = M { spec: a, auto: true, ..m(a.name) }.with("task", "3").with("session", "s1").with("value", "on").with("text", "do it").from(From::Telegram);
            if !matches!(p.rule(), Ruling::Refuse(_)) {
                let g = group(a, &p.args, floor(a, &p.args, true));
                assert!(matches!(g, Some(Group::Small | Group::Work)), "{}: {g:?}", a.name);
                assert!(crate::instruct::telegram_may(a.name).is_ok() && a.reach == Reach::All, "{}", a.name);
            }
        }
    }

    #[test]
    fn row_never_from_the_model_the_founder_types_it() {
        for name in ["approve", "accept", "add", "lock", "aliases.forget"] {
            let p = M { spec: spec_of(name, Risk::Act, Reach::Computer), ..m(name) }.with("task", "3");
            assert_eq!(refused(p.rule()), FOUNDER_TYPES_IT, "{name}");
        }
        for name in ["unlock", "away", "totp", "pin", "telegram"] {
            assert_eq!(refused(M { spec: spec_of(name, Risk::Act, Reach::Computer), ..m(name) }.rule()), FOUNDER_TYPES_IT, "{name}");
        }
        let clear = M { spec: spec_of("limits", Risk::Act, Reach::All), ..m("limits") }.with("line", "/limits --clear");
        assert_eq!(refused(clear.rule()), FOUNDER_TYPES_IT);
        // An action that no group names is not offered either.
        assert!(refused(m("pin.toggle").rule()).contains("can't propose"));
        // The founder's own typed approve still works as before.
        let approve = M { presence: true, ..m("approve").with("line", "/approve 14") };
        assert_eq!(asks(rule(&Proposal { by_model: false, ..approve.proposal() })), Ask::Presence);
    }
}
