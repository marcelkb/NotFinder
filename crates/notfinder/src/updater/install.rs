//! Installing an update in place (docs/specs/28-updater.md "Install and
//! relaunch"): download the DMG of the tag that was found, mount it, verify
//! the app on it, then hand over to a detached helper that swaps the
//! bundles after NotFinder quits. Everything here blocks: run it on the
//! background executor.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};

use super::github::Release;

/// The app bundle an executable belongs to: the nearest ancestor whose name
/// ends in `.app`.
pub fn app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        .map(Path::to_path_buf)
}

/// The running app's bundle, if it runs from one (not under `cargo run`).
pub fn running_bundle() -> Option<PathBuf> {
    app_bundle(&std::env::current_exe().ok()?)
}

/// The Team ID in `codesign -dv` output; `None` for ad-hoc signatures.
pub fn parse_team_id(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != "not set")
        .map(str::to_string)
}

fn team_id_of(app: &Path) -> Option<String> {
    let output = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app)
        .output()
        .ok()?;
    // codesign prints the details on stderr.
    parse_team_id(&String::from_utf8_lossy(&output.stderr))
}

/// Whether this build can replace itself: it runs from a bundle signed by
/// an Apple Developer team. Other builds offer "Download manually"
/// (decision 5).
pub fn can_self_update() -> bool {
    running_bundle().and_then(|b| team_id_of(&b)).is_some()
}

/// A downloaded, mounted and verified update.
pub struct Prepared {
    pub installed: PathBuf,
    pub new_app: PathBuf,
    pub mount_point: PathBuf,
    pub dmg: PathBuf,
}

fn run(command: &mut Command, failure: &str) -> Result<()> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| failure.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        log::warn!(
            "{failure}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        bail!("{failure}")
    }
}

fn detach(mount_point: &Path) {
    let _ = Command::new("/usr/bin/hdiutil")
        .arg("detach")
        .arg(mount_point)
        .arg("-quiet")
        .output();
}

/// Steps 2–6: locate the bundle, download, mount, verify.
pub fn prepare(release: &Release) -> Result<Prepared> {
    let installed = running_bundle().ok_or_else(|| anyhow!("couldn't locate the app bundle"))?;
    let expected_team =
        team_id_of(&installed).ok_or_else(|| anyhow!("this build can't update itself"))?;

    let work = std::env::temp_dir().join(format!("notfinder-update-{}", std::process::id()));
    std::fs::create_dir_all(&work).context("couldn't download")?;
    let dmg = work.join(super::github::DMG_ASSET);
    run(
        Command::new("/usr/bin/curl")
            .args(["--fail", "--location", "--silent", "--max-time", "180"])
            .arg("--output")
            .arg(&dmg)
            .arg(&release.dmg_url),
        "couldn't download",
    )?;

    let mount_point = work.join("mount");
    std::fs::create_dir_all(&mount_point).context("couldn't mount")?;
    run(
        Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-readonly",
                "-noverify",
                "-noautoopen",
            ])
            .arg("-mountpoint")
            .arg(&mount_point)
            .arg(&dmg),
        "couldn't mount",
    )?;

    let verify = || -> Result<PathBuf> {
        let new_app = mount_point.join("NotFinder.app");
        if !new_app.is_dir() {
            bail!("didn't contain the app");
        }
        run(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(&new_app),
            "invalid signature",
        )?;
        run(
            Command::new("/usr/sbin/spctl")
                .args(["--assess", "--type", "execute"])
                .arg(&new_app),
            "not notarized by Apple",
        )?;
        if team_id_of(&new_app).as_deref() != Some(expected_team.as_str()) {
            bail!("signed by an unexpected developer");
        }
        Ok(new_app)
    };
    match verify() {
        Ok(new_app) => Ok(Prepared {
            installed,
            new_app,
            mount_point,
            dmg,
        }),
        Err(e) => {
            detach(&mount_point);
            Err(e)
        }
    }
}

/// The helper that swaps the bundles once NotFinder has quit (step 8). The
/// old app goes to the Trash (or is renamed), never hard-deleted, so macOS
/// keeps the app's privacy permissions.
const HELPER: &str = r#"#!/bin/bash
INSTALLED="$1"; NEW_APP="$2"; MOUNT="$3"; DMG="$4"; PID="$5"; URL="$6"
for _ in $(seq 1 100); do kill -0 "$PID" 2>/dev/null || break; sleep 0.2; done
DIR="$(dirname "$INSTALLED")"; NAME="$(basename "$INSTALLED" .app)"
TMP="$DIR/.$NAME-update-$$.app"
fail() {
  rm -rf "$TMP"
  hdiutil detach "$MOUNT" -quiet || hdiutil detach "$MOUNT" -force -quiet
  open "$DMG" || open "$URL"
  exit 1
}
ditto "$NEW_APP" "$TMP" || fail
xattr -dr com.apple.quarantine "$TMP" 2>/dev/null
STAMP="$(date +%Y%m%d-%H%M%S)"
OLD="$HOME/.Trash/$NAME $STAMP.app"
if ! mv "$INSTALLED" "$OLD" 2>/dev/null; then
  OLD="$DIR/$NAME (old $STAMP).app"
  mv "$INSTALLED" "$OLD" || fail
fi
if ! mv "$TMP" "$INSTALLED"; then
  mv "$OLD" "$INSTALLED"
  fail
fi
hdiutil detach "$MOUNT" -quiet || hdiutil detach "$MOUNT" -force -quiet
rm -f "$DMG"
case "$OLD" in "$HOME/.Trash/"*) ;; *) mv "$OLD" "$HOME/.Trash/" 2>/dev/null ;; esac
open "$INSTALLED"
"#;

/// Step 7: start the detached helper. The caller quits NotFinder next.
pub fn launch_helper(prepared: &Prepared, release: &Release) -> Result<()> {
    let script = prepared
        .dmg
        .parent()
        .unwrap_or(Path::new("/tmp"))
        .join("install-update.sh");
    let started = std::fs::write(&script, HELPER).and_then(|_| {
        let mut helper = Command::new("/bin/bash");
        nf_core::ops::sys::own_process_group(&mut helper);
        helper
            .arg(&script)
            .arg(&prepared.installed)
            .arg(&prepared.new_app)
            .arg(&prepared.mount_point)
            .arg(&prepared.dmg)
            .arg(std::process::id().to_string())
            .arg(&release.page_url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    if let Err(e) = started {
        detach(&prepared.mount_point);
        log::warn!("can't start the update helper: {e}");
        bail!("couldn't start the installer");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_bundle() {
        assert_eq!(
            app_bundle(Path::new(
                "/Applications/NotFinder.app/Contents/MacOS/notfinder"
            )),
            Some(PathBuf::from("/Applications/NotFinder.app"))
        );
        assert_eq!(
            app_bundle(Path::new("/Users/me/src/target/debug/notfinder")),
            None
        );
    }

    #[test]
    fn team_ids() {
        let signed = "Executable=/Applications/NotFinder.app/Contents/MacOS/notfinder\nIdentifier=io.github.pendelinp.notfinder\nTeamIdentifier=ABCDE12345\n";
        assert_eq!(parse_team_id(signed).as_deref(), Some("ABCDE12345"));
        let adhoc = "Signature=adhoc\nTeamIdentifier=not set\n";
        assert_eq!(parse_team_id(adhoc), None);
        assert_eq!(parse_team_id(""), None);
    }
}
