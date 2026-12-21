//! Desktop features Windows doesn't offer yet, with the same modules and
//! signatures as in `nf-macos`. Each answers "nothing here" (`None`, empty,
//! `false`) or an error; [`crate::CAPABILITIES`] tells the app to hide
//! them. One place, so what is left to port can be read off this file.

fn not_on_windows() -> String {
    "not available on Windows yet".into()
}

pub mod about {
    pub fn show_about_panel(_name: &str, _version: &str, _build: &str) -> anyhow::Result<()> {
        anyhow::bail!(super::not_on_windows())
    }
}

pub mod bitmap {
    pub use nf_core::desktop::ImagePixels;
}

pub mod cloud_helper {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    pub use nf_core::desktop::HelperCommand;

    pub const REQUEST_DEADLINE: Duration = Duration::from_secs(330);

    /// There is no cloud helper on Windows.
    pub fn find_helper() -> Option<PathBuf> {
        None
    }

    pub fn run(
        _helper: &Path,
        _command: HelperCommand,
        _path: &Path,
        _deadline: Duration,
    ) -> Result<String, String> {
        Err(super::not_on_windows())
    }

    pub fn parse_busy_count(_reply: &str) -> u32 {
        0
    }

    pub fn parse_launched(_reply: &str) -> Option<String> {
        None
    }
}

pub mod default_handler {
    pub const FOLDER_CONTENT_TYPE: &str = "folder";
    pub const FINDER_BUNDLE_ID: &str = "explorer";

    pub fn is_default_folder_handler(_bundle_id: &str) -> bool {
        false
    }

    pub fn set_default_handler(_content_type: &str, _bundle_id: &str) -> Result<(), i32> {
        Err(-1)
    }

    pub fn refusal_message(_status: i32) -> String {
        super::not_on_windows()
    }
}

pub mod dock_icon {
    pub fn set_app_icon(_encoded: &[u8]) -> anyhow::Result<()> {
        anyhow::bail!(super::not_on_windows())
    }

    pub fn reset_app_icon() -> anyhow::Result<()> {
        Ok(())
    }
}

pub mod drag {
    use std::ffi::c_void;
    use std::path::PathBuf;

    pub use nf_core::desktop::{DropBadge, HeldModifiers};

    pub fn is_dragging() -> bool {
        false
    }

    /// # Safety
    /// Nothing is done with `_view`.
    pub unsafe fn begin_file_drag(
        _view: *mut c_void,
        _paths: &[PathBuf],
        _on_end: Box<dyn FnOnce()>,
    ) -> bool {
        false
    }

    /// The modifier keys that change a drop: Ctrl copies, Shift moves
    /// (Explorer's keys, reported in the macOS fields).
    pub fn held_modifiers() -> HeldModifiers {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_SHIFT,
        };
        // SAFETY: no preconditions; the high bit says "held now".
        let held = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
        HeldModifiers {
            option: held(VK_CONTROL),
            command: held(VK_SHIFT),
        }
    }

    pub fn set_drop_badge(_badge: DropBadge) {}

    /// # Safety
    /// Nothing is done with `_view`.
    pub unsafe fn install_drop_badge_hook(_view: *mut c_void) {}
}

pub mod eject {
    use std::path::Path;

    pub fn eject_volume(_mount: &Path) -> Result<(), String> {
        Err(super::not_on_windows())
    }
}

pub mod file_meta {
    use std::path::Path;

    pub use nf_core::desktop::SpotlightMeta;

    /// No Spotlight: every field is unknown, the app reads the file itself.
    pub fn spotlight_meta(_path: &Path) -> SpotlightMeta {
        SpotlightMeta::default()
    }

    pub fn av_duration(_path: &Path) -> Option<f64> {
        None
    }

    pub fn pdf_pages(_path: &Path) -> Option<u32> {
        None
    }
}

pub mod icons {
    use std::path::Path;

    pub use nf_core::desktop::IconPixels;

    /// No system icons yet: the app draws its generic ones.
    pub fn icon_for_path(_path: &Path, _size_px: u32) -> Option<IconPixels> {
        None
    }

    pub fn icon_for_extension(_ext: &str, _size_px: u32) -> Option<IconPixels> {
        None
    }
}

pub mod image_props {
    use std::path::Path;

    pub use nf_core::desktop::ImageHeader;

    pub fn image_header(_path: &Path) -> Option<ImageHeader> {
        None
    }
}

pub mod media {
    use std::convert::Infallible;
    use std::ffi::c_void;
    use std::path::Path;

    /// No native player on Windows: [`NativePlayer::new`] gives none, so
    /// no value of this type exists.
    pub struct NativePlayer {
        never: Infallible,
    }

    impl NativePlayer {
        /// # Safety
        /// Nothing is done with `_view`.
        pub unsafe fn new(_view: *mut c_void) -> Option<NativePlayer> {
            None
        }

        pub fn current(&self) -> Option<&Path> {
            match self.never {}
        }

        pub fn load(&mut self, _path: &Path, _autoplay_muted: bool) {
            match self.never {}
        }

        pub fn unload(&mut self) {
            match self.never {}
        }

        pub fn pause(&self) {
            match self.never {}
        }

        pub fn set_frame(&mut self, _x: f64, _y: f64, _w: f64, _h: f64) {
            match self.never {}
        }

        pub fn set_visible(&mut self, _visible: bool) {
            match self.never {}
        }

        pub fn is_visible(&self) -> bool {
            match self.never {}
        }
    }
}

pub mod open_with {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    pub use nf_core::desktop::AppChoice;

    pub fn apps_for(_path: &Path, _looks_like_text: impl FnOnce() -> bool) -> Vec<AppChoice> {
        Vec::new()
    }

    pub fn open_with(_paths: &[PathBuf], _app: &Path) {}

    /// # Safety
    /// Nothing is done with `_view`.
    pub unsafe fn show_share_picker(_view: *mut c_void, _paths: &[PathBuf], _point: (f64, f64)) {}
}

pub mod pdf {
    use std::path::Path;

    pub use nf_core::desktop::{ImagePixels, PdfInfo};

    pub fn pdf_info(_path: &Path) -> Option<PdfInfo> {
        None
    }

    pub fn render_page(
        _path: &Path,
        _number: usize,
        _width_px: u32,
        _max_height_px: u32,
    ) -> Option<ImagePixels> {
        None
    }
}

pub mod quicklook {
    use std::ffi::c_void;
    use std::path::PathBuf;

    /// # Safety
    /// Nothing is done with `_view`.
    pub unsafe fn show(_view: *mut c_void, _paths: &[PathBuf]) {}

    pub fn update(_paths: &[PathBuf]) {}

    pub fn is_visible() -> bool {
        false
    }

    pub fn close() {}
}

pub mod services {
    use std::path::{Path, PathBuf};

    pub fn set_desktop_picture(_image: &Path) -> Result<(), String> {
        Err(super::not_on_windows())
    }

    pub fn app_for_bundle_id(_bundle_id: &str) -> Option<PathBuf> {
        None
    }

    /// Not macOS: no version.
    pub fn macos_major_version() -> Option<u32> {
        None
    }
}

pub mod synthetic {
    use std::ffi::c_void;

    /// # Safety
    /// Nothing is done with `_view`.
    pub unsafe fn click(_view: *mut c_void, _x: f64, _y: f64, _clicks: isize) {}
}

pub mod thumbnail {
    use std::path::Path;
    use std::time::Duration;

    pub use nf_core::desktop::ImagePixels;

    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(8);

    pub fn thumbnail(
        _path: &Path,
        _max_side_px: u32,
        _on_white: bool,
        _timeout: Duration,
    ) -> Option<ImagePixels> {
        None
    }
}

pub mod tools {
    use std::path::Path;

    /// No code signatures to read on Windows yet.
    pub fn codesign_details(_path: &Path) -> Option<(String, bool)> {
        None
    }

    pub fn media_metadata(_path: &Path, _attributes: &[&str]) -> String {
        String::new()
    }
}
