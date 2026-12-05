//! The gate: what a host whose face is `gate` (the default) answers until its visitor has signed
//! in with a passkey. Every path answers the gate page; the console and private paths stay as
//! they are behind it; the gate's own endpoints ([`CHALLENGE`], [`VERIFY`]) sit under the
//! Worker's reserved `/_pigeon/`.
//!
//! **No enumeration.** A lender answers the gate for a name it lends with `gate` and for every
//! unknown, expired or never-given name, byte for byte the same: the page is rendered from no
//! per-space input ([`page`]), its headers are fixed, its status 200. For an unknown name the
//! lender answers the endpoints itself with responses of the same shape: a fresh random
//! challenge with no `allowCredentials`, so discoverable passkeys are offered
//! ([`challenge_options`]), and a verification that fails the one way every failure does
//! ([`refused`]). So a `gate` name cannot be told from an unknown one over HTTP; only `site`
//! names show they exist.

use base64::Engine;
use pigeon_kit::Env;
use pigeon_kit::env::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where the gate's endpoints live: under the Worker's reserved `/_pigeon/`.
pub const PATH: &str = "/_pigeon/gate/";
/// `POST`: a fresh WebAuthn challenge for the host.
pub const CHALLENGE: &str = "/_pigeon/gate/challenge";
/// `POST`: the passkey's assertion; on success the visitor's session cookie.
pub const VERIFY: &str = "/_pigeon/gate/verify";
/// The session cookie the gate sets once signed in (`__Host-`: this host only, no `Domain`).
pub const SESSION_COOKIE: &str = "__Host-pigeon-gate";
/// How long a challenge may be answered, in milliseconds.
pub const TIMEOUT_MS: u64 = 60_000;
/// The label of the env's random stream a challenge is drawn from.
pub const RNG_LABEL: &str = "web.routes.gate";

/// A fixed answer: status, headers and body, the same wherever it is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The gate page's HTML: no host, space, name or title in it. Its script asks [`CHALLENGE`],
/// runs the browser's passkey prompt, posts the assertion to [`VERIFY`], and reloads once a
/// session is set.
pub const HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>Sign in</title>
<style>body{font:16px system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0}button{font:inherit;padding:.6em 1.2em}</style>
</head>
<body>
<main><button id="go" type="button">Sign in with a passkey</button><p id="msg" role="status"></p></main>
<script>
const b64 = s => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
const enc = a => btoa(String.fromCharCode(...new Uint8Array(a))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
document.getElementById("go").onclick = async () => {
  const msg = document.getElementById("msg");
  try {
    const o = await (await fetch("/_pigeon/gate/challenge", { method: "POST" })).json();
    o.challenge = b64(o.challenge);
    const c = await navigator.credentials.get({ publicKey: o });
    const r = c.response;
    const res = await fetch("/_pigeon/gate/verify", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({
      id: c.id, clientDataJSON: enc(r.clientDataJSON), authenticatorData: enc(r.authenticatorData),
      signature: enc(r.signature), userHandle: r.userHandle ? enc(r.userHandle) : null }) });
    if (res.ok) { location.reload(); } else { msg.textContent = "Not signed in."; }
  } catch (e) { msg.textContent = "Not signed in."; }
};
</script>
</body>
</html>
"#;

fn fixed_headers(content_type: &str) -> Vec<(String, String)> {
    vec![
        ("content-type".into(), content_type.into()),
        ("cache-control".into(), "no-store".into()),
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

/// [`VERIFY`]'s answer to every failure, and to every attempt on an unknown name: one status,
/// headers and body.
pub fn refused() -> Page {
    Page {
        status: 401,
        headers: fixed_headers("application/json"),
        body: r#"{"ok":false,"error":"not signed in"}"#.to_owned(),
    }
}

/// Whether `cookie_header` carries a gate session cookie (its value is the borrower's to check;
/// a lender only forwards on it).
pub fn has_session(cookie_header: &str) -> bool {
    cookie_header
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .any(|(name, value)| name.trim() == SESSION_COOKIE && !value.trim().is_empty())
}

/// What a host's face is: the gate (the default) or its site, public.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Face {
    /// Every path answers the gate until the visitor has signed in.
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
        let p = page();
        assert_eq!(p.status, 200);
        assert!(!p.body.contains(".test"));
        assert_eq!(p, page());
    }

    #[test]
    fn a_challenge_has_no_credentials_to_offer() {
        let (o, _) = challenge(&Env::test(), "Rough-Pear.Example.Test");
        assert_eq!(o["rpId"], "rough-pear.example.test");
        assert_eq!(o["allowCredentials"], json!([]));
        assert_eq!(o["challenge"].as_str().unwrap().len(), 43);
    }

    #[test]
    fn a_session_is_its_cookie_set() {
        assert!(has_session("a=1; __Host-pigeon-gate=xyz"));
        assert!(!has_session("__Host-pigeon-gate="));
        assert!(!has_session("pigeon-gate=xyz"));
    }
}
