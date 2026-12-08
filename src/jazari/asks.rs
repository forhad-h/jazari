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
        Question { decision: ask.question.clone(), why: flat(&ask.why), failed: Vec::new(), choices, recommend: ask.recommend.clone() }
    }

    /// The question as stored with the task. A reply such as "option 2" is read from it later.
    pub fn stored(&self) -> String {
        let mut q = self.decision.clone();
        if !self.why.trim().is_empty() {
            q += &format!("\nWhy: {}", flat(&self.why));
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
        if !self.failed.is_empty() {
            lead.push(format!("What failed:\n{}", self.failed.iter().map(|l| format!("- {}", flat(l))).collect::<Vec<_>>().join("\n")));
        }
        // The task's name goes last, or alone when the card has nothing else to show.
        let named = !lead.is_empty();
        if !named && !context.is_empty() {
            lead.push(context.to_string());
        }
        let card = Card::new(icon, cut(&decision, TITLE), lead.join("\n\n")).choices(self.choices.clone(), self.recommend.clone()).task(task).question(self.stored()).reply(reply);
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
        },
        None => Question {
            decision,
            why: format!("The team could not fix it in {tries} tries. It needs your hint or your decision."),
            failed: failing_lines(findings),
            choices: vec![try_again],
            recommend: Some(("Try again".into(), "A hint helps the team more than a plain retry.".into())),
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

#[cfg(test)]
mod tests {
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
        assert!(text.contains("Options:\n  1. Try again: ") && text.contains("Recommended: 1. Try again"), "{text}");
        assert!(text.contains("Reply: tap a button, or /answer 119 <hint>"), "{text}");
        assert!(!text.contains("duration_ms") && !text.contains("Subtest") && !text.contains("```"), "{text}");
        assert!(text.lines().count() <= 16, "{text}");
    }

    #[test]
    fn a_long_decision_moves_from_the_card_title_into_its_text() {
        let q = Question { decision: "Which of these very different ways should the team take to move the whole login flow to the new identity provider, and when?".repeat(2), ..Default::default() };
        let card = q.card("❓", 3, "", String::new());
        assert!(card.title.chars().count() <= TITLE && card.lead.starts_with("Which of these"));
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
}
