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
    crate::instruct::Founder {
        action: p.action.name,
        tier: p.floor,
        stops: p.action.risk == Risk::Destroy,
        sure: p.sure,
        presence: p.presence,
        telegram: *p.from == From::Telegram,
        factor: p.factor,
        reads: p.action.risk == Risk::Read,
    }
}

/// The path's rules, as a refusal.
fn path_refusal(p: &Proposal) -> Option<String> {
    allowed(p.action, p.from).err().map(|why| if why.is_empty() { format!("Not done: a change runs only when you type it. Run `{}` instead.", p.same_as) } else { why })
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
        rule(&Proposal { action: spec, args: a, what: "w", same_as: "s", from, floor: floor(spec, a, true), sure, presence, factor: Factor::Presence, code: &no_code })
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
    fn only_the_right_proof_makes_a_ticket() {
        let spec = registry::find("approve").unwrap();
        let a = args(&[("line", "/approve 14")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Dashboard, floor: Tier::One, sure: true, presence: true, factor: Factor::Presence, code: &no_code };
        assert_eq!(redeem(&p, Proof::Presence(false)).unwrap_err(), crate::instruct::NOT_CONFIRMED);
        assert!(redeem(&p, Proof::Tapped).is_err());
        assert!(redeem(&p, Proof::NoPresence).is_err(), "an approval needs the check");
        assert_eq!(redeem(&p, Proof::Presence(true)).unwrap().action(), "approve");
        // An answer is sent without the check where the computer can't ask, and is marked.
        let spec = registry::find("answer").unwrap();
        let a = args(&[("line", "/answer 3 Stripe")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Shell { tty: true }, floor: Tier::One, sure: true, presence: true, factor: Factor::Presence, code: &no_code };
        assert!(redeem(&p, Proof::NoPresence).unwrap().unchecked());
        // A y/n needs the tap.
        let spec = registry::find("session.stop").unwrap();
        let a = args(&[("session", "s1")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Dashboard, floor: Tier::One, sure: false, presence: false, factor: Factor::Presence, code: &no_code };
        assert!(redeem(&p, Proof::Presence(false)).is_err());
        assert!(redeem(&p, Proof::Tapped).is_ok());
    }
}
