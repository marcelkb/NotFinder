//! Client for the bundled `nf-cloud` helper (docs/specs/23-cloud-drives.md
//! "The cloud helper"), which downloads, evicts and syncs iCloud Drive and
//! File Provider items in its own process, because those Foundation calls
//! can block for a long time.
//!
//! The helper lives next to the app's main executable
//! (`NotFinder.app/Contents/MacOS/nf-cloud`); `NOTFINDER_CLOUD_HELPER`
//! points at another copy (development builds). Without a helper the cloud
//! actions are hidden.
//!
//! [`run`] blocks until the helper exits or the deadline passes: call it off
//! the UI thread.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const HELPER_NAME: &str = "nf-cloud";

/// NotFinder's backstop deadline for one helper request (the helper's own
/// limit is 300 s for third-party providers, 30 s otherwise).
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(330);

/// Message for a request that ran past its deadline.
pub const TIMEOUT_MESSAGE: &str = "timed out talking to the cloud provider";

pub use nf_core::desktop::HelperCommand;

/// Where the helper is, if it is installed.
pub fn find_helper() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NOTFINDER_CLOUD_HELPER").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        return is_executable(&path).then_some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join(HELPER_NAME);
    is_executable(&path).then_some(path)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Run `helper <command> <path>`: stdin closed, stdout read, stderr drained
/// on its own thread. Success is exit status 0 and returns the last stdout
/// line (a small JSON object); failure returns the last non-empty stderr
/// line. Past `deadline` the helper is killed and reaped and the request
/// fails with [`TIMEOUT_MESSAGE`].
pub fn run(
    helper: &Path,
    command: HelperCommand,
    path: &Path,
    deadline: Duration,
) -> Result<String, String> {
    let mut child = Command::new(helper)
        .arg(command.arg())
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't start {HELPER_NAME}: {e}"))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= deadline => {
                child.kill().ok();
                child.wait().ok();
                return Err(TIMEOUT_MESSAGE.to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(format!("{HELPER_NAME} failed: {e}")),
        }
    };
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    if status.success() {
        Ok(last_line(&stdout).unwrap_or_default())
    } else {
        Err(last_line(&stderr).unwrap_or_else(|| format!("{HELPER_NAME} failed ({status})")))
    }
}

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).ok();
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        text
    })
}

fn last_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_string)
}

/// The number in `"busy": N` of a `status` reply (0 when absent).
pub fn parse_busy_count(reply: &str) -> u32 {
    let Some(rest) = reply.split("\"busy\"").nth(1) else {
        return 0;
    };
    rest.trim_start_matches([' ', ':'])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

/// The app named in `"launched": "Name"` of a `sync` reply (`None` when the
/// provider's app was already running).
pub fn parse_launched(reply: &str) -> Option<String> {
    let rest = reply.split("\"launched\"").nth(1)?;
    let rest = rest.trim_start_matches([' ', ':']);
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string()).filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-helper");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn success_returns_the_last_stdout_line() {
        let dir = tempfile::tempdir().unwrap();
        let helper = script(
            dir.path(),
            r#"echo "noise"; echo "{\"ok\":true,\"cmd\":\"$1\"}""#,
        );
        let out = run(
            &helper,
            HelperCommand::Download,
            Path::new("/x"),
            Duration::from_secs(10),
        );
        assert_eq!(out.unwrap(), r#"{"ok":true,"cmd":"download"}"#);
    }

    #[test]
    fn failure_returns_the_last_stderr_line() {
        let dir = tempfile::tempdir().unwrap();
        let helper = script(
            dir.path(),
            "echo first >&2; echo 'not in iCloud Drive' >&2; echo >&2; exit 3",
        );
        let out = run(
            &helper,
            HelperCommand::Evict,
            Path::new("/x"),
            Duration::from_secs(10),
        );
        assert_eq!(out.unwrap_err(), "not in iCloud Drive");
    }

    #[test]
    fn deadline_kills_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let helper = script(dir.path(), "sleep 20");
        let started = Instant::now();
        let out = run(
            &helper,
            HelperCommand::Sync,
            Path::new("/x"),
            Duration::from_millis(200),
        );
        assert_eq!(out.unwrap_err(), TIMEOUT_MESSAGE);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn launched_apps() {
        assert_eq!(
            parse_launched(r#"{"ok":true,"launched":"Google Drive"}"#).as_deref(),
            Some("Google Drive")
        );
        assert_eq!(parse_launched(r#"{"ok":true,"launched":null}"#), None);
        assert_eq!(parse_launched(r#"{"ok":true}"#), None);
    }

    #[test]
    fn busy_counts() {
        assert_eq!(parse_busy_count(r#"{"ok":true,"busy":12}"#), 12);
        assert_eq!(parse_busy_count(r#"{"ok": true, "busy" : 3 }"#), 3);
        assert_eq!(parse_busy_count(r#"{"ok":true}"#), 0);
    }
}
