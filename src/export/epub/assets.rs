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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::book::{ExportBook, ExportChapter};

    fn book(images_dir: std::path::PathBuf) -> ExportBook {
        ExportBook {
            project_title: "T".to_string(),
            project_id: "t".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: String::new(),
            language: "de".to_string(),
            chapters: vec![ExportChapter {
                number: 1,
                title: "K1".to_string(),
                markdown: String::new(),
                spine_hrefs: Vec::new(),
            }],
            images_dir,
            images: Vec::new(),
            warnings: Vec::new(),
            needs_review_chapters: Vec::new(),
        }
    }

    #[test]
    fn asset_names_match_by_extension_case_insensitively() {
        for name in [
            "a.png", "b.JPG", "c.jpeg", "d.gif", "e.SVG", "f.webp", "g.css", "h.woff2", "i.ttf",
            "j.otf", "k.woff",
        ] {
            assert!(is_asset_name(name), "{name}");
        }
        for name in ["a.xhtml", "b.opf", "c.ncx", "d.txt", "e.pngx", "noext"] {
            assert!(!is_asset_name(name), "{name}");
        }
    }

    #[test]
    fn media_type_maps_images_with_png_default() {
        assert_eq!(media_type("a.jpg"), "image/jpeg");
        assert_eq!(media_type("a.JPEG"), "image/jpeg");
        assert_eq!(media_type("a.gif"), "image/gif");
        assert_eq!(media_type("a.webp"), "image/webp");
        assert_eq!(media_type("a.svg"), "image/svg+xml");
        assert_eq!(media_type("a.png"), "image/png");
        assert_eq!(media_type("a.unknown"), "image/png");
        assert_eq!(media_type("noext"), "image/png");
    }

    #[test]
    fn cover_name_falls_back_and_keeps_basename() {
        assert_eq!(
            cover_name(std::path::Path::new("/r/cover.jpg")),
            "cover.jpg"
        );
        assert_eq!(cover_name(std::path::Path::new("")), "cover.png");
    }

    #[test]
    fn find_cover_file_prefers_project_root_then_images() {
        let root = std::env::temp_dir().join(format!("shoya_cover_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let images = root.join("images");
        std::fs::create_dir_all(&images).unwrap();
        let b = book(images.clone());
        assert_eq!(find_cover_file(&b), None);
        std::fs::write(images.join("cover.png"), b"img").unwrap();
        assert_eq!(find_cover_file(&b), Some(images.join("cover.png")));
        std::fs::write(root.join("cover.jpg"), b"img").unwrap();
        assert_eq!(find_cover_file(&b), Some(root.join("cover.jpg")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
