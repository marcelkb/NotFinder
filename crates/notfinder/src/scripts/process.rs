//! Running a command to completion off the UI thread, with a time limit
//! and a cancel flag: script actions, and the tools behind Quick Actions
//! (`sips`, `nf-cutout`, `open`).
//!
//! The child gets its own process group, stdin closed, and stdout/stderr
//! captured (the last few KiB of each). On timeout or cancellation the
//! whole group is asked to stop (SIGTERM on macOS), then killed after a
//! short grace period.
//! [`run`] blocks: call it on a background thread.

use nf_core::ops::sys;
use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much of stdout and stderr is kept (the end of each).
const TAIL_BYTES: usize = 16 * 1024;
/// How often the child is checked.
const POLL: Duration = Duration::from_millis(20);
/// Between SIGTERM and SIGKILL.
const GRACE: Duration = Duration::from_secs(2);
/// How long output still written by leftover background processes is
/// waited for after the child exits.
const DRAIN_WAIT: Duration = Duration::from_millis(300);

/// What to run.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// Added to (or replacing) the inherited environment.
    pub env: Vec<(String, OsString)>,
    /// `None`: no limit.
    pub timeout: Option<Duration>,
}

impl Spec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Spec {
            program: program.into(),
            ..Default::default()
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// How a run ended.
#[derive(Debug)]
pub enum Outcome {
    /// The program exited (successfully or not) or was killed by a signal
    /// it didn't get from us.
    Exited {
        status: ExitStatus,
        stdout: String,
        stderr: String,
    },
    /// Stopped because the time limit passed.
    TimedOut,
    /// Stopped because the cancel flag was set.
    Cancelled,
    /// The program couldn't be started.
    NotStarted(std::io::Error),
}

impl Outcome {
    pub fn succeeded(&self) -> bool {
        matches!(self, Outcome::Exited { status, .. } if status.success())
    }
}

/// The last non-empty line of `text`, trimmed.
pub fn last_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).rfind(|l| !l.is_empty())
}

/// A failed run in a few words: the last stderr line, else the exit
/// status ("exit status 3", "killed by signal 9").
pub fn failure_reason(status: ExitStatus, stderr: &str) -> String {
    if let Some(line) = last_line(stderr) {
        return line.to_string();
    }
    match (status.code(), sys::exit_signal(status)) {
        (Some(code), _) => format!("exit status {code}"),
        (None, Some(signal)) => format!("killed by signal {signal}"),
        _ => status.to_string(),
    }
}

/// Run `spec` until it exits, its time limit passes or `cancel` is set.
pub fn run(spec: &Spec, cancel: &AtomicBool) -> Outcome {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    sys::own_process_group(&mut command);
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return Outcome::NotStarted(e),
    };
    let stdout = Tail::drain(child.stdout.take());
    let stderr = Tail::drain(child.stderr.take());
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Outcome::Exited {
                    status,
                    stdout: stdout.finish(),
                    stderr: stderr.finish(),
                }
            }
            Ok(None) => {}
            Err(e) => {
                stop(&mut child);
                return Outcome::NotStarted(e);
            }
        }
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child);
            return Outcome::Cancelled;
        }
        if spec.timeout.is_some_and(|limit| started.elapsed() >= limit) {
            stop(&mut child);
            return Outcome::TimedOut;
        }
        std::thread::sleep(POLL);
    }
}

/// Ask the child's process group to stop, kill it after [`GRACE`], then
/// reap the child.
fn stop(child: &mut Child) {
    let group = child.id();
    sys::ask_group_to_stop(group);
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            // The leader is gone; make sure nothing it started lingers.
            sys::kill_group(group);
            return;
        }
        std::thread::sleep(POLL);
    }
    sys::kill_group(group);
    child.kill().ok();
    child.wait().ok();
}

/// The end of one output stream, read on its own thread. Shared, so the
/// result can be taken even when a background process the child started
/// keeps the pipe open.
struct Tail {
    buffer: Arc<Mutex<Vec<u8>>>,
    done: Arc<AtomicBool>,
}

impl Tail {
    fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> Self {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let (buf, finished) = (buffer.clone(), done.clone());
        std::thread::spawn(move || {
            if let Some(mut pipe) = pipe {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = pipe.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let mut buf = buf.lock().unwrap_or_else(|e| e.into_inner());
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 2 * TAIL_BYTES {
                        let cut = buf.len() - TAIL_BYTES;
                        buf.drain(..cut);
                    }
                }
            }
            finished.store(true, Ordering::Release);
        });
        Tail { buffer, done }
    }

    /// The captured text, after waiting briefly for the reader to finish.
    fn finish(self) -> String {
        let deadline = Instant::now() + DRAIN_WAIT;
        while !self.done.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let buf = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        let start = buf.len().saturating_sub(TAIL_BYTES);
        String::from_utf8_lossy(&buf[start..]).into_owned()
    }
}

// The tests run /bin/sh scripts; script actions are not offered on Windows yet.
#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::scripts::testdir::TestDir;

    fn script(dir: &TestDir, body: &str) -> PathBuf {
        let path = dir.path().join("script");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn never() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn captures_output_args_env_and_cwd() {
        let dir = TestDir::new("process");
        let mut spec = Spec::new(script(
            &dir,
            r#"echo "args:$#:$1"; echo "env:$NF_TEST"; pwd; echo oops >&2"#,
        ))
        .arg("a b");
        spec.cwd = Some(dir.path().to_path_buf());
        spec.env.push(("NF_TEST".into(), "yes".into()));
        let Outcome::Exited {
            status,
            stdout,
            stderr,
        } = run(&spec, &never())
        else {
            panic!("didn't exit");
        };
        assert!(status.success());
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines[0], "args:1:a b");
        assert_eq!(lines[1], "env:yes");
        assert_eq!(lines[2], dir.path().to_string_lossy());
        assert_eq!(stderr.trim(), "oops");
    }

    #[test]
    fn failures_report_the_last_stderr_line_or_the_status() {
        let dir = TestDir::new("process");
        let spec = Spec::new(script(
            &dir,
            "echo one >&2; echo 'two' >&2; echo >&2; exit 3",
        ));
        let outcome = run(&spec, &never());
        assert!(!outcome.succeeded());
        let Outcome::Exited { status, stderr, .. } = outcome else {
            panic!("didn't exit");
        };
        assert_eq!(failure_reason(status, &stderr), "two");
        assert_eq!(failure_reason(status, ""), "exit status 3");
    }

    #[test]
    fn stdin_is_closed() {
        let dir = TestDir::new("process");
        let spec = Spec::new(script(&dir, "cat; echo done"));
        let Outcome::Exited { stdout, .. } = run(&spec, &never()) else {
            panic!("didn't exit");
        };
        assert_eq!(stdout.trim(), "done");
    }

    #[test]
    fn timeout_stops_the_whole_group() {
        let dir = TestDir::new("process");
        let marker = dir.path().join("survived");
        let body = format!("(sleep 1; touch '{}') & sleep 30", marker.display());
        let spec = Spec::new(script(&dir, &body)).timeout(Duration::from_millis(200));
        let started = Instant::now();
        assert!(matches!(run(&spec, &never()), Outcome::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists(), "a background child outlived the timeout");
    }

    #[test]
    fn cancel_flag_stops_it() {
        let dir = TestDir::new("process");
        let spec = Spec::new(script(&dir, "sleep 30"));
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            flag.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert!(matches!(run(&spec, &cancel), Outcome::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn leftover_background_output_doesnt_block() {
        let dir = TestDir::new("process");
        let spec = Spec::new(script(&dir, "echo hi; sleep 5 &"));
        let started = Instant::now();
        let outcome = run(&spec, &never());
        assert!(started.elapsed() < Duration::from_secs(3));
        let Outcome::Exited { stdout, .. } = outcome else {
            panic!("didn't exit");
        };
        assert_eq!(stdout.trim(), "hi");
    }

    #[test]
    fn missing_programs_and_files_without_a_shebang() {
        let dir = TestDir::new("process");
        let missing = Spec::new(dir.path().join("nope"));
        assert!(matches!(run(&missing, &never()), Outcome::NotStarted(_)));
        // Like a shell, the system runs a text file without #! with /bin/sh…
        let text = dir.path().join("no-shebang");
        std::fs::write(&text, "echo from sh\n").unwrap();
        std::fs::set_permissions(&text, std::fs::Permissions::from_mode(0o755)).unwrap();
        let Outcome::Exited { stdout, .. } = run(&Spec::new(&text), &never()) else {
            panic!("didn't run");
        };
        assert_eq!(stdout.trim(), "from sh");
        // …and binary junk fails.
        let junk = dir.path().join("junk");
        std::fs::write(&junk, [0u8, 1, 2, 3]).unwrap();
        std::fs::set_permissions(&junk, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!run(&Spec::new(junk), &never()).succeeded());
    }

    #[test]
    fn last_lines() {
        assert_eq!(last_line("a\n b \n\n"), Some("b"));
        assert_eq!(last_line(" \n"), None);
    }
}
