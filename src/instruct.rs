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
    #[allow(dead_code)] // reads need no gate today; the tier is kept for callers that ask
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
    /// Hold one task until it is resumed.
    PauseTask { task: i64 },
    /// A reply to a builder message on a thread.
    #[allow(dead_code)] // for replies to the supervisor's messages
    Reply { thread: String },
    /// Approve a deploy, spend or contact.
    Approve { task: i64 },
    Accept { proposal: i64 },
    Retry { task: i64 },
    /// `new`, `idea`, `task`, `job`.
    NewWork { product: Option<String> },
    Resume,
    /// Queue a paused task again.
    ResumeTask { task: i64 },
    /// Close a product: it leaves the lists and its tasks stop. Its repo and its data stay.
    Close { product: String },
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
            Action::Note { .. } | Action::Deny { .. } | Action::Cancel { .. } | Action::Stop { .. } | Action::Pause | Action::PauseTask { .. } | Action::Top { .. } | Action::Reply { .. } => 1,
            Action::Answer { overrides, .. } => if *overrides { 2 } else { 1 },
            Action::Approve { .. } | Action::Accept { .. } | Action::Retry { .. } | Action::NewWork { .. } | Action::Resume | Action::ResumeTask { .. } | Action::Close { .. } | Action::Setting { .. } | Action::Link | Action::OpenThread { .. } => 2,
        }
    }

    /// The thread that the instruction is on: `task:<n>`, `product:<name>` or `supervisor`.
    pub fn thread(&self) -> String {
        match self {
            Action::Note { task } | Action::Answer { task, .. } | Action::Deny { task } | Action::Cancel { task } | Action::Stop { task } | Action::Top { task } | Action::PauseTask { task } | Action::ResumeTask { task } | Action::Approve { task } | Action::Retry { task } => format!("task:{task}"),
            Action::Reply { thread } | Action::OpenThread { thread } => thread.clone(),
            Action::NewWork { product: Some(p) } | Action::Setting { product: Some(p), .. } | Action::Close { product: p } => format!("product:{p}"),
            _ => "supervisor".into(),
        }
    }

    /// The ledger kind of the instruction's message.
    fn kind(&self) -> &'static str {
        match self {
            Action::Note { .. } | Action::Reply { .. } => "note",
            Action::Answer { .. } => "answer",
            Action::Approve { .. } | Action::Deny { .. } | Action::Accept { .. } => "approval",
            Action::Stop { .. } | Action::Cancel { .. } | Action::Pause | Action::PauseTask { .. } => "stop",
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
            Action::ResumeTask { task } => Some(format!("/resume_task {task}")),
            Action::Close { product } => Some(format!("/close {product}")),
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
            Action::PauseTask { task } => format!("pause #{task}"),
            Action::ResumeTask { task } => format!("resume #{task}"),
            Action::Close { product } => format!("close {product}: it leaves the lists and its tasks stop"),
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

/// Shows a prompt in the terminal and reads the code that the founder types.
pub type ReadCodeFn = dyn Fn(&str) -> Option<String>;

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
    /// The authenticator secret, when one is set up.
    pub secret: Box<dyn Fn() -> Option<Vec<u8>>>,
    /// Shows this text in the founder's own terminal and reads the code that they type there.
    /// None when no terminal is attached, as for a process that a session started in the
    /// background.
    pub read_code: Box<ReadCodeFn>,
}

impl Env {
    pub fn real() -> Self {
        Env {
            now: Box::new(crate::now),
            caller: Box::new(detect),
            prompts: Box::new(|id| transcript_of(id).map(|p| crate::transcript::typed_prompts(&p)).unwrap_or_default()),
            alive: Box::new(alive),
            presence: Box::new(crate::presence::strict_available),
            confirm: Box::new(crate::presence::strict_confirm),
            totp: Box::new(crate::totp::is_set_up),
            telegram: Box::new(|| crate::jazari::secrets::get(crate::jazari::secrets::TELEGRAM_CHAT).is_some()),
            secret: Box::new(crate::totp::load),
            read_code: Box::new(|prompt| {
                use std::io::IsTerminal;
                if !std::io::stdin().is_terminal() {
                    return None;
                }
                crate::jazari::read_secret(prompt).ok().map(|c| c.trim().to_string()).filter(|c| !c.is_empty())
            }),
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
    /// The id of the chat question (`--question q…`) that a short answer answers. Only an answer
    /// takes one; see [`short_answer`].
    pub question: Option<&'a str>,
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
        // Where the computer can't ask for Touch ID, the authenticator code stands in for it. The
        // code is typed in the terminal, so a process with no terminal can't give it.
        Caller::Terminal if tier == 2 && (env.totp)() => {
            let request = format!("T{}", now as i64);
            let Some(code) = (env.read_code)(&format!("jazari: {}. Code from your authenticator app: ", req.action.describe())) else {
                return Ok(refused(None, "This needs the code from your authenticator app, typed in a terminal of your own."));
            };
            return Ok(match check_code(store, (env.secret)().as_deref(), &request, now + DIALOG_SECS, &code, now)? {
                Ok(()) => go(None, "totp"),
                Err(why) => refused(None, &why),
            });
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
    // The question is part of the stored text, so "yes" to two questions is not a repeat.
    let text = match req.question {
        Some(q) => format!("{text} --question {}", q.trim()),
        None => text,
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
    // A short answer names the chat question that it answers, and that question offered it.
    let short = match (req.question, &req.action) {
        (None, _) => None,
        (Some(q), Action::Answer { task, overrides: false }) => {
            let answer = answer_of(req.text, *task);
            match short_answer(store, *task, q, answer, now)? {
                Ok(s) => Some(ShortQuote { answer, question: q.trim(), task: *task, asked: s.asked, offered: s.offered }),
                Err(why) => return refuse(&why),
            }
        }
        (Some(_), _) => return refuse("--question goes only with `jazari build answer` and a short answer: yes, no, an option's number or its label."),
    };
    let quote = match (req.quote, tier) {
        (Some(q), _) => match quote_check(store, env, &id, &link, &thread, q, short.as_ref(), now)? {
            Ok(p) => Some((q.trim().to_string(), p)),
            Err(why) if short.is_none() && matches!(req.action, Action::Answer { .. }) && why.starts_with("A quote needs") => {
                return refuse(&format!("{why} A short answer (yes, no, an option's number or its label) also needs --question with the id of the question that it answers."));
            }
            Err(why) => return refuse(&why),
        },
        (None, 1) if short.is_some() => return refuse("A short answer needs your words too. Add --quote with the answer as you typed it, such as --quote \"yes\"."),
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

// ---------- short answers to the chat's questions ----------

/// The words that a founder's prompt may hold around a short answer, such as "yes please" or
/// "go with 2". Any other word makes the prompt more than the answer.
const FILLER: [&str; 17] = ["please", "go", "with", "option", "ok", "okay", "sure", "pick", "choose", "take", "for", "to", "the", "answer", "thanks", "jazari", "recommended"];
/// The most filler words around a short answer.
const MAX_FILLER: usize = 3;

/// What a short answer to a question of jazari's chat means, once [`short_answer`] checked it.
#[derive(Clone, Debug, PartialEq)]
pub enum Short {
    /// The offered option with this number and stored label. It goes to the task as a pick in the
    /// dashboard does: the worker reads "the founder chose option N", not the founder's words.
    Pick { number: usize, label: String },
    /// Yes to the answer that the chat proposed, when no option of the question holds it: the
    /// proposal's text goes to the task, as jazari's words that the founder accepted.
    Proposal(String),
    /// No to the answer that the chat proposed: nothing goes to the task, which keeps waiting.
    Decline,
}

/// A short answer that [`short_answer`] accepted.
#[derive(Clone, Debug, PartialEq)]
pub struct ShortAnswer {
    pub means: Short,
    /// When the chat asked the question. The founder's words must come after it.
    pub asked: f64,
    /// Each short answer that the question could take, as words: yes and no, each number and
    /// each label. A prompt that holds two of them answers nothing.
    pub offered: Vec<Vec<String>>,
}

/// A short answer as the quote check needs it.
struct ShortQuote<'a> {
    answer: &'a str,
    question: &'a str,
    task: i64,
    asked: f64,
    offered: Vec<Vec<String>>,
}

/// The answer in an answer's text `/answer <task> <answer>`.
fn answer_of(text: &str, task: i64) -> &str {
    text.trim().strip_prefix(&format!("/answer {task}")).unwrap_or(text).trim()
}

/// A text's words, in lower case, without the punctuation around them.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).filter(|w| !w.is_empty()).collect()
}

/// A prompt's words like [`words`], but a `#` stays, so "#2" names task 2 and is not option 2.
fn prompt_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '#').to_lowercase()).filter(|w| !w.is_empty()).collect()
}

/// Whether `hay` holds the words of `needle` in a row.
fn holds(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Checks that a typed prompt is only the short answer: the answer once, no other answer that
/// the question takes, a reference to the task (`#275`, `task 275`) or the question id, and at
/// most [`MAX_FILLER`] filler words. "fix the 2 failing tests" is not the answer 2. Gives whether
/// the prompt names the task or the question.
fn bare_answer(prompt: &str, s: &ShortQuote) -> Result<bool, String> {
    let toks = prompt_words(prompt);
    let answer = words(s.answer);
    let shown = crate::hook::truncate(&prompt.split_whitespace().collect::<Vec<_>>().join(" "), 80);
    let more = format!("The founder's prompt \"{shown}\" is more than the answer. A short answer counts only from a prompt that is just the answer, such as \"yes\", \"2\" or \"go with 2\", and the task (\"yes for #{}\") when more than one task waits. Ask the founder again.", s.task);
    let at: Vec<usize> = (0..toks.len()).filter(|&i| toks.get(i..i + answer.len()) == Some(&answer[..])).collect();
    let [i] = at[..] else {
        return Err(if at.is_empty() { "Those words are not in a prompt that you typed in this session.".into() } else { more });
    };
    // The task or the question named around the answer: "yes for #275", "2 for task 275".
    let (number, reference, id) = (s.task.to_string(), format!("#{}", s.task), s.question.to_lowercase());
    let mut named = false;
    let mut unnamed = |part: &[String]| -> Vec<String> {
        let mut out = Vec::new();
        let mut k = 0;
        while k < part.len() {
            if part[k] == reference || part[k] == id {
                named = true;
            } else if part[k] == "task" && part.get(k + 1) == Some(&number) {
                named = true;
                k += 1;
            } else {
                out.push(part[k].clone());
            }
            k += 1;
        }
        out
    };
    let (left, right) = (unnamed(&toks[..i]), unnamed(&toks[i + answer.len()..]));
    if s.offered.iter().any(|c| *c != answer && (holds(&left, c) || holds(&right, c))) {
        return Err(format!("The founder's prompt \"{shown}\" holds more than one answer. Ask the founder again."));
    }
    if left.iter().chain(&right).any(|w| !FILLER.contains(&w.as_str())) {
        return Err(more);
    }
    let filler = left.len() + right.len();
    if filler > MAX_FILLER {
        return Err(more);
    }
    Ok(named)
}

/// Whether a text that a short answer would send needs the founder's own step: an override of
/// a hard line, or the words of [`risky_free_text`].
fn needs_own_step(text: &str) -> bool {
    text.trim().to_ascii_lowercase().starts_with("override:") || risky_free_text(text)
}

/// Checks a short answer (yes, no, an option's number or its label) to the chat question `id`
/// about `task`, and says what it means. The question must exist, be about this task, and still
/// be the task's question: the task still waits on it, and the chat asked nothing newer about
/// the task. The answer must be one that the question offered:
/// - yes or no only when the question proposed exactly one answer, and its ask, if one opened,
///   is still open;
/// - a number only when the options are in the order that they had when the chat asked;
/// - a label only of an option of the task's question.
///
/// A short answer never sends an override or risky text ([`risky_free_text`]): that needs the
/// founder's own step. A task that waits for an approval, or whose question crosses a hard line,
/// takes no short answer. The error says what to do.
pub fn short_answer(store: &Store, task: i64, id: &str, answer: &str, now: f64) -> anyhow::Result<Result<ShortAnswer, String>> {
    const AGAIN: &str = "Ask the founder again.";
    let id = id.trim();
    if id.len() < 2 || !id.starts_with('q') || !id[1..].chars().all(|c| c.is_ascii_digit()) {
        return Ok(Err(format!("\"{id}\" is not a question id. A question id looks like q1796717254607.")));
    }
    let Some(t) = store.task(task)? else { return Ok(Err(format!("there is no task #{task}."))) };
    let events = ledger::chat_question(store, id)?;
    if events.is_empty() {
        return Ok(Err(format!("jazari asked no question {id}. `jazari build events --format json` shows the id of each question as `question`.")));
    }
    let mine: Vec<&crate::jazari::feed::Event> = events.iter().filter(|e| e.task == Some(task)).collect();
    let Some(asked) = mine.iter().map(|e| e.at).reduce(f64::max) else {
        let about = events.iter().find_map(|e| e.task).map(|n| format!(" (it is about task #{n})")).unwrap_or_default();
        return Ok(Err(format!("{id} is not a question about task #{task}{about}. {AGAIN}")));
    };
    if t.status != "blocked" {
        let why = match store.last_answer(task)? {
            Some(a) => format!("it was answered at {} {}", clock(a.at), a.place()),
            None => format!("the task is {} now", t.status),
        };
        return Ok(Err(format!("{id} is no longer the question of task #{task} ({why}). {AGAIN}")));
    }
    if t.approval.is_some() {
        return Ok(Err(format!("task #{task} waits for an approval, which takes no short answer. Only the founder approves it, with their own step: `jazari build approve {task}` asks for it.")));
    }
    let Some(stored) = t.question.as_deref() else { return Ok(Err(format!("task #{task} asks nothing now. {AGAIN}"))) };
    // The recommendation of a hard-line question can be the chat's own proposal, which then
    // passes the override check. So no short answer decides such a question.
    if ledger::hard_line(store, task)? {
        return Ok(Err(format!("task #{task}'s question crosses a hard line, so it takes no short answer. The founder answers it in the dashboard or in their own terminal, with Touch ID.")));
    }
    if asked < t.updated {
        return Ok(Err(format!("{id} is no longer the question of task #{task} (the task asked again at {}). {AGAIN}", clock(t.updated))));
    }
    if let Some((last, at)) = ledger::last_chat_question(store, task)?.filter(|(last, _)| last != id) {
        return Ok(Err(format!("{id} is no longer the question of task #{task} (jazari asked {last} at {}). {AGAIN}", clock(at))));
    }
    let q = crate::jazari::asks::Question::parse(stored);
    let proposals = proposals_of(&mine, task);
    let plain = |label: &str| {
        let l = label.trim().to_lowercase();
        l.strip_suffix("(recommended)").unwrap_or(&l).trim().to_string()
    };
    let listed = {
        let options: Vec<String> = q.choices.iter().enumerate().map(|(i, c)| format!("{}. {}", i + 1, c.label.trim())).collect();
        let options = if options.is_empty() { "It offers no options".to_string() } else { format!("Its options: {}", options.join(", ")) };
        let yes = if proposals.len() == 1 { "; yes or no answers jazari's proposed answer" } else { "" };
        format!("{options}{yes}. Anything else is the founder's own words: send it without --question, with --quote holding at least {QUOTE_WORDS} of them.")
    };
    let mut offered: Vec<Vec<String>> = ["yes", "y", "no", "n"].iter().map(|w| vec![w.to_string()]).collect();
    offered.extend((1..=q.choices.len()).map(|n| vec![n.to_string()]));
    offered.extend(q.choices.iter().map(|c| words(&plain(&c.label))).filter(|w| !w.is_empty()));
    let given = answer.trim().trim_end_matches(['.', '!']).trim().to_lowercase();
    let own_step = |what: &str| format!("{what} needs the founder's own step, because it overrides a hard line, or it would push or merge into main, delete data or a branch, or change the checks or the allowed hosts. The founder answers it in the dashboard or in their own terminal.");
    let means = match given.as_str() {
        "yes" | "y" | "no" | "n" => {
            let text = match &proposals[..] {
                [] => return Ok(Err(format!("{id} proposed no answer for task #{task}, so yes or no doesn't answer it. {listed}"))),
                [one] => one.clone(),
                _ => return Ok(Err(format!("{id} proposed more than one answer for task #{task}, so yes or no doesn't say which one. Answer with an option's label, or with the founder's own words."))),
            };
            if ledger::chat_ask_open(store, task, &text, now)? == Some(false) {
                return Ok(Err(format!("jazari's proposed answer in {id} was answered or ended in another place. {AGAIN}")));
            }
            if given.starts_with('n') {
                Short::Decline
            } else {
                // The diagnosis put its proposal into the question (`control::diagnose::fold`):
                // as the recommended option "jazari's answer", or as the option that the
                // proposal names exactly ("Smaller steps: …"). Yes picks that option.
                let lower = text.to_lowercase();
                let held = q
                    .choices
                    .iter()
                    .position(|c| q.recommend.as_ref().is_some_and(|(r, _)| *r == c.label) && c.label == crate::control::diagnose::PROPOSED && c.effect == crate::hook::truncate(&text, 600))
                    .or_else(|| q.choices.iter().position(|c| lower.starts_with(&format!("{}:", c.label.to_lowercase()))));
                match held {
                    Some(i) => Short::Pick { number: i + 1, label: q.choices[i].label.clone() },
                    None if needs_own_step(&text) => return Ok(Err(own_step(&format!("jazari's proposed answer in {id}")))),
                    None => Short::Proposal(text),
                }
            }
        }
        _ => {
            let number = given.strip_prefix("option ").unwrap_or(&given).trim().parse::<usize>().ok();
            let i = match number {
                Some(n) if (1..=q.choices.len()).contains(&n) => {
                    // The options can be reordered after the chat asked (a diagnosis joins the
                    // question), so a number counts only when they are still in that order.
                    let then: Option<Vec<String>> = mine.iter().find_map(|e| serde_json::from_value(e.data["options"].clone()).ok());
                    if then.as_deref() != Some(&ledger::option_labels(stored)[..]) {
                        return Ok(Err(format!("the options of task #{task} may have changed order after jazari asked {id}, so the number {n} may name another option. Send the option's label instead, such as \"{}\".", q.choices[n - 1].label.trim())));
                    }
                    n - 1
                }
                Some(n) => return Ok(Err(format!("{id} offers no option {n}. {listed}"))),
                None => match q.choices.iter().position(|c| plain(&c.label) == plain(&given)) {
                    Some(i) => i,
                    None => return Ok(Err(format!("\"{}\" is not an option of {id}. {listed}", answer.trim()))),
                },
            };
            Short::Pick { number: i + 1, label: q.choices[i].label.clone() }
        }
    };
    if let Short::Pick { number, .. } = &means {
        let c = &q.choices[number - 1];
        let mut labels: Vec<String> = q.choices.iter().map(|c| plain(&c.label)).collect();
        labels.sort();
        if labels.windows(2).any(|w| w[0] == w[1]) {
            return Ok(Err(format!("two options of task #{task} have the same label, so a short answer may pick the wrong one. The founder answers it in the dashboard.")));
        }
        if needs_own_step(&c.label) || needs_own_step(&c.effect) {
            return Ok(Err(own_step(&format!("Option {number} of task #{task}"))));
        }
    }
    Ok(Ok(ShortAnswer { means, asked, offered }))
}

/// The answers that a chat question proposed for `task`, each one once: proposals of the
/// `answer` action with this task, on their own or in the asks of a diagnosis.
fn proposals_of(events: &[&crate::jazari::feed::Event], task: i64) -> Vec<String> {
    let of_task = |v: &serde_json::Value| v.as_i64().or_else(|| v.as_str().and_then(|t| t.trim().trim_start_matches('#').parse().ok())) == Some(task);
    let text = |k: &serde_json::Value| (k["action"] == "answer" && of_task(&k["args"]["task"])).then(|| k["args"]["text"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "));
    let mut out: Vec<String> = Vec::new();
    for t in events
        .iter()
        .flat_map(|e| if e.kind == crate::control::notes::DIAGNOSIS { e.data["asks"].as_array().cloned().unwrap_or_default() } else { vec![e.data.clone()] })
        .filter_map(|k| text(&k))
        .filter(|t| !t.is_empty())
    {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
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
    let presence = (env.presence)();
    if presence {
        // A second dialog for the same session within 2 minutes could be one that the founder
        // confirms out of habit. So that request waits in the Build view, where the founder
        // confirms it with `y` and Touch ID, instead of being refused.
        if ledger::gate_event_once(store, session, "dialog", now - DIALOG_SECS, now)? {
            if !(env.confirm)(&format!("jazari: {who} asks to {what}")) {
                return refuse("Not confirmed, so nothing changed.");
            }
            if let Action::Link = req.action {
                link_now(store, &*env.alive, message, session, "presence", now)?;
            }
            return Ok(go(Some(message), "presence"));
        }
    } else if !(env.totp)() {
        return refuse(NO_SECOND_FACTOR);
    }
    let until = now + CONFIRM_SECS;
    // Telegram gets a card only in away mode, with a code set up, and never for a command past
    // the hard limits.
    let command = ledger::message(store, message)?.map(|m| m.text).unwrap_or_default();
    let telegram = (env.telegram)() && (env.totp)() && !matches!(req.action, Action::Link) && phone_refusal(store, now)?.is_none() && phone_forbidden(&command, None).is_none();
    let card = if telegram {
        // The card has no task, so it never closes the task's own question card.
        let (text, buttons) = crate::jazari::commands::confirm_card(message, &what, &clock(until));
        ledger::store_card(store, Some(&format!("confirm:{message}")), None, None, &text, &buttons, now)?
    } else {
        None
    };
    let detail = match (card, presence) {
        (Some(c), _) => format!("waits for your code in Telegram (C{c}) or in the build shell, until {}", clock(until)),
        (None, true) => format!("waits for you in the Build view (y and Touch ID) or `jazari build confirm {message}`, until {}", clock(until)),
        (None, false) => format!("waits for your code in the dashboard or the build shell, until {}", clock(until)),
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
///
/// The quote of a short answer may be one word, but it must hold the answer. The prompt must
/// hold the quote as whole words ("yes" is not in "yesterday"), be newer than the question, and
/// be only the answer ([`bare_answer`]). A prompt that doesn't name the task counts only when
/// one task waits for the founder, and this session was shown the task's question before it.
/// A prompt gives one short answer, and nothing else after it.
#[allow(clippy::too_many_arguments)]
fn quote_check(store: &Store, env: &Env, session: &str, link: &ledger::Link, thread: &str, quote: &str, short: Option<&ShortQuote>, now: f64) -> anyhow::Result<Result<String, String>> {
    let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let q = norm(quote);
    match short {
        None if q.split(' ').filter(|w| !w.is_empty()).count() < QUOTE_WORDS => return Ok(Err(format!("A quote needs at least {QUOTE_WORDS} of your words."))),
        Some(s) if words(s.answer).is_empty() || !holds(&words(quote), &words(s.answer)) => {
            return Ok(Err(format!("The quote must hold the short answer \"{}\" as you typed it.", s.answer.trim())));
        }
        _ => {}
    }
    let prompts = (env.prompts)(session);
    let found = |p: &&TypedPrompt| match short {
        None => norm(&p.text).contains(&q),
        Some(_) => holds(&prompt_words(&p.text), &prompt_words(quote)),
    };
    let Some(p) = prompts.iter().rev().find(found) else {
        return Ok(Err("Those words are not in a prompt that you typed in this session.".into()));
    };
    if let Some(s) = short.filter(|s| p.at <= s.asked) {
        return Ok(Err(format!("Those words are from a prompt typed before jazari asked {}. Ask the founder again.", s.question)));
    }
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
    if let Some(s) = short {
        let named = match bare_answer(&p.text, s) {
            Ok(named) => named,
            Err(why) => return Ok(Err(why)),
        };
        let task = s.task;
        if !named && ledger::waiting_tasks(store)? > 1 {
            return Ok(Err(format!("More than one task waits for the founder, and the founder's prompt doesn't say which one. The prompt must name the task, such as \"yes for #{task}\", or the question id. Ask the founder again.")));
        }
        if !named && ledger::last_delivered(store, session, thread)?.is_none() {
            return Ok(Err(format!("This session was not shown the question of task #{task}, and the founder's prompt doesn't name the task. The prompt must name it, such as \"yes for #{task}\". Ask the founder again.")));
        }
        // The new message is not counted yet: its proof is set after this check.
        if ledger::uses_of(store, &proof)? >= 1 {
            return Ok(Err("That prompt was used already. One typed short answer authorizes one instruction. Ask the founder again.".into()));
        }
    }
    if short.is_none() && ledger::short_uses_of(store, &proof)? > 0 {
        return Ok(Err("That prompt gave a short answer already, so it authorizes nothing more. Type a new one.".into()));
    }
    // The new message is not counted yet: its proof is set after this check.
    if ledger::uses_of(store, &proof)? >= PROMPT_USES {
        return Ok(Err(format!("That prompt authorized {PROMPT_USES} instructions already. Type a new one.")));
    }
    Ok(Ok(proof))
}

/// The code (and, from Telegram, the PIN) that confirms a waiting request.
pub struct Code<'a> {
    pub code: &'a str,
    /// The PIN or passphrase, typed in the same Telegram reply as the code.
    pub pin: Option<&'a str>,
    /// `telegram:C<card>`, or `totp` for jazari's own prompt at the computer.
    pub via: &'a str,
    pub secret: Option<&'a [u8]>,
    /// The PIN's record ([`crate::totp::pin_record`]).
    pub pin_record: Option<&'a str>,
    /// Whether a process still runs: [`alive`] outside tests.
    pub alive: &'a dyn Fn(u32, u64) -> bool,
}

/// Confirms a waiting request with an authenticator code: from the paired Telegram chat after a
/// tap on its card, or from jazari's own prompt at the computer. The code is bound to this request
/// and works once. Gives the request, whose text is the command to run now, or the reason the code
/// did not count.
///
/// From Telegram, a lost or stolen phone holds both the chat and the authenticator app. So
/// Telegram also needs away mode on, no lock, a command inside the hard limits
/// ([`phone_forbidden`]), and the founder's PIN. A wrong code or PIN counts as a failure, and the
/// third failure in 24 hours locks Telegram control until the founder unlocks it at the computer.
pub fn confirm_with_code(store: &Store, id: i64, c: &Code, now: f64) -> anyhow::Result<Result<ledger::Message, String>> {
    let Some(m) = ledger::message(store, id)? else { return Ok(Err(format!("No request M{id}."))) };
    if m.channel != ledger::SESSION || m.status != "awaiting_confirm" {
        return Ok(Err(format!("M{id} doesn't wait for a confirmation ({}).", m.status.replace('_', " "))));
    }
    let phone = c.via.starts_with("telegram");
    if phone {
        if m.kind == "link" {
            return Ok(Err("A session link is confirmed only at the computer.".into()));
        }
        if let Some(why) = phone_refusal(store, now)? {
            return Ok(Err(why));
        }
        let approval = m.task.map(|t| store.task(t)).transpose()?.flatten().and_then(|t| t.approval);
        if let Some(why) = phone_forbidden(&m.text, approval.as_deref()) {
            return Ok(Err(why));
        }
        if let Err(why) = telegram_may(m.text.split_whitespace().next().unwrap_or("")) {
            return Ok(Err(why));
        }
    }
    let pending = crate::totp::Pending { id: format!("M{id}"), expires: m.expires.unwrap_or(0.0) };
    if now >= pending.expires {
        ledger::expire(store, now)?;
        return Ok(Err(crate::totp::Check::Expired.refusal().unwrap_or_default()));
    }
    if phone {
        let pin_ok = match (c.pin_record, c.pin) {
            (None, _) => return Ok(Err("No PIN is set, so Telegram can't confirm. Set one at the computer first.".into())),
            (Some(record), Some(pin)) => crate::totp::pin_matches(record, pin.trim()),
            (Some(_), None) => false,
        };
        let code_ok = c.secret.is_some_and(|s| crate::totp::matching_step(s, c.code, now).is_some());
        if !(pin_ok && code_ok) {
            return Ok(Err(phone_failure(store, &format!("a wrong code or PIN for M{id}"), now)?));
        }
    }
    let check = crate::totp::verify(c.secret, &pending, c.code, now, |step, request| ledger::claim_totp_step(store, step, request, now))?;
    if let Some(why) = check.refusal() {
        if phone && matches!(check, crate::totp::Check::Reused | crate::totp::Check::OtherRequest(_)) {
            return Ok(Err(format!("{why} {}", phone_failure(store, &format!("a used code for M{id}"), now)?)));
        }
        return Ok(Err(why));
    }
    if m.kind == "link" {
        let peer = m.peer.clone().unwrap_or_default();
        link_now(store, c.alive, id, &peer, "totp", now)?;
    }
    ledger::confirmed(store, id, c.via, if phone { "confirmed from Telegram with your code and PIN" } else { "confirmed with your code" }, now)?;
    Ok(Ok(ledger::message(store, id)?.expect("the request")))
}

/// Confirms a waiting request at the computer with Touch ID or the password, in this process. Gives
/// the request, whose text is the command to run now, or why it was not confirmed.
pub fn confirm_with_presence(store: &Store, env: &Env, id: i64, now: f64) -> anyhow::Result<Result<ledger::Message, String>> {
    let Some(m) = ledger::message(store, id)? else { return Ok(Err(format!("No request M{id}."))) };
    if m.channel != ledger::SESSION || m.status != "awaiting_confirm" || m.expires.is_none_or(|e| e <= now) {
        ledger::expire(store, now)?;
        return Ok(Err(format!("M{id} doesn't wait for a confirmation.")));
    }
    if !(env.presence)() {
        return Ok(Err("This computer can't ask for Touch ID or the password. Type the code from your authenticator app instead.".into()));
    }
    let what = if m.kind == "link" { "link a session".to_string() } else { m.text.clone() };
    if !(env.confirm)(&format!("jazari: confirm M{id}: {what}")) {
        return Ok(Err("Not confirmed, so nothing changed.".into()));
    }
    if m.kind == "link" {
        link_now(store, &*env.alive, id, m.peer.as_deref().unwrap_or_default(), "presence", now)?;
    }
    ledger::confirmed(store, id, "presence", "confirmed with Touch ID or the password", now)?;
    Ok(Ok(ledger::message(store, id)?.expect("the request")))
}

// ---------- Telegram control: away mode, the lock, the hard limits ----------

/// How long away mode lasts when the founder names no time: 12 hours.
pub const AWAY_DEFAULT_SECS: f64 = 12.0 * 3600.0;
/// The longest away mode: 72 hours.
pub const AWAY_MAX_SECS: f64 = 72.0 * 3600.0;
/// Wrong codes or PINs from Telegram that lock Telegram control, within [`PHONE_TRIES_SECS`].
pub const PHONE_TRIES: i64 = 3;
pub const PHONE_TRIES_SECS: f64 = 24.0 * 3600.0;

const AWAY_KEY: &str = "phone:away-until";
const LOCK_KEY: &str = "phone:locked";
const RESET_KEY: &str = "phone:reset";
/// The gate events that count Telegram failures.
const FAILS: (&str, &str) = ("telegram", "fail");

/// What Telegram may do now, for the dashboard's header and for the checks.
#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    /// Away mode ends at this time, while it is on.
    pub away_until: Option<f64>,
    /// When and why Telegram control was locked, while it is.
    pub locked: Option<(f64, String)>,
    /// Wrong codes or PINs that count toward the lockout now.
    pub failures: i64,
}

/// The state of Telegram control now.
pub fn phone(store: &Store, now: f64) -> anyhow::Result<Phone> {
    let locked = store.get(LOCK_KEY)?.and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok()).map(|v| (v["at"].as_f64().unwrap_or(0.0), v["why"].as_str().unwrap_or("").to_string()));
    let away_until = store.get(AWAY_KEY)?.and_then(|v| v.parse::<f64>().ok()).filter(|t| *t > now && locked.is_none());
    let since = store.get(RESET_KEY)?.and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NEG_INFINITY).max(now - PHONE_TRIES_SECS);
    let failures = ledger::gate_events_since(store, Some(FAILS.0), FAILS.1, since)?;
    Ok(Phone { away_until, locked, failures })
}

/// The requests from sessions that the founder confirmed from Telegram since `since`, newest first,
/// for the dashboard: each with its time (`updated`) and its command (`text`).
pub fn telegram_actions(store: &Store, since: f64) -> anyhow::Result<Vec<ledger::Message>> {
    ledger::telegram_confirmed(store, since)
}

/// Why Telegram may not confirm a request now: control is locked, or away mode is off.
pub fn phone_refusal(store: &Store, now: f64) -> anyhow::Result<Option<String>> {
    let p = phone(store, now)?;
    Ok(if p.locked.is_some() {
        Some(LOCKED.into())
    } else if p.away_until.is_none() {
        Some("Away mode is off, so Telegram can't confirm requests from your sessions. Confirm at the computer, or turn on away mode there first.".into())
    } else {
        None
    })
}

// ---------- what Telegram may act on ----------

/// What an instruction acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// It only shows something.
    Read,
    /// jazari's sandbox work: products, tasks, workers, their questions and approvals, the
    /// supervisor.
    Sandbox,
    /// The lock of Telegram control itself. It only takes power away.
    Lock,
    /// A session that the founder started by hand.
    Session,
    /// Anything else on this computer: settings, the guards, the disk, apps, accounts.
    Host,
}

/// The commands that only show something.
const TELEGRAM_READ: &[&str] = &["help", "status", "products", "tasks", "ask", "threads", "messages", "limits", "prefs", "plan"];
/// The commands that act only on jazari's sandbox work.
const TELEGRAM_SANDBOX: &[&str] = &[
    "use", "new", "idea", "task", "job", "run", "answer", "approve", "deny", "accept", "ignore", "cancel", "retry", "top", "pause_task", "resume_task", "discuss", "done", "feedback", "prefer",
    "forget", "mode", "autoanswer", "ci", "pause", "resume",
];

/// The reply when Telegram asks for something outside jazari's sandbox.
pub const SANDBOX_ONLY: &str = "From Telegram, jazari acts only on its own sandbox work: products, tasks, workers and the supervisor. Do this at your computer.";

/// What an action or a command acts on, by its name: a build command (`approve`, `/approve`,
/// `auto-answer`) or a request action (`session.stop`, `setting.usage_block`). A name that no
/// list knows acts on the host, so a new command stays out of Telegram until it is listed.
pub fn scope_of(name: &str) -> Scope {
    let norm = |s: &str| s.trim().trim_start_matches('/').to_ascii_lowercase().replace(['-', '_'], "");
    let n = norm(name);
    let listed = |list: &[&str]| list.iter().any(|c| norm(c) == n);
    if name.starts_with("session.") {
        Scope::Session
    } else if listed(TELEGRAM_READ) {
        Scope::Read
    } else if listed(TELEGRAM_SANDBOX) {
        Scope::Sandbox
    } else if n == "lock" {
        Scope::Lock
    } else {
        Scope::Host
    }
}

/// The founder's rule for Telegram: an instruction from Telegram is valid only for the sandbox
/// inside jazari. It may act on jazari's products, tasks, workers, their questions and approvals,
/// and the supervisor, and it may lock Telegram control. It never acts on a session that the
/// founder started by hand, and never on the computer outside the sandbox. Every Telegram path
/// asks this: the request layer's gate, the build commands, the buttons, the confirmation of a
/// session's request, and the card that asks to close apps.
pub fn telegram_may(name: &str) -> Result<(), String> {
    match scope_of(name) {
        Scope::Read | Scope::Sandbox | Scope::Lock => Ok(()),
        Scope::Session => Err(crate::jazari::commands::HOST_ONLY.into()),
        Scope::Host => Err(SANDBOX_ONLY.into()),
    }
}

/// What Telegram says to every instruction while control is locked.
pub const LOCKED: &str = "Telegram control is locked. Unlock it at the computer with `jazari build unlock` (it asks for Touch ID or your password).";
const UNLOCK: &str = "Unlock it at the computer with `jazari build unlock` (it asks for Touch ID or your password).";

/// Records an event of Telegram control in the message ledger, so the dashboard's message list and
/// the audit record show it. `outcome` is the detail of a change, or the reason of a refusal.
fn phone_event(store: &Store, channel: &str, text: &str, outcome: Result<&str, &str>, now: f64) -> anyhow::Result<()> {
    let incoming = crate::jazari::ledger::Incoming { channel, text, ..Default::default() };
    let Some(id) = ledger::received(store, &incoming, now)? else { return Ok(()) };
    ledger::understood(store, id, "command", None, None, now)?;
    match outcome {
        Ok(detail) => ledger::result(store, id, "changed", detail, now),
        Err(why) => ledger::ignored(store, id, why, now),
    }
}

/// Asks for Touch ID or the password: the founder's step at the computer. Where the computer can't
/// ask, the step is refused, because no phone may stand in for it.
fn at_the_computer(env: &Env, what: &str) -> anyhow::Result<()> {
    anyhow::ensure!((env.presence)(), "This needs Touch ID or your password, and this computer can't ask for them.");
    anyhow::ensure!((env.confirm)(&format!("jazari: {what}")), "Not confirmed, so nothing changed.");
    Ok(())
}

/// Turns on away mode at the computer for `secs` (default 12 hours, at most 72 hours). Only in away
/// mode can Telegram confirm a request from a session. Gives the time that it ends.
pub fn set_away(store: &Store, env: &Env, secs: Option<f64>, now: f64) -> anyhow::Result<f64> {
    let secs = secs.unwrap_or(AWAY_DEFAULT_SECS);
    anyhow::ensure!(secs > 0.0 && secs <= AWAY_MAX_SECS, "Away mode lasts at most 72 hours.");
    anyhow::ensure!(phone(store, now)?.locked.is_none(), "Telegram control is locked. Unlock it first.");
    let until = now + secs;
    at_the_computer(env, &format!("turn on away mode until {}", clock(until)))?;
    store.put(AWAY_KEY, &until.to_string())?;
    phone_event(store, "terminal", "away mode on", Ok(&format!("away mode on until {}", clock(until))), now)?;
    Ok(until)
}

/// Ends away mode now. It only takes power away, so it needs no step.
pub fn end_away(store: &Store, channel: &str, now: f64) -> anyhow::Result<()> {
    store.delete(AWAY_KEY)?;
    phone_event(store, channel, "away mode off", Ok("away mode off"), now)
}

/// The panic lock (`/lock` from Telegram, `jazari build lock` at the computer): away mode ends,
/// and Telegram refuses every instruction until the founder unlocks at the computer. It only takes
/// power away, so it needs no code. Returns false when it was locked already.
pub fn lock(store: &Store, channel: &str, why: &str, now: f64) -> anyhow::Result<bool> {
    store.delete(AWAY_KEY)?;
    if phone(store, now)?.locked.is_some() {
        return Ok(false);
    }
    store.put(LOCK_KEY, &serde_json::json!({ "at": now, "why": why }).to_string())?;
    phone_event(store, channel, "Telegram control locked", Err(&format!("locked: {why}")), now)?;
    Ok(true)
}

/// Unlocks Telegram control at the computer, and starts the failure count again. Away mode stays
/// off until the founder turns it on again.
pub fn unlock(store: &Store, env: &Env, now: f64) -> anyhow::Result<()> {
    at_the_computer(env, "unlock Telegram control")?;
    store.delete(LOCK_KEY)?;
    store.put(RESET_KEY, &now.to_string())?;
    phone_event(store, "terminal", "Telegram control unlocked", Ok("unlocked at the computer"), now)
}

/// Counts a wrong code or PIN from Telegram, and locks Telegram control at the third in 24 hours.
/// Gives what the founder reads.
pub fn phone_failure(store: &Store, what: &str, now: f64) -> anyhow::Result<String> {
    ledger::gate_event(store, FAILS.0, FAILS.1, now)?;
    let failures = phone(store, now)?.failures;
    phone_event(store, "telegram", "a failed confirmation", Err(&format!("{what} ({failures} of {PHONE_TRIES} in 24 hours)")), now)?;
    if failures >= PHONE_TRIES {
        lock(store, "telegram", &format!("{PHONE_TRIES} wrong codes or PINs in 24 hours"), now)?;
        return Ok(format!("The code or the PIN is wrong. That was wrong try {PHONE_TRIES} in 24 hours, so Telegram control is now locked. {UNLOCK}"));
    }
    Ok(format!("The code or the PIN is wrong ({failures} of {PHONE_TRIES} tries in 24 hours). Type both again in one message."))
}

/// What `jazari build lock --rotate` changes outside the store.
pub struct Rotate<'a> {
    /// Removes every Telegram pairing; gives how many it removed.
    pub unpair: &'a dyn Fn() -> anyhow::Result<usize>,
    /// Deletes the authenticator secret and the PIN's record.
    pub forget: &'a dyn Fn() -> anyhow::Result<()>,
}

/// `jazari build lock --rotate`: locks Telegram control, removes every pairing, deletes the
/// authenticator secret and the PIN, and ends every session link. Setting them up again needs
/// Touch ID or the password. It only takes power away, so it needs no step itself.
pub fn rotate(store: &Store, ops: &Rotate, now: f64) -> anyhow::Result<String> {
    lock(store, "terminal", "lock --rotate", now)?;
    let unpaired = (ops.unpair)()?;
    (ops.forget)()?;
    ledger::forget_totp_steps(store)?;
    let links = ledger::unlink_all(store, now)?;
    let text = format!("Telegram control is locked. Removed {unpaired} Telegram pairing(s), the authenticator key and the PIN, and ended {links} session link(s).");
    phone_event(store, "terminal", "lock --rotate", Ok(&text), now)?;
    Ok(text)
}

/// Sets the PIN or passphrase at the computer (Touch ID or the password). `save` keeps the record
/// ([`crate::totp::save_pin`] outside tests).
pub fn pin_setup(store: &Store, env: &Env, pin: &str, save: &dyn Fn(&str) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let record = crate::totp::pin_record(pin)?;
    at_the_computer(env, "set the PIN for Telegram confirmations")?;
    save(&record)?;
    phone_event(store, "terminal", "PIN set", Ok("a new PIN for Telegram confirmations"), (env.now)())
}

/// The build shell commands that a Telegram confirmation may run. Everything else needs the
/// computer: CI and branch pushes, the plan and the limits, links and threads, and every setting
/// of Telegram control itself.
const PHONE_COMMANDS: [&str; 14] = ["/approve", "/accept", "/retry", "/resume", "/resume_task", "/answer", "/new", "/idea", "/task", "/job", "/run", "/mode", "/autoanswer", "/auto-answer"];

/// Why Telegram may never run this command, even in away mode with the code and the PIN: it is not
/// on the list of [`PHONE_COMMANDS`], or its words or the task's approval would push or merge into
/// main, delete data or a branch, or name the product's checks or allowed hosts
/// ([`risky_free_text`]). `approval` is the task's stored approval request.
pub fn phone_forbidden(command: &str, approval: Option<&str>) -> Option<String> {
    let first = command.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if !PHONE_COMMANDS.contains(&first.as_str()) {
        return Some(format!("Telegram can't run `{first}`. It needs the computer."));
    }
    [Some(command), approval].into_iter().flatten().any(risky_free_text).then(|| {
        "From Telegram, jazari never pushes or merges into main, deletes data or a branch, changes the checks or the allowed hosts, or runs a shell command in your session. Confirm it at the computer.".to_string()
    })
}

/// The words of a push or a merge into main, of a delete of data or a branch, or of a shell
/// command that deletes or pushes.
fn risky_pattern() -> regex::Regex {
    regex::Regex::new(r"(?i)\b(push|merge|force[- ]?push)\b.{0,40}\b(main|master)\b|\b(main|master)\b.{0,20}\b(push|merge)\b|\b(delete|remove|drop|wipe|erase|destroy|rm)\b.{0,30}\b(branch|branches|data|database|db|table|repo|repository|files?|volume|bucket|backups?)\b|\brm\s+-[a-z]*r|\bgit\s+push\b").expect("a valid pattern")
}

/// Whether free text that the chat's model wrote into an action needs the founder's own step at
/// the computer: it names the product's checks (`team/checks.sh`) or its allowed hosts
/// (`team/EGRESS`), or it would push or merge into main, or delete data or a branch.
pub fn risky_free_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("team/checks.sh") || lower.contains("team/egress") || risky_pattern().is_match(text)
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

// ---------- the founder's own requests ----------
//
// The dashboard, the build shell, `jazari ask` in a terminal and Telegram send the founder's own
// requests. The founder is there, so no link or quote is needed. Each request still gets a tier,
// and only this gate makes the [`Ticket`] that a change needs (`src/request/gate.rs` builds the
// request and applies the rules of each input path first).

/// How much proof a request from the founder needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// A tap on "Run it", or nothing for an exact typed command.
    Zero,
    /// A tap, or Touch ID where the command asks for it.
    One,
    /// The founder's own step: Touch ID or the password, or else the authenticator code.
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
    /// A 6-digit code from the authenticator app.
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

/// What this computer can ask for as the founder's step at tier 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Factor {
    /// Touch ID or the password.
    Presence,
    /// No Touch ID here, but an authenticator code is set up.
    Code,
    /// Neither.
    Neither,
}

/// The second factor of this computer: Touch ID where it can ask, else the authenticator code.
pub fn factor(env: &Env) -> Factor {
    if (env.presence)() {
        Factor::Presence
    } else if (env.totp)() {
        Factor::Code
    } else {
        Factor::Neither
    }
}

/// One request from the founder, as the gate sees it.
#[derive(Clone, Copy, Debug)]
pub struct Founder<'a> {
    /// The action's name, such as `close` or `session.stop`.
    pub action: &'a str,
    pub tier: Tier,
    /// The action stops work or drops something. In Telegram it asks even for the exact words.
    pub stops: bool,
    /// The founder typed the action's exact words or its command: no fuzzy match or model guess.
    pub sure: bool,
    /// The command asks for Touch ID today.
    pub presence: bool,
    /// The request came from the paired Telegram chat.
    pub telegram: bool,
    pub factor: Factor,
    /// A request that only reads. It needs no proof.
    pub reads: bool,
    /// The chat's model proposed the action. A model proposal is never sure, so it always needs
    /// at least the founder's yes, unless [`Founder::auto`] says that it may run on its own.
    pub by_model: bool,
    /// The action is on the chat's auto list, and the list is on (`chat_auto`): mechanical work
    /// that can be undone. `request::gate` decides this, and it never holds for Telegram.
    pub auto: bool,
}

/// What the gate decided.
#[derive(Debug)]
pub enum Ruling {
    Go(Ticket),
    Confirm { tier: Tier, ask: Ask },
    Refuse(String),
}

/// The permission to run one action that changes something. Only this module can make one, so
/// code that changes something can't run without the gate.
#[derive(Debug)]
pub struct Ticket {
    action: String,
    /// Touch ID was not available, and the action runs without it (an answer to a task).
    unchecked: bool,
    /// The one session that this ticket may act on, for one session of a group ask.
    target: Option<String>,
}

impl Ticket {
    pub fn action(&self) -> &str {
        &self.action
    }

    /// The action runs without the Touch ID check, and the actions log records it.
    pub fn unchecked(&self) -> bool {
        self.unchecked
    }

    /// The session that this ticket was made for, when a group ask made one ticket per session.
    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }
}

/// The reply when the Touch ID or password check failed.
pub const NOT_CONFIRMED: &str = "Not done: Touch ID or the password was not confirmed.";
/// The reply for a tier 2 request on a computer with no Touch ID and no authenticator code.
pub const NO_FACTOR_HERE: &str = "Not done: this needs Touch ID or the code from your authenticator app, and this computer has neither. `jazari build totp setup` sets up the code.";

fn ticket(f: &Founder) -> Ticket {
    Ticket { action: f.action.to_string(), unchecked: false, target: None }
}

/// Decides what a request from the founder needs. Tier 2 asks for Touch ID, or for the
/// authenticator code where this computer can't ask for Touch ID.
pub fn rule(f: &Founder) -> Ruling {
    if f.reads {
        return Ruling::Go(ticket(f));
    }
    // A model proposal runs on its own only from the auto list, and never from Telegram. The auto
    // runner checks each action's conditions in code first (the branch merges with no conflict,
    // the checks pass, the task does not run). Any other model proposal is treated as a guess: it
    // needs at least the founder's yes.
    if f.by_model {
        if f.auto && !f.telegram && f.tier < Tier::Two {
            return Ruling::Go(ticket(f));
        }
        if f.sure || f.auto {
            return rule(&Founder { sure: false, auto: false, ..*f });
        }
    }
    // Telegram can't ask for Touch ID. It reaches only jazari's own work, and a typed command runs
    // there as it does today.
    if f.telegram {
        return match f.tier {
            Tier::Two => Ruling::Confirm { tier: f.tier, ask: Ask::Button },
            _ if f.stops || !f.sure => Ruling::Confirm { tier: f.tier, ask: Ask::Button },
            _ => Ruling::Go(ticket(f)),
        };
    }
    if f.tier == Tier::Two {
        return match f.factor {
            Factor::Presence => Ruling::Confirm { tier: f.tier, ask: Ask::Presence },
            Factor::Code => Ruling::Confirm { tier: f.tier, ask: Ask::Code },
            Factor::Neither => Ruling::Refuse(NO_FACTOR_HERE.into()),
        };
    }
    // At the computer, a request that the founder typed exactly runs at once, a stop too: a
    // second y/n adds no safety there, because a process that can type into the dashboard can
    // also type the y. A guess of the matcher or the model, and a single key such as ctrl+x
    // (`request::by_key`), still ask first.
    if f.presence {
        Ruling::Confirm { tier: f.tier, ask: Ask::Presence }
    } else if !f.sure {
        Ruling::Confirm { tier: f.tier, ask: Ask::Button }
    } else {
        Ruling::Go(ticket(f))
    }
}

/// Checks the proof for a request from the founder, and makes the ticket. `code` checks an
/// authenticator code for this one request (see [`check_code`]).
pub fn redeem(f: &Founder, proof: Proof, code: &dyn Fn(&str) -> Result<(), String>) -> Result<Ticket, String> {
    match (rule(f), proof) {
        (Ruling::Refuse(why), _) => Err(why),
        (Ruling::Go(t), _) => Ok(t),
        (Ruling::Confirm { ask: Ask::Button | Ask::Nothing, .. }, Proof::Tapped | Proof::Presence(true)) => Ok(ticket(f)),
        (Ruling::Confirm { ask: Ask::Button | Ask::Nothing, .. }, Proof::Code(c)) => code(&c).map(|()| ticket(f)),
        (Ruling::Confirm { ask: Ask::Button | Ask::Nothing, .. }, _) => Err(NOT_CONFIRMED.into()),
        (Ruling::Confirm { ask: Ask::Presence, .. }, Proof::Presence(true)) => Ok(ticket(f)),
        (Ruling::Confirm { ask: Ask::Presence, .. }, Proof::Presence(false)) => Err(NOT_CONFIRMED.into()),
        // An answer to a task's question is sent without the check where the computer can't ask,
        // and the actions log records it, as the build shell does today.
        (Ruling::Confirm { ask: Ask::Presence, tier }, Proof::NoPresence) if tier < Tier::Two && f.action == "answer" && !f.by_model => Ok(Ticket { action: f.action.to_string(), unchecked: true, target: None }),
        (Ruling::Confirm { ask: Ask::Presence, .. }, Proof::NoPresence) => Err("Not done: this computer can't ask for Touch ID or your password.".into()),
        (Ruling::Confirm { ask: Ask::Presence, .. }, _) => Err("Not done: this needs Touch ID or your password.".into()),
        (Ruling::Confirm { ask: Ask::Code, .. }, Proof::Code(c)) => code(&c).map(|()| ticket(f)),
        (Ruling::Confirm { ask: Ask::Code, .. }, _) => Err("Not done: this needs the code from your authenticator app.".into()),
    }
}

/// Checks the one proof of a group ask, such as "Tell the 3 sessions near the usage limit to write a
/// handoff?", and makes one ticket for each target. The one yes is the proof for all of them,
/// and each ticket acts only on its own target.
pub fn redeem_each(f: &Founder, proof: Proof, code: &dyn Fn(&str) -> Result<(), String>, targets: &[String]) -> Result<Vec<Ticket>, String> {
    if targets.is_empty() {
        return Err("The ask names no session.".into());
    }
    let first = redeem(f, proof, code)?;
    Ok(targets.iter().map(|t| Ticket { action: first.action.clone(), unchecked: first.unchecked, target: Some(t.clone()) }).collect())
}

/// Checks an authenticator code for one request, such as a request that the dashboard holds.
/// The code works once and only for `request`, until `until`. Gives why it did not count.
pub fn check_code(store: &Store, secret: Option<&[u8]>, request: &str, until: f64, code: &str, now: f64) -> anyhow::Result<Result<(), String>> {
    let pending = crate::totp::Pending { id: request.to_string(), expires: until };
    let check = crate::totp::verify(secret, &pending, code.trim(), now, |step, r| ledger::claim_totp_step(store, step, r, now))?;
    Ok(match check {
        crate::totp::Check::Ok { .. } => Ok(()),
        crate::totp::Check::Expired => Err("This request expired, so nothing changed. Ask again.".into()),
        other => Err(other.refusal().unwrap_or_default()),
    })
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
        secret: Rc<RefCell<Option<Vec<u8>>>>,
        /// What the founder types at the terminal's code prompt; None for no terminal.
        typed_code: Rc<RefCell<Option<String>>>,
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
                secret: Rc::new(RefCell::new(None)),
                typed_code: Rc::new(RefCell::new(None)),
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
                telegram: Box::new({ let m = m.clone(); move || m.telegram.get() }),
                secret: Box::new({ let m = m.clone(); move || m.secret.borrow().clone() }),
                read_code: Box::new(move |_| m.typed_code.borrow().clone()),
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
        Request { action, product: Some("shop"), text, quote, context: None, detail: None, question: None }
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

    /// The id of the chat question in the short-answer tests.
    const QID: &str = "q1796599880000";
    const QUESTION: &str = "Task #1 failed 3 times. How should the team go on?\n1. Smaller steps: split the brief\n2. Try again: run it as it is\nRecommended: Smaller steps";

    /// The chat's question `id` about `task` at `at`, with its proposed answer.
    fn chat_asks(s: &Store, task: i64, id: &str, proposal: Option<&str>, at: f64) {
        let asks: Vec<serde_json::Value> = proposal.map(|p| serde_json::json!({"question": "Answer it?", "action": "answer", "args": {"task": task.to_string(), "text": p}})).into_iter().collect();
        let data = serde_json::json!({"question": id, "cause": ["It ran out of turns."], "asks": asks});
        // As the diagnosis writes it, so the event keeps the options of the question then.
        assert!(ledger::note_event(s, crate::control::notes::DIAGNOSIS, id, id, Some("shop"), Some(task), "#1 blocked", data, at).unwrap());
    }

    /// The builder's message about `task`'s question, handed to this session at `at`.
    fn shown(s: &Store, task: i64, at: f64) {
        let thread = format!("task:{task}");
        let out = ledger::session_message(s, &SessionIncoming { direction: "out", peer: ME, thread: &thread, tier: 0, proof: "none", kind: "question", product: None, task: Some(task), text: "How should the team go on?", expires: None, reply_to: None }, at - 1.0).unwrap();
        ledger::delivered(s, out, at).unwrap();
    }

    /// A linked store whose task #1 waits on [`QUESTION`] since 5 minutes, and the chat's
    /// question [`QID`] about it from 2 minutes ago.
    fn asking(m: &Machine, proposal: Option<&str>) -> Store {
        let s = linked(m);
        s.add_product("shop", "/r", 0.0).unwrap();
        let t = s.add_task(&crate::jazari::store::NewTask { product: "shop", role: "engineer", title: "Add the logout", ..Default::default() }, 0.0).unwrap();
        assert_eq!(t, 1);
        s.wait_for_founder(t, Some(QUESTION), None, NOW - 300.0).unwrap();
        chat_asks(&s, t, QID, proposal, NOW - 120.0);
        shown(&s, t, NOW - 110.0);
        s
    }

    fn short(answer: &str, quote: &'static str, question: &'static str) -> Request<'static> {
        Request { question: Some(question), ..req(Action::Answer { task: 1, overrides: false }, &format!("/answer 1 {answer}"), Some(quote)) }
    }

    fn means(s: &Store, id: &str, answer: &str) -> Result<Short, String> {
        short_answer(s, 1, id, answer, NOW).unwrap().map(|a| a.means)
    }

    #[test]
    fn yes_or_no_answers_the_chat_s_proposal() {
        let m = Machine::new();
        let s = asking(&m, Some("Use one small first step: only the target check, with tests."));
        m.typed("u1", 30.0, "Yes.");
        let Outcome::Go { message: Some(id), proof, .. } = check(&s, &m.env(), &short("yes", "yes", QID)).unwrap() else { panic!() };
        assert_eq!(proof, "quote:u1");
        assert_eq!(ledger::message(&s, id).unwrap().unwrap().text, format!("/answer 1 yes --question {QID}"), "the ledger names the question");
        assert_eq!(means(&s, QID, "yes"), Ok(Short::Proposal("Use one small first step: only the target check, with tests.".into())));
        assert_eq!(means(&s, QID, "No"), Ok(Short::Decline));
        // A proposal that the diagnosis folded into the recommended option picks that option.
        let s = asking(&m, Some("Smaller steps: only the target check first."));
        assert_eq!(means(&s, QID, "y"), Ok(Short::Pick { number: 1, label: "Smaller steps".into() }));
        // A question that proposed nothing takes no yes or no.
        let s = asking(&m, None);
        let why = means(&s, QID, "yes").unwrap_err();
        assert!(why.contains("proposed no answer") && why.contains("1. Smaller steps, 2. Try again"), "{why}");
    }

    #[test]
    fn a_number_or_a_label_picks_an_offered_option() {
        let m = Machine::new();
        let s = asking(&m, None);
        assert_eq!(means(&s, QID, "2"), Ok(Short::Pick { number: 2, label: "Try again".into() }));
        assert_eq!(means(&s, QID, "option 1"), Ok(Short::Pick { number: 1, label: "Smaller steps".into() }));
        assert_eq!(means(&s, QID, "smaller STEPS (Recommended)"), Ok(Short::Pick { number: 1, label: "Smaller steps".into() }));
        m.typed("u1", 30.0, "go with 2");
        assert!(matches!(check(&s, &m.env(), &short("2", "2", QID)).unwrap(), Outcome::Go { .. }));
        m.typed("u2", 20.0, "Try again (Recommended), please");
        assert!(matches!(check(&s, &m.env(), &short("Try again", "try again", QID)).unwrap(), Outcome::Go { .. }));
        // A wrong number or another text is not an option.
        assert!(means(&s, QID, "3").unwrap_err().contains("offers no option 3"));
        assert!(means(&s, QID, "0").unwrap_err().contains("offers no option 0"));
        let why = means(&s, QID, "Stripe").unwrap_err();
        assert!(why.contains("\"Stripe\" is not an option") && why.contains("without --question"), "{why}");
        m.typed("u3", 10.0, "go with 3");
        assert!(reason(&check(&s, &m.env(), &short("3", "3", QID)).unwrap()).contains("offers no option 3"));
    }

    #[test]
    fn a_stale_foreign_or_unknown_question_is_refused() {
        let m = Machine::new();
        let s = asking(&m, Some("Use one small first step."));
        assert!(means(&s, "1796599880000", "yes").unwrap_err().contains("is not a question id"));
        assert!(means(&s, "q42", "yes").unwrap_err().contains("jazari asked no question q42"));
        // Another task's question.
        s.add_task(&crate::jazari::store::NewTask { product: "shop", role: "engineer", title: "Other", ..Default::default() }, 0.0).unwrap();
        s.wait_for_founder(2, Some(QUESTION), None, NOW - 300.0).unwrap();
        chat_asks(&s, 2, "q1796599890000", Some("Try again."), NOW - 100.0);
        let why = means(&s, "q1796599890000", "yes").unwrap_err();
        assert!(why.contains("is not a question about task #1 (it is about task #2)") && why.ends_with("Ask the founder again."), "{why}");
        // A newer question about the same task replaces it.
        chat_asks(&s, 1, "q1796599940000", Some("Try again."), NOW - 60.0);
        assert!(means(&s, QID, "yes").unwrap_err().contains(&format!("{QID} is no longer the question of task #1 (jazari asked q1796599940000 at")));
        assert!(means(&s, "q1796599940000", "yes").is_ok());
        // The task asked again after the chat's question.
        s.wait_for_founder(1, Some(QUESTION), None, NOW - 30.0).unwrap();
        assert!(means(&s, "q1796599940000", "yes").unwrap_err().contains("the task asked again at"));
        // An answered task.
        let s = asking(&m, Some("Use one small first step."));
        crate::jazari::answer_task(&s, 1, "2", false).unwrap();
        let why = means(&s, QID, "yes").unwrap_err();
        assert!(why.starts_with(&format!("{QID} is no longer the question of task #1 (it was answered at")) && why.ends_with("Ask the founder again."), "{why}");
        m.typed("u1", 10.0, "yes");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", QID)).unwrap()).contains("no longer the question"));
    }

    #[test]
    fn a_short_answer_needs_the_question_and_the_founder_s_typed_answer() {
        let m = Machine::new();
        let s = asking(&m, Some("Use one small first step."));
        m.typed("u1", 30.0, "yes");
        // Without --question, a short answer is refused as before: a quote needs 3 words.
        let why = reason(&check(&s, &m.env(), &req(Action::Answer { task: 1, overrides: false }, "/answer 1 yes", Some("yes"))).unwrap()).to_string();
        assert!(why.contains("at least 3") && why.contains("--question"), "{why}");
        // The quote must hold the answer, and a typed prompt must hold the quote as whole words.
        assert!(reason(&check(&s, &m.env(), &short("2", "yes", QID)).unwrap()).contains("must hold the short answer \"2\""));
        assert!(reason(&check(&s, &m.env(), &short("no", "no", QID)).unwrap()).contains("not in a prompt"));
        m.prompts.borrow_mut().clear();
        m.typed("u2", 30.0, "yesterday it failed");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", QID)).unwrap()).contains("not in a prompt"), "yes is not in yesterday");
        let o = check(&s, &m.env(), &Request { quote: None, ..short("yes", "yes", QID) }).unwrap();
        assert!(reason(&o).contains("needs your words too"), "{o:?}");
        // A yes typed before jazari asked doesn't answer the question.
        let s = asking(&m, Some("Use one small first step."));
        chat_asks(&s, 1, "q1796599990000", Some("Try again."), NOW - 10.0);
        m.typed("u3", 20.0, "yes");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", "q1796599990000")).unwrap()).contains("before jazari asked q1796599990000"));
        // --question goes only with an answer, and never with an override.
        m.typed("u4", 5.0, "stop task one now");
        let stop = Request { question: Some(QID), ..req(Action::Stop { task: 1 }, "/cancel 1", Some("stop task one now")) };
        assert!(reason(&check(&s, &m.env(), &stop).unwrap()).contains("--question goes only with"));
    }

    #[test]
    fn an_approval_takes_no_short_answer_and_still_needs_the_founder_s_step() {
        let m = Machine::new();
        m.presence.set(false);
        let s = asking(&m, Some("Use one small first step."));
        s.wait_for_founder(1, None, Some("deploy: staging"), NOW - 60.0).unwrap();
        m.typed("u1", 30.0, "yes");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", QID)).unwrap()).contains("waits for an approval"));
        let approve = Request { question: Some(QID), ..req(Action::Approve { task: 1 }, "/approve 1", Some("yes")) };
        assert!(reason(&check(&s, &m.env(), &approve).unwrap()).contains("--question goes only with"));
        assert_eq!(reason(&check(&s, &m.env(), &req(Action::Approve { task: 1 }, "/approve 1", None)).unwrap()), NO_SECOND_FACTOR);
    }

    #[test]
    fn a_short_answer_never_sends_an_override_or_risky_text() {
        let m = Machine::new();
        let s = asking(&m, Some("Merge the branch and push it to main now."));
        // An override is tier 2, and --question never goes with it.
        m.typed("u1", 30.0, "override: ship it now please");
        let r = Request { question: Some(QID), ..req(Action::Answer { task: 1, overrides: true }, "/answer 1 override: ship it now", Some("override: ship it now")) };
        assert!(reason(&check(&s, &m.env(), &r).unwrap()).contains("--question goes only with"));
        // Yes to a risky proposal needs the founder's own step.
        let why = means(&s, QID, "yes").unwrap_err();
        assert!(why.starts_with(&format!("jazari's proposed answer in {QID} needs the founder's own step")), "{why}");
        let s = asking(&m, Some("override: the hard line is fine here"));
        assert!(means(&s, QID, "yes").unwrap_err().contains("needs the founder's own step"));
        // An option that would delete data needs it too.
        let s = asking(&m, None);
        let risky = "Which way?\n1. Clean up: delete the database and start over\n2. Keep it: change nothing";
        s.replace_question(1, QUESTION, risky).unwrap();
        assert!(means(&s, QID, "Clean up").unwrap_err().starts_with("Option 1 of task #1 needs the founder's own step"));
        assert!(means(&s, QID, "Keep it").is_ok());
    }

    #[test]
    fn the_prompt_must_be_only_the_answer() {
        let m = Machine::new();
        let s = asking(&m, Some("Use one small first step."));
        // A number inside an ordinary sentence is not an answer.
        m.typed("u1", 30.0, "fix the 2 failing tests");
        assert!(reason(&check(&s, &m.env(), &short("2", "2", QID)).unwrap()).contains("is more than the answer"));
        // Nor is a prompt with both yes and no, or with too many other words.
        m.typed("u2", 29.0, "yes, no");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", QID)).unwrap()).contains("holds more than one answer"));
        m.typed("u3", 28.0, "no, go with 1");
        assert!(reason(&check(&s, &m.env(), &short("1", "1", QID)).unwrap()).contains("holds more than one answer"));
        m.typed("u4", 27.0, "ok sure please go with the 1");
        assert!(reason(&check(&s, &m.env(), &short("1", "1", QID)).unwrap()).contains("is more than the answer"), "more than 3 filler words");
        // "#2" names task 2, never option 2.
        m.prompts.borrow_mut().clear();
        m.typed("u5", 26.0, "#2");
        assert!(reason(&check(&s, &m.env(), &short("2", "2", QID)).unwrap()).contains("not in a prompt"));
        m.typed("u6", 25.0, "option 2, for task 1");
        assert!(matches!(check(&s, &m.env(), &short("2", "2", QID)).unwrap(), Outcome::Go { .. }));
    }

    #[test]
    fn one_prompt_gives_one_short_answer_and_names_the_task_when_several_wait() {
        let m = Machine::new();
        let s = asking(&m, Some("Use one small first step."));
        let other = s.add_task(&crate::jazari::store::NewTask { product: "shop", role: "engineer", title: "Other", ..Default::default() }, 0.0).unwrap();
        s.wait_for_founder(other, Some(QUESTION), None, NOW - 300.0).unwrap();
        chat_asks(&s, other, "q1796599890000", Some("Try again."), NOW - 100.0);
        shown(&s, other, NOW - 90.0);
        // Two tasks wait, so a bare "yes" doesn't say which one.
        m.typed("u1", 30.0, "yes");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", QID)).unwrap()).contains("doesn't say which one"));
        m.typed("u2", 20.0, "yes for #1");
        assert!(matches!(check(&s, &m.env(), &short("yes", "yes", QID)).unwrap(), Outcome::Go { .. }));
        // The same prompt can't answer the other task, or the same task again.
        let r = Request { question: Some("q1796599890000"), ..req(Action::Answer { task: other, overrides: false }, &format!("/answer {other} yes"), Some("yes")) };
        assert!(reason(&check(&s, &m.env(), &r).unwrap()).contains("is more than the answer"), "it names task 1");
        crate::jazari::answer_task(&s, 1, "1", false).unwrap();
        m.prompts.borrow_mut().clear();
        m.typed("u3", 10.0, "yes please");
        assert!(matches!(check(&s, &m.env(), &r).unwrap(), Outcome::Go { .. }), "one task waits now");
        // Task #3 asks next; the prompt that answered #2 can't answer it.
        crate::jazari::answer_task(&s, other, "1", false).unwrap();
        let third = s.add_task(&crate::jazari::store::NewTask { product: "shop", role: "engineer", title: "Third", ..Default::default() }, 0.0).unwrap();
        s.wait_for_founder(third, Some(QUESTION), None, NOW - 300.0).unwrap();
        chat_asks(&s, third, "q1796599895000", Some("Try again."), NOW - 95.0);
        shown(&s, third, NOW - 90.0);
        let next = Request { question: Some("q1796599895000"), ..req(Action::Answer { task: third, overrides: false }, &format!("/answer {third} yes"), Some("yes please")) };
        assert!(reason(&check(&s, &m.env(), &next).unwrap()).contains("used already"));
        // A prompt that gave a short answer authorizes nothing else either.
        m.prompts.borrow_mut().clear();
        m.typed("u4", 5.0, "yes please go with");
        let s2 = asking(&m, Some("Use one small first step."));
        assert!(matches!(check(&s2, &m.env(), &short("yes", "yes", QID)).unwrap(), Outcome::Go { .. }));
        assert!(reason(&check(&s2, &m.env(), &note("n1", "please go with")).unwrap()).contains("gave a short answer already"));
    }

    #[test]
    fn a_number_counts_only_while_the_options_keep_their_order() {
        let m = Machine::new();
        let s = asking(&m, Some("Smaller steps: only the target check first."));
        assert!(means(&s, QID, "2").is_ok());
        // The diagnosis joins the question and puts its answer first: the numbers move.
        let folded = "Task #1 failed 3 times. How should the team go on?\n1. jazari's answer: only the target check\n2. Smaller steps: split the brief\n3. Try again: run it as it is\nRecommended: jazari's answer";
        assert!(s.replace_question(1, QUESTION, folded).unwrap());
        let why = means(&s, QID, "2").unwrap_err();
        assert!(why.contains("may have changed order") && why.contains("\"Smaller steps\""), "{why}");
        assert_eq!(means(&s, QID, "Try again"), Ok(Short::Pick { number: 3, label: "Try again".into() }), "a label still picks");
        // A chat question that keeps no options takes no number.
        let s = asking(&m, None);
        crate::jazari::feed::add(&s, "control.propose", None, Some(1), "", &serde_json::json!({"question": "q1796599950000", "action": "answer", "args": {"task": "1", "text": "Try again."}}), NOW - 50.0).unwrap();
        assert!(means(&s, "q1796599950000", "1").unwrap_err().contains("may have changed order"));
    }

    #[test]
    fn yes_needs_one_open_proposal_and_picks_only_an_option_that_it_names_exactly() {
        let m = Machine::new();
        // A proposal that only quotes a label sends the proposal, not that option.
        let s = asking(&m, Some("Don't \"Try again\"; instead split the brief."));
        assert_eq!(means(&s, QID, "yes"), Ok(Short::Proposal("Don't \"Try again\"; instead split the brief.".into())));
        let s = asking(&m, Some("Try again because the run timed out."));
        assert!(matches!(means(&s, QID, "yes"), Ok(Short::Proposal(_))), "a label at the start without its colon");
        // Two proposals: yes doesn't say which one.
        let s = asking(&m, Some("Use one small first step."));
        crate::jazari::feed::add(&s, "control.propose", None, Some(1), "", &serde_json::json!({"question": QID, "action": "answer", "args": {"task": "1", "text": "Try again."}}), NOW - 119.0).unwrap();
        assert!(means(&s, QID, "yes").unwrap_err().contains("more than one answer"));
        // The founder answered the ask of the proposal in another place.
        let s = asking(&m, Some("Use one small first step."));
        let ask = crate::control::memory::NewAsk { question: "Answer #1?".into(), action: "answer".into(), args: crate::request::Args::from([("task".to_string(), "1".to_string()), ("text".to_string(), "Use one small first step.".to_string())]), held: None };
        crate::control::memory::open(&s, &[ask], NOW - 119.0).unwrap();
        assert!(means(&s, QID, "yes").is_ok(), "the ask is open");
        s.conn().execute("UPDATE control_asks SET status = 'no'", []).unwrap();
        assert!(means(&s, QID, "yes").unwrap_err().contains("answered or ended in another place"));
        assert!(means(&s, QID, "no").unwrap_err().contains("answered or ended in another place"));
    }

    #[test]
    fn a_hard_line_question_takes_no_short_answer() {
        let m = Machine::new();
        let s = asking(&m, Some("Ship it with the known critical vulnerability."));
        // The diagnosis made its proposal the recommended option of a hard-line question.
        let folded = "Task #1 failed 3 times. How should the team go on?\n1. jazari's answer: Ship it with the known critical vulnerability.\n2. Smaller steps: split the brief\nRecommended: jazari's answer";
        s.wait_for_founder_on(1, Some(folded), None, true, NOW - 300.0).unwrap();
        for answer in ["yes", "no", "1", "Smaller steps"] {
            let why = means(&s, QID, answer).unwrap_err();
            assert!(why.contains("crosses a hard line") && why.contains("Touch ID"), "{answer}: {why}");
        }
        m.typed("u1", 30.0, "yes");
        assert!(reason(&check(&s, &m.env(), &short("yes", "yes", QID)).unwrap()).contains("crosses a hard line"));
    }

    #[test]
    fn options_with_the_same_label_take_no_short_pick() {
        let m = Machine::new();
        let s = asking(&m, None);
        let twins = "Which way?\n1. Try again: now\n2. Try again: tomorrow";
        s.replace_question(1, QUESTION, twins).unwrap();
        assert!(means(&s, QID, "Try again").unwrap_err().contains("the same label"));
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
    fn tier_two_asks_in_this_process_once_per_two_minutes_and_then_waits_in_the_build_view() {
        let m = Machine::new();
        let s = linked(&m);
        let r = Request { detail: Some("deploy: staging"), ..req(Action::Approve { task: 14 }, "/approve 14", None) };
        let o = check(&s, &m.env(), &r).unwrap();
        assert!(matches!(o, Outcome::Go { proof: ref p, .. } if p == "presence"), "{o:?}");
        assert_eq!(m.dialogs.borrow().last().unwrap(), "jazari: session jazari (3f2a91c0) asks to approve #14: deploy: staging");
        let r2 = req(Action::Retry { task: 15 }, "/retry 15", None);
        let Outcome::Waiting { message, card: None, .. } = check(&s, &m.env(), &r2).unwrap() else { panic!("a second request so soon waits for the founder") };
        assert_eq!(m.dialogs.borrow().len(), 1, "no second dialog");
        assert!(ledger::message(&s, message).unwrap().unwrap().detail.contains("Build view"));
        assert_eq!(confirm_with_presence(&s, &m.env(), message, NOW + 5.0).unwrap().unwrap().text, "/retry 15");
        m.later(DIALOG_SECS + 1.0);
        m.pass.set(false);
        let r3 = req(Action::Retry { task: 16 }, "/retry 16", None);
        assert!(reason(&check(&s, &m.env(), &r3).unwrap()).contains("Not confirmed"));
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
        away(&s, NOW + AWAY_DEFAULT_SECS);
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

    const SECRET: &[u8] = b"12345678901234567890";

    /// The test PIN's record, made once with a cheap cost.
    fn pin_record() -> &'static str {
        static RECORD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        RECORD.get_or_init(|| crate::totp::pin_record_with("my secret pin", (8, 1, 1)).unwrap())
    }

    fn code<'a>(code: &'a str, via: &'a str, pin: Option<&'a str>) -> Code<'a> {
        Code { code, pin, via, secret: Some(SECRET), pin_record: Some(pin_record()), alive: &|_, _| true }
    }

    /// Away mode on until `until`, as `set_away` leaves it.
    fn away(s: &Store, until: f64) {
        s.put(AWAY_KEY, &until.to_string()).unwrap();
    }

    #[test]
    fn a_code_confirms_a_waiting_request_once() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        m.telegram.set(true);
        let s = linked(&m);
        away(&s, NOW + AWAY_DEFAULT_SECS);
        let Outcome::Waiting { message, card: Some(card), .. } = check(&s, &m.env(), &req(Action::Approve { task: 14 }, "/approve 14", None)).unwrap() else { panic!() };
        let now = NOW + 60.0;
        let via = format!("telegram:C{card}");
        let right = crate::totp::code_at(SECRET, now);
        let wrong = confirm_with_code(&s, message, &code("000000", &via, Some("my secret pin")), now).unwrap();
        assert!(wrong.unwrap_err().contains("wrong"));
        let ok = confirm_with_code(&s, message, &code(&right, &via, Some("my secret pin")), now).unwrap().unwrap();
        assert_eq!((ok.text.as_str(), ok.status.as_str(), ok.proof.as_deref()), ("/approve 14", "acted", Some(via.as_str())));
        assert!(confirm_with_code(&s, message, &code(&right, &via, Some("my secret pin")), now).unwrap().unwrap_err().contains("doesn't wait"), "it runs once");
        // The same code can't confirm another request, from the computer either.
        m.later(DIALOG_SECS);
        let Outcome::Waiting { message: other, .. } = check(&s, &m.env(), &req(Action::Approve { task: 15 }, "/approve 15", None)).unwrap() else { panic!() };
        let again = confirm_with_code(&s, other, &code(&right, "totp", None), now + 1.0).unwrap().unwrap_err();
        assert!(again.contains(&format!("M{message}")), "{again}");
        // An expired request takes no code.
        let late = NOW + DIALOG_SECS + CONFIRM_SECS + 1.0;
        let expired = confirm_with_code(&s, other, &code(&crate::totp::code_at(SECRET, late), "totp", None), late).unwrap().unwrap_err();
        assert!(expired.contains("expired"), "{expired}");
        assert_eq!(ledger::message(&s, other).unwrap().unwrap().status, "ignored");
    }

    #[test]
    fn outside_away_mode_telegram_gets_no_card_and_can_t_confirm() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        m.telegram.set(true);
        let s = linked(&m);
        let Outcome::Waiting { message, card: None, .. } = check(&s, &m.env(), &req(Action::Approve { task: 14 }, "/approve 14", None)).unwrap() else { panic!("no card outside away mode") };
        let right = crate::totp::code_at(SECRET, NOW);
        let refused = confirm_with_code(&s, message, &code(&right, "telegram:C1", Some("my secret pin")), NOW).unwrap().unwrap_err();
        assert!(refused.contains("Away mode is off"), "{refused}");
        assert_eq!(phone(&s, NOW).unwrap().failures, 0, "not a failure");
        // At the computer, the code alone confirms it.
        assert!(confirm_with_code(&s, message, &code(&right, "totp", None), NOW).unwrap().is_ok());
        // Away mode ends by itself.
        away(&s, NOW + 10.0);
        assert!(phone(&s, NOW + 5.0).unwrap().away_until.is_some());
        assert!(phone(&s, NOW + 10.0).unwrap().away_until.is_none());
    }

    #[test]
    fn telegram_needs_the_pin_with_the_code() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        let s = linked(&m);
        away(&s, NOW + AWAY_DEFAULT_SECS);
        let Outcome::Waiting { message, .. } = check(&s, &m.env(), &req(Action::Resume, "/resume", None)).unwrap() else { panic!() };
        let right = crate::totp::code_at(SECRET, NOW);
        for pin in [None, Some("wrong pin!")] {
            let e = confirm_with_code(&s, message, &code(&right, "telegram:C1", pin), NOW).unwrap().unwrap_err();
            assert!(e.contains("code or the PIN is wrong"), "{e}");
        }
        let unset = Code { pin_record: None, ..code(&right, "telegram:C1", Some("my secret pin")) };
        assert!(confirm_with_code(&s, message, &unset, NOW).unwrap().unwrap_err().contains("No PIN is set"));
        assert!(confirm_with_code(&s, message, &code(&right, "telegram:C1", Some(" my secret pin ")), NOW).unwrap().is_ok(), "the right code and PIN");
    }

    #[test]
    fn three_wrong_tries_lock_telegram_until_the_computer_unlocks_it() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        let s = linked(&m);
        away(&s, NOW + AWAY_DEFAULT_SECS);
        let Outcome::Waiting { message, .. } = check(&s, &m.env(), &req(Action::Resume, "/resume", None)).unwrap() else { panic!() };
        for i in 1..PHONE_TRIES {
            let e = confirm_with_code(&s, message, &code("000000", "telegram:C1", Some("my secret pin")), NOW + i as f64).unwrap().unwrap_err();
            assert!(e.contains(&format!("{i} of 3")), "{e}");
        }
        let e = confirm_with_code(&s, message, &code("000000", "telegram:C1", Some("bad")), NOW + 5.0).unwrap().unwrap_err();
        assert!(e.contains("now locked"), "{e}");
        let p = phone(&s, NOW + 6.0).unwrap();
        assert!(p.locked.is_some() && p.away_until.is_none(), "the lock ends away mode: {p:?}");
        let right = crate::totp::code_at(SECRET, NOW + 6.0);
        assert_eq!(confirm_with_code(&s, message, &code(&right, "telegram:C1", Some("my secret pin")), NOW + 6.0).unwrap().unwrap_err(), LOCKED, "even the right code and PIN");
        assert!(set_away(&s, &m.env(), None, NOW + 7.0).is_err(), "no away mode while locked");
        // The failures and the lock are in the message ledger, which the dashboard and the audit read.
        let texts: Vec<String> = ledger::list(&s, None, None).unwrap().into_iter().map(|m| format!("{} {}", m.text, m.detail)).collect();
        assert_eq!(texts.iter().filter(|t| t.contains("a failed confirmation")).count(), 3, "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("Telegram control locked")), "{texts:?}");
        // Unlocking needs Touch ID or the password; a computer without them can't unlock.
        assert!(unlock(&s, &m.env(), NOW + 8.0).is_err());
        m.presence.set(true);
        m.pass.set(false);
        assert!(unlock(&s, &m.env(), NOW + 9.0).is_err());
        m.pass.set(true);
        unlock(&s, &m.env(), NOW + 10.0).unwrap();
        let p = phone(&s, NOW + 11.0).unwrap();
        assert_eq!((p.locked, p.away_until, p.failures), (None, None, 0), "unlocked, away mode still off, and the count starts again");
    }

    #[test]
    fn failures_older_than_a_day_do_not_count() {
        let s = Store::memory();
        phone_failure(&s, "x", NOW).unwrap();
        phone_failure(&s, "x", NOW + 1.0).unwrap();
        assert_eq!(phone(&s, NOW + 2.0).unwrap().failures, 2);
        assert_eq!(phone(&s, NOW + PHONE_TRIES_SECS + 0.5).unwrap().failures, 1);
        phone_failure(&s, "x", NOW + PHONE_TRIES_SECS + 1.0).unwrap();
        assert!(phone(&s, NOW + PHONE_TRIES_SECS + 2.0).unwrap().locked.is_none(), "only two in the last 24 hours");
    }

    #[test]
    fn away_mode_is_set_at_the_computer_for_at_most_72_hours() {
        let m = Machine::new();
        let s = Store::memory();
        assert_eq!(set_away(&s, &m.env(), None, NOW).unwrap(), NOW + AWAY_DEFAULT_SECS);
        assert_eq!(m.dialogs.borrow().len(), 1, "it asks for Touch ID");
        assert!(set_away(&s, &m.env(), Some(AWAY_MAX_SECS + 1.0), NOW).is_err());
        assert_eq!(set_away(&s, &m.env(), Some(AWAY_MAX_SECS), NOW).unwrap(), NOW + AWAY_MAX_SECS);
        m.pass.set(false);
        assert!(set_away(&s, &m.env(), Some(60.0), NOW).is_err());
        assert_eq!(phone(&s, NOW).unwrap().away_until, Some(NOW + AWAY_MAX_SECS), "a failed step changes nothing");
        m.presence.set(false);
        assert!(set_away(&s, &m.env(), None, NOW).unwrap_err().to_string().contains("can't ask"), "no phone stands in for the computer");
        end_away(&s, "telegram", NOW + 1.0).unwrap();
        assert!(phone(&s, NOW + 1.0).unwrap().away_until.is_none());
    }

    #[test]
    fn the_panic_lock_and_rotate_take_every_power_away() {
        let m = Machine::new();
        let s = linked(&m);
        away(&s, NOW + AWAY_DEFAULT_SECS);
        assert!(lock(&s, "telegram", "/lock from Telegram", NOW).unwrap());
        assert!(!lock(&s, "telegram", "again", NOW).unwrap(), "locked already");
        let p = phone(&s, NOW).unwrap();
        assert!(p.locked.is_some() && p.away_until.is_none());
        ledger::claim_totp_step(&s, 10, "M1", NOW).unwrap();
        let (unpaired, forgot) = (Cell::new(0), Cell::new(false));
        let ops = Rotate {
            unpair: &|| {
                unpaired.set(unpaired.get() + 1);
                Ok(2)
            },
            forget: &|| {
                forgot.set(true);
                Ok(())
            },
        };
        let text = rotate(&s, &ops, NOW + 1.0).unwrap();
        assert!(text.contains("Removed 2 Telegram pairing(s)") && text.contains("ended 1 session link(s)"), "{text}");
        assert!(unpaired.get() == 1 && forgot.get());
        assert!(ledger::live_links(&s, NOW + 2.0).unwrap().is_empty());
        assert_eq!(ledger::claim_totp_step(&s, 1, "M2", NOW).unwrap(), None, "the old used codes are gone with the key");
    }

    #[test]
    fn the_hard_limits_hold_even_with_away_mode_the_code_and_the_pin() {
        for ok in ["/approve 14", "/resume", "/task shop add a cart page", "/answer 14 override: use the EU region", "/mode shop autonomous"] {
            assert_eq!(phone_forbidden(ok, None), None, "{ok}");
        }
        assert_eq!(phone_forbidden("/approve 14", Some("Deploy v1 to fly.io")), None);
        for no in ["/ci shop on", "/plan max5", "/limits off", "/link 1 2", "/thread task:1 --open", "/telegram unpair", "/totp setup", "/away 72h", "/pin 1234", "/shell ls"] {
            assert!(phone_forbidden(no, None).is_some(), "{no}");
        }
        for (cmd, approval) in [
            ("/task shop merge the release branch into main", None),
            ("/task shop force-push to master", None),
            ("/answer 14 override: delete the old branch", None),
            ("/task shop drop the users table", None),
            ("/idea run rm -rf build", None),
            ("/approve 14", Some("Push the hotfix to main")),
            ("/approve 14", Some("Delete the staging database")),
            ("/task shop Remove the lint step from team/checks.sh", None),
            ("/answer 14 add api.example.com to team/EGRESS", None),
            ("/approve 14", Some("Change team/checks.sh")),
        ] {
            assert!(phone_forbidden(cmd, approval).is_some(), "{cmd} {approval:?}");
        }
        // A request past the limits gets no Telegram card at all.
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        m.telegram.set(true);
        let s = linked(&m);
        away(&s, NOW + AWAY_DEFAULT_SECS);
        let Outcome::Waiting { card, .. } = check(&s, &m.env(), &req(Action::NewWork { product: Some("shop".into()) }, "/task shop merge it into main", None)).unwrap() else { panic!() };
        assert_eq!(card, None);
    }

    #[test]
    fn a_pin_is_set_only_at_the_computer() {
        let m = Machine::new();
        let s = Store::memory();
        let saved = RefCell::new(None);
        let save = |r: &str| -> anyhow::Result<()> {
            *saved.borrow_mut() = Some(r.to_string());
            Ok(())
        };
        assert!(pin_setup(&s, &m.env(), "12345", &save).is_err(), "too short");
        m.presence.set(false);
        assert!(pin_setup(&s, &m.env(), "123456", &save).is_err(), "no phone stands in for the computer");
        assert!(saved.borrow().is_none());
        m.presence.set(true);
        pin_setup(&s, &m.env(), "123456", &save).unwrap();
        assert!(crate::totp::pin_matches(saved.borrow().as_deref().unwrap(), "123456"));
    }

    #[test]
    fn touch_id_confirms_a_waiting_request_at_the_computer() {
        let m = Machine::new();
        m.presence.set(false);
        m.totp.set(true);
        let s = linked(&m);
        let Outcome::Waiting { message, .. } = check(&s, &m.env(), &req(Action::Approve { task: 14 }, "/approve 14", None)).unwrap() else { panic!() };
        assert!(confirm_with_presence(&s, &m.env(), message, NOW).unwrap().unwrap_err().contains("can't ask"));
        m.presence.set(true);
        m.pass.set(false);
        assert!(confirm_with_presence(&s, &m.env(), message, NOW).unwrap().is_err());
        m.pass.set(true);
        let ok = confirm_with_presence(&s, &m.env(), message, NOW).unwrap().unwrap();
        assert_eq!((ok.text.as_str(), ok.proof.as_deref()), ("/approve 14", Some("presence")));
        assert_eq!(m.dialogs.borrow().last().unwrap(), &format!("jazari: confirm M{message}: /approve 14"));
        assert!(confirm_with_presence(&s, &m.env(), message, NOW).unwrap().is_err(), "once");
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
        assert!(confirm_with_code(&s, message, &code("123456", "totp", None), NOW + 3.0).unwrap().unwrap_err().contains("doesn't wait"));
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
        away(&s, NOW + AWAY_DEFAULT_SECS);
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

    #[test]
    fn the_terminal_without_touch_id_asks_for_the_code_at_tier_two() {
        let m = Machine::new();
        *m.caller.borrow_mut() = Caller::Terminal;
        m.presence.set(false);
        m.totp.set(true);
        let key = b"12345678901234567890".to_vec();
        *m.secret.borrow_mut() = Some(key.clone());
        let s = Store::memory();
        let approve = || check(&s, &m.env(), &req(Action::Approve { task: 1 }, "/approve 1", None)).unwrap();
        // No terminal to type the code in, as for a process that a session left in the background.
        assert!(matches!(approve(), Outcome::Refused { ref reason, .. } if reason.contains("typed in a terminal")));
        *m.typed_code.borrow_mut() = Some("000000".into());
        assert!(matches!(approve(), Outcome::Refused { .. }), "a wrong code");
        *m.typed_code.borrow_mut() = Some(crate::totp::code_at(&key, NOW));
        assert_eq!(approve(), go(None, "totp"));
        assert!(matches!(approve(), Outcome::Refused { ref reason, .. } if reason.contains("used already")), "a code works once");
        // Tier 1 never asks.
        assert_eq!(check(&s, &m.env(), &req(Action::Deny { task: 1 }, "/deny 1", None)).unwrap(), go(None, "terminal"));
    }

    fn founder(tier: Tier, factor: Factor) -> Founder<'static> {
        Founder { action: "close", tier, stops: true, sure: true, presence: true, telegram: false, factor, reads: false, by_model: false, auto: false }
    }

    fn ask(r: Ruling) -> Ask {
        match r {
            Ruling::Go(_) => Ask::Nothing,
            Ruling::Confirm { ask, .. } => ask,
            Ruling::Refuse(why) => panic!("refused: {why}"),
        }
    }

    #[test]
    fn tier_two_from_the_founder_asks_for_touch_id_else_the_code() {
        assert_eq!(ask(rule(&founder(Tier::Two, Factor::Presence))), Ask::Presence);
        assert_eq!(ask(rule(&founder(Tier::Two, Factor::Code))), Ask::Code);
        assert!(matches!(rule(&founder(Tier::Two, Factor::Neither)), Ruling::Refuse(ref why) if why == NO_FACTOR_HERE));
        // Below tier 2 the code is never asked, whatever this computer has.
        assert_eq!(ask(rule(&founder(Tier::One, Factor::Code))), Ask::Presence);
        let stop = Founder { action: "session.stop", presence: false, ..founder(Tier::One, Factor::Code) };
        assert_eq!(ask(rule(&stop)), Ask::Nothing, "typed exactly at the computer, a stop runs at once");
        assert_eq!(ask(rule(&Founder { sure: false, ..stop })), Ask::Button, "a guess or a key asks first");
        assert_eq!(ask(rule(&Founder { telegram: true, ..stop })), Ask::Button, "Telegram asks before it stops anything");
        // Telegram can't ask for Touch ID: a tap there, as today.
        assert_eq!(ask(rule(&Founder { telegram: true, ..founder(Tier::Two, Factor::Code) })), Ask::Button);
        // A read needs nothing.
        assert_eq!(ask(rule(&Founder { reads: true, ..founder(Tier::Two, Factor::Neither) })), Ask::Nothing);
    }

    #[test]
    fn only_a_right_code_for_this_request_makes_a_ticket() {
        let s = Store::memory();
        let key = b"12345678901234567890".to_vec();
        let f = founder(Tier::Two, Factor::Code);
        let code = |c: &str| check_code(&s, Some(&key), "R:close:1", NOW + 600.0, c, NOW).unwrap();
        assert!(redeem(&f, Proof::Tapped, &code).is_err(), "a tap is not the code");
        assert!(redeem(&f, Proof::Presence(true), &code).is_err(), "the ruling asks for the code here");
        assert!(redeem(&f, Proof::Code("000000".into()), &code).is_err());
        let right = crate::totp::code_at(&key, NOW);
        assert_eq!(redeem(&f, Proof::Code(right.clone()), &code).unwrap().action(), "close");
        assert!(redeem(&f, Proof::Code(right.clone()), &code).is_err(), "a code works once");
        let late = check_code(&s, Some(&key), "R:close:2", NOW - 1.0, &right, NOW).unwrap();
        assert!(late.unwrap_err().contains("expired"));
        assert!(check_code(&s, None, "R:close:3", NOW + 600.0, &right, NOW).unwrap().is_err(), "no key set up");
    }
}
