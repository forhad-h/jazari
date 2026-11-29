//! Turns hook events into per-session state.

use crate::model::{Event, EventKind, IdleCause, MessageState, Session, Status, Subagent};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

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
    session.last_event = session.last_event.max(ts);
    if ev.get("agent_id").is_none() {
        session.last_hook = session.last_hook.max(ts);
        session.stopped = matches!(event, "Stop" | "SessionStart");
    } else if let Some(aid) = s("agent_id") {
        // A subagent whose start was missed (an older log) is still known to be working, until it stops.
        let a = session.subagents.entry(aid.to_string()).or_default();
        a.running = !matches!(event, "SubagentStop" | "StopFailure");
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
    }

    let summary = s("summary").unwrap_or("");
    let tool = s("tool_name").unwrap_or("");
    let tool_detail = || if summary.is_empty() { tool.to_string() } else { format!("{tool}: {summary}") };

    match event {
        "SessionStart" => {
            // Compaction restarts the session inside the same process; startup and resume don't.
            if s("source") != Some("compact") {
                session.run_started = ts;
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
            "idle_prompt" if session.status != Status::Idle => session.set_idle(IdleCause::Other, ts),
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
        crate::risk::FLAGGED_EVENT => {
            let decision = if s("decision") == Some("block") { "refused" } else { "asked" };
            let who = if ev.get("agent_id").is_some() { "a subagent's call " } else { "" };
            session.flag = Some(format!("{who}{decision} ({}): {}", s("rule").unwrap_or("?"), s("reason").unwrap_or("")));
        }
        crate::disk::HALTED_EVENT => {
            let (why, then) = match s("reason") {
                Some("disk") | None => ("disk almost full", "free space, then "),
                Some(other) => (other, ""),
            };
            let full = s("message").map(|m| format!(" ({m})")).unwrap_or_default();
            session.halted = Some(format!("halted: {why}{full} · {then}claude --resume {}", session.id));
            session.stop_requested = false;
        }
        crate::channel::TOLD_EVENT => match s("kind") {
            Some("stop") => session.stop_requested = true,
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
        let mut s = run(&[turn[0].clone(), turn[1].clone(), json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "agent_id": "a1"})]);
        s.stats.turn_ended_at = Some(1.5);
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
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "background: cargo build"));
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
        assert_eq!((s.status, s.detail.as_str()), (Status::Active, "background: cargo build"));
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
}
