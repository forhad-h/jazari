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

/// What the founder must do before the action runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub args: &'a Args,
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

    #[cfg(test)]
    pub fn for_tests(action: &str) -> Self {
        Ticket { action: action.into(), unchecked: false }
    }
}

/// The reply when the Touch ID or password check failed.
pub const NOT_CONFIRMED: &str = "Not done: Touch ID or the password was not confirmed.";

/// The lowest tier for an action. Stopping the supervisor while tasks wait, deleting data,
/// closing a product and starting an autonomous run are tier 2.
pub fn floor(spec: &ActionSpec, args: &Args) -> Tier {
    let autonomous = spec.name == "mode" && args.get("mode").is_some_and(|m| m == "autonomous");
    let line_autonomous = spec.name == "mode" && args.get("line").is_some_and(|l| l.to_ascii_lowercase().split_whitespace().last() == Some("autonomous"));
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
