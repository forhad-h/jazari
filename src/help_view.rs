//! The conversation with jazari: every request that the founder typed into the input field and
//! jazari's reply, oldest first. The dashboard saves it in `crate::chats`, so that `/clear`
//! keeps it and `/resume` loads it back. The request
//! "show the chat" opens it over the window, with every key of that window at the top; the input
//! field stays at the bottom, so it is the one place where text goes.

use crate::help_chat::Exchange;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::cell::Cell;
use std::time::Instant;

/// The most exchanges that a help question carries to the model.
const HISTORY: usize = 6;

/// One request in the conversation, and jazari's reply once it is in.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Turn {
    pub question: String,
    pub answer: Option<String>,
}

#[derive(Default)]
pub struct HelpView {
    /// The whole conversation is open over the window.
    pub open: bool,
    pub turns: Vec<Turn>,
    /// When the request that waits for its reply was sent.
    pub thinking: Option<Instant>,
    /// The transcript row at the top of the pane. None follows the newest reply.
    pub scroll: Option<u16>,
    /// The last row that scrolling can bring to the top, set when the transcript is drawn.
    pub last_row: Cell<u16>,
    /// The file name of this conversation in `crate::chats`, and when it started. None until
    /// its first turn.
    pub id: Option<(String, f64)>,
}

impl HelpView {
    pub fn show(&mut self) {
        self.open = true;
        self.scroll = None;
    }

    /// A new request: it shows at once, and its reply comes later.
    pub fn asked(&mut self, question: &str) {
        self.turns.push(Turn { question: question.to_string(), answer: None });
        self.scroll = None;
    }

    /// The reply to the newest request.
    pub fn replied(&mut self, text: &str) {
        self.thinking = None;
        self.scroll = None;
        match self.turns.last_mut() {
            Some(t) if t.answer.is_none() => t.answer = Some(text.to_string()),
            _ => self.turns.push(Turn { question: String::new(), answer: Some(text.to_string()) }),
        }
    }

    /// The newest exchange, for the reply strip.
    pub fn last(&self) -> Option<&Turn> {
        self.turns.last()
    }

    /// The recent exchanges, for a help question's model call.
    pub fn exchanges(&self) -> Vec<Exchange> {
        let done: Vec<Exchange> = self.turns.iter().filter_map(|t| Some(Exchange { question: t.question.clone(), answer: t.answer.clone()? })).collect();
        done[done.len().saturating_sub(HISTORY)..].to_vec()
    }

    /// The window's own keys. Letters go to the input field.
    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        vec![("↑↓ shift+↑↓", "scroll"), ("esc on empty", "close")]
    }

    /// The line over the transcript when it is scrolled up.
    pub fn status(&self) -> Option<(String, bool)> {
        self.scroll.is_some_and(|s| s < self.last_row.get()).then(|| ("You scrolled up. ↓ goes back to the newest reply.".to_string(), false))
    }

    pub(crate) fn scroll_by(&mut self, d: i32) {
        let last = self.last_row.get();
        let top = (i32::from(self.scroll.unwrap_or(last)) + d).clamp(0, last.into()) as u16;
        self.scroll = (top < last).then_some(top);
    }

    /// A key while the conversation is open and the field is empty: the arrows scroll and esc
    /// closes it. False when the key is not one of these.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => self.open = false,
            KeyCode::Up | KeyCode::Down if crate::keys::shift_scroll(key).is_some() => self.scroll_by(crate::keys::shift_scroll(key).unwrap_or(0)),
            KeyCode::Up => self.scroll_by(-1),
            KeyCode::Down => self.scroll_by(1),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    #[test]
    fn requests_and_replies_make_the_conversation() {
        let mut v = HelpView::default();
        v.asked("how do I quit?");
        assert_eq!(v.last(), Some(&Turn { question: "how do I quit?".into(), answer: None }));
        v.replied("Type quit.");
        v.asked("pause 2h");
        v.replied("Done.");
        assert_eq!(v.exchanges().len(), 2);
        assert_eq!(v.exchanges()[0].answer, "Type quit.");
        // A reply with no request, such as the result of a confirmation, still shows.
        v.replied("Stopped.");
        assert_eq!(v.turns.len(), 3);
    }

    #[test]
    fn the_arrows_scroll_and_esc_closes() {
        let mut v = HelpView::default();
        v.show();
        v.last_row.set(20);
        assert!(v.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT)));
        assert_eq!(v.scroll, Some(17));
        assert!(v.status().is_some());
        v.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(v.scroll, None);
        assert!(!v.on_key(KeyEvent::from(KeyCode::Char('q'))), "letters go to the input field");
        v.on_key(KeyEvent::from(KeyCode::Esc));
        assert!(!v.open);
    }
}
