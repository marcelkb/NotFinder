//! The undo/redo journal (spec 20 "Undo and redo"): one history per
//! window, 64 entries per stack, memory only. A record lists what an
//! operation actually did, step by step; [`super::undo::reverse`] turns a
//! record around and returns the record of what that did.

use std::path::{Path, PathBuf};

use super::fingerprint::{fingerprint, Fingerprint};
use super::sys::Identity;
use super::transfer::{How, Outcome};

/// Each stack keeps this many entries; older ones fall off.
pub const MAX_ENTRIES: usize = 64;

#[derive(Clone, Debug)]
pub enum Step {
    /// NotFinder brought this item into being (copy, new folder, alias,
    /// put back from the Trash, …). Undo trashes it if unchanged.
    Created {
        path: PathBuf,
        fingerprint: Fingerprint,
    },
    /// An item moved from `from` to `to`; `identity` is the item at `to`.
    Moved {
        from: PathBuf,
        to: PathBuf,
        identity: Identity,
    },
    /// An item went to the Trash (`in_trash`: where it landed, if known).
    Trashed {
        original: PathBuf,
        in_trash: Option<PathBuf>,
    },
    /// Renamed in place. Consecutive renames are undone together through
    /// temporary names, so swaps revert cleanly.
    Renamed { from: PathBuf, to: PathBuf },
    /// A cross-volume move that kept some sources: `dest` is the complete
    /// copy, `removed` the source subtrees (relative to `source`) that
    /// were deleted.
    PartlyMoved {
        source: PathBuf,
        dest: PathBuf,
        fingerprint: Fingerprint,
        removed: Vec<PathBuf>,
    },
}

#[derive(Clone, Debug)]
pub struct Record {
    pub label: String,
    pub steps: Vec<Step>,
}

impl Record {
    pub fn new(label: impl Into<String>) -> Record {
        Record {
            label: label.into(),
            steps: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// A created item, fingerprinted now.
    pub fn created(mut self, path: &Path) -> Record {
        self.steps.push(Step::Created {
            path: path.to_path_buf(),
            fingerprint: fingerprint(path),
        });
        self
    }

    /// The record of a transfer: replaced items went to the Trash first,
    /// then each placed item.
    pub fn from_outcome(label: impl Into<String>, outcome: &Outcome) -> Record {
        let mut record = Record::new(label);
        for replaced in &outcome.replaced {
            record.steps.push(Step::Trashed {
                original: replaced.original.clone(),
                in_trash: replaced.in_trash.clone(),
            });
        }
        for placed in &outcome.placed {
            record.steps.push(match &placed.how {
                How::Copied(fp) => Step::Created {
                    path: placed.dest.clone(),
                    fingerprint: *fp,
                },
                How::Renamed(identity) | How::MovedAcross(identity) => Step::Moved {
                    from: placed.source.clone(),
                    to: placed.dest.clone(),
                    identity: *identity,
                },
                How::PartlyMoved {
                    fingerprint,
                    removed,
                } => Step::PartlyMoved {
                    source: placed.source.clone(),
                    dest: placed.dest.clone(),
                    fingerprint: *fingerprint,
                    removed: removed.clone(),
                },
            });
        }
        record
    }
}

#[derive(Debug, Default)]
pub struct Journal {
    undo: Vec<Record>,
    redo: Vec<Record>,
}

fn push_capped(stack: &mut Vec<Record>, record: Record) {
    if record.is_empty() {
        return;
    }
    stack.push(record);
    if stack.len() > MAX_ENTRIES {
        stack.remove(0);
    }
}

impl Journal {
    /// A fresh operation: undoable, and the redo stack is cleared.
    pub fn record(&mut self, record: Record) {
        if record.is_empty() {
            return;
        }
        self.redo.clear();
        push_capped(&mut self.undo, record);
    }

    pub fn take_undo(&mut self) -> Option<Record> {
        self.undo.pop()
    }

    pub fn take_redo(&mut self) -> Option<Record> {
        self.redo.pop()
    }

    /// The inverse of an undo goes on the redo stack.
    pub fn push_redo(&mut self, record: Record) {
        push_capped(&mut self.redo, record);
    }

    /// The inverse of a redo goes back on the undo stack (redo stays).
    pub fn push_undo(&mut self, record: Record) {
        push_capped(&mut self.undo, record);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|r| r.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|r| r.label.as_str())
    }
}

/// "1 item" / "N items".
pub fn items(n: usize) -> String {
    if n == 1 {
        "1 item".to_string()
    } else {
        format!("{n} items")
    }
}

/// Undo labels (spec 20): "Move of 3 items", "Copy of 1 item".
pub fn move_label(n: usize) -> String {
    format!("Move of {}", items(n))
}

pub fn copy_label(n: usize) -> String {
    format!("Copy of {}", items(n))
}

pub fn trash_label(n: usize) -> String {
    format!("Move to Trash of {}", items(n))
}

/// The confirmation title before trashing: "Move “name” to the Trash?" or
/// "Move N items to the Trash?".
pub fn trash_question(targets: &[PathBuf]) -> String {
    match targets {
        [one] => format!("Move “{}” to the Trash?", crate::entry::display_name(one)),
        _ => format!("Move {} to the Trash?", items(targets.len())),
    }
}

/// The question before moving locked items to the Trash.
pub fn locked_trash_question(locked: &[PathBuf]) -> String {
    match locked {
        [one] => format!(
            "“{}” is locked. Move it to the Trash anyway?",
            crate::entry::display_name(one)
        ),
        _ => format!(
            "{} are locked. Move them to the Trash anyway?",
            items(locked.len())
        ),
    }
}

/// The question before deleting locked items that Delete Immediately or
/// Empty Trash left.
pub fn locked_delete_question(locked: &[PathBuf]) -> String {
    match locked {
        [one] => format!(
            "“{}” is locked. Delete it anyway?",
            crate::entry::display_name(one)
        ),
        _ => format!("{} are locked. Delete them anyway?", items(locked.len())),
    }
}

/// The hint under [`trash_question`] for `n` items: "it" for one, "them"
/// for several.
pub fn trash_hint(n: usize) -> &'static str {
    if n == 1 {
        "You can put it back from the Trash, or undo with ⌘Z."
    } else {
        "You can put them back from the Trash, or undo with ⌘Z."
    }
}

/// "Rename of “new name”" or "Rename of N items".
pub fn rename_label(names: &[String]) -> String {
    match names {
        [one] => format!("Rename of “{one}”"),
        _ => format!("Rename of {}", items(names.len())),
    }
}

/// "New “untitled folder”" or "New N items".
pub fn new_label(names: &[String]) -> String {
    match names {
        [one] => format!("New “{one}”"),
        _ => format!("New {}", items(names.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(label: &str) -> Record {
        let mut r = Record::new(label);
        r.steps.push(Step::Renamed {
            from: "/a".into(),
            to: "/b".into(),
        });
        r
    }

    #[test]
    fn stacks_are_capped_and_fresh_ops_clear_redo() {
        let mut j = Journal::default();
        for i in 0..70 {
            j.record(record(&i.to_string()));
        }
        assert_eq!(j.undo.len(), MAX_ENTRIES);
        assert_eq!(j.undo_label(), Some("69"));
        let r = j.take_undo().unwrap();
        j.push_redo(r);
        assert!(j.can_redo());
        j.record(record("fresh"));
        assert!(!j.can_redo());
        j.record(Record::new("empty"));
        assert_eq!(j.undo_label(), Some("fresh"));
    }

    #[test]
    fn labels() {
        assert_eq!(move_label(1), "Move of 1 item");
        assert_eq!(copy_label(3), "Copy of 3 items");
        assert_eq!(trash_label(2), "Move to Trash of 2 items");
        assert_eq!(
            trash_question(&[PathBuf::from("/tmp/a.txt")]),
            "Move “a.txt” to the Trash?"
        );
        assert_eq!(
            trash_question(&[PathBuf::from("/a"), PathBuf::from("/b")]),
            "Move 2 items to the Trash?"
        );
        assert_eq!(
            trash_hint(1),
            "You can put it back from the Trash, or undo with ⌘Z."
        );
        assert_eq!(
            trash_hint(3),
            "You can put them back from the Trash, or undo with ⌘Z."
        );
        assert_eq!(
            locked_trash_question(&[PathBuf::from("/a.txt")]),
            "“a.txt” is locked. Move it to the Trash anyway?"
        );
        assert_eq!(
            locked_trash_question(&[PathBuf::from("/a"), PathBuf::from("/b")]),
            "2 items are locked. Move them to the Trash anyway?"
        );
        assert_eq!(
            locked_delete_question(&[PathBuf::from("/a.txt")]),
            "“a.txt” is locked. Delete it anyway?"
        );
        assert_eq!(
            locked_delete_question(&[PathBuf::from("/a"), PathBuf::from("/b")]),
            "2 items are locked. Delete them anyway?"
        );
        assert_eq!(rename_label(&["b.txt".into()]), "Rename of “b.txt”");
        assert_eq!(rename_label(&["a".into(), "b".into()]), "Rename of 2 items");
        assert_eq!(
            new_label(&["untitled folder".into()]),
            "New “untitled folder”"
        );
    }
}
