//! Makes a session load a launch skill at the step that needs it.
//!
//! A skill's `SKILL.md` can list the moments before which it must be loaded:
//!
//! ```yaml
//! metadata:
//!   jazari-load-before: "reply, commit, pr, markdown"
//! ```
//!
//! The guard hook calls [`check`] for each event. It first finds the moment of the event (a commit,
//! a PR, a Markdown edit, a long final reply, or the first prompt). Only then does it read the skills
//! that the session was started with and scan the transcript for the skills that are loaded. If a
//! skill for that moment is not loaded, the step is refused (or the turn end is blocked one time),
//! and the reason tells Claude to load the skill first.
//!
//! The check never blocks on unknown data. If the launch set or the transcript can't be read, the
//! hook does nothing. The launch set and the scan position are kept per session in
//! `<data dir>/claude/skill-check/`, so most hook calls neither walk processes nor read the whole
//! transcript again.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// A step before which a skill must be loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// The final reply of a turn is long prose.
    Reply,
    /// A Bash call runs `git commit` with a message.
    Commit,
    /// A Bash call writes a PR or issue text with `gh`.
    Pr,
    /// Write, Edit or MultiEdit of a `.md` or `.mdx` file.
    Markdown,
    /// The session's first prompt.
    Start,
}

impl Moment {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().trim_matches(['"', '\'']) {
            "reply" => Moment::Reply,
            "commit" => Moment::Commit,
            "pr" => Moment::Pr,
            "markdown" => Moment::Markdown,
            "start" => Moment::Start,
            _ => return None,
        })
    }

    /// The step in words, for the launch file.
    pub fn label(self) -> &'static str {
        match self {
            Moment::Reply => "a long final reply",
            Moment::Commit => "git commit",
            Moment::Pr => "a PR or issue text",
            Moment::Markdown => "a .md file",
            Moment::Start => "the first prompt",
        }
    }
}

/// The frontmatter field that lists the moments.
const FIELD: &str = "jazari-load-before";

/// The moments a `SKILL.md` lists in `metadata: jazari-load-before`, in their order. The value can
/// be a flow list (`[reply, commit]`), a block list (`- reply` lines), or a string with commas.
/// Unknown names are skipped. An empty list means that jazari checks nothing for this skill.
pub fn moments_of(skill_md: &str) -> Vec<Moment> {
    let Some(block) = crate::skills::frontmatter(skill_md) else { return Vec::new() };
    let lines: Vec<&str> = block.lines().collect();
    let mut names: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(value) = line.trim_start().strip_prefix(FIELD).and_then(|rest| rest.trim_start().strip_prefix(':')) else { continue };
        let value = value.trim();
        if value.is_empty() {
            // A block list in the lines that follow, indented deeper than the field.
            let indent = line.len() - line.trim_start().len();
            for next in &lines[i + 1..] {
                let item = next.trim_start();
                if next.len() - item.len() < indent || !item.starts_with('-') {
                    break;
                }
                names.push(item[1..].to_string());
            }
        } else {
            let value = value.trim_matches(['"', '\'']);
            let value = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(value);
            names.extend(value.split(',').map(String::from));
        }
        break;
    }
    let mut out = Vec::new();
    for m in names.iter().filter_map(|n| Moment::parse(n)) {
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

// ---------- the moment of one hook call ----------

/// The moment of a tool call, or None when the call is no such step.
pub fn tool_moment(tool: &str, input: &Value) -> Option<Moment> {
    match tool {
        "Write" | "Edit" | "MultiEdit" => {
            let path = input["file_path"].as_str()?.to_lowercase();
            (path.ends_with(".md") || path.ends_with(".mdx")).then_some(Moment::Markdown)
        }
        "Bash" => command_moment(input["command"].as_str()?),
        _ => None,
    }
}

/// The moment of a shell command line. Only the commands that the shell runs count: a command that
/// is only in quotes or in a here-document is text. A line that can't be read with certainty is
/// no moment.
pub fn command_moment(cmd: &str) -> Option<Moment> {
    let commands = crate::act::simple_commands(cmd, 0)?;
    for words in &commands {
        let Some((program, args)) = program_of(words) else { continue };
        if program == "git" && commits_with_message(args) {
            return Some(Moment::Commit);
        }
        if program == "gh" && writes_pr_text(args) {
            return Some(Moment::Pr);
        }
    }
    None
}

/// The program of a simple command (`git` or `gh`) and the words after it. Shell keywords and
/// `VAR=value` come before the program. After a wrapper such as `sudo` or `env`, the first `git`
/// or `gh` word is the program.
fn program_of(words: &[String]) -> Option<(&'static str, &[String])> {
    let name = |w: &str| Path::new(w).file_name().map(|n| n.to_string_lossy().trim_end_matches(".exe").to_string()).unwrap_or_default();
    let known = |w: &str| match name(w).as_str() {
        "git" => Some("git"),
        "gh" => Some("gh"),
        _ => None,
    };
    let assignment = |w: &str| w.contains('=') && !w.starts_with('=') && !w.starts_with('-');
    let first = words.iter().position(|w| !crate::act::KEYWORDS.contains(&w.as_str()) && !assignment(w))?;
    if crate::act::WRAPPERS.contains(&name(&words[first]).as_str()) {
        let at = words[first + 1..].iter().position(|w| known(w).is_some())? + first + 1;
        return Some((known(&words[at])?, &words[at + 1..]));
    }
    Some((known(&words[first])?, &words[first + 1..]))
}

/// Whether `git <args>` is `git commit` with a message: `-m`, `-F`, `--message` or `--file`, also
/// inside a group of short flags such as `-am`.
fn commits_with_message(args: &[String]) -> bool {
    let mut i = 0;
    // Git's own options before the subcommand; some of them take a value.
    while let Some(a) = args.get(i) {
        if !a.starts_with('-') {
            break;
        }
        i += if matches!(a.as_str(), "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path") { 2 } else { 1 };
    }
    if args.get(i).map(String::as_str) != Some("commit") {
        return false;
    }
    for a in &args[i + 1..] {
        if a == "--" {
            break;
        }
        if matches!(a.as_str(), "--message" | "--file") || a.starts_with("--message=") || a.starts_with("--file=") {
            return true;
        }
        if let Some(group) = a.strip_prefix('-').filter(|g| !g.starts_with('-')) {
            for c in group.chars() {
                match c {
                    'm' | 'F' => return true,
                    // These flags take a value, so the rest of the group is that value.
                    'c' | 'C' | 't' | 'u' | 'S' => break,
                    _ => {}
                }
            }
        }
    }
    false
}

/// Whether `gh <args>` writes a PR or issue text: `gh pr create|edit|comment|review` or
/// `gh issue create|comment`.
fn writes_pr_text(args: &[String]) -> bool {
    let mut words = args.iter().filter(|a| !a.starts_with('-'));
    match (words.next().map(String::as_str), words.next().map(String::as_str)) {
        (Some("pr"), Some(sub)) => matches!(sub, "create" | "edit" | "comment" | "review"),
        (Some("issue"), Some(sub)) => matches!(sub, "create" | "comment"),
        _ => false,
    }
}

/// Whether a reply is long prose: more than 3 sentences, or more than 400 characters, outside
/// code blocks.
pub fn long_prose(text: &str) -> bool {
    let mut prose = String::new();
    let mut in_code = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if !in_code {
            prose.push_str(line);
            prose.push('\n');
        }
    }
    let words: Vec<&str> = prose.split_whitespace().collect();
    let chars: usize = words.iter().map(|w| w.chars().count() + 1).sum::<usize>().saturating_sub(1);
    // A word that ends a sentence; a list number such as `1.` does not.
    let sentences = words
        .iter()
        .filter(|w| w.trim_end_matches(['"', '\'', ')', '*', '_', '`']).ends_with(['.', '!', '?']))
        .filter(|w| !w.trim_end_matches('.').chars().all(|c| c.is_ascii_digit()))
        .count();
    chars > 400 || sentences > 3
}

/// The text of the last assistant reply in a transcript: the text blocks after the last user entry
/// and the last tool call. Only the end of the file is read.
pub fn final_reply(transcript: &Path) -> Option<String> {
    const TAIL: u64 = 512 * 1024;
    let mut f = std::fs::File::open(transcript).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    // The first line can be cut in half, so it is skipped.
    let lines = text.lines().skip(usize::from(from > 0));
    let mut reply = String::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("user") => reply.clear(),
            Some("assistant") => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => {
                            if !reply.is_empty() {
                                reply.push('\n');
                            }
                            reply.push_str(block["text"].as_str().unwrap_or(""));
                        }
                        Some("tool_use") => reply.clear(),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Some(reply)
}

/// The moment of one hook call, or None. The final reply is read only at a turn end of the main
/// agent that is not already continued by a stop hook.
pub fn moment_of(raw: &Value) -> Option<Moment> {
    let agent = raw.get("agent_id").is_some_and(|a| !a.is_null());
    match raw["hook_event_name"].as_str()? {
        "PreToolUse" => tool_moment(raw["tool_name"].as_str()?, &raw["tool_input"]),
        "UserPromptSubmit" if !agent => Some(Moment::Start),
        "Stop" if !agent && raw["stop_hook_active"] != Value::Bool(true) => {
            let text = match raw["last_assistant_message"].as_str() {
                Some(t) => t.to_string(),
                None => final_reply(Path::new(raw["transcript_path"].as_str()?))?,
            };
            long_prose(&text).then_some(Moment::Reply)
        }
        _ => None,
    }
}

// ---------- which skills a session has ----------

/// The skill keys in a launch file's `# Skills` section: its `- **key**:` lines.
pub fn skills_in_launch_text(text: &str) -> Vec<String> {
    let Some(at) = text.rfind("\n# Skills\n").map(|i| i + 1).or_else(|| text.starts_with("# Skills\n").then_some(0)) else { return Vec::new() };
    let mut out = Vec::new();
    for line in text[at..].lines().skip(1) {
        if line.starts_with("# ") {
            break;
        }
        let Some(rest) = line.strip_prefix("- **") else { continue };
        if let Some((key, _)) = rest.split_once("**") {
            out.push(key.to_string());
        }
    }
    out
}

/// The skills of the main agent: the launch file of its Claude Code process. None when the process
/// or its command line can't be found; an empty list when it started without a launch file.
fn main_skills() -> Option<Vec<String>> {
    let args = crate::handoff_pick::command_line(claude_pid()?)?;
    match crate::handoff_pick::launch_file_in(&args) {
        Some(file) => Some(skills_in_launch_text(&std::fs::read_to_string(file).ok()?)),
        None => Some(Vec::new()),
    }
}

/// The Claude Code process that runs this hook: `CLAUDE_PID`, which Claude Code sets for hooks,
/// else the nearest ancestor that is Claude Code.
fn claude_pid() -> Option<u32> {
    if let Some(pid) = std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()) {
        return Some(pid);
    }
    let mut sys = sysinfo::System::new();
    let mut pid = std::process::id();
    for _ in 0..8 {
        pid = crate::context::parent_of(&mut sys, pid)?;
        if crate::watch::is_claude_process(pid) {
            return Some(pid);
        }
    }
    None
}

/// The skills of a teammate: the teammates' launch file that its first prompt names, in `launch`.
/// None when the transcript can't be read yet; an empty list when the prompt names no such file.
fn teammate_skills(transcript: &Path, launch: &Path) -> Option<Vec<String>> {
    let mut head = Vec::new();
    std::fs::File::open(transcript).ok()?.take(256 * 1024).read_to_end(&mut head).ok()?;
    let head = String::from_utf8_lossy(&head);
    let first = head.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["type"] == "user")?;
    let text = user_text(&first);
    let file = text.split(|c: char| c.is_whitespace() || "`'\"<>()".contains(c)).find(|word| {
        let path = Path::new(word);
        path.parent() == Some(launch)
            && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("teammate-") && n.to_string_lossy().ends_with(".md"))
    });
    match file {
        Some(file) => Some(skills_in_launch_text(&std::fs::read_to_string(file).ok()?)),
        None => Some(Vec::new()),
    }
}

/// The text of a user entry: a plain string, or its text blocks.
fn user_text(v: &Value) -> String {
    match &v["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

// ---------- which skills are loaded ----------

/// Reads the transcript from byte `from` to its last full line, and updates `loaded`: a `Skill`
/// tool call, a typed `/<skill>`, or the skills that Claude Code attaches again after a compaction
/// add a name. A compaction boundary clears the list, because a compaction drops the skill text.
/// Returns the new position, or None when the file can't be read.
pub fn scan(path: &Path, from: u64, loaded: &mut Vec<String>) -> Option<u64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = if from > len {
        // A shorter file is a new file: start again.
        loaded.clear();
        0
    } else {
        from
    };
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.take(len - from).read_to_end(&mut buf).ok()?;
    let end = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    for line in buf[..end].split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else { continue };
        if !["compact_boundary", "\"Skill\"", "<command-name>/", "invoked_skills"].iter().any(|k| line.contains(k)) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let mut add = |name: &str| {
            let name = name.trim().trim_start_matches('/');
            if !name.is_empty() && !loaded.iter().any(|n| n == name) {
                loaded.push(name.to_string());
            }
        };
        match v["type"].as_str() {
            Some("system") if v["subtype"] == "compact_boundary" => loaded.clear(),
            Some("assistant") => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] == "tool_use" && block["name"] == "Skill" {
                        add(block["input"]["skill"].as_str().unwrap_or(""));
                    }
                }
            }
            Some("user") => {
                let text = user_text(&v);
                if let Some(start) = text.find("<command-name>/").map(|i| i + "<command-name>/".len())
                    && let Some(end) = text[start..].find("</command-name>")
                {
                    add(&text[start..start + end]);
                }
            }
            Some("attachment") if v["attachment"]["type"] == "invoked_skills" => {
                for s in v["attachment"]["skills"].as_array().into_iter().flatten() {
                    add(s["name"].as_str().unwrap_or(""));
                }
            }
            _ => {}
        }
    }
    Some(from + end as u64)
}

/// Whether `key` is among the loaded names. A plugin's skill is named `<plugin>:<key>`.
fn is_loaded(loaded: &[String], key: &str) -> bool {
    loaded.iter().any(|n| n == key || n.rsplit_once(':').is_some_and(|(_, k)| k == key))
}

// ---------- the check ----------

/// What the hook does about a missing skill.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Refuse the tool call with this reason.
    Deny(String),
    /// Add this note to the prompt's context.
    Note(String),
    /// Block the turn end with this reason.
    Block(String),
}

/// What one session (or one subagent) keeps between hook calls.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Cache {
    /// The skills that the session was started with; None until they are found.
    #[serde(default)]
    skills: Option<Vec<String>>,
    /// The transcript that was scanned, how far, and the skills loaded up to there.
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    loaded: Vec<String>,
}

/// What the check reads, replaced in tests.
pub struct Env<'a> {
    /// Whether the check is on.
    pub on: &'a dyn Fn() -> bool,
    /// Where the per-session files are kept.
    pub dir: PathBuf,
    /// Where jazari writes launch files; a teammate's file must be in it.
    pub launch: PathBuf,
    /// The main agent's skills; None when they can't be read.
    pub main_skills: &'a dyn Fn() -> Option<Vec<String>>,
    /// The `SKILL.md` of a skill in the library.
    pub skill_md: &'a dyn Fn(&str) -> Option<String>,
}

/// Files older than this belong to sessions that ended long ago.
const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The check for one hook call, with the real settings, processes and files.
pub fn check(raw: &Value) -> Option<Outcome> {
    // The moment comes first: it costs nothing for most tool calls, which are no moment.
    let moment = moment_of(raw)?;
    let on = crate::settings::skill_check;
    let skill_md = |key: &str| crate::skills::skill_md_of(key);
    let data = crate::data_dir();
    let launch = data.join("launch");
    let env = Env {
        on: &on,
        dir: crate::claude_data_dir().join("skill-check"),
        launch: std::path::absolute(&launch).unwrap_or(launch),
        main_skills: &main_skills,
        skill_md: &skill_md,
    };
    decide(&env, raw, moment)
}

/// The check for one hook call whose moment is known.
pub fn decide(env: &Env, raw: &Value, moment: Moment) -> Option<Outcome> {
    if !(env.on)() {
        return None;
    }
    let session = raw["session_id"].as_str().filter(|s| valid_id(s))?;
    let main = raw["transcript_path"].as_str().map(PathBuf::from)?;
    let agent = match raw.get("agent_id") {
        None | Some(Value::Null) => None,
        Some(a) => Some(a.as_str().filter(|a| valid_id(a))?),
    };
    let transcript = match agent {
        Some(id) => raw["agent_transcript_path"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::transcript::subagent_dir(&main).join(format!("agent-{id}.jsonl"))),
        None => main,
    };
    let file = env.dir.join(match agent {
        Some(a) => format!("{session}.{a}.json"),
        None => format!("{session}.json"),
    });
    let before: Cache = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut cache = before.clone();
    let skills = match cache.skills.clone() {
        Some(s) => s,
        None => {
            let found = match agent {
                Some(_) => teammate_skills(&transcript, &env.launch),
                None => (env.main_skills)(),
            }?;
            cache.skills = Some(found.clone());
            found
        }
    };
    let need: Vec<&String> = skills.iter().filter(|k| (env.skill_md)(k).is_some_and(|md| moments_of(&md).contains(&moment))).collect();
    let missing = if need.is_empty() {
        Vec::new()
    } else {
        let path = transcript.to_string_lossy().into_owned();
        if cache.transcript != path {
            cache = Cache { skills: cache.skills, transcript: path, ..Cache::default() };
        }
        cache.offset = scan(&transcript, cache.offset, &mut cache.loaded)?;
        need.into_iter().filter(|k| !is_loaded(&cache.loaded, k)).cloned().collect()
    };
    if cache != before {
        save(&env.dir, &file, &cache);
    }
    if missing.is_empty() {
        return None;
    }
    Some(outcome(moment, &missing))
}

fn save(dir: &Path, file: &Path, cache: &Cache) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let new = !file.exists();
    let tmp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    if let Ok(text) = serde_json::to_vec(cache)
        && std::fs::write(&tmp, text).is_ok()
        && std::fs::rename(&tmp, file).is_err()
    {
        let _ = std::fs::remove_file(&tmp);
    }
    // Old files are removed when a session writes its first one, which is rare enough.
    if new && let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > MAX_AGE) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// "the easy-english skill", or "the a and b skills".
fn names(keys: &[String]) -> String {
    match keys {
        [one] => format!("the {one} skill"),
        [rest @ .., last] => format!("the {} and {last} skills", rest.join(", ")),
        [] => String::new(),
    }
}

fn outcome(moment: Moment, missing: &[String]) -> Outcome {
    let skills = names(missing);
    let it = if missing.len() == 1 { "it" } else { "them" };
    let write = match moment {
        Moment::Commit => "write the commit message",
        Moment::Pr => "write the PR or issue text",
        Moment::Markdown => "write this file",
        Moment::Reply => "write the reply again",
        Moment::Start => "",
    };
    match moment {
        Moment::Start => Outcome::Note(format!(
            "[jazari] This session must use {skills} from its first step. Load {it} with the Skill tool now, before you start the task."
        )),
        Moment::Reply => Outcome::Block(format!(
            "[jazari] This reply is long prose, and this session must write such text with {skills}. Load {it} with the Skill tool \
             now, then {write} by {it}."
        )),
        _ => Outcome::Deny(format!(
            "[jazari] This step needs {skills}, which this session has not loaded. Load {it} with the Skill tool first, {write} by {it}, \
             then run this step again."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EE: &str = "---\nname: easy-english\ndescription: \"d\"\nmetadata:\n  jazari-load-before: [reply, commit, pr, markdown]\n---\n\nbody\n";

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-skill-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn moments_are_read_from_the_frontmatter() {
        use Moment::*;
        assert_eq!(moments_of(EE), [Reply, Commit, Pr, Markdown]);
        assert_eq!(moments_of("---\nname: a\nmetadata:\n  jazari-load-before:\n    - start\n    - commit\n  other: x\n---\n"), [Start, Commit]);
        assert_eq!(moments_of("---\nname: a\nmetadata:\n  jazari-load-before: \"reply, nonsense, pr\"\n---\n"), [Reply, Pr]);
        assert_eq!(moments_of(include_str!("../assets/skills/easy-english/SKILL.md")), [Reply, Commit, Pr, Markdown], "the shipped Easy English skill");
        assert_eq!(moments_of("---\nname: a\ndescription: d\n---\njazari-load-before: [reply]\n"), [], "only the frontmatter counts");
        assert_eq!(moments_of("no frontmatter"), []);
        let builtin = crate::skills::library_in(Path::new("/nonexistent"));
        assert_eq!(moments_of(builtin[0].skill_md()), [Reply, Commit, Pr, Markdown], "easy-english declares its moments");
    }

    #[test]
    fn commits_with_a_message_are_a_moment() {
        for cmd in [
            "git commit -m 'fix: x'",
            "git add a && git commit -am \"wip\"",
            "git -C repo commit --message=x",
            "git commit -F msg.txt -- a.rs",
            "cd x; sudo git commit --file msg",
            "GIT_EDITOR=true git commit -m x",
            "git commit -m \"$(cat <<'EOF'\nfix: x\nEOF\n)\"",
        ] {
            assert_eq!(command_moment(cmd), Some(Moment::Commit), "{cmd}");
        }
        for cmd in [
            "git commit --amend --no-edit",
            "git commit -C HEAD",
            "git commit -unormal",
            "echo 'git commit -m x'",
            "grep -n \"git commit -m\" README.md",
            "cat <<EOF > notes.txt\ngit commit -m x\nEOF",
            "git log -m",
            "git commit -m 'unclosed",
        ] {
            assert_eq!(command_moment(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn pr_and_issue_texts_are_a_moment() {
        for cmd in ["gh pr create --title t --body b", "gh pr comment 3 -b x", "gh pr review --approve", "gh pr edit 1", "gh issue create -t x", "gh issue comment 2 -b y"] {
            assert_eq!(command_moment(cmd), Some(Moment::Pr), "{cmd}");
        }
        for cmd in ["gh pr view 3", "gh pr list", "gh issue list", "echo gh pr create", "cat <<EOF\ngh pr create\nEOF"] {
            assert_eq!(command_moment(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn markdown_edits_are_a_moment() {
        for tool in ["Write", "Edit", "MultiEdit"] {
            assert_eq!(tool_moment(tool, &json!({"file_path": "/x/README.md"})), Some(Moment::Markdown));
            assert_eq!(tool_moment(tool, &json!({"file_path": "/x/page.MDX"})), Some(Moment::Markdown));
            assert_eq!(tool_moment(tool, &json!({"file_path": "/x/main.rs"})), None);
        }
        assert_eq!(tool_moment("Read", &json!({"file_path": "/x/README.md"})), None);
    }

    #[test]
    fn long_prose_counts_sentences_and_characters_outside_code() {
        assert!(!long_prose("Done. Tests pass."));
        assert!(long_prose("One. Two. Three. Four."));
        assert!(!long_prose("Steps:\n1. a\n2. b\n3. c\n4. d"), "list numbers are no sentences");
        assert!(!long_prose(&format!("Here:\n```\n{}\n```\nDone.", "x. ".repeat(300))), "code blocks don't count");
        assert!(long_prose(&"word ".repeat(100)));
    }

    #[test]
    fn launch_files_name_their_skills() {
        let text = "# Working\n\n- **not a skill**: x\n\n# Skills\n\nThis session must use these skills.\n\n- **easy-english**: Write.\n- **mine**: Mine.\n\nIf one is missing, run it.\n\n# Agent team\n\n- **lead**: x\n";
        assert_eq!(skills_in_launch_text(text), ["easy-english", "mine"]);
        assert!(skills_in_launch_text("# Working\n\n- **a**: b\n").is_empty());
    }

    fn line(v: Value) -> String {
        v.to_string() + "\n"
    }

    fn skill_call(name: &str) -> String {
        line(json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Skill", "input": {"skill": name}}]}}))
    }

    #[test]
    fn the_scan_finds_loaded_skills_after_the_last_compaction() {
        let dir = temp("scan");
        let path = dir.join("t.jsonl");
        let boundary = line(json!({"type": "system", "subtype": "compact_boundary"}));
        let typed = line(json!({"type": "user", "message": {"content": "<command-message>x</command-message><command-name>/typed</command-name>"}}));
        let quoted = line(json!({"type": "user", "message": {"content": "please run the Skill \"x\" later"}}));
        std::fs::write(&path, format!("{}{typed}{quoted}", skill_call("easy-english"))).unwrap();
        let mut loaded = Vec::new();
        let at = scan(&path, 0, &mut loaded).unwrap();
        assert_eq!(loaded, ["easy-english", "typed"]);
        // A compaction drops them; Claude Code's own re-attachment brings one back.
        let attached = line(json!({"type": "attachment", "attachment": {"type": "invoked_skills", "skills": [{"name": "plugin:other"}]}}));
        std::fs::write(&path, format!("{}{typed}{quoted}{boundary}{attached}", skill_call("easy-english"))).unwrap();
        let at2 = scan(&path, at, &mut loaded).unwrap();
        assert_eq!(loaded, ["plugin:other"]);
        assert!(is_loaded(&loaded, "other") && !is_loaded(&loaded, "easy-english"));
        // A half-written last line waits for the next scan.
        let full = format!("{}{typed}{quoted}{boundary}{attached}{}", skill_call("easy-english"), skill_call("easy-english"));
        std::fs::write(&path, &full[..full.len() - 5]).unwrap();
        assert_eq!(scan(&path, at2, &mut loaded).unwrap(), at2);
        std::fs::write(&path, &full).unwrap();
        scan(&path, at2, &mut loaded).unwrap();
        assert!(is_loaded(&loaded, "easy-english"));
        assert!(scan(&dir.join("missing.jsonl"), 0, &mut loaded).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_final_reply_is_the_text_after_the_last_tool_call() {
        let dir = temp("reply");
        let path = dir.join("t.jsonl");
        let text = |t: &str| line(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": t}]}}));
        let tool = line(json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash", "input": {}}]}}));
        let result = line(json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}}));
        std::fs::write(&path, format!("{}{tool}{result}{}{}", text("before"), text("final"), text("part two"))).unwrap();
        assert_eq!(final_reply(&path).unwrap(), "final\npart two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Fixture {
        dir: PathBuf,
        transcript: PathBuf,
    }

    impl Fixture {
        fn new(name: &str, lines: &str) -> Self {
            let dir = temp(name);
            let transcript = dir.join("s1.jsonl");
            std::fs::write(&transcript, lines).unwrap();
            Fixture { dir, transcript }
        }

        fn raw(&self, event: &str) -> Value {
            json!({"session_id": "s1", "hook_event_name": event, "transcript_path": self.transcript})
        }

        fn run(&self, raw: &Value, on: bool, skills: Option<Vec<String>>) -> Option<Outcome> {
            let on = move || on;
            let main = move || skills.clone();
            let md = |key: &str| match key {
                "easy-english" => Some(EE.to_string()),
                "starter" => Some("---\nname: starter\nmetadata:\n  jazari-load-before: [start]\n---\n".to_string()),
                "plain" => Some("---\nname: plain\ndescription: d\n---\n".to_string()),
                _ => None,
            };
            let env = Env { on: &on, dir: self.dir.join("cache"), launch: self.dir.join("launch"), main_skills: &main, skill_md: &md };
            decide(&env, raw, moment_of(raw)?)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn commit(f: &Fixture) -> Value {
        let mut raw = f.raw("PreToolUse");
        raw["tool_name"] = json!("Bash");
        raw["tool_input"] = json!({"command": "git commit -m 'fix: x'"});
        raw
    }

    fn ee() -> Option<Vec<String>> {
        Some(vec!["easy-english".into(), "plain".into()])
    }

    #[test]
    fn a_step_is_refused_until_its_skill_is_loaded() {
        let f = Fixture::new("deny", &line(json!({"type": "user", "message": {"content": "do it"}})));
        let Some(Outcome::Deny(reason)) = f.run(&commit(&f), true, ee()) else { panic!("not refused") };
        assert!(reason.starts_with("[jazari]") && reason.contains("the easy-english skill") && reason.contains("commit message"), "{reason}");
        // After the skill is loaded, the same step goes through.
        std::fs::write(&f.transcript, format!("{}{}", std::fs::read_to_string(&f.transcript).unwrap(), skill_call("easy-english"))).unwrap();
        assert_eq!(f.run(&commit(&f), true, ee()), None);
        // A compaction drops the skill again.
        let boundary = line(json!({"type": "system", "subtype": "compact_boundary"}));
        std::fs::write(&f.transcript, format!("{}{boundary}", std::fs::read_to_string(&f.transcript).unwrap())).unwrap();
        assert!(matches!(f.run(&commit(&f), true, ee()), Some(Outcome::Deny(_))));
    }

    #[test]
    fn nothing_is_checked_on_unknown_data_or_when_off() {
        let f = Fixture::new("unknown", "");
        assert_eq!(f.run(&commit(&f), false, ee()), None, "the setting is off");
        assert_eq!(f.run(&commit(&f), true, None), None, "the launch set can't be read");
        assert!(!f.dir.join("cache/s1.json").exists(), "an unknown launch set is not kept");
        assert_eq!(f.run(&commit(&f), true, Some(vec!["plain".into()])), None, "a skill without moments is never checked");
        let mut raw = commit(&f);
        raw["transcript_path"] = json!(f.dir.join("missing.jsonl"));
        let other = Fixture::new("unknown2", "");
        assert_eq!(other.run(&raw, true, ee()), None, "the transcript can't be read");
        let mut raw = commit(&f);
        raw["tool_input"]["command"] = json!("git status");
        assert_eq!(f.run(&raw, true, ee()), None, "no moment");
    }

    #[test]
    fn the_launch_set_is_kept_per_session() {
        let f = Fixture::new("cache", "");
        assert!(f.run(&commit(&f), true, Some(vec![])).is_none());
        // The next call does not look again: the kept empty set means no skills.
        assert!(f.run(&commit(&f), true, ee()).is_none());
    }

    #[test]
    fn a_long_final_reply_blocks_the_turn_end_once() {
        let f = Fixture::new("stop", "");
        let mut raw = f.raw("Stop");
        raw["last_assistant_message"] = json!("One. Two. Three. Four. Five.");
        let Some(Outcome::Block(reason)) = f.run(&raw, true, ee()) else { panic!("not blocked") };
        assert!(reason.contains("write the reply again"), "{reason}");
        raw["stop_hook_active"] = json!(true);
        assert_eq!(f.run(&raw, true, ee()), None, "never twice in a row");
        let mut short = f.raw("Stop");
        short["last_assistant_message"] = json!("Done.");
        assert_eq!(f.run(&short, true, ee()), None);
    }

    #[test]
    fn start_skills_are_named_at_a_prompt() {
        let f = Fixture::new("start", "");
        let set = Some(vec!["starter".into(), "easy-english".into()]);
        let Some(Outcome::Note(note)) = f.run(&f.raw("UserPromptSubmit"), true, set.clone()) else { panic!("no note") };
        assert!(note.contains("the starter skill") && !note.contains("easy-english"), "{note}");
        std::fs::write(&f.transcript, skill_call("starter")).unwrap();
        assert_eq!(f.run(&f.raw("UserPromptSubmit"), true, set), None);
    }

    #[test]
    fn a_teammate_uses_its_own_transcript_and_launch_file() {
        let f = Fixture::new("agent", "");
        let launch = f.dir.join("launch");
        std::fs::create_dir_all(&launch).unwrap();
        let file = launch.join("teammate-easy-english-0123abcd.md");
        std::fs::write(&file, "# Skills\n\n- **easy-english**: Write.\n").unwrap();
        let agents = crate::transcript::subagent_dir(&f.transcript);
        std::fs::create_dir_all(&agents).unwrap();
        let first = line(json!({"type": "user", "message": {"content": format!("Before any other work, read `{}` and follow it.", file.display())}}));
        std::fs::write(agents.join("agent-a1.jsonl"), &first).unwrap();
        let mut raw = commit(&f);
        raw["agent_id"] = json!("a1");
        // The main agent has no skills; the teammate has its file's.
        assert!(matches!(f.run(&raw, true, Some(vec![])), Some(Outcome::Deny(_))));
        // The main agent's loaded skills don't count for the teammate.
        std::fs::write(&f.transcript, skill_call("easy-english")).unwrap();
        assert!(matches!(f.run(&raw, true, Some(vec![])), Some(Outcome::Deny(_))));
        std::fs::write(agents.join("agent-a1.jsonl"), format!("{first}{}", skill_call("easy-english"))).unwrap();
        assert_eq!(f.run(&raw, true, Some(vec![])), None);
        // A subagent whose prompt names no teammates' file is not checked.
        std::fs::write(agents.join("agent-b2.jsonl"), line(json!({"type": "user", "message": {"content": "map the code"}}))).unwrap();
        raw["agent_id"] = json!("b2");
        assert_eq!(f.run(&raw, true, ee()), None);
        // Nor is a subagent's turn end or prompt.
        let mut stop = f.raw("Stop");
        stop["agent_id"] = json!("a1");
        stop["last_assistant_message"] = json!("One. Two. Three. Four.");
        assert_eq!(f.run(&stop, true, ee()), None);
    }
}
