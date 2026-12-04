//! Secrets jazari needs (the Telegram bot token, the paired chat, the Claude login token for
//! workers). On macOS they live in the login Keychain. On Linux and the BSDs they live in the
//! Secret Service (GNOME Keyring or KWallet), reached over D-Bus. An environment variable
//! overrides the store, and is the only place on a system without one. They are never written to
//! jazari's own files.

use std::process::{Command, Stdio};

pub const TELEGRAM_TOKEN: &str = "jazari-telegram-token";
pub const TELEGRAM_CHAT: &str = "jazari-telegram-chat";
pub const CLAUDE_TOKEN: &str = "jazari-claude-token";

/// The Keychain service of a saved entry: the old service for `default`, so a setup from before
/// saved entries keeps working, and `<base>.<id>` for any other entry.
fn entry_service(base: &str, id: &str) -> String {
    if id == super::accounts::DEFAULT { base.to_string() } else { format!("{base}.{id}") }
}

/// The service of the saved Claude token `id`: `jazari-claude-token.work`.
pub fn claude_token_service(id: &str) -> String {
    entry_service(CLAUDE_TOKEN, id)
}

/// The service of the saved Telegram bot `id`'s token.
pub fn telegram_token_service(id: &str) -> String {
    entry_service(TELEGRAM_TOKEN, id)
}

/// The service of the chat that the saved Telegram bot `id` is paired with.
pub fn telegram_chat_service(id: &str) -> String {
    entry_service(TELEGRAM_CHAT, id)
}

/// The environment variable that overrides a Keychain service:
/// `jazari-telegram-token` → `JAZARI_TELEGRAM_TOKEN`, `jazari-claude-token.work` →
/// `JAZARI_CLAUDE_TOKEN_WORK`.
pub fn env_name(service: &str) -> String {
    service.to_ascii_uppercase().replace(['-', '.'], "_")
}

/// The secret, from its environment variable or the Keychain. None when it is set in neither.
pub fn get(service: &str) -> Option<String> {
    if let Some(v) = std::env::var(env_name(service)).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        return Some(v);
    }
    keychain_get(service)
}

#[cfg(target_os = "macos")]
fn keychain_get(service: &str) -> Option<String> {
    let out = Command::new("security").args(["find-generic-password", "-s", service, "-w"]).stderr(Stdio::null()).output().ok()?;
    let v = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn keychain_get(service: &str) -> Option<String> {
    secret_service::get(service)
}

#[cfg(not(unix))]
fn keychain_get(_service: &str) -> Option<String> {
    None
}

/// The attributes that find a jazari entry in the Secret Service: `application jazari` and
/// `service <service>`. Entries saved with `secret-tool` and these attributes are found too.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn attributes(service: &str) -> [(&str, &str); 2] {
    [("application", "jazari"), ("service", service)]
}

/// The Secret Service over D-Bus: GNOME Keyring or KWallet, on Linux and the BSDs. No other
/// program is needed. Reads never ask to unlock the keyring, because the dashboard and the
/// supervisor read secrets in the background; a locked keyring reads as no secret.
#[cfg(all(unix, not(target_os = "macos")))]
mod secret_service {
    use ::secret_service::EncryptionType;
    use ::secret_service::blocking::SecretService;
    use std::collections::HashMap;

    fn connect() -> anyhow::Result<SecretService<'static>> {
        SecretService::connect(EncryptionType::Dh).map_err(|e| anyhow::anyhow!("{e}"))
    }

    fn query(service: &str) -> HashMap<&str, &str> {
        super::attributes(service).into_iter().collect()
    }

    /// Whether a Secret Service answers on the session bus.
    pub fn available() -> bool {
        connect().is_ok()
    }

    pub fn get(service: &str) -> Option<String> {
        let ss = connect().ok()?;
        let found = ss.search_items(query(service)).ok()?;
        let item = found.unlocked.first()?;
        let v = String::from_utf8(item.get_secret().ok()?).ok()?.trim().to_string();
        (!v.is_empty()).then_some(v)
    }

    /// Saves the value in the default collection, and asks the keyring to unlock first when it is
    /// locked. An entry with the same attributes is replaced.
    pub fn set(service: &str, value: &str) -> anyhow::Result<()> {
        let ss = connect()?;
        let collection = ss.get_default_collection().map_err(|e| anyhow::anyhow!("{e}"))?;
        collection.ensure_unlocked().map_err(|e| anyhow::anyhow!("the keyring is locked ({e})"))?;
        collection.create_item(&format!("jazari: {service}"), query(service), value.as_bytes(), true, "text/plain").map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(())
    }

    /// Deletes every entry with the attributes. Returns whether there was one.
    pub fn delete(service: &str) -> anyhow::Result<bool> {
        let Ok(ss) = connect() else { return Ok(false) };
        let found = ss.search_items(query(service)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut removed = false;
        for item in found.unlocked.iter().chain(found.locked.iter()) {
            item.delete().map_err(|e| anyhow::anyhow!("{e}"))?;
            removed = true;
        }
        Ok(removed)
    }
}

/// Stores a value in the Secret Service, then reads it back.
#[cfg(all(unix, not(target_os = "macos")))]
fn secret_service_set(service: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(secret_service::available(), "{}", no_store(service));
    secret_service::set(service, value).map_err(|e| anyhow::anyhow!("couldn't save {service} in the Secret Service ({e}): unlock the keyring, or {}", env_hint(service)))?;
    anyhow::ensure!(keychain_get(service).as_deref() == Some(value), "couldn't read {service} back from the Secret Service: unlock the keyring, or {}", env_hint(service));
    Ok(())
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn secret_service_set(service: &str, _value: &str) -> anyhow::Result<()> {
    anyhow::bail!("{}", no_store(service))
}

/// How to set a secret in the environment instead of a store.
fn env_hint(service: &str) -> String {
    format!("set {} in the environment that runs jazari", env_name(service))
}

/// The error when this system has no secret store that jazari can use.
fn no_store(service: &str) -> String {
    if cfg!(unix) {
        format!("no secret store: start a desktop session with GNOME Keyring or KWallet, or {}", env_hint(service))
    } else {
        format!("no secret store on this system: {}", env_hint(service))
    }
}

/// Whether the environment variable of `service` already holds `value`.
fn env_holds(service: &str, value: &str) -> bool {
    std::env::var(env_name(service)).is_ok_and(|v| v.trim() == value)
}

/// Whether `security -i` can take a value as one plain word: letters, digits and `:_-.`.
fn plain_word(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.'))
}

/// The command for `security -i` that stores `value`. It goes on stdin, so the value never
/// appears in the process list.
fn add_command(user: &str, service: &str, value: &str) -> anyhow::Result<String> {
    anyhow::ensure!(plain_word(service) && plain_word(value), "{service} can't be stored: it may hold only letters, digits and :_-.");
    let user = if plain_word(user) { user } else { "jazari" };
    Ok(format!("add-generic-password -U -a {user} -s {service} -w {value}\n"))
}

/// Stores a value in the Keychain through `security -i` on stdin, or in the Secret Service, then
/// reads it back. When there is no store but the environment variable already holds the value,
/// there is nothing to store, so the entry is saved with its secret in the environment.
pub fn set(service: &str, value: &str) -> anyhow::Result<()> {
    if cfg!(target_os = "macos") {
        let user = std::env::var("USER").unwrap_or_else(|_| "jazari".into());
        let command = add_command(&user, service, value)?;
        let mut child = Command::new("security").arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            std::io::Write::write_all(&mut stdin, command.as_bytes())?;
        }
        let ok = child.wait()?.success() && keychain_get(service).as_deref() == Some(value);
        anyhow::ensure!(ok, "couldn't save {service} in the Keychain");
        return Ok(());
    }
    match secret_service_set(service, value) {
        Err(_) if env_holds(service, value) => Ok(()),
        r => r,
    }
}

/// Removes a value from the Keychain or the Secret Service. Returns whether there was one to
/// remove; a missing one, or a system without a store, is not an error.
pub fn delete(service: &str) -> anyhow::Result<bool> {
    if !cfg!(target_os = "macos") {
        #[cfg(all(unix, not(target_os = "macos")))]
        return secret_service::delete(service);
        #[cfg(not(unix))]
        return Ok(false);
    }
    let removed = Command::new("security").args(["delete-generic-password", "-s", service]).stdout(Stdio::null()).stderr(Stdio::null()).status()?.success();
    Ok(removed)
}

/// How to add a token by hand, so it never shows up in a shell history or a chat.
pub fn how_to_add(service: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("run `security add-generic-password -a \"$USER\" -s {service} -w` in a terminal and paste it when asked")
    } else if cfg!(unix) {
        format!("save it with the `add` command, which keeps it in GNOME Keyring or KWallet, or {}", env_hint(service))
    } else {
        env_hint(service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keychain_command_takes_only_plain_words() {
        assert_eq!(add_command("forhad", TELEGRAM_CHAT, "-1001234").unwrap(), "add-generic-password -U -a forhad -s jazari-telegram-chat -w -1001234\n");
        assert_eq!(add_command("a b", TELEGRAM_CHAT, "42").unwrap(), "add-generic-password -U -a jazari -s jazari-telegram-chat -w 42\n");
        for bad in ["", "two words", "x\nadd-generic-password -s other -w y", "q\"uote"] {
            assert!(add_command("u", TELEGRAM_CHAT, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_secret_service_entry_is_found_by_application_and_service() {
        assert_eq!(attributes("jazari-claude-token.work"), [("application", "jazari"), ("service", "jazari-claude-token.work")]);
    }

    #[test]
    fn each_service_has_an_environment_override() {
        assert_eq!(env_name(TELEGRAM_TOKEN), "JAZARI_TELEGRAM_TOKEN");
        assert_eq!(env_name(CLAUDE_TOKEN), "JAZARI_CLAUDE_TOKEN");
        assert!(how_to_add(TELEGRAM_TOKEN).contains(if cfg!(target_os = "macos") { TELEGRAM_TOKEN } else { "JAZARI_TELEGRAM_TOKEN" }));
        if cfg!(all(unix, not(target_os = "macos"))) {
            assert!(how_to_add(TELEGRAM_TOKEN).contains("JAZARI_TELEGRAM_TOKEN"));
        }
    }

    #[test]
    fn each_saved_entry_has_its_own_service_and_default_keeps_the_old_one() {
        assert_eq!(claude_token_service("default"), CLAUDE_TOKEN);
        assert_eq!(claude_token_service("work"), "jazari-claude-token.work");
        assert_eq!(telegram_token_service("default"), TELEGRAM_TOKEN);
        assert_eq!(telegram_token_service("alerts-2"), "jazari-telegram-token.alerts-2");
        assert_eq!(telegram_chat_service("default"), TELEGRAM_CHAT);
        assert_eq!(telegram_chat_service("alerts-2"), "jazari-telegram-chat.alerts-2");
        assert_eq!(env_name(&claude_token_service("work")), "JAZARI_CLAUDE_TOKEN_WORK");
        assert_eq!(env_name(&telegram_chat_service("alerts-2")), "JAZARI_TELEGRAM_CHAT_ALERTS_2");
        // Every service name is one plain word, so `security -i` can take it.
        assert!(add_command("u", &claude_token_service("work"), "x").is_ok());
    }
}
