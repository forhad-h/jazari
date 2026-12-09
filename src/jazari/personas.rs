//! The roles jazari's workers take, from `assets/jazari/personas.md`, or from
//! `~/.jazari/build/personas.md` when the founder keeps their own (`rubrics.md` likewise). Each
//! run gets the shared worker rules plus its role's mandate. The role's tier is one of the
//! signals that pick the model ([`super::model_choice`]).

pub const ROSTER: &str = include_str!("../../assets/jazari/personas.md");
pub const RULES: &str = include_str!("../../assets/jazari/personas/worker.md");
pub const RUBRICS: &str = include_str!("../../assets/jazari/rubrics.md");

/// The founder's own copy of a built-in file, when there is one. Line endings are made `\n`:
/// a checkout or an editor on Windows writes `\r\n`, and the sections are found by their
/// `\n## ` headings.
fn custom(name: &str, builtin: &'static str) -> std::borrow::Cow<'static, str> {
    let text = match std::fs::read_to_string(super::dir().join(name)) {
        Ok(text) if !cfg!(test) && !text.trim().is_empty() => std::borrow::Cow::Owned(text),
        _ => std::borrow::Cow::Borrowed(builtin),
    };
    if text.contains('\r') { text.replace("\r\n", "\n").into() } else { text }
}

/// The shared worker rules, with `\n` line endings.
pub fn rules() -> String {
    RULES.replace("\r\n", "\n")
}

pub fn roster_text() -> std::borrow::Cow<'static, str> {
    custom("personas.md", ROSTER)
}

pub fn rubrics_text() -> std::borrow::Cow<'static, str> {
    custom("rubrics.md", RUBRICS)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tier {
    Lead,
    Build,
    Triage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Persona {
    pub key: String,
    pub title: String,
    pub tier: Tier,
    /// The `rubrics.md` section the evaluator judges this role's work by.
    pub rubric: String,
    pub mandate: String,
}

impl Persona {
    /// Planning roles may queue a whole milestone; the others a few follow-ups.
    pub fn max_follow_ups(&self) -> usize {
        if self.tier == Tier::Lead { 8 } else { 3 }
    }

    /// The criteria this role's work is judged by: the shared ones, then its own.
    pub fn rubric(&self) -> String {
        format!("{}\n{}", rubric_section("all"), rubric_section(&self.rubric))
    }

    /// The system prompt a worker in this role gets.
    pub fn system_prompt(&self) -> String {
        let mut s = format!("{}\n# Your role: {}\n\n{}\n", rules(), self.title, self.mandate.trim());
        if self.tier == Tier::Lead {
            s.push_str("\nRoles you can give follow-up tasks to: ");
            s.push_str(&all().iter().map(|p| p.key.as_str()).collect::<Vec<_>>().join(", "));
            s.push('\n');
        }
        s
    }
}

pub fn parse(text: &str) -> Vec<Persona> {
    let mut out: Vec<Persona> = Vec::new();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            let parts: Vec<&str> = head.split('|').map(str::trim).collect();
            if let [key, title, tier, rubric] = parts.as_slice() {
                let tier = match *tier {
                    "lead" => Tier::Lead,
                    "triage" => Tier::Triage,
                    _ => Tier::Build,
                };
                out.push(Persona { key: key.to_string(), title: title.to_string(), tier, rubric: rubric.to_string(), mandate: String::new() });
                continue;
            }
        }
        if let Some(p) = out.last_mut() {
            p.mandate.push_str(line);
            p.mandate.push('\n');
        }
    }
    out
}

/// One `## name` section of `rubrics.md`, its heading included.
pub fn rubric_section(name: &str) -> String {
    section_of(&rubrics_text(), name)
}

pub fn section_of(text: &str, name: &str) -> String {
    let head = format!("## {name}");
    let Some(start) = text.find(&format!("\n{head}\n")) else { return String::new() };
    let body = &text[start + 1..];
    let end = body[head.len()..].find("\n## ").map_or(body.len(), |e| e + head.len() + 1);
    body[..end].trim().to_string()
}

/// The rubric groups `rubrics.md` defines, besides `all`.
pub fn rubric_groups() -> Vec<String> {
    rubrics_text().lines().filter_map(|l| l.strip_prefix("## ")).map(|g| g.trim().to_string()).filter(|g| g != "all").collect()
}

/// How the evaluator scores: the scale and the pass rule at the top of `rubrics.md`.
pub fn scoring_rules() -> String {
    rubrics_text().split("\n## ").next().unwrap_or("").trim_start_matches("# jazari rubrics").trim().to_string()
}

pub fn all() -> Vec<Persona> {
    parse(&roster_text())
}

/// `"Backend Engineer"`, `backend_engineer` and `backend-engineer` name the same role.
pub fn key(role: &str) -> String {
    role.trim().to_ascii_lowercase().replace([' ', '_', '/'], "-")
}

/// Names workers use for roles in the roster.
const ALIASES: [(&str, &str); 16] = [
    ("developer", "engineer"), ("software-engineer", "engineer"), ("dev", "engineer"), ("devops", "platform-engineer"),
    ("sre", "platform-engineer"), ("qa", "qa-engineer"), ("tester", "qa-engineer"), ("security", "appsec-engineer"),
    ("security-engineer", "appsec-engineer"), ("designer", "ui-designer"), ("writer", "technical-writer"), ("pm", "product-manager"),
    ("cto", "architect"), ("reviewer", "code-reviewer"), ("frontend", "frontend-engineer"), ("backend", "backend-engineer"),
];

/// The roster key a role name stands for: its own key, an alias's, or `engineer`.
pub fn resolve(role: &str) -> String {
    let k = key(role);
    let k = ALIASES.iter().find(|(a, _)| *a == k).map_or(k, |(_, to)| to.to_string());
    if all().iter().any(|p| p.key == k) { k } else { "engineer".into() }
}

/// The persona for a role; an unknown role is a general engineer. A founder's roster without an
/// `engineer` falls back to the built-in one (lint reports the gap, and the supervisor won't start
/// until it is fixed).
pub fn find(role: &str) -> Persona {
    let k = resolve(role);
    all()
        .into_iter()
        .find(|p| p.key == k)
        .or_else(|| parse(&ROSTER.replace("\r\n", "\n")).into_iter().find(|p| p.key == "engineer"))
        .expect("the built-in roster has an engineer")
}

/// The engineering specialities, and the words in a task that point to each one. The more
/// specific ones come first. A word that ends in `*` matches every word that starts with it; a
/// word with a space, `.` or `/` matches anywhere in the text.
const SPECIALITIES: &[(&str, &[&str])] = &[
    ("database-engineer", &["migration*", "schema*", "index", "indexes", "sql", "postgres*", "sqlite", "prisma", "database*"]),
    ("mobile-engineer", &["ios", "android", "swift", "kotlin", "react native", "mobile"]),
    ("ml-engineer", &["embedding*", "fine-tun*", "llm", "model evaluation", "eval set*", "ml"]),
    ("data-engineer", &["etl", "ingest*", "data pipeline*", "dataset*", "lineage"]),
    ("platform-engineer", &["ci", "workflow*", "docker*", "dockerfile", "container*", "egress", "terraform", "kubernetes", ".github/", "github actions", "observability", "backup*", "install*", "release*"]),
    ("frontend-engineer", &["ui", "css", "html", "react", "component*", "page*", "button*", "screen*", "frontend", "browser", "layout*"]),
    ("backend-engineer", &["api", "apis", "endpoint*", "server*", "route*", "service*", "backend", "webhook*", "auth*", "login*", "session*"]),
];

/// The engineering speciality that a task's text points to, if any.
pub fn speciality(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').filter(|w| !w.is_empty()).collect();
    let hit = |w: &str| match w.strip_suffix('*') {
        _ if w.contains([' ', '.', '/']) => lower.contains(w),
        Some(stem) => words.iter().any(|x| x.starts_with(stem)),
        None => words.contains(&w),
    };
    SPECIALITIES.iter().find(|(_, list)| list.iter().any(|w| hit(w))).map(|(key, _)| *key)
}

/// The role for a new task. A generic `engineer` (or a name that the roster does not know)
/// becomes a speciality, because each speciality's mandate carries rules that the generic one
/// lacks, such as authorization checks for an API or reversible migrations. The speciality
/// comes from the task's text, else from `owner`, the role that built the work the task follows.
/// A speciality that is missing from the founder's own roster is not used.
pub fn specialise(role: &str, text: &str, owner: Option<&str>) -> String {
    let role = resolve(role);
    if role != "engineer" {
        return role;
    }
    let known = |k: &str| SPECIALITIES.iter().any(|(key, _)| *key == k) && all().iter().any(|p| p.key == k);
    let from_owner = owner.map(resolve).filter(|o| known(o));
    speciality(text).filter(|k| known(k)).map(str::to_string).or(from_owner).unwrap_or(role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_roster_has_every_department_and_unique_keys() {
        let all = all();
        assert!(all.len() >= 30, "{}", all.len());
        let mut keys: Vec<_> = all.iter().map(|p| p.key.clone()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), all.len());
        for k in ["chief-of-staff", "architect", "code-reviewer", "appsec-engineer", "red-team", "ux-designer", "support-agent"] {
            assert!(all.iter().any(|p| p.key == k), "{k}");
        }
        assert!(all.iter().all(|p| !p.mandate.trim().is_empty()));
        for g in ["code", "plan", "design", "docs", "security"] {
            assert!(all.iter().any(|p| p.rubric == g), "{g}");
        }
        assert!(all.iter().all(|p| ["code", "plan", "design", "docs", "security"].contains(&p.rubric.as_str())));
    }

    #[test]
    fn each_role_is_judged_by_the_shared_and_its_own_criteria() {
        let r = find("chief-of-staff").rubric();
        assert!(r.starts_with("## all") && r.contains("Claims match evidence") && r.contains("## plan") && r.contains("STRIDE"));
        assert!(!r.contains("## code") && !r.contains("WCAG"));
        let r = find("backend-engineer").rubric();
        assert!(r.contains("## code") && r.contains("Tests prove the behavior") && !r.contains("## security"));
        assert!(find("red-team").rubric().contains("regression test that fails before the fix"));
        assert!(find("blue-team").rubric().contains("\"fix unverified\"") && find("red-team").rubric().contains("Each exploit has a control"));
        let red = find("red-team").mandate;
        assert!(red.contains("loopback") && red.contains("control request") && red.contains("team/redteam/exploits/"));
        assert!(scoring_rules().contains("5: ready to ship") && !scoring_rules().contains("## all"));
        let crlf = custom("no-such-file.md", "# t\r\n\r\n## all\r\n- [critical] Scope\r\n");
        assert_eq!(section_of(&crlf, "all"), "## all\n- [critical] Scope", "Windows line endings parse the same");
        let roster = parse(&custom("no-such-file.md", "# r\r\n## engineer | Engineer | build | code\r\nShip small changes.\r\n"));
        assert_eq!((roster.len(), roster[0].key.as_str(), roster[0].rubric.as_str(), roster[0].tier), (1, "engineer", "code", Tier::Build));
        assert_eq!(roster[0].mandate, "Ship small changes.\n");
        assert!(!rules().contains('\r'));
    }

    #[test]
    fn roles_get_their_tier_and_prompt() {
        let cos = find("Chief of Staff");
        assert_eq!((cos.key.as_str(), cos.tier, cos.max_follow_ups()), ("chief-of-staff", Tier::Lead, 8));
        assert!(cos.system_prompt().contains("Roles you can give follow-up tasks to: chief-of-staff"));
        let be = find("backend_engineer");
        assert_eq!((be.tier, be.max_follow_ups()), (Tier::Build, 3));
        assert!(be.system_prompt().contains("# Your role: Backend Engineer") && !be.system_prompt().contains("Roles you can give"));
        assert_eq!(find("support agent").tier, Tier::Triage);
        assert_eq!(find("Game Designer").key, "engineer");
        assert_eq!((resolve("Developer"), resolve("devops"), resolve("QA"), resolve("Backend Engineer")), ("engineer".into(), "platform-engineer".into(), "qa-engineer".into(), "backend-engineer".into()));
    }

    #[test]
    fn a_generic_engineer_task_gets_a_speciality_from_its_text_or_its_owner() {
        assert_eq!(specialise("engineer", "Add a migration for the orders table", None), "database-engineer");
        assert_eq!(specialise("developer", "Rate-limit the login endpoint", None), "backend-engineer");
        assert_eq!(specialise("engineer", "Run the checks in CI on Windows", None), "platform-engineer");
        assert_eq!(specialise("engineer", "Make the settings page keyboard friendly", None), "frontend-engineer");
        assert_eq!(specialise("Game Designer", "Show the score in the header component", None), "frontend-engineer");
        assert_eq!(specialise("engineer", "Take the URL host after the last '@'", Some("platform-engineer")), "platform-engineer", "no word matches, so the builder's speciality");
        assert_eq!(specialise("engineer", "Take the URL host after the last '@'", Some("code-reviewer")), "engineer", "a judge is not a speciality");
        assert_eq!(specialise("engineer", "Rename a helper", None), "engineer");
        assert_eq!(specialise("qa-engineer", "Test the login endpoint", None), "qa-engineer", "a named role stays");
        assert_eq!(speciality("circle the city"), None, "ci matches only the whole word");
        assert_eq!(speciality("Update .github/workflows/ci.yml"), Some("platform-engineer"));
    }
}
