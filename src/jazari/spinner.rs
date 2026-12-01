//! The status line of `jazari build supervisor` in a terminal: a spinner, what the supervisor is doing,
//! and for how long. The supervisor's messages go through [`line`] and [`eline`], which clear the
//! status line first, so a message never lands on the same line. When the output is not a
//! terminal (the background service writes to a log), nothing is drawn.

use std::io::{IsTerminal, Write};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Clears the terminal's current line and puts the cursor at its start.
const CLEAR: &str = "\r\x1b[2K";

struct State {
    label: String,
    since: Instant,
    frame: usize,
    /// Whether the status line is on screen now.
    shown: bool,
}

/// None: no status line (not started, stopped, or not a terminal).
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the status line, if the output is a terminal.
pub fn start(label: &str) {
    if !std::io::stdout().is_terminal() {
        return;
    }
    *state() = Some(State { label: label.to_string(), since: Instant::now(), frame: 0, shown: false });
    std::thread::spawn(|| {
        loop {
            {
                let mut guard = state();
                let Some(s) = guard.as_mut() else { return };
                // One row only: a wrapped line can't be cleared with CLEAR.
                let width = ratatui::crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w));
                let text = format!("{} {} · {}", FRAMES[s.frame % FRAMES.len()], s.label, elapsed(s.since.elapsed()));
                let mut out = std::io::stdout().lock();
                let _ = write!(out, "{CLEAR}{}", crate::hook::truncate(&text, width.saturating_sub(1).max(10)));
                let _ = out.flush();
                s.frame += 1;
                s.shown = true;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    });
}

/// Changes what the status line says. The time shown counts from the last change.
pub fn set(label: &str) {
    if let Some(s) = state().as_mut()
        && s.label != label
    {
        s.label = label.to_string();
        s.since = Instant::now();
    }
}

/// Removes the status line and stops drawing it.
pub fn stop() {
    let mut guard = state();
    if guard.as_ref().is_some_and(|s| s.shown) {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "{CLEAR}");
        let _ = out.flush();
    }
    *guard = None;
}

/// Clears the status line if it is on screen. The caller holds the lock while it prints.
fn clear(guard: &mut Option<State>) {
    if let Some(s) = guard.as_mut().filter(|s| s.shown) {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "{CLEAR}");
        let _ = out.flush();
        s.shown = false;
    }
}

/// Prints a line to standard output, below the status line's place.
pub fn line(text: &str) {
    let mut guard = state();
    clear(&mut guard);
    println!("{text}");
}

/// Prints a line to standard error, below the status line's place.
pub fn eline(text: &str) {
    let mut guard = state();
    clear(&mut guard);
    eprintln!("{text}");
}

fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_time_reads_short() {
        assert_eq!(elapsed(Duration::from_secs(7)), "7s");
        assert_eq!(elapsed(Duration::from_secs(192)), "3m 12s");
        assert_eq!(elapsed(Duration::from_secs(3720)), "1h 02m");
    }
}
