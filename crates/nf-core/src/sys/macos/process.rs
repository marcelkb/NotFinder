//! Running other programs: process groups, signals, executable files.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, ExitStatus};

/// Start `command` in a process group of its own, so it and everything it
/// starts can be stopped together ([`ask_group_to_stop`], [`kill_group`])
/// and it outlives NotFinder if it must.
pub fn own_process_group(command: &mut Command) {
    command.process_group(0);
}

/// Ask the process group led by `leader` to stop (SIGTERM).
pub fn ask_group_to_stop(leader: u32) {
    signal_group(leader, libc::SIGTERM);
}

/// Stop the process group led by `leader` at once (SIGKILL).
pub fn kill_group(leader: u32) {
    signal_group(leader, libc::SIGKILL);
}

fn signal_group(leader: u32, signal: libc::c_int) {
    let Ok(group) = libc::pid_t::try_from(leader) else {
        return;
    };
    if group > 0 {
        // SAFETY: plain kill(2) on a process group we created.
        unsafe { libc::kill(-group, signal) };
    }
}

/// The signal that ended a process, if one did.
pub fn exit_signal(status: ExitStatus) -> Option<i32> {
    status.signal()
}

/// Whether the current user may run `path` as a program.
pub fn is_executable(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a valid NUL-terminated path; access() only reads it.
    let runnable = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
    runnable && path.is_file()
}

/// Let everyone run `path` as a program (0o755).
pub fn make_executable(path: &Path) -> io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}
