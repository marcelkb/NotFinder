//! Running `ssh`/`sftp` with a deadline, feeding a batch on stdin and
//! collecting the output.

use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// What a finished command printed.
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// How often the child is polled (and `tick` called).
const POLL: Duration = Duration::from_millis(40);
/// How often `tick` runs at most.
const TICK: Duration = Duration::from_millis(250);
/// After the child exits, how long to wait for the rest of its output. A
/// master connection forked off by ssh may keep the pipes open; it is not
/// waited for.
const DRAIN: Duration = Duration::from_millis(1500);

/// Run `cmd` with `input` on its stdin. `timeout` kills it when it runs
/// longer (an `io::ErrorKind::TimedOut` error); `tick` is called about
/// every 250 ms while it runs (progress polling).
pub fn run(
    mut cmd: Command,
    input: &str,
    timeout: Option<Duration>,
    tick: Option<&dyn Fn()>,
) -> io::Result<Output> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let stdout = reader(child.stdout.take());
    let stderr = reader(child.stderr.take());
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        // A writer thread, so a large batch can't block us while the child
        // is busy writing output we haven't read yet.
        thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let started = Instant::now();
    let mut last_tick = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if timeout.is_some_and(|t| started.elapsed() > t) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"));
        }
        if let Some(tick) = tick {
            if last_tick.elapsed() >= TICK {
                tick();
                last_tick = Instant::now();
            }
        }
        thread::sleep(POLL);
    };
    let deadline = Instant::now() + DRAIN;
    Ok(Output {
        status,
        stdout: collect(stdout, deadline),
        stderr: collect(stderr, deadline),
    })
}

fn reader(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    rx
}

/// Everything sent until the pipe closed, or what arrived by `deadline`.
fn collect(rx: mpsc::Receiver<Vec<u8>>, deadline: Instant) -> String {
    let mut bytes = Vec::new();
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(chunk) => bytes.extend_from_slice(&chunk),
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

// The tests run /bin/sh and /bin/sleep; SFTP is not offered on Windows yet.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn collects_output_and_status() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "cat; echo oops >&2; exit 3"]);
        let out = run(cmd, "hello\n", Some(Duration::from_secs(10)), None).unwrap();
        assert_eq!(out.stdout, "hello\n");
        assert_eq!(out.stderr, "oops\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn kills_on_timeout_and_ticks() {
        let ticks = std::sync::atomic::AtomicUsize::new(0);
        let tick = || {
            ticks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        };
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("5");
        let started = Instant::now();
        let err = run(cmd, "", Some(Duration::from_millis(700)), Some(&tick)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(ticks.load(std::sync::atomic::Ordering::Relaxed) >= 1);
    }

    #[test]
    fn does_not_wait_for_grandchildren_holding_the_pipes() {
        let mut cmd = Command::new("/bin/sh");
        // Like ssh leaving a master connection behind.
        cmd.args(["-c", "sleep 30 & echo done"]);
        let started = Instant::now();
        let out = run(cmd, "", Some(Duration::from_secs(10)), None).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, "done\n");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
