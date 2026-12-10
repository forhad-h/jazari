//! The action table: one row for each thing that a request in plain English can do. The build
//! rows come from the build command table (`commands::SPECS`), so each build command has a row
//! by construction. The other rows are the dashboard's own actions.

use super::{Args, View};
use crate::jazari::commands::{self, Scope};
use std::sync::LazyLock;

/// A detail that an action needs. Its key is the name in [`Args`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// A new product's name: one short word.
    Name,
    /// What a new product should be.
    Idea,
    /// A folder.
    Path,
    Product,
    /// Free text: a task's title, a message, an answer, feedback.
    Text,
    /// A build task's number.
    Task,
    /// A proposal's or a preference's number.
    Id,
    /// A scheduled job, such as red-team.
    Job,
    /// A time, such as 2h.
    Duration,
    /// A session on this machine.
    Session,
    /// `on` or `off`.
    Switch,
    /// `normal` or `autonomous`.
    Mode,
    /// A Claude plan.
    Plan,
    /// How the session list is sorted.
    Sort,
    /// An answer to a session's waiting prompt: yes, always, no, or an option's number.
    Reply,
    /// How far back the usage history looks.
    Period,
    /// A setting's new value: on, off, a percent, a level or a desk-hours step.
    Value,
}

impl Slot {
    pub fn key(self) -> &'static str {
        match self {
            Slot::Name => "name",
            Slot::Idea => "idea",
            Slot::Path => "path",
            Slot::Product => "product",
            Slot::Text => "text",
            Slot::Task => "task",
            Slot::Id => "id",
            Slot::Job => "job",
            Slot::Duration => "duration",
            Slot::Session => "session",
            Slot::Switch => "switch",
            Slot::Mode => "mode",
            Slot::Plan => "plan",
            Slot::Sort => "sort",
            Slot::Reply => "reply",
            Slot::Period => "period",
            Slot::Value => "value",
        }
    }

    /// The words that fill a slot with a fixed set of values.
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Slot::Switch => &["on", "off"],
            Slot::Mode => &["normal", "autonomous"],
            Slot::Plan => &["pro", "max5", "max20"],
            Slot::Sort => &["status", "project", "context", "time", "tokens"],
            Slot::Period => &["week", "month", "quarter", "year", "all"],
            Slot::Value => &["on", "off", "warning", "notice", "today", "always"],
            _ => &[],
        }
    }

    /// Whether the slot takes the words after the action's phrase, as in "tell it run the tests".
    pub fn takes_rest(self) -> bool {
        matches!(self, Slot::Text | Slot::Idea | Slot::Reply)
    }
}

/// How much an action can change. The gate's lowest tier comes from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Shows something and changes nothing.
    Read,
    /// A small change that is easy to undo: pause, sort, alerts.
    Change,
    /// Starts or answers work for the founder.
    Act,
    /// Stops work, drops data or spends many tokens.
    Destroy,
}

/// Which input paths can run an action. `gate.rs` applies it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Every path, Telegram too.
    All,
    /// At the computer: the dashboard, the build shell and the command line.
    Computer,
    /// Only the build shell.
    Shell,
    /// Only the dashboard: it opens or changes a window.
    Window,
    /// The dashboard and the command line in a terminal. These actions reach sessions that the
    /// founder started by hand.
    Sessions,
}

/// How an action runs once the gate allows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    /// A build command line, through the shared command handler.
    Build,
    /// The window or the command line that asked does it (`Turn::Window`).
    Window,
    /// The answer comes from the docs.
    Help,
    /// A setting changes (`settings.rs`).
    Setting,
}

#[derive(Clone, Copy, Debug)]
pub struct ActionSpec {
    /// `pause` for a build command, `session.stop` for the others.
    pub name: &'static str,
    pub summary: &'static str,
    /// The whole phrases that name the action. The first one is its short name in questions.
    pub phrases: &'static [&'static str],
    /// The windows that offer it first. Empty: no window comes first.
    pub views: &'static [View],
    /// The details it needs, in the order that they are asked for.
    pub slots: &'static [Slot],
    /// Details that it takes when the request gives them, and never asks for.
    pub extra: &'static [Slot],
    pub risk: Risk,
    pub reach: Reach,
    pub run: Run,
}

impl ActionSpec {
    pub fn takes(&self, slot: Slot) -> bool {
        self.slots.contains(&slot) || self.extra.contains(&slot)
    }

    /// The first phrase, for "Did you mean" questions.
    pub fn label(&self) -> &'static str {
        self.phrases.first().copied().unwrap_or(self.name)
    }
}

/// The phrases, details, risk and views of the build commands, by command name. A command
/// without a row here gets its name as its only phrase and reads only.
struct BuildRow {
    name: &'static str,
    phrases: &'static [&'static str],
    slots: &'static [Slot],
    extra: &'static [Slot],
    risk: Risk,
}

const fn b(name: &'static str, phrases: &'static [&'static str], slots: &'static [Slot], extra: &'static [Slot], risk: Risk) -> BuildRow {
    BuildRow { name, phrases, slots, extra, risk }
}

use Risk::*;
use Slot::*;

const BUILD: &[BuildRow] = &[
    b("help", &["help", "commands", "what can you do", "show help"], &[], &[], Read),
    b("status", &["status", "show status", "build status", "what is happening"], &[], &[], Read),
    b("products", &["products", "list products", "show products", "my products"], &[], &[], Read),
    b("use", &["use", "use product", "switch to", "work on", "switch product"], &[Product], &[], Change),
    b("new", &["new product", "start new product", "create product", "make new product", "new app"], &[Name, Idea], &[], Act),
    b("add", &["add project", "add repo", "add existing project", "add my project", "add folder"], &[Path, Name], &[], Act),
    b("idea", &["idea", "new idea", "add idea", "give idea"], &[Product, Text], &[], Act),
    b("task", &["new task", "add task", "queue task", "create task"], &[Product, Text], &[], Act),
    b("job", &["run job", "start job", "job", "run scheduled job"], &[Job, Product], &[], Act),
    b("answer", &["answer task", "answer question of task", "answer"], &[Task, Text], &[], Act),
    b("approve", &["approve", "approve task", "approve request"], &[Task], &[], Act),
    b("deny", &["deny", "deny task", "reject", "deny request"], &[Task], &[], Act),
    b("accept", &["accept proposal", "accept"], &[Id], &[], Act),
    b("ignore", &["ignore proposal", "ignore"], &[Id], &[], Change),
    b("cancel", &["cancel task", "cancel", "drop task"], &[Task], &[], Destroy),
    b("retry", &["retry", "retry task", "try task again", "run task again"], &[Task], &[], Act),
    b("top", &["top", "move task to top", "move to top", "prioritize task"], &[Task], &[], Change),
    b("pause_task", &["pause task", "hold task", "pause this task"], &[Task], &[], Change),
    b("resume_task", &["resume task", "continue task", "unpause task"], &[Task], &[], Act),
    b("tasks", &["tasks", "show tasks", "list tasks", "task queue", "what comes next"], &[], &[Product], Read),
    b("ask", &["ask"], &[Text], &[], Read),
    b("discuss", &["discuss", "talk through", "discuss task", "discuss product"], &[], &[Task, Product, Text], Change),
    b("threads", &["threads", "discussions", "show discussions"], &[], &[], Read),
    b("done", &["done", "close discussion", "end discussion"], &[], &[], Change),
    b("messages", &["messages", "my messages", "show messages"], &[], &[Id], Read),
    b("limits", &["limits", "usage limits", "show limits", "caps"], &[], &[], Read),
    b("report", &["report", "task report", "show report"], &[Task], &[], Read),
    b("events", &["events", "build events", "what changed", "show events"], &[], &[Id], Read),
    b("checks", &["checks", "run checks", "check branch", "test branch"], &[Task], &[], Act),
    b("priority", &["priority", "set priority", "change priority", "raise priority", "lower priority"], &[Task, Value], &[], Change),
    b("reports", &["reports", "task reports", "show reports"], &[], &[Product], Read),
    b("team", &["team", "show team", "roles"], &[], &[], Read),
    b("feedback", &["feedback", "give feedback"], &[Text], &[Product], Change),
    b("prefer", &["prefer", "set preference", "add rule"], &[], &[Product, Text], Change),
    b("prefs", &["prefs", "show preferences", "what did you learn"], &[], &[], Read),
    b("forget", &["forget preference", "drop preference", "forget"], &[Id], &[], Change),
    b("mode", &["mode", "set mode", "autonomous mode", "normal mode", "go autonomous"], &[Product, Mode], &[], Act),
    b("close", &["close product", "archive product", "close this product"], &[Product], &[], Destroy),
    b("autoanswer", &["autoanswer", "auto answer", "answer routine questions"], &[Product, Switch], &[], Act),
    b("ci", &["ci", "github ci", "ci on github"], &[Product, Switch], &[], Act),
    b("pause", &["pause", "pause work", "pause build work", "pause build", "pause all", "pause builder", "hold work", "stop starting tasks"], &[], &[Duration], Change),
    b("resume", &["resume", "resume work", "resume build work", "unpause", "start tasks again", "continue work"], &[], &[], Change),
    b("lock", &["lock telegram", "lock telegram control", "lock", "panic lock", "lost my phone"], &[], &[], Change),
    b("clean", &["clean", "free disk space", "free space", "what can be freed", "disk space"], &[], &[], Read),
    b("plan", &["plan", "claude plan", "my plan", "set plan"], &[], &[Plan], Read),
    b("claude", &["claude tokens", "claude accounts", "jazari tokens"], &[], &[], Read),
    b("telegram", &["telegram", "telegram bots", "bots"], &[], &[], Read),
    b("exit", &["exit", "quit", "leave"], &[], &[], Read),
];

const SESSION_VIEWS: &[View] = &[View::List, View::Session, View::Details];

/// The fixed text of `session.wake`. A wake takes no free text, so no other words reach a session
/// that way.
pub const WAKE_TEXT: &str = "Go on with your work.";
#[allow(clippy::too_many_arguments)]
const fn w(
    name: &'static str,
    summary: &'static str,
    phrases: &'static [&'static str],
    views: &'static [View],
    slots: &'static [Slot],
    extra: &'static [Slot],
    risk: Risk,
    reach: Reach,
) -> ActionSpec {
    ActionSpec { name, summary, phrases, views, slots, extra, risk, reach, run: Run::Window }
}

/// The dashboard's own actions, and help.
const OWN: &[ActionSpec] = &[
    ActionSpec {
        name: "help",
        summary: "answer a question about jazari from its docs",
        phrases: &["help", "show help", "how to use jazari", "docs"],
        views: &[],
        slots: &[],
        extra: &[Text],
        risk: Read,
        reach: Reach::All,
        run: Run::Help,
    },
    w("session.open", "open a session's screen", &["open", "open session", "show session", "go to session"], SESSION_VIEWS, &[Session], &[], Read, Reach::Window),
    w("session.details", "show a session's details", &["details", "session details", "show details", "info"], SESSION_VIEWS, &[Session], &[], Read, Reach::Window),
    w("session.reply", "read a session's last reply", &["last reply", "read last reply", "show reply", "read reply"], SESSION_VIEWS, &[Session], &[], Read, Reach::Window),
    w("session.copy", "copy a session's name and id", &["copy", "copy id", "copy name", "copy session id"], SESSION_VIEWS, &[Session], &[], Read, Reach::Window),
    w("session.message", "send a session a message", &["tell", "message", "send", "send message", "say"], SESSION_VIEWS, &[Session, Text], &[], Act, Reach::Sessions),
    w("session.answer", "answer a session's waiting prompt or question", &["answer", "answer prompt", "reply"], SESSION_VIEWS, &[Session], &[Reply], Act, Reach::Sessions),
    w("session.wake", "tell an idle session to go on with its work", &["wake", "wake session", "wake up", "nudge"], SESSION_VIEWS, &[Session], &[], Act, Reach::Sessions),
    w("session.stop", "stop a session before its next tool call", &["stop", "stop session", "end session", "stop this session"], SESSION_VIEWS, &[Session], &[], Destroy, Reach::Sessions),
    w("session.interrupt", "interrupt a session's turn now", &["interrupt", "interrupt session", "break in"], SESSION_VIEWS, &[Session], &[], Destroy, Reach::Sessions),
    w("resume.cancel", "cancel the resume after a limit reset", &["cancel resume", "cancel the resume", "do not resume"], &[View::List], &[Session], &[], Change, Reach::Window),
    w("view.list", "go back to the session list", &["list", "sessions", "back", "home", "session list"], &[], &[], &[], Read, Reach::Window),
    w("view.usage", "open the usage history", &["usage", "usage history", "show usage", "token usage"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.disk", "open the disk cleanup", &["disk", "disk cleanup", "clean disk", "free disk space", "free space"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.settings", "open the settings", &["settings", "open settings", "options", "config", "open config"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.build", "open the Build view", &["build", "build view", "open build", "builder"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.share", "open sharing and badges", &["share", "badges", "share badges"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.board", "open the agent board", &["board", "agent board", "show board"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.chat", "show the whole conversation with jazari", &["show chat", "chat", "conversation", "show conversation"], &[], &[], &[], Read, Reach::Window),
    w("view.launch", "copy a launch command with rules", &["launch command", "copy launch command", "rules picker"], &[View::List], &[], &[], Read, Reach::Window),
    w("view.prompt", "write a new prompt", &["new prompt", "write prompt", "prompt writer"], &[View::List], &[], &[], Read, Reach::Window),
    w("alerts.on", "turn sound and notice alerts on", &["alerts on", "turn alerts on", "unmute", "sound on"], &[View::List, View::Settings], &[], &[], Change, Reach::Window),
    w("alerts.off", "turn sound and notice alerts off", &["alerts off", "turn alerts off", "mute", "sound off"], &[View::List, View::Settings], &[], &[], Change, Reach::Window),
    w("pin.toggle", "pin or unpin the dashboard window on top", &["pin on top", "pin", "unpin"], &[View::List], &[], &[], Change, Reach::Window),
    w("list.ended", "show or hide ended sessions", &["show ended", "hide ended", "ended sessions"], &[View::List], &[], &[], Change, Reach::Window),
    w("list.jazari", "show or hide jazari's own rows", &["hide jazari", "show jazari", "jazari rows", "show workers", "hide workers"], &[View::List], &[], &[], Change, Reach::Window),
    w("list.sort", "sort the session list", &["sort", "sort by", "sort list"], &[View::List], &[], &[Sort], Change, Reach::Window),
    w("list.reverse", "reverse the sort", &["reverse sort", "reverse the sort", "reverse"], &[View::List], &[], &[], Change, Reach::Window),
    w("usage.period", "show the usage of the last week, month, quarter or year, or of all time", &["usage last", "show last", "last", "period", "usage for", "all time"], &[View::Usage], &[], &[Period], Read, Reach::Window),
    w("usage.resync", "read new transcripts into the usage history now", &["resync", "sync usage", "refresh usage", "resync usage"], &[View::Usage], &[], &[], Read, Reach::Window),
    w("disk.caches", "tick the caches that rebuild themselves, then ask before removing them", &["free caches", "clean caches", "remove caches", "tier a"], &[View::Disk], &[], &[], Read, Reach::Window),
    w("disk.rescan", "scan the disk again", &["rescan", "rescan disk", "scan disk"], &[View::Disk], &[], &[], Read, Reach::Window),
    w("disk.auto", "turn automatic cleanup on or off", &["auto clean", "auto-clean", "automatic cleanup"], &[View::Disk], &[], &[Switch], Change, Reach::Window),
    w("supervisor.start", "start the supervisor, which starts the queued tasks", &["start supervisor", "run supervisor", "supervisor on"], &[View::Build], &[], &[], Act, Reach::Window),
    w("supervisor.stop", "stop the supervisor after the running tasks", &["stop supervisor", "supervisor off", "halt supervisor"], &[View::Build], &[], &[], Destroy, Reach::Window),
    // The chat's names for running the checks and updating a task branch. They run on a thread of
    // the dashboard, because the checks take minutes.
    w("checks.run", "run main's checks on a task's branch in its container; it changes nothing", &["run the checks on", "check the branch of", "run checks for"], &[View::Build], &[Task], &[], Act, Reach::Computer),
    w("branch.update", "merge main into a task's branch when nothing conflicts and the checks pass, then move the branch", &["update the branch", "update branch", "merge main into"], &[View::Build], &[Task], &[], Act, Reach::Computer),
    // The chat's names for waking the supervisor and restarting the services on this version.
    w("supervisor.wake", "make the running supervisor decide again at once, after a limit or a plan changed", &["wake the supervisor", "wake supervisor", "supervisor wake"], &[View::Build], &[], &[], Act, Reach::Computer),
    w("service.restart", "restart jazari's background services on this version of the binary", &["restart the services", "restart services", "restart the supervisor"], &[View::Build], &[], &[], Act, Reach::Computer),
    // Opens a new terminal that starts the newest saved handoff, as `jazari resume` does in one.
    w("handoff.resume", "start the newest saved handoff in a new terminal", &["resume my last handoff", "resume last handoff", "resume the last handoff", "continue my last handoff", "start my last handoff"], &[], &[], &[], Act, Reach::Computer),
    w("notes.list", "list what happened recently on this dashboard: blocked tasks, waits and sessions that wait for you", &["what happened", "recent", "what did i miss", "recent events"], &[], &[], &[], Read, Reach::Window),
    // Saved notes (`jazari note`): the chat takes a note for later, and lists the saved notes.
    w("note.save", "save a note for later as a dated file; the text's first line is its title, so start with what the work is and what comes next", &["take a note", "take note", "save a note", "save note", "note this", "note down", "write a note"], &[], &[Text], &[], Change, Reach::Computer),
    w("notes.saved", "list the saved notes, newest first; words find notes, and a number shows that note; it never changes a note", &["notes", "my notes", "saved notes", "show notes", "show my notes", "list notes", "find note"], &[], &[], &[Text], Read, Reach::Computer),
    w("note.add", "add text at the end of a saved note; the id is the note's number in the list of notes", &["add to note", "add to the note", "append to note"], &[], &[Id, Text], &[], Change, Reach::Computer),
    w("note.remove", "delete a saved note; the id is the note's number in the list of notes, and the file moves to the deleted folder", &["delete note", "remove note", "delete the note", "remove the note"], &[], &[Id], &[], Destroy, Reach::Computer),
    w("rules.list", "list the chat's standing rules", &["standing rules", "show standing rules", "list rules", "chat rules"], &[], &[], &[], Read, Reach::Window),
    w("rules.remove", "remove one of the chat's standing rules", &["remove rule", "remove standing rule", "delete rule", "drop rule"], &[], &[Id], &[], Change, Reach::Window),
    w("aliases.forget", "forget the phrases jazari learned", &["forget my phrases", "forget phrases", "clear phrases"], &[], &[], &[], Change, Reach::Computer),
    w("app.quit", "exit the dashboard", &["exit", "quit", "close jazari"], &[View::List], &[], &[], Read, Reach::Window),
];

/// Every action: the build commands first, in the order of `commands::SPECS`, then the others.
pub static ACTIONS: LazyLock<Vec<ActionSpec>> = LazyLock::new(|| {
    let mut all: Vec<ActionSpec> = commands::SPECS
        .iter()
        .filter(|s| s.name != "help")
        .map(|s| {
            let row = BUILD.iter().find(|r| r.name == s.name);
            ActionSpec {
                name: s.name,
                summary: s.summary,
                phrases: row.map_or(&[] as &[&str], |r| r.phrases),
                views: &[View::Build],
                slots: row.map_or(&[] as &[Slot], |r| r.slots),
                extra: row.map_or(&[] as &[Slot], |r| r.extra),
                risk: row.map_or(Risk::Read, |r| r.risk),
                reach: match s.scope {
                    Scope::Both => Reach::All,
                    Scope::Terminal => Reach::Computer,
                    Scope::Shell => Reach::Shell,
                },
                run: Run::Build,
            }
        })
        .collect();
    all.extend(OWN.iter().copied());
    all.extend(super::settings::ACTIONS.iter().copied());
    all
});

/// The row for an action name.
pub fn find(name: &str) -> Option<&'static ActionSpec> {
    ACTIONS.iter().find(|a| a.name == name)
}

/// The command line that does the same as a request: a slash command for a build row, a CLI
/// command for a session action, or a short description for a window action.
pub fn same_as(spec: &ActionSpec, args: &Args) -> String {
    let a = |k: &str| args.get(k).cloned().unwrap_or_default();
    if let Some(line) = args.get("line") {
        return line.clone();
    }
    let short = |id: &str| id.chars().take(8).collect::<String>();
    match spec.name {
        "new" => format!("/new {} {}", a("name"), a("idea")),
        "add" => format!("/add {} {}", a("name"), a("path")),
        "idea" => format!("/idea {} {}", a("product"), a("text")),
        "task" => format!("/task {} {}", a("product"), a("text")),
        "use" => format!("/use {}", a("product")),
        "job" => format!("/job {} {}", a("job"), a("product")),
        "answer" => format!("/answer {} {}", a("task"), a("text")),
        "pause" => match args.get("duration") {
            Some(t) => format!("/pause {t}"),
            None => "/pause".into(),
        },
        "mode" => format!("/mode {} {}", a("product"), a("mode")),
        "autoanswer" | "ci" => format!("/{} {} {}", spec.name, a("product"), a("switch")),
        "accept" | "ignore" | "forget" => format!("/{} {}", spec.name, a("id")),
        "close" => format!("/close {}", a("product")),
        "priority" => format!("/priority {} {}", a("task"), a("value")),
        "checks.run" => format!("/checks {}", a("task")),
        "branch.update" => format!("update the branch of #{}", a("task")),
        "supervisor.wake" => "wake the supervisor".into(),
        "service.restart" => "restart the services".into(),
        "note.save" => "jazari note".into(),
        "note.add" => format!("/notes add {} <text>", a("id")),
        "note.remove" => format!("/notes rm {}", a("id")),
        "notes.saved" => args.get("text").map_or("/notes".into(), |t| format!("/notes {t}")),
        "messages" => args.get("id").map_or("/messages".into(), |id| format!("/messages {id}")),
        "plan" => args.get("plan").map_or("/plan".into(), |p| format!("/plan {p}")),
        "tasks" | "reports" => args.get("product").map_or(format!("/{}", spec.name), |p| format!("/{} {p}", spec.name)),
        "feedback" => match args.get("product") {
            Some(p) => format!("/feedback {p} {}", a("text")),
            None => format!("/feedback {}", a("text")),
        },
        "ask" => format!("/ask {}", a("text")),
        "discuss" => {
            let about = args.get("task").map(|t| format!("#{t}")).or_else(|| args.get("product").cloned());
            let parts: Vec<String> = [about, args.get("text").cloned()].into_iter().flatten().collect();
            if parts.is_empty() { "/discuss".into() } else { format!("/discuss {}", parts.join(" ")) }
        }
        "session.message" => format!("jazari watch tell {} \"{}\"", short(&a("session")), a("text")),
        "session.wake" => format!("jazari watch tell {} \"{}\"", short(&a("session")), WAKE_TEXT),
        "session.stop" => format!("jazari watch tell {} --stop", short(&a("session"))),
        "session.interrupt" => format!("jazari watch tell {} --interrupt", short(&a("session"))),
        "session.answer" => format!("answer {}'s prompt: {}", short(&a("session")), a("reply")),
        "list.sort" => args.get("sort").map_or("sort the list by the next key".into(), |k| format!("sort the list by {k}")),
        _ if spec.run == Run::Setting => super::settings::line(spec, args),
        name if spec.run == Run::Build && spec.slots.contains(&Slot::Task) => format!("/{name} {}", a("task")),
        name if spec.run == Run::Build => format!("/{name}"),
        _ => spec.summary.to_string(),
    }
}

/// What a request does, in a few words, for the confirmation: "pause the work for 2h".
pub fn what(spec: &ActionSpec, args: &Args, session_name: &dyn Fn(&str) -> String) -> String {
    let a = |k: &str| args.get(k).cloned().unwrap_or_default();
    let session = || session_name(&a("session"));
    match spec.name {
        "new" => format!("start a new product called {}: {}", a("name"), a("idea")),
        "add" => format!("add the project in {} as {}", a("path"), a("name")),
        "idea" => format!("give {} the idea: {}", a("product"), a("text")),
        "task" => format!("queue a task for {}: {}", a("product"), a("text")),
        "use" => format!("work on {} when you name no product", a("product")),
        "job" => format!("run the {} job for {} now", a("job"), a("product")),
        "pause" => match args.get("duration") {
            Some(t) => format!("start no new task for {t}"),
            None => "start no new task until you resume".into(),
        },
        "resume" => "start tasks again".into(),
        "cancel" => format!("cancel task #{}", a("task")),
        "retry" => format!("queue task #{} again", a("task")),
        "top" => format!("move task #{} to the top of its queue", a("task")),
        "pause_task" => format!("pause task #{}: it does not start, a running worker stops, and \"resume task {}\" starts it again", a("task"), a("task")),
        "resume_task" => format!("queue task #{} again", a("task")),
        "close" => format!("close {}: it leaves the lists and its tasks stop; its repo and data stay", a("product")),
        "priority" => format!("set the priority of task #{} to {}", a("task"), a("value")),
        "checks.run" => format!("run main's checks on the branch of task #{}", a("task")),
        "branch.update" => format!("merge main into the branch of task #{}, run the checks, and move the branch if they pass", a("task")),
        "supervisor.wake" => "make the running supervisor decide again at once".into(),
        "service.restart" => "restart jazari's background services on this version".into(),
        "approve" => format!("approve the request of task #{}", a("task")),
        "deny" => format!("deny the request of task #{}", a("task")),
        "answer" => format!("answer task #{}: {}", a("task"), a("text")),
        "mode" => format!("set {} to {} mode", a("product"), a("mode")),
        "autoanswer" => format!("turn jazari's answers to routine questions {} for {}", a("switch"), a("product")),
        "ci" => format!("turn CI on GitHub {} for {}", a("switch"), a("product")),
        "session.message" => format!("send '{}' the message: {}", session(), a("text")),
        "session.wake" => format!("tell '{}' to go on with its work", session()),
        "session.stop" => format!("stop '{}' before its next tool call", session()),
        "session.interrupt" => format!("interrupt '{}' now", session()),
        "session.answer" => format!("answer the prompt of '{}': {}", session(), a("reply")),
        "list.sort" => args.get("sort").map_or("sort the list by the next key".into(), |k| format!("sort the list by {k}")),
        "rules.remove" => format!("remove the chat's standing rule {}", a("id")),
        "note.save" => "save the note as a dated file in jazari's notes".into(),
        "note.add" => format!("add the text to saved note {}", a("id")),
        "note.remove" => format!("delete saved note {}; its file moves to the deleted folder", a("id")),
        _ if args.contains_key("line") => format!("run {}", a("line")),
        _ => spec.summary.to_string(),
    }
}

/// The line that code writes under a numbered ask of the chat model: what a yes runs, made from
/// the action and its details, never from the model's question. The free text of the action shows
/// on its own line, so it is left out here. None for an action that is not in the registry and for
/// a session card, which lists its sessions itself.
pub fn runs(action: &str, args: &Args) -> Option<String> {
    let spec = find(action).filter(|s| !s.name.starts_with("session."))?;
    let args: Args = args.iter().filter(|(k, _)| !matches!(k.as_str(), "text" | "idea" | "reply")).map(|(k, v)| (k.clone(), v.clone())).collect();
    let short = |id: &str| id.chars().take(8).collect::<String>();
    let tidy = |t: String| t.trim_end().trim_end_matches(':').trim_end().to_string();
    Some(format!("   A yes runs: {} (same as {})", tidy(what(spec, &args, &short)), tidy(same_as(spec, &args))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_build_command_has_a_row_with_its_scope() {
        for s in commands::SPECS {
            let row = find(s.name).unwrap_or_else(|| panic!("no row for /{}", s.name));
            if s.name == "help" {
                assert_eq!(row.run, Run::Help);
                continue;
            }
            assert_eq!(row.run, Run::Build, "{}", s.name);
            assert!(BUILD.iter().any(|r| r.name == s.name), "/{} has phrases", s.name);
            let telegram = row.reach == Reach::All;
            assert_eq!(telegram, s.scope == Scope::Both, "{}", s.name);
        }
        for r in BUILD {
            assert!(commands::find(r.name).is_some(), "{} is a command", r.name);
        }
    }

    #[test]
    fn the_wake_and_the_restart_act_on_this_computer() {
        for name in ["supervisor.wake", "service.restart"] {
            let row = find(name).unwrap_or_else(|| panic!("no row for {name}"));
            assert_eq!((row.risk, row.reach), (Risk::Act, Reach::Computer), "{name}");
            assert!(row.slots.is_empty(), "{name} takes no argument");
        }
    }

    #[test]
    fn resume_my_last_handoff_runs_only_at_the_computer() {
        let row = find("handoff.resume").expect("a row for the handoff");
        assert_eq!((row.risk, row.reach, row.run), (Risk::Act, Reach::Computer, Run::Window));
        assert!(row.slots.is_empty() && row.extra.is_empty(), "it takes no detail");
        let place = super::super::Place { view: Some(View::List), ..Default::default() };
        let found = |text: &str, telegram: bool| {
            let allowed = |a: &ActionSpec| !telegram || a.reach == Reach::All;
            let ctx = super::super::matcher::Ctx { products: &[], sessions: &[], place: &place, allowed: &allowed, aliases: &[] };
            super::super::matcher::find(text, &ctx)
        };
        for text in ["resume my last handoff", "Resume the last handoff", "continue my last handoff"] {
            match found(text, false) {
                super::super::matcher::Match::One(s) => assert_eq!(s.action.name, "handoff.resume", "{text}"),
                other => panic!("{text:?}: {other:?}"),
            }
        }
        assert!(matches!(found("resume my last handoff", true), super::super::matcher::Match::Unreachable(_)), "Telegram can't start a session on the computer");
        // The words that already meant "start the build work again" still do.
        assert!(matches!(found("resume work", false), super::super::matcher::Match::One(s) if s.action.name == "resume"));
    }

    #[test]
    fn names_are_unique_and_every_row_has_a_phrase() {
        let mut names: Vec<&str> = ACTIONS.iter().map(|a| a.name).collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n, "a name is used twice");
        for a in ACTIONS.iter() {
            assert!(!a.phrases.is_empty(), "{} has no phrase", a.name);
        }
    }

    #[test]
    fn same_as_names_the_command_line() {
        let args = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Args>();
        assert_eq!(same_as(find("pause").unwrap(), &args(&[("duration", "2h")])), "/pause 2h");
        assert_eq!(same_as(find("cancel").unwrap(), &args(&[("task", "12")])), "/cancel 12");
        assert_eq!(same_as(find("session.stop").unwrap(), &args(&[("session", "1fe6aa00-1111")])), "jazari watch tell 1fe6aa00 --stop");
        assert_eq!(same_as(find("status").unwrap(), &args(&[])), "/status");
    }
}
