//! The site as a whole: what tool fixtures cannot say, such as what no public file holds.

use pigeon_site::{Options, build};
use pigeon_web::Repo;

/// A tool fixture's input.
fn input(text: &str) -> toml::Table {
    let mut t: toml::Table = text.parse().expect("TOML");
    t.remove("input")
        .and_then(|i| i.as_table().cloned())
        .expect("an input")
}

fn home() -> (Repo, Options) {
    let i = input(include_str!("../fixtures/tools/build-home.toml"));
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    (repo, options)
}

#[test]
fn a_private_post_and_page_are_in_no_public_file() {
    let (repo, options) = home();
    let built = build(&repo, &options).expect("it builds");
    let out = built.output;
    assert!(
        out.private
            .contains_key("blog/posts/secret-plans/index.html")
    );
    assert!(out.private.contains_key("abc/index.html"));
    assert!(!out.files.contains_key("blog/posts/secret-plans/index.html"));
    assert!(!out.files.contains_key("abc/index.html"));
    for (path, file) in &out.files {
        for needle in [
            "secret-plans",
            "Quiet harbour",
            "Only members read this",
            "/abc/",
            "The plans",
        ] {
            assert!(
                !file.body.contains(needle),
                "the public file {path} holds `{needle}`"
            );
        }
    }
    // The feeds, the sitemap and the search index name the public post.
    for f in [
        "blog/posts/feed.xml",
        "blog/posts/rss.xml",
        "sitemap.xml",
        "search.json",
    ] {
        assert!(out.files[f].body.contains("/blog/posts/hello/"), "{f}");
    }
    // The draft is nowhere.
    assert!(
        out.files
            .values()
            .chain(out.private.values())
            .all(|f| !f.body.contains("Not yet"))
    );
}

#[test]
fn a_private_posts_chart_and_gallery_reach_no_public_file() {
    let (mut repo, options) = home();
    let fences = r#"```chart
title = "Harbour tides"
kind = "dots"
x = "hour"
y = "metres"
caption = "Tide gauge, placeholder values"
source = "charts/tides.csv"
```

```gallery
caption = "The boat shed at night."

[[photo]]
src = "/img/shed.jpg"
alt = "A shed by the water"
focus = "20% 80%"
```
"#;
    repo.files.insert(
        "content/blog/posts/2025-03-04-secret-plans.md".into(),
        format!("+++\ntitle = \"Quiet harbour\"\ndate = 2025-03-04\n+++\nOnly members read this.\n\n{fences}"),
    );
    repo.files.insert(
        "content/charts/tides.csv".into(),
        "hour,metres\n0,1.25\n6,3.75\n12,1.5\n".into(),
    );
    // A draft's fences are drawn nowhere.
    repo.files.insert(
        "content/blog/posts/2025-05-06-draft.md".into(),
        format!(
            "+++\ntitle = \"Not yet\"\ndate = 2025-05-06\ndraft = true\n+++\n{}",
            fences.replace("Harbour tides", "Draft tides")
        ),
    );
    repo.statics.insert("img/shed.jpg".into());
    let out = build(&repo, &options).expect("it builds").output;
    let private = &out.private["blog/posts/secret-plans/index.html"].body;
    assert!(private.contains("<figure class=\"chart\""), "{private}");
    assert!(
        private.contains("<figure class=\"gallery feature\""),
        "{private}"
    );
    // The private page's own rules are private too.
    let private_css: Vec<_> = out
        .private
        .keys()
        .filter(|k| k.starts_with("blog/posts/secret-plans/page.") && k.ends_with(".css"))
        .collect();
    assert_eq!(private_css.len(), 1, "{:?}", out.private.keys());
    assert!(
        out.files.keys().all(|k| !k.contains("/page.")),
        "no public page has rules of its own here: {:?}",
        out.files.keys()
    );
    for (path, file) in &out.files {
        for needle in [
            "Harbour tides",
            "Tide gauge",
            "3.75",
            "/img/shed.jpg",
            "The boat shed",
            "ch0-",
            "gf1-",
            "Draft tides",
        ] {
            assert!(
                !file.body.contains(needle),
                "the public file {path} holds `{needle}`"
            );
        }
    }
    assert!(
        out.files
            .values()
            .chain(out.private.values())
            .all(|f| !f.body.contains("Draft tides")),
        "a draft's chart is nowhere"
    );
    // The CSV a fence reads is no page, public or private.
    assert!(
        out.files
            .keys()
            .chain(out.private.keys())
            .all(|k| !k.contains("tides"))
    );
}

#[test]
fn private_pages_are_noindex_without_a_canonical_and_list_private_entries() {
    let (repo, options) = home();
    let out = build(&repo, &options).expect("it builds").output;
    let abc = &out.private["abc/index.html"].body;
    assert!(abc.contains("<meta name=\"robots\" content=\"noindex, nofollow\">"));
    assert!(!abc.contains("rel=\"canonical\""));
    assert!(abc.contains("The plans, for members and person-c only."));
    assert!(
        abc.contains("/blog/posts/secret-plans/"),
        "a private page lists private posts"
    );
    let home = &out.files["index.html"].body;
    assert!(home.contains("<link rel=\"canonical\" href=\"https://example.test/\">"));
    assert!(home.contains("/blog/posts/hello/"));
    assert!(!home.contains("<script"), "the hero types in CSS");
    assert!(home.contains("<link rel=\"stylesheet\" href=\"/page.09f4a18c.css\">"));
    let hello = &out.files["blog/posts/hello/index.html"].body;
    assert!(
        hello.contains("<link rel=\"canonical\" href=\"https://example.test/blog/posts/hello/\">")
    );
    assert!(hello.contains("<link rel=\"alternate\" type=\"application/atom+xml\""));
    // The alias sends visitors on, and is not indexed.
    let alias = &out.files["posts/hello/index.html"].body;
    assert!(alias.contains("href=\"/blog/posts/hello/\""));
    assert!(alias.contains("noindex"));
    assert!(out.digest.starts_with("v1:"));
}

#[test]
fn a_site_mounted_below_the_root_links_under_its_mount() {
    let (repo, mut options) = home();
    options.canonical = Some("https://example.test/notes".into());
    let out = build(&repo, &options).expect("it builds").output;
    let home = &out.files["index.html"].body;
    assert!(home.contains("href=\"/notes/blog/posts/hello/\""), "{home}");
    assert!(home.contains("href=\"/notes/assets/site.css\""));
    assert!(home.contains("<link rel=\"canonical\" href=\"https://example.test/notes/\">"));
}

#[test]
fn a_whole_private_site_has_no_public_pages() {
    let (repo, mut options) = home();
    options.private = vec![pigeon_web_routes::SitePrivate {
        path: "/".into(),
        allow: vec![pigeon_web_routes::Who::Members],
    }];
    let out = build(&repo, &options).expect("it builds").output;
    let pages: Vec<&String> = out.files.keys().filter(|p| p.ends_with(".html")).collect();
    assert_eq!(pages, ["404.html"]);
    assert!(!out.files.contains_key("blog/posts/feed.xml"));
    assert!(!out.files["sitemap.xml"].body.contains("<url>"));
}

#[test]
fn a_public_link_into_a_private_path_is_a_warning() {
    let (mut repo, options) = home();
    let toml = repo.files.get_mut(".pigeon/site.toml").expect("site.toml");
    *toml = toml.replace(
        "nav = [{ label = \"Blog\", href = \"/blog/posts/\" }",
        "nav = [{ label = \"Members\", href = \"/abc/\" }, { label = \"Blog\", href = \"/blog/posts/\" }",
    );
    let built = build(&repo, &options).expect("it builds: the link is kept");
    assert!(built.notes.has("site.private_link"), "{}", built.notes);
    assert!(!built.notes.has_errors());
}

#[test]
fn a_site_without_scripts_has_no_script_and_no_inline_style() {
    let i = input(include_str!("../fixtures/tools/build-scriptless.toml"));
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let built = build(&repo, &options).expect("it builds");
    for (path, file) in &built.output.files {
        for needle in ["<script", "style=", "<style", "javascript:", ".js\""] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
    }
    assert!(!built.output.files.keys().any(|k| k.ends_with(".js")));
    let page = &built.output.files["index.html"].body;
    assert!(page.contains("<link rel=\"stylesheet\" href=\"/page.6fae1372.css\">"));
    assert!(page.contains(
        "<link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/favicon-32.png\">"
    ));
    assert!(page.contains("<p class=\"label\">Familiar</p>"));
    // A new commit draws the same CSS here (nothing is shuffled yet), so the same file.
    let other = Options {
        commit: "def5678".into(),
        ..options
    };
    let again = build(&repo, &other).expect("it builds");
    assert!(again.output.files.contains_key("page.6fae1372.css"));
}

#[test]
fn fly_sections_hold_no_script_and_no_inline_style() {
    let i = input(include_str!("../fixtures/tools/build-sections.toml"));
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let built = build(&repo, &options).expect("it builds");
    for (path, file) in &built.output.files {
        for needle in [
            "<script",
            "style=",
            "<style",
            "javascript:",
            " onclick=",
            " onload=",
            " onerror=",
            ".js\"",
        ] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
    }
    assert!(!built.output.files.keys().any(|k| k.ends_with(".js")));
    let page = &built.output.files["index.html"].body;
    for class in [
        "block quotes",
        "block columns columns-wide-right",
        "block steps steps-list",
        "block events",
        "block checklist",
        "block columns columns-halves",
        "block story",
        "block closing",
    ] {
        assert!(
            page.contains(&format!("<section class=\"{class}\">")),
            "{class}"
        );
    }
    assert!(page.contains("<img class=\"story-photo\" src=\"/story/photo.webp\""));
    assert!(page.contains("href=\"mailto:user@example.test?subject=Learn%20more\""));
}

#[test]
fn a_block_in_columns_reads_its_source() {
    let i = input(include_str!("../fixtures/tools/build-sections.toml"));
    let mut repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let page = "[[block]]\ntype = \"columns\"\n\n[[block.blocks]]\ntype = \"prose\"\nlabel = \"About\"\nsource = \"content/about.md\"\n\n[[block.blocks]]\ntype = \"prose\"\nmarkdown = \"Two\"\n";
    repo.files.insert("content/index.toml".into(), page.into());
    repo.files
        .insert("content/about.md".into(), "Read from a file.\n".into());
    let built = build(&repo, &options).expect("it builds");
    let html = &built.output.files["index.html"].body;
    assert!(html.contains("<p>Read from a file.</p>"), "{html}");
    assert!(
        html.contains(">About</p>"),
        "a block that reads a source keeps its label"
    );
    assert!(!built.output.files.contains_key("about/index.html"));
    repo.files.remove("content/about.md");
    let missing = build(&repo, &options).expect_err("a missing source is refused");
    assert!(missing.has("site.source"), "{missing}");
    let unsafe_link = "[[block]]\ntype = \"columns\"\n\n[[block.blocks]]\ntype = \"prose\"\nmarkdown = \"[x](javascript:alert(1))\"\n\n[[block.blocks]]\ntype = \"prose\"\nmarkdown = \"Two\"\n";
    repo.files
        .insert("content/index.toml".into(), unsafe_link.into());
    let refused = build(&repo, &options).expect_err("an unsafe link in a column is refused");
    assert!(refused.has("web.blocks.link"), "{refused}");
}

#[test]
fn an_icon_must_be_a_static_file() {
    let i = input(include_str!("../fixtures/tools/build-scriptless.toml"));
    let mut repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    repo.statics.remove("favicon-32.png");
    let problems = build(&repo, &options).expect_err("it is refused");
    assert!(
        problems
            .to_string()
            .contains("icons.favicon /favicon-32.png is not a file under static/"),
        "{problems}"
    );
}

#[test]
fn fly_s_hero_without_scripts_has_no_script_and_no_inline_style() {
    let i = input(include_str!("../fixtures/tools/build-fly-hero.toml"));
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let built = build(&repo, &options).expect("it builds");
    for (path, file) in &built.output.files {
        for needle in ["<script", "style=", "<style", "javascript:", " on", ".js\""] {
            let hit = match needle {
                // An event handler: ` on` then letters then `=` inside a tag.
                " on" => {
                    path.ends_with(".html")
                        && file.body.split('<').any(|tag| {
                            let tag = tag.split('>').next().unwrap_or_default();
                            tag.split_whitespace().skip(1).any(|a| {
                                a.starts_with("on")
                                    && a.split('=').next().is_some_and(|n| n.len() > 2)
                            })
                        })
                }
                n => file.body.contains(n),
            };
            assert!(!hit, "{path} holds {needle}");
        }
    }
    let page = &built.output.files["index.html"].body;
    assert!(page.contains("<svg class=\"pin walks0\""));
    assert!(page.contains("<animateMotion "));
    assert!(
        page.contains("<span class=\"wm\">example<span class=\"wm-accent\">.test</span></span>")
    );
    assert!(page.contains("mailto:user@example.test?subject=Learn%20more"));
    let css = |b: &pigeon_site::Built| {
        b.output
            .files
            .iter()
            .find(|(k, _)| k.starts_with("page."))
            .map(|(k, f)| (k.clone(), f.body.clone()))
            .expect("the page's stylesheet")
    };
    let (name, rules) = css(&built);
    assert!(rules.contains(".walks0 .doubt,.walks0 .side{fill:var(--accent)}"));
    assert!(rules.contains("@keyframes ty0-3"));
    // Another commit draws other walks, from another seed, so another page.
    let other = Options {
        commit: "def5678".into(),
        ..options.clone()
    };
    let again = build(&repo, &other).expect("it builds");
    assert_ne!(again.output.files["index.html"].body, *page);
    // The same commit draws the same bytes.
    let same = build(&repo, &options).expect("it builds");
    assert_eq!(same.output.files["index.html"].body, *page);
    assert_eq!(css(&same).0, name);
}

#[test]
fn a_whole_compact_page_builds_without_script_or_inline_style() {
    let i = input(include_str!("../fixtures/tools/build-page.toml"));
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let built = build(
        &repo,
        &Options {
            canonical: Some("https://example.test".into()),
            private: Vec::new(),
            console: None,
            commit: "abc1234".into(),
        },
    )
    .expect("the site builds");
    for (path, file) in &built.output.files {
        for needle in ["<script", "style=", "<style", "javascript:", ".js\""] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
    }
    let page = &built.output.files["index.html"].body;
    for class in [
        "block hero hero-walks",
        "block quotes",
        "block columns columns-wide-right",
        "block events",
        "block checklist",
        "block steps connected",
        "block columns columns-halves",
        "block story",
        "block closing",
    ] {
        assert!(
            page.contains(&format!("<section class=\"{class}")),
            "{class}"
        );
    }
    assert!(page.contains("src=\"/mark/head.webp\""));
}

#[test]
fn a_timeline_chart_holds_no_script_no_inline_style_and_no_hidden_text() {
    let (mut repo, options) = home();
    let page = "[[block]]\ntype = \"timeline\"\nstyle = \"chart\"\ntitle = \"Timeline\"\nsource = \"content/timeline.toml\"\ncollection = \"posts\"\n";
    let file = r#"
[flags]
AA = "/flags/aa.png"

[[track]]
id = "names"
label = "Name"
kind = "groups"
colour = "accent"
lane = "merged"
group_label = "Given name"

  [[track.group]]
  label = "Person Hidden A"
  redact = "Hidden"
  from = "2020-01"

    [[track.group.span]]
    label = "Person A"
    from = "2023-01"

  [[track.group]]
  label = "B"
  redacted_width = 6
  from = "2010-01"
  to = "2020-01"

[[track]]
id = "places"
label = "Places"
kind = "spans"
colour = "grey"

  [[track.span]]
  label = "Town Secret D"
  redact = "Secret"
  area = "Region R"
  country = "AA"
  from = "2018-01"
"#;
    repo.files.insert("content/index.toml".into(), page.into());
    repo.files
        .insert("content/timeline.toml".into(), file.into());
    repo.statics.insert("flags/aa.png".into());
    let built = build(&repo, &options).expect("it builds");
    let home = &built.output.files["index.html"].body;
    assert!(home.contains("<div class=\"tchart tc0\">"), "{home}");
    assert!(home.contains("src=\"/flags/aa.png\""));
    let css = built
        .output
        .files
        .iter()
        .find(|(k, _)| k.starts_with("page.") && k.ends_with(".css"))
        .map(|(_, f)| f.body.clone())
        .expect("the page's rules");
    assert!(css.contains(".tc0 .trows { width: "));
    assert!(css.contains(".tl .tl-redact.tl-rw-6 { width: 6ch; }"));
    for (path, file) in built.output.files.iter().chain(&built.output.private) {
        for needle in ["Hidden", "Secret"] {
            assert!(!file.body.contains(needle), "{path} holds {needle}");
        }
    }
    for needle in ["<script", "style=", "<style"] {
        assert!(!home.contains(needle), "the home page holds {needle}");
    }
    repo.statics.remove("flags/aa.png");
    let problems = build(&repo, &options).expect_err("a missing flag is refused");
    assert!(
        problems
            .to_string()
            .contains("[flags] `AA` is /flags/aa.png, which is not a file under static/"),
        "{problems}"
    );
}

/// Under a borrower's own zone the canonical base is that zone: every absolute link the built
/// site writes (canonical links, feeds, the sitemap, robots.txt) is on it, so no output names
/// another host, the lent name included.
#[test]
fn every_absolute_link_is_on_the_canonical_base() {
    let (repo, mut options) = home();
    options.canonical = Some("https://example-b.test".into());
    let out = build(&repo, &options).expect("it builds").output;
    let mut hosts = std::collections::BTreeSet::new();
    for (path, file) in &out.files {
        for (i, _) in file.body.match_indices("://") {
            let host: String = file.body[i + 3..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                .collect();
            // The XML namespaces of the sitemap and the feeds are names, not links.
            if !matches!(host.as_str(), "www.sitemaps.org" | "www.w3.org") {
                hosts.insert(host);
                assert_eq!(hosts.len(), 1, "{path} links to another host: {hosts:?}");
            }
        }
    }
    assert_eq!(
        hosts.into_iter().collect::<Vec<_>>(),
        ["example-b.test"],
        "feeds, the sitemap and canonical links use the base"
    );
}

/// A site with every list an entry can be in: the collection's list, its tag pages, a posts
/// block grouped by year, a timeline chart and a timeline list of the posts, the feeds, the
/// sitemap and the search index. `unlisted`: the third post's front matter line, if any.
fn listing_site(unlisted: Option<&str>) -> Repo {
    let mut r = Repo::default();
    r.files.insert(
        ".pigeon/site.toml".into(),
        "template = \"site@1\"\ntitle = \"Example\"\nscripts = false\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\nfeed = true\ntitle = \"Posts\"\ntag_pages = true\ntag_permalink = \"/blog/tags/:tag/\"\nmeta = [\"tags\"]\n".into(),
    );
    r.files.insert(
        "content/index.toml".into(),
        "[[block]]\ntype = \"posts\"\ncollection = \"posts\"\ntitle = \"Posts\"\ngroup = \"year\"\n\n[[block]]\ntype = \"timeline\"\nstyle = \"chart\"\ntitle = \"Chart\"\nsource = \"content/timeline.toml\"\ncollection = \"posts\"\n\n[[block]]\ntype = \"timeline\"\ntitle = \"List\"\nsource = \"content/timeline.toml\"\ncollection = \"posts\"\n".into(),
    );
    r.files.insert(
        "content/timeline.toml".into(),
        "[[track]]\nid = \"places\"\nlabel = \"Places\"\nkind = \"spans\"\ncolour = \"grey\"\n\n  [[track.span]]\n  label = \"Example City\"\n  from = \"2020-01\"\n".into(),
    );
    r.files.insert(
        "content/posts/2025-02-01-second.md".into(),
        "+++\ntitle = \"Second note\"\ndate = 2025-02-01\ntags = [\"field-notes\"]\n+++\nSee [the corner](/blog/posts/quiet-corner/).\n".into(),
    );
    r.files.insert(
        "content/posts/2025-01-02-first.md".into(),
        "+++\ntitle = \"First note\"\ndate = 2025-01-02\ntags = [\"field-notes\"]\n+++\nA line.\n"
            .into(),
    );
    if let Some(line) = unlisted {
        r.files.insert(
            "content/posts/2023-07-15-quiet-corner.md".into(),
            format!(
                "+++\ntitle = \"Corner Wren\"\ndate = 2023-07-15\ntags = [\"field-notes\", \"hush-tag\"]\n{line}+++\nShared by link only.\n"
            ),
        );
    }
    r
}

#[test]
fn an_unlisted_post_is_built_but_listed_nowhere() {
    let options = Options {
        canonical: Some("https://example.test".into()),
        ..Options::default()
    };
    let built = build(&listing_site(Some("unlisted = true\n")), &options).expect("it builds");
    let out = &built.output;
    assert!(
        built
            .notes
            .iter()
            .all(|p| !p.is_error() && p.code.as_str() != "site.private_link"),
        "{:?}",
        built.notes
    );

    // Built and public at its permalink, noindex, with its canonical link and its meta row.
    let own = "blog/posts/quiet-corner/index.html";
    let page = &out.files[own].body;
    assert!(
        page.contains("<meta name=\"robots\" content=\"noindex\">\n"),
        "{page}"
    );
    assert!(page.contains(
        "<link rel=\"canonical\" href=\"https://example.test/blog/posts/quiet-corner/\">"
    ));
    assert!(page.contains("Shared by link only."));
    assert!(page.contains("<dl class=\"post-meta\">"), "{page}");
    // A tag a listed post uses links to its page; the tag only it uses has none.
    assert!(
        page.contains("<a href=\"/blog/tags/field-notes/\">Field Notes</a>"),
        "{page}"
    );
    assert!(!page.contains("/blog/tags/hush-tag/"), "{page}");
    assert!(page.contains("Hush Tag"));
    assert!(!out.files.contains_key("blog/tags/hush-tag/index.html"));
    assert!(out.private.is_empty());

    // Its title, slug and text are in its own page's files only.
    for (path, file) in &out.files {
        let own_file = path.starts_with("blog/posts/quiet-corner/");
        for needle in [
            "Corner Wren",
            "Shared by link only",
            "hush-tag",
            "Hush Tag",
            "2023-07",
        ] {
            assert!(
                own_file || !file.body.contains(needle),
                "{path} holds `{needle}`"
            );
        }
        // Only the listed post that links to it names its slug.
        if file.body.contains("quiet-corner") {
            assert!(
                own_file || path == "blog/posts/second/index.html" || path.ends_with("feed.xml"),
                "{path} names its slug"
            );
        }
    }
    for f in ["blog/posts/rss.xml", "sitemap.xml", "search.json"] {
        assert!(!out.files[f].body.contains("quiet-corner"), "{f}");
    }
    let atom = &out.files["blog/posts/feed.xml"].body;
    assert!(!atom.contains("<id>https://example.test/blog/posts/quiet-corner/</id>"));

    // Every other file is as if it were not there at all.
    let without = build(&listing_site(None), &options)
        .expect("it builds")
        .output;
    let rest: std::collections::BTreeMap<_, _> = out
        .files
        .iter()
        .filter(|(p, _)| !p.starts_with("blog/posts/quiet-corner/"))
        .map(|(p, f)| (p.clone(), f.clone()))
        .collect();
    assert_eq!(rest, without.files);

    // Taking the key off lists it at the same address.
    let listed = build(&listing_site(Some("")), &options)
        .expect("it builds")
        .output;
    let page = &listed.files[own].body;
    assert!(!page.contains("noindex"));
    assert!(listed.files.contains_key("blog/tags/hush-tag/index.html"));
    for f in [
        "index.html",
        "blog/posts/index.html",
        "blog/tags/field-notes/index.html",
        "blog/posts/feed.xml",
        "blog/posts/rss.xml",
        "sitemap.xml",
        "search.json",
    ] {
        assert!(
            listed.files[f].body.contains("/blog/posts/quiet-corner/"),
            "{f}"
        );
    }
    assert!(listed.files["index.html"].body.contains("2023-07-15"));
}

#[test]
fn an_unlisted_draft_is_refused() {
    let options = Options::default();
    let e = build(
        &listing_site(Some("unlisted = true\ndraft = true\n")),
        &options,
    )
    .expect_err("refused");
    assert!(e.has("web.front_matter"), "{e:?}");
    let e = build(&listing_site(Some("unlisted = \"yes\"\n")), &options).expect_err("refused");
    assert!(e.has("web.front_matter"), "{e:?}");
}
