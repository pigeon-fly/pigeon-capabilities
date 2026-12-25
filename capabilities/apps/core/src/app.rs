//! `.pigeon/app.toml`: what the app shows, as the space's repository says it.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// Where a space's repository says what its app shows.
pub const APP_TOML: &str = ".pigeon/app.toml";

/// The most characters a name may have: App Store Connect's own limit.
pub const NAME_MAX: usize = 30;

/// The accent of an app that sets none.
pub const DEFAULT_ACCENT: &str = "#3366ff";

/// `.pigeon/app.toml`, read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    /// The name under the icon.
    pub name: String,
    /// The version people see: `0.1.0`.
    pub version: String,
    /// The icon's path in the repository.
    pub icon: String,
    /// The accent colour, `#rrggbb`.
    #[serde(default = "default_accent")]
    pub accent: String,
}

fn default_accent() -> String {
    DEFAULT_ACCENT.to_owned()
}

impl App {
    /// Reads and checks the file's text.
    pub fn parse(text: &str) -> Result<App, Problems> {
        let app: App = toml::from_str(text).map_err(|e| {
            Problems::one(Problem::error(codes::TOML, e.message().to_owned()).at_path(APP_TOML))
        })?;
        app.check().under(APP_TOML).into_result(app)
    }

    /// Every value the app does not take.
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut bad = |path: &str, why: &str| {
            out.push(Problem::error(codes::TOML, why).at_path(path));
        };
        if !valid_name(&self.name) {
            bad(
                "name",
                "a name is 1 to 30 characters, with no control character and no space at either end",
            );
        }
        if !valid_version(&self.version) {
            bad(
                "version",
                "a version is one to three numbers with dots, such as 0.1.0",
            );
        }
        if !valid_icon_path(&self.icon) {
            bad("icon", "the icon is a .png file inside the repository");
        }
        if !valid_accent(&self.accent) {
            bad("accent", "an accent is #rrggbb");
        }
        out
    }
}

/// Whether `s` can be the app's name.
pub fn valid_name(s: &str) -> bool {
    (1..=NAME_MAX).contains(&s.chars().count()) && s.trim() == s && !s.chars().any(char::is_control)
}

/// Whether `s` is a version App Store Connect takes: one to three numbers, at most 18
/// characters, no number with a leading zero.
pub fn valid_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    s.len() <= 18
        && (1..=3).contains(&parts.len())
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
}

/// Whether `s` is `#` and six lowercase or uppercase hex digits.
pub fn valid_accent(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether `s` names a `.png` inside the repository: relative, no `.` or `..` segment.
fn valid_icon_path(s: &str) -> bool {
    s.len() <= 200
        && s.ends_with(".png")
        && !s.contains('\\')
        && !s.chars().any(char::is_control)
        && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Whether `s` is a git commit's full id.
pub fn valid_commit(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `s` is a SHA-256 in hex.
pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "name = \"Example\"\nversion = \"0.1.0\"\nicon = \"app/icon.png\"\n";

    #[test]
    fn the_least_it_says_reads_with_the_default_accent() {
        let a = App::parse(GOOD).expect("reads");
        assert_eq!(a.accent, DEFAULT_ACCENT);
        assert_eq!(a.name, "Example");
    }

    #[test]
    fn each_bad_value_is_named() {
        let cases = [
            (GOOD.replace("Example", ""), "name"),
            (GOOD.replace("Example", " Example"), "name"),
            (GOOD.replace("Example", &"x".repeat(31)), "name"),
            (GOOD.replace("0.1.0", "0.1"), ""),
            (GOOD.replace("0.1.0", "0.1.0.0"), "version"),
            (GOOD.replace("0.1.0", "v1"), "version"),
            (GOOD.replace("0.1.0", "1.02"), "version"),
            (GOOD.replace("app/icon.png", "../icon.png"), "icon"),
            (GOOD.replace("app/icon.png", "/icon.png"), "icon"),
            (GOOD.replace("app/icon.png", "app/icon.jpg"), "icon"),
            (format!("{GOOD}accent = \"blue\"\n"), "accent"),
        ];
        for (text, path) in cases {
            match App::parse(&text) {
                Ok(_) => assert!(path.is_empty(), "{text}"),
                Err(p) => {
                    assert_eq!(p.codes(), ["apps.toml"], "{text}");
                    assert!(p.to_string().contains(path) && !path.is_empty(), "{p}");
                }
            }
        }
    }

    #[test]
    fn a_key_it_does_not_know_is_refused() {
        let p = App::parse(&format!("{GOOD}team = \"x\"\n")).expect_err("refused");
        assert_eq!(p.codes(), ["apps.toml"]);
    }
}
