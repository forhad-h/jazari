//! Authenticator codes (TOTP, RFC 6238): the second factor for a tier 2 instruction from a founder
//! session when this computer has no Touch ID or polkit dialog, and for a Telegram confirm card.
//! The founder types the current 6-digit code from an authenticator app into the paired Telegram
//! chat or into jazari's own prompt (the dashboard or the build shell), never into the Claude
//! session.
//!
//! Each code is HMAC-SHA1 over a 30-second step, 6 digits, and one step of clock drift either way
//! is accepted. A code works once: after a step is used, that step and every older step are refused,
//! so a code that someone saw can't be used again. A used code also stays bound to the request it
//! confirmed, so the refusal can say that it confirmed another request.
//!
//! A confirmation from Telegram also needs a PIN or passphrase that the founder remembers, because
//! one phone holds both Telegram and the authenticator app. jazari keeps only a slow argon2id hash
//! of the PIN, beside the secret.
//!
//! The secret lives in the macOS Keychain, or in a file under jazari's data folder that only the
//! user can read (mode 0600) on Linux and Windows. Any process of the same user can read that file,
//! and on macOS any process of the user can read the Keychain entry with the `security` tool. So on
//! its own a code proves only that someone has the authenticator app or the secret. Telegram and
//! jazari's own prompt add that a person acted.

use hmac::{Hmac, KeyInit, Mac};

/// The length of one step, in seconds.
pub const STEP: u64 = 30;
/// How many digits a code has.
pub const DIGITS: u32 = 6;
/// The Keychain service of the secret on macOS.
pub const SERVICE: &str = "jazari-totp-secret";
/// The bytes of a new secret: 160 bits, as RFC 4226 recommends.
const SECRET_LEN: usize = 20;

/// The HOTP value (RFC 4226) of `counter`, with [`DIGITS`] digits.
pub fn hotp(secret: &[u8], counter: u64) -> u32 {
    let mut mac = <Hmac<sha1::Sha1> as KeyInit>::new_from_slice(secret).expect("HMAC takes a key of any length");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let at = (digest[digest.len() - 1] & 0x0f) as usize;
    let bin = u32::from_be_bytes([digest[at] & 0x7f, digest[at + 1], digest[at + 2], digest[at + 3]]);
    bin % 10u32.pow(DIGITS)
}

/// The step that the unix time `now` is in.
pub fn step_of(now: f64) -> u64 {
    (now.max(0.0) as u64) / STEP
}

/// The code for the step `step`, with its leading zeros.
pub fn code_for(secret: &[u8], step: u64) -> String {
    format!("{:0width$}", hotp(secret, step), width = DIGITS as usize)
}

/// The code at the unix time `now`.
#[cfg(test)]
pub fn code_at(secret: &[u8], now: f64) -> String {
    code_for(secret, step_of(now))
}

/// Whether two strings are the same, in a time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The step whose code is `code`: the current step, or one step before or after it for clock
/// drift. Spaces in the code are ignored, so "123 456" counts. None when no step matches.
pub fn matching_step(secret: &[u8], code: &str, now: f64) -> Option<u64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let now = step_of(now);
    // Every candidate is compared, so the time taken does not show which step matched.
    [now.saturating_sub(1), now, now + 1].into_iter().fold(None, |found, s| if same(&code_for(secret, s), &code) { Some(s) } else { found })
}

/// The pending request that a code confirms.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    /// The request's id, such as `M54`.
    pub id: String,
    /// When the request expires.
    pub expires: f64,
}

/// What came of a code.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// The code is right and was not used before. It is now used, for this request.
    Ok { step: u64 },
    /// No step matches the code.
    Wrong,
    /// The code, or a newer one, already confirmed this same request.
    Reused,
    /// The code, or a newer one, already confirmed another request.
    OtherRequest(String),
    /// The request expired before the code came.
    Expired,
    /// No secret is set up.
    NotSetUp,
}

impl Check {
    /// What the founder reads about a code that did not work.
    pub fn refusal(&self) -> Option<String> {
        Some(match self {
            Check::Ok { .. } => return None,
            Check::Wrong => "That code is wrong. Type the current 6-digit code from your authenticator app.".into(),
            Check::Reused => "That code was used already. Wait for the next code, then type it.".into(),
            Check::OtherRequest(by) => format!("That code confirmed {by} already. Wait for the next code, then type it."),
            Check::Expired => "This request expired, so nothing changed. Ask again from the session.".into(),
            Check::NotSetUp => "No authenticator is set up. Run `jazari build totp setup` at the computer first.".into(),
        })
    }
}

/// Checks `code` for `request`. `claim` marks a step as used for a request. It returns None when
/// it marked the step now, or the request that used this step or a newer one already. The claim
/// must be one atomic step in the store, so two processes can't both use the same code.
pub fn verify(secret: Option<&[u8]>, request: &Pending, code: &str, now: f64, claim: impl FnOnce(u64, &str) -> anyhow::Result<Option<String>>) -> anyhow::Result<Check> {
    let Some(secret) = secret else { return Ok(Check::NotSetUp) };
    if now >= request.expires {
        return Ok(Check::Expired);
    }
    let Some(step) = matching_step(secret, code, now) else { return Ok(Check::Wrong) };
    Ok(match claim(step, &request.id)? {
        None => Check::Ok { step },
        Some(by) if by == request.id => Check::Reused,
        Some(by) => Check::OtherRequest(by),
    })
}

// ---------- the secret ----------

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding, as authenticator apps take it.
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = u64::from_be_bytes([0, 0, 0, buf[0], buf[1], buf[2], buf[3], buf[4]]);
        let chars = (chunk.len() * 8).div_ceil(5);
        for i in 0..chars {
            out.push(BASE32[((n >> (35 - i * 5)) & 31) as usize] as char);
        }
    }
    out
}

/// Reads base32, in any case, with or without spaces and padding. None for any other character.
pub fn from_base32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let v = BASE32.iter().position(|b| *b as char == c.to_ascii_uppercase())? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The `otpauth://` link that an authenticator app reads from a QR code or takes as text.
pub fn otpauth_uri(secret: &[u8], account: &str) -> String {
    let account: String = account.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
    format!("otpauth://totp/jazari:{account}?secret={}&issuer=jazari&algorithm=SHA1&digits={DIGITS}&period={STEP}", base32(secret))
}

/// A new random secret.
pub fn new_secret() -> Vec<u8> {
    let mut buf = vec![0u8; SECRET_LEN];
    random(&mut buf);
    buf
}

/// Random bytes from /dev/urandom, or from the keys that the standard library takes from the
/// system's random source for each `RandomState` (Windows).
fn random(buf: &mut [u8]) {
    if std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, buf)).is_ok() {
        return;
    }
    use std::hash::{BuildHasher, Hasher};
    for chunk in buf.chunks_mut(8) {
        let n = std::collections::hash_map::RandomState::new().build_hasher().finish();
        chunk.copy_from_slice(&n.to_le_bytes()[..chunk.len()]);
    }
}

/// Where the secret is kept off macOS: a file in jazari's data folder that only the user can read.
pub fn secret_file(data: &std::path::Path) -> std::path::PathBuf {
    data.join("totp.key")
}

/// The secret, when one is set up. It is never read from an environment variable, because a
/// session could set one for the jazari command that it runs and then make its own codes.
pub fn load() -> Option<Vec<u8>> {
    load_from(&crate::data_dir())
}

fn load_from(data: &std::path::Path) -> Option<Vec<u8>> {
    if cfg!(target_os = "macos") {
        return keychain_get().and_then(|s| from_base32(&s)).filter(|s| !s.is_empty());
    }
    read_file(&secret_file(data))
}

/// Reads the secret file. On Unix a file that other users can read or write is refused, because
/// the secret in it is no longer the user's alone.
fn read_file(path: &std::path::Path) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(path).ok()?.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    from_base32(std::fs::read_to_string(path).ok()?.trim()).filter(|s| !s.is_empty())
}

/// Saves `secret` in place of any older one: in the Keychain on macOS, otherwise in the 0600 file.
pub fn save(secret: &[u8]) -> anyhow::Result<()> {
    save_to(&crate::data_dir(), secret)
}

fn save_to(data: &std::path::Path, secret: &[u8]) -> anyhow::Result<()> {
    if cfg!(target_os = "macos") {
        return crate::jazari::secrets::set(SERVICE, &base32(secret));
    }
    write_file(&secret_file(data), &base32(secret))
}

/// Writes the secret file so that only the user can read it, through a new file that replaces the
/// old one, so the secret is never in a file with wider rights.
fn write_file(path: &std::path::Path, text: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("key.new");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Removes the secret. Returns whether there was one.
pub fn remove() -> anyhow::Result<bool> {
    if cfg!(target_os = "macos") {
        return crate::jazari::secrets::delete(SERVICE);
    }
    let path = secret_file(&crate::data_dir());
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Whether a secret is set up.
pub fn is_set_up() -> bool {
    load().is_some()
}

/// The secret from the Keychain, without the environment override that other secrets have.
fn keychain_get() -> Option<String> {
    keychain_get_service(SERVICE)
}

/// A Keychain entry, without the environment override that other secrets have.
#[cfg(target_os = "macos")]
fn keychain_get_service(service: &str) -> Option<String> {
    let out = std::process::Command::new("security").args(["find-generic-password", "-s", service, "-w"]).stderr(std::process::Stdio::null()).output().ok()?;
    let v = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

#[cfg(not(target_os = "macos"))]
fn keychain_get_service(_service: &str) -> Option<String> {
    None
}

// ---------- the PIN ----------

/// The Keychain service of the PIN's hash on macOS.
pub const PIN_SERVICE: &str = "jazari-pin-hash";
/// The fewest characters a PIN or passphrase has.
pub const PIN_MIN: usize = 6;
/// argon2id's cost for a PIN: 19 MiB of memory, 2 passes, 1 lane, as OWASP recommends.
const PIN_COST: (u32, u32, u32) = (19 * 1024, 2, 1);

/// The record that jazari keeps of a PIN: `argon2id$<memory>$<passes>$<lanes>$<salt>$<hash>`,
/// with the salt and the hash in base32. The PIN itself is never kept.
pub fn pin_record(pin: &str) -> anyhow::Result<String> {
    pin_record_with(pin, PIN_COST)
}

/// [`pin_record`] with another cost, so tests stay fast.
pub fn pin_record_with(pin: &str, cost: (u32, u32, u32)) -> anyhow::Result<String> {
    anyhow::ensure!(pin.chars().count() >= PIN_MIN, "A PIN or passphrase needs at least {PIN_MIN} characters.");
    anyhow::ensure!(!pin.chars().any(char::is_control), "A PIN can't hold control characters.");
    let mut salt = [0u8; 16];
    random(&mut salt);
    let hash = argon2id(pin.as_bytes(), &salt, cost)?;
    Ok(format!("argon2id${}${}${}${}${}", cost.0, cost.1, cost.2, base32(&salt), base32(&hash)))
}

fn argon2id(pin: &[u8], salt: &[u8], (m, t, p): (u32, u32, u32)) -> anyhow::Result<[u8; 32]> {
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    let blocks = vec![argon2::Block::new(); params.block_count()];
    let mut out = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into_with_memory(pin, salt, &mut out, blocks)
        .map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(out)
}

/// Whether `pin` matches the record. A record that can't be read never matches.
pub fn pin_matches(record: &str, pin: &str) -> bool {
    let parts: Vec<&str> = record.trim().split('$').collect();
    let [kind, m, t, p, salt, hash] = parts.as_slice() else { return false };
    let (Ok(m), Ok(t), Ok(p), Some(salt), Some(want)) = (m.parse(), t.parse(), p.parse(), from_base32(salt), from_base32(hash)) else { return false };
    // argon2 itself refuses a cost below these minimums.
    if *kind != "argon2id" || m < 8 || t < 1 || want.len() != 32 {
        return false;
    }
    let Ok(got) = argon2id(pin.as_bytes(), &salt, (m, t, p)) else { return false };
    got.iter().zip(want.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// The PIN's record, when a PIN is set: in the Keychain on macOS, otherwise in a 0600 file.
pub fn load_pin() -> Option<String> {
    if cfg!(target_os = "macos") {
        return keychain_get_service(PIN_SERVICE);
    }
    let path = crate::data_dir().join("pin.hash");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(&path).ok()?.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Saves a PIN's record in place of any older one.
pub fn save_pin(record: &str) -> anyhow::Result<()> {
    if cfg!(target_os = "macos") {
        return crate::jazari::secrets::set(PIN_SERVICE, record);
    }
    write_file(&crate::data_dir().join("pin.hash"), record)
}

/// Removes the PIN's record. Returns whether there was one.
pub fn remove_pin() -> anyhow::Result<bool> {
    if cfg!(target_os = "macos") {
        return crate::jazari::secrets::delete(PIN_SERVICE);
    }
    match std::fs::remove_file(crate::data_dir().join("pin.hash")) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The QR code of `text` as Unicode half blocks, two rows of modules per line of text, with the
/// quiet zone around it. Light text on a dark terminal shows it in the colors that phones read.
pub fn qr(text: &str) -> Option<String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(code.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).quiet_zone(true).build())
}

/// What setup shows once: a QR code to scan with the phone, and the key and the link for typing
/// in by hand.
pub fn setup_text(secret: &[u8], account: &str) -> String {
    let grouped: Vec<String> = base32(secret).as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    let uri = otpauth_uri(secret, account);
    let qr = qr(&uri).map(|q| format!("Scan this QR code with your authenticator app:\n\n{q}\n")).unwrap_or_default();
    format!(
        "{qr}Or add this key by hand (time-based, 6 digits, 30 seconds):\n\n  {}\n\nOr open this link:\n\n  {uri}\n\nThe key is shown only now. jazari asks for the current code before it confirms a request from a session.",
        grouped.join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The RFC 6238 test secret for SHA-1.
    const RFC: &[u8] = b"12345678901234567890";

    /// A used-code memory like the store's: the newest used step and its request.
    fn memory() -> RefCell<Vec<(u64, String)>> {
        RefCell::new(Vec::new())
    }

    fn claim(used: &RefCell<Vec<(u64, String)>>) -> impl FnOnce(u64, &str) -> anyhow::Result<Option<String>> + '_ {
        move |step, request| {
            let mut used = used.borrow_mut();
            if let Some((_, by)) = used.iter().filter(|(s, _)| *s >= step).max_by_key(|(s, _)| *s) {
                return Ok(Some(by.clone()));
            }
            used.push((step, request.to_string()));
            Ok(None)
        }
    }

    fn request(id: &str, expires: f64) -> Pending {
        Pending { id: id.into(), expires }
    }

    #[test]
    fn codes_match_the_rfc_6238_vectors() {
        // The last six digits of the RFC's eight-digit SHA-1 values.
        for (t, want) in [(59.0, "287082"), (1_111_111_109.0, "081804"), (1_111_111_111.0, "050471"), (1_234_567_890.0, "005924"), (2_000_000_000.0, "279037"), (20_000_000_000.0, "353130")] {
            assert_eq!(code_at(RFC, t), want, "t={t}");
        }
        assert_eq!(hotp(RFC, 0), 755_224, "RFC 4226 counter 0");
        assert_eq!(hotp(RFC, 9), 520_489, "RFC 4226 counter 9");
    }

    #[test]
    fn a_correct_code_confirms_once() {
        let used = memory();
        let now = 1_796_600_000.0;
        let code = code_at(RFC, now);
        let r = request("M54", now + 900.0);
        assert_eq!(verify(Some(RFC), &r, &code, now, claim(&used)).unwrap(), Check::Ok { step: step_of(now) });
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert_eq!(verify(Some(RFC), &r, &spaced, now + 1.0, claim(&used)).unwrap(), Check::Reused, "a reused code");
    }

    #[test]
    fn a_wrong_code_is_refused_and_uses_nothing() {
        let used = memory();
        let now = 1_796_600_000.0;
        let r = request("M54", now + 900.0);
        let right = code_at(RFC, now);
        let wrong = format!("{:06}", (right.parse::<u32>().unwrap() + 1) % 1_000_000);
        for bad in [wrong.as_str(), "12345", "1234567", "abcdef", ""] {
            assert_eq!(verify(Some(RFC), &r, bad, now, claim(&used)).unwrap(), Check::Wrong, "{bad:?}");
        }
        assert!(used.borrow().is_empty());
        assert_eq!(verify(Some(RFC), &r, &right, now, claim(&used)).unwrap(), Check::Ok { step: step_of(now) }, "the right code still works");
        assert!(Check::Wrong.refusal().unwrap().contains("wrong"));
    }

    #[test]
    fn one_step_of_clock_drift_is_accepted_and_two_are_not() {
        let now = 1_796_600_015.0;
        let r = request("M54", now + 900.0);
        for drift in [-1i64, 1] {
            let used = memory();
            let code = code_for(RFC, (step_of(now) as i64 + drift) as u64);
            assert!(matches!(verify(Some(RFC), &r, &code, now, claim(&used)).unwrap(), Check::Ok { .. }), "drift {drift}");
        }
        for drift in [-2i64, 2] {
            let code = code_for(RFC, (step_of(now) as i64 + drift) as u64);
            assert_eq!(verify(Some(RFC), &r, &code, now, claim(&memory())).unwrap(), Check::Wrong, "drift {drift}");
        }
    }

    #[test]
    fn a_code_that_confirmed_another_request_is_refused() {
        let used = memory();
        let now = 1_796_600_000.0;
        let code = code_at(RFC, now);
        assert!(matches!(verify(Some(RFC), &request("M54", now + 900.0), &code, now, claim(&used)).unwrap(), Check::Ok { .. }));
        let other = verify(Some(RFC), &request("M55", now + 900.0), &code, now + 2.0, claim(&used)).unwrap();
        assert_eq!(other, Check::OtherRequest("M54".into()));
        assert!(other.refusal().unwrap().contains("M54"));
        let older = code_for(RFC, step_of(now) - 1);
        assert_eq!(verify(Some(RFC), &request("M55", now + 900.0), &older, now + 2.0, claim(&used)).unwrap(), Check::OtherRequest("M54".into()), "an older step after a newer one is used");
        let next = code_for(RFC, step_of(now) + 1);
        assert!(matches!(verify(Some(RFC), &request("M55", now + 900.0), &next, now + 31.0, claim(&used)).unwrap(), Check::Ok { .. }), "the next code works");
    }

    #[test]
    fn an_expired_request_takes_no_code() {
        let used = memory();
        let now = 1_796_600_000.0;
        assert_eq!(verify(Some(RFC), &request("M54", now), &code_at(RFC, now), now, claim(&used)).unwrap(), Check::Expired);
        assert!(used.borrow().is_empty(), "the code stays unused");
        assert_eq!(verify(None, &request("M54", now + 1.0), "123456", now, claim(&used)).unwrap(), Check::NotSetUp);
    }

    #[test]
    fn base32_round_trips_and_reads_what_apps_show() {
        assert_eq!(base32(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(from_base32("mzxw 6ytb oi==").unwrap(), b"foobar");
        assert_eq!(from_base32("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap(), RFC);
        assert!(from_base32("MZ1W").is_none(), "1 is not base32");
        let s = new_secret();
        assert_eq!(s.len(), 20);
        assert_ne!(s, new_secret());
        assert_eq!(from_base32(&base32(&s)).unwrap(), s);
        let uri = otpauth_uri(RFC, "my mac");
        assert_eq!(uri, "otpauth://totp/jazari:mymac?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=jazari&algorithm=SHA1&digits=6&period=30");
        let text = setup_text(RFC, "mac");
        assert!(text.contains("GEZD GNBV") && text.contains(&otpauth_uri(RFC, "mac")), "{text}");
        let qr = qr(&otpauth_uri(RFC, "mac")).unwrap();
        assert!(text.contains(&qr) && qr.lines().count() > 20 && qr.contains('▀'), "a scannable code: {qr}");
        let widths: std::collections::HashSet<usize> = qr.lines().map(|l| l.chars().count()).collect();
        assert_eq!(widths.len(), 1, "every line has the same width");
    }

    /// A cheap cost, so the tests stay fast; the real cost is [`PIN_COST`].
    const CHEAP: (u32, u32, u32) = (8, 1, 1);

    #[test]
    fn a_pin_is_kept_only_as_a_slow_hash() {
        let record = pin_record_with("correct horse", CHEAP).unwrap();
        assert!(record.starts_with("argon2id$8$1$1$") && !record.contains("correct"), "{record}");
        assert!(pin_matches(&record, "correct horse"));
        assert!(!pin_matches(&record, "correct horsE"));
        assert!(!pin_matches(&record, ""));
        assert_ne!(record, pin_record_with("correct horse", CHEAP).unwrap(), "each record has its own salt");
        assert!(pin_record_with("12345", CHEAP).is_err(), "too short");
        assert!(pin_record_with("123456\n", CHEAP).is_err(), "a control character");
        for bad in ["", "argon2i$8$1$1$AA$BB", "argon2id$x$1$1$AA$BB", "argon2id$8$1$1$AA"] {
            assert!(!pin_matches(bad, "correct horse"), "{bad}");
        }
        let real = pin_record("123456").unwrap();
        assert!(real.starts_with("argon2id$19456$2$1$") && pin_matches(&real, "123456"), "the real cost: {real}");
    }

    #[cfg(unix)]
    #[test]
    fn the_secret_file_is_only_the_user_s() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("jazari-totp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = secret_file(&dir);
        write_file(&path, &base32(RFC)).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read_file(&path).unwrap(), RFC);
        write_file(&path, &base32(b"another")).unwrap();
        assert_eq!(read_file(&path).unwrap(), b"another", "a reset replaces the secret");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_file(&path).is_none(), "a file that others can read is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
