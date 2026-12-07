//! Requests in plain English, such as "start a new product", "add my repo at ~/code/shop" or
//! "free some disk space", in the form that the build commands use: the sorting call
//! (`classify.rs`) names the command and the details that the message gives, and this module
//! hands them to the request layer's drafts (`crate::request::draft`). They check each detail,
//! ask for the first one that is missing or wrong, one question at a time, and end with the
//! exact command line.
//!
//! Safety rules:
//! - The model only fills in details. Code checks every value.
//! - A command that changes something is never run from here: the reply shows its command line
//!   with a "Run it" button, and that button runs the line like a typed command, with the same
//!   Touch ID check and the same Telegram limits.
//! - Only commands that only read (`/status`, `/tasks`, ...) run at once.

use super::commands::{Ctx, Scope, Surface};
use crate::request::{draft, registry};
use std::collections::BTreeMap;

/// The commands that a request can name.
pub const COMMANDS: &[&str] = &[
    "new", "add", "task", "use", "job", "cancel", "retry", "top", "approve", "deny", "report", "pause", "resume", "status", "tasks", "products", "limits", "clean",
];

/// The details that a request can give.
pub const ARGS: &[&str] = &["name", "idea", "path", "product", "text", "task", "job", "duration"];

/// How long a request waits for the founder's next detail.
pub const DRAFT_SECS: f64 = draft::DRAFT_SECS;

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

fn to_draft(d: &Draft) -> draft::Draft {
    draft::Draft { action: d.command.clone(), args: d.args.clone(), asking: d.asking.clone(), at: d.at }
}

fn from_draft(d: draft::Draft) -> Draft {
    Draft { command: d.action, args: d.args, asking: d.asking, at: d.at }
}

fn step_of(d: &Draft, step: draft::Step) -> Step {
    match step {
        draft::Step::Ask { text, buttons } => Step::Ask { text, buttons },
        draft::Step::Stop(why) => Step::Stop(why),
        draft::Step::Ready => {
            let Some(spec) = registry::find(&d.command) else { return Step::Stop(format!("There is no command {}.", d.command)) };
            let acts = spec.risk != registry::Risk::Read;
            let what = if acts { registry::what(spec, &d.args, &|id| id.to_string()) } else { String::new() };
            Step::Ready { line: registry::same_as(spec, &d.args), what, acts }
        }
    }
}

/// Runs a draft step with the request layer's checks.
fn with_env<T>(env: &Env, f: impl FnOnce(&draft::Env) -> T) -> T {
    let place = crate::request::Place::default();
    let denv = draft::Env { ctx: env.ctx, sessions: &[], place: &place, is_dir: env.is_dir };
    f(&denv)
}

/// Starts a request from what the model found. A detail that fails its check is dropped, and the
/// question for it says why.
pub fn start(command: &str, found: &BTreeMap<String, String>, env: &Env, now: f64) -> (Draft, Step) {
    let empty = Draft { command: command.into(), at: now, ..Default::default() };
    if let Some(stop) = refused_here(command, env) {
        return (empty, Step::Stop(stop));
    }
    let Some(spec) = registry::find(command).filter(|s| s.run == registry::Run::Build) else {
        return (empty, Step::Stop(format!("There is no command {command}.")));
    };
    let (d, step) = with_env(env, |denv| draft::start(spec, found, denv, now));
    let d = from_draft(d);
    let step = step_of(&d, step);
    (d, step)
}

/// The founder's reply to the last question.
pub fn answer(d: &mut Draft, text: &str, env: &Env, now: f64) -> Step {
    let mut inner = to_draft(d);
    let step = with_env(env, |denv| draft::answer(&mut inner, text, denv, now));
    *d = from_draft(inner);
    step_of(d, step)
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
        format!("{what} works only at your computer. Ask the same in the jazari dashboard.")
    })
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
