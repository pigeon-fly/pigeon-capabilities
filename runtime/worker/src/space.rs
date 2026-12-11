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

/// What the runtime carries: `site` and `email.receive` inline in the space's Worker, and
/// `buckets.import`, run by the space's `Importer` Durable Object (and by `pigeon import`).
pub fn offer() -> Offer {
    pigeon_spaces_host::offer(vec![
        pigeon_site::declaration(),
        pigeon_email_receive::declaration(),
        pigeon_buckets_import::declaration(),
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
    /// The console, for a space whose settings run its executor (on or headless): a
    /// borrower's on its lent name, a lender's on its primary name.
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
            .lenders()
            .first()
            .map(|l| Pinned::new(&l.name.to_ascii_lowercase(), l.key.trim()));
        let mail = space.mail_options();
        // A borrower's console is on its lent name; a lender's on its primary name
        // (`Space::console_name`; the route table's primary for a space with no name yet).
        let console_name = space.settings.runs_executor().then(|| {
            space
                .console_name()
                .unwrap_or_else(|| routes.primary.to_ascii_lowercase())
        });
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

    /// A borrower: named by a lent name and reached through its lender, behind the gate; one
    /// with a zone of its own also serves that zone directly ([`Served::behind_lender`]).
    pub fn borrower(&self) -> bool {
        matches!(
            self.space.carries(),
            Carries::Borrower | Carries::BorrowerWithZone
        )
    }

    /// Whether a request to `host` must come through the lender, signed: every host of a
    /// borrower, except a borrower's own zone's (plan.md E2); no host of a lender.
    pub fn behind_lender(&self, host: &str) -> bool {
        match self.space.carries() {
            Carries::Lender => false,
            Carries::Borrower => true,
            Carries::BorrowerWithZone => !crate::serve::own_host(&self.routes, host),
        }
    }

    /// Whether a message to `to` arrives directly, by Email Routing: a lender's, or one at a
    /// borrower's own zone. A borrower's lent name's mail arrives only by the lender's handover.
    pub fn takes_mail_to(&self, to: &str) -> bool {
        match self.space.carries() {
            Carries::Lender => true,
            Carries::Borrower => false,
            Carries::BorrowerWithZone => crate::serve::own_recipient(&self.routes, to),
        }
    }

    /// Whether a message to `to` is for a name lent under one of the space's own zones (a
    /// lender's lease, handed over by [`crate::mail`]) rather than the space's own mail: a
    /// recipient at any own zone's apex is the space's own (plan.md M), as the primary's always
    /// was; anything else under the primary zone is a lent name's, as before.
    pub fn lent_recipient(&self, to: &str) -> bool {
        let at_own_zone = to
            .trim()
            .trim_matches(['<', '>'])
            .rsplit_once('@')
            .is_some_and(|(_, d)| {
                let d = d.trim_end_matches('.');
                self.routes
                    .zones
                    .iter()
                    .any(|z| !z.borrowed() && z.name.eq_ignore_ascii_case(d))
            });
        !at_own_zone && crate::mail::lent_recipient(to, self.primary())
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

    /// The lender, headless: approved from platform-b by its home space's owner.
    fn headless() -> (String, String) {
        let record = format!(
            "{LENDER}
[[trust]]
platform = \"platform-b.example.test\"
owner = \"home-b\"
issuer = \"https://platform-b.example.test\"
keys = [{{ kid = \"k1\", public = \"BJqZivj_I0AisOMo6Zvfju7ZHcwg1yTw35QgJkA1tdyH_DHAjCq4SfEDmFZi4F6jLSJRSnPJnX1ib0OWg4zRpiY\" }}]

[[share]]
peer = \"home-b@platform-b.example.test\"
person = \"owner\"
app = \"console\"
tools = [\"web.console.proposals\"]
"
        );
        let settings = SETTINGS.replace(
            "console = true",
            "console = \"headless\"\napprovers = [\"owner:home-b@platform-b.example.test\"]",
        );
        (record, settings)
    }

    #[test]
    fn a_headless_console_runs_its_executor_and_serves_no_page() {
        let (record, settings) = headless();
        let s = Served::read(&space_binding(&record, &settings), None).expect("served");
        let cfg = s
            .console
            .as_ref()
            .expect("a console: its executor and queue");
        assert!(cfg.headless());
        assert_eq!(cfg.page, None);
        assert_eq!(cfg.rp.id, "example.test");
        assert!(s.space.settings.executor_object());

        let on = Served::read(&space_binding(LENDER, SETTINGS), None).expect("served");
        let cfg = on.console.as_ref().expect("a console");
        assert!(!cfg.headless());
        assert_eq!(cfg.page, Some(pigeon_spaces_host::CONSOLE_PAGE));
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

    const ZONED: &str = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "rough-pear"

[capabilities.site]
pin = "^0.2"
placement = "inline"

[capabilities."email.receive"]
pin = "^0.1"
placement = "inline"

[capabilities."email.receive".options]
catch_all = true
forward_to = "owner@example.org"
forward_scope = "all"

[[borrow]]
name = "rough-pear.example.test"
from = "home-a"

[[zone]]
name = "example-b.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "rough-pear-public-site"
bucket_override = true
build = ".pigeon/site.toml"
template = "site@1"

[[route]]
hosts = ["example-b.test"]
path = "/"
site = "main"

[[route]]
hosts = ["www.example-b.test"]
redirect = { to = "https://example-b.test", keep_path = true, status = 301 }
"#;

    const ZONED_SETTINGS: &str = r#"
runtime = "0.3.11"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
public = "rough-pear-public-site"
gated = "rough-pear-gated-site"
data = "rough-pear-data"
audit = "rough-pear-data-audit"

[audit]

[lender]
space = "home-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = ""
"#;

    #[test]
    fn a_borrower_with_a_zone_serves_its_zone_and_keeps_its_lent_name_behind_the_lender() {
        use crate::serve::{Decision, decide};

        let s = Served::read(&space_binding(ZONED, ZONED_SETTINGS), None).expect("served");
        assert!(s.borrower());
        assert_eq!(s.primary(), "example-b.test");
        // The console stays on the lent name.
        assert_eq!(
            s.console.as_ref().expect("a console").rp.id,
            "rough-pear.example.test"
        );

        // Its own zone: served directly, unsigned.
        for host in [
            "example-b.test",
            "www.example-b.test",
            "EXAMPLE-B.test",
            "a.example-b.test",
        ] {
            assert!(!s.behind_lender(host), "{host}");
        }
        // Its lent name, its protected origin and anything else: only through the lender.
        for host in [
            "rough-pear.example.test",
            "rough-pear.example-sub.workers.dev",
            "example.test",
            "other.example.test",
            "example-c.test",
            "",
        ] {
            assert!(s.behind_lender(host), "{host}");
        }
        assert!(matches!(
            decide(&s.routes, s.primary(), "GET", "example-b.test", "/"),
            Decision::Object { gated: false, .. }
        ));
        assert!(matches!(
            decide(&s.routes, s.primary(), "GET", "www.example-b.test", "/a/?b=1"),
            Decision::Redirect { ref location, status: 301, .. } if location == "https://example-b.test/a/?b=1"
        ));

        // A name under its zone that no route serves: the site's 404, as for a lender.
        assert!(!crate::serve::lent(&s.routes, "example-b.test"));
        assert!(matches!(
            decide(&s.routes, s.primary(), "GET", "a.example-b.test", "/"),
            Decision::NotFound { .. }
        ));

        // Mail: every address at its own zone directly; the lent name's only by handover.
        for to in [
            "hello@example-b.test",
            "<x+y@Example-B.test>",
            "a@example-b.test.",
        ] {
            assert!(s.takes_mail_to(to), "{to}");
        }
        for to in [
            "mail@rough-pear.example.test",
            "a@example.test",
            "a@example-c.test",
            "nobody",
        ] {
            assert!(!s.takes_mail_to(to), "{to}");
        }
    }

    /// N6: mail to the own zone is kept and forwarded as the email event decides it, and the
    /// forward names the space, never the lent name; the lent name's mail is not taken here.
    #[test]
    fn a_borrower_with_a_zone_forwards_its_zones_mail_without_its_lent_name() {
        use pigeon_email_receive::{Context, Envelope, LOOP_HEADER, decide};

        let s = Served::read(&space_binding(ZONED, ZONED_SETTINGS), None).expect("served");
        assert!(!s.takes_mail_to("mail@rough-pear.example.test"));
        let to = "hello@example-b.test";
        assert!(s.takes_mail_to(to));
        assert!(!s.lent_recipient(to));
        // As the email event builds it.
        let cx = Context {
            space: s.id().to_owned(),
            primary_zone: Some(s.primary().to_owned()),
            verified: None,
        };
        let d = decide(
            crate::mail::settings(s.mail.as_ref()).as_ref(),
            &cx,
            &Envelope {
                from: "someone@example.test".into(),
                to: to.into(),
                size: 100,
                loop_marks: vec![],
            },
        );
        let pigeon_email_receive::Decision::Accept {
            mailbox,
            forward: Some(f),
            ..
        } = d
        else {
            panic!("kept and forwarded: {d:?}");
        };
        assert_eq!(mailbox, pigeon_email_receive::CATCH_ALL);
        assert_eq!(f.to, "owner@example.org");
        assert_eq!(f.header.name, LOOP_HEADER);
        assert!(
            !f.header.value.contains("example.test"),
            "the forward names {}",
            f.header.value
        );
    }

    /// plan.md M: a space's mail on several zones. Each zone `domains` names is received and
    /// forwarded to its own destination; an own zone it does not name is refused; the lent
    /// name's mail is still only the lender's handover.
    #[test]
    fn mail_on_several_zones_forwards_each_by_its_own_row() {
        use pigeon_email_receive::{Context, Decision, Envelope, decide};

        let record = ZONED
            .replace(
                "forward_scope = \"all\"\n",
                "forward_scope = \"all\"\n\n\
                 [capabilities.\"email.receive\".options.domains.\"example-b.test\"]\n\n\
                 [capabilities.\"email.receive\".options.domains.\"example-c.test\"]\n\
                 forward_to = \"mail@rough-pear.example.test\"\n",
            )
            .replace(
                "[[site]]",
                "[[zone]]\nname = \"example-c.test\"\n\n[[zone]]\nname = \"example-d.test\"\n\n[[site]]",
            );
        let s = Served::read(&space_binding(&record, ZONED_SETTINGS), None).expect("served");
        let settings = crate::mail::settings(s.mail.as_ref());
        let cx = Context {
            space: s.id().to_owned(),
            primary_zone: Some(s.primary().to_owned()),
            verified: None,
        };
        let at = |to: &str| {
            decide(
                settings.as_ref(),
                &cx,
                &Envelope {
                    from: "someone@example.test".into(),
                    to: to.into(),
                    size: 100,
                    loop_marks: vec![],
                },
            )
        };
        for (to, domain, dest) in [
            (
                "hello@example-b.test",
                "example-b.test",
                "owner@example.org",
            ),
            (
                "anyone@example-c.test",
                "example-c.test",
                "mail@rough-pear.example.test",
            ),
        ] {
            assert!(s.takes_mail_to(to), "{to}");
            let Decision::Accept {
                domain: d,
                forward: Some(f),
                ..
            } = at(to)
            else {
                panic!("{to} kept and forwarded: {:?}", at(to));
            };
            assert_eq!(d, domain);
            assert_eq!(f.to, dest);
            assert_eq!(f.header.value, "rough-pear");
        }
        // Each mail zone is the space's own mail, never a lent name's (the email event's first
        // branch): the 0.11.0 Worker sent every zone but the primary to the lease table.
        for to in [
            "hello@example-b.test",
            "anyone@example-c.test",
            "x@example-d.test",
        ] {
            assert!(!s.lent_recipient(to), "{to}");
        }
        // An own zone that `domains` does not name: the Worker takes it, the decision refuses it.
        assert!(s.takes_mail_to("x@example-d.test"));
        assert!(matches!(at("x@example-d.test"), Decision::Reject { .. }));
        // The lent name: only by the lender's handover.
        assert!(!s.takes_mail_to("mail@rough-pear.example.test"));
    }

    #[test]
    fn a_borrower_without_a_zone_and_a_lender_answer_as_before() {
        let lender = Served::read(&space_binding(LENDER, SETTINGS), None).expect("served");
        assert!(!lender.behind_lender("example.test"));
        assert!(!lender.behind_lender("home-a.example-sub.workers.dev"));
        assert!(lender.takes_mail_to("a@example.test"));

        let bare = ZONED
            .replace("[[zone]]\nname = \"example-b.test\"\nprimary = true\nface = \"site\"\n", "")
            .replace(
                "[[route]]\nhosts = [\"www.example-b.test\"]\nredirect = { to = \"https://example-b.test\", keep_path = true, status = 301 }\n",
                "",
            )
            .replace("hosts = [\"example-b.test\"]", "hosts = [\"rough-pear.example.test\"]")
            .replace("rough-pear-public-site\"", "rough-pear-gated-site\"")
            .replace("catch_all = true\n", "addresses = [\"mail\"]\n");
        let s = Served::read(&space_binding(&bare, ZONED_SETTINGS), None).expect("served");
        assert!(s.borrower());
        for host in [
            "rough-pear.example.test",
            "example-b.test",
            "rough-pear.example-sub.workers.dev",
        ] {
            assert!(s.behind_lender(host), "{host}");
        }
        assert!(!s.takes_mail_to("mail@rough-pear.example.test"));
        assert!(!s.takes_mail_to("a@example-b.test"));
    }
}
