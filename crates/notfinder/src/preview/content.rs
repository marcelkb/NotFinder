//! What a preview shows, and building it off the main thread (spec 32 §3,
//! §4). [`build`] applies the rules of §3 in order.

use std::path::{Path, PathBuf};

use gpui::App;

use super::choose::{plan, wants_white_page, Plan};
use super::image::Picture;
use super::listings::ItemList;
use super::markdown::Block;
use super::media::MediaPreview;
use super::table::Table;
use super::text::TextPreview;

/// Longest side of Quick Look thumbnails used as previews.
pub const THUMBNAIL_PX: u32 = 1280;

/// A local PDF for the continuous view.
#[derive(Clone, Debug)]
pub struct PdfDoc {
    pub path: PathBuf,
    pub info: crate::platform::pdf::PdfInfo,
}

#[derive(Debug)]
pub enum PreviewContent {
    Image(Picture),
    Pdf(PdfDoc),
    Text(TextPreview),
    Markdown(Vec<Block>),
    Table(Table),
    Folder(ItemList),
    Archive(ItemList),
    Media(MediaPreview),
    NoPreview,
}

impl PreviewContent {
    /// Estimated memory for the cache budget.
    pub fn byte_size(&self) -> usize {
        match self {
            PreviewContent::Image(p) => p.byte_size(),
            PreviewContent::Text(t) => t.byte_size(),
            PreviewContent::Markdown(blocks) => super::markdown::byte_size(blocks),
            PreviewContent::Table(t) => t.byte_size(),
            PreviewContent::Folder(l) | PreviewContent::Archive(l) => l.byte_size(),
            PreviewContent::Media(m) => m.byte_size(),
            PreviewContent::Pdf(_) | PreviewContent::NoPreview => 256,
        }
    }

    /// Free GPU memory held by this content (when it leaves the cache).
    pub fn release(&self, cx: &mut App) {
        match self {
            PreviewContent::Image(p) => super::image::release(p.image.clone(), cx),
            PreviewContent::Media(m) => {
                if let Some(poster) = &m.poster {
                    super::image::release(poster.image.clone(), cx);
                }
            }
            _ => {}
        }
    }
}

/// Everything a background build needs.
#[derive(Clone, Debug)]
pub struct BuildRequest {
    /// A local path (remote files are downloaded first).
    pub path: PathBuf,
    pub name: String,
    /// "Preview page controls" (continuous PDF view).
    pub pdf_pages: bool,
    /// Dark highlighting palette.
    pub dark: bool,
    /// A downloaded copy of a remote file: only images and PDFs.
    pub remote: bool,
}

/// A Quick Look thumbnail as a picture.
pub fn thumbnail(path: &Path, name: &str, max_px: u32) -> Option<Picture> {
    crate::platform::thumbnail::thumbnail(
        path,
        max_px,
        wants_white_page(name),
        crate::platform::thumbnail::DEFAULT_TIMEOUT,
    )
    .and_then(Picture::from_pixels)
}

fn thumbnail_or_nothing(req: &BuildRequest) -> PreviewContent {
    thumbnail(&req.path, &req.name, THUMBNAIL_PX)
        .map(PreviewContent::Image)
        .unwrap_or(PreviewContent::NoPreview)
}

fn pdf_or_thumbnail(req: &BuildRequest) -> PreviewContent {
    match crate::platform::pdf::pdf_info(&req.path) {
        Some(info) => PreviewContent::Pdf(PdfDoc {
            path: req.path.clone(),
            info,
        }),
        None => thumbnail_or_nothing(req),
    }
}

/// Build the preview of `req.path`. Blocking (disk, Quick Look, tools).
pub fn build(req: &BuildRequest) -> PreviewContent {
    let Ok(meta) = std::fs::metadata(&req.path) else {
        return PreviewContent::NoPreview;
    };
    let is_dir = meta.is_dir();
    let is_package = is_dir
        && nf_core::entry::extension_of(&req.name)
            .is_some_and(|e| nf_core::kind::is_package_extension(&e));
    let plan = plan(&req.name, is_dir, is_package, req.pdf_pages);
    if req.remote {
        return match plan {
            Plan::Pdf => pdf_or_thumbnail(req),
            _ => thumbnail_or_nothing(req),
        };
    }
    let as_text = || super::text::read_text(&req.path);
    match plan {
        Plan::Folder => super::listings::folder(&req.path)
            .map(PreviewContent::Folder)
            .unwrap_or(PreviewContent::NoPreview),
        Plan::Package => match thumbnail(&req.path, &req.name, THUMBNAIL_PX) {
            Some(picture) => PreviewContent::Image(picture),
            None => super::listings::folder(&req.path)
                .map(PreviewContent::Folder)
                .unwrap_or(PreviewContent::NoPreview),
        },
        Plan::Archive(kind) => PreviewContent::Archive(super::listings::archive(&req.path, kind)),
        Plan::Media { video, playable } => {
            PreviewContent::Media(super::media::build(&req.path, &req.name, video, playable))
        }
        Plan::Markdown => match as_text() {
            Some((text, _)) => PreviewContent::Markdown(super::markdown::parse(&text)),
            None => thumbnail_or_nothing(req),
        },
        Plan::Table(sep) => match as_text() {
            Some((text, more)) => {
                PreviewContent::Table(super::table::parse(&text, sep as char, more))
            }
            None => thumbnail_or_nothing(req),
        },
        Plan::Pdf => pdf_or_thumbnail(req),
        Plan::Thumbnail => thumbnail_or_nothing(req),
        Plan::TextOrThumbnail => match as_text() {
            Some((text, more)) => {
                PreviewContent::Text(super::text::build(&req.name, &text, more, req.dark))
            }
            None => thumbnail_or_nothing(req),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &Path) -> BuildRequest {
        BuildRequest {
            path: path.to_path_buf(),
            name: nf_core::entry::display_name(path),
            pdf_pages: true,
            dark: true,
            remote: false,
        }
    }

    #[test]
    fn builds_by_type() {
        let dir = std::env::temp_dir().join(format!("nf-preview-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join("b.md"), "# Hi\n").unwrap();
        std::fs::write(dir.join("c.csv"), "a,b\n1,2\n").unwrap();
        std::fs::write(dir.join("d.bin"), [0u8, 1, 2, 3]).unwrap();
        assert!(
            matches!(build(&request(&dir.join("a.rs"))), PreviewContent::Text(t) if t.highlighted)
        );
        assert!(
            matches!(build(&request(&dir.join("b.md"))), PreviewContent::Markdown(b) if b.len() == 1)
        );
        assert!(
            matches!(build(&request(&dir.join("c.csv"))), PreviewContent::Table(t) if t.rows.len() == 2)
        );
        assert!(matches!(build(&request(&dir)), PreviewContent::Folder(l) if l.total == 5));
        assert!(matches!(
            build(&request(&dir.join("missing.txt"))),
            PreviewContent::NoPreview
        ));
        // A binary file falls through to Quick Look, which has nothing.
        assert!(matches!(
            build(&request(&dir.join("d.bin"))),
            PreviewContent::NoPreview | PreviewContent::Image(_)
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
