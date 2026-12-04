//! The platform's `core_versions_semver_pins_and_upgrades` smoke test, kept as it moved here.

use pigeon_kit_problem::Location;
use serde_json::json;

#[test]
fn core_versions_semver_pins_and_upgrades() {
    use pigeon_kit_version::{
        Component, Kind, PinState, Requirement, Version, pin_problems, pin_status, upgrade,
    };
    use std::collections::BTreeMap;

    // Versions: three numbers, ordered, shown as written.
    let v = |s: &str| Version::parse(s).unwrap();
    assert_eq!(v("1.2.3"), Version::new(1, 2, 3));
    assert!(v("1.10.0") > v("1.9.9"));
    assert_eq!(v("2.0.1").to_string(), "2.0.1");
    for bad in [
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.x.3",
        "",
        "v1.2.3",
        "1.2.3-beta",
    ] {
        assert!(Version::parse(bad).is_err(), "{bad} is not a version");
    }
    assert_eq!(serde_json::to_value(v("1.2.3")).unwrap(), json!("1.2.3"));

    // Requirements: Cargo's grammar; bare means ^.
    let m = |r: &str, ver: &str| Requirement::parse(r).unwrap().matches(&v(ver));
    assert!(m("=1.2.3", "1.2.3") && !m("=1.2.3", "1.2.4"));
    assert!(m("^1.2", "1.9.0") && !m("^1.2", "1.1.9") && !m("^1.2", "2.0.0"));
    assert!(m("1.2.3", "1.4.0") && !m("1.2.3", "2.0.0"), "bare is ^");
    assert!(m("2.0", "2.5.1") && !m("2.0", "3.0.0"));
    assert!(m("3", "3.0.0") && !m("3", "4.0.0") && !m("3", "2.9.9"));
    assert!(m("~1.2", "1.2.9") && !m("~1.2", "1.3.0"));
    assert!(m("~1", "1.9.0") && !m("~1", "2.0.0"));
    assert!(
        m("^0.2", "0.2.5") && !m("^0.2", "0.3.0"),
        "below 1.0.0, MINOR breaks"
    );
    assert!(m("^0.0.3", "0.0.3") && !m("^0.0.3", "0.0.4"));
    assert!(m("*", "9.9.9"));
    for bad in ["", "^", "=1.2", "1.2.3.4", ">=1.0", "latest", "^1.x"] {
        assert!(
            Requirement::parse(bad).is_err(),
            "{bad} is not a requirement"
        );
    }
    assert_eq!(Requirement::parse(" ^1.2 ").unwrap().to_string(), "^1.2");

    // Declarations: began at 1.0.0, then entries newest last; the rules hold.
    let blog = Component::began("blog", Kind::Template)
        .entry("1.1.0", "Dark look.")
        .breaking(
            "2.0.0",
            "[site.look] is [site.theme].",
            "Rename [site.look] to [site.theme] in .pigeon/site.toml; template = \"blog@2\".",
        )
        .entry("2.0.1", "A fix.")
        .breaking(
            "3.0.0",
            "Posts move to /p/.",
            "Add aliases for every post's old URL.",
        )
        .serving(&["3.0.0", "2.0.1", "1.1.0"]);
    assert_eq!(blog.version, "3.0.0");
    assert_eq!(blog.changelog[0].version, "3.0.0", "newest first");
    assert!(blog.problems().is_empty(), "{:?}", blog.problems());
    assert_eq!(blog.served(), vec![v("3.0.0"), v("2.0.1"), v("1.1.0")]);
    let began = Component::began("instances", Kind::Capability);
    assert_eq!(began.version, "1.0.0");
    assert!(began.problems().is_empty());

    let broken = Component::began("x", Kind::Connector).entry("2.0.0", "Silently breaking.");
    assert!(
        broken
            .problems()
            .iter()
            .any(|p| p.message.contains("marked breaking")),
        "{:?}",
        broken.problems()
    );
    let mut no_migration = Component::began("x", Kind::Connector).breaking("2.0.0", "B.", "m");
    no_migration.changelog[0].migration = None;
    assert!(
        no_migration
            .problems()
            .iter()
            .any(|p| p.message.contains("migration"))
    );
    let fake_break = Component::began("x", Kind::Connector).breaking("1.1.0", "B.", "m");
    assert!(
        fake_break
            .problems()
            .iter()
            .any(|p| p.message.contains("moves MAJOR"))
    );
    let mut out_of_order = Component::began("x", Kind::Connector).entry("1.1.0", "A.");
    out_of_order.changelog.swap(0, 1);
    out_of_order.version = "1.0.0".into();
    assert!(
        out_of_order
            .problems()
            .iter()
            .any(|p| p.message.contains("newest first"))
    );
    let mut mismatch = Component::began("x", Kind::Connector);
    mismatch.version = "1.0.1".into();
    assert!(
        mismatch
            .problems()
            .iter()
            .any(|p| p.message.contains("newest changelog entry"))
    );
    assert!(
        Component::began("Bad Name", Kind::Capability)
            .problems()
            .iter()
            .any(|p| p.message.contains("name"))
    );
    let unserved = Component::began("x", Kind::Template)
        .entry("1.1.0", "A.")
        .serving(&["1.0.0"]);
    assert!(
        unserved
            .problems()
            .iter()
            .any(|p| p.message.contains("serves"))
    );

    // Wire form: what a capability Worker's manifest carries, read back the same.
    let wire = serde_json::to_value(&blog).unwrap();
    assert_eq!(wire["kind"], "template");
    assert_eq!(wire["changelog"][0]["breaking"], true);
    assert!(
        wire["changelog"][1].get("breaking").is_none(),
        "false is left out"
    );
    let back: Component = serde_json::from_value(wire).unwrap();
    assert_eq!(back, blog);

    // Pins: as incumbent-a and home-a would pin.
    let sites = Component::began("sites", Kind::Capability)
        .entry("1.2.3", "Deploy records.")
        .breaking(
            "2.0.0",
            "site_deploy takes a site name.",
            "Name the site in each call.",
        );
    let carried = vec![sites.clone(), blog.clone(), began.clone()];
    let pins = |p: &[(&str, &str)]| -> BTreeMap<String, String> {
        p.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    };
    let incumbent = pins(&[("sites", "=1.2.3"), ("blog", "=2.0.1")]);
    let home_a = pins(&[("sites", "2.0"), ("blog", "3")]);
    assert!(pin_problems(&incumbent, &carried).is_empty());
    assert!(pin_problems(&home_a, &carried).is_empty());

    let st = pin_status(&incumbent, &carried);
    assert_eq!(st.len(), 2);
    assert_eq!(st[0].component, "blog", "in name order");
    assert_eq!(st[0].state, PinState::Ok);
    assert_eq!(
        st[0].selected.as_deref(),
        Some("2.0.1"),
        "an older served template"
    );
    assert_eq!(st[1].component, "sites");
    assert_eq!(st[1].state, PinState::Held, "one live sites version, 2.0.0");
    assert_eq!(st[1].work.len(), 1);
    assert_eq!(st[1].work[0].version, "2.0.0");
    assert!(st[1].note.contains("refuse"));
    let st = pin_status(&home_a, &carried);
    assert!(st.iter().all(|s| s.state == PinState::Ok));
    assert_eq!(st[0].selected.as_deref(), Some("3.0.0"));

    let odd = pins(&[("nope", "^1"), ("blog", "latest")]);
    let problems = pin_problems(&odd, &carried);
    assert!(
        problems
            .iter()
            .any(|p| p.at == Some(Location::path("pins.nope"))
                && p.code == "version.unknown"
                && p.message.contains("blog, instances, sites"))
    );
    assert!(
        problems
            .iter()
            .any(|p| p.at == Some(Location::path("pins.blog"))
                && p.code == "version.requirement"
                && p.message.contains("not a requirement"))
    );
    let st = pin_status(&odd, &carried);
    assert_eq!(st[0].state, PinState::Invalid);
    assert_eq!(st[1].state, PinState::Unknown);

    // Upgrades: what each pin needs to reach the newest version, breaking work oldest first.
    let up = upgrade(&incumbent, &carried);
    assert_eq!(up.len(), 2);
    assert_eq!(up[0].component, "blog");
    assert_eq!(up[0].from.as_deref(), Some("2.0.1"));
    assert_eq!(up[0].to, "3.0.0");
    assert_eq!(up[0].suggested, "^3.0.0");
    assert_eq!(up[0].work.len(), 1);
    assert_eq!(up[0].work[0].version, "3.0.0");
    assert!(
        up[0].work[0]
            .migration
            .as_deref()
            .unwrap()
            .contains("aliases")
    );
    assert_eq!(up[1].component, "sites");
    assert_eq!(up[1].from, None, "held: nothing served allows =1.2.3");
    assert_eq!(up[1].work[0].version, "2.0.0");
    assert!(
        upgrade(&home_a, &carried).is_empty(),
        "already on the newest"
    );
    let old = pins(&[("blog", "^1")]);
    let up = upgrade(&old, &carried);
    let work: Vec<&str> = up[0].work.iter().map(|e| e.version.as_str()).collect();
    assert_eq!(
        work,
        ["2.0.0", "3.0.0"],
        "both breaking entries, oldest first"
    );
    assert_eq!(up[0].from.as_deref(), Some("1.1.0"));
    let safe = pins(&[("sites", "=2.0.0")]);
    assert!(upgrade(&safe, &carried).is_empty());
    let patch = pins(&[("blog", "=2.0.1")]);
    let one = vec![Component::began("blog", Kind::Template).entry("1.0.1", "Fix.")];
    let up = upgrade(&pins(&[("blog", "=1.0.0")]), &one);
    assert!(up[0].work.is_empty(), "a fix needs no work");
    assert!(
        upgrade(&patch, &one).is_empty(),
        "held above what is served: nothing to move up to"
    );
}

#[test]
fn changelogs_and_the_version_macro() {
    use pigeon_kit_version::{Changelog, Version, version};

    const V: Version = version!();
    assert_eq!(V.to_string(), env!("CARGO_PKG_VERSION"));

    // This crate's own changelog keeps the rules.
    let own = Changelog::parse("CHANGELOG.toml", include_str!("../CHANGELOG.toml")).unwrap();
    assert!(
        own.problems("kit.version", env!("CARGO_PKG_VERSION"))
            .is_empty()
    );

    let text = r#"
[[entry]]
version = "0.2.0"
breaking = true
summary = "Typed options."
migration = "Rename max to max_bytes."

[[entry]]
version = "0.1.0"
summary = "First."
"#;
    let log = Changelog::parse("CHANGELOG.toml", text).unwrap();
    assert_eq!(log.newest().unwrap().version, "0.2.0");
    assert!(log.problems("x", "0.2.0").is_empty());
    assert!(
        log.problems("x", "0.3.0")
            .iter()
            .any(|p| p.message.contains("newest changelog entry"))
    );
    // Below 1.0, a non-breaking MINOR bump breaks the rules.
    let silent = text.replace("breaking = true\n", "");
    let log = Changelog::parse("CHANGELOG.toml", &silent).unwrap();
    assert!(
        log.problems("x", "0.2.0")
            .iter()
            .any(|p| p.code == "version.changelog" && p.message.contains("marked breaking"))
    );
    let bad = Changelog::parse("CHANGELOG.toml", "[[entry]]\nversion = 1\n").unwrap_err();
    assert_eq!(bad.codes(), ["version.changelog"]);
    assert!(matches!(
        bad.iter().next().unwrap().at,
        Some(Location::File { line: 2, .. })
    ));
    let r: pigeon_kit_version::Requirement = serde_json::from_value(json!("^1.2")).unwrap();
    assert_eq!(serde_json::to_value(&r).unwrap(), json!("^1.2"));
    assert_eq!(Version::new(1, 2, 3).caret().to_string(), "^1.2.3");
}
