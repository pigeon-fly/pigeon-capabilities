//! What a tool read of a media file, without the tool's own words (`media.ffmpeg` and
//! `media.images` write it).

use pigeon_content::Kind;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// Frames a second, as a fraction: 30000/1001 is a camera's "29.97".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

/// A picture or a video's moving one, as stored (before `rotation`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Picture {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    /// Degrees it is turned for showing: 0, 90, 180 or 270.
    #[serde(default)]
    pub rotation: u16,
    pub bit_depth: u8,
    #[serde(default)]
    pub hdr: bool,
    /// A video's average rate; none for a picture, or when it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<Rate>,
    /// A picture of several frames (an animated GIF or WebP).
    #[serde(default)]
    pub animated: bool,
}

impl Picture {
    /// Its width and height as shown.
    pub fn upright(&self) -> (u32, u32) {
        if self.rotation % 180 == 90 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

/// The sound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub codec: String,
    pub channels: u16,
    pub sample_rate: u32,
}

/// A media file, probed. The streams decide what it is, not the sniffed type: an audio file in
/// a video's container has no `picture` (a cover picture is not one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    /// As sniffed.
    pub kind: Kind,
    pub mime: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<Sound>,
}

impl Probe {
    /// Refused (`media.probe`) unless its numbers can be used.
    pub fn check(&self) -> Result<(), Problems> {
        let no = |path: &str, what: &str| {
            Err(Problems::one(
                Problem::error(codes::PROBE, what).at_path(path),
            ))
        };
        if self.size == 0 {
            return no("size", "an empty file");
        }
        if let Some(p) = &self.picture {
            if p.width == 0 || p.height == 0 {
                return no("picture", "a picture with no width or no height");
            }
            if !matches!(p.rotation, 0 | 90 | 180 | 270) {
                return no("picture.rotation", "0, 90, 180 or 270");
            }
            if p.rate.is_some_and(|r| r.num == 0 || r.den == 0) {
                return no("picture.rate", "a rate of zero");
            }
        }
        if self.sound.as_ref().is_some_and(|s| s.channels == 0) {
            return no("sound.channels", "sound with no channel");
        }
        Ok(())
    }
}
