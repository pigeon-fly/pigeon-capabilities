//! The recipes: how a rendition is made, as data. A recipe's digest covers all of it, so a
//! change without a new version is found out (`content.renditions.recipe`).

use pigeon_content::Kind;
use pigeon_kit::Problems;
use pigeon_kit::change::Digest;
use serde::{Deserialize, Serialize};

use crate::probe::Probe;

/// How a video is made: H.264 in MP4.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoRecipe {
    pub encoder: String,
    pub preset: String,
    pub crf: u32,
    /// The most it may use, so a noisy piece still fits one request ([`crate::PIECE_BYTES`]).
    pub max_kbps: u32,
    pub buffer_kbits: u32,
    pub pixels: String,
    pub long_edge: u32,
    pub short_edge: u32,
    pub max_fps: u32,
    /// Seconds between keyframes.
    pub key_every_s: u32,
    /// Keyframe intervals in a piece.
    pub piece_keys: u32,
    /// Fixed: another thread count gives other bytes.
    pub threads: u32,
    /// How HDR becomes standard colour.
    pub tonemap: String,
    pub sound_encoder: String,
    pub sound_kbps: u32,
    pub sound_channels: u16,
}

/// How a sound file is made: Opus in Ogg.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundRecipe {
    pub encoder: String,
    pub kbps: u32,
    pub channels: u16,
    pub sample_rate: u32,
}

/// How a picture is made: WebP, upright, in sRGB, its metadata taken out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureRecipe {
    pub encoder: String,
    pub quality: u32,
    pub long_edge: u32,
    pub colour: String,
}

/// What a recipe says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "makes", rename_all = "snake_case")]
pub enum Make {
    Video(VideoRecipe),
    Sound(SoundRecipe),
    Picture(PictureRecipe),
}

/// A recipe: a name, a version, and what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    pub name: String,
    pub version: u32,
    pub make: Make,
}

impl Recipe {
    /// The digest of what it says.
    pub fn digest(&self) -> Result<Digest, Problems> {
        Digest::of_typed("media.recipe", &self.make)
    }

    /// The type of what it makes.
    pub fn mime(&self) -> &'static str {
        match self.make {
            Make::Video(_) => "video/mp4",
            Make::Sound(_) => "audio/ogg",
            Make::Picture(_) => "image/webp",
        }
    }
}

/// Video: H.264 at up to 1080p and 30 frames a second. Version 1 was `medium` at 23: this is as
/// like its source in about half the encoding time, and somewhat larger.
pub fn video() -> Recipe {
    Recipe {
        name: "video-h264-1080".into(),
        version: 2,
        make: Make::Video(VideoRecipe {
            encoder: "libx264".into(),
            preset: "veryfast".into(),
            crf: 21,
            max_kbps: 8000,
            buffer_kbits: 16000,
            pixels: "yuv420p".into(),
            long_edge: 1920,
            short_edge: 1080,
            max_fps: 30,
            key_every_s: 2,
            piece_keys: 30,
            threads: 4,
            tonemap: "hable-bt709".into(),
            sound_encoder: "aac".into(),
            sound_kbps: 128,
            sound_channels: 2,
        }),
    }
}

/// Sound of two channels or more: music, mostly.
pub fn sound() -> Recipe {
    opus("audio-opus", 96, 2)
}

/// Sound of one channel: speech, mostly.
pub fn sound_mono() -> Recipe {
    opus("audio-opus-mono", 48, 1)
}

fn opus(name: &str, kbps: u32, channels: u16) -> Recipe {
    Recipe {
        name: name.into(),
        version: 1,
        make: Make::Sound(SoundRecipe {
            encoder: "libopus".into(),
            kbps,
            channels,
            sample_rate: 48000,
        }),
    }
}

/// Pictures: WebP, the long edge at most 2560.
pub fn picture() -> Recipe {
    Recipe {
        name: "image-webp-2560".into(),
        version: 1,
        make: Make::Picture(PictureRecipe {
            encoder: "libwebp".into(),
            quality: 82,
            long_edge: 2560,
            colour: "srgb".into(),
        }),
    }
}

/// Every recipe.
pub fn all() -> Vec<Recipe> {
    vec![video(), sound(), sound_mono(), picture()]
}

/// Why a file gets no recipe, and stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// Not an image, video or sound.
    NotMedia,
    /// A picture that moves: one frame would lose it.
    Animated,
    /// Called media, but it has no picture and no sound a tool can read.
    NoStreams,
}

/// The recipe a file gets, or why it gets none. Its streams decide: a sound file in a video's
/// container is sound.
pub fn choose(probe: &Probe) -> Result<Result<Recipe, Keep>, Problems> {
    probe.check()?;
    if !matches!(probe.kind, Kind::Image | Kind::Video | Kind::Audio) {
        return Ok(Err(Keep::NotMedia));
    }
    Ok(match (&probe.picture, &probe.sound) {
        (Some(p), _) if probe.kind == Kind::Image => {
            if p.animated {
                Err(Keep::Animated)
            } else {
                Ok(picture())
            }
        }
        (Some(_), _) if probe.kind == Kind::Video => Ok(video()),
        // A sound file: a picture in one is its cover.
        (_, Some(s)) => Ok(if s.channels == 1 {
            sound_mono()
        } else {
            sound()
        }),
        _ => Err(Keep::NoStreams),
    })
}

/// A rendition of a source that is easy to read must be at most this many percent of it.
pub const WORTH_PERCENT: u64 = 80;

/// Whether common tools and models read the source as it is.
pub fn easy_to_read(probe: &Probe) -> bool {
    match probe.kind {
        Kind::Image => matches!(
            probe.mime.as_str(),
            "image/jpeg" | "image/png" | "image/webp"
        ),
        Kind::Video if probe.picture.is_some() => {
            matches!(probe.mime.as_str(), "video/mp4" | "video/quicktime")
                && probe
                    .picture
                    .as_ref()
                    .is_some_and(|p| p.codec == "h264" && p.bit_depth == 8 && !p.hdr)
        }
        _ => probe
            .sound
            .as_ref()
            .is_some_and(|s| matches!(s.codec.as_str(), "mp3" | "aac" | "opus" | "vorbis")),
    }
}

/// Whether a rendition of `size` is kept: it saves a fifth or more, or its source is not easy to
/// read (a HEIC photo's WebP is kept even when it is no smaller).
pub fn worth(probe: &Probe, size: u64) -> bool {
    !easy_to_read(probe)
        || u128::from(size) * 100 <= u128::from(probe.size) * u128::from(WORTH_PERCENT)
}
