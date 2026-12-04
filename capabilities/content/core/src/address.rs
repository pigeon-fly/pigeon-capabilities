//! Where content lives: one blob per SHA-256, at a key every host computes the same way.
//!
//! Ported from the platform's `pigeon_ingest::blob_key` and `manifest::quarantine_key` (the
//! same scheme as `pigeon_email::ContentRef::key`).

use pigeon_kit::{Problem, Problems};

use crate::codes;

/// The prefix of every blob.
pub const BLOBS: &str = "blobs/sha256/";
/// The prefix of conflicting bytes, copied aside.
pub const QUARANTINE: &str = "quarantine/";

/// Whether `s` is 64 lowercase hex digits.
pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn bad_digest(sha256: &str) -> Problems {
    Problems::one(
        Problem::error(codes::DIGEST, "a SHA-256 is 64 lowercase hex digits")
            .with("sha256", sha256.chars().take(80).collect::<String>()),
    )
}

/// The key of the blob with this SHA-256: `blobs/sha256/{2}/{2}/{64}`.
pub fn blob_key(sha256: &str) -> Result<String, Problems> {
    if !valid_sha256(sha256) {
        return Err(bad_digest(sha256));
    }
    Ok(format!(
        "{BLOBS}{}/{}/{sha256}",
        &sha256[0..2],
        &sha256[2..4]
    ))
}

/// The SHA-256 a blob key names (`content.key` for any other key).
pub fn blob_sha256(key: &str) -> Result<&str, Problems> {
    let refuse = || {
        Problems::one(
            Problem::error(codes::KEY, "not a blob key: blobs/sha256/<2>/<2>/<64>")
                .with("key", key.chars().take(200).collect::<String>()),
        )
    };
    let rest = key.strip_prefix(BLOBS).ok_or_else(refuse)?;
    let mut it = rest.split('/');
    let (Some(a), Some(b), Some(sha), None) = (it.next(), it.next(), it.next(), it.next()) else {
        return Err(refuse());
    };
    if !valid_sha256(sha) || a != &sha[0..2] || b != &sha[2..4] {
        return Err(refuse());
    }
    Ok(sha)
}

/// The key conflicting bytes of run `run` are copied aside to: `quarantine/{run}/{sha256}`.
pub fn quarantine_key(run: &str, sha256: &str) -> Result<String, Problems> {
    if !valid_sha256(sha256) {
        return Err(bad_digest(sha256));
    }
    Ok(format!("{QUARANTINE}{run}/{sha256}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        let sha = "ab".repeat(32);
        let key = blob_key(&sha).unwrap();
        assert_eq!(key, format!("blobs/sha256/ab/ab/{sha}"));
        assert_eq!(blob_sha256(&key).unwrap(), sha);
        assert_eq!(blob_key("AB").unwrap_err().codes(), ["content.digest"]);
        assert_eq!(
            blob_sha256(&format!("blobs/sha256/cd/ab/{sha}"))
                .unwrap_err()
                .codes(),
            ["content.key"]
        );
        assert_eq!(
            quarantine_key("run-1", &sha).unwrap(),
            format!("quarantine/run-1/{sha}")
        );
    }
}
