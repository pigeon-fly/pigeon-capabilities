//! What a request gets, decided from the space's route table before a bucket is read.
//!
//! Two faces, by what the space's settings say it is:
//!
//! - A lender (its own zones): `web.routes::resolve` answers per host and path ([`decide`]);
//!   a name under its zones that the table does not serve is a lent name, or one never given
//!   ([`lent`]), which the lease table answers; its workers.dev address previews the primary
//!   zone.
//! - A borrower with a zone of its own (plan.md E): its own zones' hosts as a lender's; its
//!   lent name, and its workers.dev address, as a borrower's.
//! - A borrower (a lent name, reached only through the lender, signed): the face is the gate
//!   ([`decide_lent`]). Without a session every path is refused ([`refused`], the one empty
//!   404), or under `unsigned = "redirect"` sent to sign in, but the sign-in page at the gate's
//!   path (`/_pigeon/gate/` by default) and the gate's endpoints under it; the mail handover is
//!   the lender's own endpoint. With a session the table answers per path.
//!
//! What every refusal sends is [`refused`], whatever the method: [`lender_page`],
//! [`borrower_page`] and [`own_name`] say which answers are fixed pages and which those are.
//!
//! Files are stored as `pigeon build` lays them out, in the one site bucket: public files at
//! their site path, private ones under `_private/`, the runtime's own objects under `_pigeon/`
//! (never served). Every site read goes through [`site_keys`]: with a session, `_private/<key>`
//! first and then `<key>` (the owner sees the whole site); without one, `<key>` only.
//!
//! What a request that needs a session gets without one is the space's `[gate]` ([`GateRules`]):
//! `refuse`, the one refusal on a gate's face and the site's 404 page (with a sign-in link,
//! `site_link`) on a site's; or `redirect`, `302` to sign in with `next` the path asked for
//! ([`Decision::SignIn`]). A site host that is not a console name signs in through the console
//! (`web.routes::handoff`).

use pigeon_spaces::host::{HostSettings, Unsigned};
use pigeon_spaces_names::lend::Answer as Lent;
use pigeon_web_routes::{Access, Answer, Compiled, Host, gate, handoff, resolve};

use crate::lend::{MAIL_PATH, bare};

pub use pigeon_web::serve::{Directory, NOT_FOUND_PAGE};

/// What the Worker answers at `/_pigeon/version` (a lender's).
pub const VERSION_PATH: &str = "/_pigeon/version";

/// The space's `[gate]`, as the Worker answers by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateRules {
    /// Where the sign-in page and its endpoints are.
    pub paths: gate::Paths,
    /// `unsigned = "redirect"`: a request that needs a session is sent to sign in.
    pub redirect: bool,
    /// Under `refuse`, the site's 404 page links to sign-in.
    pub site_link: bool,
}

impl Default for GateRules {
    fn default() -> Self {
        GateRules {
            paths: gate::Paths::default(),
            redirect: false,
            site_link: true,
        }
    }
}

impl GateRules {
    /// The rules `settings` give (their path checked when they were read; a path that does not
    /// hold is the default's).
    pub fn of(settings: &HostSettings) -> GateRules {
        let g = settings.gate();
        GateRules {
            paths: gate::Paths::new(&g.path).unwrap_or_default(),
            redirect: g.unsigned == Unsigned::Redirect,
            site_link: g.site_link,
        }
    }

    /// Where a visitor goes to sign in from `path` (with its query): the gate's page on a
    /// console's name, whose session is the gate's; the site's handoff elsewhere
    /// (`handoff::SIGN_IN`), which signs in on the console's name.
    pub fn sign_in(&self, console_host: bool, path: &str) -> String {
        if console_host {
            self.paths.sign_in(path)
        } else {
            handoff::sign_in(path)
        }
    }

    /// The 404 page's sign-in link, the same on every 404 of the site: under `refuse` with
    /// `site_link`; none under `redirect`, which sends the visitor to sign in instead.
    pub fn link(&self, v: &Visitor, path: &str) -> Option<String> {
        (self.site_link && !self.redirect).then(|| self.sign_in(v.console_host, path))
    }
}

/// Who asks, as far as the site is concerned: decided before any read of the site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Visitor {
    /// Signed in: a console session on a console's name, a site session elsewhere.
    pub session: bool,
    /// The host is one of the console's names, whose session is the gate's.
    pub console_host: bool,
}

/// What the Worker does for one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// `web.routes::gate::page_for(method, path)`: the sign-in page at the gate's path, or one
    /// of its assets.
    Gate,
    /// The one refusal ([`refused`]): no session, and not the sign-in page.
    Refused,
    /// The gate's challenge endpoint.
    Challenge,
    /// The gate's verify endpoint.
    Verify,
    /// The gate's enrolment options: a live, unused code answers creation options.
    EnrolOptions,
    /// The gate's enrolment: the first passkey, with the code.
    Enrol,
    /// The lender hands over a message.
    Mail,
    /// Read `key` from the site bucket, as [`site_keys`] says for the visitor. When it is
    /// missing and `index` is set, the path names a directory: redirect to `index` (the path
    /// with a slash) if `index`'s file exists; otherwise [`on_miss`].
    Object {
        key: String,
        index: Option<Directory>,
    },
    Redirect {
        location: String,
        status: u16,
        cache: String,
    },
    /// `unsigned = "redirect"`: `302` to `location`, to sign in and come back.
    SignIn { location: String },
    /// The Worker's own: what it serves.
    Version,
    /// 404, with the site's 404 page when `page`, carrying a link to `sign_in` when set.
    NotFound { page: bool, sign_in: Option<String> },
    /// Only `GET` and `HEAD` are answered for the site.
    MethodNotAllowed,
}

/// The bucket keys a read of the site's `key` tries, in order: with a session `_private/<key>`
/// then `<key>`; without one `<key>` alone. None for a key of the runtime's own (`_pigeon/`)
/// or one already private (`_private/`): those are never asked for by a path.
pub fn site_keys(key: &str, session: bool) -> Vec<String> {
    if key.starts_with(HOST_PREFIX) || key.starts_with(pigeon_web::PRIVATE_PREFIX) || key.is_empty()
    {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(2);
    if session {
        out.push(format!("{}{key}", pigeon_web::PRIVATE_PREFIX));
    }
    out.push(key.to_owned());
    out
}

/// Where the runtime keeps its own objects in a bucket: never served.
pub const HOST_PREFIX: &str = "_pigeon/";

/// What a missing object answers: with a session the site's 404 page; without one as `[gate]`
/// says, since what is missing in public may be there in private: `redirect` sends the visitor
/// to sign in, `refuse` answers the 404 page with its link. The same whether or not a private
/// object is there.
pub fn on_miss(rules: &GateRules, v: &Visitor, path: &str) -> Decision {
    if !v.session && rules.redirect {
        return Decision::SignIn {
            location: rules.sign_in(v.console_host, path),
        };
    }
    Decision::NotFound {
        page: true,
        sign_in: rules.link(v, path),
    }
}

/// Whether `host` is a workers.dev address: the preview, served as the primary zone.
pub fn is_preview(host: &str) -> bool {
    host.to_ascii_lowercase().ends_with(".workers.dev")
}

/// Whether `host` is in one of the space's own zones (not a borrowed name, not a workers.dev
/// address): what a borrower with a zone of its own serves directly, as a lender does
/// (plan.md E2). Its workers.dev address stays the protected origin its lender forwards to.
pub fn own_host(table: &Compiled, host: &str) -> bool {
    let host = pigeon_web_routes::names::normal_host(host);
    !is_preview(&host) && table.zone_of(&host).is_some_and(|z| !z.borrowed())
}

/// Whether `to`, a recipient's address, is at one of the space's own zones.
pub fn own_recipient(table: &Compiled, to: &str) -> bool {
    to.trim()
        .trim_matches(['<', '>'])
        .rsplit_once('@')
        .is_some_and(|(_, d)| own_host(table, d.trim_end_matches('.')))
}

/// Whether `host` is a name under one of the space's own zones that its route table does not
/// serve: a lent name, or a name never given, which the lease table answers alike
/// (`spaces.names::lend::answer`). The apex, `www` and every other routed host are the space's.
pub fn lent(table: &Compiled, host: &str) -> bool {
    let host = pigeon_web_routes::names::normal_host(host);
    if is_preview(&host) || table.hosts.contains_key(&host) {
        return false;
    }
    table.zones.iter().any(|z| {
        z.borrowed_for.is_none()
            && host.len() > z.name.len() + 1
            && host.ends_with(&format!(".{}", z.name.to_ascii_lowercase()))
    })
}

/// The site's decision for `path` (with its `?query`) on `host`, for visitor `v`. `lent`: a
/// borrower's lent name, whose face is the gate and whose visitor is signed in (its 404 is a
/// lent name's, never the Worker's version).
fn site(
    table: &Compiled,
    host: &str,
    path: &str,
    v: &Visitor,
    rules: &GateRules,
    lent: bool,
) -> Decision {
    let resolved = resolve(table, host, path);
    let served = |page: bool| Decision::NotFound {
        page,
        sign_in: if page { rules.link(v, path) } else { None },
    };
    match resolved.answer {
        Answer::Redirect {
            location,
            status,
            cache,
        } => Decision::Redirect {
            location,
            status,
            cache,
        },
        Answer::Reserved { .. } => {
            if !lent && bare(path) == VERSION_PATH {
                Decision::Version
            } else {
                served(!lent)
            }
        }
        // A private path (behind the gate's face or an `[[access]]` row) without a session:
        // as `[gate]` says, before anything is read.
        Answer::Serve { .. } if resolved.access != Access::Public && !v.session => {
            on_miss(rules, v, path)
        }
        Answer::Serve { path: rel, .. } => match pigeon_web::serve::object(&rel) {
            Some(o) => Decision::Object {
                key: o.key,
                index: o.index,
            },
            None => served(true),
        },
        Answer::Console { .. } | Answer::Forward { .. } | Answer::NotFound => served(true),
    }
}

/// A lender's decision for `method` on `host` at `path` (with its `?query`), against `table`
/// whose primary zone is `primary`, for visitor `v`.
pub fn decide(
    table: &Compiled,
    primary: &str,
    method: &str,
    host: &str,
    path: &str,
    v: &Visitor,
    rules: &GateRules,
) -> Decision {
    if method != "GET" && method != "HEAD" {
        return Decision::MethodNotAllowed;
    }
    let host = if is_preview(host) { primary } else { host };
    site(table, host, path, v, rules, false)
}

/// A borrower's decision for a signed request: `method` on the lent `host` at `path` (with its
/// `?query`), `session` when the visitor is signed in. The lent name is a console's name: its
/// session is the gate's.
pub fn decide_lent(
    table: &Compiled,
    host: &str,
    method: &str,
    path: &str,
    session: bool,
    rules: &GateRules,
) -> Decision {
    let post = method.eq_ignore_ascii_case("POST");
    if post && bare(path) == MAIL_PATH {
        return Decision::Mail;
    }
    match rules.paths.endpoint(method, path) {
        Some("challenge") => return Decision::Challenge,
        Some("verify") => return Decision::Verify,
        Some("enrol_options") => return Decision::EnrolOptions,
        Some("enrol") => return Decision::Enrol,
        _ => {}
    }
    // The sign-in page and its assets are the same for everyone, signed in or not.
    if rules.paths.is_page(method, path) {
        return Decision::Gate;
    }
    let get = method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD");
    if !session {
        return if rules.redirect && get {
            Decision::SignIn {
                location: rules.paths.sign_in(path),
            }
        } else {
            Decision::Refused
        };
    }
    if !get {
        return Decision::MethodNotAllowed;
    }
    let v = Visitor {
        session: true,
        console_host: true,
    };
    site(table, host, path, &v, rules, true)
}

/// The hosts a site session may be issued for (`web.routes::handoff`): the space's own routed
/// hosts that serve a site, in its own zones (never a borrowed name, a workers.dev address or a
/// name it lends), and not one of the console's names, whose session is the gate's.
pub fn site_hosts(table: &Compiled, console_names: &[String]) -> Vec<String> {
    table
        .hosts
        .iter()
        .filter(|(h, kind)| {
            matches!(kind, Host::Served { .. })
                && own_host(table, h)
                && !console_names.iter().any(|n| n.eq_ignore_ascii_case(h))
        })
        .map(|(h, _)| h.to_ascii_lowercase())
        .collect()
}

/// A request to a lender's own name for its console, whose page is at `page` (none for a
/// headless console: `/console/`, as before `console_path`): the page, with or without its
/// last slash, and what is under it, and the Worker's own paths (`/_pigeon/`: the gate's, the
/// console's, federation's). Everything else is the site's: with the page at `/_pigeon/` or
/// elsewhere, `/console` and `/console/` too.
pub fn lender_console_path(path: &str, page: Option<&str>) -> bool {
    let bare = bare(path);
    let page = page.unwrap_or(pigeon_spaces_host::CONSOLE_PAGE);
    let slashless = page.trim_end_matches('/');
    bare.starts_with(WORKER_PATH) || bare.starts_with(page) || bare == slashless
}

/// The Worker's own paths, on every name.
pub const WORKER_PATH: &str = "/_pigeon/";

/// The console's page on the space's own lease (plan.md L4): the settings' `console_path`
/// (`configured`) when set, else `/`, since no route serves a site on that name (as on a
/// borrower's lent name, plan.md E3); none for a headless console (`page` none).
pub fn own_lease_page<'a>(page: Option<&'a str>, configured: Option<&'a str>) -> Option<&'a str> {
    page.map(|_| configured.unwrap_or(pigeon_spaces_host::ROOT_PAGE))
}

/// Federation's endpoints: a name that moved still answers them, so a peer that pinned it
/// keeps reaching the space until it pins the new one.
pub const FEDERATION_PATH: &str = "/_pigeon/federation/";

/// How long a moved name's `301` may be kept: as a permanent redirect of the route table.
pub const MOVED_CACHE: &str = "public, max-age=3600";

/// A name of the space that moved (`[[moved]]`), as the Worker answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedName {
    /// The host that moved, lowercase.
    pub from: String,
    /// `https://` and the host it moved to.
    pub to: String,
    /// The console's page on `to`, when `to` is one of the console's names and it serves one:
    /// where a request for the old page goes.
    pub page: Option<String>,
    /// The console's page on `from` before it moved, besides `/console/`: `/` on the space's
    /// own lease.
    pub old_page: Option<String>,
}

/// Where a request for `path` (with its `?query`) on `host` goes when `host` moved: `to` with
/// the same path and query; the old console page (`/console`, `/console/`, or `old_page`) to
/// the console's page on `to`. None for a host that did not move, and for federation's
/// endpoints, which the moved name still answers.
pub fn moved(names: &[MovedName], host: &str, path: &str) -> Option<String> {
    let host = pigeon_web_routes::names::normal_host(host);
    let m = names.iter().find(|m| m.from == host)?;
    let bare = bare(path);
    if bare.starts_with(FEDERATION_PATH) {
        return None;
    }
    let query = path.split_once('?').map(|(_, q)| q);
    if let Some(page) = &m.page {
        let old = bare == "/console"
            || bare == pigeon_spaces_host::CONSOLE_PAGE
            || m.old_page.as_deref() == Some(bare);
        if old {
            return Some(match query {
                Some(q) => format!("{}{page}?{q}", m.to),
                None => format!("{}{page}", m.to),
            });
        }
    }
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    Some(format!("{}{path}", m.to))
}

/// The content type of a key, when the object carries none.
pub use pigeon_web::serve::content_type;

/// The site's content policy when the settings give none: its own stylesheets and images, no
/// script (the site is built with `scripts = false`; `pigeon` refuses a build that ships one),
/// no frames, no forms.
pub const CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Headers every site answer carries, with the content policy `csp`.
pub fn security_headers(csp: &str) -> [(&str, &str); 4] {
    [
        ("content-security-policy", csp),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        ("strict-transport-security", "max-age=31536000"),
    ]
}

/// The one refusal: `web.routes::gate::refused_page()`, `404` with an empty body and fixed
/// headers, sent the same for `GET` and `HEAD`. A lent name's every "never given": an
/// unsigned request, a request signed wrong, a path nothing answers, no session, a refused
/// federation call; and the lender's for a name it never gave.
pub fn refused() -> gate::Page {
    gate::refused_page()
}

/// The one 404 of a lent name: [`refused`].
pub fn not_found() -> gate::Page {
    refused()
}

/// The fixed page a lender with its gate at `paths` sends for the lease table's answer `a` to
/// `method` at `path`; none for a challenge (fresh each time) or a request forwarded.
pub fn lender_page(a: &Lent, method: &str, path: &str, paths: &gate::Paths) -> Option<gate::Page> {
    match a {
        Lent::Gate => Some(paths.page_for(method, path)),
        Lent::NotSignedIn => Some(gate::refused()),
        Lent::Refused => Some(refused()),
        Lent::Challenge | Lent::Proxy(_) => None,
    }
}

/// The fixed page a borrower with its gate at `paths` sends for a decision the console did not
/// answer; none for the site's (and for a redirect to sign in).
pub fn borrower_page(
    d: &Decision,
    method: &str,
    path: &str,
    paths: &gate::Paths,
) -> Option<gate::Page> {
    match d {
        Decision::Gate => Some(paths.page_for(method, path)),
        // The gate's endpoints and the handover were the console's and the handover's to
        // answer; what reaches here is refused.
        Decision::Refused
        | Decision::Challenge
        | Decision::Verify
        | Decision::EnrolOptions
        | Decision::Enrol
        | Decision::Mail => Some(refused()),
        _ => None,
    }
}

/// What a lender's own name answers for its console's paths ([`lender_console_path`]), before
/// the console is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnName {
    /// The sign-in page or an asset, as on every name.
    Page(gate::Page),
    /// Refused: a headless console's path other than federation's and a proposer's.
    Refused,
    /// The console's to answer; what it does not answer is refused.
    Console,
}

/// A lender's own name: `method` at `path` for a console, `headless` or not, its gate at
/// `paths`.
pub fn own_name(method: &str, path: &str, headless: bool, paths: &gate::Paths) -> OwnName {
    if paths.is_page(method, path) {
        OwnName::Page(paths.page_for(method, path))
    } else if headless && !headless_path(path) {
        OwnName::Refused
    } else {
        OwnName::Console
    }
}

/// The paths a headless console answers on a lender's own name: federation's, and a
/// proposer's (the account, the status, the stage, proposals, the read asked for).
pub fn headless_path(path: &str) -> bool {
    let bare = bare(path);
    bare.starts_with("/_pigeon/federation/") || crate::console::proposer_path(bare)
}

#[cfg(test)]
mod tests;
