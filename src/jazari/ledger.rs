//! The message ledger. Each message the founder sends gets an id (`M41`) and a status, and each
//! card jazari sends is stored before it goes out (`C19`). So the founder can always see what
//! happened to a message, and a card that Telegram did not take is sent again.
//!
//! A message moves through these states:
//! - `received`: stored, before anything acts on it;
//! - `understood`: jazari decided what kind of message it is;
//! - `acted`: jazari did something with it;
//! - `in_run`: a worker run uses it;
//! - `result`: the effect is known: `changed`, `no_effect` or `recorded`.
//!
//! A message can also end `ignored` (on purpose, with the reason) or `failed`.
//!
//! The bridge and the CLI write the ledger. Only the supervisor copies its events into the audit
//! record. The text is kept in the local store with no time limit, and secrets are redacted before
//! it is stored.

use crate::jazari::store::Store;
use crate::jazari::telegram::{self, Bot, Transport};
use rusqlite::{OptionalExtension, params};

pub const STATES: [&str; 7] = ["received", "understood", "acted", "in_run", "result", "ignored", "failed"];
pub const KINDS: [&str; 9] = ["unknown", "command", "answer", "approval", "idea", "feedback", "question", "forwarded", "other"];
pub const EFFECTS: [&str; 3] = ["changed", "no_effect", "recorded"];

/// How long a card waits before the next try, at most: 30 minutes.
const MAX_RETRY_SECS: f64 = 1800.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: i64,
    /// `telegram`, `terminal` or `dashboard`.
    pub channel: String,
    /// The Telegram chat it came from.
    pub chat: Option<i64>,
    pub update_id: Option<i64>,
    /// The founder's message in the Telegram chat.
    pub chat_message_id: Option<i64>,
    /// How it came: `typed`, `tap`, `edited`, `forwarded` or `other` (a photo, a file, ...).
    pub form: String,
    /// The chat message it replies to, such as a question card.
    pub reply_to: Option<i64>,
    /// A secret was taken out of the text before it was stored, so the text is not what the
    /// founder sent.
    pub redacted: bool,
    /// jazari's reply to it, which later edits change.
    pub ack_message_id: Option<i64>,
    /// The card it answers.
    pub card: Option<i64>,
    pub received: f64,
    /// Redacted.
    pub text: String,
    pub kind: String,
    /// A button tap: the text is the command the card stored, not words the founder wrote.
    pub tapped: bool,
    pub product: Option<String>,
    pub task: Option<i64>,
    /// The run that used it.
    pub run: Option<i64>,
    pub status: String,
    pub effect: Option<String>,
    /// The last status line.
    pub detail: String,
    pub updated: f64,
    /// The saved Telegram bot it came through; None for `default` and for messages from elsewhere.
    pub bot: Option<String>,
}

const MESSAGE_COLUMNS: &str = "id, channel, update_id, chat_message_id, ack_message_id, card, received, text, kind, tapped, product, task, run, status, effect, detail, updated, chat, form, reply_to, redacted, bot";
/// How many columns [`MESSAGE_COLUMNS`] has.
const MESSAGE_COLUMN_COUNT: usize = 22;

fn message_from(r: &rusqlite::Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get(0)?,
        channel: r.get(1)?,
        update_id: r.get(2)?,
        chat_message_id: r.get(3)?,
        ack_message_id: r.get(4)?,
        card: r.get(5)?,
        received: r.get(6)?,
        text: r.get(7)?,
        kind: r.get(8)?,
        tapped: r.get(9)?,
        product: r.get(10)?,
        task: r.get(11)?,
        run: r.get(12)?,
        status: r.get(13)?,
        effect: r.get(14)?,
        detail: r.get(15)?,
        updated: r.get(16)?,
        chat: r.get(17)?,
        form: r.get(18)?,
        reply_to: r.get(19)?,
        redacted: r.get(20)?,
        bot: r.get(21)?,
    })
}

/// One change of a message's status.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: i64,
    pub message: i64,
    pub at: f64,
    pub status: String,
    pub detail: String,
}

/// A message as it arrives.
#[derive(Clone, Debug, Default)]
pub struct Incoming<'a> {
    pub channel: &'a str,
    pub chat: Option<i64>,
    pub update_id: Option<i64>,
    pub chat_message_id: Option<i64>,
    /// One of the forms of [`Message::form`]; empty means `typed`.
    pub form: &'a str,
    pub reply_to: Option<i64>,
    pub text: &'a str,
    pub tapped: bool,
    pub card: Option<i64>,
    /// jazari never acts on this message: (kind, reason). It is stored as ignored at once.
    pub refusal: Option<(&'a str, &'a str)>,
    /// The saved Telegram bot it came through (`accounts.rs`). None means `default`.
    pub bot: Option<&'a str>,
}

/// A stored bot: NULL in a row means `default`.
const BOT: &str = "COALESCE(bot, 'default')";

fn clock(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

/// Stores a message before anything acts on it. Returns its id while it still needs handling:
/// when it is new, or when it was stored but a stop came before it was acted on. A Telegram
/// update that was already handled returns None, so it never acts twice. A message with a
/// `refusal` is stored as ignored in the same transaction, so nothing can act on it later.
pub fn received(store: &Store, m: &Incoming, now: f64) -> anyhow::Result<Option<i64>> {
    let c = store.conn();
    let text = telegram::redact(m.text.trim());
    if let Some(u) = m.update_id {
        // Telegram counts update ids per bot and starts again after a week with no updates. So
        // the same update id is a repeat only when it brings the same message from the same chat
        // through the same bot.
        let repeat: Option<(i64, String)> = c
            .query_row(
                &format!("SELECT id, status FROM messages WHERE chat IS ?1 AND update_id = ?2 AND chat_message_id IS ?3 AND text = ?4 AND {BOT} = ?5 ORDER BY id DESC LIMIT 1"),
                params![m.chat, u, m.chat_message_id, text, m.bot.unwrap_or(super::accounts::DEFAULT)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, status)) = repeat {
            return Ok((status == "received").then_some(id));
        }
    }
    let form = if m.form.is_empty() { "typed" } else { m.form };
    store.atomically(|| {
        c.execute(
            "INSERT INTO messages (channel, chat, update_id, chat_message_id, form, reply_to, redacted, card, received, text, tapped, updated, bot)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?9, ?12)",
            params![m.channel, m.chat, m.update_id, m.chat_message_id, form, m.reply_to, text != m.text.trim(), m.card, now, text, m.tapped, m.bot],
        )?;
        let id = c.last_insert_rowid();
        let detail = match m.update_id {
            Some(u) => format!("Telegram update {u}"),
            None => format!("from the {}", m.channel),
        };
        step(store, id, "received", &detail, now)?;
        if let Some((kind, why)) = m.refusal {
            understood(store, id, kind, None, None, now)?;
            ignored(store, id, why, now)?;
        }
        Ok(Some(id))
    })
}

/// Messages that were stored but never acted on, oldest first. The bridge handles them when it
/// starts.
pub fn unhandled(store: &Store) -> anyhow::Result<Vec<Message>> {
    query(store, "status = 'received' ORDER BY id", [])
}

fn query(store: &Store, filter: &str, args: impl rusqlite::Params) -> anyhow::Result<Vec<Message>> {
    let mut st = store.conn().prepare(&format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE {filter}"))?;
    let rows = st.query_map(args, message_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn message(store: &Store, id: i64) -> anyhow::Result<Option<Message>> {
    Ok(store.conn().query_row(&format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = ?1"), [id], message_from).optional()?)
}

/// Moves a message to `status` and records the change.
fn step(store: &Store, id: i64, status: &str, detail: &str, now: f64) -> anyhow::Result<()> {
    anyhow::ensure!(STATES.contains(&status), "not a message status: {status}");
    let c = store.conn();
    let detail = telegram::redact(detail.trim());
    let n = c.execute("UPDATE messages SET status = ?2, detail = ?3, updated = ?4, version = version + 1 WHERE id = ?1", params![id, status, detail, now])?;
    anyhow::ensure!(n == 1, "no message M{id}");
    c.execute("INSERT INTO message_events (message, at, status, detail) VALUES (?1, ?2, ?3, ?4)", params![id, now, status, detail])?;
    Ok(())
}

/// What a message is (one of [`KINDS`]), and which product and task it is about.
pub fn understood(store: &Store, id: i64, kind: &str, product: Option<&str>, task: Option<i64>, now: f64) -> anyhow::Result<()> {
    anyhow::ensure!(KINDS.contains(&kind), "not a message kind: {kind}");
    store.conn().execute("UPDATE messages SET kind = ?2, product = COALESCE(?3, product), task = COALESCE(?4, task) WHERE id = ?1", params![id, kind, product, task])?;
    step(store, id, "understood", &what(kind, task), now)
}

/// jazari did something with the message: `detail` says what, such as "back in the queue".
pub fn acted(store: &Store, id: i64, detail: &str, now: f64) -> anyhow::Result<()> {
    step(store, id, "acted", detail, now)
}

/// jazari did not act on the message, on purpose. `reason` says why, to the founder.
pub fn ignored(store: &Store, id: i64, reason: &str, now: f64) -> anyhow::Result<()> {
    step(store, id, "ignored", reason, now)
}

/// jazari tried to act on the message and could not.
pub fn failed(store: &Store, id: i64, reason: &str, now: f64) -> anyhow::Result<()> {
    step(store, id, "failed", reason, now)
}

/// The message's effect is known without a run: a command that is done (`changed`), or feedback
/// stored for later (`recorded`).
pub fn result(store: &Store, id: i64, effect: &str, detail: &str, now: f64) -> anyhow::Result<()> {
    anyhow::ensure!(EFFECTS.contains(&effect), "not an effect: {effect}");
    store.conn().execute("UPDATE messages SET effect = ?2 WHERE id = ?1", params![id, effect])?;
    step(store, id, "result", detail, now)
}

/// jazari's reply to the message was sent: later edits change that reply. `body` and `buttons`
/// are what that chat message showed under the status line, so an edit keeps them.
pub fn acked(store: &Store, id: i64, ack_message_id: Option<i64>, body: &str, buttons: &[(String, String)]) -> anyhow::Result<()> {
    let m = message(store, id)?.ok_or_else(|| anyhow::anyhow!("no message M{id}"))?;
    store.conn().execute(
        "UPDATE messages SET ack_message_id = ?2, shown = ?3, ack_body = ?4, ack_buttons = ?5, synced = version WHERE id = ?1",
        params![id, ack_message_id, ack_text(&m), body, serde_json::to_string(buttons)?],
    )?;
    Ok(())
}

/// The founder answered or decided on `task` with message `id`: the task's open cards close, and
/// each says which message answered it.
pub fn answered(store: &Store, id: i64, task: i64, now: f64) -> anyhow::Result<()> {
    let c = store.conn();
    let card: Option<i64> = c.query_row("SELECT MAX(id) FROM cards WHERE task = ?1", [task], |r| r.get(0))?;
    c.execute("UPDATE messages SET card = COALESCE(card, ?2) WHERE id = ?1", params![id, card])?;
    c.execute(
        "UPDATE cards SET open = 0, note = ?2 WHERE task = ?1 AND open = 1",
        params![task, format!("Answered with M{id} at {}. Waiting for a run.", clock(now))],
    )?;
    Ok(())
}

/// The kinds of message a run uses: the founder's answers and decisions.
const USED_KINDS: &str = "kind IN ('answer', 'approval')";

/// A run of `task` starts: the answers and decisions that waited for it are now in that run.
pub fn used(store: &Store, task: i64, now: f64) -> anyhow::Result<Vec<i64>> {
    let waiting = query(store, &format!("task = ?1 AND status = 'acted' AND {USED_KINDS} ORDER BY id"), [task])?;
    for m in &waiting {
        step(store, m.id, "in_run", &format!("used by the run that started at {}", clock(now)), now)?;
    }
    Ok(waiting.iter().map(|m| m.id).collect())
}

/// A run of `task` that started at `started` ended with a known effect. Each answer and decision
/// in that run gets the run and its result. So do the founder's replies in the `replies` table
/// from before the start, from every channel, and the task's last answered card.
pub fn finished(store: &Store, task: i64, run: i64, started: f64, effect: &str, detail: &str, now: f64) -> anyhow::Result<Vec<i64>> {
    anyhow::ensure!(EFFECTS.contains(&effect), "not an effect: {effect}");
    let c = store.conn();
    let open = query(store, &format!("task = ?1 AND status = 'in_run' AND {USED_KINDS} ORDER BY id"), [task])?;
    for m in &open {
        c.execute("UPDATE messages SET run = ?2, effect = ?3 WHERE id = ?1", params![m.id, run, effect])?;
        step(store, m.id, "result", detail, now)?;
    }
    c.execute("UPDATE replies SET run = ?2, effect = ?3 WHERE task = ?1 AND run IS NULL AND at <= ?4", params![task, run, effect, started])?;
    if !open.is_empty() {
        let ids: Vec<String> = open.iter().map(|m| format!("M{}", m.id)).collect();
        c.execute(
            "UPDATE cards SET note = ?2 WHERE id = (SELECT MAX(id) FROM cards WHERE task = ?1 AND open = 0)",
            params![task, format!("Answered with {}. Result: {}", ids.join(", "), detail.trim())],
        )?;
    }
    Ok(open.iter().map(|m| m.id).collect())
}

/// Whether two stored questions ask about the same thing: the same words for the most part,
/// options included, after case and punctuation are set aside.
pub fn same_question(a: &str, b: &str) -> bool {
    let norm = |t: &str| t.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let (a, b) = (norm(a), norm(b));
    a == b || crate::jazari::store::overlap(&crate::jazari::store::title_words(&a), &crate::jazari::store::title_words(&b)) >= 0.6
}

/// The messages that a run used, oldest first.
pub fn of_run(store: &Store, run: i64) -> anyhow::Result<Vec<Message>> {
    query(store, "run = ?1 ORDER BY id", [run])
}

/// A task's messages, oldest first.
pub fn of_task(store: &Store, task: i64) -> anyhow::Result<Vec<Message>> {
    query(store, "task = ?1 ORDER BY id", [task])
}

/// Whether a message needs a look: it had no effect, was not acted on, or failed.
pub fn needs_a_look(m: &Message) -> bool {
    m.effect.as_deref() == Some("no_effect") || m.status == "ignored" || m.status == "failed"
}

/// The messages that need a look first, then the newest; at most `limit` (all with None). The
/// order is the same as [`needs_a_look`].
pub fn list(store: &Store, product: Option<&str>, limit: Option<usize>) -> anyhow::Result<Vec<Message>> {
    let limit = limit.map_or(-1, |l| l as i64);
    query(
        store,
        "?1 IS NULL OR product = ?1 ORDER BY (COALESCE(effect, '') = 'no_effect' OR status IN ('ignored', 'failed')) DESC, id DESC LIMIT ?2",
        params![product, limit],
    )
}

/// A message and each change of its status, oldest first.
pub fn trail(store: &Store, id: i64) -> anyhow::Result<Option<(Message, Vec<Event>)>> {
    let Some(m) = message(store, id)? else { return Ok(None) };
    let mut st = store.conn().prepare("SELECT id, message, at, status, detail FROM message_events WHERE message = ?1 ORDER BY id")?;
    let events = st.query_map([id], |r| Ok(Event { id: r.get(0)?, message: r.get(1)?, at: r.get(2)?, status: r.get(3)?, detail: r.get(4)? }))?.collect::<Result<_, _>>()?;
    Ok(Some((m, events)))
}

/// Events not yet in the audit record, with their message, oldest first.
pub fn unaudited(store: &Store) -> anyhow::Result<Vec<(Event, Message)>> {
    let mut st = store.conn().prepare("SELECT id, message, at, status, detail FROM message_events WHERE audited = 0 ORDER BY id")?;
    let events: Vec<Event> = st.query_map([], |r| Ok(Event { id: r.get(0)?, message: r.get(1)?, at: r.get(2)?, status: r.get(3)?, detail: r.get(4)? }))?.collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for e in events {
        if let Some(m) = message(store, e.message)? {
            out.push((e, m));
        }
    }
    Ok(out)
}

pub fn audited(store: &Store, events: &[i64]) -> anyhow::Result<()> {
    for id in events {
        store.conn().execute("UPDATE message_events SET audited = 1 WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// The audit entry kind for a status: `message.received`, `message.used` and so on.
pub fn audit_kind(status: &str) -> &'static str {
    match status {
        "received" => "message.received",
        "understood" => "message.understood",
        "acted" => "message.acted",
        "in_run" => "message.used",
        "result" => "message.result",
        "ignored" => "message.ignored",
        _ => "message.failed",
    }
}

/// The audit entry for an event: ids, the status and its detail, never the message's text.
pub fn audit_data(e: &Event, m: &Message) -> serde_json::Value {
    serde_json::json!({
        "message": m.id, "channel": m.channel, "update_id": m.update_id, "kind": m.kind, "tapped": m.tapped,
        "task": m.task, "run": m.run, "card": m.card, "status": e.status, "effect": m.effect, "detail": e.detail, "at": e.at,
    })
}

// ---------- what the founder sees ----------

/// What a message is, in a few words: "answer to #7", "feedback".
fn what(kind: &str, task: Option<i64>) -> String {
    let on = |w: &str| task.map_or(w.to_string(), |t| format!("{w} #{t}"));
    match kind {
        "answer" => on("answer to"),
        "approval" => on("decision on"),
        "question" => task.map_or("question".into(), |t| format!("question about #{t}")),
        "command" => "command".into(),
        "idea" => "idea".into(),
        "feedback" => "feedback".into(),
        "forwarded" => "forwarded message".into(),
        _ => "message".into(),
    }
}

/// The one-line reply that acknowledges a message, which edits keep up to date:
/// `M41 · answer to #7 · back in the queue`.
pub fn ack_text(m: &Message) -> String {
    let state = match (m.status.as_str(), m.effect.as_deref()) {
        ("received", _) => "received".to_string(),
        ("understood", _) => "understood".to_string(),
        ("result", Some("no_effect")) => format!("no effect: {}", m.detail),
        ("ignored", _) => format!("not acted on: {}", m.detail),
        ("failed", _) => format!("failed: {}", m.detail),
        _ => m.detail.clone(),
    };
    format!("M{} · {} · {}", m.id, what(&m.kind, m.task), state.trim())
}

/// The reaction on the founder's own message. Bots may only use Telegram's reaction set.
pub fn reaction(m: &Message) -> &'static str {
    match (m.status.as_str(), m.effect.as_deref()) {
        ("result", Some("no_effect")) | ("ignored" | "failed", _) => "🤔",
        ("result", _) => "👌",
        _ => "👀",
    }
}

fn effect_word(m: &Message) -> String {
    match (m.status.as_str(), m.effect.as_deref()) {
        ("result", Some(e)) => e.replace('_', " "),
        (s, _) => s.replace('_', " "),
    }
}

/// What `/messages` prints: the list, or with an id the message's trail.
pub fn show(store: &Store, id: Option<i64>, product: Option<&str>, limit: Option<usize>) -> anyhow::Result<String> {
    match id {
        Some(id) => trail(store, id)?.map(|(m, e)| trail_text(&m, &e)).ok_or_else(|| anyhow::anyhow!("no message M{id}. /messages lists them")),
        None => Ok(list_text(&list(store, product, limit)?)),
    }
}

fn message_json(m: &Message) -> serde_json::Value {
    serde_json::json!({
        "id": m.id, "channel": m.channel, "received": m.received, "text": m.text, "kind": m.kind, "tapped": m.tapped,
        "product": m.product, "task": m.task, "run": m.run, "card": m.card, "status": m.status, "effect": m.effect,
        "detail": m.detail, "needs_a_look": needs_a_look(m),
    })
}

/// What `jazari build messages --format json` prints: the list, or one message with its events.
pub fn json(store: &Store, id: Option<i64>, product: Option<&str>, limit: Option<usize>) -> anyhow::Result<serde_json::Value> {
    Ok(match id {
        Some(id) => {
            let (m, events) = trail(store, id)?.ok_or_else(|| anyhow::anyhow!("no message M{id}"))?;
            let mut v = message_json(&m);
            v["events"] = events.iter().map(|e| serde_json::json!({ "at": e.at, "status": e.status, "detail": e.detail })).collect();
            v
        }
        None => list(store, product, limit)?.iter().map(message_json).collect(),
    })
}

/// What `/messages` and `jazari build messages` print: one line per message.
pub fn list_text(messages: &[Message]) -> String {
    if messages.is_empty() {
        return "No messages yet.".into();
    }
    let mut out = Vec::new();
    for m in messages {
        let flag = if needs_a_look(m) { "⚠" } else { " " };
        out.push(format!("{flag} M{:<4} {:<10} {:<20} {}", m.id, effect_word(m), crate::hook::truncate(&what(&m.kind, m.task), 20), crate::hook::truncate(&one_line(&m.text), 50)));
    }
    out.push(String::new());
    out.push("⚠ marks a message with no effect, not acted on, or failed. /messages <id> shows its trail.".into());
    out.join("\n")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What `/messages <id>` and `jazari build messages <id>` print: the message and each change of
/// its status, with the time, the task, the run and the card.
pub fn trail_text(m: &Message, events: &[Event]) -> String {
    let mut out = vec![format!("M{} · {} · {}", m.id, what(&m.kind, m.task), effect_word(m))];
    out.push(format!("Text{}: {}", if m.tapped { " (a button tap)" } else { "" }, crate::hook::truncate(&one_line(&m.text), 300)));
    let mut links = Vec::new();
    if let Some(t) = m.task {
        links.push(format!("task #{t}"));
    }
    if let Some(r) = m.run {
        links.push(format!("run {r}"));
    }
    if let Some(c) = m.card {
        links.push(format!("card C{c}"));
    }
    if !links.is_empty() {
        out.push(format!("About: {}", links.join(", ")));
    }
    for e in events {
        let day = chrono::DateTime::from_timestamp(e.at as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
        out.push(format!("  {day}  {:<10} {}", e.status.replace('_', " "), e.detail));
    }
    out.join("\n")
}

// ---------- cards: the outbox ----------

/// A card jazari sends the founder, stored before it goes out.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    pub id: i64,
    pub task: Option<i64>,
    pub question: Option<String>,
    /// Redacted, exactly as sent.
    pub text: String,
    /// (label, command) for each button.
    pub buttons: Vec<(String, String)>,
    pub sent: Option<f64>,
    pub chat_message_id: Option<i64>,
    pub tries: i64,
    pub error: Option<String>,
    pub open: bool,
    /// The saved Telegram bot that sent it; None for `default`, and for a card not sent yet.
    pub bot: Option<String>,
}

const CARD_COLUMNS: &str = "id, task, question, text, buttons, sent, chat_message_id, tries, error, open, bot";

fn card_from(r: &rusqlite::Row) -> rusqlite::Result<Outgoing> {
    let buttons: String = r.get(4)?;
    Ok(Outgoing {
        id: r.get(0)?,
        task: r.get(1)?,
        question: r.get(2)?,
        text: r.get(3)?,
        buttons: serde_json::from_str(&buttons).unwrap_or_default(),
        sent: r.get(5)?,
        chat_message_id: r.get(6)?,
        tries: r.get(7)?,
        error: r.get(8)?,
        open: r.get(9)?,
        bot: r.get(10)?,
    })
}

/// A new card for the outbox. With a `key`, a card is stored once for that key, however often it
/// is asked for again; None then. A card about a task closes that task's older cards, so their
/// buttons can't answer this newer question.
pub fn store_card(store: &Store, key: Option<&str>, task: Option<i64>, question: Option<&str>, text: &str, buttons: &[(String, String)], now: f64) -> anyhow::Result<Option<i64>> {
    let c = store.conn();
    let n = c.execute(
        "INSERT INTO cards (key, task, question, text, buttons, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(key) DO NOTHING",
        params![key, task, question, telegram::redact(text), serde_json::to_string(buttons)?, now],
    )?;
    if n == 0 {
        return Ok(None);
    }
    let id = c.last_insert_rowid();
    if let Some(t) = task {
        c.execute(
            "UPDATE cards SET open = 0, note = CASE WHEN note = '' THEN ?3 ELSE note END WHERE task = ?1 AND id != ?2 AND open = 1",
            params![t, id, format!("Closed: task #{t} asks a newer question in C{id}.")],
        )?;
    }
    Ok(Some(id))
}

pub fn card(store: &Store, id: i64) -> anyhow::Result<Option<Outgoing>> {
    Ok(store.conn().query_row(&format!("SELECT {CARD_COLUMNS} FROM cards WHERE id = ?1"), [id], card_from).optional()?)
}

/// The card whose Telegram message is `chat_message_id` in the chat of the saved bot `bot`: a
/// reply to it answers its task. Another bot's card with the same message id never matches.
pub fn card_in_chat(store: &Store, bot: &str, chat_message_id: i64) -> anyhow::Result<Option<Outgoing>> {
    Ok(store.conn().query_row(&format!("SELECT {CARD_COLUMNS} FROM cards WHERE chat_message_id = ?1 AND {BOT} = ?2"), params![chat_message_id, bot], card_from).optional()?)
}

/// What a typed reply to the chat message `chat_message_id` answers. None when that message is
/// not a task's card. Otherwise the card's task, or the reason the reply is refused when the card
/// is closed, so a reply to an old card never answers a newer question.
pub fn replied_card(store: &Store, bot: &str, chat_message_id: i64) -> anyhow::Result<Option<Result<i64, String>>> {
    let Some(c) = card_in_chat(store, bot, chat_message_id)? else { return Ok(None) };
    let Some(task) = c.task else { return Ok(None) };
    Ok(Some(if c.open { Ok(task) } else { Err(closed_reason(store, &c, "This reply is to")) }))
}

/// Why a closed card can't act. `lead` names what was used: "This button is on", "This reply
/// is to".
fn closed_reason(store: &Store, c: &Outgoing, lead: &str) -> String {
    let newer = c.task.and_then(|t| store.conn().query_row("SELECT MAX(id) FROM cards WHERE task = ?1", [t], |r| r.get::<_, Option<i64>>(0)).ok().flatten()).filter(|n| *n != c.id);
    match (c.task, newer) {
        (Some(t), Some(n)) => format!("{lead} an old card (C{}), so it did nothing. Task #{t} asks a newer question in C{n}. Answer there.", c.id),
        (Some(t), None) => format!("{lead} a closed card (C{}), so it did nothing. Task #{t} doesn't wait for this answer now.", c.id),
        _ => format!("{lead} a closed card (C{}), so it did nothing.", c.id),
    }
}

/// The button data Telegram sends back for button `i` of card `card`. Only the card's id and the
/// button's place go to Telegram; the command stays in the store.
pub fn callback(card: i64, i: usize) -> String {
    format!("c:{card}:{i}")
}

/// The card's buttons as Telegram gets them: (label, callback data).
pub fn button_data(card: &Outgoing) -> Vec<(String, String)> {
    card.buttons.iter().enumerate().map(|(i, (label, _))| (label.clone(), callback(card.id, i))).collect()
}

/// Cards not sent yet whose next try is due, oldest first.
pub fn outbox(store: &Store, now: f64) -> anyhow::Result<Vec<Outgoing>> {
    let mut st = store.conn().prepare(&format!("SELECT {CARD_COLUMNS} FROM cards WHERE sent IS NULL AND next_try <= ?1 ORDER BY id"))?;
    let rows = st.query_map([now], card_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Telegram took part `part` (from 0) of a card that is sent in several parts, and that part is
/// `chat_message_id`. A next try starts at the part after it, so no part is sent twice.
/// The card keeps the bot that sent it ([`super::accounts::sending_bot`]).
pub fn card_part_sent(store: &Store, id: i64, part: usize, chat_message_id: Option<i64>) -> anyhow::Result<()> {
    store.conn().execute(
        "UPDATE cards SET parts_sent = ?2, chat_message_id = ?3, bot = ?4 WHERE id = ?1",
        params![id, part as i64 + 1, chat_message_id, super::accounts::sending_bot()],
    )?;
    Ok(())
}

/// How many parts of the card Telegram took already.
pub fn parts_sent(store: &Store, id: i64) -> anyhow::Result<usize> {
    Ok(store.conn().query_row("SELECT parts_sent FROM cards WHERE id = ?1", [id], |r| r.get::<_, i64>(0))? as usize)
}

/// Telegram took the card. `chat_message_id` lets later edits change it, through the bot that sent
/// it ([`super::accounts::sending_bot`]), which the card keeps.
pub fn card_sent(store: &Store, id: i64, chat_message_id: Option<i64>, now: f64) -> anyhow::Result<()> {
    store.conn().execute(
        "UPDATE cards SET sent = ?2, chat_message_id = ?3, tries = tries + 1, error = NULL, bot = ?4 WHERE id = ?1",
        params![id, now, chat_message_id, super::accounts::sending_bot()],
    )?;
    Ok(())
}

/// Sending the card failed. It stays in the outbox, and the wait before the next try doubles from
/// 30 seconds up to [`MAX_RETRY_SECS`]. Returns the time of the next try.
pub fn card_failed(store: &Store, id: i64, error: &str, now: f64) -> anyhow::Result<f64> {
    let tries: i64 = store.conn().query_row("SELECT tries FROM cards WHERE id = ?1", [id], |r| r.get(0))?;
    let next = now + (30.0 * 2f64.powi(tries.min(10) as i32)).min(MAX_RETRY_SECS);
    store.conn().execute(
        "UPDATE cards SET tries = tries + 1, next_try = ?2, error = ?3 WHERE id = ?1",
        params![id, next, crate::hook::truncate(&telegram::redact(error), 300)],
    )?;
    Ok(next)
}

/// A card that was closed before Telegram took it leaves the outbox unsent. Its row keeps the
/// reason.
pub fn card_dropped(store: &Store, id: i64, now: f64) -> anyhow::Result<()> {
    store.conn().execute("UPDATE cards SET sent = ?2, error = 'closed before Telegram took it' WHERE id = ?1", params![id, now])?;
    Ok(())
}

/// Closes the open cards of tasks that no longer wait for the founder, whichever way the answer
/// came (Telegram, the terminal or the dashboard).
pub fn close_answered(store: &Store) -> anyhow::Result<usize> {
    Ok(store.conn().execute(
        "UPDATE cards SET open = 0, note = CASE WHEN note = '' THEN 'Answered. The task is back in the queue.' ELSE note END
         WHERE open = 1 AND task IS NOT NULL AND task NOT IN (SELECT id FROM tasks WHERE status = 'blocked')",
        [],
    )?)
}

/// The question the task's newest card asked, and that card's id.
pub fn last_question(store: &Store, task: i64) -> anyhow::Result<Option<(i64, String)>> {
    Ok(store
        .conn()
        .query_row("SELECT id, question FROM cards WHERE task = ?1 AND question IS NOT NULL ORDER BY id DESC LIMIT 1", [task], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

/// A tap on a card's button that may act.
#[derive(Clone, Debug, PartialEq)]
pub struct Tap {
    pub card: i64,
    pub task: Option<i64>,
    /// The command the card stored for that button.
    pub command: String,
    /// The button's label: words a worker may have written.
    pub label: String,
}

/// A button tap: `c:<card>:<button>`. None when the data is not a card button. Otherwise the
/// command to run, or the reason the tap is refused: the card is unknown, or closed because its
/// task asks a newer question or no longer waits for an answer. An old card's button therefore
/// never answers a newer question.
pub fn tap(store: &Store, data: &str) -> Option<Result<Tap, String>> {
    let rest = data.strip_prefix("c:")?;
    let (card_id, i) = rest.split_once(':')?;
    let (card_id, i): (i64, usize) = (card_id.parse().ok()?, i.parse().ok()?);
    let unknown = || Err(format!("This button is on a card jazari doesn't know (C{card_id}), so it did nothing."));
    let Ok(Some(c)) = card(store, card_id) else { return Some(unknown()) };
    let Some((label, command)) = c.buttons.get(i).cloned() else { return Some(unknown()) };
    if !c.open {
        return Some(Err(closed_reason(store, &c, "This button is on")));
    }
    Some(Ok(Tap { card: c.id, task: c.task, command, label }))
}

// ---------- edits in the chat ----------

/// Whether Telegram refused an edit for good: the chat message is gone or too old to change.
/// Trying again would fail the same way.
fn never_editable(e: &anyhow::Error) -> bool {
    let e = e.to_string();
    ["message to edit not found", "message can't be edited", "MESSAGE_ID_INVALID"].iter().any(|w| e.contains(w))
}

/// Brings the chat up to date with the ledger, with edits only, which don't notify the phone:
/// each acknowledgement shows its message's status above jazari's reply, and each card shows its
/// note (answered, closed, the result) and loses its buttons once it is closed. Only messages
/// that changed since the last round are read. A failed edit doesn't stop the others: it is tried
/// again in the next round, or given up when the chat message can never be edited. Only the
/// messages and cards of `bot`'s own chat are edited, because a bot can't edit another bot's.
pub fn sync<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, now: f64) -> anyhow::Result<usize> {
    let mut edits = 0;
    let c = store.conn();
    let mut st = c.prepare(&format!(
        "SELECT {MESSAGE_COLUMNS}, shown, ack_body, ack_buttons, version FROM messages
         WHERE ack_message_id IS NOT NULL AND status != 'received' AND version != synced AND {BOT} = ?1 ORDER BY id"
    ))?;
    let n = MESSAGE_COLUMN_COUNT;
    let acks = st
        .query_map([&bot.account], |r| Ok((message_from(r)?, r.get::<_, String>(n)?, r.get::<_, String>(n + 1)?, r.get::<_, String>(n + 2)?, r.get::<_, i64>(n + 3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let done = |id: i64, shown: &str, version: i64| c.execute("UPDATE messages SET shown = ?2, synced = ?3 WHERE id = ?1", params![id, shown, version]);
    for (m, shown, body, buttons, version) in acks {
        let Some(ack) = m.ack_message_id else { continue };
        let line = ack_text(&m);
        if shown == line {
            done(m.id, &line, version)?;
            continue;
        }
        let text = if body.is_empty() { line.clone() } else { format!("{line}\n\n{body}") };
        // The reply's buttons are a held choice, which ends after its hold time.
        let buttons: Vec<(String, String)> = if now - m.received <= crate::jazari::classify::HOLD_SECS { serde_json::from_str(&buttons).unwrap_or_default() } else { Vec::new() };
        match bot.edit(chat, ack, &text, &buttons) {
            Ok(()) => {
                if let Some(own) = m.chat_message_id {
                    bot.react(chat, own, reaction(&m));
                }
                done(m.id, &line, version)?;
                edits += 1;
            }
            Err(e) if never_editable(&e) => {
                eprintln!("[jazari] M{}'s reply can't be edited any more, so it keeps its old status: {e}", m.id);
                done(m.id, &line, version)?;
            }
            Err(e) => eprintln!("[jazari] couldn't update M{}'s reply; the next round tries again: {e}", m.id),
        }
    }
    let mut st = c.prepare(&format!("SELECT {CARD_COLUMNS}, note FROM cards WHERE chat_message_id IS NOT NULL AND note != shown AND {BOT} = ?1 ORDER BY id"))?;
    let cards = st.query_map([&bot.account], |r| Ok((card_from(r)?, r.get::<_, String>(11)?)))?.collect::<Result<Vec<_>, _>>()?;
    for (card, note) in cards {
        let Some(id) = card.chat_message_id else { continue };
        let buttons = if card.open { button_data(&card) } else { Vec::new() };
        // A long card went out in parts, and `chat_message_id` is the last one.
        let last = telegram::split(&card.text, telegram::MAX_MESSAGE_CHARS).pop().unwrap_or_default();
        match bot.edit(chat, id, &format!("{last}\n\n{note}"), &buttons) {
            Ok(()) => edits += 1,
            Err(e) if never_editable(&e) => eprintln!("[jazari] card C{} can't be edited any more: {e}", card.id),
            Err(e) => {
                eprintln!("[jazari] couldn't update card C{}; the next round tries again: {e}", card.id);
                continue;
            }
        }
        c.execute("UPDATE cards SET shown = ?2 WHERE id = ?1", params![card.id, note])?;
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::store::NewTask;
    use crate::jazari::telegram::tests::Fake;
    use serde_json::json;

    fn tg<'a>(update: i64, text: &'a str) -> Incoming<'a> {
        Incoming { channel: "telegram", update_id: Some(update), chat_message_id: Some(update * 10), text, ..Default::default() }
    }

    fn statuses(store: &Store, id: i64) -> Vec<String> {
        trail(store, id).unwrap().unwrap().1.into_iter().map(|e| e.status).collect()
    }

    #[test]
    fn the_same_update_twice_is_one_message_and_a_stored_one_is_handled_after_a_stop() {
        let s = Store::memory();
        let id = received(&s, &tg(812, "/status"), 1.0).unwrap().expect("a new message");
        // A stop before it was acted on: the update comes back, and it is still to handle.
        assert_eq!(received(&s, &tg(812, "/status"), 2.0).unwrap(), Some(id));
        assert_eq!(unhandled(&s).unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), vec![id]);
        understood(&s, id, "command", None, None, 3.0).unwrap();
        result(&s, id, "changed", "status sent", 3.0).unwrap();
        assert_eq!(received(&s, &tg(812, "/status"), 4.0).unwrap(), None, "a handled update never acts twice");
        assert!(unhandled(&s).unwrap().is_empty());
        let count: i64 = s.conn().query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        assert_eq!(statuses(&s, id), ["received", "understood", "result"]);
        // Messages from the terminal have no update id, and each is its own message.
        let a = received(&s, &Incoming { channel: "terminal", text: "x", ..Default::default() }, 5.0).unwrap();
        let b = received(&s, &Incoming { channel: "terminal", text: "x", ..Default::default() }, 5.0).unwrap();
        assert!(a.is_some() && b.is_some() && a != b);
        assert!(understood(&s, id, "chatter", None, None, 6.0).is_err());
    }

    #[test]
    fn message_ids_are_looked_up_only_in_the_chat_of_the_bot_that_has_them() {
        let s = Store::memory();
        // Each bot counts its own update ids: the same update from another bot is a new message.
        let a = received(&s, &Incoming { bot: Some("default"), ..tg(7, "/status") }, 1.0).unwrap();
        let b = received(&s, &Incoming { bot: Some("alerts"), ..tg(7, "/status") }, 1.0).unwrap();
        assert!(a.is_some() && b.is_some() && a != b);
        assert_eq!(message(&s, b.unwrap()).unwrap().unwrap().bot.as_deref(), Some("alerts"));
        // A card sent through the default bot is found and edited only through it.
        let t = blocked_task(&s);
        let card = store_card(&s, None, Some(t), Some("How do we get Rust?"), "❓ How?", &[], 1.0).unwrap().unwrap();
        card_sent(&s, card, Some(500), 1.0).unwrap();
        assert_eq!(card_in_chat(&s, "default", 500).unwrap().map(|c| c.id), Some(card));
        assert_eq!(card_in_chat(&s, "alerts", 500).unwrap(), None, "the new bot's message 500 is another message");
        assert_eq!(replied_card(&s, "alerts", 500).unwrap(), None);
        s.conn().execute("UPDATE cards SET open = 0, note = 'Answered.' WHERE id = ?1", [card]).unwrap();
        let other = Bot::of("alerts", Fake::default());
        assert_eq!(sync(&other, 42, &s, 2.0).unwrap(), 0, "a bot never edits another bot's card");
        assert!(other.transport.calls.borrow().is_empty());
        let own = Bot::new(Fake::default());
        assert_eq!(sync(&own, 42, &s, 2.0).unwrap(), 1);
    }

    #[test]
    fn secrets_are_redacted_before_the_text_is_stored() {
        let s = Store::memory();
        let id = received(&s, &tg(1, "use GITHUB_TOKEN=ghx1234567890 please"), 1.0).unwrap().unwrap();
        assert_eq!(message(&s, id).unwrap().unwrap().text, "use GITHUB_TOKEN=[redacted] please");
    }

    fn blocked_task(s: &Store) -> i64 {
        s.add_product("shop", "/r", 0.0).unwrap();
        let t = s.add_task(&NewTask { product: "shop", role: "engineer", title: "Rust", ..Default::default() }, 0.0).unwrap();
        s.wait_for_founder(t, Some("How do we get Rust?"), None, 1.0).unwrap();
        t
    }

    #[test]
    fn an_answer_is_tied_to_the_run_that_used_it_and_gets_its_result() {
        let s = Store::memory();
        let t = blocked_task(&s);
        let card = store_card(&s, None, Some(t), Some("How do we get Rust?"), "❓ #1 Rust", &[("1. Image".into(), format!("/answer {t} Image"))], 1.0).unwrap().unwrap();
        let m = received(&s, &Incoming { tapped: true, card: Some(card), ..tg(5, &format!("/answer {t} Image")) }, 2.0).unwrap().unwrap();
        understood(&s, m, "answer", Some("shop"), Some(t), 2.0).unwrap();
        s.reply(t, "Image", 2.0).unwrap();
        s.add_reply(t, "answer", "Image", false, 2.0).unwrap();
        acted(&s, m, "back in the queue", 2.0).unwrap();
        answered(&s, m, t, 2.0).unwrap();
        let c = super::card(&s, card).unwrap().unwrap();
        assert!(!c.open);
        assert_eq!(used(&s, t, 3.0).unwrap(), vec![m]);
        assert_eq!(message(&s, m).unwrap().unwrap().status, "in_run");
        let run = s.add_run(&crate::jazari::store::Run { task: t, started: 3.0, ended: 4.0, outcome: "blocked".into(), ..Default::default() }).unwrap();
        assert_eq!(finished(&s, t, run, 3.0, "no_effect", &format!("run {run} asked the same question again"), 4.0).unwrap(), vec![m]);
        let got = message(&s, m).unwrap().unwrap();
        assert_eq!((got.status.as_str(), got.effect.as_deref(), got.run), ("result", Some("no_effect"), Some(run)));
        assert_eq!(statuses(&s, m), ["received", "understood", "acted", "in_run", "result"]);
        assert_eq!(ack_text(&got), format!("M{m} · answer to #{t} · no effect: run {run} asked the same question again"));
        assert_eq!(reaction(&got), "🤔");
        let (run_of_reply, effect): (Option<i64>, Option<String>) = s.conn().query_row("SELECT run, effect FROM replies WHERE task = ?1", [t], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((run_of_reply, effect.as_deref()), (Some(run), Some("no_effect")), "the replies table knows the run too");
        assert_eq!(of_run(&s, run).unwrap().len(), 1);
        assert!(finished(&s, t, run, 3.0, "maybe", "", 5.0).is_err());
        // A reply that came after the run started was not used by it.
        s.add_reply(t, "answer", "later", true, 3.5).unwrap();
        finished(&s, t, run, 3.0, "changed", "", 5.0).unwrap();
        let later: Option<i64> = s.conn().query_row("SELECT run FROM replies WHERE text = 'later'", [], |r| r.get(0)).unwrap();
        assert_eq!(later, None);
    }

    #[test]
    fn questions_about_the_same_thing_match_and_new_ones_do_not() {
        let a = "How should the worker container get a Rust toolchain?\n1. Preinstall Rust in image: no download\n2. Allow static.rust-lang.org: a new host\nRecommended: Preinstall Rust in image";
        let b = "The proxy refused static.rust-lang.org. How should the worker get a Rust toolchain?\n1. Preinstall Rust in image\n2. Allow static.rust-lang.org\nRecommended: Preinstall Rust in image";
        assert!(same_question(a, b));
        assert!(same_question("Which name?", "which NAME"));
        assert!(!same_question(a, "Which SMS provider should login use?\n1. Twilio\n2. MessageBird"));
    }

    #[test]
    fn the_list_puts_messages_that_need_a_look_first() {
        let s = Store::memory();
        let ok = received(&s, &tg(1, "/status"), 1.0).unwrap().unwrap();
        result(&s, ok, "changed", "status sent", 1.0).unwrap();
        let fwd = received(&s, &tg(2, "/approve 14"), 2.0).unwrap().unwrap();
        understood(&s, fwd, "forwarded", None, None, 2.0).unwrap();
        ignored(&s, fwd, "a forwarded message is never run as a command", 2.0).unwrap();
        let fb = received(&s, &tg(3, "shorter replies"), 3.0).unwrap().unwrap();
        understood(&s, fb, "feedback", Some("shop"), None, 3.0).unwrap();
        result(&s, fb, "recorded", "saved as feedback", 3.0).unwrap();
        let ids: Vec<i64> = list(&s, None, Some(10)).unwrap().iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![fwd, fb, ok]);
        assert_eq!(list(&s, Some("shop"), None).unwrap().len(), 1);
        let text = list_text(&list(&s, None, Some(10)).unwrap());
        assert!(text.lines().next().unwrap().starts_with(&format!("⚠ M{fwd}")), "{text}");
        let (m, events) = trail(&s, fwd).unwrap().unwrap();
        let t = trail_text(&m, &events);
        assert!(t.starts_with(&format!("M{fwd} · forwarded message · ignored")) && t.contains("never run as a command"), "{t}");
        assert_eq!(list_text(&[]), "No messages yet.");
    }

    #[test]
    fn events_reach_the_audit_once_without_the_text() {
        let s = Store::memory();
        let id = received(&s, &tg(1, "my secret plan"), 1.0).unwrap().unwrap();
        understood(&s, id, "feedback", None, None, 1.0).unwrap();
        let events = unaudited(&s).unwrap();
        assert_eq!(events.len(), 2);
        let data = audit_data(&events[0].0, &events[0].1);
        assert_eq!((audit_kind(&events[0].0.status), data["message"].as_i64(), data["update_id"].as_i64()), ("message.received", Some(id), Some(1)));
        assert!(!data.to_string().contains("secret plan"));
        audited(&s, &events.iter().map(|(e, _)| e.id).collect::<Vec<_>>()).unwrap();
        assert!(unaudited(&s).unwrap().is_empty());
        assert_eq!(audit_kind("in_run"), "message.used");
    }

    #[test]
    fn a_card_stays_in_the_outbox_until_telegram_takes_it() {
        let s = Store::memory();
        let id = store_card(&s, Some("hold:shop"), None, None, "⚠️ shop is on hold", &[], 1.0).unwrap().unwrap();
        assert_eq!(store_card(&s, Some("hold:shop"), None, None, "again", &[], 2.0).unwrap(), None, "once per key");
        assert_eq!(outbox(&s, 1.0).unwrap().len(), 1);
        assert_eq!(card_failed(&s, id, "Telegram couldn't be reached", 10.0).unwrap(), 40.0);
        assert!(outbox(&s, 39.0).unwrap().is_empty(), "it waits before the next try");
        assert_eq!(card_failed(&s, id, "down", 40.0).unwrap(), 100.0, "the wait doubles");
        let c = outbox(&s, 100.0).unwrap().remove(0);
        assert_eq!((c.tries, c.error.as_deref()), (2, Some("down")));
        card_sent(&s, id, Some(77), 101.0).unwrap();
        assert!(outbox(&s, 1e9).unwrap().is_empty());
        assert_eq!(card_in_chat(&s, "default", 77).unwrap().unwrap().id, id);
    }

    #[test]
    fn an_old_card_s_button_does_not_answer_a_newer_question() {
        let s = Store::memory();
        let t = blocked_task(&s);
        let buttons = vec![("1. Image".to_string(), format!("/answer {t} Image")), ("2. Host".to_string(), format!("/answer {t} Host"))];
        let old = store_card(&s, None, Some(t), Some("How do we get Rust?"), "❓ old", &buttons, 1.0).unwrap().unwrap();
        let tap_ok = tap(&s, &callback(old, 1)).unwrap().unwrap();
        assert_eq!((tap_ok.command.as_str(), tap_ok.label.as_str(), tap_ok.task), (format!("/answer {t} Host").as_str(), "2. Host", Some(t)));
        let new = store_card(&s, None, Some(t), Some("Image or host?"), "❓ new", &buttons, 2.0).unwrap().unwrap();
        let refused = tap(&s, &callback(old, 0)).unwrap().unwrap_err();
        assert!(refused.contains(&format!("old card (C{old})")) && refused.contains(&format!("C{new}")), "{refused}");
        assert!(tap(&s, &callback(new, 0)).unwrap().is_ok());
        assert!(tap(&s, &callback(new, 9)).unwrap().is_err(), "no such button");
        assert!(tap(&s, "c:999:0").unwrap().is_err());
        assert!(tap(&s, "/approve 3").is_none() && tap(&s, "fc:abc:1").is_none(), "other buttons are not cards");
        // Answered from the terminal: the card closes at the supervisor's next tick.
        s.reply(t, "Image", 3.0).unwrap();
        assert_eq!(close_answered(&s).unwrap(), 1);
        let refused = tap(&s, &callback(new, 0)).unwrap().unwrap_err();
        assert!(refused.contains("closed card") && refused.contains("doesn't wait"), "{refused}");
        assert_eq!(last_question(&s, t).unwrap(), Some((new, "Image or host?".into())));
    }

    #[test]
    fn sync_edits_each_changed_acknowledgement_and_card_once() {
        let s = Store::memory();
        let t = blocked_task(&s);
        let card = store_card(&s, None, Some(t), Some("How?"), "❓ How?", &[("1. Image".into(), format!("/answer {t} Image"))], 1.0).unwrap().unwrap();
        card_sent(&s, card, Some(500), 1.0).unwrap();
        let m = received(&s, &tg(9, "Image please"), 2.0).unwrap().unwrap();
        understood(&s, m, "answer", Some("shop"), Some(t), 2.0).unwrap();
        acted(&s, m, "back in the queue", 2.0).unwrap();
        acked(&s, m, Some(901), "", &[]).unwrap();
        answered(&s, m, t, 2.0).unwrap();
        let bot = Bot::new(Fake::default());
        assert_eq!(sync(&bot, 42, &s, 5.0).unwrap(), 1, "only the card changed");
        {
            let calls = bot.transport.calls.borrow();
            let edit = &calls[0];
            assert_eq!(edit.0, "editMessageText");
            assert!(edit.1.contains(&("message_id".into(), "500".into())));
            let text = &edit.1.iter().find(|(k, _)| k == "text").unwrap().1;
            assert!(text.starts_with("❓ How?\n\nAnswered with M") && text.contains("Waiting for a run."), "{text}");
            assert!(!edit.1.iter().any(|(k, v)| k == "reply_markup" && v.contains("callback_data")), "a closed card loses its buttons");
        }
        bot.transport.calls.borrow_mut().clear();
        used(&s, t, 3.0).unwrap();
        assert_eq!(sync(&bot, 42, &s, 5.0).unwrap(), 1);
        let calls = bot.transport.calls.borrow().clone();
        assert_eq!(calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["editMessageText", "setMessageReaction"]);
        assert!(calls[0].1.contains(&("message_id".into(), "901".into())));
        assert!(calls[1].1.contains(&("message_id".into(), "90".into())), "the reaction goes on the founder's own message");
        bot.transport.calls.borrow_mut().clear();
        assert_eq!(sync(&bot, 42, &s, 5.0).unwrap(), 0, "nothing changed, nothing is edited");
        let _ = json!(null);
    }

    #[test]
    fn an_update_id_is_a_repeat_only_for_the_same_message_in_the_same_chat() {
        let s = Store::memory();
        let at = |chat: i64, update: i64, own: i64, text: &'static str| Incoming { chat: Some(chat), chat_message_id: Some(own), ..tg(update, text) };
        let first = received(&s, &at(42, 5, 50, "/status"), 1.0).unwrap().unwrap();
        understood(&s, first, "command", None, None, 1.0).unwrap();
        result(&s, first, "changed", "done", 1.0).unwrap();
        assert_eq!(received(&s, &at(42, 5, 50, "/status"), 2.0).unwrap(), None, "Telegram sent the same update again");
        // Telegram counts update ids again from the start after a week with no updates, and a
        // new bot has its own: the same id with another message is a new message.
        let later = received(&s, &at(42, 5, 812, "/pause 2h"), 3.0).unwrap().expect("a new message, not a repeat");
        let other_chat = received(&s, &at(43, 5, 50, "/status"), 4.0).unwrap().expect("a new message from another chat");
        assert!(later != first && other_chat != first && other_chat != later);
        assert_eq!(unhandled(&s).unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), vec![later, other_chat]);
    }

    #[test]
    fn a_refused_message_is_stored_as_ignored_at_once() {
        let s = Store::memory();
        let m = Incoming { form: "forwarded", refusal: Some(("forwarded", "it is forwarded")), reply_to: Some(500), ..tg(1, "/approve 3") };
        let id = received(&s, &m, 1.0).unwrap().unwrap();
        assert!(unhandled(&s).unwrap().is_empty(), "a restart can't run it");
        let got = message(&s, id).unwrap().unwrap();
        assert_eq!((got.form.as_str(), got.reply_to, got.status.as_str(), got.kind.as_str()), ("forwarded", Some(500), "ignored", "forwarded"));
        assert_eq!(statuses(&s, id), ["received", "understood", "ignored"]);
        let secret = received(&s, &tg(2, "use GITHUB_TOKEN=ghx1234567890"), 2.0).unwrap().unwrap();
        assert!(message(&s, secret).unwrap().unwrap().redacted && !message(&s, id).unwrap().unwrap().redacted);
    }

    #[test]
    fn a_typed_reply_to_a_closed_card_answers_nothing() {
        let s = Store::memory();
        let t = blocked_task(&s);
        let old = store_card(&s, None, Some(t), Some("How?"), "❓ How?", &[], 1.0).unwrap().unwrap();
        card_sent(&s, old, Some(500), 1.0).unwrap();
        assert_eq!(replied_card(&s, "default", 500).unwrap(), Some(Ok(t)));
        let new = store_card(&s, None, Some(t), Some("Image or host?"), "❓ Image or host?", &[], 2.0).unwrap().unwrap();
        let why = replied_card(&s, "default", 500).unwrap().unwrap().unwrap_err();
        assert!(why.starts_with(&format!("This reply is to an old card (C{old})")) && why.contains(&format!("C{new}")), "{why}");
        assert_eq!(replied_card(&s, "default", 999).unwrap(), None, "not a card");
    }

    /// Fails the edits of some chat messages with a given error.
    #[derive(Default)]
    struct FailingEdits {
        calls: std::cell::RefCell<Vec<crate::jazari::telegram::tests::Call>>,
        fail: std::cell::RefCell<std::collections::HashMap<i64, &'static str>>,
    }

    impl Transport for FailingEdits {
        fn call(&self, method: &str, params: &[(&str, String)], _wait: u64) -> anyhow::Result<serde_json::Value> {
            self.calls.borrow_mut().push((method.into(), params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()));
            let id: i64 = params.iter().find(|(k, _)| *k == "message_id").and_then(|(_, v)| v.parse().ok()).unwrap_or_default();
            if method == "editMessageText"
                && let Some(e) = self.fail.borrow().get(&id)
            {
                anyhow::bail!("Bad Request: {e}");
            }
            Ok(json!(true))
        }
    }

    fn edited(bot: &Bot<FailingEdits>) -> Vec<(i64, String, String)> {
        let get = |c: &Vec<(String, String)>, k: &str| c.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default();
        bot.transport.calls.borrow().iter().filter(|c| c.0 == "editMessageText").map(|c| (get(&c.1, "message_id").parse().unwrap(), get(&c.1, "text"), get(&c.1, "reply_markup"))).collect()
    }

    #[test]
    fn a_failed_edit_does_not_stop_the_others_and_a_lost_message_is_given_up() {
        let s = Store::memory();
        let ids: Vec<i64> = (1..=3).map(|u| received(&s, &tg(u, "/pause"), 1.0).unwrap().unwrap()).collect();
        for (i, id) in ids.iter().enumerate() {
            acked(&s, *id, Some(900 + i as i64), "", &[]).unwrap();
            understood(&s, *id, "command", None, None, 2.0).unwrap();
        }
        let bot = Bot::new(FailingEdits::default());
        bot.transport.fail.borrow_mut().extend([(900, "message to edit not found"), (901, "Too Many Requests: retry after 5")]);
        assert_eq!(sync(&bot, 42, &s, 2.0).unwrap(), 1, "the third reply is edited after two failures");
        assert_eq!(edited(&bot).iter().map(|e| e.0).collect::<Vec<_>>(), [900, 901, 902]);
        bot.transport.calls.borrow_mut().clear();
        bot.transport.fail.borrow_mut().clear();
        assert_eq!(sync(&bot, 42, &s, 3.0).unwrap(), 1, "only the edit that may work later is tried again");
        assert_eq!(edited(&bot).iter().map(|e| e.0).collect::<Vec<_>>(), [901]);
        bot.transport.calls.borrow_mut().clear();
        assert_eq!(sync(&bot, 42, &s, 4.0).unwrap(), 0, "messages that did not change are not read again");
    }

    #[test]
    fn an_edit_keeps_jazari_s_reply_and_its_buttons_while_they_hold() {
        let s = Store::memory();
        let t = blocked_task(&s);
        let buttons = vec![("Queue it".to_string(), "/confirm k1 idea".to_string())];
        let held = received(&s, &tg(1, "/answer 1 Image"), 100.0).unwrap().unwrap();
        understood(&s, held, "answer", Some("shop"), Some(t), 100.0).unwrap();
        acked(&s, held, Some(901), "ok\nTask #1 is back in the queue.", &buttons).unwrap();
        acted(&s, held, "back in the queue", 100.0).unwrap();
        let bot = Bot::new(FailingEdits::default());
        sync(&bot, 42, &s, 200.0).unwrap();
        let (_, text, markup) = edited(&bot).remove(0);
        assert_eq!(text, format!("M{held} · answer to #{t} · back in the queue\n\nok\nTask #1 is back in the queue."));
        assert!(markup.contains("/confirm k1 idea"), "the buttons stay while the choice is held: {markup}");
        bot.transport.calls.borrow_mut().clear();
        used(&s, t, 100.0 + crate::jazari::classify::HOLD_SECS + 1.0).unwrap();
        sync(&bot, 42, &s, 100.0 + crate::jazari::classify::HOLD_SECS + 1.0).unwrap();
        let (_, text, markup) = edited(&bot).remove(0);
        assert!(text.ends_with("\n\nok\nTask #1 is back in the queue."), "{text}");
        assert!(!markup.contains("callback_data"), "an ended choice loses its buttons: {markup}");
    }
}
