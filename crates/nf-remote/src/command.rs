//! The command lines NotFinder runs: `sftp` for every file operation and
//! `ssh -O` to check or close the shared connection. Pure, except for
//! creating the socket folder.
//!
//! Every call goes through one multiplexed "master" connection per server
//! (OpenSSH connection sharing), so a listing doesn't log in again. The
//! master's socket lives in the support folder, named after a hash of the
//! server identity; Unix socket paths are limited to about 104 bytes, so a
//! shorter folder is used when the support folder's path is too long.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::ServerConfig;

/// How long ssh waits for the TCP connection.
pub const CONNECT_TIMEOUT_SECS: u32 = 12;
/// A key/agent server's master stays this long after its last use.
pub const KEY_PERSIST_SECS: u32 = 120;
/// A password server's master stays this long after its last use.
pub const PASSWORD_PERSIST_SECS: u32 = 180;
/// The environment variable that tells NotFinder it runs as ssh's askpass
/// helper, naming the server whose Keychain password to print.
pub const ASKPASS_IDENTITY_ENV: &str = "NF_SFTP_ASKPASS_IDENTITY";

/// `sun_path` is 104 bytes on macOS; ssh adds a 17-byte random suffix
/// while it creates the socket.
const MAX_SOCKET_PATH: usize = 104 - 1 - 17;

/// Settings that apply to every server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// "Use my ~/.ssh configuration": keys, agent, config aliases and
    /// known_hosts. Off: ignore `~/.ssh/config` and offer only the
    /// server's own private key, if it has one.
    pub use_ssh_config: bool,
    /// Where the connection sockets go (the support folder's `ssh`).
    pub socket_dir: PathBuf,
    /// The program ssh runs to ask for a password (NotFinder itself).
    pub askpass: Option<PathBuf>,
    /// Tests: talk to this local `sftp-server` program over pipes (`sftp
    /// -D`) instead of connecting to the host. No ssh is involved. `None`
    /// in the app.
    pub sftp_server: Option<PathBuf>,
}

/// What a command is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Log in with the Keychain password through the askpass helper and
    /// leave a master connection behind.
    PasswordLogin,
    /// Everything else. Never prompts; a key/agent server starts its master
    /// on demand, a password server must already have one.
    Batch,
}

/// The socket of `identity`'s master connection, in `preferred` if the
/// path is short enough, else in the per-user temporary folder.
pub fn control_path(preferred: &Path, identity: &str) -> PathBuf {
    let name = format!("{:016x}", fnv1a(identity.as_bytes()));
    let candidates = [
        preferred.to_path_buf(),
        std::env::temp_dir().join("nf-ssh"),
        PathBuf::from(format!("/tmp/nf-ssh-{}", nf_core::sys::user_id())),
    ];
    candidates
        .iter()
        .map(|dir| dir.join(&name))
        .find(|p| p.as_os_str().len() <= MAX_SOCKET_PATH && !p.to_string_lossy().contains('"'))
        .unwrap_or_else(|| candidates[2].join(&name))
}

/// Create the socket's folder, readable only by this user.
pub fn prepare_socket_dir(control: &Path) -> std::io::Result<()> {
    let Some(dir) = control.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    nf_core::sys::make_private(dir)
}

/// 64-bit FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The options shared by `ssh` and `sftp`, in order.
pub fn ssh_options(
    server: &ServerConfig,
    options: &Options,
    control: &Path,
    stage: Stage,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut opt = |value: String| {
        args.push("-o".into());
        args.push(value);
    };
    opt(format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"));
    // Trust a new host on first use, refuse a changed key.
    opt("StrictHostKeyChecking=accept-new".into());
    opt("ServerAliveInterval=15".into());
    opt("ServerAliveCountMax=3".into());
    opt("LogLevel=ERROR".into());
    // A command or terminal configured for the host would break the sftp
    // subsystem; forwardings don't belong to a file transfer either.
    opt("RemoteCommand=none".into());
    opt("RequestTTY=no".into());
    opt("ClearAllForwardings=yes".into());
    opt(format!("ControlPath={}", config_value(control)));
    let persist = if server.password_auth {
        PASSWORD_PERSIST_SECS
    } else {
        KEY_PERSIST_SECS
    };
    let master = match (stage, server.password_auth) {
        (Stage::Batch, true) => "no",
        _ => "auto",
    };
    opt(format!("ControlMaster={master}"));
    opt(format!("ControlPersist={persist}"));
    match stage {
        Stage::Batch => opt("BatchMode=yes".into()),
        Stage::PasswordLogin => {
            opt("BatchMode=no".into());
            opt("PubkeyAuthentication=no".into());
            opt("NumberOfPasswordPrompts=1".into());
            opt("PreferredAuthentications=keyboard-interactive,password".into());
        }
    }
    if !server.user.is_empty() {
        opt(format!("User={}", server.user));
    }
    if let Some(port) = server.port {
        opt(format!("Port={port}"));
    }
    if !options.use_ssh_config {
        let key = server.key_path.as_ref().filter(|_| !server.password_auth);
        if let Some(key) = key {
            opt("IdentitiesOnly=yes".into());
            args.push("-i".into());
            args.push(key.to_string_lossy().into_owned());
        }
        // Without the user's config, but still with its known_hosts.
        args.splice(0..0, ["-F".to_string(), "/dev/null".to_string()]);
    }
    args
}

/// A value for an ssh config option: `%` escaped, quoted if it has spaces.
fn config_value(path: &Path) -> String {
    let text = path.to_string_lossy().replace('%', "%%");
    if text.contains(char::is_whitespace) {
        format!("\"{text}\"")
    } else {
        text
    }
}

/// The destination argument: IPv6 addresses go in brackets for sftp.
fn sftp_destination(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// `sftp` reading a batch from its standard input.
pub fn sftp_args(
    server: &ServerConfig,
    options: &Options,
    control: &Path,
    stage: Stage,
) -> Vec<String> {
    if let Some(local) = &options.sftp_server {
        return vec![
            "-D".into(),
            local.to_string_lossy().into_owned(),
            "-b".into(),
            "-".into(),
        ];
    }
    let mut args = ssh_options(server, options, control, stage);
    // After the -o options: `-b` adds "BatchMode yes" itself, and ssh keeps
    // the first value it sees.
    // No `-q`: it would silence ssh's error messages too.
    args.extend(["-b".into(), "-".into(), "--".into()]);
    args.push(sftp_destination(&server.host));
    args
}

/// `ssh -O <op>` for the master connection (`check` or `exit`).
pub fn control_args(
    server: &ServerConfig,
    options: &Options,
    control: &Path,
    op: &str,
) -> Vec<String> {
    let mut args = ssh_options(server, options, control, Stage::Batch);
    args.extend(["-O".into(), op.into(), "--".into(), server.host.clone()]);
    args
}

/// A command with a clean, predictable environment: UTF-8 names in the
/// output, and the askpass helper only for a password login.
pub fn command(
    program: &str,
    args: &[String],
    server: &ServerConfig,
    options: &Options,
    stage: Stage,
) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.env_remove("LC_ALL");
    cmd.env("LC_CTYPE", "en_US.UTF-8");
    cmd.env_remove("SSH_ASKPASS");
    cmd.env_remove(ASKPASS_IDENTITY_ENV);
    if stage == Stage::PasswordLogin {
        if let Some(askpass) = &options.askpass {
            cmd.env("SSH_ASKPASS", askpass);
            cmd.env("SSH_ASKPASS_REQUIRE", "force");
            cmd.env(ASKPASS_IDENTITY_ENV, server.identity());
        }
    }
    cmd
}

/// For logs: the command line with its arguments.
pub fn describe(program: &str, args: &[String]) -> OsString {
    let mut out = OsString::from(program);
    for a in args {
        out.push(" ");
        out.push(a);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(use_ssh_config: bool) -> Options {
        Options {
            use_ssh_config,
            socket_dir: PathBuf::from("/s"),
            askpass: Some(PathBuf::from(
                "/Applications/NotFinder.app/Contents/MacOS/notfinder",
            )),
            sftp_server: None,
        }
    }

    fn has(args: &[String], value: &str) -> bool {
        args.iter().any(|a| a == value)
    }

    #[test]
    fn key_server_batch_options() {
        let mut s = ServerConfig::new("h", "me", Some(2222));
        s.key_path = Some(PathBuf::from("/k/id ed"));
        let args = ssh_options(&s, &options(true), Path::new("/s/abc"), Stage::Batch);
        for v in [
            "ConnectTimeout=12",
            "StrictHostKeyChecking=accept-new",
            "BatchMode=yes",
            "ControlMaster=auto",
            "ControlPersist=120",
            "ControlPath=/s/abc",
            "User=me",
            "Port=2222",
        ] {
            assert!(has(&args, v), "{v} missing in {args:?}");
        }
        // With the user's own configuration, no explicit key.
        assert!(!has(&args, "-i") && !has(&args, "-F"));
        let args = ssh_options(&s, &options(false), Path::new("/s/abc"), Stage::Batch);
        assert_eq!(&args[..2], ["-F", "/dev/null"]);
        assert!(has(&args, "-i") && has(&args, "/k/id ed") && has(&args, "IdentitiesOnly=yes"));
    }

    #[test]
    fn password_server_options() {
        let mut s = ServerConfig::new("h", "", None);
        s.password_auth = true;
        s.key_path = Some(PathBuf::from("/k/id"));
        let batch = ssh_options(&s, &options(false), Path::new("/s/a"), Stage::Batch);
        assert!(has(&batch, "ControlMaster=no") && has(&batch, "BatchMode=yes"));
        assert!(!has(&batch, "-i"), "a password server never offers a key");
        let login = sftp_args(&s, &options(true), Path::new("/s/a"), Stage::PasswordLogin);
        for v in [
            "BatchMode=no",
            "PubkeyAuthentication=no",
            "NumberOfPasswordPrompts=1",
            "ControlMaster=auto",
            "ControlPersist=180",
        ] {
            assert!(has(&login, v), "{v} missing");
        }
        let batch_no = login.iter().position(|a| a == "BatchMode=no").unwrap();
        let dash_b = login.iter().position(|a| a == "-b").unwrap();
        assert!(
            batch_no < dash_b,
            "our BatchMode must come before sftp's own"
        );
        assert_eq!(login.last().unwrap(), "h");
        assert!(!has(&login, "User=") && !login.iter().any(|a| a.starts_with("Port=")));
    }

    #[test]
    fn destinations_and_control_commands() {
        let s = ServerConfig::new("fe80::1", "", None);
        let args = sftp_args(&s, &options(true), Path::new("/s/a"), Stage::Batch);
        assert_eq!(args.last().unwrap(), "[fe80::1]");
        let args = control_args(&s, &options(true), Path::new("/s/a"), "check");
        assert_eq!(&args[args.len() - 4..], ["-O", "check", "--", "fe80::1"]);
    }

    #[test]
    fn askpass_environment_only_for_password_login() {
        let mut s = ServerConfig::new("h", "me", None);
        s.password_auth = true;
        let envs = |stage| {
            let cmd = command("sftp", &[], &s, &options(true), stage);
            cmd.get_envs()
                .filter_map(|(k, v)| {
                    Some((
                        k.to_string_lossy().into_owned(),
                        v?.to_string_lossy().into_owned(),
                    ))
                })
                .collect::<Vec<_>>()
        };
        let login = envs(Stage::PasswordLogin);
        assert!(login.contains(&(ASKPASS_IDENTITY_ENV.into(), "me@h".into())));
        assert!(login.contains(&("SSH_ASKPASS_REQUIRE".into(), "force".into())));
        let batch = envs(Stage::Batch);
        assert!(!batch
            .iter()
            .any(|(k, _)| k == "SSH_ASKPASS" || k == ASKPASS_IDENTITY_ENV));
        assert!(batch.contains(&("LC_CTYPE".into(), "en_US.UTF-8".into())));
    }

    #[test]
    fn control_paths_are_short_and_stable() {
        let support = Path::new("/Users/someone/Library/Application Support/NotFinder/ssh");
        let a = control_path(support, "me@h");
        assert_eq!(a, control_path(support, "me@h"));
        assert_ne!(a, control_path(support, "me@h:2222"));
        assert!(a.starts_with(support));
        let long = Path::new(
            "/Users/a-very-long-user-name-indeed/Library/Application Support/NotFinder/ssh",
        );
        let b = control_path(long, "me@h");
        assert!(!b.starts_with(long));
        assert!(b.as_os_str().len() <= MAX_SOCKET_PATH);
        assert_eq!(config_value(support), format!("\"{}\"", support.display()));
        assert_eq!(config_value(Path::new("/a%b")), "/a%%b");
    }

    /// The real `ssh` accepts every option we pass (`-G` prints the
    /// resulting configuration and connects nowhere).
    #[test]
    fn ssh_accepts_the_options() {
        let mut key = ServerConfig::new("example.invalid", "me", Some(2222));
        key.key_path = Some(PathBuf::from("/nonexistent/id ed25519"));
        let mut password = ServerConfig::new("example.invalid", "me", None);
        password.password_auth = true;
        let control = Path::new("/tmp/nf test/0123456789abcdef");
        for (server, stage) in [
            (&key, Stage::Batch),
            (&password, Stage::Batch),
            (&password, Stage::PasswordLogin),
        ] {
            let mut args = ssh_options(server, &options(false), control, stage);
            args.extend(["-G".into(), server.host.clone()]);
            let out = std::process::Command::new("ssh")
                .args(&args)
                .output()
                .unwrap();
            let config = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                config.contains("controlpath /tmp/nf test/0123456789abcdef"),
                "{config}"
            );
            assert!(config.contains("stricthostkeychecking accept-new"));
        }
    }
}
