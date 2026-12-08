//! The `/` commands of the input field. Each sidebar row kind has its own set: jazari watch (the
//! machine and the app), a session, jazari build, and a team (one product). Typing `/` opens a
//! menu of the selected row's commands (`crate::input_bar`), and [`parse`] reads a sent line.

use crate::jazari::commands;
use crate::request::registry;

/// The kind of the selected sidebar row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Watch,
    Session,
    Build,
    Team,
}

/// A card that a command puts into the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card {
    /// The selected row's state.
    Info,
    /// Disk, memory, CPU and usage now.
    System,
    /// All sessions in a short table.
    Sessions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    /// A card with the result goes into the conversation.
    Card(Card),
    /// A dashboard action from `request::registry::ACTIONS`, by name. The lead runs it with the typed arguments.
    Action(&'static str),
    /// A build command: the typed text goes to the request layer unchanged (it parses `/name args`).
    Build,
    /// Start or stop the supervisor: the argument is `start` or `stop`.
    Supervisor,
    /// The box that says what jazari is connected to: Telegram, the supervisor, the services.
    Connections,
    /// The `attention` setting: `tint`, `frame` or `off`.
    Attention,
    /// Start a new conversation. The old one is saved, and `/resume` loads it back.
    Clear,
    /// List the earlier conversations, or load one back: the argument is its number in the list.
    Resume,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub name: &'static str,
    pub args: &'static str,
    pub summary: &'static str,
    pub run: Run,
}

/// A command whose summary is the registry action's own: `""` means "take it from the action".
const fn c(name: &'static str, args: &'static str, summary: &'static str, run: Run) -> Cmd {
    Cmd { name, args, summary, run }
}

const WATCH: &[Cmd] = &[
    c("system", "", "disk, memory, CPU and usage now", Run::Card(Card::System)),
    c("sessions", "", "all sessions in a short table", Run::Card(Card::Sessions)),
    c("usage", "", "", Run::Action("view.usage")),
    c("disk", "", "", Run::Action("view.disk")),
    c("settings", "", "", Run::Action("view.settings")),
    c("launch", "", "copy a launch command with prompts and skills", Run::Action("view.launch")),
    c("prompt", "", "", Run::Action("view.prompt")),
    c("share", "", "", Run::Action("view.share")),
    c("pin", "", "", Run::Action("pin.toggle")),
    c("alerts", "on|off", "turn sound and notice alerts on or off", Run::Action("alerts.on")),
    c("ended", "", "", Run::Action("list.ended")),
    c("sort", "status|project|context|time|tokens", "", Run::Action("list.sort")),
    c("attention", "tint|frame|off", "how a session that waits for you shows", Run::Attention),
    c("handoff", "", "", Run::Action("handoff.resume")),
    c("notes", "", "", Run::Action("notes.list")),
    c("chat", "", "", Run::Action("view.chat")),
];

const SESSION: &[Cmd] = &[
    c("info", "", "this session's state in a card", Run::Card(Card::Info)),
    c("details", "", "", Run::Action("session.details")),
    c("reply", "", "", Run::Action("session.reply")),
    c("copy", "", "", Run::Action("session.copy")),
    c("answer", "", "", Run::Action("session.answer")),
    c("wake", "", "", Run::Action("session.wake")),
    c("stop", "", "", Run::Action("session.stop")),
    c("interrupt", "", "", Run::Action("session.interrupt")),
    c("cancel-resume", "", "", Run::Action("resume.cancel")),
    c("board", "", "", Run::Action("view.board")),
];

const TEAM: &[Cmd] = &[
    c("info", "", "this product's state in a card", Run::Card(Card::Info)),
    c("details", "", "", Run::Action("session.details")),
    c("reply", "", "", Run::Action("session.reply")),
    c("answer", "", "", Run::Action("session.answer")),
    c("stop", "", "", Run::Action("session.stop")),
];

const SUPERVISOR: Cmd = c("supervisor", "start|stop", "start or stop the supervisor", Run::Supervisor);
const CONNECTIONS: Cmd = c("connections", "", "what jazari is connected to: Telegram, the supervisor, the services", Run::Connections);
const HELP: Cmd = c("help", "", "how jazari works, or ask a question", Run::Action("help"));
const CLEAR: Cmd = c("clear", "", "start a new conversation; the old one is kept", Run::Clear);
const RESUME: Cmd = c("resume", "[number]", "list earlier conversations, or load one back", Run::Resume);
/// `/resume` on jazari build, where `/resume` starts tasks again after `/pause`.
const CHATS: Cmd = c("chats", "[number]", "list earlier conversations, or load one back", Run::Resume);
const QUIT: Cmd = c("quit", "", "quit the dashboard", Run::Quit);

/// The build commands, as the build shell knows them, without `help` and `quit`.
fn build_list() -> impl Iterator<Item = Cmd> {
    commands::SPECS.iter().filter(|s| s.name != "help" && s.name != "quit").map(|s| c(s.name, s.args, s.summary, Run::Build))
}

/// The summary of the registry action, for a command that has none of its own.
fn filled(cmd: Cmd) -> Cmd {
    match cmd.run {
        Run::Action(name) if cmd.summary.is_empty() => Cmd { summary: registry::find(name).map_or("", |a| a.summary), ..cmd },
        _ => cmd,
    }
}

/// The commands of a row kind, in menu order.
pub fn commands(kind: Kind) -> Vec<Cmd> {
    let mut all: Vec<Cmd> = match kind {
        Kind::Watch => WATCH.to_vec(),
        Kind::Session => SESSION.to_vec(),
        Kind::Build => build_list().chain([SUPERVISOR, CONNECTIONS]).collect(),
        Kind::Team => TEAM.to_vec(),
    };
    if kind == Kind::Team {
        // A team row's own commands come first: `/answer` answers the product's prompt there.
        for cmd in build_list() {
            if !all.iter().any(|a| a.name == cmd.name) {
                all.push(cmd);
            }
        }
    }
    all.push(HELP);
    if matches!(kind, Kind::Watch | Kind::Build) {
        all.push(CLEAR);
        all.push(if kind == Kind::Watch { RESUME } else { CHATS });
    }
    all.push(QUIT);
    all.into_iter().map(filled).collect()
}

/// The first word of the typed text, without its leading `/`, in lower case.
fn word(typed: &str) -> String {
    let t = typed.trim_start();
    let t = t.strip_prefix('/').unwrap_or(t);
    t.split_whitespace().next().unwrap_or("").to_lowercase()
}

/// Whether the letters of `typed` appear in `name` in order.
fn in_order(name: &str, typed: &str) -> bool {
    let mut letters = name.chars();
    typed.chars().all(|t| letters.any(|n| n == t))
}

/// The commands that match the typed text (with or without the leading `/`, only the first word counts):
/// first names that start with it, then names that contain it, then names whose letters appear in order. Empty text: all.
pub fn matches(kind: Kind, typed: &str) -> Vec<Cmd> {
    let all = commands(kind);
    let q = word(typed);
    if q.is_empty() {
        return all;
    }
    let rank = |c: &Cmd| {
        if c.name.starts_with(&q) {
            Some(0)
        } else if c.name.contains(&q) {
            Some(1)
        } else if in_order(c.name, &q) {
            Some(2)
        } else {
            None
        }
    };
    let mut ranked: Vec<(u8, Cmd)> = all.into_iter().filter_map(|c| rank(&c).map(|r| (r, c))).collect();
    // A stable sort keeps the menu order within each rank.
    ranked.sort_by_key(|(r, _)| *r);
    ranked.into_iter().map(|(_, c)| c).collect()
}

/// `/name rest` -> the command with exactly that name for this kind, and the rest trimmed. None when no command has that name.
pub fn parse(kind: Kind, text: &str) -> Option<(Cmd, String)> {
    let line = text.trim().strip_prefix('/')?;
    let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let cmd = commands(kind).into_iter().find(|c| c.name == name)?;
    Some((cmd, rest.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [Kind; 4] = [Kind::Watch, Kind::Session, Kind::Build, Kind::Team];

    fn names(cmds: &[Cmd]) -> Vec<&'static str> {
        cmds.iter().map(|c| c.name).collect()
    }

    #[test]
    fn matches_put_prefixes_first_then_contains_then_letters_in_order() {
        assert_eq!(names(&matches(Kind::Watch, "/se")), ["sessions", "settings", "system", "usage", "share", "resume"]);
        assert_eq!(names(&matches(Kind::Watch, "ue")), ["usage", "resume"], "letters in order, without the slash");
        assert_eq!(names(&matches(Kind::Session, "/re")), ["reply", "cancel-resume"]);
        // Only the first word counts, and case does not.
        assert_eq!(names(&matches(Kind::Watch, "/SORT tokens")), ["sort"]);
        assert_eq!(matches(Kind::Session, ""), commands(Kind::Session));
        assert_eq!(matches(Kind::Session, "/"), commands(Kind::Session));
        assert!(matches(Kind::Watch, "/zzz").is_empty());
    }

    #[test]
    fn parse_finds_the_exact_name_and_the_rest() {
        let (cmd, rest) = parse(Kind::Watch, "/sort  tokens ").unwrap();
        assert_eq!((cmd.name, cmd.run, rest.as_str()), ("sort", Run::Action("list.sort"), "tokens"));
        let (cmd, rest) = parse(Kind::Session, "/stop").unwrap();
        assert_eq!((cmd.run, rest.as_str()), (Run::Action("session.stop"), ""));
        let (cmd, rest) = parse(Kind::Build, "/task shop Add gift cards").unwrap();
        assert_eq!((cmd.run, rest.as_str()), (Run::Build, "shop Add gift cards"));
        assert_eq!(parse(Kind::Watch, "/so"), None, "a prefix is not a name");
        assert_eq!(parse(Kind::Watch, "/stop"), None, "watch has no stop");
        assert_eq!(parse(Kind::Watch, "sort tokens"), None, "plain text is a request");
    }

    #[test]
    fn each_kind_has_its_own_set() {
        let w = names(&commands(Kind::Watch));
        assert!(!w.contains(&"stop") && w.contains(&"system") && w.contains(&"clear"));
        let s = names(&commands(Kind::Session));
        assert!(!s.contains(&"clear") && s.contains(&"stop") && s.contains(&"cancel-resume"));
        let b = names(&commands(Kind::Build));
        assert!(b.contains(&"tasks") && b.contains(&"supervisor") && b.contains(&"connections") && b.contains(&"clear"));
        let t = commands(Kind::Team);
        assert!(!names(&t).contains(&"clear") && names(&t).contains(&"tasks"));
        assert_eq!(t.iter().find(|c| c.name == "answer").unwrap().run, Run::Action("session.answer"), "the team's own answer comes first");
        for kind in KINDS {
            let all = commands(kind);
            assert_eq!(names(&all[all.len() - 1..]), ["quit"], "{kind:?}");
            assert_eq!(all.iter().filter(|c| c.name == "help").count(), 1, "{kind:?}");
            let mut n = names(&all);
            n.sort();
            n.dedup();
            assert_eq!(n.len(), all.len(), "{kind:?} has a name twice");
            for c in &all {
                assert!(!c.summary.is_empty(), "{kind:?} /{} has a summary", c.name);
                assert!(!c.summary.ends_with('.'), "/{}", c.name);
            }
        }
    }

    #[test]
    fn every_action_name_is_in_the_registry() {
        for kind in KINDS {
            for c in commands(kind) {
                if let Run::Action(name) = c.run {
                    assert!(registry::find(name).is_some(), "/{} runs {name}, which the registry lacks", c.name);
                }
                if c.run == Run::Build {
                    assert!(commands::find(c.name).is_some(), "/{} is a build command", c.name);
                }
            }
        }
    }
}
