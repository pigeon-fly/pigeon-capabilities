//! A grant's terms (the write `grant`'s subject) and a revocation (`revoke`'s): which
//! proposer key may read which bound buckets, under which prefixes, doing what, until when,
//! within which per-day limits.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// How long a grant stands when its terms set no time: a day.
pub const DEFAULT_MINUTES: u64 = 24 * 60;
/// The longest a grant may stand: 7 days.
pub const MAX_MINUTES: u64 = 7 * 24 * 60;
/// The most one `bytes` read returns: 1 MiB.
pub const RANGE_MAX: u64 = 1 << 20;
/// Per day (UTC), at most: list pages.
pub const LIST_PAGES_MAX: u64 = 2_000;
/// Per day, at most: heads.
pub const HEADS_MAX: u64 = 20_000;
/// Per day, at most: zip directories read.
pub const ZIPS_MAX: u64 = 5_000;
/// Per day, at most: bytes read in all (zip directories and ranges): 1 GiB.
pub const BYTES_MAX: u64 = 1 << 30;
/// The most buckets and prefixes one grant names.
pub const NAMED_MAX: usize = 32;

/// What a grant lets its key do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// A page of keys with their sizes, ETags, upload times and content types.
    List,
    /// One object's metadata.
    Head,
    /// A zip's directory: its members' names, sizes, methods and flags, never their bytes.
    Zip,
    /// A range of an object's bytes, at most [`RANGE_MAX`]: only when the terms name it.
    Bytes,
}

impl Action {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Action::List => "list",
            Action::Head => "head",
            Action::Zip => "zip",
            Action::Bytes => "bytes",
        }
    }
}

/// A bound bucket's role, as the host knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// One of `[buckets] imported` (`IMPORTED_<n>`).
    Imported,
    /// The content bucket: hydrate's blobs and run files (`DATA`, or `CONTENT`).
    Content,
    /// The site bucket.
    Site,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Imported => "imported",
            Role::Content => "content",
            Role::Site => "site",
        }
    }
}

/// A bucket a grant names: every bucket of a role, or one by name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Named {
    Role(Role),
    Name(String),
}

impl Named {
    /// Whether it names bucket `name` of role `role`.
    pub fn names(&self, name: &str, role: Role) -> bool {
        match self {
            Named::Role(r) => *r == role,
            Named::Name(n) => n == name,
        }
    }

    /// In words: `the imported buckets`, `bucket photos-a`.
    pub fn words(&self) -> String {
        match self {
            Named::Role(Role::Imported) => "the imported buckets".into(),
            Named::Role(r) => format!("the {} bucket", r.name()),
            Named::Name(n) => format!("bucket {n}"),
        }
    }
}

/// Per-day (UTC) limits; each at most its maximum. Zero allows none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub list_pages: u64,
    pub heads: u64,
    pub zips: u64,
    pub bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            list_pages: LIST_PAGES_MAX,
            heads: HEADS_MAX,
            zips: ZIPS_MAX,
            bytes: BYTES_MAX,
        }
    }
}

fn is_default(l: &Limits) -> bool {
    *l == Limits::default()
}

fn default_minutes() -> u64 {
    DEFAULT_MINUTES
}

/// The terms of a grant: the subject of the write `grant`. On the wire: `{"space", "grant",
/// "key", "buckets", "prefixes", "actions", "minutes", "limits"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    /// The space whose buckets are read.
    pub space: String,
    /// The grant's id: 1 to 64 of `a-z`, `0-9` and `-`, chosen by its proposer.
    pub grant: String,
    /// The proposer key it is for, by key id.
    pub key: String,
    /// The buckets it may read: by role or by name.
    pub buckets: Vec<Named>,
    /// Only keys under one of these; none is every key (but the denied, [`crate::deny`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefixes: Vec<String>,
    /// What it may do. `bytes` only when named.
    pub actions: Vec<Action>,
    /// How long it stands from its approval: [`DEFAULT_MINUTES`] unless set, at most
    /// [`MAX_MINUTES`].
    #[serde(default = "default_minutes")]
    pub minutes: u64,
    /// Per day (UTC): the maxima unless set lower.
    #[serde(default, skip_serializing_if = "is_default")]
    pub limits: Limits,
}

/// Whether `id` is a grant id: 1 to 64 of `a-z`, `0-9` and `-`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `key` is a proposer key's id: 1 to 64 of letters, digits, `-` and `_`.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Terms {
    /// How long it stands, in milliseconds.
    pub fn max_ms(&self) -> i64 {
        (self.minutes.min(MAX_MINUTES) as i64) * 60_000
    }

    /// What is wrong with them (`buckets.read.terms`).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut bad = |path: &str, m: String| {
            out.push(Problem::error(codes::TERMS, m).at_path(path));
        };
        if self.space.is_empty() {
            bad("space", "the space is named".into());
        }
        if !valid_id(&self.grant) {
            bad("grant", "a grant id is 1 to 64 of a-z, 0-9 and -".into());
        }
        if !valid_key(&self.key) {
            bad("key", "the proposer key is named by its id".into());
        }
        if self.buckets.is_empty() {
            bad(
                "buckets",
                "a grant names a bucket, by role or by name".into(),
            );
        }
        if self.buckets.len() > NAMED_MAX || self.prefixes.len() > NAMED_MAX {
            bad(
                "buckets",
                format!("a grant names at most {NAMED_MAX} buckets and {NAMED_MAX} prefixes"),
            );
        }
        for (i, b) in self.buckets.iter().enumerate() {
            if let Named::Name(n) = b
                && !valid_bucket(n)
            {
                bad(&format!("buckets.{i}"), format!("{n} is not a bucket name"));
            }
        }
        for (i, p) in self.prefixes.iter().enumerate() {
            if p.is_empty() || p.len() > 1024 {
                bad(
                    &format!("prefixes.{i}"),
                    "a prefix is 1 to 1024 bytes; leave prefixes out for every key".into(),
                );
            } else if let Some(why) = crate::deny::denied(p, None) {
                bad(
                    &format!("prefixes.{i}"),
                    format!("{p} is under {why}: never read"),
                );
            }
        }
        if self.actions.is_empty() {
            bad(
                "actions",
                "a grant names what it may do: list, head, zip or bytes".into(),
            );
        }
        if self.minutes == 0 || self.minutes > MAX_MINUTES {
            bad(
                "minutes",
                format!("a grant stands 1 to {MAX_MINUTES} minutes (7 days)"),
            );
        }
        let l = &self.limits;
        for (name, got, max) in [
            ("list_pages", l.list_pages, LIST_PAGES_MAX),
            ("heads", l.heads, HEADS_MAX),
            ("zips", l.zips, ZIPS_MAX),
            ("bytes", l.bytes, BYTES_MAX),
        ] {
            if got > max {
                bad(
                    &format!("limits.{name}"),
                    format!("at most {max} a day, not {got}"),
                );
            }
        }
        out
    }

    /// Whether it lets its key do `action`.
    pub fn allows(&self, action: Action) -> bool {
        self.actions.contains(&action)
    }

    /// Whether it names bucket `name` of role `role`.
    pub fn names(&self, name: &str, role: Role) -> bool {
        self.buckets.iter().any(|b| b.names(name, role))
    }

    /// Whether `key` (or a listing's prefix) is under one of its prefixes; with none, every
    /// key is.
    pub fn covers(&self, key: &str) -> bool {
        self.prefixes.is_empty() || self.prefixes.iter().any(|p| key.starts_with(p.as_str()))
    }

    /// What it lets its key do, in lines, for its card and Settings.
    pub fn lines(&self) -> Vec<String> {
        let actions: Vec<&str> = self.actions.iter().map(|a| a.name()).collect();
        let buckets: Vec<String> = self.buckets.iter().map(Named::words).collect();
        let mut lines = vec![
            format!(
                "proposer key {} may {} in {}",
                self.key,
                actions.join(", "),
                buckets.join(", ")
            ),
            if self.prefixes.is_empty() {
                "every key, but the runtime's own, mail and private pages".into()
            } else {
                format!("only keys under {}", self.prefixes.join(", "))
            },
            format!(
                "for {} from its approval, then it ends",
                minutes_words(self.minutes)
            ),
            format!(
                "a day at most: {} list pages, {} heads, {} zip directories, {} read",
                self.limits.list_pages,
                self.limits.heads,
                self.limits.zips,
                bytes_words(self.limits.bytes)
            ),
        ];
        if self.allows(Action::Bytes) {
            lines.push(format!(
                "it may read objects' bytes, at most {} a read",
                bytes_words(RANGE_MAX)
            ));
        } else {
            lines.push("never an object's bytes: metadata and zip directories only".into());
        }
        lines
    }
}

/// Whether `name` is a bucket name: 3 to 63 of `a-z`, `0-9`, `-` and `.`, not starting or
/// ending with `-` or `.`.
pub fn valid_bucket(name: &str) -> bool {
    let b = name.as_bytes();
    (3..=63).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'.')
        && b.first().is_some_and(u8::is_ascii_alphanumeric)
        && b.last().is_some_and(u8::is_ascii_alphanumeric)
}

/// `n` minutes in words: `1 day`, `7 days`, `90 minutes`, `2 hours`.
pub fn minutes_words(n: u64) -> String {
    let plural = |n: u64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    if n > 0 && n % (24 * 60) == 0 {
        plural(n / (24 * 60), "day")
    } else if n > 0 && n % 60 == 0 {
        plural(n / 60, "hour")
    } else {
        plural(n, "minute")
    }
}

/// `n` bytes in words, binary units: `1 GiB`, `3 MiB`, `512 B`.
pub fn bytes_words(n: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
        ("B", 1),
    ];
    for (unit, size) in UNITS {
        if n >= size {
            let whole = n / size;
            let tenth = (n % size) * 10 / size;
            return if tenth == 0 || whole >= 100 {
                format!("{whole} {unit}")
            } else {
                format!("{whole}.{tenth} {unit}")
            };
        }
    }
    "0 B".into()
}

/// Which grant to revoke: the subject of the write `revoke`. On the wire: `{"space",
/// "grant"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revoke {
    pub space: String,
    pub grant: String,
}

impl Revoke {
    /// What is wrong with it (`buckets.read.terms`).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        if self.space.is_empty() {
            out.push(Problem::error(codes::TERMS, "the space is named").at_path("space"));
        }
        if !valid_id(&self.grant) {
            out.push(
                Problem::error(codes::TERMS, "a grant id is 1 to 64 of a-z, 0-9 and -")
                    .at_path("grant"),
            );
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn terms() -> Terms {
        Terms {
            space: "home-a".into(),
            grant: "read-1".into(),
            key: "a2f2545dfc56".into(),
            buckets: vec![Named::Role(Role::Imported)],
            prefixes: Vec::new(),
            actions: vec![Action::List, Action::Head, Action::Zip],
            minutes: DEFAULT_MINUTES,
            limits: Limits::default(),
        }
    }

    #[test]
    fn good_terms_check_and_read_in_lines() {
        let t = terms();
        assert!(t.check().is_empty(), "{}", t.check());
        let lines = t.lines();
        assert_eq!(
            lines[0],
            "proposer key a2f2545dfc56 may list, head, zip in the imported buckets"
        );
        assert!(lines[2].contains("1 day"), "{lines:?}");
        assert!(lines[3].contains("2000 list pages") && lines[3].contains("1 GiB"));
        assert!(lines[4].starts_with("never an object's bytes"));
    }

    #[test]
    fn a_default_time_and_limits_on_the_wire() {
        let t: Terms = serde_json::from_value(serde_json::json!({
            "space": "home-a", "grant": "read-1", "key": "k1",
            "buckets": [{"role": "imported"}, {"name": "photos-a"}],
            "actions": ["list", "zip"],
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(t.minutes, DEFAULT_MINUTES);
        assert_eq!(t.limits, Limits::default());
        assert!(t.names("photos-a", Role::Site));
        assert!(t.names("x-temp", Role::Imported));
        assert!(!t.names("x-temp", Role::Content));
        let v = serde_json::to_value(&t).unwrap_or_default();
        assert!(v.get("limits").is_none() && v.get("prefixes").is_none());
    }

    #[test]
    fn bad_terms_are_refused_each_where_it_is() {
        let mut t = terms();
        t.grant = "Read 1".into();
        t.buckets = vec![Named::Name("A_bucket".into())];
        t.prefixes = vec!["_pigeon/console/".into(), String::new()];
        t.actions.clear();
        t.minutes = MAX_MINUTES + 1;
        t.limits.bytes = BYTES_MAX + 1;
        let p = t.check();
        let paths: Vec<String> = p
            .iter()
            .filter_map(|p| match &p.at {
                Some(pigeon_kit::problem::Location::Path(s)) => Some(s.clone()),
                _ => None,
            })
            .collect();
        for at in [
            "grant",
            "buckets.0",
            "prefixes.0",
            "prefixes.1",
            "actions",
            "minutes",
            "limits.bytes",
        ] {
            assert!(paths.iter().any(|p| p == at), "{at}: {p}");
        }
    }

    #[test]
    fn prefixes_cover_keys_and_none_covers_all() {
        let mut t = terms();
        assert!(t.covers("a/b.zip"));
        t.prefixes = vec!["zips/".into()];
        assert!(t.covers("zips/a.zip"));
        assert!(!t.covers("a/b.zip"));
    }

    #[test]
    fn words() {
        assert_eq!(minutes_words(1440), "1 day");
        assert_eq!(minutes_words(10080), "7 days");
        assert_eq!(minutes_words(120), "2 hours");
        assert_eq!(minutes_words(90), "90 minutes");
        assert_eq!(bytes_words(3 << 20), "3 MiB");
        assert_eq!(bytes_words((3 << 20) + (1 << 19)), "3.5 MiB");
        assert_eq!(bytes_words(12), "12 B");
        assert_eq!(bytes_words(0), "0 B");
    }

    #[test]
    fn a_revocation_checks() {
        let r = Revoke {
            space: String::new(),
            grant: "-".into(),
        };
        assert_eq!(r.check().len(), 1, "only the empty space: `-` is an id");
        let r = Revoke {
            space: "home-a".into(),
            grant: "read-1".into(),
        };
        assert!(r.check().is_empty());
    }
}
