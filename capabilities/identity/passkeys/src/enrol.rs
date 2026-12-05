//! The first passkey of a space, enrolled with a one-time code: 160 random bits in RFC 4648
//! base32, shown once to the owner in groups of four, of which only the hash is kept, with its
//! expiry (`<sha256 hex>:<ms>`). Moved from the hosts' own console (plan.md, "H: hosts as
//! data", H1).

use sha2::{Digest as _, Sha256};

/// How long an enrolment code lives.
pub const ENROL_TTL_MS: i64 = 30 * 60_000;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// `bytes` in RFC 4648 base32, without padding.
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut buf: u32 = 0;
    let mut bits = 0;
    for &b in bytes {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// An enrolment code as typed: upper case, without spaces or dashes; none unless it is
/// base32 of at least 128 bits.
pub fn normal_code(code: &str) -> Option<String> {
    let c: String = code
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (c.len() >= 26 && c.len() <= 64 && c.bytes().all(|b| BASE32.contains(&b))).then_some(c)
}

/// The hash kept of a code: hex SHA-256 of its normal form.
pub fn code_hash(code: &str) -> Option<String> {
    normal_code(code).map(|c| hex::encode(Sha256::digest(c.as_bytes())))
}

/// A new code from 20 random bytes (160 bits): its text (in groups of four) and the kept
/// value, `<hash>:<expiry ms>`.
pub fn enrol_code(random: [u8; 20], now_ms: i64) -> (String, String) {
    let code = base32(&random);
    let grouped = code
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-");
    let hash = code_hash(&code).unwrap_or_default();
    (grouped, format!("{hash}:{}", now_ms + ENROL_TTL_MS))
}

/// The kept value read: the code's hash and its expiry.
pub fn enrol_secret(value: &str) -> Option<(String, i64)> {
    let (h, ms) = value.trim().split_once(':')?;
    let ok = h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
    let ms = ms.parse().ok()?;
    ok.then(|| (h.to_ascii_lowercase(), ms))
}

/// The purpose of an enrolment's creation challenge, for the code with hash `hash`.
pub fn enrol_purpose(hash: &str) -> String {
    format!("console:enrol:{hash}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_is_rfc_4648() {
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(b"f"), "MY");
    }

    #[test]
    fn a_code_is_160_bits_and_only_its_hash_is_kept() {
        let (code, secret) = enrol_code([9; 20], 1_000);
        assert_eq!(code.replace('-', "").len(), 32);
        let (hash, until) = enrol_secret(&secret).expect("reads");
        assert_eq!(until, 1_000 + ENROL_TTL_MS);
        assert_eq!(code_hash(&code.to_lowercase()), Some(hash.clone()));
        assert!(!secret.contains(&code.replace('-', "")));
        assert_eq!(normal_code("short"), None);
        assert_eq!(enrol_secret("zz:1"), None);
        assert_eq!(enrol_purpose(&hash), format!("console:enrol:{hash}"));
    }
}
