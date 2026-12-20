//! The transfer engine: copies and moves into one destination folder
//! (spec 20 "Transfer engine guarantees", spec 40 F08/F10).
//!
//! * Nothing is ever overwritten: copies are staged under a hidden name and
//!   published with an exclusive rename; moves are exclusive renames.
//! * Replace sends the existing item to the Trash first.
//! * Across volumes a move is a flushed copy, then the deletion of exactly
//!   those sources that are still as they were read.
//!
//! [`run`] blocks; call it from a background thread.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use super::copy::{copy_item, sweep_stale_staging, CopyContext};
use super::fingerprint::{fingerprint, Fingerprint};
use super::naming;
use super::progress::{walk_size, CancelToken, Progress};
use super::sys::{self, Identity, Snapshot};
use super::trash::Trash;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
}

/// Which name an item gets in the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamePolicy {
    /// Its own name. If that is taken by the time the item lands, a copy
    /// takes the next free number and a move is skipped and reported.
    Own,
    /// "name copy", "name copy 2", … (Duplicate, a copy into its own folder).
    CopyName,
    /// The next free number after its own name ("Keep Both").
    KeepBoth,
    /// Its own name, after the existing item went to the Trash ("Replace").
    Replace,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub source: PathBuf,
    pub policy: NamePolicy,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub items: Vec<Item>,
    pub dest: PathBuf,
    pub mode: Mode,
}

/// How an item ended up in the destination.
#[derive(Clone, Debug)]
pub enum How {
    /// A new copy; the source is untouched.
    Copied(Fingerprint),
    /// Moved by an exclusive rename on one volume.
    Renamed(Identity),
    /// Moved across volumes: copied, then every source removed.
    MovedAcross(Identity),
    /// Moved across volumes, but some sources stayed (they changed during
    /// the move, or removing them failed). `removed` lists the source
    /// subtrees that were removed, relative to the source.
    PartlyMoved {
        fingerprint: Fingerprint,
        removed: Vec<PathBuf>,
    },
}

#[derive(Clone, Debug)]
pub struct Placed {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub how: How,
}

/// An existing item that went to the Trash to make room ("Replace").
#[derive(Clone, Debug)]
pub struct Replaced {
    pub original: PathBuf,
    pub in_trash: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub placed: Vec<Placed>,
    pub replaced: Vec<Replaced>,
    /// Everything that was skipped or failed, as readable messages.
    pub problems: Vec<String>,
    pub cancelled: bool,
}

fn quoted(name: &str) -> String {
    format!("“{name}”")
}

fn verb(mode: Mode) -> &'static str {
    match mode {
        Mode::Copy => "copy",
        Mode::Move => "move",
    }
}

/// The item's own path with its parent folder resolved (the item itself
/// is not followed, so a symlink stays a symlink).
fn resolved(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let name = path.file_name()?;
    Some(fs::canonicalize(parent).ok()?.join(name))
}

/// Run a transfer. Items are handled in order; one failing item doesn't
/// stop the others. Cancelling stops after the current chunk; finished
/// items stay (and are in the outcome).
pub fn run(req: &Request, trash: &dyn Trash, progress: &Progress, cancel: &CancelToken) -> Outcome {
    let mut out = Outcome::default();
    let dest_canon = match fs::metadata(&req.dest) {
        Ok(meta) if meta.is_dir() => fs::canonicalize(&req.dest).unwrap_or(req.dest.clone()),
        _ => {
            out.problems.push(format!(
                "The destination folder {} no longer exists",
                quoted(&crate::entry::display_name(&req.dest))
            ));
            return out;
        }
    };
    sweep_stale_staging(&req.dest);
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let stop = || finished.load(Ordering::Relaxed) || cancel.is_cancelled();
            for item in &req.items {
                walk_size(&item.source, progress, &stop);
            }
            progress.set_total_known();
        });
        for item in &req.items {
            if cancel.is_cancelled() {
                out.cancelled = true;
                break;
            }
            transfer_item(req, item, &dest_canon, trash, progress, cancel, &mut out);
        }
        finished.store(true, Ordering::Relaxed);
    });
    out
}

fn transfer_item(
    req: &Request,
    item: &Item,
    dest_canon: &Path,
    trash: &dyn Trash,
    progress: &Progress,
    cancel: &CancelToken,
    out: &mut Outcome,
) {
    let source = &item.source;
    let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        out.problems
            .push(format!("Can't {} “{}”", verb(req.mode), source.display()));
        return;
    };
    let meta = match fs::symlink_metadata(source) {
        Ok(meta) => meta,
        Err(_) => {
            out.problems
                .push(format!("{} no longer exists", quoted(&name)));
            return;
        }
    };
    let source_resolved = resolved(source).unwrap_or(source.clone());
    if meta.is_dir() && dest_canon.starts_with(&source_resolved) {
        out.problems.push(format!(
            "Couldn't {} {}: a folder can't be {} into itself or its own subfolder",
            verb(req.mode),
            quoted(&name),
            if req.mode == Mode::Copy {
                "copied"
            } else {
                "moved"
            },
        ));
        return;
    }
    if req.mode == Mode::Move && source_resolved.parent() == Some(dest_canon) {
        return; // Already there: nothing to do.
    }
    let mut policy = item.policy;
    let target = req.dest.join(&name);
    if policy == NamePolicy::Replace && sys::exists(&target) {
        let existing = dest_canon.join(&name);
        if Identity::of(&target).ok() == Some(Identity::from_meta(&meta)) {
            out.problems
                .push(format!("{} can't replace itself", quoted(&name)));
            return;
        }
        if source_resolved.starts_with(&existing) {
            // The item to replace holds the source: never trash it.
            if req.mode == Mode::Copy {
                policy = NamePolicy::KeepBoth;
            } else {
                out.problems.push(format!(
                    "{} wasn't moved: the item it would replace contains it",
                    quoted(&name)
                ));
                return;
            }
        } else {
            match trash.trash(&target) {
                Ok(in_trash) => out.replaced.push(Replaced {
                    original: target.clone(),
                    in_trash,
                }),
                Err(e) => {
                    out.problems.push(format!(
                        "Couldn't move the existing {} to the Trash ({}), so it was left in place",
                        quoted(&name),
                        sys::reason(&e)
                    ));
                    return;
                }
            }
        }
    }
    let result = match req.mode {
        Mode::Copy => copy_one(source, &meta, &req.dest, &name, policy, progress, cancel),
        Mode::Move => move_item(source, &meta, &req.dest, &name, policy, progress, cancel),
    };
    match result {
        Ok((placed, notes)) => {
            out.placed.push(placed);
            out.problems.extend(notes);
        }
        Err(TransferError::Cancelled) => out.cancelled = true,
        Err(TransferError::Failed(message)) => out.problems.push(message),
    }
}

pub(crate) enum TransferError {
    Cancelled,
    Failed(String),
}

type ItemResult = Result<(Placed, Vec<String>), TransferError>;

fn failure(action: &str, name: &str, err: &io::Error) -> TransferError {
    failed_because(action, name, err, sys::reason(err))
}

/// [`failure`] for an error on `source` itself, so a locked item says so.
fn failure_at(action: &str, source: &Path, err: &io::Error) -> TransferError {
    let name = crate::entry::display_name(source);
    failed_because(action, &name, err, sys::reason_at(err, source))
}

fn failed_because(action: &str, name: &str, err: &io::Error, reason: String) -> TransferError {
    if err.kind() == io::ErrorKind::Interrupted {
        TransferError::Cancelled
    } else {
        TransferError::Failed(format!("Couldn't {action} {}: {reason}", quoted(name)))
    }
}

fn names_for(name: &str, is_dir: bool, policy: NamePolicy, mode: Mode) -> Vec<String> {
    let names: Box<dyn Iterator<Item = String>> = match (policy, mode) {
        (NamePolicy::CopyName, _) => Box::new(naming::copy_candidates(name, is_dir)),
        (NamePolicy::KeepBoth, _) => Box::new(naming::numbered(name, is_dir)),
        (NamePolicy::Own | NamePolicy::Replace, Mode::Copy) => {
            Box::new(naming::candidates(name, is_dir))
        }
        (NamePolicy::Own | NamePolicy::Replace, Mode::Move) => {
            Box::new(std::iter::once(name.to_string()))
        }
    };
    names.collect()
}

/// Publish a finished staging item under the first free name.
fn publish(staging: &Path, dest: &Path, names: &[String]) -> io::Result<PathBuf> {
    for candidate in names {
        let to = dest.join(candidate);
        match sys::rename_excl_any(staging, &to) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from_raw_os_error(libc::EEXIST))
}

fn remove_staging(staging: &Path) {
    if sys::exists(staging) {
        if let Err(e) = sys::remove_tree(staging) {
            log::warn!("can't remove staging item {}: {e}", staging.display());
        }
    }
}

fn special_note(name: &str, skipped: usize) -> Option<String> {
    (skipped > 0).then(|| {
        format!(
            "Left out {} special file{} (sockets, pipes or devices) in {}",
            skipped,
            if skipped == 1 { "" } else { "s" },
            quoted(name)
        )
    })
}

fn copy_one(
    source: &Path,
    meta: &fs::Metadata,
    dest: &Path,
    name: &str,
    policy: NamePolicy,
    progress: &Progress,
    cancel: &CancelToken,
) -> ItemResult {
    let names = names_for(name, meta.is_dir(), policy, Mode::Copy);
    copy_named(source, dest, name, &names, progress, cancel)
}

/// Copy `source` into `dest` under the first free name of `names`.
pub(crate) fn copy_named(
    source: &Path,
    dest: &Path,
    name: &str,
    names: &[String],
    progress: &Progress,
    cancel: &CancelToken,
) -> ItemResult {
    let skipped = AtomicUsize::new(0);
    let ctx = CopyContext {
        progress,
        cancel,
        flush: false,
        record: None,
        skipped_special: &skipped,
    };
    let staging = dest.join(naming::staging_name(name));
    if let Err(e) = copy_item(source, &staging, &ctx) {
        remove_staging(&staging);
        return Err(failure("copy", name, &e));
    }
    let published = match publish(&staging, dest, names) {
        Ok(path) => path,
        Err(e) => {
            remove_staging(&staging);
            return Err(failure("copy", name, &e));
        }
    };
    let placed = Placed {
        source: source.to_path_buf(),
        how: How::Copied(fingerprint(&published)),
        dest: published,
    };
    let notes = special_note(name, skipped.load(Ordering::Relaxed));
    Ok((placed, notes.into_iter().collect()))
}

/// Move `source` into `dest` under `name` (by `policy`): an exclusive
/// rename on one volume, a verified copy-then-delete across volumes.
/// Also used by undo to move items back.
pub(crate) fn move_item(
    source: &Path,
    meta: &fs::Metadata,
    dest: &Path,
    name: &str,
    policy: NamePolicy,
    progress: &Progress,
    cancel: &CancelToken,
) -> ItemResult {
    for candidate in names_for(name, meta.is_dir(), policy, Mode::Move) {
        let to = dest.join(&candidate);
        match sys::rename_excl_any(source, &to) {
            Ok(()) => {
                if meta.is_file() {
                    progress.add_done(meta.len());
                }
                let identity = Identity::of(&to).unwrap_or(Identity::from_meta(meta));
                let placed = Placed {
                    source: source.to_path_buf(),
                    dest: to,
                    how: How::Renamed(identity),
                };
                return Ok((placed, Vec::new()));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                return move_across(source, meta, dest, name, policy, progress, cancel)
            }
            Err(e) => return Err(failure_at("move", source, &e)),
        }
    }
    Err(TransferError::Failed(format!(
        "{} already exists there",
        quoted(name)
    )))
}

fn move_across(
    source: &Path,
    meta: &fs::Metadata,
    dest: &Path,
    name: &str,
    policy: NamePolicy,
    progress: &Progress,
    cancel: &CancelToken,
) -> ItemResult {
    let display = crate::entry::display_name(source);
    let skipped = AtomicUsize::new(0);
    let record = Mutex::new(Vec::new());
    let ctx = CopyContext {
        progress,
        cancel,
        flush: true,
        record: Some(&record),
        skipped_special: &skipped,
    };
    let staging = dest.join(naming::staging_name(name));
    if let Err(e) = copy_item(source, &staging, &ctx) {
        remove_staging(&staging);
        return Err(failure("move", &display, &e));
    }
    let names = names_for(name, meta.is_dir(), policy, Mode::Move);
    let published = match publish(&staging, dest, &names) {
        Ok(path) => path,
        Err(e) => {
            remove_staging(&staging);
            if e.kind() == io::ErrorKind::AlreadyExists {
                return Err(TransferError::Failed(format!(
                    "{} already exists there",
                    quoted(name)
                )));
            }
            return Err(failure("move", &display, &e));
        }
    };
    let mut notes: Vec<String> = special_note(name, skipped.load(Ordering::Relaxed))
        .into_iter()
        .collect();
    let copied = |notes: Vec<String>| {
        let placed = Placed {
            source: source.to_path_buf(),
            how: How::Copied(fingerprint(&published)),
            dest: published.clone(),
        };
        Ok((placed, notes))
    };
    if let Err(e) = sys::full_fsync(dest) {
        notes.push(format!(
            "Couldn't flush the copy of {} to the disk ({}), so the original was kept",
            quoted(&display),
            sys::reason(&e)
        ));
        return copied(notes);
    }
    let records = record.into_inner().expect("record lock");
    let removal = remove_sources(source, records);
    if removal.changed > 0 {
        notes.push(format!(
            "{} changed during the move; kept the original",
            quoted(&display)
        ));
    }
    if let Some(first) = removal.errors.first() {
        notes.push(format!(
            "Moved {}, but cleaning up the original was incomplete: {} ({} error{})",
            quoted(&display),
            sys::reason(first),
            removal.errors.len(),
            if removal.errors.len() == 1 { "" } else { "s" }
        ));
    }
    if !sys::exists(source) {
        let identity = Identity::of(&published).unwrap_or(Identity::from_meta(meta));
        let placed = Placed {
            source: source.to_path_buf(),
            dest: published,
            how: How::MovedAcross(identity),
        };
        return Ok((placed, notes));
    }
    if removal.removed_roots.is_empty() {
        return copied(notes);
    }
    let placed = Placed {
        source: source.to_path_buf(),
        how: How::PartlyMoved {
            fingerprint: fingerprint(&published),
            removed: removal.removed_roots,
        },
        dest: published,
    };
    Ok((placed, notes))
}

pub(crate) struct Removal {
    /// Removed subtrees, relative to the source (empty path = the source).
    pub removed_roots: Vec<PathBuf>,
    /// Sources that changed since they were read (kept).
    pub changed: usize,
    pub errors: Vec<io::Error>,
}

/// Delete the sources of a cross-volume move: only those still exactly as
/// they were read, deepest first. Everything is checked before anything
/// is deleted; a folder that still holds a changed or new child stays.
pub(crate) fn remove_sources(root: &Path, mut records: Vec<(PathBuf, Snapshot)>) -> Removal {
    let mut kept: HashSet<PathBuf> = HashSet::new();
    let mut changed = 0;
    let keep = |kept: &mut HashSet<PathBuf>, path: &Path| {
        for ancestor in path.ancestors() {
            if !kept.insert(ancestor.to_path_buf()) || ancestor == root {
                break;
            }
        }
    };
    for (path, snapshot) in &records {
        let now = Snapshot::of(path).ok();
        let same = match now {
            Some(now) if snapshot.file_type == libc::S_IFDIR as u32 => {
                now.identity == snapshot.identity && now.file_type == snapshot.file_type
            }
            Some(now) => now == *snapshot,
            None => false,
        };
        if !same {
            changed += 1;
            keep(&mut kept, path);
        }
    }
    records.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
    let mut removed: HashSet<PathBuf> = HashSet::new();
    let mut errors = Vec::new();
    for (path, snapshot) in &records {
        if kept.contains(path) {
            continue;
        }
        let result = if snapshot.file_type == libc::S_IFDIR as u32 {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        };
        match result {
            Ok(()) => {
                removed.insert(path.clone());
            }
            Err(e) => {
                // A folder with a new child is kept quietly; others are errors.
                if e.raw_os_error() != Some(libc::ENOTEMPTY) {
                    errors.push(e);
                }
                keep(&mut kept, path);
            }
        }
    }
    let mut removed_roots: Vec<PathBuf> = removed
        .iter()
        .filter(|path| *path == root || !path.parent().is_some_and(|p| removed.contains(p)))
        .filter_map(|path| path.strip_prefix(root).ok().map(Path::to_path_buf))
        .collect();
    removed_roots.sort();
    Removal {
        removed_roots,
        changed,
        errors,
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
