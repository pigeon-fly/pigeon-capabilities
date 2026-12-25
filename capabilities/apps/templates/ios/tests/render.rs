//! What `render` writes, and what it refuses.

mod common;

use common::example;
use pigeon_ios::{AppBuild, File, check_icon, codes, render};
use serde_json::{Value, json};

fn signed_in() -> AppBuild {
    AppBuild {
        origin: Some("https://home.example.test".into()),
        sign_in: true,
        push: true,
        accent: Some("#3366fF".into()),
        ..example()
    }
}

fn file<'a>(files: &'a [File], path: &str) -> &'a [u8] {
    &files.iter().find(|f| f.path == path).expect(path).bytes
}

fn parsed(app: &AppBuild, path: &str) -> Value {
    let files = render(app).expect("it renders");
    serde_json::from_slice(file(&files, path)).expect("JSON")
}

/// The codes of what `change` breaks.
fn refused(change: impl FnOnce(&mut AppBuild)) -> Vec<String> {
    let mut app = signed_in();
    change(&mut app);
    match render(&app) {
        Ok(_) => Vec::new(),
        Err(p) => p.0.iter().map(|p| p.code.to_string()).collect(),
    }
}

#[test]
fn the_checked_in_example_is_up_to_date() {
    let files = render(&example()).expect("it renders");
    let checked_in: [(&str, &[u8]); 5] = [
        (
            "Pigeon/Pigeon.json",
            include_bytes!("../app/Pigeon/Pigeon.json"),
        ),
        ("project.yml", include_bytes!("../app/project.yml")),
        (
            "Pigeon/Assets.xcassets/AccentColor.colorset/Contents.json",
            include_bytes!("../app/Pigeon/Assets.xcassets/AccentColor.colorset/Contents.json"),
        ),
        (
            "Pigeon/Assets.xcassets/AppIcon.appiconset/AppIcon.png",
            include_bytes!("../app/Pigeon/Assets.xcassets/AppIcon.appiconset/AppIcon.png"),
        ),
        (
            "Pigeon/Assets.xcassets/Mark.imageset/Mark.png",
            include_bytes!("../app/Pigeon/Assets.xcassets/Mark.imageset/Mark.png"),
        ),
    ];
    assert_eq!(files.len(), checked_in.len());
    for (path, bytes) in checked_in {
        assert!(
            file(&files, path) == bytes,
            "app/{path} is out of date: cargo run -p pigeon-ios --example example"
        );
    }
}

#[test]
fn the_empty_app_has_nowhere_to_call_and_no_entitlements() {
    let mut app = example();
    app.origin = Some("https://home.example.test".into());
    assert_eq!(
        parsed(&app, "Pigeon/Pigeon.json"),
        json!({
            "contract": 1, "space": "home-a", "name": "Example", "version": "0.1.0", "build": 1,
            "source": "0".repeat(40), "origin": null, "sign_in": false, "push": false,
        })
    );
    let project = parsed(&app, "project.yml");
    assert!(project["targets"]["Pigeon"].get("entitlements").is_none());
}

#[test]
fn signing_in_and_pushes_each_bring_their_entitlement() {
    let project = parsed(&signed_in(), "project.yml");
    let target = &project["targets"]["Pigeon"];
    assert_eq!(
        target["entitlements"]["properties"],
        json!({
            "com.apple.developer.associated-domains":
                ["webcredentials:home.example.test", "applinks:home.example.test"],
            "aps-environment": "production",
        })
    );
    assert_eq!(
        target["settings"]["base"],
        json!({
            "PRODUCT_BUNDLE_IDENTIFIER": "test.example.app",
            "DEVELOPMENT_TEAM": "0000000000",
            "MARKETING_VERSION": "0.1.0",
            "CURRENT_PROJECT_VERSION": "1",
        })
    );
    let mut app = signed_in();
    app.push = false;
    let project = parsed(&app, "project.yml");
    let properties = &project["targets"]["Pigeon"]["entitlements"]["properties"];
    assert!(properties.get("aps-environment").is_none());
}

#[test]
fn the_accent_is_split_into_its_parts() {
    let set = parsed(
        &signed_in(),
        "Pigeon/Assets.xcassets/AccentColor.colorset/Contents.json",
    );
    assert_eq!(
        set["colors"][1]["color"]["components"],
        json!({ "red": "0x33", "green": "0x66", "blue": "0xFF", "alpha": "1.000" })
    );
}

/// A name full of YAML, JSON and plist syntax stays one string in both files.
#[test]
fn a_name_cannot_change_a_file() {
    let names = [
        "\"}, \"include\": [\"x.yml\"], \"a\": {\"",
        "a: b # c",
        "- &a *b !c %d @e `f`",
        "</string><key>x</key>",
        "back\\slash \\\" \\u0024(X)",
        "Zoë's 家 👩‍🚀",
        "yes",
        "1.0",
        "{{ {% ${{",
    ];
    let plain = parsed(&example(), "project.yml");
    for name in names {
        let mut app = example();
        app.name = name.into();
        if name.contains('$') {
            assert!(render(&app).is_err(), "{name}");
            continue;
        }
        let mut project = parsed(&app, "project.yml");
        let shown = &mut project["targets"]["Pigeon"]["info"]["properties"]["CFBundleDisplayName"];
        assert_eq!(shown, name);
        *shown = json!("Example");
        assert_eq!(project, plain, "{name}");
        assert_eq!(parsed(&app, "Pigeon/Pigeon.json")["name"], name);
    }
}

#[test]
fn names_that_no_file_can_hold_are_refused() {
    for name in [
        "",
        " ",
        " Example",
        "two\nlines",
        "tab\there",
        "$(HOME)",
        "${HOME}",
        "a\u{85}b",
        "a\u{2028}b",
        "a\u{202e}b",
        "a\u{200b}b",
        "\0",
        &"x".repeat(61),
    ] {
        assert_eq!(refused(|a| a.name = name.into()), ["ios.name"], "{name:?}");
    }
}

#[test]
fn ids_versions_and_colours_are_checked() {
    for id in ["app", "a..b", "a.b$(X)", "a.b\n", "a.b c", "a.é", ""] {
        assert_eq!(refused(|a| a.bundle_id = id.into()), ["ios.id"], "{id:?}");
    }
    for id in ["", "00000", "abcdefghij", "000000000\n"] {
        assert_eq!(refused(|a| a.team_id = id.into()), ["ios.id"], "{id:?}");
    }
    assert_eq!(refused(|a| a.space = "Home A".into()), ["ios.id"]);
    for v in ["", "1.", "1.2.3.4", "v1", "01", "1.0-beta", "1 "] {
        assert_eq!(refused(|a| a.version = v.into()), ["ios.version"], "{v:?}");
    }
    for v in ["1", "1.0", "10.20.300"] {
        assert!(refused(|a| a.version = v.into()).is_empty(), "{v:?}");
    }
    assert_eq!(refused(|a| a.build = 0), ["ios.version"]);
    assert_eq!(refused(|a| a.source = "main".into()), ["ios.version"]);
    for c in ["red", "#fff", "#3366f\n", "#3366é", "3366ff0"] {
        assert_eq!(
            refused(|a| a.accent = Some(c.into())),
            ["ios.accent"],
            "{c:?}"
        );
    }
}

#[test]
fn an_origin_is_a_host_alone() {
    for origin in [
        "http://home.example.test",
        "https://home.example.test/",
        "https://home.example.test:8443",
        "https://a@home.example.test",
        "https://Home.example.test",
        "https://localhost",
        "https://",
    ] {
        assert_eq!(
            refused(|a| a.origin = Some(origin.into())),
            ["ios.origin"],
            "{origin}"
        );
    }
    assert_eq!(refused(|a| a.origin = None), ["ios.origin"]);
    assert_eq!(refused(|a| a.sign_in = false), ["ios.push"]);
}

#[test]
fn every_problem_is_reported_at_its_field() {
    let mut app = signed_in();
    app.name = String::new();
    app.build = 0;
    app.icon = Vec::new();
    let problems = render(&app).expect_err("it is refused");
    let at: Vec<String> = problems
        .0
        .iter()
        .filter_map(|p| p.at.as_ref().map(ToString::to_string))
        .collect();
    assert_eq!(at, ["name", "build", "icon"]);
}

/// A PNG of these chunks. Checksums are zero: they are not read.
fn png(width: u32, height: u32, colour: u8, chunks: &[&[u8; 4]]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, colour, 0, 0, 0]);
    let mut add = |kind: &[u8; 4], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(body);
        out.extend([0; 4]);
    };
    add(b"IHDR", &ihdr);
    for kind in chunks {
        add(kind, b"");
    }
    out
}

#[test]
fn an_icon_is_1024_square_and_opaque() {
    let whole: &[&[u8; 4]] = &[b"IDAT", b"IEND"];
    assert!(check_icon(&example().icon).is_empty());
    for colour in [0, 2, 3] {
        assert!(check_icon(&png(1024, 1024, colour, whole)).is_empty());
    }
    let bad = [
        ("size", png(1024, 1023, 2, whole)),
        ("size", png(512, 512, 2, whole)),
        ("alpha", png(1024, 1024, 6, whole)),
        ("alpha", png(1024, 1024, 4, whole)),
        ("tRNS", png(1024, 1024, 3, &[b"tRNS", b"IDAT", b"IEND"])),
        ("no data", png(1024, 1024, 2, &[b"IEND"])),
        ("cut off", png(1024, 1024, 2, &[b"IDAT"])),
        ("colour", png(1024, 1024, 5, whole)),
        ("empty", Vec::new()),
        ("JPEG", vec![0xff, 0xd8, 0xff, 0xe0]),
        ("too large", vec![0; pigeon_ios::icon::MAX_BYTES + 1]),
    ];
    for (why, bytes) in bad {
        let problems = check_icon(&bytes);
        assert_eq!(problems.0.len(), 1, "{why}");
        assert_eq!(problems.0[0].code, codes::ICON, "{why}");
    }
    // A length past the end of the file.
    let mut lying = png(1024, 1024, 2, whole);
    lying[33..37].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(check_icon(&lying).0.len(), 1);
}
