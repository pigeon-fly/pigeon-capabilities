//! A video rendition's frame and its pieces. A piece is counted in frames, not in seconds: at
//! 29.97 frames a second no whole number of seconds ends on a frame, and joined pieces would
//! gain or lose one.

use serde::{Deserialize, Serialize};

use crate::probe::{Picture, Rate};
use crate::recipe::VideoRecipe;

/// The most one request from a container may carry to the Worker: 100 MiB.
pub const PIECE_BYTES: u64 = 100 * 1024 * 1024;

/// The frame a video is made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rate: Rate,
    /// Frames between keyframes.
    pub key_frames: u32,
}

/// One piece of a video, encoded alone and then joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub index: u32,
    pub first_frame: u64,
    pub frames: u64,
    /// Where it starts in the source, in microseconds.
    pub start_us: u64,
}

fn narrow(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `n * by / over`, to the nearest even number, at least 2.
fn even(n: u32, by: u32, over: u32) -> u32 {
    let over = u64::from(over.max(1));
    let half = (u64::from(n) * u64::from(by) + over) / (2 * over);
    narrow(half.max(1) * 2)
}

/// `width` by `height` inside the recipe's edges, whichever way it stands, never enlarged, and
/// even (H.264 at 4:2:0 needs it).
fn fit(width: u32, height: u32, r: &VideoRecipe) -> (u32, u32) {
    let (long, short) = (width.max(height), width.min(height));
    let by_long =
        u64::from(long) * u64::from(r.short_edge) >= u64::from(short) * u64::from(r.long_edge);
    let (by, over) = if long <= r.long_edge && short <= r.short_edge {
        (1, 1)
    } else if by_long {
        (r.long_edge, long)
    } else {
        (r.short_edge, short)
    };
    (even(width, by, over), even(height, by, over))
}

/// The rate halved until it is within `max` (60 to 30, 59.94 to 29.97, 50 to 25): every kept
/// frame is then a frame of the source. `max` itself when it is not known, or when halving
/// would leave too few.
fn slow(rate: Option<Rate>, max: u32) -> Rate {
    let whole = Rate { num: max, den: 1 };
    let Some(r) = rate.filter(|r| r.num > 0 && r.den > 0) else {
        return whole;
    };
    let within = |num: u64, den: u64, max: u32| num <= u64::from(max) * den;
    let (num, mut den) = (u64::from(r.num), u64::from(r.den));
    if within(num, den, max) {
        return r;
    }
    while !within(num, den, max) {
        den *= 2;
    }
    let halved = u32::try_from(den).ok().map(|den| Rate { num: r.num, den });
    match halved {
        // Below two thirds of the most, a drop would show.
        Some(h) if num * 3 >= u64::from(max) * 2 * den => h,
        _ => whole,
    }
}

/// The frame `picture` is made in.
pub fn frame(picture: &Picture, r: &VideoRecipe) -> Frame {
    let (w, h) = picture.upright();
    let (width, height) = fit(w, h, r);
    let rate = slow(picture.rate, r.max_fps);
    let den = u64::from(rate.den.max(1));
    let key = (u64::from(rate.num) * u64::from(r.key_every_s) + den / 2) / den;
    Frame {
        width,
        height,
        rate,
        key_frames: narrow(key.max(1)),
    }
}

/// The pieces of a video of `duration_ms` made in `f`. Each starts on a keyframe; the last
/// takes a rest shorter than one keyframe interval with it.
pub fn pieces(duration_ms: u64, f: &Frame, r: &VideoRecipe) -> Vec<Piece> {
    let (num, den) = (u128::from(f.rate.num), u128::from(f.rate.den.max(1)));
    let whole = |n: u128| u64::try_from(n).unwrap_or(u64::MAX);
    let total = whole((u128::from(duration_ms) * num).div_ceil(1000 * den)).max(1);
    let key = u64::from(f.key_frames.max(1));
    let each = key * u64::from(r.piece_keys.max(1));
    let mut out = Vec::new();
    let mut first = 0;
    while first < total {
        let rest = total - first;
        let frames = if rest < each + key { rest } else { each };
        out.push(Piece {
            index: narrow(out.len() as u64),
            first_frame: first,
            frames,
            start_us: whole(u128::from(first) * 1_000_000 * den / num.max(1)),
        });
        first += frames;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::{Make, video};

    fn recipe() -> VideoRecipe {
        match video().make {
            Make::Video(v) => v,
            _ => unreachable!("video() makes a video"),
        }
    }

    fn picture(width: u32, height: u32, rotation: u16, num: u32, den: u32) -> Picture {
        Picture {
            codec: "hevc".into(),
            width,
            height,
            rotation,
            bit_depth: 8,
            hdr: false,
            rate: Some(Rate { num, den }),
            animated: false,
        }
    }

    #[test]
    fn frames_fit_and_are_never_enlarged() {
        for ((w, h, turned), want) in [
            ((3840, 2160, 0), (1920, 1080)),
            ((3840, 2160, 90), (1080, 1920)),
            ((1920, 1080, 0), (1920, 1080)),
            ((640, 480, 0), (640, 480)),
            ((641, 481, 0), (642, 482)),
            ((4000, 3000, 0), (1440, 1080)),
            ((3000, 4000, 0), (1080, 1440)),
            ((5760, 1080, 0), (1920, 360)),
            ((1, 1, 0), (2, 2)),
            ((8000, 2, 0), (1920, 2)),
        ] {
            let f = frame(&picture(w, h, turned, 30, 1), &recipe());
            assert_eq!((f.width, f.height), want, "{w}x{h} turned {turned}");
        }
    }

    #[test]
    fn rates_are_halved_not_resampled() {
        for ((num, den), want, key) in [
            ((30, 1), (30, 1), 60),
            ((60, 1), (60, 2), 60),
            ((60000, 1001), (60000, 2002), 60),
            ((30000, 1001), (30000, 1001), 60),
            ((50, 1), (50, 2), 50),
            ((24000, 1001), (24000, 1001), 48),
            ((240, 1), (240, 8), 60),
            // 35 halved would be 17.5.
            ((35, 1), (30, 1), 60),
            ((1, 2), (1, 2), 1),
        ] {
            let f = frame(&picture(1920, 1080, 0, num, den), &recipe());
            assert_eq!((f.rate.num, f.rate.den), want, "{num}/{den}");
            assert_eq!(f.key_frames, key, "{num}/{den}");
        }
        let mut unknown = picture(1920, 1080, 0, 1, 1);
        unknown.rate = None;
        assert_eq!(frame(&unknown, &recipe()).rate, Rate { num: 30, den: 1 });
    }

    #[test]
    fn pieces_cover_every_frame_once() {
        let r = recipe();
        for (num, den) in [(30, 1), (30000, 1001), (25, 1), (24000, 1001)] {
            let f = frame(&picture(3840, 2160, 0, num, den), &r);
            for ms in [
                0, 1, 999, 60_000, 61_999, 62_000, 65_000, 3_600_000, 7_199_999,
            ] {
                let all = pieces(ms, &f, &r);
                let mut next = 0;
                for (i, p) in all.iter().enumerate() {
                    assert_eq!((p.index as usize, p.first_frame), (i, next));
                    assert_eq!(p.first_frame % u64::from(f.key_frames), 0);
                    assert!(p.frames > 0);
                    next += p.frames;
                }
                let covered = next * 1000 * u64::from(den);
                assert!(covered >= ms * u64::from(num), "{ms} at {num}/{den}");
                assert!(
                    next * 1000 * u64::from(den)
                        < (ms + 1000) * u64::from(num) + 1000 * u64::from(den)
                );
            }
        }
    }

    #[test]
    fn a_piece_fits_one_request() {
        let r = recipe();
        let f = frame(&picture(3840, 2160, 0, 24000, 1001), &r);
        for p in pieces(10_000_000, &f, &r) {
            let ms = p.frames * 1000 * u64::from(f.rate.den) / u64::from(f.rate.num) + 1;
            let bytes =
                ms * u64::from(r.max_kbps + r.sound_kbps) / 8 + u64::from(r.buffer_kbits) * 125;
            assert!(bytes < PIECE_BYTES * 9 / 10, "{bytes}");
        }
    }
}
