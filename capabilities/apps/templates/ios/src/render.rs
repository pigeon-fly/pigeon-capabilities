//! The files that make the shell in `app/` one space's app.

use pigeon_kit::problem::{Problem, Problems};
use serde_json::{Value, json};

use crate::{codes, icon::check_icon};

/// The contract version the app's settings are written for (docs/apps.md, "The contract").
pub const CONTRACT: u32 = 1;

/// The accent of an app that names none, light and dark: the console's.
const ACCENT: (&str, &str) = ("#b03a6a", "#e07fa8");

/// One app, at one version and build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppBuild {
    /// The space's id.
    pub space: String,
    /// What the home screen shows under the icon.
    pub name: String,
    pub bundle_id: String,
    pub team_id: String,
    /// What people see: up to three numbers, `1.2.3`.
    pub version: String,
    /// Apple's build number, higher at each upload.
    pub build: u64,
    /// This repository's commit the app is built from.
    pub source: String,
    /// The space's own origin, `https://` and a host name; asked for with `sign_in`.
    pub origin: Option<String>,
    pub sign_in: bool,
    pub push: bool,
    /// `#rrggbb`.
    pub accent: Option<String>,
    /// A PNG [`check_icon`] accepts.
    pub icon: Vec<u8>,
}

/// One file, to write over `app/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Relative to `app/`, with `/` between folders.
    pub path: String,
    pub bytes: Vec<u8>,
}

/// The files of `app`, or everything wrong with it.
///
/// `project.yml` is written as JSON, which is YAML too, so a value never changes its structure.
/// What JSON cannot make safe is refused: `$`, which Xcode expands in build settings and in
/// Info.plist, and control characters.
pub fn render(app: &AppBuild) -> Result<Vec<File>, Problems> {
    let problems = check(app);
    if problems.has_errors() {
        return Err(problems);
    }
    let assets = "Pigeon/Assets.xcassets";
    Ok(vec![
        text("Pigeon/Pigeon.json", &settings(app)),
        text("project.yml", &project(app)),
        text(
            &format!("{assets}/AccentColor.colorset/Contents.json"),
            &accent(app.accent.as_deref()),
        ),
        File {
            path: format!("{assets}/AppIcon.appiconset/AppIcon.png"),
            bytes: app.icon.clone(),
        },
        // The app cannot draw its own app icon, so the picture is an image of its own too.
        File {
            path: format!("{assets}/Mark.imageset/Mark.png"),
            bytes: app.icon.clone(),
        },
    ])
}

fn text(path: &str, value: &Value) -> File {
    // `{:#}` is serde_json's pretty form.
    File {
        path: path.to_owned(),
        bytes: format!("{value:#}\n").into_bytes(),
    }
}

/// `Pigeon.json`, the app's settings in its bundle. An app nobody signs in to has no origin, so
/// it has nowhere to call.
fn settings(app: &AppBuild) -> Value {
    json!({
        "contract": CONTRACT,
        "space": app.space,
        "name": app.name,
        "version": app.version,
        "build": app.build,
        "source": app.source,
        "origin": app.origin.as_deref().filter(|_| app.sign_in),
        "sign_in": app.sign_in,
        "push": app.push,
    })
}

/// XcodeGen's `project.yml`: what this app adds to `base.yml`.
fn project(app: &AppBuild) -> Value {
    let mut target = json!({
        "info": { "properties": { "CFBundleDisplayName": app.name } },
        "settings": { "base": {
            "PRODUCT_BUNDLE_IDENTIFIER": app.bundle_id,
            "DEVELOPMENT_TEAM": app.team_id,
            "MARKETING_VERSION": app.version,
            "CURRENT_PROJECT_VERSION": app.build.to_string(),
        } },
    });
    let mut entitlements = serde_json::Map::new();
    if let Some(host) = app.origin.as_deref().filter(|_| app.sign_in).and_then(host) {
        entitlements.insert(
            "com.apple.developer.associated-domains".into(),
            json!([format!("webcredentials:{host}"), format!("applinks:{host}")]),
        );
    }
    if app.push {
        // TestFlight and the App Store use Apple's production service.
        entitlements.insert("aps-environment".into(), json!("production"));
    }
    if !entitlements.is_empty() {
        target["entitlements"] = json!({
            "path": "Support/Pigeon.entitlements",
            "properties": entitlements,
        });
    }
    json!({
        "include": ["base.yml"],
        "targets": {
            "Pigeon": target,
            "PigeonTests": { "settings": { "base": {
                "PRODUCT_BUNDLE_IDENTIFIER": format!("{}.tests", app.bundle_id),
            } } },
        },
    })
}

/// The accent's colour set: one colour in both modes when the space names it.
fn accent(named: Option<&str>) -> Value {
    let (light, dark) = named.map_or(ACCENT, |c| (c, c));
    json!({
        "colors": [
            { "idiom": "universal", "color": colour(light) },
            {
                "idiom": "universal",
                "appearances": [{ "appearance": "luminosity", "value": "dark" }],
                "color": colour(dark),
            },
        ],
        "info": { "author": "xcode", "version": 1 },
    })
}

/// `#rrggbb` (checked) as an asset catalogue writes it.
fn colour(hex: &str) -> Value {
    let part = |at: usize| format!("0x{}", hex[at..at + 2].to_ascii_uppercase());
    json!({
        "color-space": "srgb",
        "components": { "red": part(1), "green": part(3), "blue": part(5), "alpha": "1.000" },
    })
}

/// Everything wrong with `app`.
fn check(app: &AppBuild) -> Problems {
    let mut problems = Problems::new();
    let mut refuse = |ok: bool, code: pigeon_kit::problem::Code, at: &str, message: &str| {
        if !ok {
            problems.push(Problem::error(code, message).at_path(at));
        }
    };
    refuse(
        name_ok(&app.name),
        codes::NAME,
        "name",
        "the name is 1 to 60 characters with no `$`, no control or invisible character and no space around it",
    );
    refuse(
        pigeon_kit::address::valid_space_id(&app.space),
        codes::ID,
        "space",
        "the space's id is not one a record allows",
    );
    refuse(
        bundle_id_ok(&app.bundle_id),
        codes::ID,
        "bundle_id",
        "the bundle id is two or more parts of letters, digits and `-` joined by `.`, such as test.example.app",
    );
    refuse(
        app.team_id.len() == 10
            && app
                .team_id
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
        codes::ID,
        "team_id",
        "the team id is 10 capital letters and digits",
    );
    refuse(
        version_ok(&app.version),
        codes::VERSION,
        "version",
        "the version is one to three numbers joined by `.`, such as 0.1.0",
    );
    refuse(
        app.build > 0,
        codes::VERSION,
        "build",
        "the build number starts at 1",
    );
    refuse(
        app.source.len() == 40
            && app
                .source
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        codes::VERSION,
        "source",
        "the source is a commit: 40 lowercase hex characters",
    );
    match app.origin.as_deref() {
        Some(o) => refuse(
            host(o).is_some(),
            codes::ORIGIN,
            "origin",
            "the origin is https:// and a lowercase host name, with no port or path",
        ),
        None => refuse(
            !app.sign_in,
            codes::ORIGIN,
            "origin",
            "signing in needs the space's origin",
        ),
    }
    refuse(
        app.sign_in || !app.push,
        codes::PUSH,
        "push",
        "pushes need sign_in: a device is registered by its signed-in person",
    );
    refuse(
        app.accent.as_deref().is_none_or(accent_ok),
        codes::ACCENT,
        "accent",
        "the accent is a colour such as #3366ff",
    );
    problems.extend(check_icon(&app.icon).0.into_iter().map(|p| p.under("icon")));
    problems
}

fn name_ok(name: &str) -> bool {
    (1..=60).contains(&name.chars().count())
        && name.trim() == name
        && !name.chars().any(|c| {
            c == '$'
                || c.is_control()
                // Line and paragraph separators (YAML breaks a line at them), the marks that
                // reorder text, and those that show nothing. The zero-width joiner stays: emoji
                // are made with it.
                || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
                    | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}')
        })
}

fn bundle_id_ok(id: &str) -> bool {
    id.len() <= 155
        && id.split('.').count() >= 2
        && id.split('.').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn version_ok(version: &str) -> bool {
    version.split('.').count() <= 3
        && version.split('.').all(|n| {
            (1..=6).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_digit())
                && (n == "0" || !n.starts_with('0'))
        })
}

fn accent_ok(accent: &str) -> bool {
    accent.len() == 7
        && accent.starts_with('#')
        && accent[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// The host of `https://<host>` and nothing after it: what an associated domain and the sign-in
/// callback can name.
fn host(origin: &str) -> Option<&str> {
    let host = origin.strip_prefix("https://")?;
    (host.contains('.') && pigeon_kit::address::valid_platform(host)).then_some(host)
}
