//! The manifest: one short description of jazari, made from the tables that the code runs on.
//! It lists the build commands, the roles, the scheduled jobs and the `team/` files. Every part
//! that describes jazari to a model (the prompt and skill generator, the sorter of plain
//! messages) reads it, so no part has to guess a name. `jazari manifest` prints it.

use super::commands::{Scope, SPECS};
use super::{cadence, personas};
use serde::Serialize;

/// The files in a product's `team/` folder that jazari and its roles read and write: the path
/// and what the file holds.
pub const TEAM_FILES: &[(&str, &str)] = &[
    (super::supervisor::CHECKS, "the checks that every change must pass before a merge"),
    (super::egress::FILE, "the hosts that the product's container can reach"),
    ("team/VISION.md", "the problem, the users, what success means, risks and assumptions"),
    ("team/ROADMAP.md", "the milestones"),
    ("team/DECISIONS/", "architecture decision records (ADRs)"),
    ("team/PRDS/", "short product requirement documents"),
    ("team/THREAT-MODEL.md", "the threats, ranked"),
    ("team/SECURITY.md", "the security design"),
    ("team/SECURITY-FINDINGS.md", "the red team's proven findings and verdict"),
    ("team/redteam/exploits/", "the red team's exploit scripts; each run repeats them first"),
    ("team/RISK-REGISTER.md", "each risk with an owner, likelihood, impact and treatment"),
    ("team/PRIVACY.md", "what personal data is kept, why, and where"),
    ("team/CONTROLS.md", "the compliance controls, with evidence"),
    ("team/INCIDENTS/", "the incident reports (RCA)"),
    ("team/UX-NOTES.md", "the user flows that were audited, and what was found"),
    ("team/RESEARCH.md", "findings from feedback, issues and analytics"),
    ("team/MARKET.md", "market research, with sources"),
    ("team/LEARNINGS/", "lessons from rework, one file per area; README.md lists them"),
    ("team/RUNBOOKS/", "the exact steps that the founder runs (production, payments, outreach)"),
    ("team/DRAFTS/", "announcements and emails that wait for the founder; support/ holds replies"),
];

#[derive(Serialize)]
pub struct Command {
    pub name: &'static str,
    pub args: &'static str,
    pub summary: &'static str,
    /// Where it runs: `shell` (the build shell), `dashboard` (the Build view's command line)
    /// and `telegram`.
    pub runs_in: Vec<&'static str>,
    /// The same command on the command line, when there is one.
    pub cli: Option<String>,
}

#[derive(Serialize)]
pub struct Role {
    pub key: String,
    pub title: String,
    pub tier: String,
    /// The rubric group that the role's work is judged by.
    pub area: String,
}

#[derive(Serialize)]
pub struct Job {
    pub key: &'static str,
    pub role: &'static str,
    pub title: &'static str,
    pub brief: &'static str,
    pub days_pro: f64,
    pub days_max5: f64,
    pub days_max20: f64,
    pub run_now: String,
    pub cli: String,
}

#[derive(Serialize)]
pub struct TeamFile {
    pub path: &'static str,
    pub what: &'static str,
}

#[derive(Serialize)]
pub struct Manifest {
    pub commands: Vec<Command>,
    pub roles: Vec<Role>,
    pub jobs: Vec<Job>,
    pub team_files: Vec<TeamFile>,
}

/// The command line form of a build command, when it has one.
fn cli(name: &str) -> Option<String> {
    match name {
        // `/clean` has no `jazari build` form: `jazari watch clean` is the full disk cleanup.
        "help" | "team" | "quit" | "clean" => None,
        "add" => Some("jazari build product add".into()),
        "run" => Some("jazari build job".into()),
        "autoanswer" => Some("jazari build auto-answer".into()),
        "pause_task" => Some("jazari build pause-task".into()),
        "resume_task" => Some("jazari build resume-task".into()),
        _ => Some(format!("jazari build {name}")),
    }
}

fn runs_in(scope: Scope) -> Vec<&'static str> {
    match scope {
        Scope::Both => vec!["shell", "dashboard", "telegram"],
        Scope::Terminal => vec!["shell", "dashboard"],
        Scope::Shell => vec!["shell"],
    }
}

/// The manifest's data, from the command table, the roster, the jobs and [`TEAM_FILES`].
pub fn data() -> Manifest {
    Manifest {
        commands: SPECS.iter().map(|s| Command { name: s.name, args: s.args, summary: s.summary, runs_in: runs_in(s.scope), cli: cli(s.name) }).collect(),
        roles: personas::all()
            .into_iter()
            .map(|p| Role { key: p.key, title: p.title, tier: format!("{:?}", p.tier).to_lowercase(), area: p.rubric })
            .collect(),
        jobs: cadence::JOBS
            .iter()
            .map(|j| Job {
                key: j.key,
                role: j.role,
                title: j.title,
                brief: j.brief,
                days_pro: j.days[0],
                days_max5: j.days[1],
                days_max20: j.days[2],
                run_now: format!("/job {} [product]", j.key),
                cli: format!("jazari build job {} [product]", j.key),
            })
            .collect(),
        team_files: TEAM_FILES.iter().map(|&(path, what)| TeamFile { path, what }).collect(),
    }
}

const INTRO: &str = "# jazari manifest

jazari runs a team of AI roles that builds the founder's products (`jazari build`). It also watches the Claude Code sessions on this machine (`jazari watch`). This list comes from jazari's own tables, so its names are exact.";

/// The commands section only.
fn commands_md(m: &Manifest) -> String {
    let mut out = vec!["## Build commands".to_string(), "Each one runs in the build shell (`jazari build`), the dashboard's Build view command line (`/`), and Telegram, unless it says otherwise. On the command line, `/name` is `jazari build name`, unless it says otherwise.".into()];
    for c in &m.commands {
        let head = if c.args.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.args) };
        let mut line = format!("- `{head}`: {}.", c.summary);
        if !c.runs_in.contains(&"telegram") {
            line += &format!(" Only in: {}.", c.runs_in.join(", "));
        }
        match &c.cli {
            None => line += " No CLI form.",
            Some(cli) if *cli != format!("jazari build {}", c.name) => line += &format!(" CLI: `{cli}`."),
            Some(_) => {}
        }
        out.push(line);
    }
    out.join("\n")
}

/// The jobs section only.
fn jobs_md(m: &Manifest) -> String {
    let mut out = vec![
        "## Scheduled jobs".to_string(),
        "A product in autonomous mode (`/mode autonomous`) runs these on its own when its queue is empty. Days between runs are for Pro / Max 5x / Max 20x. To run one now as a normal task: `/job <job> [product]`, or `jazari build job <job> [product]`.".into(),
    ];
    for j in &m.jobs {
        out.push(format!("- `{}`: {}. Role `{}`. Every {}/{}/{} days.", j.key, j.title, j.role, j.days_pro, j.days_max5, j.days_max20));
    }
    out.join("\n")
}

/// The whole manifest as Markdown.
pub fn render() -> String {
    let m = data();
    let mut roles = vec!["## Roles".to_string(), "A task names one role: `key`: title (model tier, rubric area).".into()];
    roles.extend(m.roles.iter().map(|r| format!("- `{}`: {} ({}, {})", r.key, r.title, r.tier, r.area)));
    let mut files = vec!["## Files in each product's repo".to_string()];
    files.extend(m.team_files.iter().map(|f| format!("- `{}`: {}", f.path, f.what)));
    format!("{INTRO}\n\n{}\n\n{}\n\n{}\n\n{}\n", commands_md(&m), jobs_md(&m), roles.join("\n"), files.join("\n"))
}

/// The commands and the jobs only, for a prompt where every token counts.
pub fn render_short() -> String {
    let m = data();
    format!("{}\n\n{}\n", commands_md(&m), jobs_md(&m))
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Format {
    Markdown,
    Json,
}

#[derive(clap::Args)]
pub struct ManifestArgs {
    #[arg(long, value_enum, default_value = "markdown")]
    format: Format,
}

/// `jazari manifest`.
pub fn run(args: ManifestArgs) -> anyhow::Result<()> {
    match args.format {
        Format::Markdown => print!("{}", render()),
        Format::Json => println!("{}", serde_json::to_string_pretty(&data())?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size that the Markdown manifest must stay under, so it fits in a model prompt.
    const MAX_BYTES: usize = 9 * 1024;

    #[test]
    fn the_manifest_names_every_command_role_job_and_team_file_and_stays_small() {
        let text = render();
        for s in SPECS {
            assert!(text.contains(&format!("`/{}", s.name)), "/{} is missing", s.name);
        }
        for p in personas::all() {
            assert!(text.contains(&format!("`{}`: {}", p.key, p.title)), "{} is missing", p.key);
        }
        for j in &cadence::JOBS {
            assert!(text.contains(&format!("`{}`: {}", j.key, j.title)), "{} is missing", j.key);
        }
        for (path, _) in TEAM_FILES {
            assert!(text.contains(path), "{path} is missing");
        }
        assert!(text.contains("`/job [job] [product]`") && text.contains("jazari build job"));
        assert!(text.len() < MAX_BYTES, "the manifest is {} bytes", text.len());
        let short = render_short();
        assert!(short.contains("`red-team`: Red-team the app") && short.len() < text.len() / 2 + 1024, "{} bytes", short.len());
        let json: serde_json::Value = serde_json::to_value(data()).unwrap();
        assert_eq!(json["jobs"].as_array().unwrap().len(), cadence::JOBS.len());
        assert_eq!(json["commands"].as_array().unwrap().len(), SPECS.len());
    }

    #[test]
    fn every_cli_form_is_a_real_build_command() {
        use clap::Subcommand;
        for s in SPECS {
            let Some(cli) = cli(s.name) else { continue };
            let sub = cli.split_whitespace().nth(2).unwrap();
            assert!(super::super::JazariCmd::has_subcommand(sub), "`{cli}` is not a command");
        }
    }

    #[test]
    fn every_team_path_that_jazari_names_is_in_the_list() {
        let mut texts: Vec<&str> = vec![personas::ROSTER, super::super::INTAKE];
        texts.extend(cadence::JOBS.iter().map(|j| j.brief));
        for text in texts {
            for (at, _) in text.match_indices("team/").filter(|(at, _)| !text[..*at].ends_with(|c: char| c.is_ascii_alphanumeric())) {
                let path: String = text[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || "/._-".contains(*c)).collect();
                let path = path.trim_end_matches('.');
                assert!(TEAM_FILES.iter().any(|(p, _)| path.starts_with(p.trim_end_matches('/'))), "{path} is not in TEAM_FILES");
            }
        }
    }
}
