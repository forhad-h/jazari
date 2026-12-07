//! The answer shape. Code renders every answer of the chat engine from the same fields, in the
//! dashboard and in Telegram, and the model can't change the shape:
//!
//! ```text
//! #119 is blocked: its branch is behind main, so main's newer checks fail on it.
//! Cause:
//! 1. The checks of main have 2 new stages.
//! Done:
//! - Updated jazari/task-96 from main (no conflicts).
//! Waiting for your answer:
//! 1. Cancel #104? It repeats #97. (yes/no)
//! ```
//!
//! "Done" lists only the results of actions that ran ([`Answer::ran`]). The model's JSON has no
//! field for it, so an injected "I already fixed it" can't appear there.

use crate::request::Args;
use serde_json::{Value, json};

/// The longest first line.
pub const STATE_CHARS: usize = 160;
const CAUSES: usize = 6;
const ASKS: usize = 5;

/// An action that the model proposes. It is data: nothing runs it here.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub action: String,
    pub args: Args,
    pub why: String,
}

/// A numbered question to the founder, with the action that a yes runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub question: String,
    pub propose: Proposal,
}

/// An action that ran, and its result.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub action: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The state or the answer, in one line.
    pub state: String,
    pub cause: Vec<String>,
    done: Vec<Done>,
    pub asks: Vec<Ask>,
    pub more: Option<String>,
    /// Why the reading stopped before the model was done, such as "the round limit".
    pub stopped: Option<String>,
    /// The model that answered; None when code answered alone.
    pub model: Option<String>,
    /// Proposals that code refused, with why, for the audit record.
    pub dropped: Vec<String>,
    /// The tokens that the question used, as they count in the caps.
    pub tokens: i64,
}

/// The JSON schema of the final answer. `actions`: the actions that the model may propose here.
pub fn schema(actions: &[&str]) -> Value {
    let propose = if actions.is_empty() {
        json!({"type": "null"})
    } else {
        json!({"type": "object", "properties": {
            "action": {"type": "string", "enum": actions},
            "args": {"type": "object", "additionalProperties": {"type": ["string", "integer", "boolean"]}},
            "why": {"type": "string"}
        }, "required": ["action", "args", "why"], "additionalProperties": false})
    };
    json!({"type": "object", "properties": {
        "state": {"type": "string"},
        "cause": {"type": "array", "maxItems": CAUSES, "items": {"type": "string"}},
        "asks": {"type": "array", "maxItems": ASKS, "items": {"type": "object", "properties": {
            "question": {"type": "string"},
            "propose": propose
        }, "required": ["question", "propose"], "additionalProperties": false}},
        "more": {"type": ["string", "null"]}
    }, "required": ["state", "cause", "asks", "more"], "additionalProperties": false})
}

fn one_line(text: &str, max: usize) -> String {
    crate::hook::truncate(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

impl Answer {
    /// An answer that code wrote, with no model.
    pub fn code(state: &str) -> Answer {
        Answer { state: one_line(state, STATE_CHARS), ..Default::default() }
    }

    /// Reads the model's final answer. A proposal of an action that is not in `actions` is
    /// dropped with its ask, and kept in `dropped`.
    pub fn from_model(v: &Value, actions: &[&str]) -> Answer {
        let text = |v: &Value| v.as_str().map(str::trim).unwrap_or_default().to_string();
        let mut a = Answer { state: one_line(&text(&v["state"]), STATE_CHARS), ..Default::default() };
        if a.state.is_empty() {
            a.state = "The model gave no answer.".into();
        }
        a.cause = v["cause"].as_array().into_iter().flatten().map(|c| one_line(&text(c), 300)).filter(|c| !c.is_empty()).take(CAUSES).collect();
        for ask in v["asks"].as_array().into_iter().flatten().take(ASKS) {
            let question = one_line(&text(&ask["question"]), 240);
            let p = &ask["propose"];
            let action = text(&p["action"]);
            if question.is_empty() || !actions.contains(&action.as_str()) {
                a.dropped.push(format!("{}: {question}", if action.is_empty() { "no action" } else { &action }));
                continue;
            }
            let mut args = Args::new();
            for (k, v) in p["args"].as_object().into_iter().flatten() {
                let value = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => continue,
                };
                args.insert(k.clone(), value);
            }
            a.asks.push(Ask { question, propose: Proposal { action, args, why: one_line(&text(&p["why"]), 300) } });
        }
        a.more = v["more"].as_str().map(str::trim).filter(|m| !m.is_empty()).map(|m| crate::hook::truncate(m, 1_500));
        a
    }

    /// Records an action that ran. Only code calls it, with the action's own result.
    pub fn ran(&mut self, action: &str, result: &str) {
        self.done.push(Done { action: action.into(), text: one_line(result, 300) });
    }

    #[cfg(test)]
    pub fn done(&self) -> &[Done] {
        &self.done
    }

    pub fn render(&self) -> String {
        let mut out = vec![self.state.clone()];
        if let Some(why) = &self.stopped {
            out.push(format!("(I stopped reading at {why}, so this answer may miss something.)"));
        }
        if !self.cause.is_empty() {
            out.push("Cause:".into());
            out.extend(self.cause.iter().enumerate().map(|(i, c)| format!("{}. {c}", i + 1)));
        }
        if !self.done.is_empty() {
            out.push("Done:".into());
            out.extend(self.done.iter().map(|d| format!("- {}", d.text)));
        }
        if !self.asks.is_empty() {
            out.push("Waiting for your answer:".into());
            for (i, a) in self.asks.iter().enumerate() {
                out.push(format!("{}. {} (yes/no)", i + 1, a.question.trim_end_matches(" (yes/no)")));
                out.extend(crate::request::registry::runs(&a.propose.action, &a.propose.args));
                // Free text that the action would send shows in full before the yes.
                for key in ["text", "idea", "reply"] {
                    if let Some(t) = a.propose.args.get(key).filter(|t| !t.trim().is_empty()) {
                        out.push(format!("   The text: \"{}\"", t.trim()));
                    }
                }
            }
        }
        if let Some(m) = &self.more {
            out.push(m.clone());
        }
        out.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_renders_in_the_fixed_shape() {
        let v = json!({
            "state": "#119 is blocked: its branch is behind main, so main's newer checks fail on it.",
            "cause": ["The checks of main have 2 new stages.", "jazari/task-96 was made before these stages existed."],
            "asks": [
                {"question": "Cancel #104 and #98? They repeat #97.", "propose": {"action": "cancel", "args": {"task": 104}, "why": "duplicate"}},
                {"question": "Answer #7?", "propose": {"action": "answer", "args": {"task": "7", "text": "Use Stripe."}, "why": "it waits"}}
            ],
            "more": null
        });
        let mut a = Answer::from_model(&v, &["cancel", "answer"]);
        a.ran("branch.update", "Updated jazari/task-96 from main (no conflicts).");
        assert_eq!(
            a.render(),
            "#119 is blocked: its branch is behind main, so main's newer checks fail on it.\n\
             Cause:\n1. The checks of main have 2 new stages.\n2. jazari/task-96 was made before these stages existed.\n\
             Done:\n- Updated jazari/task-96 from main (no conflicts).\n\
             Waiting for your answer:\n1. Cancel #104 and #98? They repeat #97. (yes/no)\n   A yes runs: cancel task #104 (same as /cancel 104)\n\
             2. Answer #7? (yes/no)\n   A yes runs: answer task #7 (same as /answer 7)\n   The text: \"Use Stripe.\""
        );
        assert_eq!(a.asks[0].propose.args.get("task").map(String::as_str), Some("104"), "numbers come back as text");
    }

    #[test]
    fn done_lists_only_actions_that_ran() {
        // The model's JSON can claim work: it never reaches "Done".
        let v = json!({"state": "Fixed.", "cause": [], "did": ["I already fixed #119 and merged it."], "done": ["merged"], "asks": [], "more": null});
        let a = Answer::from_model(&v, &[]);
        assert!(a.done().is_empty());
        let text = a.render();
        assert_eq!(text, "Fixed.", "empty parts are left out");
        assert!(!text.contains("Done:") && !text.contains("merged"));
    }

    #[test]
    fn a_proposal_outside_the_list_is_dropped() {
        let v = json!({"state": "s", "cause": [], "asks": [
            {"question": "Approve #5?", "propose": {"action": "approve", "args": {"task": 5}, "why": "x"}},
            {"question": "Pause?", "propose": {"action": "pause", "args": {}, "why": "x"}}
        ], "more": null});
        let a = Answer::from_model(&v, &["pause"]);
        assert_eq!(a.asks.len(), 1);
        assert_eq!(a.dropped, vec!["approve: Approve #5?".to_string()]);
    }

    #[test]
    fn the_first_line_is_one_line_of_at_most_160_characters() {
        let a = Answer::from_model(&json!({"state": format!("line one\nline two {}", "x".repeat(400))}), &[]);
        assert!(a.state.chars().count() <= STATE_CHARS && !a.state.contains('\n'));
        assert_eq!(Answer::from_model(&json!({}), &[]).state, "The model gave no answer.");
    }

    #[test]
    fn the_schema_lists_only_the_allowed_actions() {
        let s = schema(&["pause", "resume"]);
        assert_eq!(s["properties"]["asks"]["items"]["properties"]["propose"]["properties"]["action"]["enum"], json!(["pause", "resume"]));
        assert_eq!(schema(&[])["properties"]["asks"]["items"]["properties"]["propose"], json!({"type": "null"}));
    }
}
