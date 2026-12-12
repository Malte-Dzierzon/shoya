//! Relink tests: fixtures are a fake project volume plus loose shelf EPUBs.
//! `translated/` files carry sentinel bytes so any write there fails the suite.

use std::io::Write;
use std::path::{Path, PathBuf};

use zip::write::{SimpleFileOptions, ZipWriter};

use super::*;
use crate::workspace::Workspace;

fn unique_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "honya_relink_{tag}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Write a minimal spine-ordered EPUB; each `(name, body_html)` becomes one
/// spine doc, `toc` optionally names content targets for chapter starts.
fn write_epub(path: &Path, docs: &[(&str, &str)], toc: &[(&str, &str)]) {
    let f = std::fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(f);
    let mut file = |name: &str, data: &[u8]| {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    };
    file("mimetype", b"application/epub+zip");
    file(
        "META-INF/container.xml",
        b"<container><rootfiles>\
          <rootfile full-path=\"OEBPS/content.opf\"/>\
          </rootfiles></container>",
    );
    let mut manifest = String::new();
    let mut spine = String::new();
    for (i, (name, _)) in docs.iter().enumerate() {
        manifest.push_str(&format!(
            "<item id=\"d{i}\" href=\"Text/{name}\" media-type=\"application/xhtml+xml\"/>"
        ));
        spine.push_str(&format!("<itemref idref=\"d{i}\"/>"));
    }
    if !toc.is_empty() {
        manifest.push_str(
            "<item id=\"nav\" href=\"Text/nav.xhtml\" \
             media-type=\"application/xhtml+xml\" properties=\"nav\"/>",
        );
    }
    file(
        "OEBPS/content.opf",
        format!(
            "<?xml version=\"1.0\"?><package><metadata></metadata>\
             <manifest>{manifest}</manifest><spine>{spine}</spine></package>"
        )
        .as_bytes(),
    );
    if !toc.is_empty() {
        let mut items = String::new();
        for (href, label) in toc {
            // Nav hrefs resolve relative to the nav file itself.
            items.push_str(&format!("<li><a href=\"{href}\">{label}</a></li>"));
        }
        file(
            "OEBPS/Text/nav.xhtml",
            format!(
                "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body>\
                 <nav><ol>{items}</ol></nav></body></html>"
            )
            .as_bytes(),
        );
    }
    for (name, body) in docs {
        file(
            &format!("OEBPS/Text/{name}"),
            format!("<html><head><title>alt</title></head><body>{body}</body></html>").as_bytes(),
        );
    }
    zip.finish().unwrap();
}

struct Fixture {
    _dir: PathBuf,
    shelf: PathBuf,
    ws: Workspace,
}

impl Fixture {
    /// `raws`: `(chapter_no, raw_markdown)`; translated files get sentinel bytes.
    fn new(tag: &str, raws: &[(u32, &str)]) -> Self {
        let dir = unique_dir(tag);
        let project = dir.join("proj");
        let vol_dir = project.join("Vol_01");
        std::fs::create_dir_all(vol_dir.join("raw")).unwrap();
        std::fs::create_dir_all(vol_dir.join("translated")).unwrap();
        for (n, md) in raws {
            std::fs::write(vol_dir.join(format!("raw/ch_{n:03}.md")), md).unwrap();
            std::fs::write(
                vol_dir.join(format!("translated/ch_{n:03}.md")),
                format!("# T{n}\n\nsentinel {n}"),
            )
            .unwrap();
        }
        Self {
            ws: Workspace::new(project.clone(), 1),
            shelf: dir.clone(),
            _dir: dir,
        }
    }

    fn translated_snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let dir = self.ws.vol_dir.join("translated");
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        for p in names {
            out.push((p.clone(), std::fs::read(&p).unwrap()));
        }
        out
    }

    fn assert_translated_untouched(&self, before: &[(PathBuf, Vec<u8>)]) {
        assert_eq!(self.translated_snapshot(), before);
    }
}

#[test]
fn relink_populates_original_and_spine_map() {
    let fx = Fixture::new(
        "basic",
        &[
            (
                1,
                "# Kapitel eins\n\nErste Zeile mit Inhalt zum Vergleichen.",
            ),
            (
                2,
                "# Kapitel zwei\n\nZweite Zeile mit Inhalt zum Vergleichen.",
            ),
        ],
    );
    let src = fx.shelf.join("book.epub");
    write_epub(
        &src,
        &[
            (
                "c1.xhtml",
                "<h1>Kapitel eins</h1><p>Erste Zeile mit Inhalt.</p>",
            ),
            (
                "c2.xhtml",
                "<h1>Kapitel zwei</h1><p>Zweite Zeile mit Inhalt.</p>",
            ),
        ],
        &[],
    );
    let before = fx.translated_snapshot();
    match relink_volume(&fx.ws, &fx.shelf).unwrap() {
        RelinkOutcome::Relinked { source, chapters } => {
            assert_eq!(source, src);
            assert_eq!(chapters, 2);
        }
        other => panic!("expected relink, got {other:?}"),
    }
    assert_eq!(
        std::fs::read(fx.ws.vol_dir.join(ORIGINAL_EPUB)).unwrap(),
        std::fs::read(&src).unwrap()
    );
    let data = volume::load(&fx.ws);
    assert_eq!(
        data.chapter_spine.get("1").unwrap(),
        &vec!["OEBPS/Text/c1.xhtml".to_string()]
    );
    assert_eq!(
        data.chapter_spine.get("2").unwrap(),
        &vec!["OEBPS/Text/c2.xhtml".to_string()]
    );
    fx.assert_translated_untouched(&before);
}

#[test]
fn relink_maps_multi_spine_chapter_without_touching_anchors() {
    let fx = Fixture::new(
        "multi",
        &[(
            1,
            "# Kapitel eins\n\nErste Zeile mit Inhalt, fortgesetzt im naechsten Abschnitt.",
        )],
    );
    let src = fx.shelf.join("book.epub");
    write_epub(
        &src,
        &[
            (
                "c1.xhtml",
                "<h1>Kapitel eins</h1><p>Erste Zeile mit Inhalt.</p><p id=\"sec1\">anker</p>",
            ),
            // Untitled short continuation merges into chapter 1 at import…
            ("c2.xhtml", "<p>Fortsetzung.</p>"),
        ],
        &[("c1.xhtml", "Kapitel eins")],
    );
    let before = fx.translated_snapshot();
    match relink_volume(&fx.ws, &fx.shelf).unwrap() {
        RelinkOutcome::Relinked { chapters, .. } => assert_eq!(chapters, 1),
        other => panic!("expected relink, got {other:?}"),
    }
    let data = volume::load(&fx.ws);
    assert_eq!(
        data.chapter_spine.get("1").unwrap(),
        &vec![
            "OEBPS/Text/c1.xhtml".to_string(),
            "OEBPS/Text/c2.xhtml".to_string(),
        ]
    );
    fx.assert_translated_untouched(&before);
}

#[test]
fn relink_is_noop_when_already_linked() {
    let fx = Fixture::new("linked", &[(1, "# Eins\n\nText mit Inhalt.")]);
    std::fs::write(fx.ws.vol_dir.join(ORIGINAL_EPUB), b"orig").unwrap();
    write_epub(
        &fx.shelf.join("other.epub"),
        &[("c1.xhtml", "<p>x</p>")],
        &[],
    );
    let before = fx.translated_snapshot();
    assert!(matches!(
        relink_volume(&fx.ws, &fx.shelf).unwrap(),
        RelinkOutcome::AlreadyLinked
    ));
    assert_eq!(
        std::fs::read(fx.ws.vol_dir.join(ORIGINAL_EPUB)).unwrap(),
        b"orig"
    );
    fx.assert_translated_untouched(&before);
}

#[test]
fn relink_skips_non_matching_and_reports_none() {
    let fx = Fixture::new(
        "nomatch",
        &[
            (1, "# Eins\n\nText mit Inhalt."),
            (2, "# Zwei\n\nWeiterer Text mit Inhalt."),
        ],
    );
    // Three spine docs can never map onto two workspace chapters.
    write_epub(
        &fx.shelf.join("long.epub"),
        &[
            (
                "c1.xhtml",
                "<p>eins zwei drei vier fuenf sechs sieben acht.</p>",
            ),
            (
                "c2.xhtml",
                "<p>eins zwei drei vier fuenf sechs sieben acht.</p>",
            ),
            (
                "c3.xhtml",
                "<p>eins zwei drei vier fuenf sechs sieben acht.</p>",
            ),
        ],
        &[],
    );
    let before = fx.translated_snapshot();
    assert!(matches!(
        relink_volume(&fx.ws, &fx.shelf).unwrap(),
        RelinkOutcome::NoMatch
    ));
    assert!(!fx.ws.vol_dir.join(ORIGINAL_EPUB).exists());
    fx.assert_translated_untouched(&before);
}

#[test]
fn relink_refuses_ambiguous_candidates() {
    let fx = Fixture::new("amb", &[(1, "# Eins\n\nText mit Inhalt zum Abgleich.")]);
    let docs = [("c1.xhtml", "<p>Text mit Inhalt.</p>")];
    write_epub(&fx.shelf.join("a.epub"), &docs, &[]);
    write_epub(&fx.shelf.join("b.epub"), &docs, &[]);
    let before = fx.translated_snapshot();
    match relink_volume(&fx.ws, &fx.shelf).unwrap() {
        RelinkOutcome::Ambiguous { candidates } => assert_eq!(candidates.len(), 2),
        other => panic!("expected ambiguous, got {other:?}"),
    }
    assert!(!fx.ws.vol_dir.join(ORIGINAL_EPUB).exists());
    fx.assert_translated_untouched(&before);
}
