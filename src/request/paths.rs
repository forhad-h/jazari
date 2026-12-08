//! The request layer for Telegram and the build shell. They share the build commands
//! (`commands::Ops`), so their drafts and held actions live in jazari's store, and a reply is a
//! `commands::Reply` with buttons.
//!
//! A plain message goes through steps 1 to 4 first: an open draft, a whole phrase, or the fuzzy
//! match, with no model call. When they find nothing, the message goes on to the sorting call
//! of `commands.rs`, as before, which also knows feedback, ideas and answers to tasks.

use super::{Env, From, Pending, Place, Request, Turn, View, draft, gate, model};
use crate::jazari::classify::{Held, Kind};
use crate::jazari::commands::{self, Ctx, Ops, Reply, Surface};
use crate::jazari::intent;

/// The button choice of an action that the request layer holds.
pub const CHOICE: &str = "request";
/// The slot in the command of a held action that waits for the authenticator code. A typed
/// 6-digit line fills it (`shell::pick`), and no list of choices shows it.
pub const CODE_SLOT: &str = "{code}";

/// The place for one message from Telegram or the build shell.
pub struct Remote<'a> {
    pub ops: &'a dyn Ops,
    pub from: From,
    /// jazari's data folder, for the alias memory. None in tests.
    pub data: Option<std::path::PathBuf>,
}

impl<'a> Remote<'a> {
    pub fn new(ops: &'a dyn Ops, from: From) -> Self {
        let data = if cfg!(test) { None } else { Some(crate::data_dir()) };
        Remote { ops, from, data }
    }

    fn surface(&self) -> Surface {
        self.from.surface()
    }
}

impl Env for Remote<'_> {
    fn ctx(&self) -> Ctx {
        self.ops.context()
    }
    fn is_dir(&self, path: &std::path::Path) -> bool {
        self.ops.is_dir(path)
    }
    fn draft(&self) -> Option<draft::Draft> {
        self.ops.draft(self.surface()).map(|d| draft::Draft { action: d.command, args: d.args, asking: d.asking, at: d.at })
    }
    fn set_draft(&self, d: Option<&draft::Draft>) -> Result<(), String> {
        let d = d.map(|d| intent::Draft { command: d.action.clone(), args: d.args.clone(), asking: d.asking.clone(), at: d.at });
        self.ops.set_draft(self.surface(), d.as_ref()).map_err(|e| e.to_string())
    }
    fn hold(&self, p: &Pending) -> Result<String, String> {
        let text = serde_json::to_string(p).map_err(|e| e.to_string())?;
        self.ops.hold(&Held { text, product: None, task: None, at: p.at }).map_err(|e| e.to_string())
    }
    fn take(&self, key: &str) -> Option<Pending> {
        self.ops.take(key).ok().flatten().and_then(|h| serde_json::from_str(&h.text).ok())
    }
    fn aliases(&self) -> Vec<(String, String)> {
        self.data.as_ref().map(|d| model::load_aliases(&model::aliases_path(d))).unwrap_or_default()
    }
    fn remember(&self, key: &str, action: &str) {
        if let Some(d) = &self.data
            && let Err(e) = model::save_alias(&model::aliases_path(d), key, action)
        {
            eprintln!("jazari: couldn't save the phrase: {e:#}");
        }
    }
    fn ops(&self) -> Option<&dyn Ops> {
        Some(self.ops)
    }
    fn asks_presence(&self) -> bool {
        self.from != From::Telegram
    }
    fn factor(&self) -> gate::Factor {
        if self.from == From::Telegram { gate::Factor::Presence } else { self.ops.second_factor() }
    }
    fn check_code(&self, request: &str, until: f64, code: &str) -> Result<(), String> {
        self.ops.check_code(request, until, code)
    }
    fn tasks_waiting(&self) -> bool {
        self.ops.tasks_waiting()
    }
    fn setting(&self) -> Option<&dyn super::settings::Backend> {
        // Tests have no data folder, and never change the machine's settings.
        self.data.as_ref().map(|_| &super::settings::Real as &dyn super::settings::Backend)
    }
    /// "help" alone is the list of commands. A question about the work is answered from what
    /// `/status` and `/tasks` show.
    fn help(&self, question: &str) -> String {
        let q = question.trim().trim_start_matches('/').to_ascii_lowercase();
        if q.is_empty() || q == "help" || q == "commands" {
            return commands::help(None, self.surface());
        }
        let v = self.ops.sort(question, true);
        if v.kind == Kind::Question { v.answer } else { "Sorry, I couldn't answer that now. /status and /tasks show the work.".into() }
    }
    fn forget_aliases(&self, _ticket: &gate::Ticket) -> Result<String, String> {
        let Some(d) = &self.data else { return Err("There is no phrase memory here.".into()) };
        match model::clear_aliases(&model::aliases_path(d)) {
            Ok(n) => Ok(format!("Forgot {n} phrases.")),
            Err(e) => Err(format!("Couldn't forget the phrases: {e:#}")),
        }
    }
}

/// A turn as a reply with buttons. A held action gets "Run it" and "No".
pub fn reply_of(turn: Turn) -> Option<Reply> {
    Some(match turn {
        Turn::Answer { text, choices } | Turn::Done { text, choices } => Reply { text, buttons: choices, failed: false },
        Turn::Ask { question, choices } => Reply { text: question, buttons: choices, failed: false },
        // The code is typed as the next line; the hidden button holds the command it fills.
        Turn::Confirm { what, same_as, key, ask: gate::Ask::Code, .. } => Reply {
            text: format!("{what}? (same as {same_as})\nType the 6-digit code from your authenticator app to run it."),
            buttons: vec![("No".into(), format!("/confirm {key} no")), ("code".into(), format!("/confirm {key} code {CODE_SLOT}"))],
            failed: false,
        },
        Turn::Confirm { what, same_as, key, .. } => Reply {
            text: format!("{what}? (same as {same_as})"),
            buttons: vec![("Run it".into(), format!("/confirm {key} {CHOICE}")), ("No".into(), format!("/confirm {key} no"))],
            failed: false,
        },
        Turn::Refused { why } => Reply { text: why, buttons: Vec::new(), failed: true },
        Turn::Window { .. } => Reply { text: "That works only in the jazari dashboard.".into(), buttons: Vec::new(), failed: true },
        Turn::Model | Turn::Step(_) => return None,
    })
}

/// Steps 1 to 4 for a plain message. None: they found nothing, so the sorting call goes next.
pub fn quick(text: &str, from: From, ops: &dyn Ops) -> Option<Reply> {
    let env = Remote::new(ops, from.clone());
    let view = if from == From::Telegram { None } else { Some(View::Build) };
    let req = Request { text: text.to_string(), from, place: Place { view, product: ops.context().current, ..Default::default() }, images: Vec::new() };
    reply_of(super::quick(&req, &env))
}

/// The hook of `commands::plain`: Telegram, or the build shell from the keyboard.
pub fn plain(text: &str, surface: Surface, ops: &dyn Ops) -> Option<Reply> {
    quick(text, if surface == Surface::Telegram { From::Telegram } else { From::Shell { tty: true } }, ops)
}

/// The authenticator code for a held action, typed in the build shell or the Build view.
pub fn confirmed_code(held: &str, surface: Surface, ops: &dyn Ops, code: &str) -> Reply {
    let Ok(p) = serde_json::from_str::<Pending>(held) else {
        return Reply { text: "That choice is broken. Ask again.".into(), buttons: Vec::new(), failed: true };
    };
    if p.from.surface() != surface || p.from == From::Telegram {
        return Reply { text: "That choice belongs to another chat. Ask again here.".into(), buttons: Vec::new(), failed: true };
    }
    let env = Remote::new(ops, p.from.clone());
    reply_of(super::confirm_pending(p, gate::Proof::Code(code.trim().to_string()), &env)).unwrap_or_default()
}

/// A tap on "Run it" for a held action. `proof` gives the Touch ID check where the path has one;
/// without it, an action that needs the check is refused.
pub fn confirmed(held: &str, surface: Surface, ops: &dyn Ops, presence: Option<&dyn Fn(&str) -> gate::Proof>) -> Reply {
    let Ok(p) = serde_json::from_str::<Pending>(held) else {
        return Reply { text: "That button is broken. Send the message again.".into(), buttons: Vec::new(), failed: true };
    };
    // A held action runs only on the path that asked for it.
    if p.from.surface() != surface {
        return Reply { text: "That choice belongs to another chat. Ask again here.".into(), buttons: Vec::new(), failed: true };
    }
    let env = Remote::new(ops, p.from.clone());
    let proof = match super::asks(&p, &env) {
        gate::Ask::Presence => match presence {
            Some(check) => check(&super::reason(&p, &env)),
            None => gate::Proof::NoPresence,
        },
        _ => gate::Proof::Tapped,
    };
    reply_of(super::confirm_pending(p, proof, &env)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_step_is_no_reply() {
        assert!(reply_of(Turn::Step("reading #4…".into())).is_none());
    }
    use crate::jazari::commands::tests::FakeOps;

    fn ops(products: &[&str]) -> FakeOps {
        FakeOps { ctx: Ctx { products: products.iter().map(|p| p.to_string()).collect(), current: products.first().map(|p| p.to_string()) }, ..Default::default() }
    }

    fn key(r: &Reply) -> String {
        r.buttons[0].1.split_whitespace().nth(1).unwrap().to_string()
    }

    #[test]
    fn telegram_gets_the_host_only_reply_for_a_manual_session() {
        let o = ops(&["shop"]);
        for text in ["stop this session", "interrupt session 1fe6aa00", "stop session"] {
            let r = plain(text, Surface::Telegram, &o).unwrap_or_else(|| panic!("{text}"));
            assert!(r.failed && r.text == commands::HOST_ONLY, "{text}: {r:?}");
        }
        assert!(o.log.borrow().is_empty());
    }

    #[test]
    fn a_fuzzy_request_in_telegram_waits_for_run_it_then_runs() {
        let o = ops(&["shop"]);
        let r = plain("suspend the work for 2h", Surface::Telegram, &o).unwrap();
        assert_eq!(r.text, "Start no new task for 2h? (same as /pause 2h)");
        assert_eq!(r.buttons[0].0, "Run it");
        assert!(o.log.borrow().is_empty());
        let held = o.take(&key(&r)).unwrap().unwrap();
        let done = confirmed(&held.text, Surface::Telegram, &o, None);
        assert!(!done.failed, "{done:?}");
        assert_eq!(*o.log.borrow(), ["pause Some(\"2h\")"]);
        // The same choice can't run from the build shell.
        let r = plain("suspend the work", Surface::Telegram, &o).unwrap();
        let held = o.take(&key(&r)).unwrap().unwrap();
        assert!(confirmed(&held.text, Surface::Terminal, &o, None).failed);
    }

    #[test]
    fn a_text_that_no_step_places_goes_on_to_the_sorting_call() {
        let o = ops(&["shop"]);
        assert!(plain("keep the screen text short", Surface::Telegram, &o).is_none());
        assert!(plain("is the login page done?", Surface::Telegram, &o).is_none());
    }

    #[test]
    fn the_build_shell_asks_for_touch_id_through_its_own_check() {
        let o = ops(&["shop"]);
        let r = plain("approve task 14", Surface::Terminal, &o).unwrap();
        let held = o.take(&key(&r)).unwrap().unwrap();
        let failed = |_: &str| gate::Proof::Presence(false);
        assert!(confirmed(&held.text, Surface::Terminal, &o, Some(&failed)).failed);
        let r = plain("approve task 14", Surface::Terminal, &o).unwrap();
        let held = o.take(&key(&r)).unwrap().unwrap();
        assert!(confirmed(&held.text, Surface::Terminal, &o, None).failed, "no check, no approval");
        let r = plain("approve task 14", Surface::Terminal, &o).unwrap();
        let held = o.take(&key(&r)).unwrap().unwrap();
        let passed = |_: &str| gate::Proof::Presence(true);
        assert!(!confirmed(&held.text, Surface::Terminal, &o, Some(&passed)).failed);
        assert_eq!(*o.log.borrow(), ["decide 14 true"]);
    }

    #[test]
    fn telegram_requests_meet_the_board_rules_before_the_gate() {
        let o = ops(&["shop"]);
        // A manual session, a computer-only action and a dashboard window: refused, and nothing
        // is held for a confirmation.
        for text in ["stop this session", "tell session 1fe6aa00 run the tests", "add project ~/code/shop", "close the product shop", "show ended"] {
            let r = plain(text, Surface::Telegram, &o);
            if let Some(r) = &r {
                assert!(r.failed || r.buttons.is_empty(), "{text}: {r:?}");
                assert!(!r.buttons.iter().any(|b| b.1.ends_with(CHOICE)), "{text}: no Run it");
            }
        }
        assert!(o.held.borrow().is_empty(), "nothing reached the gate");
        assert!(o.log.borrow().is_empty(), "nothing ran");
        assert_eq!(plain("stop this session", Surface::Telegram, &o).unwrap().text, commands::HOST_ONLY);
        assert!(plain("close the product shop", Surface::Telegram, &o).unwrap().text.contains("only at your computer"));
        // jazari's own sandbox work still works there.
        assert!(!plain("pause task 4", Surface::Telegram, &o).unwrap().failed);
    }
}
