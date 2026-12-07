//! `web.routes`' own problem codes. The table also answers `kit`'s `routes.*` family
//! (`routes.overlap`, `routes.redirect_and_serve`, `routes.reserved`, `routes.zone`) and the
//! console's mount problems (`console.zone`, `console.path_taken`,
//! `console.shared_origin_scripts`).

use pigeon_kit::problem::Code;

/// No own zone is primary, more than one is, or a borrowed name is beside an own zone.
pub const PRIMARY: Code = Code::new("web.routes.primary");
/// A host is not a lowercase DNS name, or a route names none.
pub const HOST: Code = Code::new("web.routes.host");
/// A path is not one (`/`, `/blog/`).
pub const PATH: Code = Code::new("web.routes.path");
/// A route has no target, or both a site and a redirect.
pub const TARGET: Code = Code::new("web.routes.target");
/// A redirect on a path is on a host no site serves.
pub const REDIRECT_PATH: Code = Code::new("web.routes.redirect_path");
/// A redirect's `to` is not an `https://` URL without a query.
pub const REDIRECT_TARGET: Code = Code::new("web.routes.redirect_target");
/// A redirect's status is not 301, 302, 307 or 308.
pub const REDIRECT_STATUS: Code = Code::new("web.routes.redirect_status");
/// A redirect points at a host that redirects too.
pub const REDIRECT_LOOP: Code = Code::new("web.routes.redirect_loop");
/// A private path is on a host that serves nothing (a redirect, or no route).
pub const ACCESS_HOST: Code = Code::new("web.routes.access_host");
/// `allow` names someone who is not `members`, `visitor:<id>` or `group:<name>`.
pub const WHO: Code = Code::new("web.routes.who");
/// A lent name is not a first-level label of an own zone, or is reserved.
pub const LEND: Code = Code::new("web.routes.lend");
/// A borrowed name is used for what its lease does not allow.
pub const LEASE: Code = Code::new("web.routes.lease");
/// A host (the console's, a lent name) already answers a route.
pub const HOST_TAKEN: Code = Code::new("web.routes.host_taken");
/// A note: a zone has no route, so it answers 404 everywhere.
pub const ZONE_UNROUTED: Code = Code::new("web.routes.zone_unrouted");

/// Every own code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (PRIMARY, "No own zone is primary, or more than one is."),
    (HOST, "A host is not a lowercase DNS name."),
    (PATH, "A path is not one, such as / or /blog/."),
    (TARGET, "A route has no target, or two."),
    (
        REDIRECT_PATH,
        "A redirect on a path is on a host no site serves.",
    ),
    (REDIRECT_TARGET, "A redirect's target is not an https URL."),
    (
        REDIRECT_STATUS,
        "A redirect's status is not 301, 302, 307 or 308.",
    ),
    (REDIRECT_LOOP, "A redirect points at a host that redirects."),
    (
        ACCESS_HOST,
        "A private path is on a host that serves nothing.",
    ),
    (WHO, "allow names no one a private path can admit."),
    (
        LEND,
        "A lent name is not a label of an own zone, or is reserved.",
    ),
    (LEASE, "A borrowed name is used beyond its lease."),
    (HOST_TAKEN, "A host already answers a route."),
    (ZONE_UNROUTED, "A zone has no route and answers 404."),
];
