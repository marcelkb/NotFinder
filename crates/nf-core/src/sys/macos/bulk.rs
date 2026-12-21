//! Reading a folder with `getattrlistbulk(2)`: one system call returns
//! hundreds of entries together with their type, allocated size, date and
//! flags, where `readdir` plus one `lstat` per entry needs a call per item.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::disk_usage::bulk::{BulkEntry, ObjKind};

/// `ATTR_CMN_ERROR` (not in the libc crate): a per-entry error code.
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
/// `DIR_MNTSTATUS_TRIGGER`: an automounter trigger (`/net`, `/home`).
const DIR_MNTSTATUS_TRIGGER: u32 = 0x2;
/// `SF_DATALESS`: a cloud placeholder whose contents aren't on this Mac.
pub(super) const SF_DATALESS: u32 = 0x4000_0000;
/// `UF_HIDDEN` (`chflags hidden`).
pub(super) const UF_HIDDEN: u32 = 0x8000;

// `fsobj_type_t` values from <sys/vnode.h>.
const VREG: u32 = 1;
const VDIR: u32 = 2;
const VLNK: u32 = 5;

/// Bytes handed to the kernel per call.
const BUFFER_SIZE: usize = 128 * 1024;

/// Closes a file descriptor when dropped.
struct Fd(libc::c_int);

impl Drop for Fd {
    fn drop(&mut self) {
        // SAFETY: the descriptor was opened by `read_dir` and is closed once.
        unsafe { libc::close(self.0) };
    }
}

thread_local! {
    static BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; BUFFER_SIZE]);
}

/// The entries of the folder at `path` (without `.` and `..`), appended to
/// `out`. Entries the kernel reports an error for are left out.
pub fn read_dir_bulk(path: &Path, out: &mut Vec<BulkEntry>) -> io::Result<()> {
    let cpath = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: `cpath` is NUL-terminated.
    let fd = unsafe {
        libc::open(
            cpath.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = Fd(fd);
    let mut list = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS
            | libc::ATTR_CMN_NAME
            | ATTR_CMN_ERROR
            | libc::ATTR_CMN_DEVID
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME
            | libc::ATTR_CMN_ACCTIME
            | libc::ATTR_CMN_FLAGS
            | libc::ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: libc::ATTR_DIR_MOUNTSTATUS,
        fileattr: libc::ATTR_FILE_LINKCOUNT
            | libc::ATTR_FILE_ALLOCSIZE
            | libc::ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    BUFFER.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        loop {
            // SAFETY: `list` and `buffer` are valid for the call; the kernel
            // writes at most `buffer.len()` bytes.
            let count = unsafe {
                libc::getattrlistbulk(
                    fd.0,
                    (&mut list as *mut libc::attrlist).cast(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    0,
                )
            };
            if count < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(err);
            }
            if count == 0 {
                return Ok(());
            }
            let mut offset = 0usize;
            for _ in 0..count {
                let length = read_u32(&buffer, offset)? as usize;
                let record = buffer.get(offset..offset + length).ok_or_else(invalid)?;
                if let Some(entry) = parse_record(record)? {
                    out.push(entry);
                }
                offset += length;
            }
        }
    })
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "malformed getattrlistbulk record",
    )
}

fn read_u32(buf: &[u8], at: usize) -> io::Result<u32> {
    let bytes = buf.get(at..at + 4).ok_or_else(invalid)?;
    Ok(u32::from_ne_bytes(bytes.try_into().unwrap()))
}

fn read_i32(buf: &[u8], at: usize) -> io::Result<i32> {
    Ok(read_u32(buf, at)? as i32)
}

fn read_u64(buf: &[u8], at: usize) -> io::Result<u64> {
    let bytes = buf.get(at..at + 8).ok_or_else(invalid)?;
    Ok(u64::from_ne_bytes(bytes.try_into().unwrap()))
}

/// One record: its length, the returned attribute set, then the returned
/// attributes in the kernel's order (name, error, device, type, dates,
/// flags, file id; then the folder or the file attributes). Each is aligned
/// to 4 bytes, so 8-byte values are read unaligned.
fn parse_record(record: &[u8]) -> io::Result<Option<BulkEntry>> {
    let common = read_u32(record, 4)?;
    let dir_attrs = read_u32(record, 12)?;
    let file_attrs = read_u32(record, 16)?;
    let mut at = 24; // length (4) + attribute_set_t (20)
    let mut name = String::new();
    if common & libc::ATTR_CMN_NAME != 0 {
        let offset = read_i32(record, at)?;
        let length = read_u32(record, at + 4)? as usize;
        let start = usize::try_from(at as i64 + offset as i64).map_err(|_| invalid())?;
        let bytes = record.get(start..start + length).ok_or_else(invalid)?;
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        name = String::from_utf8_lossy(bytes).into_owned();
        at += 8;
    }
    if common & ATTR_CMN_ERROR != 0 {
        if read_u32(record, at)? != 0 {
            return Ok(None);
        }
        at += 4;
    }
    let mut entry = BulkEntry {
        name,
        kind: ObjKind::Other,
        allocated: 0,
        length: 0,
        modified: 0,
        accessed: 0,
        hidden: false,
        dataless: false,
        device: 0,
        file_id: 0,
        link_count: 1,
        is_mount: false,
    };
    if common & libc::ATTR_CMN_DEVID != 0 {
        entry.device = read_u32(record, at)?;
        at += 4;
    }
    if common & libc::ATTR_CMN_OBJTYPE != 0 {
        entry.kind = match read_u32(record, at)? {
            VREG => ObjKind::File,
            VDIR => ObjKind::Dir,
            VLNK => ObjKind::Symlink,
            _ => ObjKind::Other,
        };
        at += 4;
    }
    if common & libc::ATTR_CMN_MODTIME != 0 {
        entry.modified = read_u64(record, at)? as i64;
        at += std::mem::size_of::<libc::timespec>();
    }
    if common & libc::ATTR_CMN_ACCTIME != 0 {
        entry.accessed = read_u64(record, at)? as i64;
        at += std::mem::size_of::<libc::timespec>();
    }
    if common & libc::ATTR_CMN_FLAGS != 0 {
        let flags = read_u32(record, at)?;
        entry.hidden = flags & UF_HIDDEN != 0;
        entry.dataless = flags & SF_DATALESS != 0;
        at += 4;
    }
    if common & libc::ATTR_CMN_FILEID != 0 {
        entry.file_id = read_u64(record, at)?;
        at += 8;
    }
    if dir_attrs & libc::ATTR_DIR_MOUNTSTATUS != 0 {
        let status = read_u32(record, at)?;
        entry.is_mount = status & (libc::DIR_MNTSTATUS_MNTPOINT | DIR_MNTSTATUS_TRIGGER) != 0;
        at += 4;
    }
    if file_attrs & libc::ATTR_FILE_LINKCOUNT != 0 {
        entry.link_count = read_u32(record, at)?;
        at += 4;
    }
    if file_attrs & libc::ATTR_FILE_ALLOCSIZE != 0 {
        entry.allocated = read_u64(record, at)?;
        at += 8;
    }
    if file_attrs & libc::ATTR_FILE_DATALENGTH != 0 {
        entry.length = read_u64(record, at)?;
    }
    if entry.name.is_empty() {
        return Ok(None);
    }
    Ok(Some(entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn reads_files_folders_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("big.bin"), vec![7u8; 100_000]).unwrap();
        fs::write(root.join("ünïcode name.txt"), b"hi").unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        std::os::unix::fs::symlink("big.bin", root.join("link")).unwrap();
        fs::hard_link(root.join("big.bin"), root.join("twin.bin")).unwrap();

        let mut out = Vec::new();
        read_dir_bulk(root, &mut out).unwrap();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = out.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["big.bin", "link", "sub", "twin.bin", "ünïcode name.txt"]
        );

        let big = &out[0];
        assert_eq!(big.kind, ObjKind::File);
        let meta = fs::metadata(root.join("big.bin")).unwrap();
        assert_eq!(big.allocated, meta.blocks() * 512);
        assert_eq!(big.length, 100_000);
        assert!(big.allocated >= 100_000);
        assert_eq!(big.link_count, 2);
        assert_eq!(big.file_id, meta.ino());
        assert_eq!(big.modified, meta.mtime());
        assert_eq!(big.accessed, meta.atime());
        assert_eq!(out[3].file_id, big.file_id);

        assert_eq!(out[1].kind, ObjKind::Symlink);
        assert_eq!(out[2].kind, ObjKind::Dir);
        assert!(!out[2].is_mount);
        assert_eq!(out[4].kind, ObjKind::File);
        assert_eq!(out[4].length, 2);
    }

    #[test]
    fn missing_folder_is_an_error() {
        let mut out = Vec::new();
        assert!(read_dir_bulk(Path::new("/does/not/exist/nf"), &mut out).is_err());
    }

    #[test]
    fn root_sees_mount_points() {
        // `/System/Volumes/Data` (or at least `/dev`) is mounted below `/`.
        let mut out = Vec::new();
        read_dir_bulk(Path::new("/"), &mut out).unwrap();
        let dev = out.iter().find(|e| e.name == "dev").expect("/dev");
        assert!(dev.is_mount);
        let users = out.iter().find(|e| e.name == "Users").expect("/Users");
        assert!(!users.is_mount);
    }
}
