//! Images attached to a message for a session (`t`, then `ctrl+v` or a pasted image path).
//!
//! The message itself stays in memory (see `channel`), but an image can't travel that way: Claude
//! opens it with its Read tool. So each image is saved as a file under
//! `<data dir>/attachments/<session>/`, private to the user, and the message names its path.
//! Files older than [`KEEP_FOR`] are removed when the dashboard starts.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The most images one message takes.
pub const MAX_IMAGES: usize = 5;
/// The largest image one message takes, in bytes.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
/// How long a saved image is kept: long enough for a session to read it.
const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
/// The longest a clipboard tool may take.
const TOOL_WAIT: Duration = Duration::from_secs(5);

/// What the clipboard holds.
#[derive(Debug, PartialEq)]
pub enum Clip {
    /// Image bytes (PNG from every clipboard tool).
    Image(Vec<u8>),
    Text(String),
    /// Nothing that can be pasted, and why.
    Empty(&'static str),
}

/// Reads the clipboard. The dashboard's reads the system clipboard; tests give their own.
pub type ReadFn = dyn Fn() -> Clip + Send + Sync;

/// Where attachments are kept.
pub fn dir() -> PathBuf {
    crate::data_dir().join("attachments")
}

/// The chip that stands for image `id` in the message box.
pub fn chip(id: usize) -> String {
    format!("[Image #{id}]")
}

/// The file type of image bytes, from their first bytes, or None when they aren't an image jazari
/// attaches.
pub fn kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Why `bytes` can't be attached, if they can't.
pub fn refusal(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_BYTES {
        return Some(format!("that image is {:.1} MB; the limit is {} MB", bytes.len() as f64 / 1e6, MAX_BYTES / (1024 * 1024)));
    }
    kind(bytes).is_none().then(|| "that isn't a PNG, JPEG, GIF or WebP image".to_string())
}

fn valid_session(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Saves image bytes for `session` under `root` with a new name, and returns the file's absolute
/// path. On Unix the folder is 0700 and the file 0600.
pub fn save(root: &Path, session: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(valid_session(session), "not a session id: {session:?}");
    if let Some(why) = refusal(bytes) {
        anyhow::bail!(why);
    }
    let ext = kind(bytes).unwrap_or("png");
    let folder = root.join(session);
    std::fs::create_dir_all(&folder)?;
    private_dir(root);
    private_dir(&folder);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    for n in 1..1000 {
        let path = folder.join(format!("{stamp}-{n}.{ext}"));
        match create_private(&path) {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, bytes)?;
                return Ok(std::path::absolute(&path).unwrap_or(path));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("couldn't find a free file name in {}", folder.display())
}

#[cfg(unix)]
fn private_dir(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn private_dir(_: &Path) {}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// The image file that pasted text names, as a terminal pastes a file dropped on it: a path
/// (absolute, or starting with `~/`), maybe quoted, maybe a `file://` URL, maybe with `\ ` for
/// spaces. None unless the file exists and has an image extension.
pub fn pasted_path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    if text.contains('\n') {
        return None;
    }
    let text = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\''))
        .or_else(|| text.strip_prefix('"').and_then(|t| t.strip_suffix('"')))
        .unwrap_or(text);
    let text = text.strip_prefix("file://").unwrap_or(text);
    let text = text.replace("\\ ", " ").replace("%20", " ");
    let path = match text.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()?.join(rest),
        None => PathBuf::from(&text),
    };
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
    (image && path.is_absolute() && path.is_file()).then_some(path)
}

/// Reads the image at `path`, refusing one over [`MAX_BYTES`] before reading it.
pub fn read_image(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?.len();
    if size > MAX_BYTES as u64 {
        return Err(format!("that image is {:.1} MB; the limit is {} MB", size as f64 / 1e6, MAX_BYTES / (1024 * 1024)));
    }
    std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))
}

/// The message as Claude gets it: each chip still in `text` becomes `[Image #N: <path>]`, and a
/// line after the text says that these are files to open with the Read tool.
pub fn for_claude(text: &str, images: &[(usize, PathBuf)]) -> String {
    let mut out = text.to_string();
    let mut named = 0;
    for (id, path) in images {
        let chip = chip(*id);
        if out.contains(&chip) {
            out = out.replacen(&chip, &format!("[Image #{id}: {}]", path.display()), 1);
            named += 1;
        }
    }
    if named > 0 {
        out.push_str("\n(Each [Image #N: path] above is an image file attached to this message. Open it with the Read tool to see it.)");
    }
    out
}

/// Removes attachments under `root` last changed more than `keep` ago, and the session folders
/// left empty. Returns how many files went.
pub fn sweep(root: &Path, keep: Duration) -> usize {
    let Ok(sessions) = std::fs::read_dir(root) else { return 0 };
    let mut removed = 0;
    for folder in sessions.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        for file in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let old = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > keep);
            if old && std::fs::remove_file(file.path()).is_ok() {
                removed += 1;
            }
        }
        // Fails while files are left, which is what we want.
        let _ = std::fs::remove_dir(&folder);
    }
    removed
}

/// Removes old attachments on a thread, so the dashboard starts at once.
pub fn sweep_in_background() {
    std::thread::spawn(|| sweep(&dir(), KEEP_FOR));
}

// ---------- the system clipboard ----------

/// Reads the system clipboard: an image if it has one, else its text. Slow (it runs a tool), so
/// the dashboard calls it on a thread.
pub fn read_clipboard() -> Clip {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return Clip::Empty("over SSH, jazari can't read this computer's clipboard; paste text with the terminal's paste key");
    }
    if let Some(bytes) = clipboard_image() {
        return Clip::Image(bytes);
    }
    match clipboard_text() {
        Some(text) if !text.trim().is_empty() => Clip::Text(text),
        _ => Clip::Empty("the clipboard has no image or text"),
    }
}

fn clipboard_image() -> Option<Vec<u8>> {
    if cfg!(target_os = "macos") {
        // pngpaste writes the clipboard image to stdout as PNG. Without it, AppleScript gives the
        // image as `«data PNGf<hex>»`, converting a TIFF screenshot to PNG on the way.
        return output("pngpaste", &["-"]).filter(|b| kind(b).is_some())
            .or_else(|| output("osascript", &["-e", "the clipboard as «class PNGf»"]).and_then(|out| applescript_data(&out)));
    }
    if cfg!(windows) {
        return windows_image();
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    wayland.then(|| output("wl-paste", &["--no-newline", "--type", "image/png"])).flatten()
        .or_else(|| output("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]))
        .filter(|b| kind(b).is_some())
}

/// PowerShell saves the clipboard image as PNG to a temporary file, which is read and removed.
fn windows_image() -> Option<Vec<u8>> {
    let file = std::env::temp_dir().join(format!("jazari-clip-{}-{}.png", std::process::id(), crate::now() as u64));
    let script = format!(
        "$i = Get-Clipboard -Format Image; if ($i) {{ $i.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png) }} else {{ exit 1 }}",
        file.display().to_string().replace('\'', "''")
    );
    output("powershell", &["-NoProfile", "-STA", "-Command", &script])?;
    let bytes = std::fs::read(&file).ok();
    let _ = std::fs::remove_file(&file);
    bytes.filter(|b| kind(b).is_some())
}

fn clipboard_text() -> Option<String> {
    let bytes = if cfg!(target_os = "macos") {
        output("pbpaste", &[])
    } else if cfg!(windows) {
        output("powershell", &["-NoProfile", "-Command", "Get-Clipboard -Raw"])
    } else {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        wayland.then(|| output("wl-paste", &["--no-newline"])).flatten()
            .or_else(|| output("xclip", &["-selection", "clipboard", "-o"]))
            .or_else(|| output("xsel", &["--clipboard", "--output"]))
    }?;
    String::from_utf8(bytes).ok()
}

/// The bytes in AppleScript's `«data PNGf…»` answer.
fn applescript_data(out: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(out).ok()?.trim();
    let hex = text.strip_prefix("«data PNGf")?.strip_suffix('»')?;
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let bytes: Option<Vec<u8>> = hex.as_bytes().chunks(2).map(|pair| match pair {
        [hi, lo] => Some(digit(*hi)? << 4 | digit(*lo)?),
        _ => None,
    }).collect();
    bytes.filter(|b| kind(b).is_some())
}

/// What `program` writes to stdout, if it starts, succeeds within [`TOOL_WAIT`] and writes no more
/// than an image over the limit would take as hex.
fn output(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    // Read on a thread, so a tool that writes more than the pipe holds can't stall the wait.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.take(2 * MAX_BYTES as u64 + 64).read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let buf = reader.join().ok()?;
                return (status.success() && !buf.is_empty()).then_some(buf);
            }
            Ok(None) if start.elapsed() < TOOL_WAIT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("jazari-attach-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn a_saved_image_is_private_and_named_uniquely() {
        let root = root("save");
        let a = save(&root, "s-1", PNG).unwrap();
        let b = save(&root, "s-1", PNG).unwrap();
        assert_ne!(a, b);
        assert!(a.is_absolute() && a.starts_with(std::path::absolute(root.join("s-1")).unwrap()));
        assert_eq!(a.extension().unwrap(), "png");
        assert_eq!(std::fs::read(&a).unwrap(), PNG);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&a), 0o600);
            assert_eq!(mode(&root.join("s-1")), 0o700);
            assert_eq!(mode(&root), 0o700);
        }
        assert!(save(&root, "../x", PNG).is_err(), "a session id can't leave the folder");
        assert!(save(&root, "s-1", b"plain text").is_err(), "only images");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn images_over_the_size_limit_are_refused() {
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES + 1, 0);
        assert!(refusal(&big).unwrap().contains("limit is 10 MB"));
        assert_eq!(refusal(PNG), None);
        let root = root("big");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("big.png");
        std::fs::write(&file, &big).unwrap();
        assert!(read_image(&file).unwrap_err().contains("limit"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pasted_image_path_is_recognised() {
        let root = root("path");
        std::fs::create_dir_all(root.join("my shots")).unwrap();
        let file = root.join("my shots").join("Shot 1.PNG");
        std::fs::write(&file, PNG).unwrap();
        let shown = file.display().to_string();
        assert_eq!(pasted_path(&shown), Some(file.clone()));
        assert_eq!(pasted_path(&format!("  '{shown}'\n")), Some(file.clone()), "quoted, with a trailing newline");
        assert_eq!(pasted_path(&shown.replace(' ', "\\ ")), Some(file.clone()), "escaped spaces");
        assert_eq!(pasted_path(&format!("file://{}", shown.replace(' ', "%20"))), Some(file.clone()));
        assert_eq!(pasted_path(&root.join("missing.png").display().to_string()), None);
        let text = root.join("notes.txt");
        std::fs::write(&text, "hi").unwrap();
        assert_eq!(pasted_path(&text.display().to_string()), None, "not an image extension");
        assert_eq!(pasted_path("look at this"), None);
        assert_eq!(pasted_path("Shot 1.PNG"), None, "a relative name");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_message_for_claude_names_each_image_path() {
        let images = vec![(1, PathBuf::from("/a/1.png")), (3, PathBuf::from("/a/3.png")), (4, PathBuf::from("/a/4.png"))];
        let text = for_claude("see [Image #1] and [Image #3]", &images);
        assert!(text.starts_with("see [Image #1: /a/1.png] and [Image #3: /a/3.png]\n"), "{text}");
        assert!(text.contains("Read tool"));
        assert!(!text.contains("/a/4.png"), "an image whose chip was removed isn't sent");
        assert_eq!(for_claude("plain", &[]), "plain", "no images, no extra line");
    }

    #[test]
    fn old_attachments_are_removed() {
        let root = root("sweep");
        let fresh = save(&root, "new", PNG).unwrap();
        let old = save(&root, "old", PNG).unwrap();
        let week_ago = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(week_ago).unwrap();
        assert_eq!(sweep(&root, KEEP_FOR), 1);
        assert!(fresh.exists() && !old.exists());
        assert!(!root.join("old").exists(), "an emptied session folder goes too");
        assert_eq!(sweep(&root.join("missing"), KEEP_FOR), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn applescript_image_data_is_decoded() {
        let hex: String = PNG.iter().map(|b| format!("{b:02X}")).collect();
        assert_eq!(applescript_data(format!("«data PNGf{hex}»\n").as_bytes()), Some(PNG.to_vec()));
        assert_eq!(applescript_data(b"\xc2\xabdata PNGf0\xc2\xbb"), None);
        assert_eq!(applescript_data(b"some text"), None);
    }
}
