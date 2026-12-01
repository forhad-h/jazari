//! The build commands that the shell and Telegram share: one table with each command's name,
//! arguments, summary, example and scope, the parser, the help and the handler.
//!
//! A command that takes a product reads its first word. When that word is the exact name of a
//! product, it is the product. Otherwise the current product is used (`/use`). Every reply to
//! such a command starts with the product's name in brackets, so a wrong guess is easy to see.

use super::classify::{self, Held, Kind, Verdict};
use super::{cadence, discuss, limits, store};

/// Where a command can run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    /// In the terminal and in Telegram.
    Both,
    /// Only at the computer: it reaches the Mac's files, the founder's own usage, the reports, or
    /// how every role works.
    Terminal,
    /// Only in the build shell.
    Shell,
}

/// Where a command came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Telegram,
    /// The build shell or `jazari build <command>`.
    Terminal,
}

/// One row of the command table.
pub struct Spec {
    pub name: &'static str,
    pub args: &'static str,
    pub summary: &'static str,
    pub example: &'static str,
    pub scope: Scope,
    pub group: &'static str,
}

const fn spec(name: &'static str, args: &'static str, summary: &'static str, example: &'static str, scope: Scope, group: &'static str) -> Spec {
    Spec { name, args, summary, example, scope, group }
}

/// Every command, in the order that `/help all` lists them.
pub const SPECS: &[Spec] = &[
    spec("help", "[topic]", "the commands, or a guide: new, existing, answer, feedback, status", "/help new", Scope::Both, "Start"),
    spec("status", "", "products, tasks, usage, and the machine's disk and memory", "/status", Scope::Both, "Start"),
    spec("products", "", "list the products, and show which one is current", "/products", Scope::Both, "Start"),
    spec("use", "<product>", "choose the product that commands use when you don't name one", "/use shop", Scope::Both, "Start"),
    spec("new", "<name> <idea>", "start a new product from an idea", "/new notes A private notes app", Scope::Both, "Start"),
    spec("add", "<name> <repo folder>", "add a git repo that you already have as a product", "/add shop ~/code/shop", Scope::Terminal, "Start"),
    spec("idea", "[product] <idea>", "give a product a new idea to plan", "/idea Add gift cards", Scope::Both, "Start"),
    spec("task", "[product] <title>", "queue one task for a product", "/task Add rate limiting to login", Scope::Both, "Start"),
    spec("run", "[job] [product]", "run a scheduled job now, such as red-team; alone, list the jobs", "/run red-team", Scope::Both, "Start"),
    spec("answer", "<task> <answer>", "answer a question from the team", "/answer 39 Stripe", Scope::Both, "Decide"),
    spec("approve", "<task>", "approve a deploy, a spend or a contact", "/approve 14", Scope::Both, "Decide"),
    spec("deny", "<task>", "deny a deploy, a spend or a contact", "/deny 14", Scope::Both, "Decide"),
    spec("accept", "<proposal>", "accept a proposal: a new check, or a change from the team retro", "/accept 3", Scope::Both, "Decide"),
    spec("ignore", "<proposal>", "ignore a proposal", "/ignore 3", Scope::Both, "Decide"),
    spec("tasks", "[product]", "what runs, what waits for you, and what comes next", "/tasks", Scope::Both, "Follow"),
    spec("ask", "<question>", "ask about the work; the answer uses what /status and /tasks show", "/ask why did #40 fail?", Scope::Both, "Follow"),
    spec("discuss", "[product|#task] [text]", "talk a task or a product through, then settle it with a tap", "/discuss #24 why did it fail?", Scope::Both, "Follow"),
    spec("threads", "", "your discussions, newest first; ▸ marks the current one", "/threads", Scope::Both, "Follow"),
    spec("done", "[settled]", "close the current discussion", "/done", Scope::Both, "Follow"),
    spec("messages", "[id]", "your recent messages and what came of each; with an id, its full trail", "/messages 41", Scope::Both, "Follow"),
    spec("limits", "", "the usage, your caps, and whether jazari would start a task now", "/limits", Scope::Both, "Follow"),
    spec("report", "<task>", "what jazari did for a task, and why", "/report 12", Scope::Terminal, "Follow"),
    spec("reports", "[product]", "the task reports, newest first", "/reports", Scope::Terminal, "Follow"),
    spec("team", "", "the roles, how their work fares, and the team retro", "/team", Scope::Terminal, "Follow"),
    spec("feedback", "[product|all] <text>", "tell the team how you like the work", "/feedback Keep the screen text short", Scope::Both, "Preferences"),
    spec("prefer", "[product|all] <area> <rule>", "set a preference at once", "/prefer all design Primary buttons are green", Scope::Both, "Preferences"),
    spec("prefs", "", "what jazari learned about how you like the work", "/prefs", Scope::Both, "Preferences"),
    spec("forget", "<id>", "drop a preference", "/forget 4", Scope::Both, "Preferences"),
    spec("mode", "[product] normal|autonomous", "stop after your tasks, or keep improving the product", "/mode autonomous", Scope::Both, "Settings"),
    spec("autoanswer", "[product] on|off", "let jazari answer routine questions, or send each one to you", "/autoanswer off", Scope::Both, "Settings"),
    spec("ci", "[product] on|off", "run the product's GitHub CI on each task branch before it merges; on only at your computer", "/ci on", Scope::Both, "Settings"),
    spec("pause", "[30m|2h|1d]", "start no new task; a running task finishes", "/pause 2h", Scope::Both, "Settings"),
    spec("resume", "", "start tasks again after /pause", "/resume", Scope::Both, "Settings"),
    spec("plan", "[pro|max5|max20]", "show your Claude plan; set it at your computer", "/plan", Scope::Both, "Settings"),
    spec("quit", "", "leave the build shell after the running task finishes", "/quit", Scope::Shell, "Settings"),
];

/// The command table row for a name.
pub fn find(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.name == name)
}

/// The reply to `/tell` and `/stop` in Telegram.
pub const HOST_ONLY: &str = "Sessions you started yourself can only be controlled at your computer, from the jazari dashboard.";

/// What the parser knows: the product names and the current product.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub products: Vec<String>,
    pub current: Option<String>,
}

impl Ctx {
    fn is_product(&self, word: &str) -> bool {
        self.products.iter().any(|p| p == word)
    }

    /// The reply when a command needs a product and none is current.
    fn which_product(&self) -> String {
        if self.products.is_empty() {
            "There are no products yet. Send /new <name> <idea> to start one.".into()
        } else {
            format!("Which product? You have: {}. Name it first, as in /idea {} <idea>, or send /use <product>.", self.products.join(", "), self.products[0])
        }
    }
}

/// What `/discuss` is about.
#[derive(Clone, Debug, PartialEq)]
pub enum About {
    /// The open discussion, or a new one about the current product.
    Current,
    /// The whole product.
    Product(String),
    Task(i64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help(Option<String>),
    Status,
    Products,
    Use(String),
    New { name: String, idea: String },
    Add { name: String, repo: String },
    Idea { product: String, text: String },
    Task { product: String, title: String },
    /// `/run` alone: the scheduled jobs.
    Jobs,
    /// `/run <job> [product]`: queue a scheduled job now. `job` is a key of [`cadence::JOBS`].
    RunJob { product: String, job: String },
    Tasks(Option<String>),
    Answer { task: i64, text: String },
    Decide { task: i64, approve: bool },
    Proposal { id: i64, accept: bool },
    Feedback { product: String, text: String },
    Prefer { product: String, area: String, rule: String },
    Prefs,
    Forget(i64),
    Mode { product: String, mode: String },
    AutoAnswer { product: String, on: bool },
    /// CI on GitHub for a product's task branches.
    Ci { product: String, on: bool },
    Pause(Option<String>),
    Resume,
    Limits,
    /// The founder's messages in the ledger, or one message's trail.
    Messages(Option<i64>),
    Plan(Option<String>),
    Report(i64),
    Reports(Option<String>),
    Team,
    Ask(String),
    /// `/discuss [product|#task] [text]`: start or go on with a discussion.
    Discuss { about: About, text: Option<String> },
    /// `/threads`: the discussions.
    Threads,
    /// `/done [settled]`: close the current discussion.
    Done { settled: bool },
    /// A tap on a button under a plain message's reply: `key` names the held message, and
    /// `choice` is what to do with it (answer, idea, feedback, question or no).
    Confirm { key: String, choice: String },
    Quit,
    /// `/tell` or `/stop`: they would reach a session that the founder started.
    HostOnly,
    /// A message that is not a command.
    Plain(String),
    /// A command that could not be parsed, with the reply that says why.
    Unknown(String),
}

impl Command {
    /// The command table row this command comes from. The match has no catch-all, so a new
    /// command must name its row.
    pub fn spec(&self) -> Option<&'static Spec> {
        let name = match self {
            Command::Help(_) => "help",
            Command::Status => "status",
            Command::Products => "products",
            Command::Use(_) => "use",
            Command::New { .. } => "new",
            Command::Add { .. } => "add",
            Command::Idea { .. } => "idea",
            Command::Task { .. } => "task",
            Command::Jobs | Command::RunJob { .. } => "run",
            Command::Tasks(_) => "tasks",
            Command::Answer { .. } => "answer",
            Command::Decide { approve: true, .. } => "approve",
            Command::Decide { approve: false, .. } => "deny",
            Command::Proposal { accept: true, .. } => "accept",
            Command::Proposal { accept: false, .. } => "ignore",
            Command::Feedback { .. } => "feedback",
            Command::Prefer { .. } => "prefer",
            Command::Prefs => "prefs",
            Command::Forget(_) => "forget",
            Command::Mode { .. } => "mode",
            Command::AutoAnswer { .. } => "autoanswer",
            Command::Ci { .. } => "ci",
            Command::Pause(_) => "pause",
            Command::Resume => "resume",
            Command::Limits => "limits",
            Command::Messages(_) => "messages",
            Command::Plan(_) => "plan",
            Command::Report(_) => "report",
            Command::Reports(_) => "reports",
            Command::Team => "team",
            Command::Ask(_) => "ask",
            Command::Discuss { .. } => "discuss",
            Command::Threads => "threads",
            Command::Done { .. } => "done",
            Command::Quit => "quit",
            Command::HostOnly | Command::Confirm { .. } | Command::Plain(_) | Command::Unknown(_) => return None,
        };
        find(name)
    }

    /// Where this command can run. Setting the plan changes how much of the founder's own usage
    /// jazari leaves free, so only reading it is allowed from Telegram.
    pub fn scope(&self) -> Scope {
        match self {
            Command::Plan(Some(_)) => Scope::Terminal,
            // Turning CI on lets jazari push task branches with the Mac's GitHub login.
            Command::Ci { on: true, .. } => Scope::Terminal,
            _ => self.spec().map_or(Scope::Both, |s| s.scope),
        }
    }

    /// Whether the shell asks for Touch ID or the Mac password first, like the Build view: every
    /// command that approves, answers or starts work for the founder. A deny only stops something.
    pub fn needs_presence(&self) -> bool {
        matches!(
            self,
            Command::New { .. }
                | Command::Add { .. }
                | Command::Idea { .. }
                | Command::Task { .. }
                | Command::RunJob { .. }
                | Command::Answer { .. }
                | Command::Decide { approve: true, .. }
                | Command::Proposal { accept: true, .. }
                | Command::Mode { .. }
                | Command::AutoAnswer { .. }
                | Command::Ci { .. }
        ) || matches!(self, Command::Confirm { choice, .. } if choice == "answer" || choice == "idea")
    }

    /// The command line for a command that changes what jazari does on its own. A Claude Code
    /// session can type into the shell through a pipe, so the shell runs these commands only
    /// from the keyboard. The command check asks the founder before a session runs this
    /// command line.
    pub fn acting_cli(&self) -> Option<String> {
        match self {
            Command::Pause(None) => Some("jazari build pause".into()),
            Command::Pause(Some(d)) => Some(format!("jazari build pause {d}")),
            Command::Resume => Some("jazari build resume".into()),
            Command::Plan(Some(p)) => Some(format!("jazari build plan {p}")),
            _ => None,
        }
    }

    /// The reason that the Touch ID or password dialog shows: "jazari is trying to <reason>".
    pub fn reason(&self) -> String {
        match self {
            Command::New { name, .. } | Command::Add { name, .. } => format!("start the product {name}"),
            Command::Idea { product, .. } => format!("give {product} a new idea"),
            Command::Task { product, .. } => format!("queue a task for {product}"),
            Command::RunJob { product, job } => format!("run the {job} job for {product}"),
            Command::Answer { task, .. } => format!("answer build task #{task}"),
            Command::Decide { task, .. } => format!("approve the request of build task #{task}"),
            Command::Proposal { id, .. } => format!("accept proposal #{id}"),
            Command::Mode { product, mode } => format!("set {product} to {mode} mode"),
            Command::AutoAnswer { product, .. } => format!("change who answers the questions for {product}"),
            Command::Ci { product, on } => format!("turn CI on GitHub {} for {product}", if *on { "on" } else { "off" }),
            Command::Confirm { choice, .. } if choice == "answer" => "send your answer to a build task".into(),
            Command::Confirm { .. } => "queue your idea".into(),
            _ => "run a build command".into(),
        }
    }
}

/// The usage line of a command, from the table.
fn usage(name: &str) -> Command {
    let s = find(name).expect("a command in the table");
    Command::Unknown(format!("Usage: /{} {}. Example: {}", s.name, s.args, s.example))
}

/// The first word and the rest, trimmed.
fn first_word(s: &str) -> (&str, &str) {
    s.split_once(char::is_whitespace).map_or((s, ""), |(a, b)| (a, b.trim()))
}

/// The product that a command names first, or the current product. `all` counts as a product
/// where `all` is allowed.
fn product_first<'a>(rest: &'a str, ctx: &Ctx, all: bool) -> Result<(String, &'a str), String> {
    let (first, after) = first_word(rest);
    if ctx.is_product(first) || (all && first == "all") {
        return Ok((first.to_string(), after));
    }
    ctx.current.clone().map(|c| (c, rest)).ok_or_else(|| ctx.which_product())
}

fn number(s: &str) -> Option<i64> {
    s.trim().trim_start_matches('#').parse().ok()
}

/// `/idea@MyBot shop add search` → `Idea { product: "shop", text: "add search" }`.
pub fn parse(text: &str, ctx: &Ctx) -> Command {
    let text = text.trim();
    if !text.starts_with('/') {
        return if text.is_empty() { Command::Unknown("Send /help for the commands.".into()) } else { Command::Plain(text.into()) };
    }
    let (head, rest) = first_word(text);
    let name = head.trim_start_matches('/').split('@').next().unwrap_or("").to_ascii_lowercase();
    let arg = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
    let needs_product = |name: &str, f: &dyn Fn(String, &str) -> Option<Command>| match product_first(rest, ctx, false) {
        Ok((p, after)) => f(p, after).unwrap_or_else(|| usage(name)),
        Err(why) if rest.is_empty() => Command::Unknown(format!("{why}\n{}", usage_text(name))),
        Err(why) => Command::Unknown(why),
    };
    match name.as_str() {
        "start" | "help" => Command::Help(arg(rest).map(|t| t.to_ascii_lowercase())),
        "status" => Command::Status,
        "products" => Command::Products,
        "use" => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            [p] => Command::Use(p.to_string()),
            _ => usage("use"),
        },
        "new" => match first_word(rest) {
            (n, idea) if !n.is_empty() && !idea.is_empty() => Command::New { name: n.into(), idea: idea.into() },
            _ => usage("new"),
        },
        "add" => match first_word(rest) {
            (n, repo) if !n.is_empty() && !repo.is_empty() => Command::Add { name: n.into(), repo: repo.into() },
            _ => usage("add"),
        },
        "idea" => needs_product("idea", &|product, t| (!t.is_empty()).then(|| Command::Idea { product, text: t.into() })),
        "task" => needs_product("task", &|product, t| (!t.is_empty()).then(|| Command::Task { product, title: t.into() })),
        "run" => run_job(rest, ctx),
        "tasks" => Command::Tasks(arg(rest)),
        "answer" => match first_word(rest) {
            (id, t) if number(id).is_some() && !t.is_empty() => Command::Answer { task: number(id).unwrap_or_default(), text: t.into() },
            _ => usage("answer"),
        },
        "approve" | "deny" => number(rest).map_or_else(|| usage(&name), |task| Command::Decide { task, approve: name == "approve" }),
        "accept" | "ignore" => number(rest).map_or_else(|| usage(&name), |id| Command::Proposal { id, accept: name == "accept" }),
        "feedback" => {
            // Feedback with no product, and none current, is about all products.
            let (product, t) = product_first(rest, ctx, true).unwrap_or_else(|_| ("all".into(), rest));
            if t.is_empty() { usage("feedback") } else { Command::Feedback { product, text: t.into() } }
        }
        "prefer" => match product_first(rest, ctx, true) {
            Ok((product, after)) => match first_word(after) {
                (area, rule) if !area.is_empty() && !rule.is_empty() => Command::Prefer { product, area: area.to_ascii_lowercase(), rule: rule.into() },
                _ => usage("prefer"),
            },
            Err(why) => Command::Unknown(why),
        },
        "prefs" => Command::Prefs,
        "forget" => number(rest).map_or_else(|| usage("forget"), Command::Forget),
        "mode" => needs_product("mode", &|product, m| {
            let mode = m.to_ascii_lowercase();
            store::MODES.contains(&mode.as_str()).then_some(Command::Mode { product, mode })
        }),
        "autoanswer" | "auto_answer" | "auto-answer" => needs_product("autoanswer", &|product, s| match s.to_ascii_lowercase().as_str() {
            "on" => Some(Command::AutoAnswer { product, on: true }),
            "off" => Some(Command::AutoAnswer { product, on: false }),
            _ => None,
        }),
        "ci" => needs_product("ci", &|product, s| match s.to_ascii_lowercase().as_str() {
            "on" => Some(Command::Ci { product, on: true }),
            "off" => Some(Command::Ci { product, on: false }),
            _ => None,
        }),
        "pause" => Command::Pause(arg(rest)),
        "resume" => Command::Resume,
        "limits" => Command::Limits,
        "messages" | "message" => match rest {
            "" => Command::Messages(None),
            r => r.trim_start_matches(['M', 'm']).parse().map_or_else(|_| usage("messages"), |id| Command::Messages(Some(id))),
        },
        "plan" => Command::Plan(arg(rest).map(|p| p.to_ascii_lowercase())),
        "report" => number(rest).map_or_else(|| usage("report"), Command::Report),
        "reports" => Command::Reports(arg(rest)),
        "team" => Command::Team,
        "ask" if !rest.is_empty() => Command::Ask(rest.into()),
        "ask" => usage("ask"),
        "discuss" => discuss_args(rest, ctx),
        "threads" | "discussions" => Command::Threads,
        "done" => match rest.to_ascii_lowercase().as_str() {
            "" => Command::Done { settled: false },
            "settled" => Command::Done { settled: true },
            _ => usage("done"),
        },
        "confirm" => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            [key, choice] => Command::Confirm { key: key.to_string(), choice: choice.to_ascii_lowercase() },
            _ => Command::Unknown("That button is broken. Send the message again.".into()),
        },
        "quit" | "exit" => Command::Quit,
        "tell" | "stop" => Command::HostOnly,
        _ => Command::Unknown(format!("I don't know {head:?}. Send /help for the commands.")),
    }
}

/// `/discuss`: alone, the current product's discussion. A first word `#24` or `24` names a task,
/// and a first word that is a product's exact name names that product. Any other text goes on in
/// the current discussion.
fn discuss_args(rest: &str, ctx: &Ctx) -> Command {
    let (first, after) = first_word(rest);
    let text = Some(after.to_string()).filter(|t| !t.is_empty());
    if first.starts_with('#') || (!first.is_empty() && first.chars().all(|c| c.is_ascii_digit())) {
        return number(first).map_or_else(|| usage("discuss"), |task| Command::Discuss { about: About::Task(task), text });
    }
    if ctx.is_product(first) {
        return Command::Discuss { about: About::Product(first.into()), text };
    }
    match (rest, &ctx.current) {
        ("", Some(p)) => Command::Discuss { about: About::Product(p.clone()), text: None },
        ("", None) => Command::Unknown(format!("{}\n{}", ctx.which_product(), usage_text("discuss"))),
        _ => Command::Discuss { about: About::Current, text: Some(rest.into()) },
    }
}

/// `/run [job] [product]`. The product may also come first, as in the other commands.
fn run_job(rest: &str, ctx: &Ctx) -> Command {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let (job, product) = match words.as_slice() {
        [] => return Command::Jobs,
        // The documented order first: `/run next docs` is the `next` job on product `docs`.
        [j, p] if cadence::find(j).is_some() && ctx.is_product(p) => (*j, Some(*p)),
        [p, j] if ctx.is_product(p) && cadence::find(j).is_some() => (*j, Some(*p)),
        [j] => (*j, None),
        [j, p] => (*j, Some(*p)),
        _ => return usage("run"),
    };
    let Some(job) = cadence::find(job) else {
        return Command::Unknown(format!("There is no job called {job:?}.\n\n{}", cadence::list()));
    };
    match product {
        Some(p) if ctx.is_product(p) => Command::RunJob { product: p.into(), job: job.key.into() },
        Some(p) => Command::Unknown(format!("There is no product called {p:?}. /products lists them.")),
        None => match &ctx.current {
            Some(p) => Command::RunJob { product: p.clone(), job: job.key.into() },
            None if ctx.products.is_empty() => Command::Unknown(ctx.which_product()),
            None => Command::Unknown(format!("Which product? You have: {}. Send /run {} {}, or /use <product> first.", ctx.products.join(", "), job.key, ctx.products[0])),
        },
    }
}

fn usage_text(name: &str) -> String {
    match usage(name) {
        Command::Unknown(t) => t,
        _ => String::new(),
    }
}

/// What the commands do to jazari, so tests run without a store or a machine.
pub trait Ops {
    /// The product names and the current product, for the parser.
    fn context(&self) -> Ctx;
    fn status(&self) -> anyhow::Result<String>;
    fn products(&self) -> anyhow::Result<String>;
    fn use_product(&self, product: &str) -> anyhow::Result<String>;
    fn pause(&self, duration: Option<&str>) -> anyhow::Result<String>;
    fn resume(&self) -> anyhow::Result<String>;
    fn idea(&self, product: &str, text: &str) -> anyhow::Result<String>;
    fn new_product(&self, name: &str, idea: &str) -> anyhow::Result<String>;
    fn add_product(&self, name: &str, repo: &str) -> anyhow::Result<String>;
    fn task(&self, product: &str, title: &str) -> anyhow::Result<String>;
    /// Queues the scheduled job `job` (a key of [`cadence::JOBS`]) now.
    fn run_job(&self, product: &str, job: &str) -> anyhow::Result<String>;
    fn tasks(&self, product: Option<&str>) -> anyhow::Result<String>;
    /// `tapped`: the answer came from a button, so its words are an option that a worker wrote.
    fn answer(&self, task: i64, text: &str, tapped: bool) -> anyhow::Result<String>;
    fn decide(&self, task: i64, approve: bool) -> anyhow::Result<String>;
    fn proposal(&self, id: i64, accept: bool) -> anyhow::Result<String>;
    fn feedback(&self, product: &str, text: &str) -> anyhow::Result<String>;
    fn prefer(&self, product: &str, area: &str, rule: &str) -> anyhow::Result<String>;
    fn prefs(&self) -> anyhow::Result<String>;
    fn forget(&self, id: i64) -> anyhow::Result<String>;
    fn mode(&self, product: &str, mode: &str) -> anyhow::Result<String>;
    fn auto_answer(&self, product: &str, on: bool) -> anyhow::Result<String>;
    fn ci(&self, product: &str, on: bool) -> anyhow::Result<String>;
    fn limits(&self) -> anyhow::Result<String>;
    /// The newest messages with what came of each, or the trail of message `id`.
    fn messages(&self, id: Option<i64>) -> anyhow::Result<String>;
    fn plan(&self, plan: Option<&str>) -> anyhow::Result<String>;
    fn report(&self, task: i64) -> anyhow::Result<String>;
    fn reports(&self, product: Option<&str>) -> anyhow::Result<String>;
    fn team(&self) -> anyhow::Result<String>;
    /// Sorts a plain message with one model call; `question` forces a question (`/ask`).
    fn sort(&self, text: &str, question: bool) -> Verdict;
    /// Keeps a message until the founder taps, and returns its key.
    fn hold(&self, held: &Held) -> anyhow::Result<String>;
    /// Takes a held message, once, while it is fresh.
    fn take(&self, key: &str) -> anyhow::Result<Option<Held>>;
    /// Starts or goes on with a discussion. With `text`, one model call answers it. Returns the
    /// reply and the ways to settle as buttons (label, command).
    fn discuss(&self, about: &About, text: Option<&str>) -> anyhow::Result<(String, Vec<(String, String)>)>;
    /// The discussions, newest first.
    fn threads(&self) -> anyhow::Result<String>;
    /// Closes the current discussion, as settled or only closed.
    fn close_thread(&self, settled: bool) -> anyhow::Result<String>;
    /// After a settle command ran: marks the open discussion that offered it as settled, and
    /// returns its id.
    fn settled_by(&self, cmd: &Command) -> Option<i64>;
}

/// A reply, with buttons that each send a command (label, command). The shell shows the buttons
/// as numbered choices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub buttons: Vec<(String, String)>,
    /// The command was refused or failed. The text says why.
    pub failed: bool,
}

impl From<String> for Reply {
    fn from(text: String) -> Self {
        Reply { text, ..Default::default() }
    }
}

/// A failed command's reply is shown like any other, and marked as failed.
impl From<Result<String, String>> for Reply {
    fn from(r: Result<String, String>) -> Self {
        match r {
            Ok(text) => text.into(),
            Err(text) => Reply { text, failed: true, ..Default::default() },
        }
    }
}

/// Runs one command from the command line. `Err` holds the reply when the command was refused or
/// failed, so the caller can exit with an error.
pub fn execute_checked(cmd: Command, ops: &dyn Ops) -> Result<String, String> {
    match cmd {
        Command::Plain(_) | Command::Confirm { .. } => Ok(reply(cmd, Surface::Terminal, ops, false).text),
        cmd => run(cmd, Surface::Terminal, ops, false),
    }
}

/// Runs one command and returns the reply with its buttons. `tapped` says that it came from a
/// button, not from the founder's typing. A command that only the terminal may run is refused in
/// Telegram.
pub fn reply(cmd: Command, surface: Surface, ops: &dyn Ops, tapped: bool) -> Reply {
    match cmd {
        Command::Plain(text) => plain(&text, ops),
        Command::Confirm { key, choice } => confirm(&key, &choice, ops),
        // It runs everywhere (Scope::Both), so it needs no Telegram check from `run`.
        Command::Discuss { about, text } => discussion(&about, text.as_deref(), ops),
        cmd => run(cmd, surface, ops, tapped).into(),
    }
}

/// The reply to `/discuss`, with the ways to settle as buttons.
fn discussion(about: &About, text: Option<&str>, ops: &dyn Ops) -> Reply {
    match ops.discuss(about, text) {
        Ok((text, buttons)) => Reply { text, buttons, failed: false },
        Err(e) => Err::<String, String>(format!("Couldn't: {e}")).into(),
    }
}

/// Runs a command that is not a plain message. `Err` holds the reply when the command was
/// refused or failed.
fn run(cmd: Command, surface: Surface, ops: &dyn Ops, tapped: bool) -> Result<String, String> {
    if surface == Surface::Telegram {
        match (&cmd, cmd.scope()) {
            (Command::HostOnly, _) => return Err(HOST_ONLY.into()),
            (Command::Plan(Some(_)), _) => return Err("You can set the plan only at your computer: type /plan <plan> in the build shell (`jazari build`).".into()),
            (Command::Ci { on: true, .. }, _) => return Err("You can turn CI on GitHub on only at your computer: type /ci <product> on in the build shell (`jazari build`). /ci <product> off works here.".into()),
            (_, Scope::Shell) => return Err(format!("/{} works only in the build shell at your computer.", cmd.spec().map_or("", |s| s.name))),
            (_, Scope::Terminal) => {
                return Err(format!("/{} works only at your computer: type it in the build shell, which `jazari build` opens.", cmd.spec().map_or("", |s| s.name)));
            }
            _ => {}
        }
    }
    // A settle command that a discussion offered settles that discussion once it ran.
    let settling = discuss::settles(&cmd).then(|| cmd.clone());
    // Replies about one product name it first, so a wrong guess of the product is easy to see.
    let out = match cmd {
        Command::Help(topic) => Ok(help(topic.as_deref(), surface)),
        Command::Status => done(ops.status()),
        Command::Products => done(ops.products()),
        Command::Use(p) => about(&p, ops.use_product(&p)),
        Command::New { name, idea } => about(&name, ops.new_product(&name, &idea)),
        Command::Add { name, repo } => about(&name, ops.add_product(&name, &repo)),
        Command::Idea { product, text } => about(&product, ops.idea(&product, &text)),
        Command::Task { product, title } => about(&product, ops.task(&product, &title)),
        Command::Jobs => Ok(cadence::list()),
        Command::RunJob { product, job } => about(&product, ops.run_job(&product, &job)),
        Command::Tasks(p) => done(ops.tasks(p.as_deref())),
        Command::Answer { task, text } => done(ops.answer(task, &text, tapped)),
        Command::Decide { task, approve } => done(ops.decide(task, approve)),
        Command::Proposal { id, accept } => done(ops.proposal(id, accept)),
        Command::Feedback { product, text } => about(&product, ops.feedback(&product, &text)),
        Command::Prefer { product, area, rule } => about(&product, ops.prefer(&product, &area, &rule)),
        Command::Prefs => done(ops.prefs()),
        Command::Forget(id) => done(ops.forget(id)),
        Command::Mode { product, mode } => about(&product, ops.mode(&product, &mode)),
        Command::AutoAnswer { product, on } => about(&product, ops.auto_answer(&product, on)),
        Command::Ci { product, on } => about(&product, ops.ci(&product, on)),
        Command::Pause(d) => done(ops.pause(d.as_deref())),
        Command::Resume => done(ops.resume()),
        Command::Limits => done(ops.limits()),
        Command::Messages(id) => done(ops.messages(id)),
        Command::Plan(p) => done(ops.plan(p.as_deref())),
        Command::Report(task) => done(ops.report(task)),
        Command::Reports(p) => done(ops.reports(p.as_deref())),
        Command::Team => done(ops.team()),
        Command::Ask(q) => Ok(answer_of(ops.sort(&q, true))),
        Command::Discuss { about, text } => {
            // Without buttons, the ways to settle are listed as the commands that run them.
            let r = discussion(&about, text.as_deref(), ops);
            let ways: Vec<String> = r.buttons.iter().map(|(label, cmd)| format!("  {cmd} – {label}")).collect();
            match (r.failed, ways.is_empty()) {
                (true, _) => Err(r.text),
                (false, true) => Ok(r.text),
                (false, false) => Ok(format!("{}\nWays to settle:\n{}", r.text, ways.join("\n"))),
            }
        }
        Command::Threads => done(ops.threads()),
        Command::Done { settled } => done(ops.close_thread(settled)),
        Command::Quit => Ok("Type /quit in the build shell to leave it.".into()),
        Command::HostOnly => Err("To send a message to a session that you started, use `jazari watch tell`. To stop it, use the jazari dashboard.".into()),
        Command::Plain(_) | Command::Confirm { .. } => Ok(reply(cmd, surface, ops, tapped).text),
        Command::Unknown(why) => Err(why),
    };
    // Only a command that worked settles anything.
    out.map(|text| match settling.and_then(|c| ops.settled_by(&c)) {
        Some(id) => format!("{text}\nThis settles discussion {id}."),
        None => text,
    })
}

fn answer_of(v: Verdict) -> String {
    if v.kind == Kind::Question { v.answer } else { "Sorry, I couldn't answer that now. /status and /tasks show the work.".into() }
}

fn done(r: anyhow::Result<String>) -> Result<String, String> {
    r.map_err(|e| format!("Couldn't: {e}"))
}

fn about(p: &str, r: anyhow::Result<String>) -> Result<String, String> {
    done(r.map(|s| format!("[{p}] {s}")))
}

/// A plain message: a command word without its slash gets a hint; everything else is sorted by
/// one model call. Only feedback is stored at once. An answer or an idea waits for a tap, and so
/// does a message that the model could not sort.
fn plain(text: &str, ops: &dyn Ops) -> Reply {
    if let Some(hint) = classify::bare_command(text) {
        return hint.into();
    }
    let v = ops.sort(text, false);
    let current = ops.context().current;
    let product = v.product.clone().or(current);
    let held = |task: Option<i64>| ops.hold(&Held { text: text.into(), product: product.clone(), task, at: crate::now() });
    let ask = |question: String, buttons: [(&str, &str); 2]| match held(v.task) {
        Ok(key) => Reply { text: question, buttons: buttons.iter().map(|(label, choice)| (label.to_string(), format!("/confirm {key} {choice}"))).collect(), failed: false },
        Err(e) => Err::<String, String>(format!("Couldn't: {e}")).into(),
    };
    match (v.kind, &product, v.task) {
        (Kind::Feedback, p, _) => {
            let p = p.clone().unwrap_or_else(|| "all".into());
            about(&p, ops.feedback(&p, text)).into()
        }
        (Kind::Question, ..) => v.answer.into(),
        (Kind::Answer, _, Some(task)) => ask(format!("Is this your answer to task #{task}?"), [("Yes, send it", "answer"), ("No", "no")]),
        (Kind::Idea, Some(p), _) => ask(format!("[{p}] Queue this as an idea for {p}?"), [("Queue it", "idea"), ("No", "no")]),
        (Kind::Idea, None, _) => format!("This sounds like an idea. Send /idea <product> {text}").into(),
        _ => ask("I'm not sure what you mean. Is this feedback or a question?".into(), [("It is feedback", "feedback"), ("It is a question", "question")]),
    }
}

/// A tap on a button under a plain message's reply.
fn confirm(key: &str, choice: &str, ops: &dyn Ops) -> Reply {
    let held = match ops.take(key) {
        Ok(Some(h)) => h,
        Ok(None) => return "That choice is too old or was already used. Send the message again.".to_string().into(),
        Err(e) => return Err::<String, String>(format!("Couldn't: {e}")).into(),
    };
    match (choice, held.task, held.product.as_deref()) {
        ("no", ..) => "OK. Nothing was sent.".to_string().into(),
        // The founder's own words, confirmed with a tap: a typed answer, so it can teach a preference.
        ("answer", Some(task), _) => done(ops.answer(task, &held.text, false)).into(),
        ("idea", _, Some(p)) => about(p, ops.idea(p, &held.text)).into(),
        ("feedback", _, p) => {
            let p = p.unwrap_or("all");
            about(p, ops.feedback(p, &held.text)).into()
        }
        ("question", ..) => answer_of(ops.sort(&held.text, true)).into(),
        _ => "That button is broken. Send the message again.".to_string().into(),
    }
}

// ---------- help ----------

const OVERVIEW: &str = "jazari builds products with a team of AI roles. It asks you only for decisions.

Start here:
/new <name> <idea> – start a new product from an idea
/status – what the team is doing, and what waits for you
/answer <task> <answer> – answer a question from the team
/feedback <text> – tell the team how you like the work
/products, /use <product> – list the products, and choose the one you work on

Guides: /help new · /help existing · /help answer · /help feedback · /help status · /help discuss
All commands: /help all";

const PLAIN: &str = "You can also write a normal message. jazari records feedback and answers questions. An idea or an answer waits for your tap.";

const GUIDE_NEW: &str = "Start a new product:
1. Send /new notes A private, end-to-end encrypted notes app.
2. jazari makes a git repo for notes and queues a planning task for the Chief of Staff.
3. The Chief of Staff writes the vision, the roadmap, the architecture decision and the threat model in the product's team/ folder. Then it queues the first tasks.
4. The tasks run one after the other. A task that builds on another one starts after that task is merged.
5. jazari writes to you only when it needs a decision. Send /status to see the progress.
6. To keep improving the product after your tasks are done, send /mode autonomous.";

const GUIDE_EXISTING: &str = "Add a repo that you already have:
1. At your computer, type /add shop ~/code/shop in the build shell, or run `jazari build product add shop ~/code/shop`. The folder must be a git repo.
2. Send /idea shop <what to build next>. The Chief of Staff reads the repo first, then plans the work.
3. jazari never switches your checkout and never pushes. Work is merged into your repo only after it passes the checks and the reviews.";

const GUIDE_ANSWER: &str = "Answer a question from the team:
1. A question comes as a card with buttons. Tap an option.
2. To answer in your own words, send /answer 39 <your answer>.
3. A deploy, a spend or contact with real users needs /approve 39 or /deny 39. The buttons do the same.
4. To choose against a hard-line warning, send /answer 39 override: <your reason>.";

const GUIDE_FEEDBACK: &str = "Tell the team how you like the work:
1. Write a normal message, such as \"keep the screen text short\", or send /feedback <text>.
2. jazari learns a rule after you say it a few times, and sooner when you say \"always\" or \"never\".
3. /prefer all copy Keep the screen text short makes it a rule at once.
4. /prefs lists the rules. /forget 4 drops rule 4.";

const GUIDE_STATUS: &str = "Check the work and the limits:
1. /status: the products, the tasks, the usage at the last run, and the machine's disk and memory.
2. /tasks: what runs, what waits for you, and what comes next.
3. /limits: the 5-hour and 7-day usage, and whether jazari would start a task now.
4. /ask <question> answers from the same data, for example /ask why did #40 fail?
5. /pause 2h starts no new task for 2 hours. /resume starts tasks again. A running task finishes.";

const GUIDE_DISCUSS: &str = "Talk something through, then decide:
1. /discuss #24 starts a discussion about task 24, for example about its question. /discuss alone starts one about the current product.
2. /discuss <text> asks jazari in the current discussion. Ask again until it is clear.
3. When you seem ready, jazari offers up to 3 ways to settle it as buttons: answer the task, add an idea or a task, or save feedback or a preference. A button runs like a typed command and settles the discussion.
4. /threads lists the discussions. /done closes the current one, and /done settled marks it as decided.
A discussion never approves a deploy, a spend or a contact. Use /approve for that.";

/// The help: the overview, a guide, or every command (`all`).
pub fn help(topic: Option<&str>, surface: Surface) -> String {
    let guide = match topic.map(|t| t.trim_start_matches('/')) {
        None => None,
        Some("new") => Some(GUIDE_NEW),
        Some("existing" | "add") => Some(GUIDE_EXISTING),
        Some("answer") => Some(GUIDE_ANSWER),
        Some("feedback") => Some(GUIDE_FEEDBACK),
        Some("status") => Some(GUIDE_STATUS),
        Some("discuss" | "discussions") => Some(GUIDE_DISCUSS),
        Some("all") => return all_commands(surface),
        Some(other) => return format!("There is no guide called {other:?}.\n\n{OVERVIEW}\n{PLAIN}"),
    };
    guide.map_or_else(|| format!("{OVERVIEW}\n{PLAIN}"), String::from)
}

fn line(s: &Spec) -> String {
    let head = if s.args.is_empty() { format!("/{}", s.name) } else { format!("/{} {}", s.name, s.args) };
    format!("{head} – {}", s.summary)
}

/// Every command by group. Telegram lists the commands for the computer separately, so the
/// founder knows that they exist and where they run.
fn all_commands(surface: Surface) -> String {
    let here = |s: &Spec| match surface {
        Surface::Telegram => s.scope == Scope::Both,
        Surface::Terminal => true,
    };
    let mut out = Vec::new();
    let mut group = "";
    for s in SPECS.iter().filter(|s| here(s)) {
        if s.group != group {
            group = s.group;
            out.push(format!("\n{group}:"));
        }
        out.push(line(s));
    }
    if surface == Surface::Telegram {
        out.push("\nAt your computer only, in the build shell (`jazari build`):".into());
        out.extend(SPECS.iter().filter(|s| s.scope == Scope::Terminal).map(line));
        out.push("/plan <plan> – set your Claude plan".into());
        out.push(format!("\n{HOST_ONLY}"));
    } else {
        out.push("\nSetup and team checks stay on the command line: `jazari build --help`.".into());
    }
    out.push(PLAIN.into());
    out.join("\n").trim_start().to_string()
}

/// The commands for Telegram's command menu (`setMyCommands`): every command that runs there.
pub fn telegram_menu() -> Vec<(&'static str, &'static str)> {
    SPECS.iter().filter(|s| s.scope == Scope::Both).map(|s| (s.name, s.summary)).collect()
}

// ---------- the real machine ----------

/// The current product: the one chosen with `/use` or the newest product made, or the only
/// product.
pub(crate) fn current_product(store: &store::Store) -> Option<String> {
    let products = store.products().ok()?;
    let chosen = store.get(CURRENT).ok().flatten();
    chosen.filter(|c| products.iter().any(|p| &p.name == c)).or_else(|| (products.len() == 1).then(|| products[0].name.clone()))
}

/// The store key of the current product.
pub(crate) const CURRENT: &str = "current_product";

/// jazari's products and tasks, its pause, and the machine's health.
#[derive(Default)]
pub struct Machine {
    /// The product that commands use when they name none, in place of the stored current
    /// product. The Build view sets it to the product selected there. Only `/use` changes the
    /// stored one.
    pub current: Option<String>,
}

impl Ops for Machine {
    fn context(&self) -> Ctx {
        let Ok(store) = super::open() else { return Ctx::default() };
        let products: Vec<String> = store.products().map(|p| p.into_iter().map(|p| p.name).collect()).unwrap_or_default();
        let current = self.current.clone().filter(|c| products.contains(c)).or_else(|| current_product(&store));
        Ctx { products, current }
    }

    fn status(&self) -> anyhow::Result<String> {
        super::sandbox_status(&super::open()?)
    }

    fn products(&self) -> anyhow::Result<String> {
        let store = super::open()?;
        let products = store.products()?;
        if products.is_empty() {
            return Ok("There are no products yet. Send /new <name> <idea> to start one.".into());
        }
        let current = current_product(&store);
        let mut out: Vec<String> = products
            .iter()
            .map(|p| {
                let ci = if store.ci_on(&p.name).unwrap_or(false) { ", CI on GitHub" } else { "" };
                format!("{}{} ({}{ci})", if current.as_deref() == Some(&p.name) { "▸ " } else { "  " }, p.name, p.mode)
            })
            .collect();
        out.push(match current {
            Some(c) => format!("The current product is {c}. /use <product> changes it."),
            None => "No product is current. /use <product> chooses one.".into(),
        });
        Ok(out.join("\n"))
    }

    fn use_product(&self, product: &str) -> anyhow::Result<String> {
        let store = super::open()?;
        anyhow::ensure!(store.product(product)?.is_some(), "no product called {product}. /products lists them");
        store.put(CURRENT, product)?;
        Ok(format!("{product} is the current product. Commands use it when you don't name a product."))
    }

    fn pause(&self, duration: Option<&str>) -> anyhow::Result<String> {
        let label = crate::act::pause_in(&super::dir(), "jazari.paused", duration)?;
        Ok(format!("Paused product work{label}: the supervisor starts no new task. A task that is running finishes."))
    }

    fn resume(&self) -> anyhow::Result<String> {
        Ok(if crate::act::resume_in(&super::dir(), "jazari.paused")? { "Product work is back on." } else { "Product work wasn't paused." }.into())
    }

    fn idea(&self, product: &str, text: &str) -> anyhow::Result<String> {
        let id = super::queue_idea(&super::open()?, product, text)?;
        Ok(format!("Idea queued as task #{id}: the Chief of Staff turns it into a plan and the first tasks."))
    }

    fn new_product(&self, name: &str, idea: &str) -> anyhow::Result<String> {
        let (repo, id) = super::create_product(&super::open()?, name, idea)?;
        Ok(format!("Created {name} in {}. Task #{id}: the Chief of Staff turns the idea into a plan.", repo.display()))
    }

    fn add_product(&self, name: &str, repo: &str) -> anyhow::Result<String> {
        super::add_product(&super::open()?, name, &super::expand_home(repo))
    }

    fn task(&self, product: &str, title: &str) -> anyhow::Result<String> {
        let id = super::queue_task(&super::open()?, product, title, "engineer", 0, "")?;
        Ok(format!("Queued task #{id}."))
    }

    fn run_job(&self, product: &str, job: &str) -> anyhow::Result<String> {
        let store = super::open()?;
        let job = cadence::find(job).ok_or_else(|| anyhow::anyhow!("no job called {job}. /run lists them"))?;
        let p = store.product(product)?.ok_or_else(|| anyhow::anyhow!("no product called {product}. /products lists them"))?;
        let repo = std::path::Path::new(&p.repo);
        let head = super::git::default_branch(repo).ok().and_then(|b| super::git::head(repo, &b)).unwrap_or_default();
        Ok(match cadence::queue_now(&store, product, job, &head, crate::now())? {
            cadence::Queued::New(id) => format!("Queued task #{id}: {} (role {}). The schedule counts it as run now.", job.title, job.role),
            cadence::Queued::Already(id) => format!("Task #{id} already does this job for {product}: {}. Nothing new was queued.", job.title),
        })
    }

    fn tasks(&self, product: Option<&str>) -> anyhow::Result<String> {
        super::task_summary(&super::open()?, product)
    }

    fn answer(&self, task: i64, text: &str, tapped: bool) -> anyhow::Result<String> {
        super::answer_task(&super::open()?, task, text, !tapped)?;
        Ok(format!("Thanks. Task #{task} is back in the queue with your answer."))
    }

    fn decide(&self, task: i64, approve: bool) -> anyhow::Result<String> {
        super::decide(&super::open()?, task, approve)
    }

    fn proposal(&self, id: i64, accept: bool) -> anyhow::Result<String> {
        super::proposal(&super::open()?, id, accept)
    }

    fn feedback(&self, product: &str, text: &str) -> anyhow::Result<String> {
        super::feedback(&super::open()?, product, text)
    }

    fn prefer(&self, product: &str, area: &str, rule: &str) -> anyhow::Result<String> {
        super::prefer(&super::open()?, product, area, rule)
    }

    fn prefs(&self) -> anyhow::Result<String> {
        super::profile::summary(&super::open()?, None)
    }

    fn forget(&self, id: i64) -> anyhow::Result<String> {
        super::forget(&super::open()?, id)
    }

    fn mode(&self, product: &str, mode: &str) -> anyhow::Result<String> {
        super::set_mode(&super::open()?, product, mode)
    }

    fn auto_answer(&self, product: &str, on: bool) -> anyhow::Result<String> {
        super::set_auto_answers(&super::open()?, product, on)
    }

    fn ci(&self, product: &str, on: bool) -> anyhow::Result<String> {
        super::set_ci(&super::open()?, product, on)
    }

    fn limits(&self) -> anyhow::Result<String> {
        super::limits_report(&super::open()?, &limits::plan().profile(), &limits::caps(), crate::now()).map(|s| s.trim_end().to_string())
    }

    fn messages(&self, id: Option<i64>) -> anyhow::Result<String> {
        let store = super::open()?;
        super::ledger::show(&store, id, None, Some(10))
    }

    fn plan(&self, plan: Option<&str>) -> anyhow::Result<String> {
        super::plan(plan)
    }

    fn report(&self, task: i64) -> anyhow::Result<String> {
        Ok(super::report::show(&super::open()?, &super::supervisor::Git, &super::dir(), task, false, false, false, crate::now())?.trim_end().to_string())
    }

    fn reports(&self, product: Option<&str>) -> anyhow::Result<String> {
        super::report::list(&super::open()?, &super::dir(), product, 30)
    }

    fn sort(&self, text: &str, question: bool) -> Verdict {
        let Ok(store) = super::open() else { return Verdict::unclear() };
        let ctx = self.context();
        let Ok(snapshot) = classify::snapshot(&store, ctx.current.as_deref(), &self.status().unwrap_or_default()) else { return Verdict::unclear() };
        let waiting: Vec<i64> = store.tasks(None, 500).unwrap_or_default().into_iter().filter(|t| t.status == "blocked" && t.question.is_some()).map(|t| t.id).collect();
        let llm = |system: &str, prompt: &str, schema: &str| {
            super::llm::claude(&super::llm::Ask { system, prompt, schema, model: super::llm::SMALL, effort: "low", timeout: std::time::Duration::from_secs(classify::TIMEOUT_SECS) })
        };
        classify::classify(text, &snapshot, &ctx.products, &waiting, question, &llm)
    }

    fn hold(&self, held: &Held) -> anyhow::Result<String> {
        classify::hold(&super::open()?, held)
    }

    fn take(&self, key: &str) -> anyhow::Result<Option<Held>> {
        classify::take(&super::open()?, key, crate::now())
    }

    fn discuss(&self, about: &About, text: Option<&str>) -> anyhow::Result<(String, Vec<(String, String)>)> {
        let store = super::open()?;
        let llm = |system: &str, prompt: &str, schema: &str| {
            super::llm::claude(&super::llm::Ask { system, prompt, schema, model: super::llm::MID, effort: "low", timeout: std::time::Duration::from_secs(discuss::TIMEOUT_SECS) })
        };
        let id = discuss::pick(&store, about, self.context().current.as_deref(), crate::now())?;
        let turn = text.map(|t| discuss::say(&store, id, t, crate::now(), &llm)).transpose()?;
        discuss::reply(&store, id, turn.as_ref())
    }

    fn threads(&self) -> anyhow::Result<String> {
        discuss::list(&super::open()?, 15)
    }

    fn close_thread(&self, settled: bool) -> anyhow::Result<String> {
        discuss::close_current(&super::open()?, settled, crate::now())
    }

    fn settled_by(&self, cmd: &Command) -> Option<i64> {
        let store = super::open().ok()?;
        discuss::settle_by(&store, cmd, &self.context(), crate::now()).ok().flatten()
    }

    fn team(&self) -> anyhow::Result<String> {
        let store = super::open()?;
        Ok(format!("{}\n\n{}\n\n{}", super::personas_text(), super::quality_text(&store)?, super::retro::status(&store, limits::plan(), crate::now())?))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    pub(crate) fn ctx(products: &[&str], current: Option<&str>) -> Ctx {
        Ctx { products: products.iter().map(|p| p.to_string()).collect(), current: current.map(String::from) }
    }

    #[test]
    fn a_product_is_the_first_word_only_when_it_names_one() {
        let c = ctx(&["shop", "notes"], Some("shop"));
        assert_eq!(parse("/idea notes Add sync", &c), Command::Idea { product: "notes".into(), text: "Add sync".into() });
        assert_eq!(parse("/idea Add gift cards", &c), Command::Idea { product: "shop".into(), text: "Add gift cards".into() });
        assert_eq!(parse("/idea Shop is slow", &c), Command::Idea { product: "shop".into(), text: "Shop is slow".into() }, "the name must match exactly");
        assert_eq!(parse("/task notes Add login", &c), Command::Task { product: "notes".into(), title: "Add login".into() });
        assert_eq!(parse("/mode autonomous", &c), Command::Mode { product: "shop".into(), mode: "autonomous".into() });
        assert_eq!(parse("/mode notes Normal", &c), Command::Mode { product: "notes".into(), mode: "normal".into() });
        assert_eq!(parse("/autoanswer off", &c), Command::AutoAnswer { product: "shop".into(), on: false });
        assert_eq!(parse("/auto_answer notes on", &c), Command::AutoAnswer { product: "notes".into(), on: true });
        assert_eq!(parse("/feedback all shorter sentences", &c), Command::Feedback { product: "all".into(), text: "shorter sentences".into() });
        assert_eq!(parse("/feedback shorter sentences", &c), Command::Feedback { product: "shop".into(), text: "shorter sentences".into() });
        assert_eq!(parse("/prefer copy Keep it short", &c), Command::Prefer { product: "shop".into(), area: "copy".into(), rule: "Keep it short".into() });
        assert_eq!(parse("/prefer all Copy Keep it short", &c), Command::Prefer { product: "all".into(), area: "copy".into(), rule: "Keep it short".into() });
        assert!(matches!(parse("/mode fast", &c), Command::Unknown(_)));
        assert!(matches!(parse("/autoanswer maybe", &c), Command::Unknown(_)));
        assert_eq!(parse("/ci on", &c), Command::Ci { product: "shop".into(), on: true });
        assert_eq!(parse("/ci notes OFF", &c), Command::Ci { product: "notes".into(), on: false });
        assert!(matches!(parse("/ci", &c), Command::Unknown(_)) && matches!(parse("/ci later", &c), Command::Unknown(_)));

        // With no current product, a command that needs one asks which.
        let none = ctx(&["shop", "notes"], None);
        let Command::Unknown(why) = parse("/idea Add gift cards", &none) else { panic!() };
        assert!(why.contains("Which product?") && why.contains("shop, notes") && why.contains("/use"), "{why}");
        let Command::Unknown(why) = parse("/idea", &ctx(&[], None)) else { panic!() };
        assert!(why.contains("/new"), "{why}");
        assert_eq!(parse("/feedback shorter", &none), Command::Feedback { product: "all".into(), text: "shorter".into() }, "feedback with no product is about all products");
    }

    #[test]
    fn commands_parse_with_bot_names_and_arguments() {
        let c = ctx(&["shop"], None);
        let p = |t: &str| parse(t, &c);
        assert_eq!(p("/start"), Command::Help(None));
        assert_eq!(p("/help New"), Command::Help(Some("new".into())));
        assert_eq!(p("/Status@ForhadJazariBot"), Command::Status);
        assert_eq!(p("/pause 2h"), Command::Pause(Some("2h".into())));
        assert_eq!(p("/pause"), Command::Pause(None));
        assert_eq!(p("/tell 1fe6ab run the tests\nthen push"), Command::HostOnly);
        assert_eq!(p("/stop"), Command::HostOnly);
        assert_eq!(p("rm -rf /"), Command::Plain("rm -rf /".into()), "plain text is never a command");
        assert_eq!(p("/forget #4"), Command::Forget(4));
        assert_eq!(p("/accept 2"), Command::Proposal { id: 2, accept: true });
        assert_eq!(p("/ignore 2"), Command::Proposal { id: 2, accept: false });
        assert_eq!(p("/new notes-app A private notes app"), Command::New { name: "notes-app".into(), idea: "A private notes app".into() });
        assert_eq!(p("/add shop ~/code/my shop"), Command::Add { name: "shop".into(), repo: "~/code/my shop".into() });
        assert_eq!(p("/answer #12 Use Twilio"), Command::Answer { task: 12, text: "Use Twilio".into() });
        assert_eq!(p("/deny 7"), Command::Decide { task: 7, approve: false });
        assert_eq!(p("/use shop"), Command::Use("shop".into()));
        assert_eq!(p("/tasks shop"), Command::Tasks(Some("shop".into())));
        assert_eq!(p("/plan MAX5"), Command::Plan(Some("max5".into())));
        assert_eq!(p("/report 12"), Command::Report(12));
        assert_eq!(p("/exit"), Command::Quit);
        assert_eq!(p("/messages"), Command::Messages(None));
        assert_eq!(p("/messages M41"), Command::Messages(Some(41)));
        for bad in ["/answer 12", "/approve x", "/new notes", "/use", "/use a b", "/forget", "/report", "/messages x", "/frobnicate", ""] {
            assert!(matches!(p(bad), Command::Unknown(_)), "{bad}");
        }
    }

    #[test]
    fn every_command_is_valid_in_telegram_and_its_example_parses() {
        let c = ctx(&["shop"], Some("shop"));
        for s in SPECS {
            assert!(!s.name.is_empty() && s.name.len() <= 32 && s.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'), "{}", s.name);
            assert!((3..=256).contains(&s.summary.len()), "{}", s.name);
            let cmd = parse(s.example, &c);
            assert_eq!(cmd.spec().map(|x| x.name), Some(s.name), "{} parses to {cmd:?}", s.example);
        }
        let names: std::collections::HashSet<_> = SPECS.iter().map(|s| s.name).collect();
        assert_eq!(names.len(), SPECS.len(), "each name once");
        assert!(telegram_menu().len() <= 100);
        assert!(telegram_menu().iter().all(|(n, _)| find(n).unwrap().scope == Scope::Both));
    }

    #[test]
    fn the_help_lists_every_command_and_each_guide() {
        let all = help(Some("all"), Surface::Terminal);
        for s in SPECS {
            assert!(all.contains(&format!("/{} ", s.name)) || all.contains(&format!("/{} –", s.name)), "{} is missing:\n{all}", s.name);
        }
        let tg = help(Some("all"), Surface::Telegram);
        for s in SPECS.iter().filter(|s| s.scope != Scope::Shell) {
            assert!(tg.contains(&format!("/{}", s.name)), "{} is missing in Telegram:\n{tg}", s.name);
        }
        assert!(tg.contains("/accept") && tg.contains("/ignore"));
        assert!(!tg.contains("/quit") && !tg.contains("/tell") && !tg.contains("/stop"));
        for topic in ["new", "existing", "answer", "feedback", "status"] {
            assert!(!help(Some(topic), Surface::Telegram).contains("There is no guide"), "{topic}");
            assert!(help(None, Surface::Telegram).contains(&format!("/help {topic}")), "{topic}");
        }
        assert!(help(Some("nope"), Surface::Telegram).contains("There is no guide"));
        // Every command word in the overview and the guides is in the table.
        let texts = [help(None, Surface::Terminal), GUIDE_NEW.into(), GUIDE_EXISTING.into(), GUIDE_ANSWER.into(), GUIDE_FEEDBACK.into(), GUIDE_STATUS.into()];
        for text in texts {
            for word in text.split_whitespace().filter(|w| w.starts_with('/') && w.len() > 1 && w[1..].starts_with(|c: char| c.is_ascii_lowercase())) {
                let name = word.trim_start_matches('/').trim_end_matches([',', '.', ':']);
                assert!(find(name).is_some(), "{word} in the help is not a command");
            }
        }
    }

    #[derive(Default)]
    pub(crate) struct FakeOps {
        pub log: RefCell<Vec<String>>,
        pub ctx: Ctx,
        /// The bridge's card that asks to close apps.
        pub focus: RefCell<Option<crate::focus::Request>>,
        /// The machine that a tap on that card acts on.
        pub machine: RefCell<Option<crate::focus::tests::Fake>>,
        /// What the model makes of a plain message; unclear when not set.
        pub verdict: RefCell<Option<Verdict>>,
        pub held: RefCell<std::collections::HashMap<String, Held>>,
        /// The discussion that the next settle command settles.
        pub settled: RefCell<Option<i64>>,
    }

    impl FakeOps {
        fn note(&self, s: String) -> anyhow::Result<String> {
            self.log.borrow_mut().push(s);
            Ok("ok".into())
        }
    }

    impl Ops for FakeOps {
        fn context(&self) -> Ctx {
            self.ctx.clone()
        }
        fn status(&self) -> anyhow::Result<String> {
            Ok("status".into())
        }
        fn products(&self) -> anyhow::Result<String> {
            Ok("shop".into())
        }
        fn use_product(&self, p: &str) -> anyhow::Result<String> {
            self.note(format!("use {p}"))
        }
        fn pause(&self, d: Option<&str>) -> anyhow::Result<String> {
            self.note(format!("pause {d:?}"))
        }
        fn resume(&self) -> anyhow::Result<String> {
            anyhow::bail!("nothing to resume")
        }
        fn idea(&self, p: &str, t: &str) -> anyhow::Result<String> {
            self.note(format!("idea {p} {t}"))
        }
        fn new_product(&self, n: &str, i: &str) -> anyhow::Result<String> {
            self.note(format!("new {n} {i}"))
        }
        fn add_product(&self, n: &str, r: &str) -> anyhow::Result<String> {
            self.note(format!("add {n} {r}"))
        }
        fn task(&self, p: &str, t: &str) -> anyhow::Result<String> {
            self.note(format!("task {p} {t}"))
        }
        fn run_job(&self, p: &str, j: &str) -> anyhow::Result<String> {
            self.note(format!("run_job {p} {j}"))
        }
        fn tasks(&self, p: Option<&str>) -> anyhow::Result<String> {
            self.note(format!("tasks {p:?}"))
        }
        fn answer(&self, t: i64, a: &str, tapped: bool) -> anyhow::Result<String> {
            self.note(format!("answer {t} {a} tapped={tapped}"))
        }
        fn decide(&self, t: i64, yes: bool) -> anyhow::Result<String> {
            self.note(format!("decide {t} {yes}"))
        }
        fn proposal(&self, id: i64, a: bool) -> anyhow::Result<String> {
            self.note(format!("proposal {id} {a}"))
        }
        fn feedback(&self, p: &str, t: &str) -> anyhow::Result<String> {
            self.note(format!("feedback {p} {t}"))
        }
        fn prefer(&self, p: &str, a: &str, r: &str) -> anyhow::Result<String> {
            self.note(format!("prefer {p} {a} {r}"))
        }
        fn prefs(&self) -> anyhow::Result<String> {
            Ok("none".into())
        }
        fn forget(&self, id: i64) -> anyhow::Result<String> {
            self.note(format!("forget {id}"))
        }
        fn mode(&self, p: &str, m: &str) -> anyhow::Result<String> {
            self.note(format!("mode {p} {m}"))
        }
        fn auto_answer(&self, p: &str, on: bool) -> anyhow::Result<String> {
            self.note(format!("autoanswer {p} {on}"))
        }
        fn ci(&self, p: &str, on: bool) -> anyhow::Result<String> {
            self.note(format!("ci {p} {on}"))
        }
        fn limits(&self) -> anyhow::Result<String> {
            Ok("limits".into())
        }
        fn messages(&self, id: Option<i64>) -> anyhow::Result<String> {
            self.note(format!("messages {id:?}"))
        }
        fn plan(&self, p: Option<&str>) -> anyhow::Result<String> {
            self.note(format!("plan {p:?}"))
        }
        fn report(&self, t: i64) -> anyhow::Result<String> {
            self.note(format!("report {t}"))
        }
        fn reports(&self, p: Option<&str>) -> anyhow::Result<String> {
            self.note(format!("reports {p:?}"))
        }
        fn team(&self) -> anyhow::Result<String> {
            self.note("team".into())
        }
        fn sort(&self, text: &str, question: bool) -> Verdict {
            self.log.borrow_mut().push(format!("sort {text} question={question}"));
            self.verdict.borrow().clone().unwrap_or_else(Verdict::unclear)
        }
        fn hold(&self, held: &Held) -> anyhow::Result<String> {
            let key = format!("k{}", self.held.borrow().len() + 1);
            self.held.borrow_mut().insert(key.clone(), held.clone());
            Ok(key)
        }
        fn take(&self, key: &str) -> anyhow::Result<Option<Held>> {
            Ok(self.held.borrow_mut().remove(key))
        }
        fn discuss(&self, about: &About, text: Option<&str>) -> anyhow::Result<(String, Vec<(String, String)>)> {
            self.log.borrow_mut().push(format!("discuss {about:?} {text:?}"));
            Ok(("[shop] Stripe is cheaper.".into(), vec![("Use Stripe".into(), "/answer 39 Stripe".into())]))
        }
        fn threads(&self) -> anyhow::Result<String> {
            self.note("threads".into())
        }
        fn close_thread(&self, settled: bool) -> anyhow::Result<String> {
            self.note(format!("done {settled}"))
        }
        fn settled_by(&self, _: &Command) -> Option<i64> {
            self.settled.borrow_mut().take()
        }
    }

    #[test]
    fn telegram_refuses_the_commands_for_the_computer_and_replies_name_the_product() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        let run = |t: &str, s: Surface| reply(parse(t, &ops.ctx), s, &ops, false).text;
        for t in ["/add shop ~/code/shop", "/report 3", "/reports", "/team", "/plan max5", "/ci on", "/quit"] {
            let reply = run(t, Surface::Telegram);
            assert!(reply.contains("at your computer") || reply.contains("build shell"), "{t}: {reply}");
        }
        assert!(ops.log.borrow().is_empty(), "nothing ran: {:?}", ops.log.borrow());
        assert_eq!(run("/tell abcd use staging", Surface::Telegram), HOST_ONLY);
        assert!(run("/stop abcd", Surface::Terminal).contains("jazari watch tell"));
        run("/plan", Surface::Telegram);
        run("/report 3", Surface::Terminal);
        assert_eq!(*ops.log.borrow(), ["plan None", "report 3"]);

        assert_eq!(run("/idea Add search", Surface::Telegram), "[shop] ok");
        *ops.verdict.borrow_mut() = Some(Verdict { kind: Kind::Feedback, answer: String::new(), task: None, product: None });
        assert_eq!(run("make the buttons green", Surface::Telegram), "[shop] ok");
        assert_eq!(ops.log.borrow()[4], "feedback shop make the buttons green");
        assert!(run("/resume", Surface::Telegram).starts_with("Couldn't: nothing to resume"));
        assert!(run("/answer 4 yes", Surface::Terminal).contains("ok"));
        assert_eq!(run("/ci off", Surface::Telegram), "[shop] ok", "turning CI off works from Telegram");
        assert_eq!(run("/ci on", Surface::Terminal), "[shop] ok");
    }

    #[test]
    fn approvals_answers_and_new_work_need_presence_in_the_shell() {
        let c = ctx(&["shop"], Some("shop"));
        for t in ["/answer 3 yes", "/approve 3", "/idea x", "/task x", "/run red-team", "/new a b", "/add a b", "/mode normal", "/autoanswer on", "/ci on", "/ci off", "/accept 1"] {
            assert!(parse(t, &c).needs_presence(), "{t}");
        }
        for t in ["/deny 3", "/ignore 1", "/run", "/status", "/feedback x", "/pause", "/use shop"] {
            assert!(!parse(t, &c).needs_presence(), "{t}");
        }
    }

    fn verdict(kind: Kind, answer: &str, task: Option<i64>, product: Option<&str>) -> Option<Verdict> {
        Some(Verdict { kind, answer: answer.into(), task, product: product.map(String::from) })
    }

    #[test]
    fn the_current_product_is_the_chosen_one_or_the_only_one() {
        let s = store::Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        assert_eq!(current_product(&s).as_deref(), Some("shop"), "the only product");
        s.add_product("notes", "/r2", 0.0).unwrap();
        // Older stores kept the last product named in a command here; that key is ignored now.
        s.put("last_product", "notes").unwrap();
        assert_eq!(current_product(&s), None, "two products and none chosen");
        s.put(CURRENT, "shop").unwrap();
        assert_eq!(current_product(&s).as_deref(), Some("shop"));
        s.put(CURRENT, "gone").unwrap();
        assert_eq!(current_product(&s), None, "a deleted product is not current");
    }

    #[test]
    fn a_command_line_command_fails_when_it_is_refused_or_fails() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        let run = |t: &str| execute_checked(parse(t, &ops.ctx), &ops);
        assert_eq!(run("/status"), Ok("status".into()));
        assert_eq!(run("/products"), Ok("shop".into()));
        assert_eq!(run("/pause 2h"), Ok("ok".into()));
        assert_eq!(run("/resume"), Err("Couldn't: nothing to resume".into()));
        assert!(run("/use").is_err(), "a usage line is a failure");
        assert!(run("/frobnicate").is_err());
        assert!(run("/tell abcd hi").is_err());
    }

    #[test]
    fn plain_messages_are_sorted_and_only_feedback_is_stored_at_once() {
        let ops = FakeOps { ctx: ctx(&["shop", "notes"], Some("shop")), ..Default::default() };
        let send = |t: &str| reply(parse(t, &ops.ctx), Surface::Telegram, &ops, false);
        let log = || std::mem::take(&mut *ops.log.borrow_mut());

        // A command word without its slash: a hint, and no model call.
        assert!(send("status").text.contains("Did you mean /status?"));
        assert!(log().is_empty());

        *ops.verdict.borrow_mut() = verdict(Kind::Feedback, "", None, Some("notes"));
        assert_eq!(send("keep the screen text short").text, "[notes] ok");
        assert_eq!(log(), ["sort keep the screen text short question=false", "feedback notes keep the screen text short"]);

        *ops.verdict.borrow_mut() = verdict(Kind::Question, "#41 was merged at 14:02.", None, None);
        assert_eq!(send("is the search box done?").text, "#41 was merged at 14:02.");
        assert_eq!(log(), ["sort is the search box done? question=false"], "a question stores nothing");

        // An idea waits for a tap, and the tap queues it once.
        *ops.verdict.borrow_mut() = verdict(Kind::Idea, "", None, None);
        let r = send("add gift cards");
        assert_eq!(r.text, "[shop] Queue this as an idea for shop?");
        assert_eq!(r.buttons, [("Queue it".to_string(), "/confirm k1 idea".to_string()), ("No".to_string(), "/confirm k1 no".to_string())]);
        assert_eq!(log().len(), 1, "nothing queued before the tap");
        assert_eq!(reply(parse("/confirm k1 idea", &ops.ctx), Surface::Telegram, &ops, true).text, "[shop] ok");
        assert_eq!(log(), ["idea shop add gift cards"]);
        assert!(send("/confirm k1 idea").text.contains("too old or was already used"));
        assert!(log().is_empty());

        // An answer waits for a tap too, and then counts as the founder's own words.
        *ops.verdict.borrow_mut() = verdict(Kind::Answer, "", Some(39), None);
        let r = send("Stripe");
        assert_eq!(r.text, "Is this your answer to task #39?");
        log();
        reply(parse(&r.buttons[0].1, &ops.ctx), Surface::Telegram, &ops, true);
        assert_eq!(log(), ["answer 39 Stripe tapped=false"]);

        // Unclear: the founder chooses. No stops it.
        *ops.verdict.borrow_mut() = None;
        let r = send("hmm the colours");
        assert_eq!(r.buttons.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["It is feedback", "It is a question"]);
        log();
        reply(parse(&r.buttons[0].1, &ops.ctx), Surface::Telegram, &ops, true);
        assert_eq!(log(), ["feedback shop hmm the colours"]);
        let r = send("hmm");
        log();
        assert_eq!(reply(parse(&r.buttons[1].1.replace("question", "no"), &ops.ctx), Surface::Telegram, &ops, true).text, "OK. Nothing was sent.");
        assert!(log().is_empty());

        // /ask always answers, and stores nothing.
        *ops.verdict.borrow_mut() = verdict(Kind::Question, "Nothing waits for you.", None, None);
        assert_eq!(send("/ask anything for me?").text, "Nothing waits for you.");
        assert_eq!(log(), ["sort anything for me? question=true"]);
        assert!(parse("/confirm k1 answer", &ops.ctx).needs_presence() && !parse("/confirm k1 no", &ops.ctx).needs_presence());
    }

    #[test]
    fn run_queues_a_scheduled_job_and_alone_lists_the_jobs() {
        let ops = FakeOps { ctx: ctx(&["shop", "notes"], Some("shop")), ..Default::default() };
        let p = |t: &str| parse(t, &ops.ctx);
        assert_eq!(p("/run red-team"), Command::RunJob { product: "shop".into(), job: "red-team".into() });
        assert_eq!(p("/run RED-TEAM notes"), Command::RunJob { product: "notes".into(), job: "red-team".into() });
        assert_eq!(p("/run notes bugs"), Command::RunJob { product: "notes".into(), job: "bugs".into() }, "the product may come first");
        assert_eq!(p("/run"), Command::Jobs);
        let clash = ctx(&["next", "docs"], None);
        assert_eq!(parse("/run next docs", &clash), Command::RunJob { product: "docs".into(), job: "next".into() }, "job then product wins when both readings fit");
        let send = |t: &str| reply(p(t), Surface::Telegram, &ops, false);
        assert_eq!(send("/run red-team").text, "[shop] ok");
        assert_eq!(*ops.log.borrow(), ["run_job shop red-team"]);
        let jobs = send("/run");
        assert!(!jobs.failed && cadence::JOBS.iter().all(|j| jobs.text.contains(j.key)), "{}", jobs.text);
        let unknown = send("/run pentest");
        assert!(unknown.failed && unknown.text.contains("no job called \"pentest\"") && unknown.text.contains("red-team – Red-team the app"), "{}", unknown.text);
        assert!(send("/run red-team nope").text.contains("no product called \"nope\""));
        let Command::Unknown(why) = parse("/run ux", &ctx(&["shop", "notes"], None)) else { panic!() };
        assert!(why.contains("/run ux shop"), "{why}");
        assert_eq!(ops.log.borrow().len(), 1, "only the first /run queued anything");
    }

    #[test]
    fn discuss_names_a_task_a_product_or_goes_on_with_text() {
        let c = ctx(&["shop", "notes"], Some("shop"));
        let p = |t: &str| parse(t, &c);
        let d = |about: About, text: Option<&str>| Command::Discuss { about, text: text.map(String::from) };
        assert_eq!(p("/discuss"), d(About::Product("shop".into()), None), "alone: the current product");
        assert_eq!(p("/discuss #24"), d(About::Task(24), None));
        assert_eq!(p("/discuss 24"), d(About::Task(24), None));
        assert_eq!(p("/discuss #24 why did it fail?"), d(About::Task(24), Some("why did it fail?")));
        assert_eq!(p("/discuss notes"), d(About::Product("notes".into()), None));
        assert_eq!(p("/discuss notes what is next?"), d(About::Product("notes".into()), Some("what is next?")));
        assert_eq!(p("/discuss is Stripe cheaper?"), d(About::Current, Some("is Stripe cheaper?")));
        assert_eq!(p("/discuss Notes are slow"), d(About::Current, Some("Notes are slow")), "the name must match exactly");
        assert!(matches!(p("/discuss #x"), Command::Unknown(_)));
        let Command::Unknown(why) = parse("/discuss", &ctx(&["shop", "notes"], None)) else { panic!() };
        assert!(why.contains("Which product?") && why.contains("/discuss"), "{why}");
        assert_eq!(p("/threads"), Command::Threads);
        assert_eq!(p("/done"), Command::Done { settled: false });
        assert_eq!(p("/done Settled"), Command::Done { settled: true });
        assert!(matches!(p("/done later"), Command::Unknown(_)));
        for t in ["/discuss", "/discuss #24 hi", "/threads", "/done", "/done settled"] {
            assert!(!p(t).needs_presence() && p(t).acting_cli().is_none(), "{t}");
        }
    }

    #[test]
    fn discussions_work_from_telegram_and_their_settle_options_are_buttons() {
        let ops = FakeOps { ctx: ctx(&["shop"], Some("shop")), ..Default::default() };
        let send = |t: &str, s: Surface| reply(parse(t, &ops.ctx), s, &ops, false);
        for s in [Surface::Telegram, Surface::Terminal] {
            let r = send("/discuss #39 which is cheaper?", s);
            assert!(!r.failed);
            assert_eq!(r.text, "[shop] Stripe is cheaper.");
            assert_eq!(r.buttons, [("Use Stripe".to_string(), "/answer 39 Stripe".to_string())]);
            assert!(!send("/threads", s).failed && !send("/done settled", s).failed);
        }
        assert_eq!(ops.log.borrow()[..3], ["discuss Task(39) Some(\"which is cheaper?\")", "threads", "done true"]);
        assert!(telegram_menu().iter().any(|(n, _)| *n == "discuss") && help(Some("all"), Surface::Telegram).contains("/done"));
        assert_eq!(execute_checked(parse("/discuss hi", &ops.ctx), &ops), Ok("[shop] Stripe is cheaper.\nWays to settle:\n  /answer 39 Stripe – Use Stripe".into()));

        // A settle button runs its command, and the reply says which discussion it settled.
        let tap = |line: &str| reply(parse(line, &ops.ctx), Surface::Telegram, &ops, true);
        *ops.settled.borrow_mut() = Some(7);
        let r = tap("/answer 39 Stripe");
        assert_eq!(r.text, "ok\nThis settles discussion 7.");
        assert!(ops.log.borrow().iter().any(|l| l == "answer 39 Stripe tapped=true"));
        assert_eq!(tap("/feedback all shorter").text, "[all] ok", "nothing left to settle");
        *ops.settled.borrow_mut() = Some(7);
        assert_eq!(tap("/status").text, "status", "only a settle command settles");
        assert!(!tap("/approve 39").text.contains("settles"), "an approval never settles a discussion");
    }
}
