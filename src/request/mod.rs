//! The request layer: the founder writes what they want in their own words, and jazari finds
//! the action, asks for each missing detail, shows what it will do, and runs it after the right
//! confirmation. The dashboard, the `jazari` command line, the build shell and Telegram all use
//! it.
//!
//! The steps, in order; each one stops at the first answer:
//! 1. An open draft takes the text as the detail that jazari asked for last.
//! 2. A slash command, a whole phrase, or a text that the founder confirmed before (the alias
//!    memory) names the action exactly.
//! 3. Code takes out the details: a task, a time, a product, a session, a folder, "this".
//! 4. The fuzzy match scores the words that are left against each action's phrases.
//! 5. Only when these find nothing, one small model call sorts the text (`model.rs`).
//!
//! Steps 1 to 4 only read tables in memory. Every action that changes something goes through
//! the gate (`gate.rs`), and only the gate makes the ticket that such a run needs.

pub mod cli;
pub mod draft;
pub mod gate;
pub mod matcher;
pub mod model;
pub mod paths;
pub mod registry;
pub mod settings;

use crate::jazari::commands::{self, Command, Ctx, Ops, Reply, Surface};
use registry::{ActionSpec, Risk, Run};
use std::collections::BTreeMap;

/// The details of a request, by slot name (`registry::Slot::key`).
pub type Args = BTreeMap<String, String>;

/// The window that is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum View {
    List,
    /// One session's screen: its conversation and the input field.
    Session,
    /// One session's details.
    Details,
    Build,
    Usage,
    Settings,
    Disk,
    Board,
    Share,
    Chat,
}

/// Who asked, and through which path.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum From {
    Dashboard,
    /// The build shell. `tty` is false when the lines come through a pipe.
    Shell { tty: bool },
    /// `jazari ask`. `tty` is false with no terminal, as when a session runs it.
    Cli { tty: bool },
    Telegram,
    /// A Claude Code session, by its id when known.
    Session(Option<String>),
}

impl From {
    /// The build commands' name for this path.
    pub fn surface(&self) -> Surface {
        if *self == From::Telegram { Surface::Telegram } else { Surface::Terminal }
    }
}

/// Where the request was made: the open window and what is selected in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub view: Option<View>,
    /// The selected session's id.
    pub session: Option<String>,
    pub product: Option<String>,
    pub task: Option<i64>,
}

/// A session that a request can name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    pub id: String,
    pub name: String,
    pub project: String,
    pub ended: bool,
    /// One of jazari's own workers or teams.
    pub jazari: bool,
}

pub struct Request {
    pub text: String,
    pub from: From,
    pub place: Place,
    /// Images pasted into the field, each shown in `text` as its chip. A request with images skips
    /// the matcher and goes to the model.
    pub images: Vec<(usize, std::path::PathBuf)>,
}

/// What jazari says back.
#[derive(Debug)]
pub enum Turn {
    /// Help, or the result of a read. `choices` are (label, the text that a choice sends).
    Answer { text: String, choices: Vec<(String, String)> },
    /// One missing detail, or "did you mean".
    Ask { question: String, choices: Vec<(String, String)> },
    /// An action that waits for the founder. `tap`: a "Run it" or y/n comes first; then `ask`.
    Confirm { what: String, same_as: String, ask: gate::Ask, tap: bool, key: String },
    Done { text: String, choices: Vec<(String, String)> },
    Refused { why: String },
    /// The window or the command line that asked runs the action. A change carries its ticket.
    Window { action: &'static str, args: Args, ticket: Option<gate::Ticket> },
    /// Steps 1 to 4 found nothing: the model step comes next (`slow`).
    Model,
    /// A step of the chat engine while it works, such as "reading the report of #119…". The
    /// answer comes in a later turn.
    Step(String),
}

impl Turn {
    pub fn answer(text: impl Into<String>) -> Turn {
        Turn::Answer { text: text.into(), choices: Vec::new() }
    }
}

/// An action that waits for its confirmation.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    pub action: String,
    pub args: Args,
    pub from: From,
    pub at: f64,
    pub sure: bool,
    /// The text's alias key, kept once the founder confirms an action that the model found.
    pub alias: Option<String>,
    /// The chat's model proposed the action, so the gate never counts it as sure, also when the
    /// founder confirms it later.
    #[serde(default)]
    pub by_model: bool,
    /// The chat's auto list was on when the model proposed it (`gate::Proposal::auto`).
    #[serde(default)]
    pub auto: bool,
}

/// How long an action waits for its confirmation.
pub const PENDING_SECS: f64 = 600.0;

/// What the request layer needs from the place that asked. Tests pass fakes.
pub trait Env {
    fn now(&self) -> f64 {
        crate::now()
    }
    /// The product names and the current product.
    fn ctx(&self) -> Ctx;
    fn sessions(&self) -> Vec<Known> {
        Vec::new()
    }
    fn is_dir(&self, path: &std::path::Path) -> bool {
        path.is_dir()
    }
    fn draft(&self) -> Option<draft::Draft>;
    fn set_draft(&self, d: Option<&draft::Draft>) -> Result<(), String>;
    /// Keeps an action that waits for its confirmation, and returns its key.
    fn hold(&self, p: &Pending) -> Result<String, String>;
    fn take(&self, key: &str) -> Option<Pending>;
    /// Texts that the founder confirmed before, by their alias key, and their action.
    fn aliases(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn remember(&self, _key: &str, _action: &str) {}
    /// The build commands, where this path has them.
    fn ops(&self) -> Option<&dyn Ops> {
        None
    }
    /// Whether the presence check runs for a build command here (the dashboard, the build shell
    /// and the command line in a terminal).
    fn asks_presence(&self) -> bool {
        true
    }
    /// What this place can ask for at tier 2: Touch ID, else the authenticator code. Touch ID by
    /// default, so a place that can't ask refuses as it does without the gate's code.
    fn factor(&self) -> gate::Factor {
        gate::Factor::Presence
    }
    /// Checks an authenticator code for the held request `request`, which waits until `until`.
    fn check_code(&self, request: &str, until: f64, code: &str) -> Result<(), String> {
        let _ = (request, until, code);
        gate::no_code(code)
    }
    /// Whether tasks wait in jazari's queue. Stopping the supervisor then needs tier 2. A place
    /// that can't see the queue says yes.
    fn tasks_waiting(&self) -> bool {
        true
    }
    /// Where settings are read and written. None: settings can't change here.
    fn setting(&self) -> Option<&dyn settings::Backend> {
        None
    }
    /// The answer to a question from the docs.
    fn help(&self, question: &str) -> String {
        let _ = question;
        commands::help(None, Surface::Terminal)
    }
    /// The model's answer to a question with images.
    fn help_images(&self, question: &str, images: &[(usize, std::path::PathBuf)]) -> String {
        let _ = (question, images);
        "Images go to the model only from the jazari dashboard.".into()
    }
    /// A build command that only reads.
    fn build_read(&self, line: &str, surface: Surface) -> Reply {
        match self.ops() {
            Some(ops) => {
                let cmd = commands::parse(line, &ops.context());
                let reads = cmd.spec().and_then(|s| registry::find(s.name)).is_some_and(|a| a.risk == Risk::Read);
                if reads { commands::reply(cmd, surface, ops, false) } else { Err::<String, String>("That changes something, so it needs a confirmation.".into()).into() }
            }
            None => Err::<String, String>("The build commands are not available here.".into()).into(),
        }
    }
    /// A build command that changes something. Only the gate makes the ticket.
    fn build_change(&self, line: &str, surface: Surface, ticket: &gate::Ticket) -> Reply {
        match self.ops() {
            Some(ops) => {
                let cmd = commands::parse(line, &ops.context());
                if ticket.unchecked() {
                    commands::reply_without_check(cmd, ops, "", &crate::act::check, &crate::act::record)
                } else {
                    commands::reply(cmd, surface, ops, true)
                }
            }
            None => Err::<String, String>("The build commands are not available here.".into()).into(),
        }
    }
    /// One model call for the model step (`model.rs`). Without one, the step finds nothing.
    fn model(&self, system: &str, prompt: &str, schema: &str) -> anyhow::Result<serde_json::Value> {
        let _ = (system, prompt, schema);
        anyhow::bail!("no model here")
    }
    /// Clears the alias memory.
    fn forget_aliases(&self, _ticket: &gate::Ticket) -> Result<String, String> {
        Err("There is no phrase memory here.".into())
    }
}

/// The steps that need no model, then the model step ([`slow`]).
#[cfg(test)]
pub fn handle(req: &Request, env: &dyn Env) -> Turn {
    match quick(req, env) {
        Turn::Model => slow(req, env),
        t => t,
    }
}

/// The model step, for a text that steps 1 to 4 did not match: one call that names an action,
/// help, chat or unclear. A question that the model can't place goes to help.
pub fn slow(req: &Request, env: &dyn Env) -> Turn {
    slow_to(req, env, None)
}

/// The most words of a request that the small model sorts. A longer text goes to the chat engine.
pub const SHORT_WORDS: usize = 8;

/// [`slow`] where the chat engine can answer. A question, a long text, and a text that the sort
/// finds no action for go to `engine`; a short request still goes to the small sorting call.
pub fn slow_to(req: &Request, env: &dyn Env, engine: Option<&dyn Fn() -> Turn>) -> Turn {
    let text = req.text.trim();
    if !req.images.is_empty() {
        return Turn::answer(env.help_images(text, &req.images));
    }
    if let Some(engine) = engine
        && (matcher::is_question(text) || text.split_whitespace().count() > SHORT_WORDS)
    {
        return engine();
    }
    let ctx = env.ctx();
    let sessions = env.sessions();
    let actions: Vec<&'static ActionSpec> = registry::ACTIONS
        .iter()
        .filter(|a| gate::allowed(a, &req.from).is_ok() || unattended_read_only(a, &req.from))
        .filter(|a| a.run != Run::Help)
        .collect();
    let llm = |system: &str, prompt: &str, schema: &str| env.model(system, prompt, schema);
    match model::sort(text, &actions, &ctx.products, &sessions, &req.place, &llm) {
        model::Sorted::Action { name, args } => {
            let Some(spec) = registry::find(&name) else { return Turn::answer(NOT_PLACED) };
            let is_dir = |p: &std::path::Path| env.is_dir(p);
            let denv = draft::Env { ctx: &ctx, sessions: &sessions, place: &req.place, is_dir: &is_dir };
            let mut found = args;
            // "this" in the request is the selection.
            if spec.takes(registry::Slot::Session)
                && !found.contains_key("session")
                && let Some(s) = &req.place.session
            {
                found.insert("session".into(), s.clone());
            }
            let (d, step) = draft::start(spec, &found, &denv, env.now());
            let alias = Some(matcher::key(text, &ctx.products, &sessions));
            after_draft(d, step, false, alias, req, env)
        }
        model::Sorted::Chat(reply) => Turn::answer(reply),
        model::Sorted::Help | model::Sorted::Unclear if engine.is_some() => engine.map_or_else(|| Turn::answer(NOT_PLACED), |e| e()),
        model::Sorted::Help => Turn::answer(env.help(text)),
        model::Sorted::Unclear if matcher::is_question(text) => Turn::answer(env.help(text)),
        model::Sorted::Unclear => Turn::answer(NOT_PLACED),
    }
}

/// Holds an action that the chat's model proposed, for the founder's yes. Its details are checked
/// as a draft checks them, and the gate rules on it as a model proposal, which is never sure.
/// Gives the key of the held action and its details, or why it can't be asked.
pub fn hold_model(action: &str, args: &Args, from: &From, auto: bool, env: &dyn Env) -> Result<(String, Args), String> {
    let spec = registry::find(action).ok_or_else(|| format!("'{action}' is not an action."))?;
    let ctx = env.ctx();
    let sessions = env.sessions();
    let place = Place::default();
    let is_dir = |p: &std::path::Path| env.is_dir(p);
    let denv = draft::Env { ctx: &ctx, sessions: &sessions, place: &place, is_dir: &is_dir };
    let (d, step) = draft::start(spec, args, &denv, env.now());
    match step {
        draft::Step::Ready => {}
        draft::Step::Ask { text, .. } => return Err(format!("a detail is missing. {text}")),
        draft::Step::Stop(text) => return Err(text),
    }
    let pending = Pending { action: spec.name.into(), args: d.args.clone(), from: from.clone(), at: env.now(), sure: false, alias: None, by_model: true, auto };
    match with_proposal(&pending, env, |_, p| gate::rule(p)) {
        None => Err("That action is no longer known.".into()),
        Some(gate::Ruling::Refuse(why)) => Err(why),
        Some(_) => env.hold(&pending).map(|key| (key, d.args)),
    }
}

/// The path of a `jazari ask` or build shell caller: `tty` is whether stdin and stdout are
/// terminals, and `claude_env` whether Claude Code's `CLAUDECODE` variable is set. A terminal
/// alone does not prove that the founder types, because a session gets one with `script`. So the
/// caller counts as the founder only when the process tree has no Claude process
/// (`instruct::detect`) and the variable is not set. Any other caller is a session, which only
/// reads.
pub fn cli_from(tty: bool, caller: &crate::instruct::Caller, claude_env: bool) -> From {
    use crate::instruct::Caller;
    match caller {
        Caller::Session { id, .. } => From::Session(Some(id.clone())),
        Caller::Headless(_) => From::Session(None),
        Caller::Terminal if claude_env => From::Session(None),
        Caller::Terminal => From::Cli { tty },
    }
}

/// [`cli_from`] for this process.
pub fn cli_from_here(tty: bool) -> From {
    cli_from(tty, &crate::instruct::detect(), std::env::var_os("CLAUDECODE").is_some())
}

/// The reply when no step could place a request.
pub const NOT_PLACED: &str = "I'm not sure what you mean. Say it in other words, or type help to see what I can do.";

/// Steps 1 to 4. `Turn::Model` when they found nothing.
pub fn quick(req: &Request, env: &dyn Env) -> Turn {
    let text = req.text.trim();
    // An image is for the model: no step of code reads it.
    if !req.images.is_empty() {
        let _ = env.set_draft(None);
        return Turn::Model;
    }
    if text.is_empty() {
        return Turn::answer("Type what you want, such as \"pause 2h\" or \"stop this\".");
    }
    let ctx = env.ctx();
    let sessions = env.sessions();
    let now = env.now();
    let is_dir = |p: &std::path::Path| env.is_dir(p);
    let denv = draft::Env { ctx: &ctx, sessions: &sessions, place: &req.place, is_dir: &is_dir };
    // 1. The answer to the last question. A slash command starts over.
    if !text.starts_with('/')
        && let Some(mut d) = env.draft().filter(|d| draft::fresh(d, now))
    {
        if d.action == CHOOSE {
            return chosen(&d, text, req, env);
        }
        let step = draft::answer(&mut d, text, &denv, now);
        return after_draft(d, step, false, None, req, env);
    }
    // 2. A change of a setting, as the Build chat's Run it sends it.
    if let Some(parsed) = settings::parse_line(text) {
        let _ = env.set_draft(None);
        return match parsed {
            Ok((spec, args)) => {
                let (risk, presence) = (risk_of(spec, &args, env), presence_of(spec, &args, env));
                propose(spec, args, risk, true, presence, None, req, env)
            }
            Err(why) => Turn::Refused { why },
        };
    }
    // 2. A slash command.
    if slash(text) {
        let _ = env.set_draft(None);
        return slash_command(text, &ctx, req, env);
    }
    // 2 to 4. A whole phrase, an alias, or the fuzzy match.
    let aliases = env.aliases();
    let from = req.from.clone();
    let allowed = move |a: &ActionSpec| gate::allowed(a, &from).is_ok() || unattended_read_only(a, &from);
    let mctx = matcher::Ctx { products: &ctx.products, sessions: &sessions, place: &req.place, allowed: &allowed, aliases: &aliases };
    match matcher::find(text, &mctx) {
        // "tell the 3 sessions near the limit to write a handoff": the chat engine finds the
        // sessions and asks once for all of them.
        matcher::Match::One(s) if names_sessions(text, s.action, &s.args) => Turn::Model,
        matcher::Match::One(s) => {
            let (d, step) = draft::start(s.action, &s.args, &denv, now);
            after_draft(d, step, s.exact, None, req, env)
        }
        matcher::Match::Choose(close) => {
            let mut d = draft::Draft { action: CHOOSE.into(), at: now, asking: Some("choice".into()), ..Default::default() };
            d.args.insert("text".into(), text.to_string());
            let mut choices = Vec::new();
            let mut names = Vec::new();
            for (i, s) in close.iter().enumerate() {
                d.args.insert((i + 1).to_string(), s.action.name.to_string());
                names.push(format!("{} {}", i + 1, s.action.label()));
                choices.push((s.action.label().to_string(), (i + 1).to_string()));
            }
            if let Err(e) = env.set_draft(Some(&d)) {
                return Turn::Refused { why: format!("Couldn't: {e}") };
            }
            let last = names.pop().unwrap_or_default();
            Turn::Ask { question: format!("Did you mean {}, or {last}?", names.join(", ")), choices }
        }
        matcher::Match::Unreachable(s) => Turn::Refused { why: gate::unreachable(s.action, &req.from) },
        matcher::Match::None => Turn::Model,
    }
}

/// Whether a session action names several sessions and no single one, as "tell all sessions…"
/// or "wake the 3 sessions…" do.
fn names_sessions(text: &str, spec: &ActionSpec, args: &Args) -> bool {
    let lower = text.to_lowercase();
    let group = lower.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "sessions" | "all" | "every" | "each" | "both"));
    spec.takes(registry::Slot::Session) && !args.contains_key("session") && group
}

/// A pipe or a session may name a change: it gets the command line instead of a refusal of
/// the action itself.
fn unattended_read_only(a: &ActionSpec, from: &From) -> bool {
    matches!(from, From::Shell { tty: false } | From::Cli { tty: false } | From::Session(_)) && matches!(a.reach, registry::Reach::All | registry::Reach::Computer)
}

/// The draft name of a "did you mean" question.
const CHOOSE: &str = "?";

/// The founder's pick from a "did you mean" question.
fn chosen(d: &draft::Draft, text: &str, req: &Request, env: &dyn Env) -> Turn {
    let _ = env.set_draft(None);
    if matcher::drops(text) {
        return Turn::answer("OK, I dropped that.");
    }
    let typed = text.trim().to_ascii_lowercase();
    let pick = d.args.get(&typed).cloned().or_else(|| {
        d.args.iter().filter(|(k, _)| k.parse::<usize>().is_ok()).map(|(_, v)| v).find(|name| registry::find(name).is_some_and(|a| a.label().eq_ignore_ascii_case(&typed))).cloned()
    });
    let Some(spec) = pick.as_deref().and_then(registry::find) else {
        // Not a pick: the text is a new request.
        return quick(req, env);
    };
    let ctx = env.ctx();
    let sessions = env.sessions();
    let is_dir = |p: &std::path::Path| env.is_dir(p);
    let denv = draft::Env { ctx: &ctx, sessions: &sessions, place: &req.place, is_dir: &is_dir };
    let original = d.args.get("text").cloned().unwrap_or_default();
    let toks = matcher::tokens(&original);
    let details = matcher::details(&toks, &ctx.products, &sessions);
    let args = found_args(spec, &details, &req.place);
    let (d, step) = draft::start(spec, &args, &denv, env.now());
    after_draft(d, step, false, None, req, env)
}

/// The details that fit an action, for a pick from "did you mean".
fn found_args(spec: &ActionSpec, d: &matcher::Details, place: &Place) -> Args {
    use registry::Slot;
    let mut args = Args::new();
    let mut put = |slot: Slot, v: &Option<String>| {
        if let Some(v) = v
            && spec.takes(slot)
        {
            args.insert(slot.key().into(), v.clone());
        }
    };
    put(Slot::Task, &d.task);
    put(Slot::Duration, &d.duration);
    put(Slot::Product, &d.product);
    put(Slot::Session, &d.session);
    put(Slot::Path, &d.path);
    if d.this
        && spec.takes(Slot::Session)
        && !args.contains_key("session")
        && let Some(s) = &place.session
    {
        args.insert("session".into(), s.clone());
    }
    args
}

/// Whether a text is a slash command, not a path such as /home/me/code/shop.
pub fn slash(text: &str) -> bool {
    let path = text.split_whitespace().next().and_then(|w| w.get(1..)).is_some_and(|w| w.contains('/'));
    text.starts_with('/') && !path
}

fn slash_command(text: &str, ctx: &Ctx, req: &Request, env: &dyn Env) -> Turn {
    let cmd = commands::parse(text, ctx);
    match &cmd {
        Command::Unknown(why) => return Turn::Refused { why: why.clone() },
        Command::HostOnly => return Turn::Refused { why: commands::HOST_ONLY.into() },
        Command::Confirm { .. } | Command::Plain(_) => return Turn::Refused { why: "That button is broken. Send the message again.".into() },
        _ => {}
    }
    let Some(spec) = cmd.spec().and_then(|s| registry::find(s.name)) else {
        return Turn::Refused { why: "That command is not known.".into() };
    };
    // A Telegram-only rule of a command (setting the plan, turning CI on) comes from its own scope.
    // `run` refuses such a command in Telegram before it does anything.
    if req.from == From::Telegram && cmd.scope() != commands::Scope::Both {
        let why = env.ops().map_or_else(|| gate::unreachable(spec, &req.from), |ops| commands::reply(cmd, Surface::Telegram, ops, false).text);
        return Turn::Refused { why };
    }
    let mut args = Args::new();
    args.insert("line".into(), text.to_string());
    let risk = risk_of(spec, &args, env);
    propose(spec, args, risk, true, cmd.needs_presence(), None, req, env)
}

/// What a draft's step leads to: a question, a drop, or the proposal.
fn after_draft(d: draft::Draft, step: draft::Step, sure: bool, alias: Option<String>, req: &Request, env: &dyn Env) -> Turn {
    let keep = matches!(step, draft::Step::Ask { .. });
    if let Err(e) = env.set_draft(keep.then_some(&d)) {
        return Turn::Refused { why: format!("Couldn't: {e}") };
    }
    match step {
        draft::Step::Ask { text, buttons } => Turn::Ask { question: text, choices: buttons },
        draft::Step::Stop(text) => Turn::answer(text),
        draft::Step::Ready => {
            let Some(spec) = registry::find(&d.action) else { return Turn::Refused { why: "That request is no longer known.".into() } };
            let presence = presence_of(spec, &d.args, env);
            let risk = risk_of(spec, &d.args, env);
            propose(spec, d.args, risk, sure, presence, alias, req, env)
        }
    }
}

/// Whether a build row's command asks for Touch ID today, or a setting's change makes it looser.
fn presence_of(spec: &ActionSpec, args: &Args, env: &dyn Env) -> bool {
    if spec.run == Run::Setting {
        return settings::needs_presence(spec, args, env.now(), env.setting());
    }
    if spec.run != Run::Build {
        return false;
    }
    let line = registry::same_as(spec, args);
    commands::parse(&line, &env.ctx()).needs_presence()
}

/// What a request does, for its confirmation. A setting shows its value now and the new one.
fn what_of(spec: &ActionSpec, args: &Args, env: &dyn Env) -> String {
    if spec.run == Run::Setting {
        return settings::what(spec, args, env.now(), env.setting());
    }
    registry::what(spec, args, &session_namer(env))
}

fn session_namer(env: &dyn Env) -> impl Fn(&str) -> String {
    let sessions = env.sessions();
    move |id: &str| sessions.iter().find(|s| s.id == id).map_or_else(|| id.chars().take(8).collect(), |s| s.name.clone())
}

/// Sends a ready action to the gate, or runs it at once when it only reads.
#[allow(clippy::too_many_arguments)]
fn propose(spec: &'static ActionSpec, args: Args, risk: Risk, sure: bool, presence: bool, alias: Option<String>, req: &Request, env: &dyn Env) -> Turn {
    let same_as = registry::same_as(spec, &args);
    let what = what_of(spec, &args, env);
    let presence = presence && env.asks_presence();
    // A read runs at once and never passes the gate, but still follows the path's rules.
    if risk == Risk::Read {
        if let Err(why) = gate::allowed(spec, &req.from) {
            return Turn::Refused { why: if why.is_empty() { gate::unreachable(spec, &req.from) } else { why } };
        }
        return execute(spec, &args, None, &req.text, &req.from, env);
    }
    let floor = gate::floor(spec, &args, env.tasks_waiting());
    let read_only_spec;
    let spec_for_gate = if risk != spec.risk {
        read_only_spec = ActionSpec { risk, ..*spec };
        &read_only_spec
    } else {
        spec
    };
    let p = gate::Proposal { action: spec_for_gate, args: &args, what: &what, same_as: &cli_same_as(&same_as, &req.from), from: &req.from, floor, sure, presence, factor: env.factor(), code: &gate::no_code, by_model: false, auto: false };
    match gate::rule(&p) {
        gate::Ruling::Go(ticket) => execute(spec, &args, Some(ticket), &req.text, &req.from, env),
        gate::Ruling::Refuse(why) => Turn::Refused { why },
        gate::Ruling::Confirm { ask, .. } => {
            let pending = Pending { action: spec.name.into(), args: args.clone(), from: req.from.clone(), at: env.now(), sure, alias, by_model: false, auto: false };
            match env.hold(&pending) {
                Ok(key) => Turn::Confirm { what: capital(&what), same_as, ask, tap: !(sure && ask == gate::Ask::Presence), key },
                Err(e) => Turn::Refused { why: format!("Couldn't: {e}") },
            }
        }
    }
}

/// A slash command as a command line, for the paths outside the build shell and Telegram.
fn cli_same_as(same_as: &str, from: &From) -> String {
    // A setting has no build command: `jazari ask` takes its line in a terminal.
    if same_as.starts_with("/setting ") && !matches!(from, From::Dashboard | From::Shell { tty: true }) {
        return format!("jazari ask \"{same_as}\"");
    }
    match from {
        From::Cli { .. } | From::Session(_) | From::Shell { tty: false } => commands::cli_text(same_as),
        _ => same_as.to_string(),
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// The founder's confirmation of a held action: a tap, Touch ID, or a code.
pub fn confirm(key: &str, proof: gate::Proof, env: &dyn Env) -> Turn {
    match env.take(key) {
        Some(p) => confirm_pending(p, proof, env),
        None => Turn::answer("That choice is too old or was already used. Ask again."),
    }
}

/// The proposal for a held action, as the gate sees it now.
fn with_proposal<T>(p: &Pending, env: &dyn Env, f: impl FnOnce(&'static ActionSpec, &gate::Proposal) -> T) -> Option<T> {
    let spec = registry::find(&p.action)?;
    let same_as = registry::same_as(spec, &p.args);
    let what = what_of(spec, &p.args, env);
    let presence = presence_of(spec, &p.args, env) && env.asks_presence();
    let spec_for_gate = ActionSpec { risk: risk_of(spec, &p.args, env), ..*spec };
    // A code confirms only this held request, and only before it is too old.
    let request = format!("R:{}:{}", p.action, p.at);
    let code = |c: &str| env.check_code(&request, p.at + PENDING_SECS, c);
    let proposal = gate::Proposal {
        action: &spec_for_gate,
        args: &p.args,
        what: &what,
        same_as: &cli_same_as(&same_as, &p.from),
        from: &p.from,
        floor: gate::floor(spec, &p.args, env.tasks_waiting()),
        sure: p.sure,
        presence,
        factor: env.factor(),
        code: &code,
        by_model: p.by_model,
        auto: p.auto,
    };
    Some(f(spec, &proposal))
}

/// What the gate asks for a held action before it runs.
pub fn asks(p: &Pending, env: &dyn Env) -> gate::Ask {
    with_proposal(p, env, |_, proposal| match gate::rule(proposal) {
        gate::Ruling::Confirm { ask, .. } => ask,
        _ => gate::Ask::Nothing,
    })
    .unwrap_or(gate::Ask::Nothing)
}

/// The reason that the Touch ID dialog shows for a held action.
pub fn reason(p: &Pending, env: &dyn Env) -> String {
    registry::find(&p.action).map_or_else(String::new, |spec| what_of(spec, &p.args, env))
}

/// Confirms a held action that the caller already took from its store.
pub fn confirm_pending(p: Pending, proof: gate::Proof, env: &dyn Env) -> Turn {
    if env.now() - p.at > PENDING_SECS {
        return Turn::answer("That choice is too old. Ask again.");
    }
    let redeemed = with_proposal(&p, env, |spec, proposal| (spec, gate::redeem(proposal, proof)));
    match redeemed {
        None => Turn::Refused { why: "That request is no longer known.".into() },
        Some((spec, Ok(ticket))) => {
            if let Some(alias) = &p.alias {
                env.remember(alias, spec.name);
            }
            execute(spec, &p.args, Some(ticket), "", &p.from, env)
        }
        Some((_, Err(why))) => Turn::Refused { why },
    }
}

/// How much a build command line changes: `/plan max20` and `/clean free` change something,
/// while `/plan` and `/clean` only read.
fn risk_of(spec: &ActionSpec, args: &Args, env: &dyn Env) -> Risk {
    if spec.run == Run::Setting {
        return settings::risk(spec, args, env.now(), env.setting());
    }
    if spec.run != Run::Build {
        return spec.risk;
    }
    match commands::parse(&registry::same_as(spec, args), &env.ctx()) {
        Command::Plan(Some(_)) | Command::Clean { free: true } => Risk::Change,
        Command::Account(a) if !a.reads_only() => Risk::Act,
        Command::Jobs => Risk::Read,
        _ => spec.risk,
    }
}

/// Proposes one action by name, with its details, as an exact request: the session screen sends
/// a typed message or answer this way. It passes the path's rules and the gate like any other.
pub fn direct(action: &str, args: Args, req: &Request, env: &dyn Env) -> Turn {
    let Some(spec) = registry::find(action) else { return Turn::Refused { why: "That action is not known.".into() } };
    let risk = risk_of(spec, &args, env);
    let presence = presence_of(spec, &args, env);
    propose(spec, args, risk, true, presence, None, req, env)
}

/// Proposes one action from a single key, such as ctrl+x for "stop this session". One key press
/// is easy to make by mistake, so the action asks first, as a guess does.
pub fn by_key(action: &str, args: Args, req: &Request, env: &dyn Env) -> Turn {
    let Some(spec) = registry::find(action) else { return Turn::Refused { why: "That action is not known.".into() } };
    let risk = risk_of(spec, &args, env);
    let presence = presence_of(spec, &args, env);
    propose(spec, args, risk, false, presence, None, req, env)
}

/// The founder said no to a held action.
pub fn decline(key: &str, env: &dyn Env) -> Turn {
    let _ = env.take(key);
    Turn::answer("OK. Nothing was done.")
}

/// Runs an action. A change needs its ticket.
fn execute(spec: &'static ActionSpec, args: &Args, ticket: Option<gate::Ticket>, text: &str, from: &From, env: &dyn Env) -> Turn {
    // A ticket allows only the action that the gate ruled on.
    if ticket.as_ref().is_some_and(|t| t.action() != spec.name) {
        return Turn::Refused { why: "Not done: that confirmation was for another action.".into() };
    }
    let surface = from.surface();
    match spec.run {
        Run::Help => Turn::answer(env.help(args.get("text").map_or(text, String::as_str))),
        Run::Window if spec.name == "aliases.forget" => match ticket.map(|t| env.forget_aliases(&t)) {
            Some(Ok(text)) => Turn::Done { text, choices: Vec::new() },
            Some(Err(why)) => Turn::Refused { why },
            None => Turn::Refused { why: "That needs a confirmation.".into() },
        },
        Run::Window => Turn::Window { action: spec.name, args: args.clone(), ticket },
        Run::Setting => match (ticket, env.setting()) {
            (None, _) => Turn::Refused { why: "That needs a confirmation.".into() },
            (Some(_), None) => Turn::Refused { why: "Settings change only at your computer: in the dashboard, the build shell or `jazari ask` in a terminal.".into() },
            (Some(_), Some(b)) => match settings::apply(b, spec, args, env.now()) {
                Ok(text) => Turn::Done { text, choices: Vec::new() },
                Err(why) => Turn::Refused { why },
            },
        },
        Run::Build => {
            let line = registry::same_as(spec, args);
            // A `line` detail can name any command: only this action's own command runs.
            if commands::parse(&line, &env.ctx()).spec().is_some_and(|s| s.name != spec.name) {
                return Turn::Refused { why: "Not done: that command is not the one that was asked.".into() };
            }
            let reply = match &ticket {
                Some(t) => env.build_change(&line, surface, t),
                None => env.build_read(&line, surface),
            };
            let text = if matches!(from, From::Cli { .. } | From::Session(_) | From::Shell { tty: false }) { commands::cli_text(&reply.text) } else { reply.text };
            match (reply.failed, ticket.is_some()) {
                (true, _) => Turn::Refused { why: text },
                (false, true) => Turn::Done { text, choices: reply.buttons },
                (false, false) => Turn::Answer { text, choices: reply.buttons },
            }
        }
    }
}


#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::jazari::commands::tests::FakeOps;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A fake place that asked: build commands from `FakeOps`, drafts and held actions in memory.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub ops: FakeOps,
        pub sessions: Vec<Known>,
        pub draft: RefCell<Option<draft::Draft>>,
        pub held: RefCell<HashMap<String, Pending>>,
        pub aliases: RefCell<Vec<(String, String)>>,
        pub helped: RefCell<Vec<String>>,
        pub no_presence: bool,
        /// The model's answers, in order; each call takes the first one.
        pub model: RefCell<Vec<serde_json::Value>>,
        pub calls: std::cell::Cell<usize>,
        /// What the place asks for at tier 2; None is Touch ID.
        pub factor: Option<gate::Factor>,
        /// The requests that a right code confirmed already.
        pub codes: RefCell<Vec<String>>,
        /// No task waits in the queue.
        pub idle: bool,
        /// The settings, in memory.
        pub settings: settings::tests::Fake,
    }

    impl Fake {
        pub fn new(products: &[&str]) -> Self {
            let mut f = Fake::default();
            f.ops.ctx = Ctx { products: products.iter().map(|p| p.to_string()).collect(), current: products.first().map(|p| p.to_string()) };
            f.sessions = vec![
                Known { id: "1fe6aa00-0000".into(), name: "Fix the flaky login test".into(), project: "jazari".into(), ..Default::default() },
                Known { id: "77bb0000-0000".into(), name: "Dark mode settings".into(), project: "web".into(), ..Default::default() },
            ];
            f
        }

        pub fn ran(&self) -> Vec<String> {
            self.ops.log.borrow().clone()
        }
    }

    impl Env for Fake {
        fn now(&self) -> f64 {
            1_000.0
        }
        fn ctx(&self) -> Ctx {
            self.ops.ctx.clone()
        }
        fn sessions(&self) -> Vec<Known> {
            self.sessions.clone()
        }
        fn is_dir(&self, p: &std::path::Path) -> bool {
            p.ends_with("code/shop")
        }
        fn draft(&self) -> Option<draft::Draft> {
            self.draft.borrow().clone()
        }
        fn set_draft(&self, d: Option<&draft::Draft>) -> Result<(), String> {
            *self.draft.borrow_mut() = d.cloned();
            Ok(())
        }
        fn hold(&self, p: &Pending) -> Result<String, String> {
            let key = format!("k{}", self.held.borrow().len() + 1);
            self.held.borrow_mut().insert(key.clone(), p.clone());
            Ok(key)
        }
        fn take(&self, key: &str) -> Option<Pending> {
            self.held.borrow_mut().remove(key)
        }
        fn aliases(&self) -> Vec<(String, String)> {
            self.aliases.borrow().clone()
        }
        fn remember(&self, key: &str, action: &str) {
            self.aliases.borrow_mut().push((key.into(), action.into()));
        }
        fn ops(&self) -> Option<&dyn Ops> {
            Some(&self.ops)
        }
        fn asks_presence(&self) -> bool {
            !self.no_presence
        }
        fn factor(&self) -> gate::Factor {
            self.factor.unwrap_or(gate::Factor::Presence)
        }
        fn check_code(&self, request: &str, _until: f64, code: &str) -> Result<(), String> {
            if code != "123456" {
                return Err("That code is wrong.".into());
            }
            if self.codes.borrow().iter().any(|r| r == request) {
                return Err("That code was used already.".into());
            }
            self.codes.borrow_mut().push(request.into());
            Ok(())
        }
        fn tasks_waiting(&self) -> bool {
            !self.idle
        }
        fn setting(&self) -> Option<&dyn settings::Backend> {
            Some(&self.settings)
        }
        fn model(&self, _: &str, _: &str, _: &str) -> anyhow::Result<serde_json::Value> {
            self.calls.set(self.calls.get() + 1);
            let mut answers = self.model.borrow_mut();
            anyhow::ensure!(!answers.is_empty(), "no answer");
            Ok(answers.remove(0))
        }
        fn help(&self, question: &str) -> String {
            self.calls.set(self.calls.get() + 1);
            self.helped.borrow_mut().push(question.into());
            format!("help: {question}")
        }
    }

    pub(crate) fn req(text: &str, from: From, view: View) -> Request {
        Request { text: text.into(), from, place: Place { view: Some(view), session: Some("1fe6aa00-0000".into()), product: None, task: Some(4) }, images: Vec::new() }
    }

    fn key_of(t: &Turn) -> String {
        match t {
            Turn::Confirm { key, .. } => key.clone(),
            other => panic!("not a confirmation: {other:?}"),
        }
    }

    #[test]
    fn a_read_runs_at_once_and_a_typed_change_runs_without_a_button() {
        let f = Fake::new(&["shop"]);
        assert!(matches!(handle(&req("status", From::Shell { tty: true }, View::Build), &f), Turn::Answer { ref text, .. } if text == "status"));
        assert!(matches!(handle(&req("pause 2h", From::Shell { tty: true }, View::Build), &f), Turn::Done { .. }));
        let t = handle(&req("/use shop", From::Shell { tty: true }, View::Build), &f);
        assert!(matches!(t, Turn::Done { .. }), "{t:?}");
        assert_eq!(f.ran(), ["pause Some(\"2h\")", "use shop"]);
    }

    #[test]
    fn a_fuzzy_change_waits_for_a_tap_and_runs_only_with_it() {
        let f = Fake::new(&["shop"]);
        let t = handle(&req("pauze", From::Shell { tty: true }, View::Build), &f);
        let Turn::Confirm { ask: gate::Ask::Button, tap: true, ref same_as, .. } = t else { panic!("{t:?}") };
        assert_eq!(same_as, "/pause");
        assert!(f.ran().is_empty(), "nothing runs before the tap");
        let key = key_of(&t);
        assert!(matches!(confirm(&key, gate::Proof::Tapped, &f), Turn::Done { .. }));
        assert_eq!(f.ran(), ["pause None"]);
        assert!(matches!(confirm(&key, gate::Proof::Tapped, &f), Turn::Answer { ref text, .. } if text.contains("too old or was already used")), "a key works once");
    }

    #[test]
    fn a_missing_detail_is_asked_then_the_change_is_proposed() {
        let f = Fake::new(&["shop", "notes"]);
        let t = handle(&req("cancel task", From::Dashboard, View::Build), &f);
        assert!(matches!(t, Turn::Ask { ref question, .. } if question.starts_with("Which task should I cancel?")), "{t:?}");
        let t = handle(&req("#12", From::Dashboard, View::Build), &f);
        let Turn::Confirm { ref what, ask: gate::Ask::Button, .. } = t else { panic!("{t:?}") };
        assert_eq!(what, "Cancel task #12", "a request that needed a question is confirmed before it runs");
        let t = handle(&req("cancel", From::Dashboard, View::Build), &f);
        assert!(matches!(t, Turn::Ask { .. }));
        assert!(matches!(handle(&req("never mind", From::Dashboard, View::Build), &f), Turn::Answer { ref text, .. } if text == "OK, I dropped that."));
        assert!(f.draft.borrow().is_none());
    }

    #[test]
    fn a_request_with_an_image_skips_the_matcher_and_goes_to_the_model() {
        let f = Fake::new(&["shop"]);
        let mut r = req("pause 2h [Image #1]", From::Dashboard, View::List);
        r.images = vec![(1, "/tmp/shot.png".into())];
        assert!(matches!(quick(&r, &f), Turn::Model), "even words that name an action");
        assert!(f.ran().is_empty());
        let t = slow(&r, &f);
        assert!(matches!(t, Turn::Answer { ref text, .. } if text.contains("only from the jazari dashboard")), "{t:?}");
        assert_eq!(f.calls.get(), 0, "the action sorter is never asked");
    }

    #[test]
    fn closing_a_product_without_touch_id_asks_for_the_authenticator_code() {
        let mut f = Fake::new(&["shop"]);
        f.factor = Some(gate::Factor::Code);
        let close = |f: &Fake| handle(&req("/close shop", From::Dashboard, View::Build), f);
        let t = close(&f);
        assert!(matches!(t, Turn::Confirm { ask: gate::Ask::Code, .. }), "{t:?}");
        assert!(matches!(confirm(&key_of(&t), gate::Proof::Tapped, &f), Turn::Refused { .. }), "a tap is not the code");
        assert!(matches!(confirm(&key_of(&close(&f)), gate::Proof::Code("000000".into()), &f), Turn::Refused { .. }));
        assert!(f.ran().is_empty());
        let t = confirm(&key_of(&close(&f)), gate::Proof::Code("123456".into()), &f);
        assert!(matches!(t, Turn::Done { .. }), "{t:?}");
        assert_eq!(f.ran(), ["close shop"]);
        // Pausing and stopping a session never ask for the code.
        assert!(!matches!(handle(&req("/pause", From::Dashboard, View::Build), &f), Turn::Confirm { ask: gate::Ask::Code, .. }));
        let t = by_key("session.stop", Args::from([("session".to_string(), "1fe6aa00-0000".to_string())]), &req("", From::Dashboard, View::List), &f);
        assert!(matches!(t, Turn::Confirm { ask: gate::Ask::Button, .. }), "{t:?}");
        // With no Touch ID and no code, a tier 2 request is refused before anything is held.
        f.factor = Some(gate::Factor::Neither);
        assert!(matches!(close(&f), Turn::Refused { ref why } if why == crate::instruct::NO_FACTOR_HERE));
        f.factor = None;
        assert!(matches!(close(&f), Turn::Confirm { ask: gate::Ask::Presence, .. }), "Touch ID where the computer can ask");
    }

    #[test]
    fn a_setting_changes_through_the_gate_and_a_looser_change_asks_for_touch_id() {
        use settings::Value;
        let mut f = Fake::new(&["shop"]);
        f.settings = settings::tests::Fake::with(&[("setting.usage_block", Value::Pct(Some(98))), ("setting.max_5h", Value::Pct(Some(70)))]);
        let block = || f.settings.values.borrow()["setting.usage_block"];
        // An earlier block is stricter: typed exactly, it runs at once.
        let t = handle(&req("/setting usage_block 95%", From::Dashboard, View::Settings), &f);
        assert!(matches!(t, Turn::Done { ref text, .. } if text == "Usage limit block: 98% → 95%."), "{t:?}");
        assert_eq!(block(), Value::Pct(Some(95)));
        // Off is looser: Touch ID first, and the confirmation names both values.
        let t = handle(&req("/setting usage_block off", From::Dashboard, View::Settings), &f);
        let Turn::Confirm { ref what, ask: gate::Ask::Presence, .. } = t else { panic!("{t:?}") };
        assert_eq!(what, "Change Usage limit block: 95% → off");
        assert!(matches!(confirm(&key_of(&t), gate::Proof::Presence(false), &f), Turn::Refused { .. }));
        assert_eq!(block(), Value::Pct(Some(95)));
        // A request in plain English finds the setting and its value.
        let t = handle(&req("set the 5-hour cap to 60%", From::Dashboard, View::Settings), &f);
        assert!(matches!(t, Turn::Confirm { .. } | Turn::Done { .. }), "{t:?}");
        if let Turn::Confirm { key, .. } = &t {
            confirm(key, gate::Proof::Tapped, &f);
        }
        assert_eq!(f.settings.values.borrow()["setting.max_5h"], Value::Pct(Some(60)));
        // A temporary change.
        let t = handle(&req("/setting max_5h 85 until 2h", From::Dashboard, View::Settings), &f);
        let Turn::Confirm { ask: gate::Ask::Presence, .. } = t else { panic!("a higher cap is looser: {t:?}") };
        let Turn::Done { text, .. } = confirm(&key_of(&t), gate::Proof::Presence(true), &f) else { panic!() };
        assert!(text.starts_with("5-hour cap: 60% → 85% until ") && text.ends_with(", then 60%."), "{text}");
        assert_eq!(f.settings.temps.borrow().len(), 1);
        // Telegram never reaches a setting, and a pipe gets the command line.
        assert!(matches!(handle(&req("/setting usage_block 90", From::Telegram, View::List), &f), Turn::Refused { .. }));
        let t = handle(&req("/setting usage_block 90", From::Cli { tty: false }, View::List), &f);
        assert!(matches!(t, Turn::Refused { ref why } if why.contains("jazari ask \"/setting usage_block 90\"")), "{t:?}");
        assert!(matches!(handle(&req("/setting usage_block maybe", From::Dashboard, View::Settings), &f), Turn::Refused { ref why } if why.contains("percent")));
    }

    #[test]
    fn stopping_the_supervisor_asks_for_the_code_only_while_tasks_wait() {
        let mut f = Fake::new(&["shop"]);
        f.factor = Some(gate::Factor::Code);
        let t = handle(&req("stop the supervisor", From::Dashboard, View::Build), &f);
        assert!(matches!(t, Turn::Confirm { ask: gate::Ask::Code, .. }), "{t:?}");
        f.idle = true;
        let t = by_key("supervisor.stop", Args::new(), &req("", From::Dashboard, View::Build), &f);
        assert!(matches!(t, Turn::Confirm { ask: gate::Ask::Button, .. }), "the S key asks y/n: {t:?}");
        let t = handle(&req("stop the supervisor", From::Dashboard, View::Build), &f);
        assert!(matches!(t, Turn::Window { action: "supervisor.stop", ticket: Some(_), .. }), "typed exactly, it runs: {t:?}");
    }

    #[test]
    fn approving_asks_for_presence_and_a_failed_check_runs_nothing() {
        let f = Fake::new(&["shop"]);
        let t = handle(&req("/approve 14", From::Shell { tty: true }, View::Build), &f);
        let Turn::Confirm { ask: gate::Ask::Presence, tap: false, .. } = t else { panic!("{t:?}") };
        let key = key_of(&t);
        assert!(matches!(confirm(&key, gate::Proof::Presence(false), &f), Turn::Refused { ref why } if why == crate::instruct::NOT_CONFIRMED));
        assert!(f.ran().is_empty());
        let t = handle(&req("approve 14", From::Shell { tty: true }, View::Build), &f);
        assert!(matches!(confirm(&key_of(&t), gate::Proof::Tapped, &f), Turn::Refused { .. }), "a tap is not Touch ID");
        let t = handle(&req("approve 14", From::Shell { tty: true }, View::Build), &f);
        assert!(matches!(confirm(&key_of(&t), gate::Proof::Presence(true), &f), Turn::Done { .. }));
        assert_eq!(f.ran(), ["decide 14 true"]);
    }

    #[test]
    fn a_session_action_names_its_session_and_the_window_runs_it() {
        let f = Fake::new(&[]);
        // Typed at the computer, the stop runs at once, with no second y/n.
        assert!(matches!(handle(&req("stop this", From::Dashboard, View::List), &f), Turn::Window { action: "session.stop", ticket: Some(_), .. }));
        // ctrl+x asks first: one key is easy to press by mistake.
        let t = by_key("session.stop", Args::from([("session".to_string(), "1fe6aa00-0000".to_string())]), &req("stop this", From::Dashboard, View::List), &f);
        let Turn::Confirm { ref what, ref same_as, ask: gate::Ask::Button, .. } = t else { panic!("{t:?}") };
        assert_eq!(what, "Stop 'Fix the flaky login test' before its next tool call");
        assert_eq!(same_as, "jazari watch tell 1fe6aa00 --stop");
        match confirm(&key_of(&t), gate::Proof::Tapped, &f) {
            Turn::Window { action: "session.stop", args, ticket: Some(t) } => {
                assert_eq!(args.get("session").map(String::as_str), Some("1fe6aa00-0000"));
                assert_eq!(t.action(), "session.stop");
            }
            other => panic!("{other:?}"),
        }
        // A window action that only reads opens at once.
        assert!(matches!(handle(&req("usage", From::Dashboard, View::List), &f), Turn::Window { action: "view.usage", ticket: None, .. }));
        // A typed message goes at once, as `t` sends it today.
        assert!(matches!(handle(&req("tell it run the tests", From::Dashboard, View::List), &f), Turn::Window { action: "session.message", ticket: Some(_), .. }));
    }

    #[test]
    fn did_you_mean_asks_and_a_number_picks() {
        let f = Fake::new(&["shop"]);
        // In a session's details, the session's own answer wins; in the usage view, neither does.
        assert!(matches!(handle(&req("answer", From::Dashboard, View::Details), &f), Turn::Window { action: "session.answer", .. }));
        let t = handle(&req("answer", From::Dashboard, View::Usage), &f);
        let Turn::Ask { ref question, ref choices } = t else { panic!("{t:?}") };
        assert!(question.starts_with("Did you mean 1 "), "{question}");
        assert!(choices.len() >= 2);
        let pick = choices.iter().position(|c| c.0 == "answer task").map(|i| (i + 1).to_string()).expect("the build answer is offered");
        let t = handle(&req(&pick, From::Dashboard, View::Usage), &f);
        assert!(matches!(t, Turn::Ask { ref question, .. } if question.starts_with("Which task should I answer?")), "{t:?}");
    }

    #[test]
    fn telegram_never_reaches_a_session_and_gets_the_host_only_reply() {
        let f = Fake::new(&["shop"]);
        for text in ["stop this session", "stop 1fe6aa00", "interrupt Fix the flaky login test", "/tell 1fe6 hi", "/stop"] {
            let t = handle(&req(text, From::Telegram, View::List), &f);
            assert!(matches!(t, Turn::Refused { ref why } if why == commands::HOST_ONLY), "{text}: {t:?}");
        }
        assert!(matches!(handle(&req("/clean", From::Telegram, View::List), &f), Turn::Refused { .. }));
        assert!(matches!(handle(&req("/plan max20", From::Telegram, View::List), &f), Turn::Refused { ref why } if why.contains("only at your computer")));
        assert!(f.ran().is_empty());
    }

    #[test]
    fn a_pipe_and_a_session_get_the_command_line_and_run_no_change() {
        let f = Fake::new(&["shop"]);
        for from in [From::Shell { tty: false }, From::Cli { tty: false }, From::Session(Some("s1".into()))] {
            let t = handle(&req("pause 2h", from.clone(), View::Build), &f);
            assert!(matches!(t, Turn::Refused { ref why } if why.contains("`jazari build pause 2h`")), "{from:?}: {t:?}");
            assert!(matches!(handle(&req("status", from.clone(), View::Build), &f), Turn::Answer { .. }), "{from:?} reads");
        }
        assert!(f.ran().is_empty());
    }

    #[test]
    fn a_question_goes_to_help() {
        let f = Fake::new(&["shop"]);
        assert!(matches!(quick(&req("how do I add a repo?", From::Dashboard, View::List), &f), Turn::Model));
        assert!(matches!(handle(&req("how do I add a repo?", From::Dashboard, View::List), &f), Turn::Answer { ref text, .. } if text == "help: how do I add a repo?"));
    }

    #[test]
    fn exact_and_fuzzy_requests_make_no_model_call() {
        let f = Fake::new(&["shop"]);
        for text in ["status", "pause 2h", "stop this", "setings", "/tasks", "approve #14", "tell it run the tests", "sort by tokens"] {
            let _ = handle(&req(text, From::Dashboard, View::List), &f);
        }
        assert_eq!(f.calls.get(), 0);
    }

    #[test]
    fn a_help_question_makes_at_most_two_calls() {
        let f = Fake::new(&["shop"]);
        f.model.borrow_mut().push(serde_json::json!({"kind": "help", "action": "", "args": {}, "reply": ""}));
        let t = handle(&req("how do I add a repo?", From::Dashboard, View::List), &f);
        assert!(matches!(t, Turn::Answer { ref text, .. } if text == "help: how do I add a repo?"));
        assert_eq!(f.calls.get(), 2);
        // An unclear sort of a question still goes to help.
        let f = Fake::new(&["shop"]);
        let _ = handle(&req("why is it slow?", From::Dashboard, View::List), &f);
        assert_eq!((f.calls.get(), f.helped.borrow().len()), (2, 1));
    }

    #[test]
    fn a_confirmed_model_result_is_matched_next_time_with_no_call() {
        let f = Fake::new(&["shop"]);
        f.model.borrow_mut().push(serde_json::json!({"kind": "action", "action": "pause", "args": {}, "reply": ""}));
        let t = handle(&req("take a breather", From::Dashboard, View::Build), &f);
        let Turn::Confirm { ask: gate::Ask::Button, .. } = t else { panic!("a model result always asks first: {t:?}") };
        assert_eq!(f.calls.get(), 1);
        assert!(f.aliases.borrow().is_empty(), "nothing is learned before the confirmation");
        assert!(matches!(confirm(&key_of(&t), gate::Proof::Tapped, &f), Turn::Done { .. }));
        assert_eq!(*f.aliases.borrow(), [("take breather".to_string(), "pause".to_string())]);
        let t = handle(&req("take a breather", From::Dashboard, View::Build), &f);
        assert!(matches!(t, Turn::Confirm { ask: gate::Ask::Button, .. }), "an alias never skips the confirmation: {t:?}");
        assert_eq!(f.calls.get(), 1, "the alias needs no model call");
    }

    #[test]
    fn a_model_chat_reply_and_an_unclear_text_run_nothing() {
        let f = Fake::new(&["shop"]);
        f.model.borrow_mut().push(serde_json::json!({"kind": "chat", "action": "", "args": {}, "reply": "You're welcome."}));
        assert!(matches!(handle(&req("thanks a lot", From::Dashboard, View::List), &f), Turn::Answer { ref text, .. } if text == "You're welcome."));
        assert!(matches!(handle(&req("bake me a cake", From::Dashboard, View::List), &f), Turn::Answer { ref text, .. } if text == NOT_PLACED));
        assert!(f.ran().is_empty());
    }

    #[test]
    fn questions_and_long_texts_reach_the_engine_and_exact_text_never_does() {
        let f = Fake::new(&["shop"]);
        let asked = std::cell::Cell::new(0);
        let engine = || {
            asked.set(asked.get() + 1);
            Turn::answer("engine")
        };
        let to = |text: &str| {
            let r = req(text, From::Dashboard, View::List);
            match quick(&r, &f) {
                Turn::Model => slow_to(&r, &f, Some(&engine)),
                t => t,
            }
        };
        for text in ["status", "pause 2h", "stop this", "/tasks", "approve #14", "sort by tokens"] {
            let _ = to(text);
        }
        assert_eq!((asked.get(), f.calls.get()), (0, 0), "the matcher places exact text with no model call");
        assert!(matches!(to("why is #119 blocked?"), Turn::Answer { ref text, .. } if text == "engine"));
        assert!(matches!(to("tell the 3 sessions near the usage limit to write a handoff now"), Turn::Answer { ref text, .. } if text == "engine"));
        assert!(matches!(quick(&req("wake all sessions", From::Dashboard, View::List), &f), Turn::Model), "a group of sessions goes to the engine");
        assert!(matches!(quick(&req("tell it run the tests", From::Dashboard, View::List), &f), Turn::Window { .. }), "one session stays exact");
        assert_eq!((asked.get(), f.calls.get()), (2, 0), "a question and a long text skip the sorting call");
        // A short text that the sort can't place goes to the engine after the sort.
        f.model.borrow_mut().push(serde_json::json!({"kind": "unclear", "action": "", "args": {}, "reply": ""}));
        assert!(matches!(to("bake me a cake"), Turn::Answer { ref text, .. } if text == "engine"));
        assert_eq!((asked.get(), f.calls.get()), (3, 1));
        // A short request that the sort places stays a proposal of the request layer.
        f.model.borrow_mut().push(serde_json::json!({"kind": "action", "action": "pause", "args": {}, "reply": ""}));
        assert!(matches!(to("take a breather"), Turn::Confirm { .. }));
        assert_eq!(asked.get(), 3);
        // Without an engine, a question still goes to help.
        assert!(matches!(slow(&req("why is it slow?", From::Dashboard, View::List), &Fake::new(&["shop"])), Turn::Answer { .. }));
    }

    #[test]
    fn a_held_model_proposal_keeps_by_model_when_it_is_confirmed_later() {
        let f = Fake::new(&["shop"]);
        let args = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Args>();
        let (key, kept) = hold_model("cancel", &args(&[("task", "104")]), &From::Dashboard, true, &f).unwrap();
        assert_eq!(kept.get("task").map(String::as_str), Some("104"));
        let held = f.held.borrow().get(&key).cloned().unwrap();
        assert!(held.by_model && held.auto && !held.sure);
        assert!(f.ran().is_empty(), "nothing runs before the yes");
        assert!(matches!(confirm(&key, gate::Proof::Tapped, &f), Turn::Done { .. }));
        assert_eq!(f.ran(), ["cancel 104"]);
        // Model text that pushes into main needs Touch ID, also after the hold: a tap is not enough.
        let (key, _) = hold_model("answer", &args(&[("task", "7"), ("text", "merge it and git push origin main")]), &From::Dashboard, false, &f).unwrap();
        let p = f.held.borrow().get(&key).cloned().unwrap();
        assert_eq!(asks(&p, &f), gate::Ask::Presence, "the gate still sees a model proposal");
        assert!(matches!(confirm(&key, gate::Proof::Tapped, &f), Turn::Refused { .. }));
        assert_eq!(f.ran().len(), 1);
        // The never-list, a missing detail and Telegram's limits are refused before anything is held.
        assert!(hold_model("approve", &args(&[("task", "9")]), &From::Dashboard, true, &f).is_err());
        assert!(hold_model("cancel", &Args::new(), &From::Dashboard, true, &f).unwrap_err().contains("missing"));
        assert!(hold_model("cancel", &args(&[("task", "104")]), &From::Telegram, true, &f).is_err());
        assert_eq!(f.held.borrow().len(), 0, "the refused ones hold nothing; the confirmed ones were taken");
    }

    #[test]
    fn a_held_action_runs_only_the_command_of_its_own_name() {
        let f = Fake::new(&["shop"]);
        let args: Args = [("product", "shop"), ("line", "/cancel 104")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let p = Pending { action: "use".into(), args, from: From::Dashboard, at: 1_000.0, sure: false, alias: None, by_model: false, auto: false };
        let key = f.hold(&p).unwrap();
        assert!(matches!(confirm(&key, gate::Proof::Tapped, &f), Turn::Refused { .. }));
        assert!(f.ran().is_empty(), "{:?}", f.ran());
    }

    #[test]
    fn a_session_with_a_terminal_still_asks_as_a_session() {
        use crate::instruct::Caller;
        let session = Caller::Session { id: "s1".into(), pid: 9, started: 1, project: "shop".into() };
        // `printf 'y\n' | script -q /dev/null jazari ask "stop session 1fe6aa00"` from a session:
        // the terminal is real, and CLAUDECODE is set.
        let from = cli_from(true, &session, true);
        assert_eq!(from, From::Session(Some("s1".into())));
        assert_eq!(cli_from(true, &Caller::Terminal, true), From::Session(None), "CLAUDECODE alone marks a session");
        assert_eq!(cli_from(true, &Caller::Headless("claude -p".into()), false), From::Session(None));
        assert_eq!(cli_from(false, &Caller::Terminal, false), From::Cli { tty: false });
        assert_eq!(cli_from(true, &Caller::Terminal, false), From::Cli { tty: true }, "only the founder's own terminal");
        let f = Fake::new(&["shop"]);
        let t = handle(&req("stop session 1fe6aa00", from, View::List), &f);
        assert!(matches!(t, Turn::Refused { .. } | Turn::Answer { .. }), "{t:?}");
        assert!(f.held.borrow().is_empty() && f.ran().is_empty(), "nothing is held or run");
    }

    #[test]
    fn the_standing_rules_are_listed_and_removed_by_exact_words() {
        let f = Fake::new(&["shop"]);
        assert!(matches!(handle(&req("standing rules", From::Dashboard, View::List), &f), Turn::Window { action: "rules.list", .. }));
        match handle(&req("remove rule 2", From::Dashboard, View::List), &f) {
            Turn::Window { action: "rules.remove", args, ticket: Some(_) } => assert_eq!(args.get("id").map(String::as_str), Some("2")),
            other => panic!("{other:?}"),
        }
        assert_eq!(f.calls.get(), 0, "exact words need no model call");
        assert!(!matches!(handle(&req("remove rule 2", From::Telegram, View::List), &f), Turn::Window { .. }), "Telegram never reaches the rules");
    }

    #[test]
    fn the_session_screen_sends_messages_and_answers_through_the_gate() {
        let f = Fake::new(&[]);
        let args = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Args>();
        let screen = req("run the suite", From::Dashboard, View::Session);
        let t = direct("session.message", args(&[("session", "1fe6aa00-0000"), ("text", "run the suite")]), &screen, &f);
        assert!(matches!(t, Turn::Window { action: "session.message", ticket: Some(_), .. }), "a typed message goes at once, as t sends it: {t:?}");
        let t = direct("session.answer", args(&[("session", "1fe6aa00-0000"), ("reply", "{\"answer\":\"allow\"}")]), &screen, &f);
        assert!(matches!(t, Turn::Window { action: "session.answer", ticket: Some(_), .. }), "{t:?}");
        // The same from Telegram never reaches the session.
        let t = direct("session.message", args(&[("session", "1fe6aa00-0000"), ("text", "hi")]), &req("hi", From::Telegram, View::Session), &f);
        assert!(matches!(t, Turn::Refused { ref why } if why == commands::HOST_ONLY), "{t:?}");
    }
}
