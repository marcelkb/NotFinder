# 20 · File operations

How NotFinder copies, moves, pastes, duplicates, creates, renames, links,
compresses, trashes and deletes files, how long jobs report progress and can
be cancelled, and how undo/redo stays safe. This is the most safety-critical
area of the app: the guarantees in "Transfer engine guarantees" and "Undo and
redo" are not optional.

Related specs: 21 (context menus, where most of these actions are offered),
22 (opening files), 24 (the reduced operation set on SFTP tabs), 23 (cloud
download / free up space, which are not file operations in this sense).

Pure rules (unique naming, batch-rename planning, conflict planning, label
formatting) belong in `nf-core` with unit tests; the transfer engine and undo
journal live in `nf-core` too; the UI glue (jobs panel, notices, dialogs) lives
in the app crate.

---

## Shared concepts [core]

**Behaviour**
- **Action targets.** Keyboard actions act on the current selection of the
  active pane. If nothing is selected, they act on the focused item (the item
  the keyboard cursor / last click is on). If there is neither, the action does
  nothing. Target lists are sorted by path so results are deterministic.
- Some keyboard actions are deliberately single-item and act only on the
  focused item: Rename, Make Alias, Compress (keyboard), Copy Path (keyboard),
  Open, Reveal in Finder. Context-menu versions follow the rules in spec 21.
- **Two kinds of status message**:
  - a *notice*: a notice toast in the bottom-right corner (spec 14) that
    disappears by itself after about 6 seconds (or stays while a long cloud
    sync runs, see spec 23). Used for confirmations such as "Copied 3 items",
    "Undid Move of 2 items", "Nothing to paste".
  - an *error toast*: a toast in the bottom-right corner with a red warning
    glyph, the message (at most four lines, all of it on hover) and a ✕ to dismiss. It stays until it
    is dismissed or replaced. Used for anything that failed or was skipped.
- When several items in one operation have problems, the error toast shows the
  first problem followed by "(+N more)".
- Every operation that changes files on disk marks the search index stale so
  it is refreshed soon (spec for search), and reloads every pane whose folder
  may have changed (after transfers: all panes).
- File operations never block the UI thread. Everything that can take longer
  than a few milliseconds (copies, moves, compress, extract, script actions,
  helpers) runs in the background; the UI stays fully usable meanwhile.

**Details & edge cases**
- Items are referred to in messages by their display name in curly quotes,
  for example “Report.pdf”. Counts use "1 item" / "N items".

---

## Unique names ("keep both" numbering) [core]

**Behaviour**
- Whenever NotFinder needs a free name next to an existing one, it uses
  Finder-style numbering: `photo.jpg` → `photo 2.jpg` → `photo 3.jpg` …
- The name is split at its last dot into stem and extension; a name whose only
  dot is the first character (`.hidden`) has no extension (`.hidden 2`).
- If the stem already ends in a space and a number ≥ 2 without a leading zero,
  numbering continues from that number: `alpha 2.txt` → `alpha 3.txt`.
  A number with a leading zero is not treated as a counter:
  `v 01.txt` → `v 01 2.txt`. `x copy` → `x copy 2`.
- The same numbering is used by: paste/copy conflicts, duplicate, new folder,
  new file, compress, extract, image conversion, background removal, symlink
  creation, SFTP new items, and downloads into ~/Downloads.
- Give up after 10,000 attempts and report the operation as failed.

**Details & edge cases**
- For copy/paste the free name is chosen *at the moment the finished copy is
  published* with an exclusive rename (see engine guarantees), never by a
  "check, then write" sequence. Two items with the same name pasted in one
  batch, or two jobs racing into the same folder, therefore always end up as
  `n.txt` and `n 2.txt`, never one over the other.
- For actions that create a brand-new item (new folder, new file, compress,
  convert…), the free name may be computed up front, but the creation itself
  must still fail rather than overwrite if the name was taken in the meantime
  (create exclusively, then retry with the next number).

---

## Copy, Cut and the pasteboard [core]

**Behaviour**
- **Copy (⌘C)** puts the target files on the macOS general pasteboard as file
  URLs (one pasteboard item per file). Any other app understands this: Finder
  can paste them, Mail attaches them, Terminal pastes their paths.
  Notice: "Copied N items".
- **Cut (⌘X)** does the same, and additionally remembers that these exact
  items were cut. Nothing moves yet. Notice: "Cut N items — paste to move".
  The status bar shows a small pill "✂ N items to move" while a cut is
  pending.
- Copy from the context menu ("Copy" / "Copy N Items") behaves like ⌘C
  (including clearing any pending cut, see below).
- **Copy Path** puts the plain-text absolute path on the pasteboard (several
  paths are joined with newlines). This is text, not files.
- Copy/Cut do nothing on SFTP tabs and when there are no targets.

**Details & edge cases**
- The pending cut is honoured only while the pasteboard still holds exactly the
  cut set of files. NotFinder remembers the pasteboard's change count at the
  time of the cut; if another app (or a later Copy in NotFinder) replaced the
  pasteboard, the next paste is an ordinary copy. Comparing the set of paths is
  an acceptable fallback, but a fresh Copy must always clear the cut state.
- Reading the pasteboard: only items of the file-URL type are used; URLs are
  percent-decoded, a `localhost` host is accepted, trailing slashes are
  dropped, and only paths that currently exist are kept. Plain text, images or
  other pasteboard content are ignored by file paste (NotFinder does not create
  files from pasteboard text or image data).
- Files copied in Finder (⌘C) paste into NotFinder; Finder's "Move Item Here"
  (⌥⌘V) works on files copied in NotFinder, because the same pasteboard type
  is used.
- Text fields (inline rename, path bar, filter, dialogs) capture ⌘C/⌘X/⌘V
  for text while they are focused; file Copy/Paste do not fire there.

**Shortcuts** (rebindable): Copy files ⌘C, Cut files ⌘X, Copy path (unbound
by default).

---

## Paste [core]

**Behaviour**
- **Paste (⌘V)** copies the files on the pasteboard into the *paste
  destination*: the active pane's folder, or in Column view the folder of the
  focused column.
- If the pasteboard holds the items of a pending Cut, ⌘V **moves** them
  instead (see Move) and clears the cut state.
- **Move pasted files here (⌥⌘V)** always moves the pasteboard files into the
  destination, whether they were cut or copied (Finder's "Move Item Here").
- Context-menu paste entries ("Paste N Items" on the background, "Paste N
  Items Into Folder" on a folder) behave exactly like ⌘V, but target the
  pane's folder or the clicked folder respectively.
- Empty pasteboard: notice "Nothing to paste".
- Paste is ignored on SFTP tabs (uploads happen by drag and drop, spec 24).

**Conflict handling (copying)**
- Never overwrites. A name that is taken gets the next free Finder-style number
  (`report 2.pdf`). This includes pasting into the very folder the items came
  from.
- A folder cannot be pasted into itself or any of its descendants. The check
  uses fully resolved paths, so it also catches a destination reached through a
  symlink; an unrelated symlink pointing elsewhere is fine. Such items are
  skipped with the message that a folder can't be copied into itself or its
  own descendant.

**Conflict handling (moving / cut-paste)**
- Never overwrites. An item whose name is already taken in the destination is
  **skipped** and left where it was; the error toast reports
  "“name” already exists there" (with "(+N more)" when several).
- Items that already live in the destination folder are silently left alone
  (pasting a cut item back into its own folder does nothing).
- Moving a folder into itself or a descendant is refused (skipped, reported).

**Shortcuts**: Paste ⌘V, Move pasted files here ⌥⌘V (both rebindable).

---

## Move (drag and drop, Move to other pane) [core]

**Behaviour**
- Dropping files onto a folder row, the ".." parent row, or the empty area of a
  pane moves them into that folder. This applies to drags that start in
  NotFinder and to files dragged in from Finder or other apps. (Drag mechanics,
  drop targets and hover feedback are in the drag-and-drop spec, 15; this
  section defines what the drop *does*.)
- Split view offers "Move to “<other pane's folder>”" in the context menu
  (spec 21).
- Moves run as one background job labelled "Moving N items to <folder>" and are
  undoable as one step ("Move of N items").
- On the same volume a move is a single exclusive rename: instant, atomic,
  never replaces anything.
- Across volumes a move is a copy followed by a verified deletion of the
  originals (see engine guarantees).
- Dragging files *out* of NotFinder into another app only ever offers a copy
  to that app; the originals are never moved or deleted by an outgoing drag.
- Dropping onto an SFTP pane uploads instead (spec 24).

**Details & edge cases**
- Conflicts: same rules as cut-paste (skip and report, never replace).
- Dropping items onto the folder they are already in does nothing.
- Folder into itself/descendant: refused.

**Settings/persistence**: none.

---

## Copy to other pane [important]

**Behaviour**
- In split view, the context menu offers "Copy to “<other pane's folder>”".
  It runs exactly like a paste into that folder (keep-both numbering,
  undoable as "Copy of N items").
- Offered only when the other pane shows a local folder (not a server, not a
  Settings tab).

---

## Transfer engine guarantees [core]

These rules apply to every copy and move NotFinder performs (paste, drop,
duplicate, other-pane copy/move, and undo/redo of those).

**Behaviour**
- **Never overwrite.** Every placement uses the kernel's exclusive primitives:
  rename with `renamex_np(RENAME_EXCL)` and file copies with `copyfile` in
  exclusive mode. There is no window between "is the name free?" and "take
  it".
- **Never show a half-written item under its final name.** A copy is written
  into a hidden, dot-prefixed staging name inside the destination folder (a
  NotFinder marker, the process id, a serial number and the truncated original
  name, kept well under the 255-byte name limit). Only when the copy is
  complete is it published under its real name with one exclusive rename. A
  crash or cancel leaves at most a hidden staging item.
- **Stale staging items are swept.** The first time a job writes into a folder,
  it removes staging items in that folder that are more than a day old (by
  status-change time) and whose creating process no longer runs. Staging items
  of live processes are never touched.
- **Fast copies on APFS.** Copying a folder first tries one `clonefile` of the
  whole tree (instant, shares storage, keeps all metadata). Because cloned
  folders get "now" as their dates, NotFinder then restores every cloned
  folder's access and modification dates from the source, children before
  parents. Individual files are copied with `copyfile` with the clone flag, so
  they clone where possible and fall back to a byte copy otherwise.
- **Metadata is preserved**: extended attributes, ACLs, permission bits, file
  flags, resource forks, and access/modification dates, for files and folders.
  A folder's own metadata and dates are applied after its children are
  written, so writing the children doesn't bump its date and a read-only folder
  can still be filled.
- **Symlinks are copied as symlinks** (never followed). Sockets, FIFOs and
  device files are skipped (a move leaves them behind in the source).
- Files inside one folder are copied in parallel on a small worker pool (about
  4 threads) because small-file-heavy trees are latency-bound.
- **Moves on one volume** are exclusive renames.
- **Moves across volumes** (the rename fails with "cross-device"):
  1. copy into staging with every written file and folder flushed (fsync),
  2. publish with an exclusive rename,
  3. issue a full barrier on the destination folder (`F_FULLFSYNC`, falling
     back to fsync) so the copy is really on the medium,
  4. only then delete the originals, and only those that are still exactly as
     they were read (same device and inode, size, modification and
     status-change time, and type). Everything is checked before anything is
     deleted; deletion goes deepest-first, and a folder that still contains a
     changed or newly added child stays.
  - If the flush fails, nothing is deleted and the message says the original
    was kept.
  - If some sources changed during the move, they are kept and the message
    says so ("changed during the move; kept the original").
  - If cleanup partly fails (e.g. permission denied on a source), the message
    says the move copied the item but source cleanup was incomplete, with the
    first error and the error count.
- A failed or cancelled copy removes its staging item completely, even when
  folders inside it have already taken on read-only permissions.

**Details & edge cases**
- The folder-into-itself check is done with resolved paths at job start for
  every item.
- Volumes that do not support exclusive rename (some network and FAT volumes
  report "not supported"): fall back to a best-effort check-then-rename that
  still refuses when the destination name exists.
- The destination folder must exist and be a folder; otherwise the job does
  nothing.

---

## Progress and cancellation [core]

**Behaviour**
- Every copy/move/undo transfer is a *job*. Jobs that run longer than about
  half a second appear in a floating panel in the bottom-right corner of the
  window (about 340 px wide). Several jobs stack in the same panel.
- Each job row shows: its label (e.g. "Copying 12 items to Projects",
  "Moving 3 items to Desktop", "Duplicating “Photos”", "Undoing Move of 2
  items"), a ✕ button, a thin progress bar, and a detail line "1.2 MB of
  3.4 MB" (or "Preparing…" while the total is still unknown).
- The panel refreshes several times per second (about every 150 ms) while any
  job runs, and disappears when the last job ends.
- Copying starts immediately; a parallel size walk adds bytes to the total as
  it discovers them, so the total may grow during the first moments.
- Progress is counted inside large files (at least every ~1 MiB), so a single
  huge file still moves the bar. Clones and same-volume renames complete
  instantly and count their full size at once.
- **Cancel (✕)** stops the job within one chunk of the file being copied. The
  partial staged item is removed. Items that were already completed stay in
  place and are recorded for undo like a normal (shorter) operation.

**Details & edge cases**
- Cancelling an undo/redo of a partial move stops after the current step; the
  steps already reversed stay reversible (message says undo/redo was cancelled
  and completed steps remain reversible).

---

## Duplicate [core]

**Behaviour**
- Duplicates each target beside itself as "<stem> copy<.ext>"
  (`Report.pdf` → `Report copy.pdf`); if that is taken, Finder-style
  numbering continues: `Report copy 2.pdf`, `Report copy 3.pdf`.
- Folders are duplicated recursively. Runs as a background copy job (clones on
  APFS) labelled "Duplicating “name”"; undoable as "Copy of 1 item" (undo moves
  the duplicate to the Trash if it is unchanged).
- ⌘D duplicates all targets (selection, else focused item). The context menu
  shows "Duplicate" / "Duplicate N Items".
- Not available on SFTP tabs.

**Shortcuts**: Duplicate ⌘D (rebindable).

---

## New Folder and New File [core]

**Behaviour**
- **New Folder** creates "untitled folder" (then "untitled folder 2", …) in the
  active pane's current folder, scrolls it into view, selects it and
  immediately opens the inline rename field so the user can type the real
  name. Pressing Return without typing, Escape, or clicking elsewhere keeps
  the default name.
- **New File** does the same with an empty file named "untitled file" (no
  extension).
- Both are undoable ("New “untitled folder”"); undo moves the new item to the
  Trash only if it is still unchanged (an empty new folder that has since
  received files is left alone and the notice says so).
- On SFTP tabs they create the item on the server instead (spec 24).
- Available from: ⇧⌘N, the toolbar's New Folder button (hidden on SFTP tabs and
  very narrow panes), the File menu (New Folder), and both context menus.
- Failure to create (e.g. no write permission) is reported in the error toast.

**Shortcuts**: New folder ⇧⌘N; New file unbound by default (both rebindable).

---

## Inline rename [core]

**Behaviour**
- Starts with: Return (unless "Return opens items" is on, see below), F2, the
  context menu's Rename, the palette, and automatically after New Folder /
  New File.
- Return renames the item **under the mouse pointer** in the pane it hovers if
  that item belongs to the pane's current folder and still exists; otherwise it
  renames the focused item of the active pane. (A hover left over from before a
  navigation must never rename an off-screen item.) Keyboard navigation (arrows,
  Home/End, Page Up/Down) forgets the hover target until the pointer enters a
  row again, so Return after arrowing acts on the keyboard's item.
- The item's name cell becomes an editable field with the **whole name**
  selected. The field stays inside the Name column; long names scroll so the
  caret stays visible. Only the pane being renamed in shows the field.
- Editing: ←/→ move, ⌥ jumps by word, ⌘←/⌘→ jump to the ends, ⇧ extends the
  selection, ⌘A selects all, ⌘C/⌘X/⌘V copy/cut/paste text (pasted text is
  trimmed), Backspace/Delete. Typing goes through the macOS text input system,
  so dead keys, accents and input methods compose correctly.
- **Live validation** (the name is trimmed of surrounding whitespace first).
  While a problem exists, a floating pill with a warning glyph appears near the
  bottom of that pane explaining it, and Return does nothing (the edit is not
  thrown away):
  - contains "/" → names can't contain "/"
  - contains ":" → names can't contain ":"
  - "." or ".." → the name is reserved
  - longer than 255 bytes → the name is too long
  - another item in the folder already has the name (compared the way the
    folder's volume compares names: case-insensitively on default APFS/HFS+,
    where the item's own name and case-only variations of it are allowed;
    exactly on a case-sensitive volume, asked from the volume in the
    background when the field opens) → another item already has this name
- **Hint** (doesn't block Return): when a visible item's new name begins with
  a dot, the same pill, in the accent colour instead of the error colour,
  says "Names that begin with a dot are hidden" (the item then shows only
  while hidden files are shown).
- **Commit (Return)**:
  - empty name → cancels, the old name stays (Finder behaviour);
  - unchanged name → nothing happens;
  - otherwise the item is renamed with an exclusive rename (never replaces).
    A case-only change (`readme` → `README`, which "exists" on
    case-insensitive APFS) goes through a hidden temporary name.
  - The selection and focus follow the item to its new name. Undoable as
    "Rename of “new name”".
  - If the rename fails (permissions, the name was taken meanwhile), the field
    closes and the error toast explains why. A locked item (`uchg`) can't be
    renamed; the toast says "it is locked" (also for batch renames, moves
    and tags).
- **Cancel**: Escape, or any click that changes selection elsewhere, starting a
  marquee, navigating, or opening a context menu. Cancelling discards the edit.

**Details & edge cases**
- While the rename field is active, all keystrokes go to it; global shortcuts
  don't fire.
- On SFTP tabs the rename is performed on the server (spec 24) and is not
  undoable.
- The rename trigger hint "↩" shown in menus disappears when "Return opens
  items" is on.

**Settings/persistence**
- "Return opens items" (Settings › General › Explorer), default **off**. Off:
  Return renames (Finder-style). On: Return opens the selection; F2 still
  renames.

**Shortcuts**: Rename F2 (rebindable); Return (fixed, see setting).

---

## Batch rename [important]

**Behaviour**
- Opened with ⇧⌘R or the context menu "Rename N Items…" when more than one item
  is targeted. With a single target it simply starts the inline rename. Not
  available on SFTP tabs.
- A modal dialog titled "Rename N Items" with three mode tabs:
  - **Replace Text**: fields *Find* and *Replace with*. Replaces every
    occurrence of Find (case-sensitive) inside the name *without its
    extension*. Empty Find → names unchanged.
  - **Add Text**: field *Text* and a *Where* toggle ("after name" / "before
    name", default after). Inserts the text after the stem (before the
    extension) or before the name.
  - **Number**: fields *Name* and *Start at*. Every item becomes
    "<Name> <n><.ext>", n counting up from Start at (blank or invalid = 1) in
    the order the items are shown in the listing. Blank Name → names
    unchanged.
- Extensions are protected: for files the extension is everything after the
  last dot (a leading dot doesn't count). Folders and dotfiles are treated as
  having no extension.
- **Live preview**: up to 8 rows of "old name → new name", then "…and N more".
  A row with a problem shows the problem in red in place of the new name:
  - new name empty → "can't be empty"
  - contains "/" or ":" → not allowed
  - two items would get the same name (case-insensitive), or the new name
    belongs to an existing item that is not itself being renamed away →
    "already taken" (a case-only change of an item's own name is fine).
- The Rename button is dimmed while any row has a problem; Return / Rename do
  nothing then (the dialog stays open).
- **Apply**: renames in two phases through hidden temporary names using
  exclusive renames, so swaps and cycles (`a`→`b`, `b`→`a`) work and nothing
  is ever overwritten. An item whose second phase fails is put back under its
  old name. All successful renames form **one** undo step ("Rename of N
  items"); notice "Renamed N items"; the selection follows the items.
- Keys: Tab cycles the mode's fields, Return applies, Escape cancels, ⌘V pastes
  the first line of the pasteboard text. Clicking the dimmed backdrop or
  Cancel closes without changes. Text input goes through the macOS text input
  system.

**Shortcuts**: Rename selected items ⇧⌘R (rebindable).

---

## Make Alias and Make Symlink [important]

**Behaviour**
- **Make Alias** (single item, context menu; keyboard action unbound by
  default) creates a genuine Finder alias file next to the original, named
  "<name> alias" (numbered if taken). Create it from the item's bookmark data
  written as an alias file (Foundation bookmark APIs), so no Finder automation
  permission is needed. Undoable (undo trashes the alias if unchanged).
- **Make Symlink** (all targets) creates symbolic links pointing to the
  absolute path of each target:
  - in split view, the links go into the **other pane's folder** and keep the
    target's name (numbered if taken) — handy for building link farms;
  - otherwise, or when the other pane shows the same folder, a server or
    Settings, each link goes beside its target as "<name> symlink" (numbered
    if taken).
  - Menu labels reflect this: "Make Symlink", "Make N Symlinks", "Make Symlink
    in Other Pane", "Make N Symlinks in Other Pane".
  - All created links form one undo step (undo trashes links that are
    unchanged). A failure shows "Couldn't create a symlink to “name”: reason";
    links that succeeded are kept. All panes refresh.
- Neither is available on SFTP tabs.

**Shortcuts**: Make alias and Make symlink are unbound by default
(rebindable).

---

## Compress and Extract [important]

**Behaviour**
- **Compress** one item: creates "<stem>.zip" beside it (numbered if taken)
  using the system `ditto` in its Finder-compatible zip mode (keep the parent
  folder in the archive, resource forks/extended attributes sequestered the way
  Finder does).
- **Compress** several items: creates one "Archive.zip" (numbered if taken) in
  the folder of the first item containing all of them, using the system `zip`
  recursively, quietly, storing symlinks as links. File names are passed after
  an end-of-options marker so names that look like options (`-m`, `--`) are
  archived literally and never interpreted (in particular, `zip` must never be
  able to delete originals).
- **Extract Here** (context menu, single archive; also opening an archive
  whose default app is Archive Utility by double-click, ⌘↓ or Return, spec
  12): recognised by suffix,
  longest match first: `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tgz`, `.tbz`,
  `.txz`, `.tar`, `.zip`. Creates a folder named after the archive without the
  suffix (`proj.tar.gz` → `proj`, numbered if taken) beside it and unpacks into
  it (`ditto` for zip, `tar` for the tar family).
- Both run in the background; the pane refreshes when they finish. The created
  archive/folder is recorded as a created item for undo (undo trashes it if
  unchanged). Failures (tool exit status non-zero) are reported in the error
  toast with the tool's last error line.
- Not available on SFTP tabs.

**Shortcuts**: Compress unbound by default (rebindable; acts on the focused
item).

---

## Move to Trash [core]

**Behaviour**
- By default ⌘⌫, forward delete (fn⌫ / ⌦), the toolbar's Trash button, the
  File menu's "Move to Trash" and the context menu's "Move to Trash" / "Move
  N Items to Trash" act immediately; it's undoable (00-decisions #3).
- With **Ask before moving to Trash** on (General › Explorer, spec 34) each of
  them asks first: a small modal "Move “name” to the Trash?" (or "Move N
  items to the Trash?") with the hint that items can be put back from the
  Trash or with ⌘Z, and buttons **Cancel** and a red **Move to Trash**.
  Return confirms, Escape or a click outside cancels.
- Items are moved with `NSFileManager`'s trash API, which also returns where
  each item landed inside the Trash; that location is recorded so ⌘Z can put
  the items back. Undo label: "Move to Trash of N items".
- After trashing, the pane's selection is cleared and the pane refreshes.
- Items that could not be trashed are reported ("Couldn't move N items to the
  Trash: reason").
- On SFTP tabs the same keys and menu entry delete from the server instead,
  with a confirmation that clearly says it is permanent (spec 24).

**Details & edge cases**
- If any trashed item's Trash location is unknown, that item can't be put back
  by undo; the others still can.
- Volumes without a Trash (some network shares): the system call fails; the
  error toast says the item can't be moved to the Trash and suggests "Delete
  Immediately" — NotFinder never silently falls back to permanent deletion.
- The keyboard's plain Backspace does **not** trash; it goes to the enclosing
  folder.
- Items that are in the Trash already aren't moved there again: for them this
  asks to delete them immediately (spec 40 F33, also Empty Trash).
- **Locked items** (Finder's Get Info → Locked, the `uchg` flag) can't be
  moved by the system. When the selection holds any, this always asks, also
  with "Ask before moving to Trash" off: "“name” is locked. Move it to the
  Trash anyway?" (or "N items are locked. Move them to the Trash anyway?"),
  with the hint ending "Locked items are unlocked first." Only the items
  that were locked when asked are unlocked, right before they are moved;
  they stay unlocked (also after undo). Locked items inside a selected
  folder don't stop the folder from moving.

**Shortcuts**: Move to Trash ⌘⌫ (rebindable); forward delete also asks to
trash (fixed).

---

## Delete Immediately [important]

**Behaviour**
- ⌥⌘⌫ asks "Delete “name” immediately?" / "Delete N items immediately?" with the
  warning that this can't be undone and the items won't go to the Trash;
  buttons **Cancel** and a red **Delete**. Return confirms, Escape cancels.
  For items in the Trash the warning is only that this can't be undone.
- Deletes files, and folders recursively, permanently. Not undoable.
- Failures are counted and reported ("Couldn't delete N items"). The pane
  refreshes afterwards.
- **Locked items** (the `uchg` flag), also inside selected folders, are not
  deleted by the first pass: everything else goes, and the locked items
  and the folders holding them stay. Then a second question asks "“name”
  is locked. Delete it anyway?" (or "N items are locked. Delete them
  anyway?"), "This can't be undone.", **Cancel** / red **Delete**. Delete
  unlocks and deletes what is left of those targets. The same applies to
  deleting from the Trash and to Empty Trash (spec 40 F33); the closing
  notice ("Emptied the Trash") comes after the second pass.
- Local tabs only (SFTP deletion is described in spec 24).

**Shortcuts**: Delete immediately ⌥⌘⌫ (rebindable).

---

## Undo and redo [core]

**Behaviour**
- ⌘Z undoes and ⇧⌘Z redoes the most recent **file operation**. There is one
  history for the whole window (not per tab), kept only for the running
  session (not persisted). Each stack keeps the most recent **64** entries;
  older ones fall off. Any fresh operation clears the redo stack.
- **Undoable**: moves (drag/drop, cut-paste, paste-move, move to other pane),
  copies (paste, copy to other pane, duplicate), renames (single and batch),
  Move to Trash, new folder, new file, make alias, make symlink, compress,
  extract.
- **Not undoable**: Delete Immediately, everything on SFTP servers, tag
  changes, image quick actions (rotate edits in place), script actions, cloud
  download / free up space.
- Notices: "Undid <label>" / "Redid <label>", "Nothing to undo",
  "Nothing to redo". Labels: "Move of N items", "Copy of N items",
  "Rename of “name”", "Rename of N items", "Move to Trash of N items",
  "New “name”", "New N items", "Partial move".
- Undo and redo of moves run as background jobs with progress and cancel
  ("Undoing Move of 3 items").

**Safety rules (how undo stays safe when files changed since)**
- **Undo never destroys user changes.** Anything NotFinder *brought into
  being* (copies, duplicates, new items, things put back from the Trash) is
  fingerprinted when it is created: a constant-size digest over every entry of
  the item's tree (relative path, identity, size, modification and
  status-change time), plus totals. Undoing it moves it to the **Trash** (never
  deletes it), and only if its fingerprint is still identical. Edited items
  are left in place: "Couldn't undo Copy of 2 items — changed since, so left in
  place", or "Undid …; left N items changed since in place" when only some
  changed. A tree that could not be fully read when fingerprinted can never
  authorize an undo (it is treated as changed).
- **Moves and Trash** are undone by moving each item back, but only when the
  item is still where the operation put it **and** its original spot is free.
  Items that moved on, or whose original name has been taken, are skipped.
  If none qualify: "Couldn't undo Move of N items — the items have moved
  since". Moving back uses the same never-overwrite engine (skip conflicts).
- **Redo of a Trash undo** (i.e. trashing again things that came back from the
  Trash) is treated like undoing a copy: only unchanged items are trashed.
- **Renames** are reverted through hidden temporary names (so batch swaps
  revert cleanly), with exclusive renames, skipping items that no longer
  exist; items that can't go back keep their current name. If nothing could be
  reverted: "Couldn't undo Rename of …".
- **Partial cross-volume moves** (some sources were kept because they changed,
  or cleanup failed) are undone in dependency order: first the destination is
  checked unchanged, then exactly the source subtrees that were actually
  removed are restored by copying them back (never replacing anything that
  stayed or was edited), and only when every restoration succeeded is the
  destination copy moved to the Trash (again only if unchanged). The first
  failure stops the undo, leaving the complete destination copy intact, and the
  steps already done remain reversible by redo.
- Every undo records its own inverse on the redo stack (and every redo on the
  undo stack) under the same label, covering only what actually happened.

**Shortcuts**: Undo ⌘Z, Redo ⇧⌘Z (rebindable).

---

## Permissions, read-only items and errors [important]

**Behaviour**
- **Read-only folders** can be copied (the copy keeps the read-only mode),
  moved and renamed. macOS refuses to rename a folder its owner can't write
  even within the same parent; in that case NotFinder temporarily grants the
  owner write permission on that folder for the rename and restores the
  original mode right afterwards (Finder does the same).
- Missing permission to read a source, write into a destination, or remove a
  source produces a readable message naming the item and the reason
  ("Couldn't copy “x”: permission denied"). Nothing is partially published.
- Locked items (immutable flag) are not unlocked automatically; the failure is
  reported.
- Paths with invalid characters (embedded NUL) are rejected with a message.
- Operations on items that vanished in the meantime fail softly for that item
  and continue with the rest.

---

## Optional: conflict dialog (Replace / Keep Both / Skip) [nice]

Not required for the first version (the baseline is: copies keep both, moves
skip). If built, it must follow these rules:

**Behaviour**
- When a copy or move meets a taken name, a dialog names the item and offers
  **Replace**, **Keep Both** and **Skip**, with an "Apply to all" checkbox.
- **Replace** never deletes: the existing item is first moved to the Trash,
  then the new item is placed with an exclusive rename (or atomically swapped
  in). The whole replacement is undoable: undo trashes the new item (if
  unchanged) and puts the old one back from the Trash.
- Replacing a folder with a file or vice versa is allowed only with the same
  Trash-first rule. Replacing an item with itself is refused.

---

## Settings/persistence (summary)

- "Return opens items" (default off) affects how Return starts renames.
- Undo/redo history: memory only.
- No other preferences in this area.

## Shortcuts (summary, macOS preset defaults)

| Action | Default |
| :-- | :-- |
| Copy files | ⌘C |
| Cut files | ⌘X |
| Paste files | ⌘V |
| Move pasted files here | ⌥⌘V |
| Duplicate | ⌘D |
| New folder | ⇧⌘N |
| New file | unbound |
| Rename | F2 (plus fixed Return) |
| Rename selected items… | ⇧⌘R |
| Make alias / Make symlink / Compress / Copy path | unbound |
| Move to Trash | ⌘⌫ (plus fixed forward delete) |
| Delete immediately… | ⌥⌘⌫ |
| Undo / Redo | ⌘Z / ⇧⌘Z |
