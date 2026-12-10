//! Turns hook events into per-session state.

use crate::model::{Event, EventKind, IdleCause, MessageState, Session, Status, Subagent};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

/// A prompt this soon after a stop at the usage limit is the prompt that the stop's note came with.
pub(crate) const PROMPT_SLACK_SECS: f64 = 5.0;

/// A plan for after the usage reset, or what became of the stop.
fn after_reset(session: &mut Session, ev: &Value, event: &str, stop: crate::usage_guard::LimitStop, ts: f64) {
    if event == crate::after_reset::PLAN_EVENT {
        session.limit_plan = crate::after_reset::Plan::from_event(ev, stop.at).filter(|p| p.stop.same_window(&stop));
        return;
    }
    // Only the stop it names: a newer stop waits for its own reset.
    if crate::usage_guard::LimitStop::from_event(ev, ts).is_some_and(|done| done.same_window(&stop)) {
        session.limit_stop = None;
        session.limit_plan = None;
        session.limit_resumed = crate::after_reset::Done::from_event(ev, stop);
    }
}

/// Whether the usage limit ended the main agent's turn: Claude Code's `StopFailure` with the error
/// `rate_limit`.
fn limit_end(ev: &Value) -> bool {
    ev["hook_event_name"] == "StopFailure" && ev["error"] == "rate_limit" && ev.get("agent_id").is_none()
}

pub fn apply(sessions: &mut HashMap<String, Session>, ev: &Value) {
    let s = |k: &str| ev.get(k).and_then(Value::as_str);
    let (Some(id), Some(event)) = (s("session_id"), s("hook_event_name")) else { return };
    let ts = ev["ts"].as_f64().unwrap_or_else(crate::now);
    let known = sessions.contains_key(id);
    let session = sessions.entry(id.to_string()).or_insert_with(|| Session::new(id, ts));
    // Written before the session starts: it says nothing about the session's activity. Until its
    // first hook, the session counts as ended, so a start that failed leaves no row.
    if event == crate::handoff::LAUNCH_SET_EVENT {
        if !known {
            session.set_status(Status::Ended, ts);
        }
        session.launch_set = ev["launch_set"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| Some((i["key"].as_str()?.to_string(), i["why"].as_str().filter(|w| !w.is_empty()).map(str::to_string))))
            .collect();
        return;
    }
    // jazari's own records of what it does after the usage reset: the session did nothing, so it
    // still waits at its prompt.
    if matches!(event, crate::usage_guard::RESUMED_EVENT | crate::after_reset::PLAN_EVENT) {
        if !known {
            sessions.remove(id);
        } else if let Some(stop) = session.limit_stop {
            after_reset(session, ev, event, stop, ts);
        }
        return;
    }
    session.last_event = session.last_event.max(ts);
    // Claude Code's idle reminder comes while background work may still run: the main agent was
    // already waiting, so it changes neither of these.
    let idle_note = event == "Notification" && s("notification_type") == Some("idle_prompt");
    if ev.get("agent_id").is_none() {
        session.last_hook = session.last_hook.max(ts);
        if !idle_note {
            session.stopped = matches!(event, "Stop" | "SessionStart") || limit_end(ev);
            // The main agent's own hooks decide its status again.
            session.held = false;
        }
    } else if let Some(aid) = s("agent_id") {
        // A subagent whose start was missed (an older log) is still known to be working, until it stops.
        let a = session.subagents.entry(aid.to_string()).or_default();
        a.running = !matches!(event, "SubagentStop" | "StopFailure");
        a.last_seen = a.last_seen.max(ts);
        if a.agent_type.is_empty() {
            a.agent_type = s("agent_type").filter(|t| !t.is_empty()).unwrap_or("agent").to_string();
        }
    }

    if let Some(cwd) = s("cwd") {
        // Subagents can run elsewhere; keep the session's own directory once known.
        if session.cwd.is_empty() || ev.get("agent_id").is_none() {
            session.cwd = cwd.to_string();
        }
    }
    if let Some(p) = s("transcript_path").filter(|_| ev.get("agent_id").is_none()) {
        session.transcript_path = Some(PathBuf::from(p));
    }
    if let Some(m) = s("permission_mode") {
        session.permission_mode = Some(m.to_string());
    }
    if let Some(t) = s("session_title") {
        session.title = Some(t.to_string());
    }
    if let Some(pid) = ev["pid"].as_u64() {
        session.pid = Some(pid as u32);
    }
    if let Some(model) = model_name(&ev["model"]) {
        session.model = Some(model);
    }

    // A new prompt, a resume or the end of the session closes a stop by jazari's guard.
    if matches!(event, "UserPromptSubmit" | "SessionStart" | "SessionEnd") && ev.get("agent_id").is_none() {
        session.halted = None;
        session.flag = None;
        session.stop_requested = false;
        // The usage note can come with the prompt it stopped, and its hook may log first.
        let new_prompt = event != "UserPromptSubmit" || session.limit_stop.is_none_or(|l| ts > l.at + PROMPT_SLACK_SECS);
        if new_prompt && s("source") != Some("compact") {
            session.limit_stop = None;
            session.limit_resumed = None;
        }
    }

    let summary = s("summary").unwrap_or("");
    let tool = s("tool_name").unwrap_or("");
    let tool_detail = || if summary.is_empty() { tool.to_string() } else { format!("{tool}: {summary}") };

    match event {
        "SessionStart" => {
            // Compaction restarts the session inside the same process; startup and resume don't.
            if s("source") != Some("compact") {
                session.run_started = ts;
                // Subagents of the earlier process ended with it; a missed SubagentStop can't keep
                // the resumed session active.
                for a in session.subagents.values_mut() {
                    a.running = false;
                }
            }
            session.set_idle(IdleCause::Other, ts);
            session.detail.clear();
        }
        "UserPromptSubmit" => {
            session.set_status(Status::Active, ts);
            session.detail = s("prompt").map(|p| format!("› {p}")).unwrap_or_default();
        }
        "PreToolUse" if tool == "AskUserQuestion" => {
            session.set_status(Status::Question, ts);
            session.detail = summary.to_string();
        }
        "PreToolUse" => {
            // A subagent's tool call shouldn't clear a pending prompt from the main agent.
            if !session.status.needs_user() || ev.get("agent_id").is_none() {
                session.set_status(Status::Active, ts);
                session.detail = tool_detail();
            }
        }
        "PostToolUse" | "PostToolUseFailure" => {
            if !session.status.needs_user() || ev.get("agent_id").is_none() {
                session.set_status(Status::Active, ts);
            }
        }
        // Claude Code also asks permission to show a question; it is still a question.
        "PermissionRequest" if tool == "AskUserQuestion" => {
            session.set_status(Status::Question, ts);
            session.detail = summary.to_string();
        }
        "PermissionRequest" => {
            session.set_status(Status::Approve, ts);
            session.detail = tool_detail();
            session.approve_command = (tool == "Bash").then(|| summary.to_string()).filter(|c| !c.is_empty());
        }
        "Notification" => match s("notification_type").unwrap_or("") {
            "permission_prompt" if session.status == Status::Question => {}
            "permission_prompt" => {
                session.set_status(Status::Approve, ts);
                if session.detail.is_empty() {
                    session.detail = s("message").unwrap_or("").to_string();
                }
            }
            "elicitation_dialog" | "elicitation_url_dialog" | "agent_needs_input" => {
                session.set_status(Status::Question, ts);
                session.detail = s("message").unwrap_or("").to_string();
            }
            "idle_prompt" if session.status != Status::Idle && !session.held => session.set_idle(IdleCause::Other, ts),
            _ => {}
        },
        "Elicitation" => {
            session.set_status(Status::Question, ts);
            session.detail = s("message").unwrap_or("MCP input requested").to_string();
        }
        "Stop" => {
            session.set_idle(IdleCause::Finished, ts);
            session.detail.clear();
        }
        // The real usage limit ended the main agent's turn. The session waits at its prompt for
        // the reset, and jazari logged the stop just before this line.
        "StopFailure" if limit_end(ev) && session.limit_stop.is_some() => {
            session.set_idle(IdleCause::Finished, ts);
            session.detail = "usage limit reached".into();
        }
        "StopFailure" => {
            session.set_status(Status::Error, ts);
            session.detail = s("error").or(s("message")).unwrap_or("API error").to_string();
        }
        "SubagentStart" => {
            if let Some(aid) = s("agent_id") {
                session.subagents.entry(aid.to_string()).or_insert_with(|| Subagent {
                    agent_type: s("agent_type").unwrap_or("agent").to_string(),
                    running: true,
                    ..Default::default()
                });
            }
            if !session.status.needs_user() {
                session.set_status(Status::Active, ts);
            }
        }
        "SubagentStop" => {
            if let Some(a) = s("agent_id").and_then(|aid| session.subagents.get_mut(aid)) {
                a.running = false;
            }
        }
        "PreCompact" => {
            session.set_status(Status::Active, ts);
            session.detail = "compacting context".into();
        }
        "SessionEnd" => {
            session.set_status(Status::Ended, ts);
            session.detail = s("reason").unwrap_or("").to_string();
        }
        // The user answered the prompt from jazari, and the hook passed the answer to Claude Code.
        // Claude Code fires no hook until the tool ends, so the session goes on from here.
        crate::answer::CLOSED_EVENT if s("outcome") == Some("dashboard") && session.status.needs_user() => {
            if session.status == Status::Question {
                session.detail.clear();
            }
            session.approve_command = None;
            session.set_status(Status::Active, ts);
        }
        crate::risk::FLAGGED_EVENT => {
            let decision = if s("decision") == Some("block") { "refused" } else { "asked" };
            let who = if ev.get("agent_id").is_some() { "a subagent's call " } else { "" };
            session.flag = Some(format!("{who}{decision} ({}): {}", s("rule").unwrap_or("?"), s("reason").unwrap_or("")));
        }
        crate::usage_guard::STOP_EVENT if ev.get("agent_id").is_none() => {
            session.limit_stop = crate::usage_guard::LimitStop::from_event(ev, ts);
            session.limit_resumed = None;
            session.limit_plan = None;
        }
        crate::disk::HALTED_EVENT => {
            // Stopped from jazari or for the disk: the user decides when it goes on.
            session.limit_stop = None;
            let (why, then) = match s("reason") {
                Some("disk") | None => ("disk almost full", "free space, then "),
                Some(other) => (other, ""),
            };
            let full = s("message").map(|m| format!(" ({m})")).unwrap_or_default();
            session.halted = Some(format!("halted: {why}{full} · {then}claude --resume {}", session.id));
            session.stop_requested = false;
        }
        crate::channel::TOLD_EVENT => match s("kind") {
            Some("stop") => {
                session.stop_requested = true;
                session.limit_stop = None;
            }
            _ => {
                session.waiting += 1;
                let text = s("message").unwrap_or("").to_string();
                session.messages.push(Event { at: Some(iso(ts)), kind: EventKind::Message { text, state: MessageState::Waiting }, tokens: Default::default() });
            }
        },
        crate::channel::EXPIRED_EVENT => {
            let dropped = ev["messages"].as_u64().unwrap_or(0) as usize;
            session.waiting = session.waiting.saturating_sub(dropped);
            set_waiting_messages(session, MessageState::Dropped, dropped);
        }
        crate::channel::DELIVERED_EVENT => {
            session.waiting = 0;
            set_waiting_messages(session, MessageState::Read, usize::MAX);
            if ev["stop"] == true {
                session.stop_requested = false;
            }
        }
        crate::channel::SAID_EVENT => {
            let text = s("message").unwrap_or("").to_string();
            if ev["attention"] == true {
                session.set_status(Status::Question, ts);
                session.detail = text.clone();
            }
            session.said = Some(text);
        }
        _ => {}
    }
    // The refused tool call's own PreToolUse line can land after the halt; the halt still wins.
    if let Some(halted) = &session.halted {
        session.detail = halted.clone();
        session.set_status(Status::Error, ts);
    }
    if session.status != Status::Approve {
        session.approve_command = None;
    }
}

/// A log time in the transcript's format, so that messages sort among the transcript's events.
fn iso(ts: f64) -> String {
    chrono::DateTime::from_timestamp_millis((ts * 1000.0) as i64)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Moves the oldest `count` waiting messages to `state`.
fn set_waiting_messages(session: &mut Session, state: MessageState, count: usize) {
    let waiting = session.messages.iter_mut().filter_map(|e| match &mut e.kind {
        EventKind::Message { state: s @ MessageState::Waiting, .. } => Some(s),
        _ => None,
    });
    for s in waiting.take(count) {
        *s = state;
    }
}

fn model_name(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => ["display_name", "id"]
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_str))
            .map(str::to_string),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(events: &[Value]) -> Session {
        let mut map = HashMap::new();
        for (i, e) in events.iter().enumerate() {
            let mut e = e.clone();
            e["session_id"] = json!("s1");
            e["ts"] = json!(i as f64);
            apply(&mut map, &e);
        }
        map.remove("s1").unwrap()
    }

    #[test]
    fn status_transitions() {
        let s = run(&[
            json!({"hook_event_name": "SessionStart", "cwd": "/p/web", "pid": 42}),
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "fix it"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "summary": "npm test"}),
            json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "npm test"}),
        ]);
        assert_eq!(s.status, Status::Approve);
        assert_eq!(s.detail, "Bash: npm test");
        assert_eq!(s.project(), "web");
        assert_eq!(s.pid, Some(42));
    }

    #[test]
    fn a_disk_halt_shows_until_the_session_is_resumed() {
        let tool = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "summary": "docker build ."});
        let halt = json!({"hook_event_name": crate::disk::HALTED_EVENT, "reason": "disk", "message": "96% full, 9.0 GB free"});
        // The refused call's own PreToolUse line may land after the halt.
        let s = run(&[tool.clone(), halt.clone(), tool.clone()]);
        assert_eq!(s.status, Status::Error);
        assert!(s.detail.starts_with("halted: disk almost full (96% full, 9.0 GB free)"), "{}", s.detail);
        assert!(s.detail.ends_with(&format!("claude --resume {}", s.id)), "{}", s.detail);
        let resumed = run(&[tool, halt, json!({"hook_event_name": "SessionStart", "source": "resume"})]);
        assert_eq!((resumed.status, resumed.halted), (Status::Idle, None));
    }

    fn limit_stop() -> Value {
        json!({"hook_event_name": crate::usage_guard::STOP_EVENT, "window": "five_hour", "resets_at": 1e9, "used_pct": 98.5})
    }

    #[test]
    fn a_session_waits_for_the_reset_only_after_the_stopped_turn_ends() {
        let tool = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"});
        let stop = json!({"hook_event_name": "Stop"});
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"});
        // The warning came at a tool call; the turn then wrote its handoff and ended.
        let s = run(&[prompt.clone(), tool.clone(), limit_stop(), tool.clone(), stop.clone()]);
        assert_eq!(s.waits_for_reset().map(|l| l.resets_at), Some(1e9));
        // The note came with the prompt itself, whose own hook was logged after it.
        let s = run(&[limit_stop(), prompt.clone(), tool.clone(), stop.clone()]);
        assert!(s.waits_for_reset().is_some());
        // A background subagent's hook after the Stop: the main agent still waits.
        let mut sub = tool.clone();
        sub["agent_id"] = json!("a1");
        assert!(run(&[limit_stop(), stop.clone(), sub]).waits_for_reset().is_some());
        // Still in its turn, or interrupted with Esc, which fires no Stop.
        assert!(run(&[prompt.clone(), limit_stop(), tool.clone()]).waits_for_reset().is_none());
        // The user typed a new prompt after the stop.
        let typed = run(&[limit_stop(), tool.clone(), stop.clone(), tool.clone(), tool.clone(), tool.clone(), tool.clone(), tool.clone(), prompt.clone(), stop.clone()]);
        assert_eq!(typed.limit_stop, None);
        // A new prompt that the guard refuses again: its new stop makes the session wait again.
        let mut late = vec![limit_stop(), stop.clone()];
        late.extend(std::iter::repeat_n(tool.clone(), 6));
        late.extend([prompt.clone(), tool.clone(), limit_stop(), stop.clone()]);
        assert!(run(&late).waits_for_reset().is_some(), "still waits for the reset");
        // Stopped from jazari, or for the disk; or the session ended or was resumed by hand.
        let halt = json!({"hook_event_name": crate::disk::HALTED_EVENT, "reason": "stopped from jazari"});
        assert_eq!(run(&[limit_stop(), stop.clone(), halt]).limit_stop, None);
        let told = json!({"hook_event_name": crate::channel::TOLD_EVENT, "kind": "stop"});
        assert_eq!(run(&[limit_stop(), stop.clone(), told]).limit_stop, None);
        assert_eq!(run(&[limit_stop(), stop.clone(), json!({"hook_event_name": "SessionEnd"})]).limit_stop, None);
        assert_eq!(run(&[limit_stop(), stop.clone(), json!({"hook_event_name": "SessionStart", "source": "resume"})]).limit_stop, None);
        // A compaction is the same process going on.
        assert!(run(&[limit_stop(), json!({"hook_event_name": "SessionStart", "source": "compact"})]).limit_stop.is_some());
        // A subagent's refusal stops no session.
        let mut sub = limit_stop();
        sub["agent_id"] = json!("a1");
        assert_eq!(run(&[sub, stop.clone()]).limit_stop, None);
    }

    #[test]
    fn the_real_usage_limit_ends_the_turn_and_the_session_waits_for_the_reset() {
        let tool = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"});
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"});
        let failed = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        let mut stop = limit_stop();
        stop["cause"] = json!("limit");
        let s = run(&[prompt.clone(), tool.clone(), stop, failed.clone()]);
        assert_eq!(s.waits_for_reset().map(|l| l.resets_at), Some(1e9));
        assert_eq!((s.status, s.detail.as_str()), (Status::Idle, "usage limit reached"));
        // A rate limit error that jazari logged no stop for stays an error.
        let s = run(&[prompt.clone(), tool.clone(), failed]);
        assert_eq!((s.status, s.waits_for_reset()), (Status::Error, None));
        // Another error is no usage limit.
        let s = run(&[prompt, tool, limit_stop(), json!({"hook_event_name": "StopFailure", "error": "server_error"})]);
        assert_eq!((s.status, s.waits_for_reset()), (Status::Error, None));
    }

    #[test]
    fn a_resume_after_the_reset_shows_until_the_next_prompt() {
        let stop = json!({"hook_event_name": "Stop"});
        let resumed = |outcome: &str| json!({"hook_event_name": crate::usage_guard::RESUMED_EVENT, "window": "five_hour", "resets_at": 1e9, "outcome": outcome});
        let s = run(&[limit_stop(), stop.clone(), resumed("sent")]);
        assert_eq!((s.limit_stop, s.limit_resumed.map(|l| (l.stop.resets_at, l.outcome))), (None, Some((1e9, crate::after_reset::Outcome::Continued))));
        let s = run(&[limit_stop(), stop.clone(), resumed("teammate")]);
        assert_eq!((s.limit_stop, s.limit_resumed), (None, None));
        // A wake-up for an older window leaves a newer stop waiting.
        let older = json!({"hook_event_name": crate::usage_guard::RESUMED_EVENT, "window": "five_hour", "resets_at": 1e9 - 18_000.0, "outcome": "sent"});
        assert!(run(&[limit_stop(), stop.clone(), older]).limit_stop.is_some());
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "next"});
        let s = run(&[limit_stop(), stop.clone(), resumed("sent"), prompt]);
        assert_eq!(s.limit_resumed, None);
    }

    #[test]
    fn the_plan_shows_while_the_session_waits_and_a_cancel_drops_it() {
        let stop = json!({"hook_event_name": "Stop"});
        let plan = |resets: f64| json!({"hook_event_name": crate::after_reset::PLAN_EVENT, "window": "five_hour", "resets_at": resets, "how": "fresh", "handoff": "20261205-101010-abcd1234", "context_pct": 87.0});
        let s = run(&[limit_stop(), stop.clone(), plan(1e9)]);
        assert!(s.resume_plan().is_some_and(|p| p.how == crate::after_reset::How::Fresh("20261205-101010-abcd1234".into()) && p.context_pct == Some(87.0)));
        assert!(run(&[limit_stop(), stop.clone(), plan(1e9 - 18_000.0)]).resume_plan().is_none(), "a plan for another window");
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "next"});
        assert!(run(&[limit_stop(), stop.clone(), plan(1e9), prompt]).resume_plan().is_none(), "the user went on by hand");
        let cancelled = json!({"hook_event_name": crate::usage_guard::RESUMED_EVENT, "window": "five_hour", "resets_at": 1e9, "outcome": "cancelled"});
        let s = run(&[limit_stop(), stop.clone(), plan(1e9), cancelled]);
        assert!(s.resume_plan().is_none() && s.waits_for_reset().is_none());
        assert_eq!(s.limit_resumed.map(|d| d.outcome), Some(crate::after_reset::Outcome::Cancelled));
    }

    #[test]
    fn a_command_check_finding_stays_until_the_next_prompt() {
        let flagged = json!({"hook_event_name": crate::risk::FLAGGED_EVENT, "decision": "ask", "rule": "download-exec", "reason": "piping into `bash`"});
        let s = run(&[flagged.clone(), json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})]);
        assert_eq!(s.flag.as_deref(), Some("asked (download-exec): piping into `bash`"));
        let s = run(&[flagged, json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on"})]);
        assert_eq!(s.flag, None);
    }

    #[test]
    fn messages_stops_and_status_lines_from_the_channel() {
        let told = json!({"hook_event_name": crate::channel::TOLD_EVENT, "kind": "message", "message": "hi"});
        let stop = json!({"hook_event_name": crate::channel::TOLD_EVENT, "kind": "stop"});
        let s = run(&[told.clone(), told.clone(), stop.clone()]);
        assert_eq!((s.waiting, s.stop_requested), (2, true));
        let s = run(&[told.clone(), stop.clone(), json!({"hook_event_name": crate::channel::DELIVERED_EVENT, "messages": 1, "stop": true})]);
        assert_eq!((s.waiting, s.stop_requested), (0, false));
        let expired = json!({"hook_event_name": crate::channel::EXPIRED_EVENT, "messages": 1});
        let s = run(&[told.clone(), told.clone(), expired.clone()]);
        assert_eq!(s.waiting, 1, "only the dropped messages stop waiting");
        assert_eq!(run(std::slice::from_ref(&expired)).waiting, 0);
        let states = |s: &Session| s.messages.iter().map(|e| match &e.kind {
            EventKind::Message { text, state } => (text.clone(), *state),
            _ => unreachable!(),
        }).collect::<Vec<_>>();
        let second = json!({"hook_event_name": crate::channel::TOLD_EVENT, "kind": "message", "message": "then push"});
        let s = run(&[told.clone(), second.clone(), expired]);
        assert_eq!(states(&s), [("hi".into(), MessageState::Dropped), ("then push".into(), MessageState::Waiting)], "the oldest message is dropped first");
        let s = run(&[told.clone(), json!({"hook_event_name": crate::channel::DELIVERED_EVENT, "messages": 1}), second]);
        assert_eq!(states(&s), [("hi".into(), MessageState::Read), ("then push".into(), MessageState::Waiting)]);
        assert_eq!(s.timeline().len(), 2, "the history shows the messages");
        assert!(s.messages[0].at.as_deref().is_some_and(|at| at.ends_with('Z') && at.contains('T')), "{:?}", s.messages[0].at);
        let said = json!({"hook_event_name": crate::channel::SAID_EVENT, "message": "need the API key", "attention": true});
        let s = run(&[json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"}), said]);
        assert_eq!((s.status, s.said.as_deref(), s.detail.as_str()), (Status::Question, Some("need the API key"), "need the API key"));
        let s = run(&[stop.clone(), json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on"})]);
        assert!(!s.stop_requested, "a new prompt drops a waiting stop");
        let halted = run(&[json!({"hook_event_name": crate::disk::HALTED_EVENT, "reason": "stopped from jazari"})]);
        assert_eq!(halted.detail, format!("halted: stopped from jazari · claude --resume {}", halted.id));
    }

    #[test]
    fn question_then_answer_then_idle() {
        let ask = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "summary": "Which?"});
        assert_eq!(run(std::slice::from_ref(&ask)).status, Status::Question);
        let done = run(&[ask, json!({"hook_event_name": "PostToolUse"}), json!({"hook_event_name": "Stop"})]);
        assert_eq!(done.status, Status::Idle);
    }

    #[test]
    fn question_is_not_reported_as_approval() {
        let ask = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "summary": "Which?"});
        let perm = json!({"hook_event_name": "PermissionRequest", "tool_name": "AskUserQuestion", "summary": "Which?"});
        let note = json!({"hook_event_name": "Notification", "notification_type": "permission_prompt", "message": "Claude needs your permission"});
        let s = run(&[ask, perm.clone(), note.clone()]);
        assert_eq!((s.status, s.detail.as_str()), (Status::Question, "Which?"));
        // A question's permission request alone, without its PreToolUse, still reads as a question.
        assert_eq!(run(std::slice::from_ref(&perm)).status, Status::Question);
        // A permission notification for anything else is an approval.
        assert_eq!(run(&[note]).status, Status::Approve);
    }

    #[test]
    fn reconcile_tells_finished_from_interrupted_turns() {
        let turn = [
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Read"}),
        ];
        // A normal finish: Stop lands just after (or before) the transcript's turn end.
        for ended in [1.5, 2.5] {
            let mut s = run(&[turn[0].clone(), turn[1].clone(), json!({"hook_event_name": "Stop"})]);
            s.stats.turn_ended_at = Some(ended);
            s.reconcile(10.0);
            assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Finished));
        }
        // Esc, then a new prompt: the old turn end must not idle the new turn.
        let mut s = run(&[turn[0].clone(), turn[1].clone(), json!({"hook_event_name": "UserPromptSubmit", "prompt": "no, this"})]);
        s.stats.turn_ended_at = Some(1.5);
        s.reconcile(10.0);
        assert_eq!(s.status, Status::Active);
        // A subagent's later tool call is not the main agent's hook.
        // That subagent outlived the interrupt, so it still runs while the main agent waits.
        let mut s = run(&[turn[0].clone(), turn[1].clone(), json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"})]);
        s.stats.turn_ended_at = Some(1.5);
        s.reconcile(10.0);
        assert_eq!((s.status, s.idle_cause, s.detail.as_str()), (Status::Active, IdleCause::Interrupted, "waiting for your prompt · 1 subagent running"));
        // A subagent last heard from before the interrupt stopped with the turn.
        let mut s = run(&[turn[0].clone(), json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "Explore"}), turn[1].clone()]);
        s.stats.turn_ended_at = Some(2.5);
        s.reconcile(10.0);
        assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Interrupted));
        // A background agent keeps working or asks approval after the main Stop, whose transcript
        // turn end lands about 0.4s later: neither is an interrupt.
        let stop = json!({"hook_event_name": "Stop"});
        for (later, status) in [
            (json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"}), Status::Active),
            (json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "agent_id": "a1"}), Status::Approve),
        ] {
            let mut s = run(&[turn[0].clone(), turn[1].clone(), stop.clone(), later]);
            s.stats.turn_ended_at = Some(2.4);
            s.reconcile(10.0);
            assert_eq!(s.status, status);
        }
        // Stop with a background shell open, then the follow-up turn after it finishes.
        let mut s = run(&[turn[0].clone(), turn[1].clone(), stop]);
        s.stats.turn_ended_at = Some(2.4);
        s.stats.background = vec![(1.0, "cargo build".into())];
        s.reconcile(10.0);
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "waiting for your prompt · background shell: cargo build"));
        s.stats.background.clear();
        s.reconcile(11.0);
        assert_eq!(s.status, Status::Active, "stays active until the follow-up turn's Stop");
        for (i, e) in [json!({"hook_event_name": "UserPromptSubmit"}), json!({"hook_event_name": "Stop"})].iter().enumerate() {
            let mut e = e.clone();
            e["session_id"] = json!("s1");
            e["ts"] = json!(20.0 + i as f64);
            let mut map = HashMap::from([("s1".to_string(), s)]);
            apply(&mut map, &e);
            s = map.remove("s1").unwrap();
        }
        s.reconcile(30.0);
        assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Finished));
    }

    #[test]
    fn subagent_work_between_stop_and_turn_end_is_not_an_interrupt() {
        // A refresh lands after the subagent's call but before the transcript's turn end is read.
        let mut s = run(&[
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"}),
            json!({"hook_event_name": "Stop"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"}),
        ]);
        s.stats.turn_ended_at = Some(2.4);
        s.reconcile(10.0);
        assert_eq!(s.status, Status::Active);
        // The next main-agent hook makes interrupts count again.
        let mut s = run(&[json!({"hook_event_name": "Stop"}), json!({"hook_event_name": "UserPromptSubmit"})]);
        s.stats.turn_ended_at = Some(1.5);
        s.reconcile(10.0);
        assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Interrupted));
    }

    #[test]
    fn a_background_agent_finishing_after_stop_leaves_the_session_idle() {
        let mut s = run(&[
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"}),
            json!({"hook_event_name": "Stop"}),
            json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "general-purpose"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"}),
        ]);
        s.reconcile(10.0);
        assert_eq!(s.status, Status::Active, "the agent is still working");
        let mut map = HashMap::from([("s1".to_string(), s)]);
        apply(&mut map, &json!({"session_id": "s1", "ts": 11.0, "hook_event_name": "SubagentStop", "agent_id": "a1"}));
        let mut s = map.remove("s1").unwrap();
        s.reconcile(12.0);
        assert_eq!(s.status, Status::Active, "hooks may still be settling");
        s.reconcile(14.0);
        assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Finished));
        // A subagent that failed has stopped too.
        let mut map = HashMap::from([("s1".to_string(), s)]);
        apply(&mut map, &json!({"session_id": "s1", "ts": 15.0, "hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a2"}));
        apply(&mut map, &json!({"session_id": "s1", "ts": 16.0, "hook_event_name": "StopFailure", "agent_id": "a2"}));
        let mut s = map.remove("s1").unwrap();
        assert!(!s.subagents["a2"].running);
        // A running background shell still keeps it active.
        s.set_status(Status::Active, 15.0);
        s.stats.background = vec![(1.0, "cargo build".into())];
        s.reconcile(30.0);
        assert_eq!(s.status, Status::Active);
    }

    #[test]
    fn idle_notification_keeps_a_finished_turn_finished() {
        let s = run(&[json!({"hook_event_name": "Stop"}), json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"})]);
        assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Finished));
    }

    #[test]
    fn shells_from_before_a_resume_are_ignored() {
        let start = |source: &str| json!({"hook_event_name": "SessionStart", "source": source});
        // Shell launched at 0.5, then the session restarts at 1.
        let mut s = run(&[json!({"hook_event_name": "Stop"}), start("resume")]);
        s.stats.background = vec![(0.5, "npm run dev".into())];
        s.reconcile(10.0);
        assert_eq!(s.status, Status::Idle);
        // A shell from the resumed process still counts.
        s.stats.background.push((5.0, "cargo build".into()));
        s.reconcile(11.0);
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "waiting for your prompt · background shell: cargo build"));
        // Compaction keeps the same process, so its shells keep running.
        let mut s = run(&[json!({"hook_event_name": "Stop"}), start("compact")]);
        s.stats.background = vec![(0.5, "npm run dev".into())];
        s.reconcile(10.0);
        assert_eq!(s.status, Status::Active);
    }

    #[test]
    fn later_event_supplies_a_missing_pid() {
        let s = run(&[
            json!({"hook_event_name": "SessionStart"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "pid": 7}),
        ]);
        assert_eq!(s.pid, Some(7));
    }

    #[test]
    fn subagent_tool_does_not_hide_approval() {
        let s = run(&[
            json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"}),
        ]);
        assert_eq!(s.status, Status::Approve);
    }

    #[test]
    fn subagents_tracked() {
        let s = run(&[
            json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "Explore"}),
            json!({"hook_event_name": "SubagentStop", "agent_id": "a1"}),
            json!({"hook_event_name": "SessionEnd", "reason": "prompt_input_exit"}),
        ]);
        assert!(!s.subagents["a1"].running);
        assert_eq!(s.subagents["a1"].agent_type, "Explore");
        assert_eq!(s.status, Status::Ended);
    }

    #[test]
    fn a_launch_set_shows_once_the_session_starts() {
        let set = json!({"session_id": "n1", "ts": 1.0, "hook_event_name": crate::handoff::LAUNCH_SET_EVENT, "launch_set": [
            {"key": "coordination", "from": "last session", "why": ""},
            {"key": "chrome-testing", "from": "added", "why": "UI tests in Chrome"},
        ]});
        let mut sessions = HashMap::new();
        apply(&mut sessions, &set);
        let s = &sessions["n1"];
        assert_eq!(s.status, Status::Ended, "no row until the session starts");
        assert_eq!(s.launch_set, [("coordination".to_string(), None), ("chrome-testing".to_string(), Some("UI tests in Chrome".to_string()))]);
        apply(&mut sessions, &json!({"session_id": "n1", "ts": 2.0, "hook_event_name": "SessionStart", "source": "startup"}));
        assert_ne!(sessions["n1"].status, Status::Ended);
        assert_eq!(sessions["n1"].launch_set.len(), 2);
    }

    /// Applies `events` to the sessions at the given times, in order.
    fn apply_all(sessions: &mut HashMap<String, Session>, events: &[(&str, f64, Value)]) {
        for (id, ts, e) in events {
            let mut e = e.clone();
            e["session_id"] = json!(id);
            e["ts"] = json!(ts);
            apply(sessions, &e);
        }
    }

    fn hook(event: &str) -> Value {
        json!({"hook_event_name": event})
    }

    #[test]
    fn a_running_subagent_keeps_a_waiting_session_active() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            ("s1", 0.0, hook("UserPromptSubmit")),
            ("s1", 1.0, json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "general-purpose"})),
            ("s1", 2.0, hook("Stop")),
        ]);
        crate::model::reconcile_all(&mut map, 3.0);
        let s = &map["s1"];
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "waiting for your prompt · 1 subagent running"));
        // Claude Code's idle reminder doesn't hide the running subagent.
        apply_all(&mut map, &[("s1", 62.0, json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"}))]);
        crate::model::reconcile_all(&mut map, 62.5);
        assert_eq!(map["s1"].status, Status::Active);
        apply_all(&mut map, &[("s1", 100.0, json!({"hook_event_name": "SubagentStop", "agent_id": "a1"}))]);
        crate::model::reconcile_all(&mut map, 101.0);
        assert_eq!(map["s1"].status, Status::Active, "hooks may still be settling");
        crate::model::reconcile_all(&mut map, 103.0);
        let s = &map["s1"];
        assert_eq!((s.status, s.idle_cause, s.detail.as_str()), (Status::Idle, IdleCause::Finished, ""));
    }

    #[test]
    fn a_background_shell_keeps_a_waiting_session_active_until_it_ends() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[("s1", 0.0, hook("UserPromptSubmit")), ("s1", 2.0, hook("Stop"))]);
        map.get_mut("s1").unwrap().stats.background = vec![(1.0, "cargo build".into())];
        crate::model::reconcile_all(&mut map, 3.0);
        assert_eq!((map["s1"].status, map["s1"].detail.as_str()), (Status::Active, "waiting for your prompt · background shell: cargo build"));
        map.get_mut("s1").unwrap().stats.background.clear();
        crate::model::reconcile_all(&mut map, 10.0);
        assert_eq!((map["s1"].status, map["s1"].idle_cause), (Status::Idle, IdleCause::Finished));
    }

    #[test]
    fn a_follow_up_turn_without_a_prompt_hook_counts_as_work() {
        // A task notification starts a turn: no UserPromptSubmit, only the transcript shows it.
        let mut map = HashMap::new();
        apply_all(&mut map, &[("s1", 0.0, hook("UserPromptSubmit")), ("s1", 2.0, hook("Stop"))]);
        map.get_mut("s1").unwrap().stats.turn_ended_at = Some(2.4);
        map.get_mut("s1").unwrap().stats.woke_at = Some(5.0);
        crate::model::reconcile_all(&mut map, 6.0);
        assert_eq!((map["s1"].status, map["s1"].detail.as_str()), (Status::Active, ""), "shown as working");
        crate::model::reconcile_all(&mut map, 30.0);
        assert_eq!(map["s1"].status, Status::Active, "until that turn ends");
        apply_all(&mut map, &[("s1", 31.0, hook("Stop"))]);
        map.get_mut("s1").unwrap().stats.turn_ended_at = Some(31.4);
        crate::model::reconcile_all(&mut map, 40.0);
        assert_eq!((map["s1"].status, map["s1"].idle_cause), (Status::Idle, IdleCause::Finished));
    }

    fn teammate(team: &str, name: &str, lead: Option<&str>) -> crate::model::Teammate {
        crate::model::Teammate { team: team.into(), name: name.into(), lead: lead.map(str::to_string) }
    }

    /// An agent team's lead spawns teammates with the Agent tool. Each teammate is its own Claude
    /// Code process with its own session id, so the lead gets no SubagentStart, only its own
    /// PreToolUse and PostToolUse for the Agent call, then Stop and the idle reminder.
    #[test]
    fn a_working_teammate_keeps_its_waiting_lead_active() {
        let lead = "bbe637fb-48b9-45b1-988b-8c0ab8c733e2";
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            (lead, 0.0, hook("UserPromptSubmit")),
            (lead, 1.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Agent"})),
            (lead, 1.3, json!({"hook_event_name": "PostToolUse", "tool_name": "Agent"})),
            ("r4", 1.5, json!({"hook_event_name": "SessionStart", "source": "startup"})),
            ("r5", 1.5, json!({"hook_event_name": "SessionStart", "source": "startup"})),
            (lead, 6.0, hook("Stop")),
            ("r4", 7.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Read"})),
            ("r5", 7.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Read"})),
            (lead, 66.0, json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"})),
            ("other", 7.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Read"})),
        ]);
        map.get_mut("r4").unwrap().stats.teammate = Some(teammate("session-bbe637fb", "stage-b-r4", Some(lead)));
        // Without the team's config file, the default team name still names the lead.
        map.get_mut("r5").unwrap().stats.teammate = Some(teammate("session-bbe637fb", "stage-b-r5", None));
        // A teammate of another team doesn't count.
        map.get_mut("other").unwrap().stats.teammate = Some(teammate("review", "x", Some("someone-else")));
        crate::model::reconcile_all(&mut map, 70.0);
        let s = &map[lead];
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "waiting for your prompt · 2 teammates running"));
        assert_eq!(s.teammates, ["stage-b-r4", "stage-b-r5"]);

        apply_all(&mut map, &[("r4", 80.0, hook("Stop"))]);
        crate::model::reconcile_all(&mut map, 80.5);
        assert_eq!(map[lead].detail, "waiting for your prompt · 1 teammate running");
        // The last teammate goes idle, but its process stays: the lead is done.
        apply_all(&mut map, &[("r5", 90.0, hook("Stop"))]);
        crate::model::reconcile_all(&mut map, 95.0);
        let s = &map[lead];
        assert_eq!((s.status, s.idle_cause, s.teammates.len()), (Status::Idle, IdleCause::Finished, 0));
    }

    #[test]
    fn silent_subagents_and_teammates_stop_counting_after_15_minutes() {
        let lead = "bbe637fb-48b9";
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            (lead, 0.0, hook("UserPromptSubmit")),
            (lead, 1.0, json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "general-purpose"})),
            (lead, 2.0, hook("Stop")),
            ("t1", 1.5, json!({"hook_event_name": "PreToolUse", "tool_name": "Read"})),
        ]);
        map.get_mut("t1").unwrap().stats.teammate = Some(teammate("session-bbe637fb", "r4", Some(lead)));
        crate::model::reconcile_all(&mut map, 14.0 * 60.0);
        assert_eq!(map[lead].detail, "waiting for your prompt · 1 teammate and 1 subagent running");
        // Neither has sent a hook for 15 minutes: their stops never reached jazari.
        crate::model::reconcile_all(&mut map, 16.0 * 60.0);
        let s = &map[lead];
        assert_eq!((s.status, s.idle_cause), (Status::Idle, IdleCause::Finished));
        // A hook from the subagent counts it again.
        apply_all(&mut map, &[(lead, 1000.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"}))]);
        crate::model::reconcile_all(&mut map, 1001.0);
        assert_eq!(map[lead].detail, "waiting for your prompt · 1 subagent running");
        // A teammate whose process is gone has ended and doesn't count.
        apply_all(&mut map, &[("t1", 1002.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Read"}))]);
        map.get_mut("t1").unwrap().set_status(Status::Ended, 1003.0);
        crate::model::reconcile_all(&mut map, 1004.0);
        assert_eq!(map[lead].teammates.len(), 0);
    }

    #[test]
    fn a_teammate_whose_tools_keep_running_is_never_stale() {
        let lead = "bbe637fb-48b9";
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            (lead, 0.0, hook("UserPromptSubmit")),
            (lead, 2.0, hook("Stop")),
            ("t1", 1.0, hook("UserPromptSubmit")),
            ("t1", 600.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})),
            ("t1", 1500.0, json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"})),
        ]);
        map.get_mut("t1").unwrap().stats.teammate = Some(teammate("session-bbe637fb", "r4", Some(lead)));
        // Its turn started 25 minutes ago, but its last hook came 1 minute ago.
        crate::model::reconcile_all(&mut map, 1560.0);
        assert_eq!((map[lead].status, map[lead].detail.as_str()), (Status::Active, "waiting for your prompt · 1 teammate running"));
    }

    #[test]
    fn an_answer_from_jazari_ends_the_prompt_at_once() {
        let closed = |outcome: &str| json!({"hook_event_name": crate::answer::CLOSED_EVENT, "tool": "Bash", "outcome": outcome});
        let ask = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "cargo build"});
        // The tool runs for minutes, and its PostToolUse comes only at the end.
        let s = run(&[ask.clone(), json!({"hook_event_name": crate::answer::OPENED_EVENT}), closed("dashboard")]);
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "Bash: cargo build"));
        assert_eq!(s.approve_command, None);
        // The terminal decides when jazari did not answer.
        for outcome in ["desk", "timeout", "dropped", "not-confirmed"] {
            assert_eq!(run(&[ask.clone(), closed(outcome)]).status, Status::Approve, "{outcome}");
        }
        // A question answered from jazari.
        let question = json!({"hook_event_name": "PermissionRequest", "tool_name": "AskUserQuestion", "summary": "Which?"});
        let s = run(&[question, closed("dashboard")]);
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, ""));
    }

    fn shell(started: f64, command: &str) -> crate::model::ChildProcess {
        let cmd = format!("/bin/zsh -c source /Users/u/.claude/shell-snapshots/snapshot-zsh-1-abc.sh 2>/dev/null || true && eval '{command}' < /dev/null");
        crate::model::ChildProcess { started, cmd }
    }

    /// After an approval at the terminal, Claude Code fires no hook until the tool ends: the
    /// PermissionRequest is followed only by the permission notification, then the PostToolUse.
    #[test]
    fn an_approval_at_the_terminal_shows_when_the_command_starts() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            ("s1", 100.0, json!({"hook_event_name": "UserPromptSubmit", "pid": 77})),
            ("s1", 101.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "summary": "cargo build --release"})),
            ("s1", 101.1, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "cargo build --release"})),
            ("s1", 107.1, json!({"hook_event_name": "Notification", "notification_type": "permission_prompt", "message": "Claude needs your permission"})),
            // A background subagent's tool call doesn't end the prompt.
            ("s1", 108.0, json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"})),
        ]);
        assert_eq!(crate::model::awaiting_bash_approval(&map), [77]);
        // Not yet approved: a shell that ran the same command before the prompt, a hook's process,
        // and a shell with another command.
        let waiting = vec![
            shell(99.0, "cargo build --release"),
            crate::model::ChildProcess { started: 107.0, cmd: "/bin/sh -c jazari hook cargo build --release".into() },
            shell(105.0, "npm test"),
        ];
        crate::model::mark_approved(&mut map, |_| waiting.clone(), 110.0);
        assert_eq!(map["s1"].status, Status::Approve);
        // Approved: the command runs, with a prefix that a hook added. Another pid's shell doesn't count.
        let mut approved = waiting.clone();
        approved.push(shell(112.0, "rtk cargo build --release"));
        crate::model::mark_approved(&mut map, |pid| if pid == 78 { approved.clone() } else { waiting.clone() }, 113.0);
        assert_eq!(map["s1"].status, Status::Approve);
        crate::model::mark_approved(&mut map, |_| approved.clone(), 113.0);
        let s = &map["s1"];
        assert_eq!((s.status, s.status_since, s.detail.as_str()), (Status::Active, 113.0, "Bash: cargo build --release"));
        assert!(crate::model::awaiting_bash_approval(&map).is_empty());
        // The tool's end changes nothing more.
        apply_all(&mut map, &[("s1", 185.0, json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}))]);
        assert_eq!(map["s1"].status, Status::Active);
    }

    #[test]
    fn a_cut_or_quoted_command_still_matches_its_shell() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            // A summary cut at 120 characters ends in "…" and loses the end of its last word.
            ("s1", 10.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "cd /repo && cargo test --all-feat…", "pid": 5})),
            ("s2", 10.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "echo \"it's\" done", "pid": 6})),
            ("s3", 10.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Edit", "summary": "main.rs", "pid": 7})),
        ]);
        let children = |pid: u32| match pid {
            5 => vec![shell(11.0, "cd /repo && cargo test --all-features")],
            // The shell's command line escapes the single quote.
            6 => vec![shell(11.0, r#"echo "it'"'"'s" done"#)],
            _ => vec![shell(11.0, "main.rs")],
        };
        crate::model::mark_approved(&mut map, children, 12.0);
        assert_eq!(map["s1"].status, Status::Active);
        assert_eq!(map["s2"].status, Status::Active);
        assert_eq!(map["s3"].status, Status::Approve, "only a Bash command has a shell to find");
    }

    #[test]
    fn an_unsure_match_keeps_the_prompt() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            ("s1", 10.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "ls", "pid": 5})),
            ("s2", 10.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "'x'", "pid": 6})),
            ("s3", 10.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "cargo build", "pid": 7})),
        ]);
        let children = |pid: u32| match pid {
            // A word inside a longer word is not the word.
            5 => vec![shell(11.0, "cargo tools")],
            // No word to compare: every word holds a quote.
            6 => vec![shell(11.0, "'x'")],
            // No command line could be read.
            _ => vec![crate::model::ChildProcess { started: 11.0, cmd: String::new() }],
        };
        crate::model::mark_approved(&mut map, children, 12.0);
        for id in ["s1", "s2", "s3"] {
            assert_eq!(map[id].status, Status::Approve, "{id}");
        }
    }

    #[test]
    fn a_prompt_for_the_user_wins_over_running_work() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            ("s1", 0.0, hook("UserPromptSubmit")),
            ("s1", 1.0, json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "general-purpose"})),
            ("s1", 2.0, json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "summary": "rm -rf target"})),
        ]);
        crate::model::reconcile_all(&mut map, 3.0);
        assert_eq!((map["s1"].status, map["s1"].detail.as_str()), (Status::Approve, "Bash: rm -rf target"));
        // A question asked while the main agent waits, through `jazari watch say --attention`.
        apply_all(&mut map, &[("s1", 4.0, hook("Stop"))]);
        crate::model::reconcile_all(&mut map, 5.0);
        assert_eq!(map["s1"].status, Status::Active);
        apply_all(&mut map, &[("s1", 6.0, json!({"hook_event_name": crate::channel::SAID_EVENT, "attention": true, "message": "need the key"}))]);
        crate::model::reconcile_all(&mut map, 7.0);
        assert_eq!((map["s1"].status, map["s1"].detail.as_str()), (Status::Question, "need the key"));
    }

    #[test]
    fn no_done_alert_while_work_still_runs() {
        let mut detector = crate::alerts::Detector::default();
        let mut map = HashMap::new();
        apply_all(&mut map, &[("s1", 0.0, hook("UserPromptSubmit"))]);
        crate::model::reconcile_all(&mut map, 0.5);
        detector.observe(map.values());
        apply_all(&mut map, &[
            ("s1", 1.0, json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "general-purpose"})),
            ("s1", 2.0, hook("Stop")),
        ]);
        crate::model::reconcile_all(&mut map, 2.5);
        assert!(!detector.observe(map.values()).done, "the subagent still runs");
        apply_all(&mut map, &[("s1", 50.0, json!({"hook_event_name": "SubagentStop", "agent_id": "a1"}))]);
        crate::model::reconcile_all(&mut map, 53.0);
        assert!(detector.observe(map.values()).done, "the last work ended");
    }

    #[test]
    fn a_resume_drops_subagents_of_the_old_process() {
        let mut map = HashMap::new();
        apply_all(&mut map, &[
            ("s1", 0.0, json!({"hook_event_name": "SubagentStart", "agent_id": "a1", "agent_type": "general-purpose"})),
            ("s1", 1.0, json!({"hook_event_name": "SessionStart", "source": "resume"})),
        ]);
        crate::model::reconcile_all(&mut map, 5.0);
        assert_eq!(map["s1"].status, Status::Idle);
    }
}
