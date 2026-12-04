//! Chunking: a size split into numbered parts, and small bodies into staged frames.
//!
//! Ported from the platform's `ingest/immutable_multipart.rs` (`PART_BYTES`, `MAX_BYTES`,
//! `part_bytes`) and the email import's staged 1 MiB frames.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::hash::{BLOCK_BYTES, sha256_hex};

/// One multipart part: 16 MiB, a whole number of SHA-256 blocks, so a part's state chains.
pub const PART_BYTES: u64 = 16 * 1024 * 1024;
/// The most parts of one upload (S3's limit).
pub const MAX_PARTS: u64 = 10_000;
/// The largest object a multipart upload of [`PART_BYTES`] parts takes.
pub const MAX_BYTES: u64 = MAX_PARTS * PART_BYTES;
/// A staged frame: what one small request carries.
pub const FRAME_BYTES: u64 = 1024 * 1024;

/// A byte range of a body: `len` bytes from `offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub offset: u64,
    pub len: u64,
}

impl Range {
    /// The last byte's offset, included; none for an empty range.
    pub fn last(&self) -> Option<u64> {
        self.len.checked_sub(1).map(|l| self.offset + l)
    }

    /// The HTTP `Range` header value, `bytes=<first>-<last>`; none for an empty range.
    pub fn header(&self) -> Option<String> {
        self.last()
            .map(|last| format!("bytes={}-{last}", self.offset))
    }

    /// The end, excluded.
    pub fn end(&self) -> u64 {
        self.offset.saturating_add(self.len)
    }
}

/// One numbered part of a body (from 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub number: u32,
    #[serde(flatten)]
    pub range: Range,
}

/// The size of part `number` (from 1) of a body of `size` bytes in parts of `part_bytes`; none
/// past the last part.
pub fn part_bytes(size: u64, part_bytes: u64, number: u32) -> Option<u64> {
    let offset = u64::from(number.checked_sub(1)?).checked_mul(part_bytes)?;
    let remaining = size.checked_sub(offset)?;
    (remaining > 0).then_some(remaining.min(part_bytes))
}

/// The parts of a body of `size` bytes in parts of `part` bytes: `transfer.size` when `size` is
/// zero, `part` is not a whole number of 64-byte blocks, or there would be more than
/// [`MAX_PARTS`].
pub fn parts(size: u64, part: u64) -> Result<Vec<Part>, Problems> {
    let refuse = |why: String| Err(Problems::one(Problem::error(codes::SIZE, why)));
    if size == 0 {
        return refuse("an empty body has no parts".into());
    }
    if part == 0 || part % BLOCK_BYTES as u64 != 0 {
        return refuse(format!(
            "a part of {part} bytes is not a whole number of {BLOCK_BYTES}-byte blocks"
        ));
    }
    let count = size.div_ceil(part);
    if count > MAX_PARTS {
        return Err(Problems::one(
            Problem::error(
                codes::SIZE,
                format!("{size} bytes in parts of {part} is {count} parts, over {MAX_PARTS}"),
            )
            .with("parts", count),
        ));
    }
    Ok((1..=count)
        .map(|n| {
            let number = u32::try_from(n).unwrap_or(u32::MAX);
            Part {
                number,
                range: Range {
                    offset: (n - 1) * part,
                    len: part_bytes(size, part, number).unwrap_or(0),
                },
            }
        })
        .collect())
}

/// Whether a body of `size` bytes goes as one request (at most `single` bytes) or in parts.
pub fn is_multipart(size: u64, single: u64) -> bool {
    size > single
}

/// A staged frame of a small body: its place and its digest, built before it is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub index: u32,
    #[serde(flatten)]
    pub range: Range,
    pub sha256: String,
}

/// `bytes` in frames of at most [`FRAME_BYTES`], each hashed (one empty frame for no bytes).
pub fn frames(bytes: &[u8]) -> Vec<Frame> {
    if bytes.is_empty() {
        return vec![Frame {
            index: 0,
            range: Range { offset: 0, len: 0 },
            sha256: sha256_hex(b""),
        }];
    }
    bytes
        .chunks(FRAME_BYTES as usize)
        .enumerate()
        .map(|(i, chunk)| Frame {
            index: u32::try_from(i).unwrap_or(u32::MAX),
            range: Range {
                offset: i as u64 * FRAME_BYTES,
                len: chunk.len() as u64,
            },
            sha256: sha256_hex(chunk),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_cover_the_body() {
        let p = parts(PART_BYTES * 2 + 5, PART_BYTES).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[2].range,
            Range {
                offset: 2 * PART_BYTES,
                len: 5
            }
        );
        assert_eq!(
            p[2].range.header().unwrap(),
            format!("bytes={}-{}", 2 * PART_BYTES, 2 * PART_BYTES + 4)
        );
        assert_eq!(part_bytes(10, 4, 3), Some(2));
        assert_eq!(part_bytes(10, 4, 4), None);
        assert_eq!(part_bytes(10, 4, 0), None);
        assert_eq!(parts(0, PART_BYTES).unwrap_err().codes(), ["transfer.size"]);
        assert_eq!(parts(10, 100).unwrap_err().codes(), ["transfer.size"]);
        assert_eq!(
            parts(MAX_BYTES + 1, PART_BYTES).unwrap_err().codes(),
            ["transfer.size"]
        );
        assert_eq!(
            parts(MAX_BYTES, PART_BYTES).unwrap().len(),
            MAX_PARTS as usize
        );
    }

    #[test]
    fn frames_are_hashed() {
        let body = vec![7u8; FRAME_BYTES as usize + 3];
        let f = frames(&body);
        assert_eq!(f.len(), 2);
        assert_eq!(
            f[1].range,
            Range {
                offset: FRAME_BYTES,
                len: 3
            }
        );
        assert_eq!(f[1].sha256, sha256_hex(&[7, 7, 7]));
        assert_eq!(frames(b"").len(), 1);
    }
}
