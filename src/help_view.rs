//! The Help window (`?`): every key of the current view, and under it a chat that answers questions
//! about jazari from jazari's own docs. The input box always has the keys, so letters, `q` and `?`
//! are typed, and esc closes the window. Each question makes one model call on a thread, and the
//! answer comes back through a channel read in `tick()`. The chat stays in memory until the
//! dashboard quits, so closing the window and opening it again keeps it.

use crate::help_chat::Exchange;
use crate::prompt_view::TextBox;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// The rows that PageUp and PageDown scroll.
const PAGE: i32 = 10;
/// The rows that one turn of the mouse wheel scrolls.
const WHEEL: i32 = 3;
const BUSY: &str = "jazari is still answering. Ask your next question when the answer is in.";
const CLEARED: &str = "New chat. The earlier questions are gone.";
/// What typed in the box starts a new chat, as `ctrl+l` does. It never goes to the model.
const NEW_CHAT: [&str; 2] = ["/clear", "/new"];

/// Answers a question: the question, the chat so far and where the user is.
pub type Ask = dyn Fn(&str, &[Exchange], &str) -> Result<String, String> + Send + Sync;

/// One question in the chat, and its answer once it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub question: String,
    pub answer: Option<String>,
}

pub struct HelpView {
    pub open: bool,
    pub turns: Vec<Turn>,
    pub input: TextBox,
    /// When the question that waits for its answer was asked.
    pub thinking: Option<Instant>,
    /// Why the last question got no answer, shown in red over the input box.
    pub error: Option<String>,
    /// A short note over the input box, such as "New chat", until the next question.
    pub notice: Option<String>,
    /// The transcript row at the top of the pane. None follows the newest answer.
    pub scroll: Option<u16>,
    /// The last row that scrolling can bring to the top, set when the transcript is drawn.
    pub last_row: Cell<u16>,
    /// Where the user opened the window, such as "the session list", for the model.
    place: String,
    ask: Arc<Ask>,
    tx: Sender<Result<String, String>>,
    rx: Receiver<Result<String, String>>,
}

impl HelpView {
    pub fn new(ask: Arc<Ask>) -> Self {
        let (tx, rx) = channel();
        HelpView { open: false, turns: Vec::new(), input: TextBox::default(), thinking: None, error: None, notice: None, scroll: None, last_row: Cell::new(0), place: String::new(), ask, tx, rx }
    }

    /// The real model, through `claude -p`.
    pub fn real() -> Self {
        HelpView::new(Arc::new(|q: &str, history: &[Exchange], place: &str| crate::help_chat::answer(q, history, place, &crate::help_chat::claude_runner())))
    }

    /// Opens the window over the view that `place` names. The chat and the typed text stay.
    pub fn show(&mut self, place: &str) {
        self.open = true;
        self.place = place.to_string();
        self.scroll = None;
    }

    /// Takes an answer that came back. When the window is closed, returns the footer note: `Ok`
    /// for an answer, `Err` for a failure.
    pub fn tick(&mut self) -> Option<Result<String, String>> {
        let result = self.rx.try_recv().ok()?;
        self.thinking = None;
        self.scroll = None;
        let note = match result {
            Ok(text) => {
                if let Some(t) = self.turns.last_mut() {
                    t.answer = Some(text);
                }
                Ok("the help answer is ready · ? opens it ".to_string())
            }
            Err(why) => {
                // The question goes back into the input box, so enter asks it again.
                if let Some(t) = self.turns.pop()
                    && self.input.chars.is_empty()
                {
                    self.input = TextBox::of(&t.question);
                }
                self.error = Some(why);
                Err("the help question got no answer · ? shows why".to_string())
            }
        };
        (!self.open).then_some(note)
    }

    /// Every key of the window, for its bottom border and the footer. Letters, digits and `?` are always typed, so every
    /// action uses a key that types nothing.
    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        vec![("enter", "ask"), ("↑↓ shift+↑↓", "scroll"), ("ctrl+l or /clear", "new chat"), ("esc", "close")]
    }

    /// The line over the input box. The bool is true for an error.
    pub fn status(&self) -> Option<(String, bool)> {
        if let Some(e) = &self.error {
            return Some((e.clone(), true));
        }
        if self.scroll.is_some_and(|s| s < self.last_row.get()) {
            return Some(("You scrolled up. ↓ goes back to the newest answer.".into(), false));
        }
        self.notice.clone().map(|n| (n, false))
    }

    pub fn on_wheel(&mut self, down: bool) {
        self.scroll_by(if down { WHEEL } else { -WHEEL });
    }

    fn scroll_by(&mut self, d: i32) {
        let last = self.last_row.get();
        let top = (i32::from(self.scroll.unwrap_or(last)) + d).clamp(0, last.into()) as u16;
        self.scroll = (top < last).then_some(top);
    }

    /// Pasted text goes into the input box, on one line.
    pub fn on_paste(&mut self, pasted: &str) {
        for c in pasted.chars() {
            self.input.on_key(KeyEvent::from(KeyCode::Char(if c == '\n' || c == '\r' { ' ' } else { c })));
        }
    }

    /// Handles a key while the window is open. Esc closes it.
    pub fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => self.open = false,
            KeyCode::Char('l') if ctrl => self.clear(),
            // The box has one line, so the arrows always scroll: one line each, and three with Shift.
            // The page keys stay as an extra.
            KeyCode::Up | KeyCode::Down if crate::keys::shift_scroll(key).is_some() => self.scroll_by(crate::keys::shift_scroll(key).unwrap_or(0)),
            KeyCode::Up => self.scroll_by(-1),
            KeyCode::Down => self.scroll_by(1),
            KeyCode::PageUp => self.scroll_by(-PAGE),
            KeyCode::PageDown => self.scroll_by(PAGE),
            KeyCode::Enter => self.submit(),
            _ => {
                self.input.on_key(key);
            }
        }
    }

    /// Starts a new chat: the earlier questions no longer pick the docs or reach the model. A
    /// question that waits for its answer finishes first.
    fn clear(&mut self) {
        if self.thinking.is_some() {
            self.error = Some(BUSY.into());
            return;
        }
        (self.turns, self.error, self.scroll) = (Vec::new(), None, None);
        self.notice = Some(CLEARED.into());
    }

    /// Shows the question at once and asks the model on a thread. `/clear` and `/new` start a new
    /// chat instead.
    fn submit(&mut self) {
        let question = self.input.text().trim().to_string();
        if question.is_empty() {
            return;
        }
        if self.thinking.is_some() {
            self.error = Some(BUSY.into());
            return;
        }
        if NEW_CHAT.contains(&question.to_lowercase().as_str()) {
            self.input = TextBox::default();
            self.clear();
            return;
        }
        let history: Vec<Exchange> =
            self.turns.iter().filter_map(|t| Some(Exchange { question: t.question.clone(), answer: t.answer.clone()? })).collect();
        self.turns.push(Turn { question: question.clone(), answer: None });
        self.input = TextBox::default();
        (self.thinking, self.error, self.notice, self.scroll) = (Some(Instant::now()), None, None, None);
        let (ask, tx, place) = (self.ask.clone(), self.tx.clone(), self.place.clone());
        std::thread::spawn(move || {
            let _ = tx.send(ask(&question, &history, &place));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    fn typed(v: &mut HelpView, text: &str) {
        for c in text.chars() {
            v.on_key(KeyEvent::from(KeyCode::Char(c)));
        }
    }

    /// Waits for the thread's answer, as the dashboard's ticks would.
    fn wait(v: &mut HelpView) -> Option<Result<String, String>> {
        for _ in 0..200 {
            v.thinking?;
            let note = v.tick();
            if v.thinking.is_none() {
                return note;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no answer came back");
    }

    #[test]
    fn a_question_gets_its_answer_with_the_chat_so_far() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let mut v = HelpView::new(Arc::new(move |q: &str, h: &[Exchange], place: &str| {
            log.lock().unwrap().push((q.to_string(), h.len(), place.to_string()));
            Ok(format!("answer to {q}"))
        }));
        v.show("the session list");
        typed(&mut v, "how do I quit? q");
        assert_eq!(v.input.text(), "how do I quit? q", "q and ? are typed");
        assert!(v.open);
        v.on_key(KeyEvent::from(KeyCode::Enter));
        assert!(v.thinking.is_some() && v.input.text().is_empty());
        assert_eq!(v.turns[0].answer, None);
        assert_eq!(wait(&mut v), None, "the window is open, so no footer note");
        assert_eq!(v.turns[0].answer.as_deref(), Some("answer to how do I quit? q"));
        typed(&mut v, "and then?");
        v.on_key(KeyEvent::from(KeyCode::Enter));
        wait(&mut v);
        assert_eq!(seen.lock().unwrap()[1], ("and then?".to_string(), 1, "the session list".to_string()), "the follow-up carries the first exchange");
        v.on_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
        assert!(v.turns.is_empty());
        v.on_key(KeyEvent::from(KeyCode::Esc));
        assert!(!v.open);
    }

    #[test]
    fn a_failed_question_goes_back_into_the_box_with_the_reason() {
        let mut v = HelpView::new(Arc::new(|_: &str, _: &[Exchange], _: &str| Err("Claude Code was not found.".to_string())));
        v.show("the board");
        typed(&mut v, "hello");
        v.on_key(KeyEvent::from(KeyCode::Enter));
        v.open = false;
        assert!(matches!(wait(&mut v), Some(Err(_))), "closed: the footer says so");
        assert!(v.turns.is_empty());
        assert_eq!(v.input.text(), "hello");
        assert_eq!(v.status(), Some(("Claude Code was not found.".to_string(), true)));
    }

    #[test]
    fn clear_new_and_ctrl_l_start_a_new_chat_without_the_model() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let mut v = HelpView::new(Arc::new(move |q: &str, h: &[Exchange], _: &str| {
            log.lock().unwrap().push((q.to_string(), h.len()));
            Ok("ok".to_string())
        }));
        v.show("x");
        for clear in ["/clear", " /NEW ", "ctrl+l"] {
            typed(&mut v, "a question");
            v.on_key(KeyEvent::from(KeyCode::Enter));
            wait(&mut v);
            assert_eq!(v.turns.len(), 1);
            if clear == "ctrl+l" {
                v.on_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
            } else {
                typed(&mut v, clear);
                v.on_key(KeyEvent::from(KeyCode::Enter));
            }
            assert!(v.turns.is_empty() && v.input.text().is_empty() && v.thinking.is_none(), "{clear}");
            assert_eq!(v.status(), Some((CLEARED.to_string(), false)), "{clear}");
        }
        typed(&mut v, "after");
        v.on_key(KeyEvent::from(KeyCode::Enter));
        wait(&mut v);
        assert_eq!(v.status(), None, "a new question hides the note");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4, "the commands never reach the model: {seen:?}");
        assert!(seen.iter().all(|(_, history)| *history == 0), "each question starts with no history: {seen:?}");
    }

    #[test]
    fn one_question_at_a_time() {
        let mut v = HelpView::new(Arc::new(|_: &str, _: &[Exchange], _: &str| {
            std::thread::sleep(Duration::from_millis(50));
            Ok("ok".to_string())
        }));
        v.show("x");
        typed(&mut v, "one");
        v.on_key(KeyEvent::from(KeyCode::Enter));
        typed(&mut v, "two");
        v.on_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(v.turns.len(), 1);
        assert_eq!(v.input.text(), "two", "the second question waits in the box");
        assert!(v.error.is_some());
        wait(&mut v);
    }

    #[test]
    fn shift_arrows_scroll_three_lines_while_typing() {
        let mut v = HelpView::new(Arc::new(|_: &str, _: &[Exchange], _: &str| Ok(String::new())));
        v.show("the session list");
        v.last_row.set(20);
        typed(&mut v, "JK");
        assert_eq!(v.input.text(), "JK", "J and K are letters");
        v.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(v.scroll, Some(17));
        v.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(v.scroll, None);
        v.on_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        typed(&mut v, ">");
        assert_eq!(v.input.text(), ">JK");
    }
}
