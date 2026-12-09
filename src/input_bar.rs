//! The input field at the bottom of every dashboard window, and the strip over it that shows
//! jazari's last reply. The founder types a request in plain English; the request layer
//! (`crate::request`) finds the action.
//!
//! Every letter, digit and mark goes into the field: the dashboard has no single-letter keys. The
//! keys that type nothing still act on the window: ↑↓ move between rows or in the open window,
//! enter on an empty field opens what is selected in it, tab on an empty field goes to the
//! window, and esc on an empty field goes back to the row's conversation.
//!
//! Every key exists on a laptop keyboard. The Ctrl keys need Ctrl without Alt, because Ctrl+Alt
//! (AltGr) types characters such as `@` on many keyboards.
//!
//! A `/` at the start of the field opens a menu of the selected row's commands (`crate::slash`):
//! it filters as you type, ↑↓ choose a line, tab completes, enter runs, esc clears the field.
//!
//! The field takes several lines, as Claude Code's prompt does: shift+enter, alt+enter (option+enter
//! on a Mac), ctrl+j, or `\` right before enter start a new line. Terminals that can't tell
//! shift+enter from enter send it as enter, so the other ways work everywhere. ↑↓ move between the
//! lines of the text, and on its first or last line they act on the window as before.
//!
//! ctrl+v pastes an image from the clipboard, and a pasted or dragged image path attaches that
//! file (`crate::attach`). Each image shows in the text as its chip, `[Image #1]`, and Backspace
//! after a chip removes the chip and its image.

use crate::attach::{self, Clip, ReadFn};
use crate::prompt_view::TextBox;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use crate::request::gate;
use crate::slash::{self, Cmd};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use std::time::Instant;

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);

/// The most rows that the reply strip takes.
pub const STRIP_MAX: u16 = 8;

/// The most rows of text that the field shows at once; longer text scrolls with the cursor.
pub const FIELD_MAX: usize = 8;

/// The most commands that the `/` menu shows at once.
pub const MENU_MAX: usize = 8;

/// A confirmation that waits in the field.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub key: String,
    pub ask: gate::Ask,
}

/// What a key asks the dashboard to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    /// The field used the key: it typed or edited text.
    None,
    /// The text to send as a request. A typed choice number is already its value.
    Send(String),
    /// The answer to the waiting confirmation with this key: yes or no.
    Confirm(String, bool),
    /// The authenticator code for the waiting confirmation with this key.
    Code(String, String),
    Up,
    Down,
    /// Enter on an empty field: open what is selected in the window.
    Open,
    /// ← or esc on an empty field: back to the row's conversation.
    Back,
    /// A key for the open window's own handler, such as tab on an empty field.
    Window(KeyEvent),
}

/// The images pasted into the field.
pub struct Images {
    /// Each image's number, as its chip in the text, and its saved file.
    pub list: Vec<(usize, PathBuf)>,
    next: usize,
    /// The clipboard read that ctrl+v started, on a thread.
    reading: Option<Receiver<Clip>>,
    /// Reads the clipboard; tests give their own.
    pub read: Arc<ReadFn>,
    /// Where pasted images are saved.
    pub dir: PathBuf,
}

impl Default for Images {
    fn default() -> Self {
        Images { list: Vec::new(), next: 1, reading: None, read: Arc::new(attach::read_clipboard), dir: attach::dir() }
    }
}

/// The folder under [`attach::dir`] for images pasted into the field.
const FOLDER: &str = "input";

#[derive(Default)]
pub struct InputBar {
    pub text: TextBox,
    /// The choices of the last reply: a typed number sends the value of that choice.
    pub choices: Vec<(String, String)>,
    pub waiting: Option<Waiting>,
    /// The request that waits for the model.
    pub thinking: Option<Instant>,
    /// What the chat engine does now for that request, such as "reading the report of #119…".
    pub step: Option<String>,
    /// The reply strip shows the last exchange until esc closes it.
    pub strip: bool,
    /// A one-line note in the field, such as the new way to do what an old key did.
    pub note: Option<String>,
    history: Vec<String>,
    recall: Option<usize>,
    pub images: Images,
    /// The kind of the selected sidebar row: the `/` menu lists its commands.
    pub kind: slash::Kind,
    /// The selected line of the `/` menu.
    selected: usize,
}

fn ctrl(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT)
}

impl InputBar {
    pub fn is_empty(&self) -> bool {
        self.text.chars.is_empty()
    }

    /// The field takes an authenticator code, so it hides the digits.
    pub fn code(&self) -> bool {
        self.waiting.as_ref().is_some_and(|w| w.ask == gate::Ask::Code)
    }

    /// The commands of the open `/` menu; empty when the menu is closed. It is open in typing focus
    /// while the text is `/` and one word, and no confirmation waits.
    pub fn menu(&self) -> Vec<Cmd> {
        let text = self.text.text();
        if self.waiting.is_some() || !text.starts_with('/') || text.contains(char::is_whitespace) {
            return Vec::new();
        }
        slash::matches(self.kind, &text)
    }

    /// The selected line of the open menu.
    pub fn menu_selected(&self) -> usize {
        self.selected.min(self.menu().len().saturating_sub(1))
    }

    /// A key while the `/` menu is open: ↑↓ choose, tab completes, enter runs or completes. None
    /// for any other key.
    fn menu_key(&mut self, key: &KeyEvent) -> Option<Key> {
        let menu = self.menu();
        if menu.is_empty() {
            return None;
        }
        let at = self.menu_selected();
        let cmd = menu[at];
        // shift+enter and alt+enter start a new line, even with the menu open.
        if key.code == KeyCode::Enter && key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) {
            return None;
        }
        match key.code {
            KeyCode::Up => self.selected = at.checked_sub(1).unwrap_or(menu.len() - 1),
            KeyCode::Down => self.selected = (at + 1) % menu.len(),
            KeyCode::Tab => self.text = TextBox::of(&format!("/{} ", cmd.name)),
            // A command that takes arguments completes first; the next enter sends it.
            KeyCode::Enter if !cmd.args.is_empty() => self.text = TextBox::of(&format!("/{} ", cmd.name)),
            KeyCode::Enter => {
                self.text = TextBox::of(&format!("/{}", cmd.name));
                return Some(self.submit());
            }
            _ => return None,
        }
        Some(Key::None)
    }

    /// Shows a reply: the strip opens, and its choices can be picked by number.
    pub fn replied(&mut self, choices: Vec<(String, String)>) {
        self.choices = choices;
        self.thinking = None;
        self.step = None;
        self.strip = true;
    }

    /// A confirmation waits: 1 or y runs it, 2 or n drops it.
    pub fn confirm(&mut self, key: String, ask: gate::Ask) {
        let choices = if ask == gate::Ask::Code { Vec::new() } else { vec![("Run it".into(), "1".into()), ("No".into(), "2".into())] };
        self.replied(choices);
        self.waiting = Some(Waiting { key, ask });
    }

    fn take_text(&mut self) -> String {
        let t = self.text.text();
        self.text = TextBox::default();
        self.recall = None;
        t
    }

    fn remember(&mut self, text: &str) {
        if !text.trim().is_empty() && self.history.last().is_none_or(|l| l != text) {
            self.history.push(text.to_string());
        }
    }

    /// The text that enter sends: the answer to a waiting confirmation, a picked choice, or the
    /// typed request.
    fn submit(&mut self) -> Key {
        let typed = self.take_text();
        let t = typed.trim();
        if let Some(w) = self.waiting.clone() {
            if w.ask == gate::Ask::Code {
                self.waiting = None;
                return Key::Code(w.key, t.to_string());
            }
            match t.to_ascii_lowercase().as_str() {
                "1" | "y" | "yes" | "run it" | "run" => {
                    self.waiting = None;
                    self.choices.clear();
                    return Key::Confirm(w.key, true);
                }
                "2" | "n" | "no" => {
                    self.waiting = None;
                    self.choices.clear();
                    return Key::Confirm(w.key, false);
                }
                // Any other text is a new request, and the confirmation is dropped.
                _ => {
                    self.waiting = None;
                    self.remember(t);
                    return Key::Send(t.to_string());
                }
            }
        }
        let picked = t.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| self.choices.get(i)).map(|c| c.1.clone());
        self.remember(t);
        self.choices.clear();
        Key::Send(picked.unwrap_or_else(|| t.to_string()))
    }

    /// Steps through the earlier requests: ctrl+p back, ctrl+n forward.
    fn recall_step(&mut self, back: bool) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() - 1;
        let next = match (self.recall, back) {
            (None, true) => Some(last),
            (None, false) => None,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i >= last => None,
            (Some(i), false) => Some(i + 1),
        };
        self.recall = next;
        self.text = TextBox::of(next.map_or("", |i| self.history[i].as_str()));
    }

    /// Deletes the word before the cursor, as ctrl+w does in a shell.
    fn delete_word(&mut self) {
        let mut at = self.text.cursor;
        while at > 0 && self.text.chars[at - 1].is_whitespace() {
            at -= 1;
        }
        while at > 0 && !self.text.chars[at - 1].is_whitespace() {
            at -= 1;
        }
        self.text.chars.drain(at..self.text.cursor);
        self.text.cursor = at;
    }

    /// Text pasted into the field, with its line breaks. A pasted or dragged image path attaches
    /// the image.
    pub fn paste(&mut self, pasted: &str) {
        self.selected = 0;
        if !self.code()
            && let Some(path) = attach::pasted_path(pasted)
        {
            self.attach(attach::read_image(&path));
            return;
        }
        self.type_text(pasted);
    }

    fn type_text(&mut self, pasted: &str) {
        for c in pasted.replace("\r\n", "\n").chars() {
            match c {
                // A code is one line of digits.
                '\n' | '\r' if self.code() => {}
                '\n' | '\r' => self.text.insert('\n'),
                c => {
                    self.text.on_key(KeyEvent::from(KeyCode::Char(c)));
                }
            }
        }
    }

    /// Whether the key starts a new line: shift+enter, alt+enter, ctrl+j, or enter right after a
    /// `\`, which the new line replaces.
    fn newline(&mut self, key: &KeyEvent) -> bool {
        if self.code() {
            return false;
        }
        let shifted = key.code == KeyCode::Enter && key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
        let ctrl_j = key.code == KeyCode::Char('j') && ctrl(key);
        let escaped = key.code == KeyCode::Enter && key.modifiers.is_empty() && self.text.cursor > 0 && self.text.chars[self.text.cursor - 1] == '\\';
        if escaped {
            self.text.cursor -= 1;
            self.text.chars.remove(self.text.cursor);
        }
        if shifted || ctrl_j || escaped {
            self.text.insert('\n');
            return true;
        }
        false
    }

    /// Starts reading the clipboard on a thread; [`InputBar::poll`] takes the result.
    fn paste_clipboard(&mut self) {
        if self.images.reading.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let read = self.images.read.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read());
        });
        self.images.reading = Some(rx);
        self.note = Some("reading the clipboard…".into());
    }

    /// Takes in a finished clipboard read: an image attaches, text is typed.
    pub fn poll(&mut self) {
        let Some(rx) = &self.images.reading else { return };
        let clip = match rx.try_recv() {
            Ok(clip) => clip,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Clip::Empty("couldn't read the clipboard"),
        };
        self.images.reading = None;
        self.note = None;
        match clip {
            Clip::Image(bytes) => self.attach(Ok(bytes)),
            Clip::Text(text) => self.paste(&text),
            Clip::Empty(why) => self.note = Some(why.into()),
        }
    }

    /// Saves an image and puts its chip at the cursor, or notes why it can't.
    fn attach(&mut self, bytes: Result<Vec<u8>, String>) {
        if self.images.list.len() >= attach::MAX_IMAGES {
            self.note = Some(format!("a request takes at most {} images", attach::MAX_IMAGES));
            return;
        }
        match bytes.and_then(|b| attach::save(&self.images.dir, FOLDER, &b).map_err(|e| format!("{e:#}"))) {
            Ok(path) => {
                let id = self.images.next;
                self.images.next += 1;
                let before = self.text.cursor.checked_sub(1).and_then(|i| self.text.chars.get(i));
                let lead = if before.is_some_and(|c| !c.is_whitespace()) { " " } else { "" };
                self.type_text(&format!("{lead}{} ", attach::chip(id)));
                self.images.list.push((id, path));
            }
            Err(why) => self.note = Some(format!("couldn't attach the image: {why}")),
        }
    }

    /// Backspace right after a chip (and its space) removes the chip and its image. False when no
    /// chip ends there.
    fn remove_chip(&mut self) -> bool {
        let before: String = self.text.chars[..self.text.cursor].iter().collect();
        let trimmed = before.strip_suffix(' ').unwrap_or(&before);
        let Some(i) = self.images.list.iter().position(|(id, _)| trimmed.ends_with(&attach::chip(*id))) else { return false };
        let (id, path) = self.images.list.remove(i);
        let start = trimmed.chars().count() - attach::chip(id).chars().count();
        self.text.chars.drain(start..self.text.cursor);
        self.text.cursor = start;
        let _ = std::fs::remove_file(path);
        true
    }

    /// The images of a request that is sent: those whose chip is still in `text`. The others'
    /// files are removed.
    pub fn take_images(&mut self, text: &str) -> Vec<(usize, PathBuf)> {
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.images.list).into_iter().partition(|(id, _)| text.contains(&attach::chip(*id)));
        for (_, path) in gone {
            let _ = std::fs::remove_file(path);
        }
        self.images.next = 1;
        kept
    }

    /// Removes the images of text that is cleared without being sent.
    fn discard_images(&mut self) {
        for (_, path) in self.images.list.drain(..) {
            let _ = std::fs::remove_file(path);
        }
        self.images.next = 1;
    }

    /// Handles a key.
    pub fn on_key(&mut self, key: KeyEvent) -> Key {
        self.note = None;
        if let Some(k) = self.menu_key(&key) {
            return k;
        }
        let before = self.text.chars.clone();
        let k = self.typing_key(key);
        // A typed or deleted letter filters the menu again from its first line.
        if self.text.chars != before {
            self.selected = 0;
        }
        k
    }

    fn typing_key(&mut self, key: KeyEvent) -> Key {
        let empty = self.is_empty();
        if self.newline(&key) {
            return Key::None;
        }
        match key.code {
            KeyCode::Enter if empty && self.waiting.is_none() => Key::Open,
            KeyCode::Enter => self.submit(),
            // In text of several lines, ↑↓ move between its lines first.
            KeyCode::Up if self.text.move_line(true) => Key::None,
            KeyCode::Down if self.text.move_line(false) => Key::None,
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Left if empty => Key::Back,
            KeyCode::Tab | KeyCode::BackTab if empty => Key::Window(key),
            KeyCode::Esc if !empty => {
                self.take_text();
                self.discard_images();
                Key::None
            }
            KeyCode::Char('v') if ctrl(&key) && !self.code() => {
                self.paste_clipboard();
                Key::None
            }
            KeyCode::Backspace if self.remove_chip() => Key::None,
            KeyCode::Esc if self.waiting.is_some() => {
                let w = self.waiting.take().map(|w| w.key).unwrap_or_default();
                self.choices.clear();
                Key::Confirm(w, false)
            }
            KeyCode::Esc if self.strip => {
                self.strip = false;
                Key::None
            }
            KeyCode::Esc => Key::Back,
            KeyCode::Char('p') if ctrl(&key) => {
                self.recall_step(true);
                Key::None
            }
            KeyCode::Char('n') if ctrl(&key) => {
                self.recall_step(false);
                Key::None
            }
            // As in Claude Code: ctrl+u deletes to the start of the line, ctrl+k to its end.
            KeyCode::Char('u') if ctrl(&key) => {
                self.text.kill_to_start();
                if self.is_empty() {
                    self.recall = None;
                    self.discard_images();
                }
                Key::None
            }
            KeyCode::Char('k') if ctrl(&key) => {
                self.text.kill_to_end();
                Key::None
            }
            KeyCode::Char('w') if ctrl(&key) => {
                self.delete_word();
                Key::None
            }
            // A code is digits only.
            KeyCode::Char(c) if self.code() && !c.is_ascii_digit() => Key::None,
            _ => {
                self.text.on_key(key);
                Key::None
            }
        }
    }

    /// The footer keys. `rows` says that ↑↓ move between the sidebar's rows.
    pub fn keys(&self, rows: bool) -> Vec<(&'static str, &'static str)> {
        if !self.menu().is_empty() {
            return vec![("↑↓", "choose"), ("tab", "complete"), ("enter", "run"), ("esc", "clear")];
        }
        if rows {
            vec![("enter", "send"), ("/", "commands"), ("↑↓", "session"), ("pgup/pgdn", "scroll"), ("shift+enter", "new line"), ("ctrl+b", "sidebar"), ("ctrl+v", "image")]
        } else {
            vec![("enter", "send"), ("/", "commands"), ("↑↓", "move"), ("alt+↑↓", "session"), ("shift+enter", "new line"), ("ctrl+p/n", "earlier"), ("ctrl+v", "image"), ("esc", "back")]
        }
    }
}

/// The label at the start of the field's first row: where the text goes.
/// The mark at the start of the field: `›`, as Claude Code's prompt has `>`. The code prompt
/// says what it takes, because it hides the digits.
fn field_label(bar: &InputBar) -> &'static str {
    if bar.code() { " code › " } else { " › " }
}

/// The field's rows of text at `width` columns inside its border: the label on the first row, the
/// text wrapped after it, and each cell with whether the cursor is on it. The cursor at the end of
/// a line is a cell of its own.
fn field_rows(bar: &InputBar, width: u16) -> Vec<Vec<(char, bool)>> {
    use unicode_width::UnicodeWidthChar;
    let room = (width as usize).saturating_sub(unicode_width::UnicodeWidthStr::width(field_label(bar))).max(1);
    let chars: Vec<char> = if bar.code() { vec!['•'; bar.text.chars.len()] } else { bar.text.chars.clone() };
    let cursor = bar.text.cursor.min(chars.len());
    let mut rows: Vec<Vec<(char, bool)>> = vec![Vec::new()];
    let mut used = 0;
    let width_of = |cells: &[(char, bool)]| cells.iter().map(|(c, _)| c.width().unwrap_or(0)).sum::<usize>();
    // A row that is full wraps at its last space, so a word moves to the next row whole.
    let put = |rows: &mut Vec<Vec<(char, bool)>>, used: &mut usize, c: char, at: bool| {
        let w = c.width().unwrap_or(0);
        if *used + w > room && *used > 0 {
            let row = rows.last_mut().unwrap();
            let tail = match row.iter().rposition(|(c, _)| *c == ' ') {
                Some(i) if i + 1 < row.len() && c != ' ' => row.split_off(i + 1),
                _ => Vec::new(),
            };
            *used = width_of(&tail);
            rows.push(tail);
        }
        rows.last_mut().unwrap().push((c, at));
        *used += w;
    };
    for i in 0..=chars.len() {
        let at = i == cursor;
        match chars.get(i) {
            Some('\n') => {
                if at {
                    put(&mut rows, &mut used, ' ', true);
                }
                rows.push(Vec::new());
                used = 0;
            }
            Some(&c) => put(&mut rows, &mut used, c, at),
            None if at => put(&mut rows, &mut used, ' ', true),
            None => {}
        }
    }
    rows
}

/// The rows that the field needs at `width`, its border included: 3 for one line of text, and
/// up to [`FIELD_MAX`] rows of text.
pub fn field_height(bar: &InputBar, width: u16) -> u16 {
    field_rows(bar, width.saturating_sub(2)).len().min(FIELD_MAX) as u16 + 2
}

/// The field, in a box as Claude Code's prompt: `›`, then the text with its cursor. An empty
/// field shows `placeholder`, which says where the text goes. A note shows on the box's bottom
/// border.
pub fn draw_field(f: &mut Frame, area: Rect, bar: &InputBar, placeholder: &str) {
    let muted = Style::new().fg(MUTED);
    // The accent colour sets the field apart from the panels over it.
    let mut block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(ACCENT));
    if let Some(note) = &bar.note {
        block = block.title_bottom(Line::from(Span::styled(format!(" {note} "), Style::new().fg(Color::Yellow))));
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let rows = field_rows(bar, inner.width);
    let at = rows.iter().position(|r| r.iter().any(|(_, c)| *c)).unwrap_or(0);
    let skip = (at + 1).saturating_sub(inner.height.max(1) as usize);
    let head = field_label(bar);
    let indent = " ".repeat(unicode_width::UnicodeWidthStr::width(head));
    let cursor = Style::new().fg(Color::Black).bg(ACCENT);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(i, row)| {
            let mut spans = vec![if i == 0 { Span::styled(head, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)) } else { Span::raw(indent.clone()) }];
            let mut plain = String::new();
            for (c, on) in row {
                if *on {
                    spans.push(Span::raw(std::mem::take(&mut plain)));
                    spans.push(Span::styled(c.to_string(), cursor));
                } else {
                    plain.push(*c);
                }
            }
            spans.push(Span::raw(plain));
            if i == 0 && bar.is_empty() {
                // The conversation shows what jazari is doing, so the field keeps its placeholder.
                let hint = match () {
                    _ if bar.code() => "the code from your authenticator app",
                    _ if bar.waiting.is_some() => "1 runs it · 2 drops it",
                    _ => placeholder,
                };
                spans.push(Span::styled(hint.to_string(), muted));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

/// The rows that the open `/` menu needs, with its border; 0 when it is closed.
pub fn menu_height(bar: &InputBar) -> u16 {
    match bar.menu().len() {
        0 => 0,
        n => n.min(MENU_MAX) as u16 + 2,
    }
}

/// The open `/` menu: one command a row, `/name args   summary`, the selected row on a
/// background. It scrolls so that the selected row shows.
pub fn draw_menu(f: &mut Frame, area: Rect, bar: &InputBar) {
    let menu = bar.menu();
    if menu.is_empty() {
        return;
    }
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(Color::Indexed(240)));
    let inner = block.inner(area);
    let rows = (inner.height as usize).clamp(1, MENU_MAX);
    let selected = bar.menu_selected();
    let first = (selected + 1).saturating_sub(rows);
    // The summaries of the rows in view start in one column, after at most half of the width.
    let head = |c: &Cmd| c.name.chars().count() + 1 + if c.args.is_empty() { 0 } else { c.args.chars().count() + 1 };
    let column = menu.iter().skip(first).take(rows).map(head).max().unwrap_or(0).min(inner.width as usize / 2);
    let lines: Vec<Line> = menu
        .iter()
        .enumerate()
        .skip(first)
        .take(rows)
        .map(|(i, c)| {
            let mut spans = vec![Span::raw(" "), Span::styled(format!("/{}", c.name), Style::new().add_modifier(Modifier::BOLD))];
            if !c.args.is_empty() {
                spans.push(Span::styled(format!(" {}", c.args), Style::new().fg(MUTED)));
            }
            let pad = column.saturating_sub(head(c)) + 3;
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(c.summary, Style::new().fg(MUTED)));
            let line = Line::from(spans);
            if i == selected { line.style(Style::new().bg(Color::Indexed(236))) } else { line }
        })
        .collect();
    f.render_widget(Paragraph::new(lines).block(block), area);
    crate::ui::scrollbar(f, area, menu.len(), first, rows);
}

/// The lines of the reply strip: the last request and jazari's reply, with numbered choices.
/// Until the reply comes, `step` says what the chat engine does now.
pub fn strip_lines(question: &str, answer: Option<&str>, step: Option<&str>, choices: &[(String, String)]) -> Vec<Line<'static>> {
    let who = |w: &str| Span::styled(format!("{w:<7}"), Style::new().fg(MUTED));
    // A note that jazari shows on its own has no request.
    let mut lines = if question.is_empty() { Vec::new() } else { vec![Line::from(vec![who("you"), Span::raw(question.to_string())])] };
    match answer {
        Some(a) => {
            for (i, l) in a.lines().enumerate() {
                lines.push(Line::from(vec![if i == 0 { who("jazari") } else { Span::raw(" ".repeat(7)) }, Span::raw(l.to_string())]));
            }
        }
        None => lines.push(Line::from(vec![who("jazari"), Span::styled(step.unwrap_or("reading your request…").to_string(), Style::new().fg(MUTED))])),
    }
    if !choices.is_empty() {
        let mut spans = vec![Span::raw(" ".repeat(7))];
        for (i, (label, _)) in choices.iter().enumerate() {
            spans.push(Span::styled(format!("{} ", i + 1), Style::new().fg(ACCENT).bold()));
            spans.push(Span::raw(format!("{label}   ")));
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// The rows that the strip needs at this width, with its border, at most [`STRIP_MAX`].
pub fn strip_height(lines: &[Line], width: u16) -> u16 {
    let inner = width.saturating_sub(2).max(1) as usize;
    let rows: usize = lines.iter().map(|l| l.width().max(1).div_ceil(inner)).sum();
    (rows as u16 + 2).min(STRIP_MAX)
}

pub fn draw_strip(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(Color::Indexed(240))).title(Span::styled(" jazari ", Style::new().fg(ACCENT).bold()));
    // The newest lines stay in view when the reply is longer than the strip.
    let inner = block.inner(area);
    let total: u16 = lines.iter().map(|l| (l.width().max(1).div_ceil(inner.width.max(1) as usize)) as u16).sum();
    let scroll = total.saturating_sub(inner.height);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((scroll, 0)).block(block), area);
    crate::ui::scrollbar(f, area, total.into(), scroll.into(), inner.height.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_shows_the_engine_step_until_the_reply_and_replied_clears_it() {
        let text = |lines: Vec<Line>| lines.iter().map(|l| l.spans.iter().map(|s| s.content.to_string()).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(text(strip_lines("why?", None, Some("reading the queue…"), &[]))[1], "jazari reading the queue…");
        assert_eq!(text(strip_lines("why?", None, None, &[]))[1], "jazari reading your request…");
        assert_eq!(text(strip_lines("why?", Some("It waits."), Some("reading the queue…"), &[]))[1], "jazari It waits.");
        assert_eq!(text(strip_lines("", Some("14:02 #104 may repeat #97"), None, &[])), ["jazari 14:02 #104 may repeat #97"], "a note has no request line");
        let mut bar = InputBar { step: Some("reading the queue…".into()), ..Default::default() };
        bar.replied(Vec::new());
        assert_eq!(bar.step, None);
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::from(c)
    }

    fn typed(b: &mut InputBar, text: &str) {
        for c in text.chars() {
            assert_eq!(b.on_key(KeyEvent::from(KeyCode::Char(c))), Key::None);
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    /// A field whose clipboard holds `clip` and whose images go to a fresh folder.
    fn with_clipboard(name: &str, clip: fn() -> Clip) -> InputBar {
        let dir = std::env::temp_dir().join(format!("jazari-bar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut b = InputBar::default();
        b.images.read = Arc::new(clip);
        b.images.dir = dir;
        b
    }

    fn ctrl_v(b: &mut InputBar) {
        assert_eq!(b.on_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)), Key::None);
        for _ in 0..200 {
            b.poll();
            if b.images.reading.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the clipboard read never ended");
    }

    #[test]
    fn ctrl_v_pastes_an_image_as_a_chip_and_backspace_removes_it() {
        let mut b = with_clipboard("chip", || Clip::Image(PNG.to_vec()));
        typed(&mut b, "what is this");
        ctrl_v(&mut b);
        assert_eq!(b.text.text(), "what is this [Image #1] ");
        let (_, path) = b.images.list[0].clone();
        assert!(path.is_file());
        // Backspace after the chip removes the chip and its file.
        assert_eq!(b.on_key(key(KeyCode::Backspace)), Key::None);
        assert_eq!(b.text.text(), "what is this ");
        assert!(b.images.list.is_empty() && !path.exists());
        // Sent: the image goes with the text.
        ctrl_v(&mut b);
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("what is this [Image #2]".into()));
        let images = b.take_images("what is this [Image #2]");
        assert_eq!(images.iter().map(|i| i.0).collect::<Vec<_>>(), [2]);
        assert!(b.images.list.is_empty());
        // Esc on the text drops the text and removes its images.
        ctrl_v(&mut b);
        let (_, path) = b.images.list[0].clone();
        b.on_key(key(KeyCode::Esc));
        assert!(b.is_empty() && b.images.list.is_empty() && !path.exists());
        let _ = std::fs::remove_dir_all(&b.images.dir);
    }

    #[test]
    fn a_pasted_image_path_attaches_the_file_and_other_text_is_typed() {
        let mut b = with_clipboard("path", || Clip::Empty("unused"));
        let file = b.images.dir.with_extension("png");
        std::fs::write(&file, PNG).unwrap();
        b.paste(&format!("'{}'", file.display()));
        assert_eq!(b.text.text(), "[Image #1] ");
        b.paste("and this");
        assert_eq!(b.text.text(), "[Image #1] and this");
        // A clipboard without an image says why.
        let mut e = with_clipboard("empty", || Clip::Empty("the clipboard has no image or text"));
        ctrl_v(&mut e);
        assert_eq!(e.note.as_deref(), Some("the clipboard has no image or text"));
        // An authenticator code takes no image.
        e.confirm("k".into(), gate::Ask::Code);
        assert_eq!(e.on_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)), Key::None);
        assert!(e.images.reading.is_none());
        let _ = std::fs::remove_file(file);
        let _ = std::fs::remove_dir_all(&b.images.dir);
    }

    #[test]
    fn letters_type_and_enter_sends() {
        let mut b = InputBar::default();
        typed(&mut b, "stop this");
        assert_eq!(b.text.text(), "stop this", "s, t, o and p are letters here");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("stop this".into()));
        assert!(b.is_empty());
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Open, "enter on an empty field opens what is selected");
        assert_eq!(b.on_key(key(KeyCode::Up)), Key::Up);
        assert_eq!(b.on_key(key(KeyCode::Tab)), Key::Window(key(KeyCode::Tab)), "tab on an empty field goes to the window");
        assert_eq!(b.on_key(key(KeyCode::BackTab)), Key::Window(key(KeyCode::BackTab)), "and shift+tab too");
        typed(&mut b, "ab");
        assert_eq!(b.on_key(key(KeyCode::Right)), Key::None, "→ moves the cursor in text");
    }

    #[test]
    fn the_dashboard_has_no_single_letter_keys_and_esc_goes_back() {
        let mut b = InputBar::default();
        typed(&mut b, "x");
        assert_eq!(b.on_key(key(KeyCode::Esc)), Key::None);
        assert!(b.is_empty(), "the first esc clears the text");
        assert_eq!(b.on_key(key(KeyCode::Esc)), Key::Back, "esc on an empty field goes back");
        for c in ['j', 'k', 'o', 'y', 'x', 'X', 'r', 't', 'q', 'u', 'D'] {
            assert_eq!(b.on_key(KeyEvent::from(KeyCode::Char(c))), Key::None, "{c}");
        }
        assert_eq!(b.text.text(), "jkoyxXrtquD", "every letter types itself");
    }

    #[test]
    fn ctrl_letters_act_only_to_edit_and_altgr_types() {
        let mut b = InputBar::default();
        let c = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
        for ch in ['o', 'y', 'x'] {
            assert_eq!(b.on_key(c(ch)), Key::None, "ctrl+{ch} is not a shortcut any more");
        }
        // Ctrl+Alt is AltGr: it types `@` on many keyboards.
        b.on_key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        assert_eq!(b.text.text(), "@");
    }

    #[test]
    fn ctrl_u_ctrl_w_and_the_request_history() {
        let mut b = InputBar::default();
        let c = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
        typed(&mut b, "pause the work");
        b.on_key(c('w'));
        assert_eq!(b.text.text(), "pause the ");
        b.on_key(c('u'));
        assert!(b.is_empty());
        typed(&mut b, "usage");
        b.on_key(key(KeyCode::Enter));
        typed(&mut b, "status");
        b.on_key(key(KeyCode::Enter));
        b.on_key(c('p'));
        assert_eq!(b.text.text(), "status");
        b.on_key(c('p'));
        assert_eq!(b.text.text(), "usage");
        b.on_key(c('n'));
        b.on_key(c('n'));
        assert!(b.is_empty());
    }

    #[test]
    fn a_choice_number_sends_its_value_and_a_confirmation_takes_y_or_n() {
        let mut b = InputBar::default();
        b.replied(vec![("shop".into(), "shop".into()), ("notes".into(), "notes".into())]);
        typed(&mut b, "2");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("notes".into()));
        b.confirm("r1".into(), gate::Ask::Button);
        typed(&mut b, "1");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Confirm("r1".into(), true));
        b.confirm("r2".into(), gate::Ask::Button);
        typed(&mut b, "n");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Confirm("r2".into(), false));
        b.confirm("r3".into(), gate::Ask::Button);
        assert_eq!(b.on_key(key(KeyCode::Esc)), Key::Confirm("r3".into(), false), "esc drops a waiting confirmation");
    }

    #[test]
    fn a_code_takes_only_digits_and_hides_them() {
        let mut b = InputBar::default();
        b.confirm("r1".into(), gate::Ask::Code);
        typed(&mut b, "12a3456");
        assert_eq!(b.text.text(), "123456");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Code("r1".into(), "123456".into()));
    }

    #[test]
    fn slash_opens_the_menu_and_enter_sends_the_chosen_command() {
        let mut b = InputBar::default();
        assert!(b.menu().is_empty());
        typed(&mut b, "/");
        assert_eq!(b.menu(), slash::commands(slash::Kind::Watch), "a bare slash lists every command");
        typed(&mut b, "se");
        let names: Vec<&str> = b.menu().iter().map(|c| c.name).collect();
        assert_eq!(&names[..2], ["sessions", "settings"], "{names:?}");
        assert_eq!(b.on_key(key(KeyCode::Down)), Key::None, "↓ moves in the menu, not the list");
        assert_eq!(b.menu_selected(), 1);
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("/settings".into()));
        assert!(b.is_empty());
        // ↑ on the first line wraps to the last, and a typed letter goes back to the first.
        typed(&mut b, "/se");
        b.on_key(key(KeyCode::Up));
        assert_eq!(b.menu_selected(), b.menu().len() - 1);
        typed(&mut b, "t");
        assert_eq!(b.menu_selected(), 0);
        // The selected name is sent whole, and the row kind picks the commands.
        let mut b = InputBar { kind: slash::Kind::Session, ..Default::default() };
        typed(&mut b, "/de");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("/details".into()));
        typed(&mut b, "/sy");
        assert!(b.menu().is_empty(), "a session has no /system");
    }

    #[test]
    fn a_command_with_args_completes_first_and_tab_completes() {
        let mut b = InputBar::default();
        typed(&mut b, "/so");
        assert_eq!(b.menu()[0].name, "sort");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::None);
        assert_eq!(b.text.text(), "/sort ");
        assert!(b.menu().is_empty(), "the menu closes after the name");
        typed(&mut b, "tokens");
        assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("/sort tokens".into()));
        typed(&mut b, "/sy");
        assert_eq!(b.on_key(key(KeyCode::Tab)), Key::None);
        assert_eq!(b.text.text(), "/system ");
        // Esc clears the field.
        b.on_key(key(KeyCode::Esc));
        assert!(b.is_empty());
        typed(&mut b, "/zzz");
        assert!(b.menu().is_empty() && menu_height(&b) == 0, "no match: no menu");
    }

    #[test]
    fn the_menu_stays_closed_while_a_confirmation_waits_and_draws_its_rows() {
        let mut b = InputBar::default();
        b.confirm("r1".into(), gate::Ask::Button);
        typed(&mut b, "/");
        assert!(b.menu().is_empty());
        let mut b = InputBar { kind: slash::Kind::Build, ..Default::default() };
        typed(&mut b, "/");
        assert_eq!(menu_height(&b), MENU_MAX as u16 + 2);
        for _ in 0..10 {
            b.on_key(key(KeyCode::Down));
        }
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12)).unwrap();
        term.draw(|f| draw_menu(f, f.area(), &b)).unwrap();
        let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        let selected = b.menu()[10];
        assert!(screen.contains(&format!("/{}", selected.name)), "the selected line shows after a scroll");
        assert!(!screen.contains(&format!("/{} ", b.menu()[0].name)), "the first line scrolled away");
    }

    fn with(c: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(c, m)
    }

    #[test]
    fn shift_enter_alt_enter_ctrl_j_and_a_backslash_start_a_new_line() {
        for (k, typed_first) in [
            (with(KeyCode::Enter, KeyModifiers::SHIFT), "one"),
            (with(KeyCode::Enter, KeyModifiers::ALT), "one"),
            (with(KeyCode::Char('j'), KeyModifiers::CONTROL), "one"),
            (key(KeyCode::Enter), "one\\"),
        ] {
            let mut b = InputBar::default();
            typed(&mut b, typed_first);
            assert_eq!(b.on_key(k), Key::None, "{k:?}");
            typed(&mut b, "two");
            assert_eq!(b.text.text(), "one\ntwo", "{k:?}");
            assert_eq!(b.on_key(key(KeyCode::Enter)), Key::Send("one\ntwo".into()), "enter sends every line");
        }
    }

    #[test]
    fn arrows_move_between_the_lines_and_leave_the_text_at_its_ends() {
        let mut b = InputBar::default();
        b.paste("first line\nsecond\r\nthird");
        assert_eq!(b.text.text(), "first line\nsecond\nthird", "a paste keeps its lines");
        assert_eq!(b.on_key(key(KeyCode::Down)), Key::Down, "on the last line ↓ goes to the window");
        assert_eq!(b.on_key(key(KeyCode::Up)), Key::None);
        assert_eq!(b.on_key(key(KeyCode::Up)), Key::None);
        assert_eq!(b.text.cursor, 5, "the same column, in the first line");
        assert_eq!(b.on_key(key(KeyCode::Up)), Key::Up, "on the first line ↑ goes to the window");
        // Claude Code's line keys: ctrl+e to the line's end, ctrl+k joins the next line, ctrl+u
        // deletes to the line's start.
        b.on_key(with(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(b.text.cursor, 10);
        b.on_key(with(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(b.text.text(), "first linesecond\nthird");
        b.on_key(with(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(b.text.text(), "second\nthird");
        b.on_key(with(KeyCode::Char('f'), KeyModifiers::ALT));
        assert_eq!(b.text.cursor, 6, "alt+f moves past the word");
    }

    #[test]
    fn a_code_stays_one_line_of_digits() {
        let mut b = InputBar::default();
        b.confirm("k".into(), gate::Ask::Code);
        typed(&mut b, "12");
        b.paste("3\n4");
        assert_eq!(b.text.text(), "1234");
    }

    fn field_screen(b: &InputBar, w: u16) -> (u16, String) {
        let h = field_height(b, w);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw_field(f, f.area(), b, "ask jazari · / for commands")).unwrap();
        let buf = t.backend().buffer().clone();
        (h, (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n"))
    }

    #[test]
    fn the_field_is_a_box_that_grows_with_its_lines_and_scrolls_after_the_most() {
        let b = InputBar::default();
        for w in [182, 110] {
            let (h, s) = field_screen(&b, w);
            assert_eq!(h, 3, "one line of text in a border");
            assert!(s.contains("╭") && s.contains("│ › ") && s.contains("ask jazari · / for commands") && !s.contains("jazari ›"), "the mark and the placeholder, no row name: {s}");
        }
        let mut b = InputBar::default();
        b.paste("a\nb\nc");
        let (h, s) = field_screen(&b, 110);
        assert_eq!(h, 5);
        assert!(!s.contains("for commands"), "the hint shows only while the field is empty");
        let rows: Vec<&str> = s.lines().collect();
        assert!(rows[1].contains("│ › a") && rows[2].trim_start_matches('│').trim_start().starts_with('b'), "{s}");
        // A long line wraps under the text, not under the label.
        let mut b = InputBar::default();
        typed(&mut b, &"word ".repeat(40));
        let (h, s) = field_screen(&b, 110);
        assert_eq!(h, 4, "200 columns of text take 2 rows after the short mark:\n{s}");
        let words: Vec<&str> = s.lines().skip(1).take(2).flat_map(|r| r.trim_matches(|c| c == '│' || c == ' ').trim_start_matches("›").split_whitespace()).collect();
        assert!(words.iter().all(|w| *w == "word"), "a word never breaks: {words:?}");
        let mut b = InputBar::default();
        b.paste(&"x\n".repeat(20));
        let (h, s) = field_screen(&b, 110);
        assert_eq!(h, FIELD_MAX as u16 + 2, "at most {FIELD_MAX} rows of text");
        assert!(!s.lines().any(|r| r.contains("│ › ")), "the first rows scrolled away so the cursor shows");
    }
}
