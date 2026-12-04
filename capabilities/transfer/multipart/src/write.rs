//! What a multipart upload publishes: one blob, create-only, with a write id that proves the
//! object was this upload's. Ported from the platform's `ingest/immutable_multipart.rs`.

use pigeon_content::{blob_key, valid_sha256};
use pigeon_kit::{Problem, Problems};
use pigeon_transfer::{PART_BYTES, part_bytes};
use serde::{Deserialize, Serialize};

use crate::codes;

/// The largest object published (10,000 parts of 16 MiB).
pub const MAX_BYTES: u64 = pigeon_transfer::MAX_BYTES;
/// Where the multipart canary writes, and keeps its last result. Nothing under it is a blob.
pub const CANARY_PREFIX: &str = "ingest/canary/";
/// The canary's size: three parts, of 16, 16 and 8 MiB.
pub const CANARY_BYTES: u64 = 2 * PART_BYTES + PART_BYTES / 2;
/// The stored result of the last canary.
pub const CANARY_RESULT: &str = "ingest/canary/multipart-result.json";

/// One create-only multipart write.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub size: u64,
    pub sha256: String,
    /// The upload's own id (64 hex), kept in the object's metadata: an object carrying it is
    /// proof of this write.
    pub write_id: String,
    /// A disposable canary under [`CANARY_PREFIX`] rather than a blob.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub canary: bool,
}

impl Write {
    /// The write of `size` bytes at `key`, which must be the blob key of its own digest (the
    /// last segment), above one part and within [`MAX_BYTES`], with a 64-hex `write_id`
    /// (`transfer.multipart.write` otherwise).
    pub fn new(key: &str, size: u64, write_id: &str) -> Result<Self, Problems> {
        let refuse = |why: &str| {
            Err(Problems::one(
                Problem::error(codes::WRITE, why.to_string())
                    .with("size", size)
                    .with("key", key.chars().take(200).collect::<String>()),
            ))
        };
        let sha256 = key.rsplit('/').next().unwrap_or_default();
        if !(PART_BYTES + 1..=MAX_BYTES).contains(&size) {
            return refuse("a multipart write is over one 16 MiB part and at most 10,000 parts");
        }
        if !valid_sha256(sha256) || blob_key(sha256).ok().as_deref() != Some(key) {
            return refuse("a multipart write publishes a blob at its own digest's key");
        }
        if !valid_sha256(write_id) {
            return refuse("a write id is 64 lowercase hex digits");
        }
        Ok(Self {
            size,
            sha256: sha256.into(),
            write_id: write_id.into(),
            canary: false,
        })
    }

    /// The canary's write: [`CANARY_BYTES`] at [`canary_key`], never a blob.
    pub fn canary(sha256: &str, write_id: &str) -> Result<Self, Problems> {
        if !valid_sha256(sha256) || !valid_sha256(write_id) {
            return Err(Problems::one(Problem::error(
                codes::WRITE,
                "a canary's digest and write id are 64 lowercase hex digits",
            )));
        }
        Ok(Self {
            size: CANARY_BYTES,
            sha256: sha256.into(),
            write_id: write_id.into(),
            canary: true,
        })
    }

    /// Where it publishes.
    pub fn key(&self) -> String {
        if self.canary {
            canary_key(&self.sha256)
        } else {
            blob_key(&self.sha256).unwrap_or_default()
        }
    }

    /// The size of part `number` (from 1); none past the last.
    pub fn part_bytes(&self, number: u32) -> Option<u64> {
        part_bytes(self.size, PART_BYTES, number)
    }

    /// Its number of parts.
    pub fn parts(&self) -> u32 {
        u32::try_from(self.size.div_ceil(PART_BYTES)).unwrap_or(u32::MAX)
    }

    /// The metadata the upload is created with: `sha256` and `write-id`.
    pub fn metadata(&self) -> Vec<(String, String)> {
        vec![
            ("x-amz-meta-sha256".into(), self.sha256.clone()),
            ("x-amz-meta-write-id".into(), self.write_id.clone()),
        ]
    }
}

/// The canary's key for its digest.
pub fn canary_key(sha256: &str) -> String {
    format!("{CANARY_PREFIX}multipart/{sha256}")
}

/// Whether `key` is one the canary may write or delete: a digest directly under its prefix.
pub fn is_canary_key(key: &str) -> bool {
    key.strip_prefix(CANARY_PREFIX)
        .and_then(|rest| rest.strip_prefix("multipart/"))
        .is_some_and(valid_sha256)
}

/// Part `number` (from 1) of the canary seeded by `nonce`: the nonce first, so each canary's
/// digest (and key) is its own, then a fixed pattern of period 251. None past the last part.
pub fn canary_part(nonce: &[u8], number: u32) -> Option<Vec<u8>> {
    let offset = u64::from(number.checked_sub(1)?) * PART_BYTES;
    let remaining = CANARY_BYTES.checked_sub(offset).filter(|r| *r > 0)?;
    let len = usize::try_from(remaining.min(PART_BYTES)).ok()?;
    let cycle: Vec<u8> = (0..251usize).map(|i| (i * 31 % 251) as u8).collect();
    let mut bytes = Vec::with_capacity(len + 251);
    let first = usize::try_from(offset % 251).ok()?;
    bytes.extend_from_slice(cycle.get(first..)?);
    while bytes.len() < len {
        bytes.extend_from_slice(&cycle);
    }
    bytes.truncate(len);
    if number == 1 {
        let n = nonce.len().min(len);
        bytes.get_mut(..n)?.copy_from_slice(nonce.get(..n)?);
    }
    Some(bytes)
}

/// The SHA-256 hex of the whole canary seeded by `nonce`.
pub fn canary_sha256(nonce: &[u8]) -> String {
    let mut digest = pigeon_transfer::ChainDigest::default();
    let mut number = 1;
    let mut last = Vec::new();
    while let Some(part) = canary_part(nonce, number) {
        if !last.is_empty() {
            let _ = digest.update(&last);
        }
        last = part;
        number += 1;
    }
    digest.finish(&last).unwrap_or_default()
}
