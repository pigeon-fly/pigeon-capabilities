//! Hashing: SHA-256 hex, and a SHA-256 whose state can be saved between chunks
//! ([`ChainDigest`]), so a transfer resumes without reading again what it already hashed.
//!
//! Ported from the platform's `ingest/backup_digest.rs` and `datastore::sha256_hex`.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::digest::generic_array::GenericArray;
use sha2::{Digest, Sha256};

use crate::codes;

/// SHA-256's block, in bytes. A chunk that is not the last ends on one.
pub const BLOCK_BYTES: usize = 64;

const INITIAL: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// The SHA-256 of an empty body.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The SHA-256 of `bytes`, as 64 lowercase hex digits.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Whether `s` is 64 lowercase hex digits.
pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `transfer.digest` unless `s` is 64 lowercase hex digits.
pub fn check_sha256(s: &str, at: &str) -> Result<(), Problems> {
    if valid_sha256(s) {
        Ok(())
    } else {
        Err(Problems::one(
            Problem::error(
                codes::DIGEST,
                "a SHA-256 is 64 lowercase hex digits".to_string(),
            )
            .at_path(at.to_owned()),
        ))
    }
}

/// A SHA-256 in progress, saved at a block boundary: its chaining state and the bytes it has
/// taken. It serializes, so a transfer's checkpoint holds it and a resumed transfer goes on
/// from it. Every chunk but the last must be a whole number of 64-byte blocks.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChainDigest {
    state: [u32; 8],
    bytes: u64,
}

impl Default for ChainDigest {
    fn default() -> Self {
        Self {
            state: INITIAL,
            bytes: 0,
        }
    }
}

impl ChainDigest {
    /// The bytes taken so far.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The chaining state as 64 lowercase hex digits (what a part sent ahead of the verified
    /// prefix carries, `x-ingest-prefix`).
    pub fn state_hex(&self) -> String {
        self.state.iter().map(|w| format!("{w:08x}")).collect()
    }

    /// The state `hex` (from [`ChainDigest::state_hex`]) after `bytes` bytes, a whole number of
    /// blocks. None when either is malformed.
    pub fn from_state_hex(hex: &str, bytes: u64) -> Option<Self> {
        if !valid_sha256(hex) || bytes % BLOCK_BYTES as u64 != 0 {
            return None;
        }
        let mut state = [0u32; 8];
        for (i, word) in state.iter_mut().enumerate() {
            *word = u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok()?;
        }
        Some(Self { state, bytes })
    }

    /// Takes a chunk that is not the last: a whole number of blocks, after a whole number of
    /// blocks. None (and nothing taken) otherwise.
    pub fn update(&mut self, bytes: &[u8]) -> Option<()> {
        if bytes.len() % BLOCK_BYTES != 0 || self.bytes % BLOCK_BYTES as u64 != 0 {
            return None;
        }
        let total = self.bytes.checked_add(bytes.len() as u64)?;
        total.checked_mul(8)?;
        let mut blocks = Vec::with_capacity(32);
        for batch in bytes.chunks(32 * BLOCK_BYTES) {
            for block in batch.chunks_exact(BLOCK_BYTES) {
                blocks.push(GenericArray::clone_from_slice(block));
            }
            sha2::compress256(&mut self.state, &blocks);
            blocks.clear();
        }
        self.bytes = total;
        Some(())
    }

    /// Finishes with the last chunk (any length), answering the SHA-256 hex.
    pub fn finish(mut self, bytes: &[u8]) -> Option<String> {
        let full = bytes.len() / BLOCK_BYTES * BLOCK_BYTES;
        self.update(bytes.get(..full)?)?;
        let tail = bytes.get(full..)?;
        let bit_count = self.bytes.checked_add(tail.len() as u64)?.checked_mul(8)?;
        let mut padding = [0_u8; 2 * BLOCK_BYTES];
        padding.get_mut(..tail.len())?.copy_from_slice(tail);
        padding[tail.len()] = 128;
        let length = if tail.len() < 56 {
            BLOCK_BYTES
        } else {
            2 * BLOCK_BYTES
        };
        padding
            .get_mut(length - 8..length)?
            .copy_from_slice(&bit_count.to_be_bytes());
        self.update(padding.get(..length)?)?;
        Some(self.state_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_in_parts_hashes_as_one() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
        let whole = sha256_hex(&data);
        for cut in [0usize, 64, 128, 960] {
            let mut d = ChainDigest::default();
            d.update(&data[..cut]).unwrap();
            let saved: ChainDigest =
                serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
            assert_eq!(saved.finish(&data[cut..]).unwrap(), whole, "cut at {cut}");
        }
        assert_eq!(ChainDigest::default().finish(b"").unwrap(), EMPTY_SHA256);
        let mut d = ChainDigest::default();
        assert!(d.update(&data[..65]).is_none(), "not a whole block");
        d.update(&data[..128]).unwrap();
        let again = ChainDigest::from_state_hex(&d.state_hex(), 128).unwrap();
        assert_eq!(again, d);
        assert!(ChainDigest::from_state_hex(&d.state_hex(), 100).is_none());
    }
}
