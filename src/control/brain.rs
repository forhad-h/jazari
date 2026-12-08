//! The model behind the chat engine. One round is one model call that answers with JSON: tool
//! calls, or the final answer. [`Claude`] makes the call with `claude -p` and no tools
//! (`llm.rs`). Tests use [`Scripted`], so no test calls `claude -p`.

use crate::jazari::llm::{self, Usage};
use serde_json::Value;
use std::time::Duration;

/// How long one round may take.
pub const ROUND_SECS: u64 = 120;

/// What one round asks.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    pub model: &'a str,
    pub effort: &'a str,
    pub system: &'a str,
    pub input: &'a str,
    pub schema: &'a str,
}

/// The model's JSON answer to one round, and the tokens that it used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Round {
    pub reply: Value,
    pub usage: Usage,
}

/// Makes one round. `Send + Sync`, because the engine runs on a thread.
pub trait Brain: Send + Sync {
    fn round(&self, call: &Call) -> anyhow::Result<Round>;
}

/// The real model: one `claude -p` call with no tools, recorded with the kind `control`, so the
/// chat counts in jazari's token caps.
pub struct Claude;

impl Brain for Claude {
    fn round(&self, c: &Call) -> anyhow::Result<Round> {
        let ask = llm::Ask { kind: llm::CONTROL, system: c.system, prompt: c.input, schema: c.schema, model: c.model, effort: c.effort, timeout: Duration::from_secs(ROUND_SECS) };
        let (reply, usage) = llm::claude_with_usage(&ask)?;
        Ok(Round { reply, usage })
    }
}

/// A round that [`Scripted`] saw.
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct Seen {
    pub model: String,
    pub effort: String,
    pub input: String,
    pub schema: String,
}

/// A fake model: each round takes the next scripted reply and records what it was asked.
#[cfg(test)]
#[derive(Default)]
pub struct Scripted {
    replies: std::sync::Mutex<std::collections::VecDeque<anyhow::Result<Round>>>,
    pub seen: std::sync::Mutex<Vec<Seen>>,
}

#[cfg(test)]
impl Scripted {
    /// Replies that each count `tokens` input tokens and 100 output tokens.
    pub fn new(replies: Vec<Value>, tokens: i64) -> Self {
        let s = Scripted::default();
        for r in replies {
            s.push(Ok(Round { reply: r, usage: Usage { input: tokens, output: 100, ..Default::default() } }));
        }
        s
    }

    pub fn push(&self, r: anyhow::Result<Round>) {
        self.replies.lock().unwrap().push_back(r);
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl Brain for Scripted {
    fn round(&self, c: &Call) -> anyhow::Result<Round> {
        self.seen.lock().unwrap().push(Seen { model: c.model.into(), effort: c.effort.into(), input: c.input.into(), schema: c.schema.into() });
        self.replies.lock().unwrap().pop_front().unwrap_or_else(|| Err(anyhow::anyhow!("the script has no more replies")))
    }
}
