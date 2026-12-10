mod account;
mod act;
mod after_reset;
mod alerts;
mod answer;
mod answer_view;
mod app;
mod attach;
mod attention;
mod badge_art;
mod badges;
mod board;
mod build_ui;
mod build_view;
mod card;
mod cards;
mod carry;
mod channel;
mod chats;
mod clean;
mod clean_judge;
mod clean_view;
mod clipboard;
mod context;
mod control;
mod disk;
mod events;
mod focus;
mod handoff;
mod handoff_pick;
mod help_chat;
mod help_eval;
mod help_ui;
mod help_view;
mod input_bar;
mod hook;
mod install;
mod instruct;
mod jazari;
mod jsonl;
mod keys;
mod launch;
mod live;
mod model;
mod note;
mod pick_term;
mod peer;
mod pin;
mod portable;
mod presence;
mod prompt_gen;
mod pressure;
mod project;
mod prompt_view;
mod reply_view;
mod report;
mod request;
mod risk;
mod rules;
mod settings;
mod session_view;
mod settings_view;
mod share;
mod sidebar;
mod skill_check;
mod skills;
mod slash;
mod share_history;
mod share_view;
mod shot;
mod statusline;
mod store;
mod system;
mod term;
mod terminal;
mod totp;
mod transcript;
mod ui;
mod update;
mod usage;
mod usage_guard;
mod watch;
mod why;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// jazari runs an AI software team on your Claude subscription, and watches every Claude Code
/// session on this machine. `jazari` alone opens the dashboard.
#[derive(Parser)]
#[command(version, about, after_help = TOP_HELP, disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    top: Option<Top>,
}

/// The first steps after the list of `jazari --help`.
const TOP_HELP: &str = "Start here:
  jazari install   adds the hooks, then `jazari` opens the dashboard
  jazari ask       does what you ask in plain English: jazari ask \"pause the build work for 2h\"
  jazari build     opens the build shell, where a team of AI roles builds your products
  jazari handoff   saves a handoff (prompt on stdin); jazari resume starts it in a fresh session
  jazari note      saves a note with a dated title, to find days later (jazari note list)

More help: `jazari watch --help` for sessions, usage and disk, and `jazari <command> --help`.
Ask a question: `jazari ask \"how do I connect Telegram?\"` answers from jazari's docs.";

/// The most used `jazari watch` commands, after its list.
const WATCH_HELP: &str = "Start here: run `jazari` alone to open the dashboard, or `jazari watch status` for the same
sessions as text.

Most used: status, report, clean, system, tell.
To go on in a fresh session: `jazari handoff` saves a handoff and `jazari resume` starts it.
Other requests go to `jazari ask` in plain English, such as `jazari ask \"free disk space\"`.
The older commands still work for one release, and `jazari watch <command> --help` shows each one.";

/// The groups and the first steps after the list of `jazari build --help`.
const BUILD_HELP: &str = "Start here: `jazari build` opens the build shell. Type what you want in plain English there,
such as \"start a new product called notes: a private notes app\". From any terminal,
`jazari ask \"<request>\"` does the same.

Commands by group:
  Sessions:     link, note, stop, inbox, confirm, refuse, thread, totp, pin, away, lock, unlock
  Branches and the queue: checks, priority, events

The other build commands, such as `jazari build new` and `jazari build task`, still work for one
release. They are hidden from this list: ask for the same thing in plain English.
`jazari build handoff` is now `jazari handoff` and `jazari resume`.";

#[derive(Subcommand)]
enum Top {
    /// Register jazari's hooks (and status line) in ~/.claude/settings.json.
    Install {
        /// Don't install the status line; context size is then estimated from transcripts.
        #[arg(long)]
        no_statusline: bool,
        /// Only bring the hooks of an installed jazari up to date (run by `jazari update`).
        #[arg(long, hide = true)]
        refresh: bool,
        /// With --refresh: the binary `jazari update` just installed; only that binary may refresh.
        #[arg(long, hide = true, requires = "refresh")]
        exe: Option<PathBuf>,
    },
    /// Start Claude Code here with the project's prompts and skills, or your defaults.
    Claude(launch::ClaudeArgs),
    /// Watch and protect: the dashboard (alone), sessions, usage, disk, memory and risky commands.
    #[command(after_help = WATCH_HELP)]
    Watch {
        #[command(subcommand)]
        cmd: Option<Cmd>,
    },
    /// Build products with a team of AI roles on your Claude subscription.
    #[command(after_help = BUILD_HELP)]
    Build {
        #[command(subcommand)]
        cmd: Option<jazari::JazariCmd>,
    },
    /// Save a handoff prompt (stdin or --file), so a fresh session can go on with the work.
    Handoff(handoff::SaveArgs),
    /// Start a Claude Code session from a saved handoff: the newest one for this folder, or an id.
    Resume(handoff::ResumeArgs),
    /// Save a note (stdin or --file) with a dated title, then find, show or mention it days later.
    Note(note::NoteArgs),
    /// Update jazari to the latest release (or turn automatic updates on/off with --auto).
    Update(update::UpdateArgs),
    /// Remove jazari's hooks from ~/.claude/settings.json.
    Uninstall,
    /// Answer a question about jazari from its docs, or show a command's help (`jazari help watch`).
    Help {
        /// The question, or the command whose help to show. Alone: this list of commands.
        #[arg(trailing_var_arg = true)]
        words: Vec<String>,
        /// For developers: run the Help chat's eval cases with the real model (needs JAZARI_HOME).
        #[arg(long, hide = true)]
        eval: bool,
        /// With --eval: only these case ids, separated by commas.
        #[arg(long, hide = true, requires = "eval")]
        only: Option<String>,
        /// With --eval: let a model judge each answer too.
        #[arg(long, hide = true, requires = "eval")]
        judge: bool,
    },
    /// Ask jazari in plain English: an action ("pause the build work for 2h") or a question.
    Ask {
        /// The request, in your own words.
        #[arg(trailing_var_arg = true, required = true)]
        words: Vec<String>,
    },
    /// List jazari's commands, roles and jobs (--format json for tools).
    #[command(hide = true)]
    Manifest(jazari::manifest::ManifestArgs),
    /// Hook entrypoint called by Claude Code (reads hook JSON on stdin).
    #[command(hide = true)]
    Hook,
    /// Status line entrypoint called by Claude Code (reads status JSON on stdin).
    #[command(hide = true)]
    Statusline,
    /// Background disk watcher (started by the SessionStart hook), or with --hook the synchronous
    /// hook that checks the disk and risky commands before each tool call and prompt.
    #[command(hide = true)]
    Guard {
        #[arg(long)]
        hook: bool,
    },
}

impl Top {
    /// The command to run; None opens the dashboard.
    fn into_cmd(self) -> Option<Cmd> {
        match self {
            Top::Watch { cmd } => cmd,
            Top::Build { cmd } => Some(Cmd::Build(cmd)),
            Top::Claude(a) => Some(Cmd::Claude(a)),
            Top::Handoff(a) => Some(Cmd::Handoff(a)),
            Top::Resume(a) => Some(Cmd::ResumeHandoff(a)),
            Top::Note(a) => Some(Cmd::Note(a)),
            Top::Install { no_statusline, refresh, exe } => Some(Cmd::Install { no_statusline, refresh, exe }),
            Top::Uninstall => Some(Cmd::Uninstall),
            Top::Help { eval: true, only, judge, .. } => Some(Cmd::HelpEval { only, judge }),
            Top::Help { words, .. } => Some(Cmd::Help(words)),
            Top::Manifest(a) => Some(Cmd::Manifest(a)),
            Top::Ask { words } => Some(Cmd::Ask(words)),
            Top::Update(a) => Some(Cmd::Update(a)),
            Top::Hook => Some(Cmd::Hook),
            Top::Statusline => Some(Cmd::Statusline),
            Top::Guard { hook } => Some(Cmd::Guard { hook }),
        }
    }
}

/// `jazari watch …`. The top-level commands run through the same dispatch, hidden here.
#[derive(Subcommand)]
enum Cmd {
    #[command(hide = true)]
    Hook,
    #[command(hide = true)]
    Statusline,
    #[command(hide = true)]
    Install {
        #[arg(long)]
        no_statusline: bool,
        #[arg(long, hide = true)]
        refresh: bool,
        #[arg(long, hide = true, requires = "refresh")]
        exe: Option<PathBuf>,
    },
    #[command(hide = true)]
    Uninstall,
    #[command(hide = true)]
    Manifest(jazari::manifest::ManifestArgs),
    /// Show live sessions: status, current activity, context left, and usage limits.
    Status(live::StatusArgs),
    /// Summarize token usage (by day, session, skill, project, model, agent).
    Report(report::ReportArgs),
    /// Find caches, build output and Docker data that can be rebuilt, and remove them safely.
    Clean(clean::CleanArgs),
    /// Free disk space and the levels at which sessions are warned and stopped (--guard on/off).
    #[command(hide = true)]
    Disk(disk::DiskArgs),
    /// Disk, memory, swap and CPU in one reading, with what to be careful about before heavy work.
    System(system::SystemArgs),
    /// Answer permission prompts and questions from the dashboard: turn it on or off, set the wait.
    #[command(hide = true)]
    Answering {
        /// on or off (alone: show whether it is on).
        #[arg(value_parser = ["on", "off"])]
        state: Option<String>,
        /// How long a prompt waits for an answer from the dashboard, in seconds (10 to 600).
        #[arg(long)]
        wait: Option<u64>,
    },
    /// The old name of `answering` (`--on`, `--off`), and the hook that Claude Code calls.
    #[command(hide = true)]
    Answer(answer::AnswerArgs),
    /// Send a running session a message, or stop (--stop) or interrupt (--interrupt) it.
    Tell(channel::TellArgs),
    /// Index new transcript data into the usage history.
    #[command(hide = true)]
    Sync,
    /// Show or set how many days of usage history are kept (default 30).
    #[command(hide = true)]
    Retention(report::RetentionArgs),
    /// Total tokens used since jazari started counting, including days no longer kept.
    Total(report::TotalArgs),
    /// Show your rank and achievement levels, with progress to the next.
    #[command(hide = true)]
    Badges(badges::BadgesArgs),
    /// Print a LinkedIn post of today's work and your rank (--print), and write its PNG card.
    #[command(hide = true)]
    Share(share::ShareArgs),
    /// Run a read-only SQL query against the usage history.
    Sql(report::SqlArgs),
    /// Print the usage history database schema.
    #[command(hide = true)]
    Schema,
    /// Write all jazari data (day counter, history, settings) to one file, to back up or move it.
    #[command(hide = true)]
    Export {
        /// Output file (default: jazari-export-YYYY-MM-DD.json).
        file: Option<PathBuf>,
    },
    /// Merge a `jazari watch export` file into this machine's data; importing twice never double counts.
    #[command(hide = true)]
    Import {
        file: PathBuf,
        /// The file is this machine's own earlier data (a reinstall with the old transcripts still
        /// on disk): days its pre-0.4 totals already count are dropped from the day counter.
        #[arg(long)]
        restore: bool,
    },
    /// How full this session's context is, and the automatic handoff warning (--warn).
    Context(context::ContextArgs),
    /// The usage limit guard: the 5-hour and 7-day usage, and when sessions are warned (--warn) and
    /// refused work until a handoff (--block).
    #[command(hide = true)]
    UsageGuard(usage_guard::UsageGuardArgs),
    /// From inside a session: post what it is doing to jazari (--attention: it needs the user).
    Say(channel::SayArgs),
    /// Free memory by closing apps the work does not need, after you agree (on Telegram or here).
    #[command(hide = true)]
    Focus(focus::FocusArgs),
    /// Copy a session without its thinking and resume the copy, after a switch to another Claude account.
    #[command(hide = true)]
    Carry(carry::CarryArgs),
    /// Ask about or refuse risky tool calls: check a command (--check), turn it on/off, list findings.
    #[command(hide = true)]
    Risk(risk::RiskArgs),
    /// Background disk watcher (started by the SessionStart hook), or with --hook the synchronous
    /// hook that checks the disk and risky commands before each tool call and prompt.
    #[command(hide = true)]
    Guard {
        /// Hook entrypoint called by Claude Code on PreToolUse and UserPromptSubmit.
        #[arg(long)]
        hook: bool,
    },
    #[command(hide = true)]
    Update(update::UpdateArgs),
    /// Hold what jazari does on its own (interrupting or ending sessions, cleaning up, updating).
    #[command(hide = true)]
    Pause(act::PauseArgs),
    /// Turn jazari's own actions back on after `jazari watch pause`.
    #[command(hide = true)]
    Resume,
    /// What jazari did, refused or held: messages, stops, cleanups, setting changes and more.
    #[command(hide = true)]
    Actions(act::ActionsArgs),
    /// Never parsed: `jazari build …` reaches it through [`Top::Build`] only, so no `watch` spelling
    /// of a build command slips past the command check.
    #[command(skip)]
    Build(Option<jazari::JazariCmd>),
    /// Never parsed: `jazari claude` reaches it through [`Top::Claude`] only.
    #[command(skip)]
    Claude(launch::ClaudeArgs),
    /// Never parsed: `jazari handoff` reaches it through [`Top::Handoff`] only.
    #[command(skip)]
    Handoff(handoff::SaveArgs),
    /// Never parsed: `jazari resume` reaches it through [`Top::Resume`] only. (`jazari watch resume`
    /// is [`Cmd::Resume`], which turns jazari's own actions back on.)
    #[command(skip)]
    ResumeHandoff(handoff::ResumeArgs),
    /// Never parsed: `jazari note` reaches it through [`Top::Note`] only.
    #[command(skip)]
    Note(note::NoteArgs),
    /// Never parsed: `jazari ask` reaches it through [`Top::Ask`] only.
    #[command(skip)]
    Ask(Vec<String>),
    /// Never parsed: `jazari help` reaches it through [`Top::Help`] only.
    #[command(skip)]
    Help(Vec<String>),
    /// Never parsed: `jazari help --eval` reaches it through [`Top::Help`] only.
    #[command(skip)]
    HelpEval { only: Option<String>, judge: bool },
}

/// An environment setting, `JAZARI_<name>`. An empty value counts as unset.
pub fn env(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(format!("JAZARI_{name}")).filter(|v| !v.is_empty())
}

/// The folder `JAZARI_HOME` names, used instead of `~/.jazari`.
pub fn home_override() -> Option<PathBuf> {
    env("HOME").map(PathBuf::from)
}

/// Where jazari keeps its data: `~/.jazari`, or `JAZARI_HOME`. What every coding tool shares (the
/// settings, usage history, prompts and launch files) is at the top; each tool's own files are in
/// a subfolder named after it, and the build part's are in `build/`.
pub fn data_dir() -> PathBuf {
    home_override().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".jazari"))
}

/// Claude Code's own files: the hook event log, status line reports and context-warning markers.
pub fn claude_data_dir() -> PathBuf {
    data_dir().join("claude")
}

pub fn claude_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".claude")
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Whether a panic message says that printing failed because the reader of stdout went away.
fn is_closed_stdout(msg: &str) -> bool {
    msg.starts_with("failed printing to stdout") && msg.contains("Broken pipe")
}

/// Exit code for a closed stdout: 128 + SIGPIPE, as a shell reports a process that SIGPIPE ended.
const CLOSED_STDOUT_EXIT: i32 = 141;

/// `jazari ... | head` closes the pipe early: stop with no panic text, and exit 141 so a script can
/// still see that the output was cut short. The dashboard adds its own hook after this one, and
/// that hook runs first and restores the terminal before this one exits.
fn exit_quietly_on_closed_stdout() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<String>().map(String::as_str).or_else(|| info.payload().downcast_ref::<&str>().copied());
        if msg.is_some_and(is_closed_stdout) {
            std::process::exit(CLOSED_STDOUT_EXIT);
        }
        previous(info)
    }));
}

fn main() -> anyhow::Result<()> {
    exit_quietly_on_closed_stdout();
    let cmd = Cli::parse().top.and_then(Top::into_cmd);
    let quiet = matches!(cmd, Some(Cmd::Hook | Cmd::Statusline | Cmd::Context(_) | Cmd::Guard { .. }))
        || matches!(&cmd, Some(Cmd::Answer(a)) if a.hook);
    act::set_origin(match &cmd {
        None => act::Origin::Dashboard,
        Some(Cmd::Guard { hook: false }) => act::Origin::Watcher,
        Some(Cmd::Hook | Cmd::Statusline | Cmd::Guard { hook: true }) => act::Origin::Hook,
        Some(Cmd::Answer(a)) if a.hook => act::Origin::Hook,
        Some(Cmd::Context(_)) if quiet && std::env::args().any(|a| a == "--hook") => act::Origin::Hook,
        // Anything else is worked out on first use: the user's terminal or a Claude Code session.
        Some(_) => return dispatch(cmd),
    });
    dispatch(cmd)
}

fn dispatch(cmd: Option<Cmd>) -> anyhow::Result<()> {
    match cmd {
        Some(Cmd::Hook) => {
            // Never fail or print: a hook must not disturb the session.
            let _ = hook::run();
            Ok(())
        }
        Some(Cmd::Statusline) => {
            let _ = statusline::run();
            Ok(())
        }
        Some(Cmd::Install { refresh: true, exe, .. }) => {
            act::run(&act::Action::new(act::Kind::Install, "~/.claude/settings.json").detail("refresh hooks"), || install::refresh_cli(exe.as_deref()))
        }
        Some(Cmd::Install { no_statusline, refresh: false, .. }) => {
            act::run(&act::Action::new(act::Kind::Install, "~/.claude/settings.json").detail("install"), || install::install(!no_statusline))
        }
        Some(Cmd::Uninstall) => act::run(&act::Action::new(act::Kind::Install, "~/.claude/settings.json").detail("uninstall"), install::uninstall),
        Some(Cmd::Manifest(args)) => jazari::manifest::run(args),
        Some(Cmd::Sync) => report::sync_now(),
        Some(Cmd::Retention(args)) => report::retention(args),
        Some(Cmd::Total(args)) => report::total(args),
        Some(Cmd::Badges(args)) => badges::run(args),
        Some(Cmd::Share(args)) => share::run(args),
        Some(Cmd::Report(args)) => report::report(args),
        Some(Cmd::Sql(args)) => report::sql(args),
        Some(Cmd::Schema) => {
            report::schema();
            Ok(())
        }
        Some(Cmd::Status(args)) => live::status(args),
        Some(Cmd::Context(args)) => context::run(args),
        Some(Cmd::UsageGuard(args)) => usage_guard::run(args),
        Some(Cmd::Export { file }) => portable::export(file),
        Some(Cmd::Import { file, restore }) => portable::import(&file, restore),
        Some(Cmd::Disk(args)) => disk::run(args),
        Some(Cmd::System(args)) => system::run(args),
        Some(Cmd::Tell(args)) => channel::run_tell(args),
        Some(Cmd::Answer(args)) => answer::run(args),
        Some(Cmd::Answering { state, wait }) => answer::run(answering_args(state.as_deref(), wait)?),
        Some(Cmd::Say(args)) => channel::run_say(args),
        Some(Cmd::Clean(args)) => clean::run(args),
        Some(Cmd::Risk(args)) => risk::run(args),
        Some(Cmd::Focus(args)) => focus::run(args),
        Some(Cmd::Carry(args)) => carry::run(args),
        Some(Cmd::Guard { hook }) => {
            if !hook {
                return watch::run();
            }
            // Never fail or print anything but the verdict: a hook must not disturb the session, so
            // even a panic prints nothing and exits 0.
            std::panic::set_hook(Box::new(|_| {}));
            if let Ok(Some(out)) = std::panic::catch_unwind(disk::hook) {
                println!("{out}");
            }
            Ok(())
        }
        Some(Cmd::Update(args)) => update::run(args),
        Some(Cmd::Pause(args)) => act::run_pause(args),
        Some(Cmd::Resume) => act::run_resume(),
        Some(Cmd::Actions(args)) => act::run_actions(args),
        Some(Cmd::Build(cmd)) => jazari::run(cmd),
        Some(Cmd::Claude(args)) => launch::run(args),
        Some(Cmd::Handoff(args)) => handoff::save_run(args),
        Some(Cmd::ResumeHandoff(args)) => handoff::resume_run(args),
        Some(Cmd::Note(args)) => note::run(args),
        Some(Cmd::Help(words)) => help(&words),
        Some(Cmd::Ask(words)) => request::cli::run(&words),
        Some(Cmd::HelpEval { only, judge }) => help_eval::run_cli(only.as_deref(), judge),
        None => app::run(),
    }
}

/// `jazari help`: the help of the command that `words` name, such as `watch status`, or else an
/// answer to `words` as a question, from jazari's docs.
fn help(words: &[String]) -> anyhow::Result<()> {
    use clap::CommandFactory;
    let mut tree = Cli::command();
    // Built, a command's usage line names its whole path, as `jazari watch status`.
    tree.build();
    match help_target(&mut tree, words) {
        Some(cmd) => Ok(cmd.print_help()?),
        None => help_chat::run_cli(&words.join(" ")),
    }
}

/// The command that `words` name in `tree`, or None when they are a question.
fn help_target<'a>(tree: &'a mut clap::Command, words: &[String]) -> Option<&'a mut clap::Command> {
    let mut cur = tree;
    for w in words {
        cur = cur.find_subcommand_mut(w)?;
    }
    Some(cur)
}

/// `jazari watch answering [on|off] [--wait N]` as the arguments of `jazari watch answer`, which
/// keeps its flags for the hook that Claude Code calls.
fn answering_args(state: Option<&str>, wait: Option<u64>) -> anyhow::Result<answer::AnswerArgs> {
    use clap::{Args, FromArgMatches};
    let mut argv = vec!["answer".to_string()];
    argv.extend(state.map(|s| format!("--{s}")));
    argv.extend(wait.map(|w| format!("--wait={w}")));
    let matches = answer::AnswerArgs::augment_args(clap::Command::new("answer")).try_get_matches_from(argv)?;
    Ok(answer::AnswerArgs::from_arg_matches(&matches)?)
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    use clap::CommandFactory;

    fn help_of(path: &[&str]) -> String {
        let mut cmd = Cli::command();
        let mut cur = &mut cmd;
        for name in path {
            cur = cur.find_subcommand_mut(name).unwrap_or_else(|| panic!("no command {name}"));
        }
        cur.render_help().to_string()
    }

    #[test]
    fn the_top_level_help_lists_the_main_commands_first() {
        let help = help_of(&[]);
        let at = |name: &str| help.find(&format!("\n  {name} ")).unwrap_or_else(|| panic!("{name} missing:\n{help}"));
        let order: Vec<usize> = ["install", "claude", "watch", "build", "update"].iter().map(|n| at(n)).collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "main commands out of order:\n{help}");
        assert!(help.contains("Start here:"));
        for hidden in ["hook", "statusline", "guard"] {
            assert!(!help.contains(&format!("\n  {hidden} ")), "{hidden} must stay hidden");
        }
    }

    #[test]
    fn watch_and_build_help_start_with_a_start_here_line() {
        assert!(help_of(&["watch"]).contains("Start here:"));
        assert!(help_of(&["build"]).contains("Start here:"));
        let watch = help_of(&["watch"]);
        assert!(watch.find("\n  status ").unwrap() < watch.find("\n  tell ").unwrap());
    }

    #[test]
    fn every_command_of_1_0_15_still_parses() {
        let top = ["watch", "build", "claude", "install", "uninstall", "update", "hook", "statusline", "guard", "help"];
        for name in top {
            assert!(Cli::try_parse_from(["jazari", name, "--help"]).is_err_and(|e| e.kind() == clap::error::ErrorKind::DisplayHelp)
                || Cli::try_parse_from(["jazari", name]).is_ok(), "jazari {name}");
        }
        let watch = [
            "hook", "statusline", "install", "uninstall", "sync", "retention", "total", "badges", "share", "report", "sql",
            "schema", "status", "export", "import", "context", "disk", "clean", "tell", "answer", "say", "system", "focus",
            "risk", "guard", "update", "pause", "resume", "actions", "answering",
        ];
        let tree = Cli::command();
        let w = tree.find_subcommand("watch").unwrap();
        for name in watch {
            assert!(w.find_subcommand(name).is_some(), "jazari watch {name}");
        }
        let b = tree.find_subcommand("build").unwrap();
        for name in [
            "new", "products", "use", "product", "idea", "task", "run-job", "answer", "approve", "deny", "accept", "ignore",
            "status", "tasks", "limits", "report", "reports", "feedback", "prefer", "prefs", "forget", "mode", "auto-answer",
            "plan", "pause", "resume", "personas", "quality", "retro", "evals", "audit", "telegram", "bridge", "service",
            "notify", "run", "run-job", "job", "supervisor", "cancel", "retry", "top", "ask",
        ] {
            assert!(b.find_subcommand(name).is_some(), "jazari build {name}");
        }
    }

    #[test]
    fn ask_takes_the_request_and_the_hidden_commands_still_run() {
        let ask = |args: &[&str]| match Cli::try_parse_from(args).ok().and_then(|c| c.top).and_then(Top::into_cmd) {
            Some(Cmd::Ask(words)) => words,
            _ => panic!("{args:?} isn't `jazari ask`"),
        };
        assert_eq!(ask(&["jazari", "ask", "pause", "the", "work", "for", "2h"]), ["pause", "the", "work", "for", "2h"]);
        assert!(Cli::try_parse_from(["jazari", "ask"]).is_err(), "a request is needed");
        // The commands that scripts, hooks and the skill call stay in the help.
        let tree = Cli::command();
        let watch = tree.find_subcommand("watch").unwrap();
        for name in ["status", "context", "system", "clean", "say", "tell", "total", "report", "sql"] {
            assert!(!watch.find_subcommand(name).unwrap().is_hide_set(), "watch {name}");
        }
        // The others are hidden for one release, and still run.
        for (args, hidden) in [(&["jazari", "watch", "disk"][..], ("watch", "disk")), (&["jazari", "watch", "answering"][..], ("watch", "answering")), (&["jazari", "build", "status"][..], ("build", "status")), (&["jazari", "build", "pause"][..], ("build", "pause"))] {
            assert!(Cli::try_parse_from(args).is_ok(), "{args:?} still parses");
            assert!(tree.find_subcommand(hidden.0).unwrap().find_subcommand(hidden.1).unwrap().is_hide_set(), "{args:?} is hidden");
        }
    }

    #[test]
    fn the_build_help_groups_name_every_build_command() {
        let tree = Cli::command();
        let b = tree.find_subcommand("build").unwrap();
        let groups = BUILD_HELP.split("\n\n").find(|p| p.starts_with("Commands by group:")).unwrap();
        let named: Vec<&str> = groups.split(|c: char| c == ',' || c == ':' || c.is_whitespace()).collect();
        for cmd in b.get_subcommands().filter(|c| !c.is_hide_set()) {
            assert!(named.contains(&cmd.get_name()), "jazari build {} is in no group of BUILD_HELP", cmd.get_name());
        }
    }

    #[test]
    fn help_shows_a_command_or_answers_a_question() {
        let parsed = |args: &[&str]| match Cli::try_parse_from(args).ok().and_then(|c| c.top).and_then(Top::into_cmd) {
            Some(Cmd::Help(words)) => words,
            _ => panic!("{args:?} isn't `jazari help`"),
        };
        assert!(parsed(&["jazari", "help"]).is_empty());
        assert_eq!(parsed(&["jazari", "help", "how", "do", "I", "use", "--resume?"]), ["how", "do", "I", "use", "--resume?"]);
        assert_eq!(parsed(&["jazari", "help", "how do I connect Telegram?"]), ["how do I connect Telegram?"]);
        let mut tree = Cli::command();
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(help_target(&mut tree, &[]).map(|c| c.get_name().to_string()).as_deref(), Some("jazari"));
        assert_eq!(help_target(&mut tree, &words(&["watch", "status"])).map(|c| c.get_name().to_string()).as_deref(), Some("status"));
        assert!(help_target(&mut tree, &words(&["how", "do", "I", "pair"])).is_none(), "a question");
        assert!(help_target(&mut tree, &words(&["watch", "how"])).is_none());
        // The eval is hidden: only a flag at the start runs it, and a question can still say it.
        let eval = |args: &[&str]| match Cli::try_parse_from(args).ok().and_then(|c| c.top).and_then(Top::into_cmd) {
            Some(Cmd::HelpEval { only, judge }) => Some((only, judge)),
            _ => None,
        };
        assert_eq!(eval(&["jazari", "help", "--eval", "--only", "a,b", "--judge"]), Some((Some("a,b".into()), true)));
        assert_eq!(eval(&["jazari", "help", "--eval"]), Some((None, false)));
        assert_eq!(parsed(&["jazari", "help", "what", "is", "--eval"]), ["what", "is", "--eval"]);
        assert!(Cli::try_parse_from(["jazari", "help", "--judge"]).is_err(), "--judge needs --eval");
        assert!(!help_of(&["help"]).contains("--eval"), "hidden from the help");
    }

    #[test]
    fn a_closed_stdout_is_told_from_other_panics() {
        assert!(is_closed_stdout("failed printing to stdout: Broken pipe (os error 32)"));
        assert!(!is_closed_stdout("failed printing to stdout: No space left on device (os error 28)"));
        assert!(!is_closed_stdout("index out of bounds"));
    }

    #[test]
    fn a_closed_stdout_exits_with_the_sigpipe_code() {
        assert_eq!(CLOSED_STDOUT_EXIT, 128 + 13);
    }

    /// The docs that sessions and people read, with every command line in them checked.
    const DOCS: [(&str, &str); 16] = [
        ("assets/SKILL.md", include_str!("../assets/SKILL.md")),
        ("assets/JAZARI.md", include_str!("../assets/JAZARI.md")),
        ("assets/COORDINATION.md", include_str!("../assets/COORDINATION.md")),
        ("assets/OUTPUT-HYGIENE.md", include_str!("../assets/OUTPUT-HYGIENE.md")),
        ("assets/PROMPT-GENERATOR.md", include_str!("../assets/PROMPT-GENERATOR.md")),
        ("assets/SKILL-GENERATOR.md", include_str!("../assets/SKILL-GENERATOR.md")),
        ("docs/watch.md", include_str!("../docs/watch.md")),
        ("docs/guards.md", include_str!("../docs/guards.md")),
        ("docs/build.md", include_str!("../docs/build.md")),
        ("docs/telegram.md", include_str!("../docs/telegram.md")),
        ("docs/skills.md", include_str!("../docs/skills.md")),
        ("docs/usage-history.md", include_str!("../docs/usage-history.md")),
        ("docs/badges.md", include_str!("../docs/badges.md")),
        ("docs/how-it-works.md", include_str!("../docs/how-it-works.md")),
        ("docs/development.md", include_str!("../docs/development.md")),
        ("README.md", include_str!("../README.md")),
    ];

    /// A command line as the shell splits it: quotes group words, and a heredoc, a pipe or a
    /// comment ends the command.
    fn words(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        let mut started = false;
        for c in line.chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), c) => cur.push(c),
                (None, '"' | '\'') => {
                    quote = Some(c);
                    started = true;
                }
                (None, c) if c.is_whitespace() => {
                    if started || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                    started = false;
                }
                (None, c) => cur.push(c),
            }
        }
        if started || !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    /// Every `jazari …` command line in the docs: in code blocks and in inline code, with the
    /// installed path written as `jazari`. Lines with a placeholder list (`a|b`, `…`, `[…]`) are
    /// left out; `<name>` placeholders become a plain value.
    fn commands() -> Vec<(String, String)> {
        let mut found = Vec::new();
        for (file, text) in DOCS {
            let mut in_code = false;
            for raw in text.lines() {
                if raw.trim_start().starts_with("```") {
                    in_code = !in_code;
                    continue;
                }
                let line = raw.replace("\"{{JAZARI_EXE}}\"", "jazari");
                let mut spans: Vec<String> = if in_code {
                    vec![line.trim().to_string()]
                } else {
                    line.split('`').enumerate().filter(|(i, _)| i % 2 == 1).map(|(_, s)| s.to_string()).collect()
                };
                // A picture of the dashboard, not a command.
                spans.retain(|s| !s.contains('·') && !s.contains("   "));
                for span in spans {
                    let span = span.trim();
                    if !span.starts_with("jazari ") {
                        continue;
                    }
                    let mut cmd = span.to_string();
                    for end in [" #", "<<", " | ", " && ", "; ", " > "] {
                        if let Some(i) = cmd.find(end) {
                            cmd.truncate(i);
                        }
                    }
                    if cmd.contains(['|', '…', '[', '{', '(']) || cmd.contains("...") {
                        continue;
                    }
                    let mut plain = String::new();
                    let mut in_angle = false;
                    for c in cmd.chars() {
                        match c {
                            '<' => in_angle = true,
                            '>' if in_angle => {
                                in_angle = false;
                                plain.push('1');
                            }
                            _ if in_angle => {}
                            c => plain.push(c),
                        }
                    }
                    found.push((file.to_string(), plain.trim().to_string()));
                }
            }
        }
        found
    }

    #[test]
    fn every_command_line_in_the_docs_parses() {
        let found = commands();
        assert!(found.len() > 50, "the docs hold many commands, found {}", found.len());
        let failures: Vec<String> = found
            .iter()
            .filter_map(|(file, line)| match Cli::try_parse_from(words(line)) {
                Ok(_) => None,
                // Help, or a command named in prose without its arguments: the command itself exists.
                Err(e)
                    if matches!(
                        e.kind(),
                        clap::error::ErrorKind::DisplayHelp
                            | clap::error::ErrorKind::DisplayVersion
                            | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                            | clap::error::ErrorKind::MissingRequiredArgument
                    ) =>
                {
                    None
                }
                Err(e) => Some(format!("{file}: `{line}`: {}", e.to_string().lines().next().unwrap_or(""))),
            })
            .collect();
        assert!(failures.is_empty(), "{} doc command lines don't parse:\n{}", failures.len(), failures.join("\n"));
        assert!(found.iter().any(|(_, l)| l.starts_with("jazari handoff")) && found.iter().any(|(_, l)| l.starts_with("jazari resume")), "the handoff lines are checked");
    }

    #[test]
    fn build_commands_are_reachable_only_through_build() {
        assert!(Cli::try_parse_from(["jazari", "build", "handoff", "--close"]).is_ok());
        assert!(Cli::try_parse_from(["jazari", "watch", "jazari", "handoff", "--close"]).is_err());
        assert!(Cli::try_parse_from(["jazari", "watch", "build", "tasks"]).is_err());
        assert!(Cli::try_parse_from(["jazari", "watch", "handoff"]).is_err(), "handoff is not a watch command");
    }

    #[test]
    fn handoff_and_resume_are_top_level_commands_and_the_old_name_is_hidden() {
        for line in ["jazari handoff", "jazari handoff --file note.md --task 3", "jazari handoff --open --keep", "jazari resume", "jazari resume 20261123-090507-ab12cd34 --no-pick", "jazari resume --list --all"] {
            Cli::try_parse_from(words(line)).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
        assert!(matches!(Cli::try_parse_from(["jazari", "resume"]).unwrap().top.and_then(Top::into_cmd), Some(Cmd::ResumeHandoff(_))), "the top-level resume starts a handoff");
        assert!(matches!(Cli::try_parse_from(["jazari", "watch", "resume"]).unwrap().top.and_then(Top::into_cmd), Some(Cmd::Resume)), "`watch resume` is still the unpause");
        // The old spelling still saves, lists and resumes, and stays out of the build list.
        for line in ["jazari build handoff --no-launch", "jazari build handoff list", "jazari build handoff resume 1 --no-pick", "jazari build handoff --keep"] {
            Cli::try_parse_from(words(line)).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
        let tree = Cli::command();
        assert!(tree.find_subcommand("build").unwrap().find_subcommand("handoff").unwrap().is_hide_set());
        for name in ["handoff", "resume"] {
            assert!(!tree.find_subcommand(name).unwrap().is_hide_set(), "{name} shows in `jazari --help`");
        }
    }

    #[test]
    fn old_command_names_still_parse_and_the_new_ones_take_their_place() {
        let ok = |line: &str| Cli::try_parse_from(words(line)).unwrap_or_else(|e| panic!("{line}: {e}"));
        let build = |line: &str| match ok(line).top {
            Some(Top::Build { cmd: Some(c) }) => c,
            _ => panic!("{line} is not a build command"),
        };
        for line in ["jazari build run --once", "jazari build supervisor --once"] {
            assert!(matches!(build(line), jazari::JazariCmd::Supervisor { once: true, .. }), "{line}");
        }
        for line in ["jazari build run-job red-team", "jazari build job red-team"] {
            assert!(matches!(build(line), jazari::JazariCmd::Job { .. }), "{line}");
        }
        for line in ["jazari build autoanswer off", "jazari build auto-answer shop off"] {
            assert!(matches!(build(line), jazari::JazariCmd::AutoAnswer { .. }), "{line}");
        }
        assert!(matches!(build("jazari build pause --for 2h"), jazari::JazariCmd::Pause { for_: Some(_), duration: None, .. }));
        assert!(matches!(build("jazari build pause 2h"), jazari::JazariCmd::Pause { duration: Some(_), for_: None, .. }));
        assert!(matches!(build("jazari build idea Add gift cards"), jazari::JazariCmd::Idea { product: None, .. }));
        assert!(matches!(build("jazari build ask why did 40 fail?"), jazari::JazariCmd::Ask { .. }));
        assert!(matches!(build("jazari build cancel 12"), jazari::JazariCmd::Cancel { task: 12, .. }));
        assert!(matches!(build("jazari build status --format json"), jazari::JazariCmd::Status { format: act::Format::Json }));
        for line in ["jazari watch answer --on", "jazari watch answer --hook", "jazari watch answering on", "jazari watch answering"] {
            ok(line);
        }
        assert!(Cli::try_parse_from(words("jazari watch answering maybe")).is_err());
        assert!(!help_of(&["watch"]).contains("\n  answer "), "the old name is hidden");
        assert!(!help_of(&["build"]).contains("\n  run "), "the old name is hidden");
    }

    #[test]
    fn answering_on_or_off_becomes_the_flags_of_answer() {
        assert!(answering_args(Some("on"), Some(30)).is_ok());
        assert!(answering_args(Some("off"), None).is_ok());
        assert!(answering_args(None, Some(5)).is_err(), "the wait has the same range as before");
    }

    #[test]
    fn a_mistyped_command_gets_a_suggestion() {
        let e = Cli::try_parse_from(["jazari", "build", "statu"]).err().expect("an error");
        assert!(e.to_string().contains("status"), "{e}");
    }

    #[test]
    fn every_build_argument_has_help_text() {
        let tree = Cli::command();
        let b = tree.find_subcommand("build").unwrap();
        for cmd in b.get_subcommands().filter(|c| !c.is_hide_set()) {
            for arg in cmd.get_arguments().filter(|a| !a.is_hide_set() && a.get_id() != "help") {
                assert!(arg.get_help().is_some(), "jazari build {} <{}> has no help", cmd.get_name(), arg.get_id());
            }
        }
    }

    #[test]
    fn the_next_steps_after_install_parse() {
        let lines: Vec<&str> = install::NEXT_STEPS.lines().skip(1).map(|l| l.trim().split("   ").next().unwrap()).collect();
        assert_eq!(lines.len(), 3);
        for line in lines {
            let line = line.replace("<name>", "notes");
            Cli::try_parse_from(words(&line)).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }

    #[test]
    fn words_follow_shell_quoting() {
        assert_eq!(words(r#"jazari watch say "two words" 'and three here'"#), vec!["jazari", "watch", "say", "two words", "and three here"]);
        assert_eq!(words("jazari watch say \"\""), vec!["jazari", "watch", "say", ""]);
    }
}
