//! `jazari ask "<request>"`: one request in plain English from the command line, and the place
//! that the command line and the dashboard share: jazari's products from the store, the
//! sessions on this computer, the alias memory and the real model call.
//!
//! In a terminal, a missing detail is asked on the next line, and a change asks y/N, then what
//! the gate asks. With no terminal, as when a Claude Code session runs it, a change runs
//! nothing: the reply names the command line, and the command check asks the founder before a
//! session runs that line.

use super::{Env, From, Known, Pending, Place, Request, Turn, draft, gate, model};
use crate::jazari::commands::{Ctx, Machine, Ops};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// What a request on this computer keeps between turns: the open draft and the held actions.
#[derive(Default)]
pub struct State {
    pub draft: Option<draft::Draft>,
    pub held: HashMap<String, Pending>,
    pub next: u64,
}

/// The place for requests on this computer: the dashboard and `jazari ask`.
#[derive(Clone)]
pub struct Local {
    pub machine: Arc<Machine>,
    pub sessions: Vec<Known>,
    pub state: Arc<Mutex<State>>,
    /// jazari's data folder, for the alias memory.
    pub data: PathBuf,
    /// Where the founder is, for the help answer: "the session list".
    pub place: String,
    /// The earlier questions and answers of the conversation, for the help answer.
    pub history: Vec<crate::help_chat::Exchange>,
    /// No store, no model and no alias memory: the dashboard's tests.
    pub offline: bool,
}

impl Local {
    pub fn new(sessions: Vec<Known>) -> Self {
        Local { machine: Arc::new(Machine::default()), sessions, state: Arc::default(), data: crate::data_dir(), place: String::new(), history: Vec::new(), offline: false }
    }
}

/// The sessions on this computer, as a request can name them.
pub fn known(sessions: &HashMap<String, crate::model::Session>) -> Vec<Known> {
    let mut out: Vec<Known> = sessions
        .values()
        .map(|s| Known {
            id: s.id.clone(),
            name: s.name(),
            project: s.project(),
            ended: s.status == crate::model::Status::Ended,
            jazari: s.worker().is_some() || s.team().is_some(),
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

impl Env for Local {
    fn ctx(&self) -> Ctx {
        if self.offline { Ctx::default() } else { self.machine.context() }
    }
    fn sessions(&self) -> Vec<Known> {
        self.sessions.clone()
    }
    fn draft(&self) -> Option<draft::Draft> {
        self.state.lock().ok()?.draft.clone()
    }
    fn set_draft(&self, d: Option<&draft::Draft>) -> Result<(), String> {
        let mut s = self.state.lock().map_err(|_| "the request state is broken".to_string())?;
        s.draft = d.cloned();
        Ok(())
    }
    fn hold(&self, p: &Pending) -> Result<String, String> {
        let mut s = self.state.lock().map_err(|_| "the request state is broken".to_string())?;
        s.next += 1;
        let key = format!("r{}", s.next);
        s.held.insert(key.clone(), p.clone());
        Ok(key)
    }
    fn take(&self, key: &str) -> Option<Pending> {
        self.state.lock().ok()?.held.remove(key)
    }
    fn aliases(&self) -> Vec<(String, String)> {
        if self.offline {
            return Vec::new();
        }
        model::load_aliases(&model::aliases_path(&self.data))
    }
    fn remember(&self, key: &str, action: &str) {
        if self.offline {
            return;
        }
        if let Err(e) = model::save_alias(&model::aliases_path(&self.data), key, action) {
            eprintln!("jazari: couldn't save the phrase: {e:#}");
        }
    }
    fn ops(&self) -> Option<&dyn Ops> {
        (!self.offline).then_some(self.machine.as_ref() as &dyn Ops)
    }
    fn help(&self, question: &str) -> String {
        if self.offline {
            return crate::help_chat::NOTHING_FOUND.into();
        }
        match crate::help_chat::answer(question, &self.history, &self.place, &crate::help_chat::claude_runner()) {
            Ok(text) | Err(text) => text,
        }
    }
    fn help_images(&self, question: &str, images: &[(usize, PathBuf)]) -> String {
        if self.offline {
            return crate::help_chat::NOTHING_FOUND.into();
        }
        match crate::help_chat::answer_with_images(question, images, &self.history, &self.place, &crate::help_chat::claude_image_runner()) {
            Ok(text) | Err(text) => text,
        }
    }
    fn model(&self, system: &str, prompt: &str, schema: &str) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(!self.offline, "offline");
        model::claude(system, prompt, schema)
    }
    fn factor(&self) -> gate::Factor {
        if self.offline { gate::Factor::Presence } else { crate::instruct::factor(&crate::instruct::Env::real()) }
    }
    fn check_code(&self, request: &str, until: f64, code: &str) -> Result<(), String> {
        if self.offline {
            return gate::no_code(code);
        }
        let store = crate::jazari::open().map_err(|e| format!("Couldn't open jazari's data: {e:#}"))?;
        let secret = crate::totp::load();
        crate::instruct::check_code(&store, secret.as_deref(), request, until, code, crate::now()).map_err(|e| format!("Couldn't check the code: {e:#}"))?
    }
    fn setting(&self) -> Option<&dyn super::settings::Backend> {
        (!self.offline).then_some(&super::settings::Real as &dyn super::settings::Backend)
    }
    fn tasks_waiting(&self) -> bool {
        // Without the store, assume that tasks wait: the stricter rule.
        self.offline || !matches!(crate::jazari::open().and_then(|s| s.queued_all()), Ok(0))
    }
    fn forget_aliases(&self, _ticket: &gate::Ticket) -> Result<String, String> {
        match model::clear_aliases(&model::aliases_path(&self.data)) {
            Ok(0) => Ok("jazari had learned no phrases.".into()),
            Ok(n) => Ok(format!("Forgot {n} phrases. jazari asks the model again for them.")),
            Err(e) => Err(format!("Couldn't forget the phrases: {e:#}")),
        }
    }
}

/// How a turn prints on the command line, and whether it counts as a success.
pub fn render(turn: &Turn) -> (String, bool) {
    let numbered = |choices: &[(String, String)]| choices.iter().enumerate().map(|(i, (label, _))| format!("  {}. {label}", i + 1)).collect::<Vec<_>>().join("\n");
    match turn {
        Turn::Answer { text, choices } | Turn::Done { text, choices } if choices.is_empty() => (text.clone(), true),
        Turn::Answer { text, choices } | Turn::Done { text, choices } => (format!("{text}\n{}", numbered(choices)), true),
        Turn::Ask { question, choices } if choices.is_empty() => (question.clone(), true),
        Turn::Ask { question, choices } => (format!("{question}\n{}", numbered(choices)), true),
        Turn::Confirm { what, same_as, .. } => (format!("{what}? (same as {same_as})"), true),
        Turn::Refused { why } => (why.clone(), false),
        Turn::Window { .. } | Turn::Model => (String::new(), true),
    }
}

/// Runs a window action that the command line can do: a message, a stop or an interrupt.
fn run_window(action: &str, args: &super::Args, ticket: Option<gate::Ticket>, live: &HashMap<String, crate::model::Session>) -> Result<String, String> {
    let id = args.get("session").cloned().unwrap_or_default();
    let session = live.get(&id);
    let name = session.map_or_else(|| id.chars().take(8).collect(), |s| s.name());
    let Some(_ticket) = ticket else { return Err("That works only in the jazari dashboard.".into()) };
    match action {
        "session.message" => match crate::channel::tell_and_wake(&id, args.get("text").map_or("", String::as_str)) {
            Ok(true) => Ok(format!("Queued for {name}, and sent a wake-up to the idle session.")),
            Ok(false) => Ok(format!("Queued for {name}: Claude reads it at the next tool call or when its turn ends.")),
            Err(e) => Err(format!("Couldn't queue the message: {e:#}")),
        },
        "session.stop" => crate::channel::request_stop(&id).map(|()| format!("{name} stops before its next tool call; `claude --resume {id}` continues it.")).map_err(|e| format!("Couldn't stop {name}: {e:#}")),
        "session.interrupt" => match session {
            Some(s) => crate::channel::interrupt(s).map(|()| format!("Interrupted {name}.")).map_err(|e| format!("Couldn't interrupt {name}: {e:#}")),
            None => Err(format!("{name} is no longer running.")),
        },
        _ => Err("That works only in the jazari dashboard.".into()),
    }
}

fn read_line() -> Option<String> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok().filter(|n| *n > 0)?;
    Some(line.trim().to_string())
}

/// `jazari ask "<request>"`.
pub fn run(words: &[String]) -> anyhow::Result<()> {
    use std::io::{IsTerminal, Write};
    let text = words.join(" ");
    anyhow::ensure!(!text.trim().is_empty(), "say what you want, such as: jazari ask \"pause the build work for 2h\"");
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let live = crate::live::load_sessions(true);
    let mut env = Local::new(known(&live));
    env.place = "the command line".into();
    let mut req = Request { text, from: From::Cli { tty }, place: Place::default(), images: Vec::new() };
    loop {
        let turn = super::handle(&req, &env);
        let (out, _) = render(&turn);
        match turn {
            Turn::Ask { choices, .. } => {
                println!("{out}");
                if !tty {
                    anyhow::bail!("Give that detail in the request and ask again.");
                }
                print!("› ");
                let _ = std::io::stdout().flush();
                let Some(line) = read_line() else { return Ok(()) };
                // A number picks a choice.
                let picked = line.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| choices.get(i)).map(|c| c.1.clone());
                req.text = picked.unwrap_or(line);
            }
            Turn::Confirm { ask, tap, key, .. } => {
                println!("{out}");
                if tap {
                    print!("Run it? [y/N] ");
                    let _ = std::io::stdout().flush();
                    let yes = read_line().is_some_and(|l| matches!(l.to_ascii_lowercase().as_str(), "y" | "yes"));
                    if !yes {
                        println!("{}", render(&super::decline(&key, &env)).0);
                        return Ok(());
                    }
                }
                let proof = match ask {
                    gate::Ask::Presence if !crate::presence::available() => gate::Proof::NoPresence,
                    gate::Ask::Presence => gate::Proof::Presence(crate::presence::confirm(&out)),
                    gate::Ask::Code => {
                        print!("Authenticator code: ");
                        let _ = std::io::stdout().flush();
                        gate::Proof::Code(read_line().unwrap_or_default())
                    }
                    _ => gate::Proof::Tapped,
                };
                let next = super::confirm(&key, proof, &env);
                return finish(next, &live);
            }
            turn => return finish(turn, &live),
        }
    }
}

fn finish(turn: Turn, live: &HashMap<String, crate::model::Session>) -> anyhow::Result<()> {
    let result = match turn {
        Turn::Window { action, args, ticket } => run_window(action, &args, ticket, live),
        turn => match render(&turn) {
            (text, true) => Ok(text),
            (text, false) => Err(text),
        },
    };
    match result {
        Ok(text) => {
            println!("{text}");
            Ok(())
        }
        Err(why) => anyhow::bail!(why),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fake, req};
    use super::super::{View, handle};
    use super::*;

    #[test]
    fn with_no_terminal_a_change_prints_its_command_line_and_runs_nothing() {
        let f = Fake::new(&["shop"]);
        let (out, ok) = render(&handle(&req("pause the build work for 2h", From::Cli { tty: false }, View::List), &f));
        assert!(!ok);
        assert!(out.contains("`jazari build pause 2h`"), "{out}");
        assert!(f.ran().is_empty());
        let (out, ok) = render(&handle(&req("stop 1fe6aa00", From::Cli { tty: false }, View::List), &f));
        assert!(!ok && out.contains("jazari watch tell"), "{out}");
    }

    #[test]
    fn a_read_prints_with_command_lines_in_place_of_slash_commands() {
        let f = Fake::new(&["shop"]);
        let (out, ok) = render(&handle(&req("/help", From::Cli { tty: false }, View::List), &f));
        assert!(ok);
        assert!(!out.is_empty());
    }

    #[test]
    fn choices_print_as_a_numbered_list() {
        let t = Turn::Ask { question: "Which product?".into(), choices: vec![("shop".into(), "shop".into()), ("notes".into(), "notes".into())] };
        assert_eq!(render(&t), ("Which product?\n  1. shop\n  2. notes".to_string(), true));
    }
}
