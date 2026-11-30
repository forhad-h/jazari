//! The workers of `jazari build run` as dashboard sessions.
//!
//! A worker is headless `claude -p` in a product's container, so it sends no hooks and its
//! transcript stays in the container. The supervisor saves each run's output on the host instead,
//! as `<product>/task-<id>-<session>.jsonl` under [`logs_dir`], in the transcript format (see
//! `jazari::worker::RunLog`). Here each file becomes a session: the file is its transcript, and
//! jazari's task store gives the task's role and title and says whether the task runs, waits for
//! the founder, or is over. A thread reads both and reports through a channel that `tick()` reads.

use crate::jazari::dashboard::{Db, TaskRow};
use crate::model::{Origin, Session, Status, Worker};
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

/// What the thread found: the runs, and the tasks they ran.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub runs: Vec<Run>,
    pub tasks: HashMap<i64, TaskRow>,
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
/// exists and a run was found.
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
        if !runs.is_empty() && db.is_none() && Db::exists() {
            db = Db::open().ok();
        }
        let tasks = match (&db, runs.is_empty()) {
            (Some(d), false) => Some(d.snapshot(now).map(|s| s.tasks)),
            _ => None,
        };
        if let Some(found) = found(runs, tasks)
            && tx.send(found).is_err()
        {
            return;
        }
        std::thread::sleep(READ_EVERY);
    }
}

/// The runs and the tasks they ran, from one reading. `tasks` is None when the store wasn't read.
/// A failed read of the store gives None, so the dashboard keeps its last good reading: with no
/// tasks, every worker would show as ended until the next reading.
fn found(runs: Vec<Run>, tasks: Option<anyhow::Result<Vec<TaskRow>>>) -> Option<Found> {
    let tasks = tasks.unwrap_or(Ok(Vec::new())).ok()?;
    let tasks = tasks.into_iter().filter(|t| runs.iter().any(|r| r.task == t.id)).map(|t| (t.id, t)).collect();
    Some(Found { runs, tasks })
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
        let first_line = |text: &str| text.lines().next().unwrap_or_default().to_string();
        let (status, detail) = match task {
            Some(t) if newest && t.status == "running" && r.modified >= t.updated && now - r.modified < RUN_SECS => {
                // The run is over once its result is in; the supervisor then checks the work.
                let detail = if s.stats.turn_ended_at.is_some() { "run finished; jazari checks the work" } else { "working on the task" };
                (Status::Active, detail.to_string())
            }
            Some(t) if newest && t.waits() && t.approval.is_some() => (Status::Approve, format!("waits for your approval: {}", first_line(t.approval.as_deref().unwrap_or_default()))),
            Some(t) if newest && t.waits() => (Status::Question, format!("asks: {}", first_line(t.question.as_deref().unwrap_or_default()))),
            Some(t) => (Status::Ended, format!("task {}", t.status)),
            None => (Status::Ended, "task not in jazari's store".to_string()),
        };
        // An old run counts as ended when its log last changed, so it hides like any ended session.
        s.set_status(status, if status == Status::Ended { r.modified.min(now) } else { now });
        s.detail = detail;
    }
}

/// Why `x` can't stop the worker `s` now, or None when it can. `stopping` says that a stop is
/// already in progress. A worker can be stopped only while Claude works on its task: after the
/// run's result, the restart would end jazari's checks of the work, and nothing would stop the run.
pub fn stop_refusal(s: &Session, stopping: bool) -> Option<String> {
    if stopping {
        Some("a worker is being stopped; wait until that stop ends ".to_string())
    } else if s.status != Status::Active {
        Some(format!("{} isn't running: answer it with r, or deny it in B ", s.name()))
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
        .map_err(|e| anyhow::anyhow!("docker couldn't run ({e}); is Docker Desktop running?"))?;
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
            updated: 0.0,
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
        let found2 = Found { runs: vec![run("before", 12, now - 300.0)], tasks: [(12, again)].into_iter().collect() };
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
        let read = found(runs.clone(), Some(Ok(vec![task(7, "running"), task(8, "done")]))).unwrap();
        assert_eq!(read.tasks.keys().collect::<Vec<_>>(), [&7], "only the tasks of the runs are kept");
        assert!(found(runs.clone(), Some(Err(anyhow::anyhow!("database is locked")))).is_none(), "a failed reading is not sent");
        assert!(found(runs, None).is_some_and(|f| f.tasks.is_empty()), "with no store, the runs show without tasks");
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
