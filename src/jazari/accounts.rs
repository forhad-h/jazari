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
//! The scheduler ([`super::schedule::choose`]) decides which token the next task runs on, from
//! each token's own readings and budget. It never decides in the middle of a run: a running
//! worker keeps its token.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The id of the entry that a setup from before saved entries has.
pub const DEFAULT: &str = "default";

/// On an account that only jazari uses, a window at this percent or more counts as full before a
/// task starts, so a run rarely hits the limit in the middle and loses its uncommitted work.
pub const FULL_PCT: f64 = 95.0;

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

/// What `telegram token <name>` changed.
#[derive(Debug, PartialEq)]
pub struct NewBotToken {
    /// The saved bot's id and name.
    pub id: String,
    pub name: String,
    /// The @username that Telegram gave for the new token.
    pub username: String,
    /// True when the new token is for the same Telegram bot, so the paired chat stays. False when
    /// jazari had no bot id or @username to compare, so the caller removes the pairing.
    pub keeps_pairing: bool,
}

/// Gives the saved bot `name` a new token, for example after `/revoke` in @BotFather. `me` asks
/// Telegram which bot a token belongs to, and `store` saves the token of a saved bot's id.
/// A token of another bot is refused, because the paired chat belongs to the old bot. A bot
/// that was saved without an id or a @username gets the token, and its pairing is removed.
/// Nothing is stored when Telegram does not accept the token or the bot is different.
pub fn replace_bot_token(
    bots: &mut [TelegramBot],
    name: &str,
    secret: &str,
    me: impl FnOnce(&str) -> anyhow::Result<(i64, String)>,
    store: impl FnOnce(&str, &str) -> anyhow::Result<()>,
) -> anyhow::Result<NewBotToken> {
    let i = position(bots, bot_key, name).ok_or_else(|| no_entry("Telegram bot", name, bots.iter().map(|b| b.name.as_str())))?;
    let (bot_id, username) = me(secret).map_err(|e| anyhow::anyhow!("couldn't check the new token with Telegram, so nothing changed: {e}"))?;
    let saved = &bots[i];
    let other_bot = |what: String| anyhow::anyhow!("the new token is for @{username}, but {} is {what}. Nothing changed. To use @{username}, save it as a new bot with `jazari build telegram add <name>`.", saved.name);
    let keeps_pairing = match (saved.bot_id, saved.username.as_deref()) {
        (Some(old), _) if old != bot_id => return Err(other_bot(saved.username.as_deref().map_or_else(|| format!("the bot with the id {old}"), |u| format!("@{u}")))),
        (Some(_), _) => true,
        (None, Some(old)) if !old.eq_ignore_ascii_case(&username) => return Err(other_bot(format!("@{old}"))),
        (None, Some(_)) => true,
        (None, None) => false,
    };
    if let Some(other) = bots.iter().enumerate().find(|(j, b)| *j != i && b.bot_id == Some(bot_id)).map(|(_, b)| b) {
        anyhow::bail!("@{username} is saved already, as {}", other.name);
    }
    store(&bots[i].id, secret)?;
    (bots[i].bot_id, bots[i].username) = (Some(bot_id), Some(username.clone()));
    Ok(NewBotToken { id: bots[i].id.clone(), name: bots[i].name.clone(), username, keeps_pairing })
}

// ---------- the token in use ----------

/// The secret of the token in use for jazari's own model calls on the host (sorting messages,
/// discussions, the checks of the judges, learning, the retro), so all of jazari's usage is on its
/// own tokens. The token in use is the one the supervisor would run the next task on now
/// ([`super::schedule::Outlook::in_use`]), so both always agree. Gives the token's id and its
/// secret. None when no token is stored: the call then uses the founder's own Claude Code login,
/// as before saved tokens.
#[cfg(not(test))]
pub fn host_token() -> Option<(String, String)> {
    let tokens = super::schedule::saved();
    let in_use = super::open().ok().and_then(|store| super::schedule::outlook(&store, &tokens, crate::now()).ok()?.in_use().map(|t| t.id.clone()));
    let id = in_use.or_else(|| tokens.list.first().map(|t| t.id.clone()))?;
    let secret = super::secrets::get(&super::secrets::claude_token_service(&id))?;
    Some((id, secret))
}

/// None in tests, so that a test never reads the Keychain or the real settings.
#[cfg(test)]
pub fn host_token() -> Option<(String, String)> {
    None
}

// ---------- the commands ----------

/// `jazari build claude ...` and `jazari build telegram bots|add|token|pair|use|remove`.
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
    /// A new token for a saved bot, such as after `/revoke` in @BotFather.
    BotToken(String),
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
            ["token", name] => AccountCmd::BotToken(name.to_string()),
            ["pair"] => AccountCmd::PairBot(None),
            ["pair", name] => AccountCmd::PairBot(Some(name.to_string())),
            ["use", name] => AccountCmd::UseBot(name.to_string()),
            ["remove", name] => AccountCmd::RemoveBot(name.to_string()),
            _ => return Err("Usage: /telegram bots|add <name>|token <name>|pair <name>|use <name>|remove <name>".into()),
        })
    }

    /// Whether the change needs Touch ID or the Mac password first: everything that can move
    /// jazari's work to another account or bot, remove one, or change the token of a saved bot.
    /// "Don't use" and turning automatic switching off only make jazari use less, so they are
    /// safe.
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
                | AccountCmd::BotToken(_)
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
        matches!(self, AccountCmd::AddToken { .. } | AccountCmd::AddBot(_) | AccountCmd::BotToken(_) | AccountCmd::PairBot(_))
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
            AccountCmd::BotToken(n) => format!("jazari build telegram token {n}"),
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
            AccountCmd::BotToken(n) => format!("replace the token of the Telegram bot {n}"),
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
    fn the_default_token_keeps_the_old_keychain_service() {
        assert_eq!(super::super::secrets::claude_token_service(DEFAULT), "jazari-claude-token");
        assert_ne!(super::super::secrets::claude_token_service("work"), "jazari-claude-token");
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
        for (line, presence) in [("bots", false), ("add alerts", false), ("token alerts", true), ("pair alerts", false), ("use alerts", true), ("remove alerts", true)] {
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

    /// Two saved bots: `default` is @main_bot with the id 111, and `alerts` is @alerts_bot.
    fn saved_bots() -> Vec<TelegramBot> {
        vec![
            TelegramBot { bot_id: Some(111), username: Some("main_bot".into()), ..default_bot() },
            TelegramBot { id: "alerts".into(), name: "alerts".into(), bot_id: Some(222), username: Some("alerts_bot".into()), ..default_bot() },
        ]
    }

    /// Runs `replace_bot_token` with Telegram's answer `me`, and returns the result and what was
    /// stored.
    fn replace(bots: &mut [TelegramBot], name: &str, me: anyhow::Result<(i64, String)>) -> (anyhow::Result<NewBotToken>, Option<(String, String)>) {
        let mut stored = None;
        let result = replace_bot_token(bots, name, "123:new", |_| me, |id, secret| {
            stored = Some((id.to_string(), secret.to_string()));
            Ok(())
        });
        (result, stored)
    }

    #[test]
    fn a_new_token_for_the_same_bot_is_stored_and_keeps_the_pairing() {
        let mut bots = saved_bots();
        let (result, stored) = replace(&mut bots, "Default", Ok((111, "main_bot".into())));
        assert_eq!(result.unwrap(), NewBotToken { id: DEFAULT.into(), name: "default".into(), username: "main_bot".into(), keeps_pairing: true });
        assert_eq!(stored, Some(("default".into(), "123:new".into())), "the token goes to the saved bot's own service");
        assert_eq!(bots, saved_bots(), "the saved bots don't change");
    }

    #[test]
    fn a_token_of_another_bot_is_refused_and_nothing_is_stored() {
        let mut bots = saved_bots();
        let (result, stored) = replace(&mut bots, "default", Ok((333, "other_bot".into())));
        let e = result.unwrap_err().to_string();
        assert!(e.contains("@other_bot") && e.contains("@main_bot") && e.contains("jazari build telegram add"), "{e}");
        assert_eq!((stored, &bots), (None, &saved_bots()));
        // The token of another saved bot is refused too.
        let (result, stored) = replace(&mut bots, "default", Ok((222, "alerts_bot".into())));
        assert!(result.is_err() && stored.is_none());
        // With no bot id saved, the @username decides.
        let mut bots = vec![TelegramBot { username: Some("main_bot".into()), ..default_bot() }];
        let (result, stored) = replace(&mut bots, "default", Ok((333, "other_bot".into())));
        assert!(result.is_err() && stored.is_none());
        let (result, _) = replace(&mut bots, "default", Ok((111, "Main_Bot".into())));
        assert!(result.unwrap().keeps_pairing);
        assert_eq!(bots[0].bot_id, Some(111), "the bot id is saved for the next time");
    }

    #[test]
    fn a_token_that_telegram_does_not_accept_changes_nothing() {
        let mut bots = saved_bots();
        let (result, stored) = replace(&mut bots, "alerts", Err(anyhow::anyhow!("Telegram refused getMe: Unauthorized")));
        let e = result.unwrap_err().to_string();
        assert!(e.contains("nothing changed") && e.contains("Unauthorized"), "{e}");
        assert_eq!((stored, bots), (None, saved_bots()));
        // A bot that is not saved: Telegram is not asked.
        let mut bots = saved_bots();
        let (result, stored) = replace(&mut bots, "nope", Ok((111, "main_bot".into())));
        assert!(result.unwrap_err().to_string().contains("saved: default, alerts"));
        assert!(stored.is_none());
    }

    #[test]
    fn a_bot_saved_without_an_id_or_a_username_gets_the_token_and_loses_its_pairing() {
        let mut bots = vec![default_bot()];
        let (result, stored) = replace(&mut bots, "default", Ok((111, "main_bot".into())));
        assert!(!result.unwrap().keeps_pairing, "jazari can't tell that it is the same bot, so the old chat is not trusted");
        assert!(stored.is_some());
        assert_eq!((bots[0].bot_id, bots[0].username.as_deref()), (Some(111), Some("main_bot")));
        assert_eq!(AccountCmd::parse_telegram("token alerts").unwrap().cli(), "jazari build telegram token alerts");
        assert!(AccountCmd::BotToken("alerts".into()).terminal_only());
    }
}
