//! The console variant as a whole: what its fixture cannot say, such as what no page holds.

use pigeon_site::console::{CSP, JS, integrity};
use pigeon_site::{Options, build};
use pigeon_web::Repo;

fn console() -> (Repo, Options) {
    let mut t: toml::Table = include_str!("../fixtures/tools/build-console.toml")
        .parse()
        .expect("TOML");
    let i = t.remove("input").expect("an input");
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    (repo, options)
}

#[test]
fn the_console_has_one_script_pinned_and_nothing_inline() {
    let (repo, options) = console();
    let built = build(&repo, &options).expect("it builds");
    let scripts: Vec<_> = built
        .output
        .files
        .keys()
        .filter(|k| k.ends_with(".js"))
        .collect();
    assert_eq!(scripts, ["assets/console.js"]);
    assert_eq!(built.output.files["assets/console.js"].body, JS);
    for page in ["index.html", "ceremony/index.html"] {
        let html = &built.output.files[page].body;
        assert_eq!(html.matches("<script").count(), 1, "{page}");
        assert!(
            html.contains(&format!("integrity=\"{}\"", integrity())),
            "{page}"
        );
        assert!(
            !html.contains("<style") && !html.contains(" style="),
            "{page}"
        );
        for handler in ["onclick=", "onload=", "onsubmit=", "javascript:"] {
            assert!(!html.contains(handler), "{page}: {handler}");
        }
        assert!(html.contains("noindex"), "{page}");
    }
    let manifest: serde_json::Value =
        serde_json::from_str(&built.output.files["console.json"].body).expect("JSON");
    assert_eq!(manifest["csp"], CSP);
    assert_eq!(manifest["script"]["integrity"], integrity());
    assert_eq!(
        manifest["reads"],
        serde_json::json!([
            "spaces.digest",
            "spaces.validate",
            "buckets.backblaze.usage"
        ])
    );
}

#[test]
fn panels_go_in_their_areas_with_their_reads_and_secret_slots() {
    let (repo, options) = console();
    let html = build(&repo, &options).expect("it builds").output.files["index.html"]
        .body
        .clone();
    // The approvals come first, then the areas in the console's order.
    let approvals = html.find("id=\"area-approvals\"").expect("approvals");
    let spaces = html.find("id=\"area-spaces\"").expect("spaces");
    let buckets = html.find("id=\"area-buckets\"").expect("buckets");
    assert!(approvals < spaces && spaces < buckets);
    assert!(!html.contains("id=\"area-email\""));
    assert!(html.contains("data-pigeon-read=\"spaces.digest\" data-block=\"0\""));
    assert!(html.contains("data-pigeon-read=\"spaces.validate\" data-block=\"1\""));
    assert!(html.contains("<code>pigeon spaces propose</code>"));
    // The slot's form, hidden until the space allows it; never a value.
    assert!(html.contains("data-pigeon-form=\"secret\""));
    assert!(html.contains("data-capability=\"buckets.backblaze\" data-slot=\"key\""));
    assert!(html.contains("type=\"password\""));
}

#[test]
fn a_schema_its_capability_cannot_answer_is_refused() {
    let (repo, mut options) = console();
    let catalogue = &mut options.console.as_mut().expect("console").catalogue;
    catalogue[0]
        .declaration
        .tools
        .retain(|t| t.name != "validate");
    let problems = build(&repo, &options).expect_err("refused");
    assert!(
        problems
            .errors()
            .all(|p| p.code.as_str().starts_with("console.")
                || p.code.as_str().starts_with("web.console.")),
        "{problems}"
    );
}

#[test]
fn the_public_variant_is_unchanged_by_a_catalogue() {
    let mut t: toml::Table = include_str!("../fixtures/tools/build-home.toml")
        .parse()
        .expect("TOML");
    let i = t.remove("input").expect("an input");
    let repo: Repo = i["repo"].clone().try_into().expect("a repo");
    let options: Options = i["options"].clone().try_into().expect("options");
    let with = Options {
        console: console().1.console,
        ..options.clone()
    };
    assert_eq!(
        build(&repo, &options).expect("builds"),
        build(&repo, &with).expect("builds")
    );
}
