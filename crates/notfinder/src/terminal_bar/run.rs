//! Running a shell command for the terminal bar (spec 16, decision 14):
//! `sh -l -c <command>` in the folder, no standard input, on a background
//! thread, cancellable. The command gets its own process group so that
//! cancelling stops everything it started.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

/// What a finished command printed.
#[derive(Debug, Default)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub cancelled: bool,
}

/// A handle to stop the running command.
#[derive(Clone, Default)]
pub struct Cancel {
    pid: Arc<AtomicI32>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

impl Cancel {
    /// Stop the command and everything it started.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid = self.pid.load(Ordering::SeqCst);
        if let Ok(leader) = u32::try_from(pid) {
            if leader > 0 {
                nf_core::ops::sys::ask_group_to_stop(leader);
            }
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Run `command` in `cwd` and wait for it. Blocking: call it on a
/// background thread. `Err` when the shell can't be started.
pub fn run(command: &str, cwd: &Path, cancel: &Cancel) -> std::io::Result<Output> {
    let mut shell = Command::new("/bin/sh");
    shell
        .arg("-l")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    nf_core::ops::sys::own_process_group(&mut shell);
    let child = shell.spawn()?;
    cancel.pid.store(child.id() as i32, Ordering::SeqCst);
    if cancel.is_cancelled() {
        cancel.cancel();
    }
    let output = child.wait_with_output()?;
    cancel.pid.store(0, Ordering::SeqCst);
    Ok(Output {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        cancelled: cancel.is_cancelled(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn runs_in_the_folder_without_input() {
        let dir = std::env::temp_dir().join(format!("nf-term-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = run("pwd -P; cat; echo oops >&2", &dir, &Cancel::default()).unwrap();
        let pwd = dir.canonicalize().unwrap();
        assert_eq!(out.stdout.trim(), pwd.display().to_string());
        assert_eq!(out.stderr.trim(), "oops");
        assert!(!out.cancelled);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cancel_stops_the_command() {
        let cancel = Cancel::default();
        let stopper = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stopper.cancel();
        });
        let started = Instant::now();
        let out = run("sleep 20 | cat", Path::new("/tmp"), &cancel).unwrap();
        assert!(out.cancelled);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
