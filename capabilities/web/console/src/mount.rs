//! Where the console is mounted (design.md, "On or off, in the record"): its options, and the
//! checks that place it, through `web.routes`.
//!
//! ```toml
//! [capabilities."web.console"]
//! pin     = "^1"
//! options = { mount = "subdomain", subdomain = "console" }   # console.example.test
//! # or
//! options = { mount = "path", path = "/console/" }            # example.test/console/
//! ```
//!
//! - **Off by default**: no selection, no console, no routes, no console sign-in (headless).
//! - **A subdomain is the default mount** (open question 17, decided): its own origin, so its
//!   cookie can be `__Host-` and never reaches the public site, and its CSP is its own.
//! - The checks are `web.routes`': the subdomain is a valid label in one of the space's own
//!   zones (`console.zone`); a path does not clash with another route
//!   (`console.path_taken`); a path mount needs every site on that host script-free
//!   (`console.shared_origin_scripts`). On a borrowed name only a path mount is possible.

use std::collections::BTreeSet;

use pigeon_kit::options::{OptionSpec, resolve};
use pigeon_kit::{Problems, codes as kit_codes};
use pigeon_web_routes::{Compiled, ConsoleMount, Host, Table, Target, compile, shared_origin};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The default subdomain label.
pub const SUBDOMAIN: &str = "console";
/// The default path.
pub const PATH: &str = "/console/";

/// The console's options, as its declaration offers them.
pub fn options() -> Vec<OptionSpec> {
    vec![
        OptionSpec::enumeration("mount", &["subdomain", "path"])
            .default("subdomain")
            .hint("Its own origin (a subdomain, the default) or a path on a site's host."),
        OptionSpec::string("subdomain")
            .default(SUBDOMAIN)
            .hint("The label under the zone, for a subdomain mount."),
        OptionSpec::string("path")
            .default(PATH)
            .hint("The path, for a path mount; the host's sites must be script-free."),
        OptionSpec::string("zone")
            .optional()
            .hint("The zone of a subdomain mount; the primary when unset."),
        OptionSpec::string("host")
            .optional()
            .hint("The host of a path mount; the primary zone when unset."),
    ]
}

/// The mount the options describe, checked against the declared option specs.
pub fn from_options(options: &Map<String, Value>) -> Result<ConsoleMount, Problems> {
    let values = resolve(&self::options(), &Value::Object(options.clone()))?;
    let s = |k: &str| values.get(k).and_then(Value::as_str).map(str::to_owned);
    Ok(match s("mount").as_deref() {
        Some("path") => ConsoleMount::Path {
            path: s("path").unwrap_or_else(|| PATH.into()),
            host: s("host"),
        },
        _ => ConsoleMount::Subdomain {
            subdomain: s("subdomain").unwrap_or_else(|| SUBDOMAIN.into()),
            zone: s("zone"),
        },
    })
}

/// Where a console answers, once its table checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    /// `console.example.test`, or the site's host for a path mount.
    pub host: String,
    /// `/` on a subdomain; `/console/` on a path.
    pub path: String,
    /// `https://console.example.test`.
    pub origin: String,
    /// The zone the host is in: the RP ID of its passkeys.
    pub zone: String,
    /// The zone is a name borrowed from another space.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub borrowed: bool,
    /// Its own origin, or one shared with sites.
    pub own_origin: bool,
}

/// The host and path the console is mounted at in a compiled table.
fn console_mount(compiled: &Compiled) -> Option<(String, String, bool)> {
    compiled.hosts.iter().find_map(|(host, h)| match h {
        Host::Served { mounts, .. } => mounts
            .iter()
            .find(|m| m.target == Target::Console)
            .map(|m| (host.clone(), m.path.clone(), mounts.len() == 1)),
        Host::Redirect(_) => None,
    })
}

/// Places the console of `table`: `None` when the space is headless. `scripted` names the
/// sites whose builds run a script. Every problem `web.routes` finds is answered.
pub fn place(table: &Table, scripted: &BTreeSet<String>) -> Result<Option<Placed>, Problems> {
    let compiled = compile(table)?;
    if table.console.is_none() {
        return Ok(None);
    }
    shared_origin(&compiled, scripted).check()?;
    let (host, path, alone) = console_mount(&compiled).ok_or_else(|| {
        Problems::one(pigeon_kit::Problem::error(
            kit_codes::console::ZONE,
            "the console has no host in the table",
        ))
    })?;
    let zone = compiled.zone_of(&host).ok_or_else(|| {
        Problems::one(pigeon_kit::Problem::error(
            kit_codes::console::ZONE,
            format!("{host} is in none of the space's zones"),
        ))
    })?;
    Ok(Some(Placed {
        origin: format!("https://{host}"),
        own_origin: path == "/" && alone,
        zone: zone.name.clone(),
        borrowed: zone.borrowed(),
        host,
        path,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table(console: Value) -> Table {
        serde_json::from_value(json!({
            "zone": [{"name": "example.test", "primary": true}],
            "route": [{"hosts": ["example.test"], "path": "/", "site": "main"}],
            "console": console,
        }))
        .unwrap()
    }

    #[test]
    fn options_default_to_a_subdomain() {
        let m = from_options(&Map::new()).unwrap();
        assert_eq!(
            m,
            ConsoleMount::Subdomain {
                subdomain: "console".into(),
                zone: None
            }
        );
        let m = from_options(json!({"mount": "path"}).as_object().unwrap()).unwrap();
        assert!(matches!(m, ConsoleMount::Path { path, .. } if path == "/console/"));
        assert_eq!(
            from_options(json!({"mount": "side"}).as_object().unwrap())
                .unwrap_err()
                .codes(),
            ["options.choice"]
        );
    }

    #[test]
    fn placed() {
        let p = place(&table(json!({"mount": "subdomain"})), &BTreeSet::new())
            .unwrap()
            .unwrap();
        assert_eq!(p.origin, "https://console.example.test");
        assert_eq!(
            (p.zone.as_str(), p.path.as_str(), p.own_origin),
            ("example.test", "/", true)
        );
        let p = place(
            &table(json!({"mount": "path", "path": "/console/"})),
            &BTreeSet::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (p.host.as_str(), p.path.as_str(), p.own_origin),
            ("example.test", "/console/", false)
        );
        let scripted: BTreeSet<String> = ["main".to_owned()].into();
        assert_eq!(
            place(&table(json!({"mount": "path"})), &scripted)
                .unwrap_err()
                .codes(),
            ["console.shared_origin_scripts"]
        );
        assert!(place(&table(json!({"mount": "subdomain"})), &scripted).is_ok());
        let mut t = table(json!(null));
        t.console = None;
        assert_eq!(place(&t, &BTreeSet::new()).unwrap(), None);
    }
}
