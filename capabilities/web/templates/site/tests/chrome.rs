//! The header's site mark (`[theme] site_mark`) and the split footer's chosen columns, separator,
//! swap and short credit (`[footer] start`, `end`, `separator`, `style`, `credit_short`), as a
//! whole site: drawn on every page, checked, and styled only when used.

use pigeon_site::{Options, build};
use pigeon_web::{ImageFacts, Repo};
use pigeon_web_blocks::chrome::EXTRA_CSS;

const HOME: &str = "[[block]]\ntype = \"prose\"\nmarkdown = \"Hello.\"\n";
const POST: &str = "+++\ntitle = \"Hi\"\ndate = \"2025-01-02\"\n+++\nHi.\n";

const FOOTER: &str = r#"
[footer]
layout = "split"
text = "© Person A"
alternate = "© Person A (Person B)"
powered_text = "Powered by"
powered_by = { label = "Brand", href = "https://brand.example.test" }
credit = "Icons by [Example](https://icons.example.test)"
"#;

/// A site: `theme` and `footer` in its `site.toml`, with a home page and one post.
fn repo(theme: &str, footer: &str) -> Repo {
    let mut r = Repo::default();
    r.files.insert(
        ".pigeon/site.toml".into(),
        format!(
            "template = \"site@1\"\ntitle = \"Example\"\nscripts = false\n\n[theme]\nsite_name = \"link\"\n{theme}\n{footer}\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/posts/:slug/\"\nfeed = true\n"
        ),
    );
    r.files.insert("content/index.toml".into(), HOME.into());
    r.files.insert("content/posts/hi.md".into(), POST.into());
    r.statics.insert("marks/site.png".into());
    r
}

fn options() -> Options {
    Options {
        canonical: Some("https://example.test".into()),
        ..Options::default()
    }
}

fn page(built: &pigeon_site::Built, path: &str) -> String {
    built.output.files[path].body.clone()
}

const PAGES: [&str; 3] = ["index.html", "posts/hi/index.html", "404.html"];

#[test]
fn the_site_mark_is_drawn_before_the_name_on_every_page() {
    let mut r = repo("site_mark = \"/marks/site.png\"\n", "");
    let built = build(&r, &options()).expect("it builds");
    let tile = "<span class=\"site-mark\" aria-hidden=\"true\"><img src=\"/marks/site.png\" alt=\"\"></span>";
    assert!(page(&built, "index.html").contains(&format!(
        "<a class=\"site-name link\" href=\"/\" aria-current=\"page\">{tile}Example</a>"
    )));
    for path in ["posts/hi/index.html", "404.html"] {
        let html = page(&built, path);
        assert!(
            html.contains(&format!(
                "<a class=\"site-name link\" href=\"/\">{tile}Example</a>"
            )),
            "{path}: {html}"
        );
    }
    assert!(page(&built, "assets/site.css").ends_with(EXTRA_CSS));
    // With the host's facts, the picture has its size.
    r.images.insert(
        "marks/site.png".into(),
        ImageFacts {
            width: 64,
            height: 64,
            gps: false,
        },
    );
    let built = build(&r, &options()).expect("it builds");
    assert!(page(&built, "index.html").contains(
        "<img src=\"/marks/site.png\" alt=\"\" width=\"64\" height=\"64\"></span>Example</a>"
    ));
}

#[test]
fn the_site_mark_must_be_a_static_file() {
    let mut r = repo("site_mark = \"/marks/site.png\"\n", "");
    r.statics.clear();
    let problems = build(&r, &options()).expect_err("it is refused");
    assert_eq!(problems.codes(), ["site.source"], "{problems}");
    assert!(
        problems
            .to_string()
            .contains("theme.site_mark /marks/site.png is not a file under static/"),
        "{problems}"
    );
    let problems = build(&repo("site_mark = \"marks/site.png\"\n", ""), &options())
        .expect_err("it is refused");
    assert!(problems.has("web.link"), "{problems}");
}

#[test]
fn the_footer_rows_joined_by_a_separator_on_every_page() {
    let footer = format!(
        "{FOOTER}style = \"swap\"\nstart = [\"line\", \"feeds\"]\nend = [\"powered\", \"credit\"]\nseparator = \"•\"\ncredit_short = \"Icons\"\n"
    );
    let built = build(&repo("", &footer), &options()).expect("it builds");
    let sep = "<span class=\"sep\" aria-hidden=\"true\">•</span>";
    for path in PAGES {
        let html = page(&built, path);
        assert!(
            html.contains(&format!(
                "<footer class=\"site-footer split rows inline\">\n<div class=\"footer-start\">\n<p class=\"footer-line swap\"><input type=\"checkbox\" id=\"footer-swap\" class=\"swap-box\"><label for=\"footer-swap\" class=\"copy\"><span class=\"t1\">© Person A</span><span class=\"t2\">© Person A (Person B)</span></label></p>{sep}<ul class=\"footer-feeds\"><li><a href=\"/posts/feed.xml\">posts (Atom)</a></li></ul>\n</div>\n<div class=\"footer-end\">\n<p class=\"footer-powered\">Powered by <a href=\"https://brand.example.test\" rel=\"noopener\">Brand</a></p>{sep}<p class=\"footer-credit swap\"><input type=\"checkbox\" id=\"footer-credit-swap\" class=\"swap-box\"><label for=\"footer-credit-swap\" class=\"copy\">Icons</label><span class=\"more\"> by <a href=\"https://icons.example.test\" rel=\"noopener\">Example</a></span></p>\n</div>\n</footer>\n"
            )),
            "{path}: {html}"
        );
        assert!(!html.contains("style=") && !html.contains("<script"));
    }
    assert!(page(&built, "assets/site.css").ends_with(EXTRA_CSS));
}

#[test]
fn bad_footer_rows_are_refused() {
    for (bad, why) in [
        (
            "start = [\"line\", \"clock\"]\n",
            "footer.start `clock` is not an item",
        ),
        (
            "end = [\"powered\", \"powered\"]\n",
            "footer.end lists `powered` again",
        ),
        (
            "end = [\"links\"]\n",
            "footer.end lists `links`, but there is no footer.links",
        ),
        (
            "credit_short = \"Logos\"\n",
            "footer.credit_short `Logos` must be the first words",
        ),
    ] {
        let problems =
            build(&repo("", &format!("{FOOTER}{bad}")), &options()).expect_err("it is refused");
        assert_eq!(problems.codes(), ["web.parse"], "{bad}");
        assert!(problems.to_string().contains(why), "{problems}");
    }
}

#[test]
fn unset_the_new_keys_change_nothing() {
    let built = build(&repo("", FOOTER), &options()).expect("it builds");
    let css = page(&built, "assets/site.css");
    assert!(!css.contains(".site-mark") && !css.contains(".site-footer.inline"));
    for path in PAGES {
        let html = page(&built, path);
        for needle in [
            "site-mark",
            " rows",
            "inline",
            "footer-swap",
            "footer-credit-swap",
            "sep",
        ] {
            assert!(!html.contains(needle), "{path} holds {needle}");
        }
        assert!(html.contains("<footer class=\"site-footer split\">\n<div class=\"footer-start\">\n<ul class=\"footer-feeds\">"), "{path}");
        assert!(html.contains("<p class=\"footer-credit\">Icons by <a href=\"https://icons.example.test\" rel=\"noopener\">Example</a></p>\n</div>\n</footer>"), "{path}");
    }
}
