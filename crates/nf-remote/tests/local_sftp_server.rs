//! `SftpVfs` end to end through the real `sftp`, talking to the system's
//! `sftp-server` over pipes (`sftp -D`) in a temporary folder: no ssh, no
//! network, no server process listening anywhere. Skipped when macOS's
//! `sftp-server` isn't there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use nf_core::vfs::{Vfs, VfsKind};
use nf_remote::{Options, RemoteError, ServerConfig, SftpVfs};

const SFTP_SERVER: &str = "/usr/libexec/sftp-server";

fn vfs() -> Option<SftpVfs> {
    if !Path::new(SFTP_SERVER).exists() {
        eprintln!("skipped: no {SFTP_SERVER}");
        return None;
    }
    let mut server = ServerConfig::new("local", "me", None);
    server.name = "Local".into();
    Some(SftpVfs::new(
        server,
        Options {
            use_ssh_config: false,
            socket_dir: std::env::temp_dir().join("nf-ssh-test"),
            askpass: None,
            sftp_server: Some(PathBuf::from(SFTP_SERVER)),
        },
    ))
}

/// A temporary "server" folder, as an absolute remote path (the real path,
/// since /var is a symlink to /private/var).
fn server_dir() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().canonicalize().unwrap();
    (dir, real.to_string_lossy().into_owned())
}

fn names(vfs: &SftpVfs, path: &str) -> Vec<String> {
    let mut names: Vec<String> = vfs
        .list(path)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    names.sort();
    names
}

fn remote_error(err: &std::io::Error) -> RemoteError {
    RemoteError::from_io(err)
        .cloned()
        .unwrap_or_else(|| panic!("no RemoteError in {err:?}"))
}

#[test]
fn browse_create_rename_delete() {
    let Some(vfs) = vfs() else { return };
    let (_keep, root) = server_dir();
    let local = Path::new(&root);
    // Names sftp must not mangle.
    let tricky = [
        "with space",
        "quote\"inside",
        "back\\slash",
        "glob*?[x]",
        "-dash",
        "ünïcødé ✓",
        ".hidden",
        "it's",
    ];
    for name in tricky {
        std::fs::write(local.join(name), name).unwrap();
    }
    std::fs::create_dir(local.join("folder")).unwrap();
    nf_core::sys::symlink(std::path::Path::new("/etc"), &local.join("link")).unwrap();

    assert_eq!(vfs.kind(), VfsKind::Sftp);
    assert_eq!(vfs.display_url("/srv"), "sftp://me@local/srv");
    assert!(vfs.home().unwrap().starts_with('/'));
    let listing = vfs.list(&root).unwrap();
    let mut expected: Vec<String> = tricky.iter().map(|s| s.to_string()).collect();
    expected.extend(["folder".into(), "link".into()]);
    expected.sort();
    assert_eq!(names(&vfs, &root), expected);
    let file = listing.iter().find(|e| e.name == "with space").unwrap();
    assert_eq!(file.size, Some(10));
    assert!(!file.is_dir && file.modified.is_some());
    let folder = listing.iter().find(|e| e.name == "folder").unwrap();
    assert!(folder.is_dir && folder.size.is_none());
    // Symlinks are shown under their own name, as files.
    assert!(!listing.iter().find(|e| e.name == "link").unwrap().is_dir);

    // Listing a file or a missing folder is an error.
    let err = vfs.list(&format!("{root}/with space")).unwrap_err();
    assert!(
        matches!(remote_error(&err), RemoteError::NotAFolder { .. }),
        "{err}"
    );
    let err = vfs.list(&format!("{root}/missing")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");

    // New folder and file, refused when the name is taken.
    let made = vfs.create_dir(&root, "untitled folder").unwrap();
    assert!(local.join("untitled folder").is_dir());
    assert_eq!(made, format!("{root}/untitled folder"));
    vfs.create_file(&made, "untitled file").unwrap();
    assert_eq!(
        std::fs::read(local.join("untitled folder/untitled file")).unwrap(),
        b""
    );
    let err = vfs.create_dir(&root, "folder").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

    // Rename, never over an existing item (also not one differing in case).
    for name in tricky {
        let path = format!("{root}/{name}");
        let renamed = vfs.rename(&path, &format!("{name} 2")).unwrap();
        assert_eq!(
            std::fs::read_to_string(local.join(format!("{name} 2"))).unwrap(),
            name
        );
        vfs.rename(&renamed, name).unwrap();
    }
    let err = vfs
        .rename(&format!("{root}/with space"), "folder")
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    let err = vfs
        .rename(&format!("{root}/with space"), "FOLDER")
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(vfs.rename(&format!("{root}/with space"), "a/b").is_err());

    // Delete a file, a symlink (never its target) and a whole tree.
    std::fs::create_dir_all(local.join("tree/a b/c")).unwrap();
    std::fs::write(local.join("tree/a b/c/d*.txt"), "x").unwrap();
    std::fs::write(local.join("tree/top"), "y").unwrap();
    nf_core::sys::symlink(&local.join("folder"), &local.join("tree/to-folder")).unwrap();
    vfs.delete(&format!("{root}/tree")).unwrap();
    assert!(!local.join("tree").exists());
    assert!(local.join("folder").is_dir(), "a link's target survives");
    vfs.delete(&format!("{root}/link")).unwrap();
    assert!(Path::new("/etc").exists());
    vfs.delete(&format!("{root}/glob*?[x]")).unwrap();
    assert!(!local.join("glob*?[x]").exists());
    assert!(local.join("with space").exists());
    let err = vfs.delete(&format!("{root}/missing")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn transfers_never_overwrite_and_report_progress() {
    let Some(vfs) = vfs() else { return };
    let (_keep, root) = server_dir();
    let remote = Path::new(&root);
    let mac = tempfile::tempdir().unwrap();

    // Upload a file and a folder tree.
    let big = vec![7u8; 300_000];
    std::fs::write(mac.path().join("big file.bin"), &big).unwrap();
    std::fs::create_dir_all(mac.path().join("album/sub dir")).unwrap();
    std::fs::write(mac.path().join("album/a.txt"), "12345").unwrap();
    std::fs::write(mac.path().join("album/sub dir/b \"q\".txt"), "xyz").unwrap();
    let bytes = AtomicU64::new(0);
    let progress = |n: u64| bytes.store(n, Ordering::Relaxed);
    let placed = vfs
        .upload(&mac.path().join("big file.bin"), &root, &progress)
        .unwrap();
    assert_eq!(placed, format!("{root}/big file.bin"));
    assert_eq!(std::fs::read(remote.join("big file.bin")).unwrap(), big);
    assert_eq!(bytes.load(Ordering::Relaxed), 300_000);
    vfs.upload(&mac.path().join("album"), &root, &progress)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(remote.join("album/sub dir/b \"q\".txt")).unwrap(),
        "xyz"
    );
    assert_eq!(bytes.load(Ordering::Relaxed), 8);
    // The same name again is refused, and nothing is replaced.
    let err = vfs
        .upload(&mac.path().join("big file.bin"), &root, &progress)
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

    // Download a file and a folder; a taken local name is refused.
    let downloads = tempfile::tempdir().unwrap();
    let got = vfs
        .download(&format!("{root}/big file.bin"), downloads.path(), &progress)
        .unwrap();
    assert_eq!(std::fs::read(&got).unwrap(), big);
    assert_eq!(bytes.load(Ordering::Relaxed), 300_000);
    let got = vfs
        .download(&format!("{root}/album"), downloads.path(), &progress)
        .unwrap();
    assert_eq!(std::fs::read_to_string(got.join("a.txt")).unwrap(), "12345");
    assert_eq!(
        std::fs::read_to_string(got.join("sub dir/b \"q\".txt")).unwrap(),
        "xyz"
    );
    let err = vfs
        .download(&format!("{root}/album"), downloads.path(), &progress)
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    // Keep-both downloads pick "album 2" instead.
    let again = nf_remote::transfer::download_keep_both(
        &vfs,
        &format!("{root}/album"),
        downloads.path(),
        &progress,
    )
    .unwrap();
    assert_eq!(again, downloads.path().join("album 2"));
    // No temporary items are left behind.
    let mut left: Vec<String> = std::fs::read_dir(downloads.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["album", "album 2", "big file.bin"]);
}
