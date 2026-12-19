//! image_refresh_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::app::flows::import_flow::{
    markdown_image_basenames, rewrite_markdown_image_links, volume_image_prefix,
};
use crate::app::*;
use crate::model::Volume;

#[test]
fn volume_image_prefix_matches_import_contract() {
    assert_eq!(volume_image_prefix(1), "vol1_");
    assert_eq!(volume_image_prefix(12), "vol12_");
}

#[test]
fn markdown_image_links_rewrite_by_position() {
    let md = "ก่อน ![ภาพ](../../images/old.png) กลาง ![x](../../images/old_2.jpg#frag) หลัง";
    let names = vec!["vol2_a.png".to_string(), "vol2_b.jpg".to_string()];

    let (out, rewrites) = rewrite_markdown_image_links(md, &names);

    assert_eq!(rewrites, 2);
    assert_eq!(
        out,
        "ก่อน ![ภาพ](../../images/vol2_a.png) กลาง ![x](../../images/vol2_b.jpg#frag) หลัง"
    );
}

#[test]
fn markdown_image_basenames_ignores_non_project_images() {
    let md = "![remote](https://example.com/images/image.png)\n![local](../../images/vol1_a.png)";

    assert_eq!(markdown_image_basenames(md), vec!["vol1_a.png"]);
}

#[test]
fn missing_source_file_opens_image_source_picker() {
    let base =
        std::env::temp_dir().join(format!("shoya_image_source_picker_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("Vol_01")).unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(EventTx(tx), AppConfig::default());
    let project = Project {
        id: "old-project".to_string(),
        dir: base.clone(),
        title: "Old Project".to_string(),
        translated_title: String::new(),
        target_language: crate::model::TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![Volume {
            number: 1,
            dir: base.join("Vol_01"),
            label: None,
            chapters: Vec::new(),
        }],
        models: None,
    };
    app.active = Some(ActiveProject {
        project,
        workspace: Workspace::new(base.clone(), 1),
        clients: None,
        models: ModelSet::default(),
        vol: 1,
    });

    app.refresh_volume_images(1);

    match app.overlay {
        Overlay::ImageSource(st) => assert_eq!(st.vol, 1),
        other => panic!("expected image source picker, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}
