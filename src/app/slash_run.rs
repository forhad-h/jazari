//! Runs a `/` command typed in the input field, for the selected sidebar row. The command sets
//! per row kind are in `crate::slash`. Each command goes one of these ways:
//! - a card: the result goes into the row's conversation (`crate::cards`);
//! - a dashboard action: it runs through the request layer, with the same checks as a typed
//!   request, so an action that changes something still asks first;
//! - a build command: the text goes to the request layer unchanged.

use super::{Action, App};
use crate::model::Group;
use crate::request::Args;
use crate::sidebar::Row;
use crate::slash::{Card, Kind, Run};

impl App {
    /// The command set of the selected row.
    pub(crate) fn slash_kind(&self) -> Kind {
        match self.row {
            Row::Watch => Kind::Watch,
            Row::Build => Kind::Build,
            Row::Session => match self.selected_session() {
                Some(s) if Group::of(s) == Group::Jazari => Kind::Team,
                _ => Kind::Session,
            },
        }
    }

    /// Runs `text` when it is a `/` command of the selected row. None when it is not one, so that
    /// the caller sends the text on as before.
    pub(super) fn run_slash(&mut self, text: &str) -> Option<Action> {
        let text = text.trim();
        if !crate::request::slash(text) {
            return None;
        }
        let kind = self.slash_kind();
        let Some((cmd, rest)) = crate::slash::parse(kind, text) else {
            // On jazari build and a team row, the request layer knows every build command.
            if matches!(kind, Kind::Build | Kind::Team) {
                return None;
            }
            let name = text.split_whitespace().next().unwrap_or(text);
            self.info = Some(format!("{name} is not a command here; type / to see the commands "));
            return Some(Action::None);
        };
        match cmd.run {
            Run::Quit => return Some(self.quit_action()),
            Run::Clear => {
                self.help = crate::help_view::HelpView::default();
                self.info = Some("new conversation ".into());
            }
            Run::Card(card) => self.show_card(card),
            Run::Build => self.send_request(text),
            Run::Supervisor => match rest.as_str() {
                "stop" => self.key_action("supervisor.stop", Args::new(), text),
                "start" => self.send_request("start the supervisor"),
                _ => self.info = Some("type /supervisor start or /supervisor stop ".into()),
            },
            Run::Connections => {
                self.back_to_row();
                if let Some(build) = self.build.as_mut() {
                    build.open_connections();
                }
            }
            Run::Attention => match crate::attention::Mode::parse(&rest) {
                Some(mode) => {
                    self.attention = mode;
                    self.signals.reset();
                    match crate::settings::set_attention(mode) {
                        Ok(()) => self.info = Some(format!("attention: {} ", mode.as_str())),
                        Err(e) => self.error = Some(format!("couldn't save the attention setting: {e}")),
                    }
                }
                None => self.info = Some(format!("attention is {}; type /attention tint, frame or off ", self.attention.as_str())),
            },
            Run::Action(name) => self.slash_action(name, &rest, text),
        }
        Some(Action::None)
    }

    /// A dashboard action from the registry, with the details that the typed text gives.
    fn slash_action(&mut self, name: &'static str, rest: &str, text: &str) {
        let mut args = Args::new();
        let name = match (name, rest) {
            ("alerts.on", "off") => "alerts.off",
            ("alerts.on", "on" | "") => "alerts.on",
            ("alerts.on", _) => return self.info = Some("type /alerts on or /alerts off ".into()),
            (n, _) => n,
        };
        if name.starts_with("session.") || name == "resume.cancel" || name == "view.board" {
            let Some(id) = self.selected_session().map(|s| s.id.clone()) else { return };
            args.insert("session".into(), id);
        }
        if !rest.is_empty() {
            let slot = match name {
                "list.sort" => "sort",
                "help" => "text",
                _ => "text",
            };
            args.insert(slot.into(), rest.to_string());
        }
        self.key_action(name, args, text);
    }

    /// Makes a card and puts it into the selected row's conversation.
    fn show_card(&mut self, card: Card) {
        let now = crate::now();
        match card {
            Card::Info => {
                let Some(s) = self.selected_run().or_else(|| self.selected_session()) else { return };
                let waiting = self.waiting_prompt().map(|r| if r.questions.is_empty() { format!("a permission prompt: {}", r.tool) } else { "a question".to_string() });
                let card = crate::cards::info(s, self.compact_window, waiting.as_deref(), now);
                let id = self.selected_session().map_or_else(|| s.id.clone(), |s| s.id.clone());
                self.cards.entry(id).or_default().push(card);
                self.session_scroll = None;
            }
            Card::System => {
                let d = crate::cards::Dashboard { alerts_on: self.alerts_on, attention: self.attention, mouse_wheel: self.mouse_wheel };
                let card = crate::cards::system(self.system.as_ref(), self.rate_limits(), &d);
                self.chat_card(&card);
            }
            Card::Sessions => {
                let card = crate::cards::sessions(&self.listed(), self.compact_window, now);
                self.chat_card(&card);
            }
        }
    }

    /// A card in jazari's chat: the command as the question, the card as the answer.
    fn chat_card(&mut self, card: &crate::cards::Card) {
        self.help.asked(&card.title);
        self.help.replied(&card.text());
        self.help.scroll = None;
        self.back_to_row();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Origin, Session, Status};

    fn app_with_session() -> App {
        let mut app = App::for_tests();
        let mut s = Session::new("a", 1.0);
        s.cwd = "/p/a".into();
        s.status = Status::Idle;
        s.origin = Origin::You;
        app.sessions.insert("a".into(), s);
        app
    }

    #[test]
    fn a_card_command_puts_its_card_into_the_rows_conversation() {
        let mut app = app_with_session();
        assert!(matches!(app.run_slash("/sessions"), Some(Action::None)));
        let last = app.help.last().unwrap();
        assert_eq!(last.question, "/sessions");
        assert!(last.answer.as_deref().unwrap_or("").contains("idle"));
        app.move_row(1);
        assert_eq!(app.slash_kind(), Kind::Session);
        app.run_slash("/info");
        assert_eq!(app.cards.get("a").map(Vec::len), Some(1), "the card belongs to the session");
    }

    #[test]
    fn a_command_of_another_row_is_not_run_and_plain_text_passes_on() {
        let mut app = app_with_session();
        assert!(matches!(app.run_slash("/stop"), Some(Action::None)), "watch has no /stop");
        assert!(app.info.as_deref().unwrap_or("").contains("not a command here"));
        assert!(app.run_slash("hello there").is_none());
        assert!(app.run_slash("/home/me/code").is_none(), "a path is not a command");
        assert!(matches!(app.run_slash("/quit"), Some(Action::Quit)));
    }

    #[test]
    fn clear_starts_a_new_chat() {
        let mut app = app_with_session();
        app.run_slash("/system");
        assert!(app.help.last().is_some());
        app.run_slash("/clear");
        assert!(app.help.last().is_none());
    }
}
