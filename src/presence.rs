//! A check that the user is at the computer before the dashboard allows a session's tool call or
//! answers its question: Touch ID or the Mac password on macOS, the desktop's polkit password
//! dialog on Linux. A session can type into the dashboard (for example
//! with `tmux send-keys`), but it cannot pass this check. A deny needs no check, because a deny is
//! always safe.
//!
//! The check is off unless `touch_id` is true in `settings.json` ([`on`]). While it is off, every
//! check passes at once, and the screens leave out the sentences about it ([`text`]). Then only
//! the text rules of the risk check stop a session that writes to jazari's answer files or types
//! into the dashboard.

/// Whether the check is turned on (`touch_id` in `settings.json`). Tests never read the
/// machine's settings, so for them it is off.
pub fn on() -> bool {
    !cfg!(test) && crate::settings::touch_id()
}

/// Whether this machine can check that the user is present. Where it can't, the dashboard offers
/// only deny. While the check is off, it is true: every check passes at once.
pub fn available() -> bool {
    !on() || imp::available()
}

/// Asks for Touch ID or the password, showing `reason`. Blocks until the user answers, so run it
/// on a thread. True only when the check passed; a cancel, a failure or a timeout is false.
/// While the check is off, it is true at once.
pub fn confirm(reason: &str) -> bool {
    !on() || imp::confirm(reason)
}

/// The check for a path that a Claude session can run itself: an instruction from a session,
/// `jazari ask`, a piped build shell, or `jazari build claude|telegram`. It ignores the off
/// setting, because there it is the user's own step: while the check is off, these paths act as
/// on a computer that can't ask, so the request waits for the user outside the session.
pub fn strict_available() -> bool {
    on() && imp::available()
}

/// [`confirm`] for the paths of [`strict_available`]: false while the check is off.
pub fn strict_confirm(reason: &str) -> bool {
    on() && imp::confirm(reason)
}

/// A screen text as the user should read it: while the check is off, the sentences about Touch ID
/// or the password are left out.
pub fn text(s: &str) -> String {
    if on() { s.to_string() } else { without_check(s) }
}

/// `s` without its sentences that name Touch ID.
fn without_check(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while !rest.is_empty() {
        let end = rest.find(". ").map_or(rest.len(), |i| i + 2);
        let (sentence, tail) = rest.split_at(end);
        if !sentence.contains("Touch ID") {
            out.push_str(sentence);
        }
        rest = tail;
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_without_the_check_drops_only_the_sentences_about_it() {
        let s = "Checks each tool call. Turning it off asks for Touch ID or your password. It runs fast.";
        assert_eq!(super::without_check(s), "Checks each tool call. It runs fast.");
        assert_eq!(super::without_check("Turning it off asks for Touch ID or your password."), "");
        assert_eq!(super::without_check("No check here."), "No check here.");
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    /// The longest the dashboard waits for the user to confirm.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(120);

    pub fn available() -> bool {
        // SAFETY: a new context, asked whether the owner's authentication can run.
        unsafe { LAContext::new().canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication).is_ok() }
    }

    pub fn confirm(reason: &str) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        let reply = RcBlock::new(move |ok: Bool, _: *mut NSError| {
            let _ = tx.send(ok.as_bool());
        });
        // SAFETY: the context and the reason live until the reply arrives or the wait ends.
        let context = unsafe { LAContext::new() };
        let reason = NSString::from_str(reason);
        unsafe { context.evaluatePolicy_localizedReason_reply(LAPolicy::DeviceOwnerAuthentication, &reason, &reply) };
        let ok = rx.recv_timeout(WAIT).unwrap_or(false);
        if !ok {
            // SAFETY: ends a check that is still on screen after a timeout.
            unsafe { context.invalidate() };
        }
        ok
    }
}

/// Linux: the desktop's polkit password dialog, which `pkexec` opens. It asks for the password of
/// an administrator (or a fingerprint, where the system offers one), the same dialog as other
/// "Authentication required" prompts. A session can type into the terminal, but it can't answer
/// this dialog. `pkexec` runs `true` once the password is right, so a pass changes nothing.
#[cfg(target_os = "linux")]
mod imp {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// The longest the dashboard waits for the user to confirm.
    const WAIT: Duration = Duration::from_secs(120);

    /// The command that `pkexec` runs after the password is right. It does nothing.
    const NOTHING: &str = "/usr/bin/true";

    pub fn available() -> bool {
        let desktop = ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()));
        // SAFETY: getuid has no preconditions.
        let root = unsafe { libc::getuid() } == 0;
        desktop && !root && on_path("pkexec") && std::path::Path::new(NOTHING).exists()
    }

    /// Whether `name` is a file in one of the folders of `PATH`.
    fn on_path(name: &str) -> bool {
        std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
    }

    pub fn confirm(_reason: &str) -> bool {
        let mut command = Command::new("pkexec");
        command.arg(NOTHING).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // A new session has no terminal, so pkexec can't fall back to asking for the password in
        // the dashboard's terminal: only the desktop dialog can answer.
        // SAFETY: setsid is async-signal-safe and runs in the child before exec.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let Ok(mut child) = command.spawn() else { return false };
        let end = Instant::now() + WAIT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }
}

/// Windows and the other systems have no standard check of this kind yet.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod imp {
    pub fn available() -> bool {
        false
    }

    pub fn confirm(_: &str) -> bool {
        false
    }
}
