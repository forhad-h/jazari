//! jazari's state in SQLite (`~/.jazari/build/jazari.db`): products, the task queue, every worker
//! run, and small values such as the last usage-limit reading.

use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS products (
    name TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    created REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS tasks (
    id INTEGER PRIMARY KEY,
    product TEXT NOT NULL REFERENCES products(name),
    role TEXT NOT NULL,
    title TEXT NOT NULL,
    brief TEXT NOT NULL DEFAULT '',
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'queued',
    attempts INTEGER NOT NULL DEFAULT 0,
    parent INTEGER,
    summary TEXT NOT NULL DEFAULT '',
    branch TEXT,
    created REAL NOT NULL,
    updated REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS tasks_queue ON tasks(status, priority DESC, id);
CREATE TABLE IF NOT EXISTS runs (
    id INTEGER PRIMARY KEY,
    task INTEGER NOT NULL REFERENCES tasks(id),
    started REAL NOT NULL,
    ended REAL NOT NULL,
    outcome TEXT NOT NULL,
    session TEXT,
    input INTEGER NOT NULL DEFAULT 0,
    output INTEGER NOT NULL DEFAULT 0,
    cache_read INTEGER NOT NULL DEFAULT 0,
    used_5h REAL,
    used_7d REAL
);
CREATE TABLE IF NOT EXISTS evals (
    id INTEGER PRIMARY KEY,
    task INTEGER NOT NULL,
    role TEXT NOT NULL,
    stage TEXT NOT NULL,
    passed INTEGER NOT NULL,
    score INTEGER,
    failed TEXT NOT NULL DEFAULT '',
    at REAL NOT NULL,
    version TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS evals_role ON evals(role, at);
CREATE TABLE IF NOT EXISTS choice_results (
    id INTEGER PRIMARY KEY,
    task INTEGER NOT NULL,
    branch TEXT NOT NULL,
    bucket TEXT NOT NULL,
    role TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL DEFAULT '',
    planned INTEGER NOT NULL,
    passed INTEGER NOT NULL,
    rework INTEGER NOT NULL DEFAULT 0,
    tokens INTEGER NOT NULL DEFAULT 0,
    at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS choice_results_bucket ON choice_results(bucket, role, planned, id);
CREATE TABLE IF NOT EXISTS signals (
    id INTEGER PRIMARY KEY,
    product TEXT NOT NULL,
    source TEXT NOT NULL,
    text TEXT NOT NULL,
    at REAL NOT NULL,
    done INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS prefs (
    id INTEGER PRIMARY KEY,
    product TEXT NOT NULL,
    area TEXT NOT NULL,
    rule TEXT NOT NULL,
    explicit INTEGER NOT NULL DEFAULT 0,
    count INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL,
    supersedes INTEGER,
    created REAL NOT NULL,
    last_seen REAL NOT NULL,
    note TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS lessons (
    id INTEGER PRIMARY KEY,
    product TEXT NOT NULL,
    area TEXT NOT NULL,
    lesson TEXT NOT NULL,
    task INTEGER,
    at REAL NOT NULL,
    recorded INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS replies (
    id INTEGER PRIMARY KEY,
    task INTEGER NOT NULL,
    what TEXT NOT NULL,
    text TEXT NOT NULL,
    typed INTEGER NOT NULL DEFAULT 0,
    at REAL NOT NULL,
    audited INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS kv (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS host_calls (
    id INTEGER PRIMARY KEY,
    at REAL NOT NULL,
    kind TEXT NOT NULL,
    token TEXT,
    input INTEGER NOT NULL DEFAULT 0,
    output INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS host_calls_at ON host_calls(at);
CREATE TABLE IF NOT EXISTS cards (
    id INTEGER PRIMARY KEY,
    key TEXT UNIQUE,
    task INTEGER,
    question TEXT,
    text TEXT NOT NULL,
    buttons TEXT NOT NULL DEFAULT '[]',
    created REAL NOT NULL,
    sent REAL,
    chat_message_id INTEGER,
    tries INTEGER NOT NULL DEFAULT 0,
    next_try REAL NOT NULL DEFAULT 0,
    error TEXT,
    parts_sent INTEGER NOT NULL DEFAULT 0,
    open INTEGER NOT NULL DEFAULT 1,
    note TEXT NOT NULL DEFAULT '',
    shown TEXT NOT NULL DEFAULT '',
    audited INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS cards_outbox ON cards(sent, next_try);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY,
    channel TEXT NOT NULL,
    chat INTEGER,
    update_id INTEGER,
    chat_message_id INTEGER,
    form TEXT NOT NULL DEFAULT 'typed',
    reply_to INTEGER,
    redacted INTEGER NOT NULL DEFAULT 0,
    ack_message_id INTEGER,
    ack_body TEXT NOT NULL DEFAULT '',
    ack_buttons TEXT NOT NULL DEFAULT '[]',
    card INTEGER REFERENCES cards(id),
    received REAL NOT NULL,
    text TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'unknown',
    tapped INTEGER NOT NULL DEFAULT 0,
    product TEXT,
    task INTEGER,
    run INTEGER,
    status TEXT NOT NULL DEFAULT 'received',
    effect TEXT,
    detail TEXT NOT NULL DEFAULT '',
    shown TEXT NOT NULL DEFAULT '',
    version INTEGER NOT NULL DEFAULT 0,
    synced INTEGER NOT NULL DEFAULT 0,
    updated REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_open ON messages(status, task);
CREATE TABLE IF NOT EXISTS message_events (
    id INTEGER PRIMARY KEY,
    message INTEGER NOT NULL REFERENCES messages(id),
    at REAL NOT NULL,
    status TEXT NOT NULL,
    detail TEXT NOT NULL,
    audited INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS discussions (
    id INTEGER PRIMARY KEY,
    product TEXT NOT NULL,
    task INTEGER,
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    created REAL NOT NULL,
    updated REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS discussions_open ON discussions(status, updated);
CREATE TABLE IF NOT EXISTS discussion_turns (
    id INTEGER PRIMARY KEY,
    discussion INTEGER NOT NULL REFERENCES discussions(id),
    who TEXT NOT NULL,
    text TEXT NOT NULL,
    settle TEXT NOT NULL DEFAULT '[]',
    at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS discussion_turns_of ON discussion_turns(discussion, id);
CREATE TABLE IF NOT EXISTS answers (
    id INTEGER PRIMARY KEY,
    task INTEGER NOT NULL,
    what TEXT NOT NULL,
    asked TEXT,
    text TEXT NOT NULL,
    source TEXT NOT NULL,
    at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS answers_of ON answers(task, id);
CREATE TABLE IF NOT EXISTS session_links (
    id INTEGER PRIMARY KEY,
    session TEXT NOT NULL,
    pid INTEGER NOT NULL,
    started REAL NOT NULL,
    linked REAL NOT NULL,
    ends REAL NOT NULL,
    ended REAL,
    proof TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS session_links_of ON session_links(session, ended);
CREATE TABLE IF NOT EXISTS threads (
    thread TEXT PRIMARY KEY,
    state TEXT NOT NULL DEFAULT 'open',
    halted REAL,
    reason TEXT NOT NULL DEFAULT '',
    noted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS gate_events (
    id INTEGER PRIMARY KEY,
    session TEXT NOT NULL,
    kind TEXT NOT NULL,
    at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS gate_events_of ON gate_events(session, kind, at);
CREATE TABLE IF NOT EXISTS totp_used (
    step INTEGER PRIMARY KEY,
    request TEXT NOT NULL,
    at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_links (
    bot TEXT NOT NULL DEFAULT 'default',
    chat_message_id INTEGER NOT NULL,
    message INTEGER,
    task INTEGER,
    discussion INTEGER,
    body TEXT NOT NULL DEFAULT '',
    buttons TEXT NOT NULL DEFAULT '[]',
    at REAL NOT NULL,
    PRIMARY KEY (bot, chat_message_id)
);
CREATE TABLE IF NOT EXISTS build_events (
    id INTEGER PRIMARY KEY,
    at REAL NOT NULL,
    kind TEXT NOT NULL,
    product TEXT,
    task INTEGER,
    detail TEXT NOT NULL DEFAULT '',
    data TEXT NOT NULL DEFAULT '{}',
    audited INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS build_events_audit ON build_events(audited) WHERE audited = 0;
";

/// Writes a build event (`feed.rs`) for each change of a task's status, from any code that
/// changes it. It is created after the later columns exist, because it reads `question` and
/// `approval`. A changed trigger gets a new name, and the old one is dropped.
const STATUS_TRIGGER: &str = "
CREATE TRIGGER IF NOT EXISTS build_events_status_v1 AFTER UPDATE OF status ON tasks
WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO build_events (at, kind, product, task, detail, data)
    VALUES (
        CASE WHEN NEW.updated > OLD.updated THEN NEW.updated ELSE (julianday('now') - 2440587.5) * 86400.0 END,
        'task.' || NEW.status, NEW.product, NEW.id, NEW.title,
        json_object('from', OLD.status, 'to', NEW.status, 'reason', substr(CASE
            WHEN NEW.status = 'blocked' THEN COALESCE(NEW.question, NEW.approval, NULLIF(NEW.summary, ''))
            WHEN NEW.status IN ('failed', 'done', 'cancelled') THEN NULLIF(NEW.summary, '') END, 1, 300))
    );
END;
";

/// Telegram counts message ids per bot, so a new bot's low ids can equal an old bot's. Cards,
/// messages and chat links keep the saved bot (`accounts.rs`) beside each message id, and every
/// lookup by message id filters by it. NULL, in rows from before this column, means `default`.
/// An older `chat_links`, keyed by the message id alone, is rebuilt with the key (bot, message
/// id); this runs once, in one transaction.
fn add_bot_columns(conn: &Connection) -> anyhow::Result<()> {
    for table in ["cards", "messages"] {
        let have: Vec<String> = conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if !have.iter().any(|h| h == "bot") {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN bot TEXT"))?;
        }
    }
    let links: Vec<String> = conn.prepare("SELECT name FROM pragma_table_info('chat_links')")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    if !links.iter().any(|h| h == "bot") {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE chat_links_new (bot TEXT NOT NULL DEFAULT 'default', chat_message_id INTEGER NOT NULL, message INTEGER, task INTEGER,
                 discussion INTEGER, body TEXT NOT NULL DEFAULT '', buttons TEXT NOT NULL DEFAULT '[]', at REAL NOT NULL, PRIMARY KEY (bot, chat_message_id));
             INSERT INTO chat_links_new (bot, chat_message_id, message, task, discussion, body, buttons, at)
                 SELECT 'default', chat_message_id, message, task, discussion, body, buttons, at FROM chat_links;
             DROP TABLE chat_links;
             ALTER TABLE chat_links_new RENAME TO chat_links;
             COMMIT;",
        )?;
    }
    Ok(())
}

/// Columns added to other tables after their first schema: (table, column, definition).
const LATER_COLUMNS: [(&str, &str, &str); 25] = [
    // A closed product: hidden from the lists, with its repo and its data kept.
    ("products", "archived", "INTEGER NOT NULL DEFAULT 0"),
    // The run that used a founder's reply, and what came of it: `changed` or `no_effect`.
    ("replies", "run", "INTEGER"),
    ("replies", "effect", "TEXT"),
    // The ledger message a signal came from, when it came through the bridge.
    ("signals", "message", "INTEGER"),
    // Databases made by a build from before these ledger columns.
    ("cards", "parts_sent", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "chat", "INTEGER"),
    ("messages", "form", "TEXT NOT NULL DEFAULT 'typed'"),
    ("messages", "reply_to", "INTEGER"),
    ("messages", "redacted", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "ack_body", "TEXT NOT NULL DEFAULT ''"),
    ("messages", "ack_buttons", "TEXT NOT NULL DEFAULT '[]'"),
    ("messages", "version", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "synced", "INTEGER NOT NULL DEFAULT 0"),
    // Messages between a founder session and the builder (`channel = 'session'`): `in` from the
    // session, `out` to it; the session's id; the thread (`task:<n>`, `supervisor`,
    // `product:<name>`); the tier (0, 1, 2); what proved it (`quote:<uuid>`, `presence`, `totp`,
    // `telegram:C<card>`, `none`); a hash of the text for the repeat check; and when a pending
    // request or an undelivered message expires.
    ("messages", "direction", "TEXT NOT NULL DEFAULT 'in'"),
    ("messages", "peer", "TEXT"),
    ("messages", "thread", "TEXT"),
    ("messages", "tier", "INTEGER"),
    ("messages", "proof", "TEXT"),
    ("messages", "hash", "TEXT"),
    ("messages", "expires", "REAL"),
    // The tokens the scheduler expected a run to use, to compare with what it used.
    ("runs", "estimate", "INTEGER"),
    // The Claude token a run used; NULL is the default token.
    ("runs", "token", "TEXT"),
    // How a run's tokens were counted, when not from its final report ([`Run::counted`]).
    ("runs", "counted", "TEXT"),
    // The model and effort a run used ([`super::model_choice`]).
    ("runs", "model", "TEXT"),
    ("runs", "effort", "TEXT"),
];

/// Columns added after the first schema, so older databases gain them.
const NEW_COLUMNS: [(&str, &str); 15] = [
    ("kind", "TEXT NOT NULL DEFAULT 'work'"),
    ("owner_role", "TEXT"),
    ("round", "INTEGER NOT NULL DEFAULT 0"),
    ("question", "TEXT"),
    ("approval", "TEXT"),
    ("after_task", "INTEGER"),
    ("landed", "INTEGER NOT NULL DEFAULT 0"),
    ("spec", "TEXT NOT NULL DEFAULT ''"),
    ("head", "TEXT"),
    ("hard_line", "INTEGER NOT NULL DEFAULT 0"),
    ("answered_by", "TEXT"),
    ("auto_answers", "INTEGER NOT NULL DEFAULT 0"),
    ("model", "TEXT"),
    ("effort", "TEXT"),
    ("model_why", "TEXT"),
];

/// The highest priority [`Store::set_priority`] takes, and the lowest is its negative.
pub const PRIORITY_LIMIT: i64 = 10_000;

/// A priority that [`Store::set_priority`] set.
#[derive(Clone, Debug, PartialEq)]
pub struct PriorityChange {
    pub task: i64,
    pub from: i64,
    pub to: i64,
}

/// What a task is: `work` builds; `eval`, `review` and `security` judge a branch before it merges.
pub const KINDS: [&str; 4] = ["work", "eval", "review", "security"];

pub const STATUSES: [&str; 6] = ["queued", "running", "done", "blocked", "failed", "cancelled"];

/// A task the founder cancelled. It is final: the supervisor never starts it, and a run that was
/// going on when it was cancelled is not merged.
pub const CANCELLED: &str = "cancelled";

/// A task that the founder paused. The supervisor doesn't start it, and a run that was going on
/// when it was paused is not merged. `resume_task` queues it again.
pub const PAUSED: &str = "paused";

#[derive(Clone, Debug, PartialEq)]
pub struct Product {
    pub name: String,
    pub repo: String,
    /// `normal`: stop when the founder's tasks are done. `autonomous`: keep improving it.
    pub mode: String,
}

pub const MODES: [&str; 2] = ["normal", "autonomous"];

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: i64,
    pub product: String,
    pub role: String,
    pub title: String,
    pub brief: String,
    pub priority: i64,
    pub status: String,
    pub attempts: i64,
    pub summary: String,
    pub branch: Option<String>,
    pub kind: String,
    pub parent: Option<i64>,
    /// For reviews and fixes: the role that built the branch.
    pub owner_role: Option<String>,
    /// How many review rounds the branch has been through.
    pub round: i64,
    /// A question for the founder, while the task waits for the answer.
    pub question: Option<String>,
    /// `deploy`, `spend` or `contact` and what it is, while the task waits for approval.
    pub approval: Option<String>,
    /// A task whose work must be on the default branch before this one starts.
    pub after_task: Option<i64>,
    /// The original request and its acceptance criteria, carried through evaluation, review and
    /// fixes.
    pub spec: String,
    /// For judgments and merges: the exact commit the gates are about.
    pub head: Option<String>,
    /// `jazari` when jazari answered the task's last question by itself, until the founder replies.
    pub answered_by: Option<String>,
    /// How many questions of this task jazari answered by itself.
    pub auto_answers: i64,
    /// Unix time the task last changed, for example when a run of it started.
    pub updated: f64,
    /// The model and effort jazari chose for the task's next or current run, and why, or why the
    /// task waits for its model ([`super::model_choice`]).
    pub model: Option<String>,
    pub effort: Option<String>,
    pub model_why: Option<String>,
}

/// A task to queue. `kind` defaults to `work`.
#[derive(Clone, Debug, Default)]
pub struct NewTask<'a> {
    pub product: &'a str,
    pub role: &'a str,
    pub title: &'a str,
    pub brief: &'a str,
    pub priority: i64,
    pub parent: Option<i64>,
    pub kind: &'a str,
    pub branch: Option<&'a str>,
    pub owner_role: Option<&'a str>,
    pub round: i64,
    pub after: Option<i64>,
    /// Empty: the brief is the spec.
    pub spec: &'a str,
    pub head: Option<&'a str>,
}

/// Something the founder said that might hold a preference.
#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    pub id: i64,
    pub product: String,
    pub source: String,
    pub text: String,
}

/// A preference of the founder's.
/// - `candidate`: seen, not yet enforced.
/// - `active`: enforced by the evaluator.
/// - `suggested`: not confirmed for a while, so followed but not enforced.
/// - `retired`: replaced or forgotten.
/// - `refused`: it would weaken quality or security, so it is never learned.
#[derive(Clone, Debug, PartialEq)]
pub struct Pref {
    pub id: i64,
    /// A product name, or `*` for every product.
    pub product: String,
    pub area: String,
    pub rule: String,
    pub explicit: bool,
    pub count: i64,
    pub status: String,
    pub supersedes: Option<i64>,
    pub last_seen: f64,
    pub note: String,
}

/// A discussion with the founder about one task or a whole product (`discuss.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Discussion {
    pub id: i64,
    pub product: String,
    /// The task it is about; none for the whole product.
    pub task: Option<i64>,
    pub title: String,
    /// `open`, `settled` or `closed`.
    pub status: String,
    pub updated: f64,
}

pub const DISCUSSION_STATUSES: [&str; 3] = ["open", "settled", "closed"];

/// One turn of a discussion. `who` is `founder` or `jazari`, and `settle` is the JSON list of the
/// ways to settle that jazari offered.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscussionTurn {
    pub who: String,
    pub text: String,
    pub settle: String,
    pub at: f64,
}

/// An answer or a decision on a task, and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub task: i64,
    /// `answer`, `approve` or `deny`.
    pub what: String,
    /// Redacted. For a decision, `Approved` or `Denied`.
    pub text: String,
    /// `telegram`, `dashboard`, `terminal`, `session` or `jazari`.
    pub source: String,
    pub at: f64,
}

impl Answer {
    /// Where the answer came from, in words: "in Telegram", "by jazari".
    pub fn place(&self) -> &'static str {
        match self.source.as_str() {
            "telegram" => "in Telegram",
            "dashboard" => "in the dashboard",
            "terminal" => "at the computer",
            "session" => "from a Claude Code session",
            "jazari" => "by jazari",
            _ => "elsewhere",
        }
    }

    /// The line on a card that this answer closed: `✅ Answered in the dashboard: Try again · 14:02`.
    pub fn line(&self) -> String {
        match self.what.as_str() {
            "approve" => format!("✅ Approved {} · {}", self.place(), clock(self.at)),
            "deny" => format!("❌ Denied {} · {}", self.place(), clock(self.at)),
            _ => format!("✅ Answered {}: {} · {}", self.place(), crate::hook::truncate(&self.text, 60), clock(self.at)),
        }
    }

    /// What the Build view shows about it: `Answered from Telegram: Try again · 14:02`.
    pub fn origin_line(&self) -> String {
        let from = match self.source.as_str() {
            "telegram" => "from Telegram",
            "dashboard" => "in the dashboard",
            "terminal" => "at the computer",
            "session" => "from a Claude Code session",
            "jazari" => "by jazari",
            _ => "elsewhere",
        };
        let verb = match self.what.as_str() {
            "approve" => "Approved",
            "deny" => "Denied",
            _ => "Answered",
        };
        let text = if self.what == "answer" { format!(": {}", crate::hook::truncate(&self.text, 80)) } else { String::new() };
        format!("{verb} {from}{text} · {}", clock(self.at))
    }
}

/// Local time as `HH:MM`.
pub fn clock(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    /// The place that answers come from in tests, which have no real one.
    pub static TEST_SOURCE: std::cell::RefCell<String> = std::cell::RefCell::new("terminal".into());
}

/// Where this process's answers come from: the place that `main` or the bridge set.
fn answer_source() -> String {
    #[cfg(test)]
    return TEST_SOURCE.with(|s| s.borrow().clone());
    #[cfg(not(test))]
    crate::act::origin().key().to_string()
}

/// What one of jazari's chat replies belongs to, so a tap on it or a Telegram reply to it reaches
/// the same item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatLink {
    /// The saved Telegram bot that sent the reply; empty means `default`.
    pub bot: String,
    pub chat_message_id: i64,
    /// The ledger message that this reply acknowledges.
    pub message: Option<i64>,
    pub task: Option<i64>,
    pub discussion: Option<i64>,
    /// What the reply shows under its status line.
    pub body: String,
    /// The reply's buttons: (label, command).
    pub buttons: Vec<(String, String)>,
}

fn discussion_from(r: &rusqlite::Row) -> rusqlite::Result<Discussion> {
    Ok(Discussion { id: r.get(0)?, product: r.get(1)?, task: r.get(2)?, title: r.get(3)?, status: r.get(4)?, updated: r.get(5)? })
}

const DISCUSSION_COLUMNS: &str = "id, product, task, title, status, updated";

pub const PREF_STATUSES: [&str; 5] = ["candidate", "active", "suggested", "retired", "refused"];

fn pref_from(r: &rusqlite::Row) -> rusqlite::Result<Pref> {
    Ok(Pref {
        id: r.get(0)?,
        product: r.get(1)?,
        area: r.get(2)?,
        rule: r.get(3)?,
        explicit: r.get(4)?,
        count: r.get(5)?,
        status: r.get(6)?,
        supersedes: r.get(7)?,
        last_seen: r.get(8)?,
        note: r.get(9)?,
    })
}

const PREF_COLUMNS: &str = "id, product, area, rule, explicit, count, status, supersedes, last_seen, note";

/// A lesson the team drew from rework.
#[derive(Clone, Debug, PartialEq)]
pub struct Lesson {
    pub id: i64,
    pub product: String,
    pub area: String,
    pub lesson: String,
}

/// How a role fares at one gate: (role, stage, judgments, passed, average score).
pub type Quality = (String, String, i64, i64, Option<f64>);

/// One finished worker run, for the record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub task: i64,
    pub started: f64,
    pub ended: f64,
    pub outcome: String,
    pub session: Option<String>,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub used_5h: Option<f64>,
    pub used_7d: Option<f64>,
    /// The tokens the scheduler expected the run to use, when it made an estimate.
    pub estimate: Option<i64>,
    /// The Claude token the run used; None is the default token.
    pub token: Option<String>,
    /// How the tokens were counted when the run gave no final report (it crashed or timed out):
    /// [`PARTIAL`], the usage seen before it stopped, or [`ESTIMATED`], nothing seen, so the
    /// estimate counts in the budget. None: the run's own final report.
    pub counted: Option<String>,
    /// The model and effort the run used.
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// [`Run::counted`]: the usage the run reported before it stopped.
pub const PARTIAL: &str = "partial";
/// [`Run::counted`]: no usage is known, so the run's estimate counts in the budget.
pub const ESTIMATED: &str = "estimate";

/// One of jazari's own model calls on the host, for the budget.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostCall {
    pub at: f64,
    /// What the call was for, such as `classify` or `retro`.
    pub kind: String,
    /// The Claude token it ran on; None is the default token.
    pub token: Option<String>,
    /// Input tokens, with the tokens written to the cache.
    pub input: i64,
    pub output: i64,
}

/// What one finished run of a task cost, for estimating the next ones: the task's kind and role,
/// whether it was a fix, the input and output tokens it used, and the length of its brief.
#[derive(Clone, Debug, PartialEq)]
pub struct CostSample {
    pub kind: String,
    pub role: String,
    pub fix: bool,
    pub tokens: u64,
    pub brief_len: usize,
    /// The model the run used; empty for runs from before models were recorded.
    pub model: String,
}

/// One evaluated branch, for learning which model a bucket of tasks needs
/// ([`super::model_choice::learn`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceResult {
    pub task: i64,
    pub branch: String,
    pub bucket: String,
    pub role: String,
    pub model: String,
    pub effort: String,
    /// The rung before failures that the branch's work was planned on.
    pub planned: i64,
    /// Whether the branch passed its first evaluation.
    pub passed: bool,
    /// The fix rounds the branch needed.
    pub rework: i64,
    pub tokens: i64,
    pub at: f64,
}

/// One gate judgment of a task, from the `evals` table.
#[derive(Clone, Debug, PartialEq)]
pub struct Judgment {
    pub stage: String,
    pub passed: bool,
    pub score: Option<i64>,
    pub failed: String,
    pub at: f64,
}

/// One gate judgment of a role's work, for the team retro.
#[derive(Clone, Debug, PartialEq)]
pub struct Judged {
    pub role: String,
    pub stage: String,
    pub passed: bool,
    pub score: Option<i64>,
    pub failed: String,
    pub at: f64,
}

/// The founder's reply to a task: `answer`, `approve` or `deny`, with the text already redacted.
/// The supervisor copies each reply into the audit record as `task.reply`, because it is the only
/// process that writes the record.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub id: i64,
    pub task: i64,
    pub what: String,
    pub text: String,
    /// False when the founder tapped a button.
    pub typed: bool,
    pub at: f64,
}

pub struct Store {
    conn: Connection,
}

/// Whether a reply picks the recommended option of a stored question: its label, or its number
/// ("option 2", "2").
/// The recommended option of a stored question: its number and its label.
fn recommended_option(question: &str) -> Option<(String, String)> {
    let rec = question.lines().find_map(|l| l.strip_prefix("Recommended: "))?.trim().to_string();
    let number = question.lines().find_map(|l| {
        let (n, rest) = l.trim().split_once(". ")?;
        (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && rest.split(": ").next()?.trim() == rec).then(|| n.to_string())
    })?;
    Some((number, rec))
}

/// Whether a reply picks the worker's own recommended option: labelled `rec.1` when the question
/// was made. A number or "option <n>" is read against the question as it is now. The label may be
/// the full form of a label that was cut short ("Keep the list…" made whole). A recommendation
/// that jazari or its model wrote later never counts: only the worker's, kept when the question
/// was made ([`Store::wait_for_founder_on`]).
fn follows_recommendation(question: &str, rec: &(String, String), reply: &str) -> bool {
    let want = rec.1.trim().to_lowercase();
    let same = |label: &str| {
        let label = label.trim().to_lowercase();
        label == want || want.strip_suffix('…').is_some_and(|start| !start.is_empty() && label.starts_with(start.trim_end()))
    };
    let picked = picked_option(question, reply).map(|(_, label)| label);
    match picked {
        Some(label) => same(&label),
        None => same(reply),
    }
}

/// The store keys of a task's wait for other work: the rest of the tasks it waits for, when it
/// began to wait, and whether the founder was told about a long wait.
pub(crate) fn wait_keys(task: i64) -> [String; 3] {
    [format!("after:{task}"), format!("dep_since:{task}"), format!("dep_told:{task}")]
}

/// The store key of the worker's own recommended option of a hard-line question: its number and
/// label, one on each line.
fn hard_rec_key(task: i64) -> String {
    format!("hard_rec:{task}")
}

/// The option of a stored question that a reply picks: its number and label, when the reply is
/// the label, the number, or "option <number>".
fn picked_option(question: &str, reply: &str) -> Option<(String, String)> {
    let reply = reply.trim().to_lowercase();
    question.lines().find_map(|l| {
        let (n, rest) = l.trim().split_once(". ")?;
        if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let label = rest.split(": ").next().unwrap_or(rest).trim();
        (reply == label.to_lowercase() || reply == n || reply == format!("option {n}")).then(|| (n.to_string(), label.to_string()))
    })
}

/// How long done work still counts when [`Store::has_similar`] compares reworded titles: 30 days.
pub const RECENT_DONE_SECS: f64 = 30.0 * 86_400.0;

/// A title's meaningful words: lowercase, 3+ letters, without filler.
pub fn title_words(t: &str) -> std::collections::BTreeSet<String> {
    const FILLER: [&str; 12] = ["the", "and", "for", "with", "when", "into", "from", "that", "this", "add", "fix", "once"];
    t.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).filter(|w| w.len() >= 3 && !FILLER.contains(&w.as_str())).collect()
}

/// How much two word sets share, against the smaller one.
pub fn overlap(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>) -> f64 {
    let small = a.len().min(b.len());
    if small < 2 {
        return 0.0;
    }
    a.intersection(b).count() as f64 / small as f64
}

/// A product name is also a container and branch name: lowercase letters, digits and dashes.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !name.starts_with('-')
}

fn task_from(r: &rusqlite::Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        product: r.get(1)?,
        role: r.get(2)?,
        title: r.get(3)?,
        brief: r.get(4)?,
        priority: r.get(5)?,
        status: r.get(6)?,
        attempts: r.get(7)?,
        summary: r.get(8)?,
        branch: r.get(9)?,
        kind: r.get(10)?,
        parent: r.get(11)?,
        owner_role: r.get(12)?,
        round: r.get(13)?,
        question: r.get(14)?,
        approval: r.get(15)?,
        after_task: r.get(16)?,
        spec: r.get(17)?,
        head: r.get(18)?,
        answered_by: r.get(19)?,
        auto_answers: r.get(20)?,
        updated: r.get(21)?,
        model: r.get(22)?,
        effort: r.get(23)?,
        model_why: r.get(24)?,
    })
}

const TASK_COLUMNS: &str = "id, product, role, title, brief, priority, status, attempts, summary, branch, kind, parent, owner_role, round, question, approval, after_task, spec, head, answered_by, auto_answers, updated, model, effort, model_why";

impl Store {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(conn: Connection) -> anyhow::Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        let product_cols: Vec<String> = conn.prepare("SELECT name FROM pragma_table_info('products')")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if !product_cols.iter().any(|c| c == "mode") {
            conn.execute_batch("ALTER TABLE products ADD COLUMN mode TEXT NOT NULL DEFAULT 'normal'")?;
        }
        let eval_cols: Vec<String> = conn.prepare("SELECT name FROM pragma_table_info('evals')")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if !eval_cols.iter().any(|c| c == "version") {
            conn.execute_batch("ALTER TABLE evals ADD COLUMN version TEXT NOT NULL DEFAULT ''")?;
        }
        let have: Vec<String> = conn.prepare("SELECT name FROM pragma_table_info('tasks')")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        for (col, ddl) in NEW_COLUMNS {
            if !have.iter().any(|h| h == col) {
                conn.execute_batch(&format!("ALTER TABLE tasks ADD COLUMN {col} {ddl}"))?;
            }
        }
        for (table, col, ddl) in LATER_COLUMNS {
            let have: Vec<String> = conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
            if !have.iter().any(|h| h == col) {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {ddl}"))?;
            }
        }
        conn.execute_batch("CREATE INDEX IF NOT EXISTS messages_update ON messages(chat, update_id)")?;
        conn.execute_batch("CREATE INDEX IF NOT EXISTS messages_session ON messages(channel, peer, direction, status)")?;
        // The saved Telegram bot beside each stored message id.
        add_bot_columns(&conn)?;
        conn.execute_batch(STATUS_TRIGGER)?;
        conn.execute_batch(crate::control::memory::SCHEMA)?;
        Ok(Store { conn })
    }

    /// The connection, for the message ledger's own queries (`ledger.rs`).
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn add_product(&self, name: &str, repo: &str, now: f64) -> anyhow::Result<()> {
        anyhow::ensure!(valid_name(name), "a product name uses lowercase letters, digits and dashes: {name:?}");
        let n = self.conn.execute("INSERT OR IGNORE INTO products (name, repo, created) VALUES (?1, ?2, ?3)", params![name, repo, now])?;
        anyhow::ensure!(n == 1, "there is already a product called {name}");
        Ok(())
    }

    pub fn product(&self, name: &str) -> anyhow::Result<Option<Product>> {
        Ok(self
            .conn
            .query_row("SELECT name, repo, mode FROM products WHERE name = ?1", [name], |r| Ok(Product { name: r.get(0)?, repo: r.get(1)?, mode: r.get(2)? }))
            .optional()?)
    }

    /// The products that are not closed.
    pub fn products(&self) -> anyhow::Result<Vec<Product>> {
        let mut st = self.conn.prepare("SELECT name, repo, mode FROM products WHERE archived = 0 ORDER BY name")?;
        let rows = st.query_map([], |r| Ok(Product { name: r.get(0)?, repo: r.get(1)?, mode: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_mode(&self, product: &str, mode: &str) -> anyhow::Result<()> {
        anyhow::ensure!(MODES.contains(&mode), "the mode is `normal` or `autonomous`");
        let n = self.conn.execute("UPDATE products SET mode = ?2 WHERE name = ?1", params![product, mode])?;
        anyhow::ensure!(n == 1, "no product called {product}");
        Ok(())
    }

    /// Whether a product has tasks queued or running.
    /// The product has work that runs now or can start now. A queued task that waits for another
    /// task to land, and a blocked task, don't count, so they don't leave the team idle.
    pub fn busy(&self, product: &str) -> anyhow::Result<bool> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM tasks WHERE product = ?1 AND (status = 'running'
             OR (status = 'queued' AND (after_task IS NULL OR after_task IN (SELECT id FROM tasks WHERE landed = 1))))",
            [product],
            |r| r.get::<_, i64>(0),
        )? > 0)
    }

    pub fn add_task(&self, t: &NewTask, now: f64) -> anyhow::Result<i64> {
        anyhow::ensure!(self.product(t.product)?.is_some(), "no product called {}; add it with `jazari build product add`", t.product);
        anyhow::ensure!(!t.title.trim().is_empty(), "the task needs a title");
        let kind = if t.kind.is_empty() { "work" } else { t.kind };
        anyhow::ensure!(KINDS.contains(&kind), "not a task kind: {kind}");
        // A follow-up never outranks its milestone task.
        let follow_up = kind == "work" && t.branch.is_none();
        let cap = match t.parent {
            Some(parent) if follow_up => self.milestone_of(parent)?.map(|m| m.priority),
            _ => None,
        };
        let priority = cap.map_or(t.priority, |c| t.priority.min(c));
        self.conn.execute(
            "INSERT INTO tasks (product, role, title, brief, priority, parent, kind, branch, owner_role, round, after_task, spec, head, created, updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
            params![
                t.product, t.role, plain_title(t.title), t.brief.trim(), priority, t.parent, kind, t.branch, t.owner_role, t.round, t.after,
                if t.spec.trim().is_empty() { t.brief.trim() } else { t.spec.trim() }, t.head, now
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        if follow_up {
            super::dupes::note_new(self, id, now)?;
        }
        Ok(id)
    }

    /// The milestone task that a new child of `parent` belongs to: the task under the nearest
    /// planning task (a role that can queue a whole milestone, [`super::personas`]) on the way up
    /// from `parent`. None when `parent` is itself the planning task, so the child is a milestone
    /// task, or when no planning task is above it.
    pub fn milestone_of(&self, parent: i64) -> anyhow::Result<Option<Task>> {
        let planner = |role: &str| super::personas::find(role).tier == super::personas::Tier::Lead;
        let mut below: Option<Task> = None;
        let Some(mut cur) = self.task(parent)? else { return Ok(None) };
        // A parent chain is short. The limit only stops a loop in a broken database.
        for _ in 0..64 {
            if planner(&cur.role) {
                return Ok(below);
            }
            let Some(up) = cur.parent else { return Ok(None) };
            let Some(next) = self.task(up)? else { return Ok(None) };
            below = Some(std::mem::replace(&mut cur, next));
        }
        Ok(None)
    }

    /// Sets a task's priority and records the change as a build event, which the supervisor
    /// copies into the audit record. `by` is where the change came from, such as `terminal`,
    /// `telegram` or `chat`. A follow-up can't get a higher priority than its milestone task. A
    /// milestone task can't get a lower priority than an open follow-up. The error names the task
    /// to change first.
    pub fn set_priority(&self, id: i64, priority: i64, by: &str, now: f64) -> anyhow::Result<PriorityChange> {
        anyhow::ensure!((-PRIORITY_LIMIT..=PRIORITY_LIMIT).contains(&priority), "a priority is a whole number from -{PRIORITY_LIMIT} to {PRIORITY_LIMIT}");
        anyhow::ensure!(!by.trim().is_empty(), "the change needs a source");
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(!matches!(t.status.as_str(), "done" | CANCELLED), "task #{id} is {}, so its priority no longer matters", t.status);
        let change = PriorityChange { task: id, from: t.priority, to: priority };
        if t.priority == priority {
            return Ok(change);
        }
        if t.kind == "work"
            && t.branch.is_none()
            && let Some(parent) = t.parent
            && let Some(m) = self.milestone_of(parent)?
        {
            anyhow::ensure!(
                priority <= m.priority,
                "task #{id} is a follow-up of milestone task #{} (priority {}), so it can't rank above it. Raise #{} first",
                m.id,
                m.priority,
                m.id
            );
        }
        let above: Vec<i64> = self.open_follow_ups(id)?.into_iter().filter(|f| f.priority > priority).map(|f| f.id).collect();
        anyhow::ensure!(
            above.is_empty(),
            "task #{id} is a milestone task, and its follow-ups {} would rank above it. Lower them first",
            above.iter().map(|f| format!("#{f}")).collect::<Vec<_>>().join(", ")
        );
        self.nested(|| {
            self.conn.execute("UPDATE tasks SET priority = ?2, updated = ?3 WHERE id = ?1", params![id, priority, now])?;
            self.record_priority(&t, priority, by, now)
        })?;
        Ok(change)
    }

    /// The open follow-ups whose milestone task is `id`, when `id` is a milestone task: its parent
    /// is a planning task.
    #[allow(dead_code)] // No caller in the binary yet. The priority command and the chat will call it.
    fn open_follow_ups(&self, id: i64) -> anyhow::Result<Vec<Task>> {
        let Some(parent) = self.task(id)?.and_then(|t| t.parent) else { return Ok(vec![]) };
        let Some(planner) = self.task(parent)? else { return Ok(vec![]) };
        if super::personas::find(&planner.role).tier != super::personas::Tier::Lead {
            return Ok(vec![]);
        }
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::from([id]);
        let mut next = vec![id];
        while let Some(cur) = next.pop() {
            for c in self.children(cur)? {
                // A new planning task below starts its own milestone.
                if !seen.insert(c.id) || super::personas::find(&c.role).tier == super::personas::Tier::Lead {
                    continue;
                }
                next.push(c.id);
                if c.kind == "work" && c.branch.is_none() && matches!(c.status.as_str(), "queued" | "blocked" | "running" | PAUSED) {
                    out.push(c);
                }
            }
        }
        Ok(out)
    }

    /// The build event of a priority change, kept for the audit record.
    fn record_priority(&self, t: &Task, to: i64, by: &str, now: f64) -> anyhow::Result<()> {
        let data = serde_json::json!({ "task": t.id, "from": t.priority, "to": to, "by": by.trim() });
        self.conn.execute(
            "INSERT INTO build_events (at, kind, product, task, detail, data, audited) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
            params![now, super::feed::PRIORITY, t.product, t.id, t.title, data.to_string()],
        )?;
        Ok(())
    }

    /// Sets a task aside until the founder answers a question or decides on an approval.
    pub fn wait_for_founder(&self, id: i64, question: Option<&str>, approval: Option<&str>, now: f64) -> anyhow::Result<()> {
        self.wait_for_founder_on(id, question, approval, false, now)
    }

    /// Like [`Store::wait_for_founder`]. With `hard_line`, choosing anything but the recommended
    /// option needs a written override (`override: <reason>`).
    pub fn wait_for_founder_on(&self, id: i64, question: Option<&str>, approval: Option<&str>, hard_line: bool, now: f64) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE tasks SET status = 'blocked', question = ?2, approval = ?3, hard_line = ?4, updated = ?5 WHERE id = ?1",
            params![id, question, approval, hard_line, now],
        )?;
        // The worker's own recommendation, which the override check compares with later, whatever
        // jazari writes into the question after this.
        let rec = question.filter(|_| hard_line).and_then(recommended_option).map(|(n, l)| format!("{n}\n{l}")).unwrap_or_default();
        self.put(&hard_rec_key(id), &rec)
    }

    /// Whether the task's latest question is a hard line. No automatic path answers, folds or
    /// requeues such a task: only the founder decides it.
    pub fn is_hard_line(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self.conn.query_row("SELECT hard_line FROM tasks WHERE id = ?1", [id], |r| r.get::<_, bool>(0)).optional()?.unwrap_or(false))
    }

    /// Replaces the question of a blocked task with a fuller form of the same question, such as
    /// its full text or its cause. The task's state and its `updated` time stay. False when the
    /// task no longer asks `old`, for example because it was answered meanwhile.
    pub fn replace_question(&self, id: i64, old: &str, new: &str) -> anyhow::Result<bool> {
        let n = self.conn.execute("UPDATE tasks SET question = ?2 WHERE id = ?1 AND status = 'blocked' AND approval IS NULL AND question IS ?3", params![id, new, old])?;
        Ok(n == 1)
    }

    /// Queues a blocked task again without an answer from the founder, because what it waited
    /// for may have changed: its question ends, `note` is added to its brief, and `summary` says
    /// why it runs again. False when the task no longer asks `question`.
    /// Never for a hard-line question: only the founder decides it.
    pub fn requeue_blocked(&self, id: i64, question: &str, note: &str, summary: &str, now: f64) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE tasks SET status = 'queued', question = NULL, brief = TRIM(brief || char(10) || char(10) || ?3), summary = ?4, updated = ?5
             WHERE id = ?1 AND status = 'blocked' AND approval IS NULL AND hard_line = 0 AND question IS ?2",
            params![id, question, note, summary, now],
        )?;
        Ok(n == 1)
    }

    /// Queues a blocked task again to start only after the task `after` has landed, through the
    /// queue's own order (`after_task`), instead of a wait for the founder. `note` is added to its
    /// brief. False when the task no longer asks `question`.
    /// Never for a hard-line question.
    pub fn queue_after(&self, id: i64, after: i64, question: &str, note: &str, now: f64) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE tasks SET status = 'queued', after_task = ?2, question = NULL, brief = TRIM(brief || char(10) || char(10) || ?4), summary = ?5, updated = ?6
             WHERE id = ?1 AND status = 'blocked' AND approval IS NULL AND hard_line = 0 AND question IS ?3",
            params![id, after, question, note, format!("Waits until #{after} is merged."), now],
        )?;
        Ok(n == 1)
    }

    /// Sets the task that a queued task waits for, or none.
    pub fn set_after(&self, id: i64, after: Option<i64>) -> anyhow::Result<()> {
        self.conn.execute("UPDATE tasks SET after_task = ?2 WHERE id = ?1 AND status = 'queued'", params![id, after])?;
        Ok(())
    }

    /// Whether a task's work is on the default branch.
    pub fn is_landed(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self.conn.query_row("SELECT landed FROM tasks WHERE id = ?1", [id], |r| r.get::<_, bool>(0)).optional()?.unwrap_or(false))
    }

    /// The founder's reply to a blocked task: added to its brief, and the task goes back in the
    /// queue with fresh attempts. A task that jazari answered by itself also takes a reply while
    /// it is still queued, so the founder can change jazari's answer before the work goes on.
    pub fn reply(&self, id: i64, reply: &str, now: f64) -> anyhow::Result<Task> {
        self.ensure_waiting(id)?;
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        if t.answered_by.is_some() && t.status == "queued" {
            let brief = format!("{}\nThe founder changed that answer to: {}", t.brief, reply.trim());
            self.conn.execute("UPDATE tasks SET brief = ?2, answered_by = NULL, updated = ?3 WHERE id = ?1", params![id, brief.trim(), now])?;
            self.add_answer(id, "answer", None, reply, &answer_source(), now)?;
            return Ok(t);
        }
        let hard: bool = self.conn.query_row("SELECT hard_line FROM tasks WHERE id = ?1", [id], |r| r.get(0))?;
        let question = t.question.as_deref().unwrap_or("");
        // The worker's own recommendation, kept when the question was made. A task from before
        // that was kept falls back to the question's recommendation.
        let rec = self.get(&hard_rec_key(id))?.and_then(|r| r.split_once('\n').map(|(n, l)| (n.to_string(), l.to_string()))).or_else(|| recommended_option(question));
        // A hard line needs a recommended option; without one it can't be followed, so it is ignored.
        if let Some(rec) = rec.filter(|_| hard)
            && !follows_recommendation(question, &rec, reply)
        {
            let given = reply.trim().to_ascii_lowercase();
            anyhow::ensure!(
                given.starts_with("override:") && given.len() > "override:".len() + 10,
                "this choice crosses a hard line (for example a known critical vulnerability, a secret in the code, or harm to user data). If you are sure, reply: /answer {id} override: <your reason>"
            );
        }
        let asked = t.question.as_deref().or(t.approval.as_deref()).map(|q| format!("You asked: {q}\n")).unwrap_or_default();
        // A picked option is the worker's own words, so it is not quoted as the founder's.
        let said = match picked_option(question, reply) {
            Some((n, label)) => format!("The founder chose option {n} of the options in the question: \"{label}\". The founder picked that option but did not write it."),
            None => format!("The founder replied: {}", reply.trim()),
        };
        let brief = format!("{}\n\n{asked}{said}", t.brief);
        self.atomically(|| {
            // Only the question that waited when the answer was given takes it: a question asked
            // meanwhile by another process keeps waiting.
            let n = self.conn.execute(
                "UPDATE tasks SET status = 'queued', brief = ?2, question = NULL, approval = NULL, attempts = 0, answered_by = NULL, updated = ?3
                 WHERE id = ?1 AND status = 'blocked' AND question IS ?4 AND approval IS ?5",
                params![id, brief.trim(), now, t.question, t.approval],
            )?;
            anyhow::ensure!(n == 1, "task #{id} asked something new meanwhile. Read its question again and answer that");
            // An approval's reply is the decision's word: "Approved" or "Denied".
            let (what, text) = match &t.approval {
                Some(_) => {
                    let word = reply.split('.').next().unwrap_or(reply).trim();
                    (if word.eq_ignore_ascii_case("denied") { "deny" } else { "approve" }, word.to_string())
                }
                None => ("answer", reply.trim().to_string()),
            };
            self.add_answer(id, what, t.question.as_deref().or(t.approval.as_deref()), &text, &answer_source(), now)
        })?;
        Ok(t)
    }

    /// Queues a task that waits on `question` again, with fresh attempts, when jazari itself
    /// decides to retry it (the chat's auto list). The brief gets "jazari: <note>", and no answer
    /// is recorded, so nothing says that the founder chose it. A task that waits for an approval,
    /// or that asks another question now, is refused.
    pub fn retry_blocked(&self, id: i64, question: &str, note: &str, now: f64) -> anyhow::Result<Task> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(t.approval.is_none(), "task #{id} waits for your approval, so only you decide");
        let brief = format!("{}\n\njazari: {}", t.brief, note.trim());
        let n = self.conn.execute(
            "UPDATE tasks SET status = 'queued', brief = ?2, question = NULL, attempts = 0, answered_by = NULL, updated = ?3
             WHERE id = ?1 AND status = 'blocked' AND question IS ?4 AND approval IS NULL",
            params![id, brief.trim(), now, question],
        )?;
        anyhow::ensure!(n == 1, "task #{id} is {} and doesn't wait on that question now", t.status);
        Ok(t)
    }

    /// Fails unless the task waits for the founder's answer or approval now. A task that was
    /// answered already says where, when and how, so a second answer from another place changes
    /// nothing. A task that jazari answered by itself still takes the founder's own answer.
    pub fn ensure_waiting(&self, id: i64) -> anyhow::Result<()> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        if t.status == "blocked" || (t.answered_by.is_some() && t.status == "queued") {
            return Ok(());
        }
        if let Some(a) = self.last_answer(id)? {
            anyhow::bail!("Already answered {} at {}: {}. Nothing changed", a.place(), clock(a.at), a.text);
        }
        anyhow::bail!(
            "task #{id} is {}, not waiting for you{}",
            t.status,
            if t.answered_by.is_some() { " (jazari answered it, and the work has gone on)" } else { "" }
        )
    }

    pub(crate) fn add_answer(&self, task: i64, what: &str, asked: Option<&str>, text: &str, source: &str, now: f64) -> anyhow::Result<()> {
        let text = super::telegram::redact(text.trim());
        self.conn.execute("INSERT INTO answers (task, what, asked, text, source, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![task, what, asked, text, source, now])?;
        Ok(())
    }

    /// The newest answer or decision on a task, from any place.
    pub fn last_answer(&self, task: i64) -> anyhow::Result<Option<Answer>> {
        Ok(self
            .conn
            .query_row("SELECT task, what, text, source, at FROM answers WHERE task = ?1 ORDER BY id DESC LIMIT 1", [task], |r| {
                Ok(Answer { task: r.get(0)?, what: r.get(1)?, text: r.get(2)?, source: r.get(3)?, at: r.get(4)? })
            })
            .optional()?)
    }

    /// jazari's own answer to a blocked task's question: the worker's recommended option. The
    /// task goes back in the queue, marked as answered by jazari until the founder replies. The
    /// supervisor records a team's decision with [`Store::team_decides`]; tests still build
    /// older answers with this.
    #[cfg(test)]
    pub fn auto_answer(&self, id: i64, label: &str, now: f64) -> anyhow::Result<()> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(t.status == "blocked" && t.question.is_some(), "task #{id} has no question waiting");
        let brief = format!("{}\n\nYou asked: {}\njazari chose your recommended option: {label}", t.brief, t.question.as_deref().unwrap_or(""));
        // Only the question that the team looked at takes the decision: a founder's answer or a
        // new question that came meanwhile wins.
        self.atomically(|| {
            let n = self.conn.execute(
                "UPDATE tasks SET status = 'queued', brief = ?2, question = NULL, approval = NULL, attempts = 0, answered_by = 'jazari', auto_answers = auto_answers + 1, updated = ?3
                 WHERE id = ?1 AND status = 'blocked' AND approval IS NULL AND hard_line = 0 AND question IS ?4",
                params![id, brief.trim(), now, t.question],
            )?;
            anyhow::ensure!(n == 1, "task #{id} was answered or asked something new meanwhile");
            self.add_answer(id, "answer", t.question.as_deref(), label, "jazari", now)
        })
    }

    /// A routine decision that the team made by itself on a blocked task's question: like
    /// [`Store::auto_answer`], but the brief names the option, who decided and why, so the next
    /// run acts on it as on a picked option. The founder can still change it with an answer while
    /// the task is queued.
    /// `record` is added to the brief after the decision, such as the decision record that the
    /// next run commits.
    pub fn team_decides(&self, id: i64, label: &str, by: &str, why: &str, record: &str, now: f64) -> anyhow::Result<()> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(t.status == "blocked" && t.question.is_some(), "task #{id} has no question waiting");
        anyhow::ensure!(!self.is_hard_line(id)?, "task #{id} asks a hard-line question, which only the founder decides");
        let question = t.question.as_deref().unwrap_or("");
        let n = picked_option(question, label).map_or_else(|| "?".to_string(), |(n, _)| n);
        let record = if record.trim().is_empty() { String::new() } else { format!("\n\n{}", record.trim()) };
        let brief = format!("{}\n\nYou asked: {question}\nThe team chose option {n}: \"{label}\" (decided by {by}). Why: {why}{record}", t.brief);
        // Only the question that the team looked at takes the decision: a founder's answer or a
        // new question that came meanwhile wins.
        self.atomically(|| {
            let n = self.conn.execute(
                "UPDATE tasks SET status = 'queued', brief = ?2, question = NULL, approval = NULL, attempts = 0, answered_by = 'jazari', auto_answers = auto_answers + 1, updated = ?3
                 WHERE id = ?1 AND status = 'blocked' AND approval IS NULL AND hard_line = 0 AND question IS ?4",
                params![id, brief.trim(), now, t.question],
            )?;
            anyhow::ensure!(n == 1, "task #{id} was answered or asked something new meanwhile");
            self.add_answer(id, "answer", t.question.as_deref(), label, "jazari", now)
        })
    }

    /// Whether jazari may answer routine worker questions for a product. On unless turned off.
    pub fn auto_answers_on(&self, product: &str) -> anyhow::Result<bool> {
        Ok(self.get(&format!("auto_answers:{product}"))?.as_deref() != Some("off"))
    }

    pub fn set_auto_answers(&self, product: &str, on: bool) -> anyhow::Result<()> {
        anyhow::ensure!(self.product(product)?.is_some(), "no product called {product}");
        self.put(&format!("auto_answers:{product}"), if on { "on" } else { "off" })
    }

    /// Whether jazari runs a product's CI on GitHub for its task branches. Off unless turned on.
    pub fn ci_on(&self, product: &str) -> anyhow::Result<bool> {
        Ok(self.get(&format!("ci:{product}"))?.as_deref() == Some("on"))
    }

    pub fn set_ci(&self, product: &str, on: bool) -> anyhow::Result<()> {
        anyhow::ensure!(self.product(product)?.is_some(), "no product called {product}");
        self.put(&format!("ci:{product}"), if on { "on" } else { "off" })
    }

    pub fn task(&self, id: i64) -> anyhow::Result<Option<Task>> {
        Ok(self.conn.query_row(&format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"), [id], task_from).optional()?)
    }

    /// The queued task to run next: highest priority first, then oldest, among those whose
    /// `after_task` has landed.
    /// Runs raw SQL, so a test can break the database on purpose.
    #[cfg(test)]
    pub fn execute_for_tests(&self, sql: &str) {
        self.conn.execute_batch(sql).unwrap();
    }

    #[cfg(test)]
    pub fn next_task(&self) -> anyhow::Result<Option<Task>> {
        self.next_task_except(&[])
    }

    /// The next task, skipping the products listed (held after a failure to set them up).
    #[cfg(test)]
    pub fn next_task_except(&self, held: &[String]) -> anyhow::Result<Option<Task>> {
        Ok(self.ready_tasks_except(held)?.into_iter().next())
    }

    /// Every task that may start now, in queue order: queued, its `after_task` landed, and its
    /// product not in `held`. Blocked, cancelled and running tasks are never in it.
    pub fn ready_tasks_except(&self, held: &[String]) -> anyhow::Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE status = 'queued'
             AND (after_task IS NULL OR after_task IN (SELECT id FROM tasks WHERE landed = 1))
             ORDER BY priority DESC, id"
        ))?;
        let rows = st.query_map([], task_from)?.collect::<Result<Vec<Task>, _>>()?;
        Ok(rows.into_iter().filter(|t| !held.contains(&t.product)).collect())
    }

    /// A task's work is on the default branch (or it had nothing to merge).
    pub fn land(&self, id: i64) -> anyhow::Result<()> {
        self.conn.execute("UPDATE tasks SET landed = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Every task that worked on `branch` has landed: the branch is merged.
    pub fn land_branch(&self, branch: &str) -> anyhow::Result<()> {
        self.conn.execute("UPDATE tasks SET landed = 1 WHERE branch = ?1", [branch])?;
        Ok(())
    }

    pub fn tasks(&self, product: Option<&str>, limit: usize) -> anyhow::Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE ?1 IS NULL OR product = ?1
             ORDER BY CASE status WHEN 'running' THEN 0 WHEN 'blocked' THEN 1 WHEN 'queued' THEN 2 ELSE 3 END, priority DESC, id DESC LIMIT ?2"
        ))?;
        let rows = st.query_map(params![product, limit as i64], task_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_status(&self, id: i64, status: &str, summary: Option<&str>, branch: Option<&str>, now: f64) -> anyhow::Result<()> {
        anyhow::ensure!(STATUSES.contains(&status), "not a task status: {status}");
        self.conn.execute(
            "UPDATE tasks SET status = ?2, summary = COALESCE(?3, summary), branch = COALESCE(?4, branch), updated = ?5 WHERE id = ?1",
            params![id, status, summary, branch, now],
        )?;
        Ok(())
    }

    /// Cancels a task that is queued, blocked or running. Returns the task as it was, and the
    /// queued tasks that wait for it to land, which can't start now.
    pub fn cancel(&self, id: i64, now: f64) -> anyhow::Result<(Task, Vec<i64>)> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(matches!(t.status.as_str(), "queued" | "blocked" | "running"), "task #{id} is {} already, so there is nothing to cancel", t.status);
        self.conn.execute(
            "UPDATE tasks SET status = ?2, question = NULL, approval = NULL, summary = 'Cancelled by the founder.', updated = ?3 WHERE id = ?1",
            params![id, CANCELLED, now],
        )?;
        let mut st = self.conn.prepare("SELECT id FROM tasks WHERE after_task = ?1 AND status = 'queued' ORDER BY id")?;
        let waiting = st.query_map([id], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
        Ok((t, waiting))
    }

    /// Closes a product: it leaves the lists, and its queued, blocked and running tasks are
    /// cancelled. Its repo, its tasks and its history stay. Returns the tasks that ran, whose
    /// workers the caller stops.
    pub fn close_product(&self, product: &str, now: f64) -> anyhow::Result<Vec<Task>> {
        let n = self.conn.execute("UPDATE products SET archived = 1 WHERE name = ?1 AND archived = 0", [product])?;
        anyhow::ensure!(n == 1, "no open product called {product}");
        let open: Vec<Task> = self.tasks(Some(product), 10_000)?.into_iter().filter(|t| matches!(t.status.as_str(), "queued" | "blocked" | "running" | PAUSED)).collect();
        for t in &open {
            self.conn.execute(
                "UPDATE tasks SET status = ?2, question = NULL, approval = NULL, summary = 'Cancelled: the product was closed.', updated = ?3 WHERE id = ?1",
                params![t.id, CANCELLED, now],
            )?;
        }
        Ok(open.into_iter().filter(|t| t.status == "running").collect())
    }

    /// Pauses a queued, blocked or running task. Returns the task as it was.
    pub fn pause_task(&self, id: i64, now: f64) -> anyhow::Result<Task> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(matches!(t.status.as_str(), "queued" | "blocked" | "running"), "task #{id} is {}, so there is nothing to pause", t.status);
        self.conn.execute("UPDATE tasks SET status = ?2, updated = ?3 WHERE id = ?1", params![id, PAUSED, now])?;
        Ok(t)
    }

    /// Queues a paused task again. A paused question or approval comes back as it was.
    pub fn resume_task(&self, id: i64, now: f64) -> anyhow::Result<Task> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(t.status == PAUSED, "task #{id} is {}, not paused", t.status);
        let back = if t.question.is_some() || t.approval.is_some() { "blocked" } else { "queued" };
        self.conn.execute("UPDATE tasks SET status = ?2, updated = ?3 WHERE id = ?1", params![id, back, now])?;
        Ok(t)
    }

    /// Queues a failed or cancelled task again, with its attempts reset.
    pub fn retry(&self, id: i64, now: f64) -> anyhow::Result<Task> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        // A queued task that waits for another task: the founder ends the wait, and it starts.
        if t.status == "queued" && t.after_task.is_some() {
            self.conn.execute("UPDATE tasks SET after_task = NULL, updated = ?2 WHERE id = ?1", params![id, now])?;
            for key in wait_keys(id) {
                self.put(&key, "")?;
            }
            return Ok(t);
        }
        anyhow::ensure!(
            matches!(t.status.as_str(), "failed" | CANCELLED),
            "task #{id} is {}. Only a failed or cancelled task, or a queued task that waits for another task, can be tried again{}",
            t.status,
            if t.status == "blocked" { "; this one waits for your answer (/answer)" } else { "" }
        );
        self.conn.execute("UPDATE tasks SET status = 'queued', attempts = 0, updated = ?2 WHERE id = ?1", params![id, now])?;
        Ok(t)
    }

    /// Moves a queued task to the top of its product's queue: one above the highest priority of
    /// the product's other queued tasks. Returns the new priority.
    pub fn top(&self, id: i64, now: f64) -> anyhow::Result<i64> {
        let t = self.task(id)?.ok_or_else(|| anyhow::anyhow!("no task #{id}"))?;
        anyhow::ensure!(t.status == "queued", "task #{id} is {}, not queued, so it has no place in the queue", t.status);
        let highest: Option<i64> = self.conn.query_row(
            "SELECT MAX(priority) FROM tasks WHERE product = ?1 AND status = 'queued' AND id != ?2",
            params![t.product, id],
            |r| r.get(0),
        )?;
        let priority = highest.map_or(t.priority, |h| (h + 1).max(t.priority));
        self.nested(|| {
            self.conn.execute("UPDATE tasks SET priority = ?2, updated = ?3 WHERE id = ?1", params![id, priority, now])?;
            if priority == t.priority { Ok(()) } else { self.record_priority(&t, priority, &answer_source(), now) }
        })?;
        Ok(priority)
    }

    /// Counts one more failed attempt and returns the new count.
    pub fn bump_attempts(&self, id: i64) -> anyhow::Result<i64> {
        self.conn.execute("UPDATE tasks SET attempts = attempts + 1 WHERE id = ?1", [id])?;
        Ok(self.conn.query_row("SELECT attempts FROM tasks WHERE id = ?1", [id], |r| r.get(0))?)
    }

    /// Tasks left `running` by a supervisor that died go back in the queue.
    pub fn requeue_running(&self, now: f64) -> anyhow::Result<usize> {
        Ok(self.conn.execute("UPDATE tasks SET status = 'queued', updated = ?1 WHERE status = 'running'", [now])?)
    }

    /// Records a finished run and returns its id.
    pub fn add_run(&self, r: &Run) -> anyhow::Result<i64> {
        self.conn.execute(
            "INSERT INTO runs (task, started, ended, outcome, session, input, output, cache_read, used_5h, used_7d, estimate, token, counted, model, effort)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![r.task, r.started, r.ended, r.outcome, r.session, r.input, r.output, r.cache_read, r.used_5h, r.used_7d, r.estimate, r.token, r.counted, r.model, r.effort],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Records one of jazari's own model calls on the host.
    pub fn add_host_call(&self, c: &HostCall) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO host_calls (at, kind, token, input, output) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![c.at, c.kind, c.token, c.input, c.output],
        )?;
        Ok(())
    }

    /// Whether the product already has this task: the same title (ignoring case and punctuation)
    /// anywhere, or a title sharing most of its words with a task still open or with work done in
    /// the last [`RECENT_DONE_SECS`]. The done work counts too, so that an improvement job does not
    /// queue a reworded copy of a fix that has just landed.
    pub fn has_similar(&self, product: &str, title: &str, now: f64) -> anyhow::Result<bool> {
        let norm = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let want = norm(title);
        let words = title_words(title);
        let mut st = self.conn.prepare("SELECT title, status, kind, updated FROM tasks WHERE product = ?1 AND status != 'failed'")?;
        let rows = st
            .query_map([product], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.iter().any(|(t, status, kind, updated)| {
            let recent_work = kind == "work" && now - updated <= RECENT_DONE_SECS;
            norm(t) == want || ((status != "done" || recent_work) && overlap(&words, &title_words(t)) >= 0.6)
        }))
    }

    /// Queued tasks of every product.
    pub fn queued_all(&self) -> anyhow::Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM tasks WHERE status = 'queued'", [], |r| r.get(0))?)
    }

    /// Queued tasks of a product.
    pub fn queued(&self, product: &str) -> anyhow::Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM tasks WHERE product = ?1 AND status = 'queued'", [product], |r| r.get(0))?)
    }

    /// Records one judgment of a role's work: by the evaluator, a reviewer or the harness checks.
    /// `version` is the role's prompt version when it did the work.
    #[allow(clippy::too_many_arguments)]
    pub fn add_eval(&self, task: i64, role: &str, stage: &str, passed: bool, score: Option<i64>, failed: &str, now: f64, version: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO evals (task, role, stage, passed, score, failed, at, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![task, role, stage, passed, score, failed, now, version],
        )?;
        Ok(())
    }

    /// A role's evaluator judgments split by version: (passed, total) for `current`, then for
    /// every other version.
    pub fn version_split(&self, role: &str, current: &str) -> anyhow::Result<(i64, i64, i64, i64)> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(CASE WHEN version = ?2 THEN passed END), 0), COUNT(CASE WHEN version = ?2 THEN 1 END),
                    COALESCE(SUM(CASE WHEN version != ?2 THEN passed END), 0), COUNT(CASE WHEN version != ?2 THEN 1 END)
             FROM evals WHERE role = ?1 AND stage = 'eval'",
            params![role, current],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?)
    }

    pub fn add_choice_result(&self, c: &ChoiceResult) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO choice_results (task, branch, bucket, role, model, effort, planned, passed, rework, tokens, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![c.task, c.branch, c.bucket, c.role, c.model, c.effort, c.planned, c.passed, c.rework, c.tokens, c.at],
        )?;
        Ok(())
    }

    /// Whether a branch already has its result: only its first evaluation counts.
    pub fn has_choice_result(&self, branch: &str) -> anyhow::Result<bool> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM choice_results WHERE branch = ?1", [branch], |r| r.get::<_, i64>(0))? > 0)
    }

    /// Counts one more fix round on a branch's result.
    pub fn add_rework(&self, branch: &str) -> anyhow::Result<()> {
        self.conn.execute("UPDATE choice_results SET rework = rework + 1 WHERE id = (SELECT MAX(id) FROM choice_results WHERE branch = ?1)", [branch])?;
        Ok(())
    }

    /// The last `n` results of a bucket and role on one planned rung, newest first:
    /// (passed, rework).
    pub fn choice_results(&self, bucket: &str, role: &str, planned: usize, n: usize) -> anyhow::Result<Vec<(bool, i64)>> {
        let mut st = self.conn.prepare("SELECT passed, rework FROM choice_results WHERE bucket = ?1 AND role = ?2 AND planned = ?3 ORDER BY id DESC LIMIT ?4")?;
        let rows = st.query_map(params![bucket, role, planned as i64, n as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The input and output tokens of a task's runs.
    pub fn task_tokens(&self, task: i64) -> anyhow::Result<i64> {
        Ok(self.conn.query_row("SELECT COALESCE(SUM(MAX(input, 0) + MAX(output, 0)), 0) FROM runs WHERE task = ?1", [task], |r| r.get(0))?)
    }

    /// How much the 5-hour window rose over each of the newest `n` runs of `model`: the run's
    /// reading less the reading of the run before it on the same token. A fall means the window
    /// reset between them, so it is left out.
    pub fn window_rises(&self, model: &str, n: usize) -> anyhow::Result<Vec<f64>> {
        let mut st = self.conn.prepare(
            "SELECT r.used_5h - (SELECT p.used_5h FROM runs p WHERE p.id < r.id AND COALESCE(p.token, 'default') = COALESCE(r.token, 'default') AND p.used_5h IS NOT NULL ORDER BY p.id DESC LIMIT 1)
             FROM runs r WHERE r.model = ?1 AND r.used_5h IS NOT NULL ORDER BY r.id DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![model, n as i64], |r| r.get::<_, Option<f64>>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?.into_iter().flatten().filter(|d| *d >= 0.0).collect())
    }

    /// Writes the model, effort and reason for a task when they changed. The task's `updated`
    /// time stays, because the scheduler reads it as the time the task started to wait.
    pub fn set_choice(&self, id: i64, model: Option<&str>, effort: Option<&str>, why: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE tasks SET model = ?2, effort = ?3, model_why = ?4 WHERE id = ?1 AND (model IS NOT ?2 OR effort IS NOT ?3 OR model_why IS NOT ?4)",
            params![id, model, effort, why],
        )?;
        Ok(())
    }

    /// Per role and stage: judgments, how many passed, the average score.
    pub fn quality(&self) -> anyhow::Result<Vec<Quality>> {
        let mut st = self.conn.prepare(
            "SELECT role, stage, COUNT(*), SUM(passed), AVG(score) FROM evals GROUP BY role, stage ORDER BY role, stage",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Runs `f` in one transaction: all of its changes land, or none do.
    pub fn atomically<T>(&self, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f() {
            Ok(v) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// Runs `f` in a savepoint, so all of its changes are kept or none are. It also works inside a
    /// transaction that is already open, and [`Store::atomically`] does not.
    fn nested<T>(&self, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
        self.conn.execute_batch("SAVEPOINT nested")?;
        match f() {
            Ok(v) => {
                self.conn.execute_batch("RELEASE nested")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK TO nested; RELEASE nested");
                Err(e)
            }
        }
    }

    // ---------- the founder's signals and preferences ----------

    /// Stores something the founder said. Secrets are redacted first, because the learner sends
    /// signals to a model and the text is kept.
    pub fn add_signal(&self, product: &str, source: &str, text: &str, now: f64) -> anyhow::Result<i64> {
        self.conn.execute("INSERT INTO signals (product, source, text, at) VALUES (?1, ?2, ?3, ?4)", params![product, source, super::telegram::redact(text.trim()), now])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn pending_signals(&self, limit: usize) -> anyhow::Result<Vec<Signal>> {
        let mut st = self.conn.prepare("SELECT id, product, source, text FROM signals WHERE done = 0 ORDER BY id LIMIT ?1")?;
        let rows = st.query_map([limit as i64], |r| Ok(Signal { id: r.get(0)?, product: r.get(1)?, source: r.get(2)?, text: r.get(3)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn signals_done(&self, ids: &[i64]) -> anyhow::Result<()> {
        for id in ids {
            self.conn.execute("UPDATE signals SET done = 1 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_pref(&self, product: &str, area: &str, rule: &str, explicit: bool, status: &str, supersedes: Option<i64>, note: &str, now: f64) -> anyhow::Result<i64> {
        anyhow::ensure!(PREF_STATUSES.contains(&status), "not a preference status: {status}");
        self.conn.execute(
            "INSERT INTO prefs (product, area, rule, explicit, status, supersedes, note, created, last_seen) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![product, area, rule.trim(), explicit, status, supersedes, note, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn pref(&self, id: i64) -> anyhow::Result<Option<Pref>> {
        Ok(self.conn.query_row(&format!("SELECT {PREF_COLUMNS} FROM prefs WHERE id = ?1"), [id], pref_from).optional()?)
    }

    /// Preferences with one of these statuses: for a product (with the global ones), or all.
    pub fn prefs(&self, product: Option<&str>, statuses: &[&str]) -> anyhow::Result<Vec<Pref>> {
        let mut st = self.conn.prepare(&format!("SELECT {PREF_COLUMNS} FROM prefs WHERE ?1 IS NULL OR product = ?1 OR product = '*' ORDER BY area, id"))?;
        let rows = st.query_map([product], pref_from)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().filter(|p| statuses.contains(&p.status.as_str())).collect())
    }

    /// One more sighting of a preference: its count goes up and it counts as confirmed now.
    pub fn bump_pref(&self, id: i64, explicit: bool, now: f64) -> anyhow::Result<i64> {
        self.conn.execute("UPDATE prefs SET count = count + 1, explicit = MAX(explicit, ?2), last_seen = ?3 WHERE id = ?1", params![id, explicit, now])?;
        Ok(self.conn.query_row("SELECT count FROM prefs WHERE id = ?1", [id], |r| r.get(0))?)
    }

    pub fn set_pref_status(&self, id: i64, status: &str, now: f64) -> anyhow::Result<()> {
        anyhow::ensure!(PREF_STATUSES.contains(&status), "not a preference status: {status}");
        let n = self.conn.execute("UPDATE prefs SET status = ?2, last_seen = MAX(last_seen, CASE WHEN ?2 = 'active' THEN ?3 ELSE last_seen END) WHERE id = ?1", params![id, status, now])?;
        anyhow::ensure!(n == 1, "no preference #{id}");
        Ok(())
    }

    // ---------- lessons from rework ----------

    pub fn add_lesson(&self, product: &str, area: &str, lesson: &str, task: Option<i64>, now: f64) -> anyhow::Result<i64> {
        self.conn.execute("INSERT INTO lessons (product, area, lesson, task, at) VALUES (?1, ?2, ?3, ?4, ?5)", params![product, area, lesson.trim(), task, now])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The newest lessons of a product, at most `n`.
    pub fn lessons(&self, product: &str, n: usize) -> anyhow::Result<Vec<Lesson>> {
        let mut st = self.conn.prepare("SELECT id, product, area, lesson FROM lessons WHERE product = ?1 ORDER BY id DESC LIMIT ?2")?;
        let rows = st.query_map(params![product, n as i64], |r| Ok(Lesson { id: r.get(0)?, product: r.get(1)?, area: r.get(2)?, lesson: r.get(3)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The input and output tokens of the worker runs that ended at `t` or later. Cached reads are
    /// not counted.
    #[cfg(test)]
    pub fn tokens_since(&self, t: f64) -> anyhow::Result<u64> {
        let n: i64 = self.conn.query_row("SELECT COALESCE(SUM(MAX(input, 0) + MAX(output, 0)), 0) FROM runs WHERE ended >= ?1", [t], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// The input and output tokens that jazari used on one Claude token from `t` on: its worker
    /// runs that ended then or later, and its own model calls on the host. A run with no known
    /// usage ([`ESTIMATED`]) counts its estimate. A run or call recorded without a token ran on
    /// the default one. Cached reads are not counted.
    pub fn tokens_since_on(&self, t: f64, token: &str) -> anyhow::Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT
               (SELECT COALESCE(SUM(MAX(input, 0) + MAX(output, 0) + CASE WHEN counted = ?4 THEN MAX(COALESCE(estimate, 0), 0) ELSE 0 END), 0)
                FROM runs WHERE ended >= ?1 AND COALESCE(token, ?3) = ?2)
             + (SELECT COALESCE(SUM(MAX(input, 0) + MAX(output, 0)), 0) FROM host_calls WHERE at >= ?1 AND COALESCE(token, ?3) = ?2)",
            params![t, token, super::limits::DEFAULT_TOKEN, ESTIMATED],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// The tokens of jazari's own model calls of one kind (such as `control`) since `t`, on every
    /// Claude token. Cached reads are not counted.
    pub fn host_tokens_since(&self, kind: &str, t: f64) -> anyhow::Result<i64> {
        let n: i64 = self.conn.query_row("SELECT COALESCE(SUM(MAX(input, 0) + MAX(output, 0)), 0) FROM host_calls WHERE kind = ?1 AND at >= ?2", params![kind, t], |r| r.get(0))?;
        Ok(n.max(0))
    }

    /// A task's worker runs, oldest first.
    pub fn runs_for(&self, task: i64) -> anyhow::Result<Vec<Run>> {
        let mut st = self.conn.prepare("SELECT task, started, ended, outcome, session, input, output, cache_read, used_5h, used_7d, estimate, token, counted, model, effort FROM runs WHERE task = ?1 ORDER BY id")?;
        let rows = st.query_map([task], |r| {
            Ok(Run {
                task: r.get(0)?,
                started: r.get(1)?,
                ended: r.get(2)?,
                outcome: r.get(3)?,
                session: r.get(4)?,
                input: r.get(5)?,
                output: r.get(6)?,
                cache_read: r.get(7)?,
                used_5h: r.get(8)?,
                used_7d: r.get(9)?,
                estimate: r.get(10)?,
                token: r.get(11)?,
                counted: r.get(12)?,
                model: r.get(13)?,
                effort: r.get(14)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What the newest `limit` runs cost, newest first. A run that a usage limit refused, that
    /// reported no tokens, or that stopped before its final report says nothing sure about cost,
    /// so it is left out.
    pub fn cost_history(&self, limit: usize) -> anyhow::Result<Vec<CostSample>> {
        let mut st = self.conn.prepare(
            "SELECT t.kind, t.role, t.kind = 'work' AND t.round > 0, MAX(r.input, 0) + MAX(r.output, 0), LENGTH(t.brief), COALESCE(r.model, '')
             FROM runs r JOIN tasks t ON t.id = r.task
             WHERE r.outcome != 'limited' AND r.input + r.output > 0 AND r.counted IS NULL
             ORDER BY r.id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(CostSample { kind: r.get(0)?, role: r.get(1)?, fix: r.get(2)?, tokens: r.get::<_, i64>(3)?.max(0) as u64, brief_len: r.get::<_, i64>(4)?.max(0) as usize, model: r.get(5)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A task's gate judgments, oldest first.
    pub fn judgments(&self, task: i64) -> anyhow::Result<Vec<Judgment>> {
        let mut st = self.conn.prepare("SELECT stage, passed, score, failed, at FROM evals WHERE task = ?1 ORDER BY id")?;
        let rows = st.query_map([task], |r| Ok(Judgment { stage: r.get(0)?, passed: r.get(1)?, score: r.get(2)?, failed: r.get(3)?, at: r.get(4)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The tasks that a task queued (its follow-ups, judgments and fixes).
    pub fn children(&self, task: i64) -> anyhow::Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!("SELECT {TASK_COLUMNS} FROM tasks WHERE parent = ?1 ORDER BY id"))?;
        let rows = st.query_map([task], task_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_reply(&self, task: i64, what: &str, text: &str, typed: bool, now: f64) -> anyhow::Result<()> {
        self.conn.execute("INSERT INTO replies (task, what, text, typed, at) VALUES (?1, ?2, ?3, ?4, ?5)", params![task, what, text, typed, now])?;
        Ok(())
    }

    /// A task's replies, oldest first; with `task` None, every reply not yet in the audit record.
    pub fn replies(&self, task: Option<i64>) -> anyhow::Result<Vec<Reply>> {
        let mut st = self.conn.prepare("SELECT id, task, what, text, typed, at FROM replies WHERE (?1 IS NULL AND audited = 0) OR task = ?1 ORDER BY id")?;
        let rows = st.query_map([task], |r| Ok(Reply { id: r.get(0)?, task: r.get(1)?, what: r.get(2)?, text: r.get(3)?, typed: r.get(4)?, at: r.get(5)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn replies_audited(&self, ids: &[i64]) -> anyhow::Result<()> {
        for id in ids {
            self.conn.execute("UPDATE replies SET audited = 1 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Lessons not yet written into the product's repo.
    pub fn unrecorded_lessons(&self, product: &str) -> anyhow::Result<Vec<Lesson>> {
        let mut st = self.conn.prepare("SELECT id, product, area, lesson FROM lessons WHERE product = ?1 AND recorded = 0 ORDER BY id")?;
        let rows = st.query_map([product], |r| Ok(Lesson { id: r.get(0)?, product: r.get(1)?, area: r.get(2)?, lesson: r.get(3)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn lessons_recorded(&self, ids: &[i64]) -> anyhow::Result<()> {
        for id in ids {
            self.conn.execute("UPDATE lessons SET recorded = 1 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Failed judgment criteria of a product since `since`, with how often each failed.
    pub fn failing_criteria(&self, product: &str, since: f64) -> anyhow::Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare(
            "SELECT e.failed FROM evals e JOIN tasks t ON t.id = e.task WHERE t.product = ?1 AND e.passed = 0 AND e.at >= ?2 AND e.failed != ''",
        )?;
        let rows = st.query_map(params![product, since], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        let mut counts: std::collections::BTreeMap<String, i64> = Default::default();
        for failed in rows {
            for c in failed.split("; ").map(str::trim).filter(|c| !c.is_empty()) {
                *counts.entry(c.to_string()).or_default() += 1;
            }
        }
        let mut out: Vec<_> = counts.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(out)
    }

    /// Every gate judgment since a Unix time, in all products, oldest first.
    pub fn evals_since(&self, since: f64) -> anyhow::Result<Vec<Judged>> {
        let mut st = self.conn.prepare("SELECT role, stage, passed, score, failed, at FROM evals WHERE at > ?1 ORDER BY at, id")?;
        let rows = st.query_map([since], |r| Ok(Judged { role: r.get(0)?, stage: r.get(1)?, passed: r.get(2)?, score: r.get(3)?, failed: r.get(4)?, at: r.get(5)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn counts(&self) -> anyhow::Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare("SELECT status, COUNT(*) FROM tasks GROUP BY status ORDER BY status")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn put(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn.execute("INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
        Ok(())
    }

    /// Deletes a key and returns its value. One statement, so two processes can't both get it.
    pub fn take(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self.conn.query_row("DELETE FROM kv WHERE key = ?1 RETURNING value", [key], |r| r.get(0)).optional()?)
    }

    /// Every key that starts with `prefix`, with its value.
    pub fn with_prefix(&self, prefix: &str) -> anyhow::Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM kv WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key")?;
        let rows = stmt.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.conn.execute("DELETE FROM kv WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn add_discussion(&self, product: &str, task: Option<i64>, title: &str, now: f64) -> anyhow::Result<i64> {
        self.conn.execute("INSERT INTO discussions (product, task, title, created, updated) VALUES (?1, ?2, ?3, ?4, ?4)", params![product, task, title, now])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn discussion(&self, id: i64) -> anyhow::Result<Option<Discussion>> {
        Ok(self.conn.query_row(&format!("SELECT {DISCUSSION_COLUMNS} FROM discussions WHERE id = ?1"), [id], discussion_from).optional()?)
    }

    /// The discussions, the most recently changed first. With `open`, only the open ones.
    pub fn discussions(&self, open: bool, limit: usize) -> anyhow::Result<Vec<Discussion>> {
        let mut st = self.conn.prepare(&format!("SELECT {DISCUSSION_COLUMNS} FROM discussions WHERE ?1 = 0 OR status = 'open' ORDER BY updated DESC, id DESC LIMIT ?2"))?;
        let rows = st.query_map(params![open, limit as i64], discussion_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The open discussion about a task, or about the whole product when `task` is none.
    pub fn open_discussion(&self, product: &str, task: Option<i64>) -> anyhow::Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM discussions WHERE status = 'open' AND product = ?1 AND task IS ?2 ORDER BY updated DESC, id DESC LIMIT 1",
                params![product, task],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Sets a discussion's status, or with none only marks it as changed now.
    pub fn touch_discussion(&self, id: i64, status: Option<&str>, now: f64) -> anyhow::Result<()> {
        if let Some(s) = status {
            anyhow::ensure!(DISCUSSION_STATUSES.contains(&s), "not a discussion status: {s}");
        }
        let n = self.conn.execute("UPDATE discussions SET status = COALESCE(?2, status), updated = ?3 WHERE id = ?1", params![id, status, now])?;
        anyhow::ensure!(n == 1, "no discussion {id}");
        Ok(())
    }

    /// Adds a turn, and marks the discussion as changed now.
    pub fn add_discussion_turn(&self, discussion: i64, who: &str, text: &str, settle: &str, now: f64) -> anyhow::Result<()> {
        anyhow::ensure!(matches!(who, "founder" | "jazari"), "a turn is the founder's or jazari's, not {who:?}");
        self.conn.execute("INSERT INTO discussion_turns (discussion, who, text, settle, at) VALUES (?1, ?2, ?3, ?4, ?5)", params![discussion, who, text, settle, now])?;
        self.touch_discussion(discussion, None, now)
    }

    /// Records what a chat reply belongs to, in place of an earlier record for it.
    pub fn link_chat_message(&self, l: &ChatLink, now: f64) -> anyhow::Result<()> {
        let bot = if l.bot.is_empty() { super::accounts::DEFAULT } else { l.bot.as_str() };
        self.conn.execute(
            "INSERT OR REPLACE INTO chat_links (bot, chat_message_id, message, task, discussion, body, buttons, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![bot, l.chat_message_id, l.message, l.task, l.discussion, l.body, serde_json::to_string(&l.buttons)?, now],
        )?;
        Ok(())
    }

    /// What the chat reply `chat_message_id` of the saved bot `bot` belongs to, when jazari
    /// recorded it. Another bot's reply with the same message id never matches.
    pub fn chat_link(&self, bot: &str, chat_message_id: i64) -> anyhow::Result<Option<ChatLink>> {
        Ok(self
            .conn
            .query_row(
                "SELECT chat_message_id, message, task, discussion, body, buttons, bot FROM chat_links WHERE bot = ?1 AND chat_message_id = ?2",
                params![bot, chat_message_id],
                |r| {
                    let buttons: String = r.get(5)?;
                    Ok(ChatLink { chat_message_id: r.get(0)?, message: r.get(1)?, task: r.get(2)?, discussion: r.get(3)?, body: r.get(4)?, buttons: serde_json::from_str(&buttons).unwrap_or_default(), bot: r.get(6)? })
                },
            )
            .optional()?)
    }

    /// A discussion's turns, oldest first.
    pub fn discussion_turns(&self, discussion: i64) -> anyhow::Result<Vec<DiscussionTurn>> {
        let mut st = self.conn.prepare("SELECT who, text, settle, at FROM discussion_turns WHERE discussion = ?1 ORDER BY id")?;
        let rows = st.query_map([discussion], |r| Ok(DiscussionTurn { who: r.get(0)?, text: r.get(1)?, settle: r.get(2)?, at: r.get(3)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// A task title without a step number in front. A plan often names its tasks `Day 1.2: do x`, and
/// jazari adds `Fix: ` or `Review: ` in front of a title. So the number moves to the end, and a
/// title keeps one colon at most: `Day 1.2: split the README` becomes
/// `Split the README (day 1, step 2)`.
pub fn plain_title(title: &str) -> String {
    let title = title.trim();
    let (head, rest) = match title.split_once(':') {
        Some((head, rest)) if !rest.trim().is_empty() => (head.trim(), rest.trim()),
        _ => return title.to_string(),
    };
    let lower = head.to_lowercase();
    let number = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let step = if let Some(n) = lower.strip_prefix("day ") {
        match n.trim().split_once('.') {
            Some((day, step)) if number(day) && number(step) => format!("day {day}, step {step}"),
            None if number(n.trim()) => format!("day {}", n.trim()),
            _ => return title.to_string(),
        }
    } else if let Some(n) = lower.strip_prefix("step ").map(str::trim).filter(|n| number(n)) {
        format!("step {n}")
    } else {
        return title.to_string();
    };
    let mut chars = rest.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    format!("{first}{} ({step})", chars.as_str())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_step_number_moves_to_the_end_of_a_title() {
        assert_eq!(plain_title("Day 1.2: split the README into docs/"), "Split the README into docs/ (day 1, step 2)");
        assert_eq!(plain_title("Day 3: ship it"), "Ship it (day 3)");
        assert_eq!(plain_title("Step 4: add tests"), "Add tests (step 4)");
        for kept in ["Fix: Login", "Plan: notes", "Day one: x", "Day 1.2:", "  Make the link check work  "] {
            assert_eq!(plain_title(kept), kept.trim(), "{kept}");
        }
    }

    use super::*;

    #[test]
    fn set_priority_writes_one_audit_entry() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Add OAuth login", priority: 2, ..Default::default() }, 0.0).unwrap();
        let change = s.set_priority(id, 7, "terminal", 5.0).unwrap();
        assert_eq!(change, PriorityChange { task: id, from: 2, to: 7 });
        assert_eq!(s.task(id).unwrap().unwrap().priority, 7);
        assert_eq!(s.set_priority(id, 7, "terminal", 6.0).unwrap(), PriorityChange { task: id, from: 7, to: 7 }, "the same priority changes nothing");

        let pending = super::super::feed::unaudited(&s).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].audit_kind(), pending[0].task), ("priority", Some(id)));
        assert_eq!(pending[0].audit_data(), serde_json::json!({ "task": id, "from": 2, "to": 7, "by": "terminal", "at": 5.0 }));
        super::super::feed::mark_audited(&s, &[pending[0].id]).unwrap();
        assert!(super::super::feed::unaudited(&s).unwrap().is_empty(), "each change reaches the audit record once");

        assert!(s.set_priority(id, PRIORITY_LIMIT + 1, "terminal", 7.0).is_err());
        assert!(s.set_priority(id, 1, " ", 7.0).is_err(), "a change says where it came from");
        assert!(s.set_priority(99, 1, "terminal", 7.0).is_err());
        s.set_status(id, "done", None, None, 8.0).unwrap();
        assert!(s.set_priority(id, 1, "terminal", 9.0).is_err(), "done work has no place in the queue");

        s.add_task(&NewTask { product: "shop", role: "engineer", title: "Write the billing report", priority: 3, ..Default::default() }, 0.0).unwrap();
        let other = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Clean up the logs", ..Default::default() }, 0.0).unwrap();
        assert_eq!(s.top(other, 10.0).unwrap(), 4);
        assert_eq!(super::super::feed::unaudited(&s).unwrap().iter().map(|e| e.task).collect::<Vec<_>>(), [Some(other)], "top is audited too");
    }

    #[test]
    fn a_follow_up_never_outranks_its_milestone_task() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let add = |role: &str, title: &str, priority: i64, parent: Option<i64>| {
            s.add_task(&NewTask { product: "shop", role, title, priority, parent, ..Default::default() }, 0.0).unwrap()
        };
        let plan = add("chief-of-staff", "Plan: notes", 100, None);
        let m1 = add("engineer", "Notes skeleton", 99, Some(plan));
        let m2 = add("engineer", "Notes search engine", 99, Some(plan));
        assert_eq!(s.task(m1).unwrap().unwrap().priority, 99, "a milestone task keeps its priority");
        assert_eq!(s.milestone_of(plan).unwrap(), None, "a child of the planning task is a milestone task");
        assert_eq!(s.milestone_of(m1).unwrap().map(|m| m.id), Some(m1));

        // A worker asks for more than its milestone task has; the queue keeps it below.
        let f = add("qa-engineer", "Test the skeleton", 150, Some(m1));
        assert_eq!(s.task(f).unwrap().unwrap().priority, 99);
        let ff = add("engineer", "Speed up the skeleton tests", 120, Some(f));
        assert_eq!((s.task(ff).unwrap().unwrap().priority, s.milestone_of(ff).unwrap().map(|m| m.id)), (99, Some(m1)), "a follow-up of a follow-up has the same milestone task");
        let low = add("engineer", "Document the skeleton", 3, Some(m1));
        assert_eq!(s.task(low).unwrap().unwrap().priority, 3, "a lower priority stays");
        // Judgments and fixes of a branch keep running first.
        let review = s.add_task(&NewTask { product: "shop", role: "reviewer", title: "Review: Notes skeleton", priority: 100, parent: Some(m1), kind: "review", ..Default::default() }, 0.0).unwrap();
        assert_eq!(s.task(review).unwrap().unwrap().priority, 100);
        let queue: Vec<i64> = s.ready_tasks_except(&[]).unwrap().into_iter().map(|t| t.id).collect();
        assert!(queue.iter().position(|&i| i == m1) < queue.iter().position(|&i| i == f), "{queue:?}");
        assert!(queue.iter().position(|&i| i == m2) < queue.iter().position(|&i| i == f), "the milestone tasks start before the follow-ups: {queue:?}");

        let err = s.set_priority(f, 120, "chat", 1.0).unwrap_err().to_string();
        assert!(err.contains(&format!("milestone task #{m1}")), "{err}");
        let err = s.set_priority(m1, 50, "chat", 1.0).unwrap_err().to_string();
        assert!(err.contains(&format!("#{f}")) && err.contains(&format!("#{ff}")), "{err}");
        s.set_priority(m1, 120, "chat", 1.0).unwrap();
        s.set_priority(f, 110, "chat", 1.0).unwrap();
        assert_eq!(s.task(f).unwrap().unwrap().priority, 110, "with the milestone task raised first, it can move up");
        // A task with no planning task above it has no cap.
        let alone = add("engineer", "Add OAuth login", 1, None);
        let child = add("engineer", "Add OAuth login tests", 40, Some(alone));
        assert_eq!(s.task(child).unwrap().unwrap().priority, 40);
    }

    #[test]
    fn a_database_from_before_build_events_gains_them() {
        let dir = std::env::temp_dir().join(format!("jazari-store-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("jazari.db");
        {
            // The first schema of the two tables, with one task in it.
            let old = Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE products (name TEXT PRIMARY KEY, repo TEXT NOT NULL, created REAL NOT NULL);
                 CREATE TABLE tasks (id INTEGER PRIMARY KEY, product TEXT NOT NULL REFERENCES products(name), role TEXT NOT NULL, title TEXT NOT NULL,
                     brief TEXT NOT NULL DEFAULT '', priority INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'queued', attempts INTEGER NOT NULL DEFAULT 0,
                     parent INTEGER, summary TEXT NOT NULL DEFAULT '', branch TEXT, created REAL NOT NULL, updated REAL NOT NULL);
                 INSERT INTO products VALUES ('shop', '/r', 0);
                 INSERT INTO tasks (product, role, title, created, updated) VALUES ('shop', 'engineer', 'Add OAuth login', 0, 0);",
            )
            .unwrap();
        }
        let s = Store::open(&path).unwrap();
        s.set_status(1, "failed", Some("The checks failed."), None, 3.0).unwrap();
        s.set_priority(1, 4, "terminal", 4.0).unwrap();
        let events = super::super::feed::of_task(&s, 1).unwrap();
        assert_eq!(events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["task.failed", super::super::feed::PRIORITY]);
        assert_eq!(events[0].data["reason"], "The checks failed.");
        drop(s);
        // Opening it again keeps the table and adds no second trigger.
        let s = Store::open(&path).unwrap();
        s.set_status(1, "queued", None, None, 5.0).unwrap();
        assert_eq!(super::super::feed::of_task(&s, 1).unwrap().len(), 3);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_paused_task_does_not_start_until_it_is_resumed() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let add = |title: &str, priority: i64| s.add_task(&NewTask { product: "shop", role: "engineer", title, priority, ..Default::default() }, 0.0).unwrap();
        let a = add("First", 5);
        let b = add("Second", 0);
        s.pause_task(a, 1.0).unwrap();
        assert_eq!(s.task(a).unwrap().unwrap().status, PAUSED);
        assert_eq!(s.next_task().unwrap().unwrap().id, b, "the supervisor skips a paused task");
        assert!(s.pause_task(a, 1.0).is_err(), "it is paused already");
        assert!(s.resume_task(b, 2.0).is_err(), "only a paused task resumes");
        s.resume_task(a, 2.0).unwrap();
        assert_eq!(s.next_task().unwrap().unwrap().id, a, "it starts again");
    }

    #[test]
    fn closing_a_product_hides_it_and_keeps_its_repo_and_data() {
        let s = Store::memory();
        s.add_product("shop", "/code/shop", 0.0).unwrap();
        s.add_product("notes", "/code/notes", 0.0).unwrap();
        let add = |product: &str, title: &str| s.add_task(&NewTask { product, role: "engineer", title, ..Default::default() }, 0.0).unwrap();
        let queued = add("shop", "Queued");
        let running = add("shop", "Running");
        let done = add("shop", "Done");
        let other = add("notes", "Other");
        s.set_status(running, "running", None, None, 1.0).unwrap();
        s.set_status(done, "done", None, None, 1.0).unwrap();
        let ran = s.close_product("shop", 2.0).unwrap();
        assert_eq!(ran.iter().map(|t| t.id).collect::<Vec<_>>(), [running], "the caller stops the running worker");
        assert_eq!(s.products().unwrap().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["notes"], "the list hides it");
        assert_eq!(s.product("shop").unwrap().map(|p| p.repo), Some("/code/shop".into()), "the repo and the data stay");
        assert_eq!(s.task(queued).unwrap().unwrap().status, CANCELLED);
        assert_eq!(s.task(done).unwrap().unwrap().status, "done", "finished work stays as it was");
        assert_eq!(s.next_task().unwrap().unwrap().id, other, "nothing of the closed product starts");
        assert!(s.close_product("shop", 3.0).is_err(), "it is closed already");
    }

    #[test]
    fn a_task_can_be_cancelled_tried_again_and_moved_to_the_top() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let add = |title: &str, priority: i64, after: Option<i64>| s.add_task(&NewTask { product: "shop", role: "engineer", title, priority, after, ..Default::default() }, 0.0).unwrap();
        let a = add("First", 5, None);
        let b = add("Second", 0, Some(a));
        let c = add("Third", 2, None);
        let (_, waiting) = s.cancel(a, 1.0).unwrap();
        assert_eq!(waiting, [b], "the task that waits for it is named");
        assert_eq!(s.task(a).unwrap().unwrap().status, CANCELLED);
        assert_eq!(s.next_task().unwrap().unwrap().id, c, "the supervisor skips a cancelled task");
        assert!(s.cancel(a, 1.0).is_err(), "a cancelled task is final");
        s.bump_attempts(a).unwrap();
        s.retry(a, 2.0).unwrap();
        let t = s.task(a).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.attempts), ("queued", 0));
        assert!(s.retry(c, 2.0).is_err(), "only a failed or cancelled task is tried again");
        assert_eq!(s.top(c, 3.0).unwrap(), 6);
        assert_eq!(s.next_task().unwrap().unwrap().id, c);
        s.set_status(a, "done", None, None, 4.0).unwrap();
        assert!(s.top(a, 4.0).is_err() && s.cancel(a, 4.0).is_err() && s.top(99, 4.0).is_err());
    }

    #[test]
    fn the_queue_runs_highest_priority_then_oldest() {
        let s = Store::memory();
        assert!(s.add_task(&NewTask { product: "shop", role: "engineer", title: "x", brief: "", priority: 0, parent: None, ..Default::default() }, 1.0).is_err());
        s.add_product("shop", "/repos/shop", 1.0).unwrap();
        assert!(s.add_product("shop", "/elsewhere", 2.0).is_err());
        assert!(s.add_product("Shop!", "/x", 2.0).is_err());
        assert_eq!(s.product("shop").unwrap().unwrap().mode, "normal");
        s.set_mode("shop", "autonomous").unwrap();
        assert_eq!(s.product("shop").unwrap().unwrap().mode, "autonomous");
        assert!(s.set_mode("shop", "wild").is_err() && s.set_mode("nope", "normal").is_err());
        assert!(!s.ci_on("shop").unwrap(), "CI on GitHub is off by default");
        s.set_ci("shop", true).unwrap();
        assert!(s.ci_on("shop").unwrap());
        s.set_ci("shop", false).unwrap();
        assert!(!s.ci_on("shop").unwrap() && s.set_ci("nope", true).is_err());
        let a = s.add_task(&NewTask { product: "shop", role: "engineer", title: "low", brief: "", priority: 0, parent: None, ..Default::default() }, 1.0).unwrap();
        let b = s.add_task(&NewTask { product: "shop", role: "engineer", title: "high", brief: "", priority: 5, parent: None, ..Default::default() }, 2.0).unwrap();
        let c = s.add_task(&NewTask { product: "shop", role: "engineer", title: "high, newer", priority: 5, ..Default::default() }, 3.0).unwrap();
        assert_eq!(s.next_task().unwrap().unwrap().id, b);
        s.set_status(b, "running", None, None, 4.0).unwrap();
        assert_eq!(s.next_task().unwrap().unwrap().id, c);
        s.set_status(c, "done", Some("shipped"), Some("jazari/task-3"), 5.0).unwrap();
        let t = s.task(c).unwrap().unwrap();
        assert_eq!((t.summary.as_str(), t.branch.as_deref()), ("shipped", Some("jazari/task-3")));
        assert_eq!(s.requeue_running(6.0).unwrap(), 1);
        assert_eq!(s.next_task().unwrap().unwrap().id, b);
        assert_eq!(s.bump_attempts(a).unwrap(), 1);
        assert!(s.set_status(a, "nonsense", None, None, 7.0).is_err());
        assert_eq!(s.counts().unwrap(), vec![("done".into(), 1), ("queued".into(), 2)]);
        assert!(s.has_similar("shop", "HIGH, newer!", 9.0).unwrap() && !s.has_similar("shop", "high newest", 9.0).unwrap());
        s.add_task(&NewTask { product: "shop", role: "e", title: "CLI: map PasswordTooLongError to exit code 2", ..Default::default() }, 9.0).unwrap();
        assert!(s.has_similar("shop", "Map PasswordTooLongError and invalid UTF-8 to exit code 2 in the CLI", 9.0).unwrap(), "a rewording of an open task");
        assert!(!s.has_similar("shop", "Document the exit codes in the README", 9.0).unwrap());
        let fixed = s.add_task(&NewTask { product: "shop", role: "e", title: "Reject empty passwords in the signup form", ..Default::default() }, 9.0).unwrap();
        s.set_status(fixed, "done", Some("merged"), None, 10.0).unwrap();
        let reworded = "Signup form: reject empty passwords";
        assert!(s.has_similar("shop", reworded, 11.0).unwrap(), "a rewording of work that just landed");
        assert!(!s.has_similar("shop", reworded, 10.0 + RECENT_DONE_SECS + 1.0).unwrap(), "done work counts only while it is recent");
        assert_eq!(s.queued("shop").unwrap(), 3);
        assert_eq!(s.task(a).unwrap().unwrap().spec, "", "an empty brief is an empty spec");
        assert!(s.add_task(&NewTask { product: "shop", role: "x", title: "y", kind: "deploy", ..Default::default() }, 8.0).is_err());
    }

    #[test]
    fn a_task_waits_until_the_one_before_it_lands() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let first = s.add_task(&NewTask { product: "shop", role: "e", title: "skeleton", ..Default::default() }, 1.0).unwrap();
        let second = s.add_task(&NewTask { product: "shop", role: "e", title: "engine", priority: 9, after: Some(first), ..Default::default() }, 1.0).unwrap();
        assert_eq!(s.next_task().unwrap().unwrap().id, first, "the higher priority waits");
        s.set_status(first, "running", None, Some("jazari/task-1"), 2.0).unwrap();
        s.set_status(first, "done", None, None, 3.0).unwrap();
        assert_eq!(s.next_task().unwrap(), None, "done isn't enough: it must be merged");
        s.land_branch("jazari/task-1").unwrap();
        let t = s.next_task().unwrap().unwrap();
        assert_eq!((t.id, t.after_task), (second, Some(first)));
        s.add_product("site", "/s", 0.0).unwrap();
        let other = s.add_task(&NewTask { product: "site", role: "e", title: "landing page", ..Default::default() }, 4.0).unwrap();
        assert_eq!(s.next_task_except(&["shop".into()]).unwrap().unwrap().id, other, "a held product doesn't block the others");
    }

    #[test]
    fn a_reply_requeues_a_blocked_task_with_the_answer() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "SMS login", brief: "Send codes.", ..Default::default() }, 1.0).unwrap();
        assert!(s.reply(id, "Twilio", 2.0).is_err(), "it isn't waiting");
        s.bump_attempts(id).unwrap();
        s.wait_for_founder(id, Some("Which SMS provider?"), None, 2.0).unwrap();
        let t = s.task(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.question.as_deref(), t.kind.as_str()), ("blocked", Some("Which SMS provider?"), "work"));
        s.reply(id, " Twilio ", 3.0).unwrap();
        let t = s.task(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.question, t.attempts), ("queued", None, 0));
        assert_eq!(t.brief, "Send codes.\n\nYou asked: Which SMS provider?\nThe founder replied: Twilio");
    }

    #[test]
    fn jazari_retries_a_task_blocked_on_its_question_and_never_says_the_founder_chose_it() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let q = "Task #1 keeps failing its checks.\n1. Try again: run it as it is";
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Login", brief: "Add login.", ..Default::default() }, 1.0).unwrap();
        assert!(s.retry_blocked(id, q, "x", 2.0).is_err(), "it isn't blocked");
        s.bump_attempts(id).unwrap();
        s.wait_for_founder(id, Some("Deploy?"), Some("deploy: production"), 2.0).unwrap();
        assert!(s.retry_blocked(id, "Deploy?", "x", 3.0).unwrap_err().to_string().contains("approval"));
        s.wait_for_founder(id, Some("Another question?"), None, 3.0).unwrap();
        assert!(s.retry_blocked(id, q, "x", 4.0).is_err(), "the question changed");
        assert_eq!(s.task(id).unwrap().unwrap().status, "blocked");
        s.wait_for_founder(id, Some(q), None, 4.0).unwrap();
        s.retry_blocked(id, q, "main is merged into the branch, and the checks pass.", 5.0).unwrap();
        let t = s.task(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.question, t.attempts), ("queued", None, 0));
        assert_eq!(t.brief, "Add login.\n\njazari: main is merged into the branch, and the checks pass.");
        assert!(s.last_answer(id).unwrap().is_none(), "no answer is recorded");
    }

    #[test]
    fn a_picked_option_is_written_as_a_choice_of_the_worker_s_words() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let q = "How do we get Rust?\n1. Preinstall Rust in image: no download\n2. Allow the host: one more host\nRecommended: Preinstall Rust in image";
        for reply in ["Preinstall Rust in image", "option 1", "1"] {
            let id = s.add_task(&NewTask { product: "shop", role: "e", title: "Rust", ..Default::default() }, 1.0).unwrap();
            s.wait_for_founder(id, Some(q), None, 2.0).unwrap();
            s.reply(id, reply, 3.0).unwrap();
            let brief = s.task(id).unwrap().unwrap().brief;
            assert!(brief.ends_with("The founder chose option 1 of the options in the question: \"Preinstall Rust in image\". The founder picked that option but did not write it."), "{reply}: {brief}");
        }
        let id = s.add_task(&NewTask { product: "shop", role: "e", title: "Rust", ..Default::default() }, 1.0).unwrap();
        s.wait_for_founder(id, Some(q), None, 2.0).unwrap();
        s.reply(id, "use the image, and pin 1.83", 3.0).unwrap();
        assert!(s.task(id).unwrap().unwrap().brief.ends_with("The founder replied: use the image, and pin 1.83"));
    }

    #[test]
    fn jazari_answers_with_the_recommendation_and_the_founder_can_change_it() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Helpers", brief: "Add helpers.", ..Default::default() }, 1.0).unwrap();
        assert!(s.auto_answer(id, "utils", 2.0).is_err(), "it isn't waiting");
        let q = "Which name?\n1. utils: short\n2. helpers: long\nRecommended: utils";
        s.wait_for_founder(id, Some(q), None, 2.0).unwrap();
        s.auto_answer(id, "utils", 3.0).unwrap();
        let t = s.task(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.question, t.answered_by.as_deref(), t.auto_answers), ("queued", None, Some("jazari"), 1));
        assert!(t.brief.ends_with("Recommended: utils\njazari chose your recommended option: utils"), "{}", t.brief);
        // while it is still queued, the founder's reply replaces jazari's answer
        s.reply(id, "helpers", 4.0).unwrap();
        let t = s.task(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.answered_by, t.auto_answers), ("queued", None, 1));
        assert!(t.brief.ends_with("The founder changed that answer to: helpers"), "{}", t.brief);
        assert!(s.reply(id, "utils", 5.0).is_err(), "only jazari's answer can be changed while queued");
        // once the work has gone on, a reply is refused with the reason
        s.wait_for_founder(id, Some(q), None, 6.0).unwrap();
        s.auto_answer(id, "utils", 7.0).unwrap();
        s.set_status(id, "running", None, None, 8.0).unwrap();
        let err = s.reply(id, "helpers", 9.0).unwrap_err().to_string();
        assert!(err.starts_with("Already answered by jazari at "), "{err}");
        assert_eq!(s.task(id).unwrap().unwrap().auto_answers, 2);
    }

    #[test]
    fn auto_answers_are_on_until_a_product_turns_them_off() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        assert!(s.auto_answers_on("shop").unwrap());
        s.set_auto_answers("shop", false).unwrap();
        assert!(!s.auto_answers_on("shop").unwrap());
        s.set_auto_answers("shop", true).unwrap();
        assert!(s.auto_answers_on("shop").unwrap());
        assert!(s.set_auto_answers("nope", false).is_err());
    }

    #[test]
    fn the_override_check_compares_with_the_worker_s_own_recommendation_and_no_automatic_write_answers_a_hard_line() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Ship", ..Default::default() }, 0.0).unwrap();
        let q = "Ship with the CVE?\n1. Patch first: safe\n2. Ship now: risky\nRecommended: Patch first";
        s.wait_for_founder_on(id, Some(q), None, true, 1.0).unwrap();
        // Something later writes another recommendation into the question: it does not count.
        let changed = "Ship with the CVE?\n1. Ship now: risky\n2. Patch first: safe\nRecommended: Ship now";
        assert!(s.replace_question(id, q, changed).unwrap());
        assert!(s.reply(id, "Ship now", 2.0).unwrap_err().to_string().contains("override:"), "the moved recommendation is not the worker's");
        assert!(s.reply(id, "1", 2.0).is_err(), "option 1 is now \"Ship now\"");
        // No automatic write answers or requeues it.
        assert!(s.team_decides(id, "Patch first", "jazari", "x", "", 3.0).is_err());
        assert!(!s.requeue_blocked(id, changed, "n", "s", 3.0).unwrap());
        assert!(!s.queue_after(id, 9, changed, "n", 3.0).unwrap());
        assert!(s.is_hard_line(id).unwrap());
        // The worker's option, by label or by its place in the question as it was made.
        s.reply(id, "Patch first", 4.0).unwrap();
        assert_eq!(s.task(id).unwrap().unwrap().status, "queued");
    }

    #[test]
    fn a_team_decision_never_overwrites_a_newer_question_or_a_founder_s_answer() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "T", ..Default::default() }, 0.0).unwrap();
        let q = "Which name?\n1. utils: short\n2. helpers: long\nRecommended: utils";
        s.wait_for_founder(id, Some(q), None, 1.0).unwrap();
        s.reply(id, "helpers", 2.0).unwrap();
        assert!(s.team_decides(id, "utils", "jazari", "x", "", 3.0).is_err(), "answered meanwhile");
        assert!(s.task(id).unwrap().unwrap().brief.ends_with("The founder replied: helpers") || s.task(id).unwrap().unwrap().brief.contains("\"helpers\""));
    }

    #[test]
    fn a_hard_line_needs_a_written_override_unless_the_recommendation_is_chosen() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let q = "Ship with the known SQL injection?\n1. Fix it first: one more day\n2. Ship now: users at risk\nRecommended: Fix it first";
        for reply in ["Fix it first", "option 1", "1"] {
            let id = s.add_task(&NewTask { product: "shop", role: "e", title: "Ship", ..Default::default() }, 1.0).unwrap();
            s.wait_for_founder_on(id, Some(q), None, true, 2.0).unwrap();
            assert!(s.reply(id, reply, 3.0).is_ok(), "{reply}");
        }
        let id = s.add_task(&NewTask { product: "shop", role: "e", title: "Ship", ..Default::default() }, 1.0).unwrap();
        s.wait_for_founder_on(id, Some(q), None, true, 2.0).unwrap();
        let err = s.reply(id, "option 2", 3.0).unwrap_err().to_string();
        assert!(err.contains("hard line") && err.contains(&format!("/answer {id} override:")), "{err}");
        assert!(s.reply(id, "override: the demo is offline only", 3.0).is_ok());
        let soft = s.add_task(&NewTask { product: "shop", role: "e", title: "Ship", ..Default::default() }, 1.0).unwrap();
        s.wait_for_founder(soft, Some(q), None, 2.0).unwrap();
        assert!(s.reply(soft, "option 2", 3.0).is_ok(), "without a hard line, any choice goes");
    }

    #[test]
    fn judgments_add_up_per_role() {
        let s = Store::memory();
        s.add_eval(1, "backend-engineer", "eval", true, Some(5), "", 1.0, "v1").unwrap();
        s.add_eval(2, "backend-engineer", "eval", false, Some(2), "Tests prove the behavior", 2.0, "v2").unwrap();
        s.add_eval(2, "backend-engineer", "checks", false, None, "pytest failed", 2.0, "v2").unwrap();
        assert_eq!(s.version_split("backend-engineer", "v2").unwrap(), (0, 1, 1, 1));
        let q = s.quality().unwrap();
        assert_eq!(q[0], ("backend-engineer".into(), "checks".into(), 1, 0, None));
        assert_eq!(q[1], ("backend-engineer".into(), "eval".into(), 2, 1, Some(3.5)));
    }

    #[test]
    fn preferences_count_up_change_status_and_include_global_ones() {
        let s = Store::memory();
        let p = s.add_pref("shop", "copy", "Use short, plain sentences in UI text", false, "candidate", None, "", 1.0).unwrap();
        s.add_pref("*", "design", "Primary buttons are green", true, "active", None, "", 1.0).unwrap();
        s.add_pref("site", "design", "Dark theme by default", true, "active", None, "", 1.0).unwrap();
        assert_eq!(s.bump_pref(p, false, 5.0).unwrap(), 2);
        s.set_pref_status(p, "active", 6.0).unwrap();
        let shop: Vec<_> = s.prefs(Some("shop"), &["active"]).unwrap().into_iter().map(|p| p.rule).collect();
        assert_eq!(shop, vec!["Use short, plain sentences in UI text", "Primary buttons are green"]);
        assert!(s.set_pref_status(p, "forgotten", 7.0).is_err() && s.set_pref_status(99, "retired", 7.0).is_err());
        let sig = s.add_signal("shop", "answer", " make it simpler ", 1.0).unwrap();
        assert_eq!(s.pending_signals(10).unwrap()[0].text, "make it simpler");
        s.signals_done(&[sig]).unwrap();
        let sig = s.add_signal("shop", "feedback", "deploy with GITHUB_TOKEN=ghx1234567890", 1.0).unwrap();
        assert_eq!(s.pending_signals(10).unwrap()[0].text, "deploy with GITHUB_TOKEN=[redacted]", "a pasted secret is not kept");
        s.signals_done(&[sig]).unwrap();
        assert!(s.pending_signals(10).unwrap().is_empty());
        s.add_lesson("shop", "code", "Pin the Python version the lockfile is built for.", Some(3), 1.0).unwrap();
        assert_eq!(s.unrecorded_lessons("shop").unwrap().len(), 1);
        assert_eq!(s.lessons("shop", 5).unwrap()[0].lesson, "Pin the Python version the lockfile is built for.");
    }

    #[test]
    fn values_are_kept_by_key() {
        let s = Store::memory();
        assert_eq!(s.get("limits").unwrap(), None);
        s.put("limits", "a").unwrap();
        s.put("limits", "b").unwrap();
        assert_eq!(s.get("limits").unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn tokens_since_adds_input_and_output_of_runs_that_ended_since() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let id = s.add_task(&NewTask { product: "shop", role: "engineer", title: "t", ..Default::default() }, 0.0).unwrap();
        assert_eq!(s.tokens_since(0.0).unwrap(), 0);
        for (ended, input, output) in [(100.0, 1000, 200), (200.0, 3000, 400), (300.0, 50, 5)] {
            s.add_run(&Run { task: id, ended, input, output, cache_read: 90_000, ..Default::default() }).unwrap();
        }
        assert_eq!(s.tokens_since(0.0).unwrap(), 4655);
        assert_eq!(s.tokens_since(200.0).unwrap(), 3455, "a run that ended exactly at the start counts");
        assert_eq!(s.tokens_since(301.0).unwrap(), 0);
        // Per Claude token: a run recorded without one counts as the default token's.
        s.add_run(&Run { task: id, ended: 400.0, input: 7, token: Some("work".into()), ..Default::default() }).unwrap();
        s.add_run(&Run { task: id, ended: 400.0, input: 3, token: Some("default".into()), ..Default::default() }).unwrap();
        assert_eq!(s.tokens_since_on(300.0, "default").unwrap(), 3 + 55);
        assert_eq!(s.tokens_since_on(300.0, "work").unwrap(), 7);
        assert_eq!(s.runs_for(id).unwrap().last().unwrap().token.as_deref(), Some("default"));
        // A run that stopped with partial usage counts that usage; one with none counts its
        // estimate. Neither teaches the estimates.
        s.add_run(&Run { task: id, ended: 500.0, input: 40, output: 2, estimate: Some(9_000), token: Some("work".into()), counted: Some(PARTIAL.into()), ..Default::default() }).unwrap();
        s.add_run(&Run { task: id, ended: 500.0, estimate: Some(30_000), token: Some("work".into()), counted: Some(ESTIMATED.into()), ..Default::default() }).unwrap();
        assert_eq!(s.tokens_since_on(450.0, "work").unwrap(), 42 + 30_000);
        assert_eq!(s.runs_for(id).unwrap().last().unwrap().counted.as_deref(), Some(ESTIMATED));
        assert!(s.cost_history(10).unwrap().iter().all(|c| c.tokens != 42), "a partial run is not a cost sample");
        // jazari's own model calls on the host count on their token too.
        s.add_host_call(&HostCall { at: 450.0, kind: "classify".into(), token: Some("work".into()), input: 100, output: 8 }).unwrap();
        s.add_host_call(&HostCall { at: 450.0, kind: "retro".into(), token: None, input: 5, output: 1 }).unwrap();
        assert_eq!(s.tokens_since_on(450.0, "work").unwrap(), 42 + 30_000 + 108);
        assert_eq!(s.tokens_since_on(450.0, "default").unwrap(), 6);
    }

    #[test]
    fn cost_history_gives_each_run_s_tokens_with_its_task_and_keeps_the_estimate() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        let work = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Build it", brief: "abcd", ..Default::default() }, 0.0).unwrap();
        let fix = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Fix: it", kind: "work", round: 1, ..Default::default() }, 0.0).unwrap();
        let eval = s.add_task(&NewTask { product: "shop", role: "evaluator", title: "Evaluate: it", kind: "eval", round: 1, ..Default::default() }, 0.0).unwrap();
        s.add_run(&Run { task: work, input: 1000, output: 200, estimate: Some(5000), ..Default::default() }).unwrap();
        s.add_run(&Run { task: fix, input: 300, output: 30, outcome: "done".into(), ..Default::default() }).unwrap();
        s.add_run(&Run { task: eval, input: 0, output: 0, outcome: "failed".into(), ..Default::default() }).unwrap();
        s.add_run(&Run { task: eval, input: 900, output: 1, outcome: "limited".into(), ..Default::default() }).unwrap();
        s.add_run(&Run { task: eval, input: 400, output: 50, outcome: "done".into(), ..Default::default() }).unwrap();
        let h = s.cost_history(10).unwrap();
        let row = |kind: &str, role: &str, fix: bool, tokens: u64, brief_len: usize| CostSample { kind: kind.into(), role: role.into(), fix, tokens, brief_len, model: String::new() };
        // Newest first; a refused run and a run with no tokens are left out; a judge of round 1 is not a fix.
        assert_eq!(h, vec![row("eval", "evaluator", false, 450, 0), row("work", "engineer", true, 330, 0), row("work", "engineer", false, 1200, 4)]);
        assert_eq!(s.cost_history(1).unwrap().len(), 1);
        assert_eq!(s.runs_for(work).unwrap()[0].estimate, Some(5000));
    }

    #[test]
    fn ready_tasks_are_in_queue_order_without_held_products_or_tasks_that_wait() {
        let s = Store::memory();
        s.add_product("shop", "/r", 0.0).unwrap();
        s.add_product("blog", "/b", 0.0).unwrap();
        let add = |product: &str, title: &str, priority: i64, after: Option<i64>| {
            s.add_task(&NewTask { product, role: "engineer", title, priority, after, ..Default::default() }, 0.0).unwrap()
        };
        let low = add("shop", "low", 0, None);
        let high = add("shop", "high", 5, None);
        let blog = add("blog", "blog", 1, None);
        let later = add("shop", "later", 9, Some(low));
        let gone = add("shop", "gone", 9, None);
        s.cancel(gone, 1.0).unwrap();
        let ids = |held: &[String]| s.ready_tasks_except(held).unwrap().iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(&[]), vec![high, blog, low], "{later} waits for {low} to land");
        assert_eq!(ids(&["blog".to_string()]), vec![high, low]);
        assert_eq!(s.next_task_except(&[]).unwrap().map(|t| t.id), Some(high));
    }
}

#[cfg(test)]
mod bot_tests {
    use super::*;

    #[test]
    fn an_old_chat_links_table_gets_the_bot_key_and_keeps_its_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chat_links (chat_message_id INTEGER PRIMARY KEY, message INTEGER, task INTEGER, discussion INTEGER,
                 body TEXT NOT NULL DEFAULT '', buttons TEXT NOT NULL DEFAULT '[]', at REAL NOT NULL);
             INSERT INTO chat_links (chat_message_id, task, at) VALUES (57, 4, 1.0);",
        )
        .unwrap();
        let s = Store::init(conn).unwrap();
        assert_eq!(s.chat_link("default", 57).unwrap().unwrap().task, Some(4), "the old row belongs to the default bot");
        assert!(s.chat_link("alerts", 57).unwrap().is_none(), "another bot's message 57 is another message");
        s.link_chat_message(&ChatLink { bot: "alerts".into(), chat_message_id: 57, task: Some(9), ..Default::default() }, 2.0).unwrap();
        assert_eq!(s.chat_link("alerts", 57).unwrap().unwrap().task, Some(9));
        assert_eq!(s.chat_link("default", 57).unwrap().unwrap().task, Some(4), "the old bot's link stays");
        // Running the migration again changes nothing.
        add_bot_columns(s.conn()).unwrap();
        assert_eq!(s.chat_link("default", 57).unwrap().unwrap().task, Some(4));
        let cols: Vec<String> = s.conn().prepare("SELECT name FROM pragma_table_info('cards')").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(cols.iter().any(|c| c == "bot"));
    }
}
