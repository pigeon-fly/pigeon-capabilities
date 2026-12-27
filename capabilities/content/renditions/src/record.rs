//! The record that ties a source blob to what a recipe made of it. The records are the truth;
//! an index's rows ([`Row`]) are rebuilt from them and looked up from either end.

use pigeon_content::valid_sha256;
use pigeon_kit::change::{Digest, encode};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::address::{record_key, rendition_key};
use crate::codes;

/// The record format this build writes.
pub const FORMAT: u32 = 1;

/// A blob: what a source and a rendition both are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blob {
    pub sha256: String,
    pub size: u64,
    pub mime: String,
}

/// The recipe a rendition is made by. `digest` covers all it says (`media`'s `Recipe::digest`),
/// so a recipe changed without a new version is found out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeRef {
    pub name: String,
    pub version: u32,
    pub digest: String,
}

/// What checking the output found. Only whole numbers, so a record's text is the same anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verified {
    /// It decoded from start to end with no error.
    pub decoded: bool,
    /// How far its length is from the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_delta_ms: Option<u64>,
    /// The likeness of sampled frames, in thousandths (SSIM 0.97 is 970).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u16>,
}

/// What came of a source under a recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    /// A rendition was made, checked and stored.
    Rendered { output: Blob, verified: Verified },
    /// It would have saved too little, so the source stays as it is and none is kept.
    Passthrough { tried_size: u64 },
}

/// One source under one recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub format: u32,
    /// See [`record_id`].
    pub id: String,
    pub source: Blob,
    pub recipe: RecipeRef,
    /// The digest of the container image that made it: `sha256:<64>`.
    pub image: String,
    pub result: Outcome,
    /// The run that made it.
    pub run: String,
}

/// Whether `s` names a recipe: lowercase letters, digits and `-`, a letter first, at most 64.
pub fn valid_recipe_name(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A record's id: the SHA-256 of the source's, the recipe's digest and the image's (each
/// length-prefixed). The same three always give the same id.
pub fn record_id(source: &str, recipe: &RecipeRef, image: &str) -> String {
    let mut h = Sha256::new();
    for part in [source, &recipe.digest, image] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    hex::encode(h.finalize())
}

impl Record {
    /// The record of `result`, checked.
    pub fn new(
        source: Blob,
        recipe: RecipeRef,
        image: impl Into<String>,
        result: Outcome,
        run: impl Into<String>,
    ) -> Result<Self, Problems> {
        let image = image.into();
        let r = Record {
            format: FORMAT,
            id: record_id(&source.sha256, &recipe, &image),
            source,
            recipe,
            image,
            result,
            run: run.into(),
        };
        r.check()?;
        Ok(r)
    }

    /// The key it is stored at.
    pub fn key(&self) -> Result<String, Problems> {
        record_key(&self.source.sha256, &self.recipe)
    }

    /// The key of its rendition's bytes, if it has one.
    pub fn output_key(&self) -> Result<Option<String>, Problems> {
        match &self.result {
            Outcome::Rendered { output, .. } => rendition_key(&output.sha256).map(Some),
            Outcome::Passthrough { .. } => Ok(None),
        }
    }

    /// Its text: canonical JSON, the same on every host.
    pub fn text(&self) -> Result<String, Problems> {
        self.check()?;
        encode(self)
    }

    /// The record stored at `key`, refused unless it holds together and is that key's own.
    pub fn read(key: &str, text: &str) -> Result<Self, Problems> {
        let r: Record = serde_json::from_str(text)
            .map_err(|e| wrong("", format!("the record does not read: {e}")))?;
        r.check()?;
        if r.key()? != key {
            return Err(wrong("", "the record is of another source or recipe")
                .into_iter()
                .map(|p| p.with("key", key.chars().take(200).collect::<String>()))
                .collect());
        }
        Ok(r)
    }

    /// Everything about it that can be checked without its bytes.
    pub fn check(&self) -> Result<(), Problems> {
        let mut found = Problems::new();
        let mut bad = |path: &str, what: &str| found.extend(wrong(path, what));
        if self.format != FORMAT {
            bad("format", "this build reads format 1");
        }
        blob(&self.source, "source", &mut bad);
        if !valid_recipe_name(&self.recipe.name) {
            bad("recipe.name", "a recipe's name is a-z, 0-9 and -");
        }
        if self.recipe.version == 0 {
            bad("recipe.version", "versions start at 1");
        }
        if Digest::parse(&self.recipe.digest).is_err() {
            bad("recipe.digest", "not a digest");
        }
        if !self.image.strip_prefix("sha256:").is_some_and(valid_sha256) {
            bad("image", "an image is named by its digest: sha256:<64>");
        }
        if self.run.is_empty() {
            bad("run", "a record names its run");
        }
        if self.id != record_id(&self.source.sha256, &self.recipe, &self.image) {
            bad("id", "the id is not this record's");
        }
        match &self.result {
            Outcome::Rendered { output, verified } => {
                blob(output, "result.output", &mut bad);
                if output.sha256 == self.source.sha256 {
                    bad("result.output", "a rendition is not its own source");
                }
                if !verified.decoded {
                    bad(
                        "result.verified",
                        "an output that did not decode is not kept",
                    );
                }
                if verified.similarity.is_some_and(|s| s > 1000) {
                    bad("result.verified.similarity", "thousandths, at most 1000");
                }
            }
            Outcome::Passthrough { tried_size } => {
                if *tried_size == 0 {
                    bad("result.tried_size", "nothing was made to compare");
                }
            }
        }
        if found.is_empty() { Ok(()) } else { Err(found) }
    }

    /// The row an index keeps of it.
    pub fn row(&self) -> Row {
        let (output_sha256, output_size) = match &self.result {
            Outcome::Rendered { output, .. } => (Some(output.sha256.clone()), Some(output.size)),
            Outcome::Passthrough { .. } => (None, None),
        };
        Row {
            id: self.id.clone(),
            source_sha256: self.source.sha256.clone(),
            source_size: self.source.size,
            recipe: self.recipe.name.clone(),
            version: self.recipe.version,
            output_sha256,
            output_size,
        }
    }
}

fn wrong(path: &str, what: impl Into<String>) -> Problems {
    let p = Problem::error(codes::RECORD, what);
    Problems::one(if path.is_empty() { p } else { p.at_path(path) })
}

fn blob(b: &Blob, path: &str, bad: &mut impl FnMut(&str, &str)) {
    if !valid_sha256(&b.sha256) {
        bad(&format!("{path}.sha256"), "64 lowercase hex digits");
    }
    if b.size == 0 {
        bad(&format!("{path}.size"), "empty");
    }
    if !b.mime.contains('/') {
        bad(&format!("{path}.mime"), "not a media type");
    }
}

/// An index's row of a record: no path and no name. Looked up by `source_sha256` (what was made
/// of this?) or by `output_sha256` (what was this made of? several sources may give one output).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub source_sha256: String,
    pub source_size: u64,
    pub recipe: String,
    pub version: u32,
    /// None for a passthrough.
    pub output_sha256: Option<String>,
    pub output_size: Option<u64>,
}
