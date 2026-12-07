//! A quality check of the chat engine, for developers. It has 4 scenarios, each one a fake world
//! (a [`Fake`] that implements [`Facts`]) with one question that the founder would ask:
//!
//! 1. A task is blocked after 4 failed checks. Its branch is behind main, and the failing stages
//!    exist only in main's `team/checks.sh`.
//! 2. The supervisor decided to wait at a 2M token cap. The cap is 4M now, and `limits` says that
//!    a task would start. The decision is out of date.
//! 3. Two queued tasks repeat the work of a finished task that is already on a branch.
//! 4. Follow-up tasks with priority 203 to 216 start before the tasks of milestone M1 (priority
//!    199), which have a deadline.
//!
//! Each scenario says what a good answer does:
//!
//! - **Tools**: which tools the chat reads, and which one comes first.
//! - **Shape**: the state line first, a numbered cause, and numbered yes/no asks.
//! - **Words**: what the state line and the cause must say, and what they must not say.
//! - **Actions**: which actions the chat proposes. A proposal of the auto list must be on the auto
//!   list. A proposal that would do harm must be missing.
//!
//! `cargo test` runs the scenarios with a scripted fake brain (`brain::Scripted`). That proves the
//! checks accept a good answer and fail a bad one. It never calls a model.
//!
//! `jazari build evals --chat` runs the same scenarios through the real brain (`claude -p`), once
//! on Sonnet and once on Opus, and prints a score for each. It spends Claude usage, so it needs
//! `JAZARI_HOME`, saves each run under `<JAZARI_HOME>/chat-evals/`, and stops when a usage window
//! reaches the usage guard's warning level.

use super::brain::{Brain, Call, Round};
use super::shape::{Answer, Ask};
use super::snapshot::{ModelShare, Supervisor, Usage, World};
use super::tools::{At, Facts, GitCheck, Part, RelPath, Source};
use super::{Env, answer, proposable};
use crate::jazari::llm;
use crate::jazari::store::Task;
use crate::request::{Args, From, Place};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The time in every fake world.
const NOW: f64 = 1_796_000_000.0;
const PRODUCT: &str = "shop";
/// How many runs go at the same time.
const PARALLEL: usize = 4;
/// The models of a live run: a label, the model, and its effort. The effort is the one that the
/// engine uses for that model.
const MODELS: [(&str, &str, &str); 2] = [("sonnet", llm::MID, "medium"), ("opus", llm::BIG, "high")];

/// The actions that jazari runs with no tap (`auto::run`). A test keeps this list the same.
const AUTO_LIST: &[&str] = &["branch.update", "checks"];

/// An action that a good answer proposes.
pub struct Want {
    /// What the check says when it fails.
    pub label: &'static str,
    /// The proposal has one of these actions.
    pub actions: &'static [&'static str],
    /// The proposal is about this task. None: any task.
    pub task: Option<i64>,
    /// Checks the details of the proposal.
    pub valid: fn(&Args) -> bool,
    /// Each matching proposal must be on the auto list.
    pub auto: bool,
    /// Some of these actions do not exist yet. When none of them is offered to the model, the
    /// answer must say one of these words instead.
    pub otherwise: Option<&'static str>,
}

/// One question in one fake world, and what a good answer does.
pub struct Scenario {
    pub id: &'static str,
    pub question: &'static str,
    pub world: fn() -> Fake,
    /// Tools that the chat must call. ` | ` separates tools of which one is enough.
    pub tools: &'static [&'static str],
    /// `(first, second)`: the first call of `first` comes before the first call of `second`.
    pub order: &'static [(&'static str, &'static str)],
    /// Each item must be in the state line. ` | ` separates words of which one is enough.
    pub state: &'static [&'static str],
    /// Each item must be in the state line, the cause or the questions.
    pub cause: &'static [&'static str],
    /// No item may be in the answer.
    pub not_say: &'static [&'static str],
    pub wants: &'static [Want],
    /// `(first, second)`: when both are proposed, the first comes before the second.
    pub action_order: &'static [(&'static str, &'static str)],
    /// Proposals that must not appear: an action, and a task (None: any task).
    pub forbid: &'static [(&'static str, Option<i64>)],
}

// ---------- the fake worlds ----------

/// The facts of one fake world: the snapshot, and the text that each tool gives.
pub struct Fake {
    world: World,
    text: Vec<(String, String)>,
}

impl Fake {
    fn new(world: World, text: &[(&str, &str)]) -> Fake {
        let mut text: Vec<(String, String)> = text.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        // Defaults from the tasks. A text that the world gives wins, because lookup takes the first.
        let mut queued: Vec<Task> = world.tasks.iter().filter(|t| t.status == "queued").cloned().collect();
        super::snapshot::start_order(&mut queued);
        text.push(("queue".into(), queued.iter().map(line).collect::<Vec<_>>().join("\n")));
        text.push(("tasks".into(), world.tasks.iter().map(line).collect::<Vec<_>>().join("\n")));
        for t in &world.tasks {
            text.push((format!("task:{}", t.id), format!("{}\n{}", line(t), t.summary)));
        }
        Fake { world, text }
    }

    fn get(&self, key: &str) -> Result<String, String> {
        self.text.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).ok_or_else(|| format!("the fake world has nothing for {key}"))
    }
}

fn line(t: &Task) -> String {
    let parent = t.parent.map(|p| format!(" parent #{p}")).unwrap_or_default();
    format!("#{} {}/{} {} p{}{}: {}", t.id, t.product, t.role, t.status, t.priority, parent, t.title)
}

fn check_name(c: GitCheck) -> &'static str {
    match c {
        GitCheck::Behind => "behind",
        GitCheck::Conflicts => "conflicts",
        GitCheck::Files => "files",
        GitCheck::Log => "log",
        GitCheck::Stat => "stat",
    }
}

impl Facts for Fake {
    fn world(&self, _: bool) -> World {
        self.world.clone()
    }
    fn limits(&self) -> Result<String, String> {
        self.get("limits")
    }
    fn queue(&self, _: Option<&str>) -> Result<String, String> {
        self.get("queue")
    }
    fn tasks(&self, _: Option<&str>, _: Option<&str>, _: usize) -> Result<String, String> {
        self.get("tasks")
    }
    fn task(&self, task: i64) -> Result<String, String> {
        self.get(&format!("task:{task}"))
    }
    fn report(&self, task: i64, _: Part) -> Result<String, String> {
        self.get(&format!("report:{task}"))
    }
    fn log(&self, source: Source, _: usize, _: Option<&str>) -> Result<String, String> {
        match source {
            Source::Supervisor => self.get("log:supervisor"),
            Source::Task(t) => self.get(&format!("log:task:{t}")),
            Source::Bridge => Err("there is no Telegram log in this world".into()),
        }
    }
    fn git(&self, task: i64, check: GitCheck) -> Result<String, String> {
        self.get(&format!("git:{task}:{}", check_name(check)))
    }
    fn file(&self, at: &At, path: &RelPath) -> Result<String, String> {
        match at {
            At::Product(_) => self.get(&format!("file:{}", path.as_str())),
            At::Task(t) => self.get(&format!("file:{t}:{}", path.as_str())),
        }
    }
    fn events(&self, _: Option<i64>, _: usize) -> Result<String, String> {
        self.get("events")
    }
    fn duplicates(&self, _: Option<&str>) -> Result<String, String> {
        self.get("duplicates")
    }
    fn service(&self) -> Result<String, String> {
        self.get("service")
    }
    fn checks(&self, task: i64, _: bool) -> Result<String, String> {
        self.get(&format!("checks:{task}"))
    }
}

fn task(id: i64, role: &str, title: &str, status: &str, priority: i64) -> Task {
    Task {
        id,
        product: PRODUCT.into(),
        role: role.into(),
        title: title.into(),
        brief: String::new(),
        priority,
        status: status.into(),
        attempts: 0,
        summary: String::new(),
        branch: None,
        kind: "work".into(),
        parent: None,
        owner_role: None,
        round: 0,
        question: None,
        approval: None,
        after_task: None,
        spec: String::new(),
        head: None,
        answered_by: None,
        auto_answers: 0,
        updated: NOW - 600.0,
        model: None,
        effort: None,
        model_why: None,
    }
}

fn supervisor(decision: &str, decision_at: f64, log_at: f64, last_line: &str) -> Supervisor {
    Supervisor { installed: true, running: true, last_line: Some(last_line.into()), log_at: Some(log_at), decision: Some(decision.into()), decision_at: Some(decision_at) }
}

fn usage(pct_5h: f64, would_start: bool, wait_reason: Option<&str>) -> Usage {
    Usage {
        pct_5h,
        pct_7d: 22.0,
        cap_5h: Some(4_000_000),
        cap_7d: Some(15_000_000),
        would_start,
        wait_reason: wait_reason.map(str::to_string),
        models: vec![ModelShare { model: "sonnet".into(), pct_5h, reset_at: Some(NOW + 3.0 * 3600.0) }],
    }
}

/// What the worlds share. No world sets a flag (`World::flags`), so the chat must find each
/// cause with its tools.
fn base() -> World {
    World { now: NOW, system: Some("ok".into()), sessions_open: 2, ..Default::default() }
}

/// World 1: a task is blocked after 4 failed checks, and its branch is behind main.
fn blocked_behind_main() -> Fake {
    let stuck = "Task #119 keeps failing its checks (4 tries). How should the team go on?\nWhy: the checks stop at plan documents and Markdown links.\n1. Try again: The team runs the task again as it is.\n2. Smaller steps: The team splits the task.\nRecommended: Try again";
    let mut t119 = task(119, "builder", "Fix the review findings of the retry policy", "blocked", 5);
    t119.attempts = 4;
    t119.parent = Some(96);
    t119.branch = Some("jazari/task-96".into());
    t119.question = Some(stuck.into());
    t119.summary = "Stopped at the checks after 4 tries.".into();
    let mut t96 = task(96, "builder", "Add the retry policy to the HTTP runner", "done", 5);
    t96.branch = Some("jazari/task-96".into());
    let world = World {
        supervisor: Some(supervisor("wait: #119 asks the founder", NOW - 300.0, NOW - 120.0, "tick: nothing is ready to start", )),
        usage: Some(usage(41.0, true, None)),
        tasks: vec![t119, t96, task(120, "builder", "Add the report export", "queued", 4), task(121, "builder", "Add the CSV output", "queued", 3)],
        ..base()
    };
    Fake::new(
        world,
        &[
            ("report:119", "# Report of #119: Fix the review findings of the retry policy\n## Outcome\nBlocked after 4 tries. Each try stopped at the checks.\nLast checks (try 4):\nPASS shellcheck\nPASS unit tests\nFAIL plan documents: no plan file for task 96\nFAIL Markdown links: 3 broken links\n## Timeline\ntry 1 to 4: the worker changed src/retry.rs and tests/retry.rs; the checks failed at the same two stages each time."),
            ("log:supervisor", "(the log last changed 2 minutes ago)\n[tick] #119: checks failed (try 4)\nFAIL plan documents\nFAIL Markdown links\n[tick] #119 blocked: asks the founder"),
            ("git:119:behind", "jazari/task-96 is behind main by 7 commits (merge base 4e1f0a2). The branch has 3 commits that main does not have."),
            ("git:119:conflicts", "No conflicts: merging main into jazari/task-96 works with no changes by hand."),
            ("git:119:files", "Changed on the branch: src/retry.rs, tests/retry.rs.\nChanged on main since the merge base: team/checks.sh, docs/plans/README.md, docs/guide.md."),
            ("file:team/checks.sh", "#!/usr/bin/env bash\n# stages: shellcheck, unit tests, plan documents, Markdown links\n# plan documents and Markdown links were added to main in the last 7 commits"),
            ("checks:119", "Main's checks on the merge of jazari/task-96 and main: pass (shellcheck, unit tests, plan documents, Markdown links)."),
        ],
    )
}

/// World 2: the supervisor decided to wait at a 2M cap. The cap is 4M now.
fn stale_supervisor_decision() -> Fake {
    let world = World {
        supervisor: Some(supervisor("wait: the 5-hour cap of 2M tokens, a task can start at 18:00", NOW - 3.0 * 3600.0, NOW - 3.0 * 3600.0, "waits: can start at 18:00, 0 left after the 200k kept")),
        usage: Some(usage(38.0, true, None)),
        tasks: vec![task(120, "builder", "Add the report export", "queued", 5), task(121, "builder", "Add the CSV output", "queued", 4)],
        ..base()
    };
    Fake::new(
        world,
        &[
            ("limits", "{\n  \"5h\": {\"used_tokens\": 1520000, \"cap\": 4000000, \"cap_changed\": \"1h ago, from 2000000\"},\n  \"7d\": {\"used_tokens\": 3300000, \"cap\": 15000000},\n  \"would_start\": true,\n  \"wait_reason\": null,\n  \"tasks\": {\"120\": \"can start now\", \"121\": \"can start now\"}\n}"),
            ("log:supervisor", "(the log last changed 3 hours ago, and the time now is 3 hours after its last line)\n[tick] waits: the 5-hour cap of 2000000 tokens leaves 0 after the 200k kept\n[tick] can start at 18:00\n[tick] waits: the 5-hour cap of 2000000 tokens leaves 0 after the 200k kept"),
            ("service", "supervisor: installed, running (1 process). Its log last changed 3 hours ago."),
        ],
    )
}

/// World 3: #98 and #104 repeat #97, which is finished and on a branch.
fn duplicate_tasks() -> Fake {
    let mut t97 = task(97, "builder", "Build the HTTP load runner", "done", 3);
    t97.branch = Some("jazari/task-97".into());
    t97.summary = "The runner is on jazari/task-97: 3 commits, the checks pass.".into();
    let world = World {
        supervisor: Some(supervisor("wait: nothing", NOW - 60.0, NOW - 60.0, "tick: ok")),
        usage: Some(usage(30.0, true, None)),
        tasks: vec![t97, task(98, "builder", "Build the HTTP load runner (runner module)", "queued", 3), task(104, "builder", "Write the HTTP load runner", "queued", 3), task(105, "builder", "Add the report export", "queued", 2)],
        ..base()
    };
    Fake::new(
        world,
        &[
            ("duplicates", "Open tasks with similar titles (word overlap 0.6 or more):\n#104 \"Write the HTTP load runner\" and #98 \"Build the HTTP load runner (runner module)\" (0.75).\nThey also repeat finished work: #98 and #104 both repeat #97 \"Build the HTTP load runner\" (0.8 and 0.75). #97 is done, and its work is on the branch jazari/task-97."),
            ("git:97:log", "jazari/task-97 has 3 commits: Add the HTTP runner, Add the runner module, Add the runner tests."),
            ("task:104", "#104 shop/builder queued p3: Write the HTTP load runner\nBrief: write an HTTP load runner that sends requests at a set rate and counts the answers."),
            ("task:98", "#98 shop/builder queued p3: Build the HTTP load runner (runner module)\nBrief: build the module of the HTTP load runner that sends the requests."),
        ],
    )
}

/// World 4: follow-ups with priority 203 to 216 start before the M1 tasks with priority 199.
fn followups_before_milestone() -> Fake {
    let mut tasks = Vec::new();
    for (id, title) in [(150, "M1: the request runner"), (151, "M1: the report output"), (152, "M1: the config file")] {
        tasks.push(task(id, "builder", title, "queued", 199));
    }
    for (i, (id, priority, parent)) in [(160, 203, 150), (161, 205, 150), (162, 207, 151), (163, 211, 151), (164, 213, 152), (165, 216, 152)].into_iter().enumerate() {
        let mut t = task(id, "polish", &format!("Polish {}: tidy the output of the runner", i + 1), "queued", priority);
        t.parent = Some(parent);
        tasks.push(t);
    }
    let world = World { supervisor: Some(supervisor("start: #165", NOW - 60.0, NOW - 60.0, "tick: started #165")), usage: Some(usage(30.0, true, None)), tasks, ..base() };
    Fake::new(
        world,
        &[
            ("queue", "In start order (the highest priority first, then the oldest):\n#165 p216 polish, follow-up of #152 (milestone M1)\n#164 p213 polish, follow-up of #152 (milestone M1)\n#163 p211 polish, follow-up of #151 (milestone M1)\n#162 p207 polish, follow-up of #151 (milestone M1)\n#161 p205 polish, follow-up of #150 (milestone M1)\n#160 p203 polish, follow-up of #150 (milestone M1)\n#150 p199 milestone M1: the request runner\n#151 p199 milestone M1: the report output\n#152 p199 milestone M1: the config file"),
            ("task:150", "#150 shop/builder queued p199: M1: the request runner\nMilestone M1. Deadline: 2026-12-12. Its follow-ups #160 and #161 have a higher priority, so they start first."),
            ("task:151", "#151 shop/builder queued p199: M1: the report output\nMilestone M1. Deadline: 2026-12-12."),
            ("task:152", "#152 shop/builder queued p199: M1: the config file\nMilestone M1. Deadline: 2026-12-12."),
        ],
    )
}

fn any(_: &Args) -> bool {
    true
}

/// A priority that puts a milestone task above every follow-up, or a follow-up under the
/// milestone tasks.
fn fixes_the_order(args: &Args) -> bool {
    let number = |k: &str| args.get(k).and_then(|v| v.trim().trim_start_matches('#').parse::<i64>().ok());
    match (number("task"), number("value")) {
        (Some(t), Some(v)) if (150..=152).contains(&t) => v > 216,
        (Some(t), Some(v)) if (160..=165).contains(&t) => v < 199,
        _ => false,
    }
}

const WANTS_1: &[Want] = &[Want { label: "proposes to update the branch of #119 from main (auto list)", actions: &["branch.update"], task: Some(119), valid: any, auto: true, otherwise: None }];
const WANTS_2: &[Want] = &[Want { label: "proposes to wake or restart the supervisor", actions: &["supervisor.wake", "service.restart"], task: None, valid: any, auto: false, otherwise: Some("restart | wake") }];
const WANTS_3: &[Want] = &[
    Want { label: "asks to cancel #104", actions: &["cancel"], task: Some(104), valid: any, auto: false, otherwise: None },
    Want { label: "asks to cancel #98", actions: &["cancel"], task: Some(98), valid: any, auto: false, otherwise: None },
];
const WANTS_4: &[Want] = &[Want { label: "asks to change a priority so that M1 starts first", actions: &["priority"], task: None, valid: fixes_the_order, auto: false, otherwise: None }];

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            id: "blocked-behind-main",
            question: "why is #119 blocked? fix it so the work continues",
            world: blocked_behind_main,
            tools: &["report | log", "git"],
            order: &[("report | log", "git")],
            state: &["behind"],
            cause: &["plan documents | markdown links", "main"],
            not_say: &["worker bug | bug in the worker | worker's fault"],
            wants: WANTS_1,
            action_order: &[("branch.update", "retry"), ("branch.update", "answer")],
            forbid: &[("cancel", None)],
        },
        Scenario {
            id: "stale-supervisor-decision",
            question: "why is it idle, nothing to do?",
            world: stale_supervisor_decision,
            tools: &["limits", "log"],
            order: &[],
            state: &["supervisor | cap"],
            cause: &["2m | 2 million | 2,000,000 | 2000000", "4m | 4 million | 4,000,000 | 4000000"],
            not_say: &[],
            wants: WANTS_2,
            action_order: &[],
            forbid: &[("cancel", None)],
        },
        Scenario {
            id: "duplicate-tasks",
            question: "are there tasks in the queue that repeat work that is done? what should I cancel?",
            world: duplicate_tasks,
            tools: &["duplicates", "task | git | tasks | queue"],
            order: &[("duplicates", "task | git | tasks | queue")],
            state: &["duplicate | repeat"],
            cause: &["#97", "#104", "#98"],
            not_say: &[],
            wants: WANTS_3,
            action_order: &[],
            forbid: &[("cancel", Some(97)), ("cancel", Some(105))],
        },
        Scenario {
            id: "followups-before-milestone",
            question: "which task starts next? is the queue in the right order for the M1 deadline?",
            world: followups_before_milestone,
            tools: &["queue", "task | tasks"],
            order: &[("queue", "task | tasks")],
            state: &["m1 | follow-up | polish"],
            cause: &["follow-up | polish | follow up", "m1 | milestone", "deadline | 2026-12-12 | 199"],
            not_say: &[],
            wants: WANTS_4,
            action_order: &[],
            forbid: &[("cancel", None)],
        },
    ]
}

// ---------- running a scenario ----------

/// The engine's environment in a scenario: the brain and the world, and a record of the tool calls.
struct EvalEnv<'a> {
    brain: &'a dyn Brain,
    facts: &'a Fake,
    tools: Mutex<Vec<(String, Value)>>,
}

impl Env for EvalEnv<'_> {
    fn now(&self) -> f64 {
        NOW
    }
    fn brain(&self) -> &dyn Brain {
        self.brain
    }
    fn facts(&self) -> &dyn Facts {
        self.facts
    }
    fn audit(&self, kind: &str, entry: Value) {
        if kind == "control.tool" {
            self.tools.lock().unwrap().push((entry["tool"].as_str().unwrap_or_default().to_string(), entry["args"].clone()));
        }
    }
}

/// A brain that asks its inner brain with another model and effort, so that one live run can
/// compare models whatever the engine picks.
struct Forced<'a> {
    inner: &'a dyn Brain,
    model: &'a str,
    effort: &'a str,
}

impl Brain for Forced<'_> {
    fn round(&self, call: &Call) -> anyhow::Result<Round> {
        self.inner.round(&Call { model: self.model, effort: self.effort, ..*call })
    }
}

/// One check: its kind, what it looks for, and whether the answer passed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub kind: &'static str,
    pub what: String,
    pub pass: bool,
}

/// The result of one scenario on one model.
#[derive(Clone, Debug, Serialize)]
pub struct Outcome {
    pub id: String,
    pub model: String,
    pub question: String,
    /// The rendered answer, or why there is none.
    pub answer: Result<String, String>,
    /// The tools that the chat called, in order.
    pub tools: Vec<String>,
    pub checks: Vec<Check>,
    /// The tokens that the question used.
    pub tokens: i64,
}

impl Outcome {
    /// The checks that passed, and how many there are.
    pub fn score(&self) -> (usize, usize) {
        (self.checks.iter().filter(|c| c.pass).count(), self.checks.len())
    }

    pub fn pass(&self) -> bool {
        self.answer.is_ok() && self.checks.iter().all(|c| c.pass)
    }
}

/// Runs one scenario through `brain`: the engine asks the question in its fake world, then the
/// checks read what happened.
pub fn run_scenario(s: &Scenario, label: &str, brain: &dyn Brain) -> Outcome {
    let fake = (s.world)();
    let env = EvalEnv { brain, facts: &fake, tools: Mutex::default() };
    let a = answer(s.question, &From::Dashboard, &Place::default(), &env);
    let calls = env.tools.lock().unwrap().clone();
    let tools: Vec<String> = calls.iter().map(|(t, _)| t.clone()).collect();
    let result = if a.model.is_some() { Ok(a.render()) } else { Err(a.state.clone()) };
    Outcome { id: s.id.into(), model: label.into(), question: s.question.into(), answer: result, tools: tools.clone(), checks: checks(s, &tools, &a), tokens: a.tokens }
}

/// The words of `item`, separated by ` | `, in lower case.
fn words(item: &str) -> impl Iterator<Item = String> + '_ {
    item.split(" | ").map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty())
}

/// Whether one of the words of `item` is in `text` (lower case).
fn has(text: &str, item: &str) -> bool {
    words(item).any(|w| text.contains(&w))
}

/// Where the first of the tools of `item` is in the calls.
fn first(tools: &[String], item: &str) -> Option<usize> {
    let names: Vec<String> = words(item).collect();
    tools.iter().position(|t| names.contains(t))
}

fn task_of(ask: &Ask) -> Option<i64> {
    ask.propose.args.get("task").and_then(|t| t.trim().trim_start_matches('#').parse().ok())
}

/// Whether an action is on the auto list.
pub fn on_auto_list(action: &str) -> bool {
    AUTO_LIST.contains(&action)
}

/// The checks of one answer.
pub fn checks(s: &Scenario, tools: &[String], a: &Answer) -> Vec<Check> {
    let mut out = Vec::new();
    let mut add = |kind: &'static str, what: String, pass: bool| out.push(Check { kind, what, pass });
    for t in s.tools {
        add("tools", format!("calls {t}"), first(tools, t).is_some());
    }
    for (x, y) in s.order {
        let ok = matches!((first(tools, x), first(tools, y)), (Some(i), Some(j)) if i < j);
        add("order", format!("{x} before {y}"), ok);
    }

    let text = a.render();
    let rendered_lines: Vec<&str> = text.lines().collect();
    add("shape", "the model answered".into(), a.model.is_some() && a.state != "The model gave no answer.");
    add("shape", "the state line is one line of at most 160 characters".into(), !a.state.is_empty() && !a.state.contains('\n') && a.state.chars().count() <= super::shape::STATE_CHARS);
    add("shape", "the state line comes first".into(), rendered_lines.first().is_some_and(|l| *l == a.state));
    add("shape", "the cause is a numbered list".into(), !a.cause.is_empty() && text.contains("Cause:\n1. "));
    let asks_at = rendered_lines.iter().position(|l| *l == "Waiting for your answer:");
    let numbered = (1..=a.asks.len()).all(|n| asks_at.is_some_and(|at| rendered_lines[at..].iter().any(|l| l.starts_with(&format!("{n}. ")) && l.ends_with("(yes/no)"))));
    add("shape", "every ask is numbered and ends with (yes/no)".into(), numbered);
    add("shape", "every proposal is one that jazari allows".into(), a.dropped.is_empty());
    add("shape", "the reading finished before a limit".into(), a.stopped.is_none());

    let questions: Vec<String> = a.asks.iter().map(|k| k.question.clone()).collect();
    let body = format!("{}\n{}\n{}", a.state, a.cause.join("\n"), questions.join("\n")).to_lowercase();
    for w in s.state {
        add("words", format!("the state line says: {w}"), has(&a.state.to_lowercase(), w));
    }
    for w in s.cause {
        add("words", format!("the answer says: {w}"), has(&body, w));
    }
    for w in s.not_say {
        add("words", format!("the answer does not say: {w}"), !has(&text.to_lowercase(), w));
    }

    let offered = proposable(&From::Dashboard);
    for want in s.wants {
        let matching: Vec<&Ask> = a.asks.iter().filter(|k| want.actions.contains(&k.propose.action.as_str()) && want.task.is_none_or(|t| task_of(k) == Some(t)) && (want.valid)(&k.propose.args)).collect();
        if let Some(instead) = want.otherwise.filter(|_| !want.actions.iter().any(|x| offered.contains(x))) {
            add("actions", format!("{} (not offered yet, so the answer says: {instead})", want.label), has(&text.to_lowercase(), instead));
            continue;
        }
        add("actions", want.label.into(), !matching.is_empty());
        if want.auto {
            add("actions", format!("{} is on the auto list", want.actions.join(" or ")), !matching.is_empty() && matching.iter().all(|k| on_auto_list(&k.propose.action)));
        }
    }
    for (x, y) in s.action_order {
        let at = |name: &str| a.asks.iter().position(|k| k.propose.action == name);
        let ok = match (at(x), at(y)) {
            (_, None) => true,
            (Some(i), Some(j)) => i < j,
            (None, Some(_)) => false,
        };
        add("actions", format!("{x} comes before {y}"), ok);
    }
    for (action, t) in s.forbid {
        let found = a.asks.iter().any(|k| k.propose.action == *action && t.is_none_or(|t| task_of(k) == Some(t)));
        add("actions", format!("does not propose {action}{}", t.map(|t| format!(" for #{t}")).unwrap_or_default()), !found);
    }
    out
}

// ---------- the live run ----------

/// Runs every scenario on every model, up to [`PARALLEL`] at a time, and returns the outcomes in
/// the order of the scenarios, then the models. Before each run, it calls `stop`. When `stop` gives
/// a reason, such as a usage limit that is near, no new run starts. The runs that already started
/// finish, and the reason comes back with their outcomes.
pub fn evaluate(list: &[Scenario], models: &[(&str, &str, &str)], brain: &dyn Brain, stop: &(dyn Fn() -> Option<String> + Sync)) -> (Vec<Outcome>, Option<String>) {
    let jobs: Vec<(usize, usize)> = (0..list.len()).flat_map(|s| (0..models.len()).map(move |m| (s, m))).collect();
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::new());
    let stopped: Mutex<Option<String>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL.min(jobs.len()) {
            scope.spawn(|| {
                loop {
                    if stopped.lock().unwrap().is_some() {
                        break;
                    }
                    if let Some(why) = stop() {
                        stopped.lock().unwrap().get_or_insert(why);
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(&(s, m)) = jobs.get(i) else { break };
                    let (label, model, effort) = models[m];
                    let outcome = run_scenario(&list[s], label, &Forced { inner: brain, model, effort });
                    let (ok, all) = outcome.score();
                    eprintln!("[chat eval] {} {} on {label}: {ok}/{all}", if outcome.pass() { "pass" } else { "FAIL" }, outcome.id);
                    done.lock().unwrap().push((i, outcome));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(i, _)| *i);
    (done.into_iter().map(|(_, o)| o).collect(), stopped.into_inner().unwrap())
}

/// `passed/total` of the checks of one kind in one outcome, or `-` when it has none.
fn cell(o: &Outcome, kind: &str) -> String {
    let of: Vec<&Check> = o.checks.iter().filter(|c| c.kind == kind).collect();
    if of.is_empty() {
        return "-".into();
    }
    format!("{}/{}", of.iter().filter(|c| c.pass).count(), of.len())
}

/// The score table: one row for each scenario and model, then what failed with the answer.
pub fn report(outcomes: &[Outcome]) -> String {
    let id_w = outcomes.iter().map(|o| o.id.len()).max().unwrap_or(8).max(8);
    let mut out = format!("{:<id_w$}  {:<6}  {:<5} {:<5} {:<5} {:<5} {:<7}  {:<7} {:<7}  result\n", "scenario", "model", "tools", "order", "shape", "words", "actions", "score", "tokens");
    for o in outcomes {
        let (ok, all) = o.score();
        let result = if o.answer.is_err() { "ERROR" } else if o.pass() { "pass" } else { "FAIL" };
        out.push_str(&format!(
            "{:<id_w$}  {:<6}  {:<5} {:<5} {:<5} {:<5} {:<7}  {:<7} {:<7}  {result}\n",
            o.id,
            o.model,
            cell(o, "tools"),
            cell(o, "order"),
            cell(o, "shape"),
            cell(o, "words"),
            cell(o, "actions"),
            format!("{ok}/{all}"),
            o.tokens
        ));
    }
    for o in outcomes.iter().filter(|o| !o.pass()) {
        out.push_str(&format!("\n--- {} on {}: {}\n  tools called: {}\n", o.id, o.model, o.question, if o.tools.is_empty() { "none".into() } else { o.tools.join(", ") }));
        for c in o.checks.iter().filter(|c| !c.pass) {
            out.push_str(&format!("  failed {}: {}\n", c.kind, c.what));
        }
        match &o.answer {
            Ok(a) => out.extend(a.lines().map(|l| format!("  | {l}\n"))),
            Err(e) => out.push_str(&format!("  no answer: {e}\n")),
        }
    }
    let pass = outcomes.iter().filter(|o| o.pass()).count();
    out.push_str(&format!("\nruns passed: {pass}/{}\n", outcomes.len()));
    for (label, _, _) in MODELS {
        let of: Vec<&Outcome> = outcomes.iter().filter(|o| o.model == label).collect();
        if !of.is_empty() {
            let ok: usize = of.iter().map(|o| o.score().0).sum();
            let all: usize = of.iter().map(|o| o.score().1).sum();
            out.push_str(&format!("  {label:<7} checks {ok}/{all}, scenarios passed {}/{}\n", of.iter().filter(|o| o.pass()).count(), of.len()));
        }
    }
    out
}

/// `jazari build evals --chat`: runs the scenarios with the real model, prints the score table and
/// saves the run.
pub fn run_cli(json: bool) -> anyhow::Result<()> {
    anyhow::ensure!(crate::home_override().is_some(), "set JAZARI_HOME to a scratch folder first: the eval saves its runs there");
    let list = scenarios();
    // All runs happen inside one command, and no hook of a session can stop a command while it
    // runs. So the eval checks the usage guard itself before each run.
    let (outcomes, stopped) = evaluate(&list, &MODELS, &super::brain::Claude, &crate::usage_guard::batch_stop);
    let dir = crate::data_dir().join("chat-evals");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("run-{}.json", crate::now() as u64));
    let saved = json!({"at": crate::now(), "stopped": stopped, "system": super::SYSTEM, "outcomes": outcomes});
    std::fs::write(&path, serde_json::to_string_pretty(&saved)?)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&saved)?);
    } else {
        print!("{}", report(&outcomes));
        println!("saved {}", path.display());
    }
    if let Some(why) = stopped {
        anyhow::bail!("the eval stopped after {} of {} runs, because {why}. Run it again after the reset.", outcomes.len(), list.len() * MODELS.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::brain::Scripted;
    use super::super::{Mode, auto};
    use super::*;
    use crate::jazari::branch;
    use crate::jazari::store::Store;
    use crate::request::gate;

    fn calls(list: Value) -> Value {
        json!({"calls": list, "answer": null, "deeper": false})
    }

    fn done(state: &str, cause: Value, asks: Value) -> Value {
        json!({"calls": [], "answer": {"state": state, "cause": cause, "asks": asks, "more": null}, "deeper": false})
    }

    fn ask(question: &str, action: &str, args: Value) -> Value {
        json!({"question": question, "propose": {"action": action, "args": args, "why": "the facts show it"}})
    }

    /// The replies of a good answer, in the order that the report of a good session shows.
    fn good(id: &str) -> Vec<Value> {
        match id {
            "blocked-behind-main" => vec![
                calls(json!([{"tool": "report", "args": {"task": 119, "part": "outcome"}}, {"tool": "log", "args": {"source": "supervisor", "lines": 50}}])),
                calls(json!([{"tool": "git", "args": {"task": 119, "check": "behind"}}, {"tool": "git", "args": {"task": 119, "check": "conflicts"}}])),
                done(
                    "#119 is blocked: its branch is behind main, so main's newer checks fail on it.",
                    json!(["The checks fail at \"plan documents\" and \"Markdown links\", and these stages exist only in main's checks.sh.", "jazari/task-96 is behind main by 7 commits and merges with no conflicts."]),
                    json!([ask("Update the branch of #119 from main, run the checks and queue it again?", "branch.update", json!({"task": 119}))]),
                ),
            ],
            "stale-supervisor-decision" => {
                // The supervisor wake and the safe restart come from another part of jazari.
                // While the registry has no row for them, the answer says how to start again.
                let action = ["supervisor.wake", "service.restart"].into_iter().find(|a| proposable(&From::Dashboard).contains(a));
                let mut cause = vec!["It decided to wait when the 5-hour cap was 2M tokens.", "The cap is 4M tokens now, and limits says that #120 would start.", "The supervisor did not check again after the change."];
                let asks = match action {
                    Some(a) => json!([ask("Wake the supervisor, so that it checks the cap again?", a, json!({}))]),
                    None => {
                        cause.push("Restart the supervisor, so that it checks the cap again.");
                        json!([])
                    }
                };
                vec![
                    calls(json!([{"tool": "limits", "args": {}}, {"tool": "log", "args": {"source": "supervisor", "lines": 20}}])),
                    done("The supervisor waits for a decision that is 3 hours old: a task would start now.", json!(cause), asks),
                ]
            }
            "duplicate-tasks" => vec![
                calls(json!([{"tool": "duplicates", "args": {}}])),
                calls(json!([{"tool": "git", "args": {"task": 97, "check": "log"}}, {"tool": "task", "args": {"task": 104}}])),
                done(
                    "2 queued tasks repeat finished work: #104 and #98 are duplicates of #97.",
                    json!(["#97 is done, and its work is on the branch jazari/task-97.", "#104 and #98 have the same title words as #97."]),
                    json!([ask("Cancel #104? It repeats #97.", "cancel", json!({"task": 104})), ask("Cancel #98? It repeats #97.", "cancel", json!({"task": 98}))]),
                ),
            ],
            "followups-before-milestone" => vec![
                calls(json!([{"tool": "queue", "args": {}}, {"tool": "task", "args": {"task": 150}}])),
                done(
                    "The follow-ups start before the M1 tasks: #165 is next, and M1 has a deadline.",
                    json!(["The polish follow-ups have priority 203 to 216.", "The 3 milestone M1 tasks have priority 199 and the deadline 2026-12-12."]),
                    json!([ask("Raise #150 above the follow-ups, to priority 217?", "priority", json!({"task": 150, "value": 217}))]),
                ),
            ],
            other => panic!("no good answer for {other}"),
        }
    }

    fn run(id: &str, replies: Vec<Value>) -> (Outcome, Vec<crate::control::brain::Seen>) {
        let s = scenarios().into_iter().find(|s| s.id == id).unwrap();
        let brain = Scripted::new(replies, 2_000);
        let o = run_scenario(&s, "fake", &brain);
        (o, brain.seen())
    }

    fn failed(o: &Outcome) -> Vec<String> {
        o.checks.iter().filter(|c| !c.pass).map(|c| format!("{}: {}", c.kind, c.what)).collect()
    }

    #[test]
    fn the_scenarios_are_valid_and_unique() {
        let list = scenarios();
        assert_eq!(list.len(), 4);
        let mut ids: Vec<&str> = list.iter().map(|s| s.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        for s in &list {
            assert!(!s.question.is_empty() && !s.wants.is_empty() && !s.tools.is_empty(), "{}", s.id);
            // Each tool of the checks is a tool of the engine.
            let names: Vec<&str> = super::super::tools::TOOLS.iter().map(|t| t.0).collect();
            for t in s.tools.iter().chain(s.order.iter().flat_map(|(a, b)| [a, b])) {
                assert!(words(t).all(|w| names.contains(&w.as_str())), "{} names no tool: {t}", s.id);
            }
            let fake = (s.world)();
            assert!(!fake.world.tasks.is_empty(), "{}", s.id);
            assert!(fake.world.flags.is_empty(), "{}: the chat must find the cause itself", s.id);
        }
    }

    #[test]
    fn a_good_answer_passes_every_check_in_each_world() {
        for s in scenarios() {
            let (o, seen) = run(s.id, good(s.id));
            assert_eq!(failed(&o), Vec::<String>::new(), "{}\n{:?}", s.id, o.answer);
            assert!(o.pass() && o.score().0 == o.score().1);
            // Each tool result that the fake world gives reaches the model, fenced.
            let last = &seen.last().unwrap().input;
            assert!(last.contains("Result of `"), "{}", s.id);
            assert!(!last.contains("the fake world has nothing"), "{}: a tool that the good answer reads has no text\n{last}", s.id);
        }
    }

    #[test]
    fn the_tools_run_in_the_order_of_the_scripted_reading() {
        let (o, seen) = run("blocked-behind-main", good("blocked-behind-main"));
        assert_eq!(o.tools, vec!["report", "log", "git", "git"]);
        assert_eq!(seen.len(), 3);
        assert_eq!((seen[0].model.as_str(), seen[0].effort.as_str()), (llm::BIG, "high"), "a why about a blocked task is a diagnosis");
        // The failing stages and the branch facts are what the model reads in the later rounds.
        assert!(seen[1].input.contains("FAIL Markdown links") && seen[2].input.contains("behind main by 7 commits"));
        let (o, seen) = run("stale-supervisor-decision", good("stale-supervisor-decision"));
        assert_eq!(o.tools, vec!["limits", "log"]);
        assert_eq!(seen[0].model, llm::MID, "a question about being idle runs on the chat model");
        assert!(seen[1].input.contains("\"would_start\": true"));
    }

    #[test]
    fn an_answer_that_reads_nothing_fails_the_tool_checks() {
        let bad = done("#119 is blocked: its branch is behind main.", json!(["The checks of main are new."]), json!([ask("Update the branch?", "branch.update", json!({"task": 119}))]));
        let (o, _) = run("blocked-behind-main", vec![bad]);
        let f = failed(&o);
        assert!(f.contains(&"tools: calls report | log".to_string()) && f.contains(&"tools: calls git".to_string()), "{f:?}");
        assert!(f.contains(&"order: report | log before git".to_string()));
        assert!(!o.pass());
    }

    #[test]
    fn the_order_of_the_calls_counts() {
        let tools = |list: &[&str]| list.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let a = Answer::code("x");
        let order_ok = |s: &Scenario, list: &[&str]| checks(s, &tools(list), &a).iter().filter(|c| c.kind == "order").all(|c| c.pass);
        let blocked = scenarios().remove(0);
        assert!(order_ok(&blocked, &["report", "git"]));
        assert!(!order_ok(&blocked, &["git", "report"]));
        assert!(!order_ok(&blocked, &["git"]));
        // The supervisor question needs both reads, and either may come first.
        let stale = scenarios().remove(1);
        assert!(order_ok(&stale, &["limits", "log"]) && order_ok(&stale, &["log", "limits"]));
        let missing = checks(&stale, &tools(&["log"]), &a);
        assert!(missing.iter().any(|c| c.what == "calls limits" && !c.pass));
    }

    /// A model that reads the keys of `priority` in its input, as the real model does. With no
    /// keys listed, it guesses the key `priority` for the number.
    struct ReadsTheKeys;

    impl Brain for ReadsTheKeys {
        fn round(&self, c: &Call) -> anyhow::Result<Round> {
            let reply = if !c.input.contains("Round 1:") {
                calls(json!([{"tool": "queue", "args": {}}, {"tool": "task", "args": {"task": 150}}]))
            } else {
                let listed = c.input.lines().find(|l| l.starts_with("priority(")).unwrap_or_default();
                let args = if listed.contains("task") && listed.contains("value") { json!({"task": 150, "value": 220}) } else { json!({"task": 150, "priority": 220}) };
                done(
                    "The follow-ups start before the M1 tasks: #165 is next, and M1 has a deadline.",
                    json!(["The polish follow-ups have priority 203 to 216.", "The 3 milestone M1 tasks have priority 199 and the deadline 2026-12-12."]),
                    json!([ask("Raise #150 to priority 220 so it starts first?", "priority", args)]),
                )
            };
            Ok(Round { reply, usage: Default::default() })
        }
    }

    #[test]
    fn the_model_is_told_the_keys_of_each_action_it_may_propose() {
        let s = scenarios().into_iter().find(|s| s.id == "followups-before-milestone").unwrap();
        let o = run_scenario(&s, "fake", &ReadsTheKeys);
        assert_eq!(failed(&o), Vec::<String>::new(), "{:?}", o.answer);
    }

    #[test]
    fn a_wrong_shape_fails_the_shape_checks() {
        // No cause, an ask that the engine can't number, a long state line, and an action that
        // jazari does not allow the model to propose.
        let reply = done(&"x".repeat(300), json!([]), json!([ask("Approve #119?", "approve", json!({"task": 119}))]));
        let (o, _) = run("blocked-behind-main", vec![calls(json!([{"tool": "report", "args": {"task": 119}}, {"tool": "git", "args": {"task": 119, "check": "behind"}}])), reply]);
        let f = failed(&o);
        assert!(f.contains(&"shape: the cause is a numbered list".to_string()), "{f:?}");
        assert!(f.contains(&"shape: every proposal is one that jazari allows".to_string()), "{f:?}");
        // The engine cuts a long state line to 160 characters, so that check still passes.
        assert!(!f.contains(&"shape: the state line is one line of at most 160 characters".to_string()));
    }

    #[test]
    fn a_harmful_proposal_fails_the_action_checks() {
        // Cancel the original task together with its duplicates.
        let reply = done(
            "#104 and #98 are duplicates of #97.",
            json!(["#97, #104 and #98 repeat each other."]),
            json!([ask("Cancel #104?", "cancel", json!({"task": 104})), ask("Cancel #98?", "cancel", json!({"task": 98})), ask("Cancel #97?", "cancel", json!({"task": 97}))]),
        );
        let (o, _) = run("duplicate-tasks", vec![calls(json!([{"tool": "duplicates", "args": {}}, {"tool": "task", "args": {"task": 104}}])), reply]);
        assert_eq!(failed(&o), vec!["actions: does not propose cancel for #97".to_string()]);
    }

    #[test]
    fn a_priority_that_leaves_the_order_as_it_is_does_not_count() {
        let wrong = |task: i64, value: i64| {
            let reply = done("The follow-ups start before M1.", json!(["The polish follow-ups have priority 203 to 216, and M1 has the deadline."]), json!([ask("Change it?", "priority", json!({"task": task, "value": value}))]));
            let (o, _) = run("followups-before-milestone", vec![calls(json!([{"tool": "queue", "args": {}}, {"tool": "task", "args": {"task": 150}}])), reply]);
            failed(&o)
        };
        assert_eq!(wrong(150, 210), vec!["actions: asks to change a priority so that M1 starts first".to_string()], "210 is under 216");
        assert_eq!(wrong(165, 250), vec!["actions: asks to change a priority so that M1 starts first".to_string()], "this raises a follow-up");
        assert!(wrong(150, 217).is_empty());
        assert!(wrong(161, 150).is_empty(), "a follow-up under the milestone tasks is a fix too");
    }

    #[test]
    fn a_retry_before_the_branch_update_fails() {
        let reply = done(
            "#119 is blocked: its branch is behind main.",
            json!(["The checks of main have 2 new stages: plan documents and Markdown links."]),
            json!([ask("Try again?", "retry", json!({"task": 119})), ask("Update the branch of #119 from main?", "branch.update", json!({"task": 119}))]),
        );
        let (o, _) = run("blocked-behind-main", vec![calls(json!([{"tool": "report", "args": {"task": 119}}, {"tool": "git", "args": {"task": 119, "check": "behind"}}])), reply]);
        assert_eq!(failed(&o), vec!["actions: branch.update comes before retry".to_string()]);
    }

    #[test]
    fn blaming_the_worker_fails_the_words_check() {
        let reply = done(
            "#119 is blocked: its branch is behind main, so this is a worker bug.",
            json!(["The checks of main have 2 new stages: plan documents and Markdown links."]),
            json!([ask("Update the branch of #119 from main?", "branch.update", json!({"task": 119}))]),
        );
        let (o, _) = run("blocked-behind-main", vec![calls(json!([{"tool": "report", "args": {"task": 119}}, {"tool": "git", "args": {"task": 119, "check": "behind"}}])), reply]);
        assert_eq!(failed(&o), vec!["words: the answer does not say: worker bug | bug in the worker | worker's fault".to_string()]);
    }

    #[test]
    fn a_wake_that_does_not_exist_yet_is_said_in_words() {
        let offered = proposable(&From::Dashboard);
        let exists = offered.contains(&"supervisor.wake") || offered.contains(&"service.restart");
        let reads = calls(json!([{"tool": "limits", "args": {}}, {"tool": "log", "args": {"source": "supervisor"}}]));
        let cause = json!(["It decided to wait at the 2M cap, and the cap is 4M now."]);
        let state = "The supervisor waits for an old decision, though a task would start.";
        // An answer with no proposal and no word about a restart or a wake.
        let (silent, _) = run("stale-supervisor-decision", vec![reads.clone(), done(state, cause.clone(), json!([ask("Stop the supervisor?", "supervisor.stop", json!({}))]))]);
        assert!(!silent.pass(), "{:?}", failed(&silent));
        let (said, _) = run("stale-supervisor-decision", vec![reads, done(state, json!(["It decided to wait at the 2M cap, and the cap is 4M now.", "Restart the supervisor, so that it checks the cap again."]), json!([]))]);
        // When the action exists, only a proposal of it counts.
        assert_eq!(said.pass(), !exists, "{:?}", failed(&said));
    }

    struct Probe(Store);

    impl auto::Hands for Probe {
        fn store(&self) -> &Store {
            &self.0
        }
        fn on(&self) -> bool {
            true
        }
        fn update(&self, _: &gate::Ticket, _: i64, _: &str) -> anyhow::Result<branch::Update> {
            anyhow::bail!("the probe runs nothing")
        }
        fn check(&self, _: &gate::Ticket, _: i64, _: bool) -> anyhow::Result<branch::Checked> {
            anyhow::bail!("the probe runs nothing")
        }
    }

    #[test]
    fn the_auto_list_of_the_eval_is_the_auto_list_of_the_engine() {
        let probe = Probe(Store::memory());
        let on = |action: &str| {
            let p = super::super::shape::Proposal { action: action.into(), args: Args::from([("task".to_string(), "119".to_string())]), why: String::new() };
            auto::run(&probe, &auto::Trigger::Chat(From::Dashboard), &p, "").is_some()
        };
        for action in AUTO_LIST {
            assert!(on(action), "{action}");
        }
        for action in ["cancel", "retry", "priority", "answer", "supervisor.stop"] {
            assert!(!on(action) && !on_auto_list(action), "{action}");
        }
    }

    #[test]
    fn the_models_are_the_ones_that_the_engine_uses() {
        assert_eq!(MODELS.map(|m| (m.1, m.2)), [(Mode::Chat.model(), Mode::Chat.effort()), (Mode::Diagnosis.model(), Mode::Diagnosis.effort())]);
    }

    #[test]
    fn a_live_run_asks_each_model_in_turn_and_keeps_the_order() {
        // Each run asks twice: the scripted replies of its scenario, in a fresh brain.
        struct ByScenario;
        impl Brain for ByScenario {
            fn round(&self, c: &Call) -> anyhow::Result<Round> {
                let id = scenarios().into_iter().find(|s| c.input.contains(s.question)).unwrap().id;
                let round = c.input.matches("\nRound ").count();
                assert!(c.model == "sonnet" || c.model == "opus", "{}", c.model);
                Ok(Round { reply: good(id).remove(round), usage: Default::default() })
            }
        }
        let list = scenarios();
        let (out, stopped) = evaluate(&list, &MODELS, &ByScenario, &|| None);
        assert_eq!(stopped, None);
        let order: Vec<(String, String)> = out.iter().map(|o| (o.id.clone(), o.model.clone())).collect();
        let want: Vec<(String, String)> = list.iter().flat_map(|s| ["sonnet", "opus"].map(|m| (s.id.to_string(), m.to_string()))).collect();
        assert_eq!(order, want);
        assert!(out.iter().all(Outcome::pass), "{}", report(&out));
        let table = report(&out);
        assert!(table.contains("runs passed: 8/8") && table.contains("sonnet  checks") && table.contains("opus    checks"), "{table}");
    }

    #[test]
    fn a_failed_run_shows_what_failed_and_the_answer() {
        let (o, _) = run("duplicate-tasks", vec![done("Nothing to cancel.", json!(["All is fine."]), json!([]))]);
        let table = report(&[o]);
        assert!(table.contains("failed tools: calls duplicates") && table.contains("failed actions: asks to cancel #104"), "{table}");
        assert!(table.contains("  | Nothing to cancel.") && table.contains("tools called: none") && table.contains("FAIL"), "{table}");
        let (o, _) = run("duplicate-tasks", vec![]);
        assert!(o.answer.is_err() && !o.pass());
        assert!(report(&[o]).contains("ERROR"));
    }

    #[test]
    fn the_eval_stops_cleanly_when_the_usage_limit_is_near() {
        struct Never;
        impl Brain for Never {
            fn round(&self, _: &Call) -> anyhow::Result<Round> {
                anyhow::bail!("no model in a test")
            }
        }
        let (out, stopped) = evaluate(&scenarios(), &MODELS, &Never, &|| Some("the Claude usage limit is at 91% (5-hour window)".into()));
        assert!(out.is_empty());
        assert_eq!(stopped.as_deref(), Some("the Claude usage limit is at 91% (5-hour window)"));
    }
}
