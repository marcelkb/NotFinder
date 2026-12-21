//! Quick Actions and Services for a single local item
//! (docs/specs/26-scripts-and-image-tools.md, spec 21 group 5).
//!
//! * Quick Actions › for images: Rotate Left / Right (in place), Markup
//!   (Preview), Create PDF, Convert to JPEG / PNG / HEIC and, with the
//!   bundled `nf-cutout` helper on macOS 14 or later, Remove Background;
//!   for PDFs: Markup. New files get a free name beside the original.
//! * Services ›: Set Desktop Picture (images) and Open in <Terminal> for
//!   every terminal app installed.
//!
//! For the item menu: [`menu_entries`] (both submenus), or
//! [`quick_actions`] / [`services`] for their contents. The helper and the
//! terminals are looked up in the background at startup (and again, at
//! most every 30 s, when a menu asks), so building a menu never blocks.
//! Handlers run the work off the UI thread, refresh the tab afterwards and
//! report failures in the error toast.
//!
//! Files: `formats.rs` (types and names), `naming.rs` (free names),
//! `terminals.rs` (the terminal apps), `ops.rs` (the tools).

mod formats;
mod naming;
mod ops;
mod terminals;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{prelude::*, App, Context, Div, Global, NoAction, Stateful};

use crate::actions::image_tools as act;
use crate::ui::{MenuEntry, MenuItem};
use crate::workspace::Workspace;
use formats::FileType;

/// The helper's file name next to the main executable.
pub const CUTOUT_HELPER: &str = "nf-cutout";
/// The Vision request behind Remove Background needs macOS 14.
const CUTOUT_MIN_MACOS: u32 = 14;
/// How often a menu may trigger a new look for helpers and terminals.
const REDETECT_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
struct ImageTools {
    /// The background-removal helper, when it is bundled and usable.
    cutout: Option<PathBuf>,
    terminals: Vec<terminals::Installed>,
    detected_at: Option<Instant>,
    detecting: bool,
}

impl Global for ImageTools {}

pub fn init(cx: &mut App) {
    cx.set_global(ImageTools::default());
    detect(cx);
}

/// Look for the helper and the terminals in the background.
fn detect(cx: &mut App) {
    if !cx.has_global::<ImageTools>() {
        return;
    }
    let state = cx.global_mut::<ImageTools>();
    if state.detecting {
        return;
    }
    state.detecting = true;
    let found = cx.background_executor().spawn(async {
        let cutout = find_cutout_helper();
        let terminals = terminals::detect(&nf_core::places::home_dir());
        (cutout, terminals)
    });
    cx.spawn(async move |cx| {
        let (cutout, terminals) = found.await;
        cx.update(|cx| {
            let state = cx.global_mut::<ImageTools>();
            state.cutout = cutout;
            state.terminals = terminals;
            state.detected_at = Some(Instant::now());
            state.detecting = false;
        })
        .ok();
    })
    .detach();
}

fn redetect_if_stale(cx: &mut App) {
    let stale = cx
        .try_global::<ImageTools>()
        .and_then(|s| s.detected_at)
        .is_some_and(|at| at.elapsed() >= REDETECT_AFTER);
    if stale {
        detect(cx);
    }
}

/// `NOTFINDER_CUTOUT_HELPER` (development builds) or `nf-cutout` next to
/// the main executable; only on macOS 14 or later.
fn find_cutout_helper() -> Option<PathBuf> {
    if crate::platform::services::macos_major_version().is_some_and(|v| v < CUTOUT_MIN_MACOS) {
        return None;
    }
    let path = match std::env::var_os("NOTFINDER_CUTOUT_HELPER").filter(|p| !p.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().ok()?.parent()?.join(CUTOUT_HELPER),
    };
    is_executable_file(&path).then_some(path)
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Whether Remove Background is offered (the helper is bundled and macOS
/// is new enough).
#[allow(dead_code)] // the command palette may check this
pub fn remove_background_available(cx: &App) -> bool {
    cx.try_global::<ImageTools>()
        .is_some_and(|s| s.cutout.is_some())
}

/// The item menu's "Quick Actions ›" and "Services ›" submenus for a
/// single local item (spec 21 group 5).
#[allow(dead_code)] // the item menu (context-menu area) adds these
pub fn menu_entries(path: &Path, is_dir: bool, cx: &mut App) -> Vec<MenuEntry> {
    vec![
        MenuEntry::submenu("Quick Actions", quick_actions(path, is_dir, cx)),
        MenuEntry::submenu("Services", services(path, is_dir, cx)),
    ]
}

/// The contents of "Quick Actions ›": the image or PDF tools, or a
/// disabled "No quick actions" row.
pub fn quick_actions(path: &Path, is_dir: bool, cx: &mut App) -> Vec<MenuEntry> {
    redetect_if_stale(cx);
    let name = nf_core::entry::display_name(path);
    let cutout = cx
        .try_global::<ImageTools>()
        .is_some_and(|s| s.cutout.is_some());
    let entries = quick_action_entries(path, &name, formats::file_type(&name, is_dir), cutout);
    if entries.is_empty() {
        vec![disabled("No quick actions")]
    } else {
        entries
    }
}

fn quick_action_entries(
    path: &Path,
    name: &str,
    file_type: FileType,
    cutout: bool,
) -> Vec<MenuEntry> {
    let path = path.to_path_buf();
    let markup = MenuEntry::item("Markup", act::OpenInPreview { path: path.clone() });
    match file_type {
        FileType::Other => Vec::new(),
        FileType::Pdf => vec![markup],
        FileType::Image => {
            let mut out = vec![
                MenuEntry::item(
                    "Rotate Left",
                    act::RotateImage {
                        path: path.clone(),
                        clockwise: false,
                    },
                ),
                MenuEntry::item(
                    "Rotate Right",
                    act::RotateImage {
                        path: path.clone(),
                        clockwise: true,
                    },
                ),
                markup,
                MenuEntry::Separator,
                MenuEntry::item("Create PDF", act::CreatePdf { path: path.clone() }),
            ];
            for format in formats::conversions_for(name) {
                out.push(MenuEntry::item(
                    format!("Convert to {}", format.label()),
                    act::ConvertImage {
                        path: path.clone(),
                        format,
                    },
                ));
            }
            if cutout {
                out.push(MenuEntry::Separator);
                out.push(MenuEntry::item(
                    "Remove Background",
                    act::RemoveBackground { path },
                ));
            }
            out
        }
    }
}

/// The contents of "Services ›": Set Desktop Picture for images, then
/// "Open in <Terminal>" for each terminal found (the folder itself, or a
/// file's folder), or a disabled "No services" row.
pub fn services(path: &Path, is_dir: bool, cx: &mut App) -> Vec<MenuEntry> {
    redetect_if_stale(cx);
    let name = nf_core::entry::display_name(path);
    let mut out = Vec::new();
    if formats::file_type(&name, is_dir) == FileType::Image
        && crate::platform::CAPABILITIES.desktop_picture
    {
        out.push(MenuEntry::item(
            "Set Desktop Picture",
            act::SetDesktopPicture {
                path: path.to_path_buf(),
            },
        ));
        out.push(MenuEntry::Separator);
    }
    let folder = if is_dir && !is_package(&name) {
        Some(path.to_path_buf())
    } else {
        path.parent().map(Path::to_path_buf)
    };
    if let (Some(folder), Some(state)) = (folder, cx.try_global::<ImageTools>()) {
        for terminal in &state.terminals {
            out.push(MenuEntry::item(
                format!("Open in {}", terminal.name),
                act::OpenInTerminal {
                    terminal: terminal.id,
                    app: terminal.app.clone(),
                    folder: folder.clone(),
                },
            ));
        }
    }
    let out = crate::ui::menu_model::tidy(out);
    if out.is_empty() {
        vec![disabled("No services")]
    } else {
        out
    }
}

fn is_package(name: &str) -> bool {
    nf_core::entry::extension_of(name).is_some_and(|ext| nf_core::kind::is_package_extension(&ext))
}

fn disabled(label: &'static str) -> MenuEntry {
    MenuItem::new(label, NoAction).enabled(false).into()
}

/// Run `job` off the UI thread; then report its result with `done` and
/// refresh the tab it was started from if it still shows the same folder.
fn run_job<T: Send + 'static>(
    ws: &mut Workspace,
    cx: &mut Context<Workspace>,
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(Result<T, String>, &mut App) + 'static,
) {
    let tab = ws.active_tab(cx);
    let shown = tab.read(cx).location().clone();
    let tab = tab.downgrade();
    let task = cx.background_executor().spawn(async move { job() });
    cx.spawn(async move |_, cx| {
        let result = task.await;
        cx.update(|cx| {
            let changed = result.is_ok();
            done(result, cx);
            if let Some(tab) = tab.upgrade().filter(|_| changed) {
                if tab.read(cx).location() == &shown {
                    tab.update(cx, |tab, cx| tab.refresh(cx));
                }
            }
        })
        .ok();
    })
    .detach();
}

fn created(result: Result<PathBuf, String>, failed: String, cx: &mut App) {
    match result {
        Ok(path) => crate::status_bar::flash(
            cx,
            format!("Created “{}”", nf_core::entry::display_name(&path)),
            crate::status_bar::FLASH_DURATION,
        ),
        Err(reason) => crate::notices::show_error(cx, format!("{failed}: {reason}")),
    }
}

fn name_of(path: &Path) -> String {
    nf_core::entry::display_name(path)
}

/// Register the handlers on the workspace root (`workspace/actions.rs`).
pub fn register(element: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element
        .on_action(cx.listener(|ws, a: &act::RotateImage, _, cx| {
            let (path, clockwise) = (a.path.clone(), a.clockwise);
            let name = name_of(&path);
            run_job(
                ws,
                cx,
                move || ops::rotate(&path, clockwise),
                move |result, cx| match result {
                    Ok(()) => crate::status_bar::flash(
                        cx,
                        format!("Rotated “{name}”"),
                        crate::status_bar::FLASH_DURATION,
                    ),
                    Err(reason) => crate::notices::show_error(
                        cx,
                        format!("Couldn't rotate “{name}”: {reason}"),
                    ),
                },
            );
        }))
        .on_action(cx.listener(|ws, a: &act::ConvertImage, _, cx| {
            let (path, format) = (a.path.clone(), a.format);
            let failed = format!(
                "Couldn't convert “{}” to {}",
                name_of(&path),
                format.label()
            );
            run_job(
                ws,
                cx,
                move || ops::convert(&path, format),
                move |result, cx| created(result, failed, cx),
            );
        }))
        .on_action(cx.listener(|ws, a: &act::CreatePdf, _, cx| {
            let path = a.path.clone();
            let failed = format!("Couldn't create a PDF from “{}”", name_of(&path));
            run_job(
                ws,
                cx,
                move || ops::create_pdf(&path),
                move |result, cx| created(result, failed, cx),
            );
        }))
        .on_action(cx.listener(|ws, a: &act::RemoveBackground, _, cx| {
            let Some(helper) = cx.global::<ImageTools>().cutout.clone() else {
                return;
            };
            let path = a.path.clone();
            let failed = format!("Couldn't remove the background of “{}”", name_of(&path));
            crate::status_bar::flash(
                cx,
                format!("Removing the background of “{}”…", name_of(&path)),
                Duration::from_secs(10),
            );
            run_job(
                ws,
                cx,
                move || ops::remove_background(&helper, &path),
                move |result, cx| {
                    if result.is_err() {
                        // End the "Removing …" flash; the error toast explains.
                        crate::status_bar::flash(cx, "", Duration::ZERO);
                    }
                    created(result, failed, cx)
                },
            );
        }))
        .on_action(cx.listener(|_, a: &act::OpenInPreview, _, cx| {
            let path = a.path.clone();
            in_background(
                cx,
                move || ops::open_in_preview(&path),
                "Couldn't open Preview",
            );
        }))
        .on_action(cx.listener(|_, a: &act::OpenInTerminal, _, cx| {
            let a = a.clone();
            let failed = match terminals::by_id(a.terminal) {
                Some(t) => format!("Couldn't open {}", t.name),
                None => "Couldn't open the terminal".to_string(),
            };
            in_background(
                cx,
                move || ops::open_in_terminal(a.terminal, &a.app, &a.folder),
                failed,
            );
        }))
        .on_action(cx.listener(|_, a: &act::SetDesktopPicture, _, cx| {
            // AppKit's screen list: on the main thread, and quick.
            match crate::platform::services::set_desktop_picture(&a.path) {
                Ok(()) => crate::status_bar::flash(
                    cx,
                    "Desktop picture set",
                    crate::status_bar::FLASH_DURATION,
                ),
                Err(reason) => crate::notices::show_error(
                    cx,
                    format!("Couldn't set the desktop picture: {reason}"),
                ),
            }
        }))
}

/// Run `job` off the UI thread; show `failed: reason` if it fails.
fn in_background(
    cx: &mut Context<Workspace>,
    job: impl FnOnce() -> Result<(), String> + Send + 'static,
    failed: impl Into<String>,
) {
    let failed = failed.into();
    let task = cx.background_executor().spawn(async move { job() });
    cx.spawn(async move |_, cx| {
        if let Err(reason) = task.await {
            cx.update(|cx| crate::notices::show_error(cx, format!("{failed}: {reason}")))
                .ok();
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                MenuEntry::Item(item) => item.label.to_string(),
                MenuEntry::Separator => "—".into(),
                MenuEntry::Header(h) => h.to_string(),
                MenuEntry::Submenu { label, .. } => format!("{label} ›"),
            })
            .collect()
    }

    fn quick(name: &str, is_dir: bool, cutout: bool) -> Vec<String> {
        let path = Path::new("/tmp").join(name);
        labels(&quick_action_entries(
            &path,
            name,
            formats::file_type(name, is_dir),
            cutout,
        ))
    }

    #[test]
    fn image_quick_actions() {
        assert_eq!(
            quick("photo.jpg", false, true),
            [
                "Rotate Left",
                "Rotate Right",
                "Markup",
                "—",
                "Create PDF",
                "Convert to PNG",
                "Convert to HEIC",
                "—",
                "Remove Background"
            ]
        );
        let without_helper = quick("photo.png", false, false);
        assert!(!without_helper.contains(&"Remove Background".to_string()));
        assert!(without_helper.contains(&"Convert to JPEG".to_string()));
        assert!(!without_helper.contains(&"Convert to PNG".to_string()));
    }

    #[test]
    fn pdfs_and_others() {
        assert_eq!(quick("doc.pdf", false, true), ["Markup"]);
        assert!(quick("notes.txt", false, true).is_empty());
        assert!(quick("Pictures.png", true, true).is_empty());
    }
}
