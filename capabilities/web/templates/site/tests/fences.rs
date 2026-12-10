//! ```` ```chart ```` and ```` ```gallery ```` fences in posts and prose blocks: drawn on the
//! page, their rules in the page's own stylesheet, their feed and search forms, their problems
//! at the post's lines (a CSV's at the CSV's), and their styles only on a site that uses them.

use pigeon_kit::problem::Location;
use pigeon_site::{Options, build};
use pigeon_web::{ImageFacts, Repo};

const SITE: &str = r#"template = "site@1"
title = "Example"

[collections.posts]
path = "content/posts"
permalink = "/posts/:slug/"
feed = true
"#;

const CHART: &str = r#"```chart
title = "Visits per week"
kind = "line"
x = "week"
y = "visits"
caption = "Made-up numbers"
source = "charts/visits.csv"
```
"#;

const GALLERY: &str = r#"```gallery
caption = "A day at the pier."

[[photo]]
src = "/photos/a.jpg"
alt = "A gull on a post"
focus = "50% 30%"

[[photo]]
src = "/photos/b.jpg"
alt = "The pier at dusk"
```
"#;

const CSV: &str = "week,visits\nW1,10\nW2,14\nW3,12\nW4,19\n";

fn repo(post: &str) -> Repo {
    let mut r = Repo::default();
    r.files.insert(".pigeon/site.toml".into(), SITE.into());
    r.files.insert(
        "content/posts/2025-01-02-pier.md".into(),
        format!("+++\ntitle = \"Pier\"\ndate = 2025-01-02\n+++\n{post}"),
    );
    r.files
        .insert("content/charts/visits.csv".into(), CSV.into());
    for p in ["photos/a.jpg", "photos/b.jpg"] {
        r.statics.insert(p.into());
    }
    r.images.insert(
        "photos/a.jpg".into(),
        ImageFacts {
            width: 1200,
            height: 800,
            ..ImageFacts::default()
        },
    );
    r
}

fn options() -> Options {
    Options {
        canonical: Some("https://example.test".into()),
        ..Options::default()
    }
}

fn post_body() -> String {
    format!("Before the chart.\n\n{CHART}\nBetween.\n\n{GALLERY}\nAfter.\n")
}

#[test]
fn a_post_draws_its_chart_and_gallery() {
    let out = build(&repo(&post_body()), &options())
        .expect("it builds")
        .output;
    let page = &out.files["posts/pier/index.html"].body;
    assert!(page.contains("<figure class=\"chart\""), "{page}");
    assert!(page.contains("<figure class=\"gallery feature\""), "{page}");
    assert!(!page.contains("kind = "), "the fence's TOML is not shown");
    assert!(!page.contains("style="), "no style attribute");
    // The fences' rules are in the page's own stylesheet, linked from the page.
    let (css_path, css) = out
        .files
        .iter()
        .find(|(p, _)| p.starts_with("posts/pier/page.") && p.ends_with(".css"))
        .expect("the page's stylesheet");
    assert!(page.contains(&format!("href=\"/{css_path}\"")));
    assert!(css.body.contains(".ch0-"), "{}", css.body);
    assert!(css.body.contains("img.gf1-0"), "{}", css.body);
    // The site's stylesheet takes both styles.
    let site_css = &out.files["assets/site.css"].body;
    assert!(site_css.contains(pigeon_web_charts::STYLESHEET));
    assert!(site_css.contains(pigeon_web_blocks::gallery::CSS));
    // The feed holds the chart's table and the gallery's photos, no SVG and no classes for
    // rules a feed reader lacks.
    let feed = &out.files["posts/feed.xml"].body;
    assert!(feed.contains("Visits per week"));
    assert!(feed.contains("&lt;table"));
    assert!(!feed.contains("&lt;svg"));
    assert!(feed.contains("A gull on a post"));
    // The CSV is not a page.
    assert!(out.files.keys().all(|k| !k.contains("visits")));
    // Search and the summary hold the fences' text, not their TOML.
    let search = &out.files["search.json"].body;
    assert!(search.contains("Visits per week"), "{search}");
    assert!(!search.contains("kind ="), "{search}");
}

#[test]
fn a_prose_block_draws_its_fences() {
    let mut r = repo("Plain.\n");
    r.files.insert(
        "content/index.toml".into(),
        format!(
            "[[block]]\ntype = \"prose\"\nmarkdown = '''\n{CHART}\n{GALLERY}'''\n\n[[block]]\ntype = \"prose\"\nmarkdown = '''\n{}'''\n",
            CHART.replace("Visits per week", "Again")
        ),
    );
    let out = build(&r, &options()).expect("it builds").output;
    let home = &out.files["index.html"].body;
    // Two prose blocks share one numbering: the second chart is ch1.
    assert!(home.contains("id=\"ch0-"), "{home}");
    assert!(home.contains("id=\"ch1-"), "{home}");
    assert!(home.contains("<figure class=\"gallery feature\""));
}

#[test]
fn a_site_without_fences_has_none_of_their_styles() {
    let out = build(
        &repo("Just words.\n\n```rust\nlet x = 1;\n```\n"),
        &options(),
    )
    .expect("it builds")
    .output;
    let site_css = &out.files["assets/site.css"].body;
    assert!(!site_css.contains(pigeon_web_charts::STYLESHEET));
    assert!(!site_css.contains(pigeon_web_blocks::gallery::CSS));
    assert!(
        out.files["posts/pier/index.html"]
            .body
            .contains("let x = 1;")
    );
}

#[test]
fn fence_problems_are_at_the_posts_lines_and_a_csvs_at_the_csv() {
    // The post: front matter on lines 1-4, the body from line 5. The chart opens on line 5, so
    // its body's line 1 (`title = …`) is line 6; `kind` is line 7.
    let bad_chart = CHART.replace("kind = \"line\"", "kind = \"pie\"");
    let problems = build(&repo(&bad_chart), &options()).expect_err("a bad kind");
    let p = problems
        .iter()
        .find(|p| p.code.as_str() == "web.charts.parse")
        .expect("web.charts.parse");
    assert_eq!(
        p.at,
        Some(Location::file("content/posts/2025-01-02-pier.md", 7, 0)),
        "{problems}"
    );

    // A gallery photo with no alt: at its `src` line or its photo's, within the post.
    let no_alt = GALLERY.replace("alt = \"The pier at dusk\"\n", "");
    let problems = build(&repo(&no_alt), &options()).expect_err("no alt");
    assert!(
        problems.iter().any(|p| matches!(
            &p.at,
            Some(Location::File { path, line, .. })
                if path == "content/posts/2025-01-02-pier.md" && *line > 5
        )),
        "{problems}"
    );

    // A CSV cell that is not a number stays at the CSV's line.
    let mut r = repo(CHART);
    r.files.insert(
        "content/charts/visits.csv".into(),
        "week,visits\nW1,10\nW2,lots\n".into(),
    );
    let problems = build(&r, &options()).expect_err("a bad cell");
    let p = problems
        .iter()
        .find(|p| p.code.as_str() == "web.charts.field")
        .expect("web.charts.field");
    assert_eq!(
        p.at,
        Some(Location::file("content/charts/visits.csv", 3, 0)),
        "{problems}"
    );
}
