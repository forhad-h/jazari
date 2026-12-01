//! Which ready task runs next, by jazari's own token budget (the founder's token caps, see
//! [`super::limits::Caps`]), not by Claude's plan limits alone.
//!
//! Each task gets an estimate: the 75th percentile of what past runs of the same kind and role
//! used, scaled a little by the length of its brief. Before a task starts, the estimate must fit
//! in the tokens left in each capped window. 10% of each cap is kept for urgent work: fixes that
//! unblock a merge, and tasks the founder answered. When less than 20% of a cap is left, the
//! scheduler is in low mode until 30% is left again (after a reset), and among tasks of the same
//! priority it starts the cheapest first. A task that does not fit waits for the reset with a
//! reason, and a smaller task behind it may start. Once a task has waited [`STARVE_SECS`], no
//! other non-urgent task starts ahead of it, so it gets the room after the reset.
//!
//! Work that needs no tokens never waits for the budget: the merge queue and CI polling run
//! before any of this, and a judge whose branch moved is skipped at no cost.
//!
//! The budget is kept per Claude token. Today there is one, [`DEFAULT_TOKEN`].

use super::limits::{self, Budget, Caps, Decision, Profile};
use super::store::{CostSample, Store, Task};
use std::cmp::Ordering;

pub use super::limits::DEFAULT_TOKEN;

/// The share of past runs an estimate covers: 3 of 4 runs used no more than it.
pub const QUANTILE: f64 = 0.75;
/// How many of the newest runs the estimates read.
const HISTORY: usize = 400;
/// How many of the newest runs of one kind and role an estimate uses.
const PER_GROUP: usize = 20;
/// Runs needed before a group's own history counts.
const MIN_SAMPLES: usize = 3;
/// Percent of each token cap that only urgent work may use.
pub const RESERVE_PCT: f64 = 10.0;
/// Low mode starts when this percent of a cap or less is left...
pub const LOW_PCT: f64 = 20.0;
/// ...and ends when at least this percent is left again, so it does not switch on every run.
pub const CLEAR_PCT: f64 = 30.0;
/// After this long in the queue, a task that does not fit stops other non-urgent work from
/// starting ahead of it.
pub const STARVE_SECS: f64 = 6.0 * 3600.0;
/// How long to wait when the window's reset time is unknown.
const UNKNOWN_RESET_WAIT: f64 = 1800.0;

/// An estimate of a run's input and output tokens, and what it is based on.
#[derive(Clone, Debug, PartialEq)]
pub struct Estimate {
    pub tokens: u64,
    pub samples: usize,
    pub basis: &'static str,
}

/// The estimate without any history. The numbers are a little above what typical runs use.
pub fn default_tokens(kind: &str, fix: bool) -> u64 {
    match kind {
        "work" if fix => 30_000,
        "work" => 40_000,
        _ => 30_000,
    }
}

/// The value that `q` of the samples are at or below (nearest rank).
fn quantile(mut values: Vec<u64>, q: f64) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let rank = ((q * values.len() as f64).ceil() as usize).clamp(1, values.len());
    values[rank - 1]
}

/// The estimate for a task of `kind` and `role`. Past runs of the same kind and role come first,
/// then runs of the same kind by any role, then [`default_tokens`]. A fix is compared only with
/// fixes. A longer brief than usual raises the estimate, by at most half; a shorter one lowers it
/// by at most a fifth.
pub fn estimate(history: &[CostSample], kind: &str, role: &str, fix: bool, brief_len: usize) -> Estimate {
    let pick = |role_too: bool| -> Vec<&CostSample> {
        history.iter().filter(|s| s.kind == kind && s.fix == fix && (!role_too || s.role == role)).take(PER_GROUP).collect()
    };
    let (samples, basis) = match (pick(true), pick(false)) {
        (own, _) if own.len() >= MIN_SAMPLES => (own, "past runs of this role"),
        (_, same) if same.len() >= MIN_SAMPLES => (same, "past runs of this kind"),
        _ => return Estimate { tokens: default_tokens(kind, fix), samples: 0, basis: "no history yet" },
    };
    let base = quantile(samples.iter().map(|s| s.tokens).collect(), QUANTILE);
    let median = quantile(samples.iter().map(|s| s.brief_len as u64).collect(), 0.5);
    let scale = if median > 0 && brief_len > 0 { (brief_len as f64 / median as f64).clamp(0.8, 1.5) } else { 1.0 };
    Estimate { tokens: (base as f64 * scale).round() as u64, samples: samples.len(), basis }
}

/// A fix that unblocks a merge, or a task the founder answered: it may use the reserve.
pub fn urgent(store: &Store, t: &Task) -> anyhow::Result<bool> {
    if t.kind == "work" && (t.title.starts_with("Fix: ") || t.title.starts_with("Resolve conflicts: ")) {
        return Ok(true);
    }
    Ok(t.answered_by.is_none() && store.last_answer(t.id)?.is_some_and(|a| a.source != "jazari"))
}

/// A ready task as the picker sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: i64,
    pub priority: i64,
    /// Since when it waits in the queue.
    pub waiting_since: f64,
    /// The estimated tokens; 0 for work that needs none.
    pub estimate: u64,
    pub urgent: bool,
}

/// The ready tasks, in queue order, as candidates. `free` says which need no tokens.
pub fn candidates(store: &Store, tasks: &[Task], free: &dyn Fn(&Task) -> bool) -> anyhow::Result<Vec<Candidate>> {
    let history = store.cost_history(HISTORY)?;
    tasks
        .iter()
        .map(|t| {
            let fix = t.kind == "work" && t.round > 0;
            let estimate = if free(t) { 0 } else { estimate(&history, &t.kind, &t.role, fix, t.brief.len()).tokens };
            Ok(Candidate { id: t.id, priority: t.priority, waiting_since: t.updated, estimate, urgent: urgent(store, t)? })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    /// Start this task now.
    Run { id: i64, estimate: u64 },
    /// No task can start now; the first one in the queue waits until `until`.
    Wait { until: f64, reason: String },
    /// No task is ready.
    Empty,
}

/// What the picker decided, why each task it passed over waits, and whether it is in low mode.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub choice: Choice,
    pub waits: Vec<(i64, String)>,
    pub low: bool,
}

/// Whether the budget is low: [`LOW_PCT`] or less of a cap is left, or the budget was low and
/// less than [`CLEAR_PCT`] is left.
pub fn is_low(budget: &Budget, was_low: bool) -> bool {
    budget.rooms().any(|(_, r)| if was_low { r.left_pct() < CLEAR_PCT } else { r.left_pct() <= LOW_PCT })
}

fn reserve(cap: u64) -> u64 {
    (cap as f64 * RESERVE_PCT / 100.0).round() as u64
}

/// Why a task does not fit in the budget now, and when it may: None when it fits. A task bigger
/// than a whole window counts as needing the whole window less the reserve, so it starts when the
/// window is fresh.
fn blocker(c: &Candidate, budget: &Budget, now: f64) -> Option<(String, f64)> {
    for (name, room) in budget.rooms() {
        let kept = reserve(room.cap);
        let need = c.estimate.min(room.cap.saturating_sub(kept));
        let usable = if c.urgent { room.left() } else { room.left().saturating_sub(kept) };
        if need <= usable {
            continue;
        }
        let count = crate::model::fmt_count;
        let after = if c.urgent || kept == 0 { String::new() } else { format!(" after the {} kept for urgent work", count(kept)) };
        let (until, when) = match room.resets {
            Some(t) => (t, format!("resets {}", super::supervisor::clock(t))),
            None => (now + UNKNOWN_RESET_WAIT, "tokens free up as older runs leave the window".to_string()),
        };
        return Some((format!("waits for the {name} window: needs ~{}, {} left{after}, {when}", count(need), count(usable)), until));
    }
    None
}

/// Picks the task to run now from the ready candidates (any order), the budget, a stop from
/// Claude's usage windows or a full cap (`gate`: until when, and why), and whether the budget was
/// low on the last pick.
///
/// Tasks go by priority, then age. In low mode, the cheaper of two tasks with the same priority
/// goes first. A task that needs no tokens always runs, even when the gate is closed. Others must
/// fit in every capped window.
pub fn pick(cands: &[Candidate], budget: &Budget, gate: Option<(f64, &str)>, was_low: bool, now: f64) -> Plan {
    let low = is_low(budget, was_low);
    let mut order: Vec<&Candidate> = cands.iter().collect();
    order.sort_by(|a, b| {
        let cheap = if low { a.estimate.cmp(&b.estimate) } else { Ordering::Equal };
        b.priority.cmp(&a.priority).then(cheap).then(a.id.cmp(&b.id))
    });
    let mut waits = Vec::new();
    let mut first: Option<(f64, String)> = None;
    // The first task that waited too long without fitting, and for how long.
    let mut hold: Option<(i64, f64)> = None;
    for c in order {
        if c.estimate == 0 {
            return Plan { choice: Choice::Run { id: c.id, estimate: 0 }, waits, low };
        }
        let why = match (gate, blocker(c, budget, now)) {
            (Some((until, reason)), _) => Some((reason.to_string(), until)),
            (None, Some(b)) => {
                let waited = now - c.waiting_since;
                if hold.is_none() && waited >= STARVE_SECS {
                    hold = Some((c.id, waited));
                }
                Some(b)
            }
            (None, None) => match hold {
                Some((id, waited)) if !c.urgent => {
                    let until = first.as_ref().map_or(now + UNKNOWN_RESET_WAIT, |f| f.0);
                    Some((format!("waits behind #{id}, which has waited {:.0} hours for the budget", waited / 3600.0), until))
                }
                _ => return Plan { choice: Choice::Run { id: c.id, estimate: c.estimate }, waits, low },
            },
        };
        if let Some((reason, until)) = why {
            first.get_or_insert_with(|| (until, format!("#{} {reason}", c.id)));
            waits.push((c.id, reason));
        }
    }
    let choice = match first {
        Some((until, reason)) => Choice::Wait { until, reason },
        None => Choice::Empty,
    };
    Plan { choice, waits, low }
}

// ---------- per Claude token ----------

/// One Claude token the work can run on, with its own caps.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub id: String,
    pub caps: Caps,
}

/// The tokens to schedule on, in order. Today there is one: the default token with the
/// founder's caps.
pub fn tokens(caps: &Caps) -> Vec<Token> {
    vec![Token { id: DEFAULT_TOKEN.into(), caps: *caps }]
}

fn low_key(token: &str) -> String {
    format!("schedule:low:{token}")
}

/// Whether the token's budget was low at the last pick.
pub fn was_low(store: &Store, token: &str) -> bool {
    store.get(&low_key(token)).ok().flatten().as_deref() == Some("1")
}

pub fn remember_low(store: &Store, token: &str, low: bool) {
    let _ = store.put(&low_key(token), if low { "1" } else { "0" });
}

/// The pick on each token in order: the first token on which a task runs, else every token's
/// plan, so the caller can wait for the earliest. With one token this is that token's plan.
pub fn pick_tokens(plans: &[(String, Plan)]) -> Option<&(String, Plan)> {
    plans.iter().find(|(_, p)| matches!(p.choice, Choice::Run { .. })).or_else(|| {
        plans.iter().filter(|(_, p)| matches!(p.choice, Choice::Wait { .. })).min_by(|a, b| {
            let until = |p: &Plan| if let Choice::Wait { until, .. } = p.choice { until } else { f64::MAX };
            until(&a.1).total_cmp(&until(&b.1))
        })
    })
    .or(plans.first())
}

/// What the supervisor would do now on a token: Claude's windows and a full cap first, then the
/// budget for the ready tasks. For `/limits`, `/status` and the Build view, which can't see the
/// repos, so a judge whose branch moved counts at its estimate.
pub fn would_on(store: &Store, profile: &Profile, token: &Token, now: f64) -> anyhow::Result<(Decision, Plan)> {
    let gate = limits::check_token(store, profile, &token.caps, &token.id, now);
    let tasks = store.ready_tasks_except(&[])?;
    let cands = candidates(store, &tasks, &|_| false)?;
    let budget = limits::budget(store, &token.caps, &token.id, now);
    let gate_why = match &gate {
        Decision::Sleep { until, reason, .. } => Some((*until, reason.as_str())),
        Decision::Go => None,
    };
    let plan = pick(&cands, &budget, gate_why, was_low(store, &token.id), now);
    let decision = match (&gate, &plan.choice) {
        (Decision::Sleep { .. }, _) => gate,
        (Decision::Go, Choice::Wait { until, reason }) => Decision::Sleep { until: *until, reason: reason.clone(), key: format!("budget:{until:.0}") },
        _ => Decision::Go,
    };
    Ok((decision, plan))
}

/// [`would_on`] on the token that [`pick_tokens`] chooses.
pub fn would(store: &Store, profile: &Profile, caps: &Caps, now: f64) -> anyhow::Result<Decision> {
    let mut decisions = Vec::new();
    let mut plans = Vec::new();
    for token in tokens(caps) {
        let (d, plan) = would_on(store, profile, &token, now)?;
        decisions.push((token.id.clone(), d));
        plans.push((token.id, plan));
    }
    let chosen = pick_tokens(&plans).map(|(id, _)| id.clone());
    Ok(decisions.into_iter().find(|(id, _)| Some(id) == chosen.as_ref()).map_or(Decision::Go, |(_, d)| d))
}

/// One line on what is left of jazari's token budget and when each window resets. None without
/// token caps.
pub fn budget_line(budget: &Budget) -> Option<String> {
    let count = crate::model::fmt_count;
    let parts: Vec<String> = budget
        .rooms()
        .map(|(name, r)| {
            let when = r.resets.map_or("rolling window".to_string(), |t| format!("resets {}", super::supervisor::clock(t)));
            format!("{name} {} of {} left ({when})", count(r.left()), count(r.cap))
        })
        .collect();
    (!parts.is_empty()).then(|| format!("jazari's budget: {}", parts.join(" · ")))
}

/// The lines `/limits` and `/status` add: the budget left, the reserve, low mode, and why tasks
/// wait. Empty without token caps.
pub fn report(store: &Store, profile: &Profile, caps: &Caps, now: f64) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    for token in tokens(caps) {
        let budget = limits::budget(store, &token.caps, &token.id, now);
        let Some(line) = budget_line(&budget) else { continue };
        out.push(line);
        out.push(format!("{RESERVE_PCT:.0}% of each token cap is kept for fixes that unblock a merge and for tasks you answered."));
        let (_, plan) = would_on(store, profile, &token, now)?;
        if plan.low {
            out.push(format!("Low budget: less than {LOW_PCT:.0}% is left, so only tasks that fit start, the cheapest first."));
        }
        out.extend(plan.waits.iter().take(5).map(|(id, why)| format!("#{id} {why}")));
    }
    Ok(out)
}

/// The lines `/status` adds: the budget left with its resets, and why the next task waits, when it
/// waits for the budget. Empty without token caps.
pub fn status_lines(store: &Store, profile: &Profile, caps: &Caps, now: f64) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    for token in tokens(caps) {
        let Some(line) = budget_line(&limits::budget(store, &token.caps, &token.id, now)) else { continue };
        out.push(line);
        if let (_, Plan { choice: Choice::Wait { reason, .. }, .. }) = would_on(store, profile, &token, now)? {
            out.push(format!("Next task: {reason}"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::limits::Room;
    use super::super::store::{NewTask, Run};

    fn sample(kind: &str, role: &str, fix: bool, tokens: u64, brief_len: usize) -> CostSample {
        CostSample { kind: kind.into(), role: role.into(), fix, tokens, brief_len }
    }

    #[test]
    fn an_estimate_uses_the_75th_percentile_of_the_closest_history() {
        assert_eq!(estimate(&[], "work", "engineer", false, 100), Estimate { tokens: 40_000, samples: 0, basis: "no history yet" });
        assert_eq!(estimate(&[], "eval", "evaluator", false, 100).tokens, 30_000);
        let own: Vec<CostSample> = [10_000, 20_000, 30_000, 40_000].iter().map(|&t| sample("work", "engineer", false, t, 0)).collect();
        let e = estimate(&own, "work", "engineer", false, 0);
        assert_eq!((e.tokens, e.samples, e.basis), (30_000, 4, "past runs of this role"));
        // Too few runs of the role: runs of the same kind by any role.
        let mut kind = vec![sample("work", "writer", false, 5_000, 0), sample("work", "writer", false, 6_000, 0), sample("work", "engineer", false, 90_000, 0)];
        assert_eq!(estimate(&kind, "work", "engineer", false, 0), Estimate { tokens: 90_000, samples: 3, basis: "past runs of this kind" });
        // A fix is compared only with fixes, and a judge never with build work.
        kind.push(sample("work", "engineer", true, 1_000, 0));
        assert_eq!(estimate(&kind, "work", "engineer", true, 0).basis, "no history yet");
        assert_eq!(estimate(&kind, "review", "code-reviewer", false, 0).tokens, 30_000);
    }

    #[test]
    fn a_longer_brief_raises_the_estimate_within_bounds() {
        let h: Vec<CostSample> = (0..4).map(|_| sample("work", "engineer", false, 10_000, 1000)).collect();
        assert_eq!(estimate(&h, "work", "engineer", false, 1000).tokens, 10_000);
        assert_eq!(estimate(&h, "work", "engineer", false, 1200).tokens, 12_000);
        assert_eq!(estimate(&h, "work", "engineer", false, 9000).tokens, 15_000, "at most half more");
        assert_eq!(estimate(&h, "work", "engineer", false, 10).tokens, 8_000, "at most a fifth less");
    }

    fn cand(id: i64, priority: i64, estimate: u64) -> Candidate {
        Candidate { id, priority, waiting_since: 0.0, estimate, urgent: false }
    }

    fn budget(cap: u64, used: u64) -> Budget {
        Budget { five_hour: Some(Room { cap, used, resets: Some(20_000.0) }), seven_day: None }
    }

    fn run(p: &Plan) -> Option<i64> {
        if let Choice::Run { id, .. } = p.choice { Some(id) } else { None }
    }

    const NOW: f64 = 1_000.0;

    #[test]
    fn without_token_caps_the_queue_order_decides() {
        let c = [cand(3, 0, 500_000), cand(1, 5, 900_000), cand(2, 0, 1)];
        let p = pick(&c, &Budget::default(), None, false, NOW);
        assert_eq!((run(&p), p.low), (Some(1), false));
        assert_eq!(pick(&[], &Budget::default(), None, false, NOW).choice, Choice::Empty);
    }

    #[test]
    fn a_task_that_does_not_fit_waits_with_a_reason_and_a_smaller_one_goes_first() {
        // 900k cap, 760k used: 140k left, 90k of it kept for urgent work.
        let b = budget(900_000, 760_000);
        let c = [cand(1, 5, 120_000), cand(2, 0, 30_000)];
        let p = pick(&c, &b, None, false, NOW);
        assert_eq!(run(&p), Some(2), "the top task doesn't fit, so the smaller one starts");
        assert_eq!(p.waits.len(), 1);
        let why = &p.waits[0].1;
        assert!(why.starts_with("waits for the 5-hour window: needs ~120k, 50k left after the 90k kept for urgent work, resets "), "{why}");
        // Nothing fits: the first task's reason, until the reset.
        let p = pick(&[cand(1, 5, 120_000), cand(2, 0, 60_000)], &b, None, false, NOW);
        let Choice::Wait { until, reason } = p.choice else { panic!() };
        assert_eq!(until, 20_000.0);
        assert!(reason.starts_with("#1 waits for the 5-hour window"), "{reason}");
        assert_eq!(p.waits.len(), 2);
    }

    #[test]
    fn urgent_work_may_use_the_reserve_and_nothing_goes_past_the_cap() {
        let b = budget(1_000_000, 920_000); // 80k left, all of it the reserve (100k)
        let fix = Candidate { urgent: true, ..cand(1, 0, 50_000) };
        assert_eq!(run(&pick(&[cand(2, 9, 10_000), fix.clone()], &b, None, false, NOW)), Some(1));
        let too_big = Candidate { estimate: 90_000, ..fix };
        assert!(matches!(pick(&[too_big], &b, None, false, NOW).choice, Choice::Wait { .. }));
    }

    #[test]
    fn low_mode_prefers_cheap_work_within_a_priority_and_has_hysteresis() {
        let c = [cand(1, 0, 60_000), cand(2, 0, 20_000), cand(3, 1, 50_000)];
        // 25% left: not low, so the queue order decides.
        let p = pick(&c, &budget(1_000_000, 750_000), None, false, NOW);
        assert_eq!((run(&p), p.low), (Some(3), false));
        // 20% left: low. Priority still comes first, then the cheapest.
        let p = pick(&c[..2], &budget(1_000_000, 800_000), None, false, NOW);
        assert_eq!((run(&p), p.low), (Some(2), true));
        assert_eq!(run(&pick(&c, &budget(1_000_000, 800_000), None, false, NOW)), Some(3));
        // Once low, it stays low until 30% is left.
        assert!(pick(&c, &budget(1_000_000, 750_000), None, true, NOW).low);
        assert!(!pick(&c, &budget(1_000_000, 690_000), None, true, NOW).low);
    }

    #[test]
    fn work_that_needs_no_tokens_runs_at_a_spent_budget_and_behind_a_closed_gate() {
        let spent = budget(900_000, 900_000);
        let c = [cand(1, 9, 30_000), cand(2, 0, 0)];
        let p = pick(&c, &spent, None, false, NOW);
        assert_eq!(run(&p), Some(2));
        assert!(p.waits[0].1.contains("needs ~30k, 0 left"), "{:?}", p.waits);
        let p = pick(&c, &Budget::default(), Some((5_000.0, "the 5-hour limit is used up")), false, NOW);
        assert_eq!(run(&p), Some(2));
        let p = pick(&c[..1], &Budget::default(), Some((5_000.0, "the 5-hour limit is used up")), false, NOW);
        assert_eq!(p.choice, Choice::Wait { until: 5_000.0, reason: "#1 the 5-hour limit is used up".into() });
    }

    #[test]
    fn a_task_that_waited_too_long_holds_back_other_work_but_not_urgent_work() {
        let b = budget(1_000_000, 700_000);
        let old = Candidate { waiting_since: NOW - STARVE_SECS, ..cand(1, 0, 500_000) };
        let p = pick(&[old.clone(), cand(2, 0, 10_000)], &b, None, false, NOW);
        let Choice::Wait { until, .. } = &p.choice else { panic!("{p:?}") };
        assert_eq!(*until, 20_000.0);
        assert_eq!(p.waits[1].1, "waits behind #1, which has waited 6 hours for the budget");
        let fix = Candidate { urgent: true, ..cand(3, 0, 10_000) };
        assert_eq!(run(&pick(&[old.clone(), fix], &b, None, false, NOW)), Some(3));
        // A task that waited less long does not hold anything back.
        let young = Candidate { waiting_since: NOW - 60.0, ..old };
        assert_eq!(run(&pick(&[young, cand(2, 0, 10_000)], &b, None, false, NOW)), Some(2));
    }

    #[test]
    fn a_task_bigger_than_a_window_runs_when_the_window_is_fresh() {
        let huge = cand(1, 0, 5_000_000);
        assert_eq!(run(&pick(std::slice::from_ref(&huge), &budget(900_000, 0), None, false, NOW)), Some(1));
        let p = pick(&[huge], &budget(900_000, 1), None, false, NOW);
        assert!(p.waits[0].1.contains("needs ~810k"), "{:?}", p.waits);
        // Without a reading the reset is unknown, so the picker looks again later.
        let rolling = Budget { five_hour: Some(Room { cap: 100, used: 100, resets: None }), seven_day: None };
        let Choice::Wait { until, reason } = pick(&[cand(1, 0, 50)], &rolling, None, false, NOW).choice else { panic!() };
        assert_eq!(until, NOW + UNKNOWN_RESET_WAIT);
        assert!(reason.ends_with("tokens free up as older runs leave the window"), "{reason}");
    }

    #[test]
    fn the_seven_day_window_counts_too() {
        let b = Budget { five_hour: Some(Room { cap: 900_000, used: 0, resets: Some(9_000.0) }), seven_day: Some(Room { cap: 4_500_000, used: 4_400_000, resets: Some(99_000.0) }) };
        let Choice::Wait { until, reason } = pick(&[cand(1, 0, 40_000)], &b, None, false, NOW).choice else { panic!() };
        assert_eq!(until, 99_000.0);
        assert!(reason.contains("7-day window"), "{reason}");
    }

    #[test]
    fn from_the_store_fixes_and_answered_tasks_are_urgent_and_estimates_learn_from_runs() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let add = |title: &str, kind: &str, round: i64| s.add_task(&NewTask { product: "shop", role: "engineer", title, kind, round, ..Default::default() }, 0.0).unwrap();
        let plain = add("Build search", "work", 0);
        let fix = add("Fix: Build search", "work", 1);
        let review = add("Review: Build search", "review", 1);
        let asked = add("Pick a colour", "work", 0);
        s.wait_for_founder(asked, Some("Which colour?"), None, 1.0).unwrap();
        s.reply(asked, "blue", 2.0).unwrap();
        for _ in 0..3 {
            s.add_run(&Run { task: plain, input: 9_000, output: 1_000, outcome: "done".into(), ..Default::default() }).unwrap();
        }
        let tasks = s.ready_tasks_except(&[]).unwrap();
        let c = candidates(&s, &tasks, &|t| t.id == review).unwrap();
        let of = |id: i64| c.iter().find(|c| c.id == id).unwrap().clone();
        assert_eq!((of(plain).estimate, of(plain).urgent), (10_000, false));
        assert_eq!((of(fix).estimate, of(fix).urgent), (30_000, true));
        assert_eq!(of(review).estimate, 0);
        assert!(of(asked).urgent);
    }

    #[test]
    fn would_tells_why_the_next_task_waits_and_report_shows_the_budget() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let p = limits::Plan::Max5.profile();
        let now = 1_000.0;
        let l = limits::Limits { five_hour: Some(limits::Window { used_pct: 10.0, resets_at: 5_000.0, allowed: true }), seven_day: None };
        s.put("limits", &serde_json::to_string(&l).unwrap()).unwrap();
        let caps = Caps { max_tokens_5h: Some(100_000), ..Default::default() };
        assert_eq!(would(&s, &p, &caps, now).unwrap(), Decision::Go, "an empty queue waits for nothing");
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", ..Default::default() }, 0.0).unwrap();
        s.add_run(&Run { task: id, ended: now - 10.0, input: 50_000, output: 5_000, outcome: "failed".into(), ..Default::default() }).unwrap();
        let Decision::Sleep { until, reason, .. } = would(&s, &p, &caps, now).unwrap() else { panic!() };
        assert_eq!(until, 5_000.0);
        assert!(reason.starts_with(&format!("#{id} waits for the 5-hour window: needs ~40k, 35k left after the 10k kept")), "{reason}");
        let lines = report(&s, &p, &caps, now).unwrap();
        assert!(lines[0].starts_with("jazari's budget: 5-hour 45k of 100k left (resets "), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with(&format!("#{id} waits for the 5-hour window"))), "{lines:?}");
        assert!(report(&s, &p, &Caps::default(), now).unwrap().is_empty());
        let status = status_lines(&s, &p, &caps, now).unwrap();
        assert_eq!(status.len(), 2, "{status:?}");
        assert!(status[1].starts_with(&format!("Next task: #{id} waits for the 5-hour window")), "{status:?}");
    }

    #[test]
    fn with_several_tokens_the_first_that_runs_wins_else_the_earliest_wait() {
        let plan = |choice: Choice| Plan { choice, waits: Vec::new(), low: false };
        let wait = |until: f64| plan(Choice::Wait { until, reason: String::new() });
        let plans = vec![("a".to_string(), wait(9.0)), ("b".to_string(), wait(5.0))];
        assert_eq!(pick_tokens(&plans).unwrap().0, "b");
        let plans = vec![("a".to_string(), wait(9.0)), ("b".to_string(), plan(Choice::Run { id: 1, estimate: 1 }))];
        assert_eq!(pick_tokens(&plans).unwrap().0, "b");
        assert_eq!(pick_tokens(&[("a".to_string(), plan(Choice::Empty))]).unwrap().0, "a");
        assert!(pick_tokens(&[]).is_none());
    }
}
