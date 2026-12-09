//! The gate: how a host whose face is `gate` (the default) signs a visitor in with a passkey,
//! and the one answer for everything it never gives.
//!
//! **Refusal.** Until its visitor has signed in, a `gate` host answers every path but the gate's
//! own with [`refused_page`]: `404`, an empty body and the fixed [`REFUSED_HEADERS`], for `GET`
//! and `HEAD` alike, never a redirect. A browser shows its own error page. A lender answers the
//! same for every unknown, expired or never-given name, a headless console's paths, and a
//! refused federation call, so "unknown" and "refused" cannot be told apart.
//!
//! **Sign-in.** The sign-in page lives at one fixed path, [`PATH`] (`/_pigeon/gate/`), with its
//! two assets ([`JS`], [`CSS`]) and its endpoints ([`CHALLENGE`], [`VERIFY`], [`ENROL_OPTIONS`],
//! [`ENROL`]) under it, in the Worker's reserved `/_pigeon/`. Every name under a lending zone
//! answers it, unknown ones included, byte for byte the same: the page and its assets are
//! constants rendered from no per-space input ([`page_for`]), their headers are fixed, their
//! status 200. For an unknown name the lender answers the endpoints itself with responses of
//! the same shape: a fresh random challenge with no `allowCredentials`, so discoverable
//! passkeys are offered ([`challenge_options`]), and, for a verification or an enrolment, a
//! failure the one way every failure is ([`refused`]): a borrower answers a wrong, expired or
//! used enrolment code with the same. Once signed in, the page goes where the verification
//! says (its `next`, the console's page), and the session cookie lets the host's paths through.
//!
//! **Content policy.** The page has no inline script or style: its script and style sheet are
//! [`SCRIPT`] and [`STYLE`], served at [`JS`] and [`CSS`]. Every gate answer carries its own
//! fixed [`CSP`]; a host sends a gate answer with exactly its headers, nothing added or
//! replaced.

use base64::Engine;
use pigeon_kit::Env;
use pigeon_kit::env::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The sign-in page's one path (`GET` or `HEAD`, any query), and where the gate's endpoints
/// and assets live: under the Worker's reserved `/_pigeon/`.
pub const PATH: &str = "/_pigeon/gate/";
/// `POST`: a fresh WebAuthn challenge for the host.
pub const CHALLENGE: &str = "/_pigeon/gate/challenge";
/// `POST`: the passkey's assertion; on success the visitor's session cookie.
pub const VERIFY: &str = "/_pigeon/gate/verify";
/// `POST {"code"}`: for a live, unused enrolment code, WebAuthn creation options for the
/// host's first passkey; otherwise [`refused`].
pub const ENROL_OPTIONS: &str = "/_pigeon/gate/enrol/options";
/// `POST {"code", "registration"}`: the new passkey; on success the code is spent and the
/// visitor's session cookie set; otherwise [`refused`].
pub const ENROL: &str = "/_pigeon/gate/enrol";
/// `GET`: the page's script ([`SCRIPT`]).
pub const JS: &str = "/_pigeon/gate/gate.js";
/// `GET`: the page's style sheet ([`STYLE`]).
pub const CSS: &str = "/_pigeon/gate/gate.css";
/// The session cookie the gate sets once signed in (`__Host-`: this host only, no `Domain`).
pub const SESSION_COOKIE: &str = "__Host-pigeon-gate";
/// The length of a session id: 32 random bytes, base64url without padding.
pub const SESSION_ID_LEN: usize = 43;
/// How long a challenge may be answered, in milliseconds.
pub const TIMEOUT_MS: u64 = 60_000;
/// The label of the env's random stream a challenge is drawn from.
pub const RNG_LABEL: &str = "web.routes.gate";
/// The content policy every gate answer carries: its own script, style and endpoints only.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// A fixed answer: status, headers and body, the same wherever it is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The gate page's HTML: no host, space, name or title in it, no inline script or style. Its
/// script ([`SCRIPT`]) signs in with a passkey, or, behind "Have an enrolment code?", enrols
/// the first one.
pub const HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>Sign in</title>
<link rel="stylesheet" href="/_pigeon/gate/gate.css">
<script src="/_pigeon/gate/gate.js" defer></script>
</head>
<body class="dots">
<main>
<h1>This site is <em>private.</em></h1>
<div class="frame"><div class="card">
<button id="go" class="btn btn-primary btn-big" type="button">Sign in with a passkey</button>
<p id="enrol" hidden><label for="code" class="label">Enrolment code</label><span class="row"><input id="code" type="text" autocomplete="off" spellcheck="false"> <button id="enrol-go" class="btn btn-big" type="button">Enrol</button></span></p>
<p class="more"><button id="have-code" class="link" type="button">Have an enrolment code?</button></p>
</div></div>
<p id="msg" role="status"></p>
</main>
</body>
</html>
"#;

/// The gate page's script, served at [`JS`]. Sign-in: [`CHALLENGE`], the browser's passkey
/// prompt, the assertion to [`VERIFY`], then once a session is set the answer's `next` (a path
/// on this host; `/` otherwise). Enrolment: the code to [`ENROL_OPTIONS`], the browser's
/// passkey creation, the registration and the code to [`ENROL`], then its `next`. Every failure
/// shows the same "Not signed in.".
pub const SCRIPT: &str = r#""use strict";
const b64 = s => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
const enc = a => btoa(String.fromCharCode(...new Uint8Array(a))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const $ = id => document.getElementById(id);
const fail = () => { $("msg").textContent = "Not signed in."; };
const post = (path, body) => fetch(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
const go = async res => { const r = await res.json(); const n = r && r.next; location.assign(typeof n === "string" && n.startsWith("/") && !n.startsWith("//") ? n : "/"); };
async function signIn() {
  const o = await (await post("/_pigeon/gate/challenge", {})).json();
  o.challenge = b64(o.challenge);
  const c = await navigator.credentials.get({ publicKey: o });
  const r = c.response;
  const res = await post("/_pigeon/gate/verify", {
    id: c.id, clientDataJSON: enc(r.clientDataJSON), authenticatorData: enc(r.authenticatorData),
    signature: enc(r.signature), userHandle: r.userHandle ? enc(r.userHandle) : null });
  if (!res.ok) { throw new Error("refused"); }
  await go(res);
}
async function enrol() {
  const code = $("code").value.trim();
  const got = await post("/_pigeon/gate/enrol/options", { code });
  if (!got.ok) { throw new Error("refused"); }
  const o = await got.json();
  o.challenge = b64(o.challenge);
  o.user.id = b64(o.user.id);
  (o.excludeCredentials || []).forEach(c => { c.id = b64(c.id); });
  const c = await navigator.credentials.create({ publicKey: o });
  const r = c.response;
  const res = await post("/_pigeon/gate/enrol", { code, registration: {
    id: c.id, clientDataJSON: enc(r.clientDataJSON), authenticatorData: enc(r.getAuthenticatorData()),
    publicKey: enc(r.getPublicKey()), publicKeyAlgorithm: r.getPublicKeyAlgorithm() } });
  if (!res.ok) { throw new Error("refused"); }
  await go(res);
}
document.addEventListener("DOMContentLoaded", () => {
  $("go").addEventListener("click", () => signIn().catch(fail));
  $("have-code").addEventListener("click", () => { $("enrol").hidden = false; $("code").focus(); });
  $("enrol-go").addEventListener("click", () => enrol().catch(fail));
  $("code").addEventListener("keydown", e => { if (e.key === "Enter") { enrol().catch(fail); } });
});
"#;

/// The gate page's style sheet, served at [`CSS`].
pub const STYLE: &str = concat!(
    pigeon_web::look_css!(),
    "body{min-height:100vh;display:grid;place-items:center;padding:48px 20px}\n\
main{width:100%;max-width:380px;display:grid;gap:22px;justify-items:center;text-align:center}\n\
h1{margin:0;font:600 30px/1.15 var(--font);letter-spacing:-.025em;text-shadow:0 0 18px var(--bg),0 0 6px var(--bg)}\n\
h1 em{font-style:normal;color:var(--accent)}\n\
.frame{width:100%}.card{display:grid;gap:14px}\n\
#go{width:100%}\n\
#enrol{margin:0;padding-top:14px;border-top:1px solid var(--line);display:grid;gap:8px;text-align:left}\n\
#enrol[hidden]{display:none}\n\
#enrol .row{display:flex;gap:8px}\n\
#code{flex:1 1 auto;min-width:0;height:44px;padding:0 12px;border-radius:var(--radius);border:1px solid var(--line-strong);background:var(--sunk);font-family:var(--font-mono)}\n\
.more{margin:0}#enrol:not([hidden])+.more{display:none}\n\
button.link{min-height:32px;background:none;border:0;padding:0 8px;color:var(--fg-2);font-size:12.5px;text-decoration:underline;text-underline-offset:3px;cursor:pointer}\n\
#msg{margin:0;min-height:28px}\n\
#msg:not(:empty){display:inline-flex;align-items:center;gap:8px;height:28px;padding:0 12px;border-radius:999px;border:1px solid var(--orange);background:var(--card);color:var(--orange);font-size:12.5px;font-weight:500}\n\
#msg:not(:empty)::before{content:\"\";width:6px;height:6px;border-radius:50%;background:var(--orange)}\n"
);

/// The fixed headers of every gate answer: one content type, never cached, the gate's [`CSP`].
pub fn fixed_headers(content_type: &str) -> Vec<(String, String)> {
    vec![
        ("content-type".into(), content_type.into()),
        ("cache-control".into(), "no-store".into()),
        ("content-security-policy".into(), CSP.into()),
        ("referrer-policy".into(), "no-referrer".into()),
        ("x-content-type-options".into(), "nosniff".into()),
        ("x-robots-tag".into(), "noindex".into()),
    ]
}

/// The gate page: status 200, fixed headers, [`HTML`]. Byte-identical from the lender and the
/// borrower, for every host.
pub fn page() -> Page {
    Page {
        status: 200,
        headers: fixed_headers("text/html; charset=utf-8"),
        body: HTML.to_owned(),
    }
}

/// The page's script at [`JS`].
pub fn script() -> Page {
    Page {
        status: 200,
        headers: fixed_headers("text/javascript; charset=utf-8"),
        body: SCRIPT.to_owned(),
    }
}

/// The page's style sheet at [`CSS`].
pub fn style() -> Page {
    Page {
        status: 200,
        headers: fixed_headers("text/css; charset=utf-8"),
        body: STYLE.to_owned(),
    }
}

/// Whether `path` (with any `?query`) is one of the gate's assets, [`JS`] or [`CSS`].
pub fn is_asset(path: &str) -> bool {
    matches!(bare(path), JS | CSS)
}

fn bare(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or("/")
}

fn get_or_head(method: &str) -> bool {
    method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
}

/// Whether `method` at `path` (with any `?query`) is the sign-in page or one of its assets:
/// `GET` or `HEAD` of [`PATH`], [`JS`] or [`CSS`]. The same on every host, signed in or not.
pub fn is_page(method: &str, path: &str) -> bool {
    get_or_head(method) && matches!(bare(path), PATH | JS | CSS)
}

/// What a `gate` host answers for `method` at `path` (with any `?query`) that is not an
/// endpoint and not let through: `GET` or `HEAD` of [`PATH`] the page, of an asset the asset;
/// anything else, [`refused_page`]. The same from every host.
pub fn page_for(method: &str, path: &str) -> Page {
    if !get_or_head(method) {
        return refused_page();
    }
    match bare(path) {
        PATH => page(),
        JS => script(),
        CSS => style(),
        _ => refused_page(),
    }
}

/// The status of [`refused_page`]: not found. Not `403` (it says something is there), not
/// `421` (browsers retry it), never a redirect.
pub const REFUSED_STATUS: u16 = 404;

/// The headers of [`refused_page`], all of them, in this order: nothing per host, per space or
/// per request (no `content-type` for the empty body, no cookie, no timing).
pub const REFUSED_HEADERS: [(&str, &str); 4] = [
    ("cache-control", "no-store"),
    ("referrer-policy", "no-referrer"),
    ("x-content-type-options", "nosniff"),
    ("x-robots-tag", "noindex"),
];

/// The one answer for everything never given: [`REFUSED_STATUS`], [`REFUSED_HEADERS`], an
/// empty body; for `GET` and `HEAD` alike. Built from constants only, so every caller sends the
/// same bytes: an unknown or expired lent name, a `gate` name without a session, a headless
/// console's paths, a borrower's request without a session, a refused federation call.
pub fn refused_page() -> Page {
    Page {
        status: REFUSED_STATUS,
        headers: REFUSED_HEADERS
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: String::new(),
    }
}

/// The gate endpoint `method` at `path` names, if any: `challenge`, `verify`, `enrol_options`
/// or `enrol` (each `POST` only).
pub fn endpoint(method: &str, path: &str) -> Option<&'static str> {
    if !method.eq_ignore_ascii_case("POST") {
        return None;
    }
    match bare(path) {
        CHALLENGE => Some("challenge"),
        VERIFY => Some("verify"),
        ENROL_OPTIONS => Some("enrol_options"),
        ENROL => Some("enrol"),
        _ => None,
    }
}

/// A gate endpoint's JSON answer: status 200, the fixed JSON headers, `body` (a challenge's
/// options, an enrolment's creation options, or `{"ok":true}`; a host adds a `Set-Cookie` to
/// the last when a session begins).
pub fn json_page(body: &Value) -> Page {
    Page {
        status: 200,
        headers: fixed_headers("application/json"),
        body: body.to_string(),
    }
}

/// WebAuthn request options for `host` with `challenge` (32 random bytes): `allowCredentials`
/// empty, so the browser offers discoverable passkeys; the same shape from the borrower and
/// from a lender answering for an unknown name.
pub fn challenge_options(host: &str, challenge: &[u8; 32]) -> Value {
    json!({
        "challenge": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(challenge),
        "rpId": crate::names::normal_host(host),
        "allowCredentials": [],
        "userVerification": "required",
        "timeout": TIMEOUT_MS,
    })
}

/// A fresh challenge from the env's entropy, and its options for `host` ([`CHALLENGE`]'s
/// answer, `application/json`, status 200).
pub fn challenge(env: &Env, host: &str) -> (Value, [u8; 32]) {
    let mut bytes = [0u8; 32];
    env.rng(RNG_LABEL).fill_bytes(&mut bytes);
    (challenge_options(host, &bytes), bytes)
}

/// [`VERIFY`]'s, [`ENROL_OPTIONS`]'s and [`ENROL`]'s answer to every failure (a wrong,
/// expired or used code included), and to every attempt on an unknown name: one status,
/// headers and body. (The endpoints' own refusal, which the page's script reads; everything
/// else never given is [`refused_page`].)
pub fn refused() -> Page {
    Page {
        status: 401,
        headers: fixed_headers("application/json"),
        body: r#"{"ok":false,"error":"not signed in"}"#.to_owned(),
    }
}

/// The `Set-Cookie` of a session `id` lasting `max_age_s` seconds: this host only, never to
/// script, never cross-site.
pub fn session_cookie(id: &str, max_age_s: i64) -> String {
    format!("{SESSION_COOKIE}={id}; Path=/; Max-Age={max_age_s}; HttpOnly; Secure; SameSite=Strict")
}

/// The `Set-Cookie` that ends a session.
pub fn cleared_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict")
}

/// The session id a `Cookie` header carries in the gate's cookie, if any (the borrower checks
/// it).
pub fn session_value(cookie_header: Option<&str>) -> Option<&str> {
    cookie_header?
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .find(|(n, _)| n.trim() == SESSION_COOKIE)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

/// Whether `v` has a session id's shape: [`SESSION_ID_LEN`] base64url characters. Only such a
/// value is worth a lookup; anything else is no session.
pub fn is_session_id(v: &str) -> bool {
    v.len() == SESSION_ID_LEN
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `cookie_header` carries a gate session cookie whose value has a session id's shape
/// ([`is_session_id`]). Whether it is a live session is the borrower's to check; a lender
/// forwards on it, and on nothing less, so a cookie of any other shape is refused where it
/// arrives, as for a name never given.
pub fn has_session(cookie_header: &str) -> bool {
    cookie_header
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .any(|(name, value)| name.trim() == SESSION_COOKIE && is_session_id(value.trim()))
}

/// What a host's face is: the gate (the default) or its site, public.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Face {
    /// Every path but the sign-in page's is refused ([`refused_page`]) until the visitor has
    /// signed in.
    #[default]
    Gate,
    /// The site, public (private paths still behind a passkey).
    Site,
}

impl Face {
    pub fn is_gate(&self) -> bool {
        *self == Face::Gate
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_page_names_nothing_of_a_space() {
        let p = page_for("GET", PATH);
        assert_eq!(p.status, 200);
        assert!(!p.body.contains(".test"));
        assert_eq!(p, page());
    }

    #[test]
    fn the_page_has_no_inline_script_or_style() {
        let html = HTML.to_ascii_lowercase();
        assert!(!html.contains("<style"));
        assert!(!html.contains("style="));
        assert!(!html.contains("javascript:"));
        for (i, _) in html.match_indices("<script") {
            let tag = &html[i..i + html[i..].find('>').unwrap()];
            assert!(tag.contains(" src=\"/_pigeon/gate/"), "{tag}");
            assert!(html[i..].contains("></script>"));
        }
        for (i, _) in html.match_indices(" on") {
            let rest = &html[i + 3..];
            let word: String = rest.chars().take_while(char::is_ascii_alphabetic).collect();
            assert!(
                !rest[word.len()..].starts_with('='),
                "an inline handler: on{word}="
            );
        }
        assert!(HTML.contains(&format!("href=\"{CSS}\"")));
        assert!(HTML.contains(&format!("src=\"{JS}\"")));
    }

    #[test]
    fn every_answer_carries_the_gate_policy() {
        for p in [
            page(),
            script(),
            style(),
            refused(),
            json_page(&json!({"ok": true})),
        ] {
            let csp: Vec<_> = p
                .headers
                .iter()
                .filter(|(k, _)| k == "content-security-policy")
                .collect();
            assert_eq!(csp.len(), 1);
            assert_eq!(csp[0].1, CSP);
            assert!(!CSP.contains("unsafe-inline"));
        }
    }

    #[test]
    fn the_page_keeps_the_scripts_ids_in_the_platforms_look_and_names_nobody() {
        for id in ["go", "have-code", "enrol", "code", "enrol-go", "msg"] {
            assert!(HTML.contains(&format!("id=\"{id}\"")), "{id}");
            assert!(SCRIPT.contains(&format!("$(\"{id}\")")), "{id}");
        }
        assert!(
            HTML.contains("Sign in with a passkey") && HTML.contains("Have an enrolment code?")
        );
        assert!(!HTML.contains("style=") && !HTML.contains("<script>"));
        assert!(STYLE.starts_with(pigeon_web::look::LOOK_CSS));
        assert!(STYLE.contains("#enrol[hidden]{display:none}"));
        assert!(!STYLE.contains("url(") && !HTML.contains(".test"));
    }

    #[test]
    fn page_for_answers_the_page_and_assets_and_otherwise_refuses() {
        assert_eq!(page_for("GET", PATH), page());
        assert_eq!(page_for("HEAD", &format!("{PATH}?next=1")), page());
        assert_eq!(page_for("GET", JS), script());
        assert_eq!(page_for("head", &format!("{CSS}?v=1")), style());
        for (method, path) in [
            ("POST", JS),
            ("POST", PATH),
            ("GET", "/"),
            ("GET", "/console/"),
            ("GET", "/_pigeon/gate"),
            ("GET", "/_pigeon/gate/other.js"),
            ("PUT", PATH),
        ] {
            assert_eq!(page_for(method, path), refused_page(), "{method} {path}");
        }
        assert!(is_page("GET", PATH) && is_page("HEAD", JS) && is_page("get", CSS));
        assert!(!is_page("POST", PATH) && !is_page("GET", "/") && !is_page("GET", CHALLENGE));
        assert!(is_asset(JS) && is_asset(CSS) && !is_asset(CHALLENGE));
        assert_eq!(script().headers[0].1, "text/javascript; charset=utf-8");
        assert_eq!(style().headers[0].1, "text/css; charset=utf-8");
        // The script names the endpoints it calls, exactly.
        for e in [CHALLENGE, VERIFY, ENROL_OPTIONS, ENROL] {
            assert!(SCRIPT.contains(&format!("\"{e}\"")), "{e}");
        }
        assert!(!SCRIPT.contains(".test") && !STYLE.contains(".test"));
        // Signed in, it goes to the answer's `next`, only a path on this host; it never
        // reloads the page it is on.
        assert!(SCRIPT.contains("await go(res)") && !SCRIPT.contains("location.reload"));
        assert!(SCRIPT.contains("!n.startsWith(\"//\")"));
    }

    #[test]
    fn the_refusal_is_one_constant_empty_404() {
        let r = refused_page();
        assert_eq!(r.status, 404);
        assert!(r.body.is_empty());
        assert_eq!(
            r.headers,
            vec![
                ("cache-control".to_owned(), "no-store".to_owned()),
                ("referrer-policy".to_owned(), "no-referrer".to_owned()),
                ("x-content-type-options".to_owned(), "nosniff".to_owned()),
                ("x-robots-tag".to_owned(), "noindex".to_owned()),
            ]
        );
        // Nothing that varies: no type for an empty body, no cookie, no length, no timing.
        for (k, _) in &r.headers {
            assert!(
                !matches!(
                    k.as_str(),
                    "content-type" | "set-cookie" | "content-length" | "server-timing" | "location"
                ),
                "{k}"
            );
        }
        // The same for GET and HEAD, and from every caller.
        assert_eq!(page_for("GET", "/"), page_for("HEAD", "/"));
        assert_eq!(page_for("GET", "/"), r);
    }

    #[test]
    fn the_endpoints_are_post_only() {
        assert_eq!(endpoint("POST", CHALLENGE), Some("challenge"));
        assert_eq!(endpoint("post", VERIFY), Some("verify"));
        assert_eq!(endpoint("POST", ENROL_OPTIONS), Some("enrol_options"));
        assert_eq!(endpoint("POST", &format!("{ENROL}?x")), Some("enrol"));
        assert_eq!(endpoint("GET", ENROL), None);
        assert_eq!(endpoint("POST", JS), None);
    }

    #[test]
    fn a_challenge_has_no_credentials_to_offer() {
        let (o, _) = challenge(&Env::test(), "Rough-Pear.Example.Test");
        assert_eq!(o["rpId"], "rough-pear.example.test");
        assert_eq!(o["allowCredentials"], json!([]));
        assert_eq!(o["challenge"].as_str().unwrap().len(), 43);
    }

    #[test]
    fn a_session_is_its_cookie_set_with_an_id_s_shape() {
        let id = "a".repeat(SESSION_ID_LEN);
        assert!(has_session(&format!("a=1; __Host-pigeon-gate={id}")));
        assert!(has_session(&format!(
            "__Host-pigeon-gate=AZaz09-_{}",
            "x".repeat(35)
        )));
        assert!(!has_session("__Host-pigeon-gate="));
        assert!(!has_session("__Host-pigeon-gate=xyz"));
        assert!(!has_session(&format!("__Host-pigeon-gate={id}a")));
        assert!(!has_session(&format!(
            "__Host-pigeon-gate={}+",
            "a".repeat(42)
        )));
        assert!(!has_session(&format!("pigeon-gate={id}")));
        // 32 random bytes, as the console issues a session id, have the shape.
        let (o, _) = challenge(&Env::test(), "rough-pear.example.test");
        assert!(is_session_id(o["challenge"].as_str().unwrap()));
    }
}
