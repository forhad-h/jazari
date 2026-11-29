//! Who is on the other end of a local socket: the kernel's peer credentials, and whether that
//! process looks like the user's own jazari, started outside every Claude Code session.
//!
//! Every Claude Code session runs as the same user as jazari, so none of these checks proves that
//! the user is behind a process. They are defence in depth: a session's own commands run below
//! its Claude Code process, and they fail [`trusted`].

/// The current user's id.
#[cfg(unix)]
pub fn me() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The pid and uid of the process on the other end of `stream`, from the kernel.
#[cfg(target_os = "linux")]
pub fn peer(stream: &std::os::unix::net::UnixStream) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: cred and len are valid for writes of the sizes given.
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len) };
    (rc == 0 && cred.pid > 0).then_some((cred.pid as u32, cred.uid))
}

#[cfg(target_os = "macos")]
pub fn peer(stream: &std::os::unix::net::UnixStream) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: pid and len are valid for writes of the sizes given.
    let rc = unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&mut pid as *mut libc::pid_t).cast(), &mut len) };
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: uid and gid are valid for writes.
    let rc2 = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
    (rc == 0 && rc2 == 0 && pid > 0).then_some((pid as u32, uid))
}

/// Other Unix systems: no peer check, so no peer is ever trusted.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn peer(_: &std::os::unix::net::UnixStream) -> Option<(u32, u32)> {
    None
}

/// The executable and start time of `pid`.
#[cfg(unix)]
pub fn identity(pid: u32) -> Option<(std::path::PathBuf, u64)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    let pid = Pid::from_u32(pid);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    let p = sys.process(pid)?;
    Some((std::fs::canonicalize(p.exe()?).ok()?, p.start_time()))
}

/// Whether `pid` runs this same jazari executable, with no Claude Code process among its parents.
/// Gives the pid's start time, so that a caller can notice a reused pid later. A missing parent
/// before the system's first process fails the check.
#[cfg(unix)]
pub fn trusted(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, System};
    let mine = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let (exe, started) = identity(pid)?;
    if exe != mine {
        return None;
    }
    let mut sys = System::new();
    let mut at = Pid::from_u32(pid);
    for _ in 0..64 {
        if crate::watch::is_claude_process(at.as_u32()) {
            return None;
        }
        if at.as_u32() <= 1 {
            return Some(started);
        }
        at = Pid::from_u32(parent(&mut sys, at.as_u32())?);
    }
    None
}

/// The parent of `pid`. On macOS, sysinfo can't read the parent of another user's process, such as
/// the root-owned `login` between Terminal and the user's shell, so the kernel's short BSD info is
/// asked first: it answers for every process.
#[cfg(unix)]
pub(crate) fn parent(sys: &mut sysinfo::System, pid: u32) -> Option<u32> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};
    #[cfg(target_os = "macos")]
    if let Some(ppid) = bsd_parent(pid) {
        return Some(ppid);
    }
    let at = Pid::from_u32(pid);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[at]), true, ProcessRefreshKind::nothing());
    sys.process(at)?.parent().map(|p| p.as_u32())
}

#[cfg(target_os = "macos")]
fn bsd_parent(pid: u32) -> Option<u32> {
    // SAFETY: proc_bsdshortinfo is plain data, valid when zeroed.
    let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
    // SAFETY: info is valid for writes of `size` bytes.
    let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDT_SHORTBSDINFO, 0, (&mut info as *mut libc::proc_bsdshortinfo).cast(), size) };
    (n == size).then_some(info.pbsi_ppid)
}

#[cfg(all(test, unix))]
mod tests {
    /// A process's parent can be owned by another user: a shell in a Terminal tab runs under the
    /// root-owned `login`. Every step of the chain must still resolve, up to the first process.
    #[test]
    fn the_parent_chain_reaches_the_first_process() {
        let mut sys = sysinfo::System::new();
        let mut at = std::process::id();
        for _ in 0..64 {
            if at <= 1 {
                return;
            }
            at = super::parent(&mut sys, at).unwrap_or_else(|| panic!("no parent for pid {at}"));
        }
        panic!("the chain didn't end");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_root_owned_process_has_the_parent_that_ps_shows() {
        assert_eq!(super::bsd_parent(1), Some(0), "launchd's parent is the kernel");
        // Root-owned processes other than launchd, as `ps` sees them: (pid, parent).
        let out = std::process::Command::new("ps").args(["-axo", "pid=,ppid=,uid="]).output().unwrap();
        let root: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| match l.split_whitespace().map(|f| f.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?.as_slice() {
                [pid, ppid, 0] if *pid > 1 => Some((*pid, *ppid)),
                _ => None,
            })
            .collect();
        assert!(!root.is_empty());
        for (pid, ppid) in root.into_iter().take(20) {
            if let Some(got) = super::bsd_parent(pid) {
                assert_eq!(got, ppid, "pid {pid}");
            } else {
                assert!(unsafe { libc::kill(pid as i32, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH), "no parent for live root-owned pid {pid}");
            }
        }
    }
}
