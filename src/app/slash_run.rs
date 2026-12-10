//! Runs a `/` command typed in the input field, for the selected sidebar row. The command sets
//! per row kind are in `crate::slash`. Each command goes one of these ways:
//! - a card: the result goes into the row's conversation (`crate::cards`);
//! - a dashboard action: it runs through the request layer, with the same checks as a typed
//!   request. A small change that is easy to undo, such as `/pin`, runs at once; an action that
//!   starts, answers or stops work still asks first;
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
            // Window commands run through `window_slash`, never from a row's field.
            Run::Key(..) => {}
            Run::Clear => {
                self.keep_chat();
                self.start_chat(crate::help_view::HelpView::default());
                self.info = Some("new conversation; /resume brings back the old one ".into());
            }
            Run::Resume => self.resume(cmd.name, &rest),
            Run::Notes => {
                let reply = self.saved_notes(&rest, crate::note::Mode::All);
                self.help.asked(text);
                self.help.replied(&reply);
                self.back_to_row();
            }
            Run::Card(card) => self.show_card(card),
            Run::Build => self.send_request(text),
            Run::Supervisor => match rest.as_str() {
                "stop" => self.key_action("supervisor.stop", Args::new(), text),
                "start" => self.send_request("start the supervisor"),
                _ => self.info = Some("type /supervisor start or /supervisor stop ".into()),
            },
            Run::Inbox => {
                self.back_to_row();
                self.inbox_open = true;
            }
            Run::Dashboard => {
                self.back_to_row();
                self.build_board = true;
            }
            Run::Connections => {
                self.back_to_row();
                // The box shows over the dashboard.
                self.build_board = true;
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
        self.typed_action(name, args, text);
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
                self.help.asked("/system");
                self.help.replied(&self.system_text());
                self.help.scroll = None;
                self.back_to_row();
            }
            Card::Sessions => {
                let card = crate::cards::sessions(&self.listed(), self.compact_window, now);
                self.chat_card(&card);
            }
        }
    }

    /// The `/system` card's text with the time of its reading.
    fn system_text(&self) -> String {
        let card = crate::cards::system(self.system.as_ref());
        card.text()
    }

    /// Updates the newest `/system` card after a new reading of the machine, while it is still
    /// the last message of jazari's chat. After a newer message, the card stays as it was.
    pub(crate) fn refresh_live_system(&mut self) {
        if !self.help.turns.last().is_some_and(|t| t.question == "/system" && t.answer.is_some()) {
            return;
        }
        let text = self.system_text();
        if let Some(t) = self.help.turns.last_mut() {
            t.answer = Some(text);
        }
    }

    /// Saves jazari's conversation when it has changed since it was saved last. The listing of
    /// `/resume` is not saved: it only helps to pick a conversation.
    pub(crate) fn keep_chat(&mut self) {
        let Some(dir) = self.chats.clone() else { return };
        let turns: Vec<crate::help_view::Turn> = self.help.turns.iter().filter(|t| !is_resume(&t.question)).cloned().collect();
        let mark = (turns.len(), turns.last().is_some_and(|t| t.answer.is_some()));
        if turns.is_empty() || mark == self.chat_saved {
            return;
        }
        let now = crate::now();
        let (id, started) = self.help.id.get_or_insert_with(|| (crate::chats::new_id(now), now)).clone();
        match crate::chats::save(&dir, &id, started, &turns) {
            Ok(()) => self.chat_saved = mark,
            Err(e) => self.error = Some(format!("couldn't save the conversation: {e:#} ")),
        }
    }

    /// Shows `help` as jazari's conversation. The rows' exchanges point into the old
    /// conversation's turns, so they go.
    fn start_chat(&mut self, help: crate::help_view::HelpView) {
        let open = self.help.open;
        self.help = help;
        self.help.open = open;
        self.chat_saved = (self.help.turns.len(), self.help.turns.last().is_some_and(|t| t.answer.is_some()));
        self.session_turns.clear();
    }

    /// `/resume`: lists the earlier conversations, and `/resume 2` loads the second one back.
    /// `name` is the command's name on this row: `resume`, or `chats` on jazari build.
    fn resume(&mut self, name: &str, rest: &str) {
        let Some(dir) = self.chats.clone() else { return };
        self.keep_chat();
        let current = self.help.id.as_ref().map(|(id, _)| id.clone());
        let list = crate::chats::list(&dir, current.as_deref());
        if rest.is_empty() {
            let text = if list.is_empty() {
                "No earlier conversations yet. /clear starts a new one and keeps this one.".to_string()
            } else {
                let mut lines = vec!["Earlier conversations, newest first:".to_string()];
                lines.extend(list.iter().enumerate().map(|(i, c)| format!("{:>2}  {}  {}  ({} turns)", i + 1, when(c.started), crate::hook::truncate(&c.first, 60), c.turns)));
                lines.push(format!("Type /{name} 1 to load the first one{}.", if current.is_some() { ". This conversation stays saved" } else { "" }));
                lines.join("\n")
            };
            self.help.asked(&format!("/{name}"));
            self.help.replied(&text);
            self.back_to_row();
            return;
        }
        let Some(pick) = rest.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| list.get(i)) else {
            self.info = Some(format!("type /{name} and a number from 1 to {} ", list.len().max(1)));
            return;
        };
        match crate::chats::load(&dir, &pick.id) {
            Ok((started, turns)) => {
                self.start_chat(crate::help_view::HelpView { turns, id: Some((pick.id.clone(), started)), ..Default::default() });
                self.info = Some(format!("loaded the conversation of {} ", when(started)));
                self.back_to_row();
            }
            Err(e) => self.error = Some(format!("couldn't load that conversation: {e:#} ")),
        }
    }

    /// `/notes <rest>`, or the same request from jazari's chat: runs it on the saved notes and
    /// returns the reply. A copy runs here, on the main thread, because it can write to the terminal.
    pub(crate) fn saved_notes(&mut self, rest: &str, mode: crate::note::Mode) -> String {
        let Some(dir) = self.saved_notes.clone() else { return "This dashboard reads no saved notes.".into() };
        let folder = self.note_folder();
        let out = crate::note::command(&dir, rest, &mut self.notes_listed, &folder, mode);
        let Some(text) = out.copy else { return out.reply };
        match crate::clipboard::copy(&text) {
            crate::clipboard::Copied::Native(_) => format!("Copied {text}"),
            crate::clipboard::Copied::Terminal => format!("Sent {text} to your terminal's clipboard"),
            crate::clipboard::Copied::Failed => format!("Couldn't reach a clipboard. {}", out.reply),
        }
    }

    /// The folder that a note taken now is about: the selected session's folder, else jazari's own.
    pub(crate) fn note_folder(&self) -> std::path::PathBuf {
        self.selected_session().map(|s| std::path::PathBuf::from(&s.cwd)).filter(|p| p.is_dir()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }

    /// A card in jazari's chat: the command as the question, the card as the answer.
    fn chat_card(&mut self, card: &crate::cards::Card) {
        self.help.asked(&card.title);
        self.help.replied(&card.text());
        self.help.scroll = None;
        self.back_to_row();
    }
}

/// Whether a turn is the listing of `/resume` (or `/chats` on jazari build).
fn is_resume(question: &str) -> bool {
    ["/resume", "/chats"].iter().any(|c| question == *c || question.strip_prefix(c).is_some_and(|r| r.starts_with(' ')))
}

/// A time as `8 Dec 18:30`, in local time.
fn when(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%-d %b %H:%M").to_string()).unwrap_or_default()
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
    fn a_typed_small_change_runs_at_once_and_a_stop_still_asks() {
        let mut app = app_with_session();
        app.run_slash("/ended");
        assert!(app.show_ended, "no y/n for a change that is easy to undo");
        assert!(!app.help.last().and_then(|e| e.answer.as_deref()).unwrap_or("").contains("Same as"));
        app.move_row(1);
        app.run_slash("/stop");
        assert!(app.help.last().and_then(|e| e.answer.as_deref()).unwrap_or("").contains("Same as"), "a stop asks first");
    }

    #[test]
    fn a_command_of_another_row_is_not_run_and_plain_text_passes_on() {
        let mut app = app_with_session();
        assert!(matches!(app.run_slash("/stop"), Some(Action::None)), "watch has no /stop");
        assert!(app.info.as_deref().unwrap_or("").contains("not a command here"));
        assert!(app.run_slash("hello there").is_none());
        assert!(app.run_slash("/home/me/code").is_none(), "a path is not a command");
        assert!(matches!(app.run_slash("/exit"), Some(Action::Quit)));
        assert!(matches!(app.run_slash("/quit"), Some(Action::None)), "only /exit exits");
    }

    #[test]
    fn the_newest_system_card_updates_and_an_older_one_stays_a_snapshot() {
        let mut app = app_with_session();
        app.run_slash("/system");
        assert!(app.help.last().unwrap().answer.as_deref().unwrap().contains("No reading yet"));
        app.system = Some(crate::system::Snapshot { mem_total: 16 << 30, mem_available: 4 << 30, ..Default::default() });
        app.refresh_live_system();
        let live = app.help.last().unwrap().answer.clone().unwrap();
        assert!(live.contains("Memory") && !live.contains("updated") && !live.contains("As of"), "the card has no time line: {live}");
        app.system = Some(crate::system::Snapshot { mem_total: 16 << 30, mem_available: 8 << 30, ..Default::default() });
        app.refresh_live_system();
        assert_ne!(app.help.last().unwrap().answer.as_deref(), Some(live.as_str()), "the newest card follows the reading");
        let live = app.help.last().unwrap().answer.clone().unwrap();
        app.run_slash("/sessions");
        app.system = Some(crate::system::Snapshot { mem_total: 16 << 30, mem_available: 2 << 30, ..Default::default() });
        app.refresh_live_system();
        assert_eq!(app.help.turns[0].answer.as_deref(), Some(live.as_str()), "a card that is not the newest message stays as it was");
    }

    #[test]
    fn the_empty_field_says_where_the_text_goes_on_each_row() {
        let mut app = app_with_session();
        assert_eq!(app.bar_placeholder(), "ask jazari · / for commands");
        app.move_row(1);
        let name = app.selected_session().unwrap().name();
        assert_eq!(app.bar_placeholder(), format!("message {name} · / for commands"));
        app.move_row(1);
        assert_eq!(app.bar_placeholder(), "tell the build team · / for commands");
    }

    #[test]
    fn clear_starts_a_new_chat() {
        let mut app = app_with_session();
        app.run_slash("/system");
        assert!(app.help.last().is_some());
        app.run_slash("/clear");
        assert!(app.help.last().is_none());
    }

    #[test]
    fn clear_keeps_the_old_conversation_and_resume_loads_it_back() {
        let mut app = app_with_session();
        let dir = std::env::temp_dir().join(format!("jazari-resume-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        app.chats = Some(dir.clone());
        app.help.asked("how do I quit?");
        app.help.replied("Type /quit.");
        app.run_slash("/clear");
        assert!(app.help.turns.is_empty());
        app.run_slash("/resume");
        let listing = app.help.last().unwrap().answer.clone().unwrap();
        assert!(listing.contains(" 1  ") && listing.contains("how do I quit?  (1 turns)"), "{listing}");
        app.keep_chat();
        assert_eq!(crate::chats::list(&dir, None).len(), 1, "the listing alone is not a conversation to keep");
        app.run_slash("/resume 1");
        assert_eq!(app.help.turns.len(), 1, "the loaded conversation, without the listing");
        assert_eq!(app.help.exchanges()[0].answer, "Type /quit.", "the chat engine's history follows the loaded conversation");
        app.help.asked("and pause?");
        app.help.replied("Type /pause.");
        app.keep_chat();
        let saved = crate::chats::list(&dir, None);
        assert_eq!((saved.len(), saved[0].turns), (1, 2), "the loaded conversation goes on in the same file");
        app.run_slash("/resume 9");
        assert!(app.info.as_deref().unwrap_or("").contains("a number from 1 to"));
        app.move_row(2);
        assert_eq!(app.slash_kind(), Kind::Build);
        app.run_slash("/clear");
        app.run_slash("/chats");
        let listing = app.help.last().unwrap().answer.clone().unwrap();
        assert!(listing.contains("Type /chats 1"), "jazari build keeps /resume for its tasks: {listing}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_saves_lists_adds_to_and_deletes_a_saved_note_on_every_row() {
        let mut app = app_with_session();
        let dir = std::env::temp_dir().join(format!("jazari-notes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let last = |app: &App| app.help.last().unwrap().answer.clone().unwrap();
        app.run_slash("/notes");
        assert_eq!(last(&app), "This dashboard reads no saved notes.");
        app.saved_notes = Some(dir.clone());
        app.run_slash("/notes new PR 12 waits for review\nThen deploy.");
        assert!(last(&app).starts_with("Saved the note \"PR 12 waits for review\""), "{}", last(&app));
        app.run_slash("/notes");
        assert!(last(&app).contains(" 1  ") && last(&app).contains("PR 12 waits for review"), "{}", last(&app));
        app.run_slash("/notes add 1 review done");
        app.run_slash("/notes 1");
        assert!(last(&app).contains("Then deploy.") && last(&app).contains("review done"), "{}", last(&app));
        let listed = app.run_window("notes.saved", &Args::new(), None);
        assert!(matches!(listed, Action::None) && last(&app).contains("PR 12 waits for review"), "jazari's chat lists the notes too");
        // jazari's chat reads notes with no yes, so its text can't change one, and a change waits for a ticket.
        let mut rm = Args::new();
        rm.insert("text".into(), "rm 1".into());
        app.run_window("notes.saved", &rm, None);
        assert!(last(&app).starts_with("Reading notes here only lists"), "{}", last(&app));
        let mut one = Args::new();
        one.insert("id".into(), "1".into());
        app.run_window("note.remove", &one, None);
        assert_eq!(last(&app), "That needs a confirmation first.");
        one.insert("text".into(), "more".into());
        app.run_window("note.add", &one, None);
        assert_eq!(last(&app), "That needs a confirmation first.");
        assert_eq!(crate::note::all(&dir).len(), 1, "the note is still there");
        app.run_slash("/notes rm 1");
        assert!(last(&app).starts_with("Deleted the note"), "{}", last(&app));
        for kind in [Kind::Watch, Kind::Session, Kind::Build, Kind::Team] {
            assert!(crate::slash::commands(kind).iter().any(|c| c.name == "notes" && c.run == Run::Notes), "{kind:?}");
        }
        assert!(crate::slash::commands(Kind::Watch).iter().any(|c| c.name == "recent"), "the dashboard's own notes moved to /recent");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
