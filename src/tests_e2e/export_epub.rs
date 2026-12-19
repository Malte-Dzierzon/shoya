/// HiFi EPUB export roundtrip: a synthetic EPUB3 original (mimetype
/// Stored-first, container.xml, OPF with cover-image property, cover.xhtml +
/// cover bytes, Fonts/*.ttf, Styles/*.css carrying a `.diary` class,
/// nav.xhtml + toc.ncx, chapter1.xhtml with h2 / p.diary / img / blockquote)
/// through the real Path-A entry point, plus a +1-paragraph p-clone case and
/// a Path-B (no original.epub) validity check.
#[test]
fn hifi_epub_export_roundtrip() {
    use std::io::{Read as _, Write as _};

    use crate::export::book::{ExportBook, ExportChapter};

    fn slurp(za: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>, name: &str) -> Vec<u8> {
        let mut f = za
            .by_name(name)
            .unwrap_or_else(|_| panic!("missing entry {name}"));
        let mut v = Vec::new();
        f.read_to_end(&mut v).unwrap();
        v
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("shoya_hifi_epub_{}_{}", std::process::id(), stamp));
    let _ = std::fs::remove_dir_all(&root);
    let images_dir = root.join("images");
    std::fs::create_dir_all(&images_dir).unwrap();

    let cover_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0xC0, 0x01];
    let illus_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x11, 0x02];
    let font_ttf = b"FAKE-TTF-DATA-shoya-roundtrip".to_vec();
    let css = b".diary { font-style: italic; }\nbody { margin: 0; }\n".to_vec();

    let container_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let opf_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Original Novel</dc:title>
    <dc:language>en</dc:language>
    <meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="cover" href="Text/cover.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch1" href="Text/chapter1.xhtml" media-type="application/xhtml+xml"/>
    <item id="nav" href="Text/nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="css" href="Styles/style.css" media-type="text/css"/>
    <item id="font" href="Fonts/font.ttf" media-type="font/ttf"/>
    <item id="cover-img" href="Images/cover.png" media-type="image/png" properties="cover-image"/>
    <item id="illus" href="Images/illus.png" media-type="image/png"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="cover" linear="no"/>
    <itemref idref="ch1"/>
  </spine>
</package>"#;
    let cover_xhtml = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" lang="en" xml:lang="en">
<head><title>Cover</title></head>
<body><div><img src="../Images/cover.png" alt="Cover"/></div></body>
</html>"#;
    // Four text containers (h2, p.diary, blockquote, p); the illustration lives
    // in a div so no container replacement can touch the <img> tag.
    let chapter_xhtml = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" lang="en" xml:lang="en">
<head><title>Original Title</title><link rel="stylesheet" type="text/css" href="../Styles/style.css"/></head>
<body>
<h2>Original Title</h2>
<p class="diary">Original diary notes</p>
<div class="illus"><img src="../Images/illus.png" alt="Illustration"/></div>
<blockquote>Original quote</blockquote>
<p>Original trailing prose</p>
</body>
</html>"#;
    let nav_xhtml = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" lang="en" xml:lang="en">
<head><title>Nav</title></head>
<body><nav xmlns:epub="http://www.idpf.org/2007/ops" epub:type="toc"><ol><li><a href="chapter1.xhtml">Original Title</a></li><li><a href="cover.xhtml">Cover</a></li></ol></nav></body>
</html>"#;
    let ncx_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<docTitle><text>Original Novel</text></docTitle>
<navMap><navPoint id="ch1" playOrder="1"><navLabel><text>Original Title</text></navLabel><content src="Text/chapter1.xhtml"/></navPoint></navMap>
</ncx>"#;

    // Synthetic original.epub: mimetype first + Stored, everything else deflated.
    let vol = root.join("Vol_01");
    std::fs::create_dir_all(&vol).unwrap();
    {
        let f = std::fs::File::create(vol.join("original.epub")).unwrap();
        let mut zip = zip::ZipWriter::new(f);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        let mut add = |name: &str, data: &[u8]| {
            zip.start_file(name, deflated).unwrap();
            zip.write_all(data).unwrap();
        };
        add("META-INF/container.xml", container_xml.as_bytes());
        add("OEBPS/content.opf", opf_xml.as_bytes());
        add("OEBPS/Text/cover.xhtml", cover_xhtml.as_bytes());
        add("OEBPS/Text/chapter1.xhtml", chapter_xhtml.as_bytes());
        add("OEBPS/Text/nav.xhtml", nav_xhtml.as_bytes());
        add("OEBPS/toc.ncx", ncx_xml.as_bytes());
        add("OEBPS/Styles/style.css", &css);
        add("OEBPS/Fonts/font.ttf", &font_ttf);
        add("OEBPS/Images/cover.png", &cover_png);
        add("OEBPS/Images/illus.png", &illus_png);
        zip.finish().unwrap();
    }

    // Four markdown blocks onto four containers (equal-count main path).
    let de_md = "Kapitel Eins\n\nTagebuch & Geheimnis <verborgen> \u{E4}\u{F6}\u{FC}\u{DF} \u{2014} deutsche Fassung\n\nDeutsches Zitat \u{FC}ber Mut und Ehre\n\nWeiterer deutscher Absatz zum Abschluss";
    let book = ExportBook {
        project_title: "HiFi Roman".to_string(),
        project_id: "hifi".to_string(),
        volume_number: 1,
        volume_label: None,
        translated_synopsis: String::new(),
        language: "de".to_string(),
        chapters: vec![ExportChapter {
            number: 1,
            title: "Kapitel Eins".to_string(),
            markdown: de_md.to_string(),
            spine_hrefs: vec!["OEBPS/Text/chapter1.xhtml".to_string()],
        }],
        images_dir: images_dir.clone(),
        images: vec![],
        warnings: vec![],
        needs_review_chapters: vec![],
    };
    let out = root.join("out-a.epub");
    crate::export::epub::write_with_options(
        &book,
        &out,
        crate::export::epub::EpubOptions::default(),
    )
    .unwrap();

    let bytes = std::fs::read(&out).unwrap();
    let mut za = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(za.name_for_index(0).unwrap(), "mimetype");
    assert_eq!(
        za.by_index(0).unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    assert_eq!(slurp(&mut za, "OEBPS/Images/cover.png"), cover_png);
    assert_eq!(slurp(&mut za, "OEBPS/Images/illus.png"), illus_png);
    assert_eq!(slurp(&mut za, "OEBPS/Fonts/font.ttf"), font_ttf);
    assert_eq!(slurp(&mut za, "OEBPS/Styles/style.css"), css);
    assert_eq!(
        String::from_utf8(slurp(&mut za, "OEBPS/Text/cover.xhtml")).unwrap(),
        cover_xhtml
    );

    let ch = String::from_utf8(slurp(&mut za, "OEBPS/Text/chapter1.xhtml")).unwrap();
    let doc = roxmltree::Document::parse(&ch).expect("patched chapter parses");
    assert!(ch.contains("class=\"diary\""), "{ch}");
    assert!(ch.contains("<img"), "{ch}");
    assert!(ch.contains("Kapitel Eins"), "{ch}");
    assert!(ch.contains("lang=\"de\""), "{ch}");
    assert!(
        doc.descendants().any(|n| n.text().is_some_and(|t| t
            == "Tagebuch & Geheimnis <verborgen> \u{E4}\u{F6}\u{FC}\u{DF} \u{2014} deutsche Fassung")),
        "escaped & < > and Umlaute survive the XML roundtrip: {ch}"
    );
    assert!(!ch.contains("Original diary"), "{ch}");

    let opf = String::from_utf8(slurp(&mut za, "OEBPS/content.opf")).unwrap();
    assert!(opf.contains("<dc:language>de</dc:language>"), "{opf}");
    assert!(opf.contains("cover-image"), "{opf}");

    let nav = String::from_utf8(slurp(&mut za, "OEBPS/Text/nav.xhtml")).unwrap();
    assert!(nav.contains("Kapitel Eins"), "{nav}");
    assert!(nav.contains("href=\"chapter1.xhtml\""), "{nav}");
    assert!(nav.contains(">Cover<"), "{nav}");

    let ncx = String::from_utf8(slurp(&mut za, "OEBPS/toc.ncx")).unwrap();
    assert!(ncx.contains(">Kapitel Eins<"), "{ncx}");
    assert!(ncx.contains("src=\"Text/chapter1.xhtml\""), "{ncx}");

    // +1 paragraph: the surplus block is cloned onto a new <p>.
    let book2 = ExportBook {
        chapters: vec![ExportChapter {
            number: 1,
            title: "Kapitel Eins".to_string(),
            markdown: format!("{de_md}\n\nZus\u{E4}tzlicher deutscher Absatz"),
            spine_hrefs: vec!["OEBPS/Text/chapter1.xhtml".to_string()],
        }],
        ..book.clone()
    };
    let out2 = root.join("out-a2.epub");
    crate::export::epub::write_with_options(
        &book2,
        &out2,
        crate::export::epub::EpubOptions::default(),
    )
    .unwrap();
    let bytes2 = std::fs::read(&out2).unwrap();
    let mut za2 = zip::ZipArchive::new(std::io::Cursor::new(bytes2)).unwrap();
    let ch2 = String::from_utf8(slurp(&mut za2, "OEBPS/Text/chapter1.xhtml")).unwrap();
    roxmltree::Document::parse(&ch2).expect("cloned-p chapter parses");
    assert!(ch2.contains("Zus\u{E4}tzlicher deutscher Absatz"), "{ch2}");
    assert_eq!(ch2.matches("<p").count(), 3, "{ch2}");

    // Path B: no original.epub anywhere near the book still builds a valid EPUB.
    let root_b = root.join("proj-b");
    let images_b = root_b.join("images");
    std::fs::create_dir_all(&images_b).unwrap();
    let book_b = ExportBook {
        project_title: "HiFi Roman".to_string(),
        project_id: "hifi".to_string(),
        volume_number: 1,
        volume_label: None,
        translated_synopsis: String::new(),
        language: "de".to_string(),
        chapters: vec![ExportChapter {
            number: 1,
            title: "Kapitel Eins".to_string(),
            markdown: "Deutscher Absatz \u{E4}\u{F6}\u{FC}\u{DF} & <Test>".to_string(),
            spine_hrefs: vec![],
        }],
        images_dir: images_b,
        images: vec![],
        warnings: vec![],
        needs_review_chapters: vec![],
    };
    assert!(!root_b.join("Vol_01").join("original.epub").is_file());
    let out_b = root_b.join("out-b.epub");
    crate::export::epub::write_with_options(
        &book_b,
        &out_b,
        crate::export::epub::EpubOptions::default(),
    )
    .unwrap();
    let bytes_b = std::fs::read(&out_b).unwrap();
    let mut za_b = zip::ZipArchive::new(std::io::Cursor::new(bytes_b)).unwrap();
    assert_eq!(za_b.name_for_index(0).unwrap(), "mimetype");
    assert_eq!(
        za_b.by_index(0).unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    let mut found = false;
    for i in 0..za_b.len() {
        let name = za_b.name_for_index(i).unwrap().to_string();
        if name.ends_with(".xhtml") {
            let text = String::from_utf8(slurp(&mut za_b, &name)).unwrap();
            if text.contains("Deutscher Absatz") {
                // Path-B template carries a static `<!DOCTYPE html>` line which
                // roxmltree rejects outright (DtdDetected, no opt-out); strip
                // that one static line so the parse asserts the body, not the shell.
                let body = text.replacen("<!DOCTYPE html>", "", 1);
                roxmltree::Document::parse(&body).expect("path-B chapter parses");
                assert!(text.contains("lang=\"de\""), "{text}");
                found = true;
            }
        }
    }
    assert!(found, "path-B output carries the translated chapter");
    let opf_b = String::from_utf8(slurp(&mut za_b, "OEBPS/content.opf")).unwrap();
    assert!(opf_b.contains("<dc:language>de</dc:language>"), "{opf_b}");

    let _ = std::fs::remove_dir_all(&root);
}
