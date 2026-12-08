//! Which Claude model and effort a task runs with, chosen from the task itself and from past
//! results.
//!
//! Before a task runs, jazari scores it: its kind, its role, its size (the files and lines the
//! branch changes, or the length of the brief for new work) and its risk (auth, migrations, data
//! deletion, CI and release config). The score gives a start rung on the [`LADDER`]. Each quality
//! failure of the task (a failing evaluation, review, check or test, which queues a fix round, or
//! a run that reported that it failed) moves the next run one rung up. A rate limit, a timeout, a
//! crash, a rejected model or a pause for the caps never moves a task up. A run that stopped at its
//! turn limit moves the next run one rung down: a stronger effort uses its turns faster.
//!
//! The evaluator's results teach jazari a step per (bucket, role): a bucket whose first-time pass
//! rate falls under [`QUALITY_BAR`] moves up a rung. A plain bucket moves down a rung only after
//! strong evidence, and a risky bucket never moves down. jazari never picks a weaker model to save
//! usage: near the caps, a task waits for its own model.
//!
//! The token that runs the task decides which models it can use: its plan, less any model that
//! Claude Code rejected for it. A rung that the token can't reach runs on the strongest choice
//! that the token can reach, and the reason says so.

use super::limits::Plan;
use super::personas::Tier;
use super::store::{Store, Task};

pub const HAIKU: &str = "claude-haiku-5-5";
pub const SONNET: &str = "claude-sonnet-5-5";
pub const OPUS: &str = "claude-opus-5-5";
/// The `fable` alias, which names the newest Fable model.
pub const FABLE: &str = "fable";

/// A model and its effort. Haiku takes no effort flag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rung {
    pub model: &'static str,
    pub effort: Option<&'static str>,
}

const fn rung(model: &'static str, effort: Option<&'static str>) -> Rung {
    Rung { model, effort }
}

/// The rungs from weak to strong.
pub const LADDER: [Rung; 7] = [
    rung(HAIKU, None),
    rung(SONNET, Some("medium")),
    rung(SONNET, Some("high")),
    rung(OPUS, Some("high")),
    rung(OPUS, Some("xhigh")),
    rung(OPUS, Some("max")),
    rung(FABLE, Some("max")),
];

/// The highest rung that a start rung or a learned step can reach. Only failures reach the rungs
/// above it.
pub const TOP_PLANNED: usize = 5;
/// The lowest rung for building work: never under Sonnet.
const WORK_FLOOR: usize = 1;

/// The models a plan can use. On Pro, jazari assumes that Claude Code gives no Opus and no Fable.
pub fn plan_models(plan: Plan) -> &'static [&'static str] {
    match plan {
        Plan::Pro => &[HAIKU, SONNET],
        Plan::Max5 | Plan::Max20 => &[HAIKU, SONNET, OPUS, FABLE],
    }
}

/// The short name of a model: `Opus`.
pub fn short(model: &str) -> &'static str {
    let m = model.to_ascii_lowercase();
    if m.contains("fable") {
        "Fable"
    } else if m.contains("opus") {
        "Opus"
    } else if m.contains("haiku") {
        "Haiku"
    } else {
        "Sonnet"
    }
}

fn model_rank(model: &str) -> u32 {
    match short(model) {
        "Haiku" => 0,
        "Sonnet" => 1,
        "Opus" => 2,
        _ => 3,
    }
}

fn effort_rank(effort: Option<&str>) -> u32 {
    ["low", "medium", "high", "xhigh", "max"].iter().position(|e| Some(*e) == effort).map_or(0, |i| i as u32 + 1)
}

/// How strong a model and effort are, to compare the choices on two tokens.
pub fn strength(model: &str, effort: Option<&str>) -> u32 {
    model_rank(model) * 10 + effort_rank(effort)
}

// ---------- the score ----------

/// A class of risky change. A false match only costs a stronger model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Risk {
    Auth,
    Migration,
    DataDeletion,
    Release,
}

impl Risk {
    /// The reason shown with the choice.
    pub fn reason(self) -> &'static str {
        match self {
            Risk::Auth => "touches auth",
            Risk::Migration => "changes a migration",
            Risk::DataDeletion => "deletes data",
            Risk::Release => "changes CI or release config",
        }
    }
}

/// The words and paths of each risk class, in the order they are checked. A word matches the
/// start of a word in the task's text or paths. An entry with `/` or `.` matches anywhere.
pub const RISK_WORDS: [(Risk, &[&str]); 4] = [
    (Risk::Auth, &["auth", "login", "logout", "session", "token", "password", "passwd", "crypto", "encrypt", "decrypt", "permission", "secret", "credential", "csrf", "jwt", "oauth", "sso"]),
    (Risk::Migration, &["migration", "migrate", "/migrations/", ".sql", "schema", "alter table", "drop table", "drop column"]),
    (Risk::DataDeletion, &["delete", "purge", "truncate", "wipe", "rm -rf", "retention", "erase", "drop "]),
    (Risk::Release, &[".github/workflows", "dockerfile", "release", "deploy", "dist-workspace", "cargo.toml", "package.json", "version bump", "ci config", "ci.yml"]),
];

/// The first risk class that the text or the paths match.
pub fn risk_of(text: &str, paths: &[String]) -> Option<Risk> {
    let mut all = text.to_ascii_lowercase();
    for p in paths {
        all.push('\n');
        all.push_str(&p.to_ascii_lowercase());
    }
    let starts: Vec<usize> = all.char_indices().filter(|(i, c)| c.is_alphanumeric() && (*i == 0 || !all[..*i].chars().next_back().is_some_and(char::is_alphanumeric))).map(|(i, _)| i).collect();
    let hit = |w: &str| {
        if w.contains(['/', '.', ' ']) {
            all.contains(w)
        } else {
            starts.iter().any(|&i| all[i..].starts_with(w))
        }
    };
    RISK_WORDS.iter().find(|(_, words)| words.iter().any(|w| hit(w))).map(|(r, _)| *r)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    pub fn key(self) -> &'static str {
        match self {
            Size::Small => "small",
            Size::Medium => "medium",
            Size::Large => "large",
        }
    }
}

/// What a branch changes so far: its files and the lines added and removed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub files: Vec<String>,
    pub lines: usize,
}

/// The file paths that a brief names: words with a `/`, or with a file extension.
pub(crate) fn named_paths(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split_whitespace()
        .filter(|w| !w.contains("://"))
        .flat_map(|w| w.split(|c: char| "`'\"(),;:".contains(c)))
        .map(|w| w.trim_end_matches('.'))
        .filter(|w| w.len() > 2 && !w.starts_with("http") && (w.contains('/') || w.rsplit_once('.').is_some_and(|(a, e)| !a.is_empty() && (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) && !e.chars().all(|c| c.is_ascii_digit()))))
        .map(String::from)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The size of a change: from the branch's diff when there is one, else from the brief.
pub fn size_of(diff: Option<&Diff>, text: &str) -> Size {
    match diff.filter(|d| !d.files.is_empty()) {
        Some(d) if d.files.len() > 10 || d.lines > 600 => Size::Large,
        Some(d) if d.files.len() <= 3 && d.lines < 150 => Size::Small,
        Some(_) => Size::Medium,
        None => {
            let files = named_paths(text).len();
            match text.len() {
                _ if files > 10 => Size::Large,
                n if n > 4000 => Size::Large,
                n if n > 1500 || files > 3 => Size::Medium,
                _ => Size::Small,
            }
        }
    }
}

/// What the choice is based on.
#[derive(Clone, Debug, PartialEq)]
pub struct Signals {
    /// `work`, `fix`, `eval`, `review` or `security`.
    pub kind: String,
    pub tier: Tier,
    /// The role is judged by the security rubric.
    pub security_role: bool,
    pub risk: Option<Risk>,
    pub size: Size,
    /// A fix that changes only docs or notes ([`DOCS_FIX`] in its brief): it starts on Sonnet and
    /// its fix rounds don't move it up.
    pub docs_fix: bool,
}

/// The line in a fix task's brief that says the fix changes only docs or notes.
pub const DOCS_FIX: &str = "Scope: docs and notes only.";

impl Signals {
    pub fn of(task: &Task, diff: Option<&Diff>) -> Signals {
        let persona = super::personas::find(&task.role);
        let kind = if task.kind == "work" && task.round > 0 { "fix".to_string() } else { task.kind.clone() };
        let text = format!("{}\n{}\n{}", task.title, task.brief, task.spec);
        let paths = diff.map(|d| d.files.clone()).unwrap_or_default();
        let docs_fix = kind == "fix" && task.brief.lines().any(|l| l.trim() == DOCS_FIX);
        Signals { kind, tier: persona.tier, security_role: persona.rubric == "security", risk: risk_of(&text, &paths), size: size_of(diff, &text), docs_fix }
    }

    pub fn risky(&self) -> bool {
        self.risk.is_some() || self.security_role || self.kind == "security"
    }

    fn judge(&self) -> bool {
        matches!(self.kind.as_str(), "eval" | "review" | "security")
    }

    /// The group of similar tasks that results are counted in: `work:plain:small`.
    pub fn bucket(&self) -> String {
        let kind = if self.kind == "fix" { "work" } else { self.kind.as_str() };
        format!("{kind}:{}:{}", if self.risky() { "risky" } else { "plain" }, self.size.key())
    }

    /// The rung the score gives, before learning and failures.
    pub fn start(&self) -> usize {
        if self.docs_fix {
            return 1;
        }
        let large = self.size == Size::Large;
        if self.judge() {
            let strong = self.kind == "security" || self.risky() || large;
            return if strong { 3 } else { 2 };
        }
        match (self.risky(), large) {
            (true, true) => 4,
            (true, false) | (false, true) => 3,
            _ if self.size == Size::Medium || self.tier == Tier::Lead => 2,
            _ if self.tier == Tier::Triage => 0,
            _ => 1,
        }
    }

    /// The lowest rung learning can move this task to.
    fn floor(&self) -> usize {
        if self.tier == Tier::Triage && !self.judge() { 0 } else { WORK_FLOOR.max(self.start().saturating_sub(1)) }
    }

    /// Why the score gives its start rung, in a few words.
    fn reason(&self) -> String {
        if self.docs_fix {
            return "a fix of docs or notes only".into();
        }
        if let Some(r) = self.risk {
            return r.reason().into();
        }
        match self.kind.as_str() {
            "security" => "security review".into(),
            _ if self.security_role => "security role".into(),
            _ if self.size == Size::Large => "large change".into(),
            "eval" | "review" => format!("{} of a {} change", if self.kind == "eval" { "evaluation" } else { "review" }, self.size.key()),
            _ if self.tier == Tier::Lead => "planning role".into(),
            _ if self.tier == Tier::Triage => "small triage task".into(),
            _ => format!("{} change", self.size.key()),
        }
    }
}

// ---------- the choice ----------

/// The model and effort a task runs with on one token, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub model: &'static str,
    pub effort: Option<&'static str>,
    /// The rung before failures: the start rung with the learned step.
    pub planned: usize,
    /// The rung with failures, which the token may not reach.
    pub rung: usize,
    pub bucket: String,
    pub reason: String,
}

impl Choice {
    /// `Opus · high`.
    pub fn label(&self) -> String {
        match self.effort {
            Some(e) => format!("{} · {e}", short(self.model)),
            None => short(self.model).to_string(),
        }
    }

    /// `Opus · high: touches auth`.
    pub fn line(&self) -> String {
        format!("{}: {}", self.label(), self.reason)
    }

    pub fn strength(&self) -> u32 {
        strength(self.model, self.effort)
    }
}

/// The strongest choice that a token with these models can make for a rung, and the model it
/// lacks when it can't reach the rung.
pub fn fit(step: usize, allowed: &[&'static str]) -> (Rung, Option<&'static str>) {
    let want = LADDER[step.min(LADDER.len() - 1)];
    if allowed.contains(&want.model) {
        return (want, None);
    }
    let fallback = match want.model {
        FABLE if allowed.contains(&OPUS) => rung_of(OPUS, "max"),
        FABLE | OPUS if allowed.contains(&SONNET) => rung_of(SONNET, if want.model == OPUS && want.effort == Some("high") { "xhigh" } else { "max" }),
        _ if allowed.contains(&SONNET) => rung_of(SONNET, "medium"),
        _ => rung(allowed.first().copied().unwrap_or(SONNET), None),
    };
    (fallback, Some(want.model))
}

fn rung_of(model: &'static str, effort: &'static str) -> Rung {
    rung(model, if model == HAIKU { None } else { Some(effort) })
}

/// The choice for a task: its score, the learned step of its bucket and role, its quality
/// failures, and the models that the token can use. `effort_ok`: the token's Claude Code takes
/// the effort flag.
pub fn choose(s: &Signals, step: i64, failures: i64, allowed: &[&'static str], effort_ok: bool) -> Choice {
    let start = s.start();
    // A docs fix needs no stronger model, however many rounds it takes.
    let (step, failures) = if s.docs_fix { (0, 0) } else { (step, failures) };
    let planned = (start as i64 + step).clamp(s.floor() as i64, TOP_PLANNED as i64) as usize;
    let rung = (planned + failures.max(0) as usize).min(LADDER.len() - 1);
    let (r, missing) = fit(rung, allowed);
    let reason = if let Some(m) = missing {
        format!("this token can't use {}", short(m))
    } else if failures > 0 {
        match (s.kind.as_str(), failures) {
            ("fix", n) => format!("fix round {n}"),
            (_, 1) => "the last try failed".into(),
            (_, n) => format!("{n} tries failed"),
        }
    } else if planned > start {
        format!("{}; moved up after failed evaluations", s.reason())
    } else if planned < start {
        format!("{}; moved down after many passes", s.reason())
    } else {
        s.reason()
    };
    Choice { model: r.model, effort: if effort_ok { r.effort } else { None }, planned, rung, bucket: s.bucket(), reason }
}

// ---------- per token: rejected models and effort ----------

fn rejected_key(token: &str) -> String {
    format!("model:rejected:{token}")
}

/// How long a token goes without a model, or without the effort flag, after Claude Code refused
/// it. A refusal can be temporary, so the token tries again after this time.
pub const REFUSAL_SECS: f64 = 86_400.0;
pub const NO_EFFORT_SECS: f64 = REFUSAL_SECS;

/// Each model Claude Code refused for a token, with the time until which the refusal holds. A
/// list from an older version has no times, so its refusals count as expired.
fn refusals(store: &Store, token: &str) -> serde_json::Map<String, serde_json::Value> {
    store.get(&rejected_key(token)).ok().flatten().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// The models Claude Code refused for a token whose refusal still holds at `now`.
pub fn rejected(store: &Store, token: &str, now: f64) -> Vec<String> {
    refusals(store, token).into_iter().filter(|(_, until)| until.as_f64().is_some_and(|u| u > now)).map(|(m, _)| m).collect()
}

/// Records that Claude Code refused `model` for a token. Until [`REFUSAL_SECS`] have passed,
/// runs on the token use the strongest model that it can still use.
pub fn reject(store: &Store, token: &str, model: &str, now: f64) -> anyhow::Result<()> {
    let mut map = refusals(store, token);
    map.retain(|_, until| until.as_f64().is_some_and(|u| u > now));
    map.insert(model.to_string(), serde_json::Value::from(now + REFUSAL_SECS));
    store.put(&rejected_key(token), &serde_json::Value::Object(map).to_string())
}

/// The models a token can use now: its plan's, less the refused ones.
pub fn allowed(store: &Store, plan: Plan, token: &str, now: f64) -> Vec<&'static str> {
    let gone = rejected(store, token, now);
    plan_models(plan).iter().copied().filter(|m| !gone.iter().any(|g| g == m)).collect()
}

fn no_effort_key(token: &str) -> String {
    format!("model:no_effort:{token}")
}

pub fn effort_ok(store: &Store, token: &str, now: f64) -> bool {
    store.get(&no_effort_key(token)).ok().flatten().and_then(|t| t.parse::<f64>().ok()).is_none_or(|until| until <= now)
}

pub fn reject_effort(store: &Store, token: &str, now: f64) -> anyhow::Result<()> {
    store.put(&no_effort_key(token), &(now + NO_EFFORT_SECS).to_string())
}

// ---------- failures ----------

fn failures_key(task: i64) -> String {
    format!("model:failures:{task}")
}

/// Runs of a task that reported that they failed. Crashes, timeouts and limits are not counted.
pub fn note_failure(store: &Store, task: i64) -> anyhow::Result<()> {
    let n = failed_runs(store, task) + 1;
    store.put(&failures_key(task), &n.to_string())
}

fn failed_runs(store: &Store, task: i64) -> i64 {
    store.get(&failures_key(task)).ok().flatten().and_then(|t| t.parse().ok()).unwrap_or(0)
}

fn turn_limits_key(task: i64) -> String {
    format!("model:turn_limits:{task}")
}

/// A run of the task that stopped at its turn limit. A stronger effort uses its turns faster, so
/// such a run moves the next run one rung down, never up. The next run gets a smaller scope
/// instead (see the supervisor's "One step" section).
pub fn note_turn_limit(store: &Store, task: i64) -> anyhow::Result<()> {
    store.put(&turn_limits_key(task), &(turn_limits(store, task) + 1).to_string())
}

/// A run of the task that succeeded ends its out-of-turns count.
pub fn reset_turn_limits(store: &Store, task: i64) -> anyhow::Result<()> {
    store.put(&turn_limits_key(task), "")
}

/// How many runs of the task stopped at their turn limit.
pub fn turn_limits(store: &Store, task: i64) -> i64 {
    store.get(&turn_limits_key(task)).ok().flatten().and_then(|t| t.parse().ok()).unwrap_or(0)
}

/// The quality failures that move a task up: its fix round (each round follows a failing
/// evaluation, review, check or test) and its runs that reported that they failed. Each run that
/// stopped at its turn limit takes one away again, so a task that runs out of turns never climbs
/// to a stronger effort, and drops back toward its planned rung.
pub fn failures(store: &Store, task: &Task) -> i64 {
    let round = if task.kind == "work" { task.round } else { 0 };
    (round + failed_runs(store, task.id) - turn_limits(store, task.id)).max(0)
}

// ---------- learning ----------

/// The first-time pass rate a choice must keep.
pub const QUALITY_BAR: f64 = 0.8;
/// Results looked at to move a choice up, and how many of them are needed.
const UP_WINDOW: usize = 10;
const UP_MIN: usize = 5;
/// Results needed to move down, the pass rate, and the most fix rounds on average.
const DOWN_MIN: usize = 12;
const DOWN_PASS: f64 = 0.95;
const DOWN_REWORK: f64 = 0.2;
/// Results after a move up before a move down.
const HOLD: i64 = 20;

fn step_key(bucket: &str, role: &str) -> String {
    format!("model:step:{bucket}:{role}")
}

/// The step that applies to every bucket of a role, from a role that moved to the lead model
/// before buckets existed.
fn role_step_key(role: &str) -> String {
    format!("model:step:*:{role}")
}

fn hold_key(bucket: &str, role: &str) -> String {
    format!("model:hold:{bucket}:{role}")
}

/// The learned step of a bucket and role, in rungs.
pub fn step(store: &Store, bucket: &str, role: &str) -> i64 {
    let get = |k: String| store.get(&k).ok().flatten().and_then(|t| t.parse::<i64>().ok());
    get(step_key(bucket, role)).or_else(|| get(role_step_key(role))).unwrap_or(0)
}

/// Each `upgrade:<role>` key from before buckets becomes a step up for every bucket of its role.
/// Results then move each bucket on its own.
pub fn migrate(store: &Store) -> anyhow::Result<()> {
    for (key, _) in store.with_prefix("upgrade:")? {
        let role = key.trim_start_matches("upgrade:");
        if store.get(&role_step_key(role))?.is_none() {
            store.put(&role_step_key(role), "1")?;
        }
        store.delete(&key)?;
    }
    Ok(())
}

/// The roles with a step up, and in how many buckets: for `jazari build evals`.
pub fn moved_up(store: &Store, role: &str) -> usize {
    store.with_prefix("model:step:").unwrap_or_default().iter().filter(|(k, v)| k.ends_with(&format!(":{role}")) && v.parse::<i64>().is_ok_and(|n| n > 0)).count()
}

/// A move of a bucket's step.
#[derive(Clone, Debug, PartialEq)]
pub struct Moved {
    pub bucket: String,
    pub role: String,
    pub up: bool,
    pub passed: usize,
    pub of: usize,
}

/// Moves the step of a bucket and role by its results at the planned rung: up when fewer than
/// [`QUALITY_BAR`] of the last results passed, down (plain buckets only, never under the floor,
/// and not while a hold after a move up lasts) after many passes with little rework.
pub fn learn(store: &Store, s: &Signals, role: &str, planned: usize) -> anyhow::Result<Option<Moved>> {
    let bucket = s.bucket();
    let results = store.choice_results(&bucket, role, planned, DOWN_MIN.max(UP_WINDOW))?;
    let hold: i64 = store.get(&hold_key(&bucket, role))?.and_then(|t| t.parse().ok()).unwrap_or(0);
    if hold > 0 {
        store.put(&hold_key(&bucket, role), &(hold - 1).to_string())?;
    }
    let now_step = step(store, &bucket, role);
    let recent = &results[..results.len().min(UP_WINDOW)];
    let passed = recent.iter().filter(|r| r.0).count();
    if recent.len() >= UP_MIN && (passed as f64) < QUALITY_BAR * recent.len() as f64 && planned < TOP_PLANNED {
        store.put(&step_key(&bucket, role), &(now_step + 1).to_string())?;
        store.put(&hold_key(&bucket, role), &HOLD.to_string())?;
        return Ok(Some(Moved { bucket, role: role.into(), up: true, passed, of: recent.len() }));
    }
    let all = &results[..results.len().min(DOWN_MIN)];
    let passed = all.iter().filter(|r| r.0).count();
    let rework = all.iter().map(|r| r.1 as f64).sum::<f64>() / all.len().max(1) as f64;
    let down_ok = !s.risky() && hold <= 0 && planned > s.floor();
    if down_ok && all.len() >= DOWN_MIN && passed as f64 >= DOWN_PASS * all.len() as f64 && rework <= DOWN_REWORK {
        store.put(&step_key(&bucket, role), &(now_step - 1).to_string())?;
        return Ok(Some(Moved { bucket, role: role.into(), up: false, passed, of: all.len() }));
    }
    Ok(None)
}

// ---------- room near the percent windows ----------

/// Points of the 5-hour window a run of each model needs before the stop point, until runs of the
/// model give [`MIN_READINGS`] readings.
pub fn default_room(model: &str) -> f64 {
    match short(model) {
        "Haiku" => 1.0,
        "Sonnet" => 3.0,
        _ => 6.0,
    }
}

const MIN_READINGS: usize = 5;

/// The points of the 5-hour window that a run of `model` needs: the median rise of the window
/// over runs of the model, once there are enough, else [`default_room`].
pub fn room(store: &Store, model: &str) -> f64 {
    let mut rises = store.window_rises(model, 50).unwrap_or_default();
    if rises.len() < MIN_READINGS {
        return default_room(model);
    }
    rises.sort_by(f64::total_cmp);
    rises[rises.len() / 2]
}

/// `1h 20m`, `45m`, `2d 3h`.
pub fn wait_text(secs: f64) -> String {
    let m = (secs.max(0.0) / 60.0).ceil() as u64;
    match m {
        0..60 => format!("{m}m"),
        60..1440 if m.is_multiple_of(60) => format!("{}h", m / 60),
        60..1440 => format!("{}h {}m", m / 60, m % 60),
        _ => format!("{}d {}h", m / 1440, m % 1440 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(kind: &str, risk: Option<Risk>, size: Size) -> Signals {
        Signals { kind: kind.into(), tier: Tier::Build, security_role: false, risk, size, docs_fix: false }
    }

    #[test]
    fn each_risk_class_matches_its_words_and_paths() {
        let paths = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(risk_of("Add OAuth login", &[]), Some(Risk::Auth));
        assert_eq!(risk_of("Rotate the session cookie", &[]), Some(Risk::Auth));
        assert_eq!(risk_of("Add a column", &paths(&["db/migrations/0004_add.sql"])), Some(Risk::Migration));
        assert_eq!(risk_of("ALTER TABLE orders", &[]), Some(Risk::Migration));
        assert_eq!(risk_of("Purge old orders", &[]), Some(Risk::DataDeletion));
        assert_eq!(risk_of("Fix the build", &paths(&[".github/workflows/ci.yml"])), Some(Risk::Release));
        assert_eq!(risk_of("Bump the version for the release", &[]), Some(Risk::Release));
        assert_eq!(risk_of("Make the header blue", &paths(&["src/header.css"])), None);
        // Words match at the start of a word only.
        assert_eq!(risk_of("Show the author's name", &[]), Some(Risk::Auth), "a false match only costs a stronger model");
        assert_eq!(risk_of("Add a breadcrumb", &[]), None);
        // Every class has words, and each word is lower case, so it can match.
        for (r, words) in RISK_WORDS {
            assert!(!words.is_empty() && words.iter().all(|w| *w == w.to_ascii_lowercase()), "{r:?}");
            assert!(words.iter().all(|w| risk_of(w, &[]).is_some()), "{r:?}");
        }
    }

    #[test]
    fn size_comes_from_the_diff_or_the_brief() {
        let diff = |n: usize, lines: usize| Diff { files: (0..n).map(|i| format!("src/f{i}.rs")).collect(), lines };
        assert_eq!(size_of(Some(&diff(2, 100)), ""), Size::Small);
        assert_eq!(size_of(Some(&diff(5, 100)), ""), Size::Medium);
        assert_eq!(size_of(Some(&diff(2, 700)), ""), Size::Large);
        assert_eq!(size_of(Some(&diff(11, 10)), ""), Size::Large);
        assert_eq!(size_of(None, "Fix the typo in README.md"), Size::Small);
        assert_eq!(size_of(None, "Change src/a.rs, src/b.rs, src/c.rs and src/d.rs"), Size::Medium);
        assert_eq!(size_of(None, &"x".repeat(5000)), Size::Large);
        assert_eq!(named_paths("See https://x.y/z and v1.2 then src/main.rs."), vec!["src/main.rs".to_string()]);
    }

    #[test]
    fn the_score_gives_the_start_rung_and_judges_of_risky_work_are_strong() {
        assert_eq!(sig("work", None, Size::Small).start(), 1);
        assert_eq!(sig("work", None, Size::Medium).start(), 2);
        assert_eq!(sig("work", Some(Risk::Auth), Size::Small).start(), 3);
        assert_eq!(sig("work", None, Size::Large).start(), 3);
        assert_eq!(sig("work", Some(Risk::Migration), Size::Large).start(), 4);
        assert_eq!(Signals { tier: Tier::Lead, ..sig("work", None, Size::Small) }.start(), 2);
        assert_eq!(Signals { tier: Tier::Triage, ..sig("work", None, Size::Small) }.start(), 0);
        assert_eq!(Signals { tier: Tier::Triage, ..sig("work", Some(Risk::Auth), Size::Small) }.start(), 3);
        assert_eq!(sig("eval", None, Size::Small).start(), 2);
        assert_eq!(sig("review", Some(Risk::Auth), Size::Small).start(), 3);
        assert_eq!(sig("eval", None, Size::Large).start(), 3);
        assert_eq!(sig("security", None, Size::Small).start(), 3);
        assert_eq!(sig("fix", None, Size::Small).bucket(), "work:plain:small");
        assert_eq!(sig("security", None, Size::Small).bucket(), "security:risky:small");
    }

    #[test]
    fn each_plan_gets_its_ladder_and_pro_never_gets_opus() {
        let max = plan_models(Plan::Max5);
        let pro = plan_models(Plan::Pro);
        let auth = sig("work", Some(Risk::Auth), Size::Small);
        let c = choose(&auth, 0, 0, max, true);
        assert_eq!((c.label().as_str(), c.reason.as_str()), ("Opus · high", "touches auth"));
        assert_eq!(c.line(), "Opus · high: touches auth");
        let c = choose(&auth, 0, 0, pro, true);
        assert_eq!((c.label().as_str(), c.reason.as_str()), ("Sonnet · xhigh", "this token can't use Opus"));
        for rung in 0..LADDER.len() {
            let (r, _) = fit(rung, pro);
            assert!(r.model != OPUS && r.model != FABLE, "{rung}");
        }
        assert_eq!(fit(5, pro).0, Rung { model: SONNET, effort: Some("max") });
        assert_eq!(choose(&sig("work", None, Size::Small), 0, 0, max, true).label(), "Sonnet · medium");
        let triage = Signals { tier: Tier::Triage, ..sig("work", None, Size::Small) };
        assert_eq!(choose(&triage, 0, 0, max, true).label(), "Haiku", "Haiku gets no effort flag");
        assert_eq!(choose(&auth, 0, 0, max, false).effort, None, "a token that rejected the flag runs without it");
        assert!(strength(OPUS, Some("high")) > strength(SONNET, Some("max")));
    }

    #[test]
    fn quality_failures_move_up_a_rung_each_and_only_failures_reach_fable() {
        let max = plan_models(Plan::Max20);
        let fix = sig("fix", None, Size::Small);
        let rungs: Vec<String> = (0..7).map(|n| choose(&fix, 0, n, max, true).label()).collect();
        assert_eq!(rungs, ["Sonnet · medium", "Sonnet · high", "Opus · high", "Opus · xhigh", "Opus · max", "Fable · max", "Fable · max"]);
        assert_eq!(choose(&fix, 0, 2, max, true).reason, "fix round 2");
        assert_eq!(choose(&sig("work", None, Size::Small), 0, 1, max, true).reason, "the last try failed");
        // A learned step never goes past Opus max.
        assert_eq!(choose(&sig("work", Some(Risk::Auth), Size::Large), 9, 0, max, true).label(), "Opus · max");
        // A token that rejected Fable stays on Opus max.
        let no_fable: Vec<&'static str> = max.iter().copied().filter(|m| *m != FABLE).collect();
        let c = choose(&fix, 0, 5, &no_fable, true);
        assert_eq!((c.label().as_str(), c.reason.as_str()), ("Opus · max", "this token can't use Fable"));
    }

    #[test]
    fn a_run_out_of_turns_never_raises_the_effort_and_moves_the_next_run_down() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&super::super::store::NewTask { product: "shop", role: "platform-engineer", title: "Fix: load test", kind: "work", round: 2, ..Default::default() }, 0.0).unwrap();
        let t = s.task(id).unwrap().unwrap();
        let max = plan_models(Plan::Max20);
        let label = |t: &Task| choose(&Signals::of(t, None), 0, failures(&s, t), max, true).label();
        // Fix round 2 of a plain task: two rungs up.
        assert_eq!((failures(&s, &t), label(&t).as_str()), (2, "Opus · high"));
        // Each run that ran out of turns takes one rung away, down to the planned rung.
        note_turn_limit(&s, id).unwrap();
        assert_eq!((failures(&s, &t), label(&t).as_str()), (1, "Sonnet · high"));
        note_turn_limit(&s, id).unwrap();
        note_turn_limit(&s, id).unwrap();
        assert_eq!((failures(&s, &t), label(&t).as_str()), (0, "Sonnet · medium"), "never below the planned rung");
        // A real quality failure still moves it up.
        note_failure(&s, id).unwrap();
        note_failure(&s, id).unwrap();
        assert_eq!(failures(&s, &t), 1);
    }

    #[test]
    fn learning_moves_a_bucket_up_below_the_bar_and_down_only_after_strong_evidence() {
        let s = Store::memory();
        let plain = sig("work", None, Size::Medium);
        let add = |passed: bool, rework: i64, planned: usize, sg: &Signals| {
            s.add_choice_result(&super::super::store::ChoiceResult { task: 1, branch: "b".into(), bucket: sg.bucket(), role: "engineer".into(), model: SONNET.into(), effort: "high".into(), planned: planned as i64, passed, rework, tokens: 1000, at: 0.0 }).unwrap();
        };
        // 4 of 5 passed: at the bar, so no move.
        for p in [true, true, false, true, true] {
            add(p, 0, 2, &plain);
        }
        assert_eq!(learn(&s, &plain, "engineer", 2).unwrap(), None);
        add(false, 1, 2, &plain);
        let moved = learn(&s, &plain, "engineer", 2).unwrap().unwrap();
        assert!(moved.up && moved.passed == 4 && moved.of == 6, "{moved:?}");
        assert_eq!(step(&s, &plain.bucket(), "engineer"), 1);
        // At the new rung, many passes do not move it down while the hold lasts.
        for _ in 0..12 {
            add(true, 0, 3, &plain);
            assert_eq!(learn(&s, &plain, "engineer", 3).unwrap(), None);
        }
        for _ in 0..9 {
            add(true, 0, 3, &plain);
            learn(&s, &plain, "engineer", 3).unwrap();
        }
        assert_eq!(step(&s, &plain.bucket(), "engineer"), 0, "after the hold, strong evidence moves it down");
        // A risky bucket never moves down.
        let risky = sig("work", Some(Risk::Auth), Size::Small);
        for _ in 0..30 {
            add(true, 0, 3, &risky);
            assert!(learn(&s, &risky, "engineer", 3).unwrap().is_none_or(|m| m.up));
        }
        // Work never goes under Sonnet: a small plain bucket at rung 1 stays.
        let small = sig("work", None, Size::Small);
        for _ in 0..30 {
            add(true, 0, 1, &small);
            assert_eq!(learn(&s, &small, "engineer", 1).unwrap(), None);
        }
    }

    #[test]
    fn an_old_upgrade_becomes_a_step_up_in_every_bucket_of_its_role() {
        let s = Store::memory();
        s.put("upgrade:backend-engineer", OPUS).unwrap();
        migrate(&s).unwrap();
        assert!(s.get("upgrade:backend-engineer").unwrap().is_none());
        assert_eq!(step(&s, "work:plain:small", "backend-engineer"), 1);
        assert_eq!(step(&s, "work:plain:small", "engineer"), 0);
        s.put(&step_key("work:plain:small", "backend-engineer"), "0").unwrap();
        assert_eq!(step(&s, "work:plain:small", "backend-engineer"), 0, "a bucket's own step wins");
        assert_eq!(moved_up(&s, "backend-engineer"), 1);
    }

    #[test]
    fn rejected_models_and_effort_are_kept_per_token() {
        let s = Store::memory();
        assert_eq!(allowed(&s, Plan::Max5, "a", 100.0), vec![HAIKU, SONNET, OPUS, FABLE]);
        reject(&s, "a", FABLE, 100.0).unwrap();
        reject(&s, "a", FABLE, 100.0).unwrap();
        assert_eq!(allowed(&s, Plan::Max5, "a", 200.0), vec![HAIKU, SONNET, OPUS]);
        assert_eq!(allowed(&s, Plan::Max5, "b", 200.0).len(), 4);
        // A refusal expires, so the token tries the model again.
        assert_eq!(allowed(&s, Plan::Max5, "a", 100.0 + REFUSAL_SECS).len(), 4);
        // A list from an older version counts as expired.
        s.put(&rejected_key("c"), r#"["claude-opus-5-5"]"#).unwrap();
        assert_eq!(allowed(&s, Plan::Max5, "c", 200.0).len(), 4);
        assert!(effort_ok(&s, "a", 100.0));
        reject_effort(&s, "a", 100.0).unwrap();
        assert!(!effort_ok(&s, "a", 200.0) && effort_ok(&s, "a", 100.0 + NO_EFFORT_SECS) && effort_ok(&s, "b", 200.0));
    }

    #[test]
    fn room_uses_the_defaults_until_runs_give_enough_readings() {
        let s = Store::memory();
        assert_eq!((room(&s, OPUS), room(&s, SONNET), room(&s, HAIKU), room(&s, FABLE)), (6.0, 3.0, 1.0, 6.0));
        assert_eq!((wait_text(80.0 * 60.0), wait_text(45.0 * 60.0), wait_text(7200.0)), ("1h 20m".into(), "45m".into(), "2h".into()));
    }
}
