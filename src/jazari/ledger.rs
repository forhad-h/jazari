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
//! Messages between a founder session and the builder (`channel = 'session'`) use the same
//! table, with two more states:
//! - `awaiting_confirm`: a tier 2 request waits for the founder's own step (a Telegram card with
//!   an authenticator code, or a code typed into jazari's own prompt);
//! - `delivered`: the guard hook handed a builder message (`direction = 'out'`) to the session.
//!
//! Such a message also keeps the session's id (`peer`), its thread (`task:<n>`, `supervisor`,
//! `product:<name>`), its tier, what proved it, and a hash of its text for the repeat check.
//!
//! The bridge and the CLI write the ledger. Only the supervisor copies its events into the audit
//! record. The text is kept in the local store with no time limit, and secrets are redacted before
//! it is stored.

use crate::jazari::store::Store;
use crate::jazari::telegram::{self, Bot, Transport};
use rusqlite::{OptionalExtension, params};

pub const STATES: [&str; 9] = ["received", "understood", "awaiting_confirm", "acted", "delivered", "in_run", "result", "ignored", "failed"];
pub const KINDS: [&str; 13] = ["unknown", "command", "answer", "approval", "idea", "feedback", "question", "forwarded", "other", "note", "stop", "link", "receipt"];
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
    /// `in` (to jazari) or `out` (from the builder to a founder session).
    pub direction: String,
    /// The founder session's id, for a `session` message.
    pub peer: Option<String>,
    /// `task:<n>`, `supervisor` or `product:<name>`, for a `session` message.
    pub thread: Option<String>,
    /// 0, 1 or 2, for a `session` message.
    pub tier: Option<i64>,
    /// What proved it: `quote:<uuid>`, `presence`, `totp`, `telegram:C<card>` or `none`.
    pub proof: Option<String>,
    /// When a pending request or an undelivered message expires.
    pub expires: Option<f64>,
}

const MESSAGE_COLUMNS: &str = "id, channel, update_id, chat_message_id, ack_message_id, card, received, text, kind, tapped, product, task, run, status, effect, detail, updated, chat, form, reply_to, redacted, bot, direction, peer, thread, tier, proof, expires";
/// How many columns [`MESSAGE_COLUMNS`] has.
const MESSAGE_COLUMN_COUNT: usize = 28;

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
        direction: r.get(22)?,
        peer: r.get(23)?,
        thread: r.get(24)?,
        tier: r.get(25)?,
        proof: r.get(26)?,
        expires: r.get(27)?,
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
/// starts. A founder session's message is never the bridge's to handle: the session's own
/// command acts on it, and a builder message waits for the session's hook.
pub fn unhandled(store: &Store) -> anyhow::Result<Vec<Message>> {
    query(store, &format!("status = 'received' AND channel != '{SESSION}' ORDER BY id"), [])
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

/// The kinds of message a run uses: the founder's answers, decisions and notes.
const USED_KINDS: &str = "kind IN ('answer', 'approval', 'note')";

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
        "awaiting_confirm" => "message.awaiting_confirm",
        "delivered" => "message.delivered",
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
        "direction": m.direction, "peer": m.peer, "thread": m.thread, "tier": m.tier, "proof": m.proof,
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
        "note" => on("note to"),
        "stop" => on("stop of"),
        "link" => "session link".into(),
        "receipt" => on("receipt for"),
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
        "direction": m.direction, "peer": m.peer, "thread": m.thread, "tier": m.tier, "proof": m.proof, "expires": m.expires,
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

// ---------- founder sessions ----------

/// The channel of a message between a founder session and the builder.
pub const SESSION: &str = "session";

/// A message between a founder session and the builder, as it arrives.
#[derive(Clone, Debug)]
pub struct SessionIncoming<'a> {
    /// `in` (from the session) or `out` (from the builder to the session).
    pub direction: &'a str,
    /// The founder session's id.
    pub peer: &'a str,
    pub thread: &'a str,
    pub tier: u8,
    pub proof: &'a str,
    /// One of [`KINDS`].
    pub kind: &'a str,
    pub product: Option<&'a str>,
    pub task: Option<i64>,
    pub text: &'a str,
    pub expires: Option<f64>,
    /// The message it answers.
    pub reply_to: Option<i64>,
}

/// The hash of a text for the repeat check: case and spaces made uniform, so the same words
/// with other spacing are the same text.
pub fn text_hash(text: &str) -> String {
    use sha2::Digest;
    let norm = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    sha2::Sha256::digest(norm.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// The first 8 characters of a session id, as the founder sees it.
pub fn short(id: &str) -> &str {
    &id[..id.char_indices().nth(8).map_or(id.len(), |(i, _)| i)]
}

/// Stores a session message before anything acts on it, and returns its id.
pub fn session_message(store: &Store, m: &SessionIncoming, now: f64) -> anyhow::Result<i64> {
    anyhow::ensure!(matches!(m.direction, "in" | "out"), "a direction is `in` or `out`: {}", m.direction);
    anyhow::ensure!(KINDS.contains(&m.kind), "not a message kind: {}", m.kind);
    anyhow::ensure!(m.tier <= 2, "a tier is 0, 1 or 2");
    let c = store.conn();
    let text = telegram::redact(m.text.trim());
    store.atomically(|| {
        c.execute(
            "INSERT INTO messages (channel, form, reply_to, redacted, received, text, kind, product, task, updated, direction, peer, thread, tier, proof, hash, expires)
             VALUES (?1, 'typed', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?4, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![SESSION, m.reply_to, text != m.text.trim(), now, text, m.kind, m.product, m.task, m.direction, m.peer, m.thread, m.tier, m.proof, text_hash(m.text), m.expires],
        )?;
        let id = c.last_insert_rowid();
        let detail = if m.direction == "in" { format!("from session {}", short(m.peer)) } else { format!("for session {}", short(m.peer)) };
        step(store, id, "received", &detail, now)?;
        Ok(id)
    })
}

/// Writes the build event of a note, but only when `state` differs from the state last written for
/// the same kind and subject, so a check that runs on every tick writes one event for one change.
/// `state` goes into `data.state`. True when an event was written.
///
/// The event of a diagnosis also keeps the option labels of the task's question at that time
/// in `data.options`. A short answer by number is checked against them later, because the
/// options can be reordered after the question was asked.
#[allow(clippy::too_many_arguments)]
pub fn note_event(store: &Store, kind: &str, subject: &str, state: &str, product: Option<&str>, task: Option<i64>, detail: &str, mut data: serde_json::Value, now: f64) -> anyhow::Result<bool> {
    let key = format!("noted:{kind}:{subject}");
    if store.get(&key)?.as_deref() == Some(state) {
        return Ok(false);
    }
    data["state"] = serde_json::json!(state);
    if kind == crate::control::notes::DIAGNOSIS
        && let Some(t) = task.map(|t| store.task(t)).transpose()?.flatten()
        && let Some(q) = t.question.as_deref()
    {
        data["options"] = serde_json::json!(option_labels(q));
    }
    crate::jazari::feed::add(store, kind, product, task, detail, &data, now)?;
    store.put(&key, state)?;
    Ok(true)
}

/// A tier 2 request waits for the founder's own step until `expires`. A request from a session
/// also gives a note for the dashboard.
pub fn awaiting_confirm(store: &Store, id: i64, detail: &str, expires: f64, now: f64) -> anyhow::Result<()> {
    store.conn().execute("UPDATE messages SET expires = ?2 WHERE id = ?1", params![id, expires])?;
    step(store, id, "awaiting_confirm", detail, now)?;
    if let Some(m) = message(store, id)?.filter(|m| m.channel == SESSION && m.direction == "in") {
        let peer = m.peer.clone().unwrap_or_default();
        let line = format!("A session ({}) asks to run: {}", short(&peer), crate::hook::truncate(&m.text.split_whitespace().collect::<Vec<_>>().join(" "), 80));
        let data = serde_json::json!({ "session": peer, "message": id });
        if let Err(e) = note_event(store, crate::control::notes::SESSION_REQUEST, &peer, &format!("M{id}"), m.product.as_deref(), m.task, &line, data, now) {
            eprintln!("jazari: can't write the note of request M{id}: {e:#}");
        }
    }
    Ok(())
}

/// The founder confirmed a waiting request: what proved it replaces the request's proof.
pub fn confirmed(store: &Store, id: i64, proof: &str, detail: &str, now: f64) -> anyhow::Result<()> {
    let n = store.conn().execute("UPDATE messages SET proof = ?2 WHERE id = ?1 AND status = 'awaiting_confirm'", params![id, proof])?;
    anyhow::ensure!(n == 1, "M{id} doesn't wait for a confirmation");
    step(store, id, "acted", detail, now)
}

/// The guard hook handed a builder message to its session.
pub fn delivered(store: &Store, id: i64, now: f64) -> anyhow::Result<()> {
    step(store, id, "delivered", "handed to the session", now)
}

/// Builder messages for `peer` that the session has not had yet and that have not expired,
/// oldest first.
pub fn undelivered(store: &Store, peer: &str, now: f64) -> anyhow::Result<Vec<Message>> {
    query(
        store,
        &format!("channel = '{SESSION}' AND direction = 'out' AND peer = ?1 AND status = 'received' AND (expires IS NULL OR expires > ?2) ORDER BY id"),
        params![peer, now],
    )
}

/// The newest builder messages for `peer`, delivered or not, newest first: at most `limit`.
pub fn sent_to_session(store: &Store, peer: &str, limit: usize) -> anyhow::Result<Vec<Message>> {
    query(store, &format!("channel = '{SESSION}' AND direction = 'out' AND peer = ?1 ORDER BY id DESC LIMIT ?2"), params![peer, limit as i64])
}

/// Builder messages for `peer` that wait since before `before` and are still undelivered,
/// oldest first. The dashboard marks such a session as needing the founder.
pub fn late(store: &Store, before: f64, now: f64) -> anyhow::Result<Vec<Message>> {
    query(
        store,
        &format!("channel = '{SESSION}' AND direction = 'out' AND status = 'received' AND received < ?1 AND (expires IS NULL OR expires > ?2) ORDER BY id"),
        params![before, now],
    )
}

/// When jazari last handed `peer` a builder message on `thread`. A typed prompt must be newer
/// than that to answer the builder on the same thread.
pub fn last_delivered(store: &Store, peer: &str, thread: &str) -> anyhow::Result<Option<f64>> {
    Ok(store.conn().query_row(
        &format!(
            "SELECT MAX(e.at) FROM message_events e JOIN messages m ON m.id = e.message
             WHERE m.channel = '{SESSION}' AND m.direction = 'out' AND m.peer = ?1 AND m.thread = ?2 AND e.status = 'delivered'"
        ),
        params![peer, thread],
        |r| r.get(0),
    )?)
}

/// The kinds of build event that keep the id of a question of jazari's chat in `data.question`
/// (`q` and the time in milliseconds) and what it proposed: the chat's own look at a stuck task,
/// and each proposal that the chat made to the founder.
pub const CHAT_QUESTION_KINDS: [&str; 2] = [crate::control::notes::DIAGNOSIS, "control.propose"];

/// The build events of the chat question `id`, oldest first.
pub fn chat_question(store: &Store, id: &str) -> anyhow::Result<Vec<crate::jazari::feed::Event>> {
    let mut st = store.conn().prepare("SELECT id, at, kind, product, task, detail, data FROM build_events WHERE kind IN (?1, ?2) AND json_extract(data, '$.question') = ?3 ORDER BY id")?;
    let rows = st.query_map(params![CHAT_QUESTION_KINDS[0], CHAT_QUESTION_KINDS[1], id], event_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The newest chat question about `task`: its id and the time of its newest event.
pub fn last_chat_question(store: &Store, task: i64) -> anyhow::Result<Option<(String, f64)>> {
    Ok(store
        .conn()
        .query_row(
            "SELECT json_extract(data, '$.question'), at FROM build_events WHERE kind IN (?1, ?2) AND task = ?3 AND json_type(data, '$.question') = 'text' ORDER BY id DESC LIMIT 1",
            params![CHAT_QUESTION_KINDS[0], CHAT_QUESTION_KINDS[1], task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// The option labels of a stored question, in their order: option 1 first.
pub fn option_labels(question: &str) -> Vec<String> {
    crate::jazari::asks::Question::parse(question).choices.into_iter().map(|c| c.label).collect()
}

/// Whether the chat's newest numbered ask to answer `task` with `text` is still open: None when
/// no such ask was opened (a proposal that joined the task's question opens none).
pub fn chat_ask_open(store: &Store, task: i64, text: &str, now: f64) -> anyhow::Result<Option<bool>> {
    let flat = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut st = store.conn().prepare("SELECT status, until, args FROM control_asks WHERE action = 'answer' ORDER BY id DESC")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?, r.get::<_, String>(2)?)))?;
    for row in rows {
        let (status, until, args) = row?;
        let args: serde_json::Value = serde_json::from_str(&args).unwrap_or_default();
        let of_task = args["task"].as_str().map(|t| t.trim().trim_start_matches('#').to_string()) == Some(task.to_string()) || args["task"].as_i64() == Some(task);
        if of_task && flat(args["text"].as_str().unwrap_or("")) == flat(text) {
            return Ok(Some(status == "open" && until > now));
        }
    }
    Ok(None)
}

/// Whether the question that `task` waits on crosses a hard line: any answer but the
/// recommended one needs a written override.
pub fn hard_line(store: &Store, task: i64) -> anyhow::Result<bool> {
    Ok(store.conn().query_row("SELECT hard_line FROM tasks WHERE id = ?1", [task], |r| r.get(0)).optional()?.unwrap_or(false))
}

/// How many tasks wait for the founder's answer or approval now.
pub fn waiting_tasks(store: &Store) -> anyhow::Result<i64> {
    Ok(store.conn().query_row("SELECT COUNT(*) FROM tasks WHERE status = 'blocked' AND (question IS NOT NULL OR approval IS NOT NULL)", [], |r| r.get(0))?)
}

fn event_row(r: &rusqlite::Row) -> rusqlite::Result<crate::jazari::feed::Event> {
    let data: String = r.get(6)?;
    Ok(crate::jazari::feed::Event { id: r.get(0)?, at: r.get(1)?, kind: r.get(2)?, product: r.get(3)?, task: r.get(4)?, detail: r.get(5)?, data: serde_json::from_str(&data).unwrap_or(serde_json::Value::Null) })
}

/// How many instructions (tier 1 and 2) `peer` sent since `since`. A refused one is not counted.
pub fn sent_by(store: &Store, peer: &str, since: f64) -> anyhow::Result<i64> {
    count(store, &format!("channel = '{SESSION}' AND direction = 'in' AND tier >= 1 AND peer = ?1 AND received >= ?2 AND status != 'ignored'"), params![peer, since])
}

/// How many instructions arrived on `thread` since `since`, from any session.
pub fn sent_on(store: &Store, thread: &str, since: f64) -> anyhow::Result<i64> {
    count(store, &format!("channel = '{SESSION}' AND direction = 'in' AND tier >= 1 AND thread = ?1 AND received >= ?2 AND status != 'ignored'"), params![thread, since])
}

/// How many builder messages went to `peer` on `thread` since `since`.
pub fn sent_to(store: &Store, peer: &str, thread: &str, since: f64) -> anyhow::Result<i64> {
    count(store, &format!("channel = '{SESSION}' AND direction = 'out' AND peer = ?1 AND thread = ?2 AND received >= ?3"), params![peer, thread, since])
}

/// How many instructions a proof authorized, such as one typed prompt (`quote:<uuid>`).
pub fn uses_of(store: &Store, proof: &str) -> anyhow::Result<i64> {
    count(store, &format!("channel = '{SESSION}' AND direction = 'in' AND proof = ?1 AND status != 'ignored'"), [proof])
}

/// How many short answers (`--question`) a proof authorized. After one, the prompt authorizes
/// nothing more.
pub fn short_uses_of(store: &Store, proof: &str) -> anyhow::Result<i64> {
    count(store, &format!("channel = '{SESSION}' AND direction = 'in' AND proof = ?1 AND status != 'ignored' AND text LIKE '% --question q%'"), [proof])
}

/// An earlier instruction with the same text on the same thread since `since`, other than the
/// message `except` itself: the repeat check.
pub fn repeat_of(store: &Store, thread: &str, text: &str, since: f64, except: i64) -> anyhow::Result<Option<i64>> {
    Ok(store
        .conn()
        .query_row(
            &format!("SELECT id FROM messages WHERE channel = '{SESSION}' AND direction = 'in' AND thread = ?1 AND hash = ?2 AND received >= ?3 AND status != 'ignored' AND id != ?4 ORDER BY id DESC LIMIT 1"),
            params![thread, text_hash(text), since, except],
            |r| r.get(0),
        )
        .optional()?)
}

/// The tier 2 requests of `peer` that still wait for the founder's step, oldest first. With
/// None, those of every session.
pub fn waiting_confirms(store: &Store, peer: Option<&str>, now: f64) -> anyhow::Result<Vec<Message>> {
    query(store, &format!("channel = '{SESSION}' AND status = 'awaiting_confirm' AND (?1 IS NULL OR peer = ?1) AND expires > ?2 ORDER BY id"), params![peer, now])
}

/// Ends what expired: a request that waited too long for its confirmation is ignored, and a
/// builder message that the session never got fails. Returns their ids.
pub fn expire(store: &Store, now: f64) -> anyhow::Result<Vec<i64>> {
    let gone = query(store, &format!("channel = '{SESSION}' AND status IN ('awaiting_confirm', 'received') AND expires IS NOT NULL AND expires <= ?1 ORDER BY id"), [now])?;
    for m in &gone {
        if m.status == "awaiting_confirm" {
            ignored(store, m.id, "expired: no confirmation in time", now)?;
        } else {
            failed(store, m.id, "expired before the session took it", now)?;
        }
    }
    Ok(gone.iter().map(|m| m.id).collect())
}

fn count(store: &Store, filter: &str, args: impl rusqlite::Params) -> anyhow::Result<i64> {
    Ok(store.conn().query_row(&format!("SELECT COUNT(*) FROM messages WHERE {filter}"), args, |r| r.get(0))?)
}

/// A founder session that the founder linked with a human step: it may send tier 1 and tier 2
/// instructions until its Claude process ends or the link times out.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: i64,
    pub session: String,
    /// The session's Claude Code process, and when that process started. A reused pid has
    /// another start time, so it never matches.
    pub pid: i64,
    pub started: f64,
    pub linked: f64,
    pub ends: f64,
    pub ended: Option<f64>,
    /// What proved it: `presence` or `totp`.
    pub proof: String,
}

const LINK_COLUMNS: &str = "id, session, pid, started, linked, ends, ended, proof";

fn link_from(r: &rusqlite::Row) -> rusqlite::Result<Link> {
    Ok(Link { id: r.get(0)?, session: r.get(1)?, pid: r.get(2)?, started: r.get(3)?, linked: r.get(4)?, ends: r.get(5)?, ended: r.get(6)?, proof: r.get(7)? })
}

/// Links `session` until `ends`. An older link of the same session ends now.
pub fn link(store: &Store, session: &str, pid: i64, started: f64, proof: &str, ends: f64, now: f64) -> anyhow::Result<i64> {
    let c = store.conn();
    store.atomically(|| {
        c.execute("UPDATE session_links SET ended = ?2 WHERE session = ?1 AND ended IS NULL", params![session, now])?;
        c.execute(
            "INSERT INTO session_links (session, pid, started, linked, ends, proof) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![session, pid, started, now, ends, proof],
        )?;
        Ok(c.last_insert_rowid())
    })
}

/// The session's link that has not ended or timed out.
pub fn live_link(store: &Store, session: &str, now: f64) -> anyhow::Result<Option<Link>> {
    Ok(store
        .conn()
        .query_row(&format!("SELECT {LINK_COLUMNS} FROM session_links WHERE session = ?1 AND ended IS NULL AND ends > ?2 ORDER BY id DESC LIMIT 1"), params![session, now], link_from)
        .optional()?)
}

/// The links that have not ended or timed out, newest first.
pub fn live_links(store: &Store, now: f64) -> anyhow::Result<Vec<Link>> {
    let mut st = store.conn().prepare(&format!("SELECT {LINK_COLUMNS} FROM session_links WHERE ended IS NULL AND ends > ?1 ORDER BY id DESC"))?;
    let rows = st.query_map([now], link_from)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Ends the session's link.
pub fn unlink(store: &Store, session: &str, now: f64) -> anyhow::Result<usize> {
    Ok(store.conn().execute("UPDATE session_links SET ended = ?2 WHERE session = ?1 AND ended IS NULL", params![session, now])?)
}

/// The requests from sessions that the founder confirmed from Telegram since `since`, newest first:
/// the dashboard lists each with its time and its command.
pub fn telegram_confirmed(store: &Store, since: f64) -> anyhow::Result<Vec<Message>> {
    query(store, &format!("channel = '{SESSION}' AND proof LIKE 'telegram:%' AND updated >= ?1 ORDER BY id DESC"), [since])
}

/// Ends every session link, as `jazari build lock --rotate` does. Gives how many it ended.
pub fn unlink_all(store: &Store, now: f64) -> anyhow::Result<usize> {
    Ok(store.conn().execute("UPDATE session_links SET ended = ?1 WHERE ended IS NULL", [now])?)
}

/// How long a halted thread stays halted: 1 hour.
pub const HALT_SECS: f64 = 3600.0;

/// Why `thread` is halted, while it is.
pub fn halted(store: &Store, thread: &str, now: f64) -> anyhow::Result<Option<String>> {
    Ok(store
        .conn()
        .query_row("SELECT reason FROM threads WHERE thread = ?1 AND state = 'halted' AND halted > ?2", params![thread, now - HALT_SECS], |r| r.get(0))
        .optional()?)
}

/// The threads that are halted now, oldest halt first: each thread, why it halted, and when it
/// opens again.
pub fn halted_threads(store: &Store, now: f64) -> anyhow::Result<Vec<(String, String, f64)>> {
    let mut st = store.conn().prepare("SELECT thread, reason, halted FROM threads WHERE state = 'halted' AND halted > ?1 ORDER BY halted")?;
    let rows = st.query_map([now - HALT_SECS], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)? + HALT_SECS)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Halts `thread` for [`HALT_SECS`]. Returns true when it was open before, so the founder gets
/// one note per halt.
pub fn halt(store: &Store, thread: &str, reason: &str, now: f64) -> anyhow::Result<bool> {
    if halted(store, thread, now)?.is_some() {
        return Ok(false);
    }
    store.conn().execute(
        "INSERT INTO threads (thread, state, halted, reason, noted) VALUES (?1, 'halted', ?2, ?3, 0)
         ON CONFLICT(thread) DO UPDATE SET state = 'halted', halted = ?2, reason = ?3, noted = 0",
        params![thread, now, reason],
    )?;
    Ok(true)
}

/// Opens a halted thread again before its hour is over.
pub fn reopen(store: &Store, thread: &str) -> anyhow::Result<bool> {
    Ok(store.conn().execute("UPDATE threads SET state = 'open', halted = NULL WHERE thread = ?1 AND state = 'halted'", [thread])? == 1)
}

/// Records a gate event for `session`, such as a presence dialog or a wake-up, for the limits
/// that count them.
pub fn gate_event(store: &Store, session: &str, kind: &str, now: f64) -> anyhow::Result<()> {
    store.conn().execute("INSERT INTO gate_events (session, kind, at) VALUES (?1, ?2, ?3)", params![session, kind, now])?;
    Ok(())
}

/// How many gate events whose kind starts with `prefix` happened since `since`: of `session`, or
/// of every session with None.
pub fn gate_events_since(store: &Store, session: Option<&str>, prefix: &str, since: f64) -> anyhow::Result<i64> {
    let like = format!("{}%", prefix.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    Ok(store.conn().query_row(
        "SELECT COUNT(*) FROM gate_events WHERE (?1 IS NULL OR session = ?1) AND kind LIKE ?2 ESCAPE '\\' AND at >= ?3",
        params![session, like, since],
        |r| r.get(0),
    )?)
}

/// Records a gate event only if none of the same kind is newer than `since`: true when it was
/// recorded. One statement, so two processes can't both record it.
pub fn gate_event_once(store: &Store, session: &str, kind: &str, since: f64, now: f64) -> anyhow::Result<bool> {
    Ok(store.conn().execute(
        "INSERT INTO gate_events (session, kind, at) SELECT ?1, ?2, ?4 WHERE NOT EXISTS (SELECT 1 FROM gate_events WHERE session = ?1 AND kind = ?2 AND at > ?3)",
        params![session, kind, since, now],
    )? == 1)
}

/// Marks the authenticator step `step` as used for `request` (see `totp::verify`). Returns None
/// when it marked it now, or the request that used this step or a newer one already. One
/// statement, so two processes can't both use the same code.
pub fn claim_totp_step(store: &Store, step: u64, request: &str, now: f64) -> anyhow::Result<Option<String>> {
    let c = store.conn();
    let n = c.execute(
        "INSERT INTO totp_used (step, request, at) SELECT ?1, ?2, ?3 WHERE NOT EXISTS (SELECT 1 FROM totp_used WHERE step >= ?1)",
        params![step as i64, request, now],
    )?;
    if n == 1 {
        return Ok(None);
    }
    Ok(Some(c.query_row("SELECT request FROM totp_used WHERE step >= ?1 ORDER BY step DESC LIMIT 1", [step as i64], |r| r.get(0))?))
}

/// Forgets the used authenticator steps, after a new secret replaces the old one.
pub fn forget_totp_steps(store: &Store) -> anyhow::Result<()> {
    store.conn().execute("DELETE FROM totp_used", [])?;
    Ok(())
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

    fn from_session<'a>(peer: &'a str, thread: &'a str, text: &'a str, proof: &'a str) -> SessionIncoming<'a> {
        SessionIncoming { direction: "in", peer, thread, tier: 1, proof, kind: "note", product: Some("shop"), task: Some(14), text, expires: None, reply_to: None }
    }

    #[test]
    fn an_old_database_gains_the_session_columns_and_tables() {
        let dir = std::env::temp_dir().join(format!("jazari-ledger-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("jazari.db");
        {
            let old = rusqlite::Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE messages (id INTEGER PRIMARY KEY, channel TEXT NOT NULL, update_id INTEGER, chat_message_id INTEGER, ack_message_id INTEGER,
                     card INTEGER, received REAL NOT NULL, text TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'unknown', tapped INTEGER NOT NULL DEFAULT 0,
                     product TEXT, task INTEGER, run INTEGER, status TEXT NOT NULL DEFAULT 'received', effect TEXT, detail TEXT NOT NULL DEFAULT '',
                     shown TEXT NOT NULL DEFAULT '', updated REAL NOT NULL);
                 INSERT INTO messages (channel, received, text, updated) VALUES ('telegram', 1.0, '/status', 1.0);",
            )
            .unwrap();
        }
        let s = Store::open(&path).unwrap();
        let m = message(&s, 1).unwrap().expect("the old row");
        assert_eq!((m.direction.as_str(), m.peer, m.tier, m.text.as_str()), ("in", None, None, "/status"));
        let id = session_message(&s, &from_session("sess-1", "task:14", "use Stripe", "quote:u1"), 2.0).unwrap();
        assert_eq!(message(&s, id).unwrap().unwrap().thread.as_deref(), Some("task:14"));
        link(&s, "sess-1", 4242, 1.0, "presence", 100.0, 2.0).unwrap();
        assert!(live_link(&s, "sess-1", 3.0).unwrap().is_some());
        drop(s);
        Store::open(&path).expect("opening again changes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_request_that_waits_in_the_gate_gives_one_note_event() {
        let s = Store::memory();
        let ask = |text: &str, now: f64| {
            let id = session_message(&s, &SessionIncoming { tier: 2, kind: "approval", ..from_session("sess-12345678", "task:14", text, "none") }, now).unwrap();
            awaiting_confirm(&s, id, "waits", now + 900.0, now).unwrap();
            id
        };
        let first = ask("/approve 14", 1.0);
        let events = crate::jazari::feed::recent(&s, 10).unwrap();
        assert_eq!(events.len(), 1);
        let note = crate::control::notes::from_event(&events[0], false).unwrap();
        assert_eq!((note.kind, note.session.as_deref(), note.state.as_str()), (crate::control::notes::Kind::SessionRequest, Some("sess-12345678"), format!("M{first}").as_str()));
        assert!(note.lines[0].contains("/approve 14") && !crate::control::notes::pushes(&note), "{:?}", note.lines);
        // The same request again writes nothing; a new request is a new state.
        note_event(&s, crate::control::notes::SESSION_REQUEST, "sess-12345678", &format!("M{first}"), None, None, "again", serde_json::json!({}), 2.0).unwrap();
        assert_eq!(crate::jazari::feed::recent(&s, 10).unwrap().len(), 1);
        ask("/deny 14", 3.0);
        assert_eq!(crate::jazari::feed::recent(&s, 10).unwrap().len(), 2);
        // A message to a session is not a request.
        let out = session_message(&s, &SessionIncoming { direction: "out", tier: 2, kind: "question", ..from_session("sess-12345678", "task:14", "Which provider?", "none") }, 4.0).unwrap();
        awaiting_confirm(&s, out, "waits", 904.0, 4.0).unwrap();
        assert_eq!(crate::jazari::feed::recent(&s, 10).unwrap().len(), 2);
    }

    #[test]
    fn states_keep_their_order() {
        assert_eq!(STATES, ["received", "understood", "awaiting_confirm", "acted", "delivered", "in_run", "result", "ignored", "failed"]);
        let s = Store::memory();
        let id = session_message(&s, &SessionIncoming { tier: 2, kind: "approval", ..from_session("sess-1", "task:14", "/approve 14", "none") }, 1.0).unwrap();
        awaiting_confirm(&s, id, "waits for your code in Telegram (C3)", 901.0, 1.0).unwrap();
        assert!(confirmed(&s, id, "telegram:C3", "approved", 2.0).is_ok());
        assert!(confirmed(&s, id, "telegram:C3", "approved", 3.0).is_err(), "a request is confirmed once");
        result(&s, id, "changed", "approved", 3.0).unwrap();
        assert_eq!(statuses(&s, id), ["received", "awaiting_confirm", "acted", "result"]);
        assert_eq!(message(&s, id).unwrap().unwrap().proof.as_deref(), Some("telegram:C3"));
        assert_eq!(audit_kind("awaiting_confirm"), "message.awaiting_confirm");
        assert_eq!(audit_kind("delivered"), "message.delivered");
        let out = session_message(&s, &SessionIncoming { direction: "out", kind: "question", ..from_session("sess-1", "task:14", "Which provider?", "none") }, 4.0).unwrap();
        delivered(&s, out, 5.0).unwrap();
        assert_eq!(statuses(&s, out), ["received", "delivered"]);
    }

    #[test]
    fn the_messages_list_shows_session_rows_and_the_bridge_leaves_them() {
        let s = Store::memory();
        let id = session_message(&s, &from_session("3f2a91c0aa", "task:14", "use Stripe, not PayPal", "quote:u1"), 1.0).unwrap();
        let out = session_message(&s, &SessionIncoming { direction: "out", kind: "question", ..from_session("3f2a91c0aa", "task:14", "Which provider?", "none") }, 2.0).unwrap();
        assert!(unhandled(&s).unwrap().is_empty(), "the bridge never handles a session's message");
        let listed = list(&s, None, None).unwrap();
        assert_eq!(listed.iter().map(|m| m.id).collect::<Vec<_>>(), [out, id]);
        let text = list_text(&listed);
        assert!(text.contains(&format!("M{id}")) && text.contains("note to #14") && text.contains("use Stripe"), "{text}");
        let trail = trail_text(&message(&s, id).unwrap().unwrap(), &trail(&s, id).unwrap().unwrap().1);
        assert!(trail.contains("from session 3f2a91c0"), "{trail}");
        let v = json(&s, Some(id), None, None).unwrap();
        assert_eq!((v["channel"].as_str(), v["peer"].as_str(), v["thread"].as_str(), v["tier"].as_i64(), v["proof"].as_str()), (Some("session"), Some("3f2a91c0aa"), Some("task:14"), Some(1), Some("quote:u1")));
    }

    #[test]
    fn counts_repeats_and_uses_for_the_limits() {
        let s = Store::memory();
        let a = session_message(&s, &from_session("s1", "task:14", "Use  STRIPE", "quote:u1"), 100.0).unwrap();
        session_message(&s, &from_session("s1", "task:15", "ship it", "quote:u1"), 110.0).unwrap();
        session_message(&s, &from_session("s2", "task:14", "wait", "quote:u2"), 120.0).unwrap();
        let refused = session_message(&s, &from_session("s1", "task:14", "again", "quote:u1"), 130.0).unwrap();
        ignored(&s, refused, "limit", 130.0).unwrap();
        session_message(&s, &SessionIncoming { tier: 0, ..from_session("s1", "task:14", "status", "none") }, 130.0).unwrap();
        assert_eq!(sent_by(&s, "s1", 0.0).unwrap(), 2, "refused and tier 0 rows don't count");
        assert_eq!(sent_by(&s, "s1", 105.0).unwrap(), 1);
        assert_eq!(sent_on(&s, "task:14", 0.0).unwrap(), 2);
        assert_eq!(uses_of(&s, "quote:u1").unwrap(), 2);
        assert_eq!(repeat_of(&s, "task:14", "use stripe", 0.0, 0).unwrap(), Some(a), "case and spaces don't matter");
        assert_eq!(repeat_of(&s, "task:14", "use stripe", 0.0, a).unwrap(), None, "not the message itself");
        assert_eq!(repeat_of(&s, "task:14", "use stripe", 101.0, 0).unwrap(), None, "outside the window");
        assert_eq!(repeat_of(&s, "task:15", "use stripe", 0.0, 0).unwrap(), None, "another thread");
        let out = |at| session_message(&s, &SessionIncoming { direction: "out", kind: "question", ..from_session("s1", "task:14", "q", "none") }, at).unwrap();
        let (o1, o2) = (out(200.0), out(210.0));
        assert_eq!(sent_to(&s, "s1", "task:14", 0.0).unwrap(), 2);
        assert_eq!(undelivered(&s, "s1", 300.0).unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), [o1, o2]);
        assert_eq!(last_delivered(&s, "s1", "task:14").unwrap(), None);
        delivered(&s, o1, 250.0).unwrap();
        assert_eq!(last_delivered(&s, "s1", "task:14").unwrap(), Some(250.0));
        assert_eq!(undelivered(&s, "s1", 300.0).unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), [o2]);
        assert_eq!(sent_to_session(&s, "s1", 1).unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), [o2]);
        assert_eq!(sent_to_session(&s, "s1", 10).unwrap().len(), 2);
        assert_eq!(late(&s, 205.0, 300.0).unwrap().len(), 0);
        assert_eq!(late(&s, 215.0, 300.0).unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), [o2]);
    }

    #[test]
    fn requests_and_undelivered_messages_expire() {
        let s = Store::memory();
        let req = session_message(&s, &SessionIncoming { tier: 2, kind: "approval", ..from_session("s1", "task:14", "/approve 14", "none") }, 1.0).unwrap();
        awaiting_confirm(&s, req, "waits", 100.0, 1.0).unwrap();
        let out = session_message(&s, &SessionIncoming { direction: "out", kind: "question", expires: Some(50.0), ..from_session("s1", "task:14", "q", "none") }, 1.0).unwrap();
        assert_eq!(waiting_confirms(&s, Some("s1"), 10.0).unwrap().len(), 1);
        assert_eq!(waiting_confirms(&s, None, 10.0).unwrap().len(), 1);
        assert!(waiting_confirms(&s, Some("s2"), 10.0).unwrap().is_empty());
        assert_eq!(expire(&s, 60.0).unwrap(), [out]);
        assert_eq!(expire(&s, 100.0).unwrap(), [req]);
        assert_eq!(message(&s, req).unwrap().unwrap().status, "ignored");
        assert_eq!(message(&s, out).unwrap().unwrap().status, "failed");
        assert!(confirmed(&s, req, "totp", "approved", 101.0).is_err(), "an expired request can't be confirmed");
    }

    #[test]
    fn telegram_confirmed_requests_are_listed_for_the_dashboard() {
        let s = Store::memory();
        let a = session_message(&s, &SessionIncoming { tier: 2, kind: "approval", ..from_session("s1", "task:14", "/approve 14", "none") }, 1.0).unwrap();
        let b = session_message(&s, &SessionIncoming { tier: 2, kind: "approval", ..from_session("s1", "task:15", "/approve 15", "none") }, 1.0).unwrap();
        for id in [a, b] {
            awaiting_confirm(&s, id, "waits", 900.0, 1.0).unwrap();
        }
        confirmed(&s, a, "telegram:C3", "confirmed from Telegram", 5.0).unwrap();
        confirmed(&s, b, "totp", "confirmed at the computer", 6.0).unwrap();
        let listed = telegram_confirmed(&s, 0.0).unwrap();
        assert_eq!(listed.iter().map(|m| (m.id, m.text.as_str())).collect::<Vec<_>>(), [(a, "/approve 14")]);
        assert!(telegram_confirmed(&s, 10.0).unwrap().is_empty());
        link(&s, "s1", 1, 1.0, "presence", 100.0, 1.0).unwrap();
        link(&s, "s2", 2, 1.0, "presence", 100.0, 1.0).unwrap();
        assert_eq!(unlink_all(&s, 2.0).unwrap(), 2);
        assert!(live_links(&s, 3.0).unwrap().is_empty());
    }

    #[test]
    fn a_link_ends_with_a_new_link_an_unlink_or_its_time() {
        let s = Store::memory();
        let first = link(&s, "s1", 10, 1.0, "presence", 100.0, 1.0).unwrap();
        assert_eq!(live_link(&s, "s1", 50.0).unwrap().map(|l| (l.id, l.pid)), Some((first, 10)));
        assert!(live_link(&s, "s1", 100.0).unwrap().is_none(), "timed out");
        let second = link(&s, "s1", 11, 2.0, "totp", 200.0, 60.0).unwrap();
        assert_eq!(live_link(&s, "s1", 61.0).unwrap().map(|l| l.id), Some(second));
        assert_eq!(live_links(&s, 61.0).unwrap().len(), 1, "the older link ended");
        assert_eq!(unlink(&s, "s1", 62.0).unwrap(), 1);
        assert!(live_link(&s, "s1", 63.0).unwrap().is_none());
    }

    #[test]
    fn a_thread_halts_once_and_opens_after_an_hour() {
        let s = Store::memory();
        assert!(halt(&s, "task:14", "10 instructions in an hour", 100.0).unwrap(), "the first halt sends a note");
        assert!(!halt(&s, "task:14", "again", 200.0).unwrap(), "no second note");
        assert_eq!(halted(&s, "task:14", 200.0).unwrap().as_deref(), Some("10 instructions in an hour"));
        assert!(halted(&s, "task:15", 200.0).unwrap().is_none());
        assert!(halted(&s, "task:14", 100.0 + HALT_SECS).unwrap().is_none(), "open again after an hour");
        assert!(halt(&s, "task:14", "later", 100.0 + HALT_SECS).unwrap());
        assert!(reopen(&s, "task:14").unwrap());
        assert!(halted(&s, "task:14", 100.0 + HALT_SECS).unwrap().is_none());
    }

    #[test]
    fn a_gate_event_once_records_one_per_window() {
        let s = Store::memory();
        assert!(gate_event_once(&s, "s1", "wake", 0.0, 100.0).unwrap());
        assert!(!gate_event_once(&s, "s1", "wake", 100.0 - 600.0, 300.0).unwrap(), "within 10 minutes");
        assert!(gate_event_once(&s, "s2", "wake", 300.0 - 600.0, 300.0).unwrap(), "another session");
        assert!(gate_event_once(&s, "s1", "wake", 701.0 - 600.0, 701.0).unwrap());
        gate_event(&s, "s1", "tell:b:1", 5.0).unwrap();
        gate_event(&s, "s2", "tell:b:2", 6.0).unwrap();
        assert_eq!(gate_events_since(&s, Some("s1"), "tell:", 0.0).unwrap(), 1);
        assert_eq!(gate_events_since(&s, None, "tell:b:", 0.0).unwrap(), 2);
        assert_eq!(gate_events_since(&s, None, "tell:b:", 5.5).unwrap(), 1);
        assert_eq!(gate_events_since(&s, None, "tell_", 0.0).unwrap(), 0, "_ is not a wildcard");
        assert_eq!(claim_totp_step(&s, 100, "M1", 1.0).unwrap(), None);
        assert_eq!(claim_totp_step(&s, 100, "M2", 2.0).unwrap().as_deref(), Some("M1"), "a used step");
        assert_eq!(claim_totp_step(&s, 99, "M2", 2.0).unwrap().as_deref(), Some("M1"), "an older step");
        assert_eq!(claim_totp_step(&s, 101, "M2", 31.0).unwrap(), None, "the next step");
        forget_totp_steps(&s).unwrap();
        assert_eq!(claim_totp_step(&s, 50, "M3", 40.0).unwrap(), None, "after a reset");
        assert_eq!(text_hash("A  b"), text_hash("a b"));
        assert_eq!(short("3f2a91c0-aaaa"), "3f2a91c0");
        assert_eq!(short("abc"), "abc");
    }
}
