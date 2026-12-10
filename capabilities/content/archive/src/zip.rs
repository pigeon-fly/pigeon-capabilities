//! Reading a zip held whole in memory: its central directory as [`Raw`] entries (with where
//! each member's bytes are), and one member inflated under a size bound, its CRC-32 checked.
//! Pure: the host hands over the bytes; nothing here touches a path.
//!
//! Stored (method 0) and deflated (method 8) members are read. ZIP64 archives, split archives
//! and other methods are not: the directory answers `unreadable`, or the member does.

use serde::{Deserialize, Serialize};

use crate::limits::Flag;
use crate::walk::Raw;

const EOCD: &[u8; 4] = b"PK\x05\x06";
const CENTRAL: &[u8; 4] = b"PK\x01\x02";
const LOCAL: &[u8; 4] = b"PK\x03\x04";
/// The end record and the longest comment after it.
const EOCD_SEARCH: usize = 22 + 0xFFFF;

/// One central directory entry: what [`crate::plan`] reads, and where its bytes are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Located {
    pub raw: Raw,
    /// 0 stored, 8 deflated; others are not read.
    pub method: u16,
    pub crc32: u32,
    /// Its local header's offset.
    pub offset: u64,
}

/// A zip's central directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Directory {
    pub entries: Vec<Located>,
    /// A name repeats, so not every member can be extracted by name (`duplicate_names`).
    pub hides: bool,
    /// The text of the first member when it is named `mimetype` and stored (OpenDocument,
    /// EPUB), for [`crate::classify`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mimetype: Option<String>,
}

impl Directory {
    /// The entries as [`crate::plan`] takes them.
    pub fn raws(&self) -> Vec<Raw> {
        self.entries.iter().map(|e| e.raw.clone()).collect()
    }

    /// The names, for [`crate::classify`].
    pub fn names(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.raw.name.clone()).collect()
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Reads the central directory of the zip `bytes`: `unreadable` when there is none, it is
/// ZIP64 or split, or an entry runs past the end.
pub fn directory(bytes: &[u8]) -> Result<Directory, Flag> {
    let from = bytes.len().saturating_sub(EOCD_SEARCH);
    let end = (from..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&i| bytes.get(i..i + 4) == Some(EOCD))
        .ok_or(Flag::Unreadable)?;
    let disk = u16_at(bytes, end + 4).ok_or(Flag::Unreadable)?;
    let cd_disk = u16_at(bytes, end + 6).ok_or(Flag::Unreadable)?;
    let count = u16_at(bytes, end + 10).ok_or(Flag::Unreadable)?;
    let size = u32_at(bytes, end + 12).ok_or(Flag::Unreadable)?;
    let offset = u32_at(bytes, end + 16).ok_or(Flag::Unreadable)?;
    if disk != 0 || cd_disk != 0 || count == 0xFFFF || size == u32::MAX || offset == u32::MAX {
        return Err(Flag::Unreadable);
    }
    let mut at = offset as usize;
    let stop = at.checked_add(size as usize).ok_or(Flag::Unreadable)?;
    if stop > end {
        return Err(Flag::Unreadable);
    }
    let mut dir = Directory::default();
    let mut names = std::collections::BTreeSet::new();
    for _ in 0..count {
        if bytes.get(at..at + 4) != Some(CENTRAL) {
            return Err(Flag::Unreadable);
        }
        let field = |o: usize| u16_at(bytes, at + o).ok_or(Flag::Unreadable);
        let word = |o: usize| u32_at(bytes, at + o).ok_or(Flag::Unreadable);
        let made_by = field(4)?;
        let flags = field(8)?;
        let method = field(10)?;
        let crc32 = word(16)?;
        let compressed = word(20)?;
        let size = word(24)?;
        let name_len = field(28)? as usize;
        let extra_len = field(30)? as usize;
        let comment_len = field(32)? as usize;
        let external = word(38)?;
        let local = word(42)?;
        if compressed == u32::MAX || size == u32::MAX || local == u32::MAX {
            return Err(Flag::Unreadable);
        }
        let name_at = at + 46;
        let raw_name = bytes
            .get(name_at..name_at + name_len)
            .ok_or(Flag::Unreadable)?;
        let name = String::from_utf8_lossy(raw_name).into_owned();
        let unix = made_by >> 8 == 3;
        let mode = external >> 16;
        if !names.insert(name.clone()) {
            dir.hides = true;
        }
        dir.entries.push(Located {
            raw: Raw {
                dir: name.ends_with('/'),
                encrypted: flags & 1 == 1,
                symlink: unix && mode & 0o170_000 == 0o120_000,
                name,
                size: u64::from(size),
                compressed: u64::from(compressed),
            },
            method,
            crc32,
            offset: u64::from(local),
        });
        at = name_at + name_len + extra_len + comment_len;
    }
    if let Some(first) = dir.entries.first()
        && first.raw.name == "mimetype"
        && first.method == 0
        && first.raw.size <= 256
        && let Ok(text) = member(bytes, first, 256)
    {
        dir.mimetype = String::from_utf8(text).ok();
    }
    Ok(dir)
}

/// The bytes of the member `entry` of the zip `bytes`, at most `max`: `member_too_large` past
/// it, `crc_mismatch` when its size or CRC-32 is not the directory's, `encrypted`, and
/// `unreadable` for a method other than stored or deflated or a header that does not read.
pub fn member(bytes: &[u8], entry: &Located, max: u64) -> Result<Vec<u8>, Flag> {
    if entry.raw.encrypted {
        return Err(Flag::Encrypted);
    }
    if entry.raw.size > max {
        return Err(Flag::MemberTooLarge);
    }
    let at = usize::try_from(entry.offset).map_err(|_| Flag::Unreadable)?;
    if bytes.get(at..at + 4) != Some(LOCAL) {
        return Err(Flag::Unreadable);
    }
    let name_len = u16_at(bytes, at + 26).ok_or(Flag::Unreadable)? as usize;
    let extra_len = u16_at(bytes, at + 28).ok_or(Flag::Unreadable)? as usize;
    let start = at + 30 + name_len + extra_len;
    let len = usize::try_from(entry.raw.compressed).map_err(|_| Flag::Unreadable)?;
    let data = bytes.get(start..start + len).ok_or(Flag::Unreadable)?;
    let limit = usize::try_from(entry.raw.size).map_err(|_| Flag::Unreadable)?;
    let out = match entry.method {
        0 => data.to_vec(),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, limit)
            .map_err(|_| Flag::CrcMismatch)?,
        _ => return Err(Flag::Unreadable),
    };
    if out.len() as u64 != entry.raw.size || crc32(&out) != entry.crc32 {
        return Err(Flag::CrcMismatch);
    }
    Ok(out)
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC_TABLE: [u32; 256] = crc_table();

/// The CRC-32 (IEEE) of `bytes`, as zip records it.
pub fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |c, b| {
        CRC_TABLE[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

/// A zip of `members` (name, bytes), stored, no compression: for tests and fixtures here and
/// in the hosts' tests.
pub fn stored(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in members {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let name_len = name.len() as u16;
        out.extend_from_slice(LOCAL);
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(CENTRAL);
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = members.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(EOCD);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_is_zips() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_stored_zip_reads_back() {
        let z = stored(&[
            ("mimetype", b"application/epub+zip"),
            ("a/b.txt", b"hello world\n"),
            ("a/", b""),
        ]);
        let d = directory(&z).expect("a directory");
        assert_eq!(d.entries.len(), 3);
        assert!(!d.hides);
        assert_eq!(d.mimetype.as_deref(), Some("application/epub+zip"));
        assert!(d.entries[2].raw.dir);
        let b = member(&z, &d.entries[1], 100).expect("a member");
        assert_eq!(b, b"hello world\n");
        assert_eq!(member(&z, &d.entries[1], 5), Err(Flag::MemberTooLarge));
    }

    #[test]
    fn a_deflated_member_inflates_and_a_bad_crc_is_caught() {
        let data = b"hello hello hello hello hello hello hello\n".repeat(20);
        let deflated = miniz_oxide::deflate::compress_to_vec(&data, 6);
        let mut z = stored(&[("x.txt", &deflated)]);
        // Mark it deflated, with the inflated size and CRC, in both headers.
        let crc = crc32(&data).to_le_bytes();
        let size = (data.len() as u32).to_le_bytes();
        z[8] = 8;
        z[14..18].copy_from_slice(&crc);
        z[22..26].copy_from_slice(&size);
        let c = 30 + 5 + deflated.len();
        z[c + 10] = 8;
        z[c + 16..c + 20].copy_from_slice(&crc);
        z[c + 24..c + 28].copy_from_slice(&size);
        let d = directory(&z).expect("a directory");
        assert_eq!(d.entries[0].raw.size, data.len() as u64);
        assert_eq!(member(&z, &d.entries[0], 1 << 20).expect("inflates"), data);
        let mut bad = d.entries[0].clone();
        bad.crc32 ^= 1;
        assert_eq!(member(&z, &bad, 1 << 20), Err(Flag::CrcMismatch));
    }

    #[test]
    fn repeated_names_hide_and_garbage_is_unreadable() {
        let z = stored(&[("a.txt", b"1"), ("a.txt", b"2")]);
        assert!(directory(&z).expect("a directory").hides);
        assert_eq!(directory(b"not a zip"), Err(Flag::Unreadable));
        assert_eq!(directory(&z[..z.len() - 3]), Err(Flag::Unreadable));
        let mut cut = z.clone();
        cut.truncate(10);
        assert_eq!(directory(&cut), Err(Flag::Unreadable));
    }
}
