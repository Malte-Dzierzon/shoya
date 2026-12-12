//! img_src_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::app::flows::import_flow::collect_img_srcs;

#[test]
fn collects_html_img_and_svg_image() {
    let html = r#"<p><img src="a.png"/></p>
        <svg xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="cover.png"/></svg>
        <svg><image href="bare.png"/></svg>"#;
    let srcs = collect_img_srcs(html);
    assert!(srcs.contains(&"a.png".to_string()), "html img: {srcs:?}");
    assert!(
        srcs.contains(&"cover.png".to_string()),
        "svg xlink:href: {srcs:?}"
    );
    assert!(
        srcs.contains(&"bare.png".to_string()),
        "svg bare href: {srcs:?}"
    );
}
