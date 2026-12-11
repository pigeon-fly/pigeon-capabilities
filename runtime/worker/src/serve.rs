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
//!   404) but the sign-in page at `/_pigeon/gate/` and the gate's endpoints under it; the mail
//!   handover is the lender's own endpoint. With a session the table answers per path.
//!
//! What every refusal sends is [`refused`], whatever the method: [`lender_page`],
//! [`borrower_page`] and [`own_name`] say which answers are fixed pages and which those are.
//!
//! Files are stored as `pigeon build` lays them out: public files at their site path, private
//! ones under `_private/` (not served yet), the runtime's own objects under `_pigeon/` (never
//! served).

use pigeon_spaces_names::lend::Answer as Lent;
use pigeon_web_routes::{Access, Answer, Compiled, gate, resolve};

use crate::lend::{MAIL_PATH, bare};

pub use pigeon_web::serve::{Directory, NOT_FOUND_PAGE};

/// What the Worker answers at `/_pigeon/version` (a lender's).
pub const VERSION_PATH: &str = "/_pigeon/version";

/// What the Worker does for one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// `web.routes::gate::page_for(method, path)`: the sign-in page at `gate::PATH`, or one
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
    /// Read `key` from the site bucket. When it is missing and `index` is set, the path names
    /// a directory: redirect to `index` (the path with a slash) if `index`'s file exists.
    Object {
        key: String,
        index: Option<Directory>,
        /// Served behind the gate or an `[[access]]` row: read from the gated bucket, never
        /// the public one.
        gated: bool,
    },
    Redirect {
        location: String,
        status: u16,
        cache: String,
    },
    /// The Worker's own: what it serves.
    Version,
    /// 404, with the site's 404 page when `page`.
    NotFound { page: bool },
    /// Only `GET` and `HEAD` are answered for the site.
    MethodNotAllowed,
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

fn site(table: &Compiled, host: &str, path: &str, gated: bool) -> Decision {
    let resolved = resolve(table, host, path);
    let served = |page| Decision::NotFound { page };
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
            if !gated && bare(path) == VERSION_PATH {
                Decision::Version
            } else {
                served(!gated)
            }
        }
        // No visitor sign-in yet: a private path answers as nothing there.
        Answer::Serve { .. }
            if !(resolved.access == Access::Public
                || (gated && matches!(resolved.access, Access::Gate { .. }))) =>
        {
            served(true)
        }
        Answer::Serve { path: rel, .. } => match pigeon_web::serve::object(&rel) {
            Some(o) => Decision::Object {
                key: o.key,
                index: o.index,
                gated: resolved.access != Access::Public,
            },
            None => served(true),
        },
        Answer::Console { .. } | Answer::Forward { .. } | Answer::NotFound => served(true),
    }
}

/// A lender's decision for `method` on `host` at `path` (with its `?query`), against `table`
/// whose primary zone is `primary`.
pub fn decide(table: &Compiled, primary: &str, method: &str, host: &str, path: &str) -> Decision {
    if method != "GET" && method != "HEAD" {
        return Decision::MethodNotAllowed;
    }
    let host = if is_preview(host) { primary } else { host };
    site(table, host, path, false)
}

/// A borrower's decision for a signed request: `method` on the lent `host` at `path` (with its
/// `?query`), `session` when the visitor is signed in.
pub fn decide_lent(
    table: &Compiled,
    host: &str,
    method: &str,
    path: &str,
    session: bool,
) -> Decision {
    let post = method.eq_ignore_ascii_case("POST");
    if post && bare(path) == MAIL_PATH {
        return Decision::Mail;
    }
    match gate::endpoint(method, path) {
        Some("challenge") => return Decision::Challenge,
        Some("verify") => return Decision::Verify,
        Some("enrol_options") => return Decision::EnrolOptions,
        Some("enrol") => return Decision::Enrol,
        _ => {}
    }
    // The sign-in page and its assets are the same for everyone, signed in or not.
    if gate::is_page(method, path) {
        return Decision::Gate;
    }
    if !session {
        return Decision::Refused;
    }
    if method != "GET" && method != "HEAD" {
        return Decision::MethodNotAllowed;
    }
    site(table, host, path, true)
}

/// A request to a lender's own name for its console: `/console`, and the Worker's own paths
/// (`/_pigeon/`: the gate's, the console's, federation's). Everything else is the site's.
pub fn lender_console_path(path: &str) -> bool {
    let bare = bare(path);
    bare == "/console" || bare.starts_with("/console/") || bare.starts_with("/_pigeon/")
}

/// The console's page on the space's own lease (plan.md L4): `/`, since no route serves a
/// site on that name (as on a borrower's lent name, plan.md E3); none for a headless console.
pub fn own_lease_page(page: Option<&'static str>) -> Option<&'static str> {
    page.map(|_| pigeon_spaces_host::ROOT_PAGE)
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

/// The fixed page a lender sends for the lease table's answer `a` to `method` at `path`; none
/// for a challenge (fresh each time) or a request forwarded.
pub fn lender_page(a: &Lent, method: &str, path: &str) -> Option<gate::Page> {
    match a {
        Lent::Gate => Some(gate::page_for(method, path)),
        Lent::NotSignedIn => Some(gate::refused()),
        Lent::Refused => Some(refused()),
        Lent::Challenge | Lent::Proxy(_) => None,
    }
}

/// The fixed page a borrower sends for a decision the console did not answer; none for the
/// site's.
pub fn borrower_page(d: &Decision, method: &str, path: &str) -> Option<gate::Page> {
    match d {
        Decision::Gate => Some(gate::page_for(method, path)),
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

/// A lender's own name: `method` at `path` for a console, `headless` or not.
pub fn own_name(method: &str, path: &str, headless: bool) -> OwnName {
    if gate::is_page(method, path) {
        OwnName::Page(gate::page_for(method, path))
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
