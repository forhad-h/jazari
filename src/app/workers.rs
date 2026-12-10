//! The workers of `jazari build supervisor` as dashboard sessions.
//!
//! A worker is headless `claude -p` in a product's container, so it sends no hooks and its
//! transcript stays in the container. The supervisor saves each run's output on the host instead,
//! as `<product>/task-<id>-<session>.jsonl` under [`logs_dir`], in the transcript format (see
//! `jazari::worker::RunLog`). Here each file becomes a session: the file is its transcript, and
//! jazari's task store gives the task's role and title and says whether the task runs, waits for
//! the founder, or is over. A thread reads both and reports through a channel that `tick()` reads.
//!
//! The session list shows a product's runs as one team row ([`teams`]), which stays while the
//! product is in the store. The runs stay sessions of their own, so the row can show the run that
//! works now and `x` can stop it.

use crate::jazari::asks::Kind;
use crate::jazari::dashboard::{Db, TaskRow};
use crate::model::{Origin, Role, Session, Status, Team, TeamTask, Worker};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The folder of the workers' run logs, one subfolder per product.
pub fn logs_dir() -> PathBuf {
    crate::jazari::dir().join("sessions")
}

/// A run's log file.
pub fn log_file(logs: &Path, product: &str, task: i64, session: &str) -> PathBuf {
    logs.join(product).join(format!("task-{task}-{session}.jsonl"))
}

/// The file that asks the run of a task to stop. It holds the run's session id, so it can't stop a
/// later run of the same task.
pub fn stop_file(logs: &Path, product: &str, task: i64) -> PathBuf {
    logs.join(product).join(format!("task-{task}.stop"))
}

/// The container a product's workers run in.
fn container(product: &str) -> String {
    format!("jazari-{product}")
}

/// Runs older than this are not listed.
const SHOW_SECS: f64 = 7.0 * 86_400.0;
/// How often the thread reads the logs and the store.
const READ_EVERY: Duration = Duration::from_secs(2);
/// A run whose log hasn't changed for this long is over, whatever the store says. It is the
/// supervisor's time limit for a run, plus a minute.
const RUN_SECS: f64 = 46.0 * 60.0;

/// One run's log.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub session: String,
    pub path: PathBuf,
    pub product: String,
    pub task: i64,
    /// Unix time the log last changed.
    pub modified: f64,
}

/// What the thread found: the runs, the tasks they ran, and the products with all their tasks.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub runs: Vec<Run>,
    /// The tasks of the runs, by id.
    pub tasks: HashMap<i64, TaskRow>,
    /// The products in jazari's store.
    pub products: Vec<String>,
    /// Every task in jazari's store.
    pub work: Vec<TaskRow>,
}

/// `task-7-<session>.jsonl` → `(7, session)`.
fn parse_name(name: &str) -> Option<(i64, String)> {
    let (task, session) = name.strip_suffix(".jsonl")?.strip_prefix("task-")?.split_once('-')?;
    Some((task.parse().ok()?, session.to_string())).filter(|(_, s)| !s.is_empty())
}

fn unix(t: SystemTime) -> f64 {
    t.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The run logs under `logs` that changed after `since`.
pub fn scan(logs: &Path, since: f64) -> Vec<Run> {
    let mut runs = Vec::new();
    let Ok(products) = std::fs::read_dir(logs) else { return runs };
    for product in products.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        let name = product.file_name().to_string_lossy().into_owned();
        let Ok(files) = std::fs::read_dir(product.path()) else { continue };
        for f in files.flatten() {
            let Some((task, session)) = parse_name(&f.file_name().to_string_lossy()) else { continue };
            let modified = f.metadata().and_then(|m| m.modified()).map_or(0.0, unix);
            if modified >= since {
                runs.push(Run { session, path: f.path(), product: name.clone(), task, modified });
            }
        }
    }
    runs
}

/// Reads the run logs and jazari's store on its own thread. The store is opened only when it
/// exists, so reading it creates nothing.
pub struct Watch {
    rx: Receiver<Found>,
}

impl Watch {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || watch(tx));
        Watch { rx }
    }

    /// The newest reading, if one came since the last call.
    pub fn poll(&mut self) -> Option<Found> {
        self.rx.try_iter().last()
    }
}

fn watch(tx: Sender<Found>) {
    let mut db: Option<Db> = None;
    loop {
        let now = crate::now();
        let runs = scan(&logs_dir(), now - SHOW_SECS);
        if db.is_none() && Db::exists() {
            db = Db::open().ok();
        }
        if let Some(found) = found(runs, db.as_ref().map(Db::work))
            && tx.send(found).is_err()
        {
            return;
        }
        std::thread::sleep(READ_EVERY);
    }
}

/// The runs, the products and their tasks, from one reading. `work` is None when the store wasn't
/// read. A failed read of the store gives None, so the dashboard keeps its last good reading: with
/// no tasks, every worker would show as ended and every team would be gone until the next reading.
fn found(runs: Vec<Run>, work: Option<anyhow::Result<(Vec<String>, Vec<TaskRow>)>>) -> Option<Found> {
    let (products, work) = work.unwrap_or(Ok(Default::default())).ok()?;
    let tasks = work.iter().filter(|t| runs.iter().any(|r| r.task == t.id)).map(|t| (t.id, t.clone())).collect();
    Some(Found { runs, tasks, products, work })
}

/// Adds the runs to `sessions` and sets each one's status from its task. Only a task's latest run
/// can be working or waiting; its earlier runs are over. A run is working only when its log
/// changed after the task last started: before a new run of the task writes its first line, the
/// latest log is still the one of the run before.
pub fn apply(sessions: &mut HashMap<String, Session>, found: &Found, now: f64) {
    let mut latest: HashMap<i64, f64> = HashMap::new();
    for r in &found.runs {
        let t = latest.entry(r.task).or_insert(r.modified);
        *t = t.max(r.modified);
    }
    for r in &found.runs {
        let task = found.tasks.get(&r.task);
        let s = sessions.entry(r.session.clone()).or_insert_with(|| {
            let mut s = Session::new(&r.session, r.modified);
            s.transcript_path = Some(r.path.clone());
            s.cwd = format!("/work/task-{}", r.task);
            s
        });
        s.origin = Origin::Worker(Worker {
            product: r.product.clone(),
            task: r.task,
            role: task.map(|t| t.role.clone()).unwrap_or_default(),
            title: task.map(|t| t.title.clone()).unwrap_or_default(),
        });
        s.last_event = s.last_event.max(r.modified);
        let newest = latest.get(&r.task) == Some(&r.modified);
        let wait = task.and_then(TaskRow::wait).filter(|_| newest);
        let (status, detail) = match (task, &wait) {
            (Some(t), _) if newest && t.status == "running" && r.modified >= t.updated && now - r.modified < RUN_SECS => {
                // The run is over once its result is in; the supervisor then checks the work.
                let detail = if s.stats.turn_ended_at.is_some() { "run finished; jazari checks the work" } else { "working on the task" };
                (Status::Active, detail.to_string())
            }
            // A task that waits for other work needs nothing from the founder: its run is over.
            (Some(_), Some(w)) => match w.kind {
                Kind::Approval => (Status::Approve, w.line.clone()),
                Kind::Dependency => (Status::Ended, w.line.clone()),
                Kind::Question | Kind::FounderFile => (Status::Question, w.line.clone()),
            },
            (Some(t), None) => (Status::Ended, format!("task {}", t.status)),
            (None, _) => (Status::Ended, "task not in jazari's store".to_string()),
        };
        // An old run counts as ended when its log last changed, so it hides like any ended session.
        s.set_status(status, if status == Status::Ended { r.modified.min(now) } else { now });
        s.detail = detail;
    }
}

/// The id of a product's team row.
pub fn team_id(product: &str) -> String {
    format!("team:{product}")
}

/// One row per product for the session list, which stands for all of the product's workers. A
/// product in the store has its row even when none of its workers ran lately, and the row never
/// ends: it shows a task that waits for the founder first, else ACTIVE while any worker works,
/// else IDLE. `sessions` holds the runs after [`apply`].
pub fn teams(sessions: &HashMap<String, Session>, found: &Found) -> Vec<Session> {
    let mut products = found.products.clone();
    for r in &found.runs {
        if !products.contains(&r.product) {
            products.push(r.product.clone());
        }
    }
    products.iter().map(|p| team(sessions, found, p)).collect()
}

fn team(sessions: &HashMap<String, Session>, found: &Found, product: &str) -> Session {
    let mut runs: Vec<&Session> = found.runs.iter().filter(|r| r.product == product).filter_map(|r| sessions.get(&r.session)).collect();
    runs.sort_by(|a, b| b.last_event.total_cmp(&a.last_event).then_with(|| a.id.cmp(&b.id)));
    let working: Vec<&Session> = runs.iter().copied().filter(|s| s.status == Status::Active).collect();
    let lead = working.first().or_else(|| runs.iter().find(|s| s.status.needs_user())).copied();
    let tasks: Vec<&TaskRow> = found.work.iter().filter(|t| t.product == product).collect();

    // The working roles first, then the others by their latest task.
    let mut roles: Vec<Role> = Vec::new();
    for w in working.iter().filter_map(|s| s.worker()) {
        if !roles.iter().any(|r| r.name == w.role) {
            let task = found.tasks.get(&w.task).map_or_else(|| TeamTask { id: w.task, role: w.role.clone(), title: w.title.clone(), status: "running".into(), ..Default::default() }, team_task);
            roles.push(Role { name: w.role.clone(), active: true, task: Some(task) });
        }
    }
    let mut ran: Vec<&TaskRow> = tasks.iter().copied().filter(|t| t.status != "queued" && !t.role.is_empty()).collect();
    ran.sort_by(|a, b| b.updated.total_cmp(&a.updated).then(b.id.cmp(&a.id)));
    for t in ran {
        if !roles.iter().any(|r| r.name == t.role) {
            roles.push(Role { name: t.role.clone(), active: false, task: Some(team_task(t)) });
        }
    }
    let of = |status: &str| tasks.iter().filter(|t| t.status == status).map(|t| team_task(t)).collect::<Vec<_>>();
    let team = Team { product: product.to_string(), lead: lead.map(|s| s.id.clone()), roles, queued: of("queued"), blocked: of("blocked") };

    let (status, detail) = if let Some(t) = tasks.iter().find(|t| t.needs_founder()) {
        let status = if t.approval.is_some() { Status::Approve } else { Status::Question };
        (status, format!("#{} {}", t.id, team_task(t).note))
    } else if let Some(r) = team.roles.iter().find(|r| r.active) {
        let task = r.task.as_ref().map(|t| format!(" on #{} {}", t.id, t.title)).unwrap_or_default();
        (Status::Active, format!("{} works{task}", crate::model::role_name(&r.name)))
    } else {
        let mut parts = vec!["no worker runs now".to_string()];
        // A task that waits for other work says what it waits for, so it never looks stuck.
        parts.extend(tasks.iter().filter_map(|t| t.wait().filter(|w| w.kind == Kind::Dependency).map(|w| format!("#{} {}", t.id, w.line))));
        match (team.queued.len(), team.blocked.len()) {
            (0, 0) => parts.push("nothing queued".into()),
            (q, b) => parts.extend([(q, "queued"), (b, "blocked")].into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}"))),
        }
        (Status::Idle, parts.join(" · "))
    };
    // The row takes the lead run's context, time, tokens and history.
    let mut s = lead.cloned().unwrap_or_else(|| Session::new("", 0.0));
    // With no lead run, the conversation still shows the newest run's prompts and replies. Its
    // context, time and tokens stay empty, because no run works now.
    if lead.is_none()
        && let Some(newest) = runs.first()
    {
        s.stats.timeline = newest.stats.timeline.clone();
    }
    s.id = team_id(product);
    s.origin = Origin::Team(team);
    s.status = status;
    s.detail = detail;
    s
}

/// A task as the team row lists it. The note of a blocked task is the line of what it waits for
/// (the question it asks, the approval, or the other work), never the first words of a report.
fn team_task(t: &TaskRow) -> TeamTask {
    let note = match (t.status.as_str(), t.wait()) {
        ("blocked", Some(w)) => w.line,
        ("blocked", None) => Some(t.summary.lines().next().unwrap_or_default().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "blocked".into()),
        _ => String::new(),
    };
    TeamTask { id: t.id, role: t.role.clone(), title: t.title.clone(), status: t.status.clone(), note, waits: t.needs_founder() }
}

/// Why `x` can't stop the worker `s` now, or None when it can. `stopping` says that a stop is
/// already in progress. A worker can be stopped only while Claude works on its task: after the
/// run's result, the restart would end jazari's checks of the work, and nothing would stop the run.
pub fn stop_refusal(s: &Session, stopping: bool) -> Option<String> {
    if stopping {
        Some("a worker is being stopped; wait until that stop ends ".to_string())
    } else if s.status != Status::Active {
        Some(format!("{} isn't running: answer it with /answer, or /deny it on jazari build ", s.name()))
    } else if s.stats.turn_ended_at.is_some() {
        Some(format!("{}'s run has finished, and jazari checks its work now. That can't be stopped ", s.name()))
    } else {
        None
    }
}

/// Whether the run log at `path` has the run's result, so the run is over.
fn finished(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| {
        text.lines().any(|l| serde_json::from_str::<serde_json::Value>(l).is_ok_and(|v| v["type"] == "result"))
    })
}

/// How long [`stop`] waits for the supervisor to see the stop request after the restart.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// Stops a worker's run: asks for the stop in `logs`, then restarts the product's container with
/// `restart`, which ends the run at once. The run then ends as a question to the founder, so
/// jazari doesn't try the task again on its own. `log` is the run's log. A run whose result is in
/// the log is over, so it is not stopped. The stop succeeds only when the supervisor removes the
/// request within `wait`. If the request is still there, the run had ended before the restart: the
/// request is removed, and the error says so.
pub fn stop(logs: &Path, w: &Worker, session: &str, log: &Path, restart: &dyn Fn(&str) -> anyhow::Result<()>, wait: Duration) -> anyhow::Result<()> {
    anyhow::ensure!(!finished(log), "its run has already finished");
    let file = stop_file(logs, &w.product, w.task);
    std::fs::create_dir_all(file.parent().unwrap_or(logs))?;
    std::fs::write(&file, session)?;
    restart(&container(&w.product)).inspect_err(|_| {
        let _ = std::fs::remove_file(&file);
    })?;
    let until = std::time::Instant::now() + wait;
    while file.exists() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    if file.exists() {
        let _ = std::fs::remove_file(&file);
        anyhow::bail!("its run had already ended when the container restarted. The restart can make jazari's checks of the work fail");
    }
    Ok(())
}

/// Restarts a container, as the supervisor does between tasks.
pub fn docker_restart(name: &str) -> anyhow::Result<()> {
    let out = std::process::Command::new("docker")
        .args(["restart", "--time", "2", name])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(crate::jazari::sandbox::docker_error)?;
    anyhow::ensure!(out.status.success(), "couldn't restart the container {name}: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jazari-workers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn task(id: i64, status: &str) -> TaskRow {
        TaskRow {
            id,
            product: "shop".into(),
            role: "backend engineer".into(),
            title: "Add rate limiting".into(),
            status: status.into(),
            summary: String::new(),
            brief: String::new(),
            branch: None,
            question: None,
            approval: None,
            answered_by: None,
            answered: None,
            updated: 0.0,
            kind: "work".into(),
            round: 0,
            attempts: 0,
            model_why: None,
        }
    }

    fn run(session: &str, task: i64, modified: f64) -> Run {
        Run { session: session.into(), path: PathBuf::from(format!("/x/task-{task}-{session}.jsonl")), product: "shop".into(), task, modified }
    }

    #[test]
    fn run_logs_are_found_by_name() {
        let logs = scratch("scan");
        std::fs::create_dir_all(logs.join("shop")).unwrap();
        for name in ["task-7-0a1b-2c3d.jsonl", "task-7.stop", "task-x-1.jsonl", "notes.jsonl", "task-8-.jsonl"] {
            std::fs::write(logs.join("shop").join(name), "").unwrap();
        }
        let runs = scan(&logs, 0.0);
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].product.as_str(), runs[0].task, runs[0].session.as_str()), ("shop", 7, "0a1b-2c3d"));
        assert_eq!(runs[0].path, log_file(&logs, "shop", 7, "0a1b-2c3d"));
        assert!(scan(&logs, crate::now() + 60.0).is_empty(), "old runs are left out");
        assert!(scan(&logs.join("missing"), 0.0).is_empty());
        let _ = std::fs::remove_dir_all(&logs);
    }

    #[test]
    fn a_run_takes_its_status_from_its_task() {
        let now = 10_000.0;
        let mut asking = task(8, "blocked");
        asking.question = Some("Which SMS provider?\n1. Twilio: paid".into());
        let mut approving = task(9, "blocked");
        approving.approval = Some("deploy: Deploy v1".into());
        let found = Found {
            runs: vec![run("a", 7, now - 5.0), run("old", 7, now - 900.0), run("b", 8, now - 60.0), run("c", 9, now - 60.0), run("d", 10, now - 60.0), run("e", 11, now - 4000.0)],
            tasks: [task(7, "running"), asking, approving, task(10, "done"), task(11, "running")].into_iter().map(|t| (t.id, t)).collect(),
            ..Default::default()
        };
        let mut sessions = HashMap::new();
        apply(&mut sessions, &found, now);
        let status = |id: &str| sessions[id].status;
        assert_eq!(status("a"), Status::Active);
        assert_eq!(status("old"), Status::Ended, "only the latest run of a task works");
        assert_eq!(sessions["old"].status_since, now - 900.0);
        assert_eq!((status("b"), sessions["b"].detail.as_str()), (Status::Question, "asks: Which SMS provider?"));
        assert_eq!(status("c"), Status::Approve);
        assert_eq!((status("d"), sessions["d"].detail.as_str()), (Status::Ended, "task done"));
        assert_eq!(status("e"), Status::Ended, "a run whose log stopped long ago is over");
        // Task 12 runs again, but its new run hasn't written its log yet.
        let mut again = task(12, "running");
        again.updated = now - 30.0;
        let found2 = Found { runs: vec![run("before", 12, now - 300.0)], tasks: [(12, again)].into_iter().collect(), ..Default::default() };
        let mut later = HashMap::new();
        apply(&mut later, &found2, now);
        assert_eq!(later["before"].status, Status::Ended, "the run before the task started again doesn't work");
        assert!(stop_refusal(&later["before"], false).is_some(), "so x can't stop the new run through it");
        let a = &sessions["a"];
        assert_eq!((a.project(), a.name()), ("shop".to_string(), "#7 Add rate limiting".to_string()));
        assert_eq!((crate::model::Group::of(a), a.worker().map(|w| w.role.as_str())), (crate::model::Group::Jazari, Some("backend engineer")));
        assert_eq!(a.transcript_path.as_deref(), Some(Path::new("/x/task-7-a.jsonl")));
        // A manual session is never touched.
        let mut mine = Session::new("mine", 0.0);
        mine.set_status(Status::Idle, 0.0);
        sessions.insert("mine".into(), mine);
        apply(&mut sessions, &found, now);
        assert_eq!((sessions["mine"].origin.clone(), sessions["mine"].status), (Origin::You, Status::Idle));
    }

    #[test]
    fn a_failed_reading_of_the_store_keeps_the_last_one() {
        let runs = vec![run("a", 7, 1.0)];
        let read = found(runs.clone(), Some(Ok((vec!["shop".into()], vec![task(7, "running"), task(8, "done")])))).unwrap();
        assert_eq!(read.tasks.keys().collect::<Vec<_>>(), [&7], "only the tasks of the runs are kept by id");
        assert_eq!((read.products, read.work.len()), (vec!["shop".to_string()], 2), "the team rows get every task");
        assert!(found(runs.clone(), Some(Err(anyhow::anyhow!("database is locked")))).is_none(), "a failed reading is not sent");
        assert!(found(runs, None).is_some_and(|f| f.tasks.is_empty()), "with no store, the runs show without tasks");
    }

    /// A task of `role` in the product `shop`, last changed at `updated`.
    fn task_of(id: i64, role: &str, status: &str, updated: f64) -> TaskRow {
        TaskRow { role: role.into(), title: format!("task {id}"), updated, ..task(id, status) }
    }

    fn team_of(teams: &[Session]) -> &crate::model::Team {
        teams[0].team().expect("a team row")
    }

    #[test]
    fn a_team_row_shows_with_no_recent_run_and_never_ends() {
        let now = 10_000.0;
        let mut blocked = task_of(5, "tester", "blocked", 30.0);
        blocked.summary = "needs task 3 merged\nmore".into();
        let found = Found {
            runs: vec![run("old", 3, now - 5000.0)],
            tasks: [(3, task_of(3, "backend engineer", "done", 40.0))].into_iter().collect(),
            products: vec!["shop".into()],
            work: vec![blocked, task_of(4, "", "queued", 50.0), task_of(3, "backend engineer", "done", 40.0), task_of(2, "tester", "done", 20.0)],
        };
        let mut sessions = HashMap::new();
        apply(&mut sessions, &found, now);
        assert_eq!(sessions["old"].status, Status::Ended, "the run itself is over");
        let teams = teams(&sessions, &found);
        assert_eq!(teams.len(), 1, "one row per product, not per run");
        let row = &teams[0];
        assert_eq!((row.id.as_str(), row.name(), row.project(), row.status), ("team:shop", "shop team".to_string(), "shop".to_string(), Status::Idle));
        assert_eq!(crate::model::Group::of(row), crate::model::Group::Jazari);
        assert_eq!(row.detail, "no worker runs now · 1 queued · 1 blocked");
        let t = team_of(&teams);
        assert_eq!(t.lead, None);
        let roles: Vec<(&str, bool, i64)> = t.roles.iter().map(|r| (r.name.as_str(), r.active, r.task.as_ref().unwrap().id)).collect();
        assert_eq!(roles, [("backend engineer", false, 3), ("tester", false, 5)], "each role with its latest task, newest first");
        assert_eq!(t.queued.iter().map(|q| q.id).collect::<Vec<_>>(), [4]);
        assert_eq!((t.blocked[0].id, t.blocked[0].note.as_str(), t.blocked[0].waits), (5, "needs task 3 merged", false));

        // A product with no task and no run still has its row.
        let bare = Found { products: vec!["shop".into(), "blog".into()], ..Default::default() };
        let rows = super::teams(&HashMap::new(), &bare);
        assert_eq!(rows.iter().map(|s| (s.id.as_str(), s.status, s.detail.as_str())).collect::<Vec<_>>(), [
            ("team:shop", Status::Idle, "no worker runs now · nothing queued"),
            ("team:blog", Status::Idle, "no worker runs now · nothing queued"),
        ]);
        assert!(super::teams(&HashMap::new(), &Found::default()).is_empty(), "no product, no row");
    }

    #[test]
    fn a_team_row_shows_the_question_not_a_report_and_a_task_that_waits_for_other_work_is_not_counted() {
        let now = 10_000.0;
        let mut dep = task_of(259, "tester", "blocked", 30.0);
        dep.question = Some("I made no changes, because M1 tasks 3, 5 and 7 are not on main yet.".into());
        let found = Found { runs: vec![run("r", 259, now - 50.0)], tasks: [(259, dep.clone())].into_iter().collect(), products: vec!["shop".into()], work: vec![dep.clone()] };
        let mut sessions = HashMap::new();
        apply(&mut sessions, &found, now);
        assert_eq!((sessions["r"].status, sessions["r"].detail.as_str()), (Status::Ended, "waiting for other work: M1 tasks 3, 5 and 7 are not on main yet"));
        let row = &teams(&sessions, &found)[0];
        assert_eq!(row.status, Status::Idle, "nothing waits for the founder");
        assert_eq!(row.detail, "no worker runs now · #259 waiting for other work: M1 tasks 3, 5 and 7 are not on main yet · 1 blocked");
        assert!(team_of(std::slice::from_ref(row)).waiting().is_none());

        let mut asks = task_of(275, "tester", "blocked", 40.0);
        asks.question = Some("Task #275 failed 3 times in a row, and jazari stopped retrying it. How should the team go on?\n1. Smaller steps: one step\nRecommended: Smaller steps".into());
        let found = Found { work: vec![dep, asks], ..found };
        let row = &teams(&sessions, &found)[0];
        assert_eq!((row.status, row.detail.as_str()), (Status::Question, "#275 asks: How should the team go on? It failed 3 times in a row, and jazari stopped retrying it."));
        assert_eq!(team_of(std::slice::from_ref(row)).waiting().map(|t| t.id), Some(275));
    }

    #[test]
    fn a_team_is_active_while_any_run_works_and_asks_before_that() {
        let now = 10_000.0;
        let mut found = Found {
            runs: vec![run("a", 7, now - 5.0), run("b", 6, now - 600.0)],
            tasks: [(7, task_of(7, "backend engineer", "running", 0.0)), (6, task_of(6, "tester", "done", 100.0))].into_iter().collect(),
            products: vec!["shop".into()],
            work: vec![task_of(7, "backend engineer", "running", 0.0), task_of(6, "tester", "done", 100.0)],
        };
        let mut sessions = HashMap::new();
        apply(&mut sessions, &found, now);
        sessions.get_mut("a").unwrap().stats.tokens.output = 1234;
        let rows = teams(&sessions, &found);
        let row = &rows[0];
        assert_eq!((row.status, row.detail.as_str()), (Status::Active, "backend engineer works on #7 task 7"));
        assert!(row.working());
        assert_eq!(row.total_tokens().output, 1234, "the row takes the working run's figures");
        let t = team_of(&rows);
        assert_eq!(t.lead.as_deref(), Some("a"));
        let roles: Vec<(&str, bool, i64)> = t.roles.iter().map(|r| (r.name.as_str(), r.active, r.task.as_ref().unwrap().id)).collect();
        assert_eq!(roles, [("backend engineer", true, 7), ("tester", false, 6)], "the working role first");

        // A question waits for the founder: the row shows it, and the team still works.
        let mut asking = task_of(8, "tester", "blocked", 200.0);
        asking.question = Some("Which SMS provider?\n1. Twilio: paid".into());
        found.work.push(asking);
        let rows = teams(&sessions, &found);
        assert_eq!((rows[0].status, rows[0].detail.as_str()), (Status::Question, "#8 asks: Which SMS provider?"));
        assert!(rows[0].working(), "the header still counts it as active");
        assert_eq!(team_of(&rows).waiting().map(|w| w.id), Some(8), "r opens this task");
        found.work.last_mut().unwrap().approval = Some("deploy: Deploy v1".into());
        assert_eq!(teams(&sessions, &found)[0].status, Status::Approve);

        // Once the run is over, the team is idle, never ended.
        found.work.pop();
        found.work[0].status = "done".into();
        found.tasks.get_mut(&7).unwrap().status = "done".into();
        apply(&mut sessions, &found, now);
        let rows = teams(&sessions, &found);
        assert_eq!((rows[0].status, team_of(&rows).lead.as_deref()), (Status::Idle, None));
        assert!(team_of(&rows).roles.iter().all(|r| !r.active));
        let newest = sessions.values().filter(|s| s.worker().is_some()).max_by(|a, b| a.last_event.total_cmp(&b.last_event)).unwrap();
        assert_eq!(rows[0].stats.timeline.len(), newest.stats.timeline.len(), "the conversation keeps the newest run");
        assert_eq!(rows[0].stats.tokens.total(), 0, "no context or tokens without a run");
    }

    #[test]
    fn x_stops_a_worker_only_while_claude_works_and_only_once() {
        let mut s = Session::new("a", 0.0);
        s.origin = Origin::Worker(Worker { product: "shop".into(), task: 7, ..Default::default() });
        s.set_status(Status::Active, 0.0);
        assert_eq!(stop_refusal(&s, false), None);
        assert!(stop_refusal(&s, true).is_some_and(|w| w.contains("wait until that stop ends")), "a second x waits for the first stop");
        s.stats.turn_ended_at = Some(1.0);
        assert!(stop_refusal(&s, false).is_some_and(|w| w.contains("checks its work")), "the checks after the run can't be stopped");
        s.stats.turn_ended_at = None;
        s.set_status(Status::Question, 0.0);
        assert!(stop_refusal(&s, false).is_some_and(|w| w.contains("isn't running")));
    }

    #[test]
    fn a_stop_names_the_run_and_restarts_its_container() {
        let logs = scratch("stop");
        let w = Worker { product: "shop".into(), task: 7, ..Default::default() };
        let log = log_file(&logs, "shop", 7, "s-1");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, "{\"type\":\"assistant\"}\n").unwrap();
        let file = stop_file(&logs, "shop", 7);
        // The supervisor uses the request when the restart ends the run.
        let restarted = std::cell::RefCell::new(Vec::new());
        stop(&logs, &w, "s-1", &log, &|name| {
            restarted.borrow_mut().push(name.to_string());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "s-1");
            std::fs::remove_file(&file).unwrap();
            Ok(())
        }, Duration::ZERO)
        .unwrap();
        assert_eq!(restarted.borrow().as_slice(), ["jazari-shop"]);

        let failed = stop(&logs, &w, "s-1", &log, &|_| anyhow::bail!("no docker"), Duration::ZERO);
        assert!(failed.is_err() && !file.exists(), "a stop that didn't happen leaves no request");

        // The run ended before the restart, so nothing used the request.
        let unused = stop(&logs, &w, "s-1", &log, &|_| Ok(()), Duration::ZERO);
        assert!(unused.is_err_and(|e| e.to_string().contains("already ended")) && !file.exists(), "an unused request is removed");

        // A run whose result is in its log is over, so its container isn't restarted.
        std::fs::write(&log, "{\"type\":\"result\"}\n").unwrap();
        let restarts = std::cell::Cell::new(0);
        let done = stop(&logs, &w, "s-1", &log, &|_| {
            restarts.set(restarts.get() + 1);
            Ok(())
        }, Duration::ZERO);
        assert!(done.is_err() && restarts.get() == 0 && !file.exists());
        let _ = std::fs::remove_dir_all(&logs);
    }
}
