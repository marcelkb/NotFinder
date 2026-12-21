//! Open With (spec 22, spec 40 F07): the apps LaunchServices offers for a
//! file, opening a file with one of them, and Share (the system share
//! popover).
//!
//! The app lists are safe to build on a background thread; the share
//! picker needs the main thread and the window's view.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{NSSharingServicePicker, NSView, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};

use crate::files::{file_url, url_path};

/// At most this many apps in the Open With submenu.
pub const MAX_APPS: usize = 16;

// UTType lives in UniformTypeIdentifiers; make sure it is loaded.
#[link(name = "UniformTypeIdentifiers", kind = "framework")]
extern "C" {}

pub use nf_core::desktop::AppChoice;

/// De-duplicate by display name, sort case-insensitively, keep at most
/// [`MAX_APPS`], and mark the default. Pure.
pub fn choose_apps(apps: Vec<PathBuf>, default: Option<&Path>) -> Vec<AppChoice> {
    let mut out: Vec<AppChoice> = Vec::new();
    for path in apps {
        let name = app_name(&path);
        let is_default = default == Some(path.as_path());
        match out.iter_mut().find(|a| a.name == name) {
            Some(existing) => existing.is_default |= is_default,
            None => out.push(AppChoice {
                name,
                path,
                is_default,
            }),
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    // Keep the default even when the list is cut.
    if out.len() > MAX_APPS {
        let default = out.iter().position(|a| a.is_default);
        let mut kept: Vec<AppChoice> = out.iter().take(MAX_APPS).cloned().collect();
        if let Some(ix) = default.filter(|&ix| ix >= MAX_APPS) {
            kept.pop();
            kept.push(out[ix].clone());
            kept.sort_by_key(|a| a.name.to_lowercase());
        }
        out = kept;
    }
    out
}

fn app_name(path: &Path) -> String {
    let name = crate::files::file_name_of(path);
    name.strip_suffix(".app").unwrap_or(&name).to_string()
}

fn paths(urls: &NSArray<NSURL>) -> Vec<PathBuf> {
    urls.iter().filter_map(|u| url_path(&u)).collect()
}

/// Apps that can open `path`. When none claims it and `looks_like_text`
/// says it is text, the apps for plain text instead (F07).
pub fn apps_for(path: &Path, looks_like_text: impl FnOnce() -> bool) -> Vec<AppChoice> {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let url = file_url(path);
        let default = workspace
            .URLForApplicationToOpenURL(&url)
            .and_then(|u| url_path(&u));
        let apps = paths(&workspace.URLsForApplicationsToOpenURL(&url));
        if !apps.is_empty() {
            return choose_apps(apps, default.as_deref());
        }
        if !looks_like_text() {
            return Vec::new();
        }
        choose_apps(plain_text_apps(&workspace), None)
    })
}

fn plain_text_apps(workspace: &NSWorkspace) -> Vec<PathBuf> {
    let Some(class) = AnyClass::get(c"UTType") else {
        return Vec::new();
    };
    let identifier = NSString::from_str("public.plain-text");
    // SAFETY: +[UTType typeWithIdentifier:] takes an NSString and returns
    // a UTType or nil.
    let plain: Option<Retained<AnyObject>> =
        unsafe { msg_send![class, typeWithIdentifier: &*identifier] };
    let Some(plain) = plain else {
        return Vec::new();
    };
    // SAFETY: -[NSWorkspace URLsForApplicationsToOpenContentType:] (macOS
    // 12+) takes a UTType and returns an array of app URLs.
    let urls: Retained<NSArray<NSURL>> =
        unsafe { msg_send![workspace, URLsForApplicationsToOpenContentType: &*plain] };
    paths(&urls)
}

/// Open `paths` with the app at `app`.
pub fn open_with(paths: &[PathBuf], app: &Path) {
    autoreleasepool(|_| {
        let urls: Vec<Retained<NSURL>> = paths.iter().map(|p| file_url(p)).collect();
        let configuration = NSWorkspaceOpenConfiguration::configuration();
        NSWorkspace::sharedWorkspace()
            .openURLs_withApplicationAtURL_configuration_completionHandler(
                &NSArray::from_retained_slice(&urls),
                &file_url(app),
                &configuration,
                None,
            );
    })
}

/// Show the system share popover (AirDrop, Mail, Messages, …) for
/// `paths`, anchored at `point` (window coordinates from the top-left).
///
/// # Safety
/// `ns_view` must point to a live `NSView` in a window; main thread only.
pub unsafe fn show_share_picker(ns_view: *mut c_void, paths: &[PathBuf], point: (f64, f64)) {
    if ns_view.is_null() || paths.is_empty() || MainThreadMarker::new().is_none() {
        return;
    }
    autoreleasepool(|_| {
        // SAFETY: the caller guarantees a live NSView.
        let view: &NSView = unsafe { &*(ns_view as *const NSView) };
        let urls: Vec<Retained<AnyObject>> = paths
            .iter()
            .map(|p| Retained::into_super(Retained::into_super(file_url(p))))
            .collect();
        let items = NSArray::from_retained_slice(&urls);
        // SAFETY: the items are NSURLs, which the picker accepts.
        let picker = unsafe {
            NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items)
        };
        let height = view.bounds().size.height;
        let y = if view.isFlipped() {
            point.1
        } else {
            height - point.1
        };
        let rect = NSRect::new(NSPoint::new(point.0, y), NSSize::new(1.0, 1.0));
        picker.showRelativeToRect_ofView_preferredEdge(rect, view, NSRectEdge::MinY);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_deduplicated_sorted_and_capped() {
        let apps = vec![
            PathBuf::from("/Applications/TextEdit.app"),
            PathBuf::from("/System/Applications/TextEdit.app"),
            PathBuf::from("/Applications/bbedit.app"),
            PathBuf::from("/Applications/Xcode.app"),
        ];
        let chosen = choose_apps(apps, Some(Path::new("/System/Applications/TextEdit.app")));
        let names: Vec<_> = chosen.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["bbedit", "TextEdit", "Xcode"]);
        assert!(chosen[1].is_default);
        let many: Vec<PathBuf> = (0..20)
            .map(|i| PathBuf::from(format!("/A/App{i:02}.app")))
            .collect();
        let capped = choose_apps(many, Some(Path::new("/A/App19.app")));
        assert_eq!(capped.len(), MAX_APPS);
        assert!(capped.iter().any(|a| a.is_default));
    }

    #[test]
    fn rust_sources_get_an_app() {
        let dir = std::env::temp_dir().join(format!("nf-openwith-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let apps = apps_for(&file, || true);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!apps.is_empty(), "no app for a .rs file");
    }
}
