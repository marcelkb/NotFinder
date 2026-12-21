//! Runs the real `sftp` against a loopback port where nothing listens, so
//! the command line, the process plumbing and the error mapping are
//! exercised without any server. (Talking to a real server needs an sshd,
//! which these tests don't start.)
//!
//! Unix only: Windows' OpenSSH has no connection sharing (ControlMaster)
//! and no /dev/null, and SFTP is not offered on Windows yet.
#![cfg(unix)]

use std::path::PathBuf;

use nf_core::vfs::Vfs;
use nf_remote::{Options, RemoteError, ServerConfig, SftpVfs};

fn options(socket_dir: PathBuf) -> Options {
    Options {
        // `-F /dev/null`: the user's ~/.ssh/config isn't read.
        use_ssh_config: false,
        socket_dir,
        askpass: None,
        sftp_server: None,
    }
}

#[test]
fn refused_connections_read_well() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = ServerConfig::new("127.0.0.1", "nobody", Some(1));
    server.name = "Nowhere".into();
    let vfs = SftpVfs::new(server, options(dir.path().join("ssh")));
    assert_eq!(vfs.display_name(), "Nowhere");
    assert_eq!(vfs.display_url("/srv"), "sftp://nobody@127.0.0.1:1/srv");
    let err = vfs.home().unwrap_err();
    let remote = RemoteError::from_io(&err).expect("a RemoteError inside");
    assert_eq!(
        remote,
        &RemoteError::ConnectFailed {
            detail: "the server refused the connection".into()
        },
        "{err}"
    );
    assert!(remote.is_connection_problem());
    let err = vfs.list("/tmp").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotConnected);
}

#[test]
fn password_servers_without_a_password_say_so() {
    let dir = tempfile::tempdir().unwrap();
    // An identity nobody has a Keychain item for.
    let mut server = ServerConfig::new(
        "127.0.0.1",
        format!("nf-test-{}", std::process::id()),
        Some(1),
    );
    server.password_auth = true;
    let vfs = SftpVfs::new(server, options(dir.path().join("ssh")));
    let err = vfs.home().unwrap_err();
    assert_eq!(RemoteError::from_io(&err), Some(&RemoteError::NoPassword));
    assert_eq!(
        err.to_string(),
        "No saved password \u{2014} edit the server to set it."
    );
}
