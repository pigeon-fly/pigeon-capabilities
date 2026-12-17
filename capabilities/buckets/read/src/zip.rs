//! A zip's directory read without its bytes: two range reads (its last [`TAIL`] bytes, then
//! its central directory, at most [`DIRECTORY_MAX`]), and what they say: its members'
//! names, sizes, methods and flags, ZIP64 or split, nested zips, the largest member, and the
//! verdict hydrate would give it ([`crate::verdict::hydrate`]).
//!
//! Pure: the host reads the ranges [`Tail`] and [`End`] name and hands the bytes over.
//!
//! - [`tail`]: the end record found in the last bytes, or where a ZIP64 end record is, to
//!   read next ([`Tail::Zip64At`], then [`end64`]).
//! - [`census`]: the central directory's entries, ZIP64 fields included, counted.
//! - [`mimetype_range`] and [`mimetype_text`]: a first member named `mimetype`, stored, read
//!   from its local header, as hydrate reads it for `classify`.

use std::collections::BTreeMap;

use pigeon_content_archive::{Directory, Flag, Limits, Raw};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::verdict::{Verdict, hydrate};

const EOCD: &[u8; 4] = b"PK\x05\x06";
const LOCATOR: &[u8; 4] = b"PK\x06\x07";
const EOCD64: &[u8; 4] = b"PK\x06\x06";
const CENTRAL: &[u8; 4] = b"PK\x01\x02";
const LOCAL: &[u8; 4] = b"PK\x03\x04";
/// The ZIP64 end record without its extensible data.
pub const EOCD64_LEN: u64 = 56;
/// What is read from a zip's end: the end record, the longest comment after it, and the
/// ZIP64 locator before it.
pub const TAIL: u64 = 22 + 0xFFFF + 20;
/// The largest central directory read: 8 MiB.
pub const DIRECTORY_MAX: u64 = 8 << 20;
/// Members listed by name in an answer, at most: the rest are counted.
pub const LISTED_MAX: usize = 1000;
/// What is read of a `mimetype` member's local header and text: its header and name, an extra
/// field of up to 1 KiB, and 256 bytes.
pub const MIMETYPE_READ: u64 = 30 + 8 + 1024 + 256;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Where a zip's central directory is, from its end record (and its ZIP64 end record).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub cd_offset: u64,
    pub cd_size: u64,
    /// Entries, as the end record counts them.
    pub entries: u64,
    /// It has a ZIP64 end record: over 65,535 entries, or a directory or offset past 4 GiB.
    pub zip64: bool,
    /// It spans disks: a split archive.
    pub split: bool,
}

/// What a zip's last bytes say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tail {
    /// The end record, read.
    End(End),
    /// A ZIP64 end record at this offset, outside the bytes read: read [`EOCD64_LEN`] bytes
    /// there, then [`end64`]. `split` from the locator.
    Zip64At { offset: u64, split: bool },
}

fn not_a_zip(m: &str) -> Problems {
    Problems::one(Problem::error(codes::NOT_A_ZIP, m.to_owned()))
}

/// The end of a zip of `size` bytes whose last bytes are `tail` (at most [`TAIL`] of them).
pub fn tail(size: u64, tail: &[u8]) -> Result<Tail, Problems> {
    let from = size.saturating_sub(tail.len() as u64);
    if tail.len() < 22 {
        return Err(not_a_zip("too short to end as a zip"));
    }
    let at = (0..=tail.len() - 22)
        .rev()
        .find(|&i| {
            tail.get(i..i + 4) == Some(EOCD)
                && u16_at(tail, i + 20).is_some_and(|c| i + 22 + c as usize <= tail.len())
        })
        .ok_or_else(|| not_a_zip("no end of central directory in its last 64 KiB"))?;
    let field = |o: usize| u16_at(tail, at + o).unwrap_or(0);
    let word = |o: usize| u32_at(tail, at + o).unwrap_or(0);
    let mut end = End {
        cd_offset: u64::from(word(16)),
        cd_size: u64::from(word(12)),
        entries: u64::from(field(10)),
        zip64: false,
        split: field(4) != 0 || field(6) != 0,
    };
    if at >= 20 && tail.get(at - 20..at - 16) == Some(LOCATOR) {
        let offset = u64_at(tail, at - 12).unwrap_or(0);
        let disks = u32_at(tail, at - 4).unwrap_or(0);
        let split = end.split || disks > 1;
        if offset >= from && offset + EOCD64_LEN <= from + at as u64 - 20 {
            let rel = (offset - from) as usize;
            let mut e = end64(&tail[rel..], split)?;
            e.split = split;
            return Ok(Tail::End(e));
        }
        return Ok(Tail::Zip64At { offset, split });
    }
    if end.cd_offset.saturating_add(end.cd_size) > size {
        return Err(not_a_zip("its directory runs past its end"));
    }
    end.zip64 = false;
    Ok(Tail::End(end))
}

/// The end of a ZIP64 zip, from its ZIP64 end record's bytes.
pub fn end64(record: &[u8], split: bool) -> Result<End, Problems> {
    if record.get(..4) != Some(EOCD64) {
        return Err(not_a_zip(
            "its ZIP64 end record is not where its locator says",
        ));
    }
    let disk = u32_at(record, 16).unwrap_or(0);
    let cd_disk = u32_at(record, 20).unwrap_or(0);
    Ok(End {
        entries: u64_at(record, 32).unwrap_or(0),
        cd_size: u64_at(record, 40).unwrap_or(0),
        cd_offset: u64_at(record, 48).unwrap_or(0),
        zip64: true,
        split: split || disk != 0 || cd_disk != 0,
    })
}

/// A member as an answer lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub method: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dir: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
    /// Its sizes or offset need ZIP64 fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub zip64: bool,
}

/// A compression method's name: `stored`, `deflate`, `deflate64`, `bzip2`, `lzma`, `zstd`,
/// `xz`, `ppmd`, `aes` (WinZip's AES, method 99), else `method <n>`.
pub fn method_name(method: u16) -> String {
    match method {
        0 => "stored".into(),
        8 => "deflate".into(),
        9 => "deflate64".into(),
        12 => "bzip2".into(),
        14 => "lzma".into(),
        93 => "zstd".into(),
        95 => "xz".into(),
        98 => "ppmd".into(),
        99 => "aes".into(),
        n => format!("method {n}"),
    }
}

/// What a zip's directory says, counted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Census {
    pub key: String,
    pub size: u64,
    pub zip64: bool,
    pub split: bool,
    /// Entries, as the end record counts them.
    pub entries: u64,
    /// Whether the directory was read: not when it is over [`DIRECTORY_MAX`] or does not
    /// read (then `problem` says why).
    pub listed: bool,
    pub files: u64,
    pub dirs: u64,
    pub encrypted: u64,
    pub symlinks: u64,
    /// Members that are zips themselves, by name.
    pub nested_zips: u64,
    /// Members whose sizes or offset need ZIP64 fields.
    pub zip64_members: u64,
    /// The largest member, inflated.
    pub largest: u64,
    /// Every member's size, inflated, and compressed.
    pub inflated: u64,
    pub compressed: u64,
    /// Members by compression method ([`method_name`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub methods: BTreeMap<String, u64>,
    /// The first [`LISTED_MAX`] members.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Listed>,
    /// More members than are listed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// What hydrate would do with it.
    pub hydrate: Verdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// One central directory entry, ZIP64 fields read.
struct Entry {
    name: String,
    size: u64,
    compressed: u64,
    method: u16,
    encrypted: bool,
    dir: bool,
    symlink: bool,
    zip64: bool,
}

/// The entries of central directory `cd`, ZIP64 extra fields read; `unreadable` when one does
/// not read.
fn entries(cd: &[u8], count: u64) -> Result<Vec<Entry>, Flag> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while out.len() as u64 != count && at < cd.len() {
        if cd.get(at..at + 4) != Some(CENTRAL) {
            return Err(Flag::Unreadable);
        }
        let field = |o: usize| u16_at(cd, at + o).ok_or(Flag::Unreadable);
        let word = |o: usize| u32_at(cd, at + o).ok_or(Flag::Unreadable);
        let made_by = field(4)?;
        let flags = field(8)?;
        let method = field(10)?;
        let mut compressed = u64::from(word(20)?);
        let mut size = u64::from(word(24)?);
        let name_len = field(28)? as usize;
        let extra_len = field(30)? as usize;
        let comment_len = field(32)? as usize;
        let external = word(38)?;
        let local = word(42)?;
        let name_at = at + 46;
        let name = cd
            .get(name_at..name_at + name_len)
            .ok_or(Flag::Unreadable)?;
        let name = String::from_utf8_lossy(name).into_owned();
        let extra = cd
            .get(name_at + name_len..name_at + name_len + extra_len)
            .ok_or(Flag::Unreadable)?;
        let wide =
            size == u64::from(u32::MAX) || compressed == u64::from(u32::MAX) || local == u32::MAX;
        if wide {
            // The ZIP64 extra field (0x0001): the sizes and offset that did not fit, in order.
            let mut e = 0usize;
            while e + 4 <= extra.len() {
                let id = u16_at(extra, e).unwrap_or(0);
                let len = u16_at(extra, e + 2).unwrap_or(0) as usize;
                if id == 1 {
                    let mut f = e + 4;
                    if size == u64::from(u32::MAX) {
                        size = u64_at(extra, f).ok_or(Flag::Unreadable)?;
                        f += 8;
                    }
                    if compressed == u64::from(u32::MAX) {
                        compressed = u64_at(extra, f).ok_or(Flag::Unreadable)?;
                    }
                    break;
                }
                e += 4 + len;
            }
        }
        let unix = made_by >> 8 == 3;
        let mode = external >> 16;
        out.push(Entry {
            dir: name.ends_with('/'),
            encrypted: flags & 1 == 1,
            symlink: unix && mode & 0o170_000 == 0o120_000,
            name,
            size,
            compressed,
            method,
            zip64: wide,
        });
        at = name_at + name_len + extra_len + comment_len;
    }
    if out.len() as u64 != count {
        return Err(Flag::Unreadable);
    }
    Ok(out)
}

/// The central directory `cd` as `content.archive` reads a zip held whole, for hydrate's
/// verdict: the directory followed by an end record that places it at 0. Its entries'
/// offsets stay the zip's own (no member is read from these bytes).
fn as_archive(cd: &[u8], end: &End) -> Result<Directory, Flag> {
    if end.zip64 || end.split || end.entries > 0xFFFE {
        return Err(Flag::Unreadable);
    }
    let mut b = cd.to_vec();
    b.extend_from_slice(EOCD);
    b.extend_from_slice(&[0, 0, 0, 0]);
    let n = end.entries as u16;
    b.extend_from_slice(&n.to_le_bytes());
    b.extend_from_slice(&n.to_le_bytes());
    b.extend_from_slice(&(cd.len() as u32).to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    pigeon_content_archive::directory(&b)
}

/// Where to read a first member named `mimetype` from, as hydrate reads it (stored, at most
/// 256 bytes): `(offset, length)`, else none.
pub fn mimetype_range(cd: &[u8], end: &End) -> Option<(u64, u64)> {
    let d = as_archive(cd, end).ok()?;
    let first = d.entries.first()?;
    (first.raw.name == "mimetype" && first.method == 0 && first.raw.size <= 256)
        .then_some((first.offset, MIMETYPE_READ))
}

/// The text of a stored `mimetype` member from the bytes read at its [`mimetype_range`].
pub fn mimetype_text(local: &[u8]) -> Option<String> {
    if local.get(..4) != Some(LOCAL) {
        return None;
    }
    let size = u32_at(local, 22)? as usize;
    let name = u16_at(local, 26)? as usize;
    let extra = u16_at(local, 28)? as usize;
    let at = 30 + name + extra;
    String::from_utf8(local.get(at..at + size.min(256))?.to_vec()).ok()
}

/// What zip `key` of `size` bytes, ending `end`, says in its central directory `cd` (none
/// when it was not read: over [`DIRECTORY_MAX`]), its `mimetype` member's text when read,
/// with hydrate's verdict under `limits`, archives kept (a job's default).
pub fn census(
    key: &str,
    size: u64,
    end: &End,
    cd: Option<&[u8]>,
    mimetype: Option<&str>,
    limits: &Limits,
) -> Census {
    let mut c = Census {
        key: key.to_owned(),
        size,
        zip64: end.zip64,
        split: end.split,
        entries: end.entries,
        ..Census::default()
    };
    let Some(cd) = cd else {
        c.problem = Some(format!(
            "its directory is {} bytes, over the {} read at most: counted, not listed",
            end.cd_size, DIRECTORY_MAX
        ));
        // Hydrate reads a directory this large in pages, by ranges (plan.md X): what it finds
        // there is not known from here.
        let _ = limits;
        c.hydrate = crate::verdict::Verdict {
            by_ranges: true,
            ..Default::default()
        };
        return c;
    };
    let listed = entries(cd, end.entries);
    match &listed {
        Ok(list) => {
            c.listed = true;
            for e in list {
                if e.dir {
                    c.dirs += 1;
                } else {
                    c.files += 1;
                }
                c.encrypted += u64::from(e.encrypted);
                c.symlinks += u64::from(e.symlink);
                c.zip64_members += u64::from(e.zip64);
                if !e.dir && e.name.to_ascii_lowercase().ends_with(".zip") {
                    c.nested_zips += 1;
                }
                c.largest = c.largest.max(e.size);
                c.inflated = c.inflated.saturating_add(e.size);
                c.compressed = c.compressed.saturating_add(e.compressed);
                if !e.dir {
                    *c.methods.entry(method_name(e.method)).or_default() += 1;
                }
                if c.members.len() < LISTED_MAX {
                    c.members.push(Listed {
                        name: e.name.clone(),
                        size: e.size,
                        compressed: e.compressed,
                        method: method_name(e.method),
                        dir: e.dir,
                        encrypted: e.encrypted,
                        zip64: e.zip64,
                    });
                } else {
                    c.more = true;
                }
            }
        }
        Err(_) => c.problem = Some("its directory does not read".into()),
    }
    if let Ok(list) = &listed
        && end.zip64
        && !end.split
        && size > crate::verdict::SINGLE_MAX
    {
        // A ZIP64 zip over one part is never held whole: hydrate reads its directory by
        // ranges, ZIP64 fields and all (plan.md X). One held whole stays `unreadable`.
        let raws: Vec<Raw> = list
            .iter()
            .map(|e| Raw {
                name: e.name.clone(),
                size: e.size,
                compressed: e.compressed,
                dir: e.dir,
                encrypted: e.encrypted,
                symlink: e.symlink,
            })
            .collect();
        let names: std::collections::BTreeSet<&str> =
            list.iter().map(|e| e.name.as_str()).collect();
        let hides = names.len() < list.len();
        c.hydrate = crate::verdict::hydrate_zip64(key, &raws, hides, limits, true, size);
        return c;
    }
    let dir = as_archive(cd, end);
    c.hydrate = hydrate(
        key,
        size,
        dir.as_ref().map_err(|f| *f),
        mimetype,
        limits,
        true,
    );
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_content_archive::zip::stored;

    fn read(z: &[u8]) -> (End, Vec<u8>) {
        let size = z.len() as u64;
        let from = z.len().saturating_sub(TAIL as usize);
        let Ok(Tail::End(end)) = tail(size, &z[from..]) else {
            panic!("an end");
        };
        let cd = z[end.cd_offset as usize..(end.cd_offset + end.cd_size) as usize].to_vec();
        (end, cd)
    }

    #[test]
    fn a_stored_zip_is_counted_and_opened() {
        let z = stored(&[("a/1.txt", b"one"), ("a/2.zip", b"PK"), ("a/", b"")]);
        let (end, cd) = read(&z);
        assert!(!end.zip64 && !end.split);
        assert_eq!(end.entries, 3);
        let c = census(
            "x.zip",
            z.len() as u64,
            &end,
            Some(&cd),
            None,
            &Limits::default(),
        );
        assert!(c.listed, "{c:?}");
        assert_eq!((c.files, c.dirs, c.nested_zips), (2, 1, 1));
        assert_eq!(c.methods.get("stored"), Some(&2));
        assert_eq!(c.largest, 3);
        assert_eq!(c.members.len(), 3);
        assert!(c.hydrate.opened, "{:?}", c.hydrate);
    }

    #[test]
    fn a_comment_after_the_end_is_passed() {
        let mut z = stored(&[("a.txt", b"one")]);
        // A comment of 5 bytes, and the end record's length for it.
        let n = z.len();
        z[n - 2..].copy_from_slice(&5u16.to_le_bytes());
        z.extend_from_slice(b"hello");
        let (end, _) = read(&z);
        assert_eq!(end.entries, 1);
    }

    #[test]
    fn not_a_zip_is_refused() {
        let e = tail(30, &[0u8; 30]).expect_err("no end");
        assert!(e.iter().all(|p| p.code == codes::NOT_A_ZIP));
        assert!(tail(3, b"abc").is_err());
    }

    /// A ZIP64 zip of one member whose sizes are in its extra field, and a ZIP64 end record
    /// and locator before the end record.
    fn zip64() -> Vec<u8> {
        let name = b"big.bin";
        let mut z = Vec::new();
        // Local header (not read here).
        z.extend_from_slice(LOCAL);
        z.extend_from_slice(&[0u8; 26]);
        let cd_offset = z.len() as u64;
        let mut cd = Vec::new();
        cd.extend_from_slice(CENTRAL);
        cd.extend_from_slice(&[45, 3, 45, 0, 0, 0]); // made by, needed, flags
        cd.extend_from_slice(&9u16.to_le_bytes()); // deflate64
        cd.extend_from_slice(&[0, 0, 0, 0]); // time, date
        cd.extend_from_slice(&0u32.to_le_bytes()); // crc
        cd.extend_from_slice(&u32::MAX.to_le_bytes());
        cd.extend_from_slice(&u32::MAX.to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes()); // extra
        cd.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // comment, disk, internal
        cd.extend_from_slice(&0u32.to_le_bytes()); // external
        cd.extend_from_slice(&0u32.to_le_bytes()); // local offset
        cd.extend_from_slice(name);
        cd.extend_from_slice(&1u16.to_le_bytes());
        cd.extend_from_slice(&16u16.to_le_bytes());
        cd.extend_from_slice(&(6u64 << 30).to_le_bytes()); // size
        cd.extend_from_slice(&(5u64 << 30).to_le_bytes()); // compressed
        z.extend_from_slice(&cd);
        let e64 = z.len() as u64;
        z.extend_from_slice(EOCD64);
        z.extend_from_slice(&44u64.to_le_bytes());
        z.extend_from_slice(&[45, 0, 45, 0]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&1u64.to_le_bytes());
        z.extend_from_slice(&1u64.to_le_bytes());
        z.extend_from_slice(&(cd.len() as u64).to_le_bytes());
        z.extend_from_slice(&cd_offset.to_le_bytes());
        z.extend_from_slice(LOCATOR);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&e64.to_le_bytes());
        z.extend_from_slice(&1u32.to_le_bytes());
        z.extend_from_slice(EOCD);
        z.extend_from_slice(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
        z.extend_from_slice(&u32::MAX.to_le_bytes());
        z.extend_from_slice(&u32::MAX.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z
    }

    #[test]
    fn a_zip64_zip_is_read_and_hydrate_walks_it_by_ranges_over_a_part() {
        let z = zip64();
        let (end, cd) = read(&z);
        assert!(end.zip64);
        assert_eq!(end.entries, 1);
        let c = census(
            "big.zip",
            z.len() as u64,
            &end,
            Some(&cd),
            None,
            &Limits::default(),
        );
        assert!(c.listed, "{c:?}");
        assert_eq!(c.largest, 6 << 30);
        assert_eq!(c.zip64_members, 1);
        assert_eq!(c.methods.get("deflate64"), Some(&1));
        // Held whole (one part or less), hydrate cannot read its directory.
        assert_eq!(c.hydrate.word(), "unreadable");
        // Over one part, hydrate reads it by ranges, ZIP64 fields and all.
        let c = census(
            "big.zip",
            5 << 30,
            &end,
            Some(&cd),
            None,
            &Limits::default(),
        );
        assert_eq!(c.hydrate.word(), "opened by ranges", "{c:?}");
        assert_eq!(c.hydrate.read, 1);
    }

    #[test]
    fn a_zip64_end_outside_the_tail_is_read_next() {
        let z = zip64();
        // Only the last 42 bytes: the locator and end record, not the ZIP64 end record.
        let size = z.len() as u64;
        let got = tail(size, &z[z.len() - 42..]).expect("an end");
        let Tail::Zip64At { offset, split } = got else {
            panic!("{got:?}");
        };
        assert!(!split);
        let at = offset as usize;
        let end = end64(&z[at..at + EOCD64_LEN as usize], split).expect("reads");
        assert!(end.zip64 && end.entries == 1);
    }

    #[test]
    fn a_directory_not_read_is_counted() {
        let end = End {
            cd_offset: 0,
            cd_size: DIRECTORY_MAX + 1,
            entries: 120_000,
            zip64: true,
            split: false,
        };
        let c = census("huge.zip", 40 << 30, &end, None, None, &Limits::default());
        assert!(!c.listed);
        assert!(c.problem.is_some());
        assert_eq!(c.hydrate.word(), "by ranges, not checked");
    }

    #[test]
    fn an_epub_s_mimetype_is_read_from_its_local_header() {
        let z = stored(&[
            ("mimetype", b"application/epub+zip"),
            ("OEBPS/a.html", b"<p/>"),
        ]);
        let (end, cd) = read(&z);
        let (offset, len) = mimetype_range(&cd, &end).expect("a mimetype");
        let local = &z[offset as usize..(offset + len).min(z.len() as u64) as usize];
        let text = mimetype_text(local).expect("its text");
        assert_eq!(text, "application/epub+zip");
        let c = census(
            "b.zip",
            z.len() as u64,
            &end,
            Some(&cd),
            Some(&text),
            &Limits::default(),
        );
        assert_eq!(c.hydrate.word(), "not_opened");
    }
}
