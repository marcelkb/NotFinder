//! Behaviour only Windows has: the read-only attribute, files held open by
//! other apps, junctions, OneDrive placeholders, drive letters. The shared
//! rename, copy and delete behaviour is tested in `ops::sys`.

use std::fs;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_SHARE_READ,
};

use super::*;
use crate::disk_usage::bulk::ObjKind;
use crate::ops::sys::{reason, reason_at, remove_tree, Identity};

/// A junction at `at` to folder `target` (no admin rights needed, unlike
/// a symlink).
fn make_junction(at: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(at)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

fn add_attributes(path: &Path, extra: u32) {
    let attributes = fs::symlink_metadata(path).unwrap().file_attributes() | extra;
    let p = wide_path(path);
    // SAFETY: a valid NUL-terminated wide string.
    assert_ne!(unsafe { SetFileAttributesW(p.as_ptr(), attributes) }, 0);
}

fn set_read_only(path: &Path, on: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(on);
    fs::set_permissions(path, permissions).unwrap();
}

// ===== Acceptance criteria (docs/WINDOWS-PORT.md, section 8) =====

#[test]
fn a_read_only_file_is_locked_against_deletion_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    fs::write(&file, "x").unwrap();
    set_read_only(&file, true);
    assert!(crate::ops::sys::is_locked(&file));
    let err = remove_tree(&file).unwrap_err();
    assert_eq!(reason_at(&err, &file), "it is read-only");
    assert!(file.exists());
    unlock(&file).unwrap();
    remove_tree(&file).unwrap();
}

#[test]
fn a_file_open_in_another_app_is_named_as_such() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("open.txt");
    fs::write(&file, "x").unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&file)
        .unwrap();
    let delete = fs::remove_file(&file).unwrap_err();
    assert_eq!(reason(&delete), "it is open in another app");
    let rename = rename_excl(&file, &dir.path().join("moved.txt")).unwrap_err();
    assert_eq!(reason(&rename), "it is open in another app");
    drop(held);
    fs::remove_file(&file).unwrap();
}

#[test]
fn removing_a_tree_removes_a_junction_but_not_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let (outside, top) = (dir.path().join("outside"), dir.path().join("top"));
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep").unwrap();
    fs::create_dir(&top).unwrap();
    make_junction(&top.join("junction"), &outside);
    remove_tree(&top).unwrap();
    assert!(!top.exists());
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn folder_sizes_never_follow_a_junction_loop() {
    // Like AppData\Local\Application Data, which points back at its parent.
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().join("top");
    fs::create_dir(&top).unwrap();
    fs::write(top.join("a.bin"), [0u8; 1000]).unwrap();
    make_junction(&top.join("Application Data"), &top);
    let never = std::sync::atomic::AtomicBool::new(false);
    let size = crate::dir_size::dir_size(&top, 10_000, &never).unwrap();
    // The file once, plus at most the junction entry itself.
    let bytes = size.bytes().expect("a total, not TooLarge");
    assert!((1000..2000).contains(&bytes), "{size:?}");
}

#[test]
fn a_cancelled_copy_leaves_no_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.bin");
    fs::write(&src, vec![1u8; 8_000_000]).unwrap();
    let dst = dir.path().join("copy.bin");
    let err = copy_file(&src, &dst, &mut |_| false).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    assert!(!dst.exists());
    assert_eq!(fs::metadata(&src).unwrap().len(), 8_000_000);
}

#[test]
fn a_placeholder_counts_as_dataless_and_takes_no_space() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cloud.txt");
    fs::write(&file, vec![0u8; 10_000]).unwrap();
    add_attributes(&file, FILE_ATTRIBUTE_OFFLINE);
    assert!(dataless_meta(&fs::symlink_metadata(&file).unwrap()));
    let mut entries = Vec::new();
    read_dir_bulk(dir.path(), &mut entries).unwrap();
    assert!(entries[0].dataless);
    assert_eq!(entries[0].allocated, 0);
    assert_eq!(entries[0].length, 10_000);
}

// ===== Core behavior =====

#[test]
fn a_read_only_file_can_still_be_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    fs::write(&file, "x").unwrap();
    set_read_only(&file, true);
    let renamed = dir.path().join("g.txt");
    rename_excl(&file, &renamed).unwrap();
    assert!(fs::metadata(&renamed).unwrap().permissions().readonly());
    unlock(&renamed).unwrap();
}

#[test]
fn a_read_only_folder_is_not_locked() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("custom");
    fs::create_dir(&folder).unwrap();
    set_read_only(&folder, true);
    assert!(!crate::ops::sys::is_locked(&folder));
    remove_tree(&folder).unwrap();
}

#[test]
fn a_case_only_rename_keeps_one_item() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "x").unwrap();
    rename_excl(&dir.path().join("a.txt"), &dir.path().join("A.txt")).unwrap();
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["A.txt"]);
}

#[test]
fn hidden_items_are_hidden_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("secret.txt");
    fs::write(&file, "x").unwrap();
    add_attributes(&file, FILE_ATTRIBUTE_HIDDEN);
    assert!(hidden_meta(&fs::symlink_metadata(&file).unwrap()));
    let mut entries = Vec::new();
    read_dir_bulk(dir.path(), &mut entries).unwrap();
    assert!(entries[0].hidden);
}

#[test]
fn the_bulk_read_never_enters_links() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    symlink(&dir.path().join("real"), &dir.path().join("link")).unwrap();
    let mut entries = Vec::new();
    read_dir_bulk(dir.path(), &mut entries).unwrap();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(entries[0].kind, ObjKind::Symlink);
    assert_eq!(entries[1].kind, ObjKind::Dir);
}

#[test]
fn hard_links_share_an_identity_and_other_files_dont() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        dir.path().join("a"),
        dir.path().join("b"),
        dir.path().join("c"),
    );
    fs::write(&a, "x").unwrap();
    fs::hard_link(&a, &b).unwrap();
    fs::write(&c, "x").unwrap();
    assert_eq!(Identity::of(&a).unwrap(), Identity::of(&b).unwrap());
    assert_ne!(Identity::of(&a).unwrap(), Identity::of(&c).unwrap());
}

#[test]
fn the_system_drive_is_listed_first() {
    let volumes = list_volumes();
    assert!(volumes[0].is_boot, "{volumes:?}");
    assert!(is_volume_root(&volumes[0].path));
    let info = space_info(&volumes[0].path).unwrap();
    assert!(info.total > 0 && info.is_local);
    assert_eq!(info.mount_point, volumes[0].path);
}

#[test]
fn putting_back_from_the_bin_removes_its_record() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("$Recycle.Bin").join("S-1-5-21-1");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("$IAB12.txt"), "record").unwrap();
    fs::write(folder.join("$IZZ99.txt"), "other record").unwrap();
    let restored = folder.join("$RAB12.txt");
    forget_trash_record(&restored);
    assert!(!folder.join("$IAB12.txt").exists());
    assert!(folder.join("$IZZ99.txt").exists());
}

#[test]
fn records_outside_the_bin_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("$IAB12.txt"), "not a bin").unwrap();
    forget_trash_record(&dir.path().join("$RAB12.txt"));
    assert!(dir.path().join("$IAB12.txt").exists());
}

// ===== Coverage =====

#[test]
fn volume_roots_are_drive_and_share_roots() {
    assert!(is_volume_root(Path::new(r"C:\")));
    assert!(is_volume_root(Path::new(r"\\server\share\")));
    assert!(!is_volume_root(Path::new(r"C:\Windows")));
    assert!(!is_volume_root(Path::new(r"C:")));
}

#[test]
fn this_process_is_alive() {
    assert!(pid_alive(std::process::id()));
    assert!(!pid_alive(u32::MAX - 1));
}

#[test]
fn modes_reflect_type_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f");
    fs::write(&file, "x").unwrap();
    assert_eq!(mode(&fs::metadata(&file).unwrap()), 0o100_644);
    set_read_only(&file, true);
    assert_eq!(mode(&fs::metadata(&file).unwrap()), 0o100_444);
    assert_eq!(mode(&fs::metadata(dir.path()).unwrap()), 0o040_755);
    set_read_only(&file, false);
}

#[test]
fn file_times_turn_into_unix_seconds() {
    assert_eq!(unix_stamp(UNIX_EPOCH_AS_FILETIME), (0, 0));
    assert_eq!(unix_stamp(UNIX_EPOCH_AS_FILETIME + 10_000_005), (1, 500));
}
