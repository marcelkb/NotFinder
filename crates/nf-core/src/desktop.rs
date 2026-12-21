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

/// The path the app asks `icon_for_path` with for the generic folder icon:
/// a plain system folder on macOS. A desktop crate where it doesn't exist
/// answers with its generic folder icon.
pub const GENERIC_FOLDER_ICON_PATH: &str = "/usr";

/// The path the app asks `icon_for_path` with for the generic document icon:
/// a file that doesn't exist, so the system falls back to its plain icon.
pub const GENERIC_DOCUMENT_ICON_PATH: &str = "/.notfinder-generic-document";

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

/// Which desktop features the platform offers. The app hides what is
/// `false` instead of showing it greyed out or failing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The system's Quick Look panel.
    pub quick_look: bool,
    /// Thumbnails and page renders from the system (images, PDF, video).
    pub thumbnails: bool,
    /// Each file's own icon from the system.
    pub file_icons: bool,
    /// Dragging files out of NotFinder into other apps.
    pub drag_out: bool,
    /// Open With: the list of apps for a file.
    pub open_with: bool,
    /// The system's Share menu.
    pub share: bool,
    /// Finder's colour labels.
    pub finder_labels: bool,
    /// Make Alias.
    pub aliases: bool,
    /// Ejecting drives.
    pub eject: bool,
    /// The cloud helper (download, evict, sync of iCloud and others).
    pub cloud_helper: bool,
    /// Becoming the default app for folders.
    pub default_folder_handler: bool,
    /// Set Desktop Picture.
    pub desktop_picture: bool,
    /// Changing the app's own icon.
    pub app_icon: bool,
    /// The system's About panel.
    pub about_panel: bool,
}

impl Capabilities {
    /// Every feature.
    pub const ALL: Capabilities = Capabilities {
        quick_look: true,
        thumbnails: true,
        file_icons: true,
        drag_out: true,
        open_with: true,
        share: true,
        finder_labels: true,
        aliases: true,
        eject: true,
        cloud_helper: true,
        default_folder_handler: true,
        desktop_picture: true,
        app_icon: true,
        about_panel: true,
    };

    /// No feature.
    pub const NONE: Capabilities = Capabilities {
        quick_look: false,
        thumbnails: false,
        file_icons: false,
        drag_out: false,
        open_with: false,
        share: false,
        finder_labels: false,
        aliases: false,
        eject: false,
        cloud_helper: false,
        default_folder_handler: false,
        desktop_picture: false,
        app_icon: false,
        about_panel: false,
    };
}
