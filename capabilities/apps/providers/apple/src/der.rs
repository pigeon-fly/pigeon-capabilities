//! The little DER this needs: a writer, a reader of one element at a time, PEM, and the two
//! private keys read just far enough (an EC scalar, an RSA public part).
//!
//! An error here says what was expected and never what was there: the input is a key.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pigeon_kit::Problems;

use crate::codes::{KEY, no};

pub(crate) const INTEGER: u8 = 0x02;
pub(crate) const BITS: u8 = 0x03;
pub(crate) const OCTETS: u8 = 0x04;
pub(crate) const NULL: u8 = 0x05;
pub(crate) const OID: u8 = 0x06;
pub(crate) const UTF8: u8 = 0x0c;
pub(crate) const SEQUENCE: u8 = 0x30;
pub(crate) const SET: u8 = 0x31;

/// rsaEncryption, 1.2.840.113549.1.1.1.
const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
/// id-ecPublicKey, 1.2.840.10045.2.1.
const EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
/// prime256v1, 1.2.840.10045.3.1.7.
const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

/// One element: its tag, its length, `parts` joined.
pub(crate) fn element(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = vec![tag];
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let from = bytes.iter().position(|b| *b != 0).unwrap_or(0);
        out.push(0x80 | (bytes.len() - from) as u8);
        out.extend(&bytes[from..]);
    }
    for p in parts {
        out.extend(*p);
    }
    out
}

/// The next element of `bytes`: its body when it has `tag`, and what follows.
pub(crate) fn next(bytes: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (head, rest) = bytes.split_at_checked(2)?;
    if head[0] != tag {
        return None;
    }
    let (len, rest) = match head[1] {
        n if n < 0x80 => (usize::from(n), rest),
        n => {
            let count = usize::from(n & 0x7f);
            if !(1..=4).contains(&count) {
                return None;
            }
            let (l, rest) = rest.split_at_checked(count)?;
            let len = l.iter().fold(0usize, |a, b| (a << 8) | usize::from(*b));
            // DER: the shortest form alone.
            if len < 0x80 || l[0] == 0 {
                return None;
            }
            (len, rest)
        }
    };
    rest.split_at_checked(len)
}

/// The bytes of a PEM text's one `PRIVATE KEY` block (PKCS#8). Its newlines may be missing: a
/// password field drops them from what is pasted.
pub fn private_pem(text: &str) -> Result<Vec<u8>, Problems> {
    let bad = || {
        no(
            KEY,
            "the key is not a PKCS#8 PEM (-----BEGIN PRIVATE KEY-----)",
        )
    };
    let body = text
        .trim()
        .strip_prefix("-----BEGIN PRIVATE KEY-----")
        .and_then(|t| t.strip_suffix("-----END PRIVATE KEY-----"))
        .ok_or_else(bad)?;
    let packed: String = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    STANDARD.decode(packed).map_err(|_| bad())
}

/// PKCS#8 bytes as PEM, 64 characters a line.
pub fn pem_of(pkcs8: &[u8]) -> String {
    let text = STANDARD.encode(pkcs8);
    let mut out = String::from("-----BEGIN PRIVATE KEY-----\n");
    for (i, c) in text.chars().enumerate() {
        if i > 0 && i % 64 == 0 {
            out.push('\n');
        }
        out.push(c);
    }
    out.push_str("\n-----END PRIVATE KEY-----\n");
    out
}

/// A PKCS#8 key's algorithm (the sequence's body) and its inner key.
fn pkcs8(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (body, _) = next(der, SEQUENCE)?;
    let (_, rest) = next(body, INTEGER)?;
    let (algorithm, rest) = next(rest, SEQUENCE)?;
    let (key, _) = next(rest, OCTETS)?;
    Some((algorithm, key))
}

/// The P-256 scalar of a PKCS#8 key, as App Store Connect's `.p8` file holds it.
pub(crate) fn p256_scalar(der: &[u8]) -> Result<Vec<u8>, Problems> {
    let read = || {
        let (algorithm, key) = pkcs8(der)?;
        let (kind, rest) = next(algorithm, OID)?;
        let (curve, _) = next(rest, OID)?;
        if kind != EC || curve != P256 {
            return None;
        }
        let (body, _) = next(key, SEQUENCE)?;
        let (_, rest) = next(body, INTEGER)?;
        let (scalar, _) = next(rest, OCTETS)?;
        (scalar.len() == 32).then(|| scalar.to_vec())
    };
    read().ok_or_else(|| no(KEY, "the App Store Connect key is not a P-256 key"))
}

/// The public half of an RSA PKCS#8 key: the `RSAPublicKey` element (modulus, exponent).
pub fn rsa_public(der: &[u8]) -> Result<Vec<u8>, Problems> {
    let read = || {
        let (algorithm, key) = pkcs8(der)?;
        let (kind, _) = next(algorithm, OID)?;
        if kind != RSA {
            return None;
        }
        let (body, _) = next(key, SEQUENCE)?;
        let (_, rest) = next(body, INTEGER)?;
        let (modulus, rest) = next(rest, INTEGER)?;
        let (exponent, _) = next(rest, INTEGER)?;
        Some(element(
            SEQUENCE,
            &[
                &element(INTEGER, &[modulus]),
                &element(INTEGER, &[exponent]),
            ],
        ))
    };
    read().ok_or_else(|| no(KEY, "the distribution key is not an RSA key"))
}

/// A `SubjectPublicKeyInfo` around an `RSAPublicKey`.
pub fn spki(rsa_public: &[u8]) -> Vec<u8> {
    element(
        SEQUENCE,
        &[
            &element(SEQUENCE, &[&element(OID, &[RSA]), &element(NULL, &[])]),
            &element(BITS, &[&[0], rsa_public]),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PKCS#8 shape around made-up numbers: not a key.
    pub(crate) fn fake_rsa() -> Vec<u8> {
        let modulus = [&[0u8, 0xc1][..], &[7; 255]].concat();
        let inner = element(
            SEQUENCE,
            &[
                &element(INTEGER, &[&[0]]),
                &element(INTEGER, &[&modulus]),
                &element(INTEGER, &[&[1, 0, 1]]),
                &element(INTEGER, &[&[9; 32]]),
            ],
        );
        element(
            SEQUENCE,
            &[
                &element(INTEGER, &[&[0]]),
                &element(SEQUENCE, &[&element(OID, &[RSA]), &element(NULL, &[])]),
                &element(OCTETS, &[&inner]),
            ],
        )
    }

    #[test]
    fn a_pem_goes_both_ways_and_its_lines_are_64_wide() {
        let der = fake_rsa();
        let pem = pem_of(&der);
        assert!(pem.lines().all(|l| l.len() <= 64));
        assert_eq!(private_pem(&pem).expect("reads"), der);
        // As a password field pastes it: its newlines gone, or spaces instead.
        assert_eq!(private_pem(&pem.replace('\n', "")).expect("reads"), der);
        assert_eq!(private_pem(&pem.replace('\n', " ")).expect("reads"), der);
        assert_eq!(private_pem(&pem.replace('\n', "\r\n")).expect("reads"), der);
    }

    #[test]
    fn the_public_half_is_the_modulus_and_exponent_alone() {
        let public = rsa_public(&fake_rsa()).expect("reads");
        assert_eq!(public.len(), 4 + 4 + 257 + 5);
        assert!(!public.windows(32).any(|w| w == [9; 32]));
        let info = spki(&public);
        assert!(info.ends_with(&public));
        assert_eq!(info.len(), 4 + 15 + 5 + public.len());
    }

    #[test]
    fn what_is_not_a_key_is_refused_without_a_word_of_it() {
        for text in [
            "",
            "hunter2",
            "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----",
            "-----BEGIN PRIVATE KEY-----\n$$hunter2$$\n-----END PRIVATE KEY-----",
        ] {
            let p = private_pem(text).expect_err("refused");
            assert_eq!(p.codes(), ["apps.apple.key"]);
            assert!(!p.to_string().contains("hunter2"));
        }
        assert!(p256_scalar(&fake_rsa()).is_err());
        let mut cut = fake_rsa();
        cut.truncate(100);
        assert!(rsa_public(&cut).is_err());
        assert!(rsa_public(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_err());
    }
}
