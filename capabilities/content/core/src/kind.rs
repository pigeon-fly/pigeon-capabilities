//! What content is, by its bytes (never its name), and a path's normalised form.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// The bytes a sniffer looks at.
pub const SNIFF_BYTES: usize = 512;

/// A broad kind of content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Document,
    Image,
    Video,
    Audio,
    Archive,
    Email,
    Text,
    Other,
}

/// What is known of one file's bytes once read whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metrics {
    pub size: u64,
    /// 64 lowercase hex.
    pub sha256: String,
    /// 64 lowercase hex, when the host computed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blake3: Option<String>,
    /// The SimHash of a text ([`crate::simhash()`]), 16 lowercase hex, when the host computed
    /// one: a hint, never decisive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simhash: Option<String>,
    /// The sniffed media type; `application/octet-stream` when unknown.
    #[serde(default = "octet")]
    pub mime: String,
    #[serde(default = "other")]
    pub kind: Kind,
}

fn octet() -> String {
    "application/octet-stream".into()
}

fn other() -> Kind {
    Kind::Other
}

/// Whether `head` starts a ZIP archive (a local header, or an empty archive's end record).
pub fn is_zip(head: &[u8]) -> bool {
    head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06")
}

/// The media type and kind of content starting with `head`, by magic bytes, then a UTF-8 text
/// check. Never by name.
pub fn sniff(head: &[u8]) -> (String, Kind) {
    let m = |mime: &str, kind: Kind| (mime.to_string(), kind);
    let at = |from: usize, to: usize| head.get(from..to);
    if head.starts_with(b"%PDF-") {
        return m("application/pdf", Kind::Document);
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return m("image/png", Kind::Image);
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return m("image/jpeg", Kind::Image);
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return m("image/gif", Kind::Image);
    }
    if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        return m("image/tiff", Kind::Image);
    }
    if at(0, 4) == Some(b"RIFF") {
        match at(8, 12) {
            Some(b"WEBP") => return m("image/webp", Kind::Image),
            Some(b"WAVE") => return m("audio/wav", Kind::Audio),
            Some(b"AVI ") => return m("video/x-msvideo", Kind::Video),
            _ => {}
        }
    }
    if is_zip(head) {
        return m("application/zip", Kind::Archive);
    }
    if head.starts_with(&[0x1F, 0x8B]) {
        return m("application/gzip", Kind::Archive);
    }
    if at(257, 262) == Some(b"ustar") {
        return m("application/x-tar", Kind::Archive);
    }
    if head.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return m("application/x-7z-compressed", Kind::Archive);
    }
    if head.starts_with(b"Rar!\x1a\x07") {
        return m("application/vnd.rar", Kind::Archive);
    }
    if at(4, 8) == Some(b"ftyp") && head.len() >= 12 {
        let (mime, kind) = sniff_ftyp(head);
        return m(mime, kind);
    }
    if is_old_quicktime(head) {
        return m("video/quicktime", Kind::Video);
    }
    if let Some((mime, kind)) = sniff_media(head) {
        return m(mime, kind);
    }
    if head.starts_with(b"OggS") {
        if contains(head, b"\x80theora") {
            return m("video/ogg", Kind::Video);
        }
        return m("audio/ogg", Kind::Audio);
    }
    if head.starts_with(b"fLaC") {
        return m("audio/flac", Kind::Audio);
    }
    // A UTF-16 text's byte order mark, before MPEG audio: `FF FE` would read as a frame of
    // Layer I, which nobody keeps.
    if head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) {
        return m("text/plain", Kind::Text);
    }
    // AAC's ADTS frames have MPEG audio's sync word and layer 0, which MPEG audio never has.
    if head.len() >= 2 && head[0] == 0xFF && head[1] & 0xF6 == 0xF0 {
        return m("audio/aac", Kind::Audio);
    }
    if head.starts_with(b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0) {
        return m("audio/mpeg", Kind::Audio);
    }
    if head.is_empty() || head.contains(&0) {
        return m("application/octet-stream", Kind::Other);
    }
    let text_ok = match std::str::from_utf8(head) {
        Ok(_) => true,
        // A multi-byte character cut by the end of the sample is still text.
        Err(e) => e.error_len().is_none(),
    };
    if !text_ok {
        return m("application/octet-stream", Kind::Other);
    }
    let lower: Vec<u8> = head
        .iter()
        .take(16)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    if [
        &b"from:"[..],
        b"received:",
        b"return-path:",
        b"delivered-to:",
    ]
    .iter()
    .any(|p| lower.starts_with(p))
    {
        return m("message/rfc822", Kind::Email);
    }
    m("text/plain", Kind::Text)
}

fn contains(head: &[u8], what: &[u8]) -> bool {
    head.windows(what.len()).any(|w| w == what)
}

/// An ISO base media file (`ftyp` at 4) by its brands: HEIC and AVIF pictures, MPEG-4 audio and
/// Canon's CR3 have the same box as a video. The major brand decides; a general one (`mif1`,
/// `msf1`) leaves it to the compatible brands. An audio-only file under a video's brand
/// (`isom`, `mp42`) reads as `video/mp4`: only its tracks tell, and they are not in `head`.
fn sniff_ftyp(head: &[u8]) -> (&'static str, Kind) {
    let major = &head[8..12];
    let heic = |b: &[u8]| matches!(b, b"heic" | b"heix" | b"heim" | b"heis");
    let heic_sequence = |b: &[u8]| matches!(b, b"hevc" | b"hevx" | b"hevm" | b"hevs");
    let avif = |b: &[u8]| matches!(b, b"avif" | b"avis");
    match major {
        b if heic(b) => ("image/heic", Kind::Image),
        b if heic_sequence(b) => ("image/heic-sequence", Kind::Image),
        b if avif(b) => ("image/avif", Kind::Image),
        b"mif1" | b"msf1" => {
            let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let brands = head.get(16..size.min(head.len())).unwrap_or_default();
            if brands.chunks_exact(4).any(avif) {
                ("image/avif", Kind::Image)
            } else if brands.chunks_exact(4).any(heic) {
                ("image/heic", Kind::Image)
            } else {
                ("image/heif", Kind::Image)
            }
        }
        b"crx " => ("image/x-canon-cr3", Kind::Image),
        b"M4A " | b"M4B " | b"M4P " | b"F4A " | b"F4B " => ("audio/mp4", Kind::Audio),
        b"qt  " => ("video/quicktime", Kind::Video),
        [b'3', b'g', b'2', _] => ("video/3gpp2", Kind::Video),
        [b'3', b'g', ..] => ("video/3gpp", Kind::Video),
        _ => ("video/mp4", Kind::Video),
    }
}

/// A QuickTime file from before `ftyp`: a box of another type first. Its size's four bytes are
/// never all printable, so a text such as `The free…` is not one.
fn is_old_quicktime(head: &[u8]) -> bool {
    matches!(
        head.get(4..8),
        Some(b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot")
    ) && !head[..4].iter().all(|b| (0x20..0x7F).contains(b))
}

/// The other media containers, each by its own signature. ASF is `video/x-ms-asf` whether it
/// is a WMV or a WMA: its streams tell, and may start after `head`.
fn sniff_media(head: &[u8]) -> Option<(&'static str, Kind)> {
    let at = |from: usize, to: usize| head.get(from..to);
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        // EBML: the document type is in its first element.
        return Some(if contains(&head[..head.len().min(64)], b"webm") {
            ("video/webm", Kind::Video)
        } else {
            ("video/x-matroska", Kind::Video)
        });
    }
    if head.starts_with(&[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) {
        return Some(("video/x-ms-asf", Kind::Video));
    }
    if head.starts_with(b"FLV\x01") {
        return Some(("video/x-flv", Kind::Video));
    }
    if head.starts_with(&[0, 0, 1, 0xBA]) || head.starts_with(&[0, 0, 1, 0xB3]) {
        return Some(("video/mpeg", Kind::Video));
    }
    // A transport stream's sync byte every 188 bytes; a camera's (M2TS) has four bytes more
    // before each packet.
    let synced =
        |from: usize, step: usize| (0..3).all(|i| head.get(from + i * step) == Some(&0x47));
    if synced(0, 188) || synced(4, 192) {
        return Some(("video/mp2t", Kind::Video));
    }
    if at(0, 4) == Some(b"FORM") && matches!(at(8, 12), Some(b"AIFF" | b"AIFC")) {
        return Some(("audio/aiff", Kind::Audio));
    }
    if head.starts_with(b"caff\0") {
        return Some(("audio/x-caf", Kind::Audio));
    }
    if head.starts_with(b"#!AMR") {
        return Some(("audio/amr", Kind::Audio));
    }
    None
}

/// A path's normalised file name and normalised path: NFC, lowercase, `\` to `/`, whitespace
/// collapsed, copy markers removed (`copy of `, ` - copy`, ` (2)`), extension aliases folded
/// (`jpeg` to `jpg`, `htm` to `html`, `tiff` to `tif`).
pub fn normalise(path: &str) -> (String, String) {
    let flat: String = path
        .nfc()
        .collect::<String>()
        .to_lowercase()
        .replace('\\', "/");
    let segments: Vec<String> = flat
        .split('/')
        .map(|s| clean_segment(&s.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect();
    let name = segments.last().cloned().unwrap_or_default();
    (name, segments.join("/"))
}

fn clean_segment(seg: &str) -> String {
    let (mut stem, ext) = match seg.rfind('.') {
        Some(i) if i > 0 => (seg[..i].to_string(), Some(&seg[i + 1..])),
        _ => (seg.to_string(), None),
    };
    loop {
        let before = stem.clone();
        if let Some(rest) = stem.strip_prefix("copy of ") {
            stem = rest.trim().to_string();
        }
        if let Some(rest) = stem.strip_suffix(" - copy") {
            stem = rest.trim().to_string();
        }
        if stem.ends_with(')')
            && let Some(open) = stem.rfind('(')
        {
            let inner = &stem[open + 1..stem.len() - 1];
            if !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()) {
                stem = stem[..open].trim().to_string();
            }
        }
        if stem == before {
            break;
        }
    }
    match ext {
        Some(e) => {
            let e = match e {
                "jpeg" => "jpg",
                "htm" => "html",
                "tiff" => "tif",
                other => other,
            };
            format!("{stem}.{e}")
        }
        None => stem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_by_bytes() {
        assert_eq!(sniff(b"%PDF-1.7").1, Kind::Document);
        assert_eq!(sniff(b"PK\x03\x04rest").0, "application/zip");
        assert_eq!(sniff(b"From: someone").1, Kind::Email);
        assert_eq!(sniff(b"hello").1, Kind::Text);
        assert_eq!(sniff(b"\0\x01").1, Kind::Other);
        assert_eq!(sniff(b"").1, Kind::Other);
    }

    /// An `ftyp` box: its size, major brand, minor version and compatible brands.
    fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
        let mut b = ((16 + 4 * compatible.len()) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(b"ftyp");
        b.extend_from_slice(major);
        b.extend_from_slice(&[0; 4]);
        for c in compatible {
            b.extend_from_slice(*c);
        }
        b.extend_from_slice(b"\0\0\0\x08meta");
        b
    }

    #[test]
    fn an_iso_media_file_is_what_its_brands_say() {
        for (major, compatible, mime, kind) in [
            (b"heic", &[b"mif1", b"heic"][..], "image/heic", Kind::Image),
            (b"mif1", &[b"mif1", b"heic"], "image/heic", Kind::Image),
            (b"mif1", &[b"mif1", b"avif"], "image/avif", Kind::Image),
            (b"mif1", &[b"mif1"], "image/heif", Kind::Image),
            (b"msf1", &[], "image/heif", Kind::Image),
            (b"hevc", &[b"msf1"], "image/heic-sequence", Kind::Image),
            (b"avif", &[b"mif1"], "image/avif", Kind::Image),
            (b"crx ", &[b"isom"], "image/x-canon-cr3", Kind::Image),
            (b"M4A ", &[b"isom", b"mp42"], "audio/mp4", Kind::Audio),
            (b"M4B ", &[b"isom"], "audio/mp4", Kind::Audio),
            (b"qt  ", &[b"qt  "], "video/quicktime", Kind::Video),
            (b"3gp5", &[b"isom"], "video/3gpp", Kind::Video),
            (b"3g2a", &[b"isom"], "video/3gpp2", Kind::Video),
            (b"isom", &[b"avc1"], "video/mp4", Kind::Video),
            (b"mp42", &[b"isom"], "video/mp4", Kind::Video),
            (b"M4V ", &[b"isom"], "video/mp4", Kind::Video),
        ] {
            let bytes = ftyp(major, compatible);
            assert_eq!(sniff(&bytes), (mime.to_string(), kind), "{major:?}");
        }
        // Cut short, or a size that is not true: never a panic.
        let whole = ftyp(b"mif1", &[b"mif1", b"heic"]);
        for n in 0..whole.len() {
            sniff(&whole[..n]);
        }
        for size in [0u32, 1, 15, 17, u32::MAX] {
            let mut b = whole.clone();
            b[..4].copy_from_slice(&size.to_be_bytes());
            assert_eq!(sniff(&b).1, Kind::Image);
        }
    }

    #[test]
    fn other_media_by_their_signatures() {
        let mut ts = vec![0u8; SNIFF_BYTES];
        let mut m2ts = ts.clone();
        for i in 0..3 {
            ts[i * 188] = 0x47;
            m2ts[4 + i * 192] = 0x47;
        }
        for (head, mime, kind) in [
            (&b"RIFF\0\0\0\0AVI LIST"[..], "video/x-msvideo", Kind::Video),
            (
                b"\x1A\x45\xDF\xA3\x93\x42\x82\x88matroska",
                "video/x-matroska",
                Kind::Video,
            ),
            (
                b"\x1A\x45\xDF\xA3\x9F\x42\x82\x84webm",
                "video/webm",
                Kind::Video,
            ),
            (
                b"\x30\x26\xB2\x75\x8E\x66\xCF\x11\xA6\xD9",
                "video/x-ms-asf",
                Kind::Video,
            ),
            (b"FLV\x01\x05", "video/x-flv", Kind::Video),
            (b"\0\0\x01\xBA\x44", "video/mpeg", Kind::Video),
            (&ts, "video/mp2t", Kind::Video),
            (&m2ts, "video/mp2t", Kind::Video),
            (b"\0\0\0\x08wide\0\0", "video/quicktime", Kind::Video),
            (b"\0\x01\0\0moov", "video/quicktime", Kind::Video),
            (b"OggS\0\x02\x80theora", "video/ogg", Kind::Video),
            (b"OggS\0\x02OpusHead", "audio/ogg", Kind::Audio),
            (b"FORM\0\0\0\0AIFFCOMM", "audio/aiff", Kind::Audio),
            (b"caff\0\x01\0\0desc", "audio/x-caf", Kind::Audio),
            (b"#!AMR\n", "audio/amr", Kind::Audio),
            (b"\xFF\xF1\x50\x80", "audio/aac", Kind::Audio),
            (b"\xFF\xF9\x50\x80", "audio/aac", Kind::Audio),
            (b"\xFF\xFB\x90\x64", "audio/mpeg", Kind::Audio),
            (b"\xFF\xF3\x40\xC0", "audio/mpeg", Kind::Audio),
            (b"\xFF\xFEh\0i\0", "text/plain", Kind::Text),
            (b"\xFE\xFF\0h\0i", "text/plain", Kind::Text),
        ] {
            assert_eq!(sniff(head), (mime.to_string(), kind), "{mime}");
        }
    }

    #[test]
    fn a_text_is_not_taken_for_media() {
        for text in [
            "The free lunch",
            "the wide sea",
            "FORM letters",
            "caffeine",
            "Good",
        ] {
            assert_eq!(sniff(text.as_bytes()).1, Kind::Text, "{text}");
        }
    }

    #[test]
    fn normalises_names() {
        assert_eq!(
            normalise("Photos\\Copy of  Trip (2).JPEG"),
            ("trip.jpg".into(), "photos/trip.jpg".into())
        );
        assert_eq!(normalise("a/Notes - Copy.htm").0, "notes.html");
    }
}
