//! Running other programs: process groups, stopping a process tree,
//! executable files.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

/// File types Windows runs as programs.
const PROGRAM_TYPES: [&str; 4] = ["exe", "com", "bat", "cmd"];

/// Start `command` in a process group of its own and without a console
/// window.
pub fn own_process_group(command: &mut Command) {
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}

/// Windows has no polite stop for a program without a window; the caller
/// waits its grace period and then uses [`kill_group`].
pub fn ask_group_to_stop(_leader: u32) {}

/// Stop the process `leader` and every process it started.
pub fn kill_group(leader: u32) {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let _ = Command::new(Path::new(&system_root).join(r"System32\taskkill.exe"))
        .args(["/T", "/F", "/PID", &leader.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Windows ends processes without signals.
pub fn exit_signal(_status: ExitStatus) -> Option<i32> {
    None
}

/// Whether `path` is a file Windows runs as a program.
pub fn is_executable(path: &Path) -> bool {
    let program = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PROGRAM_TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)));
    program && path.is_file()
}

/// Nothing to do: Windows goes by the file type, not a permission.
pub fn make_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}
