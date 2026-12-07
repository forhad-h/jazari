//! The selected session's last reply (`o`), in the session box of the list grown upward, or on the
//! whole screen from a session's own screens: what it wrote when its last turn
//! ended, usually its report. It scrolls, `y` copies it and `t` opens the message box, so the next
//! step can be sent from here. The text is taken when the view opens, so a newer reply doesn't
//! move the page while it is read.

use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph, Wrap};
use std::cell::Cell;

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Indexed(247);

pub struct ReplyView {
    pub session: String,
    /// The session's name, for the title and the footer notes.
    pub name: String,
    pub text: String,
    /// When the reply was written, as an ISO-8601 timestamp.
    pub at: Option<String>,
    /// Whether the session has ended, so no message can reach it.
    pub ended: bool,
    pub scroll: u16,
    /// The furthest the page can scroll, set while drawing.
    pub max_scroll: Cell<u16>,
}

/// What a key asks of the dashboard.
#[derive(Debug, PartialEq, Eq)]
pub enum Key {
    Stay,
    Close,
    /// Copy the reply. The dashboard does it, on its own thread.
    Copy,
    /// Open the message box for the session.
    Message,
}

impl ReplyView {
    pub fn open(session: &crate::model::Session) -> Option<ReplyView> {
        let reply = session.last_reply()?;
        let crate::model::EventKind::Response(text) = &reply.kind else { return None };
        Some(ReplyView {
            session: session.id.clone(),
            name: session.project(),
            text: text.clone(),
            at: reply.at.clone(),
            ended: session.status == crate::model::Status::Ended,
            scroll: 0,
            max_scroll: Cell::new(u16::MAX),
        })
    }

    pub fn on_key(&mut self, code: KeyCode) -> Key {
        match code {
            KeyCode::Esc | KeyCode::Char('q' | 'o' | 'h') | KeyCode::Left => return Key::Close,
            KeyCode::Char('y') => return Key::Copy,
            KeyCode::Char('t') => return Key::Message,
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::Char('J') => self.scroll_by(crate::keys::SCROLL_STEP),
            KeyCode::Char('K') => self.scroll_by(-crate::keys::SCROLL_STEP),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(20),
            KeyCode::PageUp => self.scroll_by(-20),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = self.max_scroll.get(),
            _ => {}
        }
        Key::Stay
    }

    fn scroll_by(&mut self, delta: i32) {
        self.scroll = (self.scroll as i32 + delta).clamp(0, self.max_scroll.get() as i32) as u16;
    }

    pub fn keys(&self) -> Vec<(&'static str, String)> {
        let t = if self.ended { "session ended" } else { "message this session" };
        vec![
            ("↑↓ J/K", "scroll".into()),
            ("g/G", "top/bottom".into()),
            ("y", "copy reply".into()),
            ("t", t.into()),
            ("q/esc", "back".into()),
        ]
    }
}

/// Rows `lines` take when wrapped to `width`. Word wrapping can take a little more than an even
/// cut, so each wrapped line counts a few columns short.
fn wrapped_rows(lines: &[Line], width: u16) -> usize {
    let room = (width as usize).saturating_sub(4).max(1);
    lines.iter().map(|l| l.width().div_ceil(room).max(1)).sum()
}

/// Draws the reply in `area`, a bordered box: the whole body of a screen, or the session box of
/// the list grown upward. `why` is an optional block of lines above the reply, such as a note on
/// why the session stopped; it scrolls with the reply.
pub fn draw(f: &mut Frame, area: Rect, v: &ReplyView, why: Option<Vec<Line<'static>>>) {
    let when = v.at.as_deref().and_then(crate::ui::ago).map(|a| format!("· {a} ")).unwrap_or_default();
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::Indexed(240)))
        .padding(Padding::horizontal(1))
        .title(Line::from(vec![
            Span::raw(" Last reply ").fg(ACCENT).bold(),
            Span::styled(format!("· {} {when}", v.name), Style::new().fg(MUTED)),
            Span::styled("· J/K scroll · ", Style::new().fg(MUTED)),
            Span::raw("esc").bold(),
            Span::styled(" close ", Style::new().fg(MUTED)),
        ]))
        .title_bottom(Line::from(Span::styled(" y copy · t message ", Style::new().fg(MUTED))).alignment(Alignment::Right));
    let inner = block.inner(area);
    let mut lines = why.unwrap_or_default();
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.extend(crate::ui::markdown_lines(&v.text));
    let rows = wrapped_rows(&lines, inner.width);
    let max = rows.saturating_sub(inner.height as usize).min(u16::MAX as usize) as u16;
    v.max_scroll.set(max);
    let scroll = v.scroll.min(max);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((scroll, 0)).block(block), area);
    crate::ui::scrollbar(f, area, rows, scroll.into(), inner.height.into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Event, EventKind, Session, Status, TokenUsage};

    fn event(kind: EventKind, at: &str) -> Event {
        Event { at: Some(at.into()), kind, tokens: TokenUsage::default() }
    }

    fn session() -> Session {
        let mut s = Session::new("s1", 0.0);
        s.cwd = "/work/shop".into();
        s.stats.timeline = vec![
            event(EventKind::Prompt("add dark mode".into()), "2026-11-29T10:00:00Z"),
            event(EventKind::Response("First pass done.".into()), "2026-11-29T10:05:00Z"),
            event(EventKind::Prompt("now the tests".into()), "2026-11-29T10:06:00Z"),
            event(EventKind::Response("## Report\nTests pass.\nNext: ship it.".into()), "2026-11-29T10:09:00Z"),
            event(EventKind::Skill(0), "2026-11-29T10:10:00Z"),
        ];
        s
    }

    #[test]
    fn opens_on_the_latest_reply() {
        let v = ReplyView::open(&session()).unwrap();
        assert_eq!(v.text, "## Report\nTests pass.\nNext: ship it.");
        assert_eq!((v.name.as_str(), v.at.as_deref(), v.ended), ("shop", Some("2026-11-29T10:09:00Z"), false));
        assert!(ReplyView::open(&Session::new("s2", 0.0)).is_none(), "no reply yet");
    }

    #[test]
    fn keys_scroll_copy_message_and_close() {
        let mut s = session();
        let mut v = ReplyView::open(&s).unwrap();
        v.max_scroll.set(30);
        assert_eq!(v.on_key(KeyCode::Down), Key::Stay);
        assert_eq!(v.on_key(KeyCode::Char('j')), Key::Stay);
        assert_eq!(v.scroll, 2);
        v.on_key(KeyCode::Char('k'));
        assert_eq!(v.scroll, 1);
        v.on_key(KeyCode::Up);
        v.on_key(KeyCode::Up);
        assert_eq!(v.scroll, 0, "stops at the top");
        v.on_key(KeyCode::Char('G'));
        assert_eq!(v.scroll, 30);
        v.on_key(KeyCode::PageDown);
        assert_eq!(v.scroll, 30, "stops at the bottom");
        v.on_key(KeyCode::Char('g'));
        assert_eq!(v.scroll, 0);
        assert_eq!(v.on_key(KeyCode::Char('y')), Key::Copy);
        assert_eq!(v.on_key(KeyCode::Char('t')), Key::Message);
        for close in [KeyCode::Esc, KeyCode::Char('o'), KeyCode::Left] {
            assert_eq!(v.on_key(close), Key::Close);
        }
        assert_eq!(v.keys()[3], ("t", "message this session".to_string()));
        s.status = Status::Ended;
        assert_eq!(ReplyView::open(&s).unwrap().keys()[3], ("t", "session ended".to_string()));
    }

    #[test]
    fn capital_j_and_k_scroll_three_lines_without_the_page_keys() {
        let mut v = ReplyView::open(&session()).unwrap();
        v.max_scroll.set(30);
        v.on_key(KeyCode::Char('J'));
        assert_eq!(v.scroll, 3);
        v.on_key(KeyCode::Char('K'));
        v.on_key(KeyCode::Char('K'));
        assert_eq!(v.scroll, 0, "stops at the top");
        v.on_key(KeyCode::Char('G'));
        assert_eq!(v.scroll, 30);
        v.on_key(KeyCode::Char('J'));
        assert_eq!(v.scroll, 30, "stops at the bottom");
        v.on_key(KeyCode::Char('g'));
        assert_eq!(v.scroll, 0);
        assert!(v.keys().iter().any(|(k, _)| k.contains("J/K")), "the footer names them");
    }
}
