//! When a rendition shows what its source shows.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::frame::frame;
use crate::probe::Probe;
use crate::recipe::{Make, Recipe};

/// How far a rendition's length may be from its source's.
pub const LENGTH_MS: u64 = 500;
/// The least likeness of its sampled frames to the source's, in thousandths.
pub const LIKE: u16 = 900;

/// What a tool measured of a rendition beside its probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measured {
    /// It decoded from start to end with no error.
    pub decoded: bool,
    /// The likeness of sampled frames, in thousandths; none for sound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u16>,
}

/// How far `made`'s length is from `source`'s, once every check passes. Each that does not is
/// one `media.unverified`. A length the source does not tell is not compared.
pub fn verify(
    source: &Probe,
    recipe: &Recipe,
    made: &Probe,
    measured: &Measured,
) -> Result<Option<u64>, Problems> {
    source.check()?;
    made.check()?;
    let mut found = Problems::new();
    let mut bad = |path: &str, what: String| {
        found.extend(Problems::one(
            Problem::error(codes::UNVERIFIED, what).at_path(path),
        ));
    };
    if !measured.decoded {
        bad("decoded", "it does not decode to its end".into());
    }
    if made.mime != recipe.mime() {
        bad("mime", format!("{}, not {}", made.mime, recipe.mime()));
    }
    let timed = !matches!(recipe.make, Make::Picture(_));
    let delta = match (source.duration_ms, made.duration_ms) {
        (Some(a), Some(b)) if timed => Some(a.abs_diff(b)),
        (_, None) if timed => {
            bad("duration_ms", "it has no length".into());
            None
        }
        _ => None,
    };
    if let Some(d) = delta.filter(|d| *d > LENGTH_MS) {
        bad("duration_ms", format!("its length is {d} ms off"));
    }
    if timed && source.sound.is_some() && made.sound.is_none() {
        bad("sound", "the source has sound and it has none".into());
    }
    if !matches!(recipe.make, Make::Sound(_)) {
        match &made.picture {
            None => bad("picture", "it has no picture".into()),
            Some(p) => {
                if let (Make::Video(r), Some(s)) = (&recipe.make, &source.picture) {
                    let want = frame(s, r);
                    if p.upright() != (want.width, want.height) {
                        let (w, h) = p.upright();
                        bad(
                            "picture",
                            format!("{w}x{h}, not {}x{}", want.width, want.height),
                        );
                    }
                }
            }
        }
        match measured.similarity {
            None => bad("similarity", "its frames were not compared".into()),
            Some(s) if s < LIKE => bad("similarity", format!("{s} of 1000, below {LIKE}")),
            Some(_) => {}
        }
    }
    if found.is_empty() {
        Ok(delta)
    } else {
        Err(found)
    }
}
