//! The gate for instructions from a founder session to jazari's builder: a note, an answer, an
//! approval, a stop. Any process of the same user can write jazari's files and Claude Code's
//! transcripts, and a model in a session can be injected. So the gate sorts each instruction into
//! a tier by the harm that it can do, and asks for more proof at each tier:
//!
//! - tier 0, read: always allowed;
//! - tier 1, low risk (a note, an answer, a deny, a cancel, a stop, a pause): a linked session, a
//!   quote from a prompt that the founder typed in that session, and the limits;
//! - tier 2, high risk (an approval, an override, new work, a resume, a setting, a link): the
//!   tier 1 checks (the quote can be left out), then the founder's own step for each instruction.
//!   That step is Touch ID or the password in this same process, or else an authenticator code
//!   typed into the paired Telegram chat or into jazari's own prompt, never into the session.
//!
//! The caller is found from the process tree: the nearest Claude Code process above this one,
//! and its file in `~/.claude/sessions`. `CLAUDE_CODE_SESSION_ID` is never trusted, because a
//! command can set it. Every side effect goes through [`Env`], so tests touch no Keychain, dialog,
//! transcript or process.

// `jazari build` calls the gate (`check`, `confirm_with_code`) and the setup; until that CLI
// exists, only the bridge and the tests use parts of this module.
#![allow(dead_code)]

use crate::jazari::ledger::{self, SessionIncoming};
use crate::jazari::store::Store;
use crate::transcript::TypedPrompt;

/// How long a link lasts at most: 12 hours. It also ends when the session's process ends.
pub const LINK_SECS: f64 = 12.0 * 3600.0;
/// How old a typed prompt may be to authorize an instruction: 30 minutes.
pub const PROMPT_SECS: f64 = 30.0 * 60.0;
/// How many instructions one typed prompt may authorize.
pub const PROMPT_USES: i64 = 3;
/// The fewest words a quote has.
pub const QUOTE_WORDS: usize = 3;
/// Instructions from one session per hour.
pub const PER_SESSION: i64 = 30;
/// Instructions on one thread per hour.
pub const PER_THREAD: i64 = 10;
/// Builder messages to one session on one thread per hour.
pub const OUT_PER_THREAD: i64 = 6;
/// How long the same text to the same thread is refused: 60 minutes.
pub const REPEAT_SECS: f64 = 3600.0;
/// Tier 2 requests that may wait for the founder at once, per session.
pub const MAX_WAITING: usize = 3;
/// At most one presence dialog per session in this time: 2 minutes.
pub const DIALOG_SECS: f64 = 120.0;
/// How long a tier 2 request waits for its confirmation: 15 minutes.
pub const CONFIRM_SECS: f64 = 15.0 * 60.0;
const HOUR: f64 = 3600.0;

/// What an instruction asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `status`, `tasks`, `messages`, `inbox`, `report`.
    Read,
    Note { task: i64 },
    /// An answer to a worker's question. `overrides` is an answer with `override:`, which crosses
    /// a hard line.
    Answer { task: i64, overrides: bool },
    Deny { task: i64 },
    /// Cancel a queued task.
    Cancel { task: i64 },
    /// Stop a running worker.
    Stop { task: i64 },
    /// Pause the supervisor.
    Pause,
    Top { task: i64 },
    /// A reply to a builder message on a thread.
    Reply { thread: String },
    /// Approve a deploy, spend or contact.
    Approve { task: i64 },
    Accept { proposal: i64 },
    Retry { task: i64 },
    /// `new`, `idea`, `task`, `job`.
    NewWork { product: Option<String> },
    Resume,
    /// `mode`, `auto-answer`, `ci`, `plan`, `limits`.
    Setting { what: String, product: Option<String> },
    Link,
    /// Open a halted thread before its hour is over.
    OpenThread { thread: String },
}

impl Action {
    /// 0, 1 or 2 (see the module's notes). Stop, pause, deny and cancel only stop work, so they
    /// are tier 1. Resume starts work again, so it is tier 2.
    pub fn tier(&self) -> u8 {
        match self {
            Action::Read => 0,
            Action::Note { .. } | Action::Deny { .. } | Action::Cancel { .. } | Action::Stop { .. } | Action::Pause | Action::Top { .. } | Action::Reply { .. } => 1,
            Action::Answer { overrides, .. } => if *overrides { 2 } else { 1 },
            Action::Approve { .. } | Action::Accept { .. } | Action::Retry { .. } | Action::NewWork { .. } | Action::Resume | Action::Setting { .. } | Action::Link | Action::OpenThread { .. } => 2,
        }
    }

    /// The thread that the instruction is on: `task:<n>`, `product:<name>` or `supervisor`.
    pub fn thread(&self) -> String {
        match self {
            Action::Note { task } | Action::Answer { task, .. } | Action::Deny { task } | Action::Cancel { task } | Action::Stop { task } | Action::Top { task } | Action::Approve { task } | Action::Retry { task } => format!("task:{task}"),
            Action::Reply { thread } | Action::OpenThread { thread } => thread.clone(),
            Action::NewWork { product: Some(p) } | Action::Setting { product: Some(p), .. } => format!("product:{p}"),
            _ => "supervisor".into(),
        }
    }

    /// The ledger kind of the instruction's message.
    fn kind(&self) -> &'static str {
        match self {
            Action::Note { .. } | Action::Reply { .. } => "note",
            Action::Answer { .. } => "answer",
            Action::Approve { .. } | Action::Deny { .. } | Action::Accept { .. } => "approval",
            Action::Stop { .. } | Action::Cancel { .. } | Action::Pause => "stop",
            Action::NewWork { .. } => "idea",
            Action::Link => "link",
            _ => "command",
        }
    }

    fn task(&self) -> Option<i64> {
        self.thread().strip_prefix("task:").and_then(|t| t.parse().ok())
    }

    /// Whether the action's command holds words that the session chose: an answer, new work or a
    /// setting. Its dialog and card show the whole command.
    fn free_text(&self) -> bool {
        matches!(self, Action::Answer { .. } | Action::NewWork { .. } | Action::Setting { .. })
    }

    /// The build shell command that a confirmation of this tier 2 action runs. Fixed actions get
    /// their command from the action alone; `text` is not used. For an action with the session's
    /// own words, `text` must be a command of the action's kind, and it is kept as it is.
    pub fn command(&self, text: &str) -> Result<String, String> {
        let text = text.trim();
        let first = text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let fixed = match self {
            Action::Approve { task } => Some(format!("/approve {task}")),
            Action::Accept { proposal } => Some(format!("/accept {proposal}")),
            Action::Retry { task } => Some(format!("/retry {task}")),
            Action::Resume => Some("/resume".into()),
            Action::OpenThread { thread } => Some(format!("/thread {thread} --open")),
            _ => None,
        };
        if let Some(c) = fixed {
            return Ok(c);
        }
        let ok = match self {
            Action::Answer { task, .. } => text.strip_prefix("/answer ").and_then(|r| r.split_whitespace().next()) == Some(task.to_string().as_str()),
            Action::NewWork { .. } => ["/new", "/idea", "/task", "/job", "/run"].contains(&first.as_str()),
            Action::Setting { what, .. } if what == "auto-answer" => ["/autoanswer", "/auto-answer", "/auto_answer"].contains(&first.as_str()),
            Action::Setting { what, .. } => first == format!("/{what}"),
            _ => false,
        };
        if ok { Ok(text.to_string()) } else { Err(format!("`{}` doesn't match the request to {}, so nothing was asked.", crate::hook::truncate(text, 80), self.describe())) }
    }

    /// The action in a few words, for a dialog or a card: "approve #14".
    pub fn describe(&self) -> String {
        match self {
            Action::Read => "read the builder's state".into(),
            Action::Note { task } => format!("send a note to #{task}"),
            Action::Answer { task, overrides: false } => format!("answer #{task}"),
            Action::Answer { task, overrides: true } => format!("answer #{task} with an override of a hard line"),
            Action::Deny { task } => format!("deny #{task}"),
            Action::Cancel { task } => format!("cancel #{task}"),
            Action::Stop { task } => format!("stop the worker of #{task}"),
            Action::Pause => "pause the builder".into(),
            Action::Top { task } => format!("move #{task} to the top of its queue"),
            Action::Reply { thread } => format!("reply on {thread}"),
            Action::Approve { task } => format!("approve #{task}"),
            Action::Accept { proposal } => format!("accept proposal {proposal}"),
            Action::Retry { task } => format!("queue #{task} again"),
            Action::NewWork { product: Some(p) } => format!("give {p} new work"),
            Action::NewWork { product: None } => "give the builder new work".into(),
            Action::Resume => "resume the builder".into(),
            Action::Setting { what, product: Some(p) } => format!("change {what} of {p}"),
            Action::Setting { what, product: None } => format!("change {what}"),
            Action::Link => "link this session to send instructions to the builder".into(),
            Action::OpenThread { thread } => format!("open the halted thread {thread}"),
        }
    }
}

/// Who runs the command.
#[derive(Clone, Debug, PartialEq)]
pub enum Caller {
    /// No Claude Code process is above this one: the founder at a terminal.
    Terminal,
    /// An interactive Claude Code session: its id, its Claude process, that process's start
    /// time, and its project folder's name.
    Session { id: String, pid: u32, started: u64, project: String },
    /// A Claude Code run with no interactive session, such as `claude -p` or jazari's own runs.
    Headless(String),
}

/// The typed prompts of a session, by its id.
pub type PromptsFn = dyn Fn(&str) -> Vec<TypedPrompt>;

/// The side effects of the gate. [`Env::real`] is the machine's; tests build their own.
pub struct Env {
    pub now: Box<dyn Fn() -> f64>,
    pub caller: Box<dyn Fn() -> Caller>,
    /// The typed prompts of a session, by its id.
    pub prompts: Box<PromptsFn>,
    /// Whether the process `pid` still runs and started at this time.
    pub alive: Box<dyn Fn(u32, u64) -> bool>,
    /// Whether this computer can ask for Touch ID or the password.
    pub presence: Box<dyn Fn() -> bool>,
    /// Asks for Touch ID or the password with this text. True only on a pass.
    pub confirm: Box<dyn Fn(&str) -> bool>,
    /// Whether an authenticator secret is set up.
    pub totp: Box<dyn Fn() -> bool>,
    /// Whether a Telegram chat is paired.
    pub telegram: Box<dyn Fn() -> bool>,
}

impl Env {
    pub fn real() -> Self {
        Env {
            now: Box::new(crate::now),
            caller: Box::new(detect),
            prompts: Box::new(|id| transcript_of(id).map(|p| crate::transcript::typed_prompts(&p)).unwrap_or_default()),
            alive: Box::new(alive),
            presence: Box::new(crate::presence::available),
            confirm: Box::new(crate::presence::confirm),
            totp: Box::new(crate::totp::is_set_up),
            telegram: Box::new(|| crate::jazari::secrets::get(crate::jazari::secrets::TELEGRAM_CHAT).is_some()),
        }
    }
}

/// An instruction as a command gives it to the gate.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    pub action: Action,
    pub product: Option<&'a str>,
    /// The instruction itself. For tier 2 it is the build shell command that does it, such as
    /// `/approve 14`, which a Telegram card or jazari's own prompt runs after the confirmation.
    pub text: &'a str,
    /// The founder's exact words from a typed prompt (`--quote`).
    pub quote: Option<&'a str>,
    /// Text that the session adds (`--context`): never the founder's words.
    pub context: Option<&'a str>,
    /// What the task asks, for the dialog and the card, such as "deploy: staging".
    pub detail: Option<&'a str>,
}

/// What came of an instruction.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Do it now, in this process. `message` is its ledger row (None for the terminal and for
    /// reads); the command marks it acted after it did the work. `words` are the founder's words,
    /// and `context` the session's own, to be kept apart.
    Go { message: Option<i64>, proof: String, words: Option<String>, context: Option<String> },
    /// It waits for the founder's code until `until`. `card` is the Telegram card, when one was
    /// stored. The command itself never applies the action.
    Waiting { message: i64, card: Option<i64>, until: f64 },
    /// Refused, with the reason. `message` is the ledger row that records the refusal.
    Refused { message: Option<i64>, reason: String },
}

/// The refusal when a tier 2 instruction can't be confirmed on this computer.
pub const NO_SECOND_FACTOR: &str = "Approve it in the dashboard or the build shell.";

/// Checks one instruction, records it in the ledger, and for tier 2 asks for the founder's step.
pub fn check(store: &Store, env: &Env, req: &Request) -> anyhow::Result<Outcome> {
    let now = (env.now)();
    let tier = req.action.tier();
    let (id, pid, started, project) = match (env.caller)() {
        Caller::Terminal if tier == 2 && (env.presence)() => {
            let reason = format!("jazari: {}", req.action.describe());
            return Ok(if (env.confirm)(&reason) { go(None, "presence") } else { refused(None, "Not confirmed, so nothing changed.") });
        }
        Caller::Terminal => return Ok(go(None, "terminal")),
        Caller::Headless(_) if tier == 0 => return Ok(go(None, "none")),
        Caller::Headless(why) => return Ok(refused(None, &format!("{why} can't send instructions to the builder. Only a session that the founder linked can."))),
        Caller::Session { .. } if tier == 0 => return Ok(go(None, "none")),
        Caller::Session { id, pid, started, project } => (id, pid, started, project),
    };
    let thread = req.action.thread();
    // For tier 2 the stored text is the command that a confirmation runs. It is made from the
    // action, so a card that says "approve #14" can't run another command.
    let text = match &req.action {
        Action::Link => format!("/link {pid} {started}"),
        a if tier == 2 => match a.command(req.text) {
            Ok(c) => c,
            Err(why) => return Ok(refused(None, &why)),
        },
        _ => req.text.to_string(),
    };
    let message = ledger::session_message(
        store,
        &SessionIncoming { direction: "in", peer: &id, thread: &thread, tier, proof: "none", kind: req.action.kind(), product: req.product, task: req.action.task(), text: &text, expires: None, reply_to: None },
        now,
    )?;
    let refuse = |reason: &str| -> anyhow::Result<Outcome> {
        ledger::ignored(store, message, reason, now)?;
        Ok(refused(Some(message), reason))
    };
    let who = format!("session {project} ({})", ledger::short(&id));
    if let Action::Link = req.action {
        return human_step(store, env, message, &id, &who, req, now);
    }
    let Some(link) = ledger::live_link(store, &id, now)? else {
        return refuse("This session is not linked. Run `jazari build link` in it first; that needs your Touch ID or your code.");
    };
    if link.pid != i64::from(pid) || link.started != started as f64 || !(env.alive)(pid, started) {
        ledger::unlink(store, &id, now)?;
        return refuse("This session's link belongs to a Claude process that ended. Run `jazari build link` again.");
    }
    if let Some(why) = ledger::halted(store, &thread, now)? {
        return refuse(&format!("{thread} is halted for an hour ({why}). `jazari build thread {thread} --open` opens it again."));
    }
    if let Some(earlier) = ledger::repeat_of(store, &thread, &text, now - REPEAT_SECS, message)? {
        return refuse(&format!("The same text went to {thread} as M{earlier} in the last hour, so this repeat is refused."));
    }
    // The new message counts itself, so a limit of 30 allows 30.
    let limit = if ledger::sent_by(store, &id, now - HOUR)? > PER_SESSION {
        Some(format!("{PER_SESSION} instructions from this session in an hour"))
    } else if ledger::sent_on(store, &thread, now - HOUR)? > PER_THREAD {
        Some(format!("{PER_THREAD} instructions on {thread} in an hour"))
    } else {
        None
    };
    if let Some(why) = limit {
        halt(store, &id, &thread, &why, now)?;
        return refuse(&format!("Too many instructions: {why}. {thread} is halted for an hour."));
    }
    let quote = match (req.quote, tier) {
        (Some(q), _) => match quote_check(store, env, &id, &link, &thread, q, now)? {
            Ok(p) => Some((q.trim().to_string(), p)),
            Err(why) => return refuse(&why),
        },
        (None, 1) => return refuse("An instruction needs your own words. Add --quote with at least 3 words from your last prompt."),
        (None, _) => None,
    };
    if let Some((_, proof)) = &quote {
        store.conn().execute("UPDATE messages SET proof = ?2 WHERE id = ?1", rusqlite::params![message, proof])?;
    }
    if tier == 1 {
        let (words, proof) = quote.expect("tier 1 has a quote");
        return Ok(Outcome::Go { message: Some(message), proof, words: Some(words), context: req.context.map(str::to_string) });
    }
    human_step(store, env, message, &id, &who, req, now).map(|o| match o {
        Outcome::Go { message, proof, .. } => Outcome::Go { message, proof, words: quote.map(|(w, _)| w), context: req.context.map(str::to_string) },
        other => other,
    })
}

fn go(message: Option<i64>, proof: &str) -> Outcome {
    Outcome::Go { message, proof: proof.into(), words: None, context: None }
}

fn refused(message: Option<i64>, reason: &str) -> Outcome {
    Outcome::Refused { message, reason: reason.into() }
}

/// Halts `thread` and, the first time, leaves the founder one note in the session.
fn halt(store: &Store, session: &str, thread: &str, why: &str, now: f64) -> anyhow::Result<()> {
    if ledger::halt(store, thread, why, now)? {
        let note = format!("jazari halted {thread} for an hour: {why}. Ask the founder before you send more.");
        ledger::session_message(
            store,
            &SessionIncoming { direction: "out", peer: session, thread, tier: 0, proof: "none", kind: "other", product: None, task: None, text: &note, expires: None, reply_to: None },
            now,
        )?;
    }
    Ok(())
}

/// The tier 2 step: Touch ID or the password in this process, else a code typed into the paired
/// Telegram chat or into jazari's own prompt, else a refusal. A link is never confirmed from
/// Telegram, because Telegram may not control a session that the founder started by hand.
fn human_step(store: &Store, env: &Env, message: i64, session: &str, who: &str, req: &Request, now: f64) -> anyhow::Result<Outcome> {
    let refuse = |reason: &str| -> anyhow::Result<Outcome> {
        ledger::ignored(store, message, reason, now)?;
        Ok(refused(Some(message), reason))
    };
    if ledger::waiting_confirms(store, Some(session), now)?.len() >= MAX_WAITING {
        return refuse(&format!("{MAX_WAITING} requests from this session already wait for you. Confirm or refuse those first."));
    }
    let mut what = match req.detail {
        Some(d) => format!("{}: {d}", req.action.describe()),
        None => req.action.describe(),
    };
    // A command with the session's own words in it is shown in full, so the founder sees what runs.
    if req.action.free_text() {
        let m = ledger::message(store, message)?.ok_or_else(|| anyhow::anyhow!("no message M{message}"))?;
        what = format!("{what}. It runs: {}", crate::hook::truncate(&m.text, 300));
    }
    if (env.presence)() {
        if !ledger::gate_event_once(store, session, "dialog", now - DIALOG_SECS, now)? {
            return refuse("jazari asked you to confirm a request from this session less than 2 minutes ago. Try again later.");
        }
        if !(env.confirm)(&format!("jazari: {who} asks to {what}")) {
            return refuse("Not confirmed, so nothing changed.");
        }
        if let Action::Link = req.action {
            link_now(store, &*env.alive, message, session, "presence", now)?;
        }
        return Ok(go(Some(message), "presence"));
    }
    if !(env.totp)() {
        return refuse(NO_SECOND_FACTOR);
    }
    let until = now + CONFIRM_SECS;
    let telegram = (env.telegram)() && !matches!(req.action, Action::Link);
    let card = if telegram {
        // The card has no task, so it never closes the task's own question card.
        let (text, buttons) = crate::jazari::commands::confirm_card(message, &what, &clock(until));
        ledger::store_card(store, Some(&format!("confirm:{message}")), None, None, &text, &buttons, now)?
    } else {
        None
    };
    let detail = match card {
        Some(c) => format!("waits for your code in Telegram (C{c}) or in the build shell, until {}", clock(until)),
        None => format!("waits for your code in the dashboard or the build shell, until {}", clock(until)),
    };
    ledger::awaiting_confirm(store, message, &detail, until, now)?;
    if let Some(c) = card {
        store.conn().execute("UPDATE messages SET card = ?2 WHERE id = ?1", rusqlite::params![message, c])?;
    }
    Ok(Outcome::Waiting { message, card, until })
}

/// Records a link for the session of a link request that passed its step. `alive` says whether
/// the session's Claude process still runs.
fn link_now(store: &Store, alive: &dyn Fn(u32, u64) -> bool, message: i64, session: &str, proof: &str, now: f64) -> anyhow::Result<()> {
    let m = ledger::message(store, message)?.ok_or_else(|| anyhow::anyhow!("no message M{message}"))?;
    let mut words = m.text.split_whitespace().skip(1);
    let (Some(pid), Some(started)) = (words.next().and_then(|p| p.parse::<u32>().ok()), words.next().and_then(|s| s.parse::<u64>().ok())) else {
        anyhow::bail!("M{message} is not a link request");
    };
    anyhow::ensure!(alive(pid, started), "the session's Claude process ended, so it was not linked");
    ledger::link(store, session, i64::from(pid), started as f64, proof, now + LINK_SECS, now)?;
    mark_linked(session);
    Ok(())
}

/// Leaves the mark that makes the session's hook read the builder's messages. Tests never write
/// it, because it lives in jazari's real data folder.
fn mark_linked(session: &str) {
    if cfg!(test) {
        return;
    }
    let mark = crate::channel::linked_mark(session);
    if let Some(dir) = mark.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(mark, b"");
}

/// Queues a builder message for each linked session: a worker's question (`question`), an
/// approval that waits (`approval`), or a receipt (`receipt`). The session's hook hands it over at
/// its next tool call, and the watcher wakes an idle session for a question or an approval. At
/// most [`OUT_PER_THREAD`] messages go to one session on one thread per hour; past that the thread
/// halts, with one note. Returns the ids of the queued messages.
pub fn to_sessions(store: &Store, thread: &str, kind: &str, task: Option<i64>, text: &str, now: f64) -> anyhow::Result<Vec<i64>> {
    let mut ids = Vec::new();
    if ledger::halted(store, thread, now)?.is_some() {
        return Ok(ids);
    }
    for link in ledger::live_links(store, now)? {
        if ledger::sent_to(store, &link.session, thread, now - HOUR)? >= OUT_PER_THREAD {
            halt(store, &link.session, thread, &format!("{OUT_PER_THREAD} builder messages to one session on {thread} in an hour"), now)?;
            continue;
        }
        let m = SessionIncoming { direction: "out", peer: &link.session, thread, tier: 0, proof: "none", kind, product: None, task, text, expires: None, reply_to: None };
        ids.push(ledger::session_message(store, &m, now)?);
    }
    Ok(ids)
}

/// Checks a quote against the session's typed prompts. Returns the proof `quote:<uuid>`, or why
/// the quote does not count.
fn quote_check(store: &Store, env: &Env, session: &str, link: &ledger::Link, thread: &str, quote: &str, now: f64) -> anyhow::Result<Result<String, String>> {
    let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let q = norm(quote);
    if q.split(' ').filter(|w| !w.is_empty()).count() < QUOTE_WORDS {
        return Ok(Err(format!("A quote needs at least {QUOTE_WORDS} of your words.")));
    }
    let prompts = (env.prompts)(session);
    let Some(p) = prompts.iter().rev().find(|p| norm(&p.text).contains(&q)) else {
        return Ok(Err("Those words are not in a prompt that you typed in this session.".into()));
    };
    if now - p.at > PROMPT_SECS {
        return Ok(Err("Those words are from a prompt older than 30 minutes. Type the instruction again.".into()));
    }
    if p.at <= link.linked {
        return Ok(Err("Those words are from a prompt before you linked this session. Type the instruction again.".into()));
    }
    if ledger::last_delivered(store, session, thread)?.is_some_and(|at| p.at <= at) {
        return Ok(Err(format!("Those words are older than the builder's last message on {thread}. Read it, then type your answer again.")));
    }
    let proof = format!("quote:{}", p.uuid);
    // The new message is not counted yet: its proof is set after this check.
    if ledger::uses_of(store, &proof)? >= PROMPT_USES {
        return Ok(Err(format!("That prompt authorized {PROMPT_USES} instructions already. Type a new one.")));
    }
    Ok(Ok(proof))
}

/// Confirms a waiting request with an authenticator code: from the paired Telegram chat after a
/// tap on its card (`via` = `telegram:C<card>`), or from jazari's own prompt (`via` = `totp`).
/// The code is bound to this request and works once. Gives the request, whose text is the command
/// to run now, or the reason the code did not count. `alive` is [`alive`] outside tests.
pub fn confirm_with_code(store: &Store, id: i64, code: &str, via: &str, secret: Option<&[u8]>, alive: &dyn Fn(u32, u64) -> bool, now: f64) -> anyhow::Result<Result<ledger::Message, String>> {
    let Some(m) = ledger::message(store, id)? else { return Ok(Err(format!("No request M{id}."))) };
    if m.channel != ledger::SESSION || m.status != "awaiting_confirm" {
        return Ok(Err(format!("M{id} doesn't wait for a confirmation ({}).", m.status.replace('_', " "))));
    }
    if via.starts_with("telegram") && m.kind == "link" {
        return Ok(Err("A session link is confirmed only at the computer.".into()));
    }
    let pending = crate::totp::Pending { id: format!("M{id}"), expires: m.expires.unwrap_or(0.0) };
    let check = crate::totp::verify(secret, &pending, code, now, |step, request| ledger::claim_totp_step(store, step, request, now))?;
    if let Some(why) = check.refusal() {
        if check == crate::totp::Check::Expired {
            ledger::expire(store, now)?;
        }
        return Ok(Err(why));
    }
    if m.kind == "link" {
        let peer = m.peer.clone().unwrap_or_default();
        link_now(store, alive, id, &peer, "totp", now)?;
    }
    ledger::confirmed(store, id, via, "confirmed with your code", now)?;
    Ok(Ok(ledger::message(store, id)?.expect("the request")))
}

/// `jazari build totp setup` (and a reset): asks for Touch ID or the password where this computer
/// can, makes a new secret in place of any older one, forgets the used codes, and gives the text
/// that shows the secret once. `save` stores the secret ([`crate::totp::save`] outside tests).
pub fn totp_setup(store: &Store, env: &Env, account: &str, save: &dyn Fn(&[u8]) -> anyhow::Result<()>) -> anyhow::Result<String> {
    if (env.presence)() {
        anyhow::ensure!((env.confirm)("jazari: set up a new authenticator key"), "Not confirmed, so the authenticator key did not change.");
    }
    let secret = crate::totp::new_secret();
    save(&secret)?;
    ledger::forget_totp_steps(store)?;
    Ok(crate::totp::setup_text(&secret, account))
}

/// Opens a halted thread again, after an [`Action::OpenThread`] passed the gate.
pub fn open_thread(store: &Store, thread: &str) -> anyhow::Result<bool> {
    ledger::reopen(store, thread)
}

/// Refuses a waiting request. A refusal needs no code, because it only stops something.
pub fn refuse_request(store: &Store, id: i64, now: f64) -> anyhow::Result<Result<(), String>> {
    let Some(m) = ledger::message(store, id)? else { return Ok(Err(format!("No request M{id}."))) };
    if m.channel != ledger::SESSION || m.status != "awaiting_confirm" {
        return Ok(Err(format!("M{id} doesn't wait for a confirmation ({}).", m.status.replace('_', " "))));
    }
    ledger::ignored(store, id, "refused by the founder", now)?;
    Ok(Ok(()))
}

fn clock(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

// ---------- the real caller ----------

/// The caller, from the process tree: the nearest Claude Code process above this one, and its
/// `~/.claude/sessions/<pid>.json`. jazari's own Claude runs set [`crate::prompt_gen::MARKER_ENV`];
/// removing it only makes such a run look like a session that is not linked.
pub fn detect() -> Caller {
    if std::env::var_os(crate::prompt_gen::MARKER_ENV).is_some() {
        return Caller::Headless("jazari's own Claude run".into());
    }
    let mut sys = sysinfo::System::new();
    let mut at = std::process::id();
    for _ in 0..64 {
        let Some(parent) = crate::context::parent_of(&mut sys, at) else { break };
        if parent <= 1 {
            break;
        }
        if crate::watch::is_claude_process(parent) {
            let file = crate::claude_dir().join("sessions").join(format!("{parent}.json"));
            return caller_from(parent, std::fs::read_to_string(file).ok().as_deref(), start_of(parent));
        }
        at = parent;
    }
    Caller::Terminal
}

/// The caller for the Claude Code process `pid`, from its session file's text. Claude Code writes
/// `"kind": "interactive"` and `"entrypoint": "cli"` there for a session that a person started; a
/// `claude -p` run writes no file, or another kind.
fn caller_from(pid: u32, file: Option<&str>, started: Option<u64>) -> Caller {
    let headless = || Caller::Headless("A Claude run with no interactive session (such as `claude -p`)".into());
    let Some(v) = file.and_then(|f| serde_json::from_str::<serde_json::Value>(f).ok()) else { return headless() };
    let interactive = v["kind"] == "interactive" && v["entrypoint"].as_str() != Some("sdk-cli") && v["pid"].as_u64() == Some(u64::from(pid));
    match (interactive, v["sessionId"].as_str().filter(|s| !s.is_empty() && !s.contains(['/', '\\', '.'])), started) {
        (true, Some(id), Some(started)) => {
            let project = v["cwd"].as_str().and_then(|c| std::path::Path::new(c).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Caller::Session { id: id.to_string(), pid, started, project }
        }
        _ => headless(),
    }
}

/// Whether the process `pid` still runs and started at `started`, so a reused pid never matches.
pub fn alive(pid: u32, started: u64) -> bool {
    start_of(pid) == Some(started)
}

/// When the process `pid` started, in seconds since the epoch.
fn start_of(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    let at = Pid::from_u32(pid);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[at]), true, ProcessRefreshKind::nothing());
    sys.process(at).map(|p| p.start_time())
}

/// The transcript of the session `id`: `~/.claude/projects/<folder>/<id>.jsonl`.
fn transcript_of(id: &str) -> Option<std::path::PathBuf> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return None;
    }
    let projects = crate::claude_dir().join("projects");
    std::fs::read_dir(projects).ok()?.flatten().map(|d| d.path().join(format!("{id}.jsonl"))).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    const NOW: f64 = 1_796_600_000.0;
    const ME: &str = "3f2a91c0-1111-2222-3333-444455556666";

    /// What a test changes about the machine.
    #[derive(Clone)]
    struct Machine {
        now: Rc<Cell<f64>>,
        caller: Rc<RefCell<Caller>>,
        prompts: Rc<RefCell<Vec<TypedPrompt>>>,
        alive: Rc<Cell<bool>>,
        presence: Rc<Cell<bool>>,
        pass: Rc<Cell<bool>>,
        dialogs: Rc<RefCell<Vec<String>>>,
        totp: Rc<Cell<bool>>,
        telegram: Rc<Cell<bool>>,
    }

    impl Machine {
        fn new() -> Self {
            Machine {
                now: Rc::new(Cell::new(NOW)),
                caller: Rc::new(RefCell::new(Caller::Session { id: ME.into(), pid: 4242, started: 1000, project: "jazari".into() })),
                prompts: Rc::new(RefCell::new(Vec::new())),
                alive: Rc::new(Cell::new(true)),
                presence: Rc::new(Cell::new(true)),
                pass: Rc::new(Cell::new(true)),
                dialogs: Rc::new(RefCell::new(Vec::new())),
                totp: Rc::new(Cell::new(false)),
                telegram: Rc::new(Cell::new(false)),
            }
        }

        fn env(&self) -> Env {
            let m = self.clone();
            Env {
                now: Box::new({ let m = m.clone(); move || m.now.get() }),
                caller: Box::new({ let m = m.clone(); move || m.caller.borrow().clone() }),
                prompts: Box::new({ let m = m.clone(); move |_| m.prompts.borrow().clone() }),
                alive: Box::new({ let m = m.clone(); move |_, _| m.alive.get() }),
                presence: Box::new({ let m = m.clone(); move || m.presence.get() }),
                confirm: Box::new({ let m = m.clone(); move |t| { m.dialogs.borrow_mut().push(t.to_string()); m.pass.get() } }),
                totp: Box::new({ let m = m.clone(); move || m.totp.get() }),
                telegram: Box::new(move || m.telegram.get()),
            }
        }

        fn typed(&self, uuid: &str, ago: f64, text: &str) {
            self.prompts.borrow_mut().push(TypedPrompt { uuid: uuid.into(), at: self.now.get() - ago, text: text.into() });
        }

        fn later(&self, secs: f64) {
            self.now.set(self.now.get() + secs);
        }
    }

    fn req(action: Action, text: &str, quote: Option<&'static str>) -> Request<'static> {
        let text: &'static str = Box::leak(text.to_string().into_boxed_str());
        Request { action, product: Some("shop"), text, quote, context: None, detail: None }
    }

    fn note(text: &str, quote: &'static str) -> Request<'static> {
        req(Action::Note { task: 14 }, text, Some(quote))
    }

    /// A store with this session linked a minute before [`NOW`].
    fn linked(m: &Machine) -> Store {
        let s = Store::memory();
        ledger::link(&s, ME, 4242, 1000.0, "presence", NOW + LINK_SECS, NOW - 60.0).unwrap();
        let _ = m;
        s
    }

    fn reason(o: &Outcome) -> &str {
        match o {
            Outcome::Refused { reason, .. } => reason,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn each_action_has_its_tier() {
        for a in [Action::Note { task: 1 }, Action::Answer { task: 1, overrides: false }, Action::Deny { task: 1 }, Action::Cancel { task: 1 }, Action::Stop { task: 1 }, Action::Pause, Action::Top { task: 1 }, Action::Reply { thread: "task:1".into() }] {
            assert_eq!(a.tier(), 1, "{a:?}");
        }
        for a in [
            Action::Answer { task: 1, overrides: true },
            Action::Approve { task: 1 },
            Action::Accept { proposal: 1 },
            Action::Retry { task: 1 },
            Action::NewWork { product: None },
            Action::Resume,
            Action::Setting { what: "mode".into(), product: None },
            Action::Link,
            Action::OpenThread { thread: "task:1".into() },
        ] {
            assert_eq!(a.tier(), 2, "{a:?}");
        }
        assert_eq!(Action::Read.tier(), 0);
        assert_eq!(Action::Approve { task: 14 }.thread(), "task:14");
        assert_eq!(Action::NewWork { product: Some("shop".into()) }.thread(), "product:shop");
        assert_eq!(Action::Pause.thread(), "supervisor");
    }

    #[test]
    fn a_typed_quote_lets_a_linked_session_send_a_note() {
        let m = Machine::new();
        let s = linked(&m);
        m.typed("u1", 30.0, "Please use Stripe, not PayPal, for the EU shop");
        let r = Request { context: Some("the founder means the EU shop"), ..note("use stripe", "use  Stripe, not paypal") };
        let Outcome::Go { message: Some(id), proof, words, context } = check(&s, &m.env(), &r).unwrap() else { panic!() };
        assert_eq!((proof.as_str(), words.as_deref(), context.as_deref()), ("quote:u1", Some("use  Stripe, not paypal"), Some("the founder means the EU shop")));
        let row = ledger::message(&s, id).unwrap().unwrap();
        assert_eq!((row.channel.as_str(), row.peer.as_deref(), row.thread.as_deref(), row.tier, row.proof.as_deref(), row.kind.as_str()), ("session", Some(ME), Some("task:14"), Some(1), Some("quote:u1"), "note"));
        assert!(m.dialogs.borrow().is_empty(), "tier 1 asks for no dialog");
    }

    #[test]
    fn peer_messages_and_notifications_never_reach_the_gate_as_typed() {
        // The transcript reader drops them (see transcript::typed_prompts); here no typed prompt
        // has the words, so the quote fails.
        let m = Machine::new();
        let s = linked(&m);
        let o = check(&s, &m.env(), &note("approve it", "approve task fourteen now")).unwrap();
        assert!(reason(&o).contains("not in a prompt that you typed"), "{o:?}");
    }

    #[test]
    fn old_used_and_pre_link_prompts_fail() {
        let m = Machine::new();
        let s = linked(&m);
        m.typed("old", PROMPT_SECS + 1.0, "use stripe for payments");
        assert!(reason(&check(&s, &m.env(), &note("a", "use stripe for payments")).unwrap()).contains("older than 30 minutes"));
        m.prompts.borrow_mut().clear();
        m.typed("pre", 120.0, "use stripe for payments");
        assert!(reason(&check(&s, &m.env(), &note("b", "use stripe for payments")).unwrap()).contains("before you linked"));
        m.prompts.borrow_mut().clear();
        m.typed("u2", 10.0, "use stripe for payments and ship the cart and fix the logo");
        for (i, q) in ["use stripe for payments", "ship the cart", "fix the logo"].into_iter().enumerate() {
            assert!(matches!(check(&s, &m.env(), &note(&format!("n{i}"), q)).unwrap(), Outcome::Go { .. }), "{q}");
        }
        let o = check(&s, &m.env(), &note("n4", "and ship the")).unwrap();
        assert!(reason(&o).contains("authorized 3 instructions"), "{o:?}");
        assert!(reason(&check(&s, &m.env(), &note("n5", "use stripe")).unwrap()).contains("at least 3"), "a short quote");
    }

    #[test]
    fn a_prompt_older_than_the_builder_s_last_message_can_t_answer_it() {
        let m = Machine::new();
        let s = linked(&m);
        m.typed("u1", 20.0, "go with option one please");
        let out = ledger::session_message(&s, &SessionIncoming { direction: "out", peer: ME, thread: "task:14", tier: 0, proof: "none", kind: "question", product: None, task: Some(14), text: "Which provider?", expires: None, reply_to: None }, NOW - 15.0).unwrap();
        ledger::delivered(&s, out, NOW - 10.0).unwrap();
        let r = req(Action::Answer { task: 14, overrides: false }, "1", Some("go with option one"));
        assert!(reason(&check(&s, &m.env(), &r).unwrap()).contains("older than the builder's last message"));
        m.typed("u2", 5.0, "go with option one please");
        assert!(matches!(check(&s, &m.env(), &r).unwrap(), Outcome::Go { .. }), "a newer prompt answers");
    }

    #[test]
    fn a_forged_session_id_is_ignored() {
        let m = Machine::new();
        let s = Store::memory();
        // Only another session is linked. Whatever id the command's environment names, the gate
        // knows the caller only from the process tree (`Env::caller`), so this session is not linked.
        ledger::link(&s, "other-session", 77, 5.0, "presence", NOW + LINK_SECS, NOW - 60.0).unwrap();
        m.typed("u1", 10.0, "use stripe for payments");
        assert!(reason(&check(&s, &m.env(), &note("x", "use stripe for payments")).unwrap()).contains("not linked"));
        let caller = caller_from(4242, Some(r#"{"pid":4242,"sessionId":"real-id","cwd":"/w/jazari","kind":"interactive","entrypoint":"cli"}"#), Some(1000));
        assert_eq!(caller, Caller::Session { id: "real-id".into(), pid: 4242, started: 1000, project: "jazari".into() });
    }

    #[test]
    fn headless_runs_and_unlinked_sessions_are_refused() {
        for file in [None, Some(r#"{"pid":9,"sessionId":"x","kind":"sdk","entrypoint":"sdk-cli"}"#), Some(r#"{"pid":8,"sessionId":"x","kind":"interactive","entrypoint":"cli"}"#), Some("not json")] {
            assert!(matches!(caller_from(9, file, Some(1)), Caller::Headless(_)), "{file:?}");
        }
        let m = Machine::new();
        let s = Store::memory();
        *m.caller.borrow_mut() = Caller::Headless("A `claude -p` run".into());
        assert!(reason(&check(&s, &m.env(), &note("x", "use stripe for payments")).unwrap()).contains("can't send instructions"));
        assert!(matches!(check(&s, &m.env(), &req(Action::Read, "status", None)).unwrap(), Outcome::Go { message: None, .. }), "reads always work");
        *m.caller.borrow_mut() = Caller::Session { id: ME.into(), pid: 4242, started: 1000, project: "jazari".into() };
        let o = check(&s, &m.env(), &req(Action::Approve { task: 14 }, "/approve 14", None)).unwrap();
        assert!(reason(&o).contains("not linked"), "{o:?}");
        assert!(m.dialogs.borrow().is_empty(), "an unlinked session gets no dialog");
    }

    #[test]
    fn a_link_ends_with_its_process() {
        let m = Machine::new();
        let s = linked(&m);
        m.typed("u1", 10.0, "use stripe for payments");
        m.alive.set(false);
        assert!(reason(&check(&s, &m.env(), &note("x", "use stripe for payments")).unwrap()).contains("ended"));
        assert!(ledger::live_link(&s, ME, NOW).unwrap().is_none());
        m.alive.set(true);
        let s = linked(&m);
        *m.caller.borrow_mut() = Caller::Session { id: ME.into(), pid: 4242, started: 2000, project: "jazari".into() };
        assert!(reason(&check(&s, &m.env(), &note("x", "use stripe for payments")).unwrap()).contains("ended"), "a reused pid has another start time");
    }

    #[test]
    fn linking_needs_the_founder_s_step() {
        let m = Machine::new();
        let s = Store::memory();
        let o = check(&s, &m.env(), &req(Action::Link, "", None)).unwrap();
        assert!(matches!(o, Outcome::Go { proof: ref p, .. } if p == "presence"), "{o:?}");
        assert_eq!(m.dialogs.borrow().as_slice(), ["jazari: session jazari (3f2a91c0) asks to link this session to send instructions to the builder"]);
        let link = ledger::live_link(&s, ME, NOW).unwrap().unwrap();
        assert_eq!((link.pid, link.started, link.ends), (4242, 1000.0, NOW + LINK_SECS));
        // Without a dialog, the code goes to jazari's own prompt, never to Telegram.
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        m.telegram.set(true);
        let s = Store::memory();
        let Outcome::Waiting { card, .. } = check(&s, &m.env(), &req(Action::Link, "", None)).unwrap() else { panic!() };
        assert_eq!(card, None);
    }

    #[test]
    fn tier_two_asks_in_this_process_once_per_two_minutes() {
        let m = Machine::new();
        let s = linked(&m);
        let r = Request { detail: Some("deploy: staging"), ..req(Action::Approve { task: 14 }, "/approve 14", None) };
        let o = check(&s, &m.env(), &r).unwrap();
        assert!(matches!(o, Outcome::Go { proof: ref p, .. } if p == "presence"), "{o:?}");
        assert_eq!(m.dialogs.borrow().last().unwrap(), "jazari: session jazari (3f2a91c0) asks to approve #14: deploy: staging");
        let r2 = req(Action::Retry { task: 15 }, "/retry 15", None);
        assert!(reason(&check(&s, &m.env(), &r2).unwrap()).contains("less than 2 minutes"));
        m.later(DIALOG_SECS + 1.0);
        m.pass.set(false);
        assert!(reason(&check(&s, &m.env(), &r2).unwrap()).contains("Not confirmed"));
    }

    #[test]
    fn without_a_dialog_tier_two_waits_for_a_code_or_is_refused() {
        let m = Machine::new();
        m.presence.set(false);
        let s = linked(&m);
        let r = req(Action::Approve { task: 14 }, "/approve 14", None);
        assert_eq!(reason(&check(&s, &m.env(), &r).unwrap()), NO_SECOND_FACTOR, "no code and no dialog");
        m.telegram.set(true);
        assert_eq!(reason(&check(&s, &m.env(), &req(Action::Approve { task: 15 }, "/approve 15", None)).unwrap()), NO_SECOND_FACTOR, "Telegram alone is not enough");
        m.totp.set(true);
        let Outcome::Waiting { message, card: Some(card), until } = check(&s, &m.env(), &req(Action::Approve { task: 16 }, "/approve 16", None)).unwrap() else { panic!() };
        assert_eq!(until, NOW + CONFIRM_SECS);
        let c = ledger::card(&s, card).unwrap().unwrap();
        assert!(c.text.contains("A session on your Mac asks to approve #16") && !c.text.contains(ME) && !c.text.contains("jazari ("), "only the task and the action: {}", c.text);
        assert_eq!(c.buttons, [("✅ Confirm".to_string(), format!("/confirm-request {message}")), ("❌ Refuse".to_string(), format!("/refuse-request {message}"))]);
        assert_eq!(c.task, None, "the task's own card stays open");
        assert_eq!(ledger::message(&s, message).unwrap().unwrap().status, "awaiting_confirm");
        m.telegram.set(false);
        let Outcome::Waiting { card: None, .. } = check(&s, &m.env(), &req(Action::Approve { task: 17 }, "/approve 17", None)).unwrap() else { panic!() };
        m.later(1.0);
        let o = check(&s, &m.env(), &req(Action::Approve { task: 18 }, "/approve 18", None)).unwrap();
        assert!(matches!(o, Outcome::Waiting { .. }), "{o:?}");
        let o = check(&s, &m.env(), &req(Action::Approve { task: 19 }, "/approve 19", None)).unwrap();
        assert!(reason(&o).contains("already wait for you"), "at most 3 wait: {o:?}");
    }

    #[test]
    fn a_code_confirms_a_waiting_request_once() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        m.telegram.set(true);
        let s = linked(&m);
        let Outcome::Waiting { message, card: Some(card), .. } = check(&s, &m.env(), &req(Action::Approve { task: 14 }, "/approve 14", None)).unwrap() else { panic!() };
        let secret = b"12345678901234567890";
        let now = NOW + 60.0;
        let wrong = confirm_with_code(&s, message, "000000", "telegram:C1", Some(secret), &|_, _| true, now).unwrap();
        assert!(wrong.unwrap_err().contains("wrong"));
        let code = crate::totp::code_at(secret, now);
        let ok = confirm_with_code(&s, message, &code, &format!("telegram:C{card}"), Some(secret), &|_, _| true, now).unwrap().unwrap();
        assert_eq!((ok.text.as_str(), ok.status.as_str(), ok.proof.as_deref()), ("/approve 14", "acted", Some(format!("telegram:C{card}").as_str())));
        assert!(confirm_with_code(&s, message, &code, "telegram:C1", Some(secret), &|_, _| true, now).unwrap().unwrap_err().contains("doesn't wait"), "it runs once");
        // The same code can't confirm another request.
        m.later(DIALOG_SECS);
        let Outcome::Waiting { message: other, .. } = check(&s, &m.env(), &req(Action::Approve { task: 15 }, "/approve 15", None)).unwrap() else { panic!() };
        let again = confirm_with_code(&s, other, &code, "totp", Some(secret), &|_, _| true, now + 1.0).unwrap().unwrap_err();
        assert!(again.contains(&format!("M{message}")), "{again}");
        // An expired request takes no code.
        let late = NOW + DIALOG_SECS + CONFIRM_SECS + 1.0;
        let expired = confirm_with_code(&s, other, &crate::totp::code_at(secret, late), "totp", Some(secret), &|_, _| true, late).unwrap().unwrap_err();
        assert!(expired.contains("expired"), "{expired}");
        assert_eq!(ledger::message(&s, other).unwrap().unwrap().status, "ignored");
    }

    #[test]
    fn a_refusal_needs_no_code() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        let s = linked(&m);
        let Outcome::Waiting { message, .. } = check(&s, &m.env(), &req(Action::Resume, "/resume", None)).unwrap() else { panic!() };
        assert_eq!(refuse_request(&s, message, NOW + 1.0).unwrap(), Ok(()));
        assert!(refuse_request(&s, message, NOW + 2.0).unwrap().is_err());
        assert!(confirm_with_code(&s, message, "123456", "totp", Some(b"k"), &|_, _| true, NOW + 3.0).unwrap().unwrap_err().contains("doesn't wait"));
    }

    #[test]
    fn repeats_are_refused_for_an_hour() {
        let m = Machine::new();
        let s = linked(&m);
        m.typed("u1", 10.0, "use stripe for payments, use stripe for payments");
        assert!(matches!(check(&s, &m.env(), &note("Use Stripe", "use stripe for payments")).unwrap(), Outcome::Go { .. }));
        let o = check(&s, &m.env(), &note("use  stripe", "use stripe for payments")).unwrap();
        assert!(reason(&o).contains("repeat"), "{o:?}");
        m.later(REPEAT_SECS + 1.0);
        m.typed("u2", 10.0, "use stripe for payments");
        assert!(matches!(check(&s, &m.env(), &note("use stripe", "use stripe for payments")).unwrap(), Outcome::Go { .. }), "after an hour");
    }

    #[test]
    fn a_thread_limit_halts_the_thread_with_one_note() {
        let m = Machine::new();
        let s = linked(&m);
        for i in 0..PER_THREAD {
            m.typed(&format!("u{i}"), 1.0, &format!("note number {i} for the shop"));
            let o = check(&s, &m.env(), &note(&format!("note {i}"), Box::leak(format!("note number {i} for").into_boxed_str()))).unwrap();
            assert!(matches!(o, Outcome::Go { .. }), "{i}: {o:?}");
        }
        m.typed("last", 1.0, "one more note for the shop");
        let o = check(&s, &m.env(), &note("one more", "one more note")).unwrap();
        assert!(reason(&o).contains("halted"), "{o:?}");
        assert!(ledger::halted(&s, "task:14", NOW).unwrap().is_some());
        m.typed("after", 1.0, "and another note here");
        assert!(reason(&check(&s, &m.env(), &note("another", "and another note")).unwrap()).contains("is halted"));
        let notes = ledger::undelivered(&s, ME, NOW).unwrap();
        assert_eq!(notes.len(), 1, "one note per halt");
        assert!(notes[0].text.contains("halted task:14"), "{}", notes[0].text);
        // Another thread is still open.
        m.typed("other", 1.0, "a note for task fifteen");
        let o = check(&s, &m.env(), &req(Action::Note { task: 15 }, "x", Some("note for task fifteen"))).unwrap();
        assert!(matches!(o, Outcome::Go { .. }), "{o:?}");
    }

    #[test]
    fn a_session_limit_counts_every_thread() {
        let m = Machine::new();
        let s = linked(&m);
        for i in 0..PER_SESSION {
            m.typed(&format!("u{i}"), 1.0, &format!("note number {i} for the shop"));
            let r = req(Action::Note { task: 100 + i }, &format!("n{i}"), Some(Box::leak(format!("note number {i} for").into_boxed_str())));
            assert!(matches!(check(&s, &m.env(), &r).unwrap(), Outcome::Go { .. }), "{i}");
        }
        m.typed("last", 1.0, "one more note for the shop");
        let o = check(&s, &m.env(), &req(Action::Note { task: 999 }, "x", Some("one more note"))).unwrap();
        assert!(reason(&o).contains("from this session"), "{o:?}");
    }

    #[test]
    fn builder_messages_go_to_linked_sessions_within_the_limit() {
        let s = Store::memory();
        ledger::link(&s, ME, 4242, 1000.0, "presence", NOW + LINK_SECS, NOW - 60.0).unwrap();
        for i in 0..OUT_PER_THREAD {
            assert_eq!(to_sessions(&s, "task:14", "question", Some(14), &format!("question {i}"), NOW + i as f64).unwrap().len(), 1);
        }
        assert!(to_sessions(&s, "task:14", "question", Some(14), "one more", NOW + 10.0).unwrap().is_empty());
        assert!(ledger::halted(&s, "task:14", NOW + 10.0).unwrap().is_some());
        let waiting = ledger::undelivered(&s, ME, NOW + 11.0).unwrap();
        assert_eq!(waiting.len() as i64, OUT_PER_THREAD + 1, "the questions and one halt note");
        assert!(waiting.last().unwrap().text.contains("halted task:14"));
        assert_eq!(to_sessions(&s, "task:15", "receipt", Some(15), "M52 · done", NOW + 12.0).unwrap().len(), 1, "another thread is open");
        assert!(to_sessions(&Store::memory(), "task:14", "question", None, "nobody linked", NOW).unwrap().is_empty());
    }

    #[test]
    fn a_confirmation_runs_the_command_that_the_card_names() {
        assert_eq!(Action::Approve { task: 14 }.command("/approve 15"), Ok("/approve 14".into()), "the action decides, never the text");
        assert_eq!(Action::Resume.command("/new evil"), Ok("/resume".into()));
        assert_eq!(Action::Answer { task: 14, overrides: true }.command("/answer 14 override: ship it"), Ok("/answer 14 override: ship it".into()));
        assert!(Action::Answer { task: 14, overrides: true }.command("/answer 15 override: ship it").is_err());
        assert!(Action::Answer { task: 14, overrides: true }.command("/approve 14").is_err());
        assert_eq!(Action::NewWork { product: Some("shop".into()) }.command("/task shop add a cart"), Ok("/task shop add a cart".into()));
        assert!(Action::NewWork { product: None }.command("/approve 3").is_err());
        assert!(Action::Setting { what: "mode".into(), product: None }.command("/mode shop autonomous").is_ok());
        assert!(Action::Setting { what: "mode".into(), product: None }.command("/ci shop on").is_err());
        assert!(Action::Setting { what: "auto-answer".into(), product: None }.command("/autoanswer shop off").is_ok());
        assert!(Action::Setting { what: "ci".into(), product: None }.command("/autoanswer shop off").is_err());
        // The card shows a command with the session's own words in full.
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        m.telegram.set(true);
        let s = linked(&m);
        let Outcome::Waiting { message, card: Some(card), .. } = check(&s, &m.env(), &req(Action::NewWork { product: Some("shop".into()) }, "/task shop add a cart", None)).unwrap() else { panic!() };
        assert!(ledger::card(&s, card).unwrap().unwrap().text.contains("It runs: /task shop add a cart"));
        assert_eq!(ledger::message(&s, message).unwrap().unwrap().text, "/task shop add a cart");
        let o = check(&s, &m.env(), &req(Action::Approve { task: 20 }, "/approve 21", None)).unwrap();
        let Outcome::Waiting { message, .. } = o else { panic!("{o:?}") };
        assert_eq!(ledger::message(&s, message).unwrap().unwrap().text, "/approve 20");
        assert!(matches!(check(&s, &m.env(), &req(Action::NewWork { product: None }, "/approve 3", None)).unwrap(), Outcome::Refused { message: None, .. }));
    }

    #[test]
    fn a_new_authenticator_key_needs_the_dialog_and_forgets_used_codes() {
        let m = Machine::new();
        let s = Store::memory();
        ledger::claim_totp_step(&s, u64::MAX / 2, "M1", NOW).unwrap();
        let saved = RefCell::new(Vec::new());
        let save = |k: &[u8]| -> anyhow::Result<()> {
            saved.borrow_mut().push(k.to_vec());
            Ok(())
        };
        m.pass.set(false);
        assert!(totp_setup(&s, &m.env(), "mac", &save).is_err());
        assert!(saved.borrow().is_empty(), "nothing changes without the dialog");
        m.pass.set(true);
        let text = totp_setup(&s, &m.env(), "mac", &save).unwrap();
        assert_eq!(m.dialogs.borrow().last().unwrap(), "jazari: set up a new authenticator key");
        let key = saved.borrow()[0].clone();
        assert!(text.contains(&crate::totp::otpauth_uri(&key, "mac")), "{text}");
        assert_eq!(ledger::claim_totp_step(&s, 1, "M2", NOW).unwrap(), None, "the old used codes are forgotten");
    }

    #[test]
    fn the_terminal_needs_no_link_and_asks_for_tier_two() {
        let m = Machine::new();
        *m.caller.borrow_mut() = Caller::Terminal;
        let s = Store::memory();
        assert_eq!(check(&s, &m.env(), &req(Action::Deny { task: 1 }, "/deny 1", None)).unwrap(), go(None, "terminal"));
        assert_eq!(check(&s, &m.env(), &req(Action::Approve { task: 1 }, "/approve 1", None)).unwrap(), go(None, "presence"));
        assert_eq!(m.dialogs.borrow().as_slice(), ["jazari: approve #1"]);
        m.presence.set(false);
        assert_eq!(check(&s, &m.env(), &req(Action::Approve { task: 1 }, "/approve 1", None)).unwrap(), go(None, "terminal"));
    }
}
