//! What a picture's header says about it: its size in pixels and whether it carries a GPS
//! location ([`facts`]). Read from the first bytes of a JPEG, PNG or WebP file; the host reads
//! them (the first [`HEAD`] bytes are enough for the files a site holds) and hands the facts to
//! the template in [`crate::Repo::images`], since the template never sees a file's bytes.

use serde::{Deserialize, Serialize};

/// How many bytes of a file the host reads for [`facts`]: 64 KiB. The size and the EXIF block
/// of a camera's JPEG sit well inside it.
pub const HEAD: usize = 64 * 1024;

/// The facts of one picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageFacts {
    /// Its width in pixels, as stored (before any EXIF rotation).
    pub width: u32,
    /// Its height in pixels, as stored.
    pub height: u32,
    /// Whether its EXIF holds a GPS block (tag `0x8825`): where the picture was taken.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gps: bool,
}

/// Whether `path` names a picture [`facts`] reads, by its extension: `.jpg`, `.jpeg`, `.png`,
/// `.webp`, in any case.
pub fn is_picture(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".webp"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// The facts of a JPEG, PNG or WebP from its first bytes, or none when they do not say (another
/// format, a cut-off header, a size of zero).
pub fn facts(bytes: &[u8]) -> Option<ImageFacts> {
    let f = if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg(bytes)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        webp(bytes)
    } else {
        None
    }?;
    (f.width > 0 && f.height > 0).then_some(f)
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        0,
    ]))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A JPEG: its segments up to the first frame header (SOF0 to SOF15 but DHT, JPG and DAC), and
/// any `Exif` APP1 on the way.
fn jpeg(b: &[u8]) -> Option<ImageFacts> {
    let mut at = 2;
    let mut gps = false;
    loop {
        // Fill bytes (0xFF) may come before a marker.
        while b.get(at) == Some(&0xFF) && b.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        if *b.get(at)? != 0xFF {
            return None;
        }
        let marker = *b.get(at + 1)?;
        at += 2;
        // Markers without a length.
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        let len = usize::from(be16(b, at)?);
        if len < 2 {
            return None;
        }
        let body = at + 2;
        let is_sof = (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker);
        if is_sof {
            let height = u32::from(be16(b, body + 1)?);
            let width = u32::from(be16(b, body + 3)?);
            return Some(ImageFacts { width, height, gps });
        }
        if marker == 0xE1 {
            let seg = b.get(body..(at + len).min(b.len()))?;
            if let Some(tiff) = seg.strip_prefix(b"Exif\0\0") {
                gps |= exif_has_gps(tiff);
            }
        }
        at += len;
    }
}

/// Whether a TIFF-structured EXIF block's first directory (IFD0) holds the GPS pointer.
fn exif_has_gps(tiff: &[u8]) -> bool {
    let little = match tiff.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return false,
    };
    let u16_at = |at| {
        if little {
            le16(tiff, at)
        } else {
            be16(tiff, at)
        }
    };
    let u32_at = |at| {
        if little {
            le32(tiff, at)
        } else {
            be32(tiff, at)
        }
    };
    let walk = || -> Option<bool> {
        let ifd = usize::try_from(u32_at(4)?).ok()?;
        let count = usize::from(u16_at(ifd)?);
        Some((0..count).any(|i| u16_at(ifd + 2 + i * 12) == Some(0x8825)))
    };
    walk().unwrap_or(false)
}

/// A PNG: `IHDR`'s size, and an `eXIf` chunk's GPS pointer if one comes before the data.
fn png(b: &[u8]) -> Option<ImageFacts> {
    let mut at = 8;
    let mut f: Option<ImageFacts> = None;
    while let (Some(len), Some(kind)) = (be32(b, at), b.get(at + 4..at + 8)) {
        let len = usize::try_from(len).ok()?;
        let body = at + 8;
        match kind {
            b"IHDR" => {
                f = Some(ImageFacts {
                    width: be32(b, body)?,
                    height: be32(b, body + 4)?,
                    gps: false,
                });
            }
            b"eXIf" => {
                if let (Some(f), Some(tiff)) = (f.as_mut(), b.get(body..body + len)) {
                    f.gps |= exif_has_gps(tiff);
                }
            }
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        at = body.checked_add(len)?.checked_add(4)?;
    }
    f
}

/// A WebP: the size from `VP8 `, `VP8L` or `VP8X`, and an `EXIF` chunk's GPS pointer.
fn webp(b: &[u8]) -> Option<ImageFacts> {
    let mut at = 12;
    let mut f: Option<ImageFacts> = None;
    while let (Some(kind), Some(len)) = (b.get(at..at + 4), le32(b, at + 4)) {
        let len = usize::try_from(len).ok()?;
        let body = at + 8;
        match kind {
            b"VP8X" => {
                f = Some(ImageFacts {
                    width: le24(b, body + 4)? + 1,
                    height: le24(b, body + 7)? + 1,
                    gps: false,
                });
            }
            b"VP8 " if f.is_none() => {
                // A key frame: 3 bytes of frame tag, the start code, then 14-bit sizes.
                if b.get(body + 3..body + 6)? != [0x9D, 0x01, 0x2A] {
                    return None;
                }
                f = Some(ImageFacts {
                    width: u32::from(le16(b, body + 6)? & 0x3FFF),
                    height: u32::from(le16(b, body + 8)? & 0x3FFF),
                    gps: false,
                });
            }
            b"VP8L" if f.is_none() => {
                if *b.get(body)? != 0x2F {
                    return None;
                }
                let bits = le32(b, body + 1)?;
                f = Some(ImageFacts {
                    width: (bits & 0x3FFF) + 1,
                    height: ((bits >> 14) & 0x3FFF) + 1,
                    gps: false,
                });
            }
            b"EXIF" => {
                if let (Some(f), Some(seg)) = (f.as_mut(), b.get(body..body + len)) {
                    // Some writers keep JPEG's `Exif\0\0` before the TIFF header.
                    let tiff = seg.strip_prefix(b"Exif\0\0").unwrap_or(seg);
                    f.gps |= exif_has_gps(tiff);
                }
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        at = body.checked_add(len)?.checked_add(len % 2)?;
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A TIFF block, little- or big-endian, whose IFD0 holds one entry with `tag`.
    fn tiff(little: bool, tag: u16) -> Vec<u8> {
        let w16 = |v: u16| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let w32 = |v: u32| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let mut t = Vec::new();
        t.extend_from_slice(if little { b"II" } else { b"MM" });
        t.extend_from_slice(&w16(42));
        t.extend_from_slice(&w32(8));
        t.extend_from_slice(&w16(1));
        t.extend_from_slice(&w16(tag));
        t.extend_from_slice(&w16(4)); // LONG
        t.extend_from_slice(&w32(1));
        t.extend_from_slice(&w32(26));
        t.extend_from_slice(&w32(0)); // no next IFD
        t
    }

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut s = vec![0xFF, marker];
        s.extend_from_slice(&u16::try_from(body.len() + 2).expect("short").to_be_bytes());
        s.extend_from_slice(body);
        s
    }

    fn jpeg_with(exif: Option<Vec<u8>>, sof: u8) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8];
        j.extend(segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        if let Some(t) = exif {
            let mut body = b"Exif\0\0".to_vec();
            body.extend(t);
            j.extend(segment(0xE1, &body));
        }
        j.extend(segment(0xDB, &[0; 65]));
        // Precision 8, height 300, width 400, 3 components.
        j.extend(segment(
            sof,
            &[
                8, 0x01, 0x2C, 0x01, 0x90, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1,
            ],
        ));
        j.extend(segment(0xDA, &[0; 10]));
        j
    }

    #[test]
    fn a_jpeg_gives_its_size_and_its_gps() {
        let plain = facts(&jpeg_with(None, 0xC0)).expect("facts");
        assert_eq!(
            plain,
            ImageFacts {
                width: 400,
                height: 300,
                gps: false
            }
        );
        // Progressive, with EXIF but no GPS (an orientation tag), then with GPS, both orders.
        let progressive = facts(&jpeg_with(Some(tiff(true, 0x0112)), 0xC2)).expect("facts");
        assert_eq!((progressive.width, progressive.gps), (400, false));
        for little in [true, false] {
            let f = facts(&jpeg_with(Some(tiff(little, 0x8825)), 0xC0)).expect("facts");
            assert!(f.gps, "{little}");
            assert_eq!((f.width, f.height), (400, 300));
        }
        // Cut off before the frame header: nothing.
        let cut = jpeg_with(None, 0xC0);
        assert_eq!(facts(&cut[..30]), None);
        // A Huffman table (0xC4) is not a frame header.
        let mut huff = vec![0xFF, 0xD8];
        huff.extend(segment(0xC4, &[0; 20]));
        huff.extend(jpeg_with(None, 0xC1).split_off(2));
        assert_eq!(facts(&huff).map(|f| f.width), Some(400));
    }

    fn chunk(kind: &[u8], body: &[u8]) -> Vec<u8> {
        let mut c = u32::try_from(body.len())
            .expect("short")
            .to_be_bytes()
            .to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(body);
        c.extend_from_slice(&[0; 4]); // CRC, not checked
        c
    }

    #[test]
    fn a_png_gives_its_size_and_its_gps() {
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = 640u32.to_be_bytes().to_vec();
        ihdr.extend(480u32.to_be_bytes());
        ihdr.extend([8, 6, 0, 0, 0]);
        p.extend(chunk(b"IHDR", &ihdr));
        let plain = p.clone();
        p.extend(chunk(b"eXIf", &tiff(false, 0x8825)));
        p.extend(chunk(b"IDAT", &[0; 8]));
        assert_eq!(
            facts(&plain),
            Some(ImageFacts {
                width: 640,
                height: 480,
                gps: false
            })
        );
        assert_eq!(facts(&p).map(|f| f.gps), Some(true));
        assert_eq!(facts(&p[..20]), None);
    }

    fn riff(chunks: &[(&[u8], Vec<u8>)]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        for (kind, data) in chunks {
            body.extend_from_slice(kind);
            body.extend(u32::try_from(data.len()).expect("short").to_le_bytes());
            body.extend(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut r = b"RIFF".to_vec();
        r.extend(u32::try_from(body.len()).expect("short").to_le_bytes());
        r.extend(body);
        r
    }

    #[test]
    fn a_webp_gives_its_size_and_its_gps() {
        // Lossy: frame tag, start code, 14-bit width and height.
        let mut vp8 = vec![0, 0, 0, 0x9D, 0x01, 0x2A];
        vp8.extend(320u16.to_le_bytes());
        vp8.extend(200u16.to_le_bytes());
        assert_eq!(
            facts(&riff(&[(b"VP8 ", vp8)])),
            Some(ImageFacts {
                width: 320,
                height: 200,
                gps: false
            })
        );
        // Lossless: signature, then width-1 and height-1 in 14 bits each.
        let bits: u32 = (99) | (49 << 14);
        let mut vp8l = vec![0x2F];
        vp8l.extend(bits.to_le_bytes());
        assert_eq!(
            facts(&riff(&[(b"VP8L", vp8l)])).map(|f| (f.width, f.height)),
            Some((100, 50))
        );
        // Extended: 24-bit width-1 and height-1, with an EXIF chunk (odd length, padded).
        let mut vp8x = vec![0x08, 0, 0, 0];
        vp8x.extend(&1999u32.to_le_bytes()[..3]);
        vp8x.extend(&999u32.to_le_bytes()[..3]);
        let mut exif = tiff(true, 0x8825);
        exif.push(0);
        let f = facts(&riff(&[(b"VP8X", vp8x.clone()), (b"EXIF", exif)])).expect("facts");
        assert_eq!((f.width, f.height, f.gps), (2000, 1000, true));
        let quiet = facts(&riff(&[(b"VP8X", vp8x), (b"EXIF", tiff(true, 0x0112))]));
        assert_eq!(quiet.map(|f| f.gps), Some(false));
    }

    #[test]
    fn other_bytes_give_nothing() {
        assert_eq!(facts(b""), None);
        assert_eq!(facts(b"GIF89a\x01\x00\x01\x00"), None);
        assert_eq!(facts(&[0xFF, 0xD8, 0xFF]), None);
        assert!(is_picture("a/b.JPG") && is_picture("x.webp") && !is_picture("x.svg"));
    }
}
