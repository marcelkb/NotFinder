//! Reversing a journal record safely (spec 20 "Undo and redo", safety
//! rules): undo never destroys user changes.
//!
//! * Created items go to the Trash, and only if their fingerprint is
//!   unchanged.
//! * Moved and trashed items go back only if they are still where the
//!   operation put them and their original spot is free.
//! * Renames revert through temporary names.
//! * Partial cross-volume moves restore exactly the removed source
//!   subtrees before the destination copy goes to the Trash.
//!
//! Every reversal returns the record of what it actually did, which is
//! the next undo (or redo). [`reverse`] blocks; run it in the background.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::fingerprint::fingerprint;
use super::journal::{Record, Step};
use super::naming;
use super::progress::{CancelToken, Progress};
use super::sys::{self, Identity};
use super::transfer::{copy_named, move_item, How, NamePolicy, TransferError};
use super::trash::Trash;

#[derive(Debug)]
pub struct Reversal {
    /// What actually happened, ready for the other stack.
    pub inverse: Record,
    /// Steps reversed.
    pub done: usize,
    /// Items left in place because they changed since.
    pub changed: usize,
    /// Items that moved on, or whose original spot is taken.
    pub moved: usize,
    pub failures: Vec<String>,
    pub cancelled: bool,
}

/// Undo (or redo) `record`. Steps are reversed last to first.
pub fn reverse(
    record: &Record,
    trash: &dyn Trash,
    progress: &Progress,
    cancel: &CancelToken,
) -> Reversal {
    let mut r = Reversal {
        inverse: Record::new(record.label.clone()),
        done: 0,
        changed: 0,
        moved: 0,
        failures: Vec::new(),
        cancelled: false,
    };
    let mut i = record.steps.len();
    while i > 0 {
        if cancel.is_cancelled() {
            r.cancelled = true;
            break;
        }
        // Consecutive renames go back together.
        if let Step::Renamed { .. } = record.steps[i - 1] {
            let mut start = i - 1;
            while start > 0 && matches!(record.steps[start - 1], Step::Renamed { .. }) {
                start -= 1;
            }
            let pairs: Vec<(PathBuf, PathBuf)> = record.steps[start..i]
                .iter()
                .rev()
                .filter_map(|step| match step {
                    Step::Renamed { from, to } => Some((to.clone(), from.clone())),
                    _ => None,
                })
                .collect();
            revert_renames(&pairs, &mut r);
            i = start;
            continue;
        }
        let step = &record.steps[i - 1];
        i -= 1;
        match step {
            Step::Created { path, fingerprint } => {
                if !sys::exists(path) {
                    r.moved += 1;
                } else if !super::fingerprint::fingerprint(path).matches(fingerprint) {
                    r.changed += 1;
                } else {
                    trash_item(path, trash, &mut r);
                }
            }
            Step::Moved { from, to, identity } => {
                move_back(to, from, Some(*identity), progress, cancel, &mut r)
            }
            Step::Trashed { original, in_trash } => match in_trash {
                Some(in_trash) => {
                    let done_before = r.done;
                    move_back(in_trash, original, None, progress, cancel, &mut r);
                    if r.done > done_before {
                        sys::forget_trash_record(in_trash);
                    }
                }
                None => {
                    r.moved += 1;
                    r.failures.push(format!(
                        "“{}” can't be put back: its place in the Trash is unknown",
                        crate::entry::display_name(original)
                    ));
                }
            },
            Step::PartlyMoved {
                source,
                dest,
                fingerprint,
                removed,
            } => {
                if !super::fingerprint::fingerprint(dest).matches(fingerprint) {
                    r.changed += 1;
                } else if !restore_partial(
                    (source, dest, removed),
                    fingerprint,
                    trash,
                    (progress, cancel),
                    &mut r,
                ) {
                    break; // The first failure stops the undo.
                }
            }
            Step::Renamed { .. } => unreachable!("handled above"),
        }
    }
    r
}

fn trash_item(path: &Path, trash: &dyn Trash, r: &mut Reversal) {
    match trash.trash(path) {
        Ok(in_trash) => {
            r.done += 1;
            r.inverse.steps.push(Step::Trashed {
                original: path.to_path_buf(),
                in_trash,
            });
        }
        Err(e) => r.failures.push(format!(
            "Couldn't move “{}” to the Trash: {}",
            crate::entry::display_name(path),
            sys::reason(&e)
        )),
    }
}

/// Move the item at `now` back to `original` if it is still there (and,
/// with `identity`, still the same item) and `original` is free.
fn move_back(
    now: &Path,
    original: &Path,
    identity: Option<Identity>,
    progress: &Progress,
    cancel: &CancelToken,
    r: &mut Reversal,
) {
    let Ok(meta) = fs::symlink_metadata(now) else {
        r.moved += 1;
        return;
    };
    if identity.is_some_and(|id| id != Identity::read(now, &meta)) || sys::exists(original) {
        r.moved += 1;
        return;
    }
    let (Some(parent), Some(name)) = (original.parent(), original.file_name()) else {
        r.moved += 1;
        return;
    };
    if !parent.is_dir() {
        r.moved += 1;
        return;
    }
    let name = name.to_string_lossy();
    match move_item(now, &meta, parent, &name, NamePolicy::Own, progress, cancel) {
        Ok((placed, notes)) => {
            r.done += 1;
            r.failures.extend(notes);
            let from_trash = identity.is_none();
            r.inverse.steps.push(match placed.how {
                // Back from the Trash: like a copy, redo trashes it only
                // if unchanged.
                _ if from_trash => Step::Created {
                    fingerprint: fingerprint(&placed.dest),
                    path: placed.dest,
                },
                How::Renamed(id) | How::MovedAcross(id) => Step::Moved {
                    from: now.to_path_buf(),
                    to: placed.dest,
                    identity: id,
                },
                How::Copied(fp) => Step::Created {
                    path: placed.dest,
                    fingerprint: fp,
                },
                How::PartlyMoved {
                    fingerprint,
                    removed,
                } => Step::PartlyMoved {
                    source: now.to_path_buf(),
                    dest: placed.dest,
                    fingerprint,
                    removed,
                },
            });
        }
        Err(TransferError::Cancelled) => r.cancelled = true,
        Err(TransferError::Failed(message)) => {
            if message.ends_with("already exists there") {
                r.moved += 1;
            } else {
                r.failures.push(message);
            }
        }
    }
}

/// Undo a partial move: copy each removed source subtree back (never over
/// anything), then trash the destination copy. Returns false when a step
/// failed (which stops the whole undo, leaving the destination intact).
fn restore_partial(
    (source, dest, removed): (&Path, &Path, &[PathBuf]),
    dest_fingerprint: &super::fingerprint::Fingerprint,
    trash: &dyn Trash,
    (progress, cancel): (&Progress, &CancelToken),
    r: &mut Reversal,
) -> bool {
    for rel in removed {
        let (from, to) = if rel.as_os_str().is_empty() {
            (dest.to_path_buf(), source.to_path_buf())
        } else {
            (dest.join(rel), source.join(rel))
        };
        let (Some(parent), Some(name)) = (to.parent(), to.file_name()) else {
            return false;
        };
        let name = name.to_string_lossy().into_owned();
        match copy_named(
            &from,
            parent,
            &name,
            std::slice::from_ref(&name),
            progress,
            cancel,
        ) {
            Ok((placed, _)) => {
                r.inverse.steps.push(Step::Created {
                    fingerprint: fingerprint(&placed.dest),
                    path: placed.dest,
                });
            }
            Err(TransferError::Cancelled) => {
                r.cancelled = true;
                return false;
            }
            Err(TransferError::Failed(message)) => {
                r.failures.push(message);
                return false;
            }
        }
    }
    if fingerprint(dest).matches(dest_fingerprint) {
        trash_item(dest, trash, r);
    } else {
        r.changed += 1;
    }
    true
}

/// Put renamed items back: every current name to a temporary name first,
/// then each temporary name to its old name (exclusively). An item that
/// can't take its old name keeps its current one.
fn revert_renames(pairs: &[(PathBuf, PathBuf)], r: &mut Reversal) {
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
    for (current, old) in pairs {
        let Some(dir) = current.parent() else {
            continue;
        };
        if !sys::exists(current) {
            r.moved += 1;
            continue;
        }
        let temp = dir.join(naming::temp_name());
        match sys::rename_excl_any(current, &temp) {
            Ok(()) => staged.push((temp, current.clone(), old.clone())),
            Err(e) => r.failures.push(rename_failure(current, &e)),
        }
    }
    for (temp, current, old) in staged {
        match sys::rename_excl_any(&temp, &old) {
            Ok(()) => {
                r.done += 1;
                r.inverse.steps.push(Step::Renamed {
                    from: current,
                    to: old,
                });
            }
            Err(e) => {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    r.moved += 1;
                } else {
                    r.failures.push(rename_failure(&current, &e));
                }
                if let Err(e) = sys::rename_excl_any(&temp, &current) {
                    r.failures.push(format!(
                        "“{}” was left as “{}”: {}",
                        crate::entry::display_name(&current),
                        crate::entry::display_name(&temp),
                        sys::reason(&e)
                    ));
                }
            }
        }
    }
}

fn rename_failure(path: &Path, err: &io::Error) -> String {
    format!(
        "Couldn't rename “{}”: {}",
        crate::entry::display_name(path),
        sys::reason(err)
    )
}

/// Whether this is an undo or a redo, for messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Undo,
    Redo,
}

/// The notice after an undo or redo, and whether it is an error.
pub fn message(direction: Direction, label: &str, r: &Reversal) -> (String, bool) {
    let (did, verb) = match direction {
        Direction::Undo => ("Undid", "undo"),
        Direction::Redo => ("Redid", "redo"),
    };
    if r.cancelled {
        let text = if r.done > 0 {
            format!("Cancelled the {verb} of {label}; the completed steps remain reversible")
        } else {
            format!("Cancelled the {verb} of {label}")
        };
        return (text, false);
    }
    let first_failure = r.failures.first().cloned();
    if r.done == 0 {
        if let Some(failure) = first_failure {
            return (with_more(failure, r.failures.len()), true);
        }
        if r.changed > 0 {
            return (
                format!("Couldn't {verb} {label} — changed since, so left in place"),
                true,
            );
        }
        return (
            format!("Couldn't {verb} {label} — the items have moved since"),
            true,
        );
    }
    if let Some(failure) = first_failure {
        return (
            format!(
                "{did} {label}, but {}",
                with_more(lower_first(&failure), r.failures.len())
            ),
            true,
        );
    }
    let mut text = format!("{did} {label}");
    if r.changed > 0 {
        text.push_str(&format!(
            "; left {} changed since in place",
            super::journal::items(r.changed)
        ));
    }
    if r.moved > 0 {
        text.push_str(&format!(
            "; {} had moved since",
            super::journal::items(r.moved)
        ));
    }
    (text, false)
}

/// "first problem (+N more)".
pub fn with_more(first: String, total: usize) -> String {
    if total > 1 {
        format!("{first} (+{} more)", total - 1)
    } else {
        first
    }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
#[path = "undo_tests.rs"]
mod tests;
