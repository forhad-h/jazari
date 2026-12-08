//! Signals that something waits for the user: a session's permission prompt, question or plan,
//! or a question or an approval of one of jazari's workers. The dashboard then:
//! - draws its frame in amber, and the frame changes between amber and bright amber;
//! - shows an amber band in the header with the count and the names;
//! - tints the terminal's background with OSC 11, and restores it with OSC 111;
//! - puts the count in the terminal's window title with OSC 2.
//!
//! The setting `attention` chooses how much of this shows: `tint` (all of it, the default),
//! `frame` (everything but the background tint) or `off` (none of it).

use ratatui::style::Color;

/// The background colour while something waits: a dark amber.
const TINT: &str = "rgb:3a/2a/00";

/// How much the dashboard does to catch the user's eye.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Tint,
    Frame,
    Off,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Mode> {
        match text.trim().to_ascii_lowercase().as_str() {
            "tint" | "on" => Some(Mode::Tint),
            "frame" => Some(Mode::Frame),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Tint => "tint",
            Mode::Frame => "frame",
            Mode::Off => "off",
        }
    }
}

/// What waits for the user now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    /// The name of each session that waits, with what it waits for: `fix login (question)`.
    pub names: Vec<String>,
    /// Questions and approvals of jazari's workers that no team row names.
    pub build: usize,
    /// How many of `names` are the waiting tasks of jazari's team rows. They count under jazari
    /// build in the sidebar.
    pub teams: usize,
}

impl Waiting {
    pub fn count(&self) -> usize {
        self.names.len() + self.build
    }

    /// The header's text, such as `2 wait for you: fix login (question) · jazari build (1)`.
    pub fn line(&self) -> String {
        let mut parts = self.names.clone();
        if self.build > 0 {
            parts.push(format!("jazari build ({})", self.build));
        }
        format!("{} wait{} for you: {}", self.count(), if self.count() == 1 { "s" } else { "" }, parts.join(" · "))
    }
}

/// The colour of the dashboard's frame: grey when nothing waits, and amber that changes about
/// once a second when something waits.
pub fn frame_color(waiting: bool, mode: Mode, tick: u64) -> Color {
    match (waiting, mode) {
        (false, _) | (true, Mode::Off) => Color::Indexed(240),
        (true, _) if (tick / 4).is_multiple_of(2) => Color::Indexed(214),
        (true, _) => Color::Indexed(220),
    }
}

/// The escape codes that change the terminal when the waiting count goes from `before` to
/// `now`. Nothing when the count stays the same.
pub fn codes(before: Option<usize>, now: usize, mode: Mode, tmux: bool) -> String {
    if before == Some(now) {
        return String::new();
    }
    let mut out = String::new();
    let title = if now > 0 && mode != Mode::Off { format!("⚠ {now} waiting · jazari") } else { "jazari".to_string() };
    out.push_str(&wrap(&format!("\x1b]2;{title}\x07"), tmux));
    let was = before.unwrap_or(0) > 0;
    match (was, now > 0 && mode == Mode::Tint) {
        (false, true) => out.push_str(&wrap(&format!("\x1b]11;{TINT}\x07"), tmux)),
        (true, false) => out.push_str(&wrap("\x1b]111\x07", tmux)),
        _ => {}
    }
    out
}

/// The codes that undo every change, for when the dashboard quits: the default background, and
/// the window title from before the dashboard started (the title stack, CSI 23).
pub fn restore(tmux: bool) -> String {
    format!("{}\x1b[23;0t", wrap("\x1b]111\x07", tmux))
}

/// The code that saves the window title, so that [`restore`] can bring it back (CSI 22).
pub fn save_title() -> &'static str {
    "\x1b[22;0t"
}

/// Inside tmux, an OSC code reaches the outer terminal only in tmux's passthrough wrapper.
fn wrap(code: &str, tmux: bool) -> String {
    if tmux { format!("\x1bPtmux;{}\x1b\\", code.replace('\x1b', "\x1b\x1b")) } else { code.to_string() }
}

/// Whether the dashboard runs inside tmux.
pub fn in_tmux() -> bool {
    std::env::var_os("TMUX").is_some()
}

/// Keeps the last waiting count, and writes the codes for each change with `write`.
#[derive(Default)]
pub struct Signals {
    last: Option<usize>,
}

impl Signals {
    pub fn update(&mut self, now: usize, mode: Mode, tmux: bool, write: &mut dyn FnMut(&str)) {
        let codes = codes(self.last, now, mode, tmux);
        if !codes.is_empty() {
            write(&codes);
        }
        self.last = Some(now);
    }

    /// Forgets the last count, so that the next update writes every code again: after the
    /// terminal was given to an editor, or after the mode changed.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tint_comes_with_the_first_wait_and_goes_with_the_last() {
        let first = codes(Some(0), 2, Mode::Tint, false);
        assert!(first.contains("\x1b]11;rgb:3a/2a/00\x07"), "{first:?}");
        assert!(first.contains("\x1b]2;⚠ 2 waiting · jazari\x07"));
        let more = codes(Some(2), 3, Mode::Tint, false);
        assert!(!more.contains("]11;"), "the tint is set once");
        assert!(more.contains("⚠ 3 waiting"));
        let gone = codes(Some(3), 0, Mode::Tint, false);
        assert!(gone.contains("\x1b]111\x07"));
        assert!(gone.contains("\x1b]2;jazari\x07"));
        assert_eq!(codes(Some(1), 1, Mode::Tint, false), "", "no change, no codes");
    }

    #[test]
    fn frame_mode_keeps_the_background_and_off_keeps_the_title_plain() {
        assert!(!codes(Some(0), 1, Mode::Frame, false).contains("]11;"));
        assert!(codes(Some(0), 1, Mode::Frame, false).contains("⚠ 1 waiting"));
        assert!(codes(Some(0), 1, Mode::Off, false).contains("\x1b]2;jazari\x07"));
        assert_eq!(frame_color(true, Mode::Off, 0), Color::Indexed(240));
        assert_ne!(frame_color(true, Mode::Frame, 0), frame_color(true, Mode::Frame, 4), "the frame changes colour");
    }

    #[test]
    fn inside_tmux_each_code_is_wrapped_for_the_outer_terminal() {
        assert_eq!(wrap("\x1b]111\x07", true), "\x1bPtmux;\x1b\x1b]111\x07\x1b\\");
    }

    #[test]
    fn signals_write_only_on_a_change_and_again_after_a_reset() {
        let mut s = Signals::default();
        let mut out = Vec::new();
        s.update(0, Mode::Tint, false, &mut |c| out.push(c.to_string()));
        s.update(0, Mode::Tint, false, &mut |c| out.push(c.to_string()));
        assert_eq!(out.len(), 1, "the first update sets the title");
        s.update(1, Mode::Tint, false, &mut |c| out.push(c.to_string()));
        assert!(out[1].contains("]11;"), "the first wait tints the background");
        s.reset();
        s.update(1, Mode::Tint, false, &mut |c| out.push(c.to_string()));
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn the_header_line_names_each_wait() {
        let w = Waiting { names: vec!["fix login (question)".into()], build: 1, teams: 0 };
        assert_eq!(w.line(), "2 wait for you: fix login (question) · jazari build (1)");
        assert_eq!(Waiting { names: vec!["a (approval)".into()], build: 0, teams: 0 }.line(), "1 waits for you: a (approval)");
    }
}
