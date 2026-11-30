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
            (Some(d), false) => d.snapshot(now).map(|s| s.tasks).unwrap_or_default(),
            _ => Vec::new(),
        };
        let tasks = tasks.into_iter().filter(|t| runs.iter().any(|r| r.task == t.id)).map(|t| (t.id, t)).collect();
        if tx.send(Found { runs, tasks }).is_err() {
            return;
        }
        std::thread::sleep(READ_EVERY);
    }
}

/// Adds the runs to `sessions` and sets each one's status from its task. Only a task's latest run
/// can be working or waiting; its earlier runs are over.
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
            Some(t) if newest && t.status == "running" && now - r.modified < RUN_SECS => {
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

/// Stops a worker's run: asks for the stop in `logs`, then restarts the product's container with
/// `restart`, which ends the run at once. The run then ends as a question to the founder, so
/// jazari doesn't try the task again on its own.
pub fn stop(logs: &Path, w: &Worker, session: &str, restart: &dyn Fn(&str) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let file = stop_file(logs, &w.product, w.task);
    std::fs::create_dir_all(file.parent().unwrap_or(logs))?;
    std::fs::write(&file, session)?;
    restart(&container(&w.product)).inspect_err(|_| {
        let _ = std::fs::remove_file(&file);
    })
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
        let a = &sessions["a"];
        assert_eq!((a.project(), a.name(), a.origin.label(20)), ("shop".to_string(), "#7 Add rate limiting".to_string(), "jazari · backend en…".to_string()));
        assert_eq!(a.origin.label(6), "jazari");
        assert_eq!(a.transcript_path.as_deref(), Some(Path::new("/x/task-7-a.jsonl")));
        // A manual session is never touched.
        let mut mine = Session::new("mine", 0.0);
        mine.set_status(Status::Idle, 0.0);
        sessions.insert("mine".into(), mine);
        apply(&mut sessions, &found, now);
        assert_eq!((sessions["mine"].origin.clone(), sessions["mine"].status), (Origin::You, Status::Idle));
    }

    #[test]
    fn a_stop_names_the_run_and_restarts_its_container() {
        let logs = scratch("stop");
        let w = Worker { product: "shop".into(), task: 7, ..Default::default() };
        let restarted = std::cell::RefCell::new(Vec::new());
        stop(&logs, &w, "s-1", &|name| {
            restarted.borrow_mut().push(name.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(restarted.borrow().as_slice(), ["jazari-shop"]);
        assert_eq!(std::fs::read_to_string(stop_file(&logs, "shop", 7)).unwrap(), "s-1");
        let failed = stop(&logs, &w, "s-2", &|_| anyhow::bail!("no docker"));
        assert!(failed.is_err() && !stop_file(&logs, "shop", 7).exists(), "a stop that didn't happen leaves no request");
        let _ = std::fs::remove_dir_all(&logs);
    }
}
