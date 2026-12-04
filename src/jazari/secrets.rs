//! Secrets jazari needs (the Telegram bot token, the paired chat, the Claude login token for
//! workers). On macOS they live in the login Keychain. On Linux and the BSDs they live in the
//! Secret Service (GNOME Keyring or KWallet) through `secret-tool`. An environment variable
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
    let out = Command::new("secret-tool").args(secret_tool_args("lookup", service)).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let v = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

#[cfg(not(unix))]
fn keychain_get(_service: &str) -> Option<String> {
    None
}

/// The arguments of `secret-tool` for one entry. The attributes `application jazari` and
/// `service <service>` find the entry again; `store` also gets a label that the keyring app shows.
fn secret_tool_args(action: &str, service: &str) -> Vec<String> {
    let mut args = vec![action.to_string()];
    if action == "store" {
        args.extend(["--label".to_string(), format!("jazari: {service}")]);
    }
    args.extend(["application", "jazari", "service", service].map(String::from));
    args
}

/// Stores a value in the Secret Service through `secret-tool store`, with the value on stdin so
/// that it never appears in the process list. Then it reads the value back.
#[cfg(all(unix, not(target_os = "macos")))]
fn secret_service_set(service: &str, value: &str) -> anyhow::Result<()> {
    let child = Command::new("secret-tool").args(secret_tool_args("store", service)).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => anyhow::bail!("{}", no_store(service)),
        Err(e) => return Err(e.into()),
    };
    if let Some(mut stdin) = child.stdin.take() {
        std::io::Write::write_all(&mut stdin, value.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
    anyhow::ensure!(out.status.success(), "couldn't save {service} in the Secret Service ({why}): unlock the keyring, or {}", env_hint(service));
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
        format!("no secret store: install `secret-tool` (Debian and Ubuntu: `sudo apt install libsecret-tools`), or {}", env_hint(service))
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
        if !cfg!(unix) || keychain_get(service).is_none() {
            return Ok(false);
        }
        let cleared = Command::new("secret-tool").args(secret_tool_args("clear", service)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?.success();
        return Ok(cleared);
    }
    let removed = Command::new("security").args(["delete-generic-password", "-s", service]).stdout(Stdio::null()).stderr(Stdio::null()).status()?.success();
    Ok(removed)
}

/// How to add a token by hand, so it never shows up in a shell history or a chat.
pub fn how_to_add(service: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("run `security add-generic-password -a \"$USER\" -s {service} -w` in a terminal and paste it when asked")
    } else if cfg!(unix) {
        format!("run `secret-tool store --label 'jazari: {service}' application jazari service {service}` in a terminal and paste it when asked, or {}", env_hint(service))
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
        assert_eq!(secret_tool_args("lookup", "jazari-claude-token.work"), ["lookup", "application", "jazari", "service", "jazari-claude-token.work"]);
        assert_eq!(secret_tool_args("clear", TELEGRAM_CHAT), ["clear", "application", "jazari", "service", TELEGRAM_CHAT]);
        assert_eq!(
            secret_tool_args("store", TELEGRAM_TOKEN),
            ["store", "--label", "jazari: jazari-telegram-token", "application", "jazari", "service", TELEGRAM_TOKEN]
        );
    }

    #[test]
    fn each_service_has_an_environment_override() {
        assert_eq!(env_name(TELEGRAM_TOKEN), "JAZARI_TELEGRAM_TOKEN");
        assert_eq!(env_name(CLAUDE_TOKEN), "JAZARI_CLAUDE_TOKEN");
        assert!(how_to_add(TELEGRAM_TOKEN).contains(if cfg!(unix) { TELEGRAM_TOKEN } else { "JAZARI_TELEGRAM_TOKEN" }));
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
