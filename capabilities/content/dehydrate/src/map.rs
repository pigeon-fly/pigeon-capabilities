//! Where a blob's bytes are in Backblaze B2: a [`SourceMap`] of rules taking a sighting's
//! account, bucket and key to a B2 [`Location`].
//!
//! A sighting of `r2:home-a` / `photos-a` / `2024/a.jpg` under a rule from that account and
//! bucket with `from_prefix = "2024/"` to `backblaze:home-a` / `photos-copy-a` / `from-r2/` is
//! at `from-r2/a.jpg`: the rule's `to.prefix`, then the key less `from_prefix` (as
//! `buckets.export` copies keys). A member of a zip (a sighting key `<zip key>!/<path>`, or a
//! sighting with [`crate::MemberOf`]) is at its zip's location.
//!
//! With [`SourceMap::exported`] (0.1.4), the space's own bucket was copied into B2 key for key
//! (`buckets.export`): every blob is there at its own key, `blobs/sha256/…`, after the prefix,
//! whatever it was seen as. It goes before every rule.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// The prefix of a destination account: B2 is the only one.
pub const ACCOUNT_PREFIX: &str = "backblaze:";
/// Rules in one map, at most.
pub const MAX_RULES: usize = 64;
/// The longest prefix.
pub const MAX_PREFIX: usize = 1024;
/// What separates a zip's key from a member's path in a member sighting's key.
pub const MEMBER_MARK: &str = "!/";

/// Where an object is: an account (`backblaze:home-a`), a bucket and a key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub account: String,
    pub bucket: String,
    pub key: String,
}

/// Where a rule's keys go: a B2 account, bucket and prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct To {
    pub account: String,
    pub bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

/// One rule: the sightings of an account and bucket under a prefix, and where their bytes are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub from_account: String,
    pub from_bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from_prefix: String,
    pub to: To,
}

/// The rules, in order: a sighting goes by the matching rule with the longest `from_prefix`
/// (the first of equals).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMap {
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// Where the space's own bucket is copied, key for key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported: Option<To>,
}

fn name_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn account_ok(s: &str) -> bool {
    match s.split_once(':') {
        Some((kind, label)) => name_ok(kind, 32) && name_ok(label, 128),
        None => false,
    }
}

fn prefix_ok(s: &str) -> bool {
    s.len() <= MAX_PREFIX && !s.chars().any(char::is_control) && !s.contains(MEMBER_MARK)
}

/// A sighting key's zip key and member path: `("a.zip", Some("b/c.jpg"))` for `a.zip!/b/c.jpg`.
pub fn split_member(key: &str) -> (&str, Option<&str>) {
    match key.split_once(MEMBER_MARK) {
        Some((zip, path)) => (zip, Some(path)),
        None => (key, None),
    }
}

fn check_to(to: &To, mut bad: impl FnMut(&str, &str)) {
    let label = to.account.strip_prefix(ACCOUNT_PREFIX).unwrap_or_default();
    if !name_ok(label, 128) {
        bad("account", "the copy's account is `backblaze:<label>`");
    }
    if !name_ok(&to.bucket, 63) {
        bad("bucket", "a bucket's name");
    }
    if !prefix_ok(&to.prefix) {
        bad(
            "prefix",
            "a prefix of at most 1024 bytes, no control character",
        );
    }
}

impl SourceMap {
    /// What is wrong with it (`content.dehydrate.map`).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        if (self.rules.is_empty() && self.exported.is_none()) || self.rules.len() > MAX_RULES {
            out.push(
                Problem::error(codes::MAP, format!("1 to {MAX_RULES} rules")).at_path("rules"),
            );
        }
        for (i, r) in self.rules.iter().enumerate() {
            let mut bad = |field: &str, message: &str| {
                out.push(Problem::error(codes::MAP, message).at_path(format!("rules.{i}.{field}")));
            };
            if !account_ok(&r.from_account) {
                bad("from_account", "an account is `<kind>:<label>`");
            }
            if !name_ok(&r.from_bucket, 63) {
                bad("from_bucket", "a bucket's name");
            }
            if !prefix_ok(&r.from_prefix) {
                bad(
                    "from_prefix",
                    "a prefix of at most 1024 bytes, no control character",
                );
            }
            check_to(&r.to, |field, message| bad(&format!("to.{field}"), message));
        }
        if let Some(to) = &self.exported {
            check_to(to, |field, message| {
                out.push(Problem::error(codes::MAP, message).at_path(format!("exported.{field}")));
            });
        }
        out
    }

    /// Where the blob `sha256` is by [`SourceMap::exported`]: none without it, or for what is
    /// no SHA-256.
    pub fn exported_at(&self, sha256: &str) -> Option<Location> {
        let to = self.exported.as_ref()?;
        let key = pigeon_content::blob_key(sha256).ok()?;
        Some(Location {
            account: to.account.clone(),
            bucket: to.bucket.clone(),
            key: format!("{}{key}", to.prefix),
        })
    }

    /// The rule a sighting goes by, and its location: none when no rule takes it. A member
    /// sighting's key (`<zip>!/<path>`) goes by its zip's key.
    pub fn locate(&self, account: &str, bucket: &str, key: &str) -> Option<(usize, Location)> {
        let (key, _) = split_member(key);
        let mut best: Option<(usize, &Rule)> = None;
        for (i, r) in self.rules.iter().enumerate() {
            if r.from_account == account
                && r.from_bucket == bucket
                && key.starts_with(r.from_prefix.as_str())
                && best.is_none_or(|(_, b)| r.from_prefix.len() > b.from_prefix.len())
            {
                best = Some((i, r));
            }
        }
        let (i, r) = best?;
        let rest = key.strip_prefix(r.from_prefix.as_str())?;
        if rest.is_empty() {
            return None;
        }
        Some((
            i,
            Location {
                account: r.to.account.clone(),
                bucket: r.to.bucket.clone(),
                key: format!("{}{rest}", r.to.prefix),
            },
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn map() -> SourceMap {
        SourceMap {
            exported: None,
            rules: vec![
                Rule {
                    from_account: "r2:home-a".into(),
                    from_bucket: "photos-a".into(),
                    from_prefix: String::new(),
                    to: To {
                        account: "backblaze:home-a".into(),
                        bucket: "photos-copy-a".into(),
                        prefix: "from-r2/".into(),
                    },
                },
                Rule {
                    from_account: "r2:home-a".into(),
                    from_bucket: "photos-a".into(),
                    from_prefix: "2024/".into(),
                    to: To {
                        account: "backblaze:home-a".into(),
                        bucket: "photos-2024-a".into(),
                        prefix: String::new(),
                    },
                },
            ],
        }
    }

    #[test]
    fn the_longest_prefix_wins_and_members_go_by_their_zip() {
        let m = map();
        assert!(m.check().is_empty(), "{}", m.check());
        let (i, l) = m
            .locate("r2:home-a", "photos-a", "2023/a.jpg")
            .expect("a rule");
        assert_eq!(
            (i, l.bucket.as_str(), l.key.as_str()),
            (0, "photos-copy-a", "from-r2/2023/a.jpg")
        );
        let (i, l) = m
            .locate("r2:home-a", "photos-a", "2024/a.jpg")
            .expect("a rule");
        assert_eq!((i, l.key.as_str()), (1, "a.jpg"));
        let (_, l) = m
            .locate("r2:home-a", "photos-a", "2023/t.zip!/x/y.jpg")
            .expect("a rule");
        assert_eq!(l.key, "from-r2/2023/t.zip");
        assert_eq!(m.locate("r2:home-a", "other-a", "a.jpg"), None);
        assert_eq!(m.locate("r2:home-b", "photos-a", "a.jpg"), None);
        assert_eq!(m.locate("r2:home-a", "photos-a", "2024/"), None);
    }

    #[test]
    fn a_bad_map_says_where() {
        let mut m = map();
        m.rules[0].to.account = "r2:home-a".into();
        m.rules[1].from_bucket = String::new();
        let at: Vec<String> = m
            .check()
            .iter()
            .filter_map(|p| match &p.at {
                Some(pigeon_kit::Location::Path(p)) => Some(p.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(at, ["rules.0.to.account", "rules.1.from_bucket"]);
        assert!(!SourceMap::default().check().is_empty());
    }
}
