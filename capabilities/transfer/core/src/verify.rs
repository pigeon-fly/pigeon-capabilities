//! Integrity: what a transfer must end with, and a resumable transfer that proves it.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::hash::{BLOCK_BYTES, ChainDigest, check_sha256};
use crate::parts::Range;

/// What the bytes must be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    pub size: u64,
    pub sha256: String,
}

/// What was observed of them (a read, a HEAD's metadata).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    pub size: u64,
    /// None when the observer carries no digest (an unattested object).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// `transfer.size_mismatch` and `transfer.digest_mismatch` for what differs; a missing digest
/// is a mismatch too (nothing attests the bytes). Digests compare in any case.
pub fn check(expected: &Expected, observed: &Observed) -> Problems {
    let mut out = Problems::new();
    if observed.size != expected.size {
        out.push(
            Problem::error(
                codes::SIZE_MISMATCH,
                format!(
                    "{} bytes were expected, {} observed",
                    expected.size, observed.size
                ),
            )
            .with("expected", expected.size)
            .with("observed", observed.size),
        );
    }
    let same = observed
        .sha256
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case(&expected.sha256));
    if !same {
        out.push(
            Problem::error(
                codes::DIGEST_MISMATCH,
                match &observed.sha256 {
                    Some(_) => "the bytes hash to another SHA-256",
                    None => "nothing attests the bytes' SHA-256",
                }
                .to_string(),
            )
            .with("expected", expected.sha256.as_str())
            .with(
                "observed",
                observed
                    .sha256
                    .clone()
                    .map_or(serde_json::Value::Null, Into::into),
            ),
        );
    }
    out
}

/// A transfer of a body read in order, hashed as it goes, that can stop and resume: its
/// checkpoint is this, saved. Every chunk but the last is a whole number of 64-byte blocks;
/// the last must finish the expected digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resumable {
    pub expected: Expected,
    /// The hash of the bytes taken so far.
    pub digest: ChainDigest,
    /// Whether the last chunk was taken and proved.
    #[serde(default)]
    pub done: bool,
}

impl Resumable {
    /// A transfer of `expected`, from the start (`transfer.digest` for a malformed digest).
    pub fn new(expected: Expected) -> Result<Self, Problems> {
        check_sha256(&expected.sha256, "expected.sha256")?;
        Ok(Self {
            expected,
            digest: ChainDigest::default(),
            done: false,
        })
    }

    /// The offset reached.
    pub fn offset(&self) -> u64 {
        self.digest.bytes()
    }

    /// The next range to read, at most `chunk` bytes (rounded down to whole blocks, at least
    /// one); none once done.
    pub fn next(&self, chunk: u64) -> Option<Range> {
        if self.done {
            return None;
        }
        let block = BLOCK_BYTES as u64;
        let chunk = (chunk / block).max(1) * block;
        let left = self.expected.size - self.offset();
        Some(Range {
            offset: self.offset(),
            len: left.min(chunk),
        })
    }

    /// Takes `bytes` read at `offset`. `transfer.order` unless at the offset reached;
    /// `transfer.block` for a chunk that ends early off a block; at the end,
    /// `transfer.digest_mismatch` unless the whole hashes as expected. Nothing is taken when it
    /// refuses.
    pub fn take(&mut self, offset: u64, bytes: &[u8]) -> Result<(), Problems> {
        if self.done || offset != self.offset() {
            return Err(Problems::one(
                Problem::error(
                    codes::ORDER,
                    format!(
                        "bytes at {offset} arrived; the transfer is at {}",
                        self.offset()
                    ),
                )
                .with("offset", offset)
                .with("at", self.offset()),
            ));
        }
        let end = offset.saturating_add(bytes.len() as u64);
        if end > self.expected.size {
            return Err(Problems::one(Problem::error(
                codes::SIZE_MISMATCH,
                format!("bytes run to {end}, past the size {}", self.expected.size),
            )));
        }
        if end < self.expected.size {
            return self.digest.update(bytes).ok_or_else(|| {
                Problems::one(Problem::error(
                    codes::BLOCK,
                    "a chunk before the last must be a whole number of 64-byte blocks",
                ))
            });
        }
        let found = self.digest.clone().finish(bytes).unwrap_or_default();
        if found != self.expected.sha256 {
            return Err(Problems::one(
                Problem::error(codes::DIGEST_MISMATCH, "the bytes hash to another SHA-256")
                    .with("expected", self.expected.sha256.as_str())
                    .with("observed", found),
            ));
        }
        self.done = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256_hex;

    #[test]
    fn a_transfer_resumes_and_proves() {
        let body: Vec<u8> = (0..300u32).map(|i| i as u8).collect();
        let mut t = Resumable::new(Expected {
            size: 300,
            sha256: sha256_hex(&body),
        })
        .unwrap();
        let r = t.next(100).unwrap();
        assert_eq!(r, Range { offset: 0, len: 64 });
        t.take(0, &body[..128]).unwrap();
        let saved = serde_json::to_string(&t).unwrap();
        let mut t: Resumable = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            t.take(0, &body[..64]).unwrap_err().codes(),
            ["transfer.order"]
        );
        assert_eq!(
            t.take(128, &body[128..130]).unwrap_err().codes(),
            ["transfer.block"]
        );
        let mut bad = body.clone();
        bad[299] ^= 1;
        assert_eq!(
            t.clone().take(128, &bad[128..]).unwrap_err().codes(),
            ["transfer.digest_mismatch"]
        );
        t.take(128, &body[128..]).unwrap();
        assert!(t.done && t.next(64).is_none());
    }

    #[test]
    fn checks_name_each_difference() {
        let e = Expected {
            size: 3,
            sha256: "ab".repeat(32),
        };
        assert!(
            check(
                &e,
                &Observed {
                    size: 3,
                    sha256: Some("AB".repeat(32))
                }
            )
            .is_empty()
        );
        assert_eq!(
            check(
                &e,
                &Observed {
                    size: 4,
                    sha256: None
                }
            )
            .codes(),
            ["transfer.size_mismatch", "transfer.digest_mismatch"]
        );
    }
}
