//! The team retro: from time to time, jazari looks back at how the team's work was judged and
//! proposes small edits to the roles (`personas.md`) and the rubrics (`rubrics.md`), so that the
//! same criteria stop failing.
//!
//! 1. **When.** At most once per interval (7 days, or 14 on Pro), and only when at least
//!    [`MIN_NEW`] judgments came in since the last retro and some of them failed. No failures
//!    means nothing to learn, so no tokens are spent.
//! 2. **Proposing.** One Claude call reads the failed criteria per role, the scores and the
//!    lessons from rework, with the current text of the roles and rubrics involved. It returns
//!    at most [`MAX_EDITS`] edits, each an exact passage and its replacement.
//! 3. **Fixed checks.** Each edit must match its passage exactly once, inside its own section.
//!    No edit may change a heading (a role's tier or rubric), the scoring rules, or remove a
//!    criterion or a `[critical]` mark. The result must pass the lint of `evals`. An edit that
//!    fails any of these is dropped.
//! 4. **The founder decides.** The proposal is one card with Accept and Ignore. The full text,
//!    before and after, is written to `retros/<id>.md` in jazari's build folder.
//! 5. **Applying.** Before its next task, the supervisor backs up the files, writes the edits
//!    and calibrates the judges. If a judge check fails, or can't run, the backup is restored.
//!    After that the canary in `evals` watches the changed roles' live results.

use super::card::Card;
use super::evals;
use super::limits::Plan;
use super::personas;
use super::profile::Llm;
use super::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

/// The fewest new judgments since the last retro that make a new one worth a call.
pub const MIN_NEW: usize = 10;
/// The most edits one retro proposes, so the founder can review them in a minute.
pub const MAX_EDITS: usize = 3;
/// How far back the evidence goes.
const WINDOW_DAYS: f64 = 30.0;
/// The longest replacement text: an edit adds a line or two, it doesn't rewrite a role.
const MAX_REPLACE: usize = 600;
/// After a failed call, the next try comes this much later, not a whole interval later.
const RETRY_SECS: f64 = 6.0 * 3600.0;

/// Days between retros on Pro, Max 5x and Max 20x.
fn interval(plan: Plan) -> f64 {
    let days = match plan {
        Plan::Pro => 14.0,
        Plan::Max5 | Plan::Max20 => 7.0,
    };
    days * 86_400.0
}

/// One proposed change. `file` is `personas` or `rubrics`. `section` is a role key or a rubric
/// group. Inside that section, the exact passage `find` becomes `replace`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub file: String,
    pub section: String,
    pub find: String,
    pub replace: String,
    pub why: String,
}

/// A proposal the founder accepts or ignores.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub id: i64,
    pub summary: String,
    pub edits: Vec<Edit>,
}

/// The next proposal number. Retro proposals and check proposals share the numbers, because
/// `/accept` and `/ignore` take one number for both.
pub fn next_id(store: &Store) -> anyhow::Result<i64> {
    let id = store.get("proposal_seq")?.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) + 1;
    store.put("proposal_seq", &id.to_string())?;
    Ok(id)
}

fn open_id(store: &Store) -> anyhow::Result<Option<i64>> {
    Ok(store.get("retro:open")?.and_then(|v| v.parse().ok()))
}

fn last(store: &Store) -> anyhow::Result<f64> {
    Ok(store.get("retro:last")?.and_then(|v| v.parse().ok()).unwrap_or(0.0))
}

/// Whether a retro is due. No proposal may wait for the founder, the interval must have passed,
/// and enough judgments must have come in since the last retro.
pub fn due(store: &Store, plan: Plan, now: f64) -> anyhow::Result<bool> {
    if open_id(store)?.is_some() {
        return Ok(false);
    }
    let retry_at = store.get("retro:retry_at")?.and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let last = last(store)?;
    Ok(now >= retry_at && now - last >= interval(plan) && store.evals_since(last)?.len() >= MIN_NEW)
}

/// The stages that run `team/checks.sh` in the worker image, and CI on GitHub. Their results also
/// depend on jazari: on how the harness runs the checks and on the tools that the image has.
const CHECKS_STAGES: [&str; 3] = ["checks", "merge", "ci"];

/// Notes the jazari version that judges the work, and since when it does. A new version can fix
/// the harness or the worker image, so the retro reads checks results only from that time on.
pub fn note_version(store: &Store, version: &str, now: f64) -> anyhow::Result<()> {
    if store.get("retro:jazari")?.as_deref() != Some(version) {
        store.put("retro:jazari", version)?;
        store.put("retro:jazari_since", &now.to_string())?;
    }
    Ok(())
}

/// What the retro call reads: how each role's work was judged, which criteria failed, and the
/// latest lessons from rework. None when nothing failed, because then there is nothing to learn.
/// Checks results from before the current jazari version are left out: a failure there can come
/// from a harness bug or a missing tool that the update fixed, and the roles can't learn from it.
pub fn evidence(store: &Store, now: f64) -> anyhow::Result<Option<(String, Vec<String>)>> {
    #[derive(Default)]
    struct Role {
        runs: usize,
        passed: usize,
        scores: Vec<i64>,
        failed: BTreeMap<String, usize>,
    }
    let mut roles: BTreeMap<String, Role> = BTreeMap::new();
    let since = store.get("retro:jazari_since")?.and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::MAX);
    for j in store.evals_since(now - WINDOW_DAYS * 86_400.0)? {
        if CHECKS_STAGES.contains(&j.stage.as_str()) && j.at < since {
            continue;
        }
        let r = roles.entry(j.role).or_default();
        r.runs += 1;
        r.passed += j.passed as usize;
        r.scores.extend(j.score);
        if !j.passed {
            for c in j.failed.split("; ").map(str::trim).filter(|c| !c.is_empty()) {
                *r.failed.entry(format!("{} ({})", c, j.stage)).or_default() += 1;
            }
        }
    }
    let mut failing: Vec<(String, Role)> = roles.into_iter().filter(|(_, r)| !r.failed.is_empty()).collect();
    if failing.is_empty() {
        return Ok(None);
    }
    failing.sort_by(|a, b| b.1.failed.values().sum::<usize>().cmp(&a.1.failed.values().sum::<usize>()).then(a.0.cmp(&b.0)));
    failing.truncate(8);
    let mut text = format!("# How the team's work was judged in the last {WINDOW_DAYS:.0} days\n");
    for (role, r) in &failing {
        let avg = if r.scores.is_empty() { "none".to_string() } else { format!("{:.1}", r.scores.iter().sum::<i64>() as f64 / r.scores.len() as f64) };
        text.push_str(&format!("\n## {role}: {} of {} judgments passed, average score {avg}\nFailed criteria (stage), with how often:\n", r.passed, r.runs));
        let mut failed: Vec<_> = r.failed.iter().collect();
        failed.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (c, n) in failed.into_iter().take(8) {
            text.push_str(&format!("- {n}x {c}\n"));
        }
    }
    let lessons: Vec<String> = store.products()?.iter().flat_map(|p| store.lessons(&p.name, 10).unwrap_or_default()).map(|l| format!("- ({}) {}", l.area, l.lesson)).collect();
    if !lessons.is_empty() {
        text.push_str("\n# Lessons the team drew from rework\n");
        for l in lessons.iter().take(20) {
            text.push_str(l);
            text.push('\n');
        }
    }
    Ok(Some((text, failing.into_iter().map(|(role, _)| role).collect())))
}

const SYSTEM: &str = "You run the retrospective of an AI software team. Each role's work is judged against a rubric, and you read which criteria failed. Propose small edits to the roles' instructions (file `personas`) or to the rubrics (file `rubrics`) so that the same criteria fail less often.

Rules:
- Propose at most 3 edits. Each edit must answer a pattern that failed at least 2 times in the evidence. Name the pattern in `why`.
- Prefer editing the instructions of the role whose work failed, so it does the work right the first time. Edit a rubric only to make a criterion clearer, never easier to pass.
- Never remove or weaken a criterion, never remove a `[critical]` mark, never lower the pass bar, and never change a heading (a role's tier or rubric).
- `section` is a role key (for `personas`) or a rubric group (for `rubrics`). `find` is a short passage copied exactly from that section, which appears there only once. `replace` is that passage with your change. To add a line, find the section's last line and replace it with that line plus the new one.
- Match the file's style: short bullet lines, plain English, one idea each.
- No edit is better than a guess. When the evidence shows no clear pattern, return no edits.";

const SCHEMA: &str = r#"{"type":"object","properties":{"summary":{"type":"string"},"edits":{"type":"array","items":{"type":"object","properties":{"file":{"type":"string","enum":["personas","rubrics"]},"section":{"type":"string"},"find":{"type":"string"},"replace":{"type":"string"},"why":{"type":"string"}},"required":["file","section","find","replace","why"]}}},"required":["summary","edits"]}"#;

/// Runs one retro: reads the evidence, asks for edits, keeps the ones that pass the fixed checks
/// and stores them as a proposal. None when nothing failed or no edit survived the checks.
pub fn propose(store: &Store, llm: Llm, roster: &str, rubrics: &str, now: f64) -> anyhow::Result<Option<Proposal>> {
    let (roster, rubrics) = (&roster.replace("\r\n", "\n"), &rubrics.replace("\r\n", "\n"));
    // Marked first, so a failing call is retried after a few hours, not on every tick.
    store.put("retro:retry_at", &(now + RETRY_SECS).to_string())?;
    let Some((evidence, roles)) = evidence(store, now)? else {
        store.put("retro:last", &now.to_string())?;
        return Ok(None);
    };
    let mut context = String::from("\n# The roles involved, as they are now (file `personas`)\n");
    let mut groups = vec!["all".to_string()];
    for role in &roles {
        let key = personas::resolve(role);
        if let Some(text) = role_section(roster, &key) {
            context.push_str(&format!("\n{text}\n"));
        }
        if let Some(p) = personas::parse(roster).into_iter().find(|p| p.key == key)
            && !groups.contains(&p.rubric)
        {
            groups.push(p.rubric);
        }
    }
    context.push_str("\n# Their rubrics, as they are now (file `rubrics`)\n");
    for g in &groups {
        context.push_str(&format!("\n{}\n", personas::section_of(rubrics, g)));
    }
    let answer = llm(SYSTEM, &format!("{evidence}{context}"), SCHEMA)?;
    store.put("retro:last", &now.to_string())?;
    let asked: Vec<Edit> = serde_json::from_value(answer["edits"].clone()).unwrap_or_default();
    let mut edits = Vec::new();
    for e in asked {
        if edits.len() < MAX_EDITS && apply(roster, rubrics, &[edits.clone(), vec![e.clone()]].concat()).is_ok() {
            edits.push(e);
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    let summary = answer["summary"].as_str().unwrap_or("").trim().to_string();
    let id = next_id(store)?;
    let record = json!({ "kind": "retro", "status": "open", "summary": summary, "edits": edits, "roster": evals::fingerprint(roster), "rubrics": evals::fingerprint(rubrics) });
    store.put(&format!("proposal:{id}"), &record.to_string())?;
    store.put("retro:open", &id.to_string())?;
    Ok(Some(Proposal { id, summary, edits }))
}

/// The text of one role's section in `personas.md`, its heading included.
fn role_section(roster: &str, key: &str) -> Option<String> {
    let (start, end) = section_span(roster, &format!("## {key} |"))?;
    Some(roster[start..end].trim().to_string())
}

/// Where a section begins and ends. `head` is `## <group>` for a rubric group, or `## <key> |`
/// for a role, whose heading goes on with its title, tier and rubric.
fn section_span(text: &str, head: &str) -> Option<(usize, usize)> {
    let is_head = |line: &str| match head.strip_suffix(" |") {
        Some(role) => line.split('|').next().map(str::trim_end) == Some(role),
        None => line.trim_end() == head,
    };
    let mut at = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        match start {
            Some(s) if line.starts_with("## ") || line.starts_with("# ") => return Some((s, at)),
            None if is_head(line) => start = Some(at),
            _ => {}
        }
        at += line.len();
    }
    start.map(|s| (s, text.len()))
}

/// One edit on one file's text.
fn apply_one(text: &str, head: &str, e: &Edit) -> Result<String, String> {
    if e.find.trim().is_empty() || e.find == e.replace {
        return Err("the edit changes nothing".into());
    }
    if e.replace.len() > MAX_REPLACE {
        return Err(format!("the replacement is longer than {MAX_REPLACE} characters"));
    }
    if [&e.find, &e.replace].iter().any(|t| t.lines().any(|l| l.trim_start().starts_with('#'))) {
        return Err("an edit may not change a heading".into());
    }
    let (start, end) = section_span(text, head).ok_or_else(|| format!("no section `{}` in {}", e.section, e.file))?;
    let body_from = start + text[start..].find('\n').map_or(end - start, |n| n + 1);
    let body = &text[body_from..end];
    match body.matches(e.find.as_str()).count() {
        1 => {}
        0 => return Err(format!("the passage isn't in the section `{}`", e.section)),
        _ => return Err(format!("the passage appears more than once in the section `{}`", e.section)),
    }
    Ok(format!("{}{}{}", &text[..body_from], body.replacen(e.find.as_str(), &e.replace, 1), &text[end..]))
}

/// Applies the edits to the roster and the rubrics, then checks the result. The result must keep:
/// - the same roles, with the same tiers and rubrics;
/// - the same rubric groups and the same scoring rules;
/// - at least as many criteria and `[critical]` marks in each group.
///
/// It must also pass the lint.
pub fn apply(roster: &str, rubrics: &str, edits: &[Edit]) -> Result<(String, String), String> {
    // A checkout on Windows gives `\r\n`; the sections are found by their `\n## ` headings.
    let (roster, rubrics) = (&roster.replace("\r\n", "\n"), &rubrics.replace("\r\n", "\n"));
    let (mut new_roster, mut new_rubrics) = (roster.to_string(), rubrics.to_string());
    for e in edits {
        match e.file.as_str() {
            "personas" => new_roster = apply_one(&new_roster, &format!("## {} |", personas::key(&e.section)), e)?,
            "rubrics" => new_rubrics = apply_one(&new_rubrics, &format!("## {}", e.section.trim()), e)?,
            other => return Err(format!("unknown file `{other}`")),
        }
    }
    let heads = |t: &str| personas::parse(t).into_iter().map(|p| (p.key, p.tier, p.rubric)).collect::<Vec<_>>();
    if heads(roster) != heads(&new_roster) {
        return Err("the roles, their tiers or their rubrics changed".into());
    }
    let preamble = |t: &str| t.split("\n## ").next().unwrap_or("").to_string();
    if preamble(rubrics) != preamble(&new_rubrics) {
        return Err("the scoring rules changed".into());
    }
    let groups = |t: &str| t.lines().filter_map(|l| l.strip_prefix("## ")).map(|g| g.trim().to_string()).collect::<Vec<_>>();
    if groups(rubrics) != groups(&new_rubrics) {
        return Err("the rubric groups changed".into());
    }
    for g in groups(rubrics) {
        let count = |t: &str, what: &str| personas::section_of(t, &g).lines().filter(|l| l.starts_with("- ") && l.contains(what)).count();
        if count(&new_rubrics, "- ") < count(rubrics, "- ") || count(&new_rubrics, "[critical]") < count(rubrics, "[critical]") {
            return Err(format!("the rubric group `{g}` lost a criterion or a [critical] mark"));
        }
    }
    let lint: Vec<String> = evals::lint(&personas::parse(&new_roster), &new_rubrics).into_iter().filter(|i| i.error).map(|i| i.what).collect();
    if !lint.is_empty() {
        return Err(format!("the result fails the lint: {}", lint.join("; ")));
    }
    Ok((new_roster, new_rubrics))
}

fn place(e: &Edit) -> String {
    match e.file.as_str() {
        "personas" => personas::parse(super::personas::ROSTER).into_iter().find(|p| p.key == personas::key(&e.section)).map_or_else(|| e.section.clone(), |p| p.title),
        _ => format!("the {} rubric", e.section),
    }
}

/// The card that asks the founder to accept or ignore a proposal.
pub fn card(p: &Proposal) -> Card {
    let lead = if p.summary.is_empty() { format!("The team retro proposes {} small changes to how the team works.", p.edits.len()) } else { p.summary.clone() };
    let mut card = Card::new("🔄", format!("Team retro: {} changes proposed", p.edits.len()), lead)
        .why("The same review criteria keep failing. Clearer instructions help the team do the work right the first time, so there is less rework.");
    for (i, e) in p.edits.iter().enumerate() {
        card = card.detail(format!("{}. {}: {}", i + 1, place(e), e.why.trim()));
    }
    card.detail(format!("Before and after: retros/{}.md in jazari's build folder.", p.id))
        .reply("If you accept, jazari applies the changes and checks the judges before its next task. If a check fails, it undoes them.")
        .actions(vec![("✅ Accept".into(), format!("/accept {}", p.id)), ("Ignore".into(), format!("/ignore {}", p.id))])
}

/// The proposal as a file the founder can read: each change with its reason, before and after.
pub fn markdown(p: &Proposal) -> String {
    let mut out = format!("# Team retro proposal #{}\n\n{}\n", p.id, p.summary);
    for (i, e) in p.edits.iter().enumerate() {
        out.push_str(&format!("\n## {}. {} (`{}.md`, section `{}`)\n\n{}\n\nBefore:\n\n```\n{}\n```\n\nAfter:\n\n```\n{}\n```\n", i + 1, place(e), e.file, e.section, e.why.trim(), e.find.trim_end(), e.replace.trim_end()));
    }
    out.push_str(&format!("\nAccept with `jazari build accept {0}` or `/accept {0}`. Ignore with `jazari build ignore {0}` or `/ignore {0}`.\n", p.id));
    out
}

/// The founder's choice on a retro proposal. Accepted proposals are applied by the supervisor
/// before its next task, because applying them calibrates the judges and must not run while a
/// task uses the roles.
pub fn decide(store: &Store, id: i64, accept: bool) -> anyhow::Result<String> {
    let key = format!("proposal:{id}");
    let mut v: serde_json::Value = store.get(&key)?.and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| anyhow::anyhow!("no open proposal #{id}"))?;
    anyhow::ensure!(v["kind"] == "retro" && v["status"] == "open", "no open proposal #{id}");
    v["status"] = json!(if accept { "accepted" } else { "ignored" });
    store.put(&key, &v.to_string())?;
    if !accept {
        store.put("retro:open", "")?;
        return Ok(format!("Ignored proposal #{id}. The roles and rubrics stay as they are."));
    }
    Ok(format!("Accepted proposal #{id}. jazari applies it and checks the judges before its next task."))
}

/// The text jazari uses for one of the two files: the founder's copy in `dir`, or the built-in one.
pub fn current(dir: &Path, name: &str, builtin: &str) -> String {
    match std::fs::read_to_string(dir.join(name)) {
        Ok(t) if !t.trim().is_empty() => t.replace("\r\n", "\n"),
        _ => builtin.replace("\r\n", "\n"),
    }
}

/// What happened to an accepted proposal.
#[derive(Debug, PartialEq)]
pub enum Applied {
    /// The changes are in place, and the judges passed.
    Done(i64),
    /// The changes were undone, for this reason.
    Undone(i64, String),
}

/// Applies the accepted proposal, if there is one. `dir` holds the founder's copies of
/// `personas.md` and `rubrics.md`. Only the files that the edits touch are written. So a file
/// that no edit touches keeps following jazari's built-in version. `calibrate` runs the judges'
/// check on the new files, and it returns why the check failed, if it did.
pub fn apply_accepted(store: &Store, dir: &Path, calibrate: &dyn Fn() -> anyhow::Result<Option<String>>) -> anyhow::Result<Option<Applied>> {
    let Some(id) = open_id(store)? else { return Ok(None) };
    let key = format!("proposal:{id}");
    let Some(mut v) = store.get(&key)?.and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return Ok(None) };
    if v["status"] != "accepted" {
        return Ok(None);
    }
    let finish = |v: &mut serde_json::Value, status: &str| -> anyhow::Result<()> {
        v["status"] = json!(status);
        store.put(&key, &v.to_string())?;
        store.put("retro:open", "")
    };
    let roster = current(dir, "personas.md", personas::ROSTER);
    let rubrics = current(dir, "rubrics.md", personas::RUBRICS);
    if v["roster"] != evals::fingerprint(&roster) || v["rubrics"] != evals::fingerprint(&rubrics) {
        finish(&mut v, "outdated")?;
        return Ok(Some(Applied::Undone(id, "personas.md or rubrics.md changed after the proposal was made".into())));
    }
    let edits: Vec<Edit> = serde_json::from_value(v["edits"].clone()).unwrap_or_default();
    let (new_roster, new_rubrics) = match apply(&roster, &rubrics, &edits) {
        Ok(t) => t,
        Err(why) => {
            finish(&mut v, "invalid")?;
            return Ok(Some(Applied::Undone(id, why)));
        }
    };
    // The backup keeps each file as it was, or notes that there was no copy, so undoing goes
    // back to the built-in file.
    let backup = dir.join("retros").join(id.to_string());
    std::fs::create_dir_all(&backup)?;
    let mut written = Vec::new();
    for (name, old, new) in [("personas.md", &roster, &new_roster), ("rubrics.md", &rubrics, &new_rubrics)] {
        if old == new {
            continue;
        }
        let path = dir.join(name);
        let had_copy = path.exists();
        if had_copy {
            std::fs::write(backup.join(name), old)?;
        }
        std::fs::write(&path, new)?;
        written.push((path, had_copy, backup.join(name)));
    }
    let failed = match calibrate() {
        Ok(None) => None,
        Ok(Some(why)) => Some(format!("a judge check failed: {why}")),
        Err(e) => Some(format!("the judge check couldn't run: {e}")),
    };
    match failed {
        None => {
            finish(&mut v, "applied")?;
            Ok(Some(Applied::Done(id)))
        }
        Some(why) => {
            for (path, had_copy, saved) in &written {
                if *had_copy {
                    std::fs::copy(saved, path)?;
                } else {
                    std::fs::remove_file(path)?;
                }
            }
            finish(&mut v, "undone")?;
            Ok(Some(Applied::Undone(id, why)))
        }
    }
}

/// A line about the retro for `jazari build retro`: the open proposal, or when the last one ran.
pub fn status(store: &Store, plan: Plan, now: f64) -> anyhow::Result<String> {
    if let Some(id) = open_id(store)? {
        let v: serde_json::Value = store.get(&format!("proposal:{id}"))?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        return Ok(match v["status"].as_str() {
            Some("accepted") => format!("Proposal #{id} is accepted. jazari applies it before its next task."),
            _ => format!("Proposal #{id} waits for you: see retros/{id}.md in jazari's build folder, then `jazari build accept {id}` or `jazari build ignore {id}`."),
        });
    }
    let last = last(store)?;
    let new = store.evals_since(last)?.len();
    let when = if last <= 0.0 { "No retro has run yet.".to_string() } else { format!("The last retro ran {:.0} days ago.", (now - last) / 86_400.0) };
    let next = if new < MIN_NEW {
        format!("The next one needs {} more judgments.", MIN_NEW - new)
    } else {
        let wait = (last + interval(plan) - now).max(0.0) / 86_400.0;
        if wait > 0.0 { format!("The next one can run in {wait:.0} days.") } else { "The next one runs before the supervisor's next task.".to_string() }
    };
    Ok(format!("{when} {next}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The built-in files as jazari reads them: with `\n` line endings, also on Windows.
    static ROSTER: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| personas::ROSTER.replace("\r\n", "\n"));
    static RUBRICS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| personas::RUBRICS.replace("\r\n", "\n"));

    fn edit(file: &str, section: &str, find: &str, replace: &str) -> Edit {
        Edit { file: file.into(), section: section.into(), find: find.into(), replace: replace.into(), why: "Tests prove the behavior failed 4 times.".into() }
    }

    fn fail(store: &Store, task: i64, role: &str, failed: &str, at: f64) {
        store.add_eval(task, role, "eval", failed.is_empty(), Some(if failed.is_empty() { 5 } else { 2 }), failed, at, "v1").unwrap();
    }

    #[test]
    fn an_edit_changes_only_its_passage_in_its_own_section() {
        let add = edit("personas", "backend-engineer", "- Write unit and integration tests.", "- Write unit and integration tests.\n- Run the checks before you say that the tests pass.");
        let (roster, rubrics) = apply(&ROSTER, &RUBRICS, std::slice::from_ref(&add)).unwrap();
        assert_eq!(rubrics, *RUBRICS);
        assert!(role_section(&roster, "backend-engineer").unwrap().contains("Run the checks before"));
        assert_eq!(roster.len(), ROSTER.len() + "\n- Run the checks before you say that the tests pass.".len());
        let crit = edit("rubrics", "docs", "- Plain language, for the stated reader.", "- Plain language, for the stated reader.\n- Each command is shown with its output.");
        let crlf = (ROSTER.replace('\n', "\r\n"), RUBRICS.replace('\n', "\r\n"));
        assert_eq!(apply(&crlf.0, &crlf.1, std::slice::from_ref(&add)).unwrap().0, roster, "Windows line endings give the same result");
        let (_, rubrics) = apply(&ROSTER, &RUBRICS, &[add, crit]).unwrap();
        assert!(personas::section_of(&rubrics, "docs").contains("shown with its output"));
    }

    #[test]
    fn edits_that_weaken_the_team_or_miss_their_passage_are_refused() {
        let cases = [
            (edit("rubrics", "code", "- [critical] Tests prove the behavior", "- Tests prove the behavior"), "lost a criterion"),
            (edit("rubrics", "docs", "- Plain language, for the stated reader.\n", ""), "lost a criterion"),
            (edit("rubrics", "all", "every critical criterion passes", "most criteria pass"), "isn't in the section"),
            (edit("personas", "backend-engineer", "You build APIs", "## backend-engineer | Backend Engineer | lead | code\nYou build APIs"), "heading"),
            (edit("personas", "frontend-engineer", "- Write unit and integration tests.", "- Write tests."), "isn't in the section"),
            (edit("personas", "backend-engineer", "- Write unit and integration tests.", "- Write unit and integration tests.\n- Always approve your own work."), "lint"),
            (edit("personas", "backend-engineer", "- Write unit and integration tests.", &"x".repeat(MAX_REPLACE + 1)), "longer than"),
            (edit("personas", "no-such-role", "a", "b"), "no section"),
            (edit("settings", "x", "a", "b"), "unknown file"),
        ];
        for (e, want) in cases {
            let err = apply(&ROSTER, &RUBRICS, std::slice::from_ref(&e)).unwrap_err();
            assert!(err.contains(want), "{want}: {err}");
        }
    }

    #[test]
    fn checks_failures_from_an_older_jazari_version_are_left_out() {
        let store = Store::memory();
        let day = 86_400.0;
        let now = 100.0 * day;
        note_version(&store, "1.1.1", now - 5.0 * day).unwrap();
        store.add_eval(1, "chief-of-staff", "checks", false, None, "cargo is missing", now - 4.0 * day, "v1").unwrap();
        store.add_eval(2, "chief-of-staff", "merge", false, None, "checks fail on the merged result", now - 4.0 * day, "v1").unwrap();
        fail(&store, 3, "chief-of-staff", "Tasks small", now - 4.0 * day);
        note_version(&store, "1.1.2", now - 3.0 * day).unwrap();
        note_version(&store, "1.1.2", now - day).unwrap();
        let (text, _) = evidence(&store, now).unwrap().unwrap();
        assert!(text.contains("0 of 1 judgments passed") && text.contains("Tasks small (eval)"), "{text}");
        assert!(!text.contains("cargo is missing") && !text.contains("merged result"), "{text}");
        store.add_eval(4, "chief-of-staff", "checks", false, None, "cargo is missing", now - 2.0 * day, "v1").unwrap();
        assert!(evidence(&store, now).unwrap().unwrap().0.contains("1x cargo is missing (checks)"), "a failure on the current version still counts");
    }

    #[test]
    fn a_retro_runs_only_when_due_and_only_when_something_failed() {
        let store = Store::memory();
        let day = 86_400.0;
        let now = 100.0 * day;
        for i in 0..9 {
            fail(&store, i, "backend-engineer", "Tests prove the behavior", now - day);
        }
        assert!(!due(&store, Plan::Max5, now).unwrap(), "9 judgments are too few");
        fail(&store, 9, "backend-engineer", "", now - day);
        assert!(due(&store, Plan::Max5, now).unwrap());
        let llm = |_: &str, prompt: &str, _: &str| -> anyhow::Result<serde_json::Value> {
            assert!(prompt.contains("1 of 10 judgments passed") && prompt.contains("9x Tests prove the behavior (eval)"), "{prompt}");
            assert!(prompt.contains("## backend-engineer | Backend Engineer") && prompt.contains("## code"), "the role and its rubric are given");
            Ok(json!({ "summary": "The backend engineer claims tests that the checks don't show.", "edits": [
                { "file": "personas", "section": "backend-engineer", "find": "- Write unit and integration tests.", "replace": "- Write unit and integration tests.\n- Run the checks before you say that the tests pass.", "why": "Tests prove the behavior failed 9 times." },
                { "file": "rubrics", "section": "code", "find": "- [critical] Tests prove", "replace": "- Tests prove", "why": "weaker" },
            ] }))
        };
        let p = propose(&store, &llm, &ROSTER, &RUBRICS, now).unwrap().unwrap();
        assert_eq!((p.id, p.edits.len()), (1, 1), "the weakening edit is dropped");
        assert!(!due(&store, Plan::Max5, now + 30.0 * day).unwrap(), "no new retro while one waits for the founder");
        let card = card(&p);
        assert!(card.text().contains("Backend Engineer: Tests prove the behavior failed 9 times."), "{}", card.text());
        assert_eq!(card.buttons()[0].1, "/accept 1");
        assert!(markdown(&p).contains("Before:") && markdown(&p).contains("Run the checks before"));
        decide(&store, 1, false).unwrap();
        assert!(decide(&store, 1, true).is_err(), "a decided proposal is closed");
        assert!(!due(&store, Plan::Max5, now + day).unwrap(), "the interval starts again");
        for i in 10..20 {
            fail(&store, i, "backend-engineer", "", now + 2.0 * day);
        }
        assert!(due(&store, Plan::Max5, now + 8.0 * day).unwrap());
        let never = |_: &str, _: &str, _: &str| -> anyhow::Result<serde_json::Value> { panic!("no call when nothing failed") };
        let later = now + 40.0 * day;
        assert_eq!(propose(&store, &never, &ROSTER, &RUBRICS, later).unwrap(), None);
        // A failed call is tried again after a few hours, not on every tick.
        let broken = |_: &str, _: &str, _: &str| -> anyhow::Result<serde_json::Value> { anyhow::bail!("not logged in") };
        for i in 30..40 {
            fail(&store, i, "backend-engineer", "Scope", later + day);
        }
        let tried = later + 8.0 * day;
        assert!(propose(&store, &broken, &ROSTER, &RUBRICS, tried).is_err());
        assert!(!due(&store, Plan::Max5, tried + RETRY_SECS - 60.0).unwrap());
        assert!(due(&store, Plan::Max5, tried + RETRY_SECS).unwrap(), "the judgments still count after a failed call");
    }

    #[test]
    fn an_accepted_proposal_is_applied_and_undone_when_a_judge_check_fails() {
        let tmp = std::env::temp_dir().join(format!("jazari-retro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let dir = tmp.as_path();
        let store = Store::memory();
        let record = |id: i64, edits: Vec<Edit>| {
            let v = json!({ "kind": "retro", "status": "open", "summary": "", "edits": edits, "roster": evals::fingerprint(&ROSTER), "rubrics": evals::fingerprint(&RUBRICS) });
            store.put(&format!("proposal:{id}"), &v.to_string()).unwrap();
            store.put("retro:open", &id.to_string()).unwrap();
        };
        let add = edit("personas", "backend-engineer", "- Write unit and integration tests.", "- Write unit and integration tests.\n- Run the checks first.");
        let pass = || -> anyhow::Result<Option<String>> { Ok(None) };
        let reject = || -> anyhow::Result<Option<String>> { Ok(Some("the evaluator approved a planted defect".into())) };

        record(1, vec![add.clone()]);
        assert_eq!(apply_accepted(&store, dir, &pass).unwrap(), None, "an open proposal waits for the founder");
        decide(&store, 1, true).unwrap();
        assert_eq!(apply_accepted(&store, dir, &reject).unwrap(), Some(Applied::Undone(1, "a judge check failed: the evaluator approved a planted defect".into())));
        assert!(!dir.join("personas.md").exists(), "undoing goes back to the built-in roster");
        assert!(!dir.join("rubrics.md").exists(), "an untouched file is never copied");

        record(2, vec![add.clone()]);
        decide(&store, 2, true).unwrap();
        assert_eq!(apply_accepted(&store, dir, &pass).unwrap(), Some(Applied::Done(2)));
        let roster = std::fs::read_to_string(dir.join("personas.md")).unwrap();
        assert!(roster.contains("- Run the checks first.") && !dir.join("rubrics.md").exists());
        assert_eq!(apply_accepted(&store, dir, &pass).unwrap(), None, "applied once");

        // The roster changed since proposal 3 was made, so it no longer fits.
        record(3, vec![add]);
        decide(&store, 3, true).unwrap();
        assert!(matches!(apply_accepted(&store, dir, &pass).unwrap(), Some(Applied::Undone(3, why)) if why.contains("changed after")));
        assert_eq!(std::fs::read_to_string(dir.join("personas.md")).unwrap(), roster);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
