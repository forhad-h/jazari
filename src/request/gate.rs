//! The gate between a request and an action that changes something. The request layer proposes;
//! the gate decides what the founder must do first, and only the gate makes the [`Ticket`] that
//! a state-changing run needs. Read actions never pass the gate.
//!
//! This module also holds the rules for each input path, which run before the gate: a refused
//! request never reaches it.
//!
//! The confirmations here are the ones that the dashboard, the build shell and Telegram ask for
//! today, never fewer:
//! - Stopping or interrupting a session, cancelling a task: a y/n tap (`x` asks y/n).
//! - A command that approves, answers or starts work: Touch ID or the Mac password, as
//!   `Command::needs_presence` says.
//! - Telegram reaches only jazari's own work, never a session that the founder started by hand.
//! - A pipe, a command line without a terminal and a session run only reads. For a change they
//!   get the command line, and the command check asks the founder before a session runs it.

use super::registry::{ActionSpec, Reach, Risk, Run};
use super::{Args, From};

/// How much proof an action needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// A tap on "Run it", or nothing for an exact typed command.
    Zero,
    /// A tap, or Touch ID where the command asks for it today.
    One,
    /// The strongest proof: an authenticator code once the gate has one.
    Two,
}

/// What the founder must do before the action runs, from the least to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ask {
    Nothing,
    /// A tap on "Run it" (a y/n in a terminal).
    Button,
    /// Touch ID or the Mac password.
    Presence,
    /// A 6-digit authenticator code.
    Code,
}

/// The proof that the founder gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Proof {
    Tapped,
    /// The Touch ID or password check: passed or not.
    Presence(bool),
    /// This computer can't ask for Touch ID or the Mac password.
    NoPresence,
    Code(String),
}

/// One action that the request layer wants to run.
pub struct Proposal<'a> {
    pub action: &'a ActionSpec,
    /// The details and the description, for the gate in `src/instruct.rs`, which records each
    /// proposal.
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
}

/// What the gate decided.
#[derive(Debug)]
pub enum Ruling {
    Go(Ticket),
    Confirm { tier: Tier, ask: Ask },
    Refuse(String),
}

/// The permission to run one state-changing action. Only this module can make one, so code that
/// changes something can't run without the gate.
#[derive(Debug)]
pub struct Ticket {
    action: String,
    /// Touch ID was not available, and the action runs without it (an answer to a task).
    unchecked: bool,
}

impl Ticket {
    pub fn action(&self) -> &str {
        &self.action
    }

    /// The action runs without the Touch ID check, and the actions log records it.
    pub fn unchecked(&self) -> bool {
        self.unchecked
    }

}

/// The reply when the Touch ID or password check failed.
pub const NOT_CONFIRMED: &str = "Not done: Touch ID or the password was not confirmed.";

/// The lowest tier for an action. Stopping the supervisor while tasks wait, deleting data,
/// closing a product and starting an autonomous run are tier 2.
pub fn floor(spec: &ActionSpec, args: &Args) -> Tier {
    let autonomous = spec.name == "mode" && args.get("mode").is_some_and(|m| m == "autonomous");
    let line_autonomous = spec.name == "mode" && args.get("line").is_some_and(|l| l.to_ascii_lowercase().split_whitespace().last() == Some("autonomous"));
    // Stopping the supervisor is tier 2 even with no task waiting: the gate can't see the queue.
    if autonomous || line_autonomous || matches!(spec.name, "close" | "supervisor.stop") {
        return Tier::Two;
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

/// Decides what a proposal needs. Never below its floor.
pub fn rule(p: &Proposal) -> Ruling {
    if let Err(why) = allowed(p.action, p.from) {
        return Ruling::Refuse(if why.is_empty() { format!("Not done: a change runs only when you type it. Run `{}` instead.", p.same_as) } else { why });
    }
    if p.action.risk == Risk::Read {
        return Ruling::Go(ticket(p));
    }
    let tier = p.floor;
    match p.from {
        // Telegram can't ask for Touch ID. It reaches only jazari's own work, and a typed command
        // runs there as it does today.
        From::Telegram => match tier {
            Tier::Two => Ruling::Confirm { tier, ask: Ask::Button },
            _ if p.action.risk == Risk::Destroy => Ruling::Confirm { tier, ask: Ask::Button },
            _ if p.sure => Ruling::Go(ticket(p)),
            _ => Ruling::Confirm { tier, ask: Ask::Button },
        },
        _ => {
            // Tier 2 asks for Touch ID or the password until the gate has authenticator codes.
            if tier == Tier::Two || p.presence {
                Ruling::Confirm { tier, ask: Ask::Presence }
            } else if p.action.risk == Risk::Destroy || !p.sure {
                Ruling::Confirm { tier, ask: Ask::Button }
            } else {
                Ruling::Go(ticket(p))
            }
        }
    }
}

fn ticket(p: &Proposal) -> Ticket {
    Ticket { action: p.action.name.to_string(), unchecked: false }
}

/// Checks the proof for a proposal, and makes the ticket.
pub fn redeem(p: &Proposal, proof: Proof) -> Result<Ticket, String> {
    match (rule(p), proof) {
        (Ruling::Refuse(why), _) => Err(why),
        (Ruling::Go(t), _) => Ok(t),
        (Ruling::Confirm { ask: Ask::Button | Ask::Nothing, .. }, Proof::Tapped | Proof::Presence(true) | Proof::Code(_)) => Ok(ticket(p)),
        (Ruling::Confirm { ask: Ask::Button | Ask::Nothing, .. }, _) => Err(NOT_CONFIRMED.into()),
        (Ruling::Confirm { ask: Ask::Presence, .. }, Proof::Presence(true)) => Ok(ticket(p)),
        (Ruling::Confirm { ask: Ask::Presence, .. }, Proof::Presence(false)) => Err(NOT_CONFIRMED.into()),
        // An answer to a task's question is sent without the check where the computer can't ask,
        // and the actions log records it, as the build shell does today.
        (Ruling::Confirm { ask: Ask::Presence, tier }, Proof::NoPresence) if tier < Tier::Two && p.action.name == "answer" => {
            Ok(Ticket { action: p.action.name.to_string(), unchecked: true })
        }
        (Ruling::Confirm { ask: Ask::Presence, .. }, Proof::NoPresence) => Err("Not done: this computer can't ask for Touch ID or your password.".into()),
        (Ruling::Confirm { ask: Ask::Presence, .. }, _) => Err("Not done: this needs Touch ID or your password.".into()),
        (Ruling::Confirm { ask: Ask::Code, .. }, _) => Err("Not done: this needs your authenticator code.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::registry::{self, ACTIONS};
    use super::*;
    use crate::jazari::commands::{self, Scope};

    fn args(pairs: &[(&str, &str)]) -> Args {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn ruling(name: &str, a: &Args, from: &From, sure: bool, presence: bool) -> Ruling {
        let spec = registry::find(name).unwrap();
        rule(&Proposal { action: spec, args: a, what: "w", same_as: "s", from, floor: floor(spec, a), sure, presence })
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

    /// Today's confirmations, as the keys and commands ask for them. No ruling is weaker.
    #[test]
    fn no_confirmation_is_weaker_than_today() {
        let here = [From::Dashboard, From::Shell { tty: true }, From::Cli { tty: true }];
        for from in &here {
            let session = matches!(from, From::Dashboard | From::Cli { .. });
            if session {
                // `x` and `X` ask y/n, even for the exact words.
                for name in ["session.stop", "session.interrupt"] {
                    assert!(ask_of(&ruling(name, &args(&[("session", "s1")]), from, true, false)) >= Ask::Button, "{name} {from:?}");
                }
            }
            // A command that asks for Touch ID today still does, typed or not.
            for line in ["/approve 14", "/new shop A shop", "/task shop Add login", "/retry 12", "/mode shop normal", "/autoanswer shop on", "/ci shop off"] {
                let cmd = commands::parse(line, &commands::Ctx { products: vec!["shop".into()], current: Some("shop".into()) });
                assert!(cmd.needs_presence(), "{line}");
                let name = cmd.spec().unwrap().name;
                assert_eq!(ask_of(&ruling(name, &args(&[("line", line)]), from, true, true)), Ask::Presence, "{line} {from:?}");
            }
            // Cancelling a task asks first, as stopping a session does.
            assert!(ask_of(&ruling("cancel", &args(&[("task", "12")]), from, true, false)) >= Ask::Button);
            // A guess of the matcher or the model always asks.
            assert!(ask_of(&ruling("pause", &Args::new(), from, false, false)) >= Ask::Button);
        }
        // Telegram asks before it stops or cancels anything.
        assert!(ask_of(&ruling("cancel", &args(&[("task", "12")]), &From::Telegram, true, false)) >= Ask::Button);
    }

    #[test]
    fn the_founders_tier_2_actions_ask_the_most() {
        let auto = args(&[("product", "shop"), ("mode", "autonomous")]);
        assert_eq!(floor(registry::find("mode").unwrap(), &auto), Tier::Two);
        assert_eq!(floor(registry::find("mode").unwrap(), &args(&[("line", "/mode shop autonomous")])), Tier::Two);
        assert_eq!(floor(registry::find("mode").unwrap(), &args(&[("mode", "normal")])), Tier::One);
        // Stopping one session stays a quick y/n.
        assert_eq!(floor(registry::find("session.stop").unwrap(), &Args::new()), Tier::One);
        let r = ruling("mode", &auto, &From::Dashboard, true, false);
        assert!(matches!(r, Ruling::Confirm { tier: Tier::Two, ask: Ask::Presence }), "{r:?}");
    }

    #[test]
    fn only_the_right_proof_makes_a_ticket() {
        let spec = registry::find("approve").unwrap();
        let a = args(&[("line", "/approve 14")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Dashboard, floor: Tier::One, sure: true, presence: true };
        assert_eq!(redeem(&p, Proof::Presence(false)).unwrap_err(), NOT_CONFIRMED);
        assert!(redeem(&p, Proof::Tapped).is_err());
        assert!(redeem(&p, Proof::NoPresence).is_err(), "an approval needs the check");
        assert_eq!(redeem(&p, Proof::Presence(true)).unwrap().action(), "approve");
        // An answer is sent without the check where the computer can't ask, and is marked.
        let spec = registry::find("answer").unwrap();
        let a = args(&[("line", "/answer 3 Stripe")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Shell { tty: true }, floor: Tier::One, sure: true, presence: true };
        assert!(redeem(&p, Proof::NoPresence).unwrap().unchecked());
        // A y/n needs the tap.
        let spec = registry::find("session.stop").unwrap();
        let a = args(&[("session", "s1")]);
        let p = Proposal { action: spec, args: &a, what: "w", same_as: "s", from: &From::Dashboard, floor: Tier::One, sure: true, presence: false };
        assert!(redeem(&p, Proof::Presence(false)).is_err());
        assert!(redeem(&p, Proof::Tapped).is_ok());
    }
}
