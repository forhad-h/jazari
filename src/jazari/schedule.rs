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
//! Everything above is kept per Claude token: each saved token ([`super::accounts`]) has its own
//! readings, refusals, plan, caps and budget. Before each task, [`choose`] picks the token and the
//! task together. The first token in the order runs the task when it can. With automatic
//! switching on, a later token runs it only when the first one is at a hard limit: Claude refused
//! its run, a window reached the point where work stops on it, or jazari's own tokens reached its
//! token cap or the task does not fit in what is left of it. Being ahead of the weekly pace is not
//! a hard limit: the pace slows work only when there is no other token to move to
//! ([`Tokens::pace`]). A setup with only the [`DEFAULT_TOKEN`] works as it did before saved tokens.
//!
//! With desk hours on ([`super::desk`]), the founder's own account ("mine") gets their stops in
//! place of the plan's reserve. In desk hours, and while the 5-hour window is kept fresh for desk
//! start, only urgent work starts on that account ([`choose`]). Other accounts keep their rules,
//! so with automatic switching on the work can move to them.

use super::accounts;
use super::desk::{self, Ceiling};
use super::limits::{self, Budget, Caps, Decision, Profile};
use super::model_choice::{self, Diff};
use super::store::{CostSample, Store, Task};
use serde_json::Value;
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

/// How much more a run above high effort is expected to use, when no run of the model is known.
/// Runs from before the effort flag used Claude Code's default effort, so up to high counts as
/// they did.
fn effort_factor(effort: Option<&str>) -> f64 {
    match effort {
        Some("xhigh") => 1.3,
        Some("max") => 1.6,
        _ => 1.0,
    }
}

/// [`estimate`] for a run of `model` at `effort`: from past runs of the same model first, else
/// from all runs, scaled by the effort.
#[allow(clippy::too_many_arguments)]
pub fn estimate_for(history: &[CostSample], kind: &str, role: &str, fix: bool, brief_len: usize, model: &str, effort: Option<&str>) -> Estimate {
    let own: Vec<CostSample> = history.iter().filter(|s| s.model == model).cloned().collect();
    let e = estimate(&own, kind, role, fix, brief_len);
    if e.samples > 0 {
        return Estimate { basis: "past runs of this model", ..e };
    }
    let e = estimate(history, kind, role, fix, brief_len);
    Estimate { tokens: (e.tokens as f64 * effort_factor(effort)).round() as u64, ..e }
}

/// A fix that unblocks a merge, or a task the founder answered: it may use the reserve.
pub fn urgent(store: &Store, t: &Task) -> anyhow::Result<bool> {
    if t.kind == "work" && (t.title.starts_with("Fix: ") || t.title.starts_with("Resolve conflicts: ")) {
        return Ok(true);
    }
    Ok(t.answered_by.is_none() && store.last_answer(t.id)?.is_some_and(|a| a.source != "jazari"))
}

/// A ready task as the picker sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub id: i64,
    pub priority: i64,
    /// Since when it waits in the queue.
    pub waiting_since: f64,
    /// The estimated tokens; 0 for work that needs none.
    pub estimate: u64,
    pub urgent: bool,
    /// The model the task needs, named when it waits: `Opus`.
    pub model: Option<&'static str>,
    /// Why the task can't start now whatever the budget, and until when.
    pub blocked: Option<(String, f64)>,
    /// The task on each token, in the order of the tokens. Empty: the same on every token.
    pub fits: Vec<Fit>,
}

/// A task on one token: the model and effort it runs with there, its estimate, and why it can't
/// start there now, if it can't.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub choice: model_choice::Choice,
    pub estimate: u64,
    pub blocked: Option<(String, f64)>,
}

impl Candidate {
    /// The candidate as token `i` sees it.
    fn on(&self, i: usize) -> Candidate {
        match self.fits.get(i) {
            Some(f) => Candidate { estimate: f.estimate, model: Some(model_choice::short(f.choice.model)), blocked: f.blocked.clone(), fits: Vec::new(), ..self.clone() },
            None => Candidate { fits: Vec::new(), ..self.clone() },
        }
    }
}

/// The ready tasks, in queue order, as candidates. `free` says which need no tokens, and `diff`
/// gives what a task's branch changes so far, when it has one.
///
/// Each task gets its model and effort on each token ([`model_choice::choose`]). The strongest
/// choice over the tokens is the one the task needs: a token whose plan can't reach it does not
/// run the task, so the task never moves to a weaker model. Near the stop point of the 5-hour
/// window, a task waits unless the window has room for a run of its model.
pub fn candidates(store: &Store, tasks: &[Task], free: &dyn Fn(&Task) -> bool, on: &[OnToken], diff: &dyn Fn(&Task) -> Option<Diff>, now: f64) -> anyhow::Result<Vec<Candidate>> {
    let history = store.cost_history(HISTORY)?;
    let rooms: Vec<Option<(f64, f64)>> =
        on.iter().map(|o| limits::room_5h(&o.reading, &o.token.profile, &o.token.caps, o.desk.as_ref().map(|d| d.stop_5h), now)).collect();
    let allowed: Vec<Vec<&'static str>> = on.iter().map(|o| model_choice::allowed(store, o.token.profile.plan, &o.token.id, now)).collect();
    tasks
        .iter()
        .map(|t| {
            let fix = t.kind == "work" && t.round > 0;
            let base = Candidate { id: t.id, priority: t.priority, waiting_since: t.updated, urgent: urgent(store, t)?, ..Default::default() };
            if free(t) {
                return Ok(base);
            }
            let signals = model_choice::Signals::of(t, diff(t).as_ref());
            let step = model_choice::step(store, &signals.bucket(), &super::personas::resolve(&t.role));
            let failures = model_choice::failures(store, t);
            let choices: Vec<model_choice::Choice> =
                on.iter().zip(&allowed).map(|(o, a)| model_choice::choose(&signals, step, failures, a, model_choice::effort_ok(store, &o.token.id, now))).collect();
            let best = choices.iter().max_by_key(|c| c.strength()).cloned();
            let fits: Vec<Fit> = choices
                .into_iter()
                .zip(on)
                .zip(&rooms)
                .map(|((choice, o), room)| {
                    let estimate = estimate_for(&history, &t.kind, &t.role, fix, t.brief.len(), choice.model, choice.effort).tokens;
                    let name = model_choice::short(choice.model);
                    let blocked = match (&best, room) {
                        (Some(b), _) if b.strength() > choice.strength() => {
                            Some((format!("paused: {} needed, {} can't use it", model_choice::short(b.model), o.token.name), now + UNKNOWN_RESET_WAIT))
                        }
                        (_, Some((left, resets))) if *left < model_choice::room(store, choice.model) => {
                            Some((format!("paused: {name} needed, 5h window resets in {}", model_choice::wait_text(resets - now)), *resets))
                        }
                        _ => None,
                    };
                    Fit { choice, estimate, blocked }
                })
                .collect();
            let estimate = fits.first().map_or_else(|| estimate(&history, &t.kind, &t.role, fix, t.brief.len()).tokens, |f| f.estimate);
            Ok(Candidate { estimate, fits, ..base })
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
    if let Some(b) = &c.blocked {
        return Some(b.clone());
    }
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
        // A task whose model is known names it, and when the window resets.
        if let Some(model) = c.model {
            let when = room.resets.map_or(when, |t| format!("resets in {}", model_choice::wait_text(t - now)));
            return Some((format!("paused: {model} needed, {name} window {when} (needs ~{}, {} left{after})", count(need), count(usable)), until));
        }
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

/// One Claude token the work can run on, with its own caps and its plan's profile.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub id: String,
    pub name: String,
    pub caps: Caps,
    /// The account's plan. Its reserve for the founder's own sessions is kept only on an account
    /// that those sessions use too ([`token_profile`]).
    pub profile: Profile,
}

/// The tokens to schedule on, in the order of use, and whether a task may run on a later token
/// when the first one can't run it now.
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub list: Vec<Token>,
    pub auto_switch: bool,
}

impl Token {
    /// Whether the founder's own sessions use this account too. Only such an account keeps the
    /// plan's reserve ([`token_profile`]).
    pub fn mine(&self) -> bool {
        self.profile == token_profile(self.profile.plan, true)
    }
}

impl Tokens {
    /// One `default` token with these caps and this profile: a setup from before saved tokens.
    #[cfg(test)]
    pub fn single(caps: Caps, profile: Profile) -> Tokens {
        Tokens { list: vec![Token { id: DEFAULT_TOKEN.into(), name: DEFAULT_TOKEN.into(), caps, profile }], auto_switch: false }
    }

    /// Whether the founder sees the tokens' names: with several tokens, or one that is not the
    /// `default` one. A setup with only the `default` token shows what it showed before.
    pub fn named(&self) -> bool {
        self.list.len() > 1 || self.list.first().is_some_and(|t| t.id != DEFAULT_TOKEN)
    }

    /// Whether the weekly pace may slow work: only when the work can't move to another token
    /// (one token, or automatic switching off). With several tokens and switching on, a token
    /// keeps the work until a hard limit, so the work does not change tokens every half hour.
    pub fn pace(&self) -> bool {
        !self.auto_switch || self.list.len() < 2
    }
}

/// A plan's profile on one account. The plan's reserve is for the founder's own sessions, so it
/// is kept only on an account that they use too (`mine`). On an account that only jazari uses,
/// work goes on up to [`accounts::FULL_PCT`] of each window, or up to the token's caps.
pub fn token_profile(plan: limits::Plan, mine: bool) -> Profile {
    let p = plan.profile();
    let r = 100.0 - accounts::FULL_PCT;
    if mine { p } else { Profile { reserve_5h: r, reserve_7d: r, ..p } }
}

/// The saved tokens from the `jazari` settings object: those with "use" on and a secret stored
/// (`stored`), in their order. Each token has the plan and the caps of its own entry (`plan`,
/// `caps`). The `default` token keeps `jazari.plan` and the caps at the top level, which come in
/// as `plan` and `caps`.
pub fn tokens_from(j: &Value, caps: &Caps, plan: limits::Plan, stored: &dyn Fn(&str) -> bool) -> Tokens {
    let list = accounts::claude_tokens(j)
        .into_iter()
        .filter(|t| t.use_it && stored(&t.id))
        .map(|t| {
            let (caps, plan) = if t.id == DEFAULT_TOKEN {
                (*caps, plan)
            } else {
                (Caps { pace_off: caps.pace_off, ..t.extra.get("caps").map(Caps::from_settings).unwrap_or_default() }, t.plan.as_deref().and_then(limits::Plan::parse).unwrap_or(limits::Plan::Pro))
            };
            Token { profile: token_profile(plan, t.mine), id: t.id, name: t.name, caps }
        })
        .collect();
    Tokens { list, auto_switch: accounts::auto_switch(j) }
}

/// The saved tokens now, from `settings.json` and the Keychain. Read again on each tick, so a
/// change takes effect at the next task with no restart.
#[cfg(not(test))]
pub fn saved() -> Tokens {
    use super::secrets;
    use std::collections::HashMap;
    use std::sync::Mutex;
    // Whether each token's secret is stored, kept for a minute: the Build view reads the tokens
    // every two seconds, and each Keychain read starts a process. A run reads its secret again
    // just before it starts.
    static STORED: Mutex<Option<(f64, HashMap<String, bool>)>> = Mutex::new(None);
    let now = crate::now();
    let stored = |id: &str| {
        let mut cache = STORED.lock().unwrap_or_else(|e| e.into_inner());
        if cache.as_ref().is_none_or(|(at, _)| now - at > 60.0) {
            *cache = Some((now, HashMap::new()));
        }
        let Some((_, known)) = cache.as_mut() else { return false };
        *known.entry(id.to_string()).or_insert_with(|| secrets::get(&secrets::claude_token_service(id)).is_some())
    };
    tokens_from(&accounts::settings(), &limits::caps(), limits::plan(), &stored)
}

/// One `default` token in tests, so that a test never reads the real settings or the Keychain.
#[cfg(test)]
pub fn saved() -> Tokens {
    Tokens::single(Caps::default(), limits::Plan::Pro.profile())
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

/// What stops new work on one token now: until when, why, and the key that names the stop, so it
/// is announced once.
pub type Gate = (f64, String, String);

/// One token as the scheduler sees it before a task: its stop, if any, and its budget.
pub struct OnToken<'a> {
    pub token: &'a Token,
    pub gate: Option<Gate>,
    /// What desk hours allow on this token: only on the founder's own account, with desk hours on.
    pub desk: Option<Ceiling>,
    /// The usage reading that the stops use ([`reading`]).
    pub reading: limits::Limits,
    pub budget: Budget,
    pub was_low: bool,
}

/// A token's state now, from its own readings, refusals, caps and runs (`limits:<id>`,
/// `backoff_until:<id>`, [`limits::spent_on`]). `named`: the stop's reason names the token.
/// `pace`: whether the weekly pace may stop it ([`Tokens::pace`]).
pub fn on_token<'a>(store: &Store, token: &'a Token, named: bool, pace: bool, now: f64) -> OnToken<'a> {
    let setting = desk::settings();
    let l = reading(store, token, &setting, now);
    let desk = desk_ceiling(&l, store, token, &setting, now);
    let gate = match limits::backoff_until(store, &token.id).filter(|t| *t > now) {
        Some(until) => Some((until, "a usage limit refused the last run".to_string(), format!("backoff:{until:.0}"))),
        None => match limits::check_token(store, &l, &token.profile, &token.caps, &token.id, pace, desk.as_ref(), now) {
            Decision::Sleep { until, reason, key } => Some((until, reason, key)),
            Decision::Go => None,
        },
    };
    // Each token's stop is announced on its own.
    let gate = gate.map(|(until, reason, key)| match named {
        true => (until, format!("{}: {reason}", token.name), format!("{}:{key}", token.id)),
        false => (until, reason, key),
    });
    OnToken { token, gate, desk, reading: l, budget: limits::budget(store, &token.caps, &token.id, now), was_low: was_low(store, &token.id) }
}

/// The usage reading that the stops on a token use. With desk hours on, on the founder's own
/// account, it is the newer of jazari's own last run there and the founder's status line
/// ([`desk::freshest`]). Otherwise it is jazari's own reading, as before.
pub fn reading(store: &Store, token: &Token, setting: &desk::Desk, now: f64) -> limits::Limits {
    let own = limits::reading_on(store, &token.id);
    if !setting.on || !token.mine() {
        return own;
    }
    desk::freshest(store, &token.id, &own, desk::founder_seen().as_ref(), now)
}

/// What desk hours allow on a token now, from the saved setting: None when they are off, or on
/// an account that the founder's own sessions don't use.
pub fn desk_now(store: &Store, token: &Token, now: f64) -> Option<Ceiling> {
    let setting = desk::settings();
    desk_ceiling(&reading(store, token, &setting, now), store, token, &setting, now)
}

/// What desk hours allow on a token with the reading `l`: None when they are off, or on an
/// account that the founder's own sessions don't use.
fn desk_ceiling(l: &limits::Limits, store: &Store, token: &Token, setting: &desk::Desk, now: f64) -> Option<Ceiling> {
    if !setting.on || !token.mine() {
        return None;
    }
    let reserve = (token.profile.reserve_5h, token.profile.reserve_7d);
    desk::ceiling(setting, now, l, desk::per_day(store).0, reserve)
}

/// The candidate on a token whose desk hours hold new work: a task that needs tokens and is not
/// urgent waits until the hold ends.
fn held(mut c: Candidate, o: &OnToken) -> Candidate {
    if let Some((until, why)) = o.desk.as_ref().and_then(|d| d.hold.clone())
        && !c.urgent
        && c.estimate > 0
        && c.blocked.is_none()
    {
        c.blocked = Some((why, until));
    }
    c
}

/// Why no task can run when no token is saved with "use" on and a secret stored.
pub const NO_TOKEN: &str = "no Claude login token is stored: run `claude setup-token`, then `jazari build claude add <name>`";
/// How long to wait before looking for a stored token again.
const NO_TOKEN_WAIT: f64 = 600.0;

/// The scheduler's choice before a task, over every usable token.
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    /// The token the task runs on, as a place in the list; None when no token is usable.
    pub token: Option<usize>,
    /// The plan on that token.
    pub plan: Plan,
    /// Automatic switching chose a later token, because the first one is at a hard limit.
    pub auto: bool,
    /// Each token's own plan, in order, so each one's low mode is remembered.
    pub plans: Vec<Plan>,
}

/// Chooses the token and the task, before the task starts. This is the one place that decides
/// which token a task runs on.
/// - The first token in the order, when a task can run on it.
/// - Else, only with automatic switching on, the next token in the order on which a task can run.
///   A token's stop here is always a hard limit, since [`on_token`] leaves out the weekly pace
///   when switching is possible.
/// - Else the work waits: for the first token with switching off, and for the token that frees
///   first with it on.
///
/// With no task ready, the token in use is the first one that is not stopped (switching on), or
/// the first one. A token is passed over only while its own stop lasts, so the work comes back to
/// the first token once its window resets, and a token changes at most once per reset.
pub fn choose(cands: &[Candidate], on: &[OnToken], auto_switch: bool, named: bool, now: f64) -> Chosen {
    let plans: Vec<Plan> = on
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mine: Vec<Candidate> = cands.iter().map(|c| held(c.on(i), o)).collect();
            pick(&mine, &o.budget, o.gate.as_ref().map(|(u, r, _)| (*u, r.as_str())), o.was_low, now)
        })
        .collect();
    if plans.is_empty() {
        let plan = pick(cands, &Budget::default(), Some((now + NO_TOKEN_WAIT, NO_TOKEN)), false, now);
        return Chosen { token: None, plan, auto: false, plans };
    }
    let runs = |i: &usize| matches!(plans[*i].choice, Choice::Run { .. });
    let until = |i: usize| if let Choice::Wait { until, .. } = plans[i].choice { until } else { f64::MAX };
    let i = if runs(&0) || !auto_switch {
        0
    } else if let Some(i) = (1..plans.len()).find(runs) {
        i
    } else if plans[0].choice == Choice::Empty {
        (0..on.len()).find(|&i| on[i].gate.is_none()).unwrap_or(0)
    } else {
        (0..plans.len()).min_by(|a, b| until(*a).total_cmp(&until(*b))).unwrap_or(0)
    };
    let mut plan = plans[i].clone();
    // A wait for the budget names the token; a stop names it already.
    if let (true, None, Choice::Wait { reason, .. }) = (named, &on[i].gate, &mut plan.choice) {
        *reason = format!("{} ({})", reason, on[i].token.name);
    }
    Chosen { token: Some(i), plan, auto: i > 0, plans }
}

/// What the supervisor would do now. For `/limits`, `/status` and the Build view, which can't see
/// the repos, so a judge whose branch moved counts at its estimate.
pub struct Outlook<'a> {
    pub on: Vec<OnToken<'a>>,
    pub chosen: Chosen,
    pub auto_switch: bool,
    pub named: bool,
}

pub fn outlook<'a>(store: &Store, tokens: &'a Tokens, now: f64) -> anyhow::Result<Outlook<'a>> {
    let named = tokens.named();
    let on: Vec<OnToken> = tokens.list.iter().map(|t| on_token(store, t, named, tokens.pace(), now)).collect();
    let tasks = store.ready_tasks_except(&[])?;
    let cands = candidates(store, &tasks, &|_| false, &on, &|_| None, now)?;
    let chosen = choose(&cands, &on, tokens.auto_switch, named, now);
    Ok(Outlook { on, chosen, auto_switch: tokens.auto_switch, named })
}

impl Outlook<'_> {
    /// The token the next task runs on: the token in use.
    pub fn in_use(&self) -> Option<&Token> {
        self.chosen.token.map(|i| self.on[i].token)
    }

    /// Whether a task would start now, or why it would wait: the token's stop first, then the
    /// budget.
    pub fn decision(&self) -> Decision {
        let Some(i) = self.chosen.token else {
            return Decision::Sleep { until: f64::MAX, reason: NO_TOKEN.into(), key: "no-token".into() };
        };
        match (&self.on[i].gate, &self.chosen.plan.choice) {
            (Some((until, reason, key)), _) => Decision::Sleep { until: *until, reason: reason.clone(), key: key.clone() },
            (None, Choice::Wait { until, reason }) => Decision::Sleep { until: *until, reason: reason.clone(), key: format!("budget:{until:.0}") },
            _ => Decision::Go,
        }
    }

    /// The lines that name the tokens: the one in use, then one line per token with its usage,
    /// its budget left with the resets, and until when it waits.
    pub fn token_lines(&self, store: &Store, now: f64) -> Vec<String> {
        let name = self.in_use().map_or("none", |t| t.name.as_str());
        let switching = if self.auto_switch { "on" } else { "off" };
        let why = if self.chosen.auto { ", because the tokens before it are at a limit" } else { "" };
        let mut out = vec![format!("Claude token in use: {name}{why} (automatic switching {switching})")];
        for (i, o) in self.on.iter().enumerate() {
            out.push(format!("  {}", token_line(store, o, self.chosen.token == Some(i), now)));
        }
        out
    }
}

/// [`Outlook::decision`] now.
#[cfg(test)]
pub fn would(store: &Store, tokens: &Tokens, now: f64) -> anyhow::Result<Decision> {
    Ok(outlook(store, tokens, now)?.decision())
}

/// Whether the reason of a wait for a task ([`Choice::Wait`]) comes only from jazari's own token
/// budget: the reason names a capped window of jazari's tokens. A wait that comes from the
/// account's usage, or from a model that a token can't use, names no such window.
pub fn is_budget_wait(reason: &str) -> bool {
    reason.contains("-hour window") || reason.contains("7-day window")
}

/// The store key of the supervisor's last decision.
const DECISION: &str = "supervisor:decision";
/// The store key of the time when the supervisor's decision and the current settings first
/// disagreed.
const DISAGREE: &str = "supervisor:disagree";
/// How long the supervisor's last decision may disagree with the current settings before the
/// founder gets a note: 5 minutes, which is one long sleep of the supervisor loop.
pub const STALE_SECS: f64 = 300.0;

/// Keeps what the supervisor decided at the end of a tick: `sleeping` is true when it decided to
/// wait for usage or budget. [`note_stale`] compares it with the settings.
pub fn record_decision(store: &Store, sleeping: bool, now: f64) {
    if let Err(e) = store.put(DECISION, &serde_json::json!({ "at": now, "sleeping": sleeping }).to_string()) {
        eprintln!("jazari: can't keep the supervisor's last decision: {e:#}");
    }
}

/// Writes the note `supervisor.stale` when the supervisor runs, its last decision was to wait, and
/// the current settings say that a task can start, for more than [`STALE_SECS`]. This is the
/// dashboard's "jazari would start a task now" ([`Outlook::decision`]) against the supervisor's
/// own last decision. One event for one decision: the state is the decision's time. True when it
/// wrote the event.
pub fn note_stale(store: &Store, tokens: &Tokens, now: f64) -> anyhow::Result<bool> {
    let last: Option<(f64, bool)> = store.get(DECISION)?.and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).map(|v| (v["at"].as_f64().unwrap_or(0.0), v["sleeping"].as_bool().unwrap_or(false)));
    let disagree = match last {
        Some((_, true)) if super::supervisor_running(store, now) => {
            let o = outlook(store, tokens, now)?;
            matches!(o.chosen.plan.choice, Choice::Run { .. }) && o.decision() == Decision::Go
        }
        _ => false,
    };
    let (Some((at, _)), true) = (last, disagree) else {
        store.put(DISAGREE, "")?;
        return Ok(false);
    };
    // A newer decision that still disagrees starts the time again.
    let since = store.get(DISAGREE)?.and_then(|t| t.parse::<f64>().ok()).filter(|since| *since >= at);
    let Some(since) = since else {
        store.put(DISAGREE, &now.to_string())?;
        return Ok(false);
    };
    if now - since < STALE_SECS {
        return Ok(false);
    }
    let line = format!("The supervisor decided at {} to wait, but a task can start now. It may not know about a change of settings.", super::supervisor::clock(at));
    super::ledger::note_event(store, crate::control::notes::STALE, "supervisor", &format!("{at:.0}"), None, None, &line, serde_json::json!({}), now)
}

/// One token on one line: its name, its last usage with the 5-hour reset, its budget left with
/// the resets, and until when it waits.
pub fn token_line(store: &Store, o: &OnToken, in_use: bool, now: f64) -> String {
    let l = limits::reading_on(store, &o.token.id);
    let pct = |name: &str, w: Option<limits::Window>, reset: bool| match w.filter(|w| w.resets_at > now) {
        Some(w) if reset => format!("{name} {:.0}% (resets {})", w.used_pct, super::supervisor::clock(w.resets_at)),
        Some(w) => format!("{name} {:.0}%", w.used_pct),
        None => format!("{name} no reading"),
    };
    let mark = if in_use { "▸ " } else { "" };
    let mut parts = vec![format!("{mark}{}: {} · {}", o.token.name, pct("5h", l.five_hour, true), pct("7d", l.seven_day, false))];
    if let Some(b) = budget_line(&o.budget) {
        parts.push(b.replacen("jazari's budget: ", "budget ", 1));
    }
    if let Some((until, ..)) = &o.gate {
        parts.push(format!("waits until {}", super::supervisor::clock(*until)));
    }
    parts.join(" · ")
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

const RESERVE_LINE: &str = "of each token cap is kept for fixes that unblock a merge and for tasks you answered.";

/// The lines `/limits` adds: the tokens (when they are named), the budget left, the reserve, low
/// mode, and why tasks wait on the token in use. With only the `default` token and no token caps,
/// none.
pub fn report(store: &Store, tokens: &Tokens, now: f64) -> anyhow::Result<Vec<String>> {
    let o = outlook(store, tokens, now)?;
    let mut out = Vec::new();
    let budgets = o.on.iter().any(|t| budget_line(&t.budget).is_some());
    // What desk hours do now on the founder's own account, and the share kept per office day.
    if let Some(c) = o.on.iter().find_map(|t| t.desk.as_ref()) {
        out.push(c.line.clone());
        let (pct, basis) = desk::per_day(store);
        out.push(format!("Your use per office day: about {pct:.0}% of the 7-day window ({basis})."));
    }
    if o.named {
        out.extend(o.token_lines(store, now));
    } else if let Some(line) = o.on.first().and_then(|t| budget_line(&t.budget)) {
        out.push(line);
    }
    if budgets {
        out.push(format!("{RESERVE_PCT:.0}% {RESERVE_LINE}"));
    }
    if let Some(i) = o.chosen.token.filter(|i| budget_line(&o.on[*i].budget).is_some()) {
        let plan = &o.chosen.plans[i];
        if plan.low {
            out.push(format!("Low budget: less than {LOW_PCT:.0}% is left, so only tasks that fit start, the cheapest first."));
        }
        out.extend(plan.waits.iter().take(5).map(|(id, why)| format!("#{id} {why}")));
    }
    Ok(out)
}

/// The lines `/status` adds: the tokens (when they are named), the budget left with its resets,
/// and why the next task waits. With only the `default` token, the budget and the wait only with
/// token caps.
pub fn status_lines(store: &Store, tokens: &Tokens, now: f64) -> anyhow::Result<Vec<String>> {
    let o = outlook(store, tokens, now)?;
    let mut out = Vec::new();
    if o.named {
        out.extend(o.token_lines(store, now));
    } else {
        let Some(line) = o.on.first().and_then(|t| budget_line(&t.budget)) else { return Ok(out) };
        out.push(line);
    }
    if let Choice::Wait { reason, .. } = &o.chosen.plan.choice {
        out.push(format!("Next task: {reason}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::limits::Room;
    use super::super::store::{NewTask, Run};

    fn sample(kind: &str, role: &str, fix: bool, tokens: u64, brief_len: usize) -> CostSample {
        CostSample { kind: kind.into(), role: role.into(), fix, tokens, brief_len, model: String::new() }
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
    fn an_estimate_uses_runs_of_the_same_model_else_scales_by_effort() {
        let mut h: Vec<CostSample> = (0..3).map(|_| sample("work", "engineer", false, 10_000, 0)).collect();
        assert_eq!(estimate_for(&h, "work", "engineer", false, 0, "claude-opus-5-5", Some("max")).tokens, 16_000);
        assert_eq!(estimate_for(&h, "work", "engineer", false, 0, "claude-opus-5-5", Some("high")).tokens, 10_000);
        assert_eq!(estimate_for(&h, "work", "engineer", false, 0, "claude-sonnet-5-5", Some("medium")).tokens, 10_000);
        h.extend((0..3).map(|_| CostSample { model: "claude-opus-5-5".into(), ..sample("work", "engineer", false, 25_000, 0) }));
        let e = estimate_for(&h, "work", "engineer", false, 0, "claude-opus-5-5", Some("max"));
        assert_eq!((e.tokens, e.basis), (25_000, "past runs of this model"));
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
        Candidate { id, priority, waiting_since: 0.0, estimate, ..Default::default() }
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
    fn only_a_wait_for_jazari_s_own_budget_is_named_as_one() {
        let b = Budget { five_hour: Some(Room { cap: 900_000, used: 900_000, resets: Some(9_000.0) }), seven_day: None };
        let Choice::Wait { reason, .. } = pick(&[cand(1, 0, 40_000)], &b, None, false, NOW).choice else { panic!() };
        assert!(is_budget_wait(&reason), "{reason}");
        let with_model = Candidate { model: Some("Opus"), ..cand(1, 0, 40_000) };
        let Choice::Wait { reason, .. } = pick(&[with_model], &b, None, false, NOW).choice else { panic!() };
        assert!(is_budget_wait(&reason), "{reason}");
        // The account's usage and a token that can't use the model are not the budget.
        for reason in ["#1 paused: Opus needed, 5h window resets in 2h 9m", "#1 paused: Opus needed, work can't use it", "#1 waits behind #2, which has waited 5 hours for the budget"] {
            assert!(!is_budget_wait(reason), "{reason}");
        }
    }

    fn running_supervisor(s: &Store, now: f64) {
        s.put("supervisor:alive", &now.to_string()).unwrap();
    }

    fn stale_events(s: &Store) -> usize {
        super::super::feed::recent(s, 50).unwrap().iter().filter(|e| e.kind == crate::control::notes::STALE).count()
    }

    #[test]
    fn a_decision_to_wait_that_the_settings_no_longer_give_is_noted_once_after_five_minutes() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Add login", ..Default::default() }, 0.0).unwrap();
        let tokens = Tokens::single(Caps::default(), limits::Plan::Max5.profile());
        let now = 10_000.0;
        // The supervisor decided to wait. A task can start under the current settings.
        record_decision(&s, true, now);
        running_supervisor(&s, now);
        assert!(!note_stale(&s, &tokens, now + 60.0).unwrap(), "the disagreement starts now");
        running_supervisor(&s, now + 200.0);
        assert!(!note_stale(&s, &tokens, now + 200.0).unwrap(), "less than 5 minutes");
        running_supervisor(&s, now + 400.0);
        assert!(note_stale(&s, &tokens, now + 400.0).unwrap());
        for t in [430.0, 460.0, 900.0] {
            running_supervisor(&s, now + t);
            assert!(!note_stale(&s, &tokens, now + t).unwrap(), "the same decision gives one note");
        }
        assert_eq!(stale_events(&s), 1);
        let e = super::super::feed::recent(&s, 50).unwrap().into_iter().find(|e| e.kind == crate::control::notes::STALE).unwrap();
        let note = crate::control::notes::from_event(&e, false).unwrap();
        assert!(note.kind == crate::control::notes::Kind::Stale && !crate::control::notes::pushes(&note));
        // A newer decision that is wrong again gives a new note after 5 more minutes.
        record_decision(&s, true, now + 1000.0);
        running_supervisor(&s, now + 1100.0);
        assert!(!note_stale(&s, &tokens, now + 1100.0).unwrap());
        running_supervisor(&s, now + 1500.0);
        assert!(note_stale(&s, &tokens, now + 1500.0).unwrap());
        assert_eq!(stale_events(&s), 2);
    }

    #[test]
    fn no_stale_note_when_the_supervisor_agrees_stopped_or_has_nothing_to_start() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let tokens = Tokens::single(Caps::default(), limits::Plan::Max5.profile());
        let now = 10_000.0;
        let long_after = |s: &Store| {
            running_supervisor(s, now + 400.0);
            note_stale(s, &tokens, now + 60.0).unwrap();
            running_supervisor(s, now + 1000.0);
            note_stale(s, &tokens, now + 1000.0).unwrap()
        };
        // No task is ready, so nothing could start.
        record_decision(&s, true, now);
        assert!(!long_after(&s));
        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Add login", ..Default::default() }, 0.0).unwrap();
        // The supervisor did not decide to wait.
        record_decision(&s, false, now);
        assert!(!long_after(&s));
        // The supervisor does not run.
        record_decision(&s, true, now);
        s.put("supervisor:alive", "0").unwrap();
        assert!(!note_stale(&s, &tokens, now + 60.0).unwrap() && !note_stale(&s, &tokens, now + 1000.0).unwrap());
        assert_eq!(stale_events(&s), 0);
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
        let tokens = Tokens::single(Caps::default(), limits::Plan::Max5.profile());
        let on: Vec<OnToken> = tokens.list.iter().map(|t| on_token(&s, t, false, true, 0.0)).collect();
        let c = candidates(&s, &tasks, &|t| t.id == review, &on, &|_| None, 0.0).unwrap();
        let of = |id: i64| c.iter().find(|c| c.id == id).unwrap().clone();
        assert_eq!((of(plain).estimate, of(plain).urgent), (10_000, false));
        assert_eq!((of(fix).estimate, of(fix).urgent), (30_000, true));
        assert_eq!(of(fix).fits[0].choice.line(), "Sonnet · high: fix round 1");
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
        let one = |caps: Caps| Tokens::single(caps, p);
        assert_eq!(would(&s, &one(caps), now).unwrap(), Decision::Go, "an empty queue waits for nothing");
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", ..Default::default() }, 0.0).unwrap();
        s.add_run(&Run { task: id, ended: now - 10.0, input: 50_000, output: 5_000, outcome: "failed".into(), ..Default::default() }).unwrap();
        let Decision::Sleep { until, reason, .. } = would(&s, &one(caps), now).unwrap() else { panic!() };
        assert_eq!(until, 5_000.0);
        assert_eq!(reason, format!("#{id} paused: Sonnet needed, 5-hour window resets in 1h 7m (needs ~40k, 35k left after the 10k kept for urgent work)"));
        let lines = report(&s, &one(caps), now).unwrap();
        assert!(lines[0].starts_with("jazari's budget: 5-hour 45k of 100k left (resets "), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with(&format!("#{id} paused: Sonnet needed, 5-hour window"))), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("Claude token")), "the default token alone is not named: {lines:?}");
        assert!(report(&s, &one(Caps::default()), now).unwrap().is_empty());
        let status = status_lines(&s, &one(caps), now).unwrap();
        assert_eq!(status.len(), 2, "{status:?}");
        assert!(status[1].starts_with(&format!("Next task: #{id} paused: Sonnet needed, 5-hour window")), "{status:?}");
    }

    fn token(id: &str, caps: Caps) -> Token {
        Token { id: id.into(), name: id.into(), caps, profile: token_profile(limits::Plan::Max5, false) }
    }

    fn two(auto_switch: bool) -> Tokens {
        Tokens { list: vec![token("a", Caps::default()), token("b", Caps::default())], auto_switch }
    }

    /// A store with one ready task, and token `a` refused until its 5-hour window resets at 5000.
    fn a_is_full() -> Store {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", ..Default::default() }, 0.0).unwrap();
        let l = limits::Limits { five_hour: Some(limits::Window { used_pct: 100.0, resets_at: 5_000.0, allowed: false }), seven_day: None };
        limits::save_reading(&s, "a", &l).unwrap();
        s
    }

    fn chosen(s: &Store, tokens: &Tokens, now: f64) -> (Option<String>, bool, Decision) {
        let o = outlook(s, tokens, now).unwrap();
        (o.in_use().map(|t| t.id.clone()), o.chosen.auto, o.decision())
    }

    #[test]
    fn with_automatic_switching_off_a_spent_token_waits_for_its_reset() {
        let s = a_is_full();
        let (id, auto, d) = chosen(&s, &two(false), 1_000.0);
        assert_eq!((id.as_deref(), auto), (Some("a"), false));
        let Decision::Sleep { until, reason, key } = d else { panic!("{d:?}") };
        assert!(until > 5_000.0 && reason == "a: the 5-hour limit is used up", "{reason}");
        assert!(key.starts_with("a:"), "each token's stop is announced on its own: {key}");
    }

    #[test]
    fn with_automatic_switching_on_the_next_token_runs_and_the_first_comes_back_after_its_reset() {
        let s = a_is_full();
        let (id, auto, d) = chosen(&s, &two(true), 1_000.0);
        assert_eq!((id.as_deref(), auto, d), (Some("b"), true, Decision::Go));
        // The reading of `a` is old after its reset, so `a` is first again, and stays first: the
        // work changed token once each way.
        let picks: Vec<String> = (0..12).map(|i| chosen(&s, &two(true), 1_000.0 + f64::from(i) * 600.0).0.unwrap()).collect();
        assert_eq!(picks.windows(2).filter(|w| w[0] != w[1]).count(), 1, "{picks:?}");
        assert_eq!(picks.last().map(String::as_str), Some("a"));
        // With both full, the work waits for the token that frees first.
        let l = limits::Limits { five_hour: Some(limits::Window { used_pct: 100.0, resets_at: 3_000.0, allowed: false }), seven_day: None };
        limits::save_reading(&s, "b", &l).unwrap();
        let (id, _, d) = chosen(&s, &two(true), 1_000.0);
        assert_eq!(id.as_deref(), Some("b"));
        assert!(matches!(d, Decision::Sleep { until, .. } if until < 5_000.0), "{d:?}");
    }

    /// A store with one ready task, and token `a` a day into its week with 40% of its 7-day window
    /// used: well ahead of the weekly pace, and far from any hard limit.
    fn a_is_ahead_of_pace(now: f64) -> Store {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", ..Default::default() }, 0.0).unwrap();
        let l = limits::Limits {
            five_hour: Some(limits::Window { used_pct: 10.0, resets_at: now + 3_600.0, allowed: true }),
            seven_day: Some(limits::Window { used_pct: 40.0, resets_at: now + 6.0 * 86_400.0, allowed: true }),
        };
        limits::save_reading(&s, "a", &l).unwrap();
        s
    }

    #[test]
    fn a_token_ahead_of_the_weekly_pace_keeps_the_work_when_another_token_is_free() {
        let now = 1_000_000.0;
        let s = a_is_ahead_of_pace(now);
        // Over two hours of picks the work never leaves `a`: the pace does not switch tokens.
        let picks: Vec<(Option<String>, bool, Decision)> = (0..12).map(|i| chosen(&s, &two(true), now + f64::from(i) * 600.0)).collect();
        assert!(picks.iter().all(|p| *p == (Some("a".to_string()), false, Decision::Go)), "{picks:?}");
        // With nowhere to move the work, the pace still slows the token, as before.
        for tokens in [two(false), Tokens { list: vec![token("a", Caps::default())], auto_switch: true }] {
            let (id, auto, d) = chosen(&s, &tokens, now);
            assert_eq!((id.as_deref(), auto), (Some("a"), false));
            assert!(matches!(&d, Decision::Sleep { reason, .. } if reason.contains("ahead of the weekly pace")), "{d:?}");
        }
        assert!(!report(&s, &two(true), now).unwrap().iter().any(|l| l.contains("pace")));
    }

    #[test]
    fn a_token_at_a_hard_limit_hands_the_work_over_and_gets_it_back_after_the_reset() {
        let now = 1_000_000.0;
        let reset = now + 3_600.0;
        // At 95% of the 5-hour window, an account only jazari uses is full.
        let s = a_is_ahead_of_pace(now);
        let full = limits::Limits { five_hour: Some(limits::Window { used_pct: 95.0, resets_at: reset, allowed: true }), seven_day: None };
        limits::save_reading(&s, "a", &full).unwrap();
        let (id, auto, d) = chosen(&s, &two(true), now);
        assert_eq!((id.as_deref(), auto, d), (Some("b"), true, Decision::Go));
        let line = outlook(&s, &two(true), now).unwrap().token_lines(&s, now).remove(0);
        assert!(line.contains("because the tokens before it are at a limit"), "{line}");
        // Back on `a` once its window resets, and only once.
        let picks: Vec<String> = (0..12).map(|i| chosen(&s, &two(true), now + f64::from(i) * 600.0).0.unwrap()).collect();
        assert_eq!(picks.windows(2).filter(|w| w[0] != w[1]).count(), 1, "{picks:?}");
        assert_eq!(picks.last().map(String::as_str), Some("a"));
        // A percent cap of its own, jazari's token cap, and a refusal are hard limits too.
        let s = a_is_ahead_of_pace(now);
        let capped = Tokens { list: vec![token("a", Caps { max_5h_pct: Some(5), ..Default::default() }), token("b", Caps::default())], auto_switch: true };
        assert_eq!(chosen(&s, &capped, now).0.as_deref(), Some("b"));
        let id = s.ready_tasks_except(&[]).unwrap()[0].id;
        s.add_run(&Run { task: id, ended: now - 60.0, input: 200_000, outcome: "failed".into(), token: Some("a".into()), ..Default::default() }).unwrap();
        let spent = Tokens { list: vec![token("a", Caps { max_tokens_5h: Some(200_000), ..Default::default() }), token("b", Caps::default())], auto_switch: true };
        assert_eq!(chosen(&s, &spent, now).0.as_deref(), Some("b"));
        let s = a_is_ahead_of_pace(now);
        limits::set_backoff(&s, "a", now + 600.0).unwrap();
        assert_eq!(chosen(&s, &two(true), now).0.as_deref(), Some("b"));
        assert_eq!(chosen(&s, &two(true), now + 700.0).0.as_deref(), Some("a"));
    }

    /// Monday 2026-12-07 at 10:00, UTC+6: in the default desk hours.
    const MONDAY_10: f64 = 1_796_616_000.0;

    #[test]
    fn in_desk_hours_new_work_on_the_founder_s_account_waits_and_starts_after_them() {
        desk::set_for_tests(desk::Desk { on: true, ..Default::default() });
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", ..Default::default() }, 0.0).unwrap();
        let mine = Tokens::single(Caps::default(), limits::Plan::Max5.profile());
        let Decision::Sleep { until, reason, .. } = would(&s, &mine, MONDAY_10).unwrap() else { panic!() };
        assert_eq!(until, MONDAY_10 + 8.0 * 3600.0, "until 18:00");
        assert_eq!(reason, format!("#{id} desk hours 09:00–18:00 (UTC+6): new work starts after 18:00"));
        let lines = report(&s, &mine, MONDAY_10).unwrap();
        assert_eq!(lines[0], "Desk hours 09:00–18:00 (UTC+6), Sun–Thu: now only urgent work starts on your own account, until 18:00.");
        assert!(lines[1].starts_with("Your use per office day: about 15% of the 7-day window (the default, "), "{lines:?}");
        // After desk hours the task starts, and the 5-hour window may go up to 95%.
        let evening = MONDAY_10 + 9.0 * 3600.0;
        let five = |pct: f64| limits::Limits { five_hour: Some(limits::Window { used_pct: pct, resets_at: evening + 3600.0, allowed: true }), seven_day: None };
        limits::save_reading(&s, DEFAULT_TOKEN, &five(90.0)).unwrap();
        assert_eq!(would(&s, &mine, evening).unwrap(), Decision::Go, "the plan's reserve would stop work at 70%");
        limits::save_reading(&s, DEFAULT_TOKEN, &five(96.0)).unwrap();
        let Decision::Sleep { reason, .. } = would(&s, &mine, evening).unwrap() else { panic!() };
        assert_eq!(reason, "5-hour usage is 96%, and 5% is kept for chat and replies");
        limits::save_reading(&s, DEFAULT_TOKEN, &limits::Limits::default()).unwrap();
        // An urgent fix starts in desk hours.
        let fix = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Fix: Build it", kind: "work", round: 1, ..Default::default() }, 0.0).unwrap();
        assert!(matches!(outlook(&s, &mine, MONDAY_10).unwrap().chosen.plan.choice, Choice::Run { id, .. } if id == fix));
        // In desk hours, urgent work stops at 30% of the 5-hour window, and it goes on after 18:00.
        let morning = limits::Limits { five_hour: Some(limits::Window { used_pct: 31.0, resets_at: MONDAY_10 + 10.0 * 3600.0, allowed: true }), seven_day: None };
        limits::save_reading(&s, DEFAULT_TOKEN, &morning).unwrap();
        let Decision::Sleep { until, reason, .. } = would(&s, &mine, MONDAY_10).unwrap() else { panic!() };
        assert_eq!(reason, "5-hour usage is 31%; in desk hours urgent work stops at 30%");
        assert_eq!(until, MONDAY_10 + 8.0 * 3600.0, "decided again when desk hours end at 18:00");
        assert!(matches!(outlook(&s, &mine, MONDAY_10 + 8.0 * 3600.0).unwrap().chosen.plan.choice, Choice::Run { .. }));
        limits::save_reading(&s, DEFAULT_TOKEN, &limits::Limits::default()).unwrap();
        s.set_status(fix, "done", None, None, 0.0).unwrap();
        // With automatic switching on, the work moves to an account that only jazari uses.
        let both = Tokens { list: vec![mine.list[0].clone(), token("b", Caps::default())], auto_switch: true };
        let (id, auto, d) = chosen(&s, &both, MONDAY_10);
        assert_eq!((id.as_deref(), auto, d), (Some("b"), true, Decision::Go));
        // With the override on, or desk hours off, the founder's account works as before.
        desk::set_for_tests(desk::Desk { on: true, over: desk::Override::Always, ..Default::default() });
        assert_eq!(would(&s, &mine, MONDAY_10).unwrap(), Decision::Go);
        assert!(report(&s, &mine, MONDAY_10).unwrap()[0].contains("are overridden: jazari works in desk hours too"));
        desk::set_for_tests(desk::Desk { on: true, over: desk::Override::Until(MONDAY_10 - 60.0), ..Default::default() });
        assert!(matches!(would(&s, &mine, MONDAY_10).unwrap(), Decision::Sleep { .. }), "an override that ran out holds again");
        desk::set_for_tests(desk::Desk::default());
        assert_eq!(would(&s, &mine, MONDAY_10).unwrap(), Decision::Go);
        assert!(report(&s, &mine, MONDAY_10).unwrap().is_empty());
    }

    #[test]
    fn with_desk_hours_the_stops_use_the_founder_s_newer_status_line_reading() {
        desk::set_for_tests(desk::Desk { on: true, ..Default::default() });
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", ..Default::default() }, 0.0).unwrap();
        let mine = Tokens::single(Caps::default(), limits::Plan::Max5.profile());
        // Monday 18:30. The 7-day window resets on Friday at 12:00, so Tuesday to Thursday are
        // left: 45% is kept for them, and work stops at 55%.
        let evening = MONDAY_10 + 8.5 * 3600.0;
        let reset = MONDAY_10 + 4.0 * 86_400.0 + 7200.0;
        let week = |pct: f64| limits::Window { used_pct: pct, resets_at: reset, allowed: true };
        limits::save_reading(&s, DEFAULT_TOKEN, &limits::Limits { five_hour: None, seven_day: Some(week(40.0)) }).unwrap();
        assert_eq!(would(&s, &mine, evening).unwrap(), Decision::Go, "jazari's own reading from last night says 40%");
        // The founder's sessions on the same account report 85%.
        let seen = |account: &str| desk::Seen { limits: limits::Limits { five_hour: None, seven_day: Some(week(85.0)) }, ts: evening - 60.0, account: Some(account.into()) };
        desk::set_seen_for_tests(Some(seen("acct-a")));
        let Decision::Sleep { reason, .. } = would(&s, &mine, evening).unwrap() else { panic!() };
        assert_eq!(reason, "7-day usage is 85%, and 45% is kept for your 3 office days before the 7-day window resets");
        // A report from another account is ignored. Its 7-day window is another one.
        let other = desk::Seen { limits: limits::Limits { five_hour: None, seven_day: Some(limits::Window { resets_at: reset + 86_400.0, ..week(85.0) }) }, ..seen("acct-b") };
        desk::set_seen_for_tests(Some(other));
        assert_eq!(would(&s, &mine, evening).unwrap(), Decision::Go);
        // With desk hours off, only jazari's own reading counts, as before.
        desk::set_seen_for_tests(Some(seen("acct-a")));
        desk::set_for_tests(desk::Desk::default());
        assert_eq!(would(&s, &mine, evening).unwrap(), Decision::Go);
        desk::set_seen_for_tests(None);
    }

    #[test]
    fn a_refusal_stops_only_its_own_token() {
        let s = a_is_full();
        limits::set_backoff(&s, "b", 9_000.0).unwrap();
        let tokens = two(true);
        let o = outlook(&s, &tokens, 1_000.0).unwrap();
        assert!(o.on[1].gate.as_ref().is_some_and(|g| g.1 == "b: a usage limit refused the last run"));
        assert_eq!(limits::backoff_until(&s, DEFAULT_TOKEN), None, "the default token is not touched");
        let fresh = Store::memory();
        limits::set_backoff(&fresh, "b", 9_000.0).unwrap();
        let o = outlook(&fresh, &tokens, 1_000.0).unwrap();
        assert!(o.on[0].gate.is_none() && o.on[1].gate.is_some());
    }

    #[test]
    fn the_saved_tokens_keep_their_order_plan_and_caps_and_skip_unusable_ones() {
        use serde_json::json;
        let j = json!({"plan": "max20", "max_tokens_5h": 500_000, "claude_auto_switch": true, "claude_tokens": [
            {"id": "work", "name": "Work", "plan": "max5", "caps": {"max_tokens_5h": 200_000}},
            {"id": "off", "name": "Off", "use": false},
            {"id": "default", "name": "default", "mine": true},
            {"id": "nosecret", "name": "No secret"},
        ]});
        let caps = Caps::from_settings(&j);
        let t = tokens_from(&j, &caps, limits::Plan::Max20, &|id| id != "nosecret");
        assert!(t.auto_switch && t.named());
        assert_eq!(t.list.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["work", "default"], "a skipped token and one with no secret are never used");
        let (work, default) = (&t.list[0], &t.list[1]);
        assert_eq!((work.profile.plan, work.caps.max_tokens_5h, work.profile.reserve_5h), (limits::Plan::Max5, Some(200_000), 5.0));
        assert_eq!((default.profile.plan, default.caps.max_tokens_5h), (limits::Plan::Max20, Some(500_000)));
        assert_eq!(default.profile, limits::Plan::Max20.profile(), "the reserve for the founder's sessions stays on their own account");
        // An old setup: one default token with today's plan and caps.
        let old = json!({"plan": "max5"});
        let t = tokens_from(&old, &Caps::default(), limits::Plan::Max5, &|_| true);
        assert_eq!(t, Tokens::single(Caps::default(), limits::Plan::Max5.profile()));
        assert!(!t.named());
        assert!(tokens_from(&old, &Caps::default(), limits::Plan::Max5, &|_| false).list.is_empty());
    }

    #[test]
    fn a_saved_token_follows_the_weekly_pace_setting_of_the_default_token() {
        use serde_json::json;
        let j = json!({"weekly_pace": false, "claude_tokens": [
            {"id": "work", "name": "Work", "caps": {"max_tokens_5h": 200_000}},
            {"id": "default", "name": "default"},
        ]});
        let t = tokens_from(&j, &Caps::from_settings(&j), limits::Plan::Max5, &|_| true);
        assert!(t.list.iter().all(|t| t.caps.pace_off), "{t:?}");
        assert_eq!(t.list[0].caps.max_tokens_5h, Some(200_000), "its own caps stay");
        let on = tokens_from(&j, &Caps::default(), limits::Plan::Max5, &|_| true);
        assert!(on.list.iter().all(|t| !t.caps.pace_off));
    }

    #[test]
    fn with_no_usable_token_only_work_that_needs_none_runs() {
        let s = a_is_full();
        let none = Tokens { list: Vec::new(), auto_switch: true };
        let o = outlook(&s, &none, 1_000.0).unwrap();
        assert!(o.in_use().is_none());
        assert!(matches!(o.decision(), Decision::Sleep { reason, .. } if reason == NO_TOKEN));
        let cands = [Candidate { id: 7, ..Default::default() }];
        assert_eq!(choose(&cands, &[], true, false, 1_000.0).plan.choice, Choice::Run { id: 7, estimate: 0 });
    }

    #[test]
    fn the_limits_text_names_the_token_in_use_and_each_token_s_budget() {
        let s = a_is_full();
        let caps = Caps { max_tokens_5h: Some(100_000), ..Default::default() };
        let tokens = Tokens { list: vec![token("a", caps), token("b", Caps { max_tokens_5h: Some(300_000), ..Default::default() })], auto_switch: true };
        let id = s.ready_tasks_except(&[]).unwrap()[0].id;
        s.add_run(&Run { task: id, ended: 900.0, input: 20_000, outcome: "failed".into(), token: Some("b".into()), ..Default::default() }).unwrap();
        let lines = report(&s, &tokens, 1_000.0).unwrap();
        assert_eq!(lines[0], "Claude token in use: b, because the tokens before it are at a limit (automatic switching on)", "{lines:?}");
        assert!(lines[1].starts_with("  a: 5h 100% (resets ") && lines[1].contains("budget 5-hour 100k of 100k left") && lines[1].contains("waits until"), "{lines:?}");
        assert!(lines[2].starts_with("  ▸ b: 5h no reading") && lines[2].contains("budget 5-hour 280k of 300k left (rolling window)"), "{lines:?}");
        let status = status_lines(&s, &tokens, 1_000.0).unwrap();
        assert_eq!(status.len(), 3, "{status:?}");
    }
}
