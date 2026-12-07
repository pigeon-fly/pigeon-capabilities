//! The site's links and backdrop as a whole site: `[theme] external_arrow`, `[[mark_links]]`,
//! the footer's `credit` and `powered_by`, and `[theme] backdrop` with its `backdrop_end`.

use pigeon_site::{Options, build};
use pigeon_web::Repo;

const ARROW: &str =
    "<span aria-hidden=\"true\"> ↗</span><span class=\"sr\"> (leaves the site)</span>";
const TILE: &str = "<span class=\"pfmark\" aria-hidden=\"true\"><img src=\"/marks/brand.webp\" alt=\"\" width=\"64\" height=\"64\"></span>";

const HOME: &str = r#"
[[block]]
type = "hero"
headline = "Hello."
lede = "See [the docs](https://example.test/docs), [Brand](https://brand.example.test) and [about](/about/)."

[[block]]
type = "posts"
collection = "posts"
title = "Posts"
"#;

const ABOUT: &str = r#"
[[block]]
type = "prose"
markdown = "About [Brand](https://brand.example.test/other)."
"#;

const POST: &str =
    "+++\ntitle = \"Hi\"\ndate = \"2025-01-02\"\n+++\nRead [more](https://example.test/more).\n";

/// A site: `extra` added to its `site.toml`, with a home page, an about page and one post.
fn repo(extra: &str) -> Repo {
    let mut r = Repo::default();
    r.files.insert(
        ".pigeon/site.toml".into(),
        format!(
            "template = \"site@1\"\ntitle = \"Example\"\nscripts = false\nnav = [{{ label = \"About\", href = \"/about/\" }}, {{ label = \"Brand\", href = \"https://brand.example.test\" }}, {{ label = \"Elsewhere\", href = \"https://example.test/x\" }}]\n{extra}\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/posts/:slug/\"\nfeed = true\n"
        ),
    );
    r.files.insert("content/index.toml".into(), HOME.into());
    r.files.insert("content/about.toml".into(), ABOUT.into());
    r.files.insert("content/posts/hi.md".into(), POST.into());
    r.statics.insert("marks/brand.webp".into());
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

const STYLED: &str = r#"
[[mark_links]]
href = "https://brand.example.test"
image = "/marks/brand.webp"

[theme]
external_arrow = true

[footer]
text = "Person A"
links = [{ label = "Source", href = "https://example.test/source" }, { label = "Feeds", href = "/posts/" }]
powered_by = { label = "Powered by Brand", href = "https://brand.example.test" }
credit = "Icons by [Example](https://icons.example.test), *thanks*."
"#;

#[test]
fn the_arrow_ends_only_links_that_leave_the_site() {
    let built = build(&repo(STYLED), &options()).expect("it builds");
    let home = page(&built, "index.html");
    // The nav.
    assert!(
        home.contains("<li><a href=\"/about/\">About</a></li>"),
        "{home}"
    );
    assert!(home.contains(&format!(
        "<li><a href=\"https://example.test/x\" rel=\"noopener\">Elsewhere{ARROW}</a></li>"
    )));
    // The hero's lede.
    assert!(home.contains(&format!(
        "<a href=\"https://example.test/docs\" rel=\"noopener\">the docs{ARROW}</a>"
    )));
    assert!(home.contains("<a href=\"/about/\">about</a>"));
    // The footer: its links, its powered-by link and its credit; the feeds as they were.
    assert!(home.contains(&format!(
        "<a href=\"https://example.test/source\" rel=\"noopener\">Source{ARROW}</a>"
    )));
    assert!(home.contains("<li><a href=\"/posts/\">Feeds</a></li>"));
    assert!(home.contains(&format!(
        "<p class=\"footer-credit\">Icons by <a href=\"https://icons.example.test\" rel=\"noopener\">Example{ARROW}</a>, thanks.</p>"
    )));
    assert!(home.contains(
        "<ul class=\"footer-feeds\"><li><a href=\"/posts/feed.xml\">posts (Atom)</a></li></ul>"
    ));
    // An entry's own Markdown, on its page but not in its feed.
    let post = page(&built, "posts/hi/index.html");
    assert!(post.contains(&format!(
        "<a href=\"https://example.test/more\" rel=\"noopener\">more{ARROW}</a>"
    )));
    assert!(!page(&built, "posts/feed.xml").contains("↗"));
    // Prose.
    let about = page(&built, "about/index.html");
    assert!(about.contains(&format!(
        "<a href=\"https://brand.example.test/other\" rel=\"noopener\">Brand{ARROW}</a>"
    )));
}

#[test]
fn the_mark_is_drawn_only_on_links_to_its_href() {
    let built = build(&repo(STYLED), &options()).expect("it builds");
    let home = page(&built, "index.html");
    // The nav, the lede and the powered-by link: three links to the mark link's href.
    assert_eq!(home.matches(TILE).count(), 3, "{home}");
    assert!(home.contains(&format!(
        "<li><a href=\"https://brand.example.test\" class=\"marked\" rel=\"noopener\">{TILE}Brand{ARROW}</a></li>"
    )));
    assert!(home.contains(&format!(
        "<p class=\"footer-powered\"><a href=\"https://brand.example.test\" class=\"marked\" rel=\"noopener\">{TILE}Powered by Brand{ARROW}</a></p>"
    )));
    // Another path on the same host is not the mark link's.
    let about = page(&built, "about/index.html");
    assert_eq!(about.matches(TILE).count(), 2, "{about}");
    assert!(!about.contains(&format!("{TILE}Brand</a>.")));
    // The swapping footer draws its powered-by link before its links, with the tile.
    let swap = STYLED.replace("[footer]", "[footer]\nstyle = \"swap\"");
    let built = build(&repo(&swap), &options()).expect("it builds");
    let home = page(&built, "index.html");
    assert!(home.contains(&format!(
        "<span class=\"copy\">Person A</span> <a class=\"ext marked\" href=\"https://brand.example.test\" rel=\"noopener\">{TILE}Powered by Brand{ARROW}</a> <a class=\"ext\" href=\"https://example.test/source\" rel=\"noopener\">Source{ARROW}</a>"
    )), "{home}");
}

#[test]
fn a_mark_link_needs_its_image() {
    let mut r = repo(STYLED);
    r.statics.clear();
    let problems = build(&r, &options()).expect_err("it is refused");
    assert!(
        problems.to_string().contains(
            "mark_links `https://brand.example.test`: image /marks/brand.webp is not a file under static/"
        ),
        "{problems}"
    );
    let bad = STYLED.replace(
        "href = \"https://brand.example.test\"\nimage",
        "href = \"javascript:1\"\nimage",
    );
    let problems = build(&repo(&bad), &options()).expect_err("it is refused");
    assert!(problems.has("web.link"), "{problems}");
}

#[test]
fn without_the_new_keys_nothing_is_drawn() {
    let built = build(&repo(""), &options()).expect("it builds");
    for (path, file) in &built.output.files {
        for needle in [
            "↗",
            "pfmark",
            "marked",
            "backdrop",
            "footer-credit",
            "footer-powered",
        ] {
            if path.ends_with(".css") {
                continue;
            }
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
    }
}

#[test]
fn the_backdrop_covers_every_page_without_an_end() {
    let built = build(&repo("[theme]\nbackdrop = \"dots\"\n"), &options()).expect("it builds");
    for path in [
        "index.html",
        "about/index.html",
        "posts/hi/index.html",
        "404.html",
    ] {
        let html = page(&built, path);
        assert!(
            html.contains("<body>\n<div class=\"backdrop backdrop-dots\">\n<a class=\"skip\""),
            "{path}: {html}"
        );
        assert!(
            html.ends_with("</footer>\n</div>\n</body>\n</html>\n"),
            "{path}"
        );
        assert!(!html.contains("backdrop-end"), "{path}");
    }
}

#[test]
fn the_backdrop_stops_above_its_end_block() {
    let built = build(
        &repo("[theme]\nbackdrop = \"dots\"\nbackdrop_end = \"posts\"\n"),
        &options(),
    )
    .expect("it builds");
    let home = page(&built, "index.html");
    assert!(home.contains("<div class=\"backdrop backdrop-dots\">"));
    let end = home
        .find("<div class=\"backdrop-end\">\n<section class=\"block posts\">")
        .expect("an end wrapping the posts");
    let hero = home.find("block hero").expect("the hero");
    assert!(hero < end, "{home}");
    // The wrapper holds the posts and every block after them: it closes at the end of main.
    let close = home
        .rfind("</section>\n</div>\n</main>")
        .expect("closed last");
    assert!(end < close, "{home}");
    // The collection's list page is wrapped whole.
    let list = page(&built, "posts/index.html");
    assert!(
        list.contains(
            "<main id=\"main\">\n<div class=\"backdrop-end\">\n<section class=\"block posts\">"
        ),
        "{list}"
    );
    assert!(list.contains("</section></div>\n</main>"), "{list}");
    // Pages without a posts block are plain.
    for path in ["about/index.html", "posts/hi/index.html", "404.html"] {
        assert!(!page(&built, path).contains("backdrop"), "{path}");
    }
    // An end that is no block type is refused.
    let problems = build(
        &repo("[theme]\nbackdrop = \"dots\"\nbackdrop_end = \"post\"\n"),
        &options(),
    )
    .expect_err("refused");
    assert!(
        problems
            .to_string()
            .contains("theme.backdrop_end `post` is not a block type"),
        "{problems}"
    );
}

#[test]
fn the_stylesheet_has_the_extension() {
    let built = build(&repo(""), &options()).expect("it builds");
    let css = page(&built, "assets/site.css");
    for rule in [
        ".pfmark { position: relative;",
        ".hero .pmark-cover img",
        ".backdrop-dots {",
        ".backdrop-end::before",
        "@media (max-width: 640px) { .hero h1 .l1 { white-space: normal; } }",
    ] {
        assert!(css.contains(rule), "site.css lacks {rule}");
    }
}

#[test]
fn the_backdrop_end_wraps_its_block_and_all_after_it() {
    let mut r = repo("[theme]\nbackdrop = \"dots\"\nbackdrop_end = \"posts\"\n");
    r.files.insert(
        "content/index.toml".into(),
        format!("{HOME}\n[[block]]\ntype = \"prose\"\nmarkdown = \"Last words.\"\n"),
    );
    let built = build(&r, &options()).expect("it builds");
    let home = page(&built, "index.html");
    let open = home
        .find("<div class=\"backdrop-end\">\n<section class=\"block posts\">")
        .expect("the wrapper opens at the posts");
    let last = home.find("Last words.").expect("the last block");
    let close = home[last..]
        .find("</div>\n</main>")
        .map(|at| at + last)
        .expect("the wrapper closes after the last block");
    assert!(open < last && last < close, "{home}");
    assert_eq!(home.matches("<div class=\"backdrop-end\">").count(), 1);
    let css = page(&built, "assets/site.css");
    assert!(css.contains(".hero-walks + .backdrop-end > .block:first-child"));
    assert!(!css.contains(".backdrop-end + .block"));
}

const LOOK: &str = r#"
[theme]
article = "centred"
site_name = "link"

[footer]
layout = "split"
text = "© Person A"
powered_text = "Powered by"
powered_by = { label = "Brand", href = "https://brand.example.test" }
credit = "Icons by [Example](https://icons.example.test)"
"#;

#[test]
fn the_look_options_draw_their_markup() {
    let built = build(&repo(LOOK), &options()).expect("it builds");
    // The article in the middle.
    let post = page(&built, "posts/hi/index.html");
    assert!(
        post.contains("<article class=\"block article centred\">"),
        "{post}"
    );
    // Two headers: the home page's name is current; elsewhere (the 404 too) it is a link.
    let home = page(&built, "index.html");
    assert!(
        home.contains("<a class=\"site-name link\" href=\"/\" aria-current=\"page\">Example</a>"),
        "{home}"
    );
    for path in ["about/index.html", "posts/hi/index.html", "404.html"] {
        let html = page(&built, path);
        assert!(
            html.contains("<a class=\"site-name link\" href=\"/\">Example</a>"),
            "{path}: {html}"
        );
    }
    // The split footer, on every page.
    for path in ["index.html", "posts/hi/index.html", "404.html"] {
        let html = page(&built, path);
        assert!(
            html.contains("<footer class=\"site-footer split\">\n<div class=\"footer-start\">\n<ul class=\"footer-feeds\"><li><a href=\"/posts/feed.xml\">posts (Atom)</a></li></ul>\n<p class=\"footer-line\">© Person A</p>\n</div>\n<div class=\"footer-end\">\n<p class=\"footer-powered\">Powered by <a href=\"https://brand.example.test\" rel=\"noopener\">Brand</a></p>\n<p class=\"footer-credit\">"),
            "{path}: {html}"
        );
    }
    let css = page(&built, "assets/site.css");
    for rule in [
        ".site-footer.split { display: grid;",
        ".footer-end { text-align: right; }",
        ".site-name.link:not([aria-current]) {",
        ".article.centred { max-width: var(--measure); margin-inline: auto; }",
    ] {
        assert!(css.contains(rule), "site.css lacks {rule}");
    }
}

#[test]
fn without_the_look_options_the_markup_is_as_before() {
    let built = build(&repo(""), &options()).expect("it builds");
    for (path, file) in &built.output.files {
        if !path.ends_with(".html") {
            continue;
        }
        for needle in [
            "centred",
            "aria-current=\"page\">Example",
            "site-name link",
            "split",
            "footer-start",
        ] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
        assert!(
            file.body
                .contains("<a class=\"site-name\" href=\"/\">Example</a>\n"),
            "{path}"
        );
    }
    assert!(page(&built, "posts/hi/index.html").contains("<article class=\"block article\">"));
}
