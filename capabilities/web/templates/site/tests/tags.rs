//! A collection's tag pages and a `posts` block's `group`, `date_format` and `filter`.

use pigeon_site::{Options, build};
use pigeon_web::Repo;
use pigeon_web_routes::{SitePrivate, Who};

const SITE: &str = "template = \"site@1\"
title = \"Example\"
scripts = false

[collections.posts]
path = \"content/posts\"
permalink = \"/blog/posts/:slug/\"
feed = true
title = \"Posts\"
tag_pages = true
tag_permalink = \"/blog/tags/:tag/\"
";

const HOME: &str = "[[block]]
type = \"posts\"
collection = \"posts\"
title = \"Posts\"
group = \"year\"
date_format = \"YYYY Mon D\"
filter = \"tags\"
summaries = false
";

fn post(date: &str, title: &str, tags: &[&str]) -> String {
    let tags: Vec<String> = tags.iter().map(|t| format!("\"{t}\"")).collect();
    format!(
        "+++\ntitle = \"{title}\"\ndate = {date}\ntags = [{}]\n+++\n\nA line about {title}.\n",
        tags.join(", ")
    )
}

fn repo() -> Repo {
    let mut r = Repo::default();
    r.files.insert(".pigeon/site.toml".into(), SITE.into());
    r.files.insert("content/index.toml".into(), HOME.into());
    r.files.insert(
        "content/posts/2026-09-10-third.md".into(),
        post("2026-09-10", "Third note", &["field-notes"]),
    );
    r.files.insert(
        "content/posts/2025-02-01-second.md".into(),
        post(
            "2025-02-01",
            "Second note",
            &["field-notes", "press-and-interviews"],
        ),
    );
    r.files.insert(
        "content/posts/2025-01-02-first.md".into(),
        post("2025-01-02", "First note", &["press-and-interviews"]),
    );
    r
}

fn options() -> Options {
    Options {
        canonical: Some("https://example.test".into()),
        ..Options::default()
    }
}

#[test]
fn each_tag_gets_a_page_in_the_sitemap_and_not_in_the_feeds() {
    let built = build(&repo(), &options()).expect("it builds");
    let out = &built.output;
    for path in [
        "blog/tags/field-notes/index.html",
        "blog/tags/press-and-interviews/index.html",
    ] {
        assert!(out.files.contains_key(path), "{path}");
    }
    let sitemap = &out.files["sitemap.xml"].body;
    assert!(sitemap.contains("https://example.test/blog/tags/field-notes/"));
    assert!(sitemap.contains("https://example.test/blog/tags/press-and-interviews/"));
    for feed in ["blog/posts/feed.xml", "blog/posts/rss.xml"] {
        assert!(!out.files[feed].body.contains("/blog/tags/"), "{feed}");
    }
    assert!(!out.files.contains_key("blog/tags/field-notes/feed.xml"));

    let tag = &out.files["blog/tags/field-notes/index.html"].body;
    assert!(
        tag.contains("<title>Field Notes · Posts · Example</title>"),
        "{tag}"
    );
    assert!(tag.contains("<summary>Field Notes</summary>"));
    assert!(
        tag.contains("<a href=\"/blog/tags/field-notes/\" aria-current=\"page\">Field Notes</a>")
    );
    assert!(tag.contains("<li><a href=\"/blog/posts/\">All categories</a></li>"));
    assert!(tag.contains("Third note") && tag.contains("Second note"));
    assert!(!tag.contains("First note"), "only the tag's entries");
    // The tag page looks like the home page's block: by year, short dates first.
    assert!(tag.contains("<section class=\"pyear\"><h3>2026</h3>"));
    assert!(tag.contains(
        "<li class=\"prow\"><time datetime=\"2026-09-10\">2026 Sep 10</time> <a href=\"/blog/posts/third/\">Third note</a></li>"
    ));

    // The list page takes the same look, "All categories" current.
    let list = &out.files["blog/posts/index.html"].body;
    assert!(list.contains("<summary>All categories</summary>"));
    assert!(list.contains("<a href=\"/blog/posts/\" aria-current=\"page\">All categories</a>"));
    assert!(list.contains("<h3>2025</h3>"));

    // Without scripts, nothing runs: the menu is a details element.
    for (path, file) in &out.files {
        for needle in ["<script", "style=", "<select", ".js\""] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
    }
    let home = &out.files["index.html"].body;
    assert!(home.contains("<details class=\"tagmenu\">"));
    let years: Vec<usize> = ["<h3>2026</h3>", "<h3>2025</h3>"]
        .iter()
        .map(|h| home.find(h).expect(h))
        .collect();
    assert!(years[0] < years[1], "newest year first");
    assert!(home.find("Second note") < home.find("First note"));
}

#[test]
fn filter_needs_tag_pages() {
    let mut r = repo();
    let site = SITE
        .replace("tag_pages = true\n", "")
        .replace("tag_permalink = \"/blog/tags/:tag/\"\n", "");
    r.files.insert(".pigeon/site.toml".into(), site);
    let problems = build(&r, &options()).expect_err("refused");
    assert!(problems.has("site.page"), "{problems}");
    assert!(
        problems.to_string().contains("tag_pages = true"),
        "{problems}"
    );
}

#[test]
fn tag_permalinks_are_checked() {
    for (bad, why) in [
        (
            "tag_permalink = \"/blog/tags/:tag/\"\n",
            "without tag_pages",
        ),
        ("tag_pages = true\n", "needs a tag_permalink"),
        (
            "tag_pages = true\ntag_permalink = \"/blog/tags/\"\n",
            ":tag exactly once",
        ),
    ] {
        let mut r = repo();
        let site = SITE
            .replace("tag_pages = true\n", "")
            .replace("tag_permalink = \"/blog/tags/:tag/\"\n", "")
            + bad;
        r.files.insert(".pigeon/site.toml".into(), site);
        r.files.insert(
            "content/index.toml".into(),
            "[[block]]\ntype = \"prose\"\nmarkdown = \"Hi\"\n".into(),
        );
        let problems = build(&r, &options()).expect_err("refused");
        assert!(problems.has("web.permalink"), "{problems}");
        assert!(problems.to_string().contains(why), "{problems}");
    }
}

#[test]
fn a_tag_that_is_not_a_slug_is_refused() {
    let mut r = repo();
    r.files.insert(
        "content/posts/2024-05-05-odd.md".into(),
        post("2024-05-05", "Odd note", &["Not A Slug"]),
    );
    let problems = build(&r, &options()).expect_err("refused");
    assert!(problems.has("site.entry"), "{problems}");
}

#[test]
fn a_tag_page_clashes_like_any_page() {
    let mut r = repo();
    r.files.insert(
        "content/blog/tags/field-notes.toml".into(),
        "[[block]]\ntype = \"prose\"\nmarkdown = \"Mine\"\n".into(),
    );
    let problems = build(&r, &options()).expect_err("refused");
    assert!(problems.has("site.clash"), "{problems}");
    assert!(
        problems.to_string().contains("tag `field-notes`"),
        "{problems}"
    );
}

#[test]
fn a_tag_only_private_entries_use_has_no_public_page() {
    let mut r = repo();
    r.files.insert(
        "content/posts/2026-10-01-hidden.md".into(),
        post("2026-10-01", "Hidden note", &["members-only"]),
    );
    let mut o = options();
    o.private = vec![SitePrivate {
        path: "/blog/posts/hidden/".into(),
        allow: vec![Who::Members],
    }];
    let built = build(&r, &o).expect("it builds");
    let out = &built.output;
    assert!(!out.files.contains_key("blog/tags/members-only/index.html"));
    assert!(
        !out.private
            .contains_key("blog/tags/members-only/index.html")
    );
    for (path, file) in &out.files {
        assert!(!file.body.contains("members-only"), "{path}");
        assert!(!file.body.contains("Hidden note"), "{path}");
    }
    assert!(built.notes.has("site.skipped"));

    // Under a private path, tag pages are private and list private entries.
    o.private.push(SitePrivate {
        path: "/blog/tags/".into(),
        allow: vec![Who::Members],
    });
    let out = build(&r, &o).expect("it builds").output;
    let page = &out.private["blog/tags/members-only/index.html"].body;
    assert!(page.contains("Hidden note"));
    assert!(page.contains("noindex"));
    assert!(!out.files.contains_key("blog/tags/field-notes/index.html"));
    assert!(!out.files["sitemap.xml"].body.contains("/blog/tags/"));
}

#[test]
fn a_site_without_the_new_options_keeps_its_list() {
    let mut r = repo();
    let site = SITE
        .replace("tag_pages = true\n", "")
        .replace("tag_permalink = \"/blog/tags/:tag/\"\n", "");
    r.files.insert(".pigeon/site.toml".into(), site);
    r.files.insert(
        "content/index.toml".into(),
        "[[block]]\ntype = \"posts\"\ncollection = \"posts\"\n".into(),
    );
    let out = build(&r, &options()).expect("it builds").output;
    assert!(!out.files.keys().any(|k| k.starts_with("blog/tags/")));
    let list = &out.files["blog/posts/index.html"].body;
    assert!(list.contains(
        "<li><a href=\"/blog/posts/third/\">Third note</a> <time datetime=\"2026-09-10\">10 September 2026</time><p class=\"muted\">A line about Third note.</p></li>"
    ), "{list}");
    assert!(!list.contains("pyear") && !list.contains("prow") && !list.contains("tagmenu"));
}
