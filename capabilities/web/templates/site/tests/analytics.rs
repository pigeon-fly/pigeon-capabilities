//! `[analytics]`: Cloudflare's beacon on every public page, and on nothing else.

use pigeon_site::{Options, build};
use pigeon_web::Repo;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const BEACON: &str = "<script defer src=\"https://static.cloudflareinsights.com/beacon.min.js\" data-cf-beacon='{\"token\": \"0123456789abcdef0123456789abcdef\"}'></script>\n";

/// The home fixture with tag pages, and with `extra` after its site.toml.
fn home(extra: &str) -> (Repo, Options) {
    let mut t: toml::Table = include_str!("../fixtures/tools/build-home.toml")
        .parse()
        .expect("TOML");
    let i = t
        .remove("input")
        .and_then(|i| i.as_table().cloned())
        .expect("an input");
    let mut repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let site = repo.files.get_mut(".pigeon/site.toml").expect("site.toml");
    *site = site.replace(
        "title = \"Posts\"\n",
        "title = \"Posts\"\ntag_pages = true\ntag_permalink = \"/blog/tags/:tag/\"\n",
    );
    site.push_str(extra);
    (repo, options)
}

fn with_analytics() -> (Repo, Options) {
    home(&format!(
        "\n[analytics]\ncloudflare = {{ token = \"{TOKEN}\" }}\n"
    ))
}

#[test]
fn the_beacon_is_on_every_public_page_and_nowhere_else() {
    let (repo, options) = with_analytics();
    let built = build(&repo, &options).expect("it builds");
    let out = &built.output;
    for page in [
        "index.html",
        "blog/posts/index.html",
        "blog/posts/hello/index.html",
        "blog/pages/about/index.html",
        "blog/tags/notes/index.html",
    ] {
        let body = &out.files.get(page).unwrap_or_else(|| panic!("{page}")).body;
        assert_eq!(body.matches(BEACON).count(), 1, "{page}");
        assert!(
            body.ends_with(&format!("{BEACON}</body>\n</html>\n")),
            "{page}"
        );
    }
    // Not on the 404 page, an alias, any private file, or anything but HTML.
    assert!(!out.files["404.html"].body.contains("cloudflareinsights"));
    assert!(
        !out.files["posts/hello/index.html"]
            .body
            .contains("cloudflareinsights")
    );
    assert!(out.private.contains_key("abc/index.html"));
    assert!(
        out.private
            .contains_key("blog/posts/secret-plans/index.html")
    );
    assert!(
        out.private.contains_key("index.html"),
        "the owner's overlay"
    );
    for (path, f) in &out.private {
        assert!(!f.body.contains("cloudflareinsights"), "private {path}");
    }
    for (path, f) in &out.files {
        if !path.ends_with(".html") {
            assert!(!f.body.contains("cloudflareinsights"), "{path}");
        }
    }
    // What the build answers: the origins the host's csp must allow, and a note saying so.
    assert_eq!(
        built.origins.script,
        ["https://static.cloudflareinsights.com"]
    );
    assert_eq!(built.origins.connect, ["https://cloudflareinsights.com"]);
    assert!(
        built
            .notes
            .iter()
            .any(|p| p.code.as_str() == "site.analytics")
    );
    let answer = serde_json::to_value(&built).expect("json");
    assert_eq!(
        answer["origins"],
        serde_json::json!({
            "script": ["https://static.cloudflareinsights.com"],
            "connect": ["https://cloudflareinsights.com"]
        })
    );
}

#[test]
fn analytics_changes_only_the_public_pages_by_the_beacon() {
    let (plain_repo, options) = home("");
    let plain = build(&plain_repo, &options).expect("it builds");
    let (repo, options) = with_analytics();
    let built = build(&repo, &options).expect("it builds");
    assert_eq!(built.output.private, plain.output.private);
    assert_eq!(built.output.private_statics, plain.output.private_statics);
    assert_eq!(
        built.output.files.keys().collect::<Vec<_>>(),
        plain.output.files.keys().collect::<Vec<_>>()
    );
    for (path, f) in &built.output.files {
        assert_eq!(
            f.body.replace(BEACON, ""),
            plain.output.files[path].body,
            "{path}"
        );
    }
    // Without analytics the answer has no origins and no note.
    assert!(plain.origins.is_empty());
    assert!(
        !plain
            .notes
            .iter()
            .any(|p| p.code.as_str() == "site.analytics")
    );
    assert!(
        serde_json::to_value(&plain)
            .expect("json")
            .get("origins")
            .is_none()
    );
}

#[test]
fn a_bad_token_is_refused() {
    let (repo, options) = home("\n[analytics]\ncloudflare = { token = \"x\\\"><script>\" }\n");
    let p = build(&repo, &options).expect_err("refused");
    assert_eq!(p.codes(), ["web.analytics"], "{p}");
}
