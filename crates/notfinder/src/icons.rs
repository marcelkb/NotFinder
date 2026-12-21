//! Real macOS file icons, rendered off the main thread and cached
//! (spec 12 "Icons and badges").
//!
//! Icons are keyed by [`nf_core::icon_key::IconKey`]: one image per file
//! extension, one for plain folders, and per path for items with their own
//! icon (apps, special folders, custom icons). Until an icon is ready the
//! generic folder or document icon is shown; those two are rendered at
//! startup so the first frame never shows a gap.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Global, RenderImage};
use image::{Frame, RgbaImage};
use nf_core::desktop::{GENERIC_DOCUMENT_ICON_PATH, GENERIC_FOLDER_ICON_PATH};
use nf_core::icon_key::{icon_key, IconKey};
use nf_core::Entry;
use smallvec::SmallVec;

/// Icons are rendered at 2× their point size for Retina displays.
const SCALE: u32 = 2;
/// List and sidebar icon size in points.
pub const SMALL: u32 = 16;

enum Slot {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

pub struct IconCache {
    slots: HashMap<(IconKey, u32), Slot>,
    home: PathBuf,
}

impl Global for IconCache {}

pub fn init(cx: &mut App) {
    let mut cache = IconCache {
        slots: HashMap::new(),
        home: nf_core::places::home_dir(),
    };
    // A plain system folder and a missing file give the generic icons.
    for (key, path) in [
        (IconKey::Folder, Path::new(GENERIC_FOLDER_ICON_PATH)),
        (IconKey::Document, Path::new(GENERIC_DOCUMENT_ICON_PATH)),
    ] {
        let pack = crate::theme::icon_pack::current(cx);
        let slot = pack_or_render(pack, &key, &cache.home, path, SMALL)
            .map(Slot::Ready)
            .unwrap_or(Slot::Failed);
        cache.slots.insert((key, SMALL), slot);
    }
    cx.set_global(cache);
}

/// Drop every cached icon and render them again (the icon pack changed).
pub fn clear_cache(cx: &mut App) {
    init(cx);
    cx.refresh_windows();
}

/// The icon pack's image for `key` if it has one, else the macOS icon.
fn pack_or_render(
    pack: Option<PathBuf>,
    key: &IconKey,
    home: &Path,
    path: &Path,
    points: u32,
) -> Option<Arc<RenderImage>> {
    use crate::theme::icon_pack;
    pack.and_then(|dir| icon_pack::image_for(&dir, key, home))
        .and_then(|file| icon_pack::load(&file))
        .or_else(|| render(path, points))
}

fn to_render_image(pixels: crate::platform::IconPixels) -> Option<Arc<RenderImage>> {
    let mut bgra = pixels.rgba;
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(pixels.width, pixels.height, bgra)?;
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(
        Frame::new(buffer),
        1,
    ))))
}

fn render(path: &Path, points: u32) -> Option<Arc<RenderImage>> {
    crate::platform::icon_for_path(path, points * SCALE).and_then(to_render_image)
}

fn generic(key: &IconKey, cx: &App) -> Option<Arc<RenderImage>> {
    let generic = if matches!(key, IconKey::Folder | IconKey::Path(_)) {
        IconKey::Folder
    } else {
        IconKey::Document
    };
    match cx.global::<IconCache>().slots.get(&(generic, SMALL)) {
        Some(Slot::Ready(image)) => Some(image.clone()),
        _ => None,
    }
}

/// The icon for `key`, loading it from `path` in the background if needed.
/// Returns a generic icon until it is ready.
fn get(key: IconKey, path: &Path, points: u32, cx: &mut App) -> Option<Arc<RenderImage>> {
    let slot_key = (key.clone(), points);
    match cx.global::<IconCache>().slots.get(&slot_key) {
        Some(Slot::Ready(image)) => return Some(image.clone()),
        Some(Slot::Loading | Slot::Failed) => return generic(&key, cx),
        None => {}
    }
    cx.global_mut::<IconCache>()
        .slots
        .insert(slot_key.clone(), Slot::Loading);
    let path = path.to_path_buf();
    let (pack, home) = (
        crate::theme::icon_pack::current(cx),
        cx.global::<IconCache>().home.clone(),
    );
    let pack_key = key.clone();
    let task = cx
        .background_executor()
        .spawn(async move { pack_or_render(pack, &pack_key, &home, &path, points) });
    cx.spawn(async move |cx| {
        let image = task.await;
        cx.update(|cx| {
            let slot = image.map(Slot::Ready).unwrap_or(Slot::Failed);
            cx.global_mut::<IconCache>().slots.insert(slot_key, slot);
            cx.refresh_windows();
        })
        .ok();
    })
    .detach();
    generic(&key, cx)
}

/// The icon of a listing entry at 16 pt. Remote entries get generic icons.
pub fn entry_icon(entry: &Entry, is_local: bool, cx: &mut App) -> Option<Arc<RenderImage>> {
    let generic_key = if entry.is_dir {
        IconKey::Folder
    } else {
        IconKey::Document
    };
    if !is_local {
        return match entry.is_dir {
            true => generic(&generic_key, cx),
            false => name_icon(&entry.name, cx),
        };
    }
    let key = icon_key(entry, &cx.global::<IconCache>().home);
    get(key, &entry.path, SMALL, cx)
}

/// The icon of a specific path (sidebar places, volumes) at 16 pt.
pub fn path_icon(path: &Path, cx: &mut App) -> Option<Arc<RenderImage>> {
    get(IconKey::Path(path.to_path_buf()), path, SMALL, cx)
}

/// The generic folder icon at 16 pt.
pub fn folder_icon(cx: &App) -> Option<Arc<RenderImage>> {
    generic(&IconKey::Folder, cx)
}

/// The 16 pt icon of files named `name` that don't exist locally (archive
/// entries): the type icon of its extension, shared with listed files.
pub fn name_icon(name: &str, cx: &mut App) -> Option<Arc<RenderImage>> {
    let Some(ext) = nf_core::entry::extension_of(name) else {
        return generic(&IconKey::Document, cx);
    };
    let slot_key = (IconKey::Extension(ext.clone()), SMALL);
    match cx.global::<IconCache>().slots.get(&slot_key) {
        Some(Slot::Ready(image)) => return Some(image.clone()),
        Some(Slot::Loading | Slot::Failed) => return generic(&IconKey::Document, cx),
        None => {}
    }
    cx.global_mut::<IconCache>()
        .slots
        .insert(slot_key.clone(), Slot::Loading);
    let task = cx.background_executor().spawn(async move {
        crate::platform::icons::icon_for_extension(&ext, SMALL * SCALE).and_then(to_render_image)
    });
    cx.spawn(async move |cx| {
        let image = task.await;
        cx.update(|cx| {
            let slot = image.map(Slot::Ready).unwrap_or(Slot::Failed);
            cx.global_mut::<IconCache>().slots.insert(slot_key, slot);
            cx.refresh_windows();
        })
        .ok();
    })
    .detach();
    generic(&IconKey::Document, cx)
}

/// The icon of a listing entry at `points` pt (Icon view, inspector header,
/// Gallery, "No preview"). Shows the 16 pt icon until the larger one is ready.
pub fn entry_icon_at(
    entry: &Entry,
    is_local: bool,
    points: u32,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    if points == SMALL {
        return entry_icon(entry, is_local, cx);
    }
    if !is_local {
        let (key, path) = if entry.is_dir {
            (IconKey::Folder, Path::new(GENERIC_FOLDER_ICON_PATH))
        } else {
            (IconKey::Document, Path::new(GENERIC_DOCUMENT_ICON_PATH))
        };
        return get(key, path, points, cx);
    }
    let key = icon_key(entry, &cx.global::<IconCache>().home);
    let small = matches!(
        cx.global::<IconCache>().slots.get(&(key.clone(), SMALL)),
        Some(Slot::Ready(_))
    );
    match get(key, &entry.path, points, cx) {
        // `get` falls back to the generic icon; the entry's own small icon
        // is a better stand-in while the large one renders.
        image if small && !is_ready(entry, points, cx) => entry_icon(entry, is_local, cx).or(image),
        image => image,
    }
}

fn is_ready(entry: &Entry, points: u32, cx: &App) -> bool {
    let cache = cx.global::<IconCache>();
    let key = icon_key(entry, &cache.home);
    matches!(cache.slots.get(&(key, points)), Some(Slot::Ready(_)))
}
