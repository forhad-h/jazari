//! Requests in plain English, such as "start a new product", "add my repo at ~/code/shop" or
//! "free some disk space". The sorting call (`classify.rs`) names the command and the details that
//! the message gives. This module checks each detail, asks for the first one that is missing or
//! wrong, one question at a time, and ends with the exact command line.
//!
//! Safety rules:
//! - The model only fills in details. Code here checks every value: a product must exist, a
//!   name must be a valid product name, a folder must exist, a task must be a number.
//! - A command that changes something is never run from here: the reply shows its command line
//!   with a "Run it" button, and that button runs the line like a typed command, with the same
//!   Touch ID check and the same Telegram limits.
//! - Only commands that only read (`/status`, `/tasks`, ...) run at once.

use super::commands::{Ctx, Scope, Surface};
use std::collections::BTreeMap;

/// The commands that a request can name.
pub const COMMANDS: &[&str] = &[
    "new", "add", "task", "use", "job", "cancel", "retry", "top", "approve", "deny", "report", "pause", "resume", "status", "tasks", "products", "limits", "clean",
];

/// The details that a request can give.
pub const ARGS: &[&str] = &["name", "idea", "path", "product", "text", "task", "job", "duration"];

/// How long a request waits for the founder's next detail.
pub const DRAFT_SECS: f64 = 600.0;

/// Words that drop the open request.
const STOP_WORDS: &[&str] = &["cancel", "stop", "no", "nevermind", "never mind", "forget it", "abort"];

/// A request that waits for a detail from the founder.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    pub command: String,
    pub args: BTreeMap<String, String>,
    /// The detail that the last question asked for.
    pub asking: Option<String>,
    pub at: f64,
}

/// What comes next for a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A question for a missing detail. Each button sends one possible answer.
    Ask { text: String, buttons: Vec<(String, String)> },
    /// Every detail is there. `line` is the command line; `acts` says that it changes something,
    /// so it runs only after a tap.
    Ready { line: String, what: String, acts: bool },
    /// Nothing to run, and why.
    Stop(String),
}

/// What the checks need to know.
pub struct Env<'a> {
    pub ctx: &'a Ctx,
    pub surface: Surface,
    /// Whether a folder exists. Tests pass a fake.
    pub is_dir: &'a dyn Fn(&std::path::Path) -> bool,
}

/// The details that a command needs, in the order that they are asked for.
fn slots(command: &str) -> &'static [&'static str] {
    match command {
        "new" => &["name", "idea"],
        "add" => &["path", "name"],
        "task" => &["product", "text"],
        "use" => &["product"],
        "job" => &["job", "product"],
        "cancel" | "retry" | "top" | "approve" | "deny" | "report" => &["task"],
        _ => &[],
    }
}

/// Whether a command changes something, so it waits for a tap.
fn acts(command: &str) -> bool {
    !matches!(command, "status" | "tasks" | "products" | "limits" | "report" | "clean")
}

/// Starts a request from what the model found. A detail that fails its check is dropped, and the
/// question for it says why.
pub fn start(command: &str, found: &BTreeMap<String, String>, env: &Env, now: f64) -> (Draft, Step) {
    let mut d = Draft { command: command.into(), at: now, ..Default::default() };
    let mut why = None;
    if let Some(stop) = refused_here(command, env) {
        return (d, Step::Stop(stop));
    }
    for slot in slots(command) {
        let Some(value) = found.get(*slot) else { continue };
        match check(slot, value, env) {
            Ok(v) => {
                d.args.insert(slot.to_string(), v);
            }
            Err(e) => {
                why.get_or_insert(e);
            }
        }
    }
    if command == "pause"
        && let Some(t) = found.get("duration")
    {
        d.args.insert("duration".into(), t.trim().to_string());
    }
    let step = advance(&mut d, env, why);
    (d, step)
}

/// The founder's reply to the last question.
pub fn answer(d: &mut Draft, text: &str, env: &Env, now: f64) -> Step {
    let typed = text.trim();
    if STOP_WORDS.contains(&typed.to_ascii_lowercase().trim_end_matches(['.', '!']).trim()) {
        return Step::Stop("OK, I dropped that.".into());
    }
    d.at = now;
    let Some(slot) = d.asking.clone() else { return advance(d, env, None) };
    match check(&slot, typed, env) {
        Ok(v) => {
            d.args.insert(slot, v);
            advance(d, env, None)
        }
        Err(why) => advance(d, env, Some(why)),
    }
}

/// Whether a draft is still open at `now`.
pub fn fresh(d: &Draft, now: f64) -> bool {
    now - d.at <= DRAFT_SECS
}

/// Commands that Telegram can't run are refused before any question.
fn refused_here(command: &str, env: &Env) -> Option<String> {
    let terminal = command == "clean" || super::commands::find(command).is_some_and(|s| s.scope == Scope::Terminal);
    (env.surface == Surface::Telegram && terminal).then(|| {
        let what = match command {
            "add" => "Adding a project",
            "clean" => "Freeing disk space",
            _ => "That",
        };
        format!("{what} works only at your computer. Ask the same in the jazari dashboard (press : there).")
    })
}

/// Fills in what can be known without asking, then asks for the first missing detail.
fn advance(d: &mut Draft, env: &Env, why: Option<String>) -> Step {
    let products = &env.ctx.products;
    for slot in slots(&d.command) {
        if d.args.contains_key(*slot) {
            continue;
        }
        if *slot == "product" && d.command != "use" {
            let only = (products.len() == 1).then(|| products[0].clone());
            if let Some(p) = env.ctx.current.clone().or(only) {
                d.args.insert("product".into(), p);
                continue;
            }
        }
        if *slot == "product" && products.is_empty() {
            return Step::Stop("There are no products yet. Ask me to start a new product, or to add a project that you already have.".into());
        }
        d.asking = Some(slot.to_string());
        let (question, buttons) = question(d, slot, env);
        let text = match why {
            Some(why) => format!("{why} {question}"),
            None => question,
        };
        return Step::Ask { text, buttons };
    }
    d.asking = None;
    let (line, what) = line(d);
    Step::Ready { line, what, acts: acts(&d.command) }
}

/// The question for a missing detail, and the buttons that answer it.
fn question(d: &Draft, slot: &str, env: &Env) -> (String, Vec<(String, String)>) {
    let arg = |k: &str| d.args.get(k).cloned().unwrap_or_default();
    match (d.command.as_str(), slot) {
        ("new", "name") => ("What should the new product be called? One short word, such as notes.".into(), Vec::new()),
        ("new", "idea") => (format!("What should {} be? Describe it in a sentence or two.", arg("name")), Vec::new()),
        ("add", "path") => ("Where is the project? Type its folder, such as ~/code/shop.".into(), Vec::new()),
        ("add", "name") => {
            let folder = std::path::Path::new(&arg("path")).file_name().map(|f| name_of(&f.to_string_lossy())).unwrap_or_default();
            let free = super::store::valid_name(&folder) && !env.ctx.products.contains(&folder);
            let buttons = if free { vec![(format!("Call it {folder}"), folder)] } else { Vec::new() };
            ("What should jazari call it? One short word.".into(), buttons)
        }
        (_, "product") => ("Which product?".into(), env.ctx.products.iter().take(9).map(|p| (p.clone(), p.clone())).collect()),
        ("task", "text") => (format!("What should the task for {} do? Describe it in a sentence.", arg("product")), Vec::new()),
        (_, "job") => ("Which job?".into(), super::cadence::JOBS.iter().map(|j| (j.title.to_string(), j.key.to_string())).collect()),
        (_, "task") => (format!("Which task should I {}? Type its number, such as 12.", d.command), Vec::new()),
        _ => (format!("What is the {slot}?"), Vec::new()),
    }
}

/// A product name from free text: "My Shop" is `my-shop`.
fn name_of(text: &str) -> String {
    let lower = text.trim().trim_matches(['"', '\'', '`', '.']).to_lowercase();
    lower.split(|c: char| c.is_whitespace() || c == '_').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-")
}

/// Checks one detail. `Ok` holds the value to use, and `Err` why it can't be used.
fn check(slot: &str, value: &str, env: &Env) -> Result<String, String> {
    let value = value.trim().trim_matches(['"', '\'', '`']).trim();
    if value.is_empty() {
        return Err("I didn't get that.".into());
    }
    let products = &env.ctx.products;
    match slot {
        "name" => {
            let name = name_of(value);
            if !super::store::valid_name(&name) {
                return Err(format!("'{value}' can't be a product name: use lowercase letters, digits and dashes."));
            }
            if products.contains(&name) {
                return Err(format!("There is already a product named {name}."));
            }
            Ok(name)
        }
        "path" => {
            let path = super::expand_home(value);
            if (env.is_dir)(&path) { Ok(path.to_string_lossy().into_owned()) } else { Err(format!("I can't find the folder {value}.")) }
        }
        "product" => products.iter().find(|p| p.eq_ignore_ascii_case(value)).cloned().ok_or_else(|| format!("There is no product named {value}.")),
        "task" => value.trim_start_matches('#').parse::<i64>().ok().filter(|n| *n > 0).map(|n| n.to_string()).ok_or_else(|| format!("'{value}' is not a task number.")),
        "job" => {
            let by_title = super::cadence::JOBS.iter().find(|j| j.title.eq_ignore_ascii_case(value));
            by_title.or_else(|| super::cadence::find(value)).map(|j| j.key.to_string()).ok_or_else(|| format!("There is no job called {value}."))
        }
        _ => Ok(value.to_string()),
    }
}

/// The command line of a full request, and what it does in a few words.
fn line(d: &Draft) -> (String, String) {
    let a = |k: &str| d.args.get(k).cloned().unwrap_or_default();
    match d.command.as_str() {
        "new" => (format!("/new {} {}", a("name"), a("idea")), format!("start a new product called {}: {}", a("name"), a("idea"))),
        "add" => (format!("/add {} {}", a("name"), a("path")), format!("add the project in {} as {}", a("path"), a("name"))),
        "task" => (format!("/task {} {}", a("product"), a("text")), format!("queue a task for {}: {}", a("product"), a("text"))),
        "use" => (format!("/use {}", a("product")), format!("work on {} when you name no product", a("product"))),
        "job" => (format!("/job {} {}", a("job"), a("product")), format!("run the {} job for {} now", a("job"), a("product"))),
        "pause" => match d.args.get("duration") {
            Some(t) => (format!("/pause {t}"), format!("start no new task for {t}")),
            None => ("/pause".into(), "start no new task until you resume".into()),
        },
        "resume" => ("/resume".into(), "start tasks again".into()),
        "cancel" => (format!("/cancel {}", a("task")), format!("cancel task #{}", a("task"))),
        "retry" => (format!("/retry {}", a("task")), format!("queue task #{} again", a("task"))),
        "top" => (format!("/top {}", a("task")), format!("move task #{} to the top of its queue", a("task"))),
        "approve" => (format!("/approve {}", a("task")), format!("approve the request of task #{}", a("task"))),
        "deny" => (format!("/deny {}", a("task")), format!("deny the request of task #{}", a("task"))),
        "report" => (format!("/report {}", a("task")), String::new()),
        other => (format!("/{other}"), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(products: &[&str], current: Option<&str>) -> Ctx {
        Ctx { products: products.iter().map(|p| p.to_string()).collect(), current: current.map(String::from) }
    }

    fn found(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn env<'a>(ctx: &'a Ctx, surface: Surface) -> Env<'a> {
        Env { ctx, surface, is_dir: &|p| p.ends_with("code/shop") }
    }

    #[test]
    fn adding_a_project_asks_for_the_folder_then_the_name() {
        let c = ctx(&["notes"], None);
        let e = env(&c, Surface::Terminal);
        let (mut d, step) = start("add", &found(&[]), &e, 0.0);
        assert!(matches!(&step, Step::Ask { text, .. } if text.starts_with("Where is the project?")), "{step:?}");
        let step = answer(&mut d, "/nope/elsewhere", &e, 1.0);
        assert!(matches!(&step, Step::Ask { text, .. } if text.starts_with("I can't find the folder /nope/elsewhere. Where is")), "{step:?}");
        let step = answer(&mut d, "/home/me/code/shop", &e, 2.0);
        let Step::Ask { text, buttons } = step else { panic!() };
        assert!(text.starts_with("What should jazari call it?"));
        assert_eq!(buttons, [("Call it shop".to_string(), "shop".to_string())], "the folder's name is offered");
        assert_eq!(answer(&mut d, "notes", &e, 3.0), Step::Ask { text: "There is already a product named notes. What should jazari call it? One short word.".into(), buttons });
        let step = answer(&mut d, "Shop", &e, 4.0);
        assert_eq!(step, Step::Ready { line: "/add shop /home/me/code/shop".into(), what: "add the project in /home/me/code/shop as shop".into(), acts: true });
    }

    #[test]
    fn what_the_message_gives_is_checked_and_not_asked_again() {
        let c = ctx(&[], None);
        let e = env(&c, Surface::Terminal);
        let (_, step) = start("new", &found(&[("name", "My Notes"), ("idea", "A private notes app")]), &e, 0.0);
        assert_eq!(step, Step::Ready { line: "/new my-notes A private notes app".into(), what: "start a new product called my-notes: A private notes app".into(), acts: true });
        let (d, step) = start("new", &found(&[("idea", "A private notes app")]), &e, 0.0);
        assert!(matches!(step, Step::Ask { ref text, .. } if text.starts_with("What should the new product be called?")));
        assert_eq!(d.args.get("idea").map(String::as_str), Some("A private notes app"));
        let (_, step) = start("add", &found(&[("path", "~/nowhere"), ("name", "shop")]), &e, 0.0);
        assert!(matches!(step, Step::Ask { ref text, .. } if text.starts_with("I can't find the folder ~/nowhere.")), "{step:?}");
    }

    #[test]
    fn the_product_comes_from_the_current_one_or_a_question() {
        let c = ctx(&["shop", "notes"], Some("shop"));
        let e = env(&c, Surface::Terminal);
        let (_, step) = start("task", &found(&[("text", "Add rate limiting")]), &e, 0.0);
        assert!(matches!(step, Step::Ready { ref line, acts: true, .. } if line == "/task shop Add rate limiting"));
        let c = ctx(&["shop", "notes"], None);
        let e = env(&c, Surface::Terminal);
        let (mut d, step) = start("job", &found(&[("job", "red-team")]), &e, 0.0);
        let Step::Ask { buttons, .. } = step else { panic!() };
        assert_eq!(buttons.iter().map(|b| b.1.as_str()).collect::<Vec<_>>(), ["shop", "notes"]);
        assert!(matches!(answer(&mut d, "NOTES", &e, 1.0), Step::Ready { ref line, .. } if line == "/job red-team notes"));
        let c = ctx(&[], None);
        let e = env(&c, Surface::Terminal);
        assert!(matches!(start("task", &found(&[]), &e, 0.0).1, Step::Stop(ref why) if why.starts_with("There are no products yet.")));
    }

    #[test]
    fn reading_commands_run_at_once_and_a_stop_word_drops_the_request() {
        let c = ctx(&["shop"], None);
        let e = env(&c, Surface::Terminal);
        assert_eq!(start("status", &found(&[]), &e, 0.0).1, Step::Ready { line: "/status".into(), what: String::new(), acts: false });
        assert!(matches!(start("clean", &found(&[]), &e, 0.0).1, Step::Ready { acts: false, .. }));
        let (mut d, _) = start("retry", &found(&[("task", "abc")]), &e, 0.0);
        assert_eq!(d.asking.as_deref(), Some("task"));
        assert!(matches!(answer(&mut d, "#12", &e, 1.0), Step::Ready { ref line, acts: true, .. } if line == "/retry 12"));
        let (mut d, _) = start("retry", &found(&[]), &e, 0.0);
        assert_eq!(answer(&mut d, "Never mind.", &e, 1.0), Step::Stop("OK, I dropped that.".into()));
        assert!(fresh(&d, DRAFT_SECS) && !fresh(&d, DRAFT_SECS + 1.0));
    }

    #[test]
    fn telegram_is_told_where_to_add_a_project_or_clean_the_disk() {
        let c = ctx(&["shop"], None);
        let e = env(&c, Surface::Telegram);
        for command in ["add", "clean"] {
            assert!(matches!(start(command, &found(&[]), &e, 0.0).1, Step::Stop(ref why) if why.contains("only at your computer")), "{command}");
        }
        assert!(matches!(start("new", &found(&[]), &e, 0.0).1, Step::Ask { .. }));
    }
}
