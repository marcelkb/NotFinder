//! Creating the Scripts folder (spec 26): the first time it is created it
//! gets a README and two small example scripts. It is never seeded again,
//! so deleted examples stay deleted. Blocking: call it off the UI thread.

use std::io;
use std::path::Path;

const README: &str = r#"# NotFinder script actions

Put your own scripts in this folder and NotFinder offers them in the
right-click menu of matching files and folders. Script actions are turned on
in NotFinder › Settings › General › Script Actions. Only scripts in this
folder ever run, and only when you choose one from the menu: treat this
folder like your own ~/bin.

## Making a script

1. Save the script here, starting with a `#!` line that names its
   interpreter, for example `#!/bin/sh`, `#!/bin/zsh` or
   `#!/usr/bin/env python3` (without one it runs with /bin/sh).
2. Make it executable: `chmod +x "My Script.sh"`.
3. Right-click a file. Scripts are found again every time the menu opens,
   so there is nothing to restart.

Dot-files, this README and files that aren't executable are ignored.

## What a script gets

- The targets as arguments, in path order: the whole selection when you
  right-click inside it, otherwise the item you right-clicked.
- The same paths in `NOTFINDER_PATHS`, one per line.
- `NOTFINDER_DIR`: the folder the pane shows. It is also the working
  directory.
- No input (stdin is closed). `/opt/homebrew/bin` and `/usr/local/bin` are
  added to the end of `PATH`.

When the script ends, the pane is refreshed. The last line it prints shows
up as a notice. If it exits with a non-zero status, the error toast shows
its name and the last line it wrote to stderr. Scripts run in the
background, can't be undone, and are stopped after 10 minutes unless the
header says otherwise. "Stop …" in the right-click menu stops a running one;
quitting NotFinder stops them too.

## The header (optional)

Within the first 40 lines, comment lines (`#`, `//` or `--`) may contain:

    # @notfinder.name: Make Thumbnails
    # @notfinder.types: image, pdf
    # @notfinder.timeout: 30m

- `@notfinder.name`: the label in the menu. Default: the file name without
  its extension.
- `@notfinder.types`: comma-separated, case-insensitive; the script is
  offered when any of them matches the right-clicked item. Default: `any`.
- `@notfinder.timeout`: seconds, or with `s`, `m` or `h`; `none` for no
  limit. Default: 10 minutes.

Keys are case-insensitive; empty values are ignored.

## Type words

- `any`, `*`, `all`: everything
- `folder` (`dir`, `directory`): folders; `file`: anything that isn't one
- `image`: jpg jpeg png gif heic heif tiff tif bmp webp svg ico raw
- `video`: mp4 mov avi mkv webm m4v mpg mpeg wmv flv
- `audio`: mp3 wav flac aac m4a ogg aiff aif opus
- `pdf`: pdf
- `doc` or `text`: doc docx txt md rtf pages key numbers xls xlsx ppt pptx
  odt csv tsv log
- `archive` or `zip`: zip tar gz tgz bz2 tbz xz txz 7z rar
- `code`: rs go py js ts tsx jsx c cpp cc h hpp java swift zig rb php sh
  json toml yaml yml html css sql lua kt scala
- `app`: applications
- anything else is a file extension, such as `png` or `md`

At most 12 scripts are shown for one item, sorted by name.
"#;

const COPY_PATH: &str = r#"#!/bin/sh
# @notfinder.name: Copy Path
# @notfinder.types: any
#
# Puts the first selected path on the pasteboard.
printf '%s' "$1" | pbcopy
echo "Copied $1"
"#;

const OPEN_IN_TERMINAL: &str = r#"#!/bin/sh
# @notfinder.name: Open in Terminal
# @notfinder.types: folder
#
# Opens each selected folder in a new Terminal window.
for dir in "$@"; do
    if [ -d "$dir" ]; then
        open -a Terminal "$dir"
    fi
done
"#;

/// The README's file name.
pub const README_NAME: &str = "README.md";

/// Create the Scripts folder `dir` if it doesn't exist yet, seeded with the
/// README and the examples. Returns whether it was created now.
pub fn ensure_folder(dir: &Path) -> io::Result<bool> {
    if dir.is_dir() {
        return Ok(false);
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(README_NAME), README)?;
    for (name, body) in [
        ("Copy Path.sh", COPY_PATH),
        ("Open in Terminal.sh", OPEN_IN_TERMINAL),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, body)?;
        nf_core::ops::sys::make_executable(&path)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripts::discover::scan;
    use crate::scripts::filter::{Item, TypeFilter};
    use crate::scripts::testdir::TestDir;

    #[test]
    fn seeds_once() {
        let root = TestDir::new("seed");
        let dir = root.path().join("actions");
        assert!(ensure_folder(&dir).unwrap());
        let found = scan(&dir);
        let names: Vec<&str> = found.scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Copy Path", "Open in Terminal"]);
        assert_eq!(found.scripts[0].filters, vec![TypeFilter::Any]);
        assert_eq!(found.scripts[1].filters, vec![TypeFilter::Folder]);
        let file = Item {
            name: "a.txt",
            is_dir: false,
        };
        assert!(!found.scripts[1].matches(&file));

        // Deleted examples stay deleted.
        std::fs::remove_file(dir.join("Copy Path.sh")).unwrap();
        assert!(!ensure_folder(&dir).unwrap());
        assert_eq!(scan(&dir).scripts.len(), 1);
        assert!(dir.join(README_NAME).is_file());
    }
}
