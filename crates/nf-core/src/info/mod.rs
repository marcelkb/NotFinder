//! Item details: one data model for the Get Info card and the inspector's
//! Information section (docs/specs/29-get-info.md, 32 §6; decision 8).
//!
//! [`ItemInfo::basic`] reads what a `stat` gives (cheap). Image properties
//! and the code signature come from macOS (`nf-macos`) and are filled in by
//! the app on a background thread. The formatting rules live in
//! [`format`], media details (Spotlight) in [`media`], `codesign` output
//! in [`signature`].

pub mod format;
pub mod media;
pub mod signature;

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use signature::Signature;

/// A cheap change detector: size and modification time. A file whose
/// fingerprint changed is read again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Fingerprint {
    pub fn new(size: Option<u64>, modified: Option<SystemTime>) -> Self {
        Fingerprint {
            size: size.unwrap_or(0),
            modified,
        }
    }

    /// The fingerprint of `path` (following symlinks), if it exists.
    pub fn of(path: &Path) -> Option<Fingerprint> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Fingerprint {
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta.modified().ok(),
        })
    }
}

/// The colour model of an image (Information "Color" row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorModel {
    Grayscale,
    GrayscaleAlpha,
    Rgb,
    RgbAlpha,
    Other,
}

impl ColorModel {
    /// From ImageIO's `ColorModel` property ("Gray", "RGB", "CMYK", "Lab")
    /// and whether the image has alpha.
    pub fn from_image_io(model: &str, has_alpha: bool) -> ColorModel {
        match (model, has_alpha) {
            ("Gray", false) => ColorModel::Grayscale,
            ("Gray", true) => ColorModel::GrayscaleAlpha,
            ("RGB", false) => ColorModel::Rgb,
            ("RGB", true) => ColorModel::RgbAlpha,
            _ => ColorModel::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ColorModel::Grayscale => "Grayscale",
            ColorModel::GrayscaleAlpha => "Grayscale + Alpha",
            ColorModel::Rgb => "RGB",
            ColorModel::RgbAlpha => "RGB + Alpha",
            ColorModel::Other => "Other",
        }
    }
}

/// Image size and colour model, read from the image header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageProps {
    pub width: u32,
    pub height: u32,
    pub color: ColorModel,
}

/// Everything Get Info and the Information section show about one item.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemInfo {
    pub path: PathBuf,
    pub name: String,
    /// False if the item couldn't be read (deleted meanwhile, no access).
    pub exists: bool,
    pub kind: String,
    pub is_dir: bool,
    /// A folder that behaves like a file (`.app`, `.rtfd`, ...).
    pub is_package: bool,
    pub is_symlink: bool,
    /// Byte size of files; `None` for folders.
    pub size: Option<u64>,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    /// Last opened (access time).
    pub accessed: Option<SystemTime>,
    /// `st_mode` of the item itself (a symlink is not followed).
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// Images only.
    pub image: Option<ImageProps>,
    /// `None` when no signature row applies (see [`Signature`]).
    pub signature: Option<Signature>,
    pub fingerprint: Option<Fingerprint>,
}

impl ItemInfo {
    /// The details a `stat` gives: kind, size, dates, mode, owner ids.
    /// Blocking (one or two `stat` calls).
    pub fn basic(path: &Path) -> ItemInfo {
        let name = crate::entry::display_name(path);
        let link = std::fs::symlink_metadata(path).ok();
        let is_symlink = link.as_ref().is_some_and(|m| m.file_type().is_symlink());
        // Kind, size and dates describe what the item shows (the target of
        // a symlink); mode and owner describe the item itself.
        let target = if is_symlink {
            std::fs::metadata(path).ok().or_else(|| link.clone())
        } else {
            link.clone()
        };
        let Some(meta) = target else {
            return ItemInfo::missing(path, name);
        };
        let link = link.unwrap_or_else(|| meta.clone());
        let is_dir = meta.is_dir();
        let is_package = is_dir
            && crate::entry::extension_of(&name)
                .is_some_and(|ext| crate::kind::is_package_extension(&ext));
        ItemInfo {
            path: path.to_path_buf(),
            kind: crate::kind::describe(&name, is_dir, is_package),
            name,
            exists: true,
            is_dir,
            is_package,
            is_symlink,
            size: (!is_dir).then_some(meta.len()),
            created: meta.created().ok(),
            modified: meta.modified().ok(),
            accessed: meta.accessed().ok(),
            mode: crate::sys::mode(&link),
            uid: crate::sys::owner_ids(&link).0,
            gid: crate::sys::owner_ids(&link).1,
            image: None,
            signature: None,
            fingerprint: Some(fingerprint_of(&meta)),
        }
    }

    fn missing(path: &Path, name: String) -> ItemInfo {
        ItemInfo {
            path: path.to_path_buf(),
            kind: crate::kind::describe(&name, false, false),
            name,
            exists: false,
            is_dir: false,
            is_package: false,
            is_symlink: false,
            size: None,
            created: None,
            modified: None,
            accessed: None,
            mode: 0,
            uid: 0,
            gid: 0,
            image: None,
            signature: None,
            fingerprint: None,
        }
    }

    /// True for application bundles.
    pub fn is_app(&self) -> bool {
        self.is_dir && crate::entry::extension_of(&self.name).as_deref() == Some("app")
    }

    /// Whether the signature check applies: apps and non-folder items.
    pub fn wants_signature(&self) -> bool {
        self.exists && (self.is_app() || !self.is_dir)
    }

    /// Whether image properties apply (by extension; ImageIO decides).
    pub fn wants_image_props(&self) -> bool {
        self.exists && !self.is_dir && is_image_name(&self.name)
    }

    /// The Information section's rows (spec 32 §6).
    pub fn inspector_rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![
            ("Kind", self.kind.clone()),
            (
                "Size",
                match self.size {
                    Some(bytes) if !self.is_dir => crate::format::format_size(bytes),
                    _ => "--".to_string(),
                },
            ),
            ("Created", format::date_or_dash(self.created)),
            ("Modified", format::date_or_dash(self.modified)),
            ("Last opened", format::date_or_dash(self.accessed)),
        ];
        self.push_optional_rows(&mut rows, "Signature");
        rows
    }

    /// The Get Info card's rows (spec 29). `folder_total` is the result of
    /// the background walk (`None` while it runs), `owner` the looked-up
    /// "user (group)" (`None` while it is looked up).
    pub fn get_info_rows(
        &self,
        folder_total: Option<Option<(u64, usize)>>,
        owner: Option<&str>,
    ) -> Vec<(&'static str, String)> {
        let size = if !self.exists {
            "--".to_string()
        } else if self.is_dir {
            match folder_total {
                None => "Calculating…".to_string(),
                Some(Some((bytes, items))) => format::folder_total(bytes, items),
                Some(None) => "--".to_string(),
            }
        } else {
            self.size
                .map(format::size_with_bytes)
                .unwrap_or_else(|| "--".into())
        };
        let where_ = self
            .path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "--".into());
        let mut rows = vec![
            ("Kind", self.kind.clone()),
            ("Size", size),
            ("Where", where_),
            ("Created", format::date_or_dash(self.created)),
            ("Modified", format::date_or_dash(self.modified)),
            ("Last opened", format::date_or_dash(self.accessed)),
        ];
        self.push_optional_rows(&mut rows, "Signed");
        rows.push(("Owner", owner.unwrap_or("…").to_string()));
        rows.push((
            "Permissions",
            if self.exists {
                format::permissions(self.mode, self.is_dir)
            } else {
                "--".to_string()
            },
        ));
        rows
    }

    fn push_optional_rows(
        &self,
        rows: &mut Vec<(&'static str, String)>,
        signed_label: &'static str,
    ) {
        if let Some(image) = self.image {
            rows.push(("Dimensions", format::dimensions(image.width, image.height)));
            rows.push(("Color", image.color.label().to_string()));
        }
        if let Some(signature) = &self.signature {
            rows.push((signed_label, signature.label()));
        }
    }
}

fn fingerprint_of(meta: &Metadata) -> Fingerprint {
    Fingerprint {
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: meta.modified().ok(),
    }
}

/// Image file extensions whose header ImageIO can read.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "heic", "heif", "webp", "ico", "icns",
    "jp2", "tga", "psd", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "avif", "exr",
];

/// True if `name` looks like an image by its extension.
pub fn is_image_name(name: &str) -> bool {
    crate::entry::extension_of(name).is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.as_str()))
}

/// "user (group)" for numeric ids; unknown ids show as numbers.
pub fn owner_label(uid: u32, gid: u32) -> String {
    let user = crate::sys::user_name(uid).unwrap_or_else(|| uid.to_string());
    let group = crate::sys::group_name(gid).unwrap_or_else(|| gid.to_string());
    format::owner(&user, &group)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nf-info-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn basic_file_info() {
        let dir = tmp("file");
        let file = dir.join("notes.txt");
        std::fs::write(&file, b"hello").unwrap();
        let info = ItemInfo::basic(&file);
        assert!(info.exists);
        assert!(!info.is_dir);
        assert_eq!(info.kind, "Text Document");
        assert_eq!(info.size, Some(5));
        assert!(info.modified.is_some());
        assert!(info.wants_signature());
        assert!(!info.wants_image_props());
        let rows = info.inspector_rows();
        assert_eq!(rows[0], ("Kind", "Text Document".to_string()));
        assert_eq!(rows[1], ("Size", "5 B".to_string()));
        let get_info = info.get_info_rows(None, None);
        assert_eq!(get_info[1], ("Size", "5 bytes".to_string()));
        assert_eq!(get_info[2].1, dir.to_string_lossy());
        assert_eq!(get_info.last().unwrap().0, "Permissions");
        assert!(get_info.last().unwrap().1.starts_with("-rw"));
        assert!(get_info.iter().any(|r| r == &("Owner", "…".to_string())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folder_info() {
        let dir = tmp("folder");
        let info = ItemInfo::basic(&dir);
        assert!(info.is_dir);
        assert_eq!(info.kind, "Directory");
        assert_eq!(info.size, None);
        assert!(!info.wants_signature());
        assert_eq!(info.inspector_rows()[1], ("Size", "--".to_string()));
        let rows = info.get_info_rows(None, Some("me (staff)"));
        assert_eq!(rows[1], ("Size", "Calculating…".to_string()));
        let rows = info.get_info_rows(Some(Some((1_200_000, 3456))), None);
        assert_eq!(
            rows[1],
            ("Size", "1.2 MB on disk · 3,456 items".to_string())
        );
        assert!(rows.last().unwrap().1.starts_with('d'));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_item() {
        let info = ItemInfo::basic(Path::new("/does/not/exist/nf-info.png"));
        assert!(!info.exists);
        assert_eq!(info.kind, "PNG Image");
        let rows = info.get_info_rows(None, None);
        assert_eq!(rows[1].1, "--");
        assert_eq!(rows.last().unwrap().1, "--");
    }

    #[test]
    fn optional_rows() {
        let mut info = ItemInfo::basic(Path::new("/does/not/exist/a.png"));
        info.image = Some(ImageProps {
            width: 640,
            height: 480,
            color: ColorModel::RgbAlpha,
        });
        info.signature = Some(Signature::NotSigned);
        let rows = info.inspector_rows();
        assert!(rows.contains(&("Dimensions", "640 × 480".to_string())));
        assert!(rows.contains(&("Color", "RGB + Alpha".to_string())));
        assert!(rows.contains(&("Signature", "Not signed".to_string())));
        let rows = info.get_info_rows(None, None);
        assert!(rows.contains(&("Signed", "Not signed".to_string())));
    }

    #[test]
    fn color_models() {
        assert_eq!(
            ColorModel::from_image_io("Gray", false),
            ColorModel::Grayscale
        );
        assert_eq!(
            ColorModel::from_image_io("Gray", true),
            ColorModel::GrayscaleAlpha
        );
        assert_eq!(ColorModel::from_image_io("RGB", true), ColorModel::RgbAlpha);
        assert_eq!(ColorModel::from_image_io("CMYK", false), ColorModel::Other);
    }

    #[test]
    fn image_names() {
        assert!(is_image_name("a.PNG"));
        assert!(is_image_name("photo.heic"));
        assert!(!is_image_name("notes.txt"));
        assert!(!is_image_name("png"));
    }

    #[test]
    // macOS user and group names; Windows has no owners in this sense.
    #[cfg(target_os = "macos")]
    fn owner_of_root() {
        assert_eq!(owner_label(0, 0), "root (wheel)");
    }

    #[test]
    fn app_detection() {
        let mut info = ItemInfo::basic(Path::new("/does/not/exist/Safari.app"));
        info.is_dir = true;
        info.exists = true;
        assert!(info.is_app());
        assert!(info.wants_signature());
    }
}
