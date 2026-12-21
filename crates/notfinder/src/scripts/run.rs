//! Running a script action chosen from the item menu (spec 26 "Running").
//!
//! The script is loaded again (so a changed header applies, and a deleted
//! script fails clearly), then executed directly on its own thread with
//! the targets as arguments, `NOTFINDER_PATHS`, `NOTFINDER_DIR` and the
//! pane's folder as working directory. After a second a "Running …"
//! notice appears. When it ends, the tab it was started from is refreshed
//! (if it still shows the folder), and the outcome becomes a notice: the
//! script's last output line, "Stopped …", or the error toast with the
//! last line it wrote to stderr.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Context};

use super::discover;
use super::header::Limit;
use super::process::{self, Outcome, Spec};
use crate::actions::scripts::RunScript;
use crate::workspace::Workspace;

/// A script still running after this long gets a "Running …" notice.
const RUNNING_NOTICE_AFTER: Duration = Duration::from_secs(1);

/// Extra folders appended to `PATH`: apps started from the Dock get the
/// bare system `PATH`, without Homebrew.
const EXTRA_PATH: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Longest notice text taken from a script's output.
const MAX_NOTICE_CHARS: usize = 300;

pub fn start(action: &RunScript, ws: &mut Workspace, cx: &mut Context<Workspace>) {
    if !super::enabled(cx) {
        log::warn!("script actions are off; not running {:?}", action.script);
        return;
    }
    let tab = ws.active_tab(cx);
    let shown = tab.read(cx).location().clone();
    let tab = tab.downgrade();
    let name = action.name.clone();
    let (id, cancel) = super::add_running(&name, cx);
    let spec = spec_for(action);
    let script = action.script.clone();
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("nf-script".into())
        .spawn(move || {
            let outcome = match discover::load(&script) {
                Some(found) => {
                    let mut spec = spec;
                    // A folder deleted meanwhile: run from the default directory.
                    if spec.cwd.as_ref().is_some_and(|dir| !dir.is_dir()) {
                        spec.cwd = None;
                    }
                    let spec = match found.limit {
                        Limit::Unlimited => spec,
                        Limit::After(limit) => spec.timeout(limit),
                    };
                    (process::run(&spec, &cancel), spec.timeout)
                }
                None => (
                    Outcome::NotStarted(std::io::Error::from(std::io::ErrorKind::NotFound)),
                    None,
                ),
            };
            tx.send(outcome).ok();
        })
        .ok();
    let notice_name = name.clone();
    cx.spawn(async move |_, cx| {
        cx.background_executor().timer(RUNNING_NOTICE_AFTER).await;
        cx.update(|cx| {
            if super::is_running(id, cx) {
                super::mark_announced(id, cx);
                crate::notices::show_sticky(cx, format!("Running “{notice_name}”…"));
            }
        })
        .ok();
    })
    .detach();
    cx.spawn(async move |_, cx| {
        let Ok((outcome, timeout)) = rx.await else {
            cx.update(|cx| super::remove_running(id, cx)).ok();
            return;
        };
        cx.update(|cx| {
            let announced = super::remove_running(id, cx);
            report(&name, &outcome, timeout, announced, cx);
            if !matches!(outcome, Outcome::NotStarted(_)) {
                if let Some(tab) = tab.upgrade() {
                    if tab.read(cx).location() == &shown {
                        tab.update(cx, |tab, cx| tab.refresh(cx));
                    }
                }
            }
        })
        .ok();
    })
    .detach();
}

/// The command line and environment for `action` (the time limit is
/// filled in from the script's header when it runs).
fn spec_for(action: &RunScript) -> Spec {
    let mut paths = action.paths.clone();
    paths.sort();
    paths.dedup();
    let mut spec = paths
        .iter()
        .fold(Spec::new(&action.script), |spec, path| spec.arg(path));
    spec.cwd = Some(action.folder.clone());
    spec.env = environment(&paths, &action.folder, std::env::var_os("PATH").as_deref());
    spec
}

/// `NOTFINDER_PATHS`, `NOTFINDER_DIR` and the extended `PATH`.
fn environment(paths: &[PathBuf], folder: &Path, path: Option<&OsStr>) -> Vec<(String, OsString)> {
    let mut joined = OsString::new();
    for (i, p) in paths.iter().enumerate() {
        if i > 0 {
            joined.push("\n");
        }
        joined.push(p.as_os_str());
    }
    vec![
        ("NOTFINDER_PATHS".into(), joined),
        ("NOTFINDER_DIR".into(), folder.as_os_str().to_os_string()),
        ("PATH".into(), extended_path(path)),
    ]
}

/// `PATH` with [`EXTRA_PATH`] appended where missing.
fn extended_path(path: Option<&OsStr>) -> OsString {
    let current = path
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| SYSTEM_PATH.to_string());
    let mut parts: Vec<&str> = current.split(':').collect();
    for extra in EXTRA_PATH {
        if !parts.contains(extra) {
            parts.push(extra);
        }
    }
    parts.join(":").into()
}

/// Turn the outcome into a notice or the error toast.
fn report(name: &str, outcome: &Outcome, timeout: Option<Duration>, announced: bool, cx: &mut App) {
    match outcome_message(name, outcome, timeout) {
        Message::Notice(text) => crate::notices::show(cx, text),
        Message::Silent if announced => crate::notices::show(cx, format!("“{name}” finished")),
        Message::Silent => {}
        Message::Error(text) => {
            if announced {
                // Replace the sticky "Running …" notice.
                crate::notices::show(cx, format!("“{name}” failed"));
            }
            crate::notices::show_error(cx, text);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Message {
    Notice(String),
    Silent,
    Error(String),
}

fn outcome_message(name: &str, outcome: &Outcome, timeout: Option<Duration>) -> Message {
    match outcome {
        Outcome::Exited { stdout, .. } if outcome.succeeded() => match process::last_line(stdout) {
            Some(line) => Message::Notice(clip(line)),
            None => Message::Silent,
        },
        Outcome::Exited { status, stderr, .. } => Message::Error(format!(
            "“{name}” failed: {}",
            clip(&process::failure_reason(*status, stderr))
        )),
        Outcome::TimedOut => Message::Error(match timeout {
            Some(limit) => format!(
                "“{name}” was stopped after {} (its time limit)",
                format_duration(limit)
            ),
            None => format!("“{name}” was stopped (time limit)"),
        }),
        Outcome::Cancelled => Message::Notice(format!("Stopped “{name}”")),
        Outcome::NotStarted(e) => {
            Message::Error(format!("“{name}” couldn't start: {}", start_failure(e)))
        }
    }
}

fn start_failure(e: &std::io::Error) -> String {
    match (e.kind(), e.raw_os_error()) {
        (_, Some(libc::ENOEXEC)) => "it needs a #! line such as #!/bin/sh".into(),
        (std::io::ErrorKind::PermissionDenied, _) => {
            "it isn't executable (chmod +x) or its interpreter can't run".into()
        }
        (std::io::ErrorKind::NotFound, _) => {
            "it is no longer in the Scripts folder, or its interpreter is missing".into()
        }
        _ => e.to_string(),
    }
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_NOTICE_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_NOTICE_CHARS - 1).collect();
    out.push('…');
    out
}

/// "45 s", "10 min", "1 h 30 min".
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs().max(1);
    if secs < 60 {
        return format!("{secs} s");
    }
    let (hours, minutes) = (secs / 3600, (secs % 3600 + 30) / 60);
    match (hours, minutes) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

// The tests build Unix exit statuses; script actions are not offered on
// Windows yet.
#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::*;

    #[test]
    fn path_gets_homebrew_appended_once() {
        assert_eq!(
            extended_path(Some(OsStr::new("/usr/bin:/bin"))),
            "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin"
        );
        assert_eq!(
            extended_path(Some(OsStr::new("/opt/homebrew/bin:/usr/bin"))),
            "/opt/homebrew/bin:/usr/bin:/usr/local/bin"
        );
        assert_eq!(
            extended_path(None),
            "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin"
        );
    }

    #[test]
    fn arguments_are_sorted_and_mirrored_in_the_environment() {
        let action = RunScript {
            script: "/s/x.sh".into(),
            name: "X".into(),
            paths: vec!["/d/b".into(), "/d/a".into(), "/d/b".into()],
            folder: "/d".into(),
        };
        let spec = spec_for(&action);
        assert_eq!(spec.args, vec![OsString::from("/d/a"), "/d/b".into()]);
        let env: std::collections::HashMap<_, _> = spec.env.into_iter().collect();
        assert_eq!(env["NOTFINDER_PATHS"], "/d/a\n/d/b");
        assert_eq!(env["NOTFINDER_DIR"], "/d");
    }

    #[test]
    fn messages() {
        let exited = |code: i32, stdout: &str, stderr: &str| Outcome::Exited {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        };
        assert_eq!(
            outcome_message("Copy", &exited(0, "Copied /a\n", ""), None),
            Message::Notice("Copied /a".into())
        );
        assert_eq!(
            outcome_message("Copy", &exited(0, "\n", "noise"), None),
            Message::Silent
        );
        assert_eq!(
            outcome_message("Zip", &exited(2, "", "zip: bad\n"), None),
            Message::Error("“Zip” failed: zip: bad".into())
        );
        assert_eq!(
            outcome_message("Zip", &exited(2, "", ""), None),
            Message::Error("“Zip” failed: exit status 2".into())
        );
        let timed_out = Outcome::TimedOut;
        assert_eq!(
            outcome_message("Slow", &timed_out, Some(Duration::from_secs(600))),
            Message::Error("“Slow” was stopped after 10 min (its time limit)".into())
        );
        assert_eq!(
            outcome_message("Slow", &Outcome::Cancelled, None),
            Message::Notice("Stopped “Slow”".into())
        );
        let no_shebang = Outcome::NotStarted(std::io::Error::from_raw_os_error(libc::ENOEXEC));
        assert_eq!(
            outcome_message("Raw", &no_shebang, None),
            Message::Error("“Raw” couldn't start: it needs a #! line such as #!/bin/sh".into())
        );
    }

    #[test]
    fn long_output_is_clipped() {
        let long = "x".repeat(1000);
        let clipped = clip(&long);
        assert_eq!(clipped.chars().count(), MAX_NOTICE_CHARS);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(45)), "45 s");
        assert_eq!(format_duration(Duration::from_secs(600)), "10 min");
        assert_eq!(format_duration(Duration::from_secs(3600)), "1 h");
        assert_eq!(format_duration(Duration::from_secs(5400)), "1 h 30 min");
    }
}
