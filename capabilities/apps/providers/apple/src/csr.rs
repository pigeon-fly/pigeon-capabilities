//! The certificate request (PKCS#10) for the distribution key. The host signs: [`info`] is what
//! it signs (RSASSA-PKCS1-v1_5 with SHA-256), [`request`] puts the signature on.

use crate::der::{BITS, INTEGER, NULL, OID, SEQUENCE, SET, UTF8, element, spki};

/// commonName, 2.5.4.3.
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
/// sha256WithRSAEncryption, 1.2.840.113549.1.1.11.
const SHA256_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];

/// The part of the request that is signed: version 0, the common name, the public key
/// (`der::rsa_public`'s element), no attributes. Apple puts its own names on the certificate.
pub fn info(common_name: &str, rsa_public: &[u8]) -> Vec<u8> {
    let name = element(
        SEQUENCE,
        &[&element(
            SET,
            &[&element(
                SEQUENCE,
                &[
                    &element(OID, &[COMMON_NAME]),
                    &element(UTF8, &[common_name.as_bytes()]),
                ],
            )],
        )],
    );
    element(
        SEQUENCE,
        &[
            &element(INTEGER, &[&[0]]),
            &name,
            &spki(rsa_public),
            &[0xa0, 0],
        ],
    )
}

/// The whole request, DER: `info` and its `signature`.
pub fn request(info: &[u8], signature: &[u8]) -> Vec<u8> {
    element(
        SEQUENCE,
        &[
            info,
            &element(
                SEQUENCE,
                &[&element(OID, &[SHA256_RSA]), &element(NULL, &[])],
            ),
            &element(BITS, &[&[0], signature]),
        ],
    )
}
