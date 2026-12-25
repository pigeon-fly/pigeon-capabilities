//! What the App Store asks of an icon, read from the PNG's chunks; no pixel is decoded.

use pigeon_kit::problem::Problems;

use crate::codes;

/// The side of the one icon file Xcode makes every size from.
pub const SIDE: u32 = 1024;
/// The largest icon taken: it travels in JSON, twice, to the Mac that builds the app.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// What is wrong with an icon: it must be a whole PNG, 1024x1024, without transparency (App
/// Store Connect refuses an icon with an alpha channel, even a fully opaque one).
pub fn check_icon(png: &[u8]) -> Problems {
    let mut problems = Problems::new();
    if png.len() > MAX_BYTES {
        problems.error(
            codes::ICON,
            format!(
                "the icon is {} bytes; at most {MAX_BYTES} are taken",
                png.len()
            ),
        );
        return problems;
    }
    let Some(header) = read(png) else {
        problems.error(codes::ICON, "the icon is not a whole PNG file");
        return problems;
    };
    if (header.width, header.height) != (SIDE, SIDE) {
        problems.error(
            codes::ICON,
            format!(
                "the icon is {}x{}, not {SIDE}x{SIDE}",
                header.width, header.height
            ),
        );
    }
    if header.alpha {
        problems.error(
            codes::ICON,
            "the icon has transparency; save it without an alpha channel",
        );
    }
    problems
}

struct Header {
    width: u32,
    height: u32,
    alpha: bool,
}

/// The header of a PNG whose chunks run whole from IHDR to IEND, with image data between.
fn read(png: &[u8]) -> Option<Header> {
    let mut rest = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (kind, ihdr) = chunk(&mut rest)?;
    if kind != b"IHDR" || ihdr.len() != 13 {
        return None;
    }
    let (width, height, colour) = (be32(ihdr, 0)?, be32(ihdr, 4)?, ihdr[9]);
    // Grey, RGB and palette; then grey and RGB with alpha.
    let mut alpha = match colour {
        0 | 2 | 3 => false,
        4 | 6 => true,
        _ => return None,
    };
    let mut data = false;
    loop {
        match chunk(&mut rest)?.0 {
            b"IEND" => break,
            b"IDAT" => data = true,
            b"tRNS" => alpha = true,
            _ => {}
        }
    }
    data.then_some(Header {
        width,
        height,
        alpha,
    })
}

/// The next chunk's type and body; `rest` moves past it and its checksum.
fn chunk<'a>(rest: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let len = usize::try_from(be32(rest, 0)?).ok()?;
    let kind = rest.get(4..8)?;
    let end = len.checked_add(8)?;
    let body = rest.get(8..end)?;
    *rest = rest.get(end.checked_add(4)?..)?;
    Some((kind, body))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
