//! What the founder sees when the team needs a decision: one question with its reason, the few
//! lines that failed, and numbered choices. The full log and the brief stay in the task and show
//! only on request.
//!
//! A question is stored with its task as plain text, so that every place that reads it (the
//! Build view, the shell, Telegram replies such as "option 2") keeps working:
//!
//! ```text
//! Task #119 keeps failing its checks (4 tries). How should the team go on?
//! Why: The team could not fix it in 4 tries. It needs your hint or your decision.
//! Failed:
//! - not ok 3 - the gate passes
//! 1. Try again: The team fixes it again.
//! Recommended: Try again
//! ```

use super::card::{Card, Choice};
use super::worker::Ask;

/// The most lines of a failure that a question shows.
pub const MAX_FAILED: usize = 5;
/// A shown line is cut to this many characters.
const LINE: usize = 110;
/// A card title longer than this moves into the card's text.
const TITLE: usize = 120;

fn cut(s: &str, max: usize) -> String {
    crate::hook::truncate(s, max)
}

/// One line of text: control characters and line breaks become spaces.
fn flat(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A line of a log without the parts that only add noise: the time that a test took.
fn clean(line: &str) -> String {
    let mut t = strip_ansi(line).trim().to_string();
    if let Some(i) = t.find(" # time=") {
        t.truncate(i);
    }
    // Jest and others end a test line with its time, such as "(12 ms)" or "(0.5s)".
    if t.ends_with(')')
        && let Some(i) = t.rfind(" (")
        && let inner = &t[i + 2..t.len() - 1]
        && (inner.ends_with("ms") || inner.ends_with('s'))
        && inner.trim_end_matches("ms").trim_end_matches('s').trim().parse::<f64>().is_ok()
    {
        t.truncate(i);
    }
    t.trim().to_string()
}

/// A line that only adds noise to a failure: passing tests, timings, YAML blocks, TAP comments
/// and stack frames.
fn noise(line: &str) -> bool {
    let l = line.to_lowercase();
    line.is_empty()
        || line.starts_with("```")
        || line == "---"
        || line == "..."
        || l.starts_with("ok ")
        || l == "ok"
        || l.starts_with("# ")
        || l.contains("duration_ms")
        || l.starts_with("at ")
        || l.starts_with("make it pass")
        || l.starts_with("the harness ran ")
}

/// What kind of failure a line shows: a test or a command that failed, or the exit code.
enum Line {
    Failure,
    Exit(String),
    Other,
}

fn kind(line: &str) -> Line {
    let l = line.to_lowercase();
    for key in ["exit code ", "exit status ", "exited with code ", "exited with status "] {
        if let Some(i) = l.find(key) {
            let n: String = l[i + key.len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if !n.is_empty() && n != "0" {
                return Line::Exit(n);
            }
        }
    }
    let failure = l.starts_with("not ok")
        || line.starts_with("FAIL ")
        || line.starts_with("FAIL:")
        || line.starts_with("FAILED")
        || line.contains(" FAILED")
        || line.ends_with("FAILED")
        || l.contains("panicked at")
        || l.starts_with("error")
        || l.starts_with("fatal:")
        || l.contains("assertionerror")
        || l.contains("command not found")
        || l.contains("no such file or directory")
        || l.contains("permission denied")
        || line.starts_with('✕')
        || line.starts_with('✗')
        || line.starts_with('×')
        || (line.starts_with('●') && !l.contains("console"))
        || (l.starts_with("tests:") && l.contains("failed"))
        || ((l.starts_with("npm err") || l.starts_with("npm error")) && (l.contains("failed") || l.contains("exit")));
    if failure { Line::Failure } else { Line::Other }
}

/// The command that the harness ran, from a finding such as "The harness ran `team/checks.sh` on
/// your branch and it failed".
fn command_of(findings: &str) -> Option<String> {
    let after = &findings[findings.find("ran `")? + 5..];
    Some(after[..after.find('`')?].to_string()).filter(|c| !c.is_empty())
}

/// The few lines of a failure log that say what failed: the names of the failing tests or
/// checks, the error lines, and the failing command with its exit code. Passing tests, timings,
/// YAML blocks and code fences are left out, and a line that repeats is shown once. When no
/// line looks like a failure, the last three lines with text are shown instead.
pub fn failing_lines(findings: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let (mut failures, mut exit) = (Vec::new(), None);
    let mut text = Vec::new();
    for raw in findings.lines() {
        let line = clean(raw);
        if noise(&line) {
            continue;
        }
        text.push(line.clone());
        match kind(&line) {
            Line::Failure if seen.insert(line.to_lowercase()) => failures.push(cut(&line, LINE)),
            Line::Exit(n) => exit = exit.or(Some(n)),
            _ => {}
        }
    }
    let exit = exit.map(|n| match command_of(findings) {
        Some(c) => format!("`{c}` exited with code {n}"),
        None => format!("exit code {n}"),
    });
    if failures.is_empty() && exit.is_none() {
        let mut last: Vec<String> = Vec::new();
        for l in text.iter().rev() {
            if !last.contains(l) {
                last.push(l.clone());
            }
            if last.len() == 3 {
                break;
            }
        }
        last.reverse();
        return last.iter().map(|l| cut(l, LINE)).collect();
    }
    failures.truncate(if exit.is_some() { MAX_FAILED - 1 } else { MAX_FAILED });
    failures.extend(exit);
    failures
}

/// A decision for the founder, ready to store and to send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    /// One line that asks for the decision.
    pub decision: String,
    /// Why the team cannot decide alone, in one line.
    pub why: String,
    /// What failed, at most [`MAX_FAILED`] lines.
    pub failed: Vec<String>,
    /// The choices that an answer can pick, the recommended one first.
    pub choices: Vec<Choice>,
    /// The label of the recommended choice and why.
    pub recommend: Option<(String, String)>,
    /// The other work that the task waits for, when it waits for that work and not for the
    /// founder: "M1 tasks 3, 5 and 7 are not on main yet".
    pub waits_for: Option<String>,
    /// The file of the product's repo that holds questions for the founder.
    pub file: Option<String>,
    /// The questions of that file, in order: the text of `Q1`, `Q2` and so on.
    pub questions: Vec<String>,
}

impl Question {
    /// A question that a worker asked, with its recommended option moved to the front.
    pub fn from_worker(ask: &Ask) -> Question {
        let mut choices = ask.options.clone();
        if let Some((label, _)) = &ask.recommend
            && let Some(i) = choices.iter().position(|c| c.label == *label)
        {
            let first = choices.remove(i);
            choices.insert(0, first);
        }
        Question { decision: ask.question.clone(), why: flat(&ask.why), choices, recommend: ask.recommend.clone(), questions: ask.questions.clone(), ..Default::default() }
    }

    /// A stored question read back. The reason of the recommendation is not stored, so it is
    /// empty here.
    pub fn parse(stored: &str) -> Question {
        let s = parse(stored);
        Question {
            decision: s.decision,
            why: s.why.unwrap_or_default(),
            failed: s.failed,
            choices: s.options.into_iter().map(|(label, effect)| Choice { label, effect }).collect(),
            recommend: s.recommended.map(|r| (r, String::new())),
            waits_for: s.waits_for,
            file: s.file,
            questions: s.questions,
        }
    }

    /// Moves the choice with this label to the front and recommends it. False when no choice has
    /// the label.
    pub fn recommend_first(&mut self, label: &str, because: &str) -> bool {
        let Some(i) = self.choices.iter().position(|c| c.label == label) else { return false };
        let first = self.choices.remove(i);
        self.choices.insert(0, first);
        self.recommend = Some((label.to_string(), because.to_string()));
        true
    }

    /// Adds a choice in front and recommends it.
    pub fn recommend_new(&mut self, label: &str, effect: &str, because: &str) {
        self.choices.insert(0, Choice { label: label.into(), effect: effect.into() });
        self.recommend = Some((label.to_string(), because.to_string()));
    }

    /// The question as stored with the task. A reply such as "option 2" is read from it later.
    pub fn stored(&self) -> String {
        let mut q = self.decision.clone();
        if !self.why.trim().is_empty() {
            q += &format!("\nWhy: {}", flat(&self.why));
        }
        if let Some(w) = self.waits_for.as_deref().filter(|w| !w.trim().is_empty()) {
            q += &format!("\nWaits for: {}", flat(w));
        }
        if let Some(f) = self.file.as_deref().filter(|f| !f.trim().is_empty()) {
            q += &format!("\nFile: {}", flat(f));
        }
        for (i, text) in self.questions.iter().enumerate() {
            q += &format!("\nQ{}. {}", i + 1, flat(text));
        }
        if !self.failed.is_empty() {
            q += "\nFailed:";
            for l in &self.failed {
                q += &format!("\n- {}", flat(l));
            }
        }
        // The options and the recommendation are stored the way a worker's question stores them.
        q += &Ask { options: self.choices.clone(), recommend: self.recommend.clone(), ..Default::default() }.stored();
        q
    }

    /// The Telegram card: the decision as the title, the reason and what failed, the numbered
    /// choices with the recommended one marked, and how to reply. `context` is a line for a card
    /// that has no reason to show.
    pub fn card(&self, icon: &'static str, task: i64, context: &str, reply: String) -> Card {
        let decision = flat(&self.decision);
        let mut lead = Vec::new();
        if decision.chars().count() > TITLE {
            lead.push(decision.clone());
        }
        if !self.why.trim().is_empty() {
            lead.push(format!("Why: {}", flat(&self.why)));
        }
        if let Some(w) = self.waits_for.as_deref().filter(|w| !w.trim().is_empty()) {
            lead.push(format!("Waits for: {}", flat(w)));
        }
        if !self.questions.is_empty() {
            lead.push(format!("Questions:\n{}", self.questions.iter().enumerate().map(|(i, q)| format!("Q{}. {}", i + 1, flat(q))).collect::<Vec<_>>().join("\n")));
        }
        if !self.failed.is_empty() {
            lead.push(format!("What failed:\n{}", self.failed.iter().map(|l| format!("- {}", flat(l))).collect::<Vec<_>>().join("\n")));
        }
        // The task's name goes last, or alone when the card has nothing else to show.
        let named = !lead.is_empty();
        if !named && !context.is_empty() {
            lead.push(context.to_string());
        }
        // A long question shows whole in the text, under a short title, and is never cut.
        let title = if decision.chars().count() > TITLE { format!("Task #{task} needs your decision") } else { decision.clone() };
        let card = Card::new(icon, title, lead.join("\n\n")).choices(self.choices.clone(), self.recommend.clone()).task(task).question(self.stored()).reply(reply);
        if named { card.detail(context) } else { card }
    }
}

/// The question for a branch that keeps failing its checks or reviews. `id` is the fix task that
/// waits, `tries` how many times the team tried. `hosts` are the hosts that the proxy refused and
/// that are not allowed yet: only then does a choice to allow one appear.
pub fn fix_question(id: i64, tries: i64, findings: &str, hosts: &[String]) -> Question {
    let lower = findings.to_lowercase();
    let what = if lower.contains("the harness ran") {
        "its checks"
    } else if lower.contains("secret scan") {
        "the secret scan"
    } else if lower.contains("asked for changes") {
        "its review"
    } else {
        "its checks or reviews"
    };
    let decision = format!("Task #{id} keeps failing {what} ({tries} tries). How should the team go on?");
    let try_again = Choice { label: "Try again".into(), effect: format!("The team fixes it again. To give a hint, answer with it: /answer {id} <hint>.") };
    match hosts.first() {
        Some(host) => Question {
            decision,
            why: format!("The team cannot fix it alone: the proxy refused `{host}`, and only you can allow a host."),
            failed: failing_lines(findings),
            choices: vec![
                Choice { label: format!("Allow `{host}`"), effect: format!("First add it to `{}` on the base branch. Then the team tries again.", super::egress::FILE) },
                try_again,
            ],
            recommend: Some((format!("Allow `{host}`"), "The same work fails again until the host is allowed.".into())),
            ..Default::default()
        },
        None => Question {
            decision,
            why: format!("The team could not fix it in {tries} tries. It needs your hint or your decision."),
            failed: failing_lines(findings),
            choices: vec![try_again],
            recommend: Some(("Try again".into(), "A hint helps the team more than a plain retry.".into())),
            ..Default::default()
        },
    }
}

/// A stored question, split for the Build view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub decision: String,
    pub why: Option<String>,
    pub failed: Vec<String>,
    /// Each option's label and what it does.
    pub options: Vec<(String, String)>,
    pub recommended: Option<String>,
    pub waits_for: Option<String>,
    pub file: Option<String>,
    pub questions: Vec<String>,
}

/// The text of a stored line `Q3. Which provider?`.
fn file_question(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('Q')?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    (digits > 0).then(|| rest[digits..].strip_prefix(". ")).flatten()
}

/// Splits a stored question. An older question with only text shows as the decision.
pub fn parse(stored: &str) -> Shown {
    let mut s = Shown::default();
    let mut decision = Vec::new();
    let mut in_failed = false;
    for line in stored.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Recommended: ") {
            s.recommended = Some(rest.trim().to_string());
            in_failed = false;
        } else if let Some(rest) = t.strip_prefix("Why: ").filter(|_| s.options.is_empty() && s.why.is_none()) {
            s.why = Some(rest.trim().to_string());
            in_failed = false;
        } else if let Some(rest) = t.strip_prefix("Waits for: ").filter(|_| s.options.is_empty() && s.waits_for.is_none()) {
            s.waits_for = Some(rest.trim().to_string());
            in_failed = false;
        } else if let Some(rest) = t.strip_prefix("File: ").filter(|_| s.options.is_empty() && s.file.is_none()) {
            s.file = Some(rest.trim().to_string());
            in_failed = false;
        } else if let Some(rest) = file_question(t).filter(|_| s.options.is_empty() && !in_failed) {
            s.questions.push(rest.trim().to_string());
        } else if t == "Failed:" && s.options.is_empty() {
            in_failed = true;
        } else if let Some(rest) = t.strip_prefix("- ").filter(|_| in_failed) {
            s.failed.push(rest.to_string());
        } else if let Some((n, rest)) = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            let _ = n;
            let (label, effect) = rest.split_once(": ").unwrap_or((rest, ""));
            s.options.push((label.trim().to_string(), effect.trim().to_string()));
            in_failed = false;
        } else if s.options.is_empty() && s.why.is_none() && s.failed.is_empty() && !t.is_empty() {
            decision.push(t);
        }
    }
    s.decision = decision.join(" ");
    s
}

/// An approval, split for the Build view and the card: what the team wants to do, what each
/// answer does, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub decision: String,
    pub effect: String,
    pub why: String,
}

/// `approval` is stored as `<kind>: <detail>` (`deploy`, `spend` or `contact`); `summary` is what
/// the worker said when it stopped.
pub fn approval(approval: &str, summary: &str) -> Approval {
    let decision = match approval.split_once(": ") {
        Some((kind, detail)) if ["deploy", "spend", "contact"].contains(&kind) => format!("The team wants to {kind}: {}. Approve it?", flat(detail)),
        _ => format!("The team asks for your approval: {}. Approve it?", flat(approval)),
    };
    let why = flat(summary.lines().find(|l| !l.trim().is_empty()).unwrap_or(""));
    Approval {
        decision,
        effect: "If you approve (y), the team goes on and does it. If you deny (n), it does not.".into(),
        why: cut(&why, 160),
    }
}

impl Approval {
    /// The Telegram card; its buttons decide.
    pub fn card(&self, task: i64, stored: &str) -> Card {
        let lead = if self.why.is_empty() { self.effect.clone() } else { format!("Why: {}\n\n{}", self.why, self.effect) };
        Card::new("🔐", cut(&self.decision, TITLE), lead).task(task).question(stored.to_string()).actions(vec![("✅ Approve".into(), format!("/approve {task}")), ("❌ Deny".into(), format!("/deny {task}"))])
    }
}

/// What a blocked task waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A question: options with what each one does, and free text.
    Question,
    /// A deploy, a spend or a contact to approve or deny.
    Approval,
    /// Answers to the numbered questions (`Q1`, `Q2` …) in a file of the product's repo.
    FounderFile,
    /// Other work that is not on main yet. Nothing for the founder to decide.
    Dependency,
}

/// A blocked task's wait, as the dashboard and Telegram show it. It is read from the stored
/// question or approval, so every place shows the same question, cause and options.
#[derive(Clone, Debug, PartialEq)]
pub struct Wait {
    pub kind: Kind,
    /// The question, its cause, its options (the recommended one first) and, for a founder file,
    /// its questions. For an approval, the options are Approve and Deny.
    pub q: Question,
    /// One line for lists and rows: `asks: How should the team go on? …`, `waits for your
    /// approval: deploy: v1`, `waiting for #12`.
    pub line: String,
}

/// What the founder's choice of Approve and Deny does.
pub const APPROVE_EFFECT: &str = "The team goes on and does it.";
pub const DENY_EFFECT: &str = "The team does not do it.";

impl Wait {
    /// The wait of task `id`, from its stored question or approval and its summary. None when the
    /// task waits for neither. An older question is read as well as it can be:
    /// - a report with no options that names work not on main yet is a dependency;
    /// - a text that names a questions file (`team/FOUNDER-QUESTIONS.md`) is a founder file;
    /// - any other report with no options becomes "How should the team go on?", with the report
    ///   as its cause.
    pub fn of(id: i64, question: Option<&str>, approval: Option<&str>, summary: &str) -> Option<Wait> {
        if let Some(a) = approval {
            let ap = self::approval(a, summary);
            let choices = vec![Choice { label: "Approve".into(), effect: APPROVE_EFFECT.into() }, Choice { label: "Deny".into(), effect: DENY_EFFECT.into() }];
            let q = Question { decision: ap.decision, why: ap.why, choices, ..Default::default() };
            let line = format!("waits for your approval: {}", flat(a.lines().next().unwrap_or_default()));
            return Some(Wait { kind: Kind::Approval, q, line });
        }
        let mut q = Question::parse(question?);
        if q.waits_for.is_some() {
            return Some(Wait::dependency(id, q));
        }
        if q.file.is_some() || !q.questions.is_empty() {
            return Some(Wait::founder_file(q));
        }
        if q.choices.is_empty() && !q.decision.trim_end().ends_with('?') {
            let report = [q.decision.as_str(), q.why.as_str()].iter().filter(|t| !t.trim().is_empty()).copied().collect::<Vec<_>>().join(" ");
            if let Some(file) = founder_file(&report) {
                q.decision = format!("Task #{id} needs your answers to the questions in {file}.");
                q.why = cut(&flat(&report), 300);
                q.file = Some(file);
                return Some(Wait::founder_file(q));
            }
            if let Some(what) = dependency(&report) {
                q.decision = format!("Task #{id} waits for other work: {what}.");
                q.why = cut(&flat(&report), 300);
                q.waits_for = Some(what);
                return Some(Wait::dependency(id, q));
            }
            q.why = cut(&format!("The worker said: {}", flat(&report)), 300);
            q.decision = "The worker asked no clear question. How should the team go on?".into();
        }
        let line = format!("asks: {}", headline(&q.decision, id));
        Some(Wait { kind: Kind::Question, q, line })
    }

    fn dependency(id: i64, q: Question) -> Wait {
        let what = q.waits_for.clone().unwrap_or_default();
        let refs: Vec<String> = work_refs(&what).into_iter().filter(|n| *n != id).map(|n| format!("#{n}")).collect();
        let line = if refs.is_empty() { format!("waiting for other work: {what}") } else { format!("waiting for {}", refs.join(", ")) };
        Wait { kind: Kind::Dependency, q, line }
    }

    fn founder_file(q: Question) -> Wait {
        // Several questions in one worker's answer, with no file.
        if q.file.is_none() {
            let line = format!("asks you {} questions: {}", q.questions.len(), headline(&q.decision, 0));
            return Wait { kind: Kind::FounderFile, q, line };
        }
        let file = q.file.clone().unwrap_or_default();
        let line = match (q.questions.len(), highest_q(&format!("{} {}", q.decision, q.why))) {
            (0, Some(n)) if n > 1 => format!("asks you to answer Q1–Q{n} in {file}"),
            (0, _) => format!("asks you to answer the questions in {file}"),
            (1, _) => format!("asks you to answer 1 question in {file}"),
            (n, _) => format!("asks you to answer {n} questions in {file}"),
        };
        Wait { kind: Kind::FounderFile, q, line }
    }

    /// Whether the founder must answer or decide. A task that waits for other work needs nothing
    /// from the founder: it is not counted, gets no question box and no Telegram message.
    pub fn needs_founder(&self) -> bool {
        self.kind != Kind::Dependency
    }
}

/// The decision with its question first, for a line that may be cut: "Task #275 failed 3 times.
/// How should the team go on?" becomes "How should the team go on? It failed 3 times."
pub fn headline(decision: &str, id: i64) -> String {
    let text = flat(decision);
    let mut sentences: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        current.push(c);
        if matches!(c, '.' | '?' | '!') && chars.peek().is_none_or(|n| *n == ' ') {
            sentences.push(current.trim().to_string());
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        sentences.push(current.trim().to_string());
    }
    let (asks, said): (Vec<String>, Vec<String>) = sentences.into_iter().partition(|s| s.ends_with('?'));
    let said: Vec<String> = said
        .into_iter()
        .map(|s| match (s.strip_prefix(&format!("Task #{id}: ")), s.strip_prefix(&format!("Task #{id} "))) {
            (Some(rest), _) => capital(rest),
            (None, Some(rest)) => format!("It {rest}"),
            (None, None) => s,
        })
        .collect();
    asks.into_iter().chain(said).collect::<Vec<_>>().join(" ")
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The highest `Qn` that a text names, such as 5 in "answers to Q1-Q5".
fn highest_q(text: &str) -> Option<usize> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|w| w.strip_prefix('Q').and_then(|n| n.parse::<usize>().ok()))
        .max()
}

/// The words that say that a task waits for other work to reach main.
const WAITS_FOR_WORK: &[&str] = &[
    "not on main",
    "isn't on main",
    "aren't on main",
    "not in main",
    "not merged",
    "isn't merged",
    "aren't merged",
    "not landed",
    "hasn't landed",
    "haven't landed",
    "depends on #",
    "depends on task",
    "blocked by #",
    "blocked by task",
    "blocked on #",
    "blocked on task",
    "waiting for #",
    "waiting for task",
    "waits for #",
    "waits for task",
    "wait for #",
    "wait for task",
    "until #",
    "until task",
];

/// The words that say that a report still asks the founder for something, outside the sentence
/// about the other work. A word counts when a word of the report starts with it.
const ASKS_FOR: &[&str] = &["need", "please", "key", "token", "access", "decid", "decision", "choos", "choice", "approv", "password", "secret", "credential", "permission", "login", "account", "pay", "which", "should", "could", "would", "want", "help", "confirm"];

/// Whether a sentence names other work by its number: `#12`, "task 4", "tasks 3, 5 and 7" or
/// "M1 tasks 3".
fn names_work(sentence: &str) -> bool {
    let words: Vec<String> = sentence.split(|c: char| c.is_whitespace() || ",;:()".contains(c)).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect();
    words.iter().enumerate().any(|(i, w)| {
        w.strip_prefix('#').is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            || ((w == "task" || w == "tasks") && words.get(i + 1).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit())))
    })
}

/// What a report says the task waits for, when it only waits for other work that is not on main
/// yet: "I made no changes, because M1 tasks 3, 5 and 7 are not on main yet." gives "M1 tasks 3,
/// 5 and 7 are not on main yet". The rule is strict, because such a task is not shown as waiting
/// for the founder. It is a dependency only when:
/// - a sentence says that work is not on main (or not merged, or that the task waits for it);
/// - that sentence names the work by its number (`#12`, "task 4", "M1 tasks 3, 5 and 7");
/// - the report asks nothing: no '?' anywhere, and no word such as "need", "key", "access",
///   "decide" or "approve" outside that sentence.
///
/// When it is not sure, it is None, and the report is a question for the founder.
pub fn dependency(report: &str) -> Option<String> {
    let text = flat(report);
    if text.contains('?') {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let at = WAITS_FOR_WORK.iter().filter_map(|w| lower.find(w)).min()?;
    let start = text[..at].rfind(['.', '!', ';']).map_or(0, |i| i + 1);
    let end = text[at..].find(['.', '!', ';']).map_or(text.len(), |i| at + i);
    if !names_work(&text[start..end]) {
        return None;
    }
    let rest = format!("{} {}", &lower[..start], &lower[end..]);
    if rest.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| ASKS_FOR.iter().any(|a| w.starts_with(a))) {
        return None;
    }
    let mut sentence = text[start..end].trim();
    if let Some(i) = sentence.to_ascii_lowercase().find("because ") {
        sentence = &sentence[i + "because ".len()..];
    }
    Some(cut(sentence.trim().trim_end_matches(','), 120)).filter(|s| !s.is_empty())
}

/// The jazari tasks that the text of a dependency names: `#12`, and "task 4" or "tasks 3, 5 and
/// 7" when no milestone such as "M1" comes before "tasks". A milestone's tasks are the plan's
/// numbers, not jazari's.
pub fn work_refs(what: &str) -> Vec<i64> {
    let words: Vec<String> = what.split(|c: char| c.is_whitespace() || ",;:()".contains(c)).filter(|w| !w.is_empty()).map(|w| w.trim_end_matches('.').to_ascii_lowercase()).collect();
    let mut out = Vec::new();
    let mut add = |n: i64| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    for (i, w) in words.iter().enumerate() {
        if let Some(n) = w.strip_prefix('#').and_then(|n| n.parse().ok()) {
            add(n);
        }
        let milestone = i > 0 && words[i - 1].strip_prefix('m').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if (w == "task" || w == "tasks") && !milestone {
            for next in &words[i + 1..] {
                match next.parse::<i64>() {
                    Ok(n) => add(n),
                    Err(_) if next == "and" || next == "or" => {}
                    Err(_) => break,
                }
            }
        }
    }
    out
}

/// The questions file that a text names, such as `team/FOUNDER-QUESTIONS.md`: a Markdown file
/// whose name has "question" in it, or any Markdown file when the text names `Q1`.
pub fn founder_file(text: &str) -> Option<String> {
    let names_q1 = text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "Q1");
    text.split(|c: char| c.is_whitespace() || "`'\"()[],;".contains(c))
        .map(|w| w.trim_end_matches(['.', ':']))
        .find(|w| {
            let lower = w.to_ascii_lowercase();
            lower.len() > 3 && lower.ends_with(".md") && (lower.contains("question") || names_q1) && !lower.contains("://")
        })
        .map(str::to_string)
}

/// The most questions of a founder file that a question shows.
pub const MAX_FILE_QUESTIONS: usize = 9;

/// The numbered questions of a questions file, in order: a line that starts with `Q1`, `Q2` …
/// after any Markdown marks, such as `## Q1. Which provider?`, `- **Q2:** Price?` or `Q3) Logo`.
/// A heading with only the number takes the next line with text. Each number counts once.
pub fn file_questions(markdown: &str) -> Vec<String> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut open: Option<usize> = None;
    for raw in markdown.lines() {
        let line = raw.trim().trim_start_matches(['#', '-', '*', '>', ' ']).trim_start_matches("**").trim();
        let n_digits = line.strip_prefix('Q').map_or(0, |r| r.chars().take_while(char::is_ascii_digit).count());
        if n_digits > 0 {
            let n: usize = line[1..1 + n_digits].parse().unwrap_or(0);
            let rest = line[1 + n_digits..].trim_start_matches(['*', '.', ':', ')', '-', '–', '—', ' ']).trim().trim_end_matches("**").trim();
            if out.iter().any(|(m, _)| *m == n) {
                open = None;
                continue;
            }
            if rest.is_empty() {
                open = Some(n);
            } else {
                out.push((n, cut(&flat(rest), 240)));
                open = None;
            }
        } else if let Some(n) = open.filter(|_| !line.is_empty()) {
            out.push((n, cut(&flat(line), 240)));
            open = None;
        }
        if out.len() == MAX_FILE_QUESTIONS {
            break;
        }
    }
    out.sort_by_key(|(n, _)| *n);
    out.into_iter().map(|(_, q)| q).collect()
}

/// The questions file that a worker writes when its question names no file.
pub const QUESTIONS_FILE: &str = "team/FOUNDER-QUESTIONS.md";

/// Whether a stored question was cut short: one of its lines ends with "…". A worker's question
/// and its options are cut when they are stored, so a long question can lose its end.
pub fn is_cut(stored: &str) -> bool {
    stored.lines().any(|l| l.trim_end().ends_with('…'))
}

/// The questions file to read for a cut question: the file that one of `texts` names, else
/// [`QUESTIONS_FILE`].
pub fn questions_file(texts: &[&str]) -> String {
    texts.iter().find_map(|t| founder_file(t)).unwrap_or_else(|| QUESTIONS_FILE.to_string())
}

/// The words of a text in lower case, with no Markdown or punctuation, to compare a cut text with
/// the file.
fn words(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The start of a cut text, as words, to find it in the file: its last word can be cut, so it is
/// left out. At most 60 characters, and empty when too little is left to be sure.
fn cut_key(s: &str) -> String {
    let w = words(s.trim_end().trim_end_matches('…'));
    let mut all: Vec<&str> = w.split(' ').filter(|x| !x.is_empty()).collect();
    if s.trim_end().ends_with('…') {
        all.pop();
    }
    let mut key = String::new();
    for x in all {
        if key.len() + x.len() + 1 > 60 {
            break;
        }
        if !key.is_empty() {
            key.push(' ');
        }
        key.push_str(x);
    }
    if key.split(' ').count() < 2 { String::new() } else { key }
}

/// Whether a line of Markdown starts a list item: `- `, `* `, `+ `, `1. `, `1) `, `a) ` or `A. `.
fn list_item(line: &str) -> bool {
    let t = line.trim_start();
    if ["- ", "* ", "+ "].iter().any(|m| t.starts_with(m)) {
        return true;
    }
    let lead: String = t.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    let short = !lead.is_empty() && (lead.chars().all(|c| c.is_ascii_digit()) || lead.len() == 1);
    short && (t[lead.len()..].starts_with(". ") || t[lead.len()..].starts_with(") "))
}

/// A line of Markdown as plain text: no heading, quote or list marks, and no bold.
fn plain_line(line: &str) -> String {
    let mut t = line.trim().trim_start_matches(['#', '>']).trim().to_string();
    if list_item(&t) {
        let at = t.find(' ').unwrap_or(0);
        t = t[at..].trim().to_string();
    }
    t.replace("**", "").replace("__", "").trim().to_string()
}

/// One question's part of a questions file: its heading's text after `Qn`, then its lines.
struct Section {
    n: usize,
    lines: Vec<String>,
}

/// The `Qn` that starts a line of a questions file, and the rest of the line.
fn q_heading(raw: &str) -> Option<(usize, String)> {
    let line = raw.trim().trim_start_matches(['#', '-', '*', '>', ' ']).trim_start_matches("**").trim();
    let rest = line.strip_prefix('Q')?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let after = &rest[digits..];
    if digits == 0 || after.starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    let text = after.trim_start_matches(['*', '.', ':', ')', '-', '–', '—', ' ']).trim().trim_end_matches("**").trim();
    Some((rest[..digits].parse().ok()?, text.to_string()))
}

/// The questions of a file with their lines. A heading that is not a question ends the question
/// before it.
fn sections(markdown: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut open = false;
    for raw in markdown.lines() {
        if let Some((n, text)) = q_heading(raw) {
            out.push(Section { n, lines: vec![text] });
            open = true;
        } else if raw.trim_start().starts_with('#') {
            open = false;
        } else if open && let Some(s) = out.last_mut() {
            s.lines.push(raw.to_string());
        }
    }
    out
}

/// The full text of the item that starts at line `at` of a section: that line and the lines that
/// go on from it, up to a blank line, another list item or a line in `stop`.
fn item_text(lines: &[String], at: usize, stop: &[usize]) -> String {
    let mut parts = vec![plain_line(&lines[at])];
    for (i, raw) in lines.iter().enumerate().skip(at + 1) {
        if raw.trim().is_empty() || list_item(raw) || stop.contains(&i) {
            break;
        }
        parts.push(plain_line(raw));
    }
    flat(&parts.join(" "))
}

/// Splits an option's full text into its label and what it does, at the first ": ", " — ",
/// " – " or " - ". `label` is the stored label, which may be cut.
fn split_option(text: &str, label: &str) -> (String, String) {
    let sep = |s: &str| s.trim_start_matches([':', '—', '–', '-', ' ']).trim().to_string();
    if !label.trim_end().ends_with('…') {
        let full = label.trim();
        if let Some(i) = text.to_lowercase().find(&full.to_lowercase())
            && let Some(rest) = text.get(i + full.len()..)
        {
            return (full.to_string(), sep(rest));
        }
        return (full.to_string(), text.to_string());
    }
    let at = [": ", " — ", " – ", " - "].iter().filter_map(|s| text.find(s)).min();
    match at {
        Some(i) => (text[..i].trim().to_string(), sep(&text[i..])),
        None => (text.to_string(), String::new()),
    }
}

/// A stored question that was cut short, made whole from its questions file: the full question,
/// the full option labels and what each one does, and the full reason when the file has it. The
/// question is found in the file by the start of its cut text, or else by the `Qn` that it names.
/// Each option keeps its place, so "option 2" means the same option. None when nothing was cut,
/// or when the file does not hold the question.
pub fn complete(stored: &str, file: &str) -> Option<String> {
    if !is_cut(stored) {
        return None;
    }
    let mut q = Question::parse(stored);
    let all = sections(file);
    let key = cut_key(&q.decision);
    let named = q.decision.split(|c: char| !c.is_ascii_alphanumeric()).find_map(|w| w.strip_prefix('Q').and_then(|n| n.parse::<usize>().ok()));
    let sec = all
        .iter()
        .find(|s| !key.is_empty() && words(&s.lines.join(" ")).contains(&key))
        .or_else(|| named.and_then(|n| all.iter().find(|s| s.n == n)))?;
    let lines = &sec.lines;
    let opt_at: Vec<Option<usize>> = q
        .choices
        .iter()
        .map(|c| {
            let k = cut_key(&c.label);
            let k = if k.is_empty() { words(&c.label) } else { k };
            // An option is a list item; the question's own text can name an option too.
            let at = |item: bool| lines.iter().position(|l| (!item || list_item(l)) && words(l).contains(&k));
            (!k.is_empty()).then(|| at(true).or_else(|| at(false))).flatten()
        })
        .collect();
    let starts: Vec<usize> = opt_at.iter().flatten().copied().collect();
    let first_option = starts.iter().min().copied().unwrap_or(lines.len());
    if q.decision.trim_end().ends_with('…') {
        let head = |l: &String| {
            let w = words(l);
            !w.is_empty() && w != "options" && !w.starts_with("recommend") && !w.starts_with("why ")
        };
        let parts: Vec<String> = lines[..first_option].iter().filter(|l| head(l)).map(|l| plain_line(l)).collect();
        // A heading that is only a title, such as "Production list", leads the question.
        let text = match parts.split_first() {
            Some((title, rest)) if !rest.is_empty() && !title.ends_with(['?', '.', ':', '!']) => format!("{title}: {}", rest.join(" ")),
            _ => parts.join(" "),
        };
        let text = flat(&text);
        if text.is_empty() {
            return None;
        }
        q.decision = text;
    }
    let mut renamed: Vec<(String, String)> = Vec::new();
    for (i, at) in opt_at.iter().enumerate() {
        let Some(at) = *at else { continue };
        let (label, effect) = split_option(&item_text(lines, at, &starts), &q.choices[i].label);
        let c = &mut q.choices[i];
        if c.label.trim_end().ends_with('…') && !label.is_empty() {
            let label = label.replace(": ", " - ");
            renamed.push((c.label.clone(), label.clone()));
            c.label = label;
        }
        if (c.effect.trim_end().ends_with('…') || c.effect.trim().is_empty()) && !effect.is_empty() {
            c.effect = effect;
        }
    }
    if let Some((r, because)) = &q.recommend
        && let Some((_, new)) = renamed.iter().find(|(old, _)| old == r)
    {
        q.recommend = Some((new.clone(), because.clone()));
    }
    if q.why.trim_end().ends_with('…') {
        let k = cut_key(&q.why);
        if let Some(at) = lines.iter().position(|l| !k.is_empty() && words(l).contains(&k)) {
            q.why = item_text(lines, at, &starts);
        }
    }
    let out = q.stored();
    (out != stored).then_some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const TAP: &str = "TAP version 13\n# Subtest: the gate passes with bash -c from the repo root\nok 8 - the gate passes with bash -c from the repo root\n  ---\n  duration_ms: 82.462\n  ...\nnot ok 9 - the egress list has the k6 hosts\n  ---\n  duration_ms: 3.1\n  error: 'expected github.com in team/EGRESS'\n  stack: |-\n    at TestContext.<anonymous> (team/test.mjs:40:3)\n  ...\n# Subtest: the egress list has the k6 hosts\nnot ok 9 - the egress list has the k6 hosts\nok 10 - lint\n1..10\n# pass 8\n# fail 1\n";

    #[test]
    fn tap_output_shows_the_failing_tests_once_and_never_the_passing_ones() {
        let lines = failing_lines(TAP);
        assert_eq!(lines, ["not ok 9 - the egress list has the k6 hosts", "error: 'expected github.com in team/EGRESS'"]);
        assert!(lines.iter().all(|l| !l.contains("duration") && !l.starts_with("ok") && !l.contains("---")));
    }

    #[test]
    fn a_finding_from_the_harness_shows_the_command_and_its_exit_code() {
        let findings = format!("The harness ran `team/checks.sh` on your branch and it failed:\n```\nexit code 1\n{TAP}```\nMake it pass.");
        let lines = failing_lines(&findings);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0], "not ok 9 - the egress list has the k6 hosts");
        assert_eq!(lines[2], "`team/checks.sh` exited with code 1");
        assert!(lines.iter().all(|l| !l.contains("```") && !l.contains("Make it pass")));
    }

    #[test]
    fn cargo_output_shows_failed_tests_and_the_panic_without_the_passing_tests() {
        let log = "running 3 tests\ntest a::passes ... ok\ntest b::adds_two ... FAILED\ntest c::passes_too ... ok\n\nfailures:\n\n---- b::adds_two stdout ----\nthread 'b::adds_two' panicked at src/b.rs:12:9:\nassertion `left == right` failed\n  left: 3\n right: 4\n\nfailures:\n    b::adds_two\n\ntest result: FAILED. 2 passed; 1 failed; 0 ignored\nerror: test failed, to rerun pass `--lib`\n";
        let lines = failing_lines(log);
        assert_eq!(lines[0], "test b::adds_two ... FAILED");
        assert!(lines.contains(&"thread 'b::adds_two' panicked at src/b.rs:12:9:".to_string()));
        assert!(lines.contains(&"error: test failed, to rerun pass `--lib`".to_string()));
        assert!(lines.len() <= MAX_FAILED && lines.iter().all(|l| !l.ends_with("... ok")));
    }

    #[test]
    fn a_compile_error_shows_the_error_lines() {
        let log = "   Compiling shop v0.1.0\nerror[E0425]: cannot find value `x` in this scope\n --> src/main.rs:3:5\nerror: could not compile `shop` (bin \"shop\") due to 1 previous error\n";
        assert_eq!(failing_lines(log), ["error[E0425]: cannot find value `x` in this scope", "error: could not compile `shop` (bin \"shop\") due to 1 previous error"]);
    }

    #[test]
    fn jest_output_shows_the_failing_suite_and_test_names() {
        let log = "\u{1b}[31mFAIL\u{1b}[39m src/cart.test.js\n  ✓ adds an item (3 ms)\n  ✕ removes an item (12 ms)\n\n  ● cart › removes an item\n\n    expect(received).toBe(expected)\n\n    at Object.<anonymous> (src/cart.test.js:20:5)\n\nTests:       1 failed, 1 passed, 2 total\nnpm ERR! Test failed.  See above for more details.\n";
        let lines = failing_lines(log);
        assert_eq!(lines, ["FAIL src/cart.test.js", "✕ removes an item", "● cart › removes an item", "Tests:       1 failed, 1 passed, 2 total", "npm ERR! Test failed.  See above for more details."]);
    }

    #[test]
    fn plain_shell_output_shows_the_error_line_and_the_exit_code() {
        let log = "+ ./build.sh\nbuilding...\n./build.sh: line 7: k6: command not found\ncurl: (56) The requested URL returned error: 403\nexit status 127\n";
        let lines = failing_lines(&format!("The harness ran `team/checks.sh` on your branch and it failed:\n{log}"));
        assert_eq!(lines, ["./build.sh: line 7: k6: command not found", "`team/checks.sh` exited with code 127"]);
    }

    #[test]
    fn no_more_than_five_lines_and_repeated_lines_count_once() {
        let log: String = (1..=12).map(|n| format!("not ok {n} - test {n}\nnot ok {n} - test {n}\n")).collect();
        let lines = failing_lines(&log);
        assert_eq!(lines.len(), MAX_FAILED);
        assert_eq!(lines[0], "not ok 1 - test 1");
        assert_eq!(lines[4], "not ok 5 - test 5");
        // The exit code keeps its place when the list is full.
        let with_exit = failing_lines(&format!("The harness ran `make test` on your branch and it failed:\nexit code 2\n{log}"));
        assert_eq!(with_exit.len(), MAX_FAILED);
        assert_eq!(with_exit[4], "`make test` exited with code 2");
        assert_eq!(with_exit[3], "not ok 4 - test 4");
    }

    #[test]
    fn a_long_line_is_cut() {
        let line = format!("error: {}", "x".repeat(400));
        assert_eq!(failing_lines(&line)[0].chars().count(), LINE);
    }

    #[test]
    fn an_unknown_or_empty_log_falls_back_to_the_last_three_lines_with_text() {
        let log = "one\n\ntwo\nthree\n\nfour\nfive\n";
        assert_eq!(failing_lines(log), ["three", "four", "five"]);
        assert_eq!(failing_lines("only\n"), ["only"]);
        assert!(failing_lines("").is_empty() && failing_lines("\n  \n```\n```\n").is_empty());
        // Code fences and the closing instruction are not text.
        assert_eq!(failing_lines("```\nalpha\nbeta\n```\nMake it pass."), ["alpha", "beta"]);
    }

    #[test]
    fn the_question_for_a_failing_task_asks_the_decision_first() {
        let findings = format!("The harness ran `team/checks.sh` on your branch and it failed:\n```\nexit code 1\n{TAP}```\nMake it pass.");
        let q = fix_question(119, 4, &findings, &[]);
        assert_eq!(q.decision, "Task #119 keeps failing its checks (4 tries). How should the team go on?");
        assert!(q.why.starts_with("The team could not fix it in 4 tries."));
        assert_eq!(q.failed.len(), 3);
        assert_eq!(q.choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Try again"]);
        assert_eq!(q.recommend.as_ref().unwrap().0, "Try again");
        assert!(!q.choices.iter().any(|c| c.label.starts_with("Allow")), "no host is known, so no choice to allow one");
    }

    #[test]
    fn a_refused_host_adds_the_choice_to_allow_it_and_makes_it_the_recommended_first_choice() {
        let q = fix_question(119, 4, "k6 download failed", &["dl.k6.io".to_string(), "other.com".to_string()]);
        assert_eq!(q.choices[0].label, "Allow `dl.k6.io`");
        assert_eq!(q.choices[1].label, "Try again");
        assert_eq!(q.recommend.as_ref().unwrap().0, "Allow `dl.k6.io`");
        assert!(q.why.contains("`dl.k6.io`") && q.why.contains("only you can allow a host"));
        assert!(!q.stored().contains("other.com"));
        let s = parse(&q.stored());
        assert_eq!(s.options[0].0, "Allow `dl.k6.io`");
        assert_eq!(s.recommended.as_deref(), Some("Allow `dl.k6.io`"));
    }

    #[test]
    fn the_kind_of_failure_is_named_in_the_decision() {
        let d = |f: &str| fix_question(5, 3, f, &[]).decision;
        assert!(d("The secret scan found credentials in: a.env.").contains("failing the secret scan"));
        assert!(d("The reviewer asked for changes:\nrename it").contains("failing its review"));
        assert!(d("something else").contains("failing its checks or reviews"));
    }

    #[test]
    fn a_stored_question_is_read_back_into_its_parts() {
        let q = fix_question(7, 3, "not ok 1 - login works\nnot ok 2 - logout works", &[]);
        let s = parse(&q.stored());
        assert_eq!(s.decision, q.decision);
        assert_eq!(s.why.as_deref(), Some(q.why.as_str()));
        assert_eq!(s.failed, ["not ok 1 - login works", "not ok 2 - logout works"]);
        assert_eq!(s.options.len(), 1);
        assert_eq!(s.recommended.as_deref(), Some("Try again"));
        // The same text still reads as numbered options for the keys and for "option 1".
        assert!(q.stored().lines().any(|l| l.starts_with("1. Try again: ")));
    }

    #[test]
    fn an_older_question_with_only_text_shows_as_the_decision() {
        let s = parse("`jazari/task-96` failed its checks or reviews 4 times. Latest: boom");
        assert_eq!(s.decision, "`jazari/task-96` failed its checks or reviews 4 times. Latest: boom");
        assert!(s.why.is_none() && s.failed.is_empty() && s.options.is_empty());
        let w = parse("Which provider?\n1. Stripe: cheap\n2. Paddle: tax included\nRecommended: Paddle");
        assert_eq!(w.decision, "Which provider?");
        assert_eq!(w.options, [("Stripe".to_string(), "cheap".to_string()), ("Paddle".to_string(), "tax included".to_string())]);
    }

    #[test]
    fn a_worker_question_keeps_its_options_and_puts_the_recommended_one_first() {
        let ask = Ask {
            question: "Which SMS provider?".into(),
            why: "Users get a code.\nBy SMS.".into(),
            options: vec![Choice { label: "Twilio".into(), effect: "costs more".into() }, Choice { label: "MessageBird".into(), effect: "costs less".into() }],
            recommend: Some(("MessageBird".into(), "most users are in Europe".into())),
            hard_line: false,
            questions: Vec::new(),
        };
        let q = Question::from_worker(&ask);
        assert_eq!(q.stored(), "Which SMS provider?\nWhy: Users get a code. By SMS.\n1. MessageBird: costs less\n2. Twilio: costs more\nRecommended: MessageBird");
        let card = q.card("❓", 12, "Task: Login", "tap a button".into());
        assert_eq!(card.title, "Which SMS provider?");
        assert_eq!(card.choices[0].label, "MessageBird");
        assert_eq!(card.buttons()[0].1, "/answer 12 MessageBird");
    }

    #[test]
    fn the_card_has_the_decision_the_reason_what_failed_the_choices_and_the_reply_but_no_log() {
        let findings = format!("The harness ran `team/checks.sh` on your branch and it failed:\n```\nexit code 1\n{TAP}```\nMake it pass.");
        let card = fix_question(119, 4, &findings, &[]).card("❓", 119, "", "tap a button, or /answer 119 <hint>".into());
        let text = card.text();
        assert!(text.starts_with("❓ Task #119 keeps failing its checks (4 tries). How should the team go on?\nWhy: The team could not fix it in 4 tries."), "{text}");
        assert!(text.contains("What failed:\n- not ok 9 - the egress list has the k6 hosts"), "{text}");
        assert!(text.contains("Options:\n  1. Try again (recommended): ") && text.contains("Why recommended: A hint helps"), "{text}");
        assert!(text.contains("Reply: tap a button, or /answer 119 <hint>"), "{text}");
        assert!(!text.contains("duration_ms") && !text.contains("Subtest") && !text.contains("```"), "{text}");
        assert!(text.lines().count() <= 16, "{text}");
    }

    #[test]
    fn a_long_decision_moves_from_the_card_title_into_its_text() {
        let q = Question { decision: "Which of these very different ways should the team take to move the whole login flow to the new identity provider, and when?".repeat(2), ..Default::default() };
        let card = q.card("❓", 3, "", String::new());
        assert!(card.title.chars().count() <= TITLE && card.lead.starts_with("Which of these"));
        assert_eq!(card.title, "Task #3 needs your decision", "a long question is never cut in the title");
        assert_eq!(Question { decision: "Short?".into(), ..Default::default() }.card("❓", 3, "Task: Login", String::new()).lead, "Task: Login");
    }

    #[test]
    fn an_approval_says_what_happens_why_and_how_to_decide() {
        let a = approval("deploy: v1 to fly.io", "The build passed and the release is tagged.\nSecond line.");
        assert_eq!(a.decision, "The team wants to deploy: v1 to fly.io. Approve it?");
        assert_eq!(a.why, "The build passed and the release is tagged.");
        assert!(a.effect.contains("approve (y)") && a.effect.contains("deny (n)"));
        let card = a.card(7, "deploy: v1 to fly.io");
        assert_eq!(card.title, a.decision);
        assert_eq!(card.buttons().iter().map(|b| b.1.as_str()).collect::<Vec<_>>(), ["/approve 7", "/deny 7", "/discuss #7"]);
        assert_eq!(approval("something odd", "").decision, "The team asks for your approval: something odd. Approve it?");
        assert!(approval("spend: 20 USD", "").why.is_empty());
    }

    #[test]
    fn every_part_of_a_question_is_stored_and_read_back_the_same() {
        let q = Question {
            decision: "Task #87 needs your answers to 2 questions in team/FOUNDER-QUESTIONS.md.".into(),
            why: "The plan has open points.".into(),
            file: Some("team/FOUNDER-QUESTIONS.md".into()),
            questions: vec!["Which payment provider?".into(), "Which countries first?".into()],
            ..Default::default()
        };
        assert_eq!(Question::parse(&q.stored()), q);
        let dep = Question { decision: "Task #9 waits for other work: #4 is not merged.".into(), waits_for: Some("#4 is not merged".into()), choices: vec![Choice { label: "Try again".into(), effect: "now".into() }], ..Default::default() };
        assert_eq!(Question::parse(&dep.stored()), dep);
        let mut asked = fix_question(7, 3, "not ok 1 - login", &["dl.k6.io".to_string()]);
        let read = Question::parse(&asked.stored());
        asked.recommend = asked.recommend.map(|(l, _)| (l, String::new()));
        assert_eq!(read, asked, "only the reason of the recommendation is not stored");
    }

    #[test]
    fn a_report_that_waits_for_work_not_on_main_is_a_dependency_with_no_question() {
        let report = "I made no changes, because M1 tasks 3, 5 and 7 are not on main yet. The branch is clean.";
        assert_eq!(dependency(report).as_deref(), Some("M1 tasks 3, 5 and 7 are not on main yet"));
        let w = Wait::of(259, Some(report), None, "").unwrap();
        assert_eq!(w.kind, Kind::Dependency);
        assert!(!w.needs_founder());
        assert_eq!(w.line, "waiting for other work: M1 tasks 3, 5 and 7 are not on main yet");
        assert_eq!(Wait::of(12, Some("Blocked by #9: the API client is not merged."), None, "").unwrap().line, "waiting for #9");
        // A question, or a question with options, is never a dependency.
        assert_eq!(dependency("Should I wait until #9 is merged?"), None);
        assert_eq!(Wait::of(3, Some("Wait for #9?\n1. Wait: later\n2. Stub it: now"), None, "").unwrap().kind, Kind::Question);
        assert_eq!(dependency("The login test fails."), None);
    }

    #[test]
    fn a_report_is_a_dependency_only_when_it_names_the_work_and_asks_for_nothing() {
        let silenced = "CI fails, so the branch is not merged. I need the Stripe API key.";
        assert_eq!(dependency(silenced), None);
        assert_eq!(Wait::of(4, Some(silenced), None, "").map(|w| (w.kind, w.needs_founder())), Some((Kind::Question, true)));
        let both = "I made no changes, because #12 is not merged yet. Please give me access to the staging database.";
        assert_eq!(dependency(both), None, "a dependency and a need: the need goes to the founder");
        assert_eq!(dependency("#12 is not merged yet. Which API should I use"), None, "\"which\" asks too");
        assert_eq!(dependency("The login branch is not merged yet."), None, "no number names the work");
        let real = "I made no changes, because M1 tasks 3, 5 and 7 are not on main yet.";
        assert_eq!(dependency(real).as_deref(), Some("M1 tasks 3, 5 and 7 are not on main yet"));
        assert_eq!(work_refs("M1 tasks 3, 5 and 7 are not on main yet"), Vec::<i64>::new(), "a milestone's numbers are the plan's");
        assert_eq!(work_refs("tasks 3, 5 and 7 and #12 are not merged"), [3, 5, 7, 12]);
    }

    #[test]
    fn a_report_that_names_a_questions_file_asks_the_founder_to_answer_it() {
        let w = Wait::of(87, Some("Waiting for the founder's answers to Q1-Q5 in `team/FOUNDER-QUESTIONS.md`."), None, "").unwrap();
        assert_eq!((w.kind, w.needs_founder()), (Kind::FounderFile, true));
        assert_eq!(w.line, "asks you to answer Q1–Q5 in team/FOUNDER-QUESTIONS.md");
        assert_eq!(w.q.decision, "Task #87 needs your answers to the questions in team/FOUNDER-QUESTIONS.md.");
        let listed = Question { decision: "Task #87 needs your answers to 2 questions in team/FOUNDER-QUESTIONS.md.".into(), file: Some("team/FOUNDER-QUESTIONS.md".into()), questions: vec!["Price?".into(), "Logo?".into()], ..Default::default() };
        let w = Wait::of(87, Some(&listed.stored()), None, "").unwrap();
        assert_eq!((w.kind, w.line.as_str(), w.q.questions.len()), (Kind::FounderFile, "asks you to answer 2 questions in team/FOUNDER-QUESTIONS.md", 2));
        let text = listed.card("📝", 87, "Task #87: Plan", "/answer 87 Q1: <answer>".into()).text();
        assert!(text.contains("Questions:\nQ1. Price?\nQ2. Logo?") && text.contains("reply to this message with plain text"), "{text}");
        assert_eq!(founder_file("see docs/README.md"), None, "a Markdown file is a questions file only by its name or with Q1");
        assert_eq!(founder_file("answer Q1 and Q2 in notes/open.md.").as_deref(), Some("notes/open.md"));
    }

    #[test]
    fn the_questions_of_a_founder_file_are_read_from_its_markdown() {
        let md = "# Founder questions\n\n## Q1. Which payment provider?\nStripe or Paddle.\n\n- **Q2:** Which countries first?\nQ3) Do we need a logo?\n## Q4\n\nWhat is the launch date?\nQ2: repeated\n";
        assert_eq!(file_questions(md), ["Which payment provider?", "Which countries first?", "Do we need a logo?", "What is the launch date?"]);
        assert!(file_questions("no questions here").is_empty());
        let many: String = (1..=12).map(|n| format!("Q{n}. question {n}\n")).collect();
        assert_eq!(file_questions(&many).len(), MAX_FILE_QUESTIONS);
    }

    #[test]
    fn a_line_puts_the_question_first_and_never_shows_a_bare_report() {
        assert_eq!(headline("Task #275 failed 3 times in a row, and jazari stopped retrying it. How should the team go on?", 275), "How should the team go on? It failed 3 times in a row, and jazari stopped retrying it.");
        assert_eq!(headline("Which SMS provider?", 4), "Which SMS provider?");
        let w = Wait::of(259, Some("I made no changes and the build is green."), None, "").unwrap();
        assert_eq!(w.kind, Kind::Question);
        assert_eq!(w.line, "asks: How should the team go on? The worker asked no clear question.");
        assert_eq!(w.q.why, "The worker said: I made no changes and the build is green.");
        let a = Wait::of(9, None, Some("deploy: v1 to fly.io"), "Tests pass.").unwrap();
        assert_eq!((a.kind, a.line.as_str()), (Kind::Approval, "waits for your approval: deploy: v1 to fly.io"));
        assert_eq!(a.q.choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Approve", "Deny"]);
        assert!(Wait::of(1, None, None, "").is_none());
    }

    /// Question Q3 of a questions file, with the full text that a stored question loses.
    pub(crate) const Q3_LONG: &str = "Which list of production hosts should the load test run against when it runs for real, given that the staging hosts mirror only part of production, the CDN edge nodes rate-limit any single source above 500 requests a second, and two of the payment hosts are run by a partner who must agree in writing before any load reaches them? The test can start with a short list and grow later, but each host that joins later needs its own warm-up run and its own entry in team/EGRESS.";

    pub(crate) fn q3_file() -> String {
        format!(
            "# Founder questions\n\n## Q1. Which load tool?\nk6.\n\n## Q2. How long should a run take?\n\n## Q3. Production list\n\n{}\n\nOptions:\n\n1. **Only the web hosts on the short list, without the payment hosts and without the CDN edge nodes**: The load test runs against the 4 web hosts only. Nobody outside the team needs to agree, and the test can start this week.\n   The payment hosts and the CDN join later, each with its own warm-up run.\n2. **All production hosts, after the partner agrees in writing to the load on the payment hosts**: The test waits until the partner's written agreement is in the repo, then covers every host.\n\nRecommended: Only the web hosts on the short list, without the payment hosts and without the CDN edge nodes\n\n## Q4. Who watches the dashboards?\n",
            Q3_LONG
        )
    }

    /// The question as the worker's answer stores it: the question cut at 400 characters, each
    /// label at 80 and each effect at the worker's limit for option text.
    pub(crate) fn q3_stored() -> String {
        let file = q3_file();
        let opts = sections(&file).into_iter().find(|s| s.n == 3).unwrap().lines;
        let item = |i: usize| split_option(&item_text(&opts, opts.iter().position(|l| l.starts_with(&format!("{i}. "))).unwrap(), &[]), "x…");
        let (l1, e1) = item(1);
        let (l2, e2) = item(2);
        let ask = Ask {
            question: cut(&format!("Q3 (production list): {Q3_LONG}"), 400),
            why: "The answer decides which hosts get load.".into(),
            options: vec![Choice { label: cut(&l1, 80), effect: cut(&e1, super::super::worker::OPTION_TEXT) }, Choice { label: cut(&l2, 80), effect: cut(&e2, super::super::worker::OPTION_TEXT) }],
            recommend: Some((cut(&l1, 80), "nobody outside the team must agree".into())),
            hard_line: false,
            questions: Vec::new(),
        };
        Question::from_worker(&ask).stored()
    }

    #[test]
    fn a_question_cut_short_in_the_store_is_made_whole_from_its_questions_file() {
        let stored = q3_stored();
        assert!(is_cut(&stored) && stored.len() > 700, "{stored}");
        let full = complete(&stored, &q3_file()).expect("the file holds the question");
        assert!(!full.contains('…'), "nothing cut is left:\n{full}");
        let q = Question::parse(&full);
        assert_eq!(q.decision, format!("Production list: {Q3_LONG}"));
        assert_eq!(q.why, "The answer decides which hosts get load.", "a reason that was not cut stays");
        assert_eq!(q.choices[0].label, "Only the web hosts on the short list, without the payment hosts and without the CDN edge nodes");
        assert_eq!(q.choices[0].effect, "The load test runs against the 4 web hosts only. Nobody outside the team needs to agree, and the test can start this week. The payment hosts and the CDN join later, each with its own warm-up run.");
        assert_eq!(q.choices[1].label, "All production hosts, after the partner agrees in writing to the load on the payment hosts");
        assert!(q.choices[1].effect.starts_with("The test waits until the partner's written agreement"));
        assert_eq!(q.recommend.map(|r| r.0), Some(q.choices[0].label.clone()), "the recommendation follows its option");
        // The card and the box read the whole text.
        let card = Question::parse(&full).card("❓", 87, "Task #87: Production list", String::new()).text();
        assert!(card.contains("own entry in team/EGRESS.") && card.contains("each with its own warm-up run.") && !card.contains('…'), "{card}");
        let w = Wait::of(87, Some(&full), None, "").unwrap();
        assert_eq!(w.kind, Kind::Question);
        assert!(!w.line.contains('…'));
    }

    #[test]
    fn a_question_that_was_not_cut_or_is_not_in_the_file_stays_as_it_is() {
        assert_eq!(complete("Which provider?\n1. Stripe: cheap\nRecommended: Stripe", &q3_file()), None);
        assert_eq!(complete("Which colour should the logo have, given the brand guide and the…", &q3_file()), None, "no section starts like it");
        // The Qn that the question names finds it when its start is worded differently.
        let named = "About Q3: the production list for the real load test, which needs your choice before the team can…\n1. Only the web hosts on the short list, without the payment hosts and without…: The load test runs…";
        let q = Question::parse(&complete(named, &q3_file()).unwrap());
        assert_eq!(q.decision, format!("Production list: {Q3_LONG}"));
        assert!(q.choices[0].effect.ends_with("each with its own warm-up run."));
        assert_eq!(questions_file(&["no file here", "see team/FOUNDER-QUESTIONS.md"]), "team/FOUNDER-QUESTIONS.md");
        assert_eq!(questions_file(&["nothing"]), QUESTIONS_FILE);
    }
}
