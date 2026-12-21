//! Plain data the desktop crates (`nf-macos`, `nf-win`) hand to the app:
//! one definition, so both platforms answer with the same types.

use std::path::PathBuf;
use std::time::SystemTime;

/// An image as BGRA bytes with straight alpha, rows top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct ImagePixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for ImagePixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImagePixels({}×{})", self.width, self.height)
    }
}

impl ImagePixels {
    /// Estimated memory use in bytes.
    pub fn byte_size(&self) -> usize {
        self.bgra.len()
    }
}

/// Square icon pixels, RGBA with straight (not premultiplied) alpha, rows
/// top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Modifier keys held right now (for drops: ⌥ copies, ⌘ moves).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldModifiers {
    pub option: bool,
    pub command: bool,
}

/// What a drop at the pointer would do, for the cursor badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropBadge {
    /// Not a drop target.
    None,
    /// "+" badge.
    Copy,
    /// Plain arrow.
    Move,
}

/// What ImageIO reports about the first image in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageHeader {
    /// Displayed size (EXIF rotations by 90° swap width and height).
    pub width: u32,
    pub height: u32,
    /// "RGB", "Gray", "CMYK", "Lab", or empty when unknown.
    pub color_model: String,
    pub has_alpha: bool,
    /// When the photo was taken, as EXIF writes it ("2024:06:01
    /// 09:30:15", local time): `DateTimeOriginal`, else the TIFF date.
    pub date_taken: Option<String>,
}

/// What Spotlight knows about a file. Every value is optional.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpotlightMeta {
    /// `kMDItemContentCreationDate`: when a photo or video was taken, when
    /// a document was written.
    pub content_created: Option<SystemTime>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    pub pages: Option<u32>,
}

/// Page count and the first page's size in points (crop box, rotation
/// applied).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfInfo {
    pub page_count: usize,
    pub width: f64,
    pub height: f64,
}

/// One application in the Open With submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppChoice {
    /// The bundle name without ".app".
    pub name: String,
    pub path: PathBuf,
    /// The system's default app for the file.
    pub is_default: bool,
}

/// A helper command (one path argument each).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelperCommand {
    /// Fetch an online-only file.
    Download,
    /// Remove a file's local copy (iCloud only).
    Evict,
    /// Nudge the provider to sync a folder (starts its app if needed).
    Sync,
    /// Count the folder's items still downloading or uploading.
    Status,
}

impl HelperCommand {
    pub fn arg(self) -> &'static str {
        match self {
            HelperCommand::Download => "download",
            HelperCommand::Evict => "evict",
            HelperCommand::Sync => "sync",
            HelperCommand::Status => "status",
        }
    }
}
