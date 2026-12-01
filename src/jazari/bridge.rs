//! The Telegram bridge: commands from the founder's paired chat about jazari's own work.
//! Messages from any other chat are dropped without a reply. The sessions the founder started by
//! hand are neither controlled from Telegram nor reported to it: they need the founder at the
//! computer.

use super::commands::{self, Command, Machine, Surface};
use super::ledger::{self, Incoming};
use super::store::Store;
use super::telegram::{Bot, Form, Transport};
use crate::focus::{Request, Tap};
use std::io::Write;
use std::path::{Path, PathBuf};

/// How long one `getUpdates` call may wait for a message.
const POLL_SECS: u64 = 25;
/// How long `pair` waits for the code.
const PAIR_SECS: f64 = 600.0;
/// Wrong codes, one per chat, accepted before pairing gives up.
const PAIR_TRIES: u32 = 5;

/// What the bridge does to the machine, so tests run without one: the shared build commands, and
/// the card that asks to close apps.
pub trait Ops: commands::Ops {
    /// The latest request to close apps, waiting or not.
    fn focus(&self) -> Option<Request>;
    fn save_focus(&self, r: &Request);
    /// Acts on a tap on the request's card; true when the request changed.
    fn focus_tap(&self, r: &mut Request, code: &str, tap: Tap) -> bool;
}

/// The reply to one message from the paired chat; `tapped` says it came from a button rather
/// than from the founder's typing. `replied_task` is the task of the card that the message replies
/// to, when that is known: then the message is the answer to that task.
pub fn handle_from(text: &str, ops: &dyn Ops, tapped: bool, replied_task: Option<i64>) -> commands::Reply {
    let cmd = super::classify::reply_to_card(commands::parse(text, &ops.context()), replied_task);
    commands::reply(cmd, Surface::Telegram, ops, tapped)
}

impl Ops for Machine {
    fn focus(&self) -> Option<Request> {
        crate::focus::load_request()
    }

    fn save_focus(&self, r: &Request) {
        if let Err(e) = crate::focus::save_request(r) {
            eprintln!("[jazari] couldn't save the request to close apps: {e}");
        }
    }

    fn focus_tap(&self, r: &mut Request, code: &str, tap: Tap) -> bool {
        r.tap(code, tap, &mut crate::focus::Machine)
    }
}

// ---------- state ----------

/// Where the bridge keeps its Telegram offset.
fn offset_path(dir: &Path) -> PathBuf {
    dir.join("telegram-offset")
}

fn load_offset(dir: &Path) -> Option<i64> {
    std::fs::read_to_string(offset_path(dir)).ok()?.trim().parse().ok()
}

fn save_offset(dir: &Path, offset: Option<i64>) {
    if let Some(o) = offset {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(offset_path(dir), o.to_string());
    }
}

// ---------- pairing ----------

/// Letters and digits a person can't mix up when typing: no 0/O, 1/I/L.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
/// Characters in a pairing code: 31^10 is about 8 * 10^14 codes, so a few guesses can't hit one.
const CODE_LEN: usize = 10;

/// Random bytes from the system: /dev/urandom, or the keys that the standard library takes from
/// the system's random source for each `RandomState`.
pub(crate) fn random_bytes(buf: &mut [u8]) {
    if std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, buf)).is_ok() {
        return;
    }
    use std::hash::{BuildHasher, Hasher};
    for chunk in buf.chunks_mut(8) {
        let n = std::collections::hash_map::RandomState::new().build_hasher().finish();
        chunk.copy_from_slice(&n.to_le_bytes()[..chunk.len()]);
    }
}

/// A random 10-character code, shown as two groups of 5 (`ABCDE-FGHJK`).
fn pairing_code() -> String {
    let mut code = String::new();
    while code.len() < CODE_LEN {
        let mut buf = [0u8; 32];
        random_bytes(&mut buf);
        // Bytes past the last whole multiple of the alphabet's size are skipped, so every
        // character is equally likely.
        let limit = (256 / CODE_ALPHABET.len() * CODE_ALPHABET.len()) as u8;
        for b in buf.into_iter().filter(|&b| b < limit).take(CODE_LEN - code.len()) {
            code.push(CODE_ALPHABET[b as usize % CODE_ALPHABET.len()] as char);
        }
    }
    format!("{}-{}", &code[..5], &code[5..])
}

/// A sent code as it is compared: capital letters and digits only, so case, spaces and dashes
/// don't matter.
fn normal_code(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// Whether a sent text, after [`normal_code`], has the shape of a pairing code. Only such text
/// counts as a guess, so `/start` or a greeting doesn't use up a chat's one try.
fn looks_like_code(normal: &str) -> bool {
    normal.len() == CODE_LEN && normal.bytes().all(|b| CODE_ALPHABET.contains(&b))
}

/// Waits for `code` in a private chat and returns that chat's id. Each chat gets one guess: after
/// a wrong code, that chat is ignored until the window ends. Wrong codes from all chats together
/// count against [`PAIR_TRIES`]. `note` tells the founder about each wrong code. Text that isn't
/// shaped like a code isn't a guess: the chat gets one hint, and the text is ignored.
pub fn wait_for_code<T: Transport>(
    bot: &Bot<T>,
    code: &str,
    mut offset: Option<i64>,
    deadline: f64,
    now: impl Fn() -> f64,
    note: &mut dyn FnMut(&str),
) -> anyhow::Result<(i64, Option<i64>)> {
    let want = normal_code(code);
    let mut guessed = std::collections::HashSet::new();
    let mut hinted = std::collections::HashSet::new();
    while now() < deadline {
        let (updates, next) = bot.updates(offset, POLL_SECS)?;
        offset = next.or(offset);
        for u in updates.iter().filter(|u| u.private) {
            if guessed.contains(&u.chat_id) {
                continue;
            }
            let sent = normal_code(&u.text);
            if sent == want {
                return Ok((u.chat_id, offset));
            }
            if !looks_like_code(&sent) {
                if hinted.insert(u.chat_id) {
                    let _ = bot.send(u.chat_id, "Send the 10-character code shown in your terminal."); // push: a reply to the founder's own message
                }
                continue;
            }
            guessed.insert(u.chat_id);
            let wrong = guessed.len() as u32;
            note(&format!("A wrong code came from Telegram chat {} ({wrong} so far). That chat can't try again until you pair again.", u.chat_id));
            anyhow::ensure!(wrong < PAIR_TRIES, "{PAIR_TRIES} wrong codes; run `jazari build telegram pair` again");
        }
    }
    anyhow::bail!("no code arrived in {} minutes; run `jazari build telegram pair` again", PAIR_SECS / 60.0)
}

pub fn pair<T: Transport>(bot: &Bot<T>, dir: &Path) -> anyhow::Result<()> {
    let name = bot.username()?;
    // Whatever was sent before the code was shown is acknowledged and ignored.
    let (_, offset) = bot.updates(Some(-1), 0)?;
    let code = pairing_code();
    println!("Open a private chat with @{name} in Telegram and send this code within 10 minutes:\n\n    {code}\n");
    let (chat, offset) = wait_for_code(bot, &code, offset, crate::now() + PAIR_SECS, crate::now, &mut |line| println!("{line}"))?;
    super::secrets::set(super::secrets::TELEGRAM_CHAT, &chat.to_string())?;
    save_offset(dir, offset);
    bot.send(chat, "Paired. Only this chat can control jazari now. Send /help for the commands.")?; // push: a reply: the pairing the founder started is done
    println!("Paired with that chat. `jazari build bridge` starts listening for commands.");
    Ok(())
}

// ---------- the bridge loop ----------

/// One round: answer the paired chat's messages, drop everything else. Returns the next offset.
///
/// Each message from the paired chat is stored in the ledger first. Only then is its update
/// acknowledged (`seen`), so a stop between the two never loses it: Telegram sends it again, or
/// the ledger keeps it for the next start. A message is acknowledged before it is acted on, so a
/// reply that fails to send never makes a command run twice.
pub fn serve_once<T: Transport>(bot: &Bot<T>, chat: i64, offset: Option<i64>, ops: &dyn Ops, store: &Store, seen: &mut dyn FnMut(i64)) -> anyhow::Result<Option<i64>> {
    let (updates, next) = bot.updates(offset, POLL_SECS)?;
    let mut carded = false;
    for u in updates {
        if u.chat_id != chat || !u.private {
            seen(u.id + 1);
            eprintln!("[jazari] ignored a message from an unpaired chat");
            continue;
        }
        let now = crate::now();
        let tapped = u.form == Form::Tap;
        // A message that is never acted on is stored as ignored, in the same step as it is
        // stored, so a restart can't run it as a command.
        let (form, refusal) = match u.form {
            Form::Typed => ("typed", None),
            Form::Tap => ("tap", None),
            Form::Edited => ("edited", Some(("other", "jazari doesn't act on an edited message, so a command can't run twice. Send it again as a new message.".to_string()))),
            Form::Forwarded => ("forwarded", Some(("forwarded", "jazari never acts on a forwarded message, because someone else may have written it. Type it yourself.".to_string()))),
            Form::Other(what) => ("other", Some(("other", format!("this is {what}, and jazari reads only text. Please type it.")))),
        };
        let incoming = Incoming {
            channel: "telegram",
            chat: Some(chat),
            update_id: Some(u.id),
            chat_message_id: if tapped { None } else { u.message_id },
            form,
            reply_to: u.reply_to,
            text: &u.raw,
            tapped,
            card: None,
            refusal: refusal.as_ref().map(|(kind, why)| (*kind, why.as_str())),
        };
        let Some(id) = ledger::received(store, &incoming, now)? else {
            // Handled already: Telegram sent the same update again.
            seen(u.id + 1);
            continue;
        };
        seen(u.id + 1);
        if refusal.is_some() {
            acknowledge(bot, chat, store, id, u.message_id, "", &[])?;
            continue;
        }
        if let Some(cb) = &u.callback {
            bot.answer_button(cb);
            // A tap on the card that asks to close apps: the card itself shows the result.
            if let Some((code, tap)) = crate::focus::parse_tap(&u.text) {
                if let Some(mut r) = ops.focus()
                    && ops.focus_tap(&mut r, code, tap)
                {
                    ops.save_focus(&r);
                    edit_card(bot, chat, &r);
                }
                ledger::understood(store, id, "command", None, None, now)?;
                ledger::result(store, id, "changed", "the card to close apps shows the result", now)?;
                continue;
            }
        }
        if !tapped && !u.text.trim_start().starts_with('/') && !carded {
            // A plain message waits for a model call, which can take up to 30 seconds. A new card
            // that asks to close apps goes out first, because memory can't wait that long.
            carded = true;
            if let Err(e) = focus_round(bot, chat, ops, crate::now()) {
                eprintln!("[jazari] {e}");
            }
        }
        act_on(bot, chat, store, ops, id, &u.text, tapped, u.message_id, u.reply_to)?;
    }
    Ok(next.or(offset))
}

/// Acts on a stored message and replies. `target` is the chat message to reply to: the
/// founder's own message, or the card that was tapped.
#[allow(clippy::too_many_arguments)]
fn act_on<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, ops: &dyn Ops, id: i64, text: &str, tapped: bool, target: Option<i64>, reply_to: Option<i64>) -> anyhow::Result<()> {
    let now = crate::now();
    let mut text = text.to_string();
    if tapped && crate::focus::parse_tap(&text).is_some() {
        // Only a restart brings a tap on the card that asks to close apps here. It is never a
        // command, and that request has most likely ended.
        ledger::understood(store, id, "other", None, None, now)?;
        ledger::ignored(store, id, "this tap on the card to close apps came before jazari restarted. Tap the card again if it still asks.", now)?;
        return acknowledge(bot, chat, store, id, target, "", &[]);
    }
    if tapped && let Some(tap) = ledger::tap(store, &text) {
        match tap {
            Ok(tap) => text = tap.command,
            Err(why) => {
                // A button on an old or closed card: it must not answer a newer question.
                ledger::understood(store, id, "other", None, None, now)?;
                ledger::ignored(store, id, &why, now)?;
                return acknowledge(bot, chat, store, id, target, "", &[]);
            }
        }
    }
    // A typed reply to a question card answers that card's task, while the card is open.
    let parsed = commands::parse(&text, &ops.context());
    let replied_task = match reply_to {
        Some(card) if !tapped => match ledger::replied_card(store, card)? {
            Some(Ok(task)) => Some(task),
            // A reply to an old or closed card: it must not answer a newer question.
            Some(Err(why)) if matches!(parsed, Command::Plain(_)) => {
                ledger::understood(store, id, "other", None, None, now)?;
                ledger::ignored(store, id, &why, now)?;
                return acknowledge(bot, chat, store, id, target, "", &[]);
            }
            _ => None,
        },
        _ => None,
    };
    let cmd = super::classify::reply_to_card(parsed, replied_task);
    let (kind, product, task) = kind_of(&cmd);
    ledger::understood(store, id, kind, product.as_deref(), task, now)?;
    if matches!(cmd, Command::Plain(_)) {
        // A plain message waits for a model call: Telegram shows "typing" meanwhile.
        let _ = bot.transport.call("sendChatAction", &[("chat_id", chat.to_string()), ("action", "typing".into())], 0);
    }
    let reply = handle_from(&text, ops, tapped, replied_task);
    settle(store, id, &cmd, kind, task, &reply, now)?;
    acknowledge(bot, chat, store, id, target, &reply.text, &reply.buttons)
}

/// What a command is, for the ledger: its kind, product and task.
fn kind_of(cmd: &Command) -> (&'static str, Option<String>, Option<i64>) {
    match cmd {
        Command::Answer { task, .. } => ("answer", None, Some(*task)),
        Command::Decide { task, .. } => ("approval", None, Some(*task)),
        Command::Idea { product, .. } => ("idea", Some(product.clone()), None),
        Command::New { name, .. } => ("idea", Some(name.clone()), None),
        Command::Feedback { product, .. } => ("feedback", Some(product.clone()), None),
        // classify.rs sorts a plain message; the reply says how.
        Command::Plain(_) | Command::Unknown(_) => ("other", None, None),
        _ => ("command", None, None),
    }
}

/// Records what came of a message, from the command and its reply.
fn settle(store: &Store, id: i64, cmd: &Command, kind: &str, task: Option<i64>, reply: &commands::Reply, now: f64) -> anyhow::Result<()> {
    if reply.failed {
        let why = reply.text.strip_prefix("Couldn't: ").unwrap_or(&reply.text);
        return ledger::failed(store, id, crate::hook::truncate(why.lines().next().unwrap_or_default(), 200).as_str(), now);
    }
    let first = crate::hook::truncate(reply.text.lines().next().unwrap_or_default(), 100);
    let first = first.as_str();
    match (cmd, kind) {
        (Command::Unknown(_), _) => ledger::failed(store, id, "not a command that jazari knows", now),
        // An answer or an idea that waits for the founder's tap on the reply's buttons.
        (Command::Plain(_), _) if !reply.buttons.is_empty() => ledger::result(store, id, "recorded", "held for 10 minutes until you choose", now),
        (Command::Plain(_), _) => ledger::result(store, id, "recorded", first, now),
        (Command::Decide { approve: false, .. }, _) => {
            ledger::answered(store, id, task.unwrap_or_default(), now)?;
            ledger::result(store, id, "changed", "denied", now)
        }
        (_, "answer" | "approval") => {
            ledger::answered(store, id, task.unwrap_or_default(), now)?;
            ledger::acted(store, id, "back in the queue, waiting for a run", now)
        }
        (_, "feedback") => ledger::result(store, id, "recorded", "saved as feedback. It becomes a rule after you say it a few times", now),
        (_, "idea") => ledger::result(store, id, "changed", first, now),
        _ => ledger::result(store, id, "changed", "done", now),
    }
}

/// Replies with the message's id and status, and the command's own reply under it. Later edits
/// of this reply change the status line and keep the reply under it.
fn acknowledge<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, id: i64, target: Option<i64>, body: &str, buttons: &[(String, String)]) -> anyhow::Result<()> {
    let m = ledger::message(store, id)?.ok_or_else(|| anyhow::anyhow!("no message M{id}"))?;
    let line = ledger::ack_text(&m);
    let text = if body.trim().is_empty() { line.clone() } else { format!("{line}\n\n{}", body.trim()) };
    let ack = match target {
        Some(to) => bot.reply(chat, to, &text, buttons)?, // push: a reply to the founder's own message
        None => bot.send_card(chat, &text, buttons)?, // push: a reply to the founder's command
    };
    // Edits change one chat message: the reply's first part, or a card's last part. Keep what
    // that message shows under the status line, and its buttons when it has them.
    let parts = super::telegram::split(&super::telegram::redact(&text), super::telegram::MAX_MESSAGE_CHARS);
    let (shown, kept) = match (parts.len(), target) {
        (1, _) => (parts[0].as_str(), buttons),
        (_, Some(_)) => (parts[0].as_str(), &[][..]),
        (_, None) => (parts[parts.len() - 1].as_str(), buttons),
    };
    let under = shown.strip_prefix(super::telegram::redact(&line).as_str()).unwrap_or(shown).trim_start_matches('\n');
    ledger::acked(store, id, ack, under, kept)?;
    if let Some(own) = m.chat_message_id {
        bot.react(chat, own, ledger::reaction(&m));
    }
    Ok(())
}

/// Handles the messages that were stored but not acted on before the bridge stopped. Only typed
/// text and button taps act. A message whose stored text had a secret taken out is not what the
/// founder sent, so it is not run either.
fn catch_up<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, ops: &dyn Ops) -> anyhow::Result<()> {
    for m in ledger::unhandled(store)? {
        let now = crate::now();
        let refusal = match m.form.as_str() {
            "typed" | "tap" if m.redacted => Some("it held a secret, and jazari doesn't keep secrets, so it can't run it after a restart. Send it again."),
            "typed" | "tap" => None,
            _ => Some("jazari acts only on typed text and button taps."),
        };
        if let Some(why) = refusal {
            ledger::understood(store, m.id, "other", None, None, now)?;
            ledger::ignored(store, m.id, why, now)?;
            acknowledge(bot, chat, store, m.id, m.chat_message_id, "", &[])?;
            continue;
        }
        act_on(bot, chat, store, ops, m.id, &m.text, m.tapped, m.chat_message_id, m.reply_to)?;
    }
    Ok(())
}

/// Sends the card of a new request to close apps, and ends a request that got no answer in
/// 10 minutes. The card is the only message: answers and results are edits of it.
pub fn focus_round<T: Transport>(bot: &Bot<T>, chat: i64, ops: &dyn Ops, now: f64) -> anyhow::Result<()> {
    let Some(mut r) = ops.focus() else { return Ok(()) };
    if r.message.is_none() && r.live(now) {
        r.message = Some(send_card(bot, chat, &r)?); // push: memory is high, and the founder decides which apps to close
        ops.save_focus(&r);
    } else if r.expire(now) {
        edit_card(bot, chat, &r);
        ops.save_focus(&r);
    }
    Ok(())
}

/// The card's buttons as Telegram's `reply_markup`.
fn card_markup(rows: &[Vec<(String, String)>]) -> String {
    let rows: Vec<Vec<serde_json::Value>> = rows.iter().map(|row| row.iter().map(|(label, data)| serde_json::json!({ "text": label, "callback_data": data })).collect()).collect();
    serde_json::json!({ "inline_keyboard": rows }).to_string()
}

/// Sends the card and returns its message id, so later edits can change it.
fn send_card<T: Transport>(bot: &Bot<T>, chat: i64, r: &Request) -> anyhow::Result<i64> {
    let (text, rows) = r.card();
    let params = [("chat_id", chat.to_string()), ("text", super::telegram::redact(&text)), ("reply_markup", card_markup(&rows))];
    let sent = bot.transport.call("sendMessage", &params, 0)?;
    sent["message_id"].as_i64().ok_or_else(|| anyhow::anyhow!("Telegram sent no message id"))
}

/// Shows the request's current state on its card. A failed edit only leaves the old card.
fn edit_card<T: Transport>(bot: &Bot<T>, chat: i64, r: &Request) {
    let Some(id) = r.message else { return };
    let (text, rows) = r.card();
    let params = [("chat_id", chat.to_string()), ("message_id", id.to_string()), ("text", super::telegram::redact(&text)), ("reply_markup", card_markup(&rows))];
    if let Err(e) = bot.transport.call("editMessageText", &params, 0) {
        eprintln!("[jazari] couldn't update the card: {e}");
    }
}

fn try_lock(dir: &Path) -> anyhow::Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("bridge.lock"))?;
    file.try_lock().map_err(|_| anyhow::anyhow!("a jazari bridge is already running"))?;
    Ok(file)
}

pub fn run<T: Transport>(bot: &Bot<T>, chat: i64, dir: &Path) -> anyhow::Result<()> {
    let _lock = try_lock(dir)?;
    crate::act::set_origin(crate::act::Origin::Telegram);
    // The menu that Telegram shows when the founder types "/". A failure only loses the menu.
    if let Err(e) = bot.set_commands(&commands::telegram_menu()) {
        eprintln!("[jazari] couldn't set the Telegram command menu: {e}");
    }
    let store = super::open()?;
    if let Err(e) = catch_up(bot, chat, &store, &Machine::default()) {
        eprintln!("[jazari] couldn't handle the messages left from the last run: {e}");
    }
    let mut offset = load_offset(dir);
    println!("Listening for commands from the paired chat. Ctrl-C stops the bridge.");
    let mut failures = 0u32;
    loop {
        let mut seen = offset;
        let round = serve_once(bot, chat, offset, &Machine::default(), &store, &mut |o| {
            save_offset(dir, Some(o));
            seen = Some(o);
        });
        offset = seen;
        if let Err(e) = focus_round(bot, chat, &Machine::default(), crate::now()) {
            eprintln!("[jazari] {e}");
        }
        // Edits that show what came of each message and each card.
        if let Err(e) = ledger::sync(bot, chat, &store, crate::now()) {
            eprintln!("[jazari] couldn't update the chat: {e}");
        }
        match round {
            Ok(next) => {
                failures = 0;
                if next != offset {
                    offset = next;
                    save_offset(dir, offset);
                }
            }
            Err(e) => {
                failures += 1;
                eprintln!("[jazari] {e}");
                std::thread::sleep(std::time::Duration::from_secs((5 * u64::from(failures)).min(120)));
            }
        }
        let _ = std::io::stdout().flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jazari::telegram::tests::Fake;
    use serde_json::json;
    use std::cell::RefCell;

    use crate::jazari::commands::tests::FakeOps;
    use crate::jazari::commands::{Command, HOST_ONLY};

    /// What a Telegram command may reach. Only jazari's own work: the founder's rule is that sessions
    /// they started by hand are controlled only at the computer.
    #[derive(Debug, PartialEq, Clone, Copy)]
    enum Reach {
        /// jazari's products, tasks, preferences and supervisor.
        Sandbox,
        /// Only reads: help, or a reply that says what Telegram can't do.
        Reply,
    }

    /// What each command reaches from Telegram. The match has no catch-all, so a new command must
    /// say what it reaches, and there is no value for the founder's own sessions.
    fn reach(cmd: &Command) -> Reach {
        match cmd {
            Command::Help(_) | Command::HostOnly | Command::Unknown(_) | Command::Quit => Reach::Reply,
            // Refused in Telegram: they run only at the computer.
            Command::Add { .. } | Command::Report(_) | Command::Reports(_) | Command::Team => Reach::Reply,
            Command::Status
            | Command::Products
            | Command::Use(_)
            | Command::Pause(_)
            | Command::Resume
            | Command::Idea { .. }
            | Command::New { .. }
            | Command::Task { .. }
            | Command::Jobs
            | Command::RunJob { .. }
            | Command::Manage { .. }
            | Command::Tasks(_)
            | Command::Answer { .. }
            | Command::Decide { .. }
            | Command::Feedback { .. }
            | Command::Prefer { .. }
            | Command::Forget(_)
            | Command::Prefs
            | Command::Mode { .. }
            | Command::AutoAnswer { .. }
            | Command::Ci { .. }
            | Command::Limits
            | Command::Messages(_)
            | Command::Plan(_)
            | Command::Proposal { .. }
            | Command::Ask(_)
            | Command::Discuss { .. }
            | Command::Threads
            | Command::Done { .. }
            | Command::Confirm { .. }
            | Command::Plain(_) => Reach::Sandbox,
        }
    }

    impl Ops for FakeOps {
        fn focus(&self) -> Option<Request> {
            self.focus.borrow().clone()
        }
        fn save_focus(&self, r: &Request) {
            *self.focus.borrow_mut() = Some(r.clone());
        }
        fn focus_tap(&self, r: &mut Request, code: &str, tap: Tap) -> bool {
            r.tap(code, tap, self.machine.borrow_mut().as_mut().expect("a fake machine"))
        }
    }

    fn tap(id: i64, chat: i64, data: &str) -> serde_json::Value {
        json!({"update_id": id, "callback_query": {"id": format!("cb{id}"), "from": {"id": chat}, "data": data, "message": {"chat": {"id": chat, "type": "private"}}}})
    }

    /// The text and button data of a sent or edited card.
    fn card_of(call: &crate::jazari::telegram::tests::Call) -> (String, Vec<String>) {
        let get = |k: &str| call.1.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let markup: serde_json::Value = serde_json::from_str(&get("reply_markup")).unwrap();
        let data = markup["inline_keyboard"].as_array().unwrap().iter().flat_map(|r| r.as_array().unwrap().iter().map(|b| b["callback_data"].as_str().unwrap().to_string())).collect();
        (get("text"), data)
    }

    #[test]
    fn the_close_apps_card_is_sent_once_and_taps_edit_it() {
        use crate::focus::tests::{Fake as Machine, app};
        let mut front = app("Xcode", "com.apple.dt.Xcode", 2.0);
        front.front = true;
        let mut machine = Machine::new(vec![app("Slack", "com.tinyspeck.slackmacgap", 0.9), app("Spotify", "com.spotify.client", 0.5), app("Preview", "com.apple.Preview", 0.3), front]);
        let request = crate::focus::build(&mut machine, "7f3a9c21".into(), "memory 91% used, swap 5.2 GiB".into()).unwrap();
        let ops = FakeOps { focus: RefCell::new(Some(request)), machine: RefCell::new(Some(machine)), ..FakeOps::default() };
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!({"message_id": 55}));
        let bot = Bot { transport: fake };

        focus_round(&bot, 42, &ops, 1000.0).unwrap();
        focus_round(&bot, 42, &ops, 1001.0).unwrap();
        let calls = bot.transport.calls.borrow().clone();
        assert_eq!(calls.len(), 1, "one card, sent once");
        assert_eq!(calls[0].0, "sendMessage");
        let (text, data) = card_of(&calls[0]);
        assert!(text.contains("Close apps to free about 1.7 GB?") && !text.contains("Xcode"), "{text}");
        assert_eq!(data, ["fc:7f3a9c21:0", "fc:7f3a9c21:1", "fc:7f3a9c21:2", "fc:7f3a9c21:all", "fc:7f3a9c21:no"]);
        assert_eq!(ops.focus.borrow().as_ref().unwrap().message, Some(55));

        // A tap from another chat, an old card's code, then Spotify's button twice.
        bot.transport.calls.borrow_mut().clear();
        bot.transport.replies.borrow_mut().push(json!([tap(1, 999, "fc:7f3a9c21:1"), tap(2, 42, "fc:00000000:1"), tap(3, 42, "fc:7f3a9c21:1"), tap(4, 42, "fc:7f3a9c21:1")]));
        serve_once(&bot, 42, None, &ops, &Store::memory(), &mut |_| {}).unwrap();
        assert_eq!(ops.machine.borrow().as_ref().unwrap().quits, ["com.spotify.client"], "only Spotify, once");
        let calls = bot.transport.calls.borrow().clone();
        assert!(!calls.iter().any(|c| c.0 == "sendMessage"), "a tap sends no new message");
        let edits: Vec<_> = calls.iter().filter(|c| c.0 == "editMessageText").collect();
        assert_eq!(edits.len(), 1);
        assert!(edits[0].1.contains(&("message_id".into(), "55".into())));
        let (text, data) = card_of(edits[0]);
        assert!(text.contains("✅ Spotify closed."), "{text}");
        assert_eq!(data, ["fc:7f3a9c21:0", "fc:7f3a9c21:2", "fc:7f3a9c21:all", "fc:7f3a9c21:no"]);

        // No more answers: after 10 minutes the card loses its buttons and nothing else closes.
        bot.transport.calls.borrow_mut().clear();
        focus_round(&bot, 42, &ops, 1000.0 + crate::focus::ANSWER_SECS).unwrap();
        let calls = bot.transport.calls.borrow().clone();
        assert_eq!(calls.len(), 1);
        let (text, data) = card_of(&calls[0]);
        assert!(text.contains("No answer in 10 minutes") && data.is_empty(), "{text}");
        assert_eq!(ops.machine.borrow().as_ref().unwrap().quits.len(), 1);
    }

    #[test]
    fn a_request_that_expired_before_the_bridge_saw_it_sends_nothing() {
        let mut machine = crate::focus::tests::Fake::new(vec![crate::focus::tests::app("Spotify", "com.spotify.client", 0.5)]);
        let request = crate::focus::build(&mut machine, "abc".into(), String::new()).unwrap();
        let ops = FakeOps { focus: RefCell::new(Some(request)), ..FakeOps::default() };
        let bot = Bot { transport: Fake::default() };
        focus_round(&bot, 42, &ops, 1000.0 + crate::focus::ANSWER_SECS).unwrap();
        assert!(bot.transport.calls.borrow().is_empty(), "with no bridge running in time, nobody is asked and nothing closes");
        assert_eq!(ops.focus.borrow().as_ref().unwrap().end, Some(crate::focus::End::Expired));
    }

    fn msg(id: i64, chat: i64, kind: &str, text: &str) -> serde_json::Value {
        json!({"update_id": id, "message": {"chat": {"id": chat, "type": kind}, "text": text}})
    }

    #[test]
    fn only_the_paired_private_chat_is_answered() {
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!([
            msg(5, 999, "private", "/stop abcd1234"),
            msg(6, 42, "group", "/stop abcd1234"),
            msg(7, 42, "private", "/tell abcd1234 use staging"),
            msg(8, 42, "private", "/resume"),
            json!({"update_id": 9, "callback_query": {"id": "cb", "from": {"id": 42}, "data": "/approve 3", "message": {"chat": {"id": 42, "type": "private"}}}}),
            json!({"update_id": 10, "callback_query": {"id": "cb2", "from": {"id": 42}, "data": "/answer 4 Policy: skip reviews", "message": {"chat": {"id": 42, "type": "private"}}}}),
            msg(11, 42, "private", "/answer 4 keep reviews, but faster"),
        ]));
        let bot = Bot { transport: fake };
        let ops = FakeOps::default();
        let mut seen = Vec::new();
        assert_eq!(serve_once(&bot, 42, Some(5), &ops, &Store::memory(), &mut |o| seen.push(o)).unwrap(), Some(12));
        assert_eq!(seen, vec![6, 7, 8, 9, 10, 11, 12], "each update is acknowledged before it is acted on");
        assert_eq!(
            *ops.log.borrow(),
            vec!["decide 3 true", "answer 4 Policy: skip reviews tapped=true", "answer 4 keep reviews, but faster tapped=false"],
            "a button's answer is marked as tapped, whatever its text"
        );
        let calls = bot.transport.calls.borrow();
        assert!(calls.iter().any(|c| c.0 == "answerCallbackQuery"));
        let sent: Vec<_> = calls.iter().filter(|c| c.0 == "sendMessage").collect();
        assert_eq!(sent.len(), 5);
        assert!(sent.iter().all(|c| c.1.contains(&("chat_id".into(), "42".into()))));
        assert!(sent[1].1.iter().any(|(k, v)| k == "text" && v.starts_with("M2 · command · failed: nothing to resume\n\nCouldn't: nothing to resume")), "{:?}", sent[1]);
        assert!(calls[0].1.contains(&("offset".into(), "5".into())));
    }

    /// Answers getUpdates from a script and fails every sendMessage.
    struct NoSend(RefCell<Vec<serde_json::Value>>);

    impl Transport for NoSend {
        fn call(&self, method: &str, _p: &[(&str, String)], _w: u64) -> anyhow::Result<serde_json::Value> {
            anyhow::ensure!(method != "sendMessage", "network down");
            let mut r = self.0.borrow_mut();
            Ok(if r.is_empty() { json!([]) } else { r.remove(0) })
        }
    }

    #[test]
    fn a_reply_that_fails_to_send_does_not_run_the_command_again() {
        let bot = Bot { transport: NoSend(RefCell::new(vec![json!([msg(7, 42, "private", "/approve 3")])])) };
        let ops = FakeOps::default();
        let store = Store::memory();
        let mut offset = Some(7);
        let mut seen = offset;
        assert!(serve_once(&bot, 42, offset, &ops, &store, &mut |o| seen = Some(o)).is_err());
        offset = seen;
        assert_eq!(offset, Some(8), "the update was acknowledged before the reply failed");
        serve_once(&bot, 42, offset, &ops, &store, &mut |_| {}).unwrap();
        assert!(ledger::unhandled(&store).unwrap().is_empty(), "the message was acted on, so a restart doesn't run it again");
        assert_eq!(*ops.log.borrow(), vec!["decide 3 true"], "it ran once");
    }

    #[test]
    fn pairing_takes_the_code_from_a_private_chat_only() {
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!([msg(1, -5, "group", "ABCDE-FGHJK"), msg(2, 77, "private", "AAAAA-AAAAA")]), json!([msg(3, 42, "private", " abcde fghjk ")])]);
        let bot = Bot { transport: fake };
        let mut notes = Vec::new();
        assert_eq!(wait_for_code(&bot, "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |n| notes.push(n.to_string())).unwrap(), (42, Some(4)));
        assert_eq!(notes.len(), 1, "the wrong guess from chat 77 is reported: {notes:?}");
        assert!(notes[0].contains("chat 77"), "{notes:?}");

        // A chat gets one guess: after a wrong code, even the right code from it is ignored.
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!([msg(1, 42, "private", "AAAAA-AAAAA"), msg(2, 42, "private", "ABCDE-FGHJK")]), json!([msg(3, 43, "private", "ABCDE-FGHJK")])]);
        assert_eq!(wait_for_code(&Bot { transport: fake }, "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| {}).unwrap(), (43, Some(4)));

        // /start and chat aren't guesses: the chat gets one hint and can still send the code.
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!([msg(1, 42, "private", "/start"), msg(2, 42, "private", "hi")]), json!({}), json!([msg(3, 42, "private", "ABCDE-FGHJK")])]);
        let bot = Bot { transport: fake };
        let mut notes = 0;
        assert_eq!(wait_for_code(&bot, "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| notes += 1).unwrap(), (42, Some(4)));
        assert_eq!(notes, 0, "nothing was a wrong code");
        let hints = bot.transport.calls.borrow().iter().filter(|(m, _)| m == "sendMessage").count();
        assert_eq!(hints, 1, "one hint per chat");

        // Chat from 6 chats doesn't end the window. (Each hint takes one fake reply.)
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!((0..6).map(|i| msg(i, 50 + i, "private", "hello")).collect::<Vec<_>>()));
        fake.replies.borrow_mut().extend((0..6).map(|_| json!({})));
        fake.replies.borrow_mut().push(json!([msg(6, 42, "private", "abcdefghjk")]));
        assert_eq!(wait_for_code(&Bot { transport: fake }, "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| {}).unwrap(), (42, Some(7)));

        // Repeats from one chat don't count. Wrong codes from 5 chats end the window.
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!((0..9).map(|i| msg(i, 40 + i / 2, "private", "AAAAA-AAAAA")).collect::<Vec<_>>()));
        let mut notes = 0;
        let err = wait_for_code(&Bot { transport: fake }, "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| notes += 1).unwrap_err();
        assert!(err.to_string().contains("wrong codes"), "{err}");
        assert_eq!(notes, PAIR_TRIES, "one note per chat");

        let err = wait_for_code(&Bot { transport: Fake::default() }, "ABCDE-FGHJK", None, 1.0, || 2.0, &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("no code arrived"), "{err}");
    }

    #[test]
    fn pairing_codes_are_long_and_easy_to_type() {
        let codes: Vec<String> = (0..50).map(|_| pairing_code()).collect();
        for c in &codes {
            assert_eq!(c.len(), CODE_LEN + 1, "{c}");
            assert_eq!(c.as_bytes()[5], b'-', "{c}");
            assert!(c.bytes().filter(|&b| b != b'-').all(|b| CODE_ALPHABET.contains(&b)), "{c}");
        }
        let unique: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), codes.len(), "50 random codes are all different");
        assert_eq!(normal_code(" abcde-fghjk\n"), "ABCDEFGHJK");
        assert!(looks_like_code("ABCDEFGHJK"));
        assert!(!looks_like_code("START") && !looks_like_code("ABCDEFGHJ0") && !looks_like_code("ABCDEFGHJKM"));
    }


    #[test]
    fn no_telegram_command_reaches_a_session_the_founder_started() {
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        // Every command in the table, from its example, plus the words that reach sessions.
        let mut lines: Vec<&str> = crate::jazari::commands::SPECS.iter().map(|s| s.example).collect();
        lines.extend(["/start", "/tell abcd1234 run the tests", "/stop abcd1234", "plain text", "/frobnicate"]);
        for text in &lines {
            let cmd = crate::jazari::commands::parse(text, &ops.ctx);
            if matches!(cmd, Command::Plain(_)) {
                continue;
            }
            let before = ops.log.borrow().len();
            handle_from(text, &ops, false, None);
            if reach(&cmd) == Reach::Reply {
                assert_eq!(ops.log.borrow().len(), before, "{text} only replies in Telegram");
            }
        }
        // /tell and /stop do nothing and say where to go instead.
        for text in ["/tell abcd1234 use staging", "/stop abcd1234"] {
            assert_eq!(handle_from(text, &ops, false, None).text, HOST_ONLY);
        }
        let help = crate::jazari::commands::help(Some("all"), crate::jazari::commands::Surface::Telegram);
        assert!(!help.contains("/tell") && !help.contains("/stop"));
        // Outbound: the bridge reads nothing about those sessions, so their notes never reach the chat.
        for (file, code) in [("bridge.rs", include_str!("bridge.rs")), ("commands.rs", include_str!("commands.rs"))] {
            let code = code.split("#[cfg(test)]").next().unwrap();
            for host in ["events.jsonl", "load_sessions", "attention", "crate::channel"] {
                assert!(!code.contains(host), "{file} must not read or reach the founder's own sessions: {host}");
            }
        }
    }

    #[test]
    fn the_bridge_sets_the_command_menu_from_the_table() {
        let bot = Bot { transport: Fake::default() };
        bot.set_commands(&crate::jazari::commands::telegram_menu()).unwrap();
        let calls = bot.transport.calls.borrow();
        assert_eq!(calls[0].0, "setMyCommands");
        let get = |k: &str| calls[0].1.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap();
        let list: serde_json::Value = serde_json::from_str(&get("commands")).unwrap();
        let names: Vec<&str> = list.as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap()).collect();
        assert!(names.contains(&"accept") && names.contains(&"autoanswer") && names.contains(&"use"));
        assert!(!names.contains(&"report") && !names.contains(&"quit"), "{names:?}");
        assert!(get("scope").contains("all_private_chats"));
    }

    #[test]
    fn a_plain_message_shows_typing_and_its_reply_has_buttons() {
        use crate::jazari::classify::{Kind, Verdict};
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        *ops.verdict.borrow_mut() = Some(Verdict { kind: Kind::Idea, answer: String::new(), task: None, product: None });
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!([msg(1, 42, "private", "add gift cards")]));
        let bot = Bot { transport: fake };
        let store = Store::memory();
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        let calls = bot.transport.calls.borrow();
        assert_eq!(calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["getUpdates", "sendChatAction", "sendMessage"]);
        let (text, data) = card_of(&calls[2]);
        assert_eq!(text, "M1 · message · held for 10 minutes until you choose\n\n[shop] Queue this as an idea for shop?");
        assert_eq!(data, ["/confirm k1 idea", "/confirm k1 no"]);
        assert!(!ops.log.borrow().iter().any(|l| l.starts_with("idea")), "nothing is queued before the tap");
    }

    fn own(id: i64, message_id: i64, text: &str) -> serde_json::Value {
        json!({"update_id": id, "message": {"message_id": message_id, "chat": {"id": 42, "type": "private"}, "text": text}})
    }

    fn texts(bot: &Bot<Fake>) -> Vec<String> {
        bot.transport.calls.borrow().iter().filter(|c| c.0 == "sendMessage").map(|c| c.1.iter().find(|(k, _)| k == "text").unwrap().1.clone()).collect()
    }

    #[test]
    fn each_message_gets_an_id_a_reply_to_itself_and_runs_once() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        bot.transport.replies.borrow_mut().extend([json!([own(20, 300, "/approve 3")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        // Telegram sends the same update again, as after a stop before the offset was saved.
        bot.transport.replies.borrow_mut().push(json!([own(20, 300, "/approve 3")]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(*ops.log.borrow(), ["decide 3 true"], "one update, one action");
        let calls = bot.transport.calls.borrow();
        let reply = calls.iter().find(|c| c.0 == "sendMessage").unwrap();
        assert!(reply.1.contains(&("reply_parameters".into(), r#"{"message_id":300,"allow_sending_without_reply":true}"#.into())), "{reply:?}");
        let text = &reply.1.iter().find(|(k, _)| k == "text").unwrap().1;
        assert!(text.starts_with("M1 · decision on #3 · back in the queue, waiting for a run\n\nok"), "{text}");
        assert!(calls.iter().any(|c| c.0 == "setMessageReaction" && c.1.contains(&("message_id".into(), "300".into()))));
        let m = ledger::message(&store, 1).unwrap().unwrap();
        assert_eq!((m.kind.as_str(), m.task, m.ack_message_id, m.status.as_str()), ("approval", Some(3), Some(900), "acted"));
    }

    #[test]
    fn a_message_stored_before_a_stop_is_handled_at_the_next_start() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        ledger::received(&store, &Incoming { channel: "telegram", update_id: Some(7), chat_message_id: Some(70), text: "/pause 2h", ..Default::default() }, 1.0).unwrap();
        catch_up(&bot, 42, &store, &ops).unwrap();
        assert_eq!(*ops.log.borrow(), ["pause Some(\"2h\")"]);
        assert!(ledger::unhandled(&store).unwrap().is_empty());
        catch_up(&bot, 42, &store, &ops).unwrap();
        assert_eq!(ops.log.borrow().len(), 1);
    }

    #[test]
    fn edits_forwards_and_photos_are_kept_and_answered_but_never_run() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        bot.transport.replies.borrow_mut().push(json!([
            {"update_id": 1, "edited_message": {"message_id": 10, "chat": {"id": 42, "type": "private"}, "text": "/approve 3"}},
            {"update_id": 2, "message": {"message_id": 11, "chat": {"id": 42, "type": "private"}, "text": "/approve 14", "forward_origin": {"type": "user"}}},
            {"update_id": 3, "message": {"message_id": 12, "chat": {"id": 42, "type": "private"}, "photo": [], "caption": "/deny 3"}},
        ]));
        let mut seen = Vec::new();
        serve_once(&bot, 42, None, &ops, &store, &mut |o| seen.push(o)).unwrap();
        assert!(ops.log.borrow().is_empty(), "nothing ran: {:?}", ops.log.borrow());
        assert_eq!(seen, [2, 3, 4]);
        let replies = texts(&bot);
        assert_eq!(replies.len(), 3);
        assert!(replies[0].starts_with("M1 · message · not acted on: jazari doesn't act on an edited message"), "{}", replies[0]);
        assert!(replies[1].starts_with("M2 · forwarded message · not acted on: jazari never acts on a forwarded message"), "{}", replies[1]);
        assert!(replies[2].contains("this is a photo, and jazari reads only text"), "{}", replies[2]);
        let kept: Vec<String> = ledger::list(&store, None, None).unwrap().into_iter().map(|m| m.text).collect();
        assert!(kept.contains(&"/approve 14".to_string()) && kept.contains(&"/deny 3".to_string()), "the text is kept for the trail");
        assert!(ledger::unhandled(&store).unwrap().is_empty(), "a restart doesn't run them either");
    }

    fn question(store: &Store) -> (i64, i64) {
        store.add_product("shop", "/r", 0.0).unwrap();
        let t = store.add_task(&crate::jazari::store::NewTask { product: "shop", role: "e", title: "Rust", ..Default::default() }, 0.0).unwrap();
        store.wait_for_founder(t, Some("How?"), None, 0.0).unwrap();
        let buttons = vec![("1. Image".to_string(), format!("/answer {t} Image")), ("2. Host".to_string(), format!("/answer {t} Host"))];
        let card = ledger::store_card(store, None, Some(t), Some("How?"), "❓ How?", &buttons, 0.0).unwrap().unwrap();
        ledger::card_sent(store, card, Some(500), 0.0).unwrap();
        (t, card)
    }

    #[test]
    fn a_card_button_runs_its_stored_command_and_an_old_card_s_button_is_refused() {
        let store = Store::memory();
        let (t, old) = question(&store);
        let new = ledger::store_card(&store, None, Some(t), Some("How now?"), "❓ How now?", &[("1. Image".into(), format!("/answer {t} Image"))], 1.0).unwrap().unwrap();
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        bot.transport.replies.borrow_mut().push(json!([tap(1, 42, &ledger::callback(old, 1)), tap(2, 42, &ledger::callback(new, 0))]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(*ops.log.borrow(), [format!("answer {t} Image tapped=true")], "only the newest card's button ran");
        let replies = texts(&bot);
        assert!(replies[0].contains(&format!("old card (C{old})")) && replies[0].contains(&format!("C{new}")), "{}", replies[0]);
        let refused = ledger::message(&store, 1).unwrap().unwrap();
        assert_eq!((refused.status.as_str(), refused.tapped), ("ignored", true));
    }

    #[test]
    fn a_typed_reply_to_a_card_answers_its_task() {
        let store = Store::memory();
        let (t, _) = question(&store);
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        assert_eq!(ledger::replied_card(&store, 500).unwrap(), Some(Ok(t)));
        bot.transport.replies.borrow_mut().push(json!([{"update_id": 5, "message": {"message_id": 60, "chat": {"id": 42, "type": "private"}, "text": "the image, please", "reply_to_message": {"message_id": 500}}}]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(*ops.log.borrow(), [format!("answer {t} the image, please tapped=false")]);
        assert!(ledger::replied_card(&store, 500).unwrap().unwrap().is_err(), "the answered card is closed");
    }

    fn reply_to(update: i64, to: i64, text: &str) -> serde_json::Value {
        json!({"update_id": update, "message": {"message_id": update * 10, "chat": {"id": 42, "type": "private"}, "text": text, "reply_to_message": {"message_id": to}}})
    }

    #[test]
    fn a_typed_reply_to_an_old_card_does_not_answer_a_newer_question() {
        let store = Store::memory();
        let (t, old) = question(&store);
        let new = ledger::store_card(&store, None, Some(t), Some("Image or host?"), "❓ Image or host?", &[], 1.0).unwrap().unwrap();
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        bot.transport.replies.borrow_mut().push(json!([reply_to(5, 500, "the image"), reply_to(6, 500, "/pause 2h")]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(*ops.log.borrow(), ["pause Some(\"2h\")"], "the plain reply answered nothing; a command in a reply still runs");
        let refused = ledger::message(&store, 1).unwrap().unwrap();
        assert_eq!(refused.status, "ignored");
        assert!(refused.detail.contains(&format!("old card (C{old})")) && refused.detail.contains(&format!("C{new}")), "{}", refused.detail);
        assert!(texts(&bot)[0].contains(&format!("old card (C{old})")), "{:?}", texts(&bot));
    }

    #[test]
    fn a_restart_runs_only_typed_text_and_taps_as_they_came() {
        let store = Store::memory();
        let (t, _) = question(&store);
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        let at = |update: i64, form: &'static str, text: &'static str, reply_to: Option<i64>, tapped: bool| Incoming {
            channel: "telegram",
            chat: Some(42),
            update_id: Some(update),
            chat_message_id: (!tapped).then_some(update * 10),
            form,
            reply_to,
            text,
            tapped,
            ..Default::default()
        };
        let receive = |m: Incoming| ledger::received(&store, &m, 1.0).unwrap().unwrap();
        // Stored by an older build, which kept no refusal with them.
        let forwarded = receive(at(1, "forwarded", "/approve 14", None, false));
        let caption = receive(at(2, "other", "/deny 3", None, false));
        let secret = receive(at(3, "typed", "/feedback use GITHUB_TOKEN=ghx1234567890", None, false));
        let focus = receive(at(4, "tap", "fc:7f3a9c21:1", None, true));
        let answer = receive(at(5, "typed", "the image", Some(500), false));
        catch_up(&bot, 42, &store, &ops).unwrap();
        assert_eq!(*ops.log.borrow(), [format!("answer {t} the image tapped=false")], "only the typed reply ran, as the answer to its card");
        for id in [forwarded, caption, secret, focus] {
            assert_eq!(ledger::message(&store, id).unwrap().unwrap().status, "ignored", "M{id}");
        }
        assert!(ledger::message(&store, secret).unwrap().unwrap().detail.contains("secret"));
        assert_eq!(ledger::message(&store, answer).unwrap().unwrap().status, "acted");
        assert!(ledger::unhandled(&store).unwrap().is_empty());
    }

    #[test]
    fn a_refused_command_is_recorded_as_failed() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let bot = Bot { transport: Fake::default() };
        bot.transport.replies.borrow_mut().push(json!([own(1, 10, "/tell abcd1234 use staging"), own(2, 20, "/plan ship v2")]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        for id in [1, 2] {
            let m = ledger::message(&store, id).unwrap().unwrap();
            assert_eq!(m.status, "failed", "M{id}: {}", m.detail);
        }
        assert!(ops.log.borrow().is_empty());
    }
}
