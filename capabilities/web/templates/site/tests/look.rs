//! The compact look, pictures, connected steps and the swapping footer, as a whole site: what
//! no page holds (a script, an inline style) and what the theme writes.

use pigeon_site::{Options, build};
use pigeon_web::Repo;

/// Whether `html` has an attribute such as ` onclick=`.
fn handler(html: &str) -> bool {
    html.match_indices(" on").any(|(at, _)| {
        let rest = &html[at + 3..];
        let name = rest.bytes().take_while(u8::is_ascii_lowercase).count();
        name > 0 && rest.as_bytes().get(name) == Some(&b'=')
    })
}

#[test]
fn a_scriptless_page_with_every_picture_has_no_script_and_no_inline_style() {
    let mut t: toml::Table = include_str!("../fixtures/tools/build-look.toml")
        .parse()
        .expect("TOML");
    let i = t
        .remove("input")
        .and_then(|i| i.as_table().cloned())
        .expect("input");
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let built = build(&repo, &options).expect("it builds");
    for (path, file) in &built.output.files {
        for needle in ["<script", "style=", "<style", "javascript:", ".js\""] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
        assert!(!handler(&file.body), "{path} holds an event handler");
    }
    let page = &built.output.files["index.html"].body;
    // No header bar, only the skip link.
    assert!(page.contains("class=\"skip\"") && !page.contains("site-header"));
    // Every picture drew.
    for class in [
        "class=\"s0card\"",
        "class=\"drop\"",
        "class=\"mchat\"",
        "class=\"mrep\"",
        "class=\"s-o\"",
        "class=\"find\"",
        "class=\"bar hot\"",
        "class=\"mny\"",
        "class=\"log\"",
        "class=\"vault\"",
        "class=\"x1\"",
    ] {
        assert!(page.contains(class), "no {class}");
    }
    assert!(page.contains("<div class=\"step0\"><span class=\"num\">0</span>"));
    assert!(page.contains("<ol class=\"steps3\">"));
    assert!(page.contains("<input type=\"checkbox\" id=\"footer-swap\" class=\"swap-box\">"));
    assert!(page.contains("example.test<span aria-hidden=\"true\"> ↗</span>"));
    let css = &built.output.files["assets/site.css"].body;
    for rule in [
        "--width: 1072px;",
        "--text-size: 13px;",
        "--leading: 1.5;",
        "--radius: 6px;",
        "--radius-sm: 3px;",
        "--section-space: 64px;",
        "--orange: #a9521d;",
    ] {
        assert!(css.contains(rule), "site.css lacks {rule}");
    }
}
