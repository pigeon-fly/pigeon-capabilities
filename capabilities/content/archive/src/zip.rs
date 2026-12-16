//! Reading a zip: held whole in memory ([`directory`], [`member`]), or by ranges, a page at a
//! time ([`tail`], [`end64`], [`entries`], [`data_at`], [`Inflate`]), so a zip of any size is
//! read with about one page and one part in hand. Pure: the host hands over the bytes; nothing
//! here touches a path.
//!
//! Stored (method 0), deflated (8) and Deflate64 (9) members are read, the last two inflated
//! as a stream with their CRC-32 checked; ZIP64 end records and extra fields are read. Split
//! archives and other methods are not: the directory answers `unreadable`, or the member does.

use serde::{Deserialize, Serialize};

use crate::limits::Flag;
use crate::walk::Raw;

const EOCD: &[u8; 4] = b"PK\x05\x06";
const CENTRAL: &[u8; 4] = b"PK\x01\x02";
const LOCAL: &[u8; 4] = b"PK\x03\x04";
const LOCATOR: &[u8; 4] = b"PK\x06\x07";
const END64: &[u8; 4] = b"PK\x06\x06";
/// The end record and the longest comment after it.
const EOCD_SEARCH: usize = 22 + 0xFFFF;
/// The bytes at a zip's end that hold its end record, its comment and the ZIP64 locator
/// before them: what a reader by ranges reads first ([`tail`]).
pub const TAIL_BYTES: u64 = EOCD_SEARCH as u64 + 20;
/// A ZIP64 end record's fixed part, which [`end64`] reads.
pub const END64_BYTES: u64 = 56;
/// A local header's fixed part, which [`data_at`] reads.
pub const LOCAL_HEADER: u64 = 30;
/// The longest local header with its name and extra field: what a reader by ranges may read
/// to find a member's data.
pub const LOCAL_MAX: u64 = LOCAL_HEADER + 2 * 0xFFFF;
/// A page of the central directory read by ranges: 1 MiB, which holds at least one entry
/// (one is at most 46 bytes and three fields of 64 KiB).
pub const PAGE_BYTES: u64 = 1 << 20;

/// One central directory entry: what [`crate::plan`] reads, and where its bytes are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Located {
    pub raw: Raw,
    /// 0 stored, 8 deflated, 9 Deflate64; others are not read.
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

/// Where a zip's central directory is: its entries, its offset and its size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub count: u64,
    pub offset: u64,
    pub size: u64,
}

/// What a zip's last bytes say ([`tail`]): where its directory is, or where its ZIP64 end
/// record is when that is before the bytes read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tail {
    End(End),
    /// Read [`END64_BYTES`] at this offset and give them to [`end64`].
    Zip64At(u64),
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Reads the end of a zip of `total` bytes from its last bytes `tail` (at most
/// [`TAIL_BYTES`]; fewer for a smaller zip): `unreadable` when there is no end record, or it
/// is a split archive's, or the directory it names runs past it. A ZIP64 end record is
/// followed (in `tail` when it is there, else [`Tail::Zip64At`]).
pub fn tail(tail: &[u8], total: u64) -> Result<Tail, Flag> {
    let base = total
        .checked_sub(tail.len() as u64)
        .ok_or(Flag::Unreadable)?;
    let from = tail.len().saturating_sub(EOCD_SEARCH);
    let end = (from..=tail.len().saturating_sub(22))
        .rev()
        .find(|&i| tail.get(i..i + 4) == Some(EOCD))
        .ok_or(Flag::Unreadable)?;
    let disk = u16_at(tail, end + 4).ok_or(Flag::Unreadable)?;
    let cd_disk = u16_at(tail, end + 6).ok_or(Flag::Unreadable)?;
    let count = u16_at(tail, end + 10).ok_or(Flag::Unreadable)?;
    let size = u32_at(tail, end + 12).ok_or(Flag::Unreadable)?;
    let offset = u32_at(tail, end + 16).ok_or(Flag::Unreadable)?;
    let at_end = base + end as u64;
    let wide = count == 0xFFFF || size == u32::MAX || offset == u32::MAX;
    if !wide {
        if disk != 0 || cd_disk != 0 {
            return Err(Flag::Unreadable);
        }
        let e = End {
            count: u64::from(count),
            offset: u64::from(offset),
            size: u64::from(size),
        };
        return within(e, at_end).map(Tail::End);
    }
    // ZIP64: the locator is the 20 bytes before the end record.
    let l = end.checked_sub(20).ok_or(Flag::Unreadable)?;
    if tail.get(l..l + 4) != Some(LOCATOR) {
        return Err(Flag::Unreadable);
    }
    let z_disk = u32_at(tail, l + 4).ok_or(Flag::Unreadable)?;
    let at = u64_at(tail, l + 8).ok_or(Flag::Unreadable)?;
    let disks = u32_at(tail, l + 16).ok_or(Flag::Unreadable)?;
    if z_disk != 0 || disks > 1 || at.saturating_add(END64_BYTES) > base + l as u64 {
        return Err(Flag::Unreadable);
    }
    match at.checked_sub(base) {
        Some(rel) => {
            let rel = usize::try_from(rel).map_err(|_| Flag::Unreadable)?;
            end64(tail.get(rel..).ok_or(Flag::Unreadable)?, at).map(Tail::End)
        }
        None => Ok(Tail::Zip64At(at)),
    }
}

/// Reads a ZIP64 end record, `record` the bytes at offset `at` (at least [`END64_BYTES`]).
pub fn end64(record: &[u8], at: u64) -> Result<End, Flag> {
    if record.get(..4) != Some(END64) {
        return Err(Flag::Unreadable);
    }
    let disk = u32_at(record, 16).ok_or(Flag::Unreadable)?;
    let cd_disk = u32_at(record, 20).ok_or(Flag::Unreadable)?;
    if disk != 0 || cd_disk != 0 {
        return Err(Flag::Unreadable);
    }
    let e = End {
        count: u64_at(record, 32).ok_or(Flag::Unreadable)?,
        size: u64_at(record, 40).ok_or(Flag::Unreadable)?,
        offset: u64_at(record, 48).ok_or(Flag::Unreadable)?,
    };
    within(e, at)
}

/// The directory `e` names, if it ends at or before `before`.
fn within(e: End, before: u64) -> Result<End, Flag> {
    match e.offset.checked_add(e.size) {
        Some(stop) if stop <= before => Ok(e),
        _ => Err(Flag::Unreadable),
    }
}

/// Reads up to `max` central directory entries from `bytes`, which start at offset `at`,
/// `left` entries remaining in the directory: the entries, and the offset after the last one
/// read. It stops early at an entry that does not end within `bytes` (the next page's), and
/// answers `unreadable` for an entry that is not one, or a ZIP64 field it names that is not
/// there. A ZIP64 extra field gives the sizes and offset its entry marks as wide.
pub fn entries(bytes: &[u8], at: u64, left: u64, max: usize) -> Result<(Vec<Located>, u64), Flag> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while out.len() < max && (out.len() as u64) < left {
        let Some(head) = bytes.get(pos..pos + 46) else {
            break;
        };
        if head.get(..4) != Some(CENTRAL) {
            return Err(Flag::Unreadable);
        }
        let field = |o: usize| u16_at(head, o).ok_or(Flag::Unreadable);
        let word = |o: usize| u32_at(head, o).ok_or(Flag::Unreadable);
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
        let name_at = pos + 46;
        let next = name_at + name_len + extra_len + comment_len;
        if next > bytes.len() {
            break;
        }
        let raw_name = &bytes[name_at..name_at + name_len];
        let extra = &bytes[name_at + name_len..name_at + name_len + extra_len];
        let mut size = u64::from(size);
        let mut compressed = u64::from(compressed);
        let mut local = u64::from(local);
        if size == u64::from(u32::MAX)
            || compressed == u64::from(u32::MAX)
            || local == u64::from(u32::MAX)
        {
            let wide = zip64_extra(extra).ok_or(Flag::Unreadable)?;
            let take = |v: &mut u64, i: &mut usize| -> Result<(), Flag> {
                if *v == u64::from(u32::MAX) {
                    *v = u64_at(wide, *i).ok_or(Flag::Unreadable)?;
                    *i += 8;
                }
                Ok(())
            };
            let mut i = 0;
            take(&mut size, &mut i)?;
            take(&mut compressed, &mut i)?;
            take(&mut local, &mut i)?;
        }
        let name = String::from_utf8_lossy(raw_name).into_owned();
        let unix = made_by >> 8 == 3;
        let mode = external >> 16;
        out.push(Located {
            raw: Raw {
                dir: name.ends_with('/'),
                encrypted: flags & 1 == 1,
                symlink: unix && mode & 0o170_000 == 0o120_000,
                name,
                size,
                compressed,
            },
            method,
            crc32,
            offset: local,
        });
        pos = next;
    }
    Ok((out, at + pos as u64))
}

/// The data of the ZIP64 extra field (id 1) in an entry's extra fields.
fn zip64_extra(extra: &[u8]) -> Option<&[u8]> {
    let mut i = 0;
    while i + 4 <= extra.len() {
        let id = u16_at(extra, i)?;
        let len = u16_at(extra, i + 2)? as usize;
        let data = extra.get(i + 4..i + 4 + len)?;
        if id == 1 {
            return Some(data);
        }
        i += 4 + len;
    }
    None
}

/// Where the data of the member whose local header is at `offset` starts, from the header's
/// first [`LOCAL_HEADER`] bytes: `unreadable` when they are not a local header.
pub fn data_at(header: &[u8], offset: u64) -> Result<u64, Flag> {
    if header.get(..4) != Some(LOCAL) {
        return Err(Flag::Unreadable);
    }
    let name_len = u16_at(header, 26).ok_or(Flag::Unreadable)?;
    let extra_len = u16_at(header, 28).ok_or(Flag::Unreadable)?;
    Ok(offset + LOCAL_HEADER + u64::from(name_len) + u64::from(extra_len))
}

/// Reads the central directory of the zip `bytes`: `unreadable` when there is none, it is
/// split, or an entry runs past it. ZIP64 is read.
pub fn directory(bytes: &[u8]) -> Result<Directory, Flag> {
    let total = bytes.len() as u64;
    let from = bytes.len().saturating_sub(TAIL_BYTES as usize);
    let end = match tail(&bytes[from..], total)? {
        Tail::End(e) => e,
        Tail::Zip64At(at) => {
            let at_u = usize::try_from(at).map_err(|_| Flag::Unreadable)?;
            end64(bytes.get(at_u..).ok_or(Flag::Unreadable)?, at)?
        }
    };
    let start = usize::try_from(end.offset).map_err(|_| Flag::Unreadable)?;
    let stop = usize::try_from(end.offset + end.size).map_err(|_| Flag::Unreadable)?;
    let cd = bytes.get(start..stop).ok_or(Flag::Unreadable)?;
    let (entries, _) = entries(cd, end.offset, end.count, usize::MAX)?;
    if entries.len() as u64 != end.count {
        return Err(Flag::Unreadable);
    }
    let mut dir = Directory::default();
    let mut names = std::collections::BTreeSet::new();
    for e in &entries {
        if !names.insert(e.raw.name.clone()) {
            dir.hides = true;
        }
    }
    dir.entries = entries;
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

/// A zip's directory seen a page at a time ([`entries`]), for what [`directory`] gives of it
/// whole: whether a name repeats (by a 64-bit hash of each name, so a directory of any size
/// is summed in a few bytes an entry), the [`Signs`] that classify it, and the entry of its
/// `mimetype` member when it is first, stored and short.
#[derive(Debug, Clone, Default)]
pub struct Summing {
    hashes: Vec<u64>,
    pub signs: crate::Signs,
    /// The entries seen.
    pub seen: u64,
    mimetype: Option<Located>,
}

impl Summing {
    /// One more entry, in directory order.
    pub fn see(&mut self, e: &Located) {
        use std::hash::{Hash, Hasher};
        if self.seen == 0
            && e.raw.name == "mimetype"
            && e.method == 0
            && e.raw.size <= 256
            && !e.raw.encrypted
        {
            self.mimetype = Some(e.clone());
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.raw.name.hash(&mut h);
        self.hashes.push(h.finish());
        self.signs.see(&e.raw.name);
        self.seen += 1;
    }

    /// Whether a name repeats.
    pub fn hides(&mut self) -> bool {
        self.hashes.sort_unstable();
        self.hashes.windows(2).any(|w| w[0] == w[1])
    }

    /// The `mimetype` member to read for its text ([`mimetype_of`]), if there is one.
    pub fn mimetype(&self) -> Option<&Located> {
        self.mimetype.as_ref()
    }
}

/// The text of a `mimetype` member ([`Summing::mimetype`]) from its local header and data
/// read at its offset (at least [`LOCAL_HEADER`] bytes, and its name, extra and data after).
pub fn mimetype_of(e: &Located, read: &[u8]) -> Option<String> {
    let start = usize::try_from(data_at(read, 0).ok()?).ok()?;
    let data = read.get(start..start + usize::try_from(e.raw.size).ok()?)?;
    (crc32(data) == e.crc32)
        .then(|| String::from_utf8(data.to_vec()).ok())
        .flatten()
}

/// The bytes of the member `entry` of the zip `bytes`, at most `max`: `member_too_large` past
/// it, `crc_mismatch` when its size or CRC-32 is not the directory's, `encrypted`, and
/// `unreadable` for a method not read ([`Inflate::new`]) or a header that does not read.
pub fn member(bytes: &[u8], entry: &Located, max: u64) -> Result<Vec<u8>, Flag> {
    if entry.raw.encrypted {
        return Err(Flag::Encrypted);
    }
    if entry.raw.size > max {
        return Err(Flag::MemberTooLarge);
    }
    let at = usize::try_from(entry.offset).map_err(|_| Flag::Unreadable)?;
    let header = bytes
        .get(at..at + LOCAL_HEADER as usize)
        .ok_or(Flag::Unreadable)?;
    let start = usize::try_from(data_at(header, entry.offset)?).map_err(|_| Flag::Unreadable)?;
    let len = usize::try_from(entry.raw.compressed).map_err(|_| Flag::Unreadable)?;
    let data = bytes.get(start..start + len).ok_or(Flag::Unreadable)?;
    let limit = usize::try_from(entry.raw.size).map_err(|_| Flag::Unreadable)?;
    let mut inflate = Inflate::new(entry)?;
    let mut out = Vec::with_capacity(limit);
    // Room for one byte past its size, so a member that inflates to more is caught.
    inflate.step(data, &mut out, limit + 1)?;
    inflate.finish()?;
    Ok(out)
}

/// A member's bytes inflated as a stream ([`Inflate::step`]), with the CRC-32 and size its
/// directory entry gives checked at the end ([`Inflate::finish`]): its state is a
/// decompressor's window (32 KiB for deflate, 64 KiB for Deflate64), so a member of any size
/// is read with one range and one part in hand. The state cannot be kept between alarms: a
/// member cut off starts over.
pub struct Inflate {
    how: How,
    size: u64,
    expect: u32,
    crc: u32,
    out: u64,
    done: bool,
    scratch: Vec<u8>,
}

enum How {
    Stored,
    Deflate(Box<miniz_oxide::inflate::stream::InflateState>),
    Deflate64(Box<deflate64::InflaterManaged>),
}

/// What [`Inflate`] writes at a time before handing it on.
const STEP: usize = 64 << 10;

impl Inflate {
    /// The stream of `entry`: `encrypted`, or `unreadable` for a method other than stored,
    /// deflate or Deflate64.
    pub fn new(entry: &Located) -> Result<Inflate, Flag> {
        if entry.raw.encrypted {
            return Err(Flag::Encrypted);
        }
        Inflate::of(entry.method, entry.crc32, entry.raw.size)
    }

    /// The stream of a member not encrypted, by its entry's `method`, `crc32` and `size`:
    /// what a host given a member's place, not its entry, reads it by.
    pub fn of(method: u16, crc32: u32, size: u64) -> Result<Inflate, Flag> {
        let how = match method {
            0 => How::Stored,
            8 => How::Deflate(miniz_oxide::inflate::stream::InflateState::new_boxed(
                miniz_oxide::DataFormat::Raw,
            )),
            9 => How::Deflate64(Box::new(deflate64::InflaterManaged::new())),
            _ => return Err(Flag::Unreadable),
        };
        Ok(Inflate {
            how,
            size,
            expect: crc32,
            crc: 0,
            out: 0,
            done: false,
            scratch: Vec::new(),
        })
    }

    /// Inflates from `input` (the member's compressed bytes that follow those given before),
    /// appending to `out` at most `room` bytes: answers how many bytes of `input` it used.
    /// It stops when `input` is used up, `room` is reached or the member ends. More bytes
    /// than the entry's size, or bytes that do not inflate, are `crc_mismatch`.
    pub fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Result<usize, Flag> {
        let mut used = 0usize;
        let mut made = 0usize;
        while !self.done && made < room {
            let want = (room - made).min(STEP);
            let (took, wrote) = match &mut self.how {
                How::Stored => {
                    let left = usize::try_from(self.size - self.out).unwrap_or(usize::MAX);
                    let n = (input.len() - used).min(want).min(left);
                    out.extend_from_slice(&input[used..used + n]);
                    let wrote = &out[out.len() - n..];
                    self.crc = crc32_update(self.crc, wrote);
                    if self.out + n as u64 == self.size {
                        self.done = true;
                    }
                    (n, n)
                }
                How::Deflate(state) => {
                    self.scratch.resize(STEP, 0);
                    let r = miniz_oxide::inflate::stream::inflate(
                        state,
                        &input[used..],
                        &mut self.scratch[..want],
                        miniz_oxide::MZFlush::None,
                    );
                    match r.status {
                        Ok(miniz_oxide::MZStatus::StreamEnd) => self.done = true,
                        Ok(_) | Err(miniz_oxide::MZError::Buf) => {}
                        Err(_) => return Err(Flag::CrcMismatch),
                    }
                    let wrote = &self.scratch[..r.bytes_written];
                    self.crc = crc32_update(self.crc, wrote);
                    out.extend_from_slice(wrote);
                    (r.bytes_consumed, r.bytes_written)
                }
                How::Deflate64(state) => {
                    self.scratch.resize(STEP, 0);
                    let r = state.inflate(&input[used..], &mut self.scratch[..want]);
                    if r.data_error {
                        return Err(Flag::CrcMismatch);
                    }
                    if state.finished() {
                        self.done = true;
                    }
                    let wrote = &self.scratch[..r.bytes_written];
                    self.crc = crc32_update(self.crc, wrote);
                    out.extend_from_slice(wrote);
                    (r.bytes_consumed, r.bytes_written)
                }
            };
            used += took;
            made += wrote;
            self.out += wrote as u64;
            if self.out > self.size {
                return Err(Flag::CrcMismatch);
            }
            if took == 0 && wrote == 0 {
                break;
            }
        }
        Ok(used)
    }

    /// The bytes inflated so far.
    pub fn inflated(&self) -> u64 {
        self.out
    }

    /// Whether the member's stream has ended.
    pub fn ended(&self) -> bool {
        self.done
    }

    /// Checks the member once its compressed bytes are all given: its stream ended, at the
    /// entry's size, with its CRC-32 (`crc_mismatch` if not).
    pub fn finish(&self) -> Result<(), Flag> {
        let ended = self.done || (matches!(self.how, How::Stored) && self.out == self.size);
        if !ended || self.out != self.size || self.crc != self.expect {
            return Err(Flag::CrcMismatch);
        }
        Ok(())
    }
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
    crc32_update(0, bytes)
}

/// The CRC-32 of the bytes whose CRC-32 is `crc` followed by `bytes`: so
/// `crc32_update(crc32(a), b)` is the CRC-32 of `a` then `b`.
pub fn crc32_update(crc: u32, bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!crc, |c, b| {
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

/// A member for [`build`]: its name, its bytes as the zip holds them, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub name: String,
    /// The bytes as stored: compressed, unless `method` is 0.
    pub data: Vec<u8>,
    pub method: u16,
    /// Its inflated size and CRC-32.
    pub size: u64,
    pub crc32: u32,
    pub encrypted: bool,
}

impl Made {
    /// `plain`, stored.
    pub fn stored(name: &str, plain: &[u8]) -> Made {
        Made {
            name: name.to_owned(),
            data: plain.to_vec(),
            method: 0,
            size: plain.len() as u64,
            crc32: crc32(plain),
            encrypted: false,
        }
    }

    /// `plain`, deflated.
    pub fn deflated(name: &str, plain: &[u8]) -> Made {
        Made {
            data: miniz_oxide::deflate::compress_to_vec(plain, 6),
            method: 8,
            ..Made::stored(name, plain)
        }
    }
}

/// A zip of `members`, for tests and fixtures here and in the hosts' tests; with `zip64`, every
/// size and offset is given in ZIP64 extra fields and the end in a ZIP64 end record.
pub fn build(members: &[Made], zip64: bool) -> Vec<u8> {
    const WIDE: u32 = u32::MAX;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for m in members {
        let offset = out.len() as u64;
        let name_len = m.name.len() as u16;
        let flags: u16 = u16::from(m.encrypted);
        let (c32, s32) = if zip64 {
            (WIDE, WIDE)
        } else {
            (m.data.len() as u32, m.size as u32)
        };
        let local_extra: Vec<u8> = if zip64 {
            let mut x = vec![1, 0, 16, 0];
            x.extend_from_slice(&m.size.to_le_bytes());
            x.extend_from_slice(&(m.data.len() as u64).to_le_bytes());
            x
        } else {
            Vec::new()
        };
        out.extend_from_slice(LOCAL);
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&m.method.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&m.crc32.to_le_bytes());
        out.extend_from_slice(&c32.to_le_bytes());
        out.extend_from_slice(&s32.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&(local_extra.len() as u16).to_le_bytes());
        out.extend_from_slice(m.name.as_bytes());
        out.extend_from_slice(&local_extra);
        out.extend_from_slice(&m.data);
        let central_extra: Vec<u8> = if zip64 {
            let mut x = vec![1, 0, 24, 0];
            x.extend_from_slice(&m.size.to_le_bytes());
            x.extend_from_slice(&(m.data.len() as u64).to_le_bytes());
            x.extend_from_slice(&offset.to_le_bytes());
            x
        } else {
            Vec::new()
        };
        let o32 = if zip64 { WIDE } else { offset as u32 };
        central.extend_from_slice(CENTRAL);
        central.extend_from_slice(&45u16.to_le_bytes());
        central.extend_from_slice(&45u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&m.method.to_le_bytes());
        central.extend_from_slice(&[0; 4]);
        central.extend_from_slice(&m.crc32.to_le_bytes());
        central.extend_from_slice(&c32.to_le_bytes());
        central.extend_from_slice(&s32.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&(central_extra.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 10]);
        central.extend_from_slice(&o32.to_le_bytes());
        central.extend_from_slice(m.name.as_bytes());
        central.extend_from_slice(&central_extra);
    }
    let cd_offset = out.len() as u64;
    let cd_size = central.len() as u64;
    let count = members.len() as u64;
    out.extend_from_slice(&central);
    if zip64 {
        let at = out.len() as u64;
        out.extend_from_slice(END64);
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(LOCATOR);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(EOCD);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&[0xFF; 4]);
        out.extend_from_slice(&[0xFF; 8]);
    } else {
        out.extend_from_slice(EOCD);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(count as u16).to_le_bytes());
        out.extend_from_slice(&(count as u16).to_le_bytes());
        out.extend_from_slice(&(cd_size as u32).to_le_bytes());
        out.extend_from_slice(&(cd_offset as u32).to_le_bytes());
    }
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

    /// Text of words in a fixed pseudo-random order: compresses, with no match of 258 bytes or
    /// a distance past 32 KiB, so its deflate stream is a Deflate64 stream too.
    fn words(n: usize) -> Vec<u8> {
        let words = [
            "river", "stone", "lamp", "orchard", "paper", "window", "copper", "meadow", "violet",
            "harbor", "thread", "candle", "maple", "silver", "garden", "ladder", "pepper",
        ];
        let mut x = 0x2545_F491_u32;
        let mut out = Vec::new();
        for _ in 0..n {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            out.extend_from_slice(words[(x % words.len() as u32) as usize].as_bytes());
            out.push(b' ');
        }
        out
    }

    /// Reads `z` as a host reading by ranges does: its tail, its end, its directory in pages
    /// of `page` bytes.
    fn by_ranges(z: &[u8], page: usize) -> Vec<Located> {
        let total = z.len() as u64;
        let from = z.len().saturating_sub(TAIL_BYTES as usize);
        let end = match tail(&z[from..], total).expect("a tail") {
            Tail::End(e) => e,
            Tail::Zip64At(at) => end64(&z[at as usize..at as usize + 56], at).expect("an end"),
        };
        let mut at = end.offset;
        let stop = end.offset + end.size;
        let mut out = Vec::new();
        while (out.len() as u64) < end.count {
            let upto = (at + page as u64).min(stop);
            let left = end.count - out.len() as u64;
            let (got, next) =
                entries(&z[at as usize..upto as usize], at, left, 7).expect("entries");
            assert!(!got.is_empty(), "a page holds an entry");
            out.extend(got);
            at = next;
        }
        out
    }

    /// Inflates `entry` of `z` from its data, `chunk` bytes of input and `room` of output at
    /// a time.
    fn streamed(z: &[u8], entry: &Located, chunk: usize, room: usize) -> Result<Vec<u8>, Flag> {
        let at = entry.offset as usize;
        let start = data_at(&z[at..at + LOCAL_HEADER as usize], entry.offset)? as usize;
        let data = &z[start..start + entry.raw.compressed as usize];
        let mut inflate = Inflate::new(entry)?;
        let mut out = Vec::new();
        for piece in data.chunks(chunk.max(1)) {
            let mut used = 0;
            loop {
                let before = out.len();
                used += inflate.step(&piece[used..], &mut out, room)?;
                if used == piece.len() && out.len() == before {
                    break;
                }
            }
        }
        // What the decompressor still holds.
        loop {
            let before = out.len();
            inflate.step(&[], &mut out, room)?;
            if out.len() == before {
                break;
            }
        }
        inflate.finish()?;
        Ok(out)
    }

    #[test]
    fn a_zip64_zip_reads_whole_and_by_ranges() {
        let text = words(3000);
        let made = [
            Made::stored("a.txt", b"hello"),
            Made::deflated("dir/b.txt", &text),
            Made::stored("dir/", b""),
        ];
        let z = build(&made, true);
        let d = directory(&z).expect("a ZIP64 directory reads");
        assert_eq!(d.entries.len(), 3);
        assert_eq!(d.entries[1].raw.size, text.len() as u64);
        assert_eq!(member(&z, &d.entries[1], u64::MAX).expect("inflates"), text);
        assert_eq!(by_ranges(&z, 120), d.entries);
        // The same members without ZIP64 read to the same entries but their offsets.
        let plain = directory(&build(&made, false)).expect("reads");
        let names = |d: &Directory| d.raws();
        assert_eq!(names(&plain), names(&d));
    }

    #[test]
    fn a_zip64_end_before_the_tail_is_asked_for() {
        // A comment of 64 KiB puts the ZIP64 end record before the tail a host reads first.
        let mut z = build(&[Made::stored("a.txt", b"hello")], true);
        let len = z.len();
        z[len - 2..].copy_from_slice(&0xFFFFu16.to_le_bytes());
        z.extend(std::iter::repeat_n(b'c', 0xFFFF));
        let total = z.len() as u64;
        let from = z.len() - TAIL_BYTES as usize;
        match tail(&z[from..], total).expect("a tail") {
            Tail::Zip64At(at) => {
                let e = end64(&z[at as usize..], at).expect("an end");
                assert_eq!(e.count, 1);
            }
            Tail::End(_) => panic!("the ZIP64 end record is not in the tail read"),
        }
        assert_eq!(directory(&z).expect("whole").entries.len(), 1);
    }

    #[test]
    fn a_directory_over_a_page_reads_in_pages() {
        let names: Vec<String> = (0..5000)
            .map(|i| format!("{}/{i:05}.txt", "n".repeat(240)))
            .collect();
        let made: Vec<Made> = names.iter().map(|n| Made::stored(n, b"x")).collect();
        let z = build(&made, false);
        let whole = directory(&z).expect("reads");
        assert!(z.len() as u64 > PAGE_BYTES, "a directory over 1 MiB");
        assert_eq!(by_ranges(&z, PAGE_BYTES as usize), whole.entries);
        assert_eq!(by_ranges(&z, 1000), whole.entries);
    }

    #[test]
    fn members_inflate_as_a_stream_in_any_steps() {
        let text = words(20_000);
        let z = build(
            &[Made::deflated("t.txt", &text), Made::stored("s.bin", &text)],
            false,
        );
        let d = directory(&z).expect("reads");
        for e in &d.entries {
            for (chunk, room) in [(1, 7), (100, 1), (4096, 65536), (1 << 20, 1 << 20)] {
                assert_eq!(streamed(&z, e, chunk, room).expect("inflates"), text);
            }
        }
        let mut bad = d.entries[0].clone();
        bad.crc32 ^= 1;
        assert_eq!(streamed(&z, &bad, 4096, 4096), Err(Flag::CrcMismatch));
        let mut short = d.entries[0].clone();
        short.raw.size -= 1;
        assert_eq!(streamed(&z, &short, 4096, 4096), Err(Flag::CrcMismatch));
    }

    #[test]
    fn deflate64_members_inflate() {
        let text = words(20_000);
        let mut m = Made::deflated("big.txt", &text);
        m.method = 9;
        let z = build(&[m], false);
        let d = directory(&z).expect("reads");
        assert_eq!(d.entries[0].method, 9);
        assert_eq!(member(&z, &d.entries[0], u64::MAX).expect("inflates"), text);
        assert_eq!(
            streamed(&z, &d.entries[0], 333, 1000).expect("streams"),
            text
        );
    }

    #[test]
    fn encrypted_and_unknown_methods_are_not_read() {
        let mut e = Made::stored("secret.txt", b"hidden");
        e.encrypted = true;
        let mut b = Made::stored("b.bz2", b"x");
        b.method = 12;
        let z = build(&[e, b], false);
        let d = directory(&z).expect("reads");
        assert!(d.entries[0].raw.encrypted);
        assert_eq!(member(&z, &d.entries[0], 100), Err(Flag::Encrypted));
        assert!(matches!(Inflate::new(&d.entries[0]), Err(Flag::Encrypted)));
        assert!(matches!(Inflate::new(&d.entries[1]), Err(Flag::Unreadable)));
    }

    #[test]
    fn a_nested_zip_reads_from_its_member() {
        let inner = build(&[Made::deflated("in.txt", &words(100))], false);
        let outer = build(
            &[Made::stored("inner.zip", &inner), Made::stored("x", b"y")],
            false,
        );
        let d = directory(&outer).expect("reads");
        let got = member(&outer, &d.entries[0], u64::MAX).expect("the inner zip");
        assert_eq!(got, inner);
        let inner_dir = directory(&got).expect("the inner directory");
        assert_eq!(inner_dir.entries[0].raw.name, "in.txt");
    }

    #[test]
    fn a_directory_summed_in_pages_is_the_directory_read_whole() {
        let zip = build(
            &[
                Made::stored("mimetype", b"application/epub+zip"),
                Made::stored("META-INF/container.xml", b"<x/>"),
                Made::stored("a.txt", b"a"),
                Made::stored("a.txt", b"again"),
            ],
            false,
        );
        let whole = directory(&zip).expect("a directory");
        let mut sum = Summing::default();
        for e in &whole.entries {
            sum.see(e);
        }
        assert!(sum.hides());
        assert_eq!(sum.signs, crate::Signs::of(&whole.names()));
        let m = sum.mimetype().expect("its mimetype member").clone();
        let at = m.offset as usize;
        let text = mimetype_of(&m, &zip[at..at + 30 + 8 + 256.min(zip.len() - at - 38)]);
        assert_eq!(text, whole.mimetype);
    }

    #[test]
    fn crc32_chains() {
        let (a, b) = (b"hello ".as_slice(), b"world".as_slice());
        assert_eq!(crc32_update(crc32(a), b), crc32(b"hello world"));
    }
}
