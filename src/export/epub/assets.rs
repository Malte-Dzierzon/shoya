//! epub/assets — split from epub.rs.
use super::super::book::ExportBook;
use std::path::{Path, PathBuf};

/// True for archive entries that count as copied assets (images/fonts/css).
pub(crate) fn is_asset_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".css", ".ttf", ".otf", ".woff", ".woff2",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Look for a cover file in the project dir or images dir (Path B only).
pub(crate) fn find_cover_file(book: &ExportBook) -> Option<PathBuf> {
    let root = book.images_dir.parent()?;
    let candidates = [
        root.join("cover.png"),
        root.join("cover.jpg"),
        root.join("cover.jpeg"),
        root.join("Cover.png"),
        root.join("Cover.jpg"),
        book.images_dir.join("cover.png"),
        book.images_dir.join("cover.jpg"),
        book.images_dir.join("cover.jpeg"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

pub(crate) fn cover_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("cover.png")
        .to_string()
}

/// Media type for an image basename, by extension (defaults to PNG).
pub fn media_type(file: &str) -> &'static str {
    match file
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    }
}
