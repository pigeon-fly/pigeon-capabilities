//! When a rendition is made, and when it stands in for its source.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::record::{Outcome, RecipeRef, Record};

/// What to do about a source under a recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    /// No record: make it.
    Make,
    /// A record is held, and the first one stands: whichever image made it, never made again.
    Held,
}

/// What to do about a source under `recipe`, given the record held at their key. A held record
/// of the same name and version but another digest is refused: the recipe was changed without a
/// new version.
pub fn next(recipe: &RecipeRef, held: Option<&Record>) -> Result<Next, Problems> {
    let Some(held) = held else {
        return Ok(Next::Make);
    };
    if held.recipe != *recipe {
        return Err(Problems::one(
            Problem::error(
                codes::RECIPE,
                "the record held is of another recipe: a changed recipe needs a new version",
            )
            .with("held", held.recipe.digest.clone())
            .with("wanted", recipe.digest.clone()),
        ));
    }
    Ok(Next::Held)
}

/// A rendition's object as its bucket gives it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stored {
    pub size: u64,
    /// The SHA-256 the bucket holds of it: its checksum, or the metadata it was written with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Refused (`content.renditions.not_replaced`) unless `record` gives the source `sha256` a
/// checked rendition and `stored` is that rendition, whole. It says nothing about the
/// original's backup: a dehydrate proves that apart, and needs both.
pub fn replaced(record: &Record, sha256: &str, stored: Option<&Stored>) -> Result<(), Problems> {
    record.check()?;
    let no = |why: &str| {
        Err(Problems::one(
            Problem::error(codes::NOT_REPLACED, why).with("source", sha256.to_owned()),
        ))
    };
    if record.source.sha256 != sha256 {
        return no("the record is of another source");
    }
    let Outcome::Rendered { output, .. } = &record.result else {
        return no("the source was kept as it is: it has no rendition");
    };
    let Some(stored) = stored else {
        return no("the rendition is not in the bucket");
    };
    if stored.size != output.size {
        return no("the rendition in the bucket has another size");
    }
    if stored.sha256.as_deref() != Some(output.sha256.as_str()) {
        return no("the rendition in the bucket has another SHA-256, or none");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Blob, Verified};
    use pigeon_kit::change::Digest;
    use serde_json::json;

    fn blob(two: &str, size: u64, mime: &str) -> Blob {
        Blob {
            sha256: two.repeat(32),
            size,
            mime: mime.into(),
        }
    }

    fn recipe() -> RecipeRef {
        RecipeRef {
            name: "video-h264-1080".into(),
            version: 1,
            digest: Digest::of("media.recipe", &json!({"crf": 23})).to_string(),
        }
    }

    fn image(two: &str) -> String {
        format!("sha256:{}", two.repeat(32))
    }

    fn rendered() -> Outcome {
        Outcome::Rendered {
            output: blob("bb", 100, "video/mp4"),
            verified: Verified {
                decoded: true,
                duration_delta_ms: Some(12),
                similarity: Some(970),
            },
        }
    }

    fn record(image_of: &str, result: Outcome) -> Result<Record, Problems> {
        Record::new(
            blob("aa", 1000, "video/quicktime"),
            recipe(),
            image(image_of),
            result,
            "run-1",
        )
    }

    fn stored() -> Stored {
        Stored {
            size: 100,
            sha256: Some("bb".repeat(32)),
        }
    }

    #[test]
    fn a_record_reads_back_at_its_own_key_only() {
        let r = record("11", rendered()).unwrap();
        let (key, text) = (r.key().unwrap(), r.text().unwrap());
        assert_eq!(Record::read(&key, &text).unwrap(), r);
        assert_eq!(Record::read(&key, &text).unwrap().text().unwrap(), text);
        let other = key.replace("aa", "cc");
        assert_eq!(
            Record::read(&other, &text).unwrap_err().codes(),
            [codes::RECORD.as_str()]
        );
        let forged = text.replace("\"size\":1000", "\"size\":0");
        assert!(Record::read(&key, &forged).is_err());
        let moved = text.replace(&image("11"), &image("22"));
        assert_eq!(
            Record::read(&key, &moved).unwrap_err().codes(),
            [codes::RECORD.as_str()]
        );
    }

    #[test]
    fn ids_follow_source_recipe_and_image() {
        let a = record("11", rendered()).unwrap();
        let kept = Outcome::Passthrough { tried_size: 900 };
        assert_eq!(a.id, record("11", kept).unwrap().id);
        let b = record("22", rendered()).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(a.key().unwrap(), b.key().unwrap());
    }

    #[test]
    fn a_record_that_does_not_hold_together_is_not_made() {
        let itself = Outcome::Rendered {
            output: blob("aa", 1000, "video/mp4"),
            verified: Verified {
                decoded: true,
                duration_delta_ms: None,
                similarity: None,
            },
        };
        assert!(record("11", itself).is_err());
        let broken = Outcome::Rendered {
            output: blob("bb", 100, "video/mp4"),
            verified: Verified {
                decoded: false,
                duration_delta_ms: None,
                similarity: Some(1001),
            },
        };
        assert_eq!(record("11", broken).unwrap_err().len(), 2);
        assert!(record("11", Outcome::Passthrough { tried_size: 0 }).is_err());
    }

    #[test]
    fn the_first_record_stands_and_a_changed_recipe_is_refused() {
        let held = record("11", rendered()).unwrap();
        assert_eq!(next(&recipe(), None).unwrap(), Next::Make);
        assert_eq!(next(&recipe(), Some(&held)).unwrap(), Next::Held);
        let changed = RecipeRef {
            digest: Digest::of("media.recipe", &json!({"crf": 20})).to_string(),
            ..recipe()
        };
        assert_eq!(
            next(&changed, Some(&held)).unwrap_err().codes(),
            [codes::RECIPE.as_str()]
        );
    }

    #[test]
    fn a_source_is_replaced_only_by_the_very_rendition() {
        let source = "aa".repeat(32);
        let r = record("11", rendered()).unwrap();
        replaced(&r, &source, Some(&stored())).unwrap();
        let kept = record("11", Outcome::Passthrough { tried_size: 900 }).unwrap();
        let mut forged = r.clone();
        forged.source.size = 0;
        assert_eq!(
            replaced(&forged, &source, Some(&stored()))
                .unwrap_err()
                .codes(),
            [codes::RECORD.as_str()]
        );
        let short = Stored {
            size: 99,
            ..stored()
        };
        let unattested = Stored {
            sha256: None,
            ..stored()
        };
        let other = Stored {
            sha256: Some("cc".repeat(32)),
            ..stored()
        };
        for (record, source, stored) in [
            (&r, "cc".repeat(32), Some(&stored())),
            (&kept, source.clone(), Some(&stored())),
            (&r, source.clone(), None),
            (&r, source.clone(), Some(&short)),
            (&r, source.clone(), Some(&unattested)),
            (&r, source.clone(), Some(&other)),
        ] {
            assert_eq!(
                replaced(record, &source, stored).unwrap_err().codes(),
                [codes::NOT_REPLACED.as_str()]
            );
        }
    }

    #[test]
    fn rows_are_looked_up_from_either_end() {
        let row = record("11", rendered()).unwrap().row();
        assert_eq!(row.source_sha256, "aa".repeat(32));
        assert_eq!(row.output_sha256, Some("bb".repeat(32)));
        let kept = record("11", Outcome::Passthrough { tried_size: 900 })
            .unwrap()
            .row();
        assert_eq!((kept.output_sha256, kept.output_size), (None, None));
    }
}
