//! A request that waits for its details. Code checks every detail, asks for the first one that
//! is missing or wrong, one question at a time, and says when the request is ready.
//!
//! Safety rules:
//! - A model only fills in details. Code here checks every value: a product must exist, a name
//!   must be a valid product name, a folder must exist, a task must be a number, a session must
//!   be on this machine.
//! - Nothing runs from here. A ready request goes to the gate.

use super::registry::{self, ActionSpec, Slot};
use super::{Args, Known, Place};
use crate::jazari::commands::Ctx;

/// How long a request waits for the founder's next detail.
pub const DRAFT_SECS: f64 = 600.0;

/// A request that waits for a detail from the founder.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    /// The action's name in the registry. Drafts saved before the registry called it `command`.
    #[serde(alias = "command")]
    pub action: String,
    pub args: Args,
    /// The detail that the last question asked for.
    pub asking: Option<String>,
    pub at: f64,
}

/// What comes next for a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A question for a missing detail. Each choice is (label, the value it sends).
    Ask { text: String, buttons: Vec<(String, String)> },
    /// Every detail is there.
    Ready,
    /// Nothing to run, and why.
    Stop(String),
}

/// What the checks need to know.
pub struct Env<'a> {
    pub ctx: &'a Ctx,
    pub sessions: &'a [Known],
    pub place: &'a Place,
    /// Whether a folder exists. Tests pass a fake.
    pub is_dir: &'a dyn Fn(&std::path::Path) -> bool,
}

/// Starts a request from the details that the matcher or the model found. A detail that fails
/// its check is dropped, and the question for it says why.
pub fn start(spec: &ActionSpec, found: &Args, env: &Env, now: f64) -> (Draft, Step) {
    let mut d = Draft { action: spec.name.into(), at: now, ..Default::default() };
    let mut why = None;
    for slot in spec.slots.iter().chain(spec.extra) {
        let Some(value) = found.get(slot.key()) else { continue };
        match check(*slot, value, env) {
            Ok(v) => {
                d.args.insert(slot.key().to_string(), v);
            }
            Err(e) if spec.slots.contains(slot) => {
                why.get_or_insert(e);
            }
            Err(_) => {}
        }
    }
    let step = advance(&mut d, spec, env, why);
    (d, step)
}

/// The founder's reply to the last question.
pub fn answer(d: &mut Draft, text: &str, env: &Env, now: f64) -> Step {
    if super::matcher::drops(text) {
        return Step::Stop("OK, I dropped that.".into());
    }
    let Some(spec) = registry::find(&d.action) else { return Step::Stop("That request is no longer known. Ask again.".into()) };
    d.at = now;
    let Some(key) = d.asking.clone() else { return advance(d, spec, env, None) };
    let Some(slot) = spec.slots.iter().find(|s| s.key() == key) else { return advance(d, spec, env, None) };
    match check(*slot, text.trim(), env) {
        Ok(v) => {
            d.args.insert(key, v);
            advance(d, spec, env, None)
        }
        Err(why) => advance(d, spec, env, Some(why)),
    }
}

/// Whether a draft is still open at `now`.
pub fn fresh(d: &Draft, now: f64) -> bool {
    now - d.at <= DRAFT_SECS
}

fn session_name(id: &str, sessions: &[Known]) -> String {
    sessions.iter().find(|s| s.id == id).map_or_else(|| id.chars().take(8).collect(), |s| s.name.clone())
}

/// Fills in what can be known without asking, then asks for the first missing detail.
fn advance(d: &mut Draft, spec: &ActionSpec, env: &Env, why: Option<String>) -> Step {
    let products = &env.ctx.products;
    for slot in spec.slots {
        let key = slot.key();
        if d.args.contains_key(key) {
            continue;
        }
        if *slot == Slot::Product && spec.name != "use" {
            let only = (products.len() == 1).then(|| products[0].clone());
            if let Some(p) = env.ctx.current.clone().or(only) {
                d.args.insert(key.into(), p);
                continue;
            }
        }
        if *slot == Slot::Product && products.is_empty() {
            return Step::Stop("There are no products yet. Ask me to start a new product, or to add a project that you already have.".into());
        }
        // The screen of one session acts on that session.
        if *slot == Slot::Session
            && let (Some(s), Some(super::View::Session | super::View::Details)) = (&env.place.session, env.place.view)
        {
            d.args.insert(key.into(), s.clone());
            continue;
        }
        if *slot == Slot::Session && open_sessions(env).is_empty() {
            return Step::Stop("No session is open on this computer.".into());
        }
        d.asking = Some(key.to_string());
        let (question, buttons) = question(d, *slot, env);
        let text = match why {
            Some(why) => format!("{why} {question}"),
            None => question,
        };
        return Step::Ask { text, buttons };
    }
    d.asking = None;
    Step::Ready
}

fn open_sessions<'a>(env: &'a Env) -> Vec<&'a Known> {
    env.sessions.iter().filter(|s| !s.ended).collect()
}

/// The question for a missing detail, and the choices that answer it.
fn question(d: &Draft, slot: Slot, env: &Env) -> (String, Vec<(String, String)>) {
    let arg = |k: &str| d.args.get(k).cloned().unwrap_or_default();
    let choices = |values: &[&str]| values.iter().map(|v| (v.to_string(), v.to_string())).collect();
    match (d.action.as_str(), slot) {
        ("new", Slot::Name) => ("What should the new product be called? One short word, such as notes.".into(), Vec::new()),
        ("new", Slot::Idea) => (format!("What should {} be? Describe it in a sentence or two.", arg("name")), Vec::new()),
        ("add", Slot::Path) => ("Where is the project? Type its folder, such as ~/code/shop.".into(), Vec::new()),
        ("add", Slot::Name) => {
            let folder = std::path::Path::new(&arg("path")).file_name().map(|f| name_of(&f.to_string_lossy())).unwrap_or_default();
            let free = crate::jazari::store::valid_name(&folder) && !env.ctx.products.contains(&folder);
            let buttons = if free { vec![(format!("Call it {folder}"), folder)] } else { Vec::new() };
            ("What should jazari call it? One short word.".into(), buttons)
        }
        (_, Slot::Product) => ("Which product?".into(), env.ctx.products.iter().take(9).map(|p| (p.clone(), p.clone())).collect()),
        ("task", Slot::Text) => (format!("What should the task for {} do? Describe it in a sentence.", arg("product")), Vec::new()),
        ("idea", Slot::Text) => (format!("What is the idea for {}?", arg("product")), Vec::new()),
        ("answer", Slot::Text) => (format!("What is your answer to task #{}?", arg("task")), Vec::new()),
        ("feedback", Slot::Text) => ("What is your feedback? Say how you like the work done.".into(), Vec::new()),
        ("session.message", Slot::Text) => (format!("What should I tell '{}'?", session_name(&arg("session"), env.sessions)), Vec::new()),
        (_, Slot::Text) => ("What is the text?".into(), Vec::new()),
        (_, Slot::Job) => ("Which job?".into(), crate::jazari::cadence::JOBS.iter().map(|j| (j.title.to_string(), j.key.to_string())).collect()),
        (_, Slot::Task) => (format!("Which task should I {}? Type its number, such as 12.", d.action), Vec::new()),
        (_, Slot::Id) => ("Which number?".into(), Vec::new()),
        (_, Slot::Session) => {
            // The selected session comes first.
            let mut open = open_sessions(env);
            open.sort_by_key(|s| Some(&s.id) != env.place.session.as_ref());
            let buttons = open.iter().take(9).map(|s| (s.name.clone(), s.id.clone())).collect();
            ("Which session?".into(), buttons)
        }
        (_, Slot::Switch) => ("On or off?".into(), choices(Slot::Switch.choices())),
        (_, Slot::Mode) => ("Which mode: normal stops after your tasks, autonomous keeps improving the product?".into(), choices(Slot::Mode.choices())),
        (_, Slot::Plan) => ("Which plan?".into(), choices(Slot::Plan.choices())),
        (_, Slot::Sort) => ("Sort by what?".into(), choices(Slot::Sort.choices())),
        (_, Slot::Period) => ("Which period?".into(), choices(Slot::Period.choices())),
        (_, Slot::Reply) => ("What is your answer: yes, always or no?".into(), choices(&["yes", "always", "no"])),
        ("priority", Slot::Value) => (format!("What priority should task #{} get? A higher number starts first.", arg("task")), Vec::new()),
        (action, Slot::Value) => super::settings::question(action),
        _ => (format!("What is the {}?", slot.key()), Vec::new()),
    }
}

/// A product name from free text: "My Shop" is `my-shop`.
pub fn name_of(text: &str) -> String {
    let lower = text.trim().trim_matches(['"', '\'', '`', '.']).to_lowercase();
    lower.split(|c: char| c.is_whitespace() || c == '_').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-")
}

/// Checks one detail. `Ok` holds the value to use, and `Err` why it can't be used.
fn check(slot: Slot, value: &str, env: &Env) -> Result<String, String> {
    let value = value.trim().trim_matches(['"', '\'', '`']).trim();
    if value.is_empty() {
        return Err("I didn't get that.".into());
    }
    let products = &env.ctx.products;
    let lower = value.to_ascii_lowercase();
    let one_of = |what: &str| {
        let choices = slot.choices();
        choices.iter().find(|c| **c == lower).map(|c| c.to_string()).ok_or_else(|| format!("'{value}' is not {what}: say {}.", choices.join(" or ")))
    };
    match slot {
        Slot::Name => {
            let name = name_of(value);
            if !crate::jazari::store::valid_name(&name) {
                return Err(format!("'{value}' can't be a product name: use lowercase letters, digits and dashes."));
            }
            if products.contains(&name) {
                return Err(format!("There is already a product named {name}."));
            }
            Ok(name)
        }
        Slot::Path => {
            let path = crate::jazari::expand_home(value);
            if (env.is_dir)(&path) { Ok(path.to_string_lossy().into_owned()) } else { Err(format!("I can't find the folder {value}.")) }
        }
        Slot::Product => products.iter().find(|p| p.eq_ignore_ascii_case(value)).cloned().ok_or_else(|| format!("There is no product named {value}.")),
        Slot::Task | Slot::Id => value
            .trim_start_matches('#')
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| n.to_string())
            .ok_or_else(|| if slot == Slot::Task { format!("'{value}' is not a task number.") } else { format!("'{value}' is not a number.") }),
        Slot::Job => {
            let jobs = &crate::jazari::cadence::JOBS;
            let by_title = jobs.iter().find(|j| j.title.eq_ignore_ascii_case(value));
            by_title.or_else(|| crate::jazari::cadence::find(value)).map(|j| j.key.to_string()).ok_or_else(|| format!("There is no job called {value}."))
        }
        Slot::Session => {
            let found = env.sessions.iter().find(|s| s.id == value || s.name.eq_ignore_ascii_case(value)).or_else(|| {
                let by_prefix: Vec<&Known> = env.sessions.iter().filter(|s| value.len() >= 4 && s.id.starts_with(&lower)).collect();
                (by_prefix.len() == 1).then(|| by_prefix[0])
            });
            match found {
                Some(s) if s.ended => Err(format!("'{}' has ended.", s.name)),
                Some(s) => Ok(s.id.clone()),
                None => Err(format!("There is no session called {value}.")),
            }
        }
        Slot::Switch => one_of("on or off"),
        Slot::Mode => one_of("a mode"),
        Slot::Plan => one_of("a plan"),
        Slot::Sort => one_of("a way to sort"),
        Slot::Period => one_of("a period"),
        Slot::Duration => {
            let ok = value.len() > 1 && matches!(value.chars().last(), Some('m' | 'h' | 'd')) && value[..value.len() - 1].chars().all(|c| c.is_ascii_digit());
            // "until friday" and the like are read when the setting changes (`settings::parse_until`).
            if ok || lower.starts_with("until ") { Ok(lower) } else { Err(format!("'{value}' is not a time such as 30m, 2h or 1d.")) }
        }
        // The setting reads its own value when the request is ready (`settings::parse`).
        Slot::Text | Slot::Idea | Slot::Reply | Slot::Value => Ok(value.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(products: &[&str], current: Option<&str>) -> Ctx {
        Ctx { products: products.iter().map(|p| p.to_string()).collect(), current: current.map(String::from) }
    }

    fn sessions() -> Vec<Known> {
        vec![
            Known { id: "1fe6aa00".into(), name: "Fix the flaky login test".into(), ..Default::default() },
            Known { id: "77bb0000".into(), name: "Dark mode".into(), ..Default::default() },
            Known { id: "99cc0000".into(), name: "Old work".into(), ended: true, ..Default::default() },
        ]
    }

    #[test]
    fn a_session_action_asks_which_session_with_the_selected_one_first() {
        let c = ctx(&[], None);
        let s = sessions();
        let place = Place { view: Some(super::super::View::List), session: Some("77bb0000".into()), ..Default::default() };
        let env = Env { ctx: &c, sessions: &s, place: &place, is_dir: &|_| false };
        let spec = registry::find("session.message").unwrap();
        let (mut d, step) = start(spec, &Args::new(), &env, 0.0);
        let Step::Ask { text, buttons } = step else { panic!("{step:?}") };
        assert_eq!(text, "Which session?");
        assert_eq!(buttons.iter().map(|b| b.1.as_str()).collect::<Vec<_>>(), ["77bb0000", "1fe6aa00"], "the ended session is not offered");
        assert!(matches!(answer(&mut d, "old work", &env, 1.0), Step::Ask { ref text, .. } if text.starts_with("'Old work' has ended.")));
        assert!(matches!(answer(&mut d, "1fe6", &env, 2.0), Step::Ask { ref text, .. } if text == "What should I tell 'Fix the flaky login test'?"));
        assert_eq!(answer(&mut d, "run the tests", &env, 3.0), Step::Ready);
        assert_eq!(d.args.get("text").map(String::as_str), Some("run the tests"));
    }

    #[test]
    fn the_screen_of_one_session_needs_no_question() {
        let c = ctx(&[], None);
        let s = sessions();
        let place = Place { view: Some(super::super::View::Session), session: Some("1fe6aa00".into()), ..Default::default() };
        let env = Env { ctx: &c, sessions: &s, place: &place, is_dir: &|_| false };
        let (d, step) = start(registry::find("session.stop").unwrap(), &Args::new(), &env, 0.0);
        assert_eq!((step, d.args.get("session").map(String::as_str)), (Step::Ready, Some("1fe6aa00")));
    }

    #[test]
    fn a_fixed_choice_is_checked() {
        let c = ctx(&["shop"], Some("shop"));
        let place = Place::default();
        let env = Env { ctx: &c, sessions: &[], place: &place, is_dir: &|_| false };
        let (mut d, step) = start(registry::find("ci").unwrap(), &Args::new(), &env, 0.0);
        assert!(matches!(step, Step::Ask { ref text, .. } if text == "On or off?"), "{step:?}");
        assert!(matches!(answer(&mut d, "maybe", &env, 1.0), Step::Ask { ref text, .. } if text.starts_with("'maybe' is not on or off")));
        assert_eq!(answer(&mut d, "OFF", &env, 2.0), Step::Ready);
        assert_eq!(d.args.get("switch").map(String::as_str), Some("off"));
    }
}
