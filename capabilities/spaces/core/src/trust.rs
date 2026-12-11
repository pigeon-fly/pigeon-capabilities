//! Another platform this one trusts: `[[trust]]`, in the home space's record only (design.md,
//! "Federation: every call names a space", open question 10).
//!
//! ```toml
//! [[trust]]
//! platform = "platform-b.example.test"           # the other platform, as `SpaceRef` names it
//! owner    = "home-b"                            # its home space there: its owner approves too
//! issuer   = "https://platform-b.example.test"   # the `iss` its assertions carry
//! keys     = [{ kid = "k1", public = "B…" }]     # ES256 keys it signs assertions with
//! aliases  = ["https://platform-c.example.test"] # optional: other `iss` it may sign as
//! ```
//!
//! A row is what lets a space on that platform call in (through `[[share]]` rows naming
//! `peer = "<space>@<platform>"`) and lets this platform's callers reach out: the assertion each
//! call carries is checked against its issuer and keys (`identity.oauth`), and the decision is
//! `spaces.federation`'s. Adding, changing or removing a row is the `spaces.trust` write: a
//! trust change (never delegable) that the owners of both platforms approve, its subject's
//! `peer` the other platform's home space (`home-b@platform-b.example.test`).

use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pigeon_kit::Problems;
use pigeon_kit::address::{SpaceRef, valid_platform, valid_space_id};
use serde::{Deserialize, Serialize};

use sha2::{Digest, Sha256};

use crate::check::{dns_name, opaque};
use crate::codes;
use crate::record::Record;

/// The Worker secret a federating host signs its assertions with: the 32-byte P-256 scalar,
/// base64url without padding. Made by the first apply of a host with `federation = true`
/// (`.pigeon/host.toml`), never shown; its public half is kept in the data bucket
/// ([`crate::host::TRUST_KEY_PUB`]) for the other platform to pin.
pub const SECRET: &str = "TRUST_KEY";

/// The id a host gives its trust key: the first 16 characters of the base64url SHA-256 of the
/// public point's bytes, so both sides derive it from the key alone and a new key has a new id.
/// A `public` that is not base64url is hashed as text.
pub fn key_id(public: &str) -> String {
    let bytes = URL_SAFE_NO_PAD
        .decode(public)
        .unwrap_or_else(|_| public.as_bytes().to_vec());
    let mut id = URL_SAFE_NO_PAD.encode(Sha256::digest(&bytes));
    id.truncate(16);
    id
}

/// The most `[[trust]]` rows one record holds.
pub const MAX_TRUST: usize = 16;
/// The most keys one platform is trusted with at once (a key and its successor, and spares).
pub const MAX_KEYS: usize = 4;
/// The most aliases one platform is trusted under at once.
pub const MAX_ALIASES: usize = 4;

/// Another platform, trusted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trust {
    /// The other platform: a DNS name, as a space's `@platform` names it.
    pub platform: String,
    /// Its home space's id on that platform: its owner approves the trust with this one's.
    pub owner: String,
    /// Its OAuth issuer: the HTTPS origin its assertions name as `iss`.
    pub issuer: String,
    /// The ES256 keys its assertions are signed with.
    pub keys: Vec<TrustKey>,
    /// Other HTTPS origins its assertions may name as `iss`, verified with the same keys under
    /// the same platform: how a platform moves to a new name (the alias first, then the label).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

impl Trust {
    /// Whether an assertion's `iss` is this platform's: its issuer or one of its aliases,
    /// exactly.
    pub fn issues_as(&self, iss: &str) -> bool {
        self.issuer == iss || self.aliases.iter().any(|a| a == iss)
    }

    /// The other platform's home space, the subject's `peer` for the `trust` write.
    pub fn peer(&self) -> SpaceRef {
        SpaceRef::remote(self.platform.clone(), self.owner.clone())
    }
}

/// One public key of a trusted platform.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustKey {
    /// The key's id, as an assertion's header names it.
    pub kid: String,
    /// The uncompressed P-256 point (65 bytes, starting 0x04), base64url without padding.
    pub public: String,
}

impl Record {
    /// The row trusting `platform`, if any.
    pub fn trusts(&self, platform: &str) -> Option<&Trust> {
        self.trust
            .iter()
            .find(|t| t.platform.eq_ignore_ascii_case(platform))
    }
}

/// Whether `issuer` is an HTTPS origin: `https://` and a DNS name, no port, path or query.
pub fn https_origin(issuer: &str) -> bool {
    issuer.strip_prefix("https://").is_some_and(dns_name)
}

/// Whether `public` is an uncompressed P-256 point in base64url: 65 bytes starting 0x04.
pub fn p256_point(public: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(public)
        .is_ok_and(|b| b.len() == 65 && b[0] == 4)
}

fn problem(at: impl Into<String>, message: impl Into<String>) -> pigeon_kit::Problem {
    pigeon_kit::Problem::error(codes::TRUST, message).at_path(at)
}

/// The problems with a record's `[[trust]]` rows.
pub fn check(r: &Record, out: &mut Problems) {
    if r.trust.is_empty() {
        return;
    }
    if !r.is_home() {
        out.push(problem(
            "trust",
            "only the home space trusts another platform",
        ));
        return;
    }
    if r.trust.len() > MAX_TRUST {
        out.push(problem(
            "trust",
            format!("{} trust rows; at most {MAX_TRUST}", r.trust.len()),
        ));
    }
    let mut platforms = BTreeSet::new();
    for (i, t) in r.trust.iter().enumerate() {
        let at = format!("trust.{i}");
        if !valid_platform(&t.platform) || !t.platform.contains('.') {
            out.push(problem(
                format!("{at}.platform"),
                format!("`{}` is not a platform's DNS name", t.platform),
            ));
        } else if !platforms.insert(t.platform.to_ascii_lowercase()) {
            out.push(problem(
                format!("{at}.platform"),
                format!("{} is trusted once", t.platform),
            ));
        }
        if !valid_space_id(&t.owner) {
            out.push(problem(
                format!("{at}.owner"),
                format!("`{}` is not a space id", t.owner),
            ));
        }
        if !https_origin(&t.issuer) {
            out.push(problem(
                format!("{at}.issuer"),
                format!(
                    "`{}` must be an HTTPS origin, such as https://platform-b.example.test",
                    t.issuer
                ),
            ));
        }
        if t.aliases.len() > MAX_ALIASES {
            out.push(problem(
                format!("{at}.aliases"),
                format!("at most {MAX_ALIASES} aliases"),
            ));
        }
        for (j, a) in t.aliases.iter().enumerate() {
            let aat = format!("{at}.aliases.{j}");
            if !https_origin(a) {
                out.push(problem(
                    aat,
                    format!(
                        "`{a}` must be an HTTPS origin, such as https://platform-b.example.test"
                    ),
                ));
            } else if *a == t.issuer {
                out.push(problem(
                    aat,
                    format!("`{a}` is the issuer: an alias is another origin"),
                ));
            } else if t.aliases[..j].contains(a) {
                out.push(problem(aat, format!("`{a}` is listed twice")));
            }
        }
        if t.keys.is_empty() || t.keys.len() > MAX_KEYS {
            out.push(problem(
                format!("{at}.keys"),
                format!("trust a platform with 1 to {MAX_KEYS} keys"),
            ));
        }
        for (j, k) in t.keys.iter().enumerate() {
            let kat = format!("{at}.keys.{j}");
            if !opaque(&k.kid) {
                out.push(problem(
                    format!("{kat}.kid"),
                    "a key's id is 1 to 128 letters, digits, - and _",
                ));
            } else if t.keys[..j].iter().any(|o| o.kid == k.kid) {
                out.push(problem(
                    format!("{kat}.kid"),
                    format!("key `{}` is listed twice", k.kid),
                ));
            }
            if !p256_point(&k.public) {
                out.push(problem(
                    format!("{kat}.public"),
                    "a key is an uncompressed P-256 point (65 bytes, 0x04 first), base64url",
                ));
            }
        }
    }
}

/// Whether `next` changes which platforms the space trusts, or how.
pub fn trust_changed(current: Option<&Record>, next: &Record) -> bool {
    !trust_peers(current, next).is_empty()
}

/// The other platforms' home spaces (`home-b@platform-b.example.test`) whose rows differ
/// between `current` and `next`.
pub fn trust_peers(current: Option<&Record>, next: &Record) -> Vec<String> {
    let before: Vec<Trust> = current.map_or_else(Vec::new, |c| c.trust.iter().map(norm).collect());
    let after: Vec<Trust> = next.trust.iter().map(norm).collect();
    let mut out = BTreeSet::new();
    for t in before.iter().filter(|t| !after.contains(t)) {
        out.insert(t.peer().to_string());
    }
    for t in after.iter().filter(|t| !before.contains(t)) {
        out.insert(t.peer().to_string());
    }
    out.into_iter().collect()
}

/// A row as it means: the platform in lowercase, its keys in order of id.
fn norm(t: &Trust) -> Trust {
    let mut t = t.clone();
    t.platform = t.platform.to_ascii_lowercase();
    t.keys.sort_by(|a, b| a.kid.cmp(&b.kid));
    t.aliases.sort();
    t
}
