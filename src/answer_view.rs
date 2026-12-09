//! The dashboard's answer box (`r`): a session's waiting permission prompt or question, answered
//! with a key. The answer goes to the session's hook through [`crate::answer::server`]; the hook
//! then asks for Touch ID or the Mac password before an allow or an answer applies.
//!
//! A permission prompt or a plan opens a small box. A question (AskUserQuestion) fills the screen
//! and works like Claude Code's own question prompt: a tab per question, options with their
//! descriptions, the highlighted option's preview beside them, and a review step before sending.
//!
//! The dashboard also docks the same prompt in a box above the session's input field
//! ([`AnswerView::draw_docked`]), like Claude Code's own question prompt: numbered options, the
//! recommended one marked, a last row to type an answer.

use crate::answer::{Answer, MAX_TYPED, Question, Request, clean};
use crate::jazari::dashboard::{Action, TaskRow};
use crate::keys::ranked;
use crate::ui::wrap_line;
use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use std::collections::{BTreeMap, BTreeSet};

/// The most lines of a command or change that the box shows.
const DETAIL_LINES: usize = 14;
/// The narrowest window, inside its border, that shows a preview beside the options; a narrower
/// one shows it below them.
const SIDE_PREVIEW_WIDTH: u16 = 120;
/// The tallest preview box that the docked box makes room for.
const DOCKED_PREVIEW_ROWS: usize = 8;
/// The ending of an option label that Claude Code uses to mark its recommended choice.
const RECOMMENDED: &str = "(Recommended)";
/// The row of the highlighted option in the docked box.
const HIGHLIGHT: Color = Color::Indexed(238);

/// An option label without its trailing `(Recommended)`, and whether it had one.
pub fn mark_recommended(label: &str) -> (String, bool) {
    let t = label.trim_end();
    let cut = t.len().saturating_sub(RECOMMENDED.len());
    if t.len() > RECOMMENDED.len() && t.is_char_boundary(cut) && t[cut..].eq_ignore_ascii_case(RECOMMENDED) {
        let base = t[..cut].trim_end();
        if !base.is_empty() {
            return (base.to_string(), true);
        }
    }
    (label.to_string(), false)
}

/// The question of a worker's task as a question for the box: its options in the stored order
/// (the recommended one first), the recommended one with Claude Code's `(Recommended)` ending,
/// and what each one does as its description.
fn task_question(q: &crate::jazari::asks::Question) -> Question {
    let recommended = q.recommend.as_ref().map(|(r, _)| r.as_str());
    let options = q.choices.iter().map(|c| if Some(c.label.as_str()) == recommended { format!("{} {RECOMMENDED}", c.label) } else { c.label.clone() }).collect();
    let descriptions = q.choices.iter().map(|c| c.effect.clone()).collect();
    Question { question: q.decision.trim().to_string(), options, multi: false, header: String::new(), descriptions, previews: Vec::new() }
}

/// The lines between a worker's question and its options: why it asks, and what failed.
fn task_context(q: &crate::jazari::asks::Question) -> Vec<String> {
    let mut lines = Vec::new();
    if !q.why.trim().is_empty() {
        lines.push(format!("Why: {}", q.why.trim()));
    }
    if !q.failed.is_empty() {
        lines.push("What failed:".into());
        lines.extend(q.failed.iter().take(3).map(|l| format!("- {l}")));
    }
    lines
}

/// The number of a founder file's question as the box asks it: 2 for `Q2. Price?`.
fn file_question_number(question: &str) -> Option<usize> {
    let rest = question.strip_prefix('Q')?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    rest[digits.len()..].starts_with(". ").then(|| digits.parse().ok()).flatten()
}

/// The Build view's write for an answer in a worker's box: an option is a pick, typed text is an
/// answer, allow approves and deny denies. The answers to a founder file's questions (`Q1. …`)
/// go as one answer, a line for each: `Q1: Stripe`.
pub fn task_action(task: i64, answer: Answer) -> Option<Action> {
    match answer {
        Answer::Allow | Answer::AlwaysAllow => Some(Action::Approve { task }),
        Answer::Deny => Some(Action::Deny { task }),
        Answer::Choose { answers, .. } if answers.keys().any(|q| file_question_number(q).is_some()) => {
            let mut lines: Vec<(usize, String)> = answers.into_iter().map(|(q, a)| (file_question_number(&q).unwrap_or(usize::MAX), a)).map(|(n, a)| (n, format!("Q{n}: {}", a.trim()))).collect();
            lines.sort();
            Some(Action::Answer { task, text: lines.into_iter().map(|(_, l)| l).collect::<Vec<_>>().join("\n") })
        }
        Answer::Choose { answers, typed } => {
            let (q, text) = answers.into_iter().next()?;
            if typed.contains(&q) {
                Some(Action::Answer { task, text })
            } else {
                Some(Action::Pick { task, label: mark_recommended(&text).0 })
            }
        }
        _ => None,
    }
}

/// The number keys of `n` choices, as the footer names them: `1`, `1-2` … `1-9`.
fn numbers(n: usize) -> &'static str {
    const KEYS: [&str; 9] = ["1", "1-2", "1-3", "1-4", "1-5", "1-6", "1-7", "1-8", "1-9"];
    KEYS[n.clamp(1, 9) - 1]
}

/// What the docked box shows, in the order it stacks: fixed lines, detail lines that give way to
/// the rows below them, then the rows (the options).
struct Docked {
    head: Vec<Line<'static>>,
    cut: Vec<Line<'static>>,
    list: Vec<Line<'static>>,
    /// The row each line of `list` belongs to.
    rows: Vec<usize>,
    /// The highlighted row, which stays in view.
    at: Option<usize>,
}

pub struct AnswerView {
    pub session: String,
    pub name: String,
    pub req: Request,
    /// How many prompts of this session wait, this one included.
    pub waiting: usize,
    /// The tab in view: a question, or, after the last of several questions, the review step.
    step: usize,
    /// The highlighted row of each question: an option, then "Type something" for a single-select
    /// question or "Next" for a multi-select one.
    cursor: Vec<usize>,
    chosen: BTreeMap<String, String>,
    /// The questions answered with typed text.
    typed: BTreeSet<String>,
    /// The text being typed for the current question, while the input line is open.
    typing: Option<String>,
    /// The options marked so far, for each multi-select question.
    marked: Vec<Vec<bool>>,
    /// Whether this machine can confirm that the user is present. Without it, only deny is offered.
    can_allow: bool,
    /// The build task whose question or approval this is, when it comes from one of jazari's
    /// workers and not from a session's hook.
    pub task: Option<i64>,
    /// For a worker's task: the lines between the question and its options, such as why it asks.
    context: Vec<String>,
    /// The first line that a worker's box shows when it is taller than its room, and whether the
    /// box follows the highlighted option (after `↑↓`) instead.
    top: std::cell::Cell<usize>,
    follow: std::cell::Cell<bool>,
    /// Whether the last drawn box was taller than its room, so the keys name `shift+↑↓`.
    scrolls: std::cell::Cell<bool>,
}

/// What a key press did.
#[derive(Debug, PartialEq)]
pub enum Key {
    Stay,
    Close,
    Send(Answer),
}

impl AnswerView {
    pub fn open(session: &str, name: String, req: Request, waiting: usize, can_allow: bool) -> AnswerView {
        let marked = req.questions.iter().map(|q| vec![false; q.options.len()]).collect();
        let cursor = vec![0; req.questions.len()];
        AnswerView { session: session.to_string(), name, req, waiting, step: 0, cursor, chosen: BTreeMap::new(), typed: BTreeSet::new(), typing: None, marked, can_allow, task: None, context: Vec::new(), top: Default::default(), follow: Default::default(), scrolls: Default::default() }
    }

    /// The question or approval of a worker's task, for the docked box, read the same way as
    /// Telegram reads it ([`crate::jazari::asks::Wait`]):
    /// - a question: the question, then why it asks, then its options (the recommended one first
    ///   and marked) with what each one does, then a row to type an answer;
    /// - a founder file's questions: one tab for each `Q1`, `Q2` …, each answered with typed text;
    /// - an approval: what the team wants to do and why, then Approve and Deny. `can_approve` says
    ///   whether the presence check can run: without it, only Deny is offered, as in the Build view.
    pub fn for_task(t: &TaskRow, waiting: usize, can_approve: bool) -> AnswerView {
        use crate::jazari::asks::Kind;
        let name = format!("{} #{}", t.product, t.id);
        let mut req = Request { session: format!("build-task-{}", t.id), project: t.product.clone(), tool: String::new(), summary: String::new(), detail: String::new(), questions: Vec::new(), rule: None, opened: t.updated, until: f64::INFINITY };
        let mut can_allow = true;
        let mut context = Vec::new();
        match t.wait() {
            Some(w) if w.kind == Kind::Approval => {
                req.tool = "Approval".into();
                req.summary = w.q.decision.clone();
                req.detail = t.approval.as_deref().unwrap_or_default().lines().skip(1).collect::<Vec<_>>().join("\n");
                context = task_context(&w.q);
                can_allow = can_approve;
            }
            Some(w) if w.kind == Kind::FounderFile && !w.q.questions.is_empty() => {
                for (i, text) in w.q.questions.iter().enumerate() {
                    req.questions.push(Question { question: format!("Q{}. {text}", i + 1), options: Vec::new(), multi: false, header: format!("Q{}", i + 1), descriptions: Vec::new(), previews: Vec::new() });
                }
                context.push(w.q.decision.clone());
                context.extend(task_context(&w.q));
            }
            Some(w) => {
                req.questions.push(task_question(&w.q));
                context = task_context(&w.q);
                if w.kind == Kind::FounderFile {
                    context.push("Type your answers here, one for each question: Q1: …, Q2: …".into());
                }
            }
            None => {}
        }
        AnswerView { task: Some(t.id), context, ..AnswerView::open(&req.session.clone(), name, req, waiting, can_allow) }
    }

    fn is_question(&self) -> bool {
        !self.req.questions.is_empty()
    }

    /// Whether the review step is in view. Only a prompt with several questions has one.
    fn reviewing(&self) -> bool {
        self.req.questions.len() > 1 && self.step == self.req.questions.len()
    }

    /// The last tab: the review step, or the only question.
    fn last_step(&self) -> usize {
        if self.req.questions.len() > 1 { self.req.questions.len() } else { 0 }
    }

    fn answered(&self, i: usize) -> bool {
        self.chosen.contains_key(&self.req.questions[i].question)
    }

    fn all_answered(&self) -> bool {
        (0..self.req.questions.len()).all(|i| self.answered(i))
    }

    /// Records an option as the answer to the current question and moves on.
    fn choose(&mut self, label: String) -> Key {
        let q = self.req.questions[self.step].question.clone();
        self.typed.remove(&q);
        self.chosen.insert(q, label);
        self.typing = None;
        self.next()
    }

    /// Moves on after an answer: a single question sends at once; with several, the next tab
    /// opens, and after the last question the review step.
    fn next(&mut self) -> Key {
        if self.req.questions.len() == 1 {
            return self.send();
        }
        self.step += 1;
        Key::Stay
    }

    fn send(&mut self) -> Key {
        Key::Send(Answer::Choose { answers: std::mem::take(&mut self.chosen), typed: std::mem::take(&mut self.typed) })
    }

    /// Marks or unmarks an option of the current multi-select question. The answer is the marked
    /// labels in the options' order, joined with ", ".
    fn toggle(&mut self, i: usize) {
        let q = &self.req.questions[self.step];
        let marks = &mut self.marked[self.step];
        marks[i] = !marks[i];
        let labels: Vec<&str> = q.options.iter().zip(marks.iter()).filter(|(_, m)| **m).map(|(o, _)| o.as_str()).collect();
        if labels.is_empty() {
            self.chosen.remove(&q.question);
        } else {
            self.chosen.insert(q.question.clone(), labels.join(", "));
        }
    }

    /// Sends typed text: a plan's note, or the answer to the current question. Text that matches
    /// an option's label is sent as that option.
    fn send_typed(&mut self) -> Key {
        let text = self.typing.as_deref().unwrap_or("").trim().to_string();
        if text.is_empty() {
            return Key::Stay;
        }
        if self.req.is_plan() {
            return Key::Send(Answer::KeepPlanning { text });
        }
        let q = &self.req.questions[self.step];
        if let Some(label) = q.options.iter().find(|o| o.eq_ignore_ascii_case(&text)) {
            return self.choose(label.clone());
        }
        let q = q.question.clone();
        self.chosen.insert(q.clone(), text);
        self.typed.insert(q);
        self.typing = None;
        self.next()
    }

    /// A key while the input line is open: digits and letters are text here, and Esc goes back to
    /// the options.
    fn on_typing_key(&mut self, code: KeyCode) -> Key {
        let text = self.typing.get_or_insert_with(String::new);
        match code {
            KeyCode::Esc => self.typing = None,
            KeyCode::Enter => return self.send_typed(),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) if !c.is_control() && text.chars().count() < MAX_TYPED => text.push(c),
            _ => {}
        }
        Key::Stay
    }

    pub fn on_key(&mut self, code: KeyCode) -> Key {
        match code {
            KeyCode::PageUp | KeyCode::PageDown => {
                let top = self.top.get();
                self.top.set(if code == KeyCode::PageUp { top.saturating_sub(5) } else { top + 5 });
                self.follow.set(false);
                return Key::Stay;
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k') => self.follow.set(true),
            _ => {}
        }
        if self.typing.is_some() {
            return self.on_typing_key(code);
        }
        if matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
            return Key::Close;
        }
        if self.req.is_plan() {
            // The numbers are the rows as the box lists them; y and n stay as yes and no.
            let pick = match code {
                KeyCode::Char(d @ '1'..='9') => self.plan_choices().get(d as usize - '1' as usize).map(|(_, p)| *p),
                KeyCode::Char('y') if self.can_allow => Some(PlanPick::Approve),
                KeyCode::Char('n') => Some(PlanPick::KeepPlanning),
                _ => None,
            };
            return match pick {
                Some(PlanPick::Approve) => Key::Send(Answer::ApprovePlan { accept_edits: false }),
                Some(PlanPick::ApproveEdits) => Key::Send(Answer::ApprovePlan { accept_edits: true }),
                // A note is an instruction to Claude, so it needs the presence check like an allow.
                Some(PlanPick::Note) => {
                    self.typing = Some(String::new());
                    Key::Stay
                }
                Some(PlanPick::KeepPlanning) => Key::Send(Answer::Deny),
                None => Key::Stay,
            };
        }
        if !self.is_question() {
            return match code {
                KeyCode::Char('y') if self.can_allow => Key::Send(Answer::Allow),
                KeyCode::Char('A') if self.can_allow && self.req.rule.is_some() => Key::Send(Answer::AlwaysAllow),
                KeyCode::Char('n') => Key::Send(Answer::Deny),
                // The numbers are the rows as the docked box lists them.
                KeyCode::Char(d @ '1'..='9') => self.permission_choices().into_iter().nth(d as usize - '1' as usize).map_or(Key::Stay, |(_, a)| Key::Send(a)),
                _ => Key::Stay,
            };
        }
        self.on_question_key(code)
    }

    /// The choices of a permission prompt, in the order of their numbers. Without a presence check
    /// only deny is offered, and "always allow" only when the prompt has a rule to add.
    /// The choices of a plan, in the order of their numbers.
    fn plan_choices(&self) -> Vec<(&'static str, PlanPick)> {
        let mut choices = Vec::new();
        if self.can_allow {
            choices.extend([("Approve, ask before each edit", PlanPick::Approve), ("Approve, accept edits", PlanPick::ApproveEdits), ("Keep planning with a note", PlanPick::Note)]);
        }
        choices.push(("Keep planning", PlanPick::KeepPlanning));
        choices
    }

    fn permission_choices(&self) -> Vec<(String, Answer)> {
        let mut choices = Vec::new();
        if self.can_allow {
            choices.push((if self.task.is_some() { "Approve" } else { "Allow" }.to_string(), Answer::Allow));
            if self.req.rule.is_some() {
                choices.push(("Always allow".to_string(), Answer::AlwaysAllow));
            }
        }
        choices.push(("Deny".to_string(), Answer::Deny));
        choices
    }

    /// A key on a question or the review step. Without a presence check the keys only move around,
    /// so the user can read every question and preview but answers at the terminal.
    fn on_question_key(&mut self, code: KeyCode) -> Key {
        match code {
            KeyCode::Right | KeyCode::Tab => {
                self.step = (self.step + 1).min(self.last_step());
                return Key::Stay;
            }
            KeyCode::Left | KeyCode::BackTab => {
                self.step = self.step.saturating_sub(1);
                return Key::Stay;
            }
            _ => {}
        }
        if self.reviewing() {
            if code == KeyCode::Enter && self.can_allow {
                match (0..self.req.questions.len()).find(|&i| !self.answered(i)) {
                    Some(i) => self.step = i,
                    None => return self.send(),
                }
            }
            return Key::Stay;
        }
        let q = self.req.questions[self.step].clone();
        let rows = q.options.len() + 1;
        let at = self.cursor[self.step];
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor[self.step] = at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.cursor[self.step] = (at + 1).min(rows - 1),
            _ if !self.can_allow => {}
            KeyCode::Char(d @ '1'..='9') => {
                let i = d as usize - '1' as usize;
                if i < q.options.len() {
                    self.cursor[self.step] = i;
                    if !q.multi {
                        return self.choose(q.options[i].clone());
                    }
                    self.toggle(i);
                }
            }
            KeyCode::Char(' ') if q.multi && at < q.options.len() => self.toggle(at),
            KeyCode::Enter if at < q.options.len() => {
                if !q.multi {
                    return self.choose(q.options[at].clone());
                }
                self.toggle(at);
            }
            KeyCode::Enter if q.multi && self.answered(self.step) => return self.next(),
            // A multi-select question takes only its options, so it has no input line.
            KeyCode::Enter | KeyCode::Char('e') if !q.multi => {
                self.cursor[self.step] = rows - 1;
                let before = self.typed.contains(&q.question).then(|| self.chosen.get(&q.question).cloned()).flatten();
                self.typing = Some(before.unwrap_or_default());
            }
            _ => {}
        }
        Key::Stay
    }

    /// Whether the input line is open, so letters are text.
    /// Whether the last drawn box was taller than its room, so `shift+↑↓` scroll it.
    pub fn overflows(&self) -> bool {
        self.scrolls.get()
    }

    pub fn typing(&self) -> bool {
        self.typing.is_some()
    }

    /// The footer's key hints.
    pub fn keys(&self) -> Vec<(&'static str, String)> {
        // A worker's task waits in jazari's store; a session's prompt also waits in its terminal.
        let leave = ("q/esc", if self.task.is_some() { "answer later" } else { "answer in the terminal" }.to_string());
        if self.typing.is_some() {
            return if self.req.is_plan() {
                vec![("enter", "send the note and keep planning".into()), ("esc", "back".into())]
            } else {
                vec![("enter", "send the typed answer".into()), ("esc", "back to the options".into())]
            };
        }
        if self.req.is_plan() {
            let last = self.plan_choices().len();
            return vec![(if last > 1 { "1-4" } else { "1" }, "choose".to_string()), leave];
        }
        if !self.is_question() {
            let mut keys = Vec::new();
            if self.can_allow {
                keys.push(("y", if self.task.is_some() { "approve" } else { "allow" }.to_string()));
                if self.req.rule.is_some() {
                    keys.push(("A", "always allow".into()));
                }
            }
            keys.push(("n", "deny".into()));
            if self.can_allow {
                keys.push((numbers(self.permission_choices().len()), "choose".into()));
            }
            keys.push(leave);
            return keys;
        }
        let several = self.req.questions.len() > 1;
        let mut keys = Vec::new();
        if self.reviewing() {
            if self.can_allow {
                keys.push(("enter", if self.all_answered() { "send the answers" } else { "answer the rest" }.to_string()));
            }
            keys.extend([("←", "back to the questions".to_string()), leave]);
            return keys;
        }
        let q = &self.req.questions[self.step];
        let on_option = self.cursor[self.step] < q.options.len();
        keys.push(("↑↓", "move".to_string()));
        if self.scrolls.get() {
            keys.push(("shift+↑↓", "scroll".to_string()));
        }
        if self.can_allow && q.multi {
            let enter = if on_option { "mark" } else if several { "next" } else { "send the marked" };
            keys.extend([("enter", enter.to_string()), ("space", "mark".into()), (numbers(q.options.len()), "mark".into())]);
        } else if self.can_allow {
            keys.push(("enter", if on_option { "choose" } else { "type an answer" }.to_string()));
            keys.push((numbers(q.options.len()), "choose".into()));
            keys.push(("e", "type an answer".into()));
        }
        if several {
            keys.push(("←→", "questions".into()));
        }
        keys.push(leave);
        keys
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, now: f64) {
        if self.is_question() {
            self.draw_questions(f, area, now);
        } else {
            self.draw_box(f, area, now);
        }
    }

    fn title(&self) -> Line<'static> {
        let of = if self.waiting > 1 { format!(" (1 of {})", self.waiting) } else { String::new() };
        Line::from(format!(" {} asks{of} ", clean(&self.name))).bold()
    }

    /// The last lines: what an answer needs, and that the terminal can still answer.
    fn notes(&self, now: f64) -> Vec<Line<'static>> {
        let muted = Style::new().fg(Color::DarkGray);
        let left = (self.req.until - now).max(0.0) as u64;
        let first = if self.req.is_plan() && self.can_allow {
            "Approving, or a note for Claude, then asks for Touch ID or your password. Keep planning alone does not."
        } else if self.can_allow {
            "An allow or an answer then asks for Touch ID or your password."
        } else if self.is_question() {
            "Answering needs Touch ID (macOS); here you can only read the questions."
        } else {
            "Allowing or answering needs Touch ID (macOS); here you can only deny."
        };
        let mut out = Vec::new();
        // While the presence check is off, an allow or an answer asks for nothing.
        if crate::presence::on() || !self.can_allow {
            out.push(Line::from(Span::styled(first, muted)));
        }
        out.push(Line::from(Span::styled(format!("The terminal prompt stays open too; the first answer wins. {left} s left."), muted)));
        out
    }

    /// The small centered box of a permission prompt or a plan.
    fn draw_box(&self, f: &mut Frame, area: Rect, now: f64) {
        let muted = Style::new().fg(Color::DarkGray);
        let w = area.width.saturating_sub(8).min(110);
        let mut lines = Vec::new();
        if self.req.is_plan() {
            lines.push(Line::from(vec![Span::raw("Approve the "), Span::raw(clean(&self.req.summary)).bold()]));
            lines.push(Line::from(""));
            let plan: Vec<&str> = self.req.detail.lines().collect();
            for l in plan.iter().take(DETAIL_LINES) {
                lines.push(Line::from(clean(l)));
            }
            if plan.len() > DETAIL_LINES {
                lines.push(Line::from(Span::styled(format!("… {} more lines", plan.len() - DETAIL_LINES), muted)));
            }
            if let Some(text) = &self.typing {
                lines.push(Line::from(""));
                lines.push(input_line(" Your note: ", text, w));
            }
        } else {
            lines.push(Line::from(vec![Span::raw(format!("{}: ", clean(&self.req.tool))), Span::raw(clean(&self.req.summary)).bold()]));
            lines.push(Line::from(""));
            let detail: Vec<&str> = self.req.detail.lines().collect();
            for l in detail.iter().take(DETAIL_LINES) {
                let color = if l.starts_with("- ") { Color::Red } else if l.starts_with("+ ") { Color::Green } else { Color::Yellow };
                lines.push(Line::from(Span::styled(clean(l), Style::new().fg(color))));
            }
            if detail.len() > DETAIL_LINES {
                lines.push(Line::from(Span::styled(format!("… {} more lines", detail.len() - DETAIL_LINES), muted)));
            }
            if let Some(rule) = &self.req.rule {
                lines.push(Line::from(""));
                lines.push(Line::from(vec![Span::styled("A adds the rule: ", muted), Span::raw(clean(rule))]));
            }
        }
        lines.push(Line::from(""));
        lines.extend(self.notes(now));
        // Count wrapped rows, so long lines don't push the last lines out of the box.
        let inner = (w as usize).saturating_sub(2).max(1);
        let rows: usize = lines.iter().map(|l| l.width().max(1).div_ceil(inner)).sum();
        let h = (rows as u16 + 2).min(area.height);
        let [_, rect, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(w), Constraint::Fill(1)]).areas(area);
        let [_, rect, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(h), Constraint::Fill(1)]).areas(rect);
        f.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Yellow))
            .title(self.title())
            .title_bottom(crate::ui::window_keys(&ranked(self.keys()), rect.width));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), rect);
    }

    /// The full-screen window of a question prompt.
    fn draw_questions(&self, f: &mut Frame, area: Rect, now: f64) {
        let muted = Style::new().fg(Color::DarkGray);
        f.render_widget(Clear, area);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Yellow))
            .title(self.title())
            .title_bottom(crate::ui::window_keys(&ranked(self.keys()), area.width));
        let inner = block.inner(area).inner(Margin { horizontal: 1, vertical: 0 });
        f.render_widget(block, area);
        let width = inner.width as usize;
        let notes: Vec<Line> = self.notes(now).into_iter().flat_map(|l| wrap_line(l, width)).collect();
        let tabs = if self.req.questions.len() > 1 { 2 } else { 0 };
        let [top, tab_row, body, notes_rect] =
            Layout::vertical([Constraint::Length(2), Constraint::Length(tabs), Constraint::Fill(1), Constraint::Length(notes.len() as u16 + 1)]).areas(inner);
        let id: String = self.req.session.chars().take(8).collect();
        f.render_widget(Paragraph::new(Line::from(vec![Span::raw(clean(&self.req.project)).bold(), Span::styled(format!(" · session {}", clean(&id)), muted)])), top);
        if tabs > 0 {
            f.render_widget(Paragraph::new(self.tabs()), tab_row);
        }
        let [_, notes_rect] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(notes_rect);
        f.render_widget(Paragraph::new(notes), notes_rect);
        if self.reviewing() {
            f.render_widget(Paragraph::new(self.review_lines()).wrap(Wrap { trim: false }), body);
            return;
        }
        let q = &self.req.questions[self.step];
        let mut head: Vec<Line> = clean(&q.question).lines().flat_map(|l| wrap_line(Line::from(l.to_string()).bold(), width)).collect();
        if q.multi {
            head.push(Line::from(Span::styled("Choose any that apply.", muted)));
        }
        head.extend(self.context_lines(width));
        let [head_rect, body] = Layout::vertical([Constraint::Length(head.len() as u16 + 1), Constraint::Fill(1)]).areas(body);
        f.render_widget(Paragraph::new(head), head_rect);
        let has_preview = q.previews.iter().any(|p| !p.trim().is_empty());
        if has_preview && inner.width >= SIDE_PREVIEW_WIDTH {
            let list_w = (inner.width * 2 / 5).clamp(40, 70);
            let [list, _, preview] = Layout::horizontal([Constraint::Length(list_w), Constraint::Length(2), Constraint::Fill(1)]).areas(body);
            self.draw_list(f, list, q);
            draw_preview(f, preview, q, self.cursor[self.step]);
        } else if has_preview {
            // Below the options, when the options leave room for a few lines of it.
            let rows = self.list_lines(q, width).0.len() as u16;
            let [list, _, preview] = Layout::vertical([Constraint::Length(rows.min(body.height)), Constraint::Length(1), Constraint::Fill(1)]).areas(body);
            self.draw_list(f, list, q);
            if preview.height >= 4 {
                draw_preview(f, preview, q, self.cursor[self.step]);
            }
        } else {
            self.draw_list(f, body, q);
        }
    }

    /// The rows that the docked box needs at `width` columns, border included: at least 5 and at
    /// most `max`. A preview adds its rows only when they fit within `max` too.
    pub fn docked_height(&self, width: u16, max: u16) -> u16 {
        let d = self.docked_content((width.saturating_sub(4) as usize).max(1));
        let mut rows = d.head.len() + d.cut.len().min(DETAIL_LINES) + d.list.len() + 2;
        if let Some(preview) = self.docked_preview_rows()
            && rows + preview <= max as usize
        {
            rows += preview;
        }
        (rows.min(u16::MAX as usize) as u16).max(5).min(max)
    }

    /// The question prompt or permission prompt, docked in `area` above the session's input field.
    /// It draws inside `area` only: a bordered box, then the question or the command, then the
    /// numbered options, and the preview when there is room for it.
    pub fn draw_docked(&self, f: &mut Frame, area: Rect, _now: f64) {
        f.render_widget(Clear, area);
        let inner = Block::bordered().inner(area).inner(Margin { horizontal: 1, vertical: 0 });
        let d = self.docked_content((inner.width as usize).max(1));
        let avail = inner.height as usize;
        let scrolls = self.task.is_some() && d.head.len() + d.cut.len() + d.list.len() > avail;
        self.scrolls.set(scrolls);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Yellow))
            .title(self.docked_title());
        // The footer under the box lists its keys, so its border doesn't repeat them.
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        if scrolls {
            return self.draw_scrolled(f, inner, d);
        }
        // The options matter most: a tall question gives up its first lines before they lose room.
        let head_h = d.head.len().min(avail.saturating_sub(d.list.len().min(3)));
        let after_head = avail - head_h;
        let list_h = d.list.len().min(after_head);
        let cut_h = d.cut.len().min(after_head - list_h);
        let spare = after_head - list_h - cut_h;
        let take = |y: usize, h: usize| Rect { x: inner.x, y: inner.y + y as u16, width: inner.width, height: h as u16 };
        f.render_widget(Paragraph::new(d.head.iter().take(head_h).cloned().collect::<Vec<_>>()), take(0, head_h));
        if cut_h > 0 {
            let mut cut: Vec<Line> = d.cut.iter().take(cut_h).cloned().collect();
            if d.cut.len() > cut_h {
                cut.truncate(cut_h - 1);
                cut.push(Line::from(Span::styled(format!("… {} more lines", d.cut.len() - cut.len()), Style::new().fg(Color::DarkGray))));
            }
            f.render_widget(Paragraph::new(cut), take(head_h, cut_h));
        }
        let list = take(head_h + cut_h, list_h);
        let end = d.at.and_then(|at| d.rows.iter().rposition(|r| *r == at)).map_or(0, |e| e + 1);
        let skip = end.saturating_sub(list_h);
        f.render_widget(Paragraph::new(d.list.iter().skip(skip).take(list_h).cloned().collect::<Vec<_>>()), list);
        crate::ui::scrollbar_beside(f, list, d.list.len(), skip, list_h);
        if self.is_question() && !self.reviewing() && self.docked_preview_rows().is_some() && spare >= 3 {
            let q = &self.req.questions[self.step];
            draw_preview(f, take(head_h + cut_h + list_h, spare.min(DOCKED_PREVIEW_ROWS)), q, self.cursor[self.step]);
        }
    }

    /// A worker's box that is taller than its room, as one list that scrolls: the question, why it
    /// asks, then the options. It starts at the top, follows the highlighted option after `↑↓`, and
    /// `pgup`/`pgdn` move it. So no part of a long question is cut.
    fn draw_scrolled(&self, f: &mut Frame, inner: Rect, d: Docked) {
        let avail = inner.height as usize;
        let before = d.head.len() + d.cut.len();
        let lines: Vec<Line> = d.head.into_iter().chain(d.cut).chain(d.list).collect();
        let last = lines.len() - avail;
        let top = if self.follow.get() {
            let end = d.at.and_then(|at| d.rows.iter().rposition(|r| *r == at)).map_or(0, |e| before + e + 1);
            end.saturating_sub(avail)
        } else {
            self.top.get()
        }
        .min(last);
        self.top.set(top);
        let shown: Vec<Line> = lines.iter().skip(top).take(avail).cloned().collect();
        f.render_widget(Paragraph::new(shown), inner);
        crate::ui::scrollbar_beside(f, inner, lines.len(), top, avail);
    }

    /// The rows of the highlighted question's preview box, when it has a preview.
    fn docked_preview_rows(&self) -> Option<usize> {
        if !self.is_question() || self.reviewing() {
            return None;
        }
        let q = &self.req.questions[self.step];
        q.previews.iter().any(|p| !p.trim().is_empty()).then(|| (q.previews.iter().map(|p| p.lines().count()).max().unwrap_or(0).max(1) + 2).min(DOCKED_PREVIEW_ROWS))
    }

    /// The docked box's title: the session, what waits, and where the user is among the questions.
    fn docked_title(&self) -> Line<'static> {
        let what = if self.req.is_plan() {
            " asks to approve a plan".to_string()
        } else if self.is_question() {
            " asks".to_string()
        } else if self.task.is_some() {
            " asks for your approval".to_string()
        } else {
            format!(" asks to use {}", clean(&self.req.tool))
        };
        let mut more = String::new();
        if self.req.questions.len() > 1 {
            more = if self.reviewing() { " · review".to_string() } else { format!(" · {} of {}", self.step + 1, self.req.questions.len()) };
        }
        if self.waiting > 1 {
            more.push_str(&format!(" · {} waiting", self.waiting));
        }
        Line::from(format!(" {}{what}{more} ", clean(&self.name))).bold()
    }

    /// The tab chips on one line; the arrows go first when the line is too wide for `width`.
    fn docked_tabs(&self, width: usize) -> Line<'static> {
        let tabs = self.tabs();
        if tabs.width() <= width {
            return tabs;
        }
        let mut spans = tabs.spans;
        spans.pop();
        spans.remove(0);
        Line::from(spans)
    }

    /// The context lines of a worker's question, wrapped: why it asks in plain text after a muted
    /// label, and what failed in yellow.
    fn context_lines(&self, width: usize) -> Vec<Line<'static>> {
        let muted = Style::new().fg(Color::DarkGray);
        self.context
            .iter()
            .flat_map(|l| {
                let l = clean(l);
                let line = if let Some(rest) = l.strip_prefix("Why: ") {
                    Line::from(vec![Span::styled("Why: ", muted), Span::raw(rest.to_string())])
                } else if l.starts_with("- ") {
                    Line::from(Span::styled(l.clone(), Style::new().fg(Color::Yellow)))
                } else if l == "What failed:" {
                    Line::from(Span::styled(l.clone(), muted))
                } else {
                    Line::from(Span::raw(l.clone()))
                };
                wrap_line(line, width).into_iter().take(4)
            })
            .collect()
    }

    fn docked_content(&self, width: usize) -> Docked {
        let muted = Style::new().fg(Color::DarkGray);
        let accent = Style::new().fg(Color::Cyan);
        if self.is_question() {
            let mut head = Vec::new();
            if self.req.questions.len() > 1 {
                head.push(self.docked_tabs(width));
            }
            if self.reviewing() {
                return Docked { head, cut: Vec::new(), list: self.docked_review(width), rows: Vec::new(), at: None };
            }
            let q = &self.req.questions[self.step];
            // A worker's question shows whole: the box scrolls when it is taller than its room.
            let most = if self.task.is_some() { usize::MAX } else { 6 };
            head.extend(clean(&q.question).lines().flat_map(|l| wrap_line(Line::from(l.to_string()).bold(), width)).take(most));
            if q.multi {
                head.push(Line::from(Span::styled("Choose any that apply.", muted)));
            }
            let (list, rows) = self.docked_list(q, width);
            return Docked { head, cut: self.context_lines(width), list, rows, at: Some(self.cursor[self.step]) };
        }
        let plan = self.req.is_plan();
        let first = if plan {
            Line::from(vec![Span::raw("Approve the "), Span::raw(clean(&self.req.summary)).bold()])
        } else if self.task.is_some() {
            Line::from(Span::raw(clean(&self.req.summary)).bold())
        } else {
            Line::from(vec![Span::raw(format!("{}: ", clean(&self.req.tool))), Span::raw(clean(self.req.summary.trim().trim_matches('`'))).bold()])
        };
        let head: Vec<Line> = wrap_line(first, width).into_iter().take(2).collect();
        // A command that the summary already shows in full is not repeated.
        let repeated = self.req.detail.trim() == self.req.summary.trim().trim_matches('`');
        let detail = if repeated { "" } else { self.req.detail.as_str() };
        let mut cut = self.context_lines(width);
        cut.extend(detail.lines().flat_map(|l| {
            let color = if plan { None } else if l.starts_with("- ") { Some(Color::Red) } else if l.starts_with("+ ") { Some(Color::Green) } else { Some(Color::Yellow) };
            let style = color.map_or(Style::new(), |c| Style::new().fg(c));
            wrap_line(Line::from(Span::styled(clean(l), style)), width)
        }));
        let number = |i: usize, label: &str, rest: Option<&str>| {
            let mut spans = vec![Span::styled(format!("  {}. ", i + 1), muted), Span::raw(label.to_string())];
            if let Some(rest) = rest {
                spans.extend([Span::raw("  "), Span::styled(clean(rest), muted)]);
            }
            Line::from(spans)
        };
        let mut list: Vec<Line> = Vec::new();
        if plan {
            for (i, (text, _)) in self.plan_choices().iter().enumerate() {
                list.push(Line::from(vec![Span::raw("  "), Span::styled(format!("{}.", i + 1), accent.bold()), Span::raw(format!(" {text}"))]));
            }
            if let Some(text) = &self.typing {
                list.push(input_line(" Your note: ", text, width as u16));
            }
        } else {
            for (i, (label, answer)) in self.permission_choices().iter().enumerate() {
                let rest = match answer {
                    Answer::AlwaysAllow => self.req.rule.as_deref(),
                    // What a worker's approval does when chosen.
                    Answer::Allow if self.task.is_some() => Some(crate::jazari::asks::APPROVE_EFFECT),
                    Answer::Deny if self.task.is_some() => Some(crate::jazari::asks::DENY_EFFECT),
                    _ => None,
                };
                list.push(number(i, label, rest));
            }
        }
        let rows = (0..list.len()).collect();
        Docked { head, cut, list, rows, at: None }
    }

    /// The options of `q` for the docked box: numbered, the highlighted one marked with `›` and a
    /// background, each description beside its option when it fits and under it when it doesn't,
    /// then the row to type an answer (or "Next"); and for each line, the row it belongs to.
    fn docked_list(&self, q: &Question, width: usize) -> (Vec<Line<'static>>, Vec<usize>) {
        let muted = Style::new().fg(Color::DarkGray);
        let accent = Style::new().fg(Color::Cyan);
        let at = self.cursor[self.step];
        let answer = self.chosen.get(&q.question);
        let typed = self.typed.contains(&q.question);
        let (mut lines, mut rows) = (Vec::new(), Vec::new());
        let marker = |cur: bool| Span::styled(if cur { "› " } else { "  " }, accent.bold());
        for (i, label) in q.options.iter().enumerate() {
            let cur = at == i;
            let mut spans = vec![marker(cur), Span::styled(format!("{}. ", i + 1), if cur { accent } else { muted })];
            if q.multi {
                let on = self.marked[self.step][i];
                spans.push(Span::styled(if on { "[✔] " } else { "[ ] " }, if on { Style::new().fg(Color::Green) } else { muted }));
            }
            let (base, recommended) = mark_recommended(&clean(label).replace('\n', " "));
            spans.push(Span::styled(base, if cur { accent.bold() } else { Style::new() }));
            if recommended {
                spans.push(Span::styled(format!(" {RECOMMENDED}"), Style::new().fg(Color::Green)));
            }
            if !q.multi && !typed && answer == Some(label) {
                spans.push(Span::styled(" ✔", Style::new().fg(Color::Green)));
            }
            let description = q.descriptions.get(i).map(|d| clean(d)).unwrap_or_default();
            let description = description.lines().map(str::trim).filter(|d| !d.is_empty()).collect::<Vec<_>>().join(" ");
            let mut under = Vec::new();
            if !description.is_empty() {
                if Line::from(spans.clone()).width() + 2 + Span::raw(description.as_str()).width() <= width {
                    spans.extend([Span::raw("  "), Span::styled(description, muted)]);
                } else {
                    let most = if self.task.is_some() { usize::MAX } else { 3 };
                    under = wrap_line(Line::from(Span::styled(description, muted)), width.saturating_sub(5)).into_iter().take(most).collect();
                }
            }
            for l in wrap_line(Line::from(spans), width) {
                lines.push(if cur { highlight(l, width) } else { l });
                rows.push(i);
            }
            for l in under {
                let mut spans = vec![Span::raw("     ")];
                spans.extend(l.spans);
                lines.push(Line::from(spans));
                rows.push(i);
            }
        }
        let i = q.options.len();
        let cur = at == i;
        let last = if q.multi {
            let label = if self.req.questions.len() > 1 { "Next →" } else { "Submit" };
            let style = if self.answered(self.step) { if cur { accent.bold() } else { Style::new().bold() } } else { muted };
            Line::from(vec![marker(cur), Span::styled(label, style)])
        } else {
            let mut spans = vec![marker(cur), Span::styled(format!("{}. ", i + 1), if cur { accent } else { muted })];
            match (&self.typing, answer) {
                (Some(text), _) => {
                    spans.push(Span::raw(tail(text, width.saturating_sub(8))));
                    spans.push(Span::styled("▏", accent));
                }
                (None, Some(text)) if typed => spans.extend([Span::raw(clean(text)), Span::styled(" ✔", Style::new().fg(Color::Green))]),
                _ => spans.push(Span::styled("Type something.", if cur { accent.bold() } else { muted })),
            }
            Line::from(spans)
        };
        for l in wrap_line(last, width) {
            lines.push(if cur { highlight(l, width) } else { l });
            rows.push(i);
        }
        (lines, rows)
    }

    /// Every question with its answer on one line, for the review step of the docked box.
    fn docked_review(&self, width: usize) -> Vec<Line<'static>> {
        let muted = Style::new().fg(Color::DarkGray);
        let mut lines = Vec::new();
        for q in &self.req.questions {
            let header = clean(&q.header).replace('\n', " ");
            let name = if header.trim().is_empty() { clean(&q.question).replace('\n', " ") } else { header };
            let mut spans = vec![Span::styled("● ", Style::new().fg(Color::Cyan)), Span::styled(format!("{name}  "), muted)];
            match self.chosen.get(&q.question) {
                Some(a) if self.typed.contains(&q.question) => spans.extend([Span::styled(format!("→ {}", clean(a)), Style::new().fg(Color::Green)), Span::styled(" (typed)", muted)]),
                Some(a) => spans.push(Span::styled(format!("→ {}", clean(a)), Style::new().fg(Color::Green))),
                None => spans.push(Span::styled("→ not answered yet", Style::new().fg(Color::Yellow))),
            }
            lines.extend(wrap_line(Line::from(spans), width).into_iter().take(2));
        }
        lines.push(if !self.can_allow {
            Line::from(Span::styled("Answer at the terminal.", muted))
        } else if self.all_answered() {
            Line::from(vec![Span::raw("Ready to send? "), Span::styled("enter", Style::new().fg(Color::Cyan).bold()), Span::raw(" sends the answers.")])
        } else {
            Line::from(Span::styled("Answer every question before sending: enter goes to the first one left.", Style::new().fg(Color::Yellow)))
        });
        lines
    }

    /// One chip per question, marked when answered, then the review step.
    fn tabs(&self) -> Line<'static> {
        let muted = Style::new().fg(Color::DarkGray);
        let chip = |text: String, current: bool, done: bool| {
            let style = if current {
                Style::new().fg(Color::Black).bg(Color::Cyan).bold()
            } else if done {
                Style::new().fg(Color::Green)
            } else {
                Style::new()
            };
            Span::styled(format!(" {} {text} ", if done { "✔" } else { "□" }), style)
        };
        let mut spans = vec![Span::styled("← ", muted)];
        for (i, q) in self.req.questions.iter().enumerate() {
            let header = clean(&q.header).replace('\n', " ");
            let label = if header.trim().is_empty() { format!("Question {}", i + 1) } else { header };
            spans.extend([chip(label, i == self.step, self.answered(i)), Span::raw(" ")]);
        }
        spans.extend([chip("Submit".into(), self.reviewing(), self.all_answered()), Span::styled(" →", muted)]);
        Line::from(spans)
    }

    /// The options of `q`, each with its description, then the last row; and for each line, the
    /// row it belongs to.
    fn list_lines(&self, q: &Question, width: usize) -> (Vec<Line<'static>>, Vec<usize>) {
        let muted = Style::new().fg(Color::DarkGray);
        let accent = Style::new().fg(Color::Cyan);
        let at = self.cursor[self.step];
        let answer = self.chosen.get(&q.question);
        let typed = self.typed.contains(&q.question);
        let (mut lines, mut rows) = (Vec::new(), Vec::new());
        let pointer = |cur: bool| Span::styled(if cur { "❯ " } else { "  " }, accent);
        for (i, label) in q.options.iter().enumerate() {
            let cur = at == i;
            let mut spans = vec![pointer(cur), Span::styled(format!("{}. ", i + 1), if cur { accent } else { muted })];
            if q.multi {
                let mark = if self.marked[self.step][i] { "[✔] " } else { "[ ] " };
                spans.push(Span::styled(mark, if self.marked[self.step][i] { Style::new().fg(Color::Green) } else { muted }));
            }
            let (base, recommended) = mark_recommended(&clean(label).replace('\n', " "));
            spans.push(Span::styled(base, if cur { accent.bold() } else { Style::new() }));
            if recommended {
                spans.push(Span::styled(format!(" {RECOMMENDED}"), Style::new().fg(Color::Green)));
            }
            if !q.multi && !typed && answer == Some(label) {
                spans.push(Span::styled(" ✔", Style::new().fg(Color::Green)));
            }
            for l in wrap_line(Line::from(spans), width) {
                lines.push(l);
                rows.push(i);
            }
            let description = q.descriptions.get(i).map(|d| clean(d)).unwrap_or_default();
            for d in description.lines().filter(|d| !d.trim().is_empty()) {
                for l in wrap_line(Line::from(Span::styled(d.to_string(), muted)), width.saturating_sub(5)) {
                    let mut spans = vec![Span::raw("     ")];
                    spans.extend(l.spans);
                    lines.push(Line::from(spans));
                    rows.push(i);
                }
            }
        }
        let i = q.options.len();
        let cur = at == i;
        let last = if q.multi {
            let label = if self.req.questions.len() > 1 { "Next →" } else { "Submit" };
            let style = if self.answered(self.step) { if cur { accent.bold() } else { Style::new().bold() } } else { muted };
            Line::from(vec![pointer(cur), Span::styled(label, style)])
        } else {
            let mut spans = vec![pointer(cur), Span::styled(format!("{}. ", i + 1), if cur { accent } else { muted })];
            match (&self.typing, answer) {
                (Some(text), _) => {
                    spans.push(Span::raw(tail(text, width.saturating_sub(8))));
                    spans.push(Span::styled("▏", accent));
                }
                (None, Some(text)) if typed => spans.extend([Span::raw(clean(text)), Span::styled(" ✔", Style::new().fg(Color::Green))]),
                _ => spans.push(Span::styled("Type something.", if cur { accent.bold() } else { muted })),
            }
            Line::from(spans)
        };
        for l in wrap_line(last, width) {
            lines.push(l);
            rows.push(i);
        }
        (lines, rows)
    }

    /// The options, scrolled so the highlighted one is in view.
    fn draw_list(&self, f: &mut Frame, area: Rect, q: &Question) {
        let (lines, rows) = self.list_lines(q, area.width as usize);
        let at = self.cursor[self.step];
        let end = rows.iter().rposition(|r| *r == at).map_or(0, |e| e + 1);
        let skip = end.saturating_sub(area.height as usize);
        let total = lines.len();
        f.render_widget(Paragraph::new(lines.into_iter().skip(skip).collect::<Vec<_>>()), area);
        crate::ui::scrollbar_beside(f, area, total, skip, area.height.into());
    }

    /// Every question with its answer, before the answers are sent.
    fn review_lines(&self) -> Vec<Line<'static>> {
        let muted = Style::new().fg(Color::DarkGray);
        let mut lines = vec![Line::from("Review your answers".bold()), Line::from("")];
        for q in &self.req.questions {
            lines.push(Line::from(vec![Span::styled("● ", Style::new().fg(Color::Cyan)), Span::raw(clean(&q.question).replace('\n', " "))]));
            let answer = match self.chosen.get(&q.question) {
                Some(a) if self.typed.contains(&q.question) => vec![Span::styled(format!("  → {}", clean(a)), Style::new().fg(Color::Green)), Span::styled(" (typed)", muted)],
                Some(a) => vec![Span::styled(format!("  → {}", clean(a)), Style::new().fg(Color::Green))],
                None => vec![Span::styled("  → not answered yet", Style::new().fg(Color::Yellow))],
            };
            lines.push(Line::from(answer));
        }
        lines.push(Line::from(""));
        lines.push(if !self.can_allow {
            Line::from(Span::styled("Answer at the terminal.", muted))
        } else if self.all_answered() {
            Line::from(vec![Span::raw("Ready to send? "), Span::styled("enter", Style::new().fg(Color::Cyan).bold()), Span::raw(" sends the answers.")])
        } else {
            Line::from(Span::styled("Answer every question before sending: enter goes to the first one left.", Style::new().fg(Color::Yellow)))
        });
        lines
    }
}

/// The highlighted option's preview in a box, line for line, as the session's terminal shows it.
fn draw_preview(f: &mut Frame, area: Rect, q: &Question, at: usize) {
    let muted = Style::new().fg(Color::DarkGray);
    // As tall as the longest preview, so the box keeps its size while the cursor moves.
    let tallest = q.previews.iter().map(|p| p.lines().count()).max().unwrap_or(0).max(1);
    let [area, _] = Layout::vertical([Constraint::Max(tallest as u16 + 2), Constraint::Fill(1)]).areas(area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(muted)
        .title(Line::from(" Preview ").fg(Color::DarkGray))
        .padding(ratatui::widgets::Padding::horizontal(1));
    let room = block.inner(area).height as usize;
    let text = q.previews.get(at).map(|p| clean(p)).filter(|p| !p.trim().is_empty());
    let lines: Vec<Line> = match text {
        Some(text) => {
            let all: Vec<String> = text.lines().map(|l| l.replace('\t', "    ")).collect();
            let more = all.len().saturating_sub(room);
            let shown = if more > 0 { room.saturating_sub(1) } else { all.len() };
            let mut lines: Vec<Line> = all.into_iter().take(shown).map(Line::from).collect();
            if more > 0 {
                lines.push(Line::from(Span::styled(format!("… {} more lines", more + 1), muted)));
            }
            lines
        }
        None => vec![Line::from(Span::styled("No preview for this option.", muted))],
    };
    f.render_widget(Paragraph::new(lines).block(block), area);
}

/// The end of `text` in at most `room` characters, with "…" in front when cut.
fn tail(text: &str, room: usize) -> String {
    let n = text.chars().count();
    if n > room { format!("…{}", text.chars().skip(n + 1 - room.max(1)).collect::<String>()) } else { text.to_string() }
}

/// `line` with the highlight behind it, out to `width` columns.
fn highlight(line: Line<'static>, width: usize) -> Line<'static> {
    let bg = Style::new().bg(HIGHLIGHT);
    let used = line.width();
    let mut spans: Vec<Span<'static>> = line.spans.into_iter().map(|s| Span::styled(s.content, s.style.patch(bg))).collect();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), bg));
    }
    Line::from(spans)
}

/// The typed text on one line, with its end in view, so long text doesn't push the rest of the box
/// out of sight.
fn input_line(label: &'static str, text: &str, width: u16) -> Line<'static> {
    let room = (width as usize).saturating_sub(label.len() + 4);
    Line::from(vec![Span::styled(label, Style::new().fg(Color::Cyan).bold()), Span::raw(tail(text, room)), Span::styled("▏", Style::new().fg(Color::Cyan))])
}

/// A choice of a plan prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanPick {
    Approve,
    ApproveEdits,
    Note,
    KeepPlanning,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(questions: Vec<Question>, rule: Option<&str>) -> Request {
        Request {
            session: "s1".into(),
            project: "marsad".into(),
            tool: "Bash".into(),
            summary: "`mkdir out`".into(),
            detail: "mkdir out".into(),
            questions,
            rule: rule.map(String::from),
            opened: 0.0,
            until: 120.0,
        }
    }

    fn q(text: &str, options: &[&str], multi: bool) -> Question {
        Question { question: text.into(), options: options.iter().map(|o| o.to_string()).collect(), multi, ..Question::default() }
    }

    fn open(questions: Vec<Question>) -> AnswerView {
        AnswerView::open("s1", "app".into(), req(questions, None), 1, true)
    }

    fn press(v: &mut AnswerView, keys: &[KeyCode]) {
        for k in keys {
            assert_eq!(v.on_key(*k), Key::Stay, "{k:?}");
        }
    }

    fn choice(pairs: &[(&str, &str)]) -> Answer {
        Answer::Choose { answers: pairs.iter().map(|(q, a)| (q.to_string(), a.to_string())).collect(), typed: BTreeSet::new() }
    }

    #[test]
    fn a_permission_prompt_is_allowed_denied_or_left_to_the_terminal() {
        let mut v = AnswerView::open("s1", "app".into(), req(vec![], None), 1, true);
        assert_eq!(v.on_key(KeyCode::Char('A')), Key::Stay, "no rule was offered");
        assert_eq!(v.on_key(KeyCode::Char('y')), Key::Send(Answer::Allow));
        assert_eq!(v.on_key(KeyCode::Char('n')), Key::Send(Answer::Deny));
        assert_eq!(v.on_key(KeyCode::Esc), Key::Close);
        let mut v = AnswerView::open("s1", "app".into(), req(vec![], Some("Bash(mkdir:*)")), 1, true);
        assert_eq!(v.on_key(KeyCode::Char('A')), Key::Send(Answer::AlwaysAllow));
        assert!(v.keys().iter().any(|(k, _)| *k == "A"));
    }

    #[test]
    fn questions_are_answered_one_after_another_then_reviewed() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false), q("Extras?", &["Nuts", "Honey", "Milk"], true)]);
        assert_eq!(v.on_key(KeyCode::Char('y')), Key::Stay);
        assert_eq!(v.on_key(KeyCode::Char('3')), Key::Stay, "no third option");
        assert_eq!(v.on_key(KeyCode::Char('2')), Key::Stay, "on to the next question");
        assert_eq!(v.step, 1);
        // numbers mark on a multi-select question; marking twice unmarks
        press(&mut v, &[KeyCode::Char('1'), KeyCode::Char('3'), KeyCode::Char('2'), KeyCode::Char('2')]);
        assert_eq!(v.chosen["Extras?"], "Nuts, Milk");
        press(&mut v, &[KeyCode::Down, KeyCode::Down, KeyCode::Down]);
        assert_eq!(v.keys()[1], ("enter", "next".to_string()), "the last row moves on");
        press(&mut v, &[KeyCode::Enter]);
        assert!(v.reviewing(), "the review step lists the answers before they go");
        assert!(v.keys().iter().any(|(k, l)| *k == "enter" && l == "send the answers"));
        let Key::Send(sent) = v.on_key(KeyCode::Enter) else { panic!("enter on the review sends") };
        assert_eq!(sent, choice(&[("Fruit?", "Pear"), ("Extras?", "Nuts, Milk")]));
        assert!(crate::answer::check(&v.req, &sent).is_ok());
    }

    #[test]
    fn arrows_move_the_cursor_and_enter_chooses_the_highlighted_option() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear", "Plum"], false)]);
        press(&mut v, &[KeyCode::Up, KeyCode::Down, KeyCode::Char('j'), KeyCode::Char('k'), KeyCode::Down]);
        assert_eq!(v.cursor[0], 2);
        press(&mut v, &[KeyCode::Down, KeyCode::Down, KeyCode::Down]);
        assert_eq!(v.cursor[0], 3, "the cursor stops at \"Type something\"");
        press(&mut v, &[KeyCode::Up, KeyCode::Up]);
        assert_eq!(v.on_key(KeyCode::Enter), Key::Send(choice(&[("Fruit?", "Pear")])), "a single question sends at once");
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear", "Plum"], false)]);
        v.on_key(KeyCode::Down);
        assert_eq!(v.on_key(KeyCode::Char('3')), Key::Send(choice(&[("Fruit?", "Plum")])), "a number chooses whatever is highlighted");
    }

    #[test]
    fn a_multi_select_question_toggles_with_enter_and_space_and_submits_from_its_last_row() {
        let mut v = open(vec![q("Extras?", &["Nuts", "Honey", "Milk"], true)]);
        press(&mut v, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Enter, KeyCode::Char(' ')]);
        assert_eq!(v.chosen["Extras?"], "Nuts", "enter marked Honey, space unmarked it");
        press(&mut v, &[KeyCode::Down, KeyCode::Char('e')]);
        assert!(!v.typing(), "a multi-select question takes no typed answer");
        press(&mut v, &[KeyCode::Down, KeyCode::Char(' ')]);
        assert_eq!(v.keys()[1], ("enter", "send the marked".to_string()));
        assert_eq!(v.on_key(KeyCode::Enter), Key::Send(choice(&[("Extras?", "Nuts")])));
        let mut v = open(vec![q("Extras?", &["Nuts", "Honey"], true)]);
        press(&mut v, &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
        assert!(!v.answered(0), "nothing marked, so nothing is sent");
    }

    #[test]
    fn tabs_move_between_questions_and_the_review_sends_only_when_all_are_answered() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false), q("Size?", &["Small", "Big"], false)]);
        press(&mut v, &[KeyCode::Left, KeyCode::Right, KeyCode::Tab, KeyCode::Right]);
        assert!(v.reviewing(), "the review is the last tab");
        assert_eq!(v.keys()[0], ("enter", "answer the rest".to_string()));
        press(&mut v, &[KeyCode::Enter]);
        assert_eq!(v.step, 0, "enter goes to the first question left");
        press(&mut v, &[KeyCode::Char('1'), KeyCode::BackTab, KeyCode::Down, KeyCode::Enter]);
        assert_eq!((v.step, v.chosen["Fruit?"].as_str()), (1, "Pear"), "a changed answer replaces the old one");
        press(&mut v, &[KeyCode::Char('2')]);
        assert!(v.reviewing());
        assert_eq!(v.on_key(KeyCode::Enter), Key::Send(choice(&[("Fruit?", "Pear"), ("Size?", "Big")])));
    }

    fn type_text(v: &mut AnswerView, text: &str) {
        for c in text.chars() {
            assert_eq!(v.on_key(KeyCode::Char(c)), Key::Stay);
        }
    }

    #[test]
    fn e_types_an_answer_in_the_user_s_own_words() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false), q("Extras?", &["Nuts", "Honey"], true)]);
        assert!(v.keys().iter().any(|(k, _)| *k == "e"));
        assert!(!v.typing());
        v.on_key(KeyCode::Char('e'));
        assert!(v.typing(), "the input line takes letters, so `?` is text");
        assert_eq!(v.keys()[0].0, "enter");
        // digits, y, n, e, j, k and ? are text while the input line is open
        type_text(&mut v, "Mango? 2 ynejk");
        v.on_key(KeyCode::Backspace);
        assert_eq!(v.on_key(KeyCode::Enter), Key::Stay, "on to the next question");
        assert!(!v.keys().iter().any(|(k, _)| *k == "e"), "a multi-select question has no typed answer");
        assert_eq!(v.on_key(KeyCode::Char('e')), Key::Stay);
        v.on_key(KeyCode::Char('2'));
        press(&mut v, &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
        let Key::Send(sent) = v.on_key(KeyCode::Enter) else { panic!("the review sends") };
        let Answer::Choose { answers, typed } = &sent else { panic!("a choice") };
        assert_eq!((answers["Fruit?"].as_str(), answers["Extras?"].as_str()), ("Mango? 2 ynej", "Honey"));
        assert_eq!(*typed, BTreeSet::from(["Fruit?".to_string()]));
        assert!(crate::answer::check(&v.req, &sent).is_ok());
    }

    #[test]
    fn the_type_something_row_opens_the_input_line_and_keeps_what_was_typed() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false), q("Size?", &["Small", "Big"], false)]);
        press(&mut v, &[KeyCode::Down, KeyCode::Down]);
        assert_eq!(v.keys()[1], ("enter", "type an answer".to_string()));
        press(&mut v, &[KeyCode::Enter]);
        assert!(v.typing());
        type_text(&mut v, "Kiwi");
        press(&mut v, &[KeyCode::Enter, KeyCode::Left, KeyCode::Enter]);
        assert_eq!(v.typing.as_deref(), Some("Kiwi"), "the typed answer comes back for editing");
        press(&mut v, &[KeyCode::Esc, KeyCode::Char('1')]);
        assert!(v.typed.is_empty(), "choosing an option replaces the typed answer");
        press(&mut v, &[KeyCode::Char('1')]);
        assert_eq!(v.on_key(KeyCode::Enter), Key::Send(choice(&[("Fruit?", "Apple"), ("Size?", "Small")])));
    }

    #[test]
    fn typing_an_option_s_label_chooses_that_option() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false)]);
        v.on_key(KeyCode::Char('e'));
        type_text(&mut v, " pear ");
        let Key::Send(Answer::Choose { answers, typed }) = v.on_key(KeyCode::Enter) else { panic!("sends") };
        assert_eq!((answers["Fruit?"].as_str(), typed.len()), ("Pear", 0));
    }

    #[test]
    fn esc_leaves_the_input_line_and_empty_text_is_not_sent() {
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false)]);
        v.on_key(KeyCode::Char('e'));
        assert_eq!(v.on_key(KeyCode::Enter), Key::Stay, "nothing typed");
        type_text(&mut v, "   ");
        assert_eq!(v.on_key(KeyCode::Enter), Key::Stay, "only spaces");
        assert_eq!(v.on_key(KeyCode::Esc), Key::Stay, "back to the options, the box stays");
        assert_eq!(v.on_key(KeyCode::Char('1')), Key::Send(choice(&[("Fruit?", "Apple")])));
        assert_eq!(open(vec![q("Fruit?", &["Apple"], false)]).on_key(KeyCode::Esc), Key::Close, "esc leaves the prompt to the terminal");
        let mut long = open(vec![q("Fruit?", &["Apple", "Pear"], false)]);
        long.on_key(KeyCode::Char('e'));
        type_text(&mut long, &"a".repeat(MAX_TYPED + 5));
        let Key::Send(Answer::Choose { answers, .. }) = long.on_key(KeyCode::Enter) else { panic!("sends") };
        assert_eq!(answers["Fruit?"].chars().count(), MAX_TYPED, "the input stops at the limit");
    }

    #[test]
    fn the_window_shows_headers_descriptions_and_the_highlighted_preview() {
        let mut fruit = q("Which fruit?", &["Apple", "Pear"], false);
        fruit.header = "Fruit".into();
        fruit.descriptions = vec!["Crisp and sweet".into(), "Soft".into()];
        fruit.previews = vec!["fn apple() {}".into(), String::new()];
        let mut v = open(vec![fruit, q("Size?", &["Small", "Big"], false)]);
        let screen = |v: &AnswerView, w: u16, h: u16| {
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            t.draw(|f| v.draw(f, f.area(), 0.0)).unwrap();
            t.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
        };
        for (w, h) in [(182, 37), (110, 33)] {
            let s = screen(&v, w, h);
            for part in ["Which fruit?", "Fruit", "Question 2", "Submit", "Crisp and sweet", "Type something.", "fn apple() {}", "first answer wins"] {
                assert!(s.contains(part), "{part} at {w}x{h}");
            }
        }
        v.on_key(KeyCode::Down);
        assert!(screen(&v, 182, 37).contains("No preview for this option."));
        press(&mut v, &[KeyCode::Enter, KeyCode::Char('2')]);
        let s = screen(&v, 110, 33);
        assert!(s.contains("Review your answers") && s.contains("→ Pear") && s.contains("→ Big"));
    }

    fn plan_req() -> Request {
        Request { tool: "ExitPlanMode".into(), summary: "plan plan-hello.md: Add hello.txt".into(), detail: "# Add hello.txt\n1. Create it.\n2. Read it back.".into(), ..req(vec![], None) }
    }

    #[test]
    fn a_plan_is_approved_two_ways_or_sent_back() {
        let mut v = AnswerView::open("s1", "app".into(), plan_req(), 1, true);
        let keys: Vec<&str> = v.keys().iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, ["1-4", "q/esc"]);
        assert_eq!(v.on_key(KeyCode::Char('1')), Key::Send(Answer::ApprovePlan { accept_edits: false }));
        assert_eq!(v.on_key(KeyCode::Char('2')), Key::Send(Answer::ApprovePlan { accept_edits: true }));
        assert_eq!(v.on_key(KeyCode::Char('4')), Key::Send(Answer::Deny));
        assert_eq!(v.on_key(KeyCode::Char('5')), Key::Stay, "there is no fifth choice");
        assert_eq!(v.on_key(KeyCode::Char('A')), Key::Stay, "the old letter does nothing");
        assert_eq!(v.on_key(KeyCode::Char('y')), Key::Send(Answer::ApprovePlan { accept_edits: false }), "y stays as yes");
        assert_eq!(v.on_key(KeyCode::Char('n')), Key::Send(Answer::Deny), "n stays as no");
        for a in [Answer::ApprovePlan { accept_edits: false }, Answer::ApprovePlan { accept_edits: true }, Answer::Deny] {
            assert!(crate::answer::check(&v.req, &a).is_ok());
        }
    }

    #[test]
    fn choice_3_sends_a_note_that_keeps_claude_planning() {
        let mut v = AnswerView::open("s1", "app".into(), plan_req(), 1, true);
        v.on_key(KeyCode::Char('3'));
        assert_eq!(v.keys()[0], ("enter", "send the note and keep planning".to_string()));
        assert_eq!(v.on_key(KeyCode::Enter), Key::Stay, "an empty note is not sent");
        // y, A and n are text while the note is open
        type_text(&mut v, "Add a test step, yAn ");
        let Key::Send(sent) = v.on_key(KeyCode::Enter) else { panic!("sends the note") };
        assert_eq!(sent, Answer::KeepPlanning { text: "Add a test step, yAn".into() });
        assert!(crate::answer::check(&v.req, &sent).is_ok());
        let mut v = AnswerView::open("s1", "app".into(), plan_req(), 1, true);
        v.on_key(KeyCode::Char('3'));
        assert_eq!(v.on_key(KeyCode::Esc), Key::Stay, "esc leaves the note, not the box");
        assert_eq!(v.on_key(KeyCode::Char('n')), Key::Send(Answer::Deny));
    }

    #[test]
    fn without_a_presence_check_a_plan_can_only_be_sent_back() {
        let mut v = AnswerView::open("s1", "app".into(), plan_req(), 1, false);
        for k in ['y', 'A', 'e', '2', '3'] {
            assert_eq!(v.on_key(KeyCode::Char(k)), Key::Stay, "{k}");
        }
        let keys: Vec<&str> = v.keys().iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, ["1", "q/esc"]);
        assert_eq!(v.on_key(KeyCode::Char('1')), Key::Send(Answer::Deny), "the only choice is to keep planning");
    }

    #[test]
    fn without_a_presence_check_only_deny_is_offered() {
        let mut v = AnswerView::open("s1", "app".into(), req(vec![], Some("Bash(mkdir:*)")), 1, false);
        assert_eq!(v.on_key(KeyCode::Char('y')), Key::Stay);
        assert_eq!(v.on_key(KeyCode::Char('A')), Key::Stay);
        assert_eq!(v.on_key(KeyCode::Char('n')), Key::Send(Answer::Deny));
        assert!(!v.keys().iter().any(|(k, _)| *k == "y"));
        // A question can be read, every tab and preview of it, but not answered.
        let mut v = AnswerView::open("s1", "app".into(), req(vec![q("Fruit?", &["Apple", "Pear"], false), q("Extras?", &["Nuts"], true)], None), 1, false);
        for k in [KeyCode::Char('1'), KeyCode::Char('e'), KeyCode::Enter, KeyCode::Down, KeyCode::Enter, KeyCode::Right, KeyCode::Char(' '), KeyCode::Right, KeyCode::Enter] {
            assert_eq!(v.on_key(k), Key::Stay, "{k:?}");
        }
        assert!(v.reviewing() && v.chosen.is_empty() && !v.typing());
        assert_eq!(v.keys(), vec![("←", "back to the questions".to_string()), ("q/esc", "answer in the terminal".to_string())]);
        v.on_key(KeyCode::Left);
        assert_eq!(v.keys(), vec![("↑↓", "move".to_string()), ("←→", "questions".to_string()), ("q/esc", "answer in the terminal".to_string())]);
        assert_eq!(v.on_key(KeyCode::Esc), Key::Close);
    }

    #[test]
    fn each_window_shows_its_keys_on_its_bottom_border_down_to_the_narrow_size() {
        let draw_rows = |v: &AnswerView, w: u16, h: u16| {
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            t.draw(|f| v.draw(f, f.area(), 0.0)).unwrap();
            let b = t.backend().buffer().clone();
            (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>()
        };
        let border = |rows: &[String], needle: &str| rows.iter().any(|r| r.contains('╰') && r.contains(needle));
        for (w, h) in [(182, 37), (110, 33)] {
            let prompt = AnswerView::open("s1", "app".into(), req(vec![], Some("Bash(mkdir:*)")), 1, true);
            let rows = draw_rows(&prompt, w, h);
            assert!(border(&rows, "y allow") && border(&rows, "A always allow") && border(&rows, "q/esc answer in the terminal"), "{w}x{h}\n{}", rows.join("\n"));
            let questions = open(vec![q("Which fruit?", &["Apple", "Pear"], false), q("Size?", &["Small", "Big"], false)]);
            let rows = draw_rows(&questions, w, h);
            assert!(border(&rows, "↑↓ move") && border(&rows, "q/esc answer in the terminal"), "{w}x{h}\n{}", rows.join("\n"));
        }
    }

    fn docked_rows(v: &AnswerView, w: u16, h: u16) -> Vec<String> {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        t.draw(|f| v.draw_docked(f, f.area(), 0.0)).unwrap();
        let b = t.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect::<String>()).collect()
    }

    fn fruit_view() -> AnswerView {
        let mut fruit = q("Which fruit?", &["Apple (Recommended)", "Pear", "Plum"], false);
        fruit.header = "Fruit".into();
        fruit.descriptions = vec!["Crisp and sweet".into(), "Soft, and it takes a long time to ripen on the shelf so plan ahead".into(), String::new()];
        let mut size = q("Size?", &["Small", "Big"], false);
        size.header = "Size".into();
        AnswerView::open("s1", "fix login".into(), req(vec![fruit, size], None), 1, true)
    }

    #[test]
    fn mark_recommended_splits_the_ending_off_a_label() {
        assert_eq!(mark_recommended("Apple (Recommended)"), ("Apple".to_string(), true));
        assert_eq!(mark_recommended("Apple (recommended)  "), ("Apple".to_string(), true));
        assert_eq!(mark_recommended("Apple"), ("Apple".to_string(), false));
        assert_eq!(mark_recommended("(Recommended)"), ("(Recommended)".to_string(), false), "a label of only the mark stays");
        assert_eq!(mark_recommended("Café (Recommended) now"), ("Café (Recommended) now".to_string(), false), "only an ending counts");
        assert_eq!(mark_recommended("ééé"), ("ééé".to_string(), false));
    }

    #[test]
    fn the_docked_box_numbers_the_options_marks_the_highlight_and_shows_the_tabs() {
        let mut v = fruit_view();
        for (w, h) in [(140, 12), (90, 10)] {
            let rows = docked_rows(&v, w, h);
            let all = rows.join("\n");
            for part in ["fix login asks · 1 of 2", "Fruit", "Size", "Submit", "Which fruit?", "› 1. Apple (Recommended)", "2. Pear", "3. Plum", "4. Type something.", "Crisp and sweet"] {
                assert!(all.contains(part), "{part} at {w}x{h}\n{all}");
            }
            let tabs = rows.iter().position(|r| r.contains("Fruit") && r.contains("Size")).expect("one tab line");
            let question = rows.iter().position(|r| r.contains("Which fruit?")).unwrap();
            assert!(tabs < question, "the tabs come first");
            assert!(rows.iter().filter(|r| r.contains('›')).count() == 1, "one highlighted row at {w}x{h}");
        }
        // Wide: a description sits beside its option; the long one wraps under its option.
        let wide = docked_rows(&v, 140, 12);
        assert!(wide.iter().any(|r| r.contains("1. Apple (Recommended)  Crisp and sweet")));
        assert!(wide.iter().any(|r| r.contains("2. Pear  Soft, and it takes a long time to ripen on the shelf so plan ahead")));
        let narrow = docked_rows(&v, 60, 12);
        let pear = narrow.iter().position(|r| r.contains("2. Pear")).unwrap();
        assert!(!narrow[pear].contains("Soft") && narrow[pear + 1].contains("Soft"), "{}", narrow.join("\n"));
        v.on_key(KeyCode::Down);
        let rows = docked_rows(&v, 140, 12);
        assert!(rows.iter().any(|r| r.contains("› 2. Pear")) && !rows.iter().any(|r| r.contains("› 1.")));
        // The recommended mark is green and the rest of the label is not.
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 12)).unwrap();
        t.draw(|f| v.draw_docked(f, f.area(), 0.0)).unwrap();
        let b = t.backend().buffer().clone();
        let y = wide.iter().position(|r| r.contains("1. Apple")).unwrap() as u16;
        let x = wide[y as usize].find("(Recommended)").map(|byte| wide[y as usize][..byte].chars().count()).unwrap() as u16;
        assert_eq!(b[(x, y)].fg, Color::Green);
        assert_ne!(b[(x - 3, y)].fg, Color::Green);
    }

    #[test]
    fn the_docked_box_follows_a_question_to_the_review_and_shows_typed_text() {
        let mut v = fruit_view();
        press(&mut v, &[KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
        type_text(&mut v, "Kiwi");
        let all = docked_rows(&v, 140, 12).join("\n");
        assert!(all.contains("› 4. Kiwi▏"), "{all}");
        press(&mut v, &[KeyCode::Enter, KeyCode::Char('2')]);
        let all = docked_rows(&v, 90, 10).join("\n");
        assert!(v.reviewing() && all.contains("fix login asks · review"), "{all}");
        assert!(all.contains("Fruit  → Kiwi (typed)") && all.contains("Size  → Big") && all.contains("enter sends the answers"), "{all}");
    }

    #[test]
    fn a_multi_select_question_docks_with_its_marks_and_a_next_row() {
        let mut v = open(vec![q("Extras?", &["Nuts", "Honey"], true)]);
        v.on_key(KeyCode::Char('2'));
        let all = docked_rows(&v, 90, 10).join("\n");
        for part in ["Choose any that apply.", "1. [ ] Nuts", "2. [✔] Honey", "Submit"] {
            assert!(all.contains(part), "{part}\n{all}");
        }
    }

    #[test]
    fn a_long_list_scrolls_to_keep_the_highlighted_option_in_view() {
        let options: Vec<String> = (1..=9).map(|i| format!("Option {i}")).collect();
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        let mut v = open(vec![q("Which?", &options, false)]);
        for _ in 0..9 {
            v.on_key(KeyCode::Down);
        }
        let all = docked_rows(&v, 90, 8).join("\n");
        assert!(all.contains("› 10. Type something.") && !all.contains("1. Option 1"), "{all}");
    }

    #[test]
    fn the_docked_box_shows_a_preview_only_when_there_is_room() {
        let mut fruit = q("Which fruit?", &["Apple", "Pear"], false);
        fruit.previews = vec!["fn apple() {}".into(), String::new()];
        let v = open(vec![fruit]);
        let tight = v.docked_height(90, 8);
        assert_eq!(tight, 6, "the question, three rows and the borders; no preview when max leaves no room");
        let roomy = v.docked_height(90, 30);
        assert_eq!(roomy, 9, "the preview's line and its borders come on top");
        assert!(!docked_rows(&v, 90, tight).join("\n").contains("fn apple"));
        let all = docked_rows(&v, 90, roomy).join("\n");
        assert!(all.contains("Preview") && all.contains("fn apple() {}"), "{all}");
    }

    #[test]
    fn the_docked_height_is_at_least_five_and_at_most_the_max() {
        let v = open(vec![q("Fruit?", &["Apple"], false)]);
        assert_eq!(v.docked_height(100, 30), 5, "question, option, type row, borders");
        assert_eq!(v.docked_height(100, 5), 5);
        assert_eq!(v.docked_height(100, 3), 3, "the max wins");
        let prompt = AnswerView::open("s1", "app".into(), req(vec![], None), 1, true);
        assert_eq!(prompt.docked_height(100, 30), 5);
        let mut big = req(vec![], None);
        big.detail = (0..40).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let big = AnswerView::open("s1", "app".into(), big, 1, true);
        assert_eq!(big.docked_height(100, 40), 1 + DETAIL_LINES as u16 + 2 + 2, "head, capped detail, two rows, borders");
        assert_eq!(big.docked_height(100, 9), 9);
    }

    #[test]
    fn a_permission_prompt_docks_with_numbered_choices_and_cuts_the_command_to_the_room() {
        let mut r = req(vec![], Some("Bash(cargo test:*)"));
        r.summary = "`cargo test --all`".into();
        r.detail = "cargo test --all\n--  -- --nocapture\nsecond line".into();
        let v = AnswerView::open("s1", "fix login".into(), r, 1, true);
        for (w, h) in [(140, 12), (90, 10)] {
            let all = docked_rows(&v, w, h).join("\n");
            for part in ["fix login asks to use Bash", "Bash: cargo test --all", "1. Allow", "2. Always allow  Bash(cargo test:*)", "3. Deny"] {
                assert!(all.contains(part), "{part} at {w}x{h}\n{all}");
            }
            assert!(all.contains("second line"), "the command shows when there is room");
        }
        let all = docked_rows(&v, 90, 7).join("\n");
        assert!(all.contains("… 3 more lines") && all.contains("3. Deny"), "the choices keep their rows, the command gives way\n{all}");
        // A command that the summary repeats in full is not shown twice.
        let plain = AnswerView::open("s1", "app".into(), req(vec![], None), 1, true);
        let all = docked_rows(&plain, 90, 8).join("\n");
        assert_eq!(all.matches("mkdir out").count(), 1, "{all}");
        assert!(all.contains("1. Allow") && all.contains("2. Deny") && !all.contains("Always"), "{all}");
    }

    #[test]
    fn a_plan_docks_with_its_keys_and_without_a_presence_check_only_deny_is_listed() {
        let v = AnswerView::open("s1", "app".into(), plan_req(), 1, true);
        let all = docked_rows(&v, 100, 12).join("\n");
        for part in ["app asks to approve a plan", "Approve the plan plan-hello.md", "Create it.", "1. Approve, ask before each edit", "2. Approve, accept edits", "3. Keep planning with a note", "4. Keep planning"] {
            assert!(all.contains(part), "{part}\n{all}");
        }
        let v = AnswerView::open("s1", "app".into(), req(vec![], None), 1, false);
        let all = docked_rows(&v, 100, 8).join("\n");
        assert!(all.contains("1. Deny") && !all.contains("Allow"), "{all}");
    }

    #[test]
    fn the_docked_box_survives_a_tiny_area() {
        let mut v = fruit_view();
        let prompt = AnswerView::open("s1", "app".into(), req(vec![], Some("Bash(mkdir:*)")), 1, true);
        let plan = AnswerView::open("s1", "app".into(), plan_req(), 1, true);
        for (w, h) in [(30, 4), (30, 1), (3, 3), (1, 1), (0, 0), (30, 12), (12, 5)] {
            for view in [&v, &prompt, &plan] {
                docked_rows(view, w, h);
            }
        }
        press(&mut v, &[KeyCode::Char('1'), KeyCode::Char('1')]);
        assert!(v.reviewing());
        docked_rows(&v, 30, 4);
        // The box draws inside the area it is given.
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 20)).unwrap();
        t.draw(|f| v.draw_docked(f, Rect::new(5, 10, 40, 6), 0.0)).unwrap();
        let b = t.backend().buffer().clone();
        for y in 0..20 {
            for x in 0..60 {
                let inside = (5..45).contains(&x) && (10..16).contains(&y);
                assert!(inside || b[(x, y)].symbol() == " ", "({x},{y}) is outside the area");
            }
        }
    }

    #[test]
    fn number_keys_choose_the_same_answer_as_the_arrows_and_enter() {
        for (n, key) in [(0, '1'), (1, '2'), (2, '3')] {
            let mut by_number = open(vec![q("Fruit?", &["Apple", "Pear", "Plum"], false)]);
            let mut by_arrows = open(vec![q("Fruit?", &["Apple", "Pear", "Plum"], false)]);
            for _ in 0..n {
                by_arrows.on_key(KeyCode::Down);
            }
            assert_eq!(by_number.on_key(KeyCode::Char(key)), by_arrows.on_key(KeyCode::Enter), "{key}");
        }
        // With several questions a number answers the current one and moves on, like enter.
        let mut v = fruit_view();
        assert_eq!(v.on_key(KeyCode::Char('2')), Key::Stay);
        assert_eq!((v.step, v.chosen["Which fruit?"].as_str()), (1, "Pear"));
        let mut w = fruit_view();
        press(&mut w, &[KeyCode::Down, KeyCode::Enter]);
        assert_eq!((w.step, w.chosen.clone()), (v.step, v.chosen.clone()));
        // Digits are text while the input line is open.
        let mut v = open(vec![q("Fruit?", &["Apple", "Pear"], false)]);
        v.on_key(KeyCode::Char('e'));
        assert_eq!(v.on_key(KeyCode::Char('2')), Key::Stay);
        assert_eq!(v.typing.as_deref(), Some("2"));
        // A permission prompt: the numbers are the rows as listed.
        let rule = || AnswerView::open("s1", "app".into(), req(vec![], Some("Bash(mkdir:*)")), 1, true);
        assert_eq!(rule().on_key(KeyCode::Char('1')), Key::Send(Answer::Allow));
        assert_eq!(rule().on_key(KeyCode::Char('2')), Key::Send(Answer::AlwaysAllow));
        assert_eq!(rule().on_key(KeyCode::Char('3')), Key::Send(Answer::Deny));
        assert_eq!(rule().on_key(KeyCode::Char('4')), Key::Stay);
        let mut plain = AnswerView::open("s1", "app".into(), req(vec![], None), 1, true);
        assert_eq!(plain.on_key(KeyCode::Char('3')), Key::Stay, "no third row");
        assert_eq!(plain.on_key(KeyCode::Char('2')), Key::Send(Answer::Deny));
        let mut alone = AnswerView::open("s1", "app".into(), req(vec![], Some("Bash(mkdir:*)")), 1, false);
        assert_eq!(alone.on_key(KeyCode::Char('2')), Key::Stay);
        assert_eq!(alone.on_key(KeyCode::Char('1')), Key::Send(Answer::Deny), "only deny is listed");
        assert!(rule().keys().iter().any(|(k, _)| *k == "1-3"));
        assert!(!alone.keys().iter().any(|(k, _)| *k == "1-3"));
    }

    #[test]
    fn the_full_screen_window_shows_the_recommended_mark_too() {
        let v = open(vec![q("Fruit?", &["Apple (Recommended)", "Pear"], false)]);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 33)).unwrap();
        t.draw(|f| v.draw(f, f.area(), 0.0)).unwrap();
        let b = t.backend().buffer().clone();
        let rows: Vec<String> = (0..33).map(|y| (0..110).map(|x| b[(x, y)].symbol().to_string()).collect()).collect();
        let y = rows.iter().position(|r| r.contains("1. Apple (Recommended)")).expect("the option is shown");
        let x = rows[y].find("(Recommended)").map(|byte| rows[y][..byte].chars().count()).unwrap() as u16;
        assert_eq!(b[(x, y as u16)].fg, Color::Green);
    }

    fn task_row(id: i64, question: Option<&str>, approval: Option<&str>) -> TaskRow {
        TaskRow {
            id,
            product: "shop".into(),
            role: "engineer".into(),
            title: format!("task {id}"),
            status: "blocked".into(),
            summary: String::new(),
            brief: String::new(),
            branch: None,
            question: question.map(str::to_string),
            approval: approval.map(str::to_string),
            answered_by: None,
            answered: None,
            updated: 5.0,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        }
    }

    const PROVIDER: &str = "Which SMS provider?\n1. Twilio: reliable\n2. MessageBird: cheap\nRecommended: Twilio";

    #[test]
    fn a_workers_question_docks_with_numbered_options_and_a_number_picks_one() {
        let v = AnswerView::for_task(&task_row(7, Some(PROVIDER), None), 3, false);
        assert_eq!(v.req.questions[0].question, "Which SMS provider?");
        assert_eq!(v.req.questions[0].options, ["Twilio (Recommended)", "MessageBird"]);
        assert_eq!(v.req.questions[0].descriptions, ["reliable", "cheap"]);
        for (w, h) in [(182, 37), (110, 33)] {
            let screen = docked_rows(&v, w, 10).join("\n");
            assert!(screen.contains("shop #7 asks · 3 waiting"), "{w}x{h}:\n{screen}");
            assert!(screen.contains("Which SMS provider?") && screen.contains("1. Twilio (Recommended)") && screen.contains("2. MessageBird"), "{screen}");
            assert!(screen.contains("3. Type something"), "{screen}");
        }
        // A question needs no presence check to be answered, as in the Build view.
        let mut v = v;
        let Key::Send(answer) = v.on_key(KeyCode::Char('1')) else { panic!("1 picks") };
        assert_eq!(task_action(7, answer), Some(Action::Pick { task: 7, label: "Twilio".into() }));
    }

    #[test]
    fn a_typed_answer_to_a_workers_question_is_an_answer_not_a_pick() {
        let mut v = AnswerView::for_task(&task_row(7, Some(PROVIDER), None), 1, true);
        press(&mut v, &[KeyCode::Char('e')]);
        type_text(&mut v, "Use both");
        let Key::Send(answer) = v.on_key(KeyCode::Enter) else { panic!("enter sends") };
        assert_eq!(task_action(7, answer), Some(Action::Answer { task: 7, text: "Use both".into() }));
    }

    #[test]
    fn a_workers_approval_offers_approve_only_with_the_presence_check() {
        let mut v = AnswerView::for_task(&task_row(9, None, Some("Deploy to production")), 1, true);
        let screen = docked_rows(&v, 110, 8).join("\n");
        assert!(screen.contains("shop #9 asks for your approval") && screen.contains("The team asks for your approval: Deploy to production. Approve it?"), "{screen}");
        assert!(screen.contains("1. Approve  The team goes on and does it.") && screen.contains("2. Deny  The team does not do it."), "{screen}");
        assert!(screen.contains("1. Approve") && screen.contains("2. Deny"), "{screen}");
        let Key::Send(answer) = v.on_key(KeyCode::Char('1')) else { panic!("1 approves") };
        assert_eq!(task_action(9, answer), Some(Action::Approve { task: 9 }));
        let mut v = AnswerView::for_task(&task_row(9, None, Some("Deploy to production")), 1, false);
        assert!(!docked_rows(&v, 110, 8).join("\n").contains("1. Approve"));
        let Key::Send(answer) = v.on_key(KeyCode::Char('1')) else { panic!("1 is deny here") };
        assert_eq!(task_action(9, answer), Some(Action::Deny { task: 9 }));
    }

    /// The question of a task that failed 3 times, as the supervisor stores it.
    const STUCK: &str = "Task #275 failed 3 times in a row, and jazari stopped retrying it. How should the team go on?\nWhy: Each run ran out of turns before it finished.\n1. Smaller steps: The team does one small step now.\n2. Try again: The team runs the task again as it is.\n3. Explain the blocker: The team changes no code and asks you one exact question.\nRecommended: Smaller steps";

    #[test]
    fn a_workers_question_shows_why_it_asks_between_the_question_and_its_options() {
        let v = AnswerView::for_task(&task_row(275, Some(STUCK), None), 1, true);
        assert_eq!(v.req.questions[0].question, "Task #275 failed 3 times in a row, and jazari stopped retrying it. How should the team go on?");
        assert_eq!(v.req.questions[0].options, ["Smaller steps (Recommended)", "Try again", "Explain the blocker"]);
        for (w, h) in [(182, 12), (110, 12)] {
            let rows = docked_rows(&v, w, h);
            let at = |text: &str| rows.iter().position(|r| r.contains(text)).unwrap_or_else(|| panic!("{text} at {w}x{h}:\n{}", rows.join("\n")));
            assert!(at("failed 3 times") < at("Why: Each run ran out of turns") && at("Why: Each run ran out of turns") < at("1. Smaller steps (Recommended)"), "{}", rows.join("\n"));
            assert!(at("The team does one small step now") == at("1. Smaller steps") || at("The team does one small step now") == at("1. Smaller steps") + 1);
            at("4. Type something");
            assert!(v.keys().contains(&("q/esc", "answer later".to_string())));
        }
    }

    #[test]
    fn a_founder_file_asks_each_question_on_its_own_tab_and_sends_the_answers_as_one() {
        let stored = "Task #87 needs your answers to 2 questions in team/FOUNDER-QUESTIONS.md.\nWhy: The plan has open points.\nFile: team/FOUNDER-QUESTIONS.md\nQ1. Which payment provider?\nQ2. Which countries first?";
        let mut v = AnswerView::for_task(&task_row(87, Some(stored), None), 1, true);
        assert_eq!(v.req.questions.iter().map(|q| q.header.as_str()).collect::<Vec<_>>(), ["Q1", "Q2"]);
        let screen = docked_rows(&v, 110, 12).join("\n");
        assert!(screen.contains("Q1. Which payment provider?") && screen.contains("needs your answers to 2 questions") && screen.contains("1. Type something"), "{screen}");
        press(&mut v, &[KeyCode::Enter]);
        type_text(&mut v, "Stripe");
        press(&mut v, &[KeyCode::Enter, KeyCode::Enter]);
        type_text(&mut v, "EU");
        press(&mut v, &[KeyCode::Enter]);
        let Key::Send(answer) = v.on_key(KeyCode::Enter) else { panic!("the review step sends") };
        assert_eq!(task_action(87, answer), Some(Action::Answer { task: 87, text: "Q1: Stripe\nQ2: EU".into() }));
    }

    #[test]
    fn a_long_workers_question_shows_whole_and_the_box_scrolls_instead_of_cutting_it() {
        use crate::jazari::asks::{complete, tests::{q3_file, q3_stored}};
        let full = complete(&q3_stored(), &q3_file()).unwrap();
        let mut v = AnswerView::for_task(&task_row(87, Some(&full), None), 1, true);
        for (w, h) in [(182u16, 8u16), (110, 12)] {
            v.follow.set(false);
            v.top.set(0);
            let first = docked_rows(&v, w, h).join("\n");
            assert!(first.contains("Production list: Which list of production hosts"), "{first}");
            assert!(v.keys().iter().any(|(k, _)| *k == "shift+↑↓"), "the footer names the scroll keys");
            // Every part can be reached, and nothing shows cut.
            let mut seen = first.clone();
            for _ in 0..12 {
                press(&mut v, &[KeyCode::PageDown]);
                seen.push_str(&docked_rows(&v, w, h).join("\n"));
            }
            let text: String = seen.replace(['│', '█', '▐', '┃'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
            for part in ["own entry in", "team/EGRESS.", "each with its own warm-up run.", "then covers every host.", "3. Type something"] {
                assert!(text.contains(part), "{part} at {w}x{h}");
            }
            assert!(!text.contains('…'), "{w}x{h}");
            // ↓ follows the highlighted option again.
            press(&mut v, &[KeyCode::Up, KeyCode::Down]);
            assert!(docked_rows(&v, w, h).join("\n").contains("› 2. All production hosts"));
        }
    }
}
