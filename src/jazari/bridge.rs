//! The Telegram bridge: commands from the founder's paired chat about jazari's own work.
//! Messages from any other chat are dropped without a reply. The sessions the founder started by
//! hand are neither controlled from Telegram nor reported to it: they need the founder at the
//! computer.

use super::commands::{self, About, Command, Machine, Surface};
use super::discuss;
use super::ledger::{self, Incoming};
use super::store::{ChatLink, Store, clock};
use super::telegram::{Bot, Form, Transport};
use crate::control::notes;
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
    /// The authenticator secret, for a code that confirms a request from a session.
    fn totp_secret(&self) -> Option<Vec<u8>>;
    /// The record of the founder's PIN, which a confirmation from Telegram also needs.
    fn pin_record(&self) -> Option<String>;
    /// Whether the process `pid` still runs and started at `started`.
    fn alive(&self, pid: u32, started: u64) -> bool;
    /// The chat engine's answer to a plain message from Telegram.
    fn engine(&self, question: &str, place: &crate::request::Place) -> anyhow::Result<crate::control::Answer>;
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

    fn totp_secret(&self) -> Option<Vec<u8>> {
        crate::totp::load()
    }

    fn pin_record(&self) -> Option<String> {
        crate::totp::load_pin()
    }

    fn alive(&self, pid: u32, started: u64) -> bool {
        crate::instruct::alive(pid, started)
    }

    fn engine(&self, question: &str, place: &crate::request::Place) -> anyhow::Result<crate::control::Answer> {
        let live = crate::control::Live::open_here()?;
        Ok(crate::control::answer(question, &crate::request::From::Telegram, place, &live))
    }
}

// ---------- state ----------

/// Where the bridge keeps the Telegram offset of the saved bot `bot`. Telegram counts update ids
/// per bot, so each bot has its own file; `default` keeps the file from before saved bots.
fn offset_path(dir: &Path, bot: &str) -> PathBuf {
    if bot == super::accounts::DEFAULT { dir.join("telegram-offset") } else { dir.join(format!("telegram-offset.{bot}")) }
}

fn load_offset(dir: &Path, bot: &str) -> Option<i64> {
    std::fs::read_to_string(offset_path(dir, bot)).ok()?.trim().parse().ok()
}

fn save_offset(dir: &Path, bot: &str, offset: Option<i64>) {
    if let Some(o) = offset {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(offset_path(dir, bot), o.to_string());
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
                    let _ = bot.send(u.chat_id, "Send the 10-character code that jazari shows."); // push: a reply to the founder's own message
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

/// A step of pairing, for the terminal or the dashboard to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Pairing {
    /// The bot's @username and the code to send it.
    Code { bot: String, code: String },
    /// A wrong code came from a chat.
    Note(String),
}

/// `jazari build telegram pair`: prints the code and each note, and waits for the code.
pub fn pair<T: Transport>(bot: &Bot<T>, dir: &Path) -> anyhow::Result<()> {
    let mut print = |step: Pairing| match step {
        Pairing::Code { bot, code } => println!("Open a private chat with @{bot} in Telegram and send this code within 10 minutes:\n\n    {code}\n"),
        Pairing::Note(line) => println!("{line}"),
    };
    pair_with(bot, dir, &mut print, &|| false)?;
    println!("Paired with that chat. Telegram works while the supervisor runs: S in the Build view, or `jazari build supervisor`.");
    Ok(())
}

/// Pairs a private chat with `bot`: `show` gets the code and each note, and `stop` ends the wait
/// at the next poll. The chat is saved in the secret store.
pub fn pair_with<T: Transport>(bot: &Bot<T>, dir: &Path, show: &mut dyn FnMut(Pairing), stop: &dyn Fn() -> bool) -> anyhow::Result<()> {
    let (chat, offset) = wait_for_pairing(bot, &pairing_code(), show, stop, &crate::now)?;
    super::secrets::set(&super::secrets::telegram_chat_service(&bot.account), &chat.to_string())?;
    save_offset(dir, &bot.account, offset);
    bot.send(chat, "Paired. Only this chat can control jazari now. Send /help for the commands.")?; // push: a reply: the pairing the founder started is done
    Ok(())
}

/// Gives `code` to `show`, then waits up to 10 minutes for it in a private chat. Returns the chat
/// and the next offset. Once `stop` is true, the wait ends at the next poll.
fn wait_for_pairing<T: Transport>(bot: &Bot<T>, code: &str, show: &mut dyn FnMut(Pairing), stop: &dyn Fn() -> bool, now: &dyn Fn() -> f64) -> anyhow::Result<(i64, Option<i64>)> {
    let name = bot.username()?;
    // Whatever was sent before the code was shown is acknowledged and ignored.
    let (_, offset) = bot.updates(Some(-1), 0)?;
    show(Pairing::Code { bot: name, code: code.to_string() });
    let deadline = now() + PAIR_SECS;
    let found = wait_for_code(bot, code, offset, deadline, || if stop() { f64::INFINITY } else { now() }, &mut |line| show(Pairing::Note(line.to_string())));
    anyhow::ensure!(!stop(), "pairing stopped");
    found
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
        // A code and a PIN for a request from a session: the ledger keeps a note, never them. A
        // text in the same shape outside the code window is not kept either, because it can hold
        // the PIN, which the phone must never store.
        let secret = (!tapped).then(|| code_and_pin(&u.text)).flatten();
        let code = secret.clone().filter(|_| u.form == Form::Typed && code_wait(store, now).is_some());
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
            text: if secret.is_some() { "(an authenticator code and a PIN)" } else { &u.raw },
            tapped,
            card: None,
            refusal: refusal.as_ref().map(|(kind, why)| (*kind, why.as_str())),
            bot: Some(&bot.account),
        };
        let Some(id) = ledger::received(store, &incoming, now)? else {
            // Handled already: Telegram sent the same update again.
            seen(u.id + 1);
            continue;
        };
        seen(u.id + 1);
        if refusal.is_some() {
            acknowledge(bot, chat, store, id, u.message_id, "", &[], None)?;
            continue;
        }
        if let Some((code, pin)) = &code {
            // The PIN must not stay in the chat: the message goes as soon as it is read.
            if let Some(own) = u.message_id {
                let _ = bot.transport.call("deleteMessage", &[("chat_id", chat.to_string()), ("message_id", own.to_string())], 0);
            }
            request_code(bot, chat, store, ops, id, code, pin, now)?;
            continue;
        }
        if secret.is_some() {
            if let Some(own) = u.message_id {
                let _ = bot.transport.call("deleteMessage", &[("chat_id", chat.to_string()), ("message_id", own.to_string())], 0);
            }
            ledger::understood(store, id, "other", None, None, now)?;
            ledger::ignored(store, id, NO_CODE_WAIT, now)?;
            acknowledge(bot, chat, store, id, None, NO_CODE_WAIT, &[], None)?;
            continue;
        }
        // The panic lock works always, and with no code: it only takes power away.
        if !tapped && is_lock(&u.text) {
            let fresh = crate::instruct::lock(store, "telegram", "/lock from Telegram", now)?;
            store.delete(CODE_FOR)?;
            ledger::understood(store, id, "command", None, None, now)?;
            ledger::result(store, id, "changed", if fresh { "Telegram control locked" } else { "Telegram control was locked already" }, now)?;
            acknowledge(bot, chat, store, id, u.message_id, &format!("Locked. Away mode is off, and Telegram refuses every instruction now. {}", crate::instruct::LOCKED.trim_start_matches("Telegram control is locked. ")), &[], None)?;
            continue;
        }
        // While Telegram control is locked, every other message and tap does nothing.
        if crate::instruct::phone(store, now)?.locked.is_some() {
            if let Some(cb) = &u.callback {
                bot.answer_button_saying(cb, crate::instruct::LOCKED);
            }
            ledger::understood(store, id, "other", None, None, now)?;
            ledger::ignored(store, id, crate::instruct::LOCKED, now)?;
            acknowledge(bot, chat, store, id, u.message_id, "", &[], None)?;
            continue;
        }
        if let Some(cb) = &u.callback {
            // A tap on the card about closing apps. Closing an app acts on the computer outside
            // the sandbox, so Telegram may not do it (`instruct::telegram_may`).
            if crate::focus::parse_tap(&u.text).is_some()
                && let Err(why) = crate::instruct::telegram_may(CLOSE_APPS)
            {
                bot.answer_button_saying(cb, &why);
                ledger::understood(store, id, "command", None, None, now)?;
                ledger::ignored(store, id, &why, now)?;
                continue;
            }
            // A tap on the card that asks to close apps: the card itself shows the result.
            if let Some((code, tap)) = crate::focus::parse_tap(&u.text) {
                bot.answer_button(cb);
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
            // A button on a closed card, such as a second tap after an answer: a short note over
            // the chat says why it did nothing, with no new message, and the card loses its
            // buttons in case it still shows them.
            if let Some(Err(why)) = ledger::tap(store, &u.text) {
                bot.answer_button_saying(cb, &why);
                ledger::understood(store, id, "other", None, None, now)?;
                ledger::ignored(store, id, &why, now)?;
                if let Some(card) = card_of_tap(&u.text) {
                    show_closed_card(bot, chat, store, card);
                }
                continue;
            }
            bot.answer_button(cb);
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
    // A message left from before a restart: the lock holds for it too.
    if crate::instruct::phone(store, now)?.locked.is_some() {
        ledger::understood(store, id, "other", None, None, now)?;
        ledger::ignored(store, id, crate::instruct::LOCKED, now)?;
        return acknowledge(bot, chat, store, id, target, "", &[], None);
    }
    if tapped && crate::focus::parse_tap(&text).is_some() {
        // Only a restart brings a tap on the card that asks to close apps here. It is never a
        // command, and that request has most likely ended.
        ledger::understood(store, id, "other", None, None, now)?;
        ledger::ignored(store, id, "this tap on the card to close apps came before jazari restarted. Tap the card again if it still asks.", now)?;
        return acknowledge(bot, chat, store, id, target, "", &[], None);
    }
    let mut card_tap = None;
    if tapped && let Some(tap) = ledger::tap(store, &text) {
        match tap {
            Ok(tap) if request_of(&tap.command).is_some() => return request_tap(bot, chat, store, id, &tap, target, now),
            Ok(tap) => {
                text = tap.command.clone();
                card_tap = Some(tap);
            }
            Err(why) => {
                // A button on an old or closed card: it must not answer a newer question.
                ledger::understood(store, id, "other", None, None, now)?;
                ledger::ignored(store, id, &why, now)?;
                return acknowledge(bot, chat, store, id, target, "", &[], None);
            }
        }
    }
    // A tap on one of jazari's replies, such as a discussion's: what that reply belongs to.
    let tapped_reply = match (tapped, &card_tap, target) {
        (true, None, Some(t)) => store.chat_link(&bot.account, t)?,
        _ => None,
    };
    let parsed = commands::parse(&text, &ops.context());
    let plain = matches!(parsed, Command::Plain(_));
    // Where a typed message goes: a reply to a question card answers that card's task, while the
    // card is open; a reply to an approval card or to a discussion's reply goes into a
    // discussion; any other plain message goes on with the discussion used in the last 30
    // minutes. Otherwise it is sorted as before.
    let mut replied_task = None;
    let mut route: Option<About> = None;
    if let (Some(to), false) = (reply_to, tapped) {
        match ledger::replied_card(store, &bot.account, to)? {
            Some(Ok(task)) if store.task(task)?.is_some_and(|t| t.approval.is_some()) => route = Some(About::Task(task)),
            Some(Ok(task)) => replied_task = Some(task),
            // A reply to an old or closed card: it must not answer a newer question.
            Some(Err(why)) if plain => {
                ledger::understood(store, id, "other", None, None, now)?;
                ledger::ignored(store, id, &why, now)?;
                return acknowledge(bot, chat, store, id, target, "", &[], None);
            }
            Some(Err(_)) => {}
            None => {
                let thread = store.chat_link(&bot.account, to)?.and_then(|l| l.discussion).map(|d| store.discussion(d)).transpose()?.flatten();
                route = thread.map(|d| discuss::Thread::from(d).about());
            }
        }
    }
    if plain && replied_task.is_none() && route.is_none() && super::classify::bare_command(&text).is_none() {
        route = discuss::following(store, now)?.map(|t| t.about());
    }
    let cmd = match (parsed, route) {
        (Command::Plain(said), Some(about)) => Command::Discuss { about, text: Some(said) },
        (parsed, _) => super::classify::reply_to_card(parsed, replied_task),
    };
    // A /done button under a discussion's reply closes that discussion, not another one.
    if let (Command::Done { .. }, Some(d)) = (&cmd, tapped_reply.as_ref().and_then(|l| l.discussion))
        && let Some(thread) = store.discussion(d)?
    {
        if thread.status != "open" {
            ledger::understood(store, id, "command", None, None, now)?;
            let why = format!("discussion {d} is already {}", thread.status);
            ledger::ignored(store, id, &why, now)?;
            return acknowledge(bot, chat, store, id, target, "", &[], None);
        }
        store.touch_discussion(d, None, now)?;
    }
    let (kind, product, task) = kind_of(&cmd);
    // An answer or a decision applies only to the question that its card showed, and only once.
    if let Command::Answer { task: t, .. } | Command::Decide { task: t, .. } = &cmd {
        let card = match (&card_tap, reply_to) {
            (Some(tap), _) => ledger::card(store, tap.card)?,
            (None, Some(to)) if !tapped => ledger::card_in_chat(store, &bot.account, to)?.filter(|c| c.task == Some(*t)),
            _ => None,
        };
        if let Some(why) = stale(store, *t, card.as_ref())? {
            ledger::understood(store, id, kind, None, Some(*t), now)?;
            ledger::ignored(store, id, &why, now)?;
            acknowledge(bot, chat, store, id, target, "", &[], None)?;
            answered_elsewhere(store)?;
            if let Err(e) = ledger::sync(bot, chat, store, now) {
                eprintln!("[jazari] couldn't update the chat: {e}");
            }
            return Ok(());
        }
    }
    ledger::understood(store, id, kind, product.as_deref(), task, now)?;
    let long = matches!(cmd, Command::Plain(_) | Command::Discuss { text: Some(_), .. });
    if long {
        // A model call takes up to 90 seconds. The founder's message shows 👀 and Telegram shows
        // "typing" meanwhile, so no extra message is needed.
        if let (false, Some(own)) = (tapped, target) {
            bot.react(chat, own, "👀");
        }
        let _ = bot.transport.call("sendChatAction", &[("chat_id", chat.to_string()), ("action", "typing".into())], 0);
    }
    let mut reply = match &cmd {
        Command::Plain(said) if !tapped => talk(store, ops, said, now),
        _ => commands::reply(cmd.clone(), Surface::Telegram, ops, tapped),
    };
    settle(store, id, &cmd, kind, task, &reply, now)?;
    // A discussion's reply says which discussion it is, and has a button that closes it.
    let thread = match &cmd {
        Command::Discuss { about, .. } if !reply.failed => thread_of(store, about)?,
        _ => None,
    };
    if let Some(t) = &thread {
        reply.text = format!("{}\n\n{}", t.header(), reply.text.trim());
        reply.buttons.push(("✅ Done".into(), "/done".into()));
    }
    // The decision is shown on the card or the reply that was decided on: its buttons go, and a
    // line says what was chosen and when.
    let line = (!reply.failed).then(|| decision(&cmd, card_tap.as_ref().map(|t| t.label.as_str()).or_else(|| tapped_reply.as_ref().and_then(|l| label_of(l, &text))), tapped_reply.as_ref().and_then(|l| l.discussion), now)).flatten();
    if let Some(line) = &line {
        let card = match (&card_tap, &cmd) {
            (Some(t), _) => Some(t.card),
            (None, Command::Answer { task, .. } | Command::Decide { task, .. }) => latest_card(store, *task)?,
            _ => None,
        };
        if let Some(card) = card {
            let note = match &cmd {
                Command::Answer { .. } | Command::Decide { approve: true, .. } => format!("{line} (M{id}). Waiting for a run."),
                _ => format!("{line} (M{id})."),
            };
            store.conn().execute("UPDATE cards SET open = 0, note = ?2 WHERE id = ?1", rusqlite::params![card, note])?;
        }
    }
    acknowledge(bot, chat, store, id, target, &reply.text, &reply.buttons, thread.map(|t| t.id))?;
    if let (Some(line), Some(link)) = (&line, &tapped_reply) {
        decided_reply(bot, chat, store, link, line)?;
    }
    if line.is_some() {
        // The decided card is edited now, not at the end of the round, since a discussion in the
        // same round can take a while.
        if let Err(e) = ledger::sync(bot, chat, store, now) {
            eprintln!("[jazari] couldn't update the chat: {e}");
        }
    }
    Ok(())
}

// ---------- the chat ----------

/// The reply to a plain message. These steps run in order:
/// 1. An answer to the chat's numbered asks, such as "1 yes 2 no". Code reads it with no model
///    call.
/// 2. The request layer: an open draft, a whole phrase or the fuzzy match, with no model call.
/// 3. The chat engine. Its asks wait for the founder's answer as numbered asks.
fn talk(store: &Store, ops: &dyn Ops, text: &str, now: f64) -> commands::Reply {
    use crate::control::memory;
    match memory::decide(store, text, &crate::request::From::Telegram, now) {
        Ok(memory::Answered::Not) => {}
        Ok(memory::Answered::Say(s)) => return s.into(),
        Ok(memory::Answered::Decided(d)) => return decided(ops, &d),
        Err(e) => return Err::<String, String>(format!("Couldn't read your answer: {e}")).into(),
    }
    if let Some(r) = crate::request::paths::plain(text, Surface::Telegram, ops) {
        return r;
    }
    if let Some(hint) = super::classify::bare_command(text) {
        return hint.into();
    }
    if let Err(why) = crate::instruct::telegram_may("ask") {
        return Err::<String, String>(why).into();
    }
    let place = crate::request::Place { product: ops.context().current, ..Default::default() };
    let mut answer = match ops.engine(text, &place) {
        Ok(a) => a,
        Err(e) => return Err::<String, String>(format!("Couldn't: {e}")).into(),
    };
    if let Err(e) = hold_asks(store, ops, &mut answer, now) {
        return Err::<String, String>(format!("Couldn't keep the questions for your answer: {e}")).into();
    }
    let body = answer.render();
    for (who, said) in [(memory::Who::Founder, text), (memory::Who::Jazari, body.as_str())] {
        if let Err(e) = memory::add_turn(store, who, said, now) {
            eprintln!("[jazari] couldn't keep the chat's turn: {e}");
        }
    }
    body.into()
}

/// Holds the action of each ask of the engine's answer, and opens the asks as numbered asks. The
/// gate rules on each one as a model proposal (`request::hold_model`), which keeps only the
/// action's own details. An ask whose action the request layer refuses, or which misses a detail,
/// is left out.
fn hold_asks(store: &Store, ops: &dyn Ops, answer: &mut crate::control::Answer, now: f64) -> anyhow::Result<()> {
    use crate::request;
    let remote = request::paths::Remote::new(ops, request::From::Telegram);
    let mut kept = Vec::new();
    let mut held = Vec::new();
    for mut ask in std::mem::take(&mut answer.asks) {
        let action = ask.propose.action.clone();
        match request::hold_model(&action, &ask.propose.args, &request::From::Telegram, false, &remote) {
            Ok((key, args)) => {
                held.push(crate::control::memory::NewAsk { question: ask.question.clone(), action, args: args.clone(), held: Some(key) });
                ask.propose.args = args;
                kept.push(ask);
            }
            Err(why) => answer.dropped.push(format!("{action}: {why}")),
        }
    }
    answer.asks = kept;
    crate::control::memory::open(store, &held, now)?;
    Ok(())
}

/// Runs or declines the held action of each answered ask, and says what came of each one.
fn decided(ops: &dyn Ops, decisions: &[crate::control::memory::Decision]) -> commands::Reply {
    let mut lines = Vec::new();
    let mut failed = 0;
    for d in decisions {
        let r: commands::Reply = match (&d.ask.held, d.yes) {
            (Some(key), true) => match ops.take(key) {
                Ok(Some(h)) => crate::request::paths::confirmed(&h.text, Surface::Telegram, ops, None),
                _ => "That choice is too old or was already used. Ask again.".to_string().into(),
            },
            (Some(key), false) => {
                let _ = ops.take(key);
                "OK. Nothing was done.".to_string().into()
            }
            // A yes to a standing rule added it already.
            (None, true) if d.ask.action == crate::control::memory::RULE_ADD => "Done.".to_string().into(),
            // A diagnosis opens its asks with nothing held: the yes holds the action now.
            (None, true) => {
                let remote = crate::request::paths::Remote::new(ops, crate::request::From::Telegram);
                match crate::control::diagnose::hold_at_yes(&d.ask, &crate::request::From::Telegram, &remote) {
                    Ok(key) => match ops.take(&key) {
                        Ok(Some(h)) => crate::request::paths::confirmed(&h.text, Surface::Telegram, ops, None),
                        _ => "That choice is too old or was already used. Ask again.".to_string().into(),
                    },
                    Err(why) => Err::<String, String>(why).into(),
                }
            }
            (None, false) => "OK. Nothing was done.".to_string().into(),
        };
        failed += usize::from(r.failed);
        lines.push(format!("{}. {}", d.ask.number, r.text.trim()));
    }
    commands::Reply { text: lines.join("\n"), buttons: Vec::new(), failed: !decisions.is_empty() && failed == decisions.len() }
}

// ---------- notes ----------

/// The store key of the last build event that the bridge read for notes.
const NOTES_AFTER: &str = "telegram:notes-after";

/// Sends the notes that need the founder's decision ([`notes::pushes`]). The bridge reads the
/// build events from where it stopped. At its first start, it starts at the newest event, so old
/// events send nothing.
fn push_notes<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, notes: &mut Option<notes::Notes>, now: f64) -> anyhow::Result<usize> {
    let n = match notes {
        Some(n) => n,
        None => {
            let after = match store.get(NOTES_AFTER)?.and_then(|s| s.parse().ok()) {
                Some(id) => id,
                None => super::feed::last_id(store)?,
            };
            notes.insert(notes::Notes::after(after))
        }
    };
    let (events, waits) = notes::read(store, n.read())?;
    n.take(&events, &|t| waits.contains(&t));
    let mut sent = 0;
    for note in n.ready(now) {
        // A task that waits for the founder reaches Telegram as its card from the outbox.
        if !notes::pushes(&note) || note.kind == notes::Kind::Waits {
            continue;
        }
        match bot.send(chat, &note.text()) { // push: a note that the founder must decide on (notes::pushes)
            Ok(()) => sent += 1,
            Err(e) => eprintln!("[jazari] couldn't send a note: {e}"),
        }
    }
    store.put(NOTES_AFTER, &n.safe_after().to_string())?;
    Ok(sent)
}

// ---------- confirming a request from a session ----------

/// The store key of the request that the next typed code confirms: after a tap on Confirm on a
/// request's card.
const CODE_FOR: &str = "telegram:code-for";
/// How long the chat waits for the code after the tap: 5 minutes, or less when the request
/// expires sooner.
const CODE_WAIT_SECS: f64 = 300.0;
/// The request that a typed code confirms now: (message, card, until).
/// The reply to a code and a PIN that no request waits for.
const NO_CODE_WAIT: &str = "No request waits for a code now, so nothing ran. I deleted your message, because it can hold your PIN. Tap Confirm on the request's card first, then send the code and the PIN.";

fn code_wait(store: &Store, now: f64) -> Option<(i64, i64, f64)> {
    let v: serde_json::Value = serde_json::from_str(&store.get(CODE_FOR).ok()??).ok()?;
    let wait = (v["message"].as_i64()?, v["card"].as_i64()?, v["until"].as_f64()?);
    (wait.2 > now).then_some(wait)
}

fn save_code_wait(store: &Store, message: i64, card: i64, until: f64) -> anyhow::Result<()> {
    store.put(CODE_FOR, &serde_json::json!({ "message": message, "card": card, "until": until }).to_string())
}

/// The authenticator code and the PIN of one typed reply: the code's 6 digits first, then the
/// PIN after a space. None when the text doesn't start with 6 digits.
fn code_and_pin(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    let (code, pin) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (code.len() == crate::totp::DIGITS as usize && code.bytes().all(|b| b.is_ascii_digit())).then(|| (code.to_string(), pin.trim().to_string()))
}

/// Whether a typed text is the panic lock, `/lock`.
fn is_lock(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or("");
    first == "/lock" || first.starts_with("/lock@")
}

/// The request that a confirm card's button names: (confirm, message).
fn request_of(command: &str) -> Option<(bool, i64)> {
    let (name, id) = command.split_once(' ')?;
    let confirm = match name {
        super::card::CONFIRM_REQUEST => true,
        super::card::REFUSE_REQUEST => false,
        _ => return None,
    };
    Some((confirm, id.trim().parse().ok()?))
}

/// Closes a confirm card with a note that says what came of it.
fn close_confirm_card(store: &Store, card: i64, note: &str) -> anyhow::Result<()> {
    store.conn().execute("UPDATE cards SET open = 0, note = ?2 WHERE id = ?1", rusqlite::params![card, note])?;
    Ok(())
}

/// A tap on a confirm card: Confirm makes the chat wait for the code, which alone confirms the
/// request; Refuse ends the request at once, because a refusal only stops something.
fn request_tap<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, id: i64, tap: &ledger::Tap, target: Option<i64>, now: f64) -> anyhow::Result<()> {
    let (confirm, request) = request_of(&tap.command).expect("a confirm card's button");
    ledger::understood(store, id, "command", None, None, now)?;
    let waiting = ledger::message(store, request)?.filter(|m| m.channel == ledger::SESSION && m.status == "awaiting_confirm" && m.expires.is_some_and(|e| e > now));
    let Some(m) = waiting else {
        ledger::expire(store, now)?;
        let why = format!("M{request} doesn't wait for a confirmation any more, so this tap did nothing.");
        close_confirm_card(store, tap.card, &why)?;
        ledger::ignored(store, id, &why, now)?;
        return acknowledge(bot, chat, store, id, target, "", &[], None);
    };
    if confirm && let Some(why) = crate::instruct::phone_refusal(store, now)? {
        // The request still waits, for a confirmation at the computer.
        ledger::ignored(store, id, &why, now)?;
        return acknowledge(bot, chat, store, id, target, "", &[], None);
    }
    if !confirm {
        if let Err(why) = crate::instruct::refuse_request(store, request, now)? {
            ledger::ignored(store, id, &why, now)?;
            return acknowledge(bot, chat, store, id, target, "", &[], None);
        }
        if code_wait(store, now).is_some_and(|w| w.0 == request) {
            store.delete(CODE_FOR)?;
        }
        close_confirm_card(store, tap.card, &format!("Refused (M{id}) at {}. Nothing changed.", clock(now)))?;
        ledger::result(store, id, "changed", &format!("refused M{request}"), now)?;
        return acknowledge(bot, chat, store, id, target, "", &[], None);
    }
    let until = m.expires.unwrap_or(now).min(now + CODE_WAIT_SECS);
    save_code_wait(store, request, tap.card, until)?;
    ledger::result(store, id, "recorded", &format!("waits for your code and PIN for M{request}"), now)?;
    let body = format!(
        "Type the current 6-digit code from your authenticator app, a space, and your PIN, in one message, for example `123456 your-pin`. jazari deletes that message after it reads it. It confirms only M{request}, until {}.",
        clock(until)
    );
    acknowledge(bot, chat, store, id, target, &body, &[], None)
}

/// A typed code and PIN after a tap on Confirm. The right code and PIN confirm that one request,
/// and the command that the request holds runs now, from Telegram. A wrong code or PIN counts
/// toward the lockout (see `instruct::confirm_with_code`); until then, the founder can type both
/// again while the wait lasts.
#[allow(clippy::too_many_arguments)]
fn request_code<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, ops: &dyn Ops, id: i64, code: &str, pin: &str, now: f64) -> anyhow::Result<()> {
    ledger::understood(store, id, "command", None, None, now)?;
    let Some((request, card, _)) = code_wait(store, now) else {
        ledger::ignored(store, id, "no request waits for a code. Tap Confirm on its card first.", now)?;
        return acknowledge(bot, chat, store, id, None, "", &[], None);
    };
    let (secret, record) = (ops.totp_secret(), ops.pin_record());
    let c = crate::instruct::Code {
        code,
        pin: (!pin.is_empty()).then_some(pin),
        via: &format!("telegram:C{card}"),
        secret: secret.as_deref(),
        pin_record: record.as_deref(),
        alive: &|pid, started| ops.alive(pid, started),
    };
    // The founder's message is deleted, so the reply goes to the chat, not to that message.
    let m = match crate::instruct::confirm_with_code(store, request, &c, now)? {
        Ok(m) => m,
        Err(why) => {
            let gone = ledger::message(store, request)?.is_none_or(|m| m.status != "awaiting_confirm");
            if gone || crate::instruct::phone(store, now)?.locked.is_some() {
                store.delete(CODE_FOR)?;
            }
            ledger::ignored(store, id, &why, now)?;
            return acknowledge(bot, chat, store, id, None, "", &[], None);
        }
    };
    store.delete(CODE_FOR)?;
    close_confirm_card(store, card, &format!("Confirmed from Telegram with your code and PIN (M{id}) at {}.", clock(now)))?;
    let reply = commands::reply(commands::parse(&m.text, &ops.context()), Surface::Telegram, ops, true);
    let first = crate::hook::truncate(reply.text.lines().next().unwrap_or_default(), 100);
    if reply.failed {
        ledger::failed(store, request, &first, now)?;
    } else {
        ledger::result(store, request, "changed", &first, now)?;
    }
    ledger::result(store, id, "changed", &format!("confirmed M{request}"), now)?;
    acknowledge(bot, chat, store, id, None, &reply.text, &[], None)?;
    if let Err(e) = ledger::sync(bot, chat, store, now) {
        eprintln!("[jazari] couldn't update the chat: {e}");
    }
    Ok(())
}

/// Ends the requests from sessions that waited too long, and closes their cards.
fn expire_requests(store: &Store, now: f64) -> anyhow::Result<()> {
    for id in ledger::expire(store, now)? {
        if let Some(card) = ledger::message(store, id)?.and_then(|m| m.card) {
            close_confirm_card(store, card, &format!("Expired at {}, so nothing changed.", clock(now)))?;
        }
    }
    Ok(())
}

/// Sends the cards in the outbox when the supervisor is not running, so a confirm card or a
/// question still reaches the founder. The supervisor sends them itself while it runs. A card
/// about a task that no longer waits for the founder is closed instead.
fn send_outbox<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, now: f64) -> anyhow::Result<usize> {
    ledger::close_answered(store)?;
    let mut sent = 0;
    for c in ledger::outbox(store, now)? {
        if c.task.is_some() && !c.open || !notes::pushes(&notes::Note::card(c.task, now)) {
            ledger::card_dropped(store, c.id, now)?;
            continue;
        }
        let parts = super::telegram::split(&c.text, super::telegram::MAX_MESSAGE_CHARS);
        let last = parts.len() - 1;
        let mut result = Ok(c.chat_message_id);
        for (i, part) in parts.iter().enumerate().skip(ledger::parts_sent(store, c.id)?) {
            let buttons = if i == last { ledger::button_data(&c) } else { Vec::new() };
            result = bot.send_card(chat, part, &buttons); // push: a card from the outbox, which needs the founder's decision
            match &result {
                Ok(message) if i < last => ledger::card_part_sent(store, c.id, i, *message)?,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        match result {
            Ok(message) => {
                ledger::card_sent(store, c.id, message, now)?;
                sent += 1;
            }
            Err(e) => {
                ledger::card_failed(store, c.id, &e.to_string(), now)?;
            }
        }
    }
    Ok(sent)
}

/// The discussion that `/discuss` used, from what it named.
fn thread_of(store: &Store, about: &About) -> anyhow::Result<Option<discuss::Thread>> {
    let id = match about {
        About::Task(t) => match store.task(*t)? {
            Some(task) => store.open_discussion(&task.product, Some(*t))?,
            None => None,
        },
        About::Product(p) => store.open_discussion(p, None)?,
        About::Current => return discuss::open(store),
    };
    Ok(id.map(|d| store.discussion(d)).transpose()?.flatten().map(discuss::Thread::from))
}

/// The newest card about a task.
fn latest_card(store: &Store, task: i64) -> anyhow::Result<Option<i64>> {
    Ok(store.conn().query_row("SELECT MAX(id) FROM cards WHERE task = ?1", [task], |r| r.get(0))?)
}

/// The label of the button on a reply that sends `command`.
fn label_of<'a>(link: &'a ChatLink, command: &str) -> Option<&'a str> {
    link.buttons.iter().find(|(_, c)| c == command).map(|(l, _)| l.as_str())
}

/// The line that a decided card or reply gets, such as `✅ Answered: Try again · 14:02`. None when
/// the command decides nothing, as a discussion doesn't.
fn decision(cmd: &Command, label: Option<&str>, discussion: Option<i64>, now: f64) -> Option<String> {
    // A label such as "✅ Accept" loses its icon: the line has its own.
    let short = |s: &str| crate::hook::truncate(s.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches(|c: char| !c.is_alphanumeric()), 60);
    let what = match cmd {
        Command::Discuss { .. } | Command::Plain(_) | Command::Unknown(_) | Command::Help(_) => return None,
        // A way to settle that a discussion's reply offered, such as an answer or an idea.
        cmd if discussion.is_some() && label.is_some() && discuss::settles(cmd) => format!("✅ Settled: {}", short(label.unwrap_or_default())),
        Command::Answer { text, .. } => format!("✅ Answered: {}", short(text)),
        Command::Decide { approve: true, .. } => "✅ Approved".into(),
        Command::Decide { approve: false, .. } => "❌ Denied".into(),
        Command::Done { settled: false } => "✅ Closed".into(),
        Command::Done { settled: true } => "✅ Settled".into(),
        _ => format!("✅ Chosen: {}", short(label?)),
    };
    Some(format!("{what} · {}", clock(now)))
}

/// Why an answer or a decision on `task` must not apply, when it must not: the task was answered
/// already (from any place), or the card it came from shows an older question than the one the
/// task asks now.
fn stale(store: &Store, task: i64, card: Option<&ledger::Outgoing>) -> anyhow::Result<Option<String>> {
    // A task that doesn't exist is the command's own error to report.
    let Some(t) = store.task(task)? else { return Ok(None) };
    if let Err(e) = store.ensure_waiting(task) {
        return Ok(Some(e.to_string()));
    }
    let now_asks = t.question.as_deref().or(t.approval.as_deref());
    match card.and_then(|c| c.question.as_deref()) {
        Some(shown) if t.status == "blocked" && Some(shown) != now_asks => Ok(Some(format!(
            "This card (C{}) shows an older question, so it did nothing. Task #{task} now asks something new. Answer its newest card.",
            card.map_or(0, |c| c.id)
        ))),
        _ => Ok(None),
    }
}

/// The note that a card closed by an answer from another place gets in place of the general one.
const CLOSED_ELSEWHERE: &str = "Answered. The task is back in the queue.";

/// Closes the cards of tasks that were answered elsewhere (the dashboard, the build shell, the
/// command line or jazari itself), each with a line that says how, where and when. The next
/// [`ledger::sync`] then edits those cards in the chat and removes their buttons. Returns how many
/// cards changed.
pub fn answered_elsewhere(store: &Store) -> anyhow::Result<usize> {
    let c = store.conn();
    let mut st = c.prepare(
        "SELECT cards.id, cards.task FROM cards JOIN tasks ON tasks.id = cards.task
         WHERE cards.chat_message_id IS NOT NULL
           AND ((cards.open = 1 AND tasks.status != 'blocked') OR cards.note = ?1)",
    )?;
    let found: Vec<(i64, i64)> = st.query_map([CLOSED_ELSEWHERE], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut changed = 0;
    for (card, task) in found {
        let Some(a) = store.last_answer(task)? else { continue };
        changed += c.execute("UPDATE cards SET open = 0, note = ?2 WHERE id = ?1", rusqlite::params![card, a.line()])?;
    }
    Ok(changed)
}

/// Moves the open cards of the saved bot `from` to the bot `to_username`, when the founder
/// switches bots (`jazari build telegram use`). Each card that still waits for the founder is
/// edited in the old chat: its buttons go, and a line says where to answer. A failed edit is
/// only logged, as when the old token was revoked first. Then the card is closed, and a copy of
/// it goes in the outbox, which the supervisor sends through the bot in use. Returns how many
/// cards moved. `old` is the old bot and its chat, when its token is still stored.
pub fn move_cards<T: Transport>(old: Option<(&Bot<T>, i64)>, from: &str, store: &Store, to_username: &str, now: f64) -> anyhow::Result<usize> {
    let open: Vec<i64> = {
        let mut st = store.conn().prepare(
            "SELECT id FROM cards WHERE open = 1 AND chat_message_id IS NOT NULL AND COALESCE(bot, 'default') = ?1
               AND task IN (SELECT id FROM tasks WHERE status = 'blocked') ORDER BY id",
        )?;
        st.query_map([from], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let note = format!("Moved to @{to_username}: answer there.");
    for id in &open {
        let Some(c) = ledger::card(store, *id)? else { continue };
        if let (Some((bot, chat)), Some(msg)) = (old, c.chat_message_id) {
            let last = super::telegram::split(&c.text, super::telegram::MAX_MESSAGE_CHARS).pop().unwrap_or_default();
            if let Err(e) = bot.edit(chat, msg, &format!("{last}\n\n{note}"), &[]) {
                eprintln!("[jazari] couldn't mark card C{id} as moved in the old chat: {e}");
            }
        }
        // `shown` equals the note, so no later edit of this card is tried.
        store.conn().execute("UPDATE cards SET open = 0, note = ?2, shown = ?2 WHERE id = ?1", rusqlite::params![id, note])?;
        ledger::store_card(store, None, c.task, c.question.as_deref(), &c.text, &c.buttons, now)?;
    }
    Ok(open.len())
}

/// Edits one of jazari's replies after the founder decided with one of its buttons: the buttons
/// go, and `line` says what was chosen. The ledger keeps the new text, so later edits keep it.
fn decided_reply<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, link: &ChatLink, line: &str) -> anyhow::Result<()> {
    let body = if link.body.trim().is_empty() { line.to_string() } else { format!("{}\n\n{line}", link.body.trim_end()) };
    let status = match link.message {
        Some(m) => ledger::message(store, m)?.map(|m| ledger::ack_text(&m)),
        None => None,
    };
    let text = match &status {
        Some(s) => format!("{s}\n\n{body}"),
        None => body.clone(),
    };
    if let Err(e) = bot.edit(chat, link.chat_message_id, &text, &[]) {
        eprintln!("[jazari] couldn't mark the reply as decided: {e}");
        return Ok(());
    }
    if let Some(m) = link.message {
        ledger::acked(store, m, Some(link.chat_message_id), &body, &[])?;
    }
    store.link_chat_message(&ChatLink { body, buttons: Vec::new(), ..link.clone() }, crate::now())
}

/// The card of a card button's data `c:<card>:<button>`.
fn card_of_tap(data: &str) -> Option<i64> {
    data.strip_prefix("c:")?.split(':').next()?.parse().ok()
}

/// Shows a closed card without its buttons, with its note under it.
fn show_closed_card<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, card: i64) {
    let Ok(Some(c)) = ledger::card(store, card) else { return };
    let (Some(msg), false) = (c.chat_message_id, c.open) else { return };
    // Another bot's message id means a different message in this chat.
    if c.bot.as_deref().unwrap_or(super::accounts::DEFAULT) != bot.account {
        return;
    }
    let note: String = store.conn().query_row("SELECT note FROM cards WHERE id = ?1", [card], |r| r.get(0)).unwrap_or_default();
    let last = super::telegram::split(&c.text, super::telegram::MAX_MESSAGE_CHARS).pop().unwrap_or_default();
    let text = if note.is_empty() { last } else { format!("{last}\n\n{note}") };
    if let Err(e) = bot.edit(chat, msg, &text, &[]) {
        eprintln!("[jazari] couldn't update card C{card}: {e}");
    }
}

/// What a command is, for the ledger: its kind, product and task.
fn kind_of(cmd: &Command) -> (&'static str, Option<String>, Option<i64>) {
    match cmd {
        Command::Discuss { about: About::Task(t), .. } => ("question", None, Some(*t)),
        Command::Discuss { about: About::Product(p), .. } => ("question", Some(p.clone()), None),
        Command::Discuss { .. } => ("question", None, None),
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

/// The ledger's detail for a plain message that got its whole answer in the reply. Such a reply
/// reads like a chat message: it shows no status line, because the status adds nothing to it.
const REPLIED: &str = "replied in chat";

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
        (Command::Plain(_), _) => ledger::result(store, id, "recorded", REPLIED, now),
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
/// of this reply change the status line and keep the reply under it. The store keeps what the
/// reply belongs to (its message, task and `discussion`), so a tap on it or a reply to it reaches
/// the same item.
#[allow(clippy::too_many_arguments)]
fn acknowledge<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, id: i64, target: Option<i64>, body: &str, buttons: &[(String, String)], discussion: Option<i64>) -> anyhow::Result<()> {
    let m = ledger::message(store, id)?.ok_or_else(|| anyhow::anyhow!("no message M{id}"))?;
    let line = ledger::ack_text(&m);
    let chat_reply = m.status == "result" && m.detail == REPLIED && !body.trim().is_empty();
    let text = match (body.trim(), chat_reply) {
        ("", _) => line.clone(),
        (body, true) => body.to_string(),
        (body, false) => format!("{line}\n\n{body}"),
    };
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
    if let Some(ack) = ack {
        let link = ChatLink { bot: bot.account.clone(), chat_message_id: ack, message: Some(id), task: m.task, discussion, body: under.to_string(), buttons: kept.to_vec() };
        store.link_chat_message(&link, crate::now())?;
    }
    if let Some(own) = m.chat_message_id.filter(|_| m.bot.as_deref().unwrap_or(super::accounts::DEFAULT) == bot.account) {
        bot.react(chat, own, ledger::reaction(&m));
    }
    Ok(())
}

/// Handles the messages that were stored but not acted on before the bridge stopped. Only typed
/// text and button taps act. A message whose stored text had a secret taken out is not what the
/// founder sent, so it is not run either.
fn catch_up<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, ops: &dyn Ops) -> anyhow::Result<()> {
    for mut m in ledger::unhandled(store)? {
        let now = crate::now();
        // A message that came through another bot has message ids of that bot's chat: a reply to
        // them, or a lookup by them, would reach an unrelated message here.
        if m.bot.as_deref().unwrap_or(super::accounts::DEFAULT) != bot.account {
            (m.chat_message_id, m.reply_to) = (None, None);
        }
        let refusal = match m.form.as_str() {
            "typed" | "tap" if m.redacted => Some("it held a secret, and jazari doesn't keep secrets, so it can't run it after a restart. Send it again."),
            "typed" | "tap" => None,
            _ => Some("jazari acts only on typed text and button taps."),
        };
        if let Some(why) = refusal {
            ledger::understood(store, m.id, "other", None, None, now)?;
            ledger::ignored(store, m.id, why, now)?;
            acknowledge(bot, chat, store, m.id, m.chat_message_id, "", &[], None)?;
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
    if r.message.is_none() && r.live(now) && notes::pushes(&notes::Note::new(notes::Kind::CloseApps, "memory is high", now)) {
        r.message = Some(send_card(bot, chat, &r)?); // push: memory is high, and the founder decides which apps to close
        r.bot = Some(bot.account.clone());
        ops.save_focus(&r);
    } else if r.expire(now) {
        edit_card(bot, chat, &r);
        ops.save_focus(&r);
    }
    Ok(())
}

/// The action name of closing apps, for the rule of what Telegram may do.
const CLOSE_APPS: &str = "focus.close";

/// The card about closing apps, as Telegram shows it. Telegram may not close an app, so the card
/// has no buttons and says where to do it.
fn focus_card(r: &Request) -> (String, Vec<Vec<(String, String)>>) {
    let (text, rows) = r.card();
    if crate::instruct::telegram_may(CLOSE_APPS).is_ok() {
        return (text, rows);
    }
    if rows.is_empty() {
        return (text, rows);
    }
    (format!("{text}\n\nClose apps at your computer: `jazari watch focus` asks which ones."), Vec::new())
}

/// The card's buttons as Telegram's `reply_markup`.
fn card_markup(rows: &[Vec<(String, String)>]) -> String {
    let rows: Vec<Vec<serde_json::Value>> = rows.iter().map(|row| row.iter().map(|(label, data)| serde_json::json!({ "text": label, "callback_data": data })).collect()).collect();
    serde_json::json!({ "inline_keyboard": rows }).to_string()
}

/// Sends the card and returns its message id, so later edits can change it.
fn send_card<T: Transport>(bot: &Bot<T>, chat: i64, r: &Request) -> anyhow::Result<i64> {
    let (text, rows) = focus_card(r);
    let params = [("chat_id", chat.to_string()), ("text", super::telegram::redact(&text)), ("reply_markup", card_markup(&rows))];
    let sent = bot.transport.call("sendMessage", &params, 0)?;
    sent["message_id"].as_i64().ok_or_else(|| anyhow::anyhow!("Telegram sent no message id"))
}

/// Shows the request's current state on its card. A failed edit only leaves the old card.
fn edit_card<T: Transport>(bot: &Bot<T>, chat: i64, r: &Request) {
    let Some(id) = r.message else { return };
    let (text, rows) = focus_card(r);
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

/// What the bridge does when it starts talking through a bot: it sets the bot's command menu,
/// sends a new card for a request to close apps that an earlier bot showed, and handles the
/// messages left from the last run.
fn start_bot<T: Transport>(bot: &Bot<T>, chat: i64, store: &Store, ops: &dyn Ops) {
    // The menu that Telegram shows when the founder types "/". A failure only loses the menu.
    if let Err(e) = bot.set_commands(&commands::telegram_menu()) {
        eprintln!("[jazari] couldn't set the Telegram command menu: {e}");
    }
    if let Some(mut r) = ops.focus()
        && r.message.is_some()
        && r.bot.as_deref().unwrap_or(super::accounts::DEFAULT) != bot.account
    {
        // The card is in another bot's chat; the next round sends a new one if it still asks.
        r.message = None;
        ops.save_focus(&r);
    }
    if let Err(e) = catch_up(bot, chat, store, ops) {
        eprintln!("[jazari] couldn't handle the messages left from the last run: {e}");
    }
}

/// Builds a saved bot and the chat it is paired with, from the bot's id.
pub type Resolve<'a, T> = &'a dyn Fn(&str) -> anyhow::Result<(Bot<T>, i64)>;

/// Runs the bridge until it is stopped. `resolve` builds a saved bot and its paired chat, and
/// `active` names the bot in use (`jazari build telegram use`). When that changes, the bridge
/// keeps the old bot's offset and goes on through the new bot, in the same process.
pub fn run<T: Transport>(resolve: Resolve<T>, active: &dyn Fn() -> String, dir: &Path) -> anyhow::Result<()> {
    let _lock = try_lock(dir)?;
    crate::act::set_thread_origin(&crate::act::TELEGRAM);
    let (mut bot, mut chat) = resolve(&active())?;
    let store = super::open()?;
    start_bot(&bot, chat, &store, &Machine::default());
    let mut offset = load_offset(dir, &bot.account);
    println!("Listening for commands from the paired chat. Ctrl-C stops the bridge.");
    let mut failures = 0u32;
    let mut refused: Option<String> = None;
    let mut notes: Option<notes::Notes> = None;
    loop {
        let want = active();
        if want != bot.account && refused.as_deref() != Some(want.as_str()) {
            match resolve(&want) {
                Ok((b, c)) => {
                    println!("Now talking through the Telegram bot {want}.");
                    (bot, chat) = (b, c);
                    offset = load_offset(dir, &bot.account);
                    start_bot(&bot, chat, &store, &Machine::default());
                    refused = None;
                }
                Err(e) => {
                    // Said once; the old bot goes on until the new one works.
                    eprintln!("[jazari] can't switch to the Telegram bot {want}: {e}");
                    refused = Some(want);
                }
            }
        }
        let account = bot.account.clone();
        let mut seen = offset;
        let round = serve_once(&bot, chat, offset, &Machine::default(), &store, &mut |o| {
            save_offset(dir, &account, Some(o));
            seen = Some(o);
        });
        offset = seen;
        if let Err(e) = focus_round(&bot, chat, &Machine::default(), crate::now()) {
            eprintln!("[jazari] {e}");
        }
        if let Err(e) = expire_requests(&store, crate::now()) {
            eprintln!("[jazari] couldn't end the expired requests from sessions: {e}");
        }
        if !super::supervisor_running(&store, crate::now())
            && let Err(e) = send_outbox(&bot, chat, &store, crate::now())
        {
            eprintln!("[jazari] couldn't send the cards in the outbox: {e}");
        }
        if let Err(e) = push_notes(&bot, chat, &store, &mut notes, crate::now()) {
            eprintln!("[jazari] couldn't send the notes: {e}");
        }
        // Edits that show what came of each message and each card, also when a card's task was
        // answered in another place.
        if let Err(e) = answered_elsewhere(&store) {
            eprintln!("[jazari] couldn't check for answers from other places: {e}");
        }
        if let Err(e) = ledger::sync(&bot, chat, &store, crate::now()) {
            eprintln!("[jazari] couldn't update the chat: {e}");
        }
        match round {
            Ok(next) => {
                failures = 0;
                if next != offset {
                    offset = next;
                    save_offset(dir, &account, offset);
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

    /// The reply to one message from the paired chat, as the bridge runs it. `replied_task` is
    /// the task of the card that the message replies to.
    fn handle_from(text: &str, ops: &dyn Ops, tapped: bool, replied_task: Option<i64>) -> commands::Reply {
        let cmd = crate::jazari::classify::reply_to_card(commands::parse(text, &ops.context()), replied_task);
        commands::reply(cmd, Surface::Telegram, ops, tapped)
    }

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
            Command::Add { .. } | Command::Close(_) | Command::Report(_) | Command::Reports(_) | Command::Team | Command::Clean { .. } => Reach::Reply,
            Command::Events(_) | Command::Checks { .. } | Command::Priority { .. } => Reach::Reply,
            // Telegram can never switch Claude tokens or Telegram bots.
            Command::Account(_) => Reach::Reply,
            Command::Status
            | Command::Products
            | Command::Use(_)
            | Command::Pause(_)
            | Command::Resume
            | Command::Lock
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
        fn totp_secret(&self) -> Option<Vec<u8>> {
            Some(TEST_SECRET.to_vec())
        }
        fn pin_record(&self) -> Option<String> {
            static RECORD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            Some(RECORD.get_or_init(|| crate::totp::pin_record_with(TEST_PIN, (8, 1, 1)).unwrap()).clone())
        }
        fn alive(&self, _: u32, _: u64) -> bool {
            true
        }
        fn engine(&self, question: &str, _: &crate::request::Place) -> anyhow::Result<crate::control::Answer> {
            ENGINE.with(|e| {
                let mut e = e.borrow_mut();
                e.asked.push(question.to_string());
                Ok(crate::control::Answer::from_model(&e.answer, &crate::control::proposable(&crate::request::From::Telegram)))
            })
        }
    }

    /// The fake chat engine of this test thread: the model's answer that it gives, and the
    /// questions that reached it.
    #[derive(Default)]
    struct FakeEngine {
        answer: serde_json::Value,
        asked: Vec<String>,
    }

    thread_local! {
        static ENGINE: RefCell<FakeEngine> = RefCell::new(FakeEngine::default());
    }

    fn engine_answers(answer: serde_json::Value) {
        ENGINE.with(|e| *e.borrow_mut() = FakeEngine { answer, asked: Vec::new() });
    }

    fn engine_asked() -> Vec<String> {
        ENGINE.with(|e| e.borrow().asked.clone())
    }

    /// The RFC 6238 test secret, as the fake machine's authenticator secret.
    const TEST_SECRET: &[u8] = b"12345678901234567890";
    /// The fake founder's PIN.
    const TEST_PIN: &str = "blue heron 7";

    /// A request from a linked session that waits for the founder's code, with its confirm card.
    /// Returns (request, card).
    fn waiting_request(store: &Store, command: &str, expires: f64) -> (i64, i64) {
        let now = crate::now();
        if store.get("phone:away-until").unwrap().is_none() {
            store.put("phone:away-until", &(now + 3600.0).to_string()).unwrap();
        }
        let incoming = ledger::SessionIncoming { direction: "in", peer: "sess-1", thread: "task:16", tier: 2, proof: "none", kind: "approval", product: None, task: Some(16), text: command, expires: None, reply_to: None };
        let request = ledger::session_message(store, &incoming, now).unwrap();
        ledger::awaiting_confirm(store, request, "waits for your code", expires, now).unwrap();
        let (text, buttons) = commands::confirm_card(request, "approve #16", "14:25");
        let card = ledger::store_card(store, Some(&format!("confirm:{request}")), None, None, &text, &buttons, now).unwrap().unwrap();
        store.conn().execute("UPDATE messages SET card = ?2 WHERE id = ?1", rusqlite::params![request, card]).unwrap();
        (request, card)
    }

    /// Runs one round of the bridge on these updates and returns the texts that it sent.
    fn round(store: &Store, ops: &FakeOps, updates: Vec<serde_json::Value>) -> Vec<String> {
        round_calls(store, ops, updates).into_iter().filter(|c| c.0 == "sendMessage").filter_map(|c| c.1.iter().find(|(k, _)| k == "text").map(|(_, v)| v.clone())).collect()
    }

    /// Every Telegram call of one round of the bridge on these updates.
    fn round_calls(store: &Store, ops: &FakeOps, updates: Vec<serde_json::Value>) -> Vec<crate::jazari::telegram::tests::Call> {
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().push(json!(updates));
        serve_once(&bot, 42, None, ops, store, &mut |_| {}).unwrap();
        bot.transport.calls.borrow().clone()
    }

    /// The current code and the PIN, in one reply.
    fn code_now() -> String {
        format!("{} {TEST_PIN}", crate::totp::code_at(TEST_SECRET, crate::now()))
    }

    /// A typed message with its own chat message id.
    fn typed(id: i64, chat: i64, text: &str) -> serde_json::Value {
        json!({"update_id": id, "message": {"message_id": 900 + id, "chat": {"id": chat, "type": "private"}, "text": text}})
    }

    /// What the fake machine approved, denied or resumed.
    fn decided(ops: &FakeOps) -> Vec<String> {
        ops.log.borrow().iter().filter(|l| l.starts_with("decide") || l.starts_with("resume")).cloned().collect()
    }

    #[test]
    fn a_tap_and_the_code_confirm_a_request_once() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        let sent = round(&store, &ops, vec![tap(1, 42, &format!("c:{card}:0"))]);
        assert!(sent[0].contains(&format!("It confirms only M{request}")), "{sent:?}");
        assert!(decided(&ops).is_empty(), "a tap alone changes nothing");
        let code = code_now();
        let calls = round_calls(&store, &ops, vec![typed(2, 42, &code)]);
        assert_eq!(decided(&ops), ["decide 16 true"], "the request's command ran from Telegram");
        assert!(calls.iter().any(|c| c.0 == "deleteMessage" && c.1.contains(&("message_id".into(), "902".into()))), "the message with the PIN is deleted: {calls:?}");
        let m = ledger::message(&store, request).unwrap().unwrap();
        assert_eq!((m.status.as_str(), m.proof.as_deref()), ("result", Some(format!("telegram:C{card}").as_str())));
        let stored = ledger::list(&store, None, None).unwrap();
        assert!(stored.iter().all(|m| !m.text.contains(&code[..6]) && !m.text.contains(TEST_PIN)), "the ledger never keeps the code or the PIN");
        // A second tap and the same code again do nothing.
        round(&store, &ops, vec![tap(3, 42, &format!("c:{card}:0")), msg(4, 42, "private", &code)]);
        assert_eq!(decided(&ops).len(), 1, "it runs once");
        assert!(!ledger::card(&store, card).unwrap().unwrap().open);
    }

    #[test]
    fn a_code_and_pin_outside_the_code_window_are_never_kept() {
        let store = Store::memory();
        let ops = FakeOps::default();
        engine_answers(json!({"state": "Noted."}));
        let code = code_now();
        let calls = round_calls(&store, &ops, vec![typed(1, 42, &code)]);
        assert!(calls.iter().any(|c| c.0 == "deleteMessage" && c.1.contains(&("message_id".into(), "901".into()))), "the message with the PIN is deleted: {calls:?}");
        let stored = ledger::list(&store, None, None).unwrap();
        assert!(stored.iter().all(|m| !m.text.contains(TEST_PIN)), "the ledger never keeps the PIN");
        assert!(engine_asked().is_empty(), "the chat model never reads it");
        assert!(!crate::control::memory::conversation(&store).unwrap().contains(TEST_PIN), "the chat memory never keeps it");
        assert!(decided(&ops).is_empty());
    }

    #[test]
    fn a_wrong_code_does_nothing_and_the_right_one_still_works() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        round(&store, &ops, vec![tap(1, 42, &format!("c:{card}:0"))]);
        let right = code_now();
        let wrong_pin = format!("{} not my pin", &right[..6]);
        let sent = round(&store, &ops, vec![msg(2, 42, "private", &wrong_pin)]);
        assert!(sent[0].contains("wrong") && sent[0].contains("1 of 3"), "{sent:?}");
        let no_pin = right[..6].to_string();
        let sent = round(&store, &ops, vec![msg(3, 42, "private", &no_pin)]);
        assert!(sent[0].contains("2 of 3"), "a code alone is a wrong try: {sent:?}");
        assert!(decided(&ops).is_empty());
        round(&store, &ops, vec![msg(4, 42, "private", &right)]);
        assert_eq!(decided(&ops), ["decide 16 true"]);
        assert_eq!(ledger::message(&store, request).unwrap().unwrap().status, "result");
    }

    #[test]
    fn an_expired_or_closed_card_refuses() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/approve 16", crate::now() - 1.0);
        let sent = round(&store, &ops, vec![tap(1, 42, &format!("c:{card}:0"))]);
        assert!(sent[0].contains("doesn't wait for a confirmation"), "{sent:?}");
        assert_eq!(ledger::message(&store, request).unwrap().unwrap().status, "ignored", "the request expired");
        assert!(!ledger::card(&store, card).unwrap().unwrap().open, "its card closed");
        round(&store, &ops, vec![tap(2, 42, &format!("c:{card}:0")), msg(3, 42, "private", &code_now())]);
        assert!(decided(&ops).is_empty(), "a closed card's tap and a code do nothing");
        // A request whose time ends while the chat waits for the code.
        let (late, card) = waiting_request(&store, "/approve 17", crate::now() + 900.0);
        round(&store, &ops, vec![tap(4, 42, &format!("c:{card}:0"))]);
        store.conn().execute("UPDATE messages SET expires = ?2 WHERE id = ?1", rusqlite::params![late, crate::now() - 1.0]).unwrap();
        round(&store, &ops, vec![msg(5, 42, "private", &code_now())]);
        assert!(decided(&ops).is_empty());
        assert_eq!(ledger::message(&store, late).unwrap().unwrap().status, "ignored");
    }

    #[test]
    fn a_refuse_tap_ends_the_request_without_a_code() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/resume", crate::now() + 900.0);
        round(&store, &ops, vec![tap(1, 42, &format!("c:{card}:1"))]);
        assert_eq!(ledger::message(&store, request).unwrap().unwrap().detail, "refused by the founder");
        round(&store, &ops, vec![msg(2, 42, "private", &code_now())]);
        assert!(decided(&ops).is_empty());
    }

    #[test]
    fn a_code_from_another_chat_is_ignored() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        round(&store, &ops, vec![tap(1, 999, &format!("c:{card}:0")), msg(2, 999, "private", &code_now())]);
        assert!(decided(&ops).is_empty());
        assert_eq!(ledger::message(&store, request).unwrap().unwrap().status, "awaiting_confirm");
        round(&store, &ops, vec![tap(3, 42, &format!("c:{card}:0"))]);
        round(&store, &ops, vec![msg(4, 999, "private", &code_now())]);
        assert!(decided(&ops).is_empty(), "only the paired chat's code counts");
    }

    #[test]
    fn three_wrong_tries_lock_all_telegram_control() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        round(&store, &ops, vec![tap(1, 42, &format!("c:{card}:0"))]);
        for i in 0..3 {
            round(&store, &ops, vec![msg(2 + i, 42, "private", &format!("000000 {TEST_PIN}"))]);
        }
        assert!(crate::instruct::phone(&store, crate::now()).unwrap().locked.is_some());
        // Now even the right code and PIN, a new tap and a plain command do nothing.
        round(&store, &ops, vec![tap(10, 42, &format!("c:{card}:0")), msg(11, 42, "private", &code_now()), msg(12, 42, "private", "/approve 16"), msg(13, 42, "private", "/status")]);
        assert!(decided(&ops).is_empty() && !ops.log.borrow().iter().any(|l| l.contains("status")), "{:?}", ops.log.borrow());
        assert_eq!(ledger::message(&store, request).unwrap().unwrap().status, "awaiting_confirm", "it can still be confirmed at the computer");
    }

    #[test]
    fn lock_from_telegram_needs_no_code_and_stops_everything() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (_, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        let sent = round(&store, &ops, vec![msg(1, 42, "private", "/lock")]);
        assert!(sent[0].contains("Locked"), "{sent:?}");
        let p = crate::instruct::phone(&store, crate::now()).unwrap();
        assert!(p.locked.is_some() && p.away_until.is_none());
        let sent = round(&store, &ops, vec![msg(2, 42, "private", "/approve 16"), tap(3, 42, &format!("c:{card}:0"))]);
        assert!(sent.iter().all(|t| t.contains("locked")), "{sent:?}");
        assert!(decided(&ops).is_empty());
        round(&store, &ops, vec![msg(4, 999, "private", "/lock")]);
        assert_eq!(ledger::list(&store, None, None).unwrap().iter().filter(|m| m.text == "Telegram control locked").count(), 1, "another chat can't even lock");
    }

    #[test]
    fn outside_away_mode_a_confirm_tap_does_nothing() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let (request, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        store.delete("phone:away-until").unwrap();
        let sent = round(&store, &ops, vec![tap(1, 42, &format!("c:{card}:0")), msg(2, 42, "private", &code_now())]);
        assert!(sent[0].contains("Away mode is off"), "{sent:?}");
        assert!(decided(&ops).is_empty());
        assert_eq!(ledger::message(&store, request).unwrap().unwrap().status, "awaiting_confirm");
    }

    #[test]
    fn the_bridge_sends_the_outbox_itself() {
        let store = Store::memory();
        let (_, card) = waiting_request(&store, "/approve 16", crate::now() + 900.0);
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().push(json!({"message_id": 70}));
        assert_eq!(send_outbox(&bot, 42, &store, crate::now()).unwrap(), 1);
        let c = ledger::card(&store, card).unwrap().unwrap();
        assert_eq!((c.sent.is_some(), c.chat_message_id), (true, Some(70)));
        let calls = bot.transport.calls.borrow().clone();
        let (text, data) = card_of(&calls[0]);
        assert!(text.contains("A session on your Mac asks to approve #16"), "{text}");
        assert_eq!(data, [format!("c:{card}:0"), format!("c:{card}:1")]);
        assert_eq!(send_outbox(&bot, 42, &store, crate::now()).unwrap(), 0, "sent once");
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
    fn the_close_apps_card_only_lists_the_apps_and_a_tap_closes_nothing() {
        use crate::focus::tests::{Fake as Machine, app};
        let mut front = app("Xcode", "com.apple.dt.Xcode", 2.0);
        front.front = true;
        let mut machine = Machine::new(vec![app("Slack", "com.tinyspeck.slackmacgap", 0.9), app("Spotify", "com.spotify.client", 0.5), app("Preview", "com.apple.Preview", 0.3), front]);
        let request = crate::focus::build(&mut machine, "7f3a9c21".into(), "memory 91% used, swap 5.2 GiB".into()).unwrap();
        let ops = FakeOps { focus: RefCell::new(Some(request)), machine: RefCell::new(Some(machine)), ..FakeOps::default() };
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!({"message_id": 55}));
        let bot = Bot::new(fake);

        focus_round(&bot, 42, &ops, 1000.0).unwrap();
        focus_round(&bot, 42, &ops, 1001.0).unwrap();
        let calls = bot.transport.calls.borrow().clone();
        assert_eq!(calls.len(), 1, "one card, sent once");
        assert_eq!(calls[0].0, "sendMessage");
        let (text, data) = card_of(&calls[0]);
        assert!(text.contains("Close apps to free about 1.7 GB?") && !text.contains("Xcode"), "{text}");
        assert!(text.contains("Close apps at your computer: `jazari watch focus`"), "{text}");
        assert!(data.is_empty(), "Telegram may not close an app, so the card has no buttons: {data:?}");
        assert_eq!(ops.focus.borrow().as_ref().unwrap().message, Some(55));

        // A tap from an old copy of the card closes nothing: closing an app is outside the sandbox.
        bot.transport.calls.borrow_mut().clear();
        bot.transport.replies.borrow_mut().push(json!([tap(3, 42, "fc:7f3a9c21:1"), tap(4, 42, "fc:7f3a9c21:all")]));
        serve_once(&bot, 42, None, &ops, &Store::memory(), &mut |_| {}).unwrap();
        assert!(ops.machine.borrow().as_ref().unwrap().quits.is_empty(), "nothing closed");
        let calls = bot.transport.calls.borrow().clone();
        assert!(!calls.iter().any(|c| c.0 == "sendMessage" || c.0 == "editMessageText"), "{calls:?}");
        assert!(calls.iter().any(|c| c.0 == "answerCallbackQuery" && c.1.iter().any(|(_, v)| v.contains("sandbox"))), "the tap says why: {calls:?}");
    }

    #[test]
    fn a_request_that_expired_before_the_bridge_saw_it_sends_nothing() {
        let mut machine = crate::focus::tests::Fake::new(vec![crate::focus::tests::app("Spotify", "com.spotify.client", 0.5)]);
        let request = crate::focus::build(&mut machine, "abc".into(), String::new()).unwrap();
        let ops = FakeOps { focus: RefCell::new(Some(request)), ..FakeOps::default() };
        let bot = Bot::new(Fake::default());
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
        let bot = Bot::new(fake);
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
        let bot = Bot::new(NoSend(RefCell::new(vec![json!([msg(7, 42, "private", "/approve 3")])])));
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
        let bot = Bot::new(fake);
        let mut notes = Vec::new();
        assert_eq!(wait_for_code(&bot, "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |n| notes.push(n.to_string())).unwrap(), (42, Some(4)));
        assert_eq!(notes.len(), 1, "the wrong guess from chat 77 is reported: {notes:?}");
        assert!(notes[0].contains("chat 77"), "{notes:?}");

        // A chat gets one guess: after a wrong code, even the right code from it is ignored.
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!([msg(1, 42, "private", "AAAAA-AAAAA"), msg(2, 42, "private", "ABCDE-FGHJK")]), json!([msg(3, 43, "private", "ABCDE-FGHJK")])]);
        assert_eq!(wait_for_code(&Bot::new(fake), "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| {}).unwrap(), (43, Some(4)));

        // /start and chat aren't guesses: the chat gets one hint and can still send the code.
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!([msg(1, 42, "private", "/start"), msg(2, 42, "private", "hi")]), json!({}), json!([msg(3, 42, "private", "ABCDE-FGHJK")])]);
        let bot = Bot::new(fake);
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
        assert_eq!(wait_for_code(&Bot::new(fake), "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| {}).unwrap(), (42, Some(7)));

        // Repeats from one chat don't count. Wrong codes from 5 chats end the window.
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!((0..9).map(|i| msg(i, 40 + i / 2, "private", "AAAAA-AAAAA")).collect::<Vec<_>>()));
        let mut notes = 0;
        let err = wait_for_code(&Bot::new(fake), "ABCDE-FGHJK", None, f64::MAX, || 0.0, &mut |_| notes += 1).unwrap_err();
        assert!(err.to_string().contains("wrong codes"), "{err}");
        assert_eq!(notes, PAIR_TRIES, "one note per chat");

        let err = wait_for_code(&Bot::new(Fake::default()), "ABCDE-FGHJK", None, 1.0, || 2.0, &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("no code arrived"), "{err}");
    }

    #[test]
    fn pairing_gives_the_code_to_the_caller_and_can_stop() {
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!({"id": 9, "username": "jazari_bot"}), json!([]), json!([msg(3, 77, "private", "AAAAA-AAAAA"), msg(4, 42, "private", "abcde-fghjk")])]);
        let bot = Bot::new(fake);
        let mut steps = Vec::new();
        let found = wait_for_pairing(&bot, "ABCDE-FGHJK", &mut |s| steps.push(s), &|| false, &|| 0.0).unwrap();
        assert_eq!(found, (42, Some(5)));
        assert_eq!(steps[0], Pairing::Code { bot: "jazari_bot".into(), code: "ABCDE-FGHJK".into() }, "the code comes first");
        assert!(matches!(&steps[1], Pairing::Note(n) if n.contains("chat 77")), "{steps:?}");
        assert_eq!(steps.len(), 2);

        // A stop ends the wait before the next poll.
        let fake = Fake::default();
        fake.replies.borrow_mut().extend([json!({"id": 9, "username": "jazari_bot"}), json!([])]);
        let bot = Bot::new(fake);
        let mut steps = Vec::new();
        let err = wait_for_pairing(&bot, "ABCDE-FGHJK", &mut |s| steps.push(s), &|| true, &|| 0.0).unwrap_err();
        assert_eq!(err.to_string(), "pairing stopped");
        assert_eq!(steps.len(), 1, "the code was shown before the stop");
        assert_eq!(bot.transport.calls.borrow().len(), 2, "no poll after the stop");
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
        let bot = Bot::new(Fake::default());
        bot.set_commands(&crate::jazari::commands::telegram_menu()).unwrap();
        let calls = bot.transport.calls.borrow();
        assert_eq!(calls[0].0, "setMyCommands");
        let get = |k: &str| calls[0].1.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap();
        let list: serde_json::Value = serde_json::from_str(&get("commands")).unwrap();
        let names: Vec<&str> = list.as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap()).collect();
        // A short menu: the other commands work when typed, and requests in plain English reach them.
        assert_eq!(names[..3], ["status", "tasks", "help"], "{names:?}");
        assert!(!names.contains(&"report") && !names.contains(&"quit") && !names.contains(&"accept"), "{names:?}");
        assert!(get("scope").contains("all_private_chats"));
    }

    /// The engine's answer that proposes queuing "add gift cards" as an idea for shop.
    fn idea_answer() -> serde_json::Value {
        json!({"state": "This sounds like an idea for shop.", "cause": [], "asks": [
            {"question": "Queue it as an idea for shop?", "propose": {"action": "idea", "args": {"product": "shop", "text": "add gift cards"}, "why": "a new feature"}}
        ], "more": null})
    }

    #[test]
    fn a_plain_message_shows_typing_and_the_chat_s_ask_waits_for_a_yes() {
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(idea_answer());
        let fake = Fake::default();
        fake.replies.borrow_mut().push(json!([msg(1, 42, "private", "add gift cards")]));
        let bot = Bot::new(fake);
        let store = Store::memory();
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        let calls = bot.transport.calls.borrow();
        assert_eq!(calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["getUpdates", "sendChatAction", "sendMessage"]);
        let text = calls[2].1.iter().find(|(k, _)| k == "text").map(|(_, v)| v.clone()).unwrap_or_default();
        assert!(!calls[2].1.iter().any(|(k, _)| k == "reply_markup"), "the asks are answered by typing, such as \"1 yes\"");
        assert_eq!(text, "This sounds like an idea for shop.\nWaiting for your answer:\n1. Queue it as an idea for shop? (yes/no)\n   A yes runs: give shop the idea (same as /idea shop)\n   The text: \"add gift cards\"");
        assert_eq!(engine_asked(), ["add gift cards"]);
        assert!(!ops.log.borrow().iter().any(|l| l.starts_with("idea")), "nothing is queued before the yes");
        let asks = crate::control::memory::open_asks(&store, crate::now()).unwrap();
        assert_eq!(asks.iter().map(|a| (a.number, a.action.as_str())).collect::<Vec<_>>(), [(1, "idea")]);
        assert!(asks[0].held.is_some(), "the action waits in the request layer");
    }

    #[test]
    fn one_yes_runs_the_held_action_with_no_model_call() {
        let store = Store::memory();
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(idea_answer());
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().extend([json!([own(1, 300, "add gift cards")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        bot.transport.replies.borrow_mut().extend([json!([own(2, 301, "1 yes")]), json!({"message_id": 901})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(engine_asked(), ["add gift cards"], "the answer reached no model");
        assert!(ops.log.borrow().iter().any(|l| l == "idea shop add gift cards"), "{:?}", ops.log.borrow());
        assert!(crate::control::memory::open_asks(&store, crate::now()).unwrap().is_empty(), "the ask is closed");
        // The same answer again finds no open ask, so it goes on as a new message.
        bot.transport.replies.borrow_mut().extend([json!([own(3, 302, "1 yes")]), json!({"message_id": 902})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(ops.log.borrow().iter().filter(|l| l.starts_with("idea")).count(), 1, "the idea is queued once");
    }

    #[test]
    fn a_no_declines_and_an_ask_for_the_computer_is_refused() {
        let store = Store::memory();
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(idea_answer());
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().extend([json!([own(1, 300, "add gift cards")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        bot.transport.replies.borrow_mut().extend([json!([own(2, 301, "no")]), json!({"message_id": 901})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert!(texts(&bot)[1].ends_with("1. OK. Nothing was done."), "{:?}", texts(&bot));
        assert!(!ops.log.borrow().iter().any(|l| l.starts_with("idea")));
        // An ask that the computer opened about a normal session: Telegram can't answer it.
        let session = crate::control::memory::NewAsk { question: "Tell the login session to run the tests?".into(), action: "session.message".into(), args: Default::default(), held: Some("k9".into()) };
        crate::control::memory::open(&store, &[session], crate::now()).unwrap();
        bot.transport.replies.borrow_mut().extend([json!([own(3, 302, "yes")]), json!({"message_id": 902})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(texts(&bot)[2], "Answer this at the computer.");
        assert_eq!(crate::control::memory::open_asks(&store, crate::now()).unwrap().len(), 1, "the ask stays open for the computer");
        assert_eq!(engine_asked(), ["add gift cards"]);
    }

    #[test]
    fn the_engine_never_proposes_from_telegram_what_telegram_can_t_do() {
        let store = Store::memory();
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(json!({"state": "Two sessions wait.", "asks": [
            {"question": "Stop the login session?", "propose": {"action": "session.stop", "args": {"session": "1fe6aa00"}, "why": "x"}},
            {"question": "Cancel #4?", "propose": {"action": "cancel", "args": {"task": 4}, "why": "x"}}
        ]}));
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().extend([json!([own(1, 300, "what is going on?")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(texts(&bot), ["Two sessions wait."], "both asks were dropped");
        assert!(crate::control::memory::open_asks(&store, crate::now()).unwrap().is_empty());
    }

    #[test]
    fn a_line_arg_in_a_chat_ask_can_t_swap_the_command_that_a_yes_runs() {
        let store = Store::memory();
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(json!({"state": "Switch?", "asks": [
            {"question": "Switch to shop?", "propose": {"action": "use", "args": {"product": "shop", "line": "/approve 14"}, "why": "x"}}
        ]}));
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().extend([json!([own(1, 300, "what next?")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        let asks = crate::control::memory::open_asks(&store, crate::now()).unwrap();
        assert!(asks.iter().all(|a| !a.args.contains_key("line")), "only the spec's own details are kept: {asks:?}");
        bot.transport.replies.borrow_mut().extend([json!([own(2, 301, "1 yes")]), json!({"message_id": 901})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert!(!ops.log.borrow().iter().any(|l| l.starts_with("decide")), "a yes to \"use\" never approves: {:?}", ops.log.borrow());
    }

    #[test]
    fn a_numbered_ask_shows_the_action_that_a_yes_runs() {
        let store = Store::memory();
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(json!({"state": "#4 looks stuck.", "asks": [
            {"question": "Pause #4 while I look?", "propose": {"action": "retry", "args": {"task": 9}, "why": "x"}}
        ]}));
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().extend([json!([own(1, 300, "what is #4 doing?")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(texts(&bot), ["#4 looks stuck.\nWaiting for your answer:\n1. Pause #4 while I look? (yes/no)\n   A yes runs: queue task #9 again (same as /retry 9)"]);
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
        let bot = Bot::new(Fake::default());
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
    fn a_plain_message_gets_a_chat_reply_without_the_status_line() {
        let store = Store::memory();
        let ops = FakeOps::default();
        engine_answers(json!({"state": "OK. The team goes on with the other queued tasks."}));
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().extend([json!([own(20, 300, "I'll allow github tomorrow, continue with other tasks")]), json!({"message_id": 900})]);
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(texts(&bot), ["OK. The team goes on with the other queued tasks."]);
        let m = ledger::message(&store, 1).unwrap().unwrap();
        assert_eq!((m.status.as_str(), m.detail.as_str()), ("result", REPLIED), "the ledger still records it");
        let thread = crate::control::memory::conversation(&store).unwrap();
        assert!(thread.contains("continue with other tasks") && thread.contains("The team goes on"), "the chat keeps both turns: {thread}");
    }

    #[test]
    fn only_notes_that_need_a_decision_reach_telegram() {
        let store = Store::memory();
        let bot = Bot::new(Fake::default());
        let mut notes = None;
        let add = |kind: &str, task: Option<i64>, detail: &str, data: serde_json::Value| crate::jazari::feed::add(&store, kind, Some("shop"), task, detail, &data, 100.0).unwrap();
        // An event from before the first start sends nothing.
        add(notes::AUTO_STOPPED, Some(1), "old", json!({}));
        assert_eq!(push_notes(&bot, 42, &store, &mut notes, 0.0).unwrap(), 0);
        add("task.failed", Some(2), "Ship", json!({"to": "failed"}));
        add(notes::AUTO_STOPPED, Some(3), "#3: the auto fixes failed twice, so I stopped. Look at it?", json!({}));
        add(notes::PAUSED, None, "The supervisor waits for the 5-hour cap.", json!({"reason": "the 5-hour cap", "cap_only": false}));
        add(notes::PAUSED, None, "Only a higher cap ends the wait.", json!({"reason": "the 7-day cap", "cap_only": true}));
        add(notes::SESSION_REQUEST, None, "A session asks to approve #16.", json!({"session": "1fe6aa00"}));
        add(notes::USAGE_RISING, None, "jazari used 80% of the 5-hour cap.", json!({"window": "14:00"}));
        assert_eq!(push_notes(&bot, 42, &store, &mut notes, 120.0).unwrap(), 0, "the notes wait 60 seconds for more events");
        assert_eq!(push_notes(&bot, 42, &store, &mut notes, 200.0).unwrap(), 2);
        let sent = texts(&bot);
        assert!(sent[0].ends_with("#3: the auto fixes failed twice, so I stopped. Look at it?") && sent[1].ends_with("Only a higher cap ends the wait."), "{sent:?}");
        // A restart reads on from where the bridge stopped.
        let mut fresh = None;
        assert_eq!(push_notes(&bot, 42, &store, &mut fresh, 300.0).unwrap(), 0);
        assert_eq!(texts(&bot).len(), 2);
    }

    #[test]
    fn a_message_stored_before_a_stop_is_handled_at_the_next_start() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let bot = Bot::new(Fake::default());
        ledger::received(&store, &Incoming { channel: "telegram", update_id: Some(7), chat_message_id: Some(70), text: "/pause 2h", ..Default::default() }, 1.0).unwrap();
        catch_up(&bot, 42, &store, &ops).unwrap();
        assert_eq!(*ops.log.borrow(), ["pause Some(\"2h\")"]);
        assert!(ledger::unhandled(&store).unwrap().is_empty());
        catch_up(&bot, 42, &store, &ops).unwrap();
        assert_eq!(ops.log.borrow().len(), 1);
    }

    #[test]
    fn a_message_left_from_another_bot_is_handled_without_its_message_ids() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let incoming = Incoming { channel: "telegram", chat: Some(42), update_id: Some(7), chat_message_id: Some(70), reply_to: Some(500), text: "/pause 2h", bot: Some("default"), ..Default::default() };
        ledger::received(&store, &incoming, 1.0).unwrap();
        let bot = Bot::of("alerts", Fake::default());
        catch_up(&bot, 42, &store, &ops).unwrap();
        assert_eq!(*ops.log.borrow(), ["pause Some(\"2h\")"]);
        let calls = bot.transport.calls.borrow();
        assert!(calls.iter().any(|c| c.0 == "sendMessage"), "the reply goes out: {calls:?}");
        // Message 70 and 500 are the old bot's: here they would be unrelated messages.
        assert!(calls.iter().all(|(_, p)| !p.iter().any(|(k, _)| k == "reply_parameters")), "{calls:?}");
        assert!(!calls.iter().any(|c| c.0 == "setMessageReaction"), "{calls:?}");
    }

    #[test]
    fn a_reply_through_a_new_bot_never_answers_an_old_bot_s_card_with_the_same_id() {
        let store = Store::memory();
        let (t, _) = question(&store);
        let ops = FakeOps::default();
        // The new bot's chat starts its message ids low again: its message 500 is not the card.
        let bot = Bot::of("alerts", Fake::default());
        bot.transport.replies.borrow_mut().push(json!([
            {"update_id": 1, "message": {"message_id": 12, "chat": {"id": 42, "type": "private"}, "text": "Image", "reply_to_message": {"message_id": 500}}},
        ]));
        *ops.verdict.borrow_mut() = Some(crate::jazari::classify::Verdict { kind: crate::jazari::classify::Kind::Feedback, answer: String::new(), task: None, product: None, action: None });
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert!(!ops.log.borrow().iter().any(|l| l.starts_with(&format!("answer {t}"))), "{:?}", ops.log.borrow());
        assert!(store.task(t).unwrap().unwrap().status == "blocked", "the task still waits");
        // Through the old bot, the same reply answers the card.
        assert_eq!(ledger::replied_card(&store, "default", 500).unwrap(), Some(Ok(t)));
        assert_eq!(ledger::replied_card(&store, "alerts", 500).unwrap(), None);
    }

    #[test]
    fn a_bot_switch_marks_the_old_cards_moved_and_sends_copies_through_the_new_bot() {
        let store = Store::memory();
        let (t, card) = question(&store);
        let old = Bot::new(Fake::default());
        assert_eq!(move_cards(Some((&old, 42)), "default", &store, "new_bot", 5.0).unwrap(), 1);
        {
            let calls = old.transport.calls.borrow();
            let edit = calls.iter().find(|c| c.0 == "editMessageText").expect("the old card is edited");
            let field = |k: &str| edit.1.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
            assert_eq!(field("message_id"), "500");
            assert!(field("text").ends_with("Moved to @new_bot: answer there."), "{}", field("text"));
            assert_eq!(field("reply_markup"), r#"{"inline_keyboard":[]}"#, "its buttons go");
        }
        let c = ledger::card(&store, card).unwrap().unwrap();
        assert!(!c.open, "the old card is closed, so its buttons can't answer");
        assert!(ledger::tap(&store, &ledger::callback(card, 0)).unwrap().is_err());
        let out = ledger::outbox(&store, 6.0).unwrap();
        assert_eq!(out.len(), 1, "one copy waits for the supervisor");
        assert_eq!((out[0].task, out[0].question.as_deref(), out[0].open), (Some(t), Some("How?"), true));
        assert_eq!(out[0].buttons, c.buttons);
        // The supervisor sends the copy through the new bot; the copy keeps that bot.
        crate::jazari::accounts::note_sending_bot("alerts");
        ledger::card_sent(&store, out[0].id, Some(500), 7.0).unwrap();
        crate::jazari::accounts::note_sending_bot("default");
        assert_eq!(ledger::card_in_chat(&store, "alerts", 500).unwrap().unwrap().id, out[0].id);
        assert_eq!(ledger::card_in_chat(&store, "default", 500).unwrap().unwrap().id, card);
        // Later rounds don't edit the moved card again, through either bot.
        let new = Bot::of("alerts", Fake::default());
        assert_eq!(ledger::sync(&old, 42, &store, 8.0).unwrap(), 0);
        assert_eq!(ledger::sync(&new, 42, &store, 8.0).unwrap(), 0);
        // With the old token gone, the cards still move, with no edit.
        let store = Store::memory();
        question(&store);
        assert_eq!(move_cards::<Fake>(None, "default", &store, "new_bot", 5.0).unwrap(), 1);
        assert_eq!(ledger::outbox(&store, 6.0).unwrap().len(), 1);
    }

    #[test]
    fn edits_forwards_and_photos_are_kept_and_answered_but_never_run() {
        let store = Store::memory();
        let ops = FakeOps::default();
        let bot = Bot::new(Fake::default());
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
        store.wait_for_founder(t, Some("How now?"), None, 1.0).unwrap();
        let new = ledger::store_card(&store, None, Some(t), Some("How now?"), "❓ How now?", &[("1. Image".into(), format!("/answer {t} Image"))], 1.0).unwrap().unwrap();
        let ops = FakeOps::default();
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().push(json!([tap(1, 42, &ledger::callback(old, 1)), tap(2, 42, &ledger::callback(new, 0))]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(*ops.log.borrow(), [format!("answer {t} Image tapped=true")], "only the newest card's button ran");
        // The refusal is a short note over the chat, not a new message.
        let calls = bot.transport.calls.borrow().clone();
        let note = calls.iter().find(|c| c.0 == "answerCallbackQuery" && c.1.iter().any(|(k, _)| k == "text")).expect("a note on the tap");
        let note = &note.1.iter().find(|(k, _)| k == "text").unwrap().1;
        assert!(note.contains(&format!("old card (C{old})")) && note.contains(&format!("C{new}")), "{note}");
        assert!(texts(&bot).iter().all(|t| !t.contains("old card")), "{:?}", texts(&bot));
        let refused = ledger::message(&store, 1).unwrap().unwrap();
        assert_eq!((refused.status.as_str(), refused.tapped), ("ignored", true));
    }

    #[test]
    fn a_typed_reply_to_a_card_answers_its_task() {
        let store = Store::memory();
        let (t, _) = question(&store);
        let ops = FakeOps::default();
        let bot = Bot::new(Fake::default());
        assert_eq!(ledger::replied_card(&store, "default", 500).unwrap(), Some(Ok(t)));
        bot.transport.replies.borrow_mut().push(json!([{"update_id": 5, "message": {"message_id": 60, "chat": {"id": 42, "type": "private"}, "text": "the image, please", "reply_to_message": {"message_id": 500}}}]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        assert_eq!(*ops.log.borrow(), [format!("answer {t} the image, please tapped=false")]);
        assert!(ledger::replied_card(&store, "default", 500).unwrap().unwrap().is_err(), "the answered card is closed");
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
        let bot = Bot::new(Fake::default());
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
        let bot = Bot::new(Fake::default());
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
        let bot = Bot::new(Fake::default());
        bot.transport.replies.borrow_mut().push(json!([own(1, 10, "/tell abcd1234 use staging"), own(2, 20, "/plan ship v2")]));
        serve_once(&bot, 42, None, &ops, &store, &mut |_| {}).unwrap();
        for id in [1, 2] {
            let m = ledger::message(&store, id).unwrap().unwrap();
            assert_eq!(m.status, "failed", "M{id}: {}", m.detail);
        }
        assert!(ops.log.borrow().is_empty());
    }

    /// A chat that gives each sent message the next id from 900, and takes `getUpdates` results
    /// from a queue.
    #[derive(Default)]
    struct Chat {
        calls: RefCell<Vec<crate::jazari::telegram::tests::Call>>,
        updates: RefCell<Vec<serde_json::Value>>,
        next: std::cell::Cell<i64>,
    }

    impl Transport for Chat {
        fn call(&self, method: &str, params: &[(&str, String)], _wait: u64) -> anyhow::Result<serde_json::Value> {
            self.calls.borrow_mut().push((method.into(), params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()));
            Ok(match method {
                "getUpdates" => {
                    let mut u = self.updates.borrow_mut();
                    if u.is_empty() { json!([]) } else { u.remove(0) }
                }
                "sendMessage" => {
                    self.next.set(self.next.get().max(899) + 1);
                    json!({ "message_id": self.next.get() })
                }
                _ => json!(true),
            })
        }
    }

    impl Chat {
        fn calls_to(&self, method: &str) -> Vec<Vec<(String, String)>> {
            self.calls.borrow().iter().filter(|c| c.0 == method).map(|c| c.1.clone()).collect()
        }
        fn clear(&self) {
            self.calls.borrow_mut().clear();
        }
    }

    fn get(params: &[(String, String)], key: &str) -> String {
        params.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    fn send_round(bot: &Bot<Chat>, ops: &FakeOps, store: &Store, updates: serde_json::Value) {
        bot.transport.updates.borrow_mut().push(updates);
        serve_once(bot, 42, None, ops, store, &mut |_| {}).unwrap();
    }

    fn tap_on(update: i64, message: i64, data: &str) -> serde_json::Value {
        json!({"update_id": update, "callback_query": {"id": format!("cb{update}"), "from": {"id": 42}, "data": data, "message": {"message_id": message, "chat": {"id": 42, "type": "private"}}}})
    }

    /// A task that asks a question, and its sent card (chat message 500) with its buttons.
    fn asked(store: &Store) -> (i64, i64) {
        store.add_product("shop", "/r", 0.0).unwrap();
        let t = store.add_task(&crate::jazari::store::NewTask { product: "shop", role: "e", title: "Rust", ..Default::default() }, 0.0).unwrap();
        store.wait_for_founder(t, Some("How?"), None, 0.0).unwrap();
        let card = crate::jazari::card::Card::new("❓", "How?", "Pick one.").task(t).question("How?").choices(vec![crate::jazari::card::Choice { label: "Image".into(), effect: String::new() }], None);
        let id = ledger::store_card(store, None, Some(t), Some("How?"), &card.text(), &card.buttons(), 0.0).unwrap().unwrap();
        ledger::card_sent(store, id, Some(500), 0.0).unwrap();
        (t, id)
    }

    #[test]
    fn a_card_s_discuss_button_opens_a_discussion_and_leaves_the_card_open() {
        let store = Store::memory();
        let (t, card) = asked(&store);
        assert_eq!(ledger::card(&store, card).unwrap().unwrap().buttons[1], ("💬 Discuss".to_string(), format!("/discuss #{t}")));
        crate::jazari::discuss::start(&store, "shop", Some(t), crate::now()).unwrap();
        let ops = FakeOps::default();
        let bot = Bot::new(Chat::default());
        send_round(&bot, &ops, &store, json!([tap_on(1, 500, &ledger::callback(card, 1))]));
        assert_eq!(*ops.log.borrow(), [format!("discuss Task({t}) None")], "the tap answers nothing");
        assert!(ledger::card(&store, card).unwrap().unwrap().open, "the card still takes an answer");
        let sent = bot.transport.calls_to("sendMessage");
        assert_eq!(sent.len(), 1);
        assert!(get(&sent[0], "text").contains(&format!("💬 #{t} · Rust")), "{}", get(&sent[0], "text"));
        assert!(get(&sent[0], "reply_markup").contains("/done"));
        assert!(bot.transport.calls_to("editMessageText").is_empty(), "the card is not changed");
    }

    #[test]
    fn a_plain_message_goes_on_with_a_recent_discussion_and_goes_to_the_chat_otherwise() {
        let store = Store::memory();
        let (t, _) = asked(&store);
        let ops = FakeOps { ctx: crate::jazari::commands::tests::ctx(&["shop"], Some("shop")), ..FakeOps::default() };
        engine_answers(json!({"state": "Noted."}));
        let bot = Bot::new(Chat::default());
        // No discussion: the chat engine answers it.
        send_round(&bot, &ops, &store, json!([own(1, 10, "shorter replies please")]));
        assert_eq!(engine_asked(), ["shorter replies please"]);
        // A discussion used 40 minutes ago is too old to follow.
        let d = crate::jazari::discuss::start(&store, "shop", Some(t), crate::now() - 2400.0).unwrap();
        send_round(&bot, &ops, &store, json!([own(2, 20, "and the colours?")]));
        assert_eq!(engine_asked(), ["shorter replies please", "and the colours?"]);
        // Used now: the message goes into it, and the reply says which one.
        store.touch_discussion(d, None, crate::now()).unwrap();
        ops.log.borrow_mut().clear();
        bot.transport.clear();
        send_round(&bot, &ops, &store, json!([own(3, 30, "why is it slow?")]));
        assert_eq!(*ops.log.borrow(), [format!("discuss Task({t}) Some(\"why is it slow?\")")]);
        let reactions = bot.transport.calls_to("setMessageReaction");
        assert!(get(&reactions[0], "reaction").contains("👀") && get(&reactions[0], "message_id") == "30", "progress shows on the founder's own message");
        let sent = bot.transport.calls_to("sendMessage");
        assert_eq!(sent.len(), 1, "no extra 'thinking' message");
        let text = get(&sent[0], "text");
        assert!(text.contains(&format!("💬 #{t} · Rust\n\n[shop] Stripe is cheaper.")), "{text}");
        let markup = get(&sent[0], "reply_markup");
        assert!(markup.contains("/answer 39 Stripe") && markup.contains("\"callback_data\":\"/done\""), "{markup}");
        assert_eq!(engine_asked().len(), 2, "the discussion's message is not the chat's");
        // A bare command word still gets its hint, not the discussion.
        ops.log.borrow_mut().clear();
        send_round(&bot, &ops, &store, json!([own(4, 40, "status")]));
        assert!(ops.log.borrow().is_empty());
        assert_eq!(engine_asked().len(), 2);
    }

    #[test]
    fn a_reply_to_a_discussion_or_an_approval_card_goes_into_a_discussion() {
        let store = Store::memory();
        let (t, _) = asked(&store);
        let d = crate::jazari::discuss::start(&store, "shop", Some(t), crate::now() - 7200.0).unwrap();
        let ops = FakeOps::default();
        let bot = Bot::new(Chat::default());
        // The discussion's reply goes out as chat message 900.
        send_round(&bot, &ops, &store, json!([own(1, 10, &format!("/discuss #{t}"))]));
        assert_eq!(store.chat_link("default", 900).unwrap().unwrap().discussion, Some(d));
        // Two hours later, a reply to it still reaches it, though plain text alone would not.
        store.touch_discussion(d, None, crate::now() - 7200.0).unwrap();
        ops.log.borrow_mut().clear();
        send_round(&bot, &ops, &store, json!([reply_to(2, 900, "what about the cost?")]));
        assert_eq!(*ops.log.borrow(), [format!("discuss Task({t}) Some(\"what about the cost?\")")]);
        // A reply to an approval card discusses it; only /approve and /deny decide.
        let a = store.add_task(&crate::jazari::store::NewTask { product: "shop", role: "e", title: "Ship", ..Default::default() }, 0.0).unwrap();
        store.wait_for_founder(a, None, Some("deploy: v1"), 0.0).unwrap();
        let card = ledger::store_card(&store, None, Some(a), Some("deploy: v1"), "🔐 deploy", &[("✅ Approve".into(), format!("/approve {a}"))], 0.0).unwrap().unwrap();
        ledger::card_sent(&store, card, Some(600), 0.0).unwrap();
        ops.log.borrow_mut().clear();
        send_round(&bot, &ops, &store, json!([reply_to(3, 600, "yes go")]));
        assert_eq!(*ops.log.borrow(), [format!("discuss Task({a}) Some(\"yes go\")")], "a reply never approves");
    }

    #[test]
    fn a_decision_edits_its_card_and_a_second_tap_only_shows_a_note() {
        let store = Store::memory();
        let (t, card) = asked(&store);
        let ops = FakeOps::default();
        let bot = Bot::new(Chat::default());
        send_round(&bot, &ops, &store, json!([tap_on(1, 500, &ledger::callback(card, 0))]));
        assert_eq!(*ops.log.borrow(), [format!("answer {t} Image tapped=true")]);
        let edits: Vec<_> = bot.transport.calls_to("editMessageText").into_iter().filter(|e| get(e, "message_id") == "500").collect();
        assert_eq!(edits.len(), 1, "the card is edited at once");
        let text = get(&edits[0], "text");
        assert!(text.contains("✅ Answered: Image · ") && text.contains("Waiting for a run."), "{text}");
        assert!(!get(&edits[0], "reply_markup").contains("callback_data"), "the card loses its buttons");
        // The same button again: a note over the chat, no new message, nothing runs.
        bot.transport.clear();
        send_round(&bot, &ops, &store, json!([tap_on(2, 500, &ledger::callback(card, 0))]));
        assert_eq!(ops.log.borrow().len(), 1);
        assert!(bot.transport.calls_to("sendMessage").is_empty());
        let note = get(&bot.transport.calls_to("answerCallbackQuery")[0], "text");
        assert!(note.contains("closed card"), "{note}");
    }

    #[test]
    fn a_settle_button_on_a_discussion_reply_marks_that_reply() {
        let store = Store::memory();
        let (t, _) = asked(&store);
        crate::jazari::discuss::start(&store, "shop", Some(t), crate::now()).unwrap();
        let ops = FakeOps::default();
        let bot = Bot::new(Chat::default());
        send_round(&bot, &ops, &store, json!([own(1, 10, &format!("/discuss #{t} which is cheaper?"))]));
        bot.transport.clear();
        send_round(&bot, &ops, &store, json!([tap_on(2, 900, "/answer 39 Stripe")]));
        let edit = bot.transport.calls_to("editMessageText").into_iter().find(|e| get(e, "message_id") == "900").expect("the discussion's reply is edited");
        assert!(get(&edit, "text").contains("✅ Settled: Use Stripe · "), "{}", get(&edit, "text"));
        assert!(!get(&edit, "reply_markup").contains("callback_data"));
        assert!(store.chat_link("default", 900).unwrap().unwrap().buttons.is_empty());
    }

    #[test]
    fn a_card_answered_elsewhere_says_where_and_loses_its_buttons() {
        let store = Store::memory();
        let (t, card) = asked(&store);
        crate::jazari::store::TEST_SOURCE.with(|s| *s.borrow_mut() = "dashboard".into());
        store.reply(t, "Try again", 1000.0).unwrap();
        assert_eq!(answered_elsewhere(&store).unwrap(), 1);
        let bot = Bot::new(Chat::default());
        ledger::sync(&bot, 42, &store, 1000.0).unwrap();
        let edit = &bot.transport.calls_to("editMessageText")[0];
        assert_eq!(get(edit, "message_id"), "500");
        assert!(get(edit, "text").contains(&format!("✅ Answered in the dashboard: Try again · {}", clock(1000.0))), "{}", get(edit, "text"));
        assert!(!get(edit, "reply_markup").contains("callback_data"));
        assert!(!ledger::card(&store, card).unwrap().unwrap().open);
        assert_eq!(answered_elsewhere(&store).unwrap(), 0, "once");
        // A late tap on that card changes nothing.
        let ops = FakeOps::default();
        send_round(&bot, &ops, &store, json!([tap_on(1, 500, &ledger::callback(card, 0))]));
        assert!(ops.log.borrow().is_empty());

        // jazari's own answer: the card says so.
        let store = Store::memory();
        let (t, _) = asked(&store);
        store.auto_answer(t, "Image", 1000.0).unwrap();
        answered_elsewhere(&store).unwrap();
        let bot = Bot::new(Chat::default());
        ledger::sync(&bot, 42, &store, 1000.0).unwrap();
        assert!(get(&bot.transport.calls_to("editMessageText")[0], "text").contains("✅ Answered by jazari: Image"));
        crate::jazari::store::TEST_SOURCE.with(|s| *s.borrow_mut() = "terminal".into());
    }

    #[test]
    fn an_answer_from_telegram_is_not_given_twice_and_an_old_question_s_card_answers_nothing() {
        let store = Store::memory();
        let (t, card) = asked(&store);
        crate::jazari::store::TEST_SOURCE.with(|s| *s.borrow_mut() = "telegram".into());
        store.reply(t, "Image", 1000.0).unwrap();
        crate::jazari::store::TEST_SOURCE.with(|s| *s.borrow_mut() = "terminal".into());
        let err = store.ensure_waiting(t).unwrap_err().to_string();
        assert_eq!(err, format!("Already answered in Telegram at {}: Image. Nothing changed", clock(1000.0)));
        assert!(store.reply(t, "Host", 1001.0).is_err(), "a second answer changes nothing");
        // The typed /answer from Telegram is refused with the same words.
        let ops = FakeOps::default();
        let bot = Bot::new(Chat::default());
        send_round(&bot, &ops, &store, json!([own(1, 10, &format!("/answer {t} Host"))]));
        assert!(ops.log.borrow().is_empty());
        assert!(get(&bot.transport.calls_to("sendMessage")[0], "text").contains("Already answered in Telegram"));

        // The task asks something new, and its new card is not out yet: the old card's still-open
        // button must not answer the new question.
        store.wait_for_founder(t, Some("Which host?"), None, 1002.0).unwrap();
        store.conn().execute("UPDATE cards SET open = 1 WHERE id = ?1", [card]).unwrap();
        send_round(&bot, &ops, &store, json!([tap_on(2, 500, &ledger::callback(card, 0))]));
        assert!(ops.log.borrow().is_empty(), "{:?}", ops.log.borrow());
        let m = ledger::message(&store, 2).unwrap().unwrap();
        assert!(m.status == "ignored" && m.detail.contains("older question"), "{}", m.detail);
    }
}
