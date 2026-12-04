//! What `spaces.plan` needs to serve a console (design.md, "The space serves it"): the bundle
//! to install, the route on the space's one Worker, the OAuth client of the platform for its
//! origin, and the passkey relying party for its domain. A headless space needs none of it:
//! the CLI is its entry point, and a small fixed ceremony page of the platform takes its
//! passkeys.

use std::collections::BTreeSet;

use pigeon_identity_oauth::ConsoleClient;
use pigeon_identity_passkeys::RelyingParty;
use pigeon_kit::Problems;
use pigeon_web_routes::Table;
use serde::{Deserialize, Serialize};

use crate::mount::{Placed, place};

/// The template and variant the console is built from.
pub const TEMPLATE: &str = "site";
pub const VARIANT: &str = "console";

/// The bundle to install into the space's account: `site`'s `console` variant at the pin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub template: String,
    pub variant: String,
    /// The space's pin of `web.console` (`^1`): upgrading it is a plan, approved.
    pub pin: String,
}

/// The session cookie: `__Host-` on its own origin (never sent to the site), `__Secure-` and
/// scoped to its path when it shares a site's origin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub path: String,
}

/// Everything `spaces.plan` needs to serve the console.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanInputs {
    pub placed: Placed,
    pub bundle: Bundle,
    /// The OAuth client of the platform for this origin, with its one exact redirect.
    pub oauth: ConsoleClient,
    /// The relying party its passkeys are made for: the zone, with this one origin.
    pub passkeys: RelyingParty,
    pub cookie: Cookie,
    /// The page talks only to its own host: the space's Worker keeps the OAuth tokens in an
    /// HttpOnly cookie and forwards calls to the platform under `api`.
    pub api: String,
    /// A DNS name to make, for a subdomain mount on an own zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<String>,
}

/// How a space is reached: through its console, or headless through the CLI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "console", rename_all = "snake_case")]
pub enum Served {
    On(Box<PlanInputs>),
    /// No console: no routes, no console sign-in. `pigeon` reads and proposes; `approve` and
    /// `secret set` take the passkey on the platform's ceremony page.
    Headless {
        space: String,
    },
}

/// The plan inputs of `space`'s console from its table, or [`Served::Headless`].
pub fn plan_inputs(
    space: &str,
    table: &Table,
    scripted: &BTreeSet<String>,
    pin: &str,
) -> Result<Served, Problems> {
    let Some(placed) = place(table, scripted)? else {
        return Ok(Served::Headless {
            space: space.to_owned(),
        });
    };
    let oauth = ConsoleClient::new(&placed.origin, &placed.path)?;
    let passkeys = RelyingParty::for_console(&placed.zone, &placed.origin)?;
    let cookie = if placed.own_origin {
        Cookie {
            name: "__Host-pigeon_console".into(),
            path: "/".into(),
        }
    } else {
        Cookie {
            name: "__Secure-pigeon_console".into(),
            path: placed.path.clone(),
        }
    };
    let dns = (placed.path == "/" && !placed.borrowed).then(|| placed.host.clone());
    Ok(Served::On(Box::new(PlanInputs {
        api: format!("{}api/", placed.path),
        bundle: Bundle {
            template: TEMPLATE.into(),
            variant: VARIANT.into(),
            pin: pin.to_owned(),
        },
        oauth,
        passkeys,
        cookie,
        dns,
        placed,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_subdomain_and_a_path() {
        let t: Table = serde_json::from_value(json!({
            "zone": [{"name": "example.test", "primary": true}],
            "route": [{"hosts": ["example.test"], "path": "/", "site": "main"}],
            "console": {"mount": "subdomain"},
        }))
        .unwrap();
        let Served::On(p) = plan_inputs("home-a", &t, &BTreeSet::new(), "^1").unwrap() else {
            panic!("headless");
        };
        assert_eq!(
            p.oauth.redirect_uri,
            "https://console.example.test/callback"
        );
        assert_eq!(p.passkeys.id, "example.test");
        assert_eq!(p.cookie.name, "__Host-pigeon_console");
        assert_eq!(p.api, "/api/");
        assert_eq!(p.dns.as_deref(), Some("console.example.test"));
        let mut t = t;
        t.console = Some(pigeon_web_routes::ConsoleMount::Path {
            path: "/console/".into(),
            host: None,
        });
        let Served::On(p) = plan_inputs("home-a", &t, &BTreeSet::new(), "^1").unwrap() else {
            panic!("headless");
        };
        assert_eq!(
            p.oauth.redirect_uri,
            "https://example.test/console/callback"
        );
        assert_eq!(
            (p.cookie.path.as_str(), p.api.as_str()),
            ("/console/", "/console/api/")
        );
        assert_eq!(p.dns, None);
        t.console = None;
        assert_eq!(
            plan_inputs("home-a", &t, &BTreeSet::new(), "^1").unwrap(),
            Served::Headless {
                space: "home-a".into()
            }
        );
    }
}
