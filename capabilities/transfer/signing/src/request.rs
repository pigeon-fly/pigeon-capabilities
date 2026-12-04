//! A signed request between a space's Workers (a start or stop of a run, a destination's
//! control call): HMAC-SHA256 over method, path, time and the body's SHA-256, one per line, in
//! a `t=<unix ms>,v1=<hex>` header. Ported from the platform's `ingest/protocol.rs`.

use hmac::{Hmac, Mac};
use pigeon_kit::{Env, Problem, Problems};
use sha2::{Digest, Sha256};

use crate::codes;

/// The header carrying `t=<unix ms>,v1=<hex HMAC>`.
pub const SIGNATURE_HEADER: &str = "x-pigeon-signature";
/// The most a signature's time may differ from the receiver's clock.
pub const MAX_SKEW_MS: i64 = 60_000;

/// The message signed: method, path, time and the body's SHA-256 hex, one per line.
pub fn message(method: &str, path: &str, at_ms: i64, body: &[u8]) -> String {
    message_of_digest(method, path, at_ms, &hex::encode(Sha256::digest(body)))
}

fn message_of_digest(method: &str, path: &str, at_ms: i64, digest: &str) -> String {
    format!("{method}\n{path}\n{at_ms}\n{digest}")
}

fn mac(key: &[u8]) -> Result<Hmac<Sha256>, Problems> {
    if key.is_empty() {
        return Err(Problems::one(Problem::error(codes::KEY, "no signing key")));
    }
    Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| Problems::one(Problem::error(codes::KEY, "the signing key is not usable")))
}

/// The header value signing a request now (`env.now_ms`).
pub fn sign(
    env: &Env,
    method: &str,
    path: &str,
    body: &[u8],
    key: &[u8],
) -> Result<String, Problems> {
    let at = env.now_ms;
    let mut m = mac(key)?;
    m.update(message(method, path, at, body).as_bytes());
    Ok(format!(
        "t={at},v1={}",
        hex::encode(m.finalize().into_bytes())
    ))
}

/// Checks a request's header against `key`: within [`MAX_SKEW_MS`] of now, and the MAC over
/// [`message`] (compared in constant time). Problems never name a secret.
pub fn verify(
    env: &Env,
    header: &str,
    method: &str,
    path: &str,
    body: &[u8],
    key: &[u8],
) -> Result<(), Problems> {
    verify_digest(
        env,
        header,
        method,
        path,
        &hex::encode(Sha256::digest(body)),
        key,
    )
}

/// Verifies a signed, claimed body digest before a large body is read. The caller still
/// compares the streamed body's hash with `digest` before acting on it.
pub fn verify_digest(
    env: &Env,
    header: &str,
    method: &str,
    path: &str,
    digest: &str,
    key: &[u8],
) -> Result<(), Problems> {
    let fail = |code, why: &str| Err(Problems::one(Problem::error(code, why.to_string())));
    let valid_digest = digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid_digest {
        return fail(codes::KEY, "the body digest is not 64 lowercase hex digits");
    }
    let (mut at, mut tag) = (None, None);
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => at = v.parse::<i64>().ok(),
            Some(("v1", v)) => tag = hex::decode(v).ok(),
            _ => {}
        }
    }
    let (Some(at), Some(tag)) = (at, tag) else {
        return fail(
            codes::MALFORMED,
            "the signature header is not t=<ms>,v1=<hex>",
        );
    };
    if at.abs_diff(env.now_ms) > MAX_SKEW_MS.unsigned_abs() {
        return Err(Problems::one(
            Problem::error(codes::STALE, "the signature's time is too far from now")
                .with("skew_ms", at.abs_diff(env.now_ms)),
        ));
    }
    let mut m = mac(key)?;
    m.update(message_of_digest(method, path, at, digest).as_bytes());
    m.verify_slice(&tag).map_err(|_| {
        Problems::one(Problem::error(
            codes::MISMATCH,
            "the signature does not match",
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_verifies_within_the_skew() {
        let env = Env::test();
        let h = sign(&env, "POST", "/ingest/start", b"{}", b"key").unwrap();
        assert!(verify(&env, &h, "POST", "/ingest/start", b"{}", b"key").is_ok());
        let later = env.with_now(env.now_ms + MAX_SKEW_MS + 1);
        assert_eq!(
            verify(&later, &h, "POST", "/ingest/start", b"{}", b"key")
                .unwrap_err()
                .codes(),
            ["transfer.signing.stale"]
        );
        assert_eq!(
            verify(&env, &h, "POST", "/ingest/stop", b"{}", b"key")
                .unwrap_err()
                .codes(),
            ["transfer.signing.mismatch"]
        );
        assert_eq!(
            verify(&env, "v1=zz", "POST", "/", b"", b"key")
                .unwrap_err()
                .codes(),
            ["transfer.signing.malformed"]
        );
        assert_eq!(
            sign(&env, "GET", "/", b"", b"").unwrap_err().codes(),
            ["transfer.signing.key"]
        );
    }
}
