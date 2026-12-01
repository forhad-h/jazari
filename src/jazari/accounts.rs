//! Saved Claude tokens and Telegram bots.
//!
//! `settings.json` keeps only names and choices, under the `jazari` key:
//! - `claude_tokens`: the Claude login tokens, in the order jazari uses them. `use: false` means
//!   "don't use".
//! - `claude_auto_switch`: when the first token is full, the next task runs on the next token
//!   (off unless turned on).
//! - `telegram_bots`: the Telegram bots, and `telegram_bot`: the one jazari talks through.
//!
//! The secrets stay in the Keychain, or in the environment (`secrets.rs`), one service per entry.
//! A setup from before saved entries has one `default` entry of each kind, which reads the old
//! services, so nothing changes for it.
//!
//! [`pick`] decides which token the next task runs on, from plain readings of each token's
//! usage. It never decides in the middle of a run: a running worker keeps its token.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// The id of the entry that a setup from before saved entries has.
pub const DEFAULT: &str = "default";

/// A window at this percent or more counts as full before a task starts, so a run rarely hits
/// the limit in the middle and loses its uncommitted work.
pub const FULL_PCT: f64 = 95.0;

/// How long a full token with no known reset time is skipped before jazari tries it again.
pub const BACKOFF_SECS: f64 = 15.0 * 60.0;

fn yes() -> bool {
    true
}

/// One saved Claude login token. The token itself is in the Keychain under
/// [`super::secrets::claude_token_service`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClaudeToken {
    /// A short stable slug: the Keychain service and every database key use it.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub added: f64,
    /// False: "don't use". The token stays saved, and jazari skips it.
    #[serde(rename = "use", default = "yes")]
    pub use_it: bool,
    /// The Claude plan of the account: pro, max5 or max20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// The founder's own Claude Code sessions use this account too.
    #[serde(default)]
    pub mine: bool,
    /// Fields that other parts of jazari keep per token, such as its caps.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One saved Telegram bot. Its token and its paired chat are in the Keychain under
/// [`super::secrets::telegram_token_service`] and [`super::secrets::telegram_chat_service`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TelegramBot {
    pub id: String,
    pub name: String,
    /// The bot's numeric id from Telegram, which is not secret. It finds a bot saved twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default)]
    pub added: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// ---------- settings ----------

/// The `jazari` settings object, or an empty one.
pub fn settings() -> Value {
    crate::settings::get("jazari").filter(Value::is_object).unwrap_or_else(|| serde_json::json!({}))
}

/// Writes the `jazari` settings object through jazari's action gate, so the actions log records
/// the change. It holds names and choices only, never a secret.
pub fn save(j: Value) -> anyhow::Result<()> {
    crate::settings::set("jazari", j)
}

/// The entry that a setup from before saved tokens has: today's token under its old service,
/// with today's plan.
fn default_token(j: &Value) -> ClaudeToken {
    ClaudeToken { id: DEFAULT.into(), name: DEFAULT.into(), added: 0.0, use_it: true, plan: j["plan"].as_str().map(String::from), mine: true, extra: Map::new() }
}

/// The saved Claude tokens, in the order of use. With no list saved yet, one `default` entry.
pub fn claude_tokens(j: &Value) -> Vec<ClaudeToken> {
    match j["claude_tokens"].as_array() {
        Some(list) => list.iter().filter_map(|t| serde_json::from_value(t.clone()).ok()).collect(),
        None => vec![default_token(j)],
    }
}

/// Saves the list. Old keys, such as `plan`, stay where older readers look for them.
pub fn set_claude_tokens(j: &mut Value, tokens: &[ClaudeToken]) {
    j["claude_tokens"] = serde_json::to_value(tokens).unwrap_or_default();
}

/// Whether the next task may run on the next token when the first one is full.
pub fn auto_switch(j: &Value) -> bool {
    j["claude_auto_switch"].as_bool().unwrap_or(false)
}

fn default_bot() -> TelegramBot {
    TelegramBot { id: DEFAULT.into(), name: DEFAULT.into(), bot_id: None, username: None, added: 0.0, extra: Map::new() }
}

/// The saved Telegram bots. With no list saved yet, one `default` entry.
pub fn telegram_bots(j: &Value) -> Vec<TelegramBot> {
    match j["telegram_bots"].as_array() {
        Some(list) => list.iter().filter_map(|t| serde_json::from_value(t.clone()).ok()).collect(),
        None => vec![default_bot()],
    }
}

pub fn set_telegram_bots(j: &mut Value, bots: &[TelegramBot]) {
    j["telegram_bots"] = serde_json::to_value(bots).unwrap_or_default();
}

/// The bot jazari talks through: `telegram_bot` when it names a saved bot, else the first one.
pub fn active_bot(j: &Value) -> String {
    let bots = telegram_bots(j);
    let named = j["telegram_bot"].as_str().filter(|id| bots.iter().any(|b| b.id == *id));
    named.map(String::from).or_else(|| bots.first().map(|b| b.id.clone())).unwrap_or_else(|| DEFAULT.into())
}

/// The bot jazari talks through now, from `settings.json`.
#[cfg(not(test))]
pub fn active_bot_id() -> String {
    active_bot(&settings())
}

/// `default` in tests, so that a test never reads the real settings file.
#[cfg(test)]
pub fn active_bot_id() -> String {
    DEFAULT.into()
}

// ---------- the bot that sent a card ----------

thread_local! {
    static SENDING_BOT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Notes the bot that this thread sends cards through now. The supervisor sends a card through
/// the active bot and then stores the card's message id, so the ledger stores that bot beside
/// the message id ([`sending_bot`]).
pub fn note_sending_bot(id: &str) {
    SENDING_BOT.with(|b| *b.borrow_mut() = Some(id.to_string()));
}

/// The bot of this thread's last card send, or `default`.
pub fn sending_bot() -> String {
    SENDING_BOT.with(|b| b.borrow().clone()).unwrap_or_else(|| DEFAULT.into())
}

// ---------- editing the lists ----------

/// A short id for a new entry from its name: lowercase letters, digits and dashes, and not one
/// that is taken.
pub fn new_id(name: &str, taken: &[&str]) -> String {
    let mut base: String = name.trim().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    base = base.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    base.truncate(24);
    let base = base.trim_end_matches('-').to_string();
    let base = if base.is_empty() { "token".to_string() } else { base };
    if !taken.contains(&base.as_str()) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !taken.contains(&id.as_str())).unwrap_or(base)
}

/// The place of the entry with this name or id. Case doesn't matter.
fn position<T>(list: &[T], key: impl Fn(&T) -> (&str, &str), name: &str) -> Option<usize> {
    let name = name.trim();
    list.iter().position(|t| key(t).0.eq_ignore_ascii_case(name)).or_else(|| list.iter().position(|t| key(t).1.eq_ignore_ascii_case(name)))
}

fn token_key(t: &ClaudeToken) -> (&str, &str) {
    (&t.id, &t.name)
}

fn bot_key(b: &TelegramBot) -> (&str, &str) {
    (&b.id, &b.name)
}

/// The token with this name or id.
pub fn find_token<'a>(tokens: &'a [ClaudeToken], name: &str) -> anyhow::Result<&'a ClaudeToken> {
    position(tokens, token_key, name).map(|i| &tokens[i]).ok_or_else(|| no_entry("Claude token", name, tokens.iter().map(|t| t.name.as_str())))
}

/// The bot with this name or id.
pub fn find_bot<'a>(bots: &'a [TelegramBot], name: &str) -> anyhow::Result<&'a TelegramBot> {
    position(bots, bot_key, name).map(|i| &bots[i]).ok_or_else(|| no_entry("Telegram bot", name, bots.iter().map(|b| b.name.as_str())))
}

fn no_entry<'a>(what: &str, name: &str, names: impl Iterator<Item = &'a str>) -> anyhow::Error {
    let names: Vec<&str> = names.collect();
    if names.is_empty() { anyhow::anyhow!("no {what} called {name:?}; none is saved") } else { anyhow::anyhow!("no {what} called {name:?}; saved: {}", names.join(", ")) }
}

/// `use <name>`: the token moves to the top of the order, and "don't use" is cleared.
pub fn use_token(tokens: &mut Vec<ClaudeToken>, name: &str) -> anyhow::Result<()> {
    let i = position(tokens, token_key, name).ok_or_else(|| no_entry("Claude token", name, tokens.iter().map(|t| t.name.as_str())))?;
    let mut t = tokens.remove(i);
    t.use_it = true;
    tokens.insert(0, t);
    Ok(())
}

/// `order <a> <b> ...`: the named tokens first, in that order; the others keep their order after
/// them.
pub fn reorder(tokens: &mut Vec<ClaudeToken>, names: &[String]) -> anyhow::Result<()> {
    anyhow::ensure!(!names.is_empty(), "name the tokens in the order to use them");
    let mut first = Vec::new();
    for n in names {
        let i = position(tokens, token_key, n).ok_or_else(|| no_entry("Claude token", n, tokens.iter().map(|t| t.name.as_str())))?;
        first.push(tokens.remove(i));
    }
    first.append(tokens);
    *tokens = first;
    Ok(())
}

/// `skip <name> on|off`: on is "don't use".
pub fn skip(tokens: &mut [ClaudeToken], name: &str, on: bool) -> anyhow::Result<()> {
    let i = position(tokens, token_key, name).ok_or_else(|| no_entry("Claude token", name, tokens.iter().map(|t| t.name.as_str())))?;
    tokens[i].use_it = !on;
    Ok(())
}

/// Removes a token from the list and returns it.
pub fn remove_token(tokens: &mut Vec<ClaudeToken>, name: &str) -> anyhow::Result<ClaudeToken> {
    let i = position(tokens, token_key, name).ok_or_else(|| no_entry("Claude token", name, tokens.iter().map(|t| t.name.as_str())))?;
    Ok(tokens.remove(i))
}

/// Removes a bot from the list and returns it. The bot in use can't go: another one must be in
/// use first.
pub fn remove_bot(bots: &mut Vec<TelegramBot>, active: &str, name: &str) -> anyhow::Result<TelegramBot> {
    let i = position(bots, bot_key, name).ok_or_else(|| no_entry("Telegram bot", name, bots.iter().map(|b| b.name.as_str())))?;
    anyhow::ensure!(bots[i].id != active, "{} is the bot in use; run `jazari build telegram use <other bot>` first", bots[i].name);
    Ok(bots.remove(i))
}

// ---------- choosing the token for the next task ----------

/// What jazari knows of one token's usage. Each part is optional: a token with no reading yet can
/// start a task, and its first run gives a reading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// When the reading was taken.
    pub at: f64,
    /// Percent of the 5-hour window used.
    pub used_5h: Option<f64>,
    /// Percent of the 7-day window used.
    pub used_7d: Option<f64>,
    pub resets_5h: Option<f64>,
    pub resets_7d: Option<f64>,
    /// The token's own cap is reached, until this time.
    pub capped_until: Option<f64>,
    /// Claude refused a run on this token; no run before this time.
    pub refused_until: Option<f64>,
}

/// Until when a token can't start a task, or None when it can now. A window at [`FULL_PCT`] or
/// more is full until it resets. A window whose reset time has passed is not full, even with an
/// old reading: that is how a token comes back after its reset.
pub fn full_until(r: &Reading, now: f64) -> Option<f64> {
    let mut until: Option<f64> = None;
    let mut block = |t: f64| {
        if t > now {
            until = Some(until.map_or(t, |u| u.max(t)));
        }
    };
    if let Some(t) = r.refused_until {
        block(t);
    }
    if let Some(t) = r.capped_until {
        block(t);
    }
    for (used, resets) in [(r.used_5h, r.resets_5h), (r.used_7d, r.resets_7d)] {
        if used.is_some_and(|u| u >= FULL_PCT) {
            // With no reset time, the token rests for a while after the reading, then is tried again.
            block(resets.unwrap_or(r.at + BACKOFF_SECS));
        }
    }
    until
}

/// Which token the next task runs on.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// Run on this token. `auto` says that automatic switching chose it because the tokens before
    /// it are full; `why` says so in words.
    Use { id: String, auto: bool, why: String },
    /// No token can start a task now. `id` is the token that frees first, at `until`.
    Wait { id: String, until: f64, why: String },
    /// No token is saved with "use" on.
    NoToken,
}

/// The clock time of a timestamp, as notes show it.
fn clock(ts: f64) -> String {
    super::store::clock(ts)
}

/// Picks the token for the next task, before the task starts. Only tokens with "use" on count,
/// in their order.
/// - Automatic switching off: the first token only. When it is full, jazari waits for it.
/// - On: the first token that is not full. When all are full, jazari waits for the one that
///   frees first.
///
/// There is no flapping, because a token leaves only at this decision and comes back only after
/// its own reset time (or [`BACKOFF_SECS`] when that is unknown). And switching back needs no
/// rule of its own: once the first token's window resets, it is first again.
pub fn pick(tokens: &[ClaudeToken], readings: &HashMap<String, Reading>, now: f64, auto_switch: bool) -> Pick {
    let usable: Vec<&ClaudeToken> = tokens.iter().filter(|t| t.use_it).collect();
    let Some(first) = usable.first() else { return Pick::NoToken };
    let until = |t: &ClaudeToken| readings.get(&t.id).and_then(|r| full_until(r, now));
    let first_full = until(first);
    let Some(first_until) = first_full else { return Pick::Use { id: first.id.clone(), auto: false, why: format!("{} is first in the order", first.name) } };
    if !auto_switch {
        return Pick::Wait { id: first.id.clone(), until: first_until, why: format!("{} is full until {}, and automatic switching is off", first.name, clock(first_until)) };
    }
    if let Some(t) = usable.iter().skip(1).find(|t| until(t).is_none()) {
        return Pick::Use { id: t.id.clone(), auto: true, why: format!("{} is full until {}", first.name, clock(first_until)) };
    }
    let (t, at) = usable.iter().filter_map(|t| until(t).map(|u| (t, u))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((first, first_until));
    Pick::Wait { id: t.id.clone(), until: at, why: format!("every Claude token is full; {} frees first, at {}", t.name, clock(at)) }
}

/// The token a run uses: its id, which the store and the audit record keep, and its secret,
/// which only the run's environment gets. The supervisor's pick before each task reads every
/// field; until then only the secret is read.
#[allow(dead_code)]
pub struct RunToken {
    pub id: String,
    pub name: String,
    pub secret: String,
    /// Automatic switching chose it.
    pub auto: bool,
    pub why: String,
}

/// What the supervisor does before a task: run it on a token, or wait.
#[allow(dead_code)]
pub enum ForRun {
    Run(RunToken),
    Wait { until: f64, why: String },
}

/// [`active_token_for_run`] with the settings and the secret lookup given, for tests.
pub fn token_for_run(j: &Value, secret: &dyn Fn(&str) -> Option<String>, readings: &HashMap<String, Reading>, now: f64) -> anyhow::Result<ForRun> {
    // A token with no secret stored can't run anything, so it counts as "don't use".
    let mut tokens = claude_tokens(j);
    let secrets: HashMap<String, String> = tokens.iter().filter(|t| t.use_it).filter_map(|t| secret(&t.id).map(|s| (t.id.clone(), s))).collect();
    for t in &mut tokens {
        t.use_it = t.use_it && secrets.contains_key(&t.id);
    }
    match pick(&tokens, readings, now, auto_switch(j)) {
        Pick::Use { id, auto, why } => {
            let name = tokens.iter().find(|t| t.id == id).map(|t| t.name.clone()).unwrap_or_else(|| id.clone());
            let secret = secrets.get(&id).cloned().unwrap_or_default();
            Ok(ForRun::Run(RunToken { id, name, secret, auto, why }))
        }
        Pick::Wait { until, why, .. } => Ok(ForRun::Wait { until, why }),
        Pick::NoToken => anyhow::bail!(
            "no Claude login token for the workers: run `claude setup-token`, then `jazari build claude add <name>` (or {})",
            super::secrets::how_to_add(super::secrets::CLAUDE_TOKEN)
        ),
    }
}

/// THE SUPERVISOR'S SEAM. The token for the next task, from `settings.json` and the Keychain.
/// `readings` holds each token's latest usage, keyed by token id; an empty map means "no
/// reading", and every token then counts as free, so the first usable token in the order runs.
///
/// The supervisor calls this just before each task, passes the secret to that run only
/// (`worker::run_with`), and stores the id with the run. A running worker keeps its token.
pub fn active_token_for_run(readings: &HashMap<String, Reading>, now: f64) -> anyhow::Result<ForRun> {
    token_for_run(&settings(), &|id| super::secrets::get(&super::secrets::claude_token_service(id)), readings, now)
}

/// The token for jazari's own model calls on the host (sorting messages, discussions, the
/// checks of the judges, learning, the retro), so all of jazari's usage is on its own tokens.
/// None when no token is stored: the call then uses the founder's own Claude Code login, as
/// before saved tokens.
#[cfg(not(test))]
pub fn host_token() -> Option<String> {
    match active_token_for_run(&HashMap::new(), crate::now()) {
        Ok(ForRun::Run(t)) if !t.secret.is_empty() => Some(t.secret),
        _ => None,
    }
}

/// None in tests, so that a test never reads the Keychain or the real settings.
#[cfg(test)]
pub fn host_token() -> Option<String> {
    None
}

// ---------- the commands ----------

/// `jazari build claude ...` and `jazari build telegram bots|add|pair|use|remove`.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountCmd {
    /// The saved tokens, in the order of use.
    Tokens,
    AddToken { name: String, plan: Option<String>, mine: bool },
    UseToken(String),
    Order(Vec<String>),
    /// `on` is "don't use".
    Skip { name: String, on: bool },
    RemoveToken(String),
    AutoSwitch(bool),
    Bots,
    AddBot(String),
    PairBot(Option<String>),
    UseBot(String),
    RemoveBot(String),
}

impl AccountCmd {
    /// The arguments after `/claude`, as the shell and Telegram get them.
    pub fn parse_claude(rest: &str) -> Result<AccountCmd, String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let usage = "Usage: /claude tokens|add <name>|use <name>|order <name>...|skip <name> on|off|remove <name>|auto-switch on|off";
        let state = |w: &str| on_off(w).ok_or_else(|| usage.to_string());
        Ok(match words.as_slice() {
            [] | ["tokens" | "list"] => AccountCmd::Tokens,
            ["add", name, more @ ..] => {
                let plan = more.windows(2).find(|w| w[0] == "--plan").map(|w| w[1].to_ascii_lowercase());
                AccountCmd::AddToken { name: name.to_string(), plan, mine: more.contains(&"--mine") }
            }
            ["use", name] => AccountCmd::UseToken(name.to_string()),
            ["order", names @ ..] if !names.is_empty() => AccountCmd::Order(names.iter().map(|s| s.to_string()).collect()),
            ["skip", name, s] => AccountCmd::Skip { name: name.to_string(), on: state(s)? },
            ["remove", name] => AccountCmd::RemoveToken(name.to_string()),
            ["auto-switch" | "autoswitch", s] => AccountCmd::AutoSwitch(state(s)?),
            _ => return Err(usage.into()),
        })
    }

    /// The arguments after `/telegram`.
    pub fn parse_telegram(rest: &str) -> Result<AccountCmd, String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        Ok(match words.as_slice() {
            [] | ["bots" | "list"] => AccountCmd::Bots,
            ["add", name] => AccountCmd::AddBot(name.to_string()),
            ["pair"] => AccountCmd::PairBot(None),
            ["pair", name] => AccountCmd::PairBot(Some(name.to_string())),
            ["use", name] => AccountCmd::UseBot(name.to_string()),
            ["remove", name] => AccountCmd::RemoveBot(name.to_string()),
            _ => return Err("Usage: /telegram bots|add <name>|pair <name>|use <name>|remove <name>".into()),
        })
    }

    /// Whether the change needs Touch ID or the Mac password first: everything that can move
    /// jazari's work to another account or bot, or remove one. "Don't use" and turning automatic
    /// switching off only make jazari use less, so they are safe.
    pub fn needs_presence(&self) -> bool {
        matches!(
            self,
            AccountCmd::AddToken { .. }
                | AccountCmd::UseToken(_)
                | AccountCmd::Order(_)
                | AccountCmd::RemoveToken(_)
                | AccountCmd::Skip { on: false, .. }
                | AccountCmd::AutoSwitch(true)
                | AccountCmd::UseBot(_)
                | AccountCmd::RemoveBot(_)
        )
    }

    /// Whether it only reads.
    pub fn reads_only(&self) -> bool {
        matches!(self, AccountCmd::Tokens | AccountCmd::Bots)
    }

    /// It needs the founder to type a secret or a code at a terminal, so the build shell and
    /// Telegram can't run it.
    pub fn terminal_only(&self) -> bool {
        matches!(self, AccountCmd::AddToken { .. } | AccountCmd::AddBot(_) | AccountCmd::PairBot(_))
    }

    /// The command line, as `jazari build ...` takes it.
    pub fn cli(&self) -> String {
        match self {
            AccountCmd::Tokens => "jazari build claude tokens".into(),
            AccountCmd::AddToken { name, plan, mine } => {
                let mut s = format!("jazari build claude add {name}");
                if let Some(p) = plan {
                    s.push_str(&format!(" --plan {p}"));
                }
                if *mine {
                    s.push_str(" --mine");
                }
                s
            }
            AccountCmd::UseToken(n) => format!("jazari build claude use {n}"),
            AccountCmd::Order(n) => format!("jazari build claude order {}", n.join(" ")),
            AccountCmd::Skip { name, on } => format!("jazari build claude skip {name} {}", if *on { "on" } else { "off" }),
            AccountCmd::RemoveToken(n) => format!("jazari build claude remove {n}"),
            AccountCmd::AutoSwitch(on) => format!("jazari build claude auto-switch {}", if *on { "on" } else { "off" }),
            AccountCmd::Bots => "jazari build telegram bots".into(),
            AccountCmd::AddBot(n) => format!("jazari build telegram add {n}"),
            AccountCmd::PairBot(None) => "jazari build telegram pair".into(),
            AccountCmd::PairBot(Some(n)) => format!("jazari build telegram pair {n}"),
            AccountCmd::UseBot(n) => format!("jazari build telegram use {n}"),
            AccountCmd::RemoveBot(n) => format!("jazari build telegram remove {n}"),
        }
    }

    /// The reason that the Touch ID or password dialog shows: "jazari is trying to <reason>".
    pub fn reason(&self) -> String {
        match self {
            AccountCmd::AddToken { name, .. } => format!("save the Claude token {name}"),
            AccountCmd::UseToken(n) => format!("run its work on the Claude token {n}"),
            AccountCmd::Order(_) => "change the order of its Claude tokens".into(),
            AccountCmd::Skip { name, .. } => format!("use the Claude token {name} again"),
            AccountCmd::RemoveToken(n) => format!("remove the Claude token {n}"),
            AccountCmd::AutoSwitch(_) => "switch Claude tokens on its own when one is full".into(),
            AccountCmd::UseBot(n) => format!("talk through the Telegram bot {n}"),
            AccountCmd::RemoveBot(n) => format!("remove the Telegram bot {n}"),
            _ => "change its Claude tokens or Telegram bots".into(),
        }
    }
}

fn on_off(word: &str) -> Option<bool> {
    match word.to_ascii_lowercase().as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

// ---------- what the commands print ----------

/// `claude tokens`: each token in the order of use, with what jazari knows of it. `stored` says
/// whether a token's secret is stored.
pub fn tokens_text(tokens: &[ClaudeToken], auto: bool, stored: &dyn Fn(&str) -> bool) -> String {
    if tokens.is_empty() {
        return "No Claude token is saved. Run `claude setup-token`, then `jazari build claude add <name>`.".into();
    }
    let in_use = tokens.iter().find(|t| t.use_it && stored(&t.id)).map(|t| t.id.as_str());
    let mut out = vec![format!("Claude tokens, in the order jazari uses them (automatic switching {}):", if auto { "on" } else { "off" })];
    for (i, t) in tokens.iter().enumerate() {
        let mut notes = Vec::new();
        if Some(t.id.as_str()) == in_use {
            notes.push("in use");
        }
        if !t.use_it {
            notes.push("don't use");
        }
        if !stored(&t.id) {
            notes.push("no token stored");
        }
        if t.mine {
            notes.push("your sessions use it too");
        }
        let mark = if Some(t.id.as_str()) == in_use { "▸" } else { " " };
        out.push(format!("{mark} {}. {:<16} {:<6} {}", i + 1, t.name, t.plan.as_deref().unwrap_or("-"), notes.join(" · ")).trim_end().to_string());
    }
    if in_use.is_none() {
        out.push("No token can run work now: add one, or turn \"don't use\" off.".into());
    }
    out.join("\n")
}

/// `telegram bots`: each bot, with the one in use and whether it is paired.
pub fn bots_text(bots: &[TelegramBot], active: &str, stored: &dyn Fn(&str) -> bool, paired: &dyn Fn(&str) -> bool) -> String {
    let mut out = vec!["Telegram bots:".to_string()];
    for b in bots {
        let mark = if b.id == active { "▸" } else { " " };
        let user = b.username.as_deref().map(|u| format!("@{u}")).unwrap_or_default();
        let mut notes = Vec::new();
        if b.id == active {
            notes.push("in use");
        }
        notes.push(if !stored(&b.id) {
            "no token stored"
        } else if paired(&b.id) {
            "paired"
        } else {
            "not paired"
        });
        out.push(format!("{mark} {:<16} {:<24} {}", b.name, user, notes.join(" · ")));
    }
    out.join("\n")
}

/// The settings view's value for the Claude token row: the first usable token, and how many
/// others are saved.
pub fn tokens_line(j: &Value) -> String {
    let tokens = claude_tokens(j);
    let first = tokens.iter().find(|t| t.use_it).map_or_else(|| "none in use".to_string(), |t| t.name.clone());
    match tokens.len().saturating_sub(1) {
        0 => first,
        n => format!("{first} +{n} more"),
    }
}

/// The settings view's value for the Telegram bot row.
pub fn bot_line(j: &Value) -> String {
    let active = active_bot(j);
    let bots = telegram_bots(j);
    let b = bots.iter().find(|b| b.id == active);
    match b.and_then(|b| b.username.as_deref()) {
        Some(u) => format!("@{u}"),
        None => b.map_or_else(|| DEFAULT.into(), |b| b.name.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token(id: &str) -> ClaudeToken {
        ClaudeToken { id: id.into(), name: id.into(), added: 0.0, use_it: true, plan: None, mine: false, extra: Map::new() }
    }

    fn three() -> Vec<ClaudeToken> {
        vec![token("a"), token("b"), token("c")]
    }

    fn full(until: f64) -> Reading {
        Reading { at: 0.0, used_5h: Some(97.0), resets_5h: Some(until), ..Default::default() }
    }

    fn readings(list: &[(&str, Reading)]) -> HashMap<String, Reading> {
        list.iter().map(|(id, r)| (id.to_string(), r.clone())).collect()
    }

    fn used(p: &Pick) -> Option<&str> {
        match p {
            Pick::Use { id, .. } => Some(id),
            _ => None,
        }
    }

    #[test]
    fn the_first_usable_token_in_the_order_runs() {
        let none = HashMap::new();
        assert_eq!(used(&pick(&three(), &none, 100.0, false)), Some("a"));
        let mut t = three();
        t[0].use_it = false;
        assert_eq!(used(&pick(&t, &none, 100.0, false)), Some("b"), "a token marked \"don't use\" is skipped");
        for t in &mut t {
            t.use_it = false;
        }
        assert_eq!(pick(&t, &none, 100.0, true), Pick::NoToken);
        assert_eq!(pick(&[], &none, 100.0, true), Pick::NoToken);
    }

    #[test]
    fn with_automatic_switching_off_a_full_token_waits_for_its_reset() {
        let r = readings(&[("a", full(500.0))]);
        match pick(&three(), &r, 100.0, false) {
            Pick::Wait { id, until, .. } => assert_eq!((id.as_str(), until), ("a", 500.0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn with_automatic_switching_on_the_next_free_token_runs() {
        let r = readings(&[("a", full(500.0))]);
        match pick(&three(), &r, 100.0, true) {
            Pick::Use { id, auto, why } => {
                assert_eq!((id.as_str(), auto), ("b", true));
                assert!(why.starts_with("a is full until"), "{why}");
            }
            other => panic!("{other:?}"),
        }
        // A refused token is full until its refusal ends, and the next one after it runs.
        let r = readings(&[("a", full(500.0)), ("b", Reading { refused_until: Some(300.0), ..Default::default() })]);
        assert_eq!(used(&pick(&three(), &r, 100.0, true)), Some("c"));
        // All full: wait for the one that frees first.
        let r = readings(&[("a", full(500.0)), ("b", Reading { refused_until: Some(300.0), ..Default::default() }), ("c", full(900.0))]);
        match pick(&three(), &r, 100.0, true) {
            Pick::Wait { id, until, .. } => assert_eq!((id.as_str(), until), ("b", 300.0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_window_at_95_percent_counts_as_full_before_the_task_starts() {
        let at = |pct: f64| Reading { at: 0.0, used_5h: Some(pct), resets_5h: Some(500.0), ..Default::default() };
        assert_eq!(full_until(&at(94.9), 100.0), None);
        assert_eq!(full_until(&at(95.0), 100.0), Some(500.0));
        let week = Reading { used_7d: Some(99.0), resets_7d: Some(9000.0), used_5h: Some(10.0), resets_5h: Some(500.0), ..Default::default() };
        assert_eq!(full_until(&week, 100.0), Some(9000.0), "a full week is not freed by the 5-hour reset");
        let capped = Reading { used_5h: Some(40.0), capped_until: Some(700.0), ..Default::default() };
        assert_eq!(full_until(&capped, 100.0), Some(700.0), "a token at its own cap is full");
    }

    #[test]
    fn the_first_token_comes_back_after_its_window_resets() {
        // The reading is old: it still says 97%, but its window reset at 500.
        let r = readings(&[("a", full(500.0))]);
        assert_eq!(used(&pick(&three(), &r, 499.0, true)), Some("b"));
        match pick(&three(), &r, 501.0, true) {
            Pick::Use { id, auto, .. } => assert_eq!((id.as_str(), auto), ("a", false)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_token_never_flaps_before_its_reset() {
        // Before each of many tasks the first token stays skipped until its reset, and the second
        // token keeps the work; at the reset the work goes back once and stays.
        let r = readings(&[("a", full(1000.0))]);
        let picks: Vec<&str> = (0..20).map(|i| 100.0 + f64::from(i) * 100.0).map(|now| if used(&pick(&three(), &r, now, true)) == Some("a") { "a" } else { "b" }).collect();
        let changes = picks.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(changes, 1, "{picks:?}");
        // A full window with no reset time rests for the back-off after the reading, not less.
        let unknown = readings(&[("a", Reading { at: 100.0, used_5h: Some(99.0), ..Default::default() })]);
        assert_eq!(used(&pick(&three(), &unknown, 100.0 + BACKOFF_SECS - 1.0, true)), Some("b"));
        assert_eq!(used(&pick(&three(), &unknown, 100.0 + BACKOFF_SECS + 1.0, true)), Some("a"));
    }

    #[test]
    fn an_old_setup_gets_one_default_entry_that_keeps_its_plan() {
        let j = json!({"plan": "max5", "max_5h_pct": 70});
        let t = claude_tokens(&j);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].id.as_str(), t[0].use_it, t[0].mine, t[0].plan.as_deref()), (DEFAULT, true, true, Some("max5")));
        assert!(!auto_switch(&j));
        let b = telegram_bots(&j);
        assert_eq!((b.len(), b[0].id.as_str()), (1, DEFAULT));
        assert_eq!(active_bot(&j), DEFAULT);
        // Saving the list keeps the old keys for older readers.
        let mut j = j;
        set_claude_tokens(&mut j, &t);
        assert_eq!((j["plan"].as_str(), j["max_5h_pct"].as_u64()), (Some("max5"), Some(70)));
        assert_eq!(claude_tokens(&j), t);
        // A saved empty list stays empty: removing the last token is not undone.
        set_claude_tokens(&mut j, &[]);
        assert!(claude_tokens(&j).is_empty());
    }

    #[test]
    fn with_one_default_token_the_run_uses_the_old_service_and_nothing_else_changes() {
        let j = json!({"plan": "pro"});
        let asked = std::cell::RefCell::new(Vec::new());
        let secret = |id: &str| {
            asked.borrow_mut().push(super::super::secrets::claude_token_service(id));
            Some("tok-1".to_string())
        };
        match token_for_run(&j, &secret, &HashMap::new(), 1.0).unwrap() {
            ForRun::Run(t) => assert_eq!((t.id.as_str(), t.secret.as_str(), t.auto), (DEFAULT, "tok-1", false)),
            ForRun::Wait { .. } => panic!("expected a run"),
        }
        assert_eq!(*asked.borrow(), ["jazari-claude-token"]);
        // No token stored: the same error as before saved tokens, and the host calls keep the
        // founder's own login.
        let err = token_for_run(&j, &|_| None, &HashMap::new(), 1.0).err().unwrap().to_string();
        assert!(err.contains("claude setup-token"), "{err}");
    }

    #[test]
    fn a_token_without_a_stored_secret_is_skipped() {
        let mut j = json!({});
        set_claude_tokens(&mut j, &three());
        let secret = |id: &str| (id != "a").then(|| format!("secret-{id}"));
        match token_for_run(&j, &secret, &HashMap::new(), 1.0).unwrap() {
            ForRun::Run(t) => assert_eq!((t.id.as_str(), t.secret.as_str()), ("b", "secret-b")),
            ForRun::Wait { .. } => panic!("expected a run"),
        }
    }

    #[test]
    fn the_lists_are_edited_by_name_or_id() {
        let mut t = three();
        t[1].name = "Work".into();
        use_token(&mut t, "work").unwrap();
        assert_eq!(t.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["b", "a", "c"]);
        reorder(&mut t, &["c".into(), "a".into()]).unwrap();
        assert_eq!(t.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
        skip(&mut t, "c", true).unwrap();
        assert!(!t[0].use_it);
        use_token(&mut t, "c").unwrap();
        assert!(t[0].use_it, "use clears \"don't use\"");
        assert!(reorder(&mut t, &["nope".into()]).is_err());
        assert_eq!(remove_token(&mut t, "a").unwrap().id, "a");
        assert_eq!(t.len(), 2);
        assert_eq!(new_id("Work account!", &["work-account"]), "work-account-2");
        assert_eq!(new_id("  ", &[]), "token");
        let mut bots = vec![default_bot(), TelegramBot { id: "alerts".into(), name: "alerts".into(), ..default_bot() }];
        assert!(remove_bot(&mut bots, DEFAULT, "default").is_err(), "the bot in use can't be removed");
        assert_eq!(remove_bot(&mut bots, DEFAULT, "alerts").unwrap().id, "alerts");
    }

    #[test]
    fn changes_that_move_work_need_touch_id_and_safer_ones_do_not() {
        for (line, presence) in [
            ("tokens", false),
            ("add work --plan max20", true),
            ("use work", true),
            ("order work default", true),
            ("skip work on", false),
            ("skip work off", true),
            ("remove work", true),
            ("auto-switch on", true),
            ("auto-switch off", false),
        ] {
            assert_eq!(AccountCmd::parse_claude(line).unwrap().needs_presence(), presence, "{line}");
        }
        for (line, presence) in [("bots", false), ("add alerts", false), ("pair alerts", false), ("use alerts", true), ("remove alerts", true)] {
            assert_eq!(AccountCmd::parse_telegram(line).unwrap().needs_presence(), presence, "{line}");
        }
        assert_eq!(AccountCmd::parse_claude("add work --plan MAX20 --mine").unwrap(), AccountCmd::AddToken { name: "work".into(), plan: Some("max20".into()), mine: true });
        assert!(AccountCmd::parse_claude("skip work maybe").is_err());
        assert!(AccountCmd::parse_telegram("use").is_err());
        assert_eq!(AccountCmd::parse_claude("use work").unwrap().cli(), "jazari build claude use work");
    }

    #[test]
    fn the_lists_show_the_order_and_what_is_in_use() {
        let mut t = three();
        t[0].use_it = false;
        t[1].plan = Some("max20".into());
        let text = tokens_text(&t, true, &|id| id != "c");
        assert!(text.contains("automatic switching on"), "{text}");
        assert!(text.contains("1. a") && text.contains("don't use"), "{text}");
        assert!(text.contains("▸ 2. b") && text.contains("max20") && text.contains("in use"), "{text}");
        assert!(text.contains("no token stored"), "{text}");
        let bots = vec![TelegramBot { username: Some("main_bot".into()), ..default_bot() }, TelegramBot { id: "new".into(), name: "new".into(), ..default_bot() }];
        let text = bots_text(&bots, DEFAULT, &|_| true, &|id| id == DEFAULT);
        assert!(text.contains("▸ default") && text.contains("@main_bot") && text.contains("paired"), "{text}");
        assert!(text.contains("not paired"), "{text}");
        // The settings view's short values.
        assert_eq!(tokens_line(&json!({})), "default");
        let mut j = json!({"telegram_bot": "new"});
        set_claude_tokens(&mut j, &t);
        set_telegram_bots(&mut j, &bots);
        assert_eq!(tokens_line(&j), "b +2 more");
        assert_eq!(bot_line(&j), "new");
        assert_eq!(bot_line(&json!({})), "default");
    }
}
