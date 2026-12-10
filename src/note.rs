//! `jazari note`: saved notes that a session or the user can find again days later. A note is one
//! Markdown file in `<data dir>/notes/`. Its name starts with the date and then words from the
//! title, such as `2026-12-10-pr-312-orders-migration-deploy-after-merge.md`. So `ls`, a search
//! and a `@path` mention in Claude Code all work on it. The file starts with a small header: the
//! title, the time, the folder, the git branch and the session that saved it.

use anyhow::{Context, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

/// `jazari note`: save the note on stdin (or `--file`), or work with the saved notes.
#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct NoteArgs {
    #[command(subcommand)]
    cmd: Option<NoteCmd>,
    /// A title that says what the note is about and what comes next, such as "PR #312 orders
    /// migration: after the merge, deploy to staging". The file name is made from it. Without a
    /// title, the note's first heading or first line is the title.
    #[arg(long, short)]
    title: Option<String>,
    /// Read the note from this file instead of stdin.
    #[arg(long)]
    file: Option<PathBuf>,
}

#[derive(Subcommand)]
enum NoteCmd {
    /// List the saved notes, newest first. Words keep only the notes that contain all of them.
    #[command(visible_alias = "find")]
    List {
        /// Words to look for in the title, the folder, the branch and the text.
        words: Vec<String>,
        /// Only the notes that were saved in this folder.
        #[arg(long)]
        here: bool,
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// Print a note: its name, or words from its title (default: the newest note of this folder).
    Show { name: Vec<String> },
    /// Print the full path of a note, to mention it in Claude Code as @<path>.
    Path { name: Vec<String> },
    /// Add text (stdin or --file) to the end of a note, under a heading with the time.
    Add {
        /// The note: its name, or words from its title (default: the newest note of this folder).
        name: Vec<String>,
        /// Read the text from this file instead of stdin.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Delete a note. It needs the note's exact name, as `jazari note list` shows it. The file
    /// moves to the `deleted` folder next to the notes.
    Rm { name: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Table,
    Json,
}

/// One saved note, read back from its file.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub(crate) struct Note {
    /// The file name without `.md`. Commands accept it to name the note.
    pub name: String,
    pub title: String,
    /// Local time, `YYYY-MM-DD HH:MM`, so that the text sorts by time.
    pub created: String,
    pub folder: String,
    pub branch: String,
    pub session: String,
    pub path: PathBuf,
    #[serde(skip)]
    pub body: String,
}

/// Where the notes are kept.
pub fn dir() -> PathBuf {
    crate::data_dir().join("notes")
}

/// The longest title that is kept. A longer title is cut.
const MAX_TITLE: usize = 120;
/// The longest part of a file name that comes from the title.
const MAX_SLUG: usize = 60;

pub fn run(a: NoteArgs) -> anyhow::Result<()> {
    let here = std::env::current_dir().unwrap_or_default();
    match a.cmd {
        None => save_run(a.title.as_deref(), a.file.as_deref(), &here),
        Some(NoteCmd::List { words, here: only_here, format }) => {
            let notes = matching(all(&dir()), &words, only_here.then_some(here.as_path()));
            match format {
                Format::Json => println!("{}", serde_json::to_string_pretty(&notes)?),
                Format::Table if notes.is_empty() => println!("{}", none_found(&words, only_here)),
                Format::Table => {
                    for n in &notes {
                        println!("{}", list_line(n));
                    }
                }
            }
            Ok(())
        }
        Some(NoteCmd::Show { name }) => {
            let n = resolve(&all(&dir()), &name.join(" "), &here)?;
            print!("{}", std::fs::read_to_string(&n.path).with_context(|| format!("couldn't read {}", n.path.display()))?);
            Ok(())
        }
        Some(NoteCmd::Path { name }) => {
            let n = resolve(&all(&dir()), &name.join(" "), &here)?;
            println!("{}", n.path.display());
            Ok(())
        }
        Some(NoteCmd::Add { name, file }) => {
            let n = resolve(&all(&dir()), &name.join(" "), &here)?;
            let text = read_body(file.as_deref())?;
            append(&n, &text, chrono::Local::now())?;
            println!("Added to the note \"{}\" ({}).", n.title, n.path.display());
            Ok(())
        }
        Some(NoteCmd::Rm { name }) => {
            let notes = all(&dir());
            let wanted = name.trim().trim_end_matches(".md");
            let Some(n) = notes.iter().find(|n| n.name == wanted) else {
                bail!("no note is named {wanted:?}. `jazari note list` shows the names, and rm needs the exact name");
            };
            let moved = remove(n)?;
            println!("Deleted the note \"{}\". The file is kept in {}.", n.title, moved.display());
            Ok(())
        }
    }
}

fn save_run(title: Option<&str>, file: Option<&Path>, here: &Path) -> anyhow::Result<()> {
    let body = read_body(file)?;
    let session = match crate::request::cli_from_here(false) {
        crate::request::From::Session(Some(id)) => id.chars().take(8).collect(),
        _ => String::new(),
    };
    let n = save(&dir(), title, &body, &Meta::now(here, session))?;
    println!("Saved the note \"{}\" to {}", n.title, n.path.display());
    println!("Find it later with `jazari note list`, read it with `jazari note show {}`,", n.name);
    println!("or mention it in Claude Code as @{}", n.path.display());
    Ok(())
}

/// What a note records about where it was written.
struct Meta {
    at: chrono::DateTime<chrono::Local>,
    folder: String,
    branch: String,
    session: String,
}

impl Meta {
    fn now(folder: &Path, session: String) -> Meta {
        Meta { at: chrono::Local::now(), folder: folder.to_string_lossy().into_owned(), branch: git_branch(folder), session }
    }
}

/// Saves a note that jazari's chat took: the text's first line is the title. `folder` is the
/// folder that the note is about, and `by` says who saved it, such as `jazari`.
pub(crate) fn save_text(dir: &Path, text: &str, folder: &Path, by: &str) -> anyhow::Result<Note> {
    let text = text.trim();
    anyhow::ensure!(!text.is_empty(), "the note is empty, so nothing was saved");
    save(dir, None, text, &Meta::now(folder, by.to_string()))
}

/// Adds `text` to the end of a note, under a heading with the time.
pub(crate) fn append(n: &Note, text: &str, at: chrono::DateTime<chrono::Local>) -> anyhow::Result<()> {
    let text = text.trim();
    anyhow::ensure!(!text.is_empty(), "there is no text to add");
    let old = std::fs::read_to_string(&n.path).with_context(|| format!("couldn't read {}", n.path.display()))?;
    let add = format!("{}\n## Added {}\n\n{text}\n", if old.ends_with('\n') { "" } else { "\n" }, at.format("%Y-%m-%d %H:%M"));
    let mut f = std::fs::OpenOptions::new().append(true).open(&n.path).with_context(|| format!("couldn't write {}", n.path.display()))?;
    std::io::Write::write_all(&mut f, add.as_bytes())?;
    Ok(())
}

/// Deletes a note from the list: its file moves to the `deleted` folder next to the notes, so a
/// mistake can be undone by hand. Returns the new path.
pub(crate) fn remove(n: &Note) -> anyhow::Result<PathBuf> {
    let parent = n.path.parent().context("the note has no folder")?;
    let bin = parent.join("deleted");
    std::fs::create_dir_all(&bin).with_context(|| format!("couldn't create {}", bin.display()))?;
    let to = (1..1000)
        .map(|i| bin.join(if i == 1 { format!("{}.md", n.name) } else { format!("{}-{i}.md", n.name) }))
        .find(|p| !p.exists())
        .context("too many deleted notes with the same name")?;
    std::fs::rename(&n.path, &to).with_context(|| format!("couldn't move {}", n.path.display()))?;
    Ok(to)
}

/// The saved notes that hold every word, for a terminal: two lines each, with the full path.
pub(crate) fn list_text(dir: &Path, words: &[String]) -> String {
    let notes = matching(all(dir), words, None);
    if notes.is_empty() {
        return none_found(words, false);
    }
    notes.iter().map(list_line).collect::<Vec<_>>().join("\n")
}

/// What one `/notes` command gives the dashboard: the reply for the conversation, and a text to
/// copy. The dashboard copies on its main thread, because a copy can write to the terminal.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    pub reply: String,
    pub copy: Option<String>,
}

/// How to use `/notes`, under each list.
const NOTES_HELP: &str = "/notes 2 shows note 2 · /notes copy 2 copies its @path · /notes add 2 <text> adds to it · /notes rm 2 deletes it · /notes <words> finds notes · /notes new <text> saves a note";

/// What a `/notes` request may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Everything: the user typed `/notes` in the dashboard, or said yes to a note action.
    All,
    /// Only list, find and show. jazari's chat reads notes this way with no yes, so its free text
    /// can never save, change, copy or delete a note.
    Read,
}

/// The words of `/notes` that change a note or copy one.
const WRITES: [&str; 7] = ["new", "save", "add", "rm", "delete", "copy", "ref"];

/// Runs `/notes <rest>` from the dashboard, or the same request from jazari's chat, on the notes in
/// `dir`. A number means a line of the list that was shown last (`listed`, which a list updates);
/// before any list, it means a line of the full list. `folder` is where a new note is about.
pub(crate) fn command(dir: &Path, rest: &str, listed: &mut Vec<PathBuf>, folder: &Path, mode: Mode) -> Outcome {
    let rest = rest.trim();
    let (verb, after) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(v, a)| (v, a.trim()));
    let text = |reply: String| Outcome { reply, copy: None };
    if mode == Mode::Read && WRITES.contains(&verb.to_lowercase().as_str()) {
        return text(format!("Reading notes here only lists, finds and shows them. To {verb} a note, type /notes {verb} … in the dashboard, or ask for it in your own words, and jazari asks you first."));
    }
    let notes = all(dir);
    // The note of the number `n` in the list shown last.
    let pick = |n: &str, listed: &mut Vec<PathBuf>| -> Result<Note, String> {
        let i = n.trim_start_matches('#').parse::<usize>().ok().filter(|i| *i > 0).ok_or_else(|| format!("{n:?} is not a note number. /notes lists the notes with their numbers."))?;
        if listed.is_empty() {
            *listed = notes.iter().map(|n| n.path.clone()).collect();
        }
        let path = listed.get(i - 1).ok_or_else(|| format!("There is no note {i} in the list. /notes lists the notes again."))?;
        notes.iter().find(|n| &n.path == path).cloned().ok_or_else(|| format!("Note {i} is no longer there. /notes lists the notes again."))
    };
    let result: Result<Outcome, String> = match verb {
        "new" | "save" if after.is_empty() => Err("Type the note after /notes new. Its first line is the title.".into()),
        "new" | "save" => save_text(dir, after, folder, "jazari")
            .map(|n| text(format!("Saved the note \"{}\" as {}.\n/notes lists your notes.", n.title, n.path.display())))
            .map_err(|e| format!("Couldn't save the note: {e:#}")),
        "copy" | "ref" => pick(after, listed).map(|n| Outcome { reply: format!("Mention it in a session as @{}", n.path.display()), copy: Some(format!("@{}", n.path.display())) }),
        "add" => {
            let (n, more) = after.split_once(char::is_whitespace).map_or((after, ""), |(n, t)| (n, t.trim()));
            if more.is_empty() {
                Err("Type the text after the number, as /notes add 2 the review asked for a smaller PR.".into())
            } else {
                pick(n, listed).and_then(|note| {
                    append(&note, more, chrono::Local::now()).map_err(|e| format!("Couldn't add to the note: {e:#}"))?;
                    Ok(text(format!("Added to the note \"{}\".", note.title)))
                })
            }
        }
        "rm" | "delete" => pick(after, listed).and_then(|note| {
            // The list keeps its numbers: the deleted note's line is now "no longer there".
            let moved = remove(&note).map_err(|e| format!("Couldn't delete the note: {e:#}"))?;
            Ok(text(format!("Deleted the note \"{}\". The file is kept in {}.", note.title, moved.display())))
        }),
        n if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && after.is_empty() => pick(n, listed).map(|note| text(format!("{}\n\n{}  ({})", note.body, note.path.display(), note.created))),
        _ => {
            let words: Vec<String> = if rest.is_empty() { Vec::new() } else { vec![rest.to_string()] };
            let found = matching(notes.clone(), &words, None);
            *listed = found.iter().map(|n| n.path.clone()).collect();
            Ok(text(if found.is_empty() {
                if words.is_empty() { "No notes yet. Ask a session to save a note to jazari, or type /notes new <text>.".into() } else { format!("No note contains all of: {rest}.") }
            } else {
                let lines: Vec<String> = found.iter().enumerate().map(|(i, n)| format!("{:>2}  {}  {}", i + 1, n.created, n.title)).collect();
                format!("{}, newest first:\n{}\n{NOTES_HELP}", if words.is_empty() { "Your notes" } else { "Notes that fit" }, lines.join("\n"))
            }))
        }
    };
    result.unwrap_or_else(text)
}

/// The git branch of `folder`, or an empty text outside git.
fn git_branch(folder: &Path) -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(folder)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn read_body(file: Option<&Path>) -> anyhow::Result<String> {
    let text = match file {
        Some(f) => std::fs::read_to_string(f).with_context(|| format!("couldn't read {}", f.display()))?,
        None => {
            if std::io::stdin().is_terminal() {
                bail!("pass the note on stdin (`jazari note --title \"...\" <<'EOF' ... EOF`) or with --file");
            }
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            s
        }
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        bail!("the note is empty, so nothing was saved");
    }
    Ok(text)
}

/// Writes a new note and returns it. A name that is already taken gets `-2`, `-3` and so on, so a
/// save never overwrites another note.
fn save(dir: &Path, title: Option<&str>, body: &str, meta: &Meta) -> anyhow::Result<Note> {
    let title = clean_title(title.filter(|t| !t.trim().is_empty()).map(str::to_string).unwrap_or_else(|| title_from(body)).as_str());
    if title.is_empty() {
        bail!("the note has no title; pass one with --title");
    }
    std::fs::create_dir_all(dir).with_context(|| format!("couldn't create {}", dir.display()))?;
    let date = meta.at.format("%Y-%m-%d").to_string();
    let base = format!("{date}-{}", slug(&title, &date));
    let (name, path) = (1..1000)
        .map(|i| if i == 1 { base.clone() } else { format!("{base}-{i}") })
        .map(|name| {
            let path = dir.join(format!("{name}.md"));
            (name, path)
        })
        .find(|(_, p)| !p.exists())
        .context("too many notes with the same name")?;
    let created = meta.at.format("%Y-%m-%d %H:%M").to_string();
    let heading = if body.lines().find(|l| !l.trim().is_empty()).is_some_and(|l| l.starts_with("# ")) { String::new() } else { format!("# {title}\n\n") };
    let text = format!(
        "---\ntitle: {}\ncreated: {created}\nfolder: {}\nbranch: {}\nsession: {}\n---\n\n{heading}{body}\n",
        quote(&title),
        quote(&meta.folder),
        quote(&meta.branch),
        quote(&meta.session)
    );
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).with_context(|| format!("couldn't write {}", path.display()))?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    Ok(Note { name, title, created, folder: meta.folder.clone(), branch: meta.branch.clone(), session: meta.session.clone(), path, body: body.to_string() })
}

/// One line of text, at most [`MAX_TITLE`] characters.
fn clean_title(t: &str) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.trim_start_matches(['#', '-', '*', ' ']).trim();
    t.chars().take(MAX_TITLE).collect::<String>().trim_end().to_string()
}

/// The title of a note that was saved without one: its first line that has text. A heading mark
/// at its start is removed later ([`clean_title`]).
fn title_from(body: &str) -> String {
    body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

/// The part of the file name that comes from the title: lowercase ASCII letters and digits, with
/// `-` between words. A date at the start of the title is left out, because the name starts with
/// the date already. A title with no ASCII letters gives `note`.
fn slug(title: &str, date: &str) -> String {
    let mut s = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-');
    let s = s.strip_prefix(date).map(|r| r.trim_start_matches('-')).unwrap_or(s);
    let mut out = String::new();
    for word in s.split('-').filter(|w| !w.is_empty()) {
        if !out.is_empty() && out.len() + 1 + word.len() > MAX_SLUG {
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(word);
    }
    out.truncate(MAX_SLUG);
    if out.is_empty() { "note".into() } else { out }
}

/// A header value in double quotes, so that a `:` or `#` in it stays part of the value.
fn quote(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    match v.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) => {
            let mut out = String::new();
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                out.push(if c == '\\' { chars.next().unwrap_or('\\') } else { c });
            }
            out
        }
        None => v.to_string(),
    }
}

/// Reads a note file. A file that someone wrote by hand without a header still counts: its title is
/// its first heading, and its date comes from its name.
fn parse(path: &Path, text: &str) -> Note {
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut n = Note { name: name.clone(), title: String::new(), created: String::new(), folder: String::new(), branch: String::new(), session: String::new(), path: path.to_path_buf(), body: text.to_string() };
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some((head, body)) = rest.split_once("\n---\n")
    {
        n.body = body.trim().to_string();
        for line in head.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            let v = unquote(v);
            match k.trim() {
                "title" => n.title = v,
                "created" => n.created = v,
                "folder" => n.folder = v,
                "branch" => n.branch = v,
                "session" => n.session = v,
                _ => {}
            }
        }
    }
    if n.title.is_empty() {
        n.title = clean_title(&title_from(&n.body));
    }
    if n.title.is_empty() {
        n.title = name.clone();
    }
    if n.created.is_empty() {
        n.created = name.get(..10).filter(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()).unwrap_or("").to_string();
    }
    n
}

/// Every note in `dir`, newest first.
pub(crate) fn all(dir: &Path) -> Vec<Note> {
    let mut out: Vec<Note> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md") && p.is_file())
        .filter_map(|p| Some(parse(&p, &std::fs::read_to_string(&p).ok()?)))
        .collect();
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.name.cmp(&a.name)));
    out
}

/// Whether a note was saved in `folder`.
fn in_folder(n: &Note, folder: &Path) -> bool {
    !n.folder.is_empty() && crate::handoff::same_folder(Path::new(&n.folder), folder)
}

/// The lowercase words of a query.
fn query_words(words: &[String]) -> Vec<String> {
    words.iter().flat_map(|w| w.split_whitespace()).map(str::to_lowercase).collect()
}

/// Whether `text` holds every word.
fn has_all(text: &str, words: &[String]) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|w| text.contains(w.as_str()))
}

/// The text that names a note: its name, title, folder and branch.
fn label(n: &Note) -> String {
    format!("{} {} {} {}", n.name, n.title, n.folder, n.branch)
}

/// The notes that hold every word anywhere, and only those of `folder` when one is given.
fn matching(notes: Vec<Note>, words: &[String], folder: Option<&Path>) -> Vec<Note> {
    let words = query_words(words);
    notes.into_iter().filter(|n| folder.is_none_or(|f| in_folder(n, f))).filter(|n| has_all(&format!("{} {}", label(n), n.body), &words)).collect()
}

fn none_found(words: &[String], here: bool) -> String {
    match (words.is_empty(), here) {
        (true, false) => "No notes yet. Save one with `jazari note --title \"...\" <<'EOF'`.".into(),
        (true, true) => "No notes were saved in this folder. `jazari note list` shows every folder.".into(),
        (false, _) => format!("No note contains all of: {}.", words.join(" ")),
    }
}

/// The two lines of a note in the list: the time and title, then the name and path.
fn list_line(n: &Note) -> String {
    let project = Path::new(&n.folder).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let place = match (project.is_empty(), n.branch.is_empty()) {
        (false, false) => format!("  [{project} · {}]", n.branch),
        (false, true) => format!("  [{project}]"),
        _ => String::new(),
    };
    format!("{:<16}  {}{place}\n    {}", n.created, n.title, n.path.display())
}

/// The note that `query` names. An empty query gives the newest note of `here`, and an error when
/// this folder has none, so that a command never works on another folder's note by chance.
/// Otherwise these are tried in order:
/// 1. the exact name, with or without `.md`, or the note's full path;
/// 2. the notes whose name, title, folder or branch hold every word;
/// 3. the notes whose text holds every word.
///
/// The first step that finds exactly one note wins. When a step finds several, the command stops
/// and lists them, so it never picks one of several by chance.
fn resolve(notes: &[Note], query: &str, here: &Path) -> anyhow::Result<Note> {
    if notes.is_empty() {
        bail!("no notes yet; save one with `jazari note --title \"...\" <<'EOF'`");
    }
    let q = query.trim();
    if q.is_empty() {
        return notes.iter().find(|n| in_folder(n, here)).cloned().ok_or_else(|| anyhow::anyhow!("no note was saved in this folder; name the note, or give words from its title (`jazari note list` shows them all)"));
    }
    if let Some(n) = notes.iter().find(|n| n.name == q.trim_end_matches(".md") || n.path == Path::new(q)) {
        return Ok(n.clone());
    }
    let words = query_words(&[q.to_string()]);
    for in_text in [false, true] {
        let found: Vec<&Note> = notes.iter().filter(|n| has_all(&if in_text { n.body.clone() } else { label(n) }, &words)).collect();
        match found.len() {
            0 => continue,
            1 => return Ok(found[0].clone()),
            _ => {
                let list: Vec<String> = found.iter().take(10).map(|n| format!("  {}  {}", n.name, n.title)).collect();
                bail!("{} notes fit {q:?}; name one exactly:\n{}", found.len(), list.join("\n"));
            }
        }
    }
    bail!("no note fits {q:?}; `jazari note list` shows them all")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jazari-note-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn meta(day: u32, hour: u32) -> Meta {
        Meta { at: chrono::Local.with_ymd_and_hms(2026, 12, day, hour, 5, 0).unwrap(), folder: "/w/shop".into(), branch: "main".into(), session: "ab12cd34".into() }
    }

    #[test]
    fn the_file_name_starts_with_the_date_and_comes_from_the_title() {
        assert_eq!(slug("PR #312 orders migration: deploy after merge", "2026-12-10"), "pr-312-orders-migration-deploy-after-merge");
        assert_eq!(slug("2026-12-10 PR review", "2026-12-10"), "pr-review", "the date is not repeated");
        assert_eq!(slug("../../etc/passwd", "2026-12-10"), "etc-passwd", "only safe characters reach the file name");
        assert_eq!(slug("অর্ডার মাইগ্রেশন", "2026-12-10"), "note");
        let long = slug(&"word ".repeat(40), "2026-12-10");
        assert!(long.len() <= MAX_SLUG && !long.ends_with('-') && long.ends_with("word"), "{long}");
    }

    #[test]
    fn a_saved_note_reads_back_with_its_header_and_never_overwrites_another() {
        let d = temp("save");
        let body = "Goal: ship the orders migration.\nNext: after PR #312 is merged, deploy to staging.";
        let a = save(&d, Some("PR #312: \"orders\" migration, deploy after merge"), body, &meta(10, 9)).unwrap();
        assert_eq!(a.name, "2026-12-10-pr-312-orders-migration-deploy-after-merge");
        let text = std::fs::read_to_string(&a.path).unwrap();
        assert!(text.starts_with("---\ntitle: \"PR #312: \\\"orders\\\" migration, deploy after merge\"\ncreated: 2026-12-10 09:05\n"), "{text}");
        assert!(text.contains("\n# PR #312: \"orders\" migration, deploy after merge\n\nGoal: ship"), "a heading is added: {text}");
        let back = parse(&a.path, &text);
        assert_eq!((back.title.as_str(), back.folder.as_str(), back.branch.as_str(), back.session.as_str()), (a.title.as_str(), "/w/shop", "main", "ab12cd34"));
        let b = save(&d, Some("PR #312: \"orders\" migration, deploy after merge"), "other", &meta(10, 11)).unwrap();
        assert_eq!(b.name, format!("{}-2", a.name));
        assert_eq!(std::fs::read_to_string(&a.path).unwrap(), text, "the first note is unchanged");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn without_a_title_the_first_line_is_the_title_and_a_later_heading_is_not() {
        let d = temp("untitled");
        let n = save(&d, None, "PR 312 waits for review\n## Steps\n- deploy", &meta(10, 9)).unwrap();
        assert_eq!(n.title, "PR 312 waits for review", "a heading further down is part of the text");
        let text = std::fs::read_to_string(&n.path).unwrap();
        assert!(text.contains("# PR 312 waits for review\n\nPR 312 waits for review\n## Steps"), "{text}");
        let n = save(&d, None, "\n## Orders: wait for review\nmore", &meta(10, 9)).unwrap();
        assert_eq!(n.title, "Orders: wait for review", "a heading that starts the note is the title");
        let n = save(&d, Some("  "), "# Own heading\nbody", &meta(10, 9)).unwrap();
        assert_eq!(n.title, "Own heading");
        assert!(!std::fs::read_to_string(&n.path).unwrap().contains("# Own heading\n\n# Own heading"), "no second heading");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn a_hand_written_note_without_a_header_still_lists() {
        let n = parse(Path::new("/n/2026-12-01-loose.md"), "# Loose idea\ntext");
        assert_eq!((n.title.as_str(), n.created.as_str(), n.name.as_str()), ("Loose idea", "2026-12-01", "2026-12-01-loose"));
        let n = parse(Path::new("/n/plain.md"), "");
        assert_eq!((n.title.as_str(), n.created.as_str()), ("plain", ""));
    }

    fn three(d: &Path) -> Vec<Note> {
        save(d, Some("PR #312 orders migration review"), "Deploy to staging after merge.", &meta(8, 9)).unwrap();
        save(d, Some("Billing webhook retries"), "Waits for the devops review of the orders queue.", &meta(9, 9)).unwrap();
        let other = Meta { folder: "/w/blog".into(), ..meta(10, 9) };
        save(d, Some("Blog theme colours"), "Pick the dark theme.", &other).unwrap();
        all(d)
    }

    #[test]
    fn the_list_is_newest_first_and_words_and_folder_narrow_it() {
        let d = temp("list");
        let notes = three(&d);
        assert_eq!(notes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["Blog theme colours", "Billing webhook retries", "PR #312 orders migration review"]);
        let names = |v: Vec<Note>| v.into_iter().map(|n| n.title).collect::<Vec<_>>();
        assert_eq!(names(matching(notes.clone(), &["ORDERS".into()], None)), ["Billing webhook retries", "PR #312 orders migration review"], "the text counts too, in any case");
        assert_eq!(names(matching(notes.clone(), &["orders review".into(), "312".into()], None)), ["PR #312 orders migration review"]);
        assert_eq!(names(matching(notes.clone(), &[], Some(Path::new("/w/blog")))), ["Blog theme colours"]);
        assert!(list_line(&notes[0]).contains("Blog theme colours  [blog · main]"), "{}", list_line(&notes[0]));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn a_note_is_named_exactly_or_by_words_and_several_matches_are_listed_not_guessed() {
        let d = temp("resolve");
        let notes = three(&d);
        let here = Path::new("/w/shop");
        let title = |q: &str| resolve(&notes, q, here).map(|n| n.title);
        assert_eq!(title("").unwrap(), "Billing webhook retries", "empty: the newest note of this folder");
        let e = resolve(&notes, "", Path::new("/w/api")).unwrap_err().to_string();
        assert!(e.contains("no note was saved in this folder") && e.contains("name the note"), "never another folder's note: {e}");
        assert_eq!(title("2026-12-08-pr-312-orders-migration-review.md").unwrap(), "PR #312 orders migration review");
        assert_eq!(title(&notes[2].path.to_string_lossy()).unwrap(), "PR #312 orders migration review", "the full path");
        assert_eq!(title("312").unwrap(), "PR #312 orders migration review");
        assert_eq!(title("orders").unwrap(), "PR #312 orders migration review", "a title match wins over a text match");
        assert_eq!(title("devops").unwrap(), "Billing webhook retries", "then the text");
        let e = title("2026-12").unwrap_err().to_string();
        assert!(e.contains("3 notes fit") && e.contains("Blog theme colours"), "{e}");
        assert!(title("nothing-like-this").unwrap_err().to_string().contains("no note fits"));
        assert!(resolve(&[], "", here).unwrap_err().to_string().contains("no notes yet"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn notes_in_the_dashboard_list_show_copy_add_and_delete_by_number() {
        let d = temp("dashboard");
        three(&d);
        let here = Path::new("/w/shop");
        let mut listed = Vec::new();
        let run = |rest: &str, listed: &mut Vec<PathBuf>| command(&d, rest, listed, here, Mode::All);
        // Before any list, a number means a line of the full list, newest first.
        assert!(run("1", &mut listed).reply.starts_with("# Blog theme colours\n\nPick the dark theme.\n\n/"));
        let list = run("", &mut listed).reply;
        assert!(list.starts_with("Your notes, newest first:\n 1  2026-12-10 09:05  Blog theme colours\n 2  2026-12-09"), "{list}");
        assert!(list.contains("/notes copy 2"), "the list says how to go on: {list}");
        // A search numbers its own list, and the numbers follow it.
        assert!(run("devops", &mut listed).reply.contains(" 1  2026-12-09 09:05  Billing webhook retries"));
        let copied = run("copy 1", &mut listed);
        assert_eq!(copied.copy.as_deref(), Some(format!("@{}", d.join("2026-12-09-billing-webhook-retries.md").display()).as_str()));
        assert_eq!(run("add 1 the review asked for smaller commits", &mut listed).reply, "Added to the note \"Billing webhook retries\".");
        let text = std::fs::read_to_string(d.join("2026-12-09-billing-webhook-retries.md")).unwrap();
        assert!(text.contains("orders queue.\n\n## Added ") && text.ends_with("\n\nthe review asked for smaller commits\n"), "{text}");
        assert!(run("add 1", &mut listed).reply.contains("Type the text after the number"));
        let gone = run("rm 1", &mut listed).reply;
        assert!(gone.starts_with("Deleted the note \"Billing webhook retries\"") && d.join("deleted/2026-12-09-billing-webhook-retries.md").exists(), "{gone}");
        assert_eq!(all(&d).len(), 2, "a deleted note leaves the list");
        assert!(run("3", &mut listed).reply.contains("no note 3"), "after rm, the numbers come from the full list again");
        assert!(run("x7", &mut listed).reply.contains("No note contains all of: x7"));
        assert!(run("copy x", &mut listed).reply.contains("is not a note number"));
        let saved = run("new Staging deploy waits for the DNS change\nmore", &mut listed).reply;
        assert!(saved.starts_with("Saved the note \"Staging deploy waits for the DNS change\""), "{saved}");
        assert!(run("new", &mut listed).reply.contains("Type the note after /notes new"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn deleting_by_number_keeps_the_numbers_of_the_list() {
        let d = temp("rm-numbers");
        three(&d);
        let mut listed = Vec::new();
        let run = |rest: &str, listed: &mut Vec<PathBuf>| command(&d, rest, listed, Path::new("/w/shop"), Mode::All).reply;
        run("", &mut listed);
        assert!(run("rm 1", &mut listed).contains("\"Blog theme colours\""));
        assert!(run("rm 2", &mut listed).contains("\"Billing webhook retries\""), "2 is still the second line that was shown");
        assert!(run("1", &mut listed).contains("Note 1 is no longer there"));
        assert_eq!(all(&d).iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["PR #312 orders migration review"]);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn the_read_mode_only_lists_finds_and_shows() {
        let d = temp("read-mode");
        three(&d);
        let mut listed = Vec::new();
        let run = |rest: &str, listed: &mut Vec<PathBuf>| command(&d, rest, listed, Path::new("/w/shop"), Mode::Read);
        for rest in ["rm 1", "delete 1", "add 1 more", "new A note", "save A note", "copy 1", "ref 1", "RM 1"] {
            let out = run(rest, &mut listed);
            assert!(out.reply.starts_with("Reading notes here only lists") && out.copy.is_none(), "{rest}: {}", out.reply);
        }
        assert_eq!(all(&d).len(), 3, "nothing changed");
        assert!(run("", &mut listed).reply.contains("Your notes, newest first"));
        assert!(run("devops", &mut listed).reply.contains("Billing webhook retries"));
        assert!(run("1", &mut listed).reply.starts_with("# Billing webhook retries"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn no_notes_says_how_to_save_one() {
        let d = temp("empty");
        let r = command(&d, "", &mut Vec::new(), Path::new("/w"), Mode::All);
        assert!(r.reply.starts_with("No notes yet") && r.copy.is_none(), "{}", r.reply);
        assert!(list_text(&d, &[]).starts_with("No notes yet"));
    }

    #[test]
    fn the_command_parses_a_save_and_each_subcommand() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            a: NoteArgs,
        }
        let a = Cli::try_parse_from(["note", "--title", "PR 312", "--file", "n.md"]).unwrap().a;
        assert_eq!((a.title.as_deref(), a.cmd.is_none()), (Some("PR 312"), true));
        assert!(matches!(Cli::try_parse_from(["note", "find", "orders", "--here"]).unwrap().a.cmd, Some(NoteCmd::List { here: true, .. })));
        assert!(matches!(Cli::try_parse_from(["note", "show", "pr", "312"]).unwrap().a.cmd, Some(NoteCmd::Show { .. })));
        assert!(matches!(Cli::try_parse_from(["note", "path"]).unwrap().a.cmd, Some(NoteCmd::Path { .. })));
        assert!(Cli::try_parse_from(["note", "rm"]).is_err(), "rm needs a name");
    }
}
