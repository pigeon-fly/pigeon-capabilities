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
    if at(4, 8) == Some(b"ftyp") {
        if at(8, 12) == Some(b"qt  ") {
            return m("video/quicktime", Kind::Video);
        }
        if at(8, 12).is_some() {
            return m("video/mp4", Kind::Video);
        }
    }
    if head.starts_with(b"OggS") {
        return m("audio/ogg", Kind::Audio);
    }
    if head.starts_with(b"fLaC") {
        return m("audio/flac", Kind::Audio);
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

    #[test]
    fn normalises_names() {
        assert_eq!(
            normalise("Photos\\Copy of  Trip (2).JPEG"),
            ("trip.jpg".into(), "photos/trip.jpg".into())
        );
        assert_eq!(normalise("a/Notes - Copy.htm").0, "notes.html");
    }
}
