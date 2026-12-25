//! The icon: App Store Connect takes a 1024x1024 PNG without transparency, and refuses the
//! whole upload otherwise, after the Mac's time is spent. So it is checked first, here.

use pigeon_kit::{Problem, Problems};

use crate::codes;

/// The side an icon has, in pixels.
pub const SIDE: u32 = 1024;
/// The most bytes an icon may have.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

const MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Checks an icon's bytes: a PNG of [`SIDE`] by [`SIDE`], of a kind without alpha, with no
/// transparency chunk, whole to its end.
pub fn check(bytes: &[u8]) -> Result<(), Problems> {
    let bad = |why: &str| {
        Err(Problems::one(
            Problem::error(codes::ICON, why).at_path("icon"),
        ))
    };
    if bytes.len() > MAX_BYTES {
        return bad("the icon is over 4 MiB");
    }
    let Some(mut rest) = bytes.strip_prefix(MAGIC) else {
        return bad("the icon is not a PNG");
    };
    let mut first = true;
    let mut pixels = false;
    loop {
        // A chunk: its length, its kind, its bytes, its checksum.
        let Some((head, after)) = rest.split_at_checked(8) else {
            return bad("the icon's PNG is cut short");
        };
        let mut len = [0u8; 4];
        len.copy_from_slice(&head[..4]);
        let len = u32::from_be_bytes(len) as usize;
        let kind = &head[4..];
        let Some((body, after)) = len
            .checked_add(4)
            .and_then(|n| after.split_at_checked(n))
            .map(|(b, a)| (&b[..len], a))
        else {
            return bad("the icon's PNG is cut short");
        };
        if first {
            if kind != b"IHDR" || body.len() != 13 {
                return bad("the icon's PNG has no header");
            }
            let side = SIDE.to_be_bytes();
            if body[..4] != side || body[4..8] != side {
                return bad("the icon is not 1024 by 1024 pixels");
            }
            // 4 and 6 are grey and colour with an alpha channel.
            if !matches!(body[9], 0 | 2 | 3) {
                return bad("the icon has an alpha channel: save it without transparency");
            }
            first = false;
        }
        match kind {
            b"tRNS" => {
                return bad("the icon marks a transparent colour: save it without transparency");
            }
            b"IDAT" => pixels = true,
            b"IEND" if pixels => return Ok(()),
            b"IEND" => return bad("the icon's PNG holds no pixels"),
            _ => {}
        }
        rest = after;
    }
}

/// A PNG that passes [`check`], for tests: the right shape and no real pixels.
#[doc(hidden)]
pub fn sample() -> Vec<u8> {
    build(SIDE, SIDE, 2, &[(b"IDAT", b"x"), (b"IEND", b"")])
}

fn build(w: u32, h: u32, colour: u8, chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let mut head = Vec::new();
    head.extend(w.to_be_bytes());
    head.extend(h.to_be_bytes());
    head.extend([8, colour, 0, 0, 0]);
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(body);
        out.extend([0; 4]);
    };
    chunk(b"IHDR", &head);
    for (k, b) in chunks {
        chunk(k, b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn why(b: &[u8]) -> String {
        let p = check(b).expect_err("refused");
        assert_eq!(p.codes(), ["apps.icon"]);
        p.to_string()
    }

    #[test]
    fn a_whole_opaque_png_of_the_size_passes() {
        check(&sample()).expect("passes");
    }

    #[test]
    fn anything_else_is_refused_with_its_reason() {
        let end: &[(&[u8; 4], &[u8])] = &[(b"IDAT", b"x"), (b"IEND", b"")];
        assert!(why(b"GIF89a").contains("not a PNG"));
        assert!(why(&build(512, 512, 2, end)).contains("1024"));
        assert!(why(&build(SIDE, SIDE, 6, end)).contains("alpha"));
        assert!(why(&build(SIDE, SIDE, 3, &[(b"tRNS", b"\0")])).contains("transparent"));
        assert!(why(&build(SIDE, SIDE, 2, &[(b"IEND", b"")])).contains("no pixels"));
        let whole = sample();
        assert!(why(&whole[..whole.len() - 9]).contains("cut short"));
        let mut long = MAGIC.to_vec();
        long.extend([0xff; 8]);
        assert!(why(&long).contains("cut short"));
    }
}
