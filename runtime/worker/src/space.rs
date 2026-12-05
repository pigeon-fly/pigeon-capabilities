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
    /// The console, for a borrower whose settings run one.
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
        let console = match (&space.settings.lender, space.settings.console) {
            (Some(l), true) => Some(crate::console::Config::new(
                &space,
                &record_text,
                &settings_text,
                forward_to.clone(),
                &l.name.to_ascii_lowercase(),
            )?),
            _ => None,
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
        self.space.carries() == Carries::Borrower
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
