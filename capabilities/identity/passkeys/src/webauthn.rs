//! WebAuthn, checked: ES256 credentials only, user presence and verification required. The
//! browser hands over a new credential's public key with `getPublicKey()` and its
//! authenticator data with `getAuthenticatorData()`, so no CBOR is read here.
//!
//! Ported from the platform's `pigeon_core::webauthn`, with two changes: errors are
//! [`Problems`] with codes, and an assertion's origin is checked **exactly** against the
//! origins the relying party lists (a page on a lent subdomain may not answer for its
//! parent's RP ID).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::codes;
use crate::rp::RelyingParty;

/// COSE's ES256: ECDSA on P-256 with SHA-256.
pub const ES256: i64 = -7;

const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;

/// A P-256 public key's SubjectPublicKeyInfo, up to its 65-byte uncompressed point.
const SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

fn bad(code: pigeon_kit::Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}

/// `bytes` as unpadded base64url.
pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// base64url, padded or not, as bytes; `field` names it in the problem.
pub fn unb64url(s: &str, field: &str) -> Result<Vec<u8>, Problems> {
    URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(|_| {
            Problems::one(
                Problem::error(codes::ENCODING, format!("`{field}` is not base64url"))
                    .at_path(field),
            )
        })
}

/// What the browser says it signed (`clientDataJSON`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientData {
    #[serde(rename = "type")]
    pub kind: String,
    pub challenge: String,
    pub origin: String,
}

/// The authenticator data's sign count, after its RP ID hash and flags are checked.
fn authenticator(data: &[u8], rp_id: &str) -> Result<u32, Problems> {
    if data.len() < 37 {
        return Err(bad(codes::ENCODING, "authenticator data is too short"));
    }
    if data[..32] != Sha256::digest(rp_id.as_bytes())[..] {
        return Err(bad(
            codes::RP,
            format!("the passkey answered for another relying party than {rp_id}"),
        ));
    }
    let flags = data[32];
    if flags & USER_PRESENT == 0 || flags & USER_VERIFIED == 0 {
        return Err(bad(
            codes::USER,
            "the authenticator did not verify the user",
        ));
    }
    Ok(u32::from_be_bytes([data[33], data[34], data[35], data[36]]))
}

/// The client data, checked: its type, the challenge, and the origin **exactly** one the
/// relying party lists.
fn client(
    json: &[u8],
    kind: &str,
    challenge: &str,
    rp: &RelyingParty,
) -> Result<ClientData, Problems> {
    let c: ClientData = serde_json::from_slice(json)
        .map_err(|e| bad(codes::ENCODING, format!("client data: {e}")))?;
    if c.kind != kind {
        return Err(bad(
            codes::CLIENT_DATA,
            format!("client data is {}, not {kind}", c.kind),
        ));
    }
    if c.challenge != challenge {
        return Err(bad(codes::CHALLENGE, "the challenge does not match"));
    }
    rp.check_origin(&c.origin)?;
    Ok(c)
}

/// A registration, as the browser sends it (each field base64url).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub id: String,
    #[serde(rename = "clientDataJSON")]
    pub client_data: String,
    #[serde(rename = "authenticatorData")]
    pub authenticator_data: String,
    /// `getPublicKey()`: SubjectPublicKeyInfo DER.
    #[serde(rename = "publicKey")]
    pub public_key: String,
    #[serde(rename = "publicKeyAlgorithm")]
    pub algorithm: i64,
}

/// A passkey as the platform keeps it: whose it is, the one RP ID it answers for, its
/// uncompressed P-256 point (base64url) and its sign count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub id: String,
    /// The person's id.
    pub person: String,
    /// The domain it was made for (`example.test`).
    pub rp_id: String,
    /// The 65-byte uncompressed point, base64url.
    pub point: String,
    #[serde(default)]
    pub sign_count: u32,
    /// The origin it was made on, for the person's list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

/// Checks a registration answering `challenge` on one of `rp`'s origins: answers the
/// credential to keep, for `person`.
pub fn register(
    r: &Registration,
    challenge: &str,
    rp: &RelyingParty,
    person: &str,
) -> Result<Credential, Problems> {
    if r.algorithm != ES256 {
        return Err(bad(codes::ALGORITHM, "only ES256 passkeys are taken"));
    }
    let c = client(
        &unb64url(&r.client_data, "clientDataJSON")?,
        "webauthn.create",
        challenge,
        rp,
    )?;
    let sign_count = authenticator(
        &unb64url(&r.authenticator_data, "authenticatorData")?,
        &rp.id,
    )?;
    let spki = unb64url(&r.public_key, "publicKey")?;
    let point = spki
        .strip_prefix(&SPKI_PREFIX[..])
        .filter(|p| p.len() == 65)
        .ok_or_else(|| bad(codes::KEY, "the public key is not a P-256 key"))?;
    VerifyingKey::from_sec1_bytes(point)
        .map_err(|_| bad(codes::KEY, "the public key is not on P-256"))?;
    if r.id.is_empty() {
        return Err(bad(codes::ENCODING, "the credential has no id"));
    }
    Ok(Credential {
        id: r.id.clone(),
        person: person.to_owned(),
        rp_id: rp.id.clone(),
        point: b64url(point),
        sign_count,
        origin: c.origin,
    })
}

/// An assertion, as the browser sends it (each field base64url).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assertion {
    pub id: String,
    #[serde(rename = "clientDataJSON")]
    pub client_data: String,
    #[serde(rename = "authenticatorData")]
    pub authenticator_data: String,
    pub signature: String,
}

/// A checked assertion: who answered, with which passkey, from where, and its new count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    pub person: String,
    pub credential: String,
    pub rp_id: String,
    pub origin: String,
    pub sign_count: u32,
}

/// Checks an assertion answering `challenge` against `credential`, on one of `rp`'s exact
/// origins (`rp` must be the credential's relying party). A count that does not move forward,
/// when the authenticator counts, is refused as a clone.
pub fn assert(
    a: &Assertion,
    credential: &Credential,
    challenge: &str,
    rp: &RelyingParty,
) -> Result<Verified, Problems> {
    if a.id != credential.id {
        return Err(bad(
            codes::CREDENTIAL,
            "the assertion is from another passkey",
        ));
    }
    if rp.id != credential.rp_id {
        return Err(bad(
            codes::RP,
            format!("the passkey is for {}, not {}", credential.rp_id, rp.id),
        ));
    }
    let client_data = unb64url(&a.client_data, "clientDataJSON")?;
    let c = client(&client_data, "webauthn.get", challenge, rp)?;
    let data = unb64url(&a.authenticator_data, "authenticatorData")?;
    let count = authenticator(&data, &rp.id)?;
    if (count != 0 || credential.sign_count != 0) && count <= credential.sign_count {
        return Err(bad(codes::COUNTER, "the passkey's counter went backwards"));
    }
    let point = unb64url(&credential.point, "point")?;
    let key = VerifyingKey::from_sec1_bytes(&point)
        .map_err(|_| bad(codes::KEY, "the stored key is not on P-256"))?;
    let signature = der_signature(&unb64url(&a.signature, "signature")?)?;
    let mut signed = data;
    signed.extend_from_slice(&Sha256::digest(&client_data));
    key.verify(&signed, &signature)
        .map_err(|_| bad(codes::SIGNATURE, "the signature does not verify"))?;
    Ok(Verified {
        person: credential.person.clone(),
        credential: credential.id.clone(),
        rp_id: credential.rp_id.clone(),
        origin: c.origin,
        sign_count: count,
    })
}

/// An ECDSA signature from its DER `SEQUENCE { INTEGER r, INTEGER s }`.
fn der_signature(der: &[u8]) -> Result<Signature, Problems> {
    let malformed = || bad(codes::SIGNATURE, "the signature is not DER");
    let body = match der {
        [0x30, len, rest @ ..] if usize::from(*len) == rest.len() => rest,
        _ => return Err(malformed()),
    };
    let (r, rest) = der_integer(body).ok_or_else(malformed)?;
    let (s, rest) = der_integer(rest).ok_or_else(malformed)?;
    if !rest.is_empty() {
        return Err(malformed());
    }
    let mut bytes = [0u8; 64];
    bytes[32 - r.len()..32].copy_from_slice(r);
    bytes[64 - s.len()..].copy_from_slice(s);
    Signature::from_slice(&bytes).map_err(|_| malformed())
}

/// One DER INTEGER, without its leading zero, at most 32 bytes; and what follows it.
fn der_integer(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let [0x02, len, rest @ ..] = der else {
        return None;
    };
    let len = usize::from(*len);
    let (int, rest) = (rest.get(..len)?, rest.get(len..)?);
    let int = match int {
        [0, tail @ ..] if !tail.is_empty() => tail,
        int => int,
    };
    (int.len() <= 32).then_some((int, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_integers() {
        assert_eq!(
            der_integer(&[2, 2, 0, 0x80, 9]),
            Some((&[0x80][..], &[9][..]))
        );
        assert_eq!(der_integer(&[2, 1, 0]), Some((&[0][..], &[][..])));
        assert!(der_integer(&[3, 1, 0]).is_none());
        assert!(der_signature(&[0x30, 0]).is_err());
    }

    #[test]
    fn base64url_both_ways() {
        assert_eq!(b64url(b"\xfb\xff"), "-_8");
        assert_eq!(unb64url("-_8=", "x").unwrap(), b"\xfb\xff");
        assert_eq!(
            unb64url("*", "x").unwrap_err().codes(),
            ["identity.passkeys.encoding"]
        );
    }
}
