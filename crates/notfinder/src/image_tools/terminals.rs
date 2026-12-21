//! The terminal apps of Services › Open in <Terminal> (spec 26): Terminal,
//! iTerm, Ghostty, kitty, WezTerm, Warp and Alacritty, found by bundle id
//! (so apps installed anywhere are found) or in the standard folders.
//!
//! Apps that open a folder handed to them (`open -a App <folder>`) get it
//! that way; the others are started with their working-directory option.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// How a terminal opens a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// `open -a <app> <folder>`: the app opens a window there.
    OpenFolder,
    /// `open -n -a <app> --args …` with `{dir}` replaced by the folder.
    Args(&'static [&'static str]),
}

pub struct Terminal {
    /// Stable id, carried by the `OpenInTerminal` action.
    pub id: &'static str,
    /// For "Open in <name>".
    pub name: &'static str,
    bundle_ids: &'static [&'static str],
    bundle_name: &'static str,
    pub launch: Launch,
}

pub const TERMINALS: &[Terminal] = &[
    Terminal {
        id: "terminal",
        name: "Terminal",
        bundle_ids: &["com.apple.Terminal"],
        bundle_name: "Terminal.app",
        launch: Launch::OpenFolder,
    },
    Terminal {
        id: "iterm",
        name: "iTerm",
        bundle_ids: &["com.googlecode.iterm2"],
        bundle_name: "iTerm.app",
        launch: Launch::OpenFolder,
    },
    Terminal {
        id: "ghostty",
        name: "Ghostty",
        bundle_ids: &["com.mitchellh.ghostty"],
        bundle_name: "Ghostty.app",
        launch: Launch::OpenFolder,
    },
    Terminal {
        id: "kitty",
        name: "kitty",
        bundle_ids: &["net.kovidgoyal.kitty"],
        bundle_name: "kitty.app",
        launch: Launch::Args(&["--single-instance", "--directory", "{dir}"]),
    },
    Terminal {
        id: "wezterm",
        name: "WezTerm",
        bundle_ids: &["com.github.wez.wezterm"],
        bundle_name: "WezTerm.app",
        launch: Launch::Args(&["start", "--cwd", "{dir}"]),
    },
    Terminal {
        id: "warp",
        name: "Warp",
        bundle_ids: &["dev.warp.Warp-Stable"],
        bundle_name: "Warp.app",
        launch: Launch::OpenFolder,
    },
    Terminal {
        id: "alacritty",
        name: "Alacritty",
        bundle_ids: &["org.alacritty", "io.alacritty"],
        bundle_name: "Alacritty.app",
        launch: Launch::Args(&["--working-directory", "{dir}"]),
    },
];

/// The terminal with this id.
pub fn by_id(id: &str) -> Option<&'static Terminal> {
    TERMINALS.iter().find(|t| t.id == id)
}

/// A terminal found on this Mac.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub id: &'static str,
    pub name: &'static str,
    pub app: PathBuf,
}

/// Look for every terminal, in table order. Blocking (LaunchServices).
pub fn detect(home: &Path) -> Vec<Installed> {
    TERMINALS
        .iter()
        .filter_map(|t| {
            let app = locate(t, home)?;
            Some(Installed {
                id: t.id,
                name: t.name,
                app,
            })
        })
        .collect()
}

fn locate(terminal: &Terminal, home: &Path) -> Option<PathBuf> {
    let by_id = terminal
        .bundle_ids
        .iter()
        .find_map(|id| crate::platform::services::app_for_bundle_id(id))
        .filter(|p| p.is_dir());
    by_id.or_else(|| {
        standard_folders(home)
            .into_iter()
            .map(|dir| dir.join(terminal.bundle_name))
            .find(|p| p.is_dir())
    })
}

fn standard_folders(home: &Path) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Utilities"),
        PathBuf::from("/System/Applications/Utilities"),
        home.join("Applications"),
    ]
}

/// The arguments of `/usr/bin/open` that open `folder` in `app`.
pub fn open_args(launch: Launch, app: &Path, folder: &Path) -> Vec<OsString> {
    match launch {
        Launch::OpenFolder => vec!["-a".into(), app.into(), folder.into()],
        Launch::Args(args) => {
            let mut out: Vec<OsString> =
                vec!["-n".into(), "-a".into(), app.into(), "--args".into()];
            out.extend(args.iter().map(|a| {
                if *a == "{dir}" {
                    folder.as_os_str().to_os_string()
                } else {
                    OsString::from(*a)
                }
            }));
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_found() {
        for t in TERMINALS {
            assert_eq!(by_id(t.id).unwrap().name, t.name);
        }
        assert!(by_id("nope").is_none());
    }

    #[test]
    fn open_arguments() {
        let app = Path::new("/Applications/Alacritty.app");
        let dir = Path::new("/Users/me/My Project");
        let args = open_args(by_id("alacritty").unwrap().launch, app, dir);
        assert_eq!(
            args,
            [
                "-n",
                "-a",
                "/Applications/Alacritty.app",
                "--args",
                "--working-directory",
                "/Users/me/My Project"
            ]
            .map(OsString::from)
        );
        let terminal = Path::new("/System/Applications/Utilities/Terminal.app");
        let expected: Vec<OsString> = vec!["-a".into(), terminal.into(), dir.into()];
        assert_eq!(open_args(Launch::OpenFolder, terminal, dir), expected);
    }

    #[test]
    fn terminal_app_is_found_on_this_mac() {
        let home = nf_core::places::home_dir();
        let found = detect(&home);
        assert!(found.iter().any(|t| t.id == "terminal"), "{found:?}");
    }
}
