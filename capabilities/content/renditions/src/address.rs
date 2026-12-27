//! Where renditions and their records live. Renditions have a prefix of their own: a dehydrate
//! deletes only under `blobs/sha256/`, so it cannot delete one.

use pigeon_content::valid_sha256;
use pigeon_kit::{Problem, Problems};

use crate::codes;
use crate::record::{RecipeRef, valid_recipe_name};

/// The prefix of every rendition's bytes.
pub const RENDITIONS: &str = "renditions/sha256/";
/// The prefix of every record.
pub const LINKS: &str = "renditions/links/";

fn bad_digest(sha256: &str) -> Problems {
    Problems::one(
        Problem::error(
            pigeon_content::codes::DIGEST,
            "a SHA-256 is 64 lowercase hex digits",
        )
        .with("sha256", sha256.chars().take(80).collect::<String>()),
    )
}

fn bad_key(key: &str, form: &str) -> Problems {
    Problems::one(
        Problem::error(codes::KEY, format!("not {form}"))
            .with("key", key.chars().take(200).collect::<String>()),
    )
}

/// The key of the rendition with this SHA-256: `renditions/sha256/{2}/{2}/{64}`.
pub fn rendition_key(sha256: &str) -> Result<String, Problems> {
    if !valid_sha256(sha256) {
        return Err(bad_digest(sha256));
    }
    Ok(format!(
        "{RENDITIONS}{}/{}/{sha256}",
        &sha256[0..2],
        &sha256[2..4]
    ))
}

/// The SHA-256 a rendition's key names.
pub fn rendition_sha256(key: &str) -> Result<&str, Problems> {
    let sha = key.rsplit('/').next().unwrap_or_default();
    match rendition_key(sha) {
        Ok(own) if own == key => Ok(sha),
        _ => Err(bad_key(
            key,
            "a rendition's key: renditions/sha256/<2>/<2>/<64>",
        )),
    }
}

/// The prefix of every record of a source: `renditions/links/{2}/{64}/`.
pub fn links_prefix(source: &str) -> Result<String, Problems> {
    if !valid_sha256(source) {
        return Err(bad_digest(source));
    }
    Ok(format!("{LINKS}{}/{source}/", &source[0..2]))
}

/// The key of a source's record under a recipe: `renditions/links/{2}/{64}/{name}.v{version}.json`.
/// The container's image is not in it: one recipe has one rendition, whichever image made it.
pub fn record_key(source: &str, recipe: &RecipeRef) -> Result<String, Problems> {
    Ok(format!(
        "{}{}.v{}.json",
        links_prefix(source)?,
        recipe.name,
        recipe.version
    ))
}

/// The source, recipe name and version a record's key names.
pub fn parse_record_key(key: &str) -> Result<(&str, &str, u32), Problems> {
    let refuse = || {
        bad_key(
            key,
            "a record's key: renditions/links/<2>/<64>/<recipe>.v<version>.json",
        )
    };
    let mut it = key.strip_prefix(LINKS).ok_or_else(refuse)?.split('/');
    let (Some(two), Some(source), Some(file), None) = (it.next(), it.next(), it.next(), it.next())
    else {
        return Err(refuse());
    };
    let (name, version) = file
        .strip_suffix(".json")
        .and_then(|f| f.rsplit_once(".v"))
        .ok_or_else(refuse)?;
    let number: u32 = version.parse().map_err(|_| refuse())?;
    if !valid_sha256(source)
        || two != &source[0..2]
        || !valid_recipe_name(name)
        || number == 0
        || number.to_string() != version
    {
        return Err(refuse());
    }
    Ok((source, name, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        let sha = "ab".repeat(32);
        let key = rendition_key(&sha).unwrap();
        assert_eq!(key, format!("renditions/sha256/ab/ab/{sha}"));
        assert_eq!(rendition_sha256(&key).unwrap(), sha);
        for bad in [
            format!("blobs/sha256/ab/ab/{sha}"),
            format!("renditions/sha256/cd/ab/{sha}"),
            format!("renditions/sha256/ab/ab/{sha}/"),
            String::new(),
        ] {
            assert_eq!(
                rendition_sha256(&bad).unwrap_err().codes(),
                [codes::KEY.as_str()]
            );
        }
    }

    #[test]
    fn a_dehydrate_cannot_name_a_rendition() {
        let key = rendition_key(&"ab".repeat(32)).unwrap();
        assert!(!key.starts_with(pigeon_content::BLOBS));
        assert!(pigeon_content::blob_sha256(&key).is_err());
    }

    #[test]
    fn record_keys_round_trip() {
        let source = "cd".repeat(32);
        let recipe = RecipeRef {
            name: "video-h264-1080".into(),
            version: 12,
            digest: String::new(),
        };
        let key = record_key(&source, &recipe).unwrap();
        assert_eq!(
            key,
            format!("renditions/links/cd/{source}/video-h264-1080.v12.json")
        );
        assert_eq!(
            parse_record_key(&key).unwrap(),
            (source.as_str(), "video-h264-1080", 12)
        );
        for bad in [
            format!("renditions/links/ab/{source}/video.v1.json"),
            format!("renditions/links/cd/{source}/video.v0.json"),
            format!("renditions/links/cd/{source}/video.v01.json"),
            format!("renditions/links/cd/{source}/Video.v1.json"),
            format!("renditions/links/cd/{source}/video.json"),
            format!("renditions/links/cd/{source}/a/video.v1.json"),
        ] {
            assert_eq!(
                parse_record_key(&bad).unwrap_err().codes(),
                [codes::KEY.as_str()],
                "{bad}"
            );
        }
    }
}
