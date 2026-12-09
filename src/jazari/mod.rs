//! jazari: the part of jazari that runs an AI software team.
//! - Telegram: pairing, the bridge that takes commands about jazari's own work, and `notify` for
//!   scripts.
//! - The engine: products, a task queue, and a supervisor that runs each task as a headless
//!   Claude worker in the product's container. It sleeps whenever the subscription's usage windows
//!   call for it.

pub(crate) mod accounts;
pub(crate) mod asks;
mod audit;
pub(crate) mod branch;
mod bridge;
pub(crate) mod cadence;
mod card;
mod ci;
pub(crate) mod classify;
pub mod commands;
pub mod connections;
pub mod dashboard;
pub(crate) mod desk;
pub(crate) mod discuss;
pub(crate) mod dupes;
mod egress;
mod evals;
pub(crate) mod feed;
pub(crate) mod git;
pub(crate) mod intent;
pub(crate) mod ledger;
pub(crate) mod limits;
pub(crate) mod llm;
pub mod manifest;
mod model_choice;
mod personas;
mod profile;
mod report;
mod retro;
mod routine;
pub(crate) mod sandbox;
pub(crate) mod schedule;
pub mod secrets;
// The commands for instructions from founder sessions and for Telegram control.
mod session_cli;
pub(crate) mod service;
mod spinner;
pub(crate) mod shell;
pub(crate) mod store;
mod supervisor;
pub mod telegram;
pub(crate) mod worker;

use clap::Subcommand;
use std::path::PathBuf;
use telegram::{Bot, Curl};

#[derive(Subcommand)]
pub enum JazariCmd {
    /// Start a product from an idea: a new git repo, and a task for the Chief of Staff to plan it.
    #[command(hide = true)]
    New {
        /// The product's name: lowercase letters, digits and dashes.
        name: String,
        /// The idea, in your own words.
        #[arg(required = true)]
        idea: Vec<String>,
        /// Keep improving it after your tasks are done (see `mode`).
        #[arg(long)]
        autonomous: bool,
    },
    /// List the products, and show which one is current.
    #[command(hide = true)]
    Products,
    /// Choose the current product: the shell and Telegram use it when a command names no product.
    #[command(hide = true)]
    Use {
        /// The product's name.
        product: String,
    },
    /// Add or list the products jazari works on (each gets its own container).
    #[command(subcommand)]
    #[command(hide = true)]
    Product(ProductCmd),
    /// Give a product a new idea for the Chief of Staff to plan (default: the current product).
    #[command(hide = true)]
    Idea {
        /// The idea, in your own words. A first word that names the current product is the product.
        #[arg(required = true, value_name = "IDEA")]
        words: Vec<String>,
        /// The product (default: the current product).
        #[arg(long)]
        product: Option<String>,
    },
    /// Queue a task for a product's workers (default: the current product).
    #[command(hide = true)]
    Task {
        /// What to do, in one line. A first word that names the current product is the product.
        #[arg(required = true, value_name = "TITLE")]
        words: Vec<String>,
        /// The product (default: the current product).
        #[arg(long)]
        product: Option<String>,
        /// The persona that does it.
        #[arg(long, default_value = "engineer")]
        role: String,
        /// Higher runs first.
        #[arg(long, default_value_t = 0)]
        priority: i64,
        /// More detail for the worker.
        #[arg(long, default_value = "")]
        brief: String,
    },
    /// Queue a scheduled job now (bugs, red-team, ux, …) as a normal task for a product (default:
    /// the current product). With no job, list the jobs.
    #[command(alias = "run-job")]
    #[command(hide = true)]
    Job {
        /// The job, such as red-team (alone: list the jobs).
        job: Option<String>,
        /// The product (default: the current product).
        product: Option<String>,
    },
    /// Cancel a task: the supervisor never starts it, and a running task's worker is stopped.
    #[command(hide = true)]
    Cancel {
        /// The task's number, such as 12.
        task: i64,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Hold one task: it doesn't start until resume-task, and a running one stops.
    #[command(hide = true)]
    PauseTask {
        /// The task's number, such as 4.
        task: i64,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Queue a paused task again.
    #[command(hide = true)]
    ResumeTask {
        /// The task's number, such as 4.
        task: i64,
    },
    /// Close a product: it leaves the lists and its tasks stop. Its repo and its data stay.
    #[command(hide = true)]
    Close {
        /// The product's name.
        product: String,
    },
    /// Queue a failed or cancelled task again, with its attempts reset.
    #[command(hide = true)]
    Retry {
        /// The task's number, such as 12.
        task: i64,
    },
    /// Move a queued task to the top of its product's queue.
    #[command(hide = true)]
    Top {
        /// The task's number, such as 12.
        task: i64,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Answer a blocked task's question; it goes back in the queue with your answer.
    #[command(hide = true)]
    Answer {
        /// The task's number, such as 39.
        task: i64,
        /// Your answer: an option's label, its number, or your own words.
        #[arg(required = true)]
        answer: Vec<String>,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Approve a task's deploy, spend or contact request.
    #[command(hide = true)]
    Approve {
        /// The task's number, such as 14.
        task: i64,
    },
    /// Deny a task's deploy, spend or contact request.
    #[command(hide = true)]
    Deny {
        /// The task's number, such as 14.
        task: i64,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Accept a proposal from jazari (an automatic check for a recurring problem).
    #[command(hide = true)]
    Accept {
        /// The proposal's number, such as 3.
        id: i64,
    },
    /// Ignore a proposal from jazari.
    #[command(hide = true)]
    Ignore {
        /// The proposal's number, such as 3.
        id: i64,
    },
    /// Ask about the work; the answer uses what `status` and `tasks` show (one Claude call).
    #[command(hide = true)]
    Ask {
        /// Your question, such as "why did #40 fail?".
        #[arg(required = true)]
        question: Vec<String>,
    },
    /// Start or go on with a discussion: `#24` or a product name first picks the topic, and the
    /// rest is your question. Prints jazari's answer and the ways to settle it.
    #[command(hide = true)]
    Discuss {
        /// `#24` or a product name first, then your question.
        words: Vec<String>,
    },
    /// List the discussions, newest first.
    #[command(hide = true)]
    Threads,
    /// Close the current discussion; `settled` marks it as decided.
    #[command(hide = true)]
    Done {
        /// `settled` marks the discussion as decided.
        settled: Option<String>,
    },
    /// What jazari's build work is connected to: the Claude Code accounts (required), the Telegram
    /// bots (optional) and the background supervisor, each with what is missing and how to fix it.
    #[command(hide = true)]
    Connections {
        /// table, or json for tools.
        #[arg(long, value_enum, default_value = "table")]
        format: crate::act::Format,
    },
    /// Products, tasks, the usage at the last run, and the machine's disk and memory.
    #[command(hide = true)]
    Status {
        /// table, or json for tools.
        #[arg(long, value_enum, default_value = "table")]
        format: crate::act::Format,
    },
    /// List tasks: running and blocked first, then queued, then finished.
    #[command(hide = true)]
    Tasks {
        /// Only this product's tasks.
        #[arg(long)]
        product: Option<String>,
        /// How many tasks to list.
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
        /// table, or json for tools.
        #[arg(long, value_enum, default_value = "table")]
        format: crate::act::Format,
    },
    /// The last usage reading, your caps, and whether jazari would start a task now. With options,
    /// sets the caps; "off" removes one cap.
    #[command(hide = true)]
    Limits {
        /// Stop when the whole account has used this percent of the 5-hour window (1-100).
        #[arg(long = "max-5h", value_name = "PCT")]
        max_5h: Option<String>,
        /// Stop when the whole account has used this percent of the 7-day window (1-100).
        #[arg(long = "max-7d", value_name = "PCT")]
        max_7d: Option<String>,
        /// Stop when jazari's own runs have used this many tokens in the 5-hour window (500k, 2M).
        #[arg(long = "max-tokens-5h", value_name = "TOKENS")]
        max_tokens_5h: Option<String>,
        /// Stop when jazari's own runs have used this many tokens in the 7-day window.
        #[arg(long = "max-tokens-7d", value_name = "TOKENS")]
        max_tokens_7d: Option<String>,
        /// Remove all caps; the plan's reserve applies again.
        #[arg(long, conflicts_with_all = ["max_5h", "max_7d", "max_tokens_5h", "max_tokens_7d"])]
        clear: bool,
        /// table, or json for tools.
        #[arg(long, value_enum, default_value = "table")]
        format: crate::act::Format,
    },
    /// Desk hours: while you work at the desk, jazari starts no new work on your own Claude account,
    /// and at night it works up to 95% of each window. Without options, shows the setting.
    #[command(hide = true)]
    Desk {
        /// on or off.
        state: Option<String>,
        /// The desk hours in your local time, such as 09:00-18:00.
        #[arg(long, value_name = "HH:MM-HH:MM")]
        hours: Option<String>,
        /// Your local time's offset from UTC, such as +6 or +5:30.
        #[arg(long, value_name = "OFFSET", allow_hyphen_values = true)]
        utc: Option<String>,
        /// The office days, such as sun-thu or mon,wed,fri.
        #[arg(long, value_name = "DAYS")]
        days: Option<String>,
        /// Let jazari work in desk hours: today (until today's desk hours end), on, off, or until a
        /// time such as 15:00.
        #[arg(long = "override", value_name = "today|on|off|HH:MM")]
        override_: Option<String>,
    },
    /// The build events: what changed in the team's work. --follow prints new ones as they come.
    Events {
        /// Only the events after this event id.
        #[arg(long)]
        since: Option<i64>,
        /// Keep reading the store every second and print each new event (Ctrl-C ends it).
        #[arg(long)]
        follow: bool,
        /// table, or json for tools.
        #[arg(long, value_enum, default_value = "table")]
        format: crate::act::Format,
    },
    /// Run main's team/checks.sh on a task's branch in the product's container, as the supervisor does. Changes nothing.
    Checks {
        /// The task's number, such as 119.
        task: i64,
        /// Run them on main merged into the branch.
        #[arg(long)]
        merged: bool,
    },
    /// Set a task's priority: a higher number starts first. The audit record keeps the change.
    Priority {
        /// The task's number, such as 12.
        task: i64,
        /// The new priority.
        priority: i64,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Print a task's report: what jazari did and why, for a person (default) or an AI session (--ai).
    #[command(hide = true)]
    Report {
        /// The task's number, such as 12.
        task: i64,
        /// The full version for AI sessions, with ids, paths and audit record lines.
        #[arg(long)]
        ai: bool,
        /// Print only the report's file path, for citing it.
        #[arg(long)]
        path: bool,
        /// Build the report again from the store, the audit record and git.
        #[arg(long)]
        refresh: bool,
    },
    /// List the task reports, newest task first.
    #[command(hide = true)]
    Reports {
        /// Only this product's reports.
        #[arg(long)]
        product: Option<String>,
        /// How many reports to list.
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
    },
    /// Your messages to jazari and what came of each, the ones that need a look first. With an id,
    /// the full trail of that message.
    #[command(hide = true)]
    Messages {
        /// A message id, such as 41 or M41.
        id: Option<String>,
        /// Only the messages about this product.
        #[arg(long)]
        product: Option<String>,
        /// Every message, not only the newest 20.
        #[arg(long)]
        all: bool,
        /// table, or json for tools.
        #[arg(long, value_enum, default_value = "table")]
        format: crate::act::Format,
    },
    /// Tell the team something about how you like the work done; jazari learns it after a few times.
    #[command(hide = true)]
    Feedback {
        /// What you like or don't like. A first word that names a product, or `all`, is the product.
        #[arg(required = true, value_name = "TEXT")]
        words: Vec<String>,
        /// The product, or `all` (default: the current product, or all products).
        #[arg(long)]
        product: Option<String>,
    },
    /// Set a preference now: a product (or `all`), an area (design, copy, code, product, process,
    /// communication) and the rule.
    #[command(hide = true)]
    Prefer {
        /// A product's name, or `all`.
        product: String,
        /// design, copy, code, product, process or communication.
        area: String,
        /// The rule, in your own words.
        #[arg(required = true)]
        rule: Vec<String>,
    },
    /// List what jazari has learned about how you like the work done.
    #[command(hide = true)]
    Prefs {
        /// Only this product's preferences.
        #[arg(long)]
        product: Option<String>,
    },
    /// Drop a preference (it stays in the history).
    #[command(hide = true)]
    Forget {
        /// The preference's number, from `prefs`.
        id: i64,
    },
    /// Set how a product works: `normal` stops when your tasks are done; `autonomous` keeps
    /// improving it (bugs, security, UX, performance, docs, next improvements).
    #[command(hide = true)]
    Mode {
        /// [PRODUCT] normal|autonomous. Without a product, the current product.
        #[arg(required = true, num_args = 1..=2, value_name = "[PRODUCT] MODE")]
        args: Vec<String>,
    },
    /// Let jazari answer a worker's routine question with the worker's recommended option (`on`,
    /// the default), or send every question to you (`off`).
    #[command(alias = "autoanswer")]
    #[command(hide = true)]
    AutoAnswer {
        /// [PRODUCT] on|off. Without a product, the current product.
        #[arg(required = true, num_args = 1..=2, value_name = "[PRODUCT] STATE")]
        args: Vec<String>,
    },
    /// Run the product's own GitHub CI on each task branch before it merges (`on`), or not (`off`,
    /// the default). jazari pushes only the task branch, from your computer, and deletes it again
    /// after the merge.
    #[command(hide = true)]
    Ci {
        /// [PRODUCT] on|off. Without a product, the current product.
        #[arg(required = true, num_args = 1..=2, value_name = "[PRODUCT] STATE")]
        args: Vec<String>,
    },
    /// Show or set your Claude plan (pro, max5, max20); it sets how hard jazari works and what it keeps for you.
    #[command(hide = true)]
    Plan {
        /// pro, max5 or max20 (alone: show the plan).
        plan: Option<String>,
    },
    /// Start no new task for a while (30m, 2h, 1d) or until `resume`; a running task finishes.
    #[command(hide = true)]
    Pause {
        /// How long: 30m, 2h or 1d (default: until `resume`).
        duration: Option<String>,
        /// The same as DURATION, as `jazari watch pause` takes it.
        #[arg(long = "for", value_name = "DURATION", conflicts_with = "duration")]
        for_: Option<String>,
        #[command(flatten)]
        said: session_cli::Said,
    },
    /// Start tasks again after `pause`.
    #[command(hide = true)]
    Resume,
    /// List the roles workers can take, with their model tier and rubric.
    #[command(hide = true)]
    Personas {
        /// Copy the built-in personas.md and rubrics.md to ~/.jazari/build/ to edit; jazari uses those copies.
        #[arg(long)]
        export: bool,
    },
    /// How each role's work fares at each gate: checks, evaluator, reviews, the merge queue.
    #[command(hide = true)]
    Quality,
    /// The team retro: proposals to change the roles and rubrics where reviews keep failing.
    #[command(hide = true)]
    Retro {
        /// Run a retro now instead of waiting until one is due (one Claude call on the lead model).
        #[arg(long)]
        now: bool,
    },
    /// Check the team after a change to personas, rubrics or the evaluator: lint for free, then
    /// calibrate the judges with known-good and known-bad cases, with effort matched to the change.
    #[command(hide = true)]
    Evals {
        /// Check everything at full effort, as if nothing had been checked before.
        #[arg(long)]
        all: bool,
        /// Show what changed and what would run, without running it.
        #[arg(long)]
        dry_run: bool,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
        /// Check the chat instead of the team: run its 4 scenarios on Sonnet and Opus with the
        /// real model, and print a score for each. It spends Claude usage and needs JAZARI_HOME.
        #[arg(long, conflicts_with_all = ["all", "dry_run"])]
        chat: bool,
    },
    /// Check that the audit record is whole.
    #[command(hide = true)]
    Audit,
    /// Connect your Telegram bot: pair a chat, send a test message, check or remove the pairing,
    /// and save, choose or remove bots.
    #[command(subcommand)]
    #[command(hide = true)]
    Telegram(TelegramCmd),
    /// The Claude login tokens jazari's work runs on: save, order, choose, skip or remove them,
    /// and turn automatic switching on or off.
    #[command(subcommand)]
    #[command(hide = true)]
    Claude(ClaudeCmd),
    /// Take commands about jazari's own work from the paired Telegram chat (runs until stopped).
    #[command(hide = true)]
    Bridge,
    /// Run the bridge or the supervisor in the background on macOS: it starts at login and again
    /// after a crash. Nothing runs this way until you install it.
    #[command(subcommand)]
    #[command(hide = true)]
    Service(ServiceCmd),
    /// Send a message to the paired Telegram chat (credentials in it are redacted).
    #[command(hide = true)]
    Notify {
        /// The message; read from stdin when left out.
        message: Vec<String>,
    },
    /// Run the supervisor: take queued tasks one at a time until stopped (--once: at most one task).
    #[command(alias = "run")]
    #[command(hide = true)]
    Supervisor {
        /// Run at most one task, then stop.
        #[arg(long)]
        once: bool,
        /// Start even if the persona checks (`jazari build evals`) block.
        #[arg(long)]
        skip_evals: bool,
    },
    /// Save a handoff prompt (stdin or --file) and open a new terminal where a fresh session starts from it.
    #[command(hide = true)]
    Handoff(crate::handoff::HandoffArgs),
    /// List the rules a Claude Code session can start with, or print the command that loads a chosen set.
    #[command(hide = true)]
    Rules(crate::rules::RulesArgs),
    /// Write, edit, copy or delete your own prompts: `new` drafts one from a rough idea with Claude.
    #[command(hide = true)]
    #[command(subcommand)]
    Prompt(crate::prompt_gen::PromptCmd),
    /// List, write, edit, copy, delete or install skills: `new` writes one from a rough idea with Claude.
    #[command(hide = true)]
    #[command(subcommand)]
    Skill(crate::prompt_gen::SkillCmd),
    /// The prompts and skills saved for this folder's project: show, edit, add, remove, clear, list.
    #[command(hide = true)]
    Project(crate::project::ProjectArgs),
    /// Print the `claude` command that starts a session with the coordination rules.
    #[command(hide = true)]
    Coordination(crate::rules::CoordinationArgs),
    // Instructions from founder sessions, and Telegram control (`session_cli.rs`).
    #[command(flatten)]
    Session(session_cli::SessionCmd),
}

#[derive(Subcommand)]
pub enum ProductCmd {
    /// Add a product: a name (lowercase, digits, dashes) and its git repo folder.
    Add {
        /// The product's name: lowercase letters, digits and dashes.
        name: String,
        /// The folder of the product's git repo.
        repo: std::path::PathBuf,
    },
    /// List the products.
    List,
}

#[derive(Subcommand)]
pub enum TelegramCmd {
    /// Show a one-time code and wait for it in a private chat with the bot; that chat becomes the only one obeyed.
    Pair {
        /// A saved bot (default: the bot in use).
        name: Option<String>,
    },
    /// Send a test message to the paired chat.
    Test,
    /// Whether the bot token and a paired chat are set.
    Status,
    /// Forget the paired chat of the bot in use.
    Unpair,
    /// The saved bots, the one in use, and whether each is paired.
    Bots,
    /// Save another bot: its token is read with hidden input and stored in the Keychain or the Secret Service.
    Add {
        /// A name for the bot, such as `alerts`.
        name: String,
    },
    /// Save a new token for a saved bot, such as after `/revoke` in @BotFather. The paired chat stays.
    Token {
        /// The saved bot's name.
        name: String,
    },
    /// Talk through another saved, paired bot. Open cards move to it.
    Use {
        /// The bot's name.
        name: String,
    },
    /// Remove a saved bot that is not in use, and its token and pairing.
    Remove {
        /// The bot's name.
        name: String,
    },
}

#[derive(Subcommand)]
pub enum ClaudeCmd {
    /// The saved Claude tokens, in the order jazari uses them.
    Tokens,
    /// Save a Claude token (from `claude setup-token`): it is read with hidden input and stored in the Keychain or the Secret Service.
    Add {
        /// A name for the token, such as `work`.
        name: String,
        /// The account's plan: pro, max5 or max20.
        #[arg(long)]
        plan: Option<String>,
        /// Your own Claude Code sessions use this account too.
        #[arg(long)]
        mine: bool,
    },
    /// Run the next tasks on this token: it moves to the top of the order.
    Use {
        /// The token's name.
        name: String,
    },
    /// Set the order of use: the named tokens first.
    Order {
        /// The tokens' names, first one first.
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Mark a token "don't use" (on), or use it again (off).
    Skip {
        /// The token's name.
        name: String,
        /// on or off.
        state: String,
    },
    /// Remove a saved token and its secret.
    Remove {
        /// The token's name.
        name: String,
    },
    /// When the first token is full, run the next task on the next token (on), or wait (off, the default).
    #[command(name = "auto-switch")]
    AutoSwitch {
        /// on or off.
        state: String,
    },
}

#[derive(Subcommand)]
pub enum ServiceCmd {
    /// Install and start services (default: the bridge only; the supervisor spends usage, so name it).
    Install {
        /// bridge, supervisor, or both.
        #[arg(value_enum)]
        parts: Vec<service::Part>,
    },
    /// Stop and remove services (default: both). The logs are kept.
    Uninstall {
        /// bridge, supervisor, or both.
        #[arg(value_enum)]
        parts: Vec<service::Part>,
    },
    /// Whether each service is installed and running, and where its log is.
    Status,
    /// Start installed services again on this binary (`jazari update` runs it after an update).
    #[command(hide = true)]
    Refresh,
}

/// jazari's own files: `~/.jazari/build`.
pub fn dir() -> PathBuf {
    crate::data_dir().join("build")
}

/// The saved Telegram bot `id`, from its token in the secret store.
fn bot_of(id: &str) -> anyhow::Result<Bot<Curl>> {
    let service = secrets::telegram_token_service(id);
    let token = secrets::get(&service).ok_or_else(|| anyhow::anyhow!("no Telegram bot token: {}", secrets::how_to_add(&service)))?;
    Ok(Bot::of(id, Curl::new(token)))
}

/// The chat that the saved Telegram bot `id` is paired with.
fn chat_of(id: &str) -> anyhow::Result<i64> {
    let pair = if id == accounts::DEFAULT { "jazari build telegram pair".to_string() } else { format!("jazari build telegram pair {id}") };
    secrets::get(&secrets::telegram_chat_service(id)).and_then(|c| c.parse().ok()).ok_or_else(|| anyhow::anyhow!("no Telegram chat is paired; run `{pair}`"))
}

/// The bot in use (`jazari build telegram use`).
fn bot() -> anyhow::Result<Bot<Curl>> {
    bot_of(&accounts::active_bot_id())
}

fn chat() -> anyhow::Result<i64> {
    chat_of(&accounts::active_bot_id())
}

/// `jazari build` alone opens the build shell.
pub fn run(cmd: Option<JazariCmd>) -> anyhow::Result<()> {
    let Some(cmd) = cmd else { return shell::run() };
    // An instruction to the builder goes through the gate first, whoever runs it (`session_cli.rs`).
    let Some((cmd, message)) = session_cli::gate(cmd)? else { return Ok(()) };
    let result = run_cmd(cmd);
    session_cli::done(message, &result);
    result
}

fn run_cmd(cmd: JazariCmd) -> anyhow::Result<()> {
    match cmd {
        JazariCmd::Session(c) => session_cli::run(c),
        JazariCmd::Handoff(a) => crate::handoff::run(a),
        JazariCmd::Rules(a) => crate::rules::run(a),
        JazariCmd::Prompt(c) => crate::prompt_gen::run(c),
        JazariCmd::Skill(c) => crate::prompt_gen::run_skill(c),
        JazariCmd::Project(a) => crate::project::run(a),
        JazariCmd::Coordination(a) => crate::rules::run_coordination(a),
        JazariCmd::Telegram(TelegramCmd::Pair { name }) => run_account_cli(accounts::AccountCmd::PairBot(name)),
        JazariCmd::Telegram(TelegramCmd::Bots) => run_account_cli(accounts::AccountCmd::Bots),
        JazariCmd::Telegram(TelegramCmd::Add { name }) => run_account_cli(accounts::AccountCmd::AddBot(name)),
        JazariCmd::Telegram(TelegramCmd::Token { name }) => run_account_cli(accounts::AccountCmd::BotToken(name)),
        JazariCmd::Telegram(TelegramCmd::Use { name }) => run_account_cli(accounts::AccountCmd::UseBot(name)),
        JazariCmd::Telegram(TelegramCmd::Remove { name }) => run_account_cli(accounts::AccountCmd::RemoveBot(name)),
        JazariCmd::Claude(c) => {
            let state = |s: &str| match s.to_ascii_lowercase().as_str() {
                "on" => Ok(true),
                "off" => Ok(false),
                _ => Err(anyhow::anyhow!("expected on or off, got {s}")),
            };
            run_account_cli(match c {
                ClaudeCmd::Tokens => accounts::AccountCmd::Tokens,
                ClaudeCmd::Add { name, plan, mine } => accounts::AccountCmd::AddToken { name, plan, mine },
                ClaudeCmd::Use { name } => accounts::AccountCmd::UseToken(name),
                ClaudeCmd::Order { names } => accounts::AccountCmd::Order(names),
                ClaudeCmd::Skip { name, state: s } => accounts::AccountCmd::Skip { name, on: state(&s)? },
                ClaudeCmd::Remove { name } => accounts::AccountCmd::RemoveToken(name),
                ClaudeCmd::AutoSwitch { state: s } => accounts::AccountCmd::AutoSwitch(state(&s)?),
            })
        }
        JazariCmd::Telegram(TelegramCmd::Test) => {
            bot()?.send(chat()?, "Test message from jazari: the bridge can reach you.")?;
            println!("Sent.");
            Ok(())
        }
        JazariCmd::Telegram(TelegramCmd::Status) => {
            let active = accounts::active_bot_id();
            println!("Saved bot in use: {active}");
            let token = secrets::get(&secrets::telegram_token_service(&active)).is_some();
            println!("Bot token: {}", if token { "set" } else { "missing" });
            if token {
                println!("Bot: @{}", bot()?.username()?);
            }
            println!("Paired chat: {}", if chat().is_ok() { "yes".to_string() } else { format!("no (`{}`)", accounts::AccountCmd::PairBot(Some(active)).cli()) });
            Ok(())
        }
        JazariCmd::Telegram(TelegramCmd::Unpair) => {
            let service = secrets::telegram_chat_service(&accounts::active_bot_id());
            let removed = secrets::delete(&service)?;
            let env = secrets::env_name(&service);
            if std::env::var(&env).is_ok_and(|v| !v.trim().is_empty()) {
                println!("{env} is set, so that chat is still paired: unset it in the environment that runs jazari.");
            } else if removed {
                println!("Unpaired: no chat can control jazari until you pair again.");
            } else {
                println!("No paired chat was stored here, so nothing changed.");
            }
            Ok(())
        }
        JazariCmd::Bridge => {
            crate::act::set_origin(crate::act::Origin::Telegram);
            bridge::run(&|id: &str| Ok((bot_of(id)?, chat_of(id)?)), &accounts::active_bot_id, &dir())
        }
        JazariCmd::Service(cmd) => {
            let e = service::Env::real()?;
            let print = &mut |line: String| println!("{line}");
            match cmd {
                ServiceCmd::Install { parts } => service::install(&e, if parts.is_empty() { &[service::Part::Bridge] } else { &parts }, print),
                ServiceCmd::Uninstall { parts } => service::uninstall(&e, if parts.is_empty() { &service::Part::ALL } else { &parts }, print),
                ServiceCmd::Status => service::status(&e, print),
                ServiceCmd::Refresh => service::refresh(&e, print),
            }
        }
        JazariCmd::Notify { message } => {
            let mut text = message.join(" ");
            if text.trim().is_empty() {
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
            }
            anyhow::ensure!(!text.trim().is_empty(), "nothing to send");
            bot()?.send(chat()?, text.trim())
        }
        JazariCmd::Product(ProductCmd::Add { name, repo }) => {
            println!("{}", add_product(&open()?, &name, &repo)?);
            Ok(())
        }
        JazariCmd::Products => run_command(commands::Command::Products),
        JazariCmd::Use { product } => run_command(commands::Command::Use(product)),
        JazariCmd::Status { format: crate::act::Format::Table } => run_command(commands::Command::Status),
        JazariCmd::Status { format: crate::act::Format::Json } => {
            println!("{}", serde_json::to_string_pretty(&status_json(&open()?, crate::now())?)?);
            Ok(())
        }
        JazariCmd::Connections { format } => {
            let c = connections::gather();
            match format {
                crate::act::Format::Table => print!("{}", c.text()),
                crate::act::Format::Json => println!("{}", serde_json::to_string_pretty(&c.json())?),
            }
            Ok(())
        }
        JazariCmd::Pause { duration, for_, .. } => run_command(commands::Command::Pause(duration.or(for_))),
        JazariCmd::Cancel { task, .. } => run_command(commands::Command::Manage { task, op: commands::TaskOp::Cancel }),
        JazariCmd::Retry { task } => run_command(commands::Command::Manage { task, op: commands::TaskOp::Retry }),
        JazariCmd::Top { task, .. } => run_command(commands::Command::Manage { task, op: commands::TaskOp::Top }),
        JazariCmd::PauseTask { task, .. } => run_command(commands::Command::Manage { task, op: commands::TaskOp::Pause }),
        JazariCmd::ResumeTask { task } => run_command(commands::Command::Manage { task, op: commands::TaskOp::Resume }),
        // The gate asked for Touch ID or the code already (`session_cli::gate`).
        JazariCmd::Close { product } => run_command(commands::Command::Close(product)),
        JazariCmd::Ask { question } => run_command(commands::Command::Ask(question.join(" "))),
        JazariCmd::Idea { words, product } => run_words("idea", product, &words),
        JazariCmd::Feedback { words, product } => run_words("feedback", product, &words),
        JazariCmd::Mode { args } => run_words("mode", None, &args),
        JazariCmd::AutoAnswer { args } => run_words("autoanswer", None, &args),
        JazariCmd::Ci { args } => run_words("ci", None, &args),
        JazariCmd::Resume => run_command(commands::Command::Resume),
        JazariCmd::Discuss { words } => {
            use commands::Ops;
            run_command(commands::parse(&format!("/discuss {}", words.join(" ")), &commands::Machine::default().context()))
        }
        JazariCmd::Threads => run_command(commands::Command::Threads),
        JazariCmd::Done { settled } => run_command(commands::parse(&format!("/done {}", settled.unwrap_or_default()), &commands::Ctx::default())),
        JazariCmd::Product(ProductCmd::List) => {
            for p in open()?.products()? {
                println!("{:<20} {}", p.name, p.repo);
            }
            Ok(())
        }
        JazariCmd::Task { words, product, role, priority, brief } => {
            if role == "engineer" && priority == 0 && brief.is_empty() {
                return run_words("task", product, &words);
            }
            // With a role, a priority or a brief, the task is queued here; the rule for the product is the same.
            let (cmd, named) = cli_command("task", product, &words)?;
            let commands::Command::Task { product, title } = cmd else { return run_command(cmd) };
            use commands::Ops;
            if !named && let Some(g) = commands::guessed_product(&commands::Command::Task { product: product.clone(), title: title.clone() }, &commands::Machine::default().context()) {
                anyhow::bail!("is '{}' the product? The current product is {}. Name it with --product {} or --product {}", g.guess, g.current, g.guess, g.current);
            }
            let id = queue_task(&open()?, &product, &title, &role, priority, &brief)?;
            println!("Queued task #{id} for {product}.\nNext: `jazari build tasks` shows the queue.");
            if !commands::Machine::default().supervisor_running() {
                println!("{}", commands::SUPERVISOR_STOPPED);
            }
            Ok(())
        }
        JazariCmd::Job { job, product } => {
            use commands::Ops;
            let line = format!("/job {} {}", job.unwrap_or_default(), product.unwrap_or_default());
            run_command(commands::parse(&line, &commands::Machine::default().context()))
        }
        JazariCmd::Tasks { product, limit, format: crate::act::Format::Json } => {
            let store = open()?;
            if let Some(p) = &product {
                ensure_product(&store, p)?;
            }
            let tasks: Vec<serde_json::Value> = store.tasks(product.as_deref(), limit)?.iter().map(task_json).collect();
            println!("{}", serde_json::to_string_pretty(&tasks)?);
            Ok(())
        }
        JazariCmd::Tasks { product, limit, format: crate::act::Format::Table } => {
            let store = open()?;
            if let Some(p) = &product {
                ensure_product(&store, p)?;
            }
            for t in store.tasks(product.as_deref(), limit)? {
                let waiting = asks::Wait::of(t.id, t.question.as_deref(), t.approval.as_deref(), &t.summary).filter(|_| t.status == "blocked").map(|w| format!(" — {}", crate::hook::truncate(&w.line, 90)));
                let note = waiting.unwrap_or_else(|| if t.summary.is_empty() { String::new() } else { format!(" — {}", crate::hook::truncate(&t.summary, 70)) });
                let note = if t.answered_by.is_some() { format!(" — answered by jazari{note}") } else { note };
                println!("#{:<4} {:<8} {:<10} {:<16} {}{note}", t.id, t.status, t.product, crate::hook::truncate(&t.role, 16), t.title);
            }
            let counts: Vec<String> = store.counts()?.iter().map(|(s, n)| format!("{n} {s}")).collect();
            println!("{}", if counts.is_empty() { "No tasks yet.".to_string() } else { counts.join(" · ") });
            Ok(())
        }
        JazariCmd::Plan { plan: p } => {
            println!("{}", plan(p.as_deref())?);
            Ok(())
        }
        JazariCmd::Limits { clear: true, .. } => {
            limits::set_caps(&limits::Caps::default())?;
            println!("Caps removed. jazari keeps the {} plan's reserve for you.", limits::plan().label());
            Ok(())
        }
        JazariCmd::Limits { max_5h: None, max_7d: None, max_tokens_5h: None, max_tokens_7d: None, format, .. } => {
            let store = open()?;
            match format {
                crate::act::Format::Table => print!("{}", limits_report(&store, &schedule::saved(), crate::now())?),
                crate::act::Format::Json => println!("{}", serde_json::to_string_pretty(&limits_json(&store, &schedule::saved(), crate::now())?)?),
            }
            Ok(())
        }
        JazariCmd::Limits { max_5h, max_7d, max_tokens_5h, max_tokens_7d, .. } => {
            let mut caps = limits::caps();
            set_cap(&mut caps.max_5h_pct, max_5h, limits::parse_pct)?;
            set_cap(&mut caps.max_7d_pct, max_7d, limits::parse_pct)?;
            set_cap(&mut caps.max_tokens_5h, max_tokens_5h, limits::parse_tokens)?;
            set_cap(&mut caps.max_tokens_7d, max_tokens_7d, limits::parse_tokens)?;
            limits::set_caps(&caps)?;
            println!("Caps: {}.", caps.describe());
            Ok(())
        }
        JazariCmd::Desk { state, hours, utc, days, override_ } => {
            println!("{}", desk::command(&open()?, desk::Args { state, hours, utc, days, override_ }, crate::now())?);
            Ok(())
        }
        JazariCmd::Supervisor { once, skip_evals } => run_supervisor(once, skip_evals),
        JazariCmd::Evals { chat: true, json, .. } => crate::control::eval::run_cli(json),
        JazariCmd::Evals { all, dry_run, json, .. } => {
            let store = open()?;
            let roster = personas::all();
            if dry_run {
                let plan = evals::plan(&store, &roster, all)?;
                for (item, level) in &plan.changed {
                    println!("changed: {item} ({level:?})");
                }
                for (judge, group, level) in &plan.calls {
                    let how = if *level == evals::Level::Major { "every case, production model, high effort" } else { "bad cases, small model, low effort" };
                    println!("would run: {judge} on the {group} cases ({how})");
                }
                if plan.calls.is_empty() {
                    println!("No calibration calls needed.");
                }
                return Ok(());
            }
            let report = evals::check(&store, &roster, all, limits::plan().profile().build_model, &evals::claude_judge)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&evals::report_json(&report))?);
            } else {
                println!("{}", report.text());
            }
            anyhow::ensure!(!report.blocking(), "the team's checks block the supervisor");
            Ok(())
        }
        JazariCmd::Audit => match audit::check(&dir().join("audit.jsonl")) {
            Ok(w) => {
                if let Some(warning) = &w.warning {
                    println!("⚠️ {warning}.");
                }
                println!("The audit record is whole: {} entries, head {}.", w.count, audit::short(&w.head));
                Ok(())
            }
            Err(e) => anyhow::bail!("the audit record was changed: {e}"),
        },
        JazariCmd::Events { since, follow, format } => {
            let store = open()?;
            let mut last = since;
            if last.is_none() && follow {
                // Following starts at the end, after the newest 30 events.
                last = Some(feed::recent(&store, 30)?.first().map_or(feed::last_id(&store)?, |e| e.id - 1));
            }
            print_events(&store, &mut last, format, follow, &|| {
                std::thread::sleep(std::time::Duration::from_secs(1));
                true
            })
        }
        JazariCmd::Checks { task, merged } => run_command(commands::Command::Checks { task, merged }),
        JazariCmd::Priority { task, priority, .. } => run_command(commands::Command::Priority { task, priority }),
        JazariCmd::Report { task, ai, path, refresh } => {
            println!("{}", report::show(&open()?, &supervisor::Git, &dir(), task, ai, path, refresh, crate::now())?.trim_end());
            Ok(())
        }
        JazariCmd::Messages { id, product, all, format } => {
            let store = open()?;
            let id = match id {
                Some(i) => Some(i.trim_start_matches(['M', 'm']).parse::<i64>().map_err(|_| anyhow::anyhow!("a message id is a number, such as 41 or M41"))?),
                None => None,
            };
            match format {
                crate::act::Format::Table => println!("{}", ledger::show(&store, id, product.as_deref(), if all { None } else { Some(20) })?),
                crate::act::Format::Json => println!("{}", serde_json::to_string_pretty(&ledger::json(&store, id, product.as_deref(), if all { None } else { Some(20) })?)?),
            }
            Ok(())
        }
        JazariCmd::Reports { product, limit } => {
            println!("{}", report::list(&open()?, &dir(), product.as_deref(), limit)?);
            Ok(())
        }
        JazariCmd::New { name, idea, autonomous } => {
            run_command(commands::Command::New { name: name.clone(), idea: idea.join(" ") })?;
            if autonomous {
                println!("{}", set_mode(&open()?, &name, "autonomous")?);
            }
            Ok(())
        }
        JazariCmd::Prefer { product, area, rule } => {
            println!("{}", prefer(&open()?, &product, &area, &rule.join(" "))?);
            Ok(())
        }
        JazariCmd::Forget { id } => {
            println!("{}", forget(&open()?, id)?);
            Ok(())
        }
        JazariCmd::Prefs { product } => {
            println!("{}", profile::summary(&open()?, product.as_deref())?);
            Ok(())
        }
        JazariCmd::Accept { id } => {
            println!("{}", proposal(&open()?, id, true)?);
            Ok(())
        }
        JazariCmd::Ignore { id } => {
            println!("{}", proposal(&open()?, id, false)?);
            Ok(())
        }
        JazariCmd::Answer { task, answer, .. } => {
            answer_task(&open()?, task, &answer.join(" "), true)?;
            println!("Task #{task} is back in the queue with your answer.\nNext: `jazari build tasks` shows the queue.");
            Ok(())
        }
        JazariCmd::Approve { task } => {
            println!("{}", decide(&open()?, task, true)?);
            Ok(())
        }
        JazariCmd::Deny { task, .. } => {
            println!("{}", decide(&open()?, task, false)?);
            Ok(())
        }
        JazariCmd::Quality => {
            println!("{}", quality_text(&open()?)?);
            Ok(())
        }
        JazariCmd::Retro { now } => {
            let store = open()?;
            let plan = limits::plan();
            if !now {
                println!("{}", retro::status(&store, plan, crate::now())?);
                return Ok(());
            }
            anyhow::ensure!(store.get("retro:open")?.is_none_or(|v| v.is_empty()), "{}", retro::status(&store, plan, crate::now())?);
            let dir = dir();
            let strong = |system: &str, prompt: &str, schema: &str| {
                llm::claude(&llm::Ask { kind: "retro", system, prompt, schema, model: plan.profile().lead_model, effort: "medium", timeout: std::time::Duration::from_secs(300) })
            };
            let roster = retro::current(&dir, "personas.md", personas::ROSTER);
            let rubrics = retro::current(&dir, "rubrics.md", personas::RUBRICS);
            match retro::propose(&store, &strong, &roster, &rubrics, crate::now())? {
                Some(p) => {
                    let file = dir.join("retros").join(format!("{}.md", p.id));
                    std::fs::create_dir_all(dir.join("retros"))?;
                    std::fs::write(&file, retro::markdown(&p))?;
                    println!("{}\n\nThe full proposal: {}", retro::card(&p).text(), file.display());
                }
                None => println!("No change proposed: nothing failed in the last 30 days, or no proposed edit passed the checks."),
            }
            Ok(())
        }
        JazariCmd::Personas { export } => {
            if export {
                std::fs::create_dir_all(dir())?;
                for (name, text) in [("personas.md", personas::ROSTER), ("rubrics.md", personas::RUBRICS)] {
                    let path = dir().join(name);
                    anyhow::ensure!(!path.exists(), "{} already exists; edit it, or delete it to go back to the built-in one", path.display());
                    std::fs::write(&path, text)?;
                    println!("Wrote {}", path.display());
                }
                println!("jazari now uses these copies. `jazari build evals` checks your changes, with effort matched to their size.");
                return Ok(());
            }
            println!("{}", personas_text());
            Ok(())
        }
    }
}

/// Runs a shared command as `jazari build <command>` and prints its reply. A refused or failed
/// command prints its reply on stderr and exits with status 1.
fn run_command(cmd: commands::Command) -> anyhow::Result<()> {
    run_named(cmd, false)
}

/// A command line's words as the shared command `name` reads them: `--product` first when it is
/// given, else the words alone, so a first word that names a product is the product. Returns
/// the command and whether `--product` named the product.
fn cli_command(name: &str, product: Option<String>, words: &[String]) -> anyhow::Result<(commands::Command, bool)> {
    use commands::Ops;
    let ctx = commands::Machine::default().context();
    let words = words.join(" ");
    match product {
        Some(p) if p == "all" && name == "feedback" => Ok((commands::parse(&format!("/{name} all {words}"), &ctx), true)),
        Some(p) if ctx.products.contains(&p) => Ok((commands::parse(&format!("/{name} {p} {words}"), &ctx), true)),
        Some(p) => anyhow::bail!("{}", commands::no_product(&p, &ctx.products)),
        None => Ok((commands::parse(&format!("/{name} {words}"), &ctx), false)),
    }
}

/// Runs `jazari build <name> [--product <p>] <words>` as the shared command.
fn run_words(name: &str, product: Option<String>, words: &[String]) -> anyhow::Result<()> {
    let (cmd, named) = cli_command(name, product, words)?;
    run_named(cmd, named)
}

/// [`run_command`]; `named` says that `--product` named the product.
fn run_named(cmd: commands::Command, named: bool) -> anyhow::Result<()> {
    match commands::execute_cli(cmd, &commands::Machine::default(), named) {
        Ok(text) => println!("{text}"),
        Err(text) => {
            eprintln!("{text}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Runs `jazari build claude ...` or `jazari build telegram bots|add|token|pair|use|remove` at the
/// terminal. A change that can move jazari's work to another account or bot asks for Touch ID or
/// the Mac password first where this computer can ask. Where it can't, the command runs as typed,
/// and the command check asks the founder before a Claude Code session runs it.
fn run_account_cli(cmd: accounts::AccountCmd) -> anyhow::Result<()> {
    if cmd.needs_presence() && crate::presence::strict_available() {
        anyhow::ensure!(crate::presence::strict_confirm(&cmd.reason()), "not changed: Touch ID or the password was not confirmed");
    }
    let text = run_account(&cmd)?;
    if !text.is_empty() {
        println!("{text}");
    }
    Ok(())
}

/// Reads a secret that the founder pastes: with the typing hidden at a terminal, or as one line
/// from a pipe. It is never printed.
pub(crate) fn read_secret(prompt: &str) -> anyhow::Result<String> {
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        return Ok(line.trim().to_string());
    }
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    ratatui::crossterm::terminal::enable_raw_mode()?;
    let mut typed = String::new();
    let result = loop {
        match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Esc => break Err(anyhow::anyhow!("cancelled")),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break Err(anyhow::anyhow!("cancelled")),
                KeyCode::Backspace => {
                    typed.pop();
                }
                KeyCode::Char(c) => typed.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    let _ = ratatui::crossterm::terminal::disable_raw_mode();
    eprintln!();
    result?;
    let typed = typed.trim().to_string();
    anyhow::ensure!(!typed.is_empty(), "no token was pasted");
    Ok(typed)
}

/// Where `telegram pair` shows each step, and whether it should stop waiting for the code.
pub(crate) type PairingHooks<'a> = (&'a mut dyn FnMut(bridge::Pairing), &'a dyn Fn() -> bool);

/// What the dashboard gives a command in place of the terminal: the pasted secret, and where
/// pairing shows its code and its notes. The default reads the secret at the terminal and prints
/// the code, as `jazari build ...` does.
#[derive(Default)]
pub(crate) struct Given<'a> {
    /// The pasted token of `claude add`, `telegram add` or `telegram token`.
    pub secret: Option<String>,
    /// Where `telegram pair` shows its steps, in place of printing them.
    pub pairing: Option<PairingHooks<'a>>,
}

/// The secret a command saves: the one the dashboard gives, or one pasted at the terminal.
fn take_secret(given: Option<String>, prompt: &str) -> anyhow::Result<String> {
    match given {
        Some(secret) => {
            let secret = secret.trim().to_string();
            anyhow::ensure!(!secret.is_empty(), "no token was pasted");
            Ok(secret)
        }
        None => read_secret(prompt),
    }
}

/// Pairs a private chat with the saved bot `name`, for the dashboard: `code` gets the bot's
/// @username and the code to send, `note` gets each wrong code, and `stop` ends the wait at the
/// next poll. Returns what to show once the chat is paired.
pub(crate) fn pair_bot(name: &str, code: &mut dyn FnMut(&str, &str), note: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool) -> anyhow::Result<String> {
    let mut show = |step: bridge::Pairing| match step {
        bridge::Pairing::Code { bot, code: c } => code(&bot, &c),
        bridge::Pairing::Note(line) => note(&line),
    };
    run_account_given(&accounts::AccountCmd::PairBot(Some(name.to_string())), Given { secret: None, pairing: Some((&mut show, stop)) })
}

/// A saved Claude token's secret, by its id: the secret store, or the environment.
fn claude_secret(id: &str) -> Option<String> {
    secrets::get(&secrets::claude_token_service(id))
}

/// Runs one change to the saved Claude tokens or Telegram bots, and returns what to print.
/// Settings keep only names and choices; each secret goes to the secret store.
pub(crate) fn run_account(cmd: &accounts::AccountCmd) -> anyhow::Result<String> {
    run_account_given(cmd, Given::default())
}

/// [`run_account`], with the secret or the pairing steps that the dashboard gives in place of the
/// terminal.
pub(crate) fn run_account_given(cmd: &accounts::AccountCmd, mut given: Given) -> anyhow::Result<String> {
    use accounts::AccountCmd as A;
    let mut j = accounts::settings();
    let token_stored = |id: &str| secrets::get(&secrets::claude_token_service(id)).is_some();
    let bot_stored = |id: &str| secrets::get(&secrets::telegram_token_service(id)).is_some();
    let paired = |id: &str| chat_of(id).is_ok();
    match cmd {
        A::Tokens => Ok(accounts::tokens_text(&accounts::claude_tokens(&j), accounts::auto_switch(&j), &token_stored)),
        A::AddToken { name, plan, mine } => {
            if let Some(p) = plan {
                anyhow::ensure!(limits::Plan::parse(p).is_some(), "the plan is pro, max5 or max20");
            }
            let mut tokens = accounts::claude_tokens(&j);
            // A saved entry with no token stored, such as `default` on a new setup, takes it.
            let existing = tokens.iter().position(|t| t.name.eq_ignore_ascii_case(name) || t.id == *name);
            let id = match existing {
                Some(i) => {
                    anyhow::ensure!(!token_stored(&tokens[i].id), "{name} is saved already; `jazari build claude remove {name}` first to replace its token");
                    tokens[i].id.clone()
                }
                None => accounts::new_id(name, &tokens.iter().map(|t| t.id.as_str()).collect::<Vec<_>>()),
            };
            let secret = take_secret(given.secret.take(), &format!("Paste the token from `claude setup-token` for {name} (it is not shown), then press Enter: "))?;
            anyhow::ensure!(!secret.chars().any(char::is_whitespace), "a Claude token is one word with no spaces");
            secrets::set(&secrets::claude_token_service(&id), &secret)?;
            match existing {
                Some(i) => {
                    tokens[i].plan = plan.clone().or(tokens[i].plan.take());
                    tokens[i].mine |= *mine;
                }
                None => tokens.push(accounts::ClaudeToken { id, name: name.clone(), added: crate::now(), use_it: true, plan: plan.clone(), mine: *mine, extra: Default::default() }),
            }
            let place = tokens.iter().position(|t| t.name == *name).map_or(tokens.len(), |i| i + 1);
            accounts::set_claude_tokens(&mut j, &tokens);
            accounts::save(j)?;
            Ok(format!("Saved the Claude token {name}. It is number {place} in the order; `jazari build claude use {name}` makes it first."))
        }
        A::UseToken(name) => {
            let mut tokens = accounts::claude_tokens(&j);
            let t = accounts::find_token(&tokens, name)?.clone();
            anyhow::ensure!(token_stored(&t.id), "no token is stored for {}; run `jazari build claude add {}` first", t.name, t.name);
            accounts::use_token(&mut tokens, name)?;
            accounts::set_claude_tokens(&mut j, &tokens);
            accounts::save(j)?;
            Ok(format!("The next task runs on the Claude token {}. A running task finishes on its own token.", t.name))
        }
        A::Order(names) => {
            let mut tokens = accounts::claude_tokens(&j);
            accounts::reorder(&mut tokens, names)?;
            accounts::set_claude_tokens(&mut j, &tokens);
            let auto = accounts::auto_switch(&j);
            accounts::save(j)?;
            Ok(accounts::tokens_text(&tokens, auto, &token_stored))
        }
        A::Skip { name, on } => {
            let mut tokens = accounts::claude_tokens(&j);
            accounts::skip(&mut tokens, name, *on)?;
            accounts::set_claude_tokens(&mut j, &tokens);
            accounts::save(j)?;
            Ok(if *on { format!("jazari doesn't use the Claude token {name} now; it stays saved.") } else { format!("jazari uses the Claude token {name} again, in its place in the order.") })
        }
        A::RemoveToken(name) => {
            let mut tokens = accounts::claude_tokens(&j);
            let t = accounts::remove_token(&mut tokens, name)?;
            secrets::delete(&secrets::claude_token_service(&t.id))?;
            accounts::set_claude_tokens(&mut j, &tokens);
            accounts::save(j)?;
            let left = if tokens.iter().any(|t| t.use_it && token_stored(&t.id)) { "" } else { " No saved token can run work now: `jazari build claude add <name>` saves one." };
            Ok(format!("Removed the Claude token {} and its secret.{left}", t.name))
        }
        A::AutoSwitch(on) => {
            j["claude_auto_switch"] = serde_json::Value::Bool(*on);
            accounts::save(j)?;
            Ok(if *on {
                "Automatic switching is on: when the first token is full, the next task runs on the next token in the order, and the work goes back once the first token's window resets.".into()
            } else {
                "Automatic switching is off: when the first token is full, jazari waits for it.".into()
            })
        }
        A::Bots => Ok(accounts::bots_text(&accounts::telegram_bots(&j), &accounts::active_bot(&j), &bot_stored, &paired)),
        A::AddBot(name) => {
            let mut bots = accounts::telegram_bots(&j);
            let existing = bots.iter().position(|b| b.name.eq_ignore_ascii_case(name) || b.id == *name);
            let id = match existing {
                Some(i) => {
                    anyhow::ensure!(!bot_stored(&bots[i].id), "{name} is saved already; `jazari build telegram remove {name}` first to replace it");
                    bots[i].id.clone()
                }
                None => accounts::new_id(name, &bots.iter().map(|b| b.id.as_str()).collect::<Vec<_>>()),
            };
            let secret = take_secret(given.secret.take(), &format!("Paste the token that @BotFather gave for {name} (it is not shown), then press Enter: "))?;
            let (bot_id, username) = Bot::of(&id, Curl::new(secret.clone())).me()?;
            if let Some(other) = bots.iter().find(|b| b.bot_id == Some(bot_id) && b.id != id) {
                anyhow::bail!("@{username} is saved already, as {}", other.name);
            }
            secrets::set(&secrets::telegram_token_service(&id), &secret)?;
            let entry = accounts::TelegramBot { id: id.clone(), name: name.clone(), bot_id: Some(bot_id), username: Some(username.clone()), added: crate::now(), extra: Default::default() };
            match existing {
                Some(i) => bots[i] = accounts::TelegramBot { name: bots[i].name.clone(), ..entry },
                None => bots.push(entry),
            }
            accounts::set_telegram_bots(&mut j, &bots);
            accounts::save(j)?;
            Ok(format!("Saved @{username} as {name}. Next: `jazari build telegram pair {name}`, then `jazari build telegram use {name}`."))
        }
        A::BotToken(name) => {
            let mut bots = accounts::telegram_bots(&j);
            let saved = accounts::find_bot(&bots, name)?;
            let (id, shown) = (saved.id.clone(), saved.name.clone());
            let secret = take_secret(given.secret.take(), &format!("Paste the new token that @BotFather gave for {shown} (it is not shown), then press Enter: "))?;
            let new = accounts::replace_bot_token(&mut bots, name, &secret, |s| Bot::of(&id, Curl::new(s.to_string())).me(), |id, s| secrets::set(&secrets::telegram_token_service(id), s))?;
            if !new.keeps_pairing {
                secrets::delete(&secrets::telegram_chat_service(&new.id))?;
            }
            accounts::set_telegram_bots(&mut j, &bots);
            accounts::save(j)?;
            let mut out = vec![format!("Saved the new token for {} (@{}).", new.name, new.username)];
            out.push(if new.keeps_pairing {
                "The paired chat stays paired.".to_string()
            } else {
                format!("jazari couldn't check that it is the same bot, so it removed the pairing: run `{}`.", accounts::AccountCmd::PairBot(Some(new.name.clone())).cli())
            });
            let env = secrets::env_name(&secrets::telegram_token_service(&new.id));
            if std::env::var(&env).is_ok_and(|v| !v.trim().is_empty() && v.trim() != secret) {
                out.push(format!("{env} is set, so jazari still uses the token in it: change it or unset it in the environment that runs jazari."));
            }
            out.push("A supervisor or a bridge that is running still has the old token: stop it and start it again.".into());
            Ok(out.join(" "))
        }
        A::PairBot(name) => {
            let bots = accounts::telegram_bots(&j);
            let id = match name {
                Some(n) => accounts::find_bot(&bots, n)?.id.clone(),
                None => accounts::active_bot(&j),
            };
            let bot = bot_of(&id)?;
            let done = match given.pairing.take() {
                Some((show, stop)) => {
                    bridge::pair_with(&bot, &dir(), show, stop)?;
                    "Paired with your chat. Telegram works while the supervisor runs (S in the Build view).".to_string()
                }
                None => {
                    bridge::pair(&bot, &dir())?;
                    String::new()
                }
            };
            // The bot's id and name, for `telegram bots` and to find a bot saved twice.
            if let (Ok((bot_id, username)), Some(i)) = (bot.me(), bots.iter().position(|b| b.id == id))
                && bots[i].bot_id != Some(bot_id)
            {
                let mut bots = bots;
                (bots[i].bot_id, bots[i].username) = (Some(bot_id), Some(username));
                accounts::set_telegram_bots(&mut j, &bots);
                accounts::save(j)?;
            }
            Ok(done)
        }
        A::UseBot(name) => {
            let bots = accounts::telegram_bots(&j);
            let new = accounts::find_bot(&bots, name)?.clone();
            let from = accounts::active_bot(&j);
            if new.id == from {
                return Ok(format!("jazari already talks through {}.", new.name));
            }
            let new_bot = bot_of(&new.id)?;
            chat_of(&new.id).map_err(|_| anyhow::anyhow!("{} is not paired; run `jazari build telegram pair {}` first", new.name, new.name))?;
            let username = match &new.username {
                Some(u) => u.clone(),
                None => new_bot.username()?,
            };
            j["telegram_bot"] = serde_json::Value::from(new.id.clone());
            accounts::save(j)?;
            let old = match (bot_of(&from), chat_of(&from)) {
                (Ok(b), Ok(c)) => Some((b, c)),
                _ => None,
            };
            let moved = bridge::move_cards(old.as_ref().map(|(b, c)| (b, *c)), &from, &open()?, &username, crate::now())?;
            let cards = match moved {
                0 => String::new(),
                1 => " One open card moves there; the supervisor sends it.".into(),
                n => format!(" {n} open cards move there; the supervisor sends them."),
            };
            Ok(format!("jazari now talks through @{username}.{cards} A running bridge switches at its next round."))
        }
        A::RemoveBot(name) => {
            let mut bots = accounts::telegram_bots(&j);
            let b = accounts::remove_bot(&mut bots, &accounts::active_bot(&j), name)?;
            secrets::delete(&secrets::telegram_token_service(&b.id))?;
            secrets::delete(&secrets::telegram_chat_service(&b.id))?;
            accounts::set_telegram_bots(&mut j, &bots);
            accounts::save(j)?;
            Ok(format!("Removed the Telegram bot {}, its token and its pairing.", b.name))
        }
    }
}

/// The roles workers can take, one per line.
fn personas_text() -> String {
    personas::all().iter().map(|p| format!("{:<26} {:<6} {:<9} {}", p.key, format!("{:?}", p.tier).to_lowercase(), p.rubric, p.title)).collect::<Vec<_>>().join("\n")
}

/// How each role's work fares at each gate.
fn quality_text(store: &store::Store) -> anyhow::Result<String> {
    let rows = store.quality()?;
    let mut out = Vec::new();
    if rows.is_empty() {
        out.push("No judgments yet.".to_string());
    }
    out.push(format!("{:<26} {:<9} {:>6} {:>7} {:>6}", "ROLE", "GATE", "TIMES", "PASSED", "SCORE"));
    for (role, stage, n, passed, score) in rows {
        let pct = if n > 0 { passed * 100 / n } else { 0 };
        let score = score.map(|s| format!("{s:.1}")).unwrap_or_else(|| "-".into());
        let moved = if stage == "eval" { model_choice::moved_up(store, &role) } else { 0 };
        let up = match moved {
            0 => String::new(),
            1 => "  ↑ model moved up in 1 bucket".to_string(),
            n => format!("  ↑ model moved up in {n} buckets"),
        };
        out.push(format!("{role:<26} {stage:<9} {n:>6} {pct:>6}% {score:>6}{up}"));
    }
    Ok(out.join("\n"))
}

/// Shows the Claude plan and the caps, or sets the plan.
fn plan(set: Option<&str>) -> anyhow::Result<String> {
    if let Some(p) = set {
        let plan = limits::Plan::parse(p).ok_or_else(|| anyhow::anyhow!("expected pro, max5 or max20"))?;
        limits::set_plan(plan)?;
        return Ok(format!("Plan set to {}.", plan.label()));
    }
    let p = limits::plan();
    let prof = p.profile();
    let mut out = format!("Plan: {} — keeps {:.0}% of the 5-hour and {:.0}% of the 7-day window for you, up to {} turns per task.", p.label(), prof.reserve_5h, prof.reserve_7d, prof.max_turns);
    let caps = limits::caps();
    if !caps.is_empty() {
        out.push_str(&format!("\nCaps: {} (`jazari build limits`). A percent cap replaces the reserve for its window.", caps.describe()));
    }
    Ok(out)
}

fn set_auto_answers(store: &store::Store, product: &str, on: bool) -> anyhow::Result<String> {
    ensure_product(store, product)?;
    store.set_auto_answers(product, on)?;
    Ok(if on { format!("jazari answers routine questions for {product} with the worker's recommended option.") } else { format!("Every question for {product} now comes to you.") })
}

fn set_ci(store: &store::Store, product: &str, on: bool) -> anyhow::Result<String> {
    ensure_product(store, product)?;
    store.set_ci(product, on)?;
    Ok(if on {
        format!(
            "CI on GitHub is on for {product}. After a task branch passes the local checks, jazari pushes that branch to `origin` and waits for the workflows before evaluation and merge. It needs a GitHub `origin`, `gh` logged in, and a workflow that runs on pushes to `jazari/**` branches."
        )
    } else {
        format!("CI on GitHub is off for {product}. jazari pushes nothing, and the local checks are the gate.")
    })
}

/// Queues one task for a role.
fn queue_task(store: &store::Store, product: &str, title: &str, role: &str, priority: i64, brief: &str) -> anyhow::Result<i64> {
    anyhow::ensure!(!title.trim().is_empty(), "say what the task is");
    ensure_product(store, product)?;
    let role = personas::specialise(role, &format!("{title}\n{brief}"), None);
    store.add_task(&store::NewTask { product, role: &role, title: title.trim(), brief, priority, ..Default::default() }, crate::now())
}

/// `~/code/shop` → the folder in the home folder.
pub(crate) fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)).unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    }
}

/// Adds a git repo as a product and makes it the current product.
fn add_product(store: &store::Store, name: &str, repo: &std::path::Path) -> anyhow::Result<String> {
    let repo = std::fs::canonicalize(repo).map_err(|e| anyhow::anyhow!("{}: {e}", repo.display()))?;
    anyhow::ensure!(repo.join(".git").exists(), "{} isn't a git repo", repo.display());
    store.add_product(name, &repo.to_string_lossy(), crate::now())?;
    store.put(commands::CURRENT, name)?;
    Ok(format!("Added {name} ({}). Its container is created at its first task.", repo.display()))
}

/// What the Chief of Staff is asked to do with a new idea.
const INTAKE: &str = "This is a new idea from the founder. Turn it into a plan the team can build:
1. Write or update team/VISION.md, team/ROADMAP.md (first milestone small, shippable and testable),
   team/DECISIONS/ (an ADR for the architecture), team/THREAT-MODEL.md and team/SECURITY.md.
   For an existing product, read them first and change only what the idea changes.
2. Commit them.
3. Return the first milestone's tasks as follow-ups, in build order. Each task is small, concrete and
   testable, has the right role, and has a brief with acceptance criteria.
If the idea is unclear, make the simplest useful reading, write the assumption in VISION.md, and go on.
Add a short \"Risks and assumptions\" section to VISION.md: who it is really for, what could make it fail, and
the cheapest way to test it. If the idea has a serious problem (security, law, users' safety, or it can't work as
described), don't plan it as asked: return blocked with a needs_founder question that offers a better alternative,
with the evidence.

The founder's idea:
";

pub(crate) fn queue_idea(store: &store::Store, product: &str, idea: &str) -> anyhow::Result<i64> {
    anyhow::ensure!(!idea.trim().is_empty(), "describe the idea");
    ensure_product(store, product)?;
    store.add_signal(product, "idea", idea, crate::now())?;
    let brief = format!("{INTAKE}{}", idea.trim());
    let title = format!("Plan: {}", crate::hook::truncate(idea.lines().next().unwrap_or(idea), 80));
    store.add_task(&store::NewTask { product, role: "chief-of-staff", title: &title, brief: &brief, priority: 100, ..Default::default() }, crate::now())
}

/// The founder's answer to a task's question. An answer the founder typed is also a signal for the
/// profile. A button tap (`typed` false) never is, and neither is a typed pick of an offered
/// option ("option 2", or its label): a worker wrote those words, and nothing a worker writes may
/// become a preference.
pub(crate) fn answer_task(store: &store::Store, task: i64, answer: &str, typed: bool) -> anyhow::Result<()> {
    let t = store.reply(task, answer, crate::now())?;
    store.add_reply(task, "answer", &telegram::redact(answer.trim()), typed, crate::now())?;
    if typed && !picks_an_offered_option(t.question.as_deref().unwrap_or(""), answer) {
        store.add_signal(&t.product, "answer", answer, crate::now())?;
    }
    Ok(())
}

/// Whether an answer only picks one of the options listed in a stored question.
fn picks_an_offered_option(question: &str, answer: &str) -> bool {
    let answer = answer.trim().to_lowercase();
    question.lines().any(|l| {
        let Some((n, rest)) = l.split_once(". ") else { return false };
        if !n.chars().all(|c| c.is_ascii_digit()) || n.is_empty() {
            return false;
        }
        let label = rest.split(": ").next().unwrap_or(rest).trim().to_lowercase();
        answer == label || answer == n || answer == format!("option {n}")
    })
}

pub(crate) fn feedback(store: &store::Store, product: &str, text: &str) -> anyhow::Result<String> {
    anyhow::ensure!(!text.trim().is_empty(), "say what you'd like");
    if product != "all" {
        ensure_product(store, product)?;
    }
    store.add_signal(if product == "all" { "*" } else { product }, "feedback", text, crate::now())?;
    Ok("Noted. jazari learns it as a preference once you have said it a few times. To make it a rule now, use /prefer.".into())
}

pub(crate) fn prefer(store: &store::Store, product: &str, area: &str, rule: &str) -> anyhow::Result<String> {
    let scope = if product == "all" { "*" } else { product };
    if scope != "*" {
        ensure_product(store, scope)?;
    }
    let id = profile::prefer(store, scope, area, rule, crate::now())?;
    write_profile(store);
    Ok(format!("📌 Preference #{id} set: {}. The team follows it, and the evaluator checks it.", rule.trim()))
}

pub(crate) fn forget(store: &store::Store, id: i64) -> anyhow::Result<String> {
    let said = profile::forget(store, id, crate::now())?;
    write_profile(store);
    Ok(said)
}

pub(crate) fn set_mode(store: &store::Store, product: &str, mode: &str) -> anyhow::Result<String> {
    ensure_product(store, product)?;
    store.set_mode(product, mode)?;
    Ok(if mode == "autonomous" {
        format!("{product} is now autonomous: after your tasks, jazari keeps improving it (bugs, security, UX, performance, docs, next improvements).")
    } else {
        format!("{product} is now in normal mode: jazari stops when your tasks are done.")
    })
}

/// Accepts or ignores a proposal; an accepted one becomes a task.
pub(crate) fn proposal(store: &store::Store, id: i64, accept: bool) -> anyhow::Result<String> {
    let key = format!("proposal:{id}");
    let v: serde_json::Value = store.get(&key)?.and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| anyhow::anyhow!("no open proposal #{id}"))?;
    if v["kind"] == "retro" {
        return retro::decide(store, id, accept);
    }
    store.put(&key, "{}")?;
    let (Some(product), Some(criterion)) = (v["product"].as_str(), v["criterion"].as_str()) else { anyhow::bail!("no open proposal #{id}") };
    if !accept {
        return Ok(format!("Ignored proposal #{id}."));
    }
    let brief = format!(
        "Reviews of this product keep failing the criterion \"{criterion}\". Add an automatic check to team/checks.sh that catches this problem before review (for example a linter rule, a test or a coverage limit). Make the checks pass on the main branch.\n\nAcceptance: the new check fails on an example of the problem and passes on correct code."
    );
    let task = store.add_task(&store::NewTask { product, role: "platform-engineer", title: &format!("Add an automatic check: {criterion}"), brief: &brief, priority: 5, ..Default::default() }, crate::now())?;
    Ok(format!("Queued task #{task}: add an automatic check for \"{criterion}\"."))
}

/// Writes the profile to `~/.jazari/build/FOUNDER.md`.
fn write_profile(store: &store::Store) {
    if let Ok(text) = profile::render(store) {
        let _ = std::fs::create_dir_all(dir());
        let _ = std::fs::write(dir().join("FOUNDER.md"), text);
    }
}

/// The name of the Claude plan that jazari's workers plan their usage for (`jazari.plan`).
pub fn plan_label() -> &'static str {
    limits::plan().label()
}

/// Where new products' repos go: `jazari.products_dir`, or `products` in jazari's data folder
/// (so `JAZARI_HOME` moves it too).
fn products_dir() -> PathBuf {
    crate::settings::get("jazari").and_then(|j| j["products_dir"].as_str().map(PathBuf::from)).unwrap_or_else(|| dir().join("products"))
}

/// The skills workers get: `jazari.skills` in settings.json (`["all"]` for the whole library),
/// or Easy English. They load a skill only when they need it, so each one costs a line of its
/// description per run.
fn worker_skills() -> Vec<String> {
    crate::settings::get("jazari")
        .and_then(|j| j["skills"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(String::from)).collect::<Vec<_>>()))
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| vec!["easy-english".into()])
}

/// Writes the chosen skills from jazari's library into `<work>/.skills`, replacing what was there,
/// so a worker that changed them doesn't pass the change on. The container mounts the work folder,
/// so `.skills` may be anything a worker left: a link out of the folder, a file. Nothing there is
/// followed. The skills are built in a fresh folder and moved into place.
fn write_skills(work: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(work)?;
    let work = std::fs::canonicalize(work)?;
    let fresh = work.join(format!(".skills-new-{}", std::process::id()));
    clear(&fresh)?;
    std::fs::create_dir(&fresh)?;
    let keys = worker_skills();
    let all = keys.iter().any(|k| k == "all");
    for skill in crate::skills::library().into_iter().filter(|s| all || keys.contains(&s.key)) {
        for f in &skill.files {
            anyhow::ensure!(!f.path.split('/').any(|part| part == ".." || part.is_empty()), "a skill file has an unsafe path: {}", f.path);
            let path = fresh.join(&skill.key).join(&f.path);
            let parent = path.parent().expect("a skill file has a folder");
            std::fs::create_dir_all(parent)?;
            anyhow::ensure!(std::fs::canonicalize(parent)?.starts_with(&fresh), "a skill folder leads outside the work folder: {}", parent.display());
            std::fs::write(path, &f.bytes)?;
        }
    }
    let dest = work.join(".skills");
    clear(&dest)?;
    std::fs::rename(&fresh, &dest)?;
    Ok(())
}

/// Removes whatever is at `path` without following it: a link or a file is unlinked, a real
/// folder is removed with its contents.
fn clear(path: &std::path::Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path)?,
        Ok(_) => std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))?,
        Err(_) => {}
    }
    Ok(())
}

/// A product's work folder: the task clones its container sees, in jazari's data folder.
pub fn work_dir(product: &str) -> PathBuf {
    let dir = dir().join("work").join(product);
    std::path::absolute(&dir).unwrap_or(dir)
}

/// Makes a git repo for a new product, registers it and queues the idea.
pub(crate) fn create_product(store: &store::Store, name: &str, idea: &str) -> anyhow::Result<(PathBuf, i64)> {
    anyhow::ensure!(store::valid_name(name), "a product name uses lowercase letters, digits and dashes: {name:?}");
    anyhow::ensure!(store.product(name)?.is_none(), "there is already a product called {name}");
    anyhow::ensure!(!idea.trim().is_empty(), "describe the idea");
    let repo = products_dir().join(name);
    anyhow::ensure!(!repo.exists(), "{} already exists", repo.display());
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("README.md"), format!("# {name}\n\n{}\n", idea.trim()))?;
    std::fs::write(repo.join(".gitignore"), ".jazari/\n.env\n.env.*\n")?;
    let git = |args: &[&str]| -> anyhow::Result<()> {
        // The dashboard draws on this terminal, so git's output goes into the error, not to it.
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=jazari", "-c", "user.email=jazari@localhost", "-c", "commit.gpgsign=false"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()?;
        anyhow::ensure!(out.status.success(), "git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
        Ok(())
    };
    git(&["init", "-q", "-b", "main"])?;
    git(&["add", "README.md", ".gitignore"])?;
    git(&["commit", "-q", "-m", "chore: start the product"])?;
    let repo = std::fs::canonicalize(&repo)?;
    store.add_product(name, &repo.to_string_lossy(), crate::now())?;
    store.put(commands::CURRENT, name)?;
    Ok((repo.clone(), queue_idea(store, name, idea)?))
}

/// Approves or denies a task's request; the task goes back in the queue with the decision.
pub(crate) fn decide(store: &store::Store, task: i64, approve: bool) -> anyhow::Result<String> {
    let t = store.task(task)?.ok_or_else(|| anyhow::anyhow!("no task #{task}"))?;
    let what = t.approval.clone().ok_or_else(|| anyhow::anyhow!("task #{task} isn't waiting for an approval"))?;
    let reply = if approve {
        "Approved. Production, payment and outreach credentials are not in your container: prepare everything, write the exact steps in team/RUNBOOKS/, and report what the founder must run."
    } else {
        "Denied. Don't do it. Finish the task without it, or explain the alternative."
    };
    store.reply(task, reply, crate::now())?;
    let verdict = if approve { "Approved" } else { "Denied" };
    store.add_reply(task, if approve { "approve" } else { "deny" }, &telegram::redact(&what), true, crate::now())?;
    Ok(format!("{verdict}: #{task} {what}"))
}

/// The tasks running, waiting for the founder, and queued next, for Telegram.
/// Where a task's branch stands compared with the base branch, when it needs attention: "behind
/// main by 2 commits; conflicts with main: src/a.rs". None for a task with no branch, or when git
/// can't tell.
fn branch_flags(store: &store::Store, t: &store::Task) -> Option<String> {
    t.branch.as_ref()?;
    let p = store.product(&t.product).ok()??;
    let repo = std::path::Path::new(&p.repo);
    let base = git::default_branch(repo).ok()?;
    let s = branch::standing(repo, &base, &format!("refs/heads/{}", worker::branch(t))).ok()?;
    let flags = s.flags();
    (!flags.is_empty()).then(|| flags.join("; "))
}

pub(crate) fn task_summary(store: &store::Store, product: Option<&str>) -> anyhow::Result<String> {
    if let Some(p) = product {
        ensure_product(store, p)?;
    }
    let tasks = store.tasks(product, 200)?;
    let mut out = Vec::new();
    let line = |t: &store::Task| {
        let model = match (t.status.as_str(), t.model_why.as_deref()) {
            ("queued" | "running", Some(why)) => format!(" · {why}"),
            _ => String::new(),
        };
        format!("#{} {} · {} · {}{model}", t.id, t.product, t.role, crate::hook::truncate(&t.title, 70))
    };
    let running: Vec<_> = tasks.iter().filter(|t| t.status == "running").map(line).collect();
    // A waiting or queued task whose branch is behind the base branch, or conflicts with it, says
    // so on its own line: "behind main by 2 commits".
    let flags = |t: &store::Task| branch_flags(store, t).map(|f| format!("\n   ⚠ {f}")).unwrap_or_default();
    // A blocked task says what it waits for in the line that the dashboard shows too. A task that
    // waits for other work is listed apart: it needs nothing from the founder.
    let wait_line = |t: &store::Task| match asks::Wait::of(t.id, t.question.as_deref(), t.approval.as_deref(), &t.summary) {
        Some(w) => (w.needs_founder(), crate::hook::truncate(&w.line, 160)),
        None => (true, crate::hook::truncate(t.summary.lines().next().unwrap_or("blocked"), 120)),
    };
    let blocked: Vec<_> = tasks.iter().filter(|t| t.status == "blocked").map(|t| (wait_line(t), t)).collect();
    let waiting: Vec<_> = blocked.iter().filter(|((you, _), _)| *you).map(|((_, said), t)| format!("{}\n   ↳ {said}{}", line(t), flags(t))).collect();
    let on_work: Vec<_> = blocked.iter().filter(|((you, _), _)| !*you).map(|((_, said), t)| format!("{}\n   ↳ {said}{}", line(t), flags(t))).collect();
    let queued: Vec<_> = tasks
        .iter()
        .filter(|t| t.status == "queued")
        .take(8)
        .map(|t| format!("{}{}{}", line(t), t.after_task.map(|a| format!(" (after #{a})")).unwrap_or_default(), flags(t)))
        .collect();
    for (head, list) in [("Running", running), ("Waiting for you", waiting), ("Waiting for other work", on_work), ("Next up", queued)] {
        if !list.is_empty() {
            out.push(format!("{head}:\n{}", list.join("\n")));
        }
    }
    let counts: Vec<String> = store.counts()?.iter().map(|(s, n)| format!("{n} {s}")).collect();
    out.push(if counts.is_empty() { "No tasks yet. Send /new <name> <idea> to start.".into() } else { counts.join(" · ") });
    Ok(out.join("\n\n"))
}

/// `/status` on Telegram: jazari's own work (products, tasks, the supervisor's pause and the usage
/// its runs last saw) and the machine's disk and memory. Nothing about the founder's own sessions.
pub(crate) fn sandbox_status(store: &store::Store) -> anyhow::Result<String> {
    let mut out = Vec::new();
    let products = store.products()?;
    out.push(if products.is_empty() {
        "No products yet. Send /new <name> <idea> to start.".to_string()
    } else {
        format!("Products: {}", products.iter().map(|p| format!("{} ({})", p.name, p.mode)).collect::<Vec<_>>().join(", "))
    });
    let counts: Vec<String> = store.counts()?.iter().map(|(s, n)| format!("{n} {s}")).collect();
    if !counts.is_empty() {
        out.push(format!("Tasks: {}", counts.join(" · ")));
    }
    // What stops a product's work, such as Docker missing.
    out.extend(supervisor::hold_lines(store, crate::now())?);
    let tokens = schedule::saved();
    // With several tokens, the scheduler's lines show each token's usage.
    if !tokens.named() {
        let l = limits::reading(store);
        let pct = |w: Option<limits::Window>| w.map_or("no reading yet".into(), |w| format!("{:.0}%", w.used_pct));
        out.push(format!("Usage at the last run: 5h {} · 7d {}", pct(l.five_hour), pct(l.seven_day)));
    }
    // The Claude tokens, jazari's own token budget, and why the next task waits.
    out.extend(schedule::status_lines(store, &tokens, crate::now())?);
    if supervisor_paused() {
        out.push("Product work is paused (/resume turns it back on).".into());
    }
    out.push(crate::system::health_line());
    Ok(out.join("\n"))
}

/// Whether product work is paused from Telegram (`/pause`). The founder's own `jazari watch pause`
/// holds the supervisor too.
pub(crate) fn supervisor_paused() -> bool {
    crate::act::paused_in(&dir())
}

/// Sets one cap from a command-line value; "off" removes it.
fn set_cap<T>(cap: &mut Option<T>, value: Option<String>, parse: fn(&str) -> anyhow::Result<T>) -> anyhow::Result<()> {
    match value.as_deref().map(str::trim) {
        None => {}
        Some(v) if v.eq_ignore_ascii_case("off") => *cap = None,
        Some(v) => *cap = Some(parse(v)?),
    }
    Ok(())
}

/// What `jazari build limits` prints: each window's use and its cap, jazari's own tokens, and
/// whether jazari would start a task now. With several Claude tokens, each token has its own rows,
/// and the scheduler's lines name the token in use.
pub(crate) fn limits_report(store: &store::Store, tokens: &schedule::Tokens, now: f64) -> anyhow::Result<String> {
    let mut out = String::new();
    let named = tokens.named();
    for t in &tokens.list {
        let indent = if named { "  " } else { "" };
        // On an account that the founder's own sessions don't use, no reserve is kept for them.
        let mine = t.profile.reserve_5h >= t.profile.plan.profile().reserve_5h;
        let kept = if mine { "plan reserve" } else { "only jazari uses it" };
        if named {
            out.push_str(&format!("Claude token {} ({}):\n", t.name, t.profile.plan.label()));
        }
        let (profile, caps) = (&t.profile, &t.caps);
        let l = limits::reading_on(store, &t.id);
        let spent = limits::spent_on(store, &l, &t.id, now)?;
        // Desk hours replace the plan's reserve on the founder's own account.
        let desk = schedule::desk_now(store, t, now);
        let rows = [
            ("5-hour", l.five_hour, caps.max_5h_pct, profile.reserve_5h, spent.tokens_5h, caps.max_tokens_5h, desk.as_ref().map(|d| d.stop_5h)),
            ("7-day ", l.seven_day, caps.max_7d_pct, profile.reserve_7d, spent.tokens_7d, caps.max_tokens_7d, desk.as_ref().map(|d| d.stop_7d)),
        ];
        for (name, w, cap, reserve, used, max, desk_stop) in rows {
            let usage = match w {
                Some(w) if w.resets_at <= now => "reset since the last reading".into(),
                Some(w) => format!("{:.0}% used{}", w.used_pct, if w.allowed { "" } else { " (refused)" }),
                None => "no reading yet".into(),
            };
            let cap = cap.filter(|c| desk_stop.is_none_or(|s| f64::from(*c) <= s));
            let (limit, mut stop) = match (cap, desk_stop) {
                (Some(c), _) => (f64::from(c), format!("stops at {c}% (your cap)")),
                (None, Some(s)) => (s, format!("stops at {s:.0}% (desk hours)")),
                (None, None) => (100.0 - reserve, format!("stops at {:.0}% ({kept})", 100.0 - reserve)),
            };
            // The weekly pace slows work earlier in the week, when the work can't move to another
            // token. With switching on, a token keeps the work until a hard limit. With desk hours
            // the share kept for the office days left takes its place.
            if let Some(pace) = limits::pace(&l, profile, caps, now).filter(|pace| tokens.pace() && desk.is_none() && name.starts_with("7-day") && *pace < limit) {
                stop.push_str(&format!(", {pace:.0}% for now (weekly pace)"));
            }
            let own = max.map_or(format!("jazari {} tokens, no cap", crate::model::fmt_count(used)), |m| {
                format!("jazari {} of {} tokens", crate::model::fmt_count(used), crate::model::fmt_count(m))
            });
            out.push_str(&format!("{indent}{name}: {usage}, {stop} · {own}\n"));
        }
        let shares = limits::model_shares(store, profile.plan, &t.id, limits::room_5h(&l, profile, caps, desk.as_ref().map(|d| d.stop_5h), now), now);
        let shares: Vec<String> = shares.iter().map(|m| m.describe(now)).collect();
        out.push_str(&format!("{indent}Models, share of the 5-hour window that one run takes: {}\n", shares.join(", ")));
    }
    if tokens.list.iter().any(|t| t.caps.max_tokens_5h.is_some() || t.caps.max_tokens_7d.is_some()) {
        out.push_str("Token caps count jazari's task runs and its own model calls. Before a task starts, jazari compares its estimated cost with the tokens left.\n");
    }
    // The tokens, the budget, its resets and why tasks wait: built by the scheduler.
    for line in schedule::report(store, tokens, now)? {
        out.push_str(&format!("{line}\n"));
    }
    let o = schedule::outlook(store, tokens, now)?;
    let on = o.in_use().filter(|_| named).map_or(String::new(), |t| format!(" on {}", t.name));
    match o.decision() {
        limits::Decision::Go => out.push_str(&format!("jazari would start a task now{on}.\n")),
        limits::Decision::Sleep { reason, .. } => out.push_str(&format!("jazari would wait: {reason}.\n")),
    }
    for line in supervisor::hold_lines(store, now)? {
        out.push_str(&format!("{line}\n"));
    }
    let temps = crate::request::settings::temporary();
    out.push_str(&temporary_caps(&temps));
    if let Some(line) = weekly_pace_line(tokens.list.iter().any(|t| t.caps.pace_off), &temps) {
        out.push_str(&format!("{line}\n"));
    }
    Ok(out)
}

/// The caps that a temporary change set, one line each: "5-hour cap: 85% until 13:00, then 70%".
fn temporary_caps(temps: &[crate::request::settings::Temp]) -> String {
    use crate::request::settings;
    temps
        .iter()
        .filter(|t| t.action.starts_with("setting.max_"))
        .filter_map(|t| {
            let s = settings::find(&t.action)?;
            let value = settings::parse(s, &t.value).ok()?.label();
            Some(format!("{}: {}\n", s.name, settings::shown(&t.action, &value, temps)))
        })
        .collect()
}

/// "weekly pace: off until Fri 00:00, then on" while the founder has turned the weekly pace off,
/// and "weekly pace: off" when it stays off. None while it is on.
fn weekly_pace_line(off: bool, temps: &[crate::request::settings::Temp]) -> Option<String> {
    off.then(|| format!("weekly pace: {}", crate::request::settings::shown("setting.weekly_pace", "off", temps)))
}

/// When the weekly pace comes back, if its off is temporary.
fn weekly_pace_returns(temps: &[crate::request::settings::Temp]) -> Option<f64> {
    temps.iter().find(|t| t.action == "setting.weekly_pace").map(|t| t.until)
}

/// `jazari build limits --format json`: the same reading as [`limits_report`]. The top-level
/// windows are the token in use; `tokens` has every token.
fn limits_json(store: &store::Store, tokens: &schedule::Tokens, now: f64) -> anyhow::Result<serde_json::Value> {
    let o = schedule::outlook(store, tokens, now)?;
    // The share of the 5-hour window of each model that the token can use.
    let models = |t: &schedule::Token| -> serde_json::Value {
        let l = limits::reading_on(store, &t.id);
        let desk = schedule::desk_now(store, t, now);
        let room = limits::room_5h(&l, &t.profile, &t.caps, desk.as_ref().map(|d| d.stop_5h), now);
        limits::model_shares(store, t.profile.plan, &t.id, room, now).iter().map(limits::ModelShare::to_json).collect()
    };
    let windows = |t: &schedule::Token| -> anyhow::Result<(serde_json::Value, serde_json::Value)> {
        let (profile, caps) = (&t.profile, &t.caps);
        let l = limits::reading_on(store, &t.id);
        let spent = limits::spent_on(store, &l, &t.id, now)?;
        let window = |w: Option<limits::Window>, cap: Option<u32>, reserve: f64, used: u64, max: Option<u64>| {
            serde_json::json!({
                "used_pct": w.filter(|w| w.resets_at > now).map(|w| w.used_pct),
                "resets_at": w.map(|w| w.resets_at),
                "stop_at_pct": cap.map_or(100.0 - reserve, f64::from),
                "cap_pct": cap,
                "jazari_tokens": used,
                "max_tokens": max,
            })
        };
        Ok((
            window(l.five_hour, caps.max_5h_pct, profile.reserve_5h, spent.tokens_5h, caps.max_tokens_5h),
            window(l.seven_day, caps.max_7d_pct, profile.reserve_7d, spent.tokens_7d, caps.max_tokens_7d),
        ))
    };
    let mut list = Vec::new();
    for (i, on) in o.on.iter().enumerate() {
        let (five, seven) = windows(on.token)?;
        let waits_until = on.gate.as_ref().map(|g| g.0);
        list.push(serde_json::json!({
            "id": on.token.id, "name": on.token.name, "plan": on.token.profile.plan.key(), "in_use": o.chosen.token == Some(i),
            "five_hour": five, "seven_day": seven, "models": models(on.token), "waits_until": waits_until,
        }));
    }
    let (five, seven) = match o.in_use() {
        Some(t) => windows(t)?,
        None => (serde_json::Value::Null, serde_json::Value::Null),
    };
    let (go, reason) = match o.decision() {
        limits::Decision::Go => (true, None),
        limits::Decision::Sleep { reason, .. } => (false, Some(reason)),
    };
    Ok(serde_json::json!({
        "five_hour": five,
        "seven_day": seven,
        "models": o.in_use().map_or(serde_json::Value::Null, models),
        "would_start": go,
        "wait_reason": reason,
        "token_in_use": o.in_use().map(|t| t.id.clone()),
        "auto_switch": tokens.auto_switch,
        "weekly_pace": !tokens.list.iter().any(|t| t.caps.pace_off),
        "weekly_pace_returns_at": weekly_pace_returns(&crate::request::settings::temporary()),
        "tokens": list,
    }))
}

/// One task for `jazari build tasks --format json`.
fn task_json(t: &store::Task) -> serde_json::Value {
    serde_json::json!({
        "id": t.id, "product": t.product, "status": t.status, "role": t.role, "title": t.title, "priority": t.priority,
        "attempts": t.attempts, "summary": t.summary, "question": t.question, "approval": t.approval,
        "after_task": t.after_task, "answered_by": t.answered_by, "updated": t.updated,
    })
}

/// `jazari build status --format json`: the products, the task counts, the usage at the last run,
/// the pause and whether the supervisor runs.
fn status_json(store: &store::Store, now: f64) -> anyhow::Result<serde_json::Value> {
    let products: Vec<serde_json::Value> = store
        .products()?
        .into_iter()
        .map(|p| serde_json::json!({ "name": p.name, "mode": p.mode, "ci": store.ci_on(&p.name).unwrap_or(false) }))
        .collect();
    let counts: serde_json::Map<String, serde_json::Value> = store.counts()?.into_iter().map(|(s, n)| (s, n.into())).collect();
    let l: limits::Limits = store.get("limits")?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    Ok(serde_json::json!({
        "products": products,
        "current": commands::current_product(store),
        "tasks": counts,
        "usage_at_last_run": { "five_hour_pct": l.five_hour.map(|w| w.used_pct), "seven_day_pct": l.seven_day.map(|w| w.used_pct) },
        "paused": supervisor_paused(),
        "supervisor_running": supervisor_running(store, now),
        "holds": supervisor::holds(store, now)?.into_iter().map(|h| serde_json::json!({ "product": h.product, "until": h.until, "why": h.why })).collect::<Vec<_>>(),
    }))
}

pub(crate) fn open() -> anyhow::Result<store::Store> {
    store::Store::open(&dir().join("jazari.db"))
}

/// A saved Claude account that the user's own sessions don't use and that can take work now:
/// automatic switching on, "use" on, its token stored, and no stop on it. A session that stopped at
/// the usage limit can start a fresh session on it before the reset. Reads no secret.
pub(crate) fn usable_other_account() -> Option<crate::after_reset::Account> {
    let tokens = schedule::saved();
    if !tokens.auto_switch {
        return None;
    }
    let mine: Vec<String> = accounts::claude_tokens(&accounts::settings()).into_iter().filter(|t| t.mine).map(|t| t.id).collect();
    let store = open().ok()?;
    let now = crate::now();
    let list: Vec<(String, String, bool, bool)> =
        tokens.list.iter().map(|t| (t.id.clone(), t.name.clone(), mine.contains(&t.id), schedule::on_token(&store, t, false, false, now).gate.is_none())).collect();
    crate::after_reset::pick_account(&list, tokens.auto_switch)
}

/// An error that names the products when `name` is not one of them.
pub(crate) fn ensure_product(store: &store::Store, name: &str) -> anyhow::Result<()> {
    if store.product(name)?.is_some() {
        return Ok(());
    }
    let names: Vec<String> = store.products()?.into_iter().map(|p| p.name).collect();
    anyhow::bail!("{}", commands::no_product(name, &names))
}

/// Whether the supervisor's heartbeat is recent. The same store key and age as the dashboard's
/// Build view, which shows "stopped" after 2 minutes without a beat.
pub(crate) fn supervisor_running(store: &store::Store, now: f64) -> bool {
    store.get("supervisor:alive").ok().flatten().and_then(|t| t.parse::<f64>().ok()).is_some_and(|t| t > 0.0 && now - t < 120.0)
}

/// Starts the supervisor in the background, as the dashboard's Build view does, and waits for its
/// first heartbeat. It blocks for minutes, so only a worker thread calls it.
pub(crate) fn start_supervisor_in_background() -> Result<String, String> {
    let e = service::Env::real().map_err(|e| e.to_string())?;
    let alive = || open().is_ok_and(|s| supervisor_running(&s, crate::now()));
    service::start_supervisor(&e, &alive, &|| std::thread::sleep(std::time::Duration::from_secs(2))).map_err(|e| e.to_string())
}

/// Asks the running supervisor to stop after the task it is on.
pub(crate) fn stop_supervisor() -> Result<String, String> {
    let e = service::Env::real().map_err(|e| e.to_string())?;
    service::stop_supervisor(&e, &service::terminate).map_err(|e| e.to_string())
}

/// Makes the running supervisor decide again within 5 seconds, by writing the time to the key that
/// its budget decision watches. Without a supervisor, nothing would read it, so it says so.
pub(crate) fn wake_supervisor() -> Result<String, String> {
    let store = open().map_err(|e| format!("{e:#}"))?;
    wake_in(&store, crate::now())
}

fn wake_in(store: &store::Store, now: f64) -> Result<String, String> {
    if !supervisor_running(store, now) {
        return Err("The supervisor is not running, so there is nothing to wake. Start it first.".into());
    }
    store.put(limits::WAKE_KEY, &now.to_string()).map_err(|e| format!("{e:#}"))?;
    Ok("The supervisor decides again within 5 seconds.".into())
}

/// Restarts the installed services on this binary, with the safe unload, wait and load of
/// [`service::refresh`]. It can take a while, so only a worker thread calls it.
pub(crate) fn restart_services() -> Result<String, String> {
    let e = service::Env::real().map_err(|e| e.to_string())?;
    restart_with(&e)
}

fn restart_with(e: &service::Env) -> Result<String, String> {
    let mut lines = Vec::new();
    service::refresh(e, &mut |l| lines.push(l)).map_err(|e| format!("{e:#}"))?;
    Ok(if lines.is_empty() { "The services restart on this version.".to_string() } else { lines.join("\n") })
}

/// Prints a card, and sends it to the founder on Telegram when Telegram is set up. Returns the
/// Telegram message id, or the error when Telegram did not take the card, so the supervisor keeps
/// it in its outbox and tries again.
fn send_to_founder(text: &str, buttons: &[supervisor::Button]) -> anyhow::Result<Option<i64>> {
    spinner::line(text);
    let (Ok(bot), Ok(chat)) = (bot(), chat()) else { return Ok(None) };
    // The ledger stores the card's message id with this bot.
    accounts::note_sending_bot(&bot.account);
    bot.send_card(chat, text, buttons) // push: helper; each caller gives its reason
}

/// Tells the founder on Telegram when it is set up, and always prints it. One try only: for
/// messages from the supervisor's start and its failures, which have no outbox.
fn tell_founder(text: &str, buttons: &[supervisor::Button]) {
    if let Err(e) = send_to_founder(text, buttons) {
        spinner::eline(&format!("[jazari] couldn't reach Telegram: {e}"));
    }
}

/// Takes commands from the paired Telegram chat inside the supervisor, on its own thread, so that
/// one switch starts and stops all of jazari's work: the tasks and Telegram, both ways. With no
/// paired bot, or while a separate `jazari build bridge` holds the bridge's lock, it waits and tries
/// again, so pairing a bot later needs no restart. The thread ends with the supervisor.
fn start_telegram_thread(dir: std::path::PathBuf) {
    let spawned = std::thread::Builder::new().name("telegram".into()).spawn(move || {
        let mut said: Option<String> = None;
        loop {
            let ran = bridge::run(&|id: &str| Ok((bot_of(id)?, chat_of(id)?)), &accounts::active_bot_id, &dir);
            if let Err(e) = ran {
                let line = e.to_string();
                if said.as_deref() != Some(line.as_str()) {
                    spinner::eline(&format!("[jazari] Telegram is off for now, trying again every minute: {line}"));
                    said = Some(line);
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    });
    if let Err(e) = spawned {
        spinner::eline(&format!("[jazari] couldn't start the Telegram thread: {e}"));
    }
}

fn run_supervisor(once: bool, skip_evals: bool) -> anyhow::Result<()> {
    let dir = dir();
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("supervisor.lock"))?;
    lock.try_lock().map_err(|_| anyhow::anyhow!("a jazari supervisor is already running"))?;
    // The process id, so the dashboard's Build view can ask this supervisor to stop.
    let _ = lock.set_len(0).and_then(|()| std::io::Write::write_all(&mut &lock, std::process::id().to_string().as_bytes()));
    // The start check: some saved token can run work. The supervisor reads the saved tokens
    // again before each task, so a `jazari build claude use` takes effect at the next task, with
    // no restart.
    anyhow::ensure!(
        !schedule::saved().list.is_empty(),
        "no Claude login token for the workers: run `claude setup-token`, then `jazari build claude add <name>` (or {})",
        secrets::how_to_add(secrets::CLAUDE_TOKEN)
    );
    let store = open()?;
    // The free lint always gates the start; --skip-evals skips only the paid calibration.
    let roster = personas::all();
    let lint: Vec<_> = evals::lint(&roster, &personas::rubrics_text()).into_iter().filter(|i| i.error).collect();
    if !lint.is_empty() {
        for i in &lint {
            eprintln!("✗ {}", i.what);
        }
        tell_founder("⛔ jazari won't start: the personas or rubrics are broken. Run `jazari build evals` for details.", &[]); // push: the supervisor won't start until the founder fixes the personas
        anyhow::bail!("fix personas.md or rubrics.md first");
    }
    if !skip_evals {
        // The judges' calibration: free when nothing changed, and matched to the change's size
        // when something did.
        let report = evals::check(&store, &roster, false, limits::plan().profile().build_model, &evals::claude_judge)?;
        if !report.plan.changed.is_empty() || report.blocking() {
            println!("{}", report.text());
        }
        if report.blocking() {
            tell_founder("⛔ jazari won't start: a judge check failed. Run `jazari build evals` for details.", &[]); // push: the supervisor won't start until the founder fixes a judge check
            anyhow::bail!("the judges' checks block the supervisor; fix them, or start with --skip-evals");
        }
    }
    let requeued = store.requeue_running(crate::now())?;
    if requeued > 0 {
        println!("{requeued} task(s) left running by an earlier supervisor went back in the queue.");
    }
    if !once {
        start_telegram_thread(dir.clone());
    }
    let runner = worker::Docker;
    let audit_path = dir.join("audit.jsonl");
    let now = crate::now;
    let paused = || crate::act::paused() || supervisor_paused();
    let ensure = |p: &str, work: &str, hosts: &[String]| sandbox::ensure(p, work, hosts);
    let denied = |p: &str, since: f64| egress::denied(p, since);
    let reset = |name: &str| sandbox::reset(name);
    let skills = |work: &std::path::Path| write_skills(work);
    let small = |system: &str, prompt: &str, schema: &str| {
        llm::claude(&llm::Ask { kind: "learn", system, prompt, schema, model: llm::SMALL, effort: "low", timeout: std::time::Duration::from_secs(120) })
    };
    // The team retro changes how every role works, so it uses the lead model.
    let strong = |system: &str, prompt: &str, schema: &str| {
        llm::claude(&llm::Ask { kind: "retro", system, prompt, schema, model: limits::plan().profile().lead_model, effort: "medium", timeout: std::time::Duration::from_secs(300) })
    };
    let calibrate = || -> anyhow::Result<Option<String>> {
        let report = evals::check(&store, &personas::all(), false, limits::plan().profile().build_model, &evals::claude_judge)?;
        Ok(report.blocking().then(|| report.text()))
    };
    let founder_md = dir.join("FOUNDER.md");
    let profile_file = |text: &str| {
        let _ = std::fs::write(&founder_md, text);
    };
    let work = |p: &str| work_dir(p);
    // Read once: the supervisor is the only writer (its lock is held), so it carries the count and head.
    let audit_tail = std::cell::RefCell::new(audit::tail(&audit_path));
    let audit = |kind: &str, data: serde_json::Value| {
        if kind == "task.start" {
            let title = crate::hook::truncate(data["title"].as_str().unwrap_or(""), 50);
            spinner::set(&format!("task #{} ({}): {title}", data["task"], data["role"].as_str().unwrap_or("worker")));
        }
        let mut t = audit_tail.borrow_mut();
        match audit::append(&audit_path, &mut t, crate::now(), kind, data) {
            Ok(()) if t.count.is_multiple_of(audit::EVERY) => {
                if let Err(e) = audit::save_head(&audit_path, t.count, &t.head) {
                    spinner::eline(&format!("[jazari] couldn't save the audit head: {e}"));
                }
            }
            Ok(()) => {}
            Err(e) => spinner::eline(&format!("[jazari] couldn't write the audit record: {e}")),
        }
    };
    let profile = limits::plan().profile();
    let deps = supervisor::Deps {
        store: &store,
        runner: &runner,
        repo: &supervisor::Git,
        github: &ci::Gh,
        profile,
        tokens: &schedule::saved,
        secret: &claude_secret,
        now: &now,
        paused: &paused,
        work: &work,
        ensure: &ensure,
        denied: &denied,
        reset: &reset,
        skills: &skills,
        llm: &small,
        retro_llm: &strong,
        calibrate: &calibrate,
        profile_file: &profile_file,
        notify: &send_to_founder,
        audit: &audit,
        build_dir: Some(&dir),
    };
    println!("jazari supervisor on ({}). Ctrl-C stops it; a task in progress goes back in the queue next start.", profile.plan.label());
    save_audit_head(&audit_path);
    stop_signal::catch();
    let started_as = binary_stamp();
    let heartbeat = dashboard::Heartbeat::start();
    spinner::start("starting…");
    let result = supervise(&deps, once, &|| !once && started_as.is_some() && binary_stamp() != started_as);
    spinner::stop();
    // Before the exit below, which skips destructors.
    heartbeat.stop();
    save_audit_head(&audit_path);
    if matches!(result, Ok(Stopped::NewBinary)) {
        // launchd's KeepAlive starts it again, on the new binary; `service status` reads this code.
        std::process::exit(service::RESTART_CODE);
    }
    result.map(|_| ())
}

/// Runs main's checks on a task's branch, for the dashboard and the chat. Gives what the founder
/// reads.
pub(crate) fn check_branch(task: i64) -> Result<String, String> {
    with_deps(|d| branch::check_branch(d, task, false)).and_then(|r| r).map(|c| branch::checked_text(&c)).map_err(|e| format!("{e:#}"))
}

/// Updates a task's branch from main, but only from the commit that it points at now. Gives what
/// the founder reads.
pub(crate) fn update_branch(task: i64) -> Result<String, String> {
    let out = with_deps(|d| -> anyhow::Result<branch::Update> {
        let t = d.store.task(task)?.ok_or_else(|| anyhow::anyhow!("no task #{task}"))?;
        let p = d.store.product(&t.product)?.ok_or_else(|| anyhow::anyhow!("no product called {}", t.product))?;
        let now = git::head(std::path::Path::new(&p.repo), &format!("refs/heads/{}", worker::branch(&t))).unwrap_or_default();
        branch::update(d, task, &now)
    });
    match out.and_then(|r| r).map_err(|e| format!("{e:#}"))? {
        branch::Update::Updated { branch, old, new, base, .. } => Ok(format!("Updated {branch}: {base} is merged in, and the checks passed. It moved from {} to {}.", &old[..old.len().min(9)], &new[..new.len().min(9)])),
        branch::Update::UpToDate => Ok(format!("The branch of #{task} already has every commit of main.")),
        branch::Update::NoBranch => Err(format!("Task #{task} has no branch yet.")),
        branch::Update::Running(id) => Err(format!("Task #{id} of the product runs now. Try again after it ends.")),
        branch::Update::Protected(files) => Err(format!("The branch changes {}, so only you decide what happens to it.", files.join(", "))),
        branch::Update::Conflict(files) => Err(format!("Main conflicts with the branch in {}. A worker must merge them: ask for a task that does.", files.join(", "))),
        branch::Update::ChecksFailed(c) => Err(format!("The checks failed on main merged into the branch, so the branch didn't move. The last lines:\n{}", c.log.lines().rev().take(10).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"))),
        branch::Update::Changed { .. } => Err(format!("The branch of #{task} changed while jazari worked, so it didn't move. Try again.")),
    }
}

/// Prints the build events after `last` (or the newest 30), and moves `last` on. With `follow`,
/// it reads the store again after each `wait` until `wait` says to stop. The store is only read.
fn print_events(store: &store::Store, last: &mut Option<i64>, format: crate::act::Format, follow: bool, wait: &dyn Fn() -> bool) -> anyhow::Result<()> {
    loop {
        let events = match *last {
            Some(id) => feed::after(store, id, feed::MAX_READ)?,
            None => feed::recent(store, 30)?,
        };
        for e in &events {
            match format {
                crate::act::Format::Table => println!("{:>5} {}", e.id, e.line()),
                crate::act::Format::Json => println!("{}", serde_json::to_string(e)?),
            }
        }
        if let Some(e) = events.last() {
            *last = Some(e.id);
        } else if last.is_none() {
            *last = Some(feed::last_id(store)?);
        }
        if !follow || !wait() {
            return Ok(());
        }
    }
}

/// Runs `f` with the supervisor's dependencies, for work outside the supervisor that reuses its
/// steps, such as the checks on a branch (`branch::check_branch`) and a branch update
/// (`branch::update`). Only the supervisor writes `audit.jsonl`, so the audit entries become build
/// events that wait for it (`feed::add_for_audit`). It makes no model call and sends nothing to
/// the founder.
pub(crate) fn with_deps<R>(f: impl FnOnce(&supervisor::Deps) -> R) -> anyhow::Result<R> {
    let store = open()?;
    let runner = worker::Docker;
    let now = crate::now;
    let paused = || crate::act::paused() || supervisor_paused();
    let ensure = |p: &str, work: &str, hosts: &[String]| sandbox::ensure(p, work, hosts);
    let denied = |p: &str, since: f64| egress::denied(p, since);
    let reset = |name: &str| sandbox::reset(name);
    let skills = |work: &std::path::Path| write_skills(work);
    let no_model = |_: &str, _: &str, _: &str| -> anyhow::Result<serde_json::Value> { anyhow::bail!("no model call outside the supervisor") };
    let calibrate = || -> anyhow::Result<Option<String>> { Ok(None) };
    let profile_file = |_: &str| {};
    let notify = |_: &str, _: &[supervisor::Button]| {};
    let work = |p: &str| work_dir(p);
    let audit = |kind: &str, data: serde_json::Value| {
        if let Err(e) = feed::add_for_audit(&store, kind, None, data["task"].as_i64(), "", &data, crate::now()) {
            eprintln!("[jazari] couldn't keep the audit entry {kind}: {e:#}");
        }
    };
    let deps = supervisor::Deps {
        store: &store,
        runner: &runner,
        repo: &supervisor::Git,
        github: &ci::Gh,
        profile: limits::plan().profile(),
        tokens: &schedule::saved,
        secret: &claude_secret,
        now: &now,
        paused: &paused,
        work: &work,
        ensure: &ensure,
        denied: &denied,
        reset: &reset,
        skills: &skills,
        llm: &no_model,
        retro_llm: &no_model,
        calibrate: &calibrate,
        profile_file: &profile_file,
        notify: &notify,
        audit: &audit,
        build_dir: None,
    };
    Ok(f(&deps))
}

/// What identifies the binary this process was started from: its device, inode and modified time.
/// An update writes a new file, so a change means the supervisor should restart on it.
fn binary_stamp() -> Option<(u64, u64, std::time::SystemTime)> {
    let path = std::env::current_exe().ok()?.canonicalize().ok()?;
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0, meta.len());
    Some((dev, ino, meta.modified().ok()?))
}

/// Why the supervisor's loop ended without an error.
#[derive(Debug, PartialEq)]
enum Stopped {
    /// Done, or a stop was asked for.
    Done,
    /// The binary was replaced by an update.
    NewBinary,
}

/// Saves the audit record's count and head, so a record cut or written again later doesn't match.
/// The founder hears about it only when the record is already broken, because then they must act.
fn save_audit_head(record: &std::path::Path) {
    match audit::check(record) {
        Ok(w) => {
            if let Err(e) = audit::save_head(record, w.count, &w.head) {
                spinner::eline(&format!("[jazari] couldn't save the audit head: {e}"));
            }
        }
        Err(e) => tell_founder(&format!("⚠️ The audit record was changed: {e}. Run `jazari build audit`."), &[]), // push: the audit record was changed, and the founder must check it
    }
}

/// A stop asked for by SIGTERM (launchd stopping the service) or SIGINT (Ctrl-C). The supervisor
/// finishes the task it is on, saves the audit head and exits. A second signal stops it at once.
mod stop_signal {
    use std::sync::atomic::AtomicBool;
    #[cfg(unix)]
    use std::sync::atomic::Ordering;

    pub static ASKED: AtomicBool = AtomicBool::new(false);

    #[cfg(unix)]
    pub fn catch() {
        extern "C" fn handle(sig: libc::c_int) {
            if ASKED.swap(true, Ordering::SeqCst) {
                unsafe { libc::_exit(128 + sig) };
            }
        }
        let handler = handle as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for sig in [libc::SIGTERM, libc::SIGINT] {
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
    }

    /// Windows: Ctrl-C ends the supervisor at once, as before.
    #[cfg(not(unix))]
    pub fn catch() {}
}

/// Why a rest ended.
#[derive(Debug, PartialEq)]
enum Rested {
    Done,
    Stopped,
    /// `woke()` returned true: something that the decision depends on changed.
    Woke,
}

/// Sleeps `secs` in slices of at most 5 seconds. It ends as soon as `stop` is set, or when `woke`
/// returns true. `woke` is asked once per slice, so a change is seen within 5 seconds.
fn rest(secs: f64, stop: &std::sync::atomic::AtomicBool, woke: &dyn Fn() -> bool) -> Rested {
    rest_in(secs, std::time::Duration::from_secs(5), stop, woke)
}

fn rest_in(secs: f64, slice: std::time::Duration, stop: &std::sync::atomic::AtomicBool, woke: &dyn Fn() -> bool) -> Rested {
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs.max(0.0));
    loop {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return Rested::Stopped;
        }
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Rested::Done;
        }
        std::thread::sleep(left.min(slice));
        if woke() {
            return Rested::Woke;
        }
    }
}

/// The supervisor's loop: one task at a time until stopped, or one round with `once`.
fn supervise(deps: &supervisor::Deps, once: bool, replaced: &dyn Fn() -> bool) -> anyhow::Result<Stopped> {
    let mut errors = 0u32;
    loop {
        if stop_signal::ASKED.load(std::sync::atomic::Ordering::SeqCst) {
            spinner::line("Stopping: the audit head is saved, and a task left running goes back in the queue next start.");
            return Ok(Stopped::Done);
        }
        if replaced() {
            spinner::line("The jazari binary was updated: restarting on the new version.");
            return Ok(Stopped::NewBinary);
        }
        // What the decision reads that the founder can change: the plan, the caps, the tokens and
        // the modes. It is taken before the decision, so a change during the tick is not lost.
        let inputs = limits::budget_fingerprint(deps.store);
        // A task's start sets its own label, through the audit record.
        let tick = supervisor::tick(deps);
        spinner::set(&match &tick {
            Ok(supervisor::Tick::Ran { .. }) => "checking the queue…".to_string(),
            Ok(supervisor::Tick::Idle) => "waiting for a task".to_string(),
            Ok(supervisor::Tick::Paused) => "paused (`jazari watch resume` turns it back on)".to_string(),
            Ok(supervisor::Tick::Sleeping { until }) => format!("waiting for usage to free up, until {}", supervisor::clock(*until)),
            Err(_) => "retrying after an error".to_string(),
        });
        let wait = match tick {
            Ok(supervisor::Tick::Ran { .. }) => {
                errors = 0;
                if once {
                    return Ok(Stopped::Done);
                }
                0.0
            }
            Ok(supervisor::Tick::Idle) if once => {
                spinner::line("No queued tasks.");
                return Ok(Stopped::Done);
            }
            Ok(supervisor::Tick::Sleeping { until }) if once => {
                spinner::line(&format!("Waiting for usage to free up until {until:.0}."));
                return Ok(Stopped::Done);
            }
            Ok(supervisor::Tick::Paused) if once => {
                spinner::line("jazari is paused (`jazari watch resume` turns it back on).");
                return Ok(Stopped::Done);
            }
            Ok(supervisor::Tick::Idle | supervisor::Tick::Paused) => 60.0,
            Ok(supervisor::Tick::Sleeping { until }) => (until - crate::now()).clamp(5.0, 300.0),
            Err(e) => {
                errors += 1;
                if errors == 3 {
                    tell_founder(&format!("⚠️ jazari supervisor keeps failing: {e}"), &[]); // push: the supervisor keeps failing, and the founder must act
                }
                anyhow::ensure!(!once, "{e}");
                spinner::eline(&format!("[jazari] {e}"));
                (30.0 * f64::from(errors)).min(600.0)
            }
        };
        if rest(wait, &stop_signal::ASKED, &|| limits::budget_fingerprint(deps.store) != inputs) == Rested::Woke {
            spinner::line("Settings changed: deciding again.");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn events_follow_reads_new_events_and_stops_at_the_end_of_the_store() {
        let store = super::store::Store::memory();
        super::feed::add(&store, "task.queued", Some("shop"), Some(1), "one", &serde_json::json!({}), 1.0).unwrap();
        let mut last = None;
        let rounds = std::cell::Cell::new(0);
        // The second round finds a new event; the third finds none and ends.
        let wait = || {
            rounds.set(rounds.get() + 1);
            if rounds.get() == 1 {
                super::feed::add(&store, "task.running", Some("shop"), Some(1), "one", &serde_json::json!({}), 2.0).unwrap();
            }
            rounds.get() < 3
        };
        super::print_events(&store, &mut last, crate::act::Format::Table, true, &wait).unwrap();
        assert_eq!(last, Some(2), "both events were read");
        assert_eq!(rounds.get(), 3);
    }

    #[test]
    fn tasks_flag_a_branch_that_is_behind_the_base_branch() {
        use super::git::tests::{commit, repo};
        let dir = repo("tasks-behind");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success(), "{args:?}");
        git(&["branch", "jazari/task-1"]);
        commit(&dir, "src/a.rs", "one\n");
        commit(&dir, "src/b.rs", "two\n");
        let store = super::store::Store::memory();
        store.add_product("shop", &dir.to_string_lossy(), 0.0).unwrap();
        let id = store.add_task(&super::store::NewTask { product: "shop", role: "backend-engineer", title: "Rate-limit login", ..Default::default() }, 0.0).unwrap();
        store.set_status(id, "blocked", Some("the checks failed"), Some("jazari/task-1"), 1.0).unwrap();
        let text = super::task_summary(&store, None).unwrap();
        assert!(text.contains("⚠ behind main by 2 commits"), "{text}");
        let fresh = store.add_task(&super::store::NewTask { product: "shop", role: "backend-engineer", title: "No branch yet", ..Default::default() }, 0.0).unwrap();
        let text = super::task_summary(&store, None).unwrap();
        assert_eq!(text.matches("⚠").count(), 1, "#{fresh} has no branch: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tasks_show_what_each_blocked_task_waits_for_and_list_waits_for_other_work_apart() {
        let store = super::store::Store::memory();
        store.add_product("shop", "/nonexistent/shop", 0.0).unwrap();
        let add = |title: &str| store.add_task(&super::store::NewTask { product: "shop", role: "backend-engineer", title, ..Default::default() }, 0.0).unwrap();
        let (asks, dep) = (add("Load test"), add("Report"));
        store.wait_for_founder(asks, Some("Task #1 failed 3 times. How should the team go on?\nWhy: It ran out of turns.\n1. Smaller steps: one step\nRecommended: Smaller steps"), None, 1.0).unwrap();
        store.wait_for_founder(dep, Some("I made no changes, because M1 tasks 3, 5 and 7 are not on main yet."), None, 1.0).unwrap();
        let text = super::task_summary(&store, None).unwrap();
        assert!(text.contains("Waiting for you:\n#1 shop · backend-engineer · Load test\n   ↳ asks: How should the team go on? It failed 3 times."), "{text}");
        assert!(text.contains("Waiting for other work:\n#2 shop · backend-engineer · Report\n   ↳ waiting for other work: M1 tasks 3, 5 and 7 are not on main yet"), "{text}");
        assert!(!text.contains("Why: It ran out"), "the line, not the stored text: {text}");
    }

    #[test]
    fn the_limits_report_shows_each_cap_and_jazaris_own_tokens() {
        use super::limits::{Caps, Limits, Plan, Window};
        let store = super::store::Store::memory();
        let l = Limits {
            five_hour: Some(Window { used_pct: 35.0, resets_at: 500.0, allowed: true }),
            seven_day: Some(Window { used_pct: 20.0, resets_at: 50_000.0, allowed: true }),
        };
        store.put("limits", &serde_json::to_string(&l).unwrap()).unwrap();
        let caps = Caps { max_5h_pct: Some(40), max_tokens_7d: Some(1_000_000), ..Default::default() };
        let one = |caps: Caps| super::schedule::Tokens::single(caps, Plan::Pro.profile());
        let text = super::limits_report(&store, &one(caps), 1000.0).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[..4],
            [
                "5-hour: reset since the last reading, stops at 40% (your cap) · jazari 0 tokens, no cap",
                "7-day : 20% used, stops at 75% (plan reserve) · jazari 0 of 1M tokens",
                "Models, share of the 5-hour window that one run takes: Haiku 1%, Sonnet 3%",
                "Token caps count jazari's task runs and its own model calls. Before a task starts, jazari compares its estimated cost with the tokens left.",
            ]
        );
        // The scheduler's budget: what is left and when the window resets.
        assert!(lines[4].starts_with("jazari's budget: 7-day 1M of 1M left (resets "), "{text}");
        assert_eq!(lines[5], "10% of each token cap is kept for fixes that unblock a merge and for tasks you answered.");
        assert_eq!(lines[6..], ["jazari would start a task now."]);
        // Early in the week the pace stops work before the cap.
        let early = Limits { seven_day: Some(Window { used_pct: 5.0, resets_at: 1000.0 + 6.0 * 86_400.0, allowed: true }), ..l };
        store.put("limits", &serde_json::to_string(&early).unwrap()).unwrap();
        let text = super::limits_report(&store, &one(Caps { max_7d_pct: Some(30), ..Default::default() }), 1000.0).unwrap();
        assert!(text.contains("7-day : 5% used, stops at 30% (your cap), 14% for now (weekly pace)"), "{text}");
    }

    #[test]
    fn the_limits_output_shows_when_the_weekly_pace_is_off() {
        use super::limits::{Caps, Limits, Plan, Window};
        use crate::request::settings::Temp;
        let store = super::store::Store::memory();
        let early = Limits { five_hour: None, seven_day: Some(Window { used_pct: 40.0, resets_at: 1000.0 + 6.0 * 86_400.0, allowed: true }) };
        store.put("limits", &serde_json::to_string(&early).unwrap()).unwrap();
        let tokens = |caps: Caps| super::schedule::Tokens::single(caps, Plan::Pro.profile());
        let on = Caps { max_7d_pct: Some(95), ..Default::default() };
        let text = super::limits_report(&store, &tokens(on), 1000.0).unwrap();
        assert!(text.contains("(weekly pace)") && !text.contains("weekly pace: off"), "{text}");
        assert!(text.contains("jazari would wait: ahead of the weekly pace"), "{text}");
        assert_eq!(super::limits_json(&store, &tokens(on), 1000.0).unwrap()["weekly_pace"], true);
        let off = Caps { pace_off: true, ..on };
        let text = super::limits_report(&store, &tokens(off), 1000.0).unwrap();
        assert!(text.contains("7-day : 40% used, stops at 95% (your cap) ·"), "{text}");
        assert!(!text.contains("(weekly pace)") && text.ends_with("weekly pace: off\n"), "{text}");
        assert!(text.contains("jazari would start a task now."), "{text}");
        let json = super::limits_json(&store, &tokens(off), 1000.0).unwrap();
        assert_eq!((&json["weekly_pace"], &json["would_start"]), (&serde_json::json!(false), &serde_json::json!(true)));
        // A temporary off says when the pace returns.
        let temps = [Temp { action: "setting.weekly_pace".into(), value: "off".into(), restore: "on".into(), until: 1_796_600_000.0 }];
        let line = super::weekly_pace_line(true, &temps).unwrap();
        assert_eq!(line, format!("weekly pace: off until {}, then on", crate::request::settings::clock(1_796_600_000.0)));
        assert_eq!(super::weekly_pace_returns(&temps), Some(1_796_600_000.0));
        assert_eq!(super::weekly_pace_line(false, &temps), None);
    }

    #[test]
    fn the_limits_report_and_json_show_the_share_of_each_model_with_its_reset() {
        use super::limits::{Caps, Limits, Plan, Window};
        let store = super::store::Store::memory();
        let (now, resets) = (1000.0, 1000.0 + 7_740.0);
        // Work stops at 70% on Max 5x. 66% is used, so a run of Opus or Fable (6 points) waits.
        let l = Limits { five_hour: Some(Window { used_pct: 66.0, resets_at: resets, allowed: true }), seven_day: None };
        store.put("limits", &serde_json::to_string(&l).unwrap()).unwrap();
        let tokens = super::schedule::Tokens::single(Caps::default(), Plan::Max5.profile());
        let text = super::limits_report(&store, &tokens, now).unwrap();
        let want = "Models, share of the 5-hour window that one run takes: Haiku 1% (fits), Sonnet 3% (fits), Opus 6% (waits for the reset in 2h 9m, 4% left), Fable 6% (waits for the reset in 2h 9m, 4% left)";
        assert!(text.lines().any(|l| l == want), "{text}");
        let json = super::limits_json(&store, &tokens, now).unwrap();
        let fable = &json["models"][3];
        assert_eq!((fable["model"].as_str(), fable["run_pct"].as_f64(), fable["left_pct"].as_f64(), fable["fits"].as_bool(), fable["resets_at"].as_f64()), (Some("Fable"), Some(6.0), Some(4.0), Some(false), Some(resets)));
        assert_eq!(json["tokens"][0]["models"], json["models"], "the token in use and the list agree");
        assert_eq!(json["models"][0]["fits"], true);
    }

    #[test]
    fn with_several_tokens_the_limits_report_shows_each_token_and_the_one_in_use() {
        use super::limits::{self, Caps, Limits, Plan, Window};
        use super::schedule::{token_profile, Token, Tokens};
        let store = super::store::Store::memory();
        let full = Limits { five_hour: Some(Window { used_pct: 100.0, resets_at: 5_000.0, allowed: false }), seven_day: None };
        limits::save_reading(&store, "default", &full).unwrap();
        let work = Token { id: "work".into(), name: "work".into(), caps: Caps { max_tokens_5h: Some(200_000), ..Default::default() }, profile: token_profile(Plan::Max20, false) };
        let tokens = Tokens { list: vec![Token { name: "personal".into(), ..Tokens::single(Caps::default(), Plan::Pro.profile()).list.remove(0) }, work], auto_switch: true };
        let text = super::limits_report(&store, &tokens, 1000.0).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Claude token personal (Pro ($20)):");
        assert!(lines[1].starts_with("  5-hour: 100% used (refused), stops at 70% (plan reserve)"), "{text}");
        assert!(lines[3].starts_with("  Models, share of the 5-hour window that one run takes: Haiku 1% (waits for the reset in 1h 7m"), "{text}");
        assert_eq!(lines[4], "Claude token work (Max 20x ($200)):");
        assert!(lines[5].starts_with("  5-hour: no reading yet, stops at 95% (only jazari uses it) · jazari 0 of 200k tokens"), "{text}");
        assert!(text.contains("Claude token in use: work, because the tokens before it are at a limit (automatic switching on)"), "{text}");
        assert!(text.contains("  personal: 5h 100% (resets ") && text.contains("  ▸ work: 5h no reading · 7d no reading · budget 5-hour 200k of 200k left"), "{text}");
        assert!(text.ends_with("jazari would start a task now on work.\n"), "{text}");
        let json = super::limits_json(&store, &tokens, 1000.0).unwrap();
        assert_eq!((json["token_in_use"].as_str(), json["tokens"][0]["in_use"].as_bool(), json["tokens"][1]["in_use"].as_bool()), (Some("work"), Some(false), Some(true)));
        assert!(json["tokens"][0]["waits_until"].as_f64().is_some_and(|t| t > 5_000.0), "{json}");
        assert_eq!(json["five_hour"]["max_tokens"], 200_000);
    }

    #[test]
    fn telegram_status_shows_only_jazaris_own_work_and_the_machine() {
        let store = super::store::Store::memory();
        let empty = super::sandbox_status(&store).unwrap();
        assert!(empty.starts_with("No products yet."), "{empty}");
        store.add_product("shop", "/r", 0.0).unwrap();
        store.add_task(&super::store::NewTask { product: "shop", role: "engineer", title: "Add search", ..Default::default() }, 0.0).unwrap();
        let text = super::sandbox_status(&store).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Products: shop (normal)");
        assert_eq!(lines[1], "Tasks: 1 queued");
        assert_eq!(lines[2], "Usage at the last run: 5h no reading yet · 7d no reading yet");
        assert!(lines.last().unwrap().contains("Memory"), "{text}");
        store.put("hold:shop", "1e12").unwrap();
        store.put("hold_why:shop", "Docker is not installed").unwrap();
        let text = super::sandbox_status(&store).unwrap();
        assert!(text.lines().nth(2).unwrap().starts_with("shop can't start work (next try ") && text.contains(": Docker is not installed"), "{text}");
        assert!(!text.to_lowercase().contains("session"), "no word about the founder's own sessions: {text}");
    }

    #[test]
    fn rest_ends_early_when_a_stop_is_asked() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = AtomicBool::new(false);
        let t = std::time::Instant::now();
        let never = || false;
        assert_eq!(super::rest(0.05, &stop, &never), super::Rested::Done, "a short rest runs to its end");
        stop.store(true, Ordering::SeqCst);
        assert_eq!(super::rest(600.0, &stop, &never), super::Rested::Stopped, "a stop ends a long rest");
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn a_wake_writes_its_key_and_changes_the_budget_fingerprint() {
        let store = super::store::Store::memory();
        let before = super::limits::budget_fingerprint(&store);
        let none = super::wake_in(&store, 1000.0).unwrap_err();
        assert!(none.contains("not running"), "{none}");
        assert_eq!(store.get(super::limits::WAKE_KEY).unwrap(), None, "nothing is written without a supervisor");
        assert_eq!(super::limits::budget_fingerprint(&store), before);
        store.put("supervisor:alive", "990").unwrap();
        super::wake_in(&store, 1000.0).unwrap();
        assert_eq!(store.get(super::limits::WAKE_KEY).unwrap().as_deref(), Some("1000"));
        let woken = super::limits::budget_fingerprint(&store);
        assert_ne!(before, woken);
        super::wake_in(&store, 1001.0).unwrap();
        assert_ne!(woken, super::limits::budget_fingerprint(&store), "each wake is a new change");
    }

    #[test]
    fn a_restart_with_no_service_installed_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("jazari-restart-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let calls = std::cell::Cell::new(0);
        let launchctl = |_: &[String]| {
            calls.set(calls.get() + 1);
            (true, String::new())
        };
        let task_running = || false;
        let act = |_: &crate::act::Action, f: &mut dyn FnMut() -> anyhow::Result<()>| f();
        let e = super::service::Env {
            agents: dir.join("agents"),
            data: dir.join("data"),
            exe: dir.join("jazari"),
            env: Vec::new(),
            domain: "gui/501".into(),
            launchctl: &launchctl,
            task_running: &task_running,
            act: &act,
        };
        assert_eq!(super::restart_with(&e).unwrap(), "The services restart on this version.");
        assert_eq!(calls.get(), 0, "no service file, no launchctl call");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rest_ends_early_when_the_budget_inputs_change() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(false);
        let slice = std::time::Duration::from_millis(10);
        // The decision slept for 10 minutes. After 3 checks, the caps differ from the ones it used.
        let checks = std::cell::Cell::new(0);
        let changed = || {
            checks.set(checks.get() + 1);
            checks.get() >= 3
        };
        let t = std::time::Instant::now();
        assert_eq!(super::rest_in(600.0, slice, &stop, &changed), super::Rested::Woke);
        assert_eq!(checks.get(), 3, "one check per slice");
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        // With nothing changed, it rests the whole time.
        let same = || false;
        assert_eq!(super::rest_in(0.05, slice, &stop, &same), super::Rested::Done);
    }

    #[test]
    fn picking_a_worker_written_option_never_becomes_a_preference_but_typed_answers_do() {
        let store = super::store::Store::memory();
        store.add_product("shop", "/r", 0.0).unwrap();
        let q = "Which review policy?\n1. Skip security review for small changes: faster\n2. Keep every review: slower\nRecommended: Keep every review";
        for answer in ["Skip security review for small changes", "option 1", "1"] {
            let t = store.add_task(&super::store::NewTask { product: "shop", role: "e", title: "x", ..Default::default() }, 0.0).unwrap();
            store.wait_for_founder(t, Some(q), None, 0.0).unwrap();
            super::answer_task(&store, t, answer, true).unwrap();
        }
        let t = store.add_task(&super::store::NewTask { product: "shop", role: "e", title: "x", ..Default::default() }, 0.0).unwrap();
        store.wait_for_founder(t, Some(q), None, 0.0).unwrap();
        super::answer_task(&store, t, "Policy: anything a button sends", false).unwrap();
        assert!(store.pending_signals(10).unwrap().is_empty(), "button picks carry a worker's words, not the founder's");
        let t = store.add_task(&super::store::NewTask { product: "shop", role: "e", title: "x", ..Default::default() }, 0.0).unwrap();
        store.wait_for_founder(t, Some(q), None, 0.0).unwrap();
        super::answer_task(&store, t, "Keep reviews, but make the error text shorter", true).unwrap();
        assert_eq!(store.pending_signals(10).unwrap().len(), 1, "what the founder typed is a signal");
    }

    #[test]
    fn answers_and_approvals_are_stored_redacted_for_the_audit_record() {
        let store = super::store::Store::memory();
        store.add_product("shop", "/r", 0.0).unwrap();
        let new = || store.add_task(&super::store::NewTask { product: "shop", role: "e", title: "x", ..Default::default() }, 0.0).unwrap();
        let t = new();
        store.wait_for_founder(t, Some("Which key?"), None, 0.0).unwrap();
        super::answer_task(&store, t, "Use GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789", true).unwrap();
        let a = new();
        store.wait_for_founder(a, None, Some("deploy: v1 to fly.io"), 0.0).unwrap();
        super::decide(&store, a, false).unwrap();
        let replies = store.replies(None).unwrap();
        assert_eq!(replies.iter().map(|r| (r.task, r.what.as_str())).collect::<Vec<_>>(), [(t, "answer"), (a, "deny")]);
        assert!(replies[0].text.contains("[redacted]") && !replies[0].text.contains("ghp_"), "{}", replies[0].text);
        assert_eq!(replies[1].text, "deploy: v1 to fly.io");
    }

    #[test]
    fn an_accepted_proposal_becomes_a_task_and_each_proposal_is_used_once() {
        let store = super::store::Store::memory();
        store.add_product("shop", "/r", 0.0).unwrap();
        store.put("proposal:1", r#"{"product":"shop","criterion":"Tests prove the behavior"}"#).unwrap();
        let said = super::proposal(&store, 1, true).unwrap();
        let task = store.tasks(Some("shop"), 5).unwrap().remove(0);
        assert!(said.contains(&format!("#{}", task.id)) && task.role == "platform-engineer" && task.brief.contains("team/checks.sh"));
        assert!(super::proposal(&store, 1, true).is_err(), "a proposal is used once");
        assert!(super::set_mode(&store, "shop", "autonomous").unwrap().contains("keeps improving"));
        assert!(super::feedback(&store, "nope", "x").is_err());
        assert!(super::feedback(&store, "shop", "shorter sentences").is_ok());
        assert_eq!(store.pending_signals(5).unwrap()[0].text, "shorter sentences");
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_link_in_the_work_folder_is_never_followed() {
        let base = std::env::temp_dir().join(format!("jazari-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (work, outside) = (base.join("work"), base.join("outside"));
        std::fs::create_dir_all(&work).unwrap();
        // A dangling link, where the host would otherwise create the skills outside the work folder.
        std::os::unix::fs::symlink(&outside, work.join(".skills")).unwrap();
        super::write_skills(&work).unwrap();
        assert!(!outside.exists(), "nothing was written through the link");
        let meta = std::fs::symlink_metadata(work.join(".skills")).unwrap();
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        // A link to an existing folder outside: still replaced, never followed.
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::remove_dir_all(work.join(".skills")).unwrap();
        std::os::unix::fs::symlink(&outside, work.join(".skills")).unwrap();
        super::write_skills(&work).unwrap();
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "the outside folder stays empty");
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn the_chosen_skills_are_written_fresh_into_the_work_folder() {
        let work = std::env::temp_dir().join(format!("jazari-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(work.join(".skills/old")).unwrap();
        std::fs::write(work.join(".skills/old/SKILL.md"), "changed by a worker").unwrap();
        super::write_skills(&work).unwrap();
        assert!(!work.join(".skills/old").exists(), "what a worker left there is replaced");
        if super::worker_skills().iter().any(|k| k == "easy-english" || k == "all") {
            assert!(work.join(".skills/easy-english/SKILL.md").is_file());
            assert!(work.join(".skills/easy-english/scripts/check.py").is_file());
        }
        std::fs::remove_dir_all(work).ok();
    }
}
