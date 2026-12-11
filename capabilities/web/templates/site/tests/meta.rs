//! A collection's `meta`: the row of category, place and name at the end of each entry.

use pigeon_site::{Options, build};
use pigeon_web::Repo;

const SITE: &str = "template = \"site@1\"
title = \"Example\"
scripts = false

[collections.posts]
path = \"content/posts\"
permalink = \"/blog/posts/:slug/\"
title = \"Posts\"
tag_pages = true
tag_permalink = \"/blog/tags/:tag/\"
meta = [\"tags\", \"place\", \"name\"]
meta_tracks = { place = \"places\", name = \"names\" }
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

const TIMELINE: &str = "[flags]
AA = \"/flags/aa.png\"

[[track]]
id = \"places\"
label = \"Places\"
kind = \"spans\"
colour = \"grey\"

  [[track.span]]
  label = \"Example Town\"
  from = \"2020-01\"
  to = \"2024-03\"

  [[track.span]]
  label = \"Example City\"
  country = \"AA\"
  from = \"2024-03\"

[[track]]
id = \"names\"
label = \"Names\"
kind = \"groups\"
colour = \"accent\"

  [[track.group]]
  label = \"Name B\"
  redacted_width = 7
  from = \"2020\"
  to = \"2024\"

  [[track.group]]
  label = \"Example Name\"
  from = \"2024\"

    [[track.group.span]]
    label = \"Example Nick\"
    from = \"2025-01\"
    to = \"2025-06\"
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
    r.files
        .insert("content/timeline.toml".into(), TIMELINE.into());
    r.statics.insert("flags/aa.png".into());
    r.files.insert(
        "content/posts/2025-02-10-nick.md".into(),
        post(
            "2025-02-10",
            "Nick note",
            &["personal-essays", "field-notes"],
        ),
    );
    r.files.insert(
        "content/posts/2024-03-01-moved.md".into(),
        post("2024-03-01", "Moved note", &[]),
    );
    r.files.insert(
        "content/posts/2021-05-05-early.md".into(),
        post("2021-05-05", "Early note", &["field-notes"]),
    );
    r.files.insert(
        "content/posts/2019-05-05-before.md".into(),
        post("2019-05-05", "Before note", &[]),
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
fn each_post_ends_in_its_row() {
    let built = build(&repo(), &options()).expect("it builds");
    let files = &built.output.files;
    let page = |slug: &str| &files[&format!("blog/posts/{slug}/index.html")].body;

    // The tags link their pages, named as the tag menu names them; the place with its flag; the
    // group's span covering the date before the group.
    let nick = page("nick");
    assert!(nick.contains(
        "<dl class=\"post-meta\"><div><dt>Category</dt><dd><a href=\"/blog/tags/personal-essays/\">Personal Essays</a>, <a href=\"/blog/tags/field-notes/\">Field Notes</a></dd></div><div><dt>Place</dt><dd><img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\">Example City</dd></div><div><dt>Name</dt><dd>Example Nick</dd></div></dl>"
    ), "{nick}");
    assert!(!nick.contains("<ul class=\"tags\">"));

    // A post on the first day of the month the next place began has that place; no tags, no
    // category; the group's label when no span of it covers the date.
    let moved = page("moved");
    assert!(moved.contains(
        "<dl class=\"post-meta\"><div><dt>Place</dt><dd><img class=\"tflag\" src=\"/flags/aa.png\" alt=\"\" width=\"18\" height=\"12\">Example City</dd></div><div><dt>Name</dt><dd>Example Name</dd></div></dl>"
    ), "{moved}");

    // A redacted name is drawn as the timeline draws it, its bar's width in the page's rules.
    let early = page("early");
    assert!(early.contains(
        "<div><dt>Place</dt><dd>Example Town</dd></div><div><dt>Name</dt><dd><span class=\"tl-redact tl-rw-7\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> Name B</dd></div>"
    ), "{early}");
    let rules = files
        .iter()
        .filter(|(path, _)| path.starts_with("blog/posts/early/page."))
        .map(|(_, f)| f.body.as_str())
        .collect::<String>();
    assert!(
        rules.contains(".post-meta .tl-redact.tl-rw-7 { width: 7ch; }"),
        "{rules}"
    );

    // Before every span and with no tags: no row at all.
    assert!(!page("before").contains("post-meta"));

    // The stylesheet styles the row.
    assert!(files["assets/site.css"].body.contains(".post-meta {"));
}

#[test]
fn a_stacked_block_with_its_labels_and_its_styles() {
    let plain = build(&repo(), &options()).expect("it builds");
    let css = &plain.output.files["assets/site.css"].body;
    assert!(!css.contains(".post-meta.stacked"), "only when used");

    let mut r = repo();
    r.files.insert(
        ".pigeon/site.toml".into(),
        format!(
            "{SITE}meta_layout = \"stacked\"\nmeta_labels = {{ place = \"Published from\", name = \"Published as\" }}\n"
        ),
    );
    let built = build(&r, &options()).expect("it builds");
    let files = &built.output.files;
    let early = &files["blog/posts/early/index.html"].body;
    assert!(early.contains(
        "<dl class=\"post-meta stacked\"><div><dt>Category</dt><dd><a href=\"/blog/tags/field-notes/\">Field Notes</a></dd></div><div><dt>Published from</dt><dd>Example Town</dd></div><div><dt>Published as</dt><dd><span class=\"tl-redact tl-rw-7\" aria-hidden=\"true\"></span><span class=\"sr\">redacted</span> Name B</dd></div></dl>"
    ), "{early}");
    // The stylesheet is the plain one with the meta block's own rules after it.
    let stacked = &files["assets/site.css"].body;
    assert_eq!(
        stacked,
        &format!("{css}{}", pigeon_web_blocks::content::META_CSS)
    );
}

#[test]
fn without_meta_the_tags_stay_a_plain_list() {
    let mut r = repo();
    let site = SITE
        .replace("meta = [\"tags\", \"place\", \"name\"]\n", "")
        .replace(
            "meta_tracks = { place = \"places\", name = \"names\" }\n",
            "",
        );
    r.files.insert(".pigeon/site.toml".into(), site);
    let built = build(&r, &options()).expect("it builds");
    let nick = &built.output.files["blog/posts/nick/index.html"].body;
    assert!(nick.contains("<ul class=\"tags\"><li>personal-essays</li><li>field-notes</li></ul>"));
    assert!(!nick.contains("post-meta"));
}

#[test]
fn an_unknown_item_or_a_missing_track_id_is_refused() {
    for (meta, why) in [
        ("meta = [\"tags\", \"mood\"]", "meta `mood` is not an item"),
        (
            "meta = [\"place\"]\nmeta_tracks = { name = \"names\" }",
            "meta `place` needs its timeline track",
        ),
    ] {
        let mut r = repo();
        let site = SITE
            .replace("meta = [\"tags\", \"place\", \"name\"]\n", "")
            .replace(
                "meta_tracks = { place = \"places\", name = \"names\" }\n",
                &format!("{meta}\n"),
            );
        r.files.insert(".pigeon/site.toml".into(), site);
        let problems = build(&r, &options()).expect_err("refused");
        assert!(problems.has("web.parse"), "{problems}");
        let text = problems.to_string();
        assert!(
            text.contains("collection `posts`") && text.contains(why),
            "{problems}"
        );
    }
}

#[test]
fn a_missing_timeline_or_track_is_refused() {
    // No timeline block names the collection.
    let mut r = repo();
    r.files.insert(
        "content/index.toml".into(),
        HOME.replace("collection = \"posts\"\n\n[[block]]", "\n[[block]]"),
    );
    let problems = build(&r, &options()).expect_err("refused");
    assert!(problems.has("site.source"), "{problems}");
    assert!(
        problems.to_string().contains(
            "collection `posts`: meta `place` reads a timeline, but no page has a timeline block"
        ),
        "{problems}"
    );

    // The timeline has no such track.
    let mut r = repo();
    r.files.insert(
        ".pigeon/site.toml".into(),
        SITE.replace("name = \"names\"", "name = \"aliases\""),
    );
    let problems = build(&r, &options()).expect_err("refused");
    assert!(problems.has("site.source"), "{problems}");
    assert!(
        problems.to_string().contains(
            "collection `posts`: meta `name` reads track `aliases`, but content/timeline.toml has no track `aliases`"
        ),
        "{problems}"
    );
}
