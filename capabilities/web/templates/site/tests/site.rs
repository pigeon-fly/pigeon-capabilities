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

/// The site's settings for the access fixture: a private tag (`foobar`) and how a public
/// entry's meta row shows a private value (`view`).
fn access_toml(view: &str) -> String {
    format!(
        "template = \"site@1\"\ntitle = \"Example\"\nscripts = false\n\n[collections.posts]\npath = \"content/posts\"\npermalink = \"/blog/posts/:slug/\"\nfeed = true\ntitle = \"Posts\"\ntag_pages = true\ntag_permalink = \"/blog/tags/:tag/\"\nmeta = [\"tags\", \"place\", \"name\"]\nmeta_tracks = {{ place = \"places\", name = \"names\" }}\nmeta_pages = {{ place = \"/places/:slug/\", name = \"/names/:slug/\" }}\npublic_view = \"{view}\"\n\n[collections.posts.tag_access]\nfoobar = \"private\"\n"
    )
}

/// The access fixture's timeline: public items, and (with `private`) a private place, a
/// private name inside a public group, and a private track.
fn access_timeline(private: bool) -> String {
    let mut t = String::from(
        "[flags]\nAA = \"/flags/aa.png\"\nBB = \"/flags/bb.png\"\n\n[[track]]\nid = \"places\"\nlabel = \"Places\"\nkind = \"spans\"\ncolour = \"grey\"\n\n  [[track.span]]\n  label = \"Example City\"\n  country = \"AA\"\n  from = \"2019-01\"\n  to = \"2023-01\"\n\n  [[track.span]]\n  label = \"Example Town\"\n  from = \"2024-01\"\n",
    );
    if private {
        t.push_str("\n  [[track.span]]\n  label = \"Vale Qorvin\"\n  country = \"BB\"\n  access = \"private\"\n  from = \"2023-01\"\n  to = \"2024-01\"\n");
    }
    t.push_str("\n[[track]]\nid = \"names\"\nlabel = \"Names\"\nkind = \"groups\"\ncolour = \"accent\"\n\n  [[track.group]]\n  label = \"Name Open\"\n  from = \"2019-01\"\n");
    if private {
        t.push_str("\n    [[track.group.span]]\n    label = \"Nick Juniper\"\n    access = \"private\"\n    from = \"2021-01\"\n    to = \"2022-01\"\n");
        t.push_str("\n[[track]]\nid = \"moves\"\nlabel = \"Wyvern Moves\"\nkind = \"spans\"\ncolour = \"green\"\naccess = \"private\"\n\n  [[track.span]]\n  label = \"Ember Quay\"\n  from = \"2020-01\"\n  to = \"2021-01\"\n");
    }
    t
}

/// A site with every list an entry, a tag or a timeline value can be in, and (with `private`)
/// a private post, a post private by its tag `foobar` (which also has a public tag), a private
/// image, a chart and a gallery only the private post draws, and private timeline values.
fn access_site(view: &str, private: bool) -> Repo {
    let mut r = Repo::default();
    r.files
        .insert(".pigeon/site.toml".into(), access_toml(view));
    r.files.insert(
        "content/index.toml".into(),
        "[[block]]\ntype = \"posts\"\ncollection = \"posts\"\ntitle = \"Posts\"\ngroup = \"year\"\nfilter = \"tags\"\n\n[[block]]\ntype = \"timeline\"\nstyle = \"chart\"\ntitle = \"Chart\"\nsource = \"content/timeline.toml\"\ncollection = \"posts\"\n\n[[block]]\ntype = \"timeline\"\ntitle = \"List\"\nsource = \"content/timeline.toml\"\ncollection = \"posts\"\n".into(),
    );
    r.files
        .insert("content/timeline.toml".into(), access_timeline(private));
    for s in [
        "flags/aa.png",
        "flags/bb.png",
        "img/shared.jpg",
        "img/open.jpg",
    ] {
        r.statics.insert(s.into());
    }
    r.files.insert(
        "content/posts/2020-03-01-first.md".into(),
        "+++\ntitle = \"First note\"\ndate = 2020-03-01\ntags = [\"field-notes\"]\nimage = \"/img/open.jpg\"\n+++\nA line, and ![a shared picture](/img/shared.jpg).\n".into(),
    );
    r.files.insert(
        "content/posts/2021-06-01-second.md".into(),
        "+++\ntitle = \"Second note\"\ndate = 2021-06-01\ntags = [\"field-notes\"]\n+++\nNamed while the private nick ran.\n".into(),
    );
    r.files.insert(
        "content/posts/2023-05-01-third.md".into(),
        "+++\ntitle = \"Third note\"\ndate = 2023-05-01\ntags = [\"field-notes\"]\n+++\nWritten where the private place is.\n".into(),
    );
    r.files.insert(
        "content/posts/2024-02-01-fourth.md".into(),
        "+++\ntitle = \"Fourth note\"\ndate = 2024-02-01\n+++\nIn Example Town.\n".into(),
    );
    if private {
        r.statics.insert("img/plume.jpg".into());
        r.statics.insert("img/plume-body.jpg".into());
        r.files.insert(
            "content/posts/2023-06-01-ostrich-plume.md".into(),
            "+++\ntitle = \"Ostrich Plume\"\ndate = 2023-06-01\naccess = \"private\"\ntags = [\"field-notes\", \"moorland\"]\nimage = \"/img/plume.jpg\"\n+++\nMarmalade sky over the fold.\n\n![The plume](/img/plume-body.jpg) and ![shared](/img/shared.jpg)\n\n```chart\ntitle = \"Heron counts\"\nkind = \"dots\"\nx = \"day\"\ny = \"herons\"\ndata = \"\"\"\nday,herons\nd1,4.125\nd2,7.375\n\"\"\"\n```\n".into(),
        );
        r.files.insert(
            "content/posts/2021-07-01-badger-fold.md".into(),
            "+++\ntitle = \"Badger Fold\"\ndate = 2021-07-01\ntags = [\"foobar\", \"field-notes\"]\n+++\nQuillwort by the gate.\n".into(),
        );
    }
    r
}

/// What nothing public may hold, in any letter case: the private tag, the private posts, the
/// private image, the chart's values, and the private timeline values and track.
const PRIVATE_NEEDLES: &[&str] = &[
    "foobar",
    "ostrich",
    "plume",
    "marmalade",
    "heron",
    "4.125",
    "7.375",
    "badger",
    "quillwort",
    "moorland",
    "vale qorvin",
    "vale-qorvin",
    "qorvin",
    "juniper",
    "wyvern",
    "ember",
    "bb.png",
];

fn access_options() -> Options {
    Options {
        canonical: Some("https://example.test".into()),
        commit: "abc1234".into(),
        ..Options::default()
    }
}

#[test]
fn nothing_private_is_in_a_public_file_or_its_name() {
    for view in ["omit", "redact"] {
        let built = build(&access_site(view, true), &access_options()).expect("it builds");
        let out = &built.output;
        for (path, file) in &out.files {
            let body = file.body.to_lowercase();
            for needle in PRIVATE_NEEDLES {
                assert!(
                    !body.contains(needle),
                    "{view}: the public file {path} holds `{needle}`"
                );
                assert!(
                    !path.contains(needle),
                    "{view}: a public file is named {path}"
                );
            }
        }
        // The statics anyone may fetch: none only private pages name.
        for s in out
            .statics
            .iter()
            .filter(|s| !out.private_statics.contains(*s))
        {
            assert!(!s.contains("plume"), "{view}: static/{s} is public");
        }
        assert_eq!(
            out.private_statics.iter().collect::<Vec<_>>(),
            ["flags/bb.png", "img/plume-body.jpg", "img/plume.jpg"],
            "{view}"
        );
        // Laid out for the bucket, nothing private is at a public key.
        let statics: std::collections::BTreeMap<String, Vec<u8>> = out
            .statics
            .iter()
            .map(|s| (s.clone(), b"bytes".to_vec()))
            .collect();
        let (manifest, _) =
            pigeon_web::publish::lay_out(out, &statics, "public, max-age=60").expect("laid out");
        for key in manifest
            .objects
            .keys()
            .filter(|k| !k.starts_with("_private/"))
        {
            for needle in PRIVATE_NEEDLES {
                assert!(
                    !key.contains(needle),
                    "{view}: the bucket key {key} is public"
                );
            }
        }
        assert!(manifest.objects.contains_key("_private/img/plume.jpg"));

        // Every post a public file links is a public page: no row is the overlay's alone.
        for (path, file) in &out.files {
            for slug in file
                .body
                .split("/blog/posts/")
                .skip(1)
                .filter_map(|s| s.split(['/', '"', '<']).next())
                .filter(|s| !s.is_empty() && !s.ends_with(".xml"))
            {
                assert!(
                    out.files
                        .contains_key(&format!("blog/posts/{slug}/index.html")),
                    "{view}: {path} links the post {slug}, which is not public"
                );
            }
        }
        // The shared picture is public, with a warning; the private ones are not.
        assert!(
            built
                .notes
                .iter()
                .any(|p| p.code == "site.private_asset"
                    && p.message.contains("static/img/shared.jpg")),
            "{}",
            built.notes
        );
        assert_eq!(
            built
                .notes
                .iter()
                .filter(|p| p.code == "site.private_asset")
                .count(),
            1,
            "{}",
            built.notes
        );
    }
}

#[test]
fn without_redact_the_public_files_are_those_of_the_site_without_its_private_parts() {
    let with = build(&access_site("omit", true), &access_options()).expect("it builds");
    let without = build(&access_site("omit", false), &access_options()).expect("it builds");
    for (path, file) in &with.output.files {
        assert_eq!(
            Some(&file.body),
            without.output.files.get(path).map(|f| &f.body),
            "{path}"
        );
    }
    assert_eq!(
        with.output.files.keys().collect::<Vec<_>>(),
        without.output.files.keys().collect::<Vec<_>>()
    );
    assert!(without.output.private.is_empty());
}

#[test]
fn the_private_view_overlays_every_list_and_holds_the_private_pages() {
    let built = build(&access_site("redact", true), &access_options()).expect("it builds");
    let out = &built.output;
    // Pages only the private view has: the private posts, the private tag's page, the private
    // value's page; noindex, with no canonical link.
    for only in [
        "blog/posts/ostrich-plume/index.html",
        "blog/posts/badger-fold/index.html",
        "blog/tags/foobar/index.html",
        "blog/tags/moorland/index.html",
        "places/vale-qorvin/index.html",
        "names/nick-juniper/index.html",
    ] {
        assert!(!out.files.contains_key(only), "{only} is public");
        let page = &out.private[only].body;
        assert!(
            page.contains("noindex") && !page.contains("rel=\"canonical\""),
            "{only}"
        );
    }
    let plume = &out.private["blog/posts/ostrich-plume/index.html"].body;
    assert!(plume.contains("Marmalade sky") && plume.contains("<figure class=\"chart\""));
    assert!(
        plume.contains("<a href=\"/places/vale-qorvin/\">"),
        "{plume}"
    );
    assert!(
        plume.contains("<a href=\"/blog/tags/moorland/\">Moorland</a>"),
        "{plume}"
    );
    let badger = &out.private["blog/posts/badger-fold/index.html"].body;
    assert!(
        badger.contains("<a href=\"/blog/tags/foobar/\">Foobar</a>"),
        "{badger}"
    );
    assert!(
        out.private["blog/tags/foobar/index.html"]
            .body
            .contains("/blog/posts/badger-fold/")
    );
    // The overlay: each list a signed-in reader sees names the private posts too, at the same
    // path; its public twin does not.
    for list in [
        "index.html",
        "blog/posts/index.html",
        "blog/tags/field-notes/index.html",
        "blog/posts/feed.xml",
        "blog/posts/rss.xml",
        "search.json",
    ] {
        let private = &out.private[list].body;
        assert!(private.contains("/blog/posts/ostrich-plume/"), "{list}");
        assert!(!out.files[list].body.contains("ostrich-plume"), "{list}");
    }
    assert!(
        out.private["index.html"]
            .body
            .contains("/blog/tags/foobar/")
    );
    assert!(
        out.private["search.json"]
            .body
            .contains("\"/blog/tags/foobar/\"")
    );
    assert_eq!(out.private["index.html"].cache_control, "private, no-store");
    // The private view's home draws the private values in its timeline, from its own rules.
    let home = &out.private["index.html"].body;
    assert!(
        home.contains("Wyvern Moves") && home.contains("Vale Qorvin"),
        "{home}"
    );
    let css = home
        .split("href=\"/page.")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .map(|s| format!("page.{s}"))
        .expect("the home page's rules");
    assert!(
        out.private.contains_key(&css) && !out.files.contains_key(&css),
        "{css}"
    );
    // A public post's meta row: the private value as a bar alone in the public view, its
    // value and link in the private one.
    let third = "blog/posts/third/index.html";
    let public = &out.files[third].body;
    assert!(
        public.contains("<dt>Place</dt><dd><span class=\"tl-redact\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span></dd>"),
        "{public}"
    );
    assert!(
        out.private[third]
            .body
            .contains("<a href=\"/places/vale-qorvin/\">")
    );
    // Neither view's sitemap or robots names a private page.
    assert!(!out.private.contains_key("sitemap.xml") && !out.private.contains_key("robots.txt"));
    // A page no private thing changes has no private copy.
    assert!(!out.private.contains_key("blog/posts/fourth/index.html"));
    assert!(!out.private.contains_key("404.html"));

    // Leaving the value out instead: the public row has no place at all.
    let omit = build(&access_site("omit", true), &access_options()).expect("it builds");
    let public = &omit.output.files[third].body;
    assert!(
        !public.contains("<dt>Place</dt>") && !public.contains("tl-redact"),
        "{public}"
    );
}

#[test]
fn a_public_entry_with_a_private_tag_is_refused() {
    let mut r = access_site("omit", true);
    r.files.insert(
        "content/posts/2022-01-01-open-door.md".into(),
        "+++\ntitle = \"Open door\"\ndate = 2022-01-01\naccess = \"public\"\ntags = [\"foobar\"]\n+++\nA line.\n".into(),
    );
    let problems = build(&r, &access_options()).expect_err("refused");
    let p = problems
        .iter()
        .find(|p| p.code == "site.access")
        .unwrap_or_else(|| panic!("{problems}"));
    assert!(
        p.message.contains("content/posts/2022-01-01-open-door.md")
            && p.message.contains("`foobar`"),
        "{p:?}"
    );
    // `access = "private"` and a draft, or an unknown audience: the front matter is refused.
    for bad in [
        "access = \"private\"\ndraft = true\n",
        "access = \"members\"\n",
    ] {
        r.files.insert(
            "content/posts/2022-01-01-open-door.md".into(),
            format!("+++\ntitle = \"Open door\"\ndate = 2022-01-01\n{bad}+++\nA line.\n"),
        );
        let e = build(&r, &access_options()).expect_err(bad);
        assert!(e.has("web.front_matter"), "{e}");
    }
    // Private and unlisted: private wins, and it builds.
    r.files.insert(
        "content/posts/2022-01-01-open-door.md".into(),
        "+++\ntitle = \"Open door\"\ndate = 2022-01-01\naccess = \"private\"\nunlisted = true\n+++\nA line.\n".into(),
    );
    let out = build(&r, &access_options()).expect("it builds").output;
    assert!(out.private.contains_key("blog/posts/open-door/index.html"));
    assert!(out.files.values().all(|f| !f.body.contains("open-door")));
}
