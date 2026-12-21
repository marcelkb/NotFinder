//! The metadata of the optional List view columns (spec 40 F30): Date
//! Taken, Dimensions, Duration and Pages.
//!
//! * Read in the background, only for Mac files of a kind that has them
//!   (`nf_core::media::MediaClass`), only while such a column shows, and
//!   only once a row is drawn, newest requests first, in small batches.
//!   Sorting by one of these columns reads every file of the list (the
//!   order follows as values arrive).
//! * Spotlight's index answers first (`crate::platform::file_meta`); images read
//!   their own header (rotation-correct size, EXIF date), audio and video
//!   their length (AVFoundation) and PDFs their page count when Spotlight
//!   has none.
//! * Values are cached app-wide for up to 20,000 files with the file's
//!   modification date, and written into the entries, so sorting uses them.
//! * Leaving the folder cancels what is still queued.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, Context, Global, Task};
use nf_core::media::{parse_exif_date, MediaClass, MediaMeta, RawMeta};
use nf_core::{Entry, SortKey};

use super::Listing;

/// Files whose metadata is kept app-wide.
const CACHE_CAPACITY: usize = 20_000;
/// Files read per background task.
const BATCH: usize = 24;
/// Background tasks per listing.
const MAX_TASKS: usize = 2;
/// Results arriving within this window are applied together.
const FLUSH_DELAY: Duration = Duration::from_millis(80);

/// Whether sorting by `key` needs the metadata of every file.
pub fn is_media_key(key: SortKey) -> bool {
    matches!(
        key,
        SortKey::DateTaken | SortKey::Dimensions | SortKey::Duration | SortKey::Pages
    )
}

struct Cached {
    modified: SystemTime,
    meta: Arc<MediaMeta>,
    used: u64,
}

/// Metadata by path with the file's modification date; the least
/// recently used are dropped first.
#[derive(Default)]
pub struct MediaCache {
    map: HashMap<PathBuf, Cached>,
    clock: u64,
}

impl Global for MediaCache {}

impl MediaCache {
    /// The metadata read for the file as it was at `modified`.
    pub fn get(&mut self, path: &Path, modified: SystemTime) -> Option<Arc<MediaMeta>> {
        self.clock += 1;
        let clock = self.clock;
        match self.map.get_mut(path) {
            Some(c) if c.modified == modified => {
                c.used = clock;
                Some(c.meta.clone())
            }
            Some(_) => {
                self.map.remove(path);
                None
            }
            None => None,
        }
    }

    pub fn insert(&mut self, path: PathBuf, modified: SystemTime, meta: Arc<MediaMeta>) {
        self.clock += 1;
        let used = self.clock;
        self.map.insert(
            path,
            Cached {
                modified,
                meta,
                used,
            },
        );
        if self.map.len() > CACHE_CAPACITY {
            // Drop the least recently used eighth in one go.
            let mut by_use: Vec<(u64, PathBuf)> =
                self.map.iter().map(|(p, c)| (c.used, p.clone())).collect();
            by_use.sort_unstable_by_key(|(used, _)| *used);
            for (_, path) in by_use.into_iter().take(CACHE_CAPACITY / 8) {
                self.map.remove(&path);
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

fn cache(cx: &mut App) -> &mut MediaCache {
    cx.default_global::<MediaCache>()
}

/// A file whose metadata is wanted.
struct Request {
    path: PathBuf,
    modified: SystemTime,
    class: MediaClass,
    /// Index into the listing's entries when requested.
    index: usize,
}

/// The reads of one listing.
#[derive(Default)]
pub(super) struct MediaLoads {
    generation: u64,
    /// Newest last; served from the end.
    queue: Vec<Request>,
    /// Queued or being read.
    requested: HashSet<PathBuf>,
    running: Vec<Arc<AtomicBool>>,
    /// Read but not yet written into the entries.
    results: Vec<(usize, PathBuf, Arc<MediaMeta>)>,
    flush_task: Option<Task<()>>,
}

impl MediaLoads {
    /// Stop everything (the listing shows another folder).
    pub fn cancel_all(&mut self) {
        self.generation += 1;
        for flag in self.running.drain(..) {
            flag.store(true, Ordering::Relaxed);
        }
        self.queue.clear();
        self.requested.clear();
        self.results.clear();
        self.flush_task = None;
    }
}

/// Read the metadata of one file (blocking). A cloud-only file (its
/// contents in iCloud or a File Provider's cloud) gets only what Spotlight
/// knows: reading the file itself would download it.
pub fn read_meta(path: &Path, class: MediaClass) -> MediaMeta {
    let spot = crate::platform::file_meta::spotlight_meta(path);
    let mut raw = RawMeta {
        content_created: spot.content_created,
        exif_taken: None,
        width: spot.width,
        height: spot.height,
        duration_secs: spot.duration_secs,
        pages: spot.pages,
    };
    if nf_core::cloud::is_dataless(path).unwrap_or(false) {
        return MediaMeta::assemble(class, raw);
    }
    match class {
        MediaClass::Image => {
            if let Some(header) = crate::platform::image_props::image_header(path) {
                raw.width = Some(header.width);
                raw.height = Some(header.height);
                raw.exif_taken = header.date_taken.as_deref().and_then(parse_exif_date);
            }
        }
        MediaClass::Audio | MediaClass::Video if raw.duration_secs.is_none() => {
            raw.duration_secs = crate::platform::file_meta::av_duration(path);
        }
        MediaClass::Document if raw.pages.is_none() => {
            let is_pdf = nf_core::entry::extension_of(&nf_core::entry::display_name(path))
                .is_some_and(|ext| ext == "pdf");
            if is_pdf {
                raw.pages = crate::platform::file_meta::pdf_pages(path);
            }
        }
        _ => {}
    }
    MediaMeta::assemble(class, raw)
}

/// The metadata of a file known by path and name only (the palette's
/// metadata operators); `None` for kinds without metadata.
pub fn read_meta_of(path: &Path, name: &str, is_dir: bool, is_package: bool) -> Option<MediaMeta> {
    let mut entry = Entry::synthetic(name, is_dir);
    entry.is_package = is_package;
    Some(read_meta(path, MediaClass::of(&entry)?))
}

impl Listing {
    /// What a file of this listing needs to be read: its class and date,
    /// or `None` (already known, a folder, a kind without metadata, not a
    /// Mac file).
    fn media_request_for(&self, entry: &Entry) -> Option<(MediaClass, SystemTime)> {
        if entry.media.is_some() || !self.shows_local_items() {
            return None;
        }
        Some((MediaClass::of(entry)?, entry.modified?))
    }

    /// Read the metadata of the item at display index `ix` (its row is
    /// drawn and a metadata column shows).
    pub(super) fn request_media(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(&raw) = self.order.get(ix) else {
            return;
        };
        let raw = raw as usize;
        let Some(entry) = self.entries.get(raw) else {
            return;
        };
        let Some((class, modified)) = self.media_request_for(entry) else {
            return;
        };
        let path = entry.path.clone();
        self.queue_media(raw, path, modified, class);
        self.pump_media(cx);
    }

    /// Read the metadata of every file of the list (sorted or filtered by
    /// metadata). Without a filter the items shown first are read first;
    /// with one, every entry is (a filtered-out file may match once read).
    pub(super) fn request_all_media(&mut self, cx: &mut Context<Self>) {
        let all: Vec<u32>;
        let candidates: &[u32] = if self.filter.spec.needs_media() {
            all = (0..self.entries.len() as u32).collect();
            &all
        } else {
            &self.order
        };
        let wanted: Vec<(usize, PathBuf, SystemTime, MediaClass)> = candidates
            .iter()
            .rev()
            .filter_map(|&raw| {
                let entry = self.entries.get(raw as usize)?;
                let (class, modified) = self.media_request_for(entry)?;
                Some((raw as usize, entry.path.clone(), modified, class))
            })
            .collect();
        for (raw, path, modified, class) in wanted {
            self.queue_media(raw, path, modified, class);
        }
        self.pump_media(cx);
    }

    /// Whether the order depends on metadata: sorted by a metadata column,
    /// or filtered with a metadata operator.
    fn order_needs_media(&self) -> bool {
        is_media_key(self.sort.key) || self.filter.spec.needs_media()
    }

    /// After the order changed: when it depends on metadata, every file is
    /// wanted.
    pub(super) fn media_after_install(&mut self, cx: &mut Context<Self>) {
        if self.order_needs_media() {
            self.request_all_media(cx);
        }
    }

    /// Metadata is still being read for an order that depends on it (the
    /// filter bar says "searching…").
    pub(super) fn is_reading_media(&self) -> bool {
        self.order_needs_media() && !self.views.media.requested.is_empty()
    }

    fn queue_media(
        &mut self,
        index: usize,
        path: PathBuf,
        modified: SystemTime,
        class: MediaClass,
    ) {
        let loads = &mut self.views.media;
        if loads.requested.insert(path.clone()) {
            loads.queue.push(Request {
                path,
                modified,
                class,
                index,
            });
        }
    }

    fn pump_media(&mut self, cx: &mut Context<Self>) {
        while self.views.media.running.len() < MAX_TASKS && !self.views.media.queue.is_empty() {
            let loads = &mut self.views.media;
            let take = loads.queue.len().min(BATCH);
            let batch: Vec<Request> = loads.queue.split_off(loads.queue.len() - take);
            let cancel = Arc::new(AtomicBool::new(false));
            loads.running.push(cancel.clone());
            let generation = loads.generation;
            let read = cx.background_executor().spawn(async move {
                let mut out = Vec::with_capacity(batch.len());
                for request in batch.into_iter().rev() {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let meta = read_meta(&request.path, request.class);
                    out.push((request, meta));
                }
                out
            });
            cx.spawn(async move |this, cx| {
                let results = read.await;
                this.update(cx, |this, cx| this.on_media(generation, results, cx))
                    .ok();
            })
            .detach();
        }
    }

    fn on_media(
        &mut self,
        generation: u64,
        results: Vec<(Request, MediaMeta)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.views.media.generation {
            return; // The listing moved on.
        }
        self.views
            .media
            .running
            .retain(|flag| Arc::strong_count(flag) > 1);
        for (request, meta) in results {
            let meta = Arc::new(meta);
            cache(cx).insert(request.path.clone(), request.modified, meta.clone());
            let loads = &mut self.views.media;
            loads.requested.remove(&request.path);
            loads.results.push((request.index, request.path, meta));
        }
        if self.views.media.flush_task.is_none() && !self.views.media.results.is_empty() {
            self.views.media.flush_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FLUSH_DELAY).await;
                this.update(cx, |this, cx| this.flush_media(cx)).ok();
            }));
        }
        self.pump_media(cx);
    }

    /// Write the values that arrived into the entries; re-sort when sorted
    /// by a metadata column.
    fn flush_media(&mut self, cx: &mut Context<Self>) {
        self.views.media.flush_task = None;
        let results = std::mem::take(&mut self.views.media.results);
        let mut changed = false;
        let entries = Arc::make_mut(&mut self.entries);
        for (index, path, meta) in results {
            let slot = match entries.get(index) {
                Some(e) if e.path == path => Some(index),
                _ => entries.iter().position(|e| e.path == path),
            };
            if let Some(i) = slot {
                entries[i].media = Some(meta);
                changed = true;
            }
        }
        if changed && self.order_needs_media() {
            self.rearrange(cx);
        }
        cx.notify();
    }

    /// Fill in the metadata already known for a fresh listing, so cells
    /// don't blank to `--` and sorts don't jump on a re-list.
    pub(super) fn with_known_media(
        &self,
        mut entries: Arc<Vec<Entry>>,
        cx: &mut App,
    ) -> Arc<Vec<Entry>> {
        if !self.shows_local_items() || cx.try_global::<MediaCache>().is_none() {
            return entries;
        }
        let cache = cache(cx);
        let hits: Vec<(usize, Arc<MediaMeta>)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.media.is_none() && (!e.is_dir || e.is_package))
            .filter_map(|(i, e)| Some((i, cache.get(&e.path, e.modified?)?)))
            .collect();
        if !hits.is_empty() {
            let list = Arc::make_mut(&mut entries);
            for (i, meta) in hits {
                list[i].media = Some(meta);
            }
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn meta(pages: u32) -> Arc<MediaMeta> {
        Arc::new(MediaMeta {
            pages: Some(pages),
            ..MediaMeta::default()
        })
    }

    #[test]
    fn values_follow_the_file_date() {
        let mut cache = MediaCache::default();
        let path = Path::new("/a/report.pdf");
        assert_eq!(cache.get(path, t(1)), None);
        cache.insert(path.into(), t(1), meta(3));
        assert_eq!(cache.get(path, t(1)), Some(meta(3)));
        // The file changed: read it again.
        assert_eq!(cache.get(path, t(2)), None);
        assert_eq!(cache.get(path, t(1)), None);
    }

    #[test]
    fn least_recently_used_are_evicted() {
        let mut cache = MediaCache::default();
        for i in 0..CACHE_CAPACITY {
            cache.insert(PathBuf::from(format!("/f{i}")), t(1), meta(1));
        }
        assert!(cache.get(Path::new("/f0"), t(1)).is_some());
        cache.insert("/new".into(), t(1), meta(1));
        assert!(cache.len() <= CACHE_CAPACITY);
        assert!(cache.get(Path::new("/f0"), t(1)).is_some());
        assert_eq!(cache.get(Path::new("/f1"), t(1)), None);
    }

    #[test]
    fn only_metadata_columns_need_every_file() {
        assert!(is_media_key(SortKey::Duration));
        assert!(is_media_key(SortKey::DateTaken));
        assert!(!is_media_key(SortKey::DateCreated));
        assert!(!is_media_key(SortKey::Size));
    }

    #[test]
    fn missing_files_read_as_unknown() {
        let meta = read_meta(Path::new("/does/not/exist/nf.jpg"), MediaClass::Image);
        assert_eq!(meta, MediaMeta::default());
    }
}
