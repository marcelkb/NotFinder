# Running NotFinder on Windows: what is to do

Status: plan only, nothing ported yet (2026-12-20, `main` at 0.1.14).

## Goal and scope

A Windows build (x86_64, MSVC) that starts, browses folders, and does these jobs as reliably
as on macOS, with the same warnings:

- **File operations**: copy, move, rename, new folder, Move to Trash (Recycle Bin), Delete
  Immediately, the Trash in the sidebar (see, delete from, empty), undo
- **Sizes**: folder totals in the Size column and status bar (`nf_core::dir_size`), and
  Disk Usage (`nf_core::disk_usage`)
- **Find Duplicates** (`nf_core::duplicates`)
- **Preview** of text, code, Markdown, tables and images (the renderers are already plain Rust)
- **Compress / Extract** (zip and tar)

Later, each needing its own step:

| Later | What is missing on Windows |
|---|---|
| Native preview extras: Quick Look panel, system thumbnails, PDF pages, video/audio player | Windows has equivalents (see below), but each is new code |
| Updater | a Windows release build in CI, Authenticode check, replacing a running `.exe` |
| Android phones (MTP) | the vendored `nusb` patch untested on Windows |
| Servers (SFTP) | Credential Manager instead of the Keychain, askpass on Windows |
| Cloud drives | the macOS File Provider helper has no Windows twin |
| Open With list, default app, Share, Services, desktop picture, Eject, Make Alias, labels, Dock icon | each a Windows API of its own |
| Drag out to other apps | OLE drag source (`DoDragDrop`) |
| Scripts, terminal bar, image tools | written for `/bin/sh` and macOS tools |

### Why preview, updater and Compress/Extract are not simply "skipped"

- **Preview**: most of it works on Windows as soon as the crate compiles. Text and code
  (`syntect`), Markdown (`pulldown-cmark`), tables and images (`image`) are plain Rust. Only
  the parts that ask macOS are missing: the Quick Look panel (`QLPreviewPanel`), system
  thumbnails (`QLThumbnailGenerator`), PDF pages (CoreGraphics), the media player (AVKit) and
  image/media metadata (ImageIO, Spotlight). Windows equivalents: `IShellItemImageFactory`
  for thumbnails (also covers PDF and video when the system has a handler),
  `Windows.Data.Pdf` for PDF pages, preview handlers (`IPreviewHandler`) as the Quick Look
  counterpart, Media Foundation for playback.
- **Updater**: the GitHub check (`updater/github.rs`) only needs `curl`, which Windows 10+
  ships as `C:\Windows\System32\curl.exe`. The install step (`updater/install.rs`) is
  macOS-only: it mounts a DMG (`hdiutil`), checks the Team ID (`codesign`, `spctl`) and swaps
  the `.app` with a shell script. On Windows that becomes: a release artifact
  (zip or MSI, built by `release.yml`, which today only runs on `macos-26`), a signature check
  (`WinVerifyTrust`), and swapping the running `.exe` (Windows locks it: rename the old one,
  put the new one in place, restart). It can't be done before Windows releases exist.
- **Compress / Extract**: only the tool paths are macOS (`/usr/bin/ditto`, `zip`, `zipinfo`,
  `tar`). Windows 10 1803+ ships `C:\Windows\System32\tar.exe` (bsdtar), which lists and
  extracts zip and tar and creates zip (`tar -a -cf Archive.zip …`). Cheap, so it is in scope.

## Architecture: macOS and Windows code cleanly apart

Two platform crates with the same public API:

- **`nf-macos`** (exists): AppKit, Foundation, LaunchServices, QuickLook, Keychain.
- **`nf-win`** (new): Shell (`IFileOperation`, `SHGetKnownFolderPath`, `ShellExecuteW`),
  clipboard, Recycle Bin, Credential Manager; through `windows-sys` (and `windows` where COM
  is needed).

Rules:

1. **Platform code lives in exactly two kinds of place.** The crates `nf-macos` / `nf-win`
   (OS services: Trash, clipboard, open, icons, previews, credentials, archive tools), and,
   inside `nf-core`, the kernel-level file primitives under `nf-core/src/sys/` as
   `sys/macos.rs` and `sys/windows.rs` (rename, copy, clone, sync, folder scan, free space,
   volumes, file identity, hidden and placeholder flags, owner names). `nf-core` keeps them
   itself because its engine calls them on every step and it must stay testable without a
   UI or AppKit dependency (and `nf-macos` / `nf-win` can then depend on `nf-core` for shared
   types without a cycle).
2. **One selector per crate, no `cfg` in logic.** `nf-core/src/sys/mod.rs` selects
   `macos.rs` or `windows.rs`; `notfinder/src/platform.rs` does
   `pub use nf_macos::*` / `pub use nf_win::*`. Every other file calls `sys::…` or
   `platform::…`. The existing `cfg(target_os = "macos")` blocks in `listing.rs`, `flat.rs`,
   `volumes.rs`, `subfolders.rs`, `cloud.rs` move into `sys/`.
3. **Shared plain types live in `nf-core`** (e.g. `ImagePixels`, `AppChoice`, `PdfInfo`,
   `DropBadge`, volume space). Both platform crates use them, so the API can't drift.
4. **Feature crates compile on both.** `nf-remote` and `nf-mtp` stay platform-free: the Keychain
   moves from `nf-remote` (`security-framework`) into `nf-macos`, with Credential Manager in
   `nf-win`. What Windows can't do yet is hidden at run time through
   `platform::CAPABILITIES` (e.g. `servers: false`), not by `cfg` in UI code.
5. **Parity is checked by the compiler**: CI builds the workspace for both targets, so a
   function missing in `nf-win` breaks the build instead of a click.
6. **CI check against drift**: a step that fails when `cfg(target_os`, `cfg(unix)` or
   `cfg(windows)` appears outside `nf-macos`, `nf-win`, `nf-core/src/sys/`,
   `notfinder/src/platform.rs`, `#[cfg(test)]` modules and `Cargo.toml`.

## Measured starting point

`cargo check -p nf-core --target x86_64-pc-windows-msvc --locked`, run on the Mac (needs only
`rustup target add x86_64-pc-windows-msvc`), on `main` 2ae266d: **146 errors**.

| Errors | File | What breaks |
|---:|---|---|
| 58 | `ops/sys.rs` | `renamex_np`, `clonefile`, `copyfile` + progress callback, `F_FULLFSYNC`, `utimensat`, unix modes |
| 32 | `disk_usage/bulk.rs` | `getattrlistbulk` |
| 16 | `space.rs` | `statfs` |
| 10 | `ops/fingerprint.rs` | `dev()`, `ino()`, `mode()`, `mtime_nsec()` |
| 10 | `info/mod.rs` | `getpwuid_r`, `getgrgid_r`, unix modes |
| 7 | `duplicates/compare.rs` | `O_NOFOLLOW`, `F_NOCACHE`, `as_raw_fd` |
| 4 | `ops/copy.rs` | `DirBuilderExt::mode`, `MetadataExt` |
| 4 | `cloud.rs` | `st_flags()` / `SF_DATALESS` |
| 2 | `subfolders.rs` | `std::os::macos` (`UF_HIDDEN`) |
| 1 | `trash.rs` | unix metadata (`.Trashes/<uid>`) |
| 1 | `ops/create.rs` | `std::os::unix::fs::symlink` |

`nf-theme` compiles unchanged. `nf-search` fails only through `nf-core`. The other crates need
the earlier steps first. GPUI 0.2.2 has a Windows backend (DirectX 11, DirectWrite), with
clipboard, `reveal_path` and `open_with_system`; it draws no menu bar (`set_menus` only
stores the menus, so the app draws them in the title strip).

## Status (branch `windows-port`, 2026-12-21)

Checked by Windows CI (`nf-core`, `nf-search`, `nf-win`, `nf-remote`: clippy and tests;
the app builds) and on macOS. The app ran on a Windows 11 PC by hand: window drag, icons,
window buttons and the menu bar were checked there.

Done:
- Section 1 (split on macOS), section 3 (`sys/windows/`), section 4 (`nf-win`: Recycle
  Bin, clipboard, open/reveal, stubs behind `CAPABILITIES`), section 5 (warnings, renames,
  deletions; undo and Delete from Trash remove the `$I` record).
- Trash view on Windows: every local drive's `$Recycle.Bin\<SID>`, items under their
  original names.
- Places from the known folders (OneDrive moves included); no Applications/Utilities;
  settings in `%APPDATA%\NotFinder`.
- Compress, Extract Here and archive previews with `tar.exe`.
- SFTP passwords in the Credential Manager (`nf-remote` builds; SFTP itself stays off).
- The app hides what `CAPABILITIES` says Windows lacks: context menu, key
  actions (palette, shortcuts), Eject, Set Desktop Picture, Settings' App Icon and "Open
  folders in NotFinder" (also in the settings search).
- Key bindings as `secondary-…` (Ctrl off macOS); Windows Explorer preset is the default
  there, views on Ctrl+Shift+1…4, Switch Pane on F6; macOS-only fixed keys stay on macOS.
  Key hints and help texts name keys the Windows way ("Ctrl+Shift+N") off macOS.
- Window buttons and drag area in the title strip off macOS; the window drags (focus is
  tracked below the strip, GPUI's prevent_default swallowed the mouse-down) and the
  buttons and the path click sit above the drag area (`occlude`).
- Shell icons for files and folders (`nf-win/src/icons.rs`: `SHGetFileInfoW` and the
  system image lists, lookups serialized: concurrent calls fail about one in eight).
- A drawn menu bar at the left of the title strip (spec 35 §10): the installed menus, no
  NotFinder menu (Exit in File, Settings… in Edit), F10 or an Alt tap for the keyboard.
- Settings name Windows instead of macOS ("Match Windows appearance", Icon Pack "built-in
  icons").
- Folder sizes never follow junctions (tested with a loop); hard links count once in Disk
  Usage and Duplicates (each file is opened for its identity).
- "N folders not readable" in Disk Usage and Duplicates: the Full Disk Access tooltip and
  link only on macOS.
- The app builds in Windows CI; the step is required.

Open:
- The click test (section 8), including the title strip's path click inside the drag area
  and double-click to maximize.
- On Windows by hand: "Match Windows appearance" follows the system's light and dark mode
  (GPUI's `window_appearance` there is not checked yet).

### 1. Split on macOS first (no behaviour change)

Lands as macOS-only commits; the test suite stays green, the app behaves the same.

- [ ] Create `nf-core/src/sys/{mod,macos}.rs`; move into it: `ops/sys.rs` primitives,
      `disk_usage/bulk.rs`, `space.rs` statfs, `volumes.rs` listing, file identity from
      `ops/fingerprint.rs`, owner/group from `info/mod.rs`, `O_NOFOLLOW`/`F_NOCACHE` open from
      `duplicates/compare.rs`, hidden flag (`listing.rs`, `subfolders.rs`,
      `nf-search/src/find/walk.rs`), dataless flag (`cloud.rs`), Trash folders (`trash.rs`),
      archive tool commands (`ops/archive.rs`, `archive.rs`).
- [ ] **Errors by `io::ErrorKind`, not errno** (27 places compare `raw_os_error()` with
      `libc::E*`). On Windows `raw_os_error()` is a Win32 code, so `== Some(libc::EEXIST)`
      compiles but is never true: a name clash would not be seen as one. Use `AlreadyExists`,
      `PermissionDenied`, `NotFound`, `CrossesDevices`, `DirectoryNotEmpty`,
      `ReadOnlyFilesystem`, `StorageFull`, `NotADirectory`, `ResourceBusy`,
      `InvalidFilename` (all stable at Rust 1.90). Where `io::ErrorKind` can't tell (e.g.
      `ENAMETOOLONG`), `sys::classify(&io::Error)` returns an own enum.
- [ ] `sys::reason` (the error text in every warning) works from that classification, so
      both platforms give the same words.
- [ ] Shared types from `nf-macos` into `nf-core`; `nf-macos` depends on `nf-core`.
- [ ] Keychain from `nf-remote` into `nf-macos`.
- [ ] `notfinder/src/platform.rs`; all `nf_macos::` call sites (about 50 in 37 files) go
      through `platform::`.
- [ ] Unix-only tests (`symlink`, `PermissionsExt`, `mkfifo`, `chflags`; 18 places in
      `nf-core` and `nf-search`) move next to the macOS code or get `#[cfg(unix)]`.

### 2. Build setup

- [ ] Windows machine: rustup (MSVC host), Visual Studio Build Tools with "Desktop
      development with C++" and the Windows SDK (GPUI's `embed-resource` needs `rc.exe`).
- [ ] `crates/notfinder/Cargo.toml`: `runtime-shaders` → `gpui/runtime_shaders` is Metal-only;
      make the default apply on macOS only. Enable GPUI's `windows-manifest` feature on
      Windows (DPI awareness, long paths).
- [ ] `nf-macos` as `[target.'cfg(target_os = "macos")'.dependencies]`, `nf-win` as
      `[target.'cfg(windows)'.dependencies]`.
- [ ] CI: `windows-latest` job with `cargo fmt --check`,
      `cargo clippy --workspace --all-targets --locked -- -D warnings` and
      `cargo test --workspace --locked`; the `macos-26` job stays. **No warnings on either
      target**: code used only on one platform must not leave dead-code warnings on the
      other, which is a reason to keep it in that platform's files.

### 3. `nf-core/src/sys/windows.rs`

- [ ] `rename_excl`: `MoveFileExW(from, to, 0)`. Without `MOVEFILE_REPLACE_EXISTING` it never
      replaces. **Not `std::fs::rename`**: on Windows that replaces an existing target.
- [ ] Rename across drives: `MoveFileExW` fails with `ERROR_NOT_SAME_DEVICE` →
      `CrossesDevices`, so `ops/transfer.rs` falls back to copy + delete, as on macOS.
- [ ] `clone`: "unsupported" (ReFS block cloning out of scope), so callers copy.
- [ ] `copy_file`: `CopyFileExW` with `COPY_FILE_FAIL_IF_EXISTS` and a progress routine that
      reports bytes and returns `PROGRESS_CANCEL` on cancel. Dates through `File::set_times`.
- [ ] `fsync`: `File::sync_all` (`FlushFileBuffers`).
- [ ] `remove_tree`: see section 5.
- [ ] File identity (`fingerprint.rs`, hard links): volume serial + file index from
      `GetFileInformationByHandle`.
- [ ] Folder scan for Disk Usage: `std::fs::read_dir` into the same entries
      (`DirEntry::metadata()` costs no extra system call on Windows, it comes from
      `FindNextFileW`); logical size first, `GetCompressedFileSizeW` later.
- [ ] Free space / volume: `GetDiskFreeSpaceExW`, `GetDriveTypeW` (local or not),
      `GetVolumeInformationW` (`FILE_READ_ONLY_VOLUME`); a volume root is `C:\`.
- [ ] Volumes: drive letters (`GetLogicalDrives` + label) instead of `/Volumes`.
- [ ] Hidden: `FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM` (via
      `std::os::windows::fs::MetadataExt::file_attributes()`), besides dot names.
- [ ] Dataless (cloud placeholder): `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` (0x400000),
      `FILE_ATTRIBUTE_RECALL_ON_OPEN` (0x40000), `FILE_ATTRIBUTE_OFFLINE`. **Required**:
      without it a size scan or a duplicate search downloads the whole OneDrive.
- [ ] Owner/group: `None` (Get Info shows read-only yes/no instead of a unix mode).
- [ ] Places: `home_dir()` reads `HOME`, which Windows doesn't set → `SHGetKnownFolderPath`
      for home, Desktop, Documents, Downloads, Pictures, Music, Videos; no Applications and
      Utilities. System folders for Duplicates: `C:\Windows`, `C:\Program Files*`,
      `C:\ProgramData`, `AppData`, `$Recycle.Bin`, `System Volume Information`.
- [ ] Paths: never show `\\?\` paths from `canonicalize` (strip the prefix or use
      `dunce`); no single `/` root.
- [ ] Archive tools: `C:\Windows\System32\tar.exe` for list, extract and zip creation.

### 4. `nf-win` (new crate)

- [ ] `trash_item`, Recycle Bin view and Empty Trash: section 5.
- [ ] `open_path` → `ShellExecuteW("open")`; reveal → `explorer /select,<path>`.
- [ ] Clipboard: files as `CF_HDROP` plus `Preferred DropEffect` for cut, so copy and paste
      work both ways with Explorer; `change_count` → `GetClipboardSequenceNumber`.
- [x] Icons: `SHGetFileInfoW` and the system image lists.
- [x] Preview thumbnails: `IShellItemImageFactory` with `SIIGBF_THUMBNAILONLY` (images, and
      PDF / Office / video only where a thumbnail handler is installed; none is for PDF by
      default, so PDF pages still need `Windows.Data.Pdf`).
- [ ] Credentials: Credential Manager (`CredWriteW` / `CredReadW`), for later SFTP.
- [ ] `CAPABILITIES` with every not-yet feature `false`; stubs return `None` / empty /
      `ErrorKind::Unsupported`.

### 5. Warnings, renames and deletions (must behave like on macOS)

Today's warnings (`workspace/file_ops.rs`, `dialogs/confirm.rs`, `nf_core::ops::journal`):
"Ask before moving to Trash" (`confirm_trash`), the whole-duplicate-set warning (spec 40
F29), the Delete Immediately confirmation, "can't be moved to the Trash on this volume; use
Delete Immediately instead" (from `ErrorKind::Unsupported`), deleting from and emptying the
Trash, name clashes on paste and rename, and the per-item failure texts from `sys::reason`.

All of them are NotFinder's own dialogs, so they work on Windows unchanged **if** the
platform layer reports the same facts. The dangerous gaps:

- [ ] **No silent permanent deletion.** `SHFileOperationW` / `IFileOperation` delete
      permanently, without asking, when the drive has no Recycle Bin (network shares, many
      USB drives) or the item is bigger than the bin allows. `trash_item` must:
      - call `IFileOperation` with `FOFX_RECYCLEONDELETE` and `FOF_NO_UI` (no Windows dialogs:
        NotFinder asks itself, the same way on both platforms);
      - check beforehand that the drive has a bin (`SHQueryRecycleBinW` on the drive root)
        and return `ErrorKind::Unsupported` if not, which already leads to the "use Delete
        Immediately instead" warning;
      - in the progress sink's `PostDeleteItem`, treat a missing recycled item
        (`psiNewlyCreated` null) as an error, so it is never reported as "moved to Trash".
- [ ] **Undo of Move to Trash**: `PostDeleteItem` gives the item's place in
      `$Recycle.Bin` (`$R…` name); return it as `in_trash` so undo works. Undo must also
      remove the matching `$I…` file, or Explorer's bin shows a ghost entry.
- [ ] **Trash in the sidebar (`nf_core::trash`)**: on Windows the bin is
      `<drive>:\$Recycle.Bin\<user SID>\`, with `$I…` files holding the original path and
      date and `$R…` holding the item. List from the `$I` files (or the Shell's Recycle Bin
      folder), "Empty Trash" → `SHEmptyRecycleBinW` (with `SHERB_NOCONFIRMATION`, after our
      own warning), "Delete from Trash" deletes the `$R` and `$I` pair.
- [ ] **Delete Immediately (`remove_tree`)**:
      - never follow junctions or symlinks: deleting a folder that contains a junction must
        remove the junction, not the target's contents (test with a junction to a folder
        outside the tree);
      - read-only files: Windows refuses to delete them; treat them like locked items on
        macOS (ask, then clear `FILE_ATTRIBUTE_READONLY`; see "macOS behaviour found while
        planning" below);
      - files open in another app: Windows refuses (`ERROR_SHARING_VIOLATION`), macOS
        doesn't. The warning must name the item and say "it is open in another app" instead
        of a generic error, and the rest of the selection still goes ahead as on macOS;
      - long paths (> 260): through the long-path manifest, tested.
- [ ] **Renames**:
      - exclusive: `MoveFileExW` without replace (see 3), tested to never overwrite;
      - case-only change (`a.txt` → `A.txt`): NTFS is case-insensitive like APFS, so the
        existing temporary-name path in `ops/rename.rs` applies; the temporary name must not
        start a OneDrive sync conflict (test in a OneDrive folder);
      - validation (`ops/rename.rs::validate`): add `< > " \ | ? *`, control characters,
        reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, also with an
        extension), no trailing dot or space; each with its own warning text;
      - a folder with an open file inside can't be renamed on Windows: clear warning text,
        and undo history must not record the failed step;
      - "copy 2" name candidates (`ops/naming.rs`) compare case-insensitively.
- [ ] **Paste / move conflicts**: copy refuses an existing target (`COPY_FILE_FAIL_IF_EXISTS`),
      so the existing clash dialog appears; test replace, keep both and skip.

#### macOS behaviour found while planning (fixed on macOS first, in its own PR)

Three gaps that showed up on macOS while writing this section. They are fixed on macOS
first; the Windows port must then give the same behaviour:

- **Locked items.** An item locked in Finder (Get Info → Locked, the `uchg` flag) can't be
  deleted, renamed or moved: the system answers "Operation not permitted" (checked in the
  shell 2026-12-20: `rm`, `mv` and `rm -rf` on a folder with a locked file inside). NotFinder
  had no code for the flag, so it showed "permission denied". On macOS: detect the flag
  (`st_flags & UF_IMMUTABLE`), ask before moving or deleting a locked item, clear the flag
  (`chflags`) only after the user agreed, and name the lock in error texts.
  **Windows counterpart**: the read-only attribute (`FILE_ATTRIBUTE_READONLY`) blocks
  deletion the same way; it should go through the same question, not be cleared silently.
- **Case-sensitive volumes.** `ops/rename.rs::validate` compares names ignoring case, so on a
  case-sensitive APFS volume renaming `b.txt` to `A.txt` next to `a.txt` was refused as
  "Another item already has this name". On macOS the check asks the volume
  (`pathconf(_PC_CASE_SENSITIVE)`). **Windows counterpart**: NTFS can be case-sensitive per
  folder (`fsutil file setCaseSensitiveInfo`, used by WSL); ask with
  `GetFileInformationByHandleEx(FileCaseSensitiveInfo)`.
- **Names that begin with a dot.** Renaming an item to `.name` hid it without a word. On
  macOS NotFinder now says so before renaming. **Windows counterpart**: dot names are not
  hidden by Windows; decide whether NotFinder keeps treating them as hidden there
  (`notfinder/src/listing/load.rs` sets `is_hidden` from the leading dot) and word the warning
  to match, or drop it on Windows.

### 6. Sizes and duplicates

- [ ] `dir_size.rs` is plain `std::fs`: test on Windows, including that a junction loop
      (like `AppData\Local\Application Data`) is not followed.
- [ ] Disk Usage: hard links counted once needs file identity (section 3); placeholders not
      opened.
- [ ] `notfinder/src/disk_usage/header.rs`: `/usr/bin/open` → `platform::open_path`.
- [ ] Duplicates: open with `FILE_FLAG_OPEN_REPARSE_POINT` (instead of `O_NOFOLLOW`), no
      `F_NOCACHE` equivalent needed; skip system folders, junctions and placeholders. Hashing
      and grouping are portable.

### 7. App crate (`notfinder`)

- [ ] `paths.rs`: settings in `%APPDATA%\NotFinder` (`NOTFINDER_SUPPORT_DIR` keeps working).
- [ ] Key bindings (113 `cmd-` strings in `keymap/`): GPUI reads `cmd` as the Windows key on
      Windows. Store defaults as `secondary-…` (Cmd on macOS, Ctrl elsewhere); check
      `keymap/conflicts.rs` against existing `ctrl-` bindings and Windows habits (F2
      rename, Del → Recycle Bin, Shift+Del → Delete Immediately with its warning, Alt+Up =
      parent folder, Ctrl+Shift+N new folder).
- [x] Window (`app/window.rs`): with `appears_transparent: true` Windows has no caption
      buttons: draw minimize / maximize / close and a drag area in `title_strip.rs`.
- [x] No menu bar (`app/menus.rs`), drawn in the title strip instead; every action of the in-scope jobs must be reachable from
      a context menu, the command palette or a key.
- [ ] Features behind `CAPABILITIES`: menu items, sidebar sections and settings pages for
      what Windows can't do yet are hidden, not greyed out with an error.
- [ ] `nf-search`: Spotlight and Recents empty on Windows (search uses the own index).

### 8. Tests and click test

- [ ] Windows tests for: exclusive rename never replaces; case-only rename; reserved and
      invalid names rejected; copy refuses an existing target; copy progress + cancel;
      cross-drive move; Recycle Bin trash + undo (no `$I` left); drive without bin →
      `Unsupported`; delete of a tree with a junction leaves the target intact; read-only
      file deletion; open file → "open in another app"; placeholder counts as dataless.
- [ ] The same behaviour tests run on macOS too where they describe shared behaviour, so the
      two platforms can't drift apart.
- [ ] Click test on Windows (in a scratch folder): copy / move / rename / new folder; Move to
      Trash with and without "Ask before"; Delete Immediately; Trash in the sidebar: delete
      from, empty; undo of each; copy/paste with Explorer; a USB stick or network share (no
      bin → warning); folder sizes; Disk Usage; Find Duplicates incl. the whole-set warning;
      preview of text, Markdown, image; Compress / Extract; a OneDrive folder must not start
      downloads.

## Suggested order

1. Section 1 on macOS: errno → `ErrorKind`, `sys/` split, `platform.rs`, shared types (no
   behaviour change, own PR).
2. `nf-core` compiles for `x86_64-pc-windows-msvc` (`cargo check` from the Mac is enough).
3. `nf-win` with stubs; whole workspace compiles for Windows; CI job (fmt, clippy, tests).
4. App starts on a Windows machine (key bindings, window buttons, paths).
5. File operations with warnings, renames and deletions (section 5), then sizes, duplicates,
   preview, Compress / Extract; click test.
6. Then from the "Later" table, one feature at a time.
