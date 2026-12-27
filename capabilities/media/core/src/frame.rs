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

/// The usual rate nearest to `num/den`, within a five-hundredth of it: a whole number of frames
/// a second up to `max`, or one of them slowed by 1000/1001, as television has it.
fn usual(num: u64, den: u64, max: u32) -> Option<Rate> {
    let (num, den) = (u128::from(num), u128::from(den));
    (1..=max)
        .flat_map(|n| {
            [
                Rate { num: n, den: 1 },
                Rate {
                    num: n * 1000,
                    den: 1001,
                },
            ]
        })
        .map(|r| {
            // How far apart they are, in parts of a million of the rate asked.
            let (a, b) = (u128::from(r.num) * den, num * u128::from(r.den));
            (a.abs_diff(b) * 1_000_000 / b.max(1), r)
        })
        .filter(|(off, _)| *off <= 2000)
        .min_by_key(|(off, _)| *off)
        .map(|(_, r)| r)
}

/// The rate halved until it is within `max` (60 to 30, 59.94 to 29.97, 50 to 25), so every kept
/// frame is one of the source's, and then the usual rate it is nearest to. `max` when there is
/// none: the rate is not known, it varies (a phone's average of 25.6), or halving would leave
/// too few.
fn slow(rate: Option<Rate>, max: u32) -> Rate {
    let whole = Rate { num: max, den: 1 };
    let Some(r) = rate.filter(|r| r.num > 0 && r.den > 0) else {
        return whole;
    };
    let (num, mut den) = (u64::from(r.num), u64::from(r.den));
    let most = u64::from(max);
    let mut halved = false;
    // A five-hundredth over is still within: a phone's 30 may average 30.01.
    while num * 500 > most * den * 501 {
        den *= 2;
        halved = true;
    }
    // Below two thirds of the most, a drop would show.
    if halved && num * 3 < most * 2 * den {
        return whole;
    }
    usual(num, den, max).unwrap_or(whole)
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
    fn rates_are_halved_and_then_a_usual_one() {
        for ((num, den), want, key) in [
            ((30, 1), (30, 1), 60),
            ((60, 1), (30, 1), 60),
            ((60000, 1001), (30000, 1001), 60),
            ((30000, 1001), (30000, 1001), 60),
            ((50, 1), (25, 1), 50),
            ((24000, 1001), (24000, 1001), 48),
            ((240, 1), (30, 1), 60),
            ((10, 1), (10, 1), 20),
            // Phones: an average near a usual rate, over it, and one that varies.
            ((299_800, 10_000), (30000, 1001), 60),
            ((30_020, 1000), (30, 1), 60),
            ((49_890, 1949), (30, 1), 60),
            // 35 and 36 halved would drop too many.
            ((35, 1), (30, 1), 60),
            ((36, 1), (30, 1), 60),
            ((1, 2), (30, 1), 60),
            ((u32::MAX, 1), (30, 1), 60),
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
