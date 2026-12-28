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
/// `buckets.hydrate`, run by the space's `Importer` Durable Object (and by `pigeon hydrate`),
/// and `buckets.import`, run by its executor (`crate::copy`), and `buckets.read`, whose
/// grants its executor keeps and its console's reads check (`console::reads`), and
/// `buckets.export`, run by its `Importer` object (`crate::export`), and `buckets.dehydrate`
/// with `content.dehydrate` (the rules and their writes), run by its `Importer` object
/// (`crate::dehydrate`), and `media.transcode`, run by its `Transcoder` objects
/// (`crate::transcode`).
pub fn offer() -> Offer {
    pigeon_spaces_host::offer(vec![
        pigeon_site::declaration(),
        pigeon_email_receive::declaration(),
        pigeon_buckets_hydrate::declaration(),
        pigeon_buckets_import::declaration(),
        pigeon_buckets_read::declaration(),
        pigeon_buckets_export::declaration(),
        pigeon_buckets_dehydrate::declaration(),
        pigeon_content_dehydrate::declaration(),
        pigeon_media_transcode::declaration(),
        pigeon_apps_publish::declaration(),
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
    /// A borrower: each lent name and its lender's key, as pinned, one per `[[lender]]` entry
    /// (plan.md L4); a forwarded request is checked against the one its `x-pigeon-lent`
    /// names ([`Served::pin_for`]).
    pub pinned: Vec<Pinned>,
    /// The Worker's forward destination (`FORWARD_TO`).
    pub forward_to: Option<String>,
    /// `email.receive`'s options, `${FORWARD_TO}` filled.
    pub mail: Option<Map<String, Value>>,
    /// The console, for a space whose settings run its executor (on or headless): a
    /// borrower's on its lent name, a lender's on its primary name.
    pub console: Option<crate::console::Config>,
    /// The settings' `[gate]`: where the sign-in page is, and what a request that needs a
    /// session gets without one.
    pub gate: crate::serve::GateRules,
    /// The names that moved (`[[moved]]`): answered `301` before anything else.
    pub moved: Vec<crate::serve::MovedName>,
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
            .iter()
            .map(|l| Pinned::new(&l.name.to_ascii_lowercase(), l.key.trim()))
            .collect();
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
        let gate = crate::serve::GateRules::of(&space.settings);
        let moved = moved_names(&space, console.as_ref());
        Ok(Served {
            gate,
            moved,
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

    /// The pin a forwarded request is checked against: the `[[lender]]` entry whose name is
    /// its `x-pigeon-lent` (any letter case). None for a name no entry pins: refused as
    /// before, as a request signed wrong is.
    pub fn pin_for(&self, lent: &str) -> Option<&Pinned> {
        let lent = lent.trim().trim_end_matches('.');
        self.pinned
            .iter()
            .find(|p| p.name().eq_ignore_ascii_case(lent))
    }

    /// Whether the space lends names under its own zones, so a name there that no route
    /// serves is answered by its lease table: a lender always (as before); a borrower that
    /// owns a zone when its record or settings lend (plan.md L4). A borrower that lends
    /// nothing answers such a name with its site's 404, as before.
    pub fn lends(&self) -> bool {
        match self.space.carries() {
            Carries::Lender => true,
            Carries::Borrower => false,
            Carries::BorrowerWithZone => {
                self.space.settings.leases.is_some() || !self.space.record.lend.is_empty()
            }
        }
    }

    /// Whether `host` is a name under one of the space's own zones that its lease table
    /// answers: no route serves it and the space lends ([`Served::lends`]). The own lease,
    /// another space's lease and a name never given are all such names; the table tells them
    /// apart.
    pub fn lent_host(&self, host: &str) -> bool {
        self.lends() && crate::serve::lent(&self.routes, host)
    }

    /// An outbound call's URL whose host is a name this space lends under its own zone
    /// (plan.md L, runtime 0.13.1): its host and its path with the query, for the Worker to
    /// answer in-process as the lease table answers any request to that name. A Worker's
    /// `fetch()` to a host routed to it on its own zone does not reach it ("Routes cannot be the
    /// target of a same-zone `fetch()` call"), so a federation call to a space this one lends a
    /// name would otherwise go to the placeholder address and fail. `None` for any other URL.
    pub fn lent_url(&self, url: &str) -> Option<(String, String)> {
        let rest = url.strip_prefix("https://")?;
        let rest = rest.split('#').next().unwrap_or_default();
        let at = rest.find(['/', '?']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(at);
        // A port or userinfo is never one of the space's names.
        if host.is_empty() || host.contains([':', '@']) {
            return None;
        }
        let host = host.to_ascii_lowercase();
        if !self.lent_host(&host) {
            return None;
        }
        let path = match path.strip_prefix('?') {
            Some(q) => format!("/?{q}"),
            None if path.is_empty() => "/".to_owned(),
            None => path.to_owned(),
        };
        Some((host, path))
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
    /// lease, handed over by [`crate::mail`], or the own lease, kept here) rather than the
    /// space's own mail: a recipient at any own zone's apex is the space's own (plan.md M), as
    /// the primary's always was; one at a name under an own zone goes through the lease table
    /// (plan.md L4; refused there as never given unless the space lends); anything else that
    /// is not at the primary is a lent name's, as before.
    pub fn lent_recipient(&self, to: &str) -> bool {
        let Some(domain) = to
            .trim()
            .trim_matches(['<', '>'])
            .rsplit_once('@')
            .map(|(_, d)| d.trim_end_matches('.').to_ascii_lowercase())
        else {
            return false;
        };
        let own: Vec<&str> = self
            .routes
            .zones
            .iter()
            .filter(|z| !z.borrowed())
            .map(|z| z.name.as_str())
            .collect();
        if own.iter().any(|z| z.eq_ignore_ascii_case(&domain)) {
            return false;
        }
        let under_own = own.iter().any(|z| {
            domain.len() > z.len() + 1 && domain.ends_with(&format!(".{}", z.to_ascii_lowercase()))
        });
        under_own || crate::mail::lent_recipient(to, self.primary())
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

/// The space's `[[moved]]` rows as the Worker answers them: a move to one of the console's
/// names takes the old console page (on the space's own lease, `/`) to the console's page.
fn moved_names(
    space: &Space,
    console: Option<&crate::console::Config>,
) -> Vec<crate::serve::MovedName> {
    let own_lease: Vec<String> = space
        .record
        .lend
        .iter()
        .filter(|l| l.own_lease(&space.record.id))
        .filter_map(|l| space.record.lent_host(l))
        .collect();
    space
        .settings
        .moved
        .iter()
        .filter_map(|m| {
            let to = m.to_host()?;
            let from = m.from.trim_end_matches('.').to_ascii_lowercase();
            let page = console
                .filter(|c| c.party(&to).is_some())
                .and_then(|c| c.page.clone());
            let old_page = (page.is_some() && own_lease.contains(&from))
                .then(|| pigeon_spaces_host::ROOT_PAGE.to_owned());
            Some(crate::serve::MovedName {
                from,
                to: format!("https://{to}"),
                page,
                old_page,
            })
        })
        .collect()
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
        assert_eq!(cfg.page.as_deref(), Some(pigeon_spaces_host::CONSOLE_PAGE));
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
            assert!(lender_console_path(p, Some("/console/")), "{p}");
        }
        for p in [
            "/",
            "/consoles",
            "/about/console/",
            "/index.html",
            "/_pigeonx",
        ] {
            assert!(!lender_console_path(p, Some("/console/")), "{p}");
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
bucket = "rough-pear-site"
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
site = "rough-pear-site"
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
        let v = crate::serve::Visitor::default();
        assert!(matches!(
            decide(&s.routes, s.primary(), "GET", "example-b.test", "/", &v, &s.gate),
            Decision::Object { ref key, .. } if key == "index.html"
        ));
        assert!(matches!(
            decide(&s.routes, s.primary(), "GET", "www.example-b.test", "/a/?b=1", &v, &s.gate),
            Decision::Redirect { ref location, status: 301, .. } if location == "https://example-b.test/a/?b=1"
        ));

        // A name under its zone that no route serves: the site's 404, as for a lender.
        assert!(!crate::serve::lent(&s.routes, "example-b.test"));
        assert!(matches!(
            decide(
                &s.routes,
                s.primary(),
                "GET",
                "a.example-b.test",
                "/",
                &v,
                &s.gate
            ),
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

    /// plan.md L4: a borrower with two lenders checks each forwarded request against the entry
    /// its `x-pigeon-lent` names: each lender's signature holds for its own name, and one
    /// lender's for the other's name is refused, as a request signed wrong is.
    #[test]
    fn a_borrower_with_two_lenders_checks_each_against_its_own_entry() {
        use pigeon_spaces_names::lend::{Lender, Refused, Signed, verify};

        let a = Lender::from_seed([3; 32]);
        let c = Lender::from_seed([4; 32]);
        let record = r#"
id = "rough-pear"
title = "rough-pear"
account = { kind = "home" }
worker = "rough-pear"

[[borrow]]
name = "rough-pear.example.test"
from = "home-a"

[[borrow]]
name = "rough-pear.example-c.test"
from = "tenant-c"
"#;
        let settings = format!(
            r#"
runtime = "0.12.1"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
site = "rough-pear-site"
data = "rough-pear-data"
audit = "rough-pear-data-audit"

[audit]

[[lender]]
space = "home-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = "{}"

[[lender]]
space = "tenant-c"
name = "rough-pear.example-c.test"
for = ["mail"]
key = "{}"
"#,
            a.public(),
            c.public()
        );
        let s = Served::read(&space_binding(record, &settings), None).expect("served");
        assert_eq!(s.pinned.len(), 2);
        let request = |key: &Lender, host: &str, path: &str, body: &[u8]| {
            let signed = if path == crate::lend::MAIL_PATH {
                Signed::mail(host, 1_000, body, "a@example.org", &format!("mail@{host}"))
            } else {
                Signed::new("POST", host, path, 1_000, body)
            };
            key.headers(&signed)
        };
        let check = |headers: &[(String, String)], path: &str, body: &[u8]| {
            let header = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
            let lent = header(crate::lend::H_LENT).unwrap_or_default();
            let pin = s.pin_for(&lent).ok_or(Refused::Host)?;
            verify(pin, "POST", path, body, &header, 1_000)
        };
        for (key, host) in [
            (&a, "rough-pear.example.test"),
            (&c, "rough-pear.example-c.test"),
        ] {
            for path in ["/_pigeon/gate/verify", crate::lend::MAIL_PATH] {
                let h = request(key, host, path, b"body");
                let v = check(&h, path, b"body").expect("its own lender's signature holds");
                assert_eq!(v.host, host);
                assert_eq!(v.mail.is_some(), path == crate::lend::MAIL_PATH);
            }
        }
        // Cross-signed: home-a's key for tenant-c's name, and the other way about.
        for (key, host) in [
            (&a, "rough-pear.example-c.test"),
            (&c, "rough-pear.example.test"),
        ] {
            for path in ["/_pigeon/gate/verify", crate::lend::MAIL_PATH] {
                let h = request(key, host, path, b"body");
                assert_eq!(check(&h, path, b"body"), Err(Refused::Signature), "{host}");
            }
        }
        // A name no entry pins.
        let h = request(&a, "rough-pear.example-d.test", "/", b"");
        assert_eq!(check(&h, "/", b""), Err(Refused::Host));
        assert!(s.pin_for("ROUGH-PEAR.example-c.test.").is_some());
        // Its console answers on both names, each its own relying party.
        let cfg = s.console.as_ref().expect("a console");
        assert_eq!(
            cfg.names(),
            ["rough-pear.example.test", "rough-pear.example-c.test"]
        );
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
