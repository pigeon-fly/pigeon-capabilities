//! The site's session handoff: how the owner, signed in on the console's name, reads the
//! private pages of a site on another of the space's hosts (its apex, say), where the console's
//! passkeys cannot be used (their relying party is the console's name).
//!
//! 1. A site host's `GET` [`SIGN_IN`]`?next=/path` sends the visitor to the console's gate
//!    ([`to_console`]) with a `next` that, once signed in, is the console's [`TICKET`]
//!    `?host=<site host>&next=/path`.
//! 2. The console, with its session, issues a [`Ticket`] ([`issue`]): signed with a key derived
//!    from a Worker secret ([`ticket_key`]), bound to the site host and the person, lasting
//!    [`TICKET_TTL_MS`], and single use (the host keeps its id until it is taken). It answers a
//!    redirect to the site host's [`SESSION`] ([`to_site`]).
//! 3. The site host checks the ticket ([`open`]), takes its id, and sets [`SESSION_COOKIE`]
//!    ([`session_cookie`]: `__Host-`, `HttpOnly`, `Secure`, `SameSite=Lax`, [`SESSION_TTL_MS`]),
//!    then goes to `next`. [`SIGN_OUT`] clears it.
//!
//! The site's 404 page carries a sign-in link when the gate refuses ([`with_link`]): the
//! template writes [`MARKER`] where it wants it, and the Worker fills it in; a page without the
//! marker gets the link before `</body>`.

use base64::Engine;
use hmac::{Hmac, Mac};
use pigeon_kit::Env;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::gate::{Paths, encode, safe_next};

/// Where the handoff's paths live on a host: under the Worker's reserved `/_pigeon/`.
pub const PREFIX: &str = "/_pigeon/site/";
/// `GET ?next=`: on a site host, the way to the console's gate.
pub const SIGN_IN: &str = "/_pigeon/site/sign-in";
/// `GET ?host=&next=`: on the console's name, with its session, a ticket for the site host.
pub const TICKET: &str = "/_pigeon/site/ticket";
/// `GET ?ticket=&next=`: on the site host, the ticket taken and the site session begun.
pub const SESSION: &str = "/_pigeon/site/session";
/// `GET` or `POST`: on the site host, the site session ended.
pub const SIGN_OUT: &str = "/_pigeon/site/sign-out";
/// The site session's cookie (`__Host-`: this host only, no `Domain`).
pub const SESSION_COOKIE: &str = "__Host-pigeon-site";
/// How long a site session lasts: 12 hours, as the console's.
pub const SESSION_TTL_MS: i64 = 12 * 60 * 60 * 1000;
/// How long a ticket may be taken: a minute.
pub const TICKET_TTL_MS: i64 = 60_000;
/// The label of the env's random stream ticket and session ids are drawn from.
pub const RNG_LABEL: &str = "web.routes.handoff";
/// The label of the env's random stream a site session's id is drawn from.
pub const SESSION_LABEL: &str = "web.routes.handoff.session";
/// What a ticket's key is derived for ([`ticket_key`]).
pub const KEY_LABEL: &str = "pigeon.site.ticket.v1";
/// The element a site's 404 page holds where the sign-in link goes ([`with_link`]).
pub const MARKER: &str = "<a data-pigeon-sign-in hidden></a>";

type HmacSha256 = Hmac<Sha256>;

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn mac(key: &[u8; 32], data: &[u8]) -> HmacSha256 {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    m.update(data);
    m
}

/// The key tickets are signed with, derived from a Worker secret (HMAC-SHA256 of
/// [`KEY_LABEL`] under it): never the secret itself, and nothing else signs with it.
pub fn ticket_key(secret: &str) -> [u8; 32] {
    let mut m = <HmacSha256 as Mac>::new_from_slice(secret.trim().as_bytes())
        .unwrap_or_else(|_| unreachable!());
    m.update(KEY_LABEL.as_bytes());
    m.finalize().into_bytes().into()
}

/// A ticket: one site session for `person` on `host`, to be taken by `expires_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// 32 random bytes, base64url: what the host keeps until it is taken.
    pub id: String,
    /// The site host, lowercase.
    pub host: String,
    /// Who signed in on the console.
    pub person: String,
    /// Where the site session goes first: a path on `host`.
    pub next: String,
    pub expires_ms: i64,
}

/// Why a ticket is refused. Every refusal is answered the same; the reason is for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a ticket's shape.
    Malformed,
    /// Not signed with this space's key.
    Signature,
    /// Past its minute.
    Expired,
    /// For another host.
    Host,
}

/// A ticket for `person` on `host`, going to `next` (`/` unless [`safe_next`] allows it), and
/// its token: the ticket's JSON and its signature under `key`, each base64url, joined by `.`.
pub fn issue(key: &[u8; 32], env: &Env, host: &str, person: &str, next: &str) -> (String, Ticket) {
    let t = Ticket {
        id: b64(&env.bytes::<32>(RNG_LABEL)),
        host: crate::names::normal_host(host),
        person: person.to_owned(),
        next: safe_next(next).unwrap_or("/").to_owned(),
        expires_ms: env.now_ms + TICKET_TTL_MS,
    };
    let body = b64(&serde_json::to_vec(&t).unwrap_or_default());
    let sig = b64(&mac(key, body.as_bytes()).finalize().into_bytes());
    (format!("{body}.{sig}"), t)
}

/// The ticket `token` holds, if it is signed under `key`, for `host`, and not past its minute
/// at `now_ms`. Whether it was already taken is the host's to check (it keeps the id).
pub fn open(key: &[u8; 32], token: &str, host: &str, now_ms: i64) -> Result<Ticket, Refused> {
    let (body, sig) = token.split_once('.').ok_or(Refused::Malformed)?;
    let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(sig)
        .map_err(|_| Refused::Malformed)?;
    mac(key, body.as_bytes())
        .verify_slice(&sig)
        .map_err(|_| Refused::Signature)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(body)
        .map_err(|_| Refused::Malformed)?;
    let t: Ticket = serde_json::from_slice(&bytes).map_err(|_| Refused::Malformed)?;
    if now_ms >= t.expires_ms {
        return Err(Refused::Expired);
    }
    if t.host != crate::names::normal_host(host) {
        return Err(Refused::Host);
    }
    if safe_next(&t.next).is_none() {
        return Err(Refused::Malformed);
    }
    Ok(t)
}

/// A new site session's id: 32 random bytes, base64url (a gate session id's shape).
pub fn session_id(env: &Env) -> String {
    b64(&env.bytes::<32>(SESSION_LABEL))
}

/// The `Set-Cookie` of site session `id`: this host only, never to script, sent on a link
/// from elsewhere (`Lax`, so the console's redirect back lands signed in).
pub fn session_cookie(id: &str) -> String {
    format!(
        "{SESSION_COOKIE}={id}; Path=/; Max-Age={}; HttpOnly; Secure; SameSite=Lax",
        SESSION_TTL_MS / 1000
    )
}

/// The `Set-Cookie` that ends a site session.
pub fn cleared_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax")
}

/// The site session id a `Cookie` header carries, if it has a session id's shape.
pub fn session_value(cookie_header: Option<&str>) -> Option<&str> {
    cookie_header?
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .find(|(n, _)| n.trim() == SESSION_COOKIE)
        .map(|(_, v)| v.trim())
        .filter(|v| crate::gate::is_session_id(v))
}

/// The value of `name` in `path`'s query, percent-decoded.
pub fn param(path: &str, name: &str) -> Option<String> {
    let query = path.split('#').next()?.split_once('?')?.1;
    let raw = query
        .split('&')
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))?;
    pigeon_web::serve::decode(raw)
}

/// A site host's way to sign in: [`SIGN_IN`] with `next`.
pub fn sign_in(next: &str) -> String {
    format!("{SIGN_IN}?next={}", encode(safe_next(next).unwrap_or("/")))
}

/// The console's ticket path for `site_host`, going to `next` after.
pub fn ticket_path(site_host: &str, next: &str) -> String {
    format!(
        "{TICKET}?host={}&next={}",
        encode(&crate::names::normal_host(site_host)),
        encode(safe_next(next).unwrap_or("/"))
    )
}

/// Where a site host's [`SIGN_IN`] sends the visitor: the console's gate (at `gate`, on
/// `console_host`), going on to the ticket for `site_host` and `next`.
pub fn to_console(console_host: &str, gate: &Paths, site_host: &str, next: &str) -> String {
    format!(
        "https://{}{}",
        crate::names::normal_host(console_host),
        gate.sign_in(&ticket_path(site_host, next))
    )
}

/// Where the console sends a ticket: the site host's [`SESSION`].
pub fn to_site(site_host: &str, token: &str, next: &str) -> String {
    format!(
        "https://{}{SESSION}?ticket={}&next={}",
        crate::names::normal_host(site_host),
        encode(token),
        encode(safe_next(next).unwrap_or("/"))
    )
}

fn attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `html` (a site's 404 page) with a sign-in link to `href`: in place of [`MARKER`] when the
/// page holds it, else in a paragraph before `</body>` (at the end when there is none). The
/// same link whatever the page is for.
pub fn with_link(html: &str, href: &str) -> String {
    let link = format!("<a data-pigeon-sign-in href=\"{}\">Sign in</a>", attr(href));
    if html.contains(MARKER) {
        return html.replacen(MARKER, &link, 1);
    }
    let para = format!("<p class=\"pigeon-sign-in\">{link}</p>\n");
    match html.rfind("</body>") {
        Some(at) => format!("{}{para}{}", &html[..at], &html[at..]),
        None => format!("{html}{para}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const HOST: &str = "example.test";
    const NOW: i64 = 1_796_000_000_000;

    fn env() -> Env {
        Env {
            now_ms: NOW,
            entropy: [7; 32],
        }
    }

    #[test]
    fn a_ticket_opens_once_signed_for_its_host_within_its_minute() {
        let key = ticket_key("a-secret");
        let (token, t) = issue(&key, &env(), "Example.Test", "owner", "/notes/?a=1");
        assert_eq!(t.host, HOST);
        assert_eq!(t.next, "/notes/?a=1");
        assert_eq!(t.expires_ms, NOW + TICKET_TTL_MS);
        assert_eq!(open(&key, &token, HOST, NOW), Ok(t.clone()));
        assert_eq!(open(&key, &token, HOST, NOW + TICKET_TTL_MS - 1), Ok(t));
        // Expiry, host binding, the key.
        assert_eq!(
            open(&key, &token, HOST, NOW + TICKET_TTL_MS),
            Err(Refused::Expired)
        );
        assert_eq!(
            open(&key, &token, "other.example.test", NOW),
            Err(Refused::Host)
        );
        assert_eq!(
            open(&ticket_key("another"), &token, HOST, NOW),
            Err(Refused::Signature)
        );
        assert_ne!(ticket_key("a-secret"), ticket_key("another"));
    }

    #[test]
    fn a_ticket_altered_is_refused() {
        let key = ticket_key("a-secret");
        let (token, t) = issue(&key, &env(), HOST, "owner", "/");
        let (body, sig) = token.split_once('.').unwrap();
        // Another host, person or expiry under the same signature.
        for change in [
            Ticket {
                host: "other.example.test".into(),
                ..t.clone()
            },
            Ticket {
                person: "person-b".into(),
                ..t.clone()
            },
            Ticket {
                expires_ms: NOW + 10 * TICKET_TTL_MS,
                ..t.clone()
            },
        ] {
            let forged = format!("{}.{sig}", b64(&serde_json::to_vec(&change).unwrap()));
            assert_eq!(
                open(&key, &forged, &change.host, NOW),
                Err(Refused::Signature)
            );
        }
        for bad in ["", "x", "a.b", &format!("{body}."), &format!(".{sig}")] {
            assert!(open(&key, bad, HOST, NOW).is_err(), "{bad}");
        }
        // A next that is not a path here is never issued.
        let (_, t) = issue(&key, &env(), HOST, "owner", "//elsewhere.test/");
        assert_eq!(t.next, "/");
    }

    #[test]
    fn the_cookie_is_this_hosts_only_and_lax() {
        let c = session_cookie("abc");
        assert!(c.starts_with("__Host-pigeon-site=abc; Path=/;"));
        for part in ["HttpOnly", "Secure", "SameSite=Lax", "Max-Age=43200"] {
            assert!(c.contains(part), "{part}");
        }
        assert!(!c.contains("Domain"));
        assert!(cleared_cookie().contains("Max-Age=0"));
        let id = session_id(&env());
        assert!(crate::gate::is_session_id(&id));
        let header = format!("a=1; {SESSION_COOKIE}={id}");
        assert_eq!(session_value(Some(&header)), Some(id.as_str()));
        assert_eq!(session_value(Some("__Host-pigeon-site=short")), None);
        assert_eq!(
            session_value(Some(&format!("__Host-pigeon-gate={id}"))),
            None
        );
    }

    #[test]
    fn the_way_to_the_console_and_back() {
        let gate = Paths::default();
        let to = to_console("Console.Example.Test", &gate, "Example.Test", "/a?c=1&d=2");
        assert_eq!(
            to,
            "https://console.example.test/_pigeon/gate/?next=/_pigeon/site/ticket%3Fhost%3Dexample.test%26next%3D/a%253Fc%253D1%2526d%253D2"
        );
        // The gate's `next`, read back, is the ticket path; its own `next` the page.
        let next =
            crate::gate::next_param(&to.replace("https://console.example.test", "")).unwrap();
        assert_eq!(
            next,
            "/_pigeon/site/ticket?host=example.test&next=/a%3Fc%3D1%26d%3D2"
        );
        assert_eq!(param(&next, "host").as_deref(), Some(HOST));
        assert_eq!(param(&next, "next").as_deref(), Some("/a?c=1&d=2"));
        assert_eq!(sign_in("//evil.test"), "/_pigeon/site/sign-in?next=/");
        assert_eq!(
            to_site(HOST, "t.k", "/x"),
            "https://example.test/_pigeon/site/session?ticket=t.k&next=/x"
        );
    }

    #[test]
    fn the_link_goes_in_the_marker_or_before_the_body_ends() {
        let href = "/_pigeon/site/sign-in?next=/a&b";
        let with = with_link(&format!("<main>gone {MARKER}</main>"), href);
        assert_eq!(
            with,
            "<main>gone <a data-pigeon-sign-in href=\"/_pigeon/site/sign-in?next=/a&amp;b\">Sign in</a></main>"
        );
        let without = with_link("<html><body><p>gone</p></body></html>", href);
        assert!(without.ends_with("</p>\n</body></html>"), "{without}");
        assert!(without.contains("data-pigeon-sign-in href="));
        assert!(with_link("gone", href).starts_with("gone<p"));
    }
}
