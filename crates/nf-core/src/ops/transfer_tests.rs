use super::*;
use crate::ops::trash::FolderTrash;
use std::fs;

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    trash: FolderTrash,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(root.join(".trash")).unwrap();
    let trash = FolderTrash(root.join(".trash"));
    Fixture {
        _dir: dir,
        root,
        trash,
    }
}

fn item(source: &Path, policy: NamePolicy) -> Item {
    Item {
        source: source.to_path_buf(),
        policy,
    }
}

fn run_req(f: &Fixture, items: Vec<Item>, dest: &Path, mode: Mode) -> Outcome {
    let req = Request {
        items,
        dest: dest.to_path_buf(),
        mode,
    };
    run(
        &req,
        &f.trash,
        &Progress::default(),
        &CancelToken::default(),
    )
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with(".trash"))
        .collect();
    v.sort();
    v
}

#[test]
fn copies_under_own_or_next_free_name() {
    let f = fixture();
    let (src, dst) = (f.root.join("src"), f.root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("a.txt"), "new a").unwrap();
    fs::write(src.join("b.txt"), "new b").unwrap();
    fs::write(dst.join("b.txt"), "old b").unwrap();
    let out = run_req(
        &f,
        vec![
            item(&src.join("a.txt"), NamePolicy::Own),
            item(&src.join("b.txt"), NamePolicy::Own),
        ],
        &dst,
        Mode::Copy,
    );
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    assert_eq!(names(&dst), ["a.txt", "b 2.txt", "b.txt"]);
    assert_eq!(fs::read_to_string(dst.join("b.txt")).unwrap(), "old b");
    assert_eq!(fs::read_to_string(dst.join("b 2.txt")).unwrap(), "new b");
    assert_eq!(out.placed.len(), 2);
    assert!(matches!(out.placed[0].how, How::Copied(_)));
}

#[test]
fn same_names_in_one_batch_never_collide() {
    let f = fixture();
    let (one, two, dst) = (f.root.join("1"), f.root.join("2"), f.root.join("dst"));
    for d in [&one, &two, &dst] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(one.join("n.txt"), "one").unwrap();
    fs::write(two.join("n.txt"), "two").unwrap();
    run_req(
        &f,
        vec![
            item(&one.join("n.txt"), NamePolicy::Own),
            item(&two.join("n.txt"), NamePolicy::Own),
        ],
        &dst,
        Mode::Copy,
    );
    assert_eq!(names(&dst), ["n 2.txt", "n.txt"]);
}

#[test]
fn keep_both_skip_and_replace() {
    let f = fixture();
    let (src, dst) = (f.root.join("src"), f.root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    for n in ["b.txt", "c.txt"] {
        fs::write(src.join(n), format!("new {n}")).unwrap();
        fs::write(dst.join(n), format!("old {n}")).unwrap();
    }
    let out = run_req(
        &f,
        vec![
            item(&src.join("b.txt"), NamePolicy::KeepBoth),
            item(&src.join("c.txt"), NamePolicy::Replace),
        ],
        &dst,
        Mode::Copy,
    );
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    assert_eq!(names(&dst), ["b 2.txt", "b.txt", "c.txt"]);
    assert_eq!(fs::read_to_string(dst.join("c.txt")).unwrap(), "new c.txt");
    assert_eq!(out.replaced.len(), 1);
    let trashed = out.replaced[0].in_trash.clone().unwrap();
    assert_eq!(fs::read_to_string(trashed).unwrap(), "old c.txt");
}

#[test]
fn copies_into_their_own_folder_are_named_copy() {
    let f = fixture();
    let dir = f.root.join("d");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("x.txt"), "x").unwrap();
    for _ in 0..2 {
        run_req(
            &f,
            vec![item(&dir.join("x.txt"), NamePolicy::CopyName)],
            &dir,
            Mode::Copy,
        );
    }
    assert_eq!(names(&dir), ["x copy 2.txt", "x copy.txt", "x.txt"]);
}

#[test]
fn moves_rename_and_never_replace() {
    let f = fixture();
    let (src, dst) = (f.root.join("src"), f.root.join("dst"));
    fs::create_dir_all(src.join("folder")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("taken.txt"), "mine").unwrap();
    fs::write(dst.join("taken.txt"), "theirs").unwrap();
    let out = run_req(
        &f,
        vec![
            item(&src.join("folder"), NamePolicy::Own),
            item(&src.join("taken.txt"), NamePolicy::Own),
        ],
        &dst,
        Mode::Move,
    );
    assert_eq!(names(&dst), ["folder", "taken.txt"]);
    assert_eq!(fs::read_to_string(dst.join("taken.txt")).unwrap(), "theirs");
    assert!(src.join("taken.txt").exists());
    assert_eq!(out.problems, ["“taken.txt” already exists there"]);
    assert!(matches!(out.placed[0].how, How::Renamed(_)));
}

#[test]
fn moving_into_the_same_folder_does_nothing() {
    let f = fixture();
    let dir = f.root.join("d");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("x"), "x").unwrap();
    let out = run_req(
        &f,
        vec![item(&dir.join("x"), NamePolicy::Own)],
        &dir,
        Mode::Move,
    );
    assert!(out.placed.is_empty() && out.problems.is_empty());
}

#[test]
fn folders_never_go_into_themselves() {
    let f = fixture();
    let top = f.root.join("top");
    fs::create_dir_all(top.join("inner")).unwrap();
    for mode in [Mode::Copy, Mode::Move] {
        let out = run_req(
            &f,
            vec![item(&top, NamePolicy::Own)],
            &top.join("inner"),
            mode,
        );
        assert!(out.placed.is_empty());
        assert_eq!(out.problems.len(), 1, "{:?}", out.problems);
    }
    // Also through a symlink to the destination.
    let link = f.root.join("link");
    std::os::unix::fs::symlink(top.join("inner"), &link).unwrap();
    let out = run_req(&f, vec![item(&top, NamePolicy::Own)], &link, Mode::Copy);
    assert!(out.placed.is_empty());
}

#[test]
fn replace_never_trashes_the_folder_holding_the_source() {
    let f = fixture();
    let d = f.root.join("D");
    fs::create_dir_all(d.join("x")).unwrap();
    fs::write(d.join("x/x"), "inner").unwrap();
    let out = run_req(
        &f,
        vec![item(&d.join("x/x"), NamePolicy::Replace)],
        &d,
        Mode::Copy,
    );
    assert!(out.replaced.is_empty());
    assert_eq!(names(&d), ["x", "x 2"]);
    assert_eq!(fs::read_to_string(d.join("x/x")).unwrap(), "inner");
}

#[test]
fn cancelled_transfers_leave_no_staging() {
    let f = fixture();
    let (src, dst) = (f.root.join("src"), f.root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("a"), "a").unwrap();
    let cancel = CancelToken::default();
    cancel.cancel();
    let req = Request {
        items: vec![item(&src.join("a"), NamePolicy::Own)],
        dest: dst.clone(),
        mode: Mode::Copy,
    };
    let out = run(&req, &f.trash, &Progress::default(), &cancel);
    assert!(out.cancelled);
    assert!(fs::read_dir(&dst).unwrap().next().is_none());
}

#[test]
fn missing_destination_does_nothing() {
    let f = fixture();
    fs::write(f.root.join("a"), "a").unwrap();
    let out = run_req(
        &f,
        vec![item(&f.root.join("a"), NamePolicy::Own)],
        &f.root.join("gone"),
        Mode::Copy,
    );
    assert!(out.placed.is_empty());
    assert_eq!(out.problems.len(), 1);
}

#[test]
fn verified_moves_delete_only_unchanged_sources() {
    let f = fixture();
    let (src, dst) = (f.root.join("src"), f.root.join("dst"));
    fs::create_dir_all(src.join("tree/sub")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("tree/a"), "a").unwrap();
    fs::write(src.join("tree/sub/b"), "b").unwrap();
    let meta = fs::symlink_metadata(src.join("tree")).unwrap();
    let (progress, cancel) = (Progress::default(), CancelToken::default());
    let Ok((placed, notes)) = move_across(
        &src.join("tree"),
        &meta,
        &dst,
        "tree",
        NamePolicy::Own,
        &progress,
        &cancel,
    ) else {
        panic!("move failed");
    };
    assert!(notes.is_empty(), "{notes:?}");
    assert!(matches!(placed.how, How::MovedAcross(_)));
    assert!(!src.join("tree").exists());
    assert_eq!(fs::read_to_string(dst.join("tree/sub/b")).unwrap(), "b");
}

#[test]
fn changed_sources_are_kept() {
    let f = fixture();
    let root = f.root.join("tree");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("a"), "a").unwrap();
    fs::write(root.join("sub/b"), "b").unwrap();
    fs::write(root.join("sub/c"), "c").unwrap();
    let records: Vec<(PathBuf, Snapshot)> = ["", "a", "sub", "sub/b", "sub/c"]
        .iter()
        .map(|rel| {
            let p = if rel.is_empty() {
                root.clone()
            } else {
                root.join(rel)
            };
            let s = Snapshot::of(&p).unwrap();
            (p, s)
        })
        .collect();
    // "sub/b" changes after it was read.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(root.join("sub/b"), "edited").unwrap();
    let removal = remove_sources(&root, records);
    assert_eq!(removal.changed, 1);
    assert!(removal.errors.is_empty());
    assert!(root.join("sub/b").exists());
    assert!(!root.join("a").exists() && !root.join("sub/c").exists());
    assert_eq!(
        removal.removed_roots,
        [PathBuf::from("a"), PathBuf::from("sub/c")]
    );
}

#[test]
fn moving_a_locked_item_says_it_is_locked() {
    let f = fixture();
    let (src, dst) = (f.root.join("src"), f.root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    let file = src.join("locked.txt");
    fs::write(&file, "x").unwrap();
    let c = sys::c_path(&file).unwrap();
    // SAFETY: valid NUL-terminated path.
    assert_eq!(unsafe { libc::lchflags(c.as_ptr(), libc::UF_IMMUTABLE) }, 0);
    let out = run_req(&f, vec![item(&file, NamePolicy::Own)], &dst, Mode::Move);
    assert_eq!(out.problems, ["Couldn't move “locked.txt”: it is locked"]);
    sys::unlock(&file).unwrap();
}
