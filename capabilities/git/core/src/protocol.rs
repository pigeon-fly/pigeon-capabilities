//! git's smart HTTP, protocol v1, as far as a landing needs it (plan.md A5): pkt-lines, a ref
//! advertisement (`info/refs?service=…`), an upload-pack request for one branch tip with
//! `main`'s tip as had, the side band of its answer taken apart into the pack, a receive-pack
//! request moving one ref from its old value with that pack, and the report-status read.
//!
//! Pure: the host sends the bytes and hands back what came. Everything read is untrusted:
//! anything malformed is a `git.malformed` problem, never a panic, and a pack past
//! [`PACK_MAX`] is `git.too_large`.

use std::collections::HashMap;

use pigeon_kit::{Problem, Problems};

use crate::{codes, malformed, pack};

/// The largest pack a landing carries.
pub const PACK_MAX: usize = 64 * 1024 * 1024;
/// The longest pkt-line, its four length bytes included.
pub const PKT_MAX: usize = 65520;
/// The flush packet.
pub const FLUSH: &[u8] = b"0000";
/// What this client calls itself (`agent=`).
pub const AGENT: &str = "agent=pigeon";

/// The two services.
pub const UPLOAD_PACK: &str = "git-upload-pack";
pub const RECEIVE_PACK: &str = "git-receive-pack";

/// One packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pkt<'a> {
    /// `0000`.
    Flush,
    /// `0001` and `0002` (protocol v2's delimiter and response end).
    Special(u8),
    Data(&'a [u8]),
}

/// `data` as one pkt-line.
pub fn pkt(data: &[u8]) -> Result<Vec<u8>, Problems> {
    let n = data.len() + 4;
    if n > PKT_MAX {
        return Err(Problems::one(Problem::error(
            codes::TOO_LARGE,
            format!("a pkt-line of {n} bytes: at most {PKT_MAX}"),
        )));
    }
    let mut out = format!("{n:04x}").into_bytes();
    out.extend_from_slice(data);
    Ok(out)
}

/// The packet at `at` in `buf` and where the next one starts.
pub fn read_pkt(buf: &[u8], at: usize) -> Result<(Pkt<'_>, usize), Problems> {
    let head = buf
        .get(at..at + 4)
        .ok_or_else(|| malformed(format!("a pkt-line cut off at {at}")))?;
    let text = std::str::from_utf8(head).map_err(|_| malformed("a pkt-line's length"))?;
    let n = usize::from_str_radix(text, 16)
        .map_err(|_| malformed(format!("a pkt-line's length {text:?}")))?;
    match n {
        0 => Ok((Pkt::Flush, at + 4)),
        1..=3 => Ok((Pkt::Special(n as u8), at + 4)),
        _ if n > PKT_MAX => Err(malformed(format!("a pkt-line of {n} bytes"))),
        _ => {
            let data = buf
                .get(at + 4..at + n)
                .ok_or_else(|| malformed(format!("a pkt-line of {n} bytes cut off at {at}")))?;
            Ok((Pkt::Data(data), at + n))
        }
    }
}

/// Every packet in `buf`, to its end.
pub fn pkts(buf: &[u8]) -> Result<Vec<Pkt<'_>>, Problems> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < buf.len() {
        let (p, next) = read_pkt(buf, at)?;
        out.push(p);
        at = next;
    }
    Ok(out)
}

/// A line's text without its newline.
fn text(data: &[u8]) -> Result<&str, Problems> {
    let s = std::str::from_utf8(data).map_err(|_| malformed("a pkt-line is not UTF-8"))?;
    Ok(s.strip_suffix('\n').unwrap_or(s))
}

/// An object id: 40 lower-case hex digits (SHA-1).
pub fn is_oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The id of no object: a ref that is not there.
pub const ZERO: &str = "0000000000000000000000000000000000000000";

/// A ref advertisement: the refs by name, and the server's capabilities.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Advert {
    /// Ref name to object id, in the order advertised.
    pub refs: Vec<(String, String)>,
    pub caps: Vec<String>,
}

impl Advert {
    /// The object id `name` points at.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.refs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, id)| id.as_str())
    }

    /// Whether the server takes capability `cap` (a bare name: `ofs-delta`).
    pub fn has(&self, cap: &str) -> bool {
        self.caps
            .iter()
            .any(|c| c == cap || c.split_once('=').is_some_and(|(k, _)| k == cap))
    }
}

/// Reads the body of `GET info/refs?service=<service>`: its `# service=` line and flush, then
/// the refs, the first with the capabilities after a NUL. A repository with no refs
/// advertises `capabilities^{}` alone.
pub fn parse_advert(body: &[u8], service: &str) -> Result<Advert, Problems> {
    let mut at = 0;
    let (first, next) = read_pkt(body, at)?;
    if let Pkt::Data(d) = first
        && d.starts_with(b"# service=")
    {
        let got = text(d)?.trim_start_matches("# service=");
        if got != service {
            return Err(malformed(format!(
                "the advertisement is {got}'s, not {service}'s"
            )));
        }
        at = next;
        match read_pkt(body, at)? {
            (Pkt::Flush, n) => at = n,
            _ => return Err(malformed("no flush after the service line")),
        }
    }
    let mut ad = Advert::default();
    let mut first = true;
    loop {
        let (p, next) = read_pkt(body, at)?;
        at = next;
        let d = match p {
            Pkt::Flush => break,
            Pkt::Special(_) => return Err(malformed("a v2 packet in a v1 advertisement")),
            Pkt::Data(d) => d,
        };
        let (line, caps) = match d.iter().position(|b| *b == 0) {
            Some(i) if first => (&d[..i], Some(&d[i + 1..])),
            Some(_) => return Err(malformed("capabilities after the first ref")),
            None => (d, None),
        };
        if let Some(c) = caps {
            ad.caps = text(c)?
                .split(' ')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
        }
        first = false;
        let line = text(line)?;
        let (id, name) = line
            .split_once(' ')
            .ok_or_else(|| malformed(format!("a ref line {line:?}")))?;
        if !is_oid(id) {
            return Err(malformed(format!("a ref's id {id:?}")));
        }
        if name == "capabilities^{}" {
            continue;
        }
        ad.refs.push((name.to_owned(), id.to_owned()));
    }
    if at != body.len() {
        return Err(malformed("bytes after the advertisement"));
    }
    Ok(ad)
}

/// The capabilities of `wanted` the server advertised, in that order, then [`AGENT`]. Those
/// in `required` it must have.
fn ask_caps(ad: &Advert, required: &[&str], optional: &[&str]) -> Result<String, Problems> {
    let mut out = Vec::new();
    for c in required {
        if !ad.has(c) {
            return Err(Problems::one(Problem::error(
                codes::MALFORMED,
                format!("the server does not take {c}"),
            )));
        }
        out.push(*c);
    }
    out.extend(optional.iter().filter(|c| ad.has(c)));
    out.push(AGENT);
    Ok(out.join(" "))
}

/// The upload-pack request for `want` (a branch's tip), telling the server we have `have`
/// (`main`'s tip) when there is one: a full pack (never thin) of what `have` does not reach,
/// on side band 64k.
pub fn upload_request(want: &str, have: Option<&str>, ad: &Advert) -> Result<Vec<u8>, Problems> {
    for id in std::iter::once(want).chain(have) {
        if !is_oid(id) {
            return Err(malformed(format!("an object id {id:?}")));
        }
    }
    let caps = ask_caps(ad, &["side-band-64k"], &["ofs-delta", "no-progress"])?;
    let mut out = pkt(format!("want {want} {caps}\n").as_bytes())?;
    out.extend_from_slice(FLUSH);
    if let Some(h) = have {
        out.extend(pkt(format!("have {h}\n").as_bytes())?);
    }
    out.extend(pkt(b"done\n")?);
    Ok(out)
}

/// What came on a side band: channel 1's bytes, channel 2's progress, channel 3's error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sideband {
    pub data: Vec<u8>,
    pub progress: Vec<String>,
    pub error: Option<String>,
}

/// Takes the side band of `pkts` apart, its data capped at `max` bytes.
pub fn demux(pkts: &[Pkt<'_>], max: usize) -> Result<Sideband, Problems> {
    let mut out = Sideband::default();
    for p in pkts {
        let d = match p {
            Pkt::Flush => continue,
            Pkt::Special(_) => return Err(malformed("a v2 packet on a v1 side band")),
            Pkt::Data(d) => d,
        };
        let (band, rest) = d
            .split_first()
            .ok_or_else(|| malformed("an empty side band packet"))?;
        match band {
            1 => {
                if out.data.len() + rest.len() > max {
                    return Err(Problems::one(Problem::error(
                        codes::TOO_LARGE,
                        format!("the pack is over {max} bytes"),
                    )));
                }
                out.data.extend_from_slice(rest);
            }
            2 => out
                .progress
                .push(String::from_utf8_lossy(rest).trim_end().to_owned()),
            3 => out.error = Some(String::from_utf8_lossy(rest).trim_end().to_owned()),
            b => return Err(malformed(format!("side band {b}"))),
        }
    }
    Ok(out)
}

/// The pack in upload-pack's answer to [`upload_request`]: its `ACK`/`NAK` lines, then the
/// side band; refused when the server sent an error, no pack, or one over [`PACK_MAX`].
pub fn upload_pack(body: &[u8]) -> Result<Vec<u8>, Problems> {
    upload_pack_with(body, PACK_MAX)
}

/// [`upload_pack`] with the cap given, so a test can use a small one.
pub fn upload_pack_with(body: &[u8], max: usize) -> Result<Vec<u8>, Problems> {
    let all = pkts(body)?;
    let mut i = 0;
    while let Some(Pkt::Data(d)) = all.get(i) {
        if d.starts_with(b"ACK ") || d.starts_with(b"NAK") {
            i += 1;
        } else {
            break;
        }
    }
    if let Some(Pkt::Data(d)) = all.get(i)
        && d.starts_with(b"ERR ")
    {
        return Err(malformed(format!("upload-pack: {}", text(d)?)));
    }
    let sb = demux(&all[i..], max)?;
    if let Some(e) = sb.error {
        return Err(malformed(format!("upload-pack: {e}")));
    }
    if !sb.data.starts_with(b"PACK") {
        return Err(malformed("upload-pack sent no pack"));
    }
    Ok(sb.data)
}

/// The receive-pack request moving `refname` from `old` to `new` with `pack`: the server
/// refuses it unless the ref is still `old`. Report-status asked for, on side band 64k and
/// quiet when the server takes them.
pub fn receive_request(
    old: &str,
    new: &str,
    refname: &str,
    ad: &Advert,
    pack: &[u8],
) -> Result<Vec<u8>, Problems> {
    for id in [old, new] {
        if !is_oid(id) {
            return Err(malformed(format!("an object id {id:?}")));
        }
    }
    if pack.len() > PACK_MAX {
        return Err(Problems::one(Problem::error(
            codes::TOO_LARGE,
            format!("the pack is over {PACK_MAX} bytes"),
        )));
    }
    let caps = ask_caps(ad, &["report-status"], &["side-band-64k", "quiet"])?;
    let mut out = pkt(format!("{old} {new} {refname}\0{caps}\n").as_bytes())?;
    out.extend_from_slice(FLUSH);
    out.extend_from_slice(pack);
    Ok(out)
}

/// What receive-pack reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// `unpack ok`, or why not.
    pub unpack: Option<String>,
    /// Each ref: none when it moved, else why not (`ng <ref> <why>`).
    pub refs: HashMap<String, Option<String>>,
    /// What the server said on side band 2 and 3.
    pub said: Vec<String>,
}

impl Report {
    /// Whether the pack was taken and `refname` moved.
    pub fn moved(&self, refname: &str) -> bool {
        self.unpack.is_none() && matches!(self.refs.get(refname), Some(None))
    }
}

/// Reads receive-pack's report-status, on a side band when `sideband` (as asked).
pub fn receive_report(body: &[u8], sideband: bool) -> Result<Report, Problems> {
    let all = pkts(body)?;
    let mut said = Vec::new();
    let inner;
    let lines: Vec<Pkt<'_>> = if sideband {
        let sb = demux(&all, PKT_MAX * 64)?;
        said = sb.progress;
        said.extend(sb.error);
        inner = sb.data;
        pkts(&inner)?
    } else {
        all
    };
    let mut r = Report {
        said,
        ..Report::default()
    };
    let mut seen_unpack = false;
    for p in lines {
        let Pkt::Data(d) = p else { continue };
        let line = text(d)?;
        if let Some(rest) = line.strip_prefix("unpack ") {
            seen_unpack = true;
            r.unpack = (rest != "ok").then(|| rest.to_owned());
        } else if let Some(name) = line.strip_prefix("ok ") {
            r.refs.insert(name.to_owned(), None);
        } else if let Some(rest) = line.strip_prefix("ng ") {
            let (name, why) = rest.split_once(' ').unwrap_or((rest, ""));
            r.refs.insert(name.to_owned(), Some(why.to_owned()));
        } else {
            return Err(malformed(format!("a report-status line {line:?}")));
        }
    }
    if !seen_unpack {
        return Err(malformed("no unpack status in the report"));
    }
    Ok(r)
}

/// Whether `new` descends from `old` (or is it), by the commits in `pack`: an upload-pack's
/// answer to a want of `new` and a have of `old`, which leaves out what `old` reaches.
pub fn forward(pack: &[u8], old: &str, new: &str) -> Result<bool, Problems> {
    if old == new {
        return Ok(true);
    }
    let c = pack::commit_parents(pack)?;
    Ok(pack::walk(old, new, &c.parents, true) == pack::Walk::Forward)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pkt_line_is_its_length_in_hex_then_its_bytes() {
        assert_eq!(pkt(b"done\n").unwrap(), b"0009done\n");
        assert_eq!(read_pkt(b"0000", 0).unwrap(), (Pkt::Flush, 4));
        assert!(read_pkt(b"0009don", 0).is_err());
        assert!(read_pkt(b"zzzz", 0).is_err());
        assert!(pkt(&vec![b'x'; PKT_MAX]).is_err());
    }

    #[test]
    fn side_band_data_is_capped() {
        let a = pkt(b"\x01PACKxxxx").unwrap();
        let all = pkts(&a).unwrap();
        assert_eq!(demux(&all, 8).unwrap().data, b"PACKxxxx");
        assert_eq!(demux(&all, 7).unwrap_err().codes(), ["git.too_large"]);
    }
}
