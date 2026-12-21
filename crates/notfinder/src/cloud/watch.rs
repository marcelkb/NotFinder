//! The pure part of Sync Now (spec 23 "Sync Now"): folder snapshots, how
//! many entries changed, and when a sync watch is finished.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Stable for this long after a change: settled.
pub const SETTLE: Duration = Duration::from_secs(2);
/// Nothing changed or transferred for this long: up to date.
pub const QUIET: Duration = Duration::from_secs(8);
/// The quiet period when the provider's app had to be started first.
pub const QUIET_AFTER_LAUNCH: Duration = Duration::from_secs(30);
/// Hard cap of a watch.
pub const CAP: Duration = Duration::from_secs(300);

/// One entry's state: size, modification time, online-only.
pub type EntryState = (u64, Option<SystemTime>, bool);

/// A folder's visible entries by name (dotfiles and the custom-icon file
/// are left out: providers never sync them).
pub type Snapshot = HashMap<String, EntryState>;

/// Take a snapshot of `dir`. Blocks on the file system.
pub fn snapshot(dir: &Path) -> Snapshot {
    let mut out = Snapshot::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in read.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "Icon\r" {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let dataless = nf_core::sys::dataless_meta(&meta);
        out.insert(name, (meta.len(), meta.modified().ok(), dataless));
    }
    out
}

/// Entries added, removed or changed between two snapshots.
pub fn count_changes(before: &Snapshot, after: &Snapshot) -> usize {
    let changed_or_gone = before
        .iter()
        .filter(|(name, state)| after.get(*name) != Some(state))
        .count();
    let added = after
        .keys()
        .filter(|name| !before.contains_key(*name))
        .count();
    changed_or_gone + added
}

/// How a watch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing changed: "Up to date with <Provider>."
    UpToDate,
    /// N entries changed and the listing settled.
    Synced(usize),
    /// The 5-minute cap: the provider is still working.
    StillSyncing,
}

/// Decides when a watch is done, from once-a-second observations.
pub struct SyncWatch {
    quiet: Duration,
    elapsed: Duration,
    since_change: Option<Duration>,
    changes: usize,
}

impl SyncWatch {
    pub fn new(app_launched: bool) -> Self {
        SyncWatch {
            quiet: if app_launched {
                QUIET_AFTER_LAUNCH
            } else {
                QUIET
            },
            elapsed: Duration::ZERO,
            since_change: None,
            changes: 0,
        }
    }

    /// Changes seen so far (compared with the first snapshot).
    pub fn changes(&self) -> usize {
        self.changes
    }

    /// One observation `step` after the previous one: `changes` entries
    /// differ from the first snapshot, `changed_now` says whether the
    /// listing differs from the previous tick, `busy` items are still
    /// transferring.
    pub fn tick(
        &mut self,
        step: Duration,
        changes: usize,
        changed_now: bool,
        busy: u32,
    ) -> Option<Outcome> {
        self.elapsed += step;
        self.changes = changes;
        if changed_now || busy > 0 {
            self.since_change = Some(Duration::ZERO);
        } else if let Some(since) = self.since_change.as_mut() {
            *since += step;
        }
        if self.elapsed >= CAP {
            return Some(Outcome::StillSyncing);
        }
        if busy > 0 {
            return None;
        }
        match self.since_change {
            Some(since) if since >= SETTLE && changes > 0 => Some(Outcome::Synced(changes)),
            None if self.elapsed >= self.quiet => Some(Outcome::UpToDate),
            Some(since) if since >= self.quiet => Some(if changes > 0 {
                Outcome::Synced(changes)
            } else {
                Outcome::UpToDate
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn snap(entries: &[(&str, u64)]) -> Snapshot {
        entries
            .iter()
            .map(|(name, size)| (name.to_string(), (*size, None, false)))
            .collect()
    }

    #[test]
    fn counting_changes() {
        let a = snap(&[("a", 1), ("b", 2), ("c", 3)]);
        let b = snap(&[("a", 1), ("b", 5), ("d", 4)]);
        // b changed, c gone, d added.
        assert_eq!(count_changes(&a, &b), 3);
        assert_eq!(count_changes(&a, &a), 0);
    }

    #[test]
    fn quiet_folder_is_up_to_date_after_eight_seconds() {
        let mut w = SyncWatch::new(false);
        for _ in 0..7 {
            assert_eq!(w.tick(S, 0, false, 0), None);
        }
        assert_eq!(w.tick(S, 0, false, 0), Some(Outcome::UpToDate));
    }

    #[test]
    fn a_launched_app_gets_thirty_seconds() {
        let mut w = SyncWatch::new(true);
        for _ in 0..29 {
            assert_eq!(w.tick(S, 0, false, 0), None);
        }
        assert_eq!(w.tick(S, 0, false, 0), Some(Outcome::UpToDate));
    }

    #[test]
    fn settles_two_seconds_after_the_last_change() {
        let mut w = SyncWatch::new(false);
        assert_eq!(w.tick(S, 0, false, 2), None);
        assert_eq!(w.tick(S, 1, true, 1), None);
        assert_eq!(w.tick(S, 2, true, 0), None);
        assert_eq!(w.tick(S, 2, false, 0), None);
        assert_eq!(w.tick(S, 2, false, 0), Some(Outcome::Synced(2)));
    }

    #[test]
    fn transfers_keep_it_going_until_the_cap() {
        let mut w = SyncWatch::new(false);
        for _ in 0..299 {
            assert_eq!(w.tick(S, 0, false, 3), None);
        }
        assert_eq!(w.tick(S, 0, false, 3), Some(Outcome::StillSyncing));
    }

    #[test]
    fn snapshot_skips_dotfiles() {
        let dir = std::env::temp_dir().join(format!("nf-watch-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        std::fs::write(dir.join(".DS_Store"), b"x").unwrap();
        std::fs::write(dir.join("Icon\r"), b"").unwrap();
        let s = snapshot(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(s.len(), 1);
        assert_eq!(s["a.txt"].0, 1);
    }
}
