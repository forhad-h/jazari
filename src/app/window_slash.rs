//! `/` commands for the windows over the conversation that keep their own keys, such as the
//! Launch command window, the share view or disk cleanup. Every terminal sends `/` and the
//! letters, so no window needs a single-letter shortcut:
//! - `/` opens the input field with the window's commands (`crate::slash::Window`);
//! - a command passes the window the key of its old shortcut, so the window's own handler does
//!   the work;
//! - a plain letter does nothing there, and the status line points to `/`.
//!
//! A window that takes text, such as a form or a line being edited, or that asks a yes/no
//! question, gets every key as before.

use super::{Action, App, View};
use crate::input_bar::Key;
use crate::slash::{Kind, Window};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    /// The window that has the keys and takes no text now, so that its actions are `/` commands.
    /// The order is the order in which `on_key` hands keys to the windows.
    pub(crate) fn window_commands(&self) -> Option<Window> {
        if let Some(s) = &self.share {
            return (!s.takes_text()).then_some(Window::Share);
        }
        if let Some(p) = &self.prompt_view {
            return (!p.takes_text()).then_some(Window::Prompt);
        }
        if let Some(p) = &self.rules_picker {
            return p.deleting.is_none().then_some(Window::Launch);
        }
        if self.compose.is_some() || self.answer_view.is_some() || self.control.is_some() {
            return None;
        }
        if self.reply.is_some() {
            return Some(Window::Reply);
        }
        match self.view {
            View::Settings => self.settings.as_ref().filter(|s| !s.takes_text()).map(|_| Window::Settings),
            View::Clean => self.clean.as_ref().filter(|c| c.confirm.is_none()).map(|_| Window::Clean),
            View::Usage => Some(Window::Usage),
            View::Build if self.build.as_ref().is_some_and(|b| b.conn_open) => Some(Window::Connections),
            View::Board => Some(Window::Board),
            View::History if !self.at_base() => Some(Window::Details),
            _ => None,
        }
    }

    /// `/` and the plain letters of a window that has the keys. None leaves the key to the
    /// window, as before.
    pub(super) fn window_slash_key(&mut self, key: KeyEvent) -> Option<Action> {
        if self.window_passing {
            return None;
        }
        let window = self.window_commands();
        if self.window_line {
            let Some(w) = window else {
                self.close_window_line();
                return None;
            };
            self.bar.kind = Kind::Window(w);
            return Some(match self.bar.on_key(key) {
                Key::Send(text) => {
                    self.close_window_line();
                    self.run_window_command(w, &text)
                }
                Key::Back => {
                    self.close_window_line();
                    Action::None
                }
                _ => {
                    if self.bar.is_empty() {
                        self.close_window_line();
                    }
                    Action::None
                }
            });
        }
        let w = window?;
        let plain = !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('/') if plain => {
                self.window_line = true;
                self.bar.text = Default::default();
                self.bar.kind = Kind::Window(w);
                self.bar.on_key(key);
                Some(Action::None)
            }
            KeyCode::Char(c) if plain && c.is_ascii_alphabetic() => {
                self.info = Some("type / to see the commands of this window ".into());
                Some(Action::None)
            }
            _ => None,
        }
    }

    fn close_window_line(&mut self) {
        self.window_line = false;
        self.bar.text = Default::default();
    }

    /// Runs a window command: the window gets the key of the command.
    fn run_window_command(&mut self, w: Window, text: &str) -> Action {
        let Some((cmd, rest)) = crate::slash::parse(Kind::Window(w), text) else {
            let name = text.split_whitespace().next().unwrap_or(text);
            self.info = Some(format!("{name} is not a command of this window; type / to see them "));
            return Action::None;
        };
        let Some(code) = crate::slash::window_key(&cmd, &rest) else {
            self.info = Some(format!("type /{} and a number ", cmd.name));
            return Action::None;
        };
        self.window_passing = true;
        let action = self.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.window_passing = false;
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        app.on_key(key(KeyCode::Enter));
    }

    #[test]
    fn a_window_takes_slash_commands_and_its_old_letters_do_nothing() {
        let mut app = App::for_tests();
        app.view = View::Usage;
        assert_eq!(app.window_commands(), Some(Window::Usage));
        app.on_key(key(KeyCode::Char('u')));
        assert_eq!(app.view, View::Usage, "the old letter no longer closes the window");
        assert!(app.info.as_deref().unwrap_or("").contains("type /"));
        app.on_key(key(KeyCode::Char('/')));
        assert!(app.window_line && app.bar_shown(), "/ opens the field with the window's commands");
        assert!(app.bar.menu().iter().any(|c| c.name == "close"));
        // The menu completes the command on the first enter, and runs it on the second.
        typed(&mut app, "close");
        if app.window_line {
            app.on_key(key(KeyCode::Enter));
        }
        assert!(!app.window_line);
        assert_ne!(app.view, View::Usage, "/close passed the window its key");
    }

    #[test]
    fn esc_or_an_empty_field_closes_the_command_line() {
        let mut app = App::for_tests();
        app.view = View::Usage;
        app.on_key(key(KeyCode::Char('/')));
        app.on_key(key(KeyCode::Backspace));
        assert!(!app.window_line, "deleting the / closes the line");
        app.on_key(key(KeyCode::Char('/')));
        typed(&mut app, "zz");
        assert!(!app.window_line);
        assert_eq!(app.view, View::Usage);
        assert!(app.info.as_deref().unwrap_or("").contains("not a command of this window"));
    }

    #[test]
    fn disk_cleanup_shows_slash_and_no_letters_and_f_frees_nothing() {
        for (w, h) in [(182u16, 37u16), (110, 33)] {
            let mut app = App::for_tests();
            app.view = View::Clean;
            app.clean = Some(crate::clean_view::CleanView::for_tests(Vec::new()));
            assert_eq!(app.window_commands(), Some(Window::Clean));
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| crate::ui::draw(f, &app)).unwrap();
            let b = term.backend().buffer();
            let footer: String = (0..w).map(|x| b[(x, h - 2)].symbol()).collect();
            assert!(footer.contains("/ commands") && footer.contains("esc"), "{w}x{h}: {footer}");
            for old in ["F free", "a tick group", "q/esc"] {
                assert!(!footer.contains(old), "{w}x{h}: {old} in {footer}");
            }
            app.on_key(key(KeyCode::Char('F')));
            assert!(app.info.as_deref().unwrap_or("").contains("type /"), "F only points to / now");
            assert_eq!(app.view, View::Clean);
        }
    }
}

