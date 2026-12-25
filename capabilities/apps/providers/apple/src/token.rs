//! App Store Connect's token: a JWT signed with the team's key (ES256), good for minutes.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use pigeon_kit::Problems;
use serde_json::json;

use crate::codes::{KEY, no};
use crate::der;

/// How long a token lives. App Store Connect takes at most 20 minutes.
pub const LIFE_MS: i64 = 10 * 60_000;

/// A token for `issuer` with the key `key_id`, whose `.p8` text is `key`, signed at `now_ms`
/// (RFC 6979: the same inputs, the same token).
pub fn token(key: &str, issuer: &str, key_id: &str, now_ms: i64) -> Result<String, Problems> {
    let scalar = der::p256_scalar(&der::private_pem(key)?)?;
    let key = SigningKey::from_slice(&scalar)
        .map_err(|_| no(KEY, "the App Store Connect key is not a P-256 key"))?;
    let iat = now_ms.div_euclid(1000);
    let b64 = |v: serde_json::Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let input = format!(
        "{}.{}",
        b64(json!({ "alg": "ES256", "kid": key_id, "typ": "JWT" })),
        b64(json!({
            "iss": issuer, "iat": iat, "exp": iat + LIFE_MS / 1000,
            "aud": "appstoreconnect-v1",
        }))
    );
    let signature: Signature = key.sign(input.as_bytes());
    Ok(format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;

    use super::*;

    /// A `.p8` around a scalar made for this test.
    fn p8(scalar: [u8; 32]) -> String {
        let ec = [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
        let curve = [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
        use der::{INTEGER, OCTETS, OID, SEQUENCE, element};
        let inner = element(
            SEQUENCE,
            &[&element(INTEGER, &[&[1]]), &element(OCTETS, &[&scalar])],
        );
        der::pem_of(&element(
            SEQUENCE,
            &[
                &element(INTEGER, &[&[0]]),
                &element(SEQUENCE, &[&element(OID, &[&ec]), &element(OID, &[&curve])]),
                &element(OCTETS, &[&inner]),
            ],
        ))
    }

    #[test]
    fn a_token_is_signed_by_the_key_and_lives_ten_minutes() {
        let now = 1_798_156_800_500;
        let t = token(&p8([5; 32]), "issuer-1", "KEY0000001", now).expect("signs");
        assert_eq!(
            t,
            token(&p8([5; 32]), "issuer-1", "KEY0000001", now).expect("signs")
        );
        let (input, sig) = t.rsplit_once('.').expect("three parts");
        let (head, body) = input.split_once('.').expect("two parts");
        let json = |s: &str| -> serde_json::Value {
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(s).expect("b64")).expect("json")
        };
        assert_eq!(
            json(head),
            json!({"alg": "ES256", "kid": "KEY0000001", "typ": "JWT"})
        );
        assert_eq!(
            json(body),
            json!({"iss": "issuer-1", "iat": 1_798_156_800, "exp": 1_798_157_400, "aud": "appstoreconnect-v1"})
        );
        let key = SigningKey::from_slice(&[5; 32]).expect("a key");
        let sig = Signature::from_slice(&URL_SAFE_NO_PAD.decode(sig).expect("b64")).expect("sig");
        VerifyingKey::from(&key)
            .verify(input.as_bytes(), &sig)
            .expect("verifies");
    }

    #[test]
    fn a_key_that_does_not_read_is_never_shown() {
        let p = token("a-secret-in-the-wrong-shape", "i", "k", 0).expect_err("refused");
        assert_eq!(p.codes(), ["apps.apple.key"]);
        assert!(!p.to_string().contains("a-secret"));
    }
}
