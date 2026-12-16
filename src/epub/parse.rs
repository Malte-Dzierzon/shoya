//! EPUB parsing: import and text extraction, OPF/media/path handling,
//! spine segmentation into raw chapters, and TOC handling.

pub mod extract;
pub mod import;
pub mod media;
pub mod opf;
pub mod paths;
pub mod segment;
pub mod toc;
