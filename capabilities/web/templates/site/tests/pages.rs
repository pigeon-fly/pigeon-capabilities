//! A collection's `meta_pages`: a page for each place and each name a public, listed entry
//! shows, listing those entries, and the meta block's links to them.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::problem::Location;
use pigeon_site::{Options, build};
use pigeon_web::Repo;
use pigeon_web::markdown::slugify;
use pigeon_web_blocks::timeline::{self, Item, Timeline, When};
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
meta = [\"tags\", \"place\", \"name\"]
meta_tracks = { place = \"places\", name = \"names\" }
meta_pages = { place = \"/places/:slug/\", name = \"/names/:slug/\" }
";

const HOME: &str = "[[block]]
type = \"timeline\"
style = \"chart\"
source = \"content/timeline.toml\"
collection = \"posts\"

[[block]]
type = \"posts\"
collection = \"posts\"
";

/// The hidden text of the redacted group: no built file may hold it.
const HIDDEN: &str = "Secretname";

/// Example City has two stints; Quiet Harbour and Nick C are shown only by private and unlisted
/// posts; the first group is redacted, with a slug, and Nick A is a span of both groups.
const TIMELINE: &str = "[flags]
AA = \"/flags/aa.png\"
BB = \"/flags/bb.png\"

[[track]]
id = \"places\"
label = \"Places\"
kind = \"spans\"
colour = \"grey\"

  [[track.span]]
  label = \"Example City\"
  country = \"AA\"
  from = \"2010-01\"
  to = \"2012-05\"

  [[track.span]]
  label = \"Example Town\"
  from = \"2012-05\"
  to = \"2014-01\"

  [[track.span]]
  label = \"Example City\"
  country = \"AA\"
  from = \"2014-01\"
  to = \"2016-01\"

  [[track.span]]
  label = \"Example Port\"
  country = \"BB\"
  from = \"2016-01\"
  to = \"2017-01\"

  [[track.span]]
  label = \"Quiet Harbour\"
  from = \"2017-01\"

[[track]]
id = \"names\"
label = \"Names\"
kind = \"groups\"
colour = \"accent\"
lane = \"merged\"
group_label = \"Legal name\"

  [[track.group]]
  label = \"Secretname Person\"
  redact = \"Secretname\"
  redacted_width = 6
  slug = \"person-a\"
  to = \"2014-01\"

    [[track.group.span]]
    label = \"Nick A\"
    from = \"2011-03\"
    to = \"2011-09\"

    [[track.group.span]]
    label = \"Nick B\"
    from = \"2012-06\"
    to = \"2013-02\"

  [[track.group]]
  label = \"Example Name\"
  from = \"2014-01\"

    [[track.group.span]]
    label = \"Nick A\"
    from = \"2014-06\"
    to = \"2015-01\"

    [[track.group.span]]
    label = \"Nick C\"
    from = \"2017-01\"
";

/// The line of the redacted group in [`TIMELINE`].
fn group_line() -> u32 {
    let at = TIMELINE
        .find("label = \"Secretname Person\"")
        .expect("the group");
    let line = TIMELINE[..at].matches('\n').count();
    // The group's table header is the line before its label.
    u32::try_from(line).expect("a line")
}

fn post(date: &str, title: &str, extra: &str) -> String {
    format!(
        "+++\ntitle = \"{title}\"\ndate = {date}\ntags = [\"field-notes\"]\n{extra}+++\n\nA line about {title}.\n"
    )
}

/// The public, listed posts: one every two months from 2010 to 2016, by slug, with their dates.
fn public_posts() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for year in 2010..=2016 {
        for month in (2..=12).step_by(2) {
            out.insert(
                format!("note-{year}-{month:02}"),
                format!("{year}-{month:02}-10"),
            );
        }
    }
    out
}

/// The private posts (each under its own private path) and the unlisted ones, with their dates.
const PRIVATE: &[(&str, &str)] = &[("private-a", "2011-04-20"), ("private-b", "2017-03-05")];
const UNLISTED: &[(&str, &str)] = &[("unlisted-a", "2012-07-20"), ("unlisted-b", "2017-05-05")];

fn repo() -> Repo {
    let mut r = Repo::default();
    r.files.insert(".pigeon/site.toml".into(), SITE.into());
    r.files.insert("content/index.toml".into(), HOME.into());
    r.files
        .insert("content/timeline.toml".into(), TIMELINE.into());
    r.statics.insert("flags/aa.png".into());
    r.statics.insert("flags/bb.png".into());
    for (slug, date) in public_posts() {
        r.files.insert(
            format!("content/posts/{date}-{slug}.md"),
            post(&date, &format!("Note {slug}"), ""),
        );
    }
    for (slug, date) in PRIVATE {
        r.files.insert(
            format!("content/posts/{date}-{slug}.md"),
            post(date, &format!("Members {slug}"), ""),
        );
    }
    for (slug, date) in UNLISTED {
        r.files.insert(
            format!("content/posts/{date}-{slug}.md"),
            post(date, &format!("Quiet {slug}"), "unlisted = true\n"),
        );
    }
    r
}

fn options() -> Options {
    Options {
        canonical: Some("https://example.test".into()),
        private: PRIVATE
            .iter()
            .map(|(slug, _)| SitePrivate {
                path: format!("/blog/posts/{slug}/"),
                allow: vec![Who::Members],
            })
            .collect(),
        ..Options::default()
    }
}

/// The month a date falls in: the chart's unit.
fn month(w: When) -> i64 {
    i64::from(w.year) * 12 + i64::from(w.month.unwrap_or(1)) - 1
}

fn holds(i: &Item, d: When) -> bool {
    i.from.is_none_or(|f| month(f) <= month(d)) && i.to.is_none_or(|t| month(d) < month(t))
}

/// The slug of the item a track shows on `date`, worked out here from the timeline: a group's
/// span before the group, the first in the file; the item's `slug`, else its label's.
fn expected_slug(t: &Timeline, track: &str, date: &str) -> Option<String> {
    let d = When::parse(date).expect("a date");
    let items: Vec<&Item> = t.items.iter().filter(|i| i.track == track).collect();
    let found = items
        .iter()
        .find_map(|i| i.children.iter().find(|c| holds(c, d)))
        .or_else(|| items.iter().copied().find(|i| holds(i, d)))?;
    Some(found.slug.clone().unwrap_or_else(|| slugify(&found.label)))
}

/// Every slug a track has, worked out here from the timeline.
fn every_slug(t: &Timeline, track: &str) -> BTreeSet<String> {
    t.items
        .iter()
        .filter(|i| i.track == track)
        .flat_map(|i| std::iter::once(i).chain(i.children.iter()))
        .map(|i| i.slug.clone().unwrap_or_else(|| slugify(&i.label)))
        .collect()
}

/// The posts a list page links, in order.
fn listed(html: &str) -> Vec<String> {
    let list = &html[html.find("<ol class=\"post-list\">").expect("a list")..];
    let list = &list[..list.find("</ol>").expect("its end")];
    list.split("href=\"/blog/posts/")
        .skip(1)
        .map(|s| s[..s.find('/').expect("a slug")].to_owned())
        .collect()
}

#[test]
fn every_value_a_public_post_shows_has_its_page_with_exactly_its_posts() {
    let built = build(&repo(), &options()).expect("it builds");
    let out = &built.output;
    let t = timeline::parse("content/timeline.toml", TIMELINE).expect("the timeline");
    let posts = public_posts();
    let mut pages = 0;
    for (track, dir) in [("places", "places"), ("names", "names")] {
        let slugs = every_slug(&t, track);
        assert!(slugs.len() >= 4, "{slugs:?}");
        for slug in slugs {
            // Newest first: the posts' dates sort as their slugs do, and the list is reversed.
            let mut expected: Vec<String> = posts
                .iter()
                .filter(|(_, date)| expected_slug(&t, track, date).as_deref() == Some(&slug))
                .map(|(s, _)| s.clone())
                .collect();
            expected.reverse();
            let file = format!("{dir}/{slug}/index.html");
            // A value only private posts show has a page in the private view alone.
            let privately = PRIVATE
                .iter()
                .any(|(_, date)| expected_slug(&t, track, date).as_deref() == Some(&slug));
            if expected.is_empty() {
                assert!(
                    !out.files.contains_key(&file),
                    "{file}: no public post shows it"
                );
                assert_eq!(out.private.contains_key(&file), privately, "{file}");
                continue;
            }
            pages += 1;
            let html = &out.files[&file].body;
            assert_eq!(listed(html), expected, "{file}");
            let url = format!("https://example.test/{dir}/{slug}/");
            assert!(out.files["sitemap.xml"].body.contains(&url), "{url}");
            assert!(
                out.files["search.json"]
                    .body
                    .contains(&format!("\"path\":\"/{dir}/{slug}/\"")),
                "{slug}"
            );
        }
    }
    // Example City (two stints), Example Town, Example Port; the redacted group, Nick A (in
    // both groups), Nick B and Example Name.
    assert_eq!(pages, 7);
    // Quiet Harbour and Nick C: only a private and an unlisted post show them, so their pages
    // are private, listing the private post alone.
    for file in ["places/quiet-harbour/index.html", "names/nick-c/index.html"] {
        let page = &out.private[file].body;
        assert_eq!(listed(page), ["private-b"], "{file}");
        assert!(page.contains("noindex"), "{file}");
    }
    // No feed for the pages.
    assert!(
        !out.files
            .keys()
            .any(|k| k.starts_with("places/") && !k.ends_with(".html") && !k.contains("/page."))
    );
}

#[test]
fn the_pages_headings_and_titles() {
    let out = build(&repo(), &options()).expect("it builds").output;
    let city = &out.files["places/example-city/index.html"].body;
    assert!(city.contains(
        "<section class=\"block posts\"><h2 class=\"meta-title\">Place <img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\">Example City</h2>\n<ol class=\"post-list\">"
    ), "{city}");
    assert!(
        city.contains("<title>Place Example City · Example</title>"),
        "{city}"
    );

    // The redacted group: its bar, "redacted" for screen readers; its title in plain words.
    let person = &out.files["names/person-a/index.html"].body;
    assert!(person.contains(
        "<h2 class=\"meta-title\">Name <span class=\"tl-redact tl-rw-6\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> Person</h2>"
    ), "{person}");
    assert!(
        person.contains("<title>Name (redacted) Person · Example</title>"),
        "{person}"
    );
    let rules: String = out
        .files
        .iter()
        .filter(|(p, _)| p.starts_with("names/person-a/page."))
        .map(|(_, f)| f.body.clone())
        .collect();
    assert!(
        rules.contains(".meta-title .tl-redact.tl-rw-6 { width: 6ch; }"),
        "{rules}"
    );
    assert!(
        out.files["search.json"]
            .body
            .contains("\"title\":\"Name (redacted) Person\"")
    );

    // The site's labels name the pages.
    let mut r = repo();
    r.files.insert(
        ".pigeon/site.toml".into(),
        format!(
            "{SITE}meta_layout = \"stacked\"\nmeta_labels = {{ place = \"Published from\", name = \"Published as\" }}\n"
        ),
    );
    let out = build(&r, &options()).expect("it builds").output;
    let town = &out.files["places/example-town/index.html"].body;
    assert!(
        town.contains("<h2 class=\"meta-title\">Published from Example Town</h2>"),
        "{town}"
    );
    assert!(town.contains("<title>Published from Example Town · Example</title>"));
    let nick = &out.files["names/nick-a/index.html"].body;
    assert!(
        nick.contains("<h2 class=\"meta-title\">Published as Nick A</h2>"),
        "{nick}"
    );
}

#[test]
fn private_and_unlisted_posts_are_on_no_page() {
    let out = build(&repo(), &options()).expect("it builds").output;
    for (path, file) in &out.files {
        for (slug, _) in PRIVATE {
            assert!(!file.body.contains(slug), "{path} names {slug}");
        }
        for (slug, _) in UNLISTED {
            let own = path == &format!("blog/posts/{slug}/index.html");
            assert!(own || !file.body.contains(slug), "{path} names {slug}");
        }
    }
    // A private post's page links only to pages built for it; here, the public ones it shares.
    let a = &out.private["blog/posts/private-a/index.html"].body;
    assert!(a.contains("<a href=\"/places/example-city/\">"), "{a}");
    assert!(a.contains("<a href=\"/names/nick-a/\">Nick A</a>"), "{a}");
    let b = &out.private["blog/posts/private-b/index.html"].body;
    assert!(
        b.contains("<a href=\"/places/quiet-harbour/\">Quiet Harbour</a>"),
        "{b}"
    );

    // An unlisted post's own meta block links its values' pages, which do not list it.
    let a = &out.files["blog/posts/unlisted-a/index.html"].body;
    assert!(
        a.contains("<a href=\"/places/example-town/\">Example Town</a>"),
        "{a}"
    );
    assert!(a.contains("<a href=\"/names/nick-b/\">Nick B</a>"), "{a}");
    let b = &out.files["blog/posts/unlisted-b/index.html"].body;
    assert!(b.contains("Nick C") && !b.contains("/names/nick-c/"), "{b}");
}

#[test]
fn every_meta_link_names_a_built_page_and_no_file_holds_hidden_text() {
    let out = build(&repo(), &options()).expect("it builds").output;
    let mut links = 0;
    for (path, file) in out.files.iter().chain(&out.private) {
        assert!(
            !file.body.to_lowercase().contains(&HIDDEN.to_lowercase()),
            "{path} holds hidden text"
        );
        for href in file
            .body
            .split("href=\"/")
            .skip(1)
            .map(|s| &s[..s.find('"').expect("an end")])
            .filter(|h| (h.starts_with("places/") || h.starts_with("names/")) && h.ends_with('/'))
        {
            links += 1;
            let target = format!("{href}index.html");
            if out.private.contains_key(path) {
                assert!(
                    out.files.contains_key(&target) || out.private.contains_key(&target),
                    "{path} links {href}"
                );
            } else {
                assert!(out.files.contains_key(&target), "{path} links {href}");
            }
        }
    }
    assert!(links > 80, "{links}");
    // Every public post links its place and its name.
    for slug in public_posts().keys() {
        let html = &out.files[&format!("blog/posts/{slug}/index.html")].body;
        assert!(html.contains("<a href=\"/places/"), "{slug}");
        assert!(html.contains("<a href=\"/names/"), "{slug}");
    }
}

#[test]
fn under_a_private_path_the_pages_are_private_and_list_private_posts() {
    let mut o = options();
    o.private.push(SitePrivate {
        path: "/names/".into(),
        allow: vec![Who::Members],
    });
    let out = build(&repo(), &o).expect("it builds").output;
    assert!(!out.files.keys().any(|k| k.starts_with("names/")));
    assert!(!out.files["sitemap.xml"].body.contains("/names/"));
    let nick = &out.private["names/nick-a/index.html"].body;
    assert!(
        nick.contains("private-a") && nick.contains("noindex"),
        "{nick}"
    );
    // Nick C: only a private post (and an unlisted one) show it, and its page is private.
    assert!(
        out.private["names/nick-c/index.html"]
            .body
            .contains("private-b")
    );
    // Public posts do not link into the private pages.
    let note = &out.files["blog/posts/note-2014-08/index.html"].body;
    assert!(
        !note.contains("/names/") && note.contains("<a href=\"/places/"),
        "{note}"
    );
}

#[test]
fn a_redacted_value_without_a_slug_is_refused_at_its_line() {
    let mut r = repo();
    r.files.insert(
        "content/timeline.toml".into(),
        TIMELINE.replace("  slug = \"person-a\"\n", ""),
    );
    let problems = build(&r, &options()).expect_err("refused");
    let p = problems
        .iter()
        .find(|p| p.code == "site.source")
        .unwrap_or_else(|| panic!("{problems}"));
    assert!(p.message.contains("is redacted and has no `slug`"), "{p:?}");
    assert!(!p.message.contains(HIDDEN), "{p:?}");
    assert_eq!(
        p.at,
        Some(Location::file("content/timeline.toml", group_line(), 0))
    );
    assert_eq!(
        problems.iter().filter(|p| p.code == "site.source").count(),
        1
    );

    // Without meta_pages for names, nothing needs the slug.
    let mut r2 = r.clone();
    r2.files.insert(
        ".pigeon/site.toml".into(),
        SITE.replace(", name = \"/names/:slug/\"", ""),
    );
    build(&r2, &options()).expect("it builds");
}

#[test]
fn a_value_with_no_slug_has_no_page_and_no_link() {
    let mut r = repo();
    r.files.insert(
        "content/timeline.toml".into(),
        TIMELINE.replace("label = \"Example Port\"", "label = \"--\""),
    );
    let built = build(&r, &options()).expect("it builds");
    assert!(
        built.notes.iter().any(|p| p.code == "site.skipped"
            && p.message.contains("place `--` has no page: it has no slug")),
        "{}",
        built.notes
    );
    let note = &built.output.files["blog/posts/note-2016-04/index.html"].body;
    assert!(note.contains("<dd><img class=\"tflag\" src=\"/flags/bb.png\" alt=\"\" width=\"18\" height=\"12\">--</dd>"), "{note}");
}

#[test]
fn a_page_on_a_tag_pages_path_clashes() {
    let mut r = repo();
    r.files.insert(
        ".pigeon/site.toml".into(),
        SITE.replace("/places/:slug/", "/blog/tags/:slug/"),
    );
    r.files.insert(
        "content/posts/2013-03-03-tagged.md".into(),
        "+++\ntitle = \"Tagged\"\ndate = 2013-03-03\ntags = [\"example-town\"]\n+++\nA line.\n"
            .into(),
    );
    let problems = build(&r, &options()).expect_err("refused");
    assert!(problems.has("site.clash"), "{problems}");
    assert!(
        problems
            .to_string()
            .contains("/blog/tags/example-town/index.html"),
        "{problems}"
    );
}

#[test]
fn without_meta_pages_the_values_stay_plain() {
    let mut r = repo();
    r.files.insert(
        ".pigeon/site.toml".into(),
        SITE.replace(
            "meta_pages = { place = \"/places/:slug/\", name = \"/names/:slug/\" }\n",
            "",
        ),
    );
    let out = build(&r, &options()).expect("it builds").output;
    assert!(
        !out.files
            .keys()
            .any(|k| k.starts_with("places/") || k.starts_with("names/"))
    );
    let note = &out.files["blog/posts/note-2012-08/index.html"].body;
    assert!(
        note.contains("<dd>Example Town</dd>") && !note.contains("/places/"),
        "{note}"
    );
    assert!(!out.files["assets/site.css"].body.contains(".meta-title"));
}
