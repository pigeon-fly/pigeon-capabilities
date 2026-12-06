//! The space the Worker serves: its record and settings as data, from the plain-text binding
//! `PIGEON_SPACE` (`{"record": …, "settings": …}`, each the file's text), or, for a Worker
//! built with one, the space baked in at build time (`PIGEON_BAKED_RECORD` and
//! `PIGEON_BAKED_SETTINGS` given to the build: a Worker uploaded by a host that does not yet
//! bind the space). Read once per isolate.

use std::cell::RefCell;
use std::rc::Rc;

use pigeon_cloud_cloudflare::machine::executor::read_space_binding;
use pigeon_kit::declare::Offer;
use pigeon_spaces_host::Space;
use pigeon_spaces_plan::host::Carries;
use pigeon_web_routes::Compiled;
use serde_json::{Map, Value};

use crate::lend::Pinned;

/// The space baked in at build time; empty when none was.
pub const BAKED: &str = include_str!(concat!(env!("OUT_DIR"), "/baked.json"));

/// What the runtime carries: `site` and `email.receive`, inline in the space's Worker.
pub fn offer() -> Offer {
    pigeon_spaces_host::offer(vec![
        pigeon_site::declaration(),
        pigeon_email_receive::declaration(),
    ])
}

/// The space, read and compiled.
#[derive(Debug)]
pub struct Served {
    pub space: Space,
    pub record_text: String,
    pub settings_text: String,
    pub routes: Compiled,
    pub routes_digest: String,
    /// A borrower: the lent name and the lender's key, as pinned.
    pub pinned: Option<Pinned>,
    /// The Worker's forward destination (`FORWARD_TO`).
    pub forward_to: Option<String>,
    /// `email.receive`'s options, `${FORWARD_TO}` filled.
    pub mail: Option<Map<String, Value>>,
    /// The console, for a space whose settings run one: a borrower's on its lent name, a
    /// lender's on its primary name.
    pub console: Option<crate::console::Config>,
}

impl Served {
    /// Reads `binding` (the space binding's text) with the Worker's forward destination.
    pub fn read(binding: &str, forward_to: Option<String>) -> Result<Served, String> {
        let (record_text, settings_text) =
            read_space_binding(binding).map_err(|p| p.to_string())?;
        let f = forward_to.clone();
        let space = Space::load(&record_text, &settings_text, &offer(), &|v| {
            (v == pigeon_cloud_cloudflare::machine::run::FORWARD_TO)
                .then(|| f.clone())
                .flatten()
        })
        .map_err(|p| p.to_string())?;
        let routes = space.routes().map_err(|p| p.to_string())?;
        let routes_digest = routes.digest().map_err(|p| p.to_string())?;
        let pinned = space
            .settings
            .lender
            .as_ref()
            .map(|l| Pinned::new(&l.name.to_ascii_lowercase(), l.key.trim()));
        let mail = space.mail_options();
        // A borrower's console is on its lent name; a lender's on its primary name.
        let console_name = match (&space.settings.lender, space.settings.console) {
            (Some(l), true) => Some(l.name.to_ascii_lowercase()),
            (None, true) => Some(routes.primary.to_ascii_lowercase()),
            _ => None,
        };
        let console = match console_name {
            Some(name) => Some(crate::console::Config::new(
                &space,
                &record_text,
                &settings_text,
                forward_to.clone(),
                &name,
            )?),
            None => None,
        };
        Ok(Served {
            space,
            record_text,
            settings_text,
            routes,
            routes_digest,
            pinned,
            forward_to,
            mail,
            console,
        })
    }

    /// A borrower: reached only through its lender, behind the gate.
    pub fn borrower(&self) -> bool {
        // A borrower with a zone of its own answers as a borrower until the Worker decides by
        // host (plan.md E2): its own zone's hosts are not served yet.
        matches!(
            self.space.carries(),
            Carries::Borrower | Carries::BorrowerWithZone
        )
    }

    /// The space's id.
    pub fn id(&self) -> &str {
        &self.space.record.id
    }

    /// The primary zone (a lender's apex; a borrower's lent name).
    pub fn primary(&self) -> &str {
        &self.routes.primary
    }

    /// The site's content policy.
    pub fn csp(&self) -> &str {
        match self.space.settings.csp.as_str() {
            "" => crate::serve::CSP,
            c => c,
        }
    }
}

thread_local! {
    static SERVED: RefCell<Option<(String, Rc<Served>)>> = const { RefCell::new(None) };
}

/// The space for `binding` (none bound: the baked one), read once per isolate.
pub fn served(binding: Option<String>, forward_to: Option<String>) -> Result<Rc<Served>, String> {
    let text = binding
        .filter(|b| !b.trim().is_empty())
        .or_else(|| (!BAKED.trim().is_empty()).then(|| BAKED.to_owned()))
        .ok_or("the Worker has no space: neither PIGEON_SPACE nor a baked one")?;
    let key = format!("{text}\0{}", forward_to.as_deref().unwrap_or(""));
    if let Some(s) = SERVED.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, s)| s.clone())
    }) {
        return Ok(s);
    }
    let s = Rc::new(Served::read(&text, forward_to)?);
    SERVED.with(|c| *c.borrow_mut() = Some((key, s.clone())));
    Ok(s)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::serve::lender_console_path;
    use pigeon_cloud_cloudflare::machine::executor::space_binding;

    const LENDER: &str = r#"
id = "home-a"
title = "Home A"
account = { kind = "home" }
worker = "home-a"
worker_override = true

[capabilities.site]
pin = "^0.2"
placement = "inline"

[[zone]]
name = "example.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "home-a-site"
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["example.test"]
path = "/"
site = "main"

[[lend]]
name = "rough-pear"
to = "tenant-a"
for = ["site"]
"#;

    const SETTINGS: &str = r#"
runtime = "0.3.1"
account = "00000000000000000000000000000001"
mail_bucket = "home-a-mail"
compatibility_date = "2026-11-01"
console = true
federation = true

[ledger]
bucket = "home-a-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "home-a-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "home-a-site"
key = "_pigeon/uploads.json"

[leases]
bucket = "home-a-site"
key = "_pigeon/leases.json"

[lend_key]
bucket = "home-a-site"
key = "_pigeon/lend-key.pub"

[lend."rough-pear"]
origin = "https://tenant-a.example-sub.workers.dev"
"#;

    #[test]
    fn a_lender_with_a_console_has_it_on_its_primary_name() {
        let s = Served::read(&space_binding(LENDER, SETTINGS), None).expect("served");
        assert!(!s.borrower());
        let cfg = s.console.as_ref().expect("a console");
        assert_eq!(cfg.rp.id, "example.test");
        assert_eq!(cfg.origin(), "https://example.test");
        // Its trust key, before buckets by role, beside its ledger.
        let at = s.space.settings.trust_key().expect("a trust key location");
        assert_eq!(at.bucket, "home-a-site");

        let off = SETTINGS.replace("console = true\n", "");
        let s = Served::read(
            &space_binding(LENDER, &off.replace("federation = true\n", "")),
            None,
        )
        .expect("served");
        assert!(s.console.is_none());
    }

    #[test]
    fn a_lender_s_console_paths_are_its_own_and_the_rest_is_the_site_s() {
        for p in [
            "/console",
            "/console/",
            "/console/?x=1",
            "/_pigeon/console/approve/begin",
            "/_pigeon/gate/verify",
            "/_pigeon/gate/gate.js",
            "/_pigeon/federation/token",
        ] {
            assert!(lender_console_path(p), "{p}");
        }
        for p in [
            "/",
            "/consoles",
            "/about/console/",
            "/index.html",
            "/_pigeonx",
        ] {
            assert!(!lender_console_path(p), "{p}");
        }
    }
}
