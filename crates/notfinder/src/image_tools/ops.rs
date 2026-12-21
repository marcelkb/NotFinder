//! The Quick Actions and Services work itself, with the system tools:
//! `sips` (rotate, convert, PDF), the bundled `nf-cutout` helper (Remove
//! Background) and `open` (Preview, terminals). Every function blocks:
//! call it on a background thread. Errors are short, user-facing reasons.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::formats;
use super::naming;
use super::terminals::{self, Launch};
use crate::actions::image_tools::ImageFormat;
use crate::scripts::process::{self, Outcome, Spec};

const SIPS: &str = "/usr/bin/sips";
const OPEN: &str = "/usr/bin/open";
/// Generous limits: a huge TIFF can take a while; a stuck tool must not
/// hang around forever.
const SIPS_TIMEOUT: Duration = Duration::from_secs(180);
const CUTOUT_TIMEOUT: Duration = Duration::from_secs(180);
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);

/// Rotate the image in place by 90° (clockwise for Rotate Right).
pub fn rotate(path: &Path, clockwise: bool) -> Result<(), String> {
    let degrees = if clockwise { "90" } else { "270" };
    let spec = Spec::new(SIPS)
        .arg("-r")
        .arg(degrees)
        .arg(path)
        .timeout(SIPS_TIMEOUT);
    run_tool(&spec, sips_reason)
}

/// Write the image as `format` beside it ("<stem>.jpg", free name).
pub fn convert(path: &Path, format: ImageFormat) -> Result<PathBuf, String> {
    sips_to(path, format.sips_format(), format.extension())
}

/// Write the image as "<stem>.pdf" beside it (free name).
pub fn create_pdf(path: &Path) -> Result<PathBuf, String> {
    sips_to(path, "pdf", "pdf")
}

fn sips_to(path: &Path, format: &str, ext: &str) -> Result<PathBuf, String> {
    write_beside(path, &stem_of(path), ext, |tmp| {
        let mut spec = Spec::new(SIPS).arg("-s").arg("format").arg(format);
        if matches!(format, "jpeg" | "heic") {
            spec = spec.arg("-s").arg("formatOptions").arg("high");
        }
        let spec = spec.arg(path).arg("--out").arg(tmp).timeout(SIPS_TIMEOUT);
        run_tool(&spec, sips_reason)
    })
}

/// Write "<stem> (no background).png" beside the image with the
/// `nf-cutout` helper.
pub fn remove_background(helper: &Path, path: &Path) -> Result<PathBuf, String> {
    let name = nf_core::entry::display_name(path);
    write_beside(path, &formats::cutout_stem(&name), "png", |tmp| {
        let spec = Spec::new(helper).arg(path).arg(tmp).timeout(CUTOUT_TIMEOUT);
        run_tool(&spec, |stderr| {
            process::last_line(stderr).map(str::to_string)
        })
    })
}

/// Open the file in Preview (Markup).
pub fn open_in_preview(path: &Path) -> Result<(), String> {
    let spec = Spec::new(OPEN)
        .arg("-b")
        .arg("com.apple.Preview")
        .arg(path)
        .timeout(OPEN_TIMEOUT);
    run_tool(&spec, |stderr| {
        process::last_line(stderr).map(str::to_string)
    })
}

/// Open `folder` in the terminal `terminal_id` installed at `app`.
pub fn open_in_terminal(terminal_id: &str, app: &Path, folder: &Path) -> Result<(), String> {
    let launch = terminals::by_id(terminal_id)
        .map(|t| t.launch)
        .unwrap_or(Launch::OpenFolder);
    let mut spec = Spec::new(OPEN).timeout(OPEN_TIMEOUT);
    spec.args = terminals::open_args(launch, app, folder);
    run_tool(&spec, |stderr| {
        process::last_line(stderr).map(str::to_string)
    })
}

fn stem_of(path: &Path) -> String {
    formats::stem(&nf_core::entry::display_name(path)).to_string()
}

/// Let `write` produce a file at a temporary path in `path`'s folder, then
/// move it to the first free "<stem>.<ext>" there. The temporary file is
/// removed on failure.
fn write_beside(
    path: &Path,
    stem: &str,
    ext: &str,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let dir = path
        .parent()
        .ok_or_else(|| "the file has no folder".to_string())?;
    let tmp = naming::temp_path(dir, ext);
    let result = write(&tmp).and_then(|()| {
        let written = std::fs::metadata(&tmp).is_ok_and(|m| m.is_file() && m.len() > 0);
        if !written {
            return Err("the tool wrote no file".to_string());
        }
        naming::place(&tmp, dir, stem, ext).map_err(|e| e.to_string())
    });
    if result.is_err() {
        std::fs::remove_file(&tmp).ok();
    }
    result
}

/// Run a tool to completion; on failure the reason `explain` finds in its
/// stderr, else the generic one.
fn run_tool(spec: &Spec, explain: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    let never = AtomicBool::new(false);
    match process::run(spec, &never) {
        outcome if outcome.succeeded() => Ok(()),
        Outcome::Exited { status, stderr, .. } => {
            Err(explain(&stderr).unwrap_or_else(|| process::failure_reason(status, &stderr)))
        }
        Outcome::TimedOut => Err("it took too long and was stopped".into()),
        Outcome::Cancelled => Err("it was stopped".into()),
        Outcome::NotStarted(e) => Err(format!("can't start {}: {e}", spec.program.display())),
    }
}

/// sips ends its error output with a usage hint; the useful line is the
/// first "Error: …".
fn sips_reason(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("Error:"))
        .map(|reason| reason.trim().trim_end_matches('.').to_string())
        .filter(|reason| !reason.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripts::testdir::TestDir;

    /// A small PNG made with the `image` crate.
    fn sample_png(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let path = dir.join(name);
        let img = image::RgbaImage::from_fn(width, height, |x, _| {
            image::Rgba([(x * 255 / width) as u8, 80, 160, 255])
        });
        img.save(&path).unwrap();
        path
    }

    fn dimensions(path: &Path) -> (u32, u32) {
        image::image_dimensions(path).unwrap()
    }

    #[test]
    fn sips_errors() {
        let stderr =
            "Error: Cannot extract image from file.\nError 13: an unknown error occurred\n\
                      Try 'sips --help' for help using this tool\n";
        assert_eq!(
            sips_reason(stderr).as_deref(),
            Some("Cannot extract image from file")
        );
        assert_eq!(sips_reason("Warning: something\n"), None);
    }

    #[test]
    fn converts_beside_the_original_with_free_names() {
        let dir = TestDir::new("image-tools");
        let png = sample_png(dir.path(), "photo.png", 40, 20);
        std::fs::write(dir.path().join("photo.jpg"), "taken").unwrap();
        let jpg = convert(&png, ImageFormat::Jpeg).unwrap();
        assert_eq!(jpg, dir.path().join("photo 2.jpg"));
        assert_eq!(dimensions(&jpg), (40, 20));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("photo.jpg")).unwrap(),
            "taken"
        );
        let pdf = create_pdf(&png).unwrap();
        assert_eq!(pdf, dir.path().join("photo.pdf"));
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        // No temporary files are left behind.
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".nf-tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn rotates_in_place() {
        let dir = TestDir::new("image-tools");
        let png = sample_png(dir.path(), "wide.png", 30, 10);
        rotate(&png, true).unwrap();
        assert_eq!(dimensions(&png), (10, 30));
        rotate(&png, false).unwrap();
        assert_eq!(dimensions(&png), (30, 10));
    }

    #[test]
    fn broken_images_fail_cleanly() {
        let dir = TestDir::new("image-tools");
        let junk = dir.path().join("junk.png");
        std::fs::write(&junk, b"definitely not a png").unwrap();
        let err = convert(&junk, ImageFormat::Heic).unwrap_err();
        assert!(!err.is_empty());
        assert!(!dir.path().join("junk.heic").exists());
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[test]
    // A /bin/sh stand-in for the macOS-only cutout helper.
    #[cfg(unix)]
    fn remove_background_reports_the_helpers_message() {
        let dir = TestDir::new("image-tools");
        let png = sample_png(dir.path(), "cat.png", 8, 8);
        let helper = dir.path().join("fake-cutout");
        std::fs::write(
            &helper,
            "#!/bin/sh\necho 'no foreground subject found' >&2\nexit 3\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            remove_background(&helper, &png).unwrap_err(),
            "no foreground subject found"
        );
        // A helper that succeeds: its output lands under the free name.
        std::fs::write(&helper, "#!/bin/sh\ncp \"$1\" \"$2\"\n").unwrap();
        let out = remove_background(&helper, &png).unwrap();
        assert_eq!(out, dir.path().join("cat (no background).png"));
        let again = remove_background(&helper, &png).unwrap();
        assert_eq!(again, dir.path().join("cat (no background) 2.png"));
    }
}
