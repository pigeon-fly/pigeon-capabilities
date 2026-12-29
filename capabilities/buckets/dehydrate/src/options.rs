//! The selection's options (0.1.1): where the space's blobs are in Backblaze B2 (`sources`, the
//! source map with each B2 bucket's region), the Worker secrets of each B2 account's read key
//! and lock key (`keys`, named, never filled), and the rules' policy. The host reads them to
//! start a job ([`Selected::job_sources`]) and to sign its B2 requests; the host's planning
//! checks them ([`selected`]) before a space is planned.
//!
//! ```toml
//! [capabilities."buckets.dehydrate"]
//! pin = "^0.1"
//!
//! [capabilities."buckets.dehydrate".options]
//! min_lock_days = 90
//! grace_days = 7
//!
//! [[capabilities."buckets.dehydrate".options.sources]]
//! from_account = "r2:home-a"
//! from_bucket = "home-a-temp-photos-a"
//! to_account = "backblaze:home-a"
//! to_bucket = "photos-copy-a"
//! to_prefix = "from-r2/"
//! region = "us-west-004"
//!
//! [[capabilities."buckets.dehydrate".options.keys]]
//! account = "backblaze:home-a"
//! read_key_id = "${DEHYDRATE_READ_KEY_ID}"
//! read_secret = "${DEHYDRATE_READ_SECRET}"
//! lock_key_id = "${DEHYDRATE_LOCK_KEY_ID}"
//! lock_secret = "${DEHYDRATE_LOCK_SECRET}"
//! ```
//!
//! The secrets are nested in `keys`, so the host's `${NAME}` substitution (top-level options
//! only) never fills them: the Worker reads each by its name when a run needs it.

use std::collections::BTreeMap;

use pigeon_content_dehydrate::{ACCOUNT_PREFIX, Level, Policy, Rule, SourceMap, To};
use pigeon_kit::{OptionSpec, Problem, Problems};
use serde_json::{Map, Value};

use crate::codes;
use crate::job::MAX_MINUTES;

/// A secret's option value: `${NAME}`.
const SECRET_PATTERN: &str = r"\$\{[A-Z_]{1,64}\}";

/// The selection's options, as the catalogue checks them.
pub fn options() -> Vec<OptionSpec> {
    let text = |name: &str, label: &str, hint: &str| {
        OptionSpec::string(name)
            .label(label)
            .hint(hint)
            .max_len(1024)
            .mono()
    };
    let secret = |name: &str, label: &str, hint: &str| {
        OptionSpec::string(name)
            .label(label)
            .hint(hint)
            .pattern(SECRET_PATTERN)
            .mono()
    };
    vec![
        OptionSpec::rows(
            "sources",
            vec![
                text(
                    "from_account",
                    "Seen in account",
                    "The account the content index saw the objects in, such as r2:home-a.",
                ),
                text("from_bucket", "Seen in bucket", "The bucket the objects were seen in."),
                text(
                    "from_prefix",
                    "Seen under",
                    "Only the keys under this prefix; unset: all.",
                )
                .optional(),
                text(
                    "to_account",
                    "Copy's account",
                    "The B2 account holding the copy, such as backblaze:home-a.",
                )
                .pattern(r"backblaze:[A-Za-z0-9._-]{1,128}"),
                text("to_bucket", "Copy's bucket", "The B2 bucket holding the copy.")
                    .pattern(r"[A-Za-z0-9-]{6,63}"),
                text(
                    "to_prefix",
                    "Copy's prefix",
                    "Where the keys are in the B2 bucket, as buckets.export copied them.",
                )
                .optional(),
                text("region", "Region", "The B2 bucket's region, such as us-west-004.")
                    .pattern(r"[a-z0-9-]{1,64}"),
            ],
        )
        .label("Sources")
        .hint("Where the space's blobs are in Backblaze B2: one row per bucket the index saw.")
        .optional(),
        OptionSpec::rows(
            "exported",
            vec![
                text(
                    "account",
                    "Copy's account",
                    "The B2 account holding the copy, such as backblaze:home-a.",
                )
                .pattern(r"backblaze:[A-Za-z0-9._-]{1,128}"),
                text("bucket", "Copy's bucket", "The B2 bucket buckets.export copied into.")
                    .pattern(r"[A-Za-z0-9-]{6,63}"),
                text("prefix", "Copy's prefix", "The export's prefix in the B2 bucket.")
                    .optional(),
                text("region", "Region", "The B2 bucket's region, such as us-west-004.")
                    .pattern(r"[a-z0-9-]{1,64}"),
            ],
        )
        .label("Exported to")
        .hint(
            "Where buckets.export copied the space's data bucket, key for key: one row at most. \
             Every blob is looked for there, before any source.",
        )
        .optional(),
        OptionSpec::rows(
            "keys",
            vec![
                text(
                    "account",
                    "Account",
                    "The B2 account, as a source's to_account names it.",
                )
                .pattern(r"backblaze:[A-Za-z0-9._-]{1,128}"),
                secret(
                    "read_key_id",
                    "Read key id secret",
                    "The Worker secret holding the read-only key's id, as ${DEHYDRATE_READ_KEY_ID}.",
                ),
                secret(
                    "read_secret",
                    "Read key secret",
                    "The Worker secret holding the read-only key's secret.",
                ),
                secret(
                    "lock_key_id",
                    "Lock key id secret",
                    "The Worker secret holding the lock key's id (listFiles, readFiles, readFileRetentions, writeFileRetentions).",
                )
                .optional(),
                secret(
                    "lock_secret",
                    "Lock key secret",
                    "The Worker secret holding the lock key's secret.",
                )
                .optional(),
            ],
        )
        .key("account")
        .label("Keys")
        .hint("Each B2 account's read key and lock key, as Worker secrets."),
        OptionSpec::enumeration("require", &["hashed", "sized"])
            .label("Proof required")
            .hint("hashed: the copy read back and hashed (the default); sized: a HEAD's size.")
            .optional(),
        OptionSpec::count("min_lock_days")
            .label("Lock days")
            .hint("How long a copy must be locked from now, at least: 90 unless set.")
            .min(1)
            .max(3650)
            .optional(),
        OptionSpec::count("grace_days")
            .label("Grace days")
            .hint(
                "How long a tombstone waits before a purge: 7 unless set. 0 only for a shorten: \
                 a tombstone run needs at least 1.",
            )
            .min(0)
            .max(365)
            .optional(),
        OptionSpec::bool("require_rendition")
            .label("Only with a lighter copy")
            .hint(
                "Only a file whose checked lighter copy (media.transcode) the space's bucket \
                 holds leaves it; every other file stays.",
            )
            .default(false),
        OptionSpec::count("max_minutes")
            .label("Approved minutes")
            .hint("How long a start is approved for, at most 7 days (10080). Unset: 10 hours.")
            .min(1)
            .max(MAX_MINUTES)
            .optional(),
    ]
}

/// The approved minutes a start gets when the selection names none: 10 hours.
pub const DEFAULT_MINUTES: u64 = 600;

/// The Worker secrets of one B2 account's keys, by name (never their values).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountKeys {
    /// `backblaze:<label>`.
    pub account: String,
    pub read_key_id: String,
    pub read_secret: String,
    pub lock_key_id: Option<String>,
    pub lock_secret: Option<String>,
}

impl AccountKeys {
    /// Every secret it names, by option.
    pub fn names(&self) -> Vec<(&'static str, &str)> {
        let mut out = vec![
            ("read_key_id", self.read_key_id.as_str()),
            ("read_secret", self.read_secret.as_str()),
        ];
        if let Some(n) = &self.lock_key_id {
            out.push(("lock_key_id", n));
        }
        if let Some(n) = &self.lock_secret {
            out.push(("lock_secret", n));
        }
        out
    }

    /// The account's label (`home-a` of `backblaze:home-a`).
    pub fn label(&self) -> &str {
        self.account
            .strip_prefix(ACCOUNT_PREFIX)
            .unwrap_or(&self.account)
    }
}

/// What a selection says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub sources: SourceMap,
    /// Each B2 account's region (every rule to it names the same one).
    pub regions: BTreeMap<String, String>,
    pub keys: Vec<AccountKeys>,
    pub policy: Policy,
    pub max_minutes: u64,
}

impl Selected {
    /// The keys of `account`.
    pub fn keys_of(&self, account: &str) -> Option<&AccountKeys> {
        self.keys.iter().find(|k| k.account == account)
    }

    /// The region of B2 account `account`.
    pub fn region_of(&self, account: &str) -> Option<&str> {
        self.regions.get(account).map(String::as_str)
    }

    /// Every B2 copy the map names: account, bucket and prefix, each once.
    pub fn copies(&self) -> Vec<(String, String, String)> {
        let mut out: Vec<(String, String, String)> = self
            .sources
            .rules
            .iter()
            .map(|r| &r.to)
            .chain(&self.sources.exported)
            .map(|to| (to.account.clone(), to.bucket.clone(), to.prefix.clone()))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

fn text(row: &Value, name: &str) -> String {
    row.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

/// The secret a `${NAME}` value names.
fn secret_name(v: &str) -> Option<String> {
    let name = v.strip_prefix("${")?.strip_suffix('}')?;
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
        .then(|| name.to_owned())
}

/// The selection's options read (`buckets.dehydrate.job` for what does not hold, at the
/// option's path; the map's and policy's own codes for theirs): the source map, each B2
/// account's region and keys (a read key for each, both halves of a lock key or neither, each
/// secret named apart), and the policy.
pub fn selected(options: &Map<String, Value>) -> Result<Selected, Problems> {
    let mut out = Problems::new();
    let mut bad = |at: String, m: String| out.push(Problem::error(codes::JOB, m).at_path(at));
    let rows = |name: &str| -> Vec<Value> {
        match options.get(name) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Object(o)) => o
                .iter()
                .map(|(k, v)| {
                    let mut row = v.as_object().cloned().unwrap_or_default();
                    row.entry("account").or_insert(Value::String(k.clone()));
                    Value::Object(row)
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let mut rules = Vec::new();
    let mut regions: BTreeMap<String, String> = BTreeMap::new();
    for (i, row) in rows("sources").iter().enumerate() {
        let to_account = text(row, "to_account");
        let region = text(row, "region");
        if region.is_empty() {
            bad(
                format!("sources.{i}.region"),
                "each source names its B2 bucket's region".into(),
            );
        }
        match regions.get(&to_account) {
            Some(r) if *r != region => bad(
                format!("sources.{i}.region"),
                format!("{to_account} is in region {r} by an earlier source, not {region}"),
            ),
            _ => {
                regions.insert(to_account.clone(), region);
            }
        }
        rules.push(Rule {
            from_account: text(row, "from_account"),
            from_bucket: text(row, "from_bucket"),
            from_prefix: text(row, "from_prefix"),
            to: To {
                account: to_account,
                bucket: text(row, "to_bucket"),
                prefix: text(row, "to_prefix"),
            },
        });
    }
    let rows_exported = rows("exported");
    if rows_exported.len() > 1 {
        bad("exported".into(), "one row at most".into());
    }
    let exported = rows_exported.first().map(|row| {
        let account = text(row, "account");
        let region = text(row, "region");
        match regions.get(&account) {
            Some(r) if *r != region => bad(
                "exported.0.region".into(),
                format!("{account} is in region {r} by a source, not {region}"),
            ),
            _ if region.is_empty() => bad(
                "exported.0.region".into(),
                "it names its B2 bucket's region".into(),
            ),
            _ => {
                regions.insert(account.clone(), region);
            }
        }
        To {
            account,
            bucket: text(row, "bucket"),
            prefix: text(row, "prefix"),
        }
    });
    let sources = SourceMap { rules, exported };
    let mut keys = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for (i, row) in rows("keys").iter().enumerate() {
        let account = text(row, "account");
        if keys.iter().any(|k: &AccountKeys| k.account == account) {
            bad(
                format!("keys.{i}.account"),
                format!("{account} has keys in an earlier row"),
            );
        }
        let mut name = |option: &str, required: bool| -> Option<String> {
            let v = text(row, option);
            if v.is_empty() {
                if required {
                    bad(
                        format!("keys.{i}.{option}"),
                        format!("{account}'s {option}, as \"${{NAME}}\""),
                    );
                }
                return None;
            }
            match secret_name(&v) {
                Some(n) => {
                    if names.contains(&n) {
                        bad(
                            format!("keys.{i}.{option}"),
                            format!(
                                "${{{n}}} is named twice: each half of each key is a secret of its own"
                            ),
                        );
                    }
                    names.push(n.clone());
                    Some(n)
                }
                None => {
                    bad(
                        format!("keys.{i}.{option}"),
                        format!("{option} names a Worker secret, as \"${{NAME}}\""),
                    );
                    None
                }
            }
        };
        let read_key_id = name("read_key_id", true);
        let read_secret = name("read_secret", true);
        let lock_key_id = name("lock_key_id", false);
        let lock_secret = name("lock_secret", false);
        if lock_key_id.is_some() != lock_secret.is_some() {
            bad(
                format!("keys.{i}"),
                "a lock key is named whole (lock_key_id and lock_secret) or not at all".into(),
            );
        }
        if let (Some(read_key_id), Some(read_secret)) = (read_key_id, read_secret) {
            keys.push(AccountKeys {
                account,
                read_key_id,
                read_secret,
                lock_key_id,
                lock_secret,
            });
        }
    }
    for account in regions.keys() {
        if !keys.iter().any(|k| &k.account == account) {
            bad(
                "keys".into(),
                format!("{account} has no keys row: name its read key's secrets"),
            );
        }
    }
    let count = |name: &str, default: u64| -> u64 {
        options.get(name).and_then(Value::as_u64).unwrap_or(default)
    };
    let policy = Policy {
        require: match options.get("require").and_then(Value::as_str) {
            Some("sized") => Level::Sized,
            _ => Level::Hashed,
        },
        min_lock_days: u32::try_from(count("min_lock_days", 90)).unwrap_or(u32::MAX),
        grace_days: u32::try_from(count("grace_days", 7)).unwrap_or(u32::MAX),
        require_rendition: options
            .get("require_rendition")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    let max_minutes = count("max_minutes", DEFAULT_MINUTES);
    out.extend(sources.check().under("sources"));
    out.extend(policy.check());
    if !(1..=MAX_MINUTES).contains(&max_minutes) {
        out.push(
            Problem::error(codes::JOB, format!("1 to {MAX_MINUTES} minutes"))
                .at_path("max_minutes"),
        );
    }
    if out.has_errors() {
        return Err(out);
    }
    Ok(Selected {
        sources,
        regions,
        keys,
        policy,
        max_minutes,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    pub(crate) fn options_value() -> Value {
        json!({
            "sources": [{
                "from_account": "r2:home-a",
                "from_bucket": "home-a-temp-photos-a",
                "to_account": "backblaze:home-a",
                "to_bucket": "photos-copy-a",
                "to_prefix": "from-r2/",
                "region": "us-west-004"
            }],
            "keys": [{
                "account": "backblaze:home-a",
                "read_key_id": "${DEHYDRATE_READ_KEY_ID}",
                "read_secret": "${DEHYDRATE_READ_SECRET}",
                "lock_key_id": "${DEHYDRATE_LOCK_KEY_ID}",
                "lock_secret": "${DEHYDRATE_LOCK_SECRET}"
            }],
            "grace_days": 14
        })
    }

    #[test]
    fn a_selection_reads_into_a_map_keys_and_a_policy() {
        let v = options_value();
        assert!(
            pigeon_kit::options::validate(&options(), &v).is_empty(),
            "{}",
            pigeon_kit::options::validate(&options(), &v)
        );
        let s = selected(v.as_object().unwrap()).unwrap();
        assert_eq!(s.sources.rules.len(), 1);
        assert_eq!(s.sources.rules[0].to.prefix, "from-r2/");
        assert_eq!(s.region_of("backblaze:home-a"), Some("us-west-004"));
        let k = s.keys_of("backblaze:home-a").unwrap();
        assert_eq!(k.read_key_id, "DEHYDRATE_READ_KEY_ID");
        assert_eq!(k.lock_secret.as_deref(), Some("DEHYDRATE_LOCK_SECRET"));
        assert_eq!(k.label(), "home-a");
        assert_eq!(s.policy.min_lock_days, 90);
        assert_eq!(s.policy.grace_days, 14);
        assert_eq!(s.max_minutes, DEFAULT_MINUTES);
        assert_eq!(s.copies().len(), 1);
    }

    #[test]
    fn a_selection_may_name_where_its_bucket_was_exported() {
        let mut v = options_value();
        v["exported"] = json!([{
            "account": "backblaze:home-a", "bucket": "home-a-copy", "region": "us-west-004"
        }]);
        v.as_object_mut().unwrap().remove("sources");
        assert!(pigeon_kit::options::validate(&options(), &v).is_empty());
        let s = selected(v.as_object().unwrap()).unwrap();
        assert!(s.sources.rules.is_empty());
        assert_eq!(s.region_of("backblaze:home-a"), Some("us-west-004"));
        assert_eq!(
            s.copies(),
            vec![(
                "backblaze:home-a".into(),
                "home-a-copy".into(),
                String::new()
            )]
        );
        // One bucket at most, and its account's key is named.
        let row = v["exported"][0].clone();
        v["exported"].as_array_mut().unwrap().push(row);
        assert!(selected(v.as_object().unwrap()).is_err());
        v["exported"].as_array_mut().unwrap().pop();
        v["exported"][0]["account"] = json!("backblaze:home-b");
        assert!(selected(v.as_object().unwrap()).is_err());
    }

    #[test]
    fn a_selection_may_ask_for_a_lighter_copy() {
        let mut v = options_value();
        assert!(
            !selected(v.as_object().unwrap())
                .unwrap()
                .policy
                .require_rendition
        );
        v["require_rendition"] = json!(true);
        v["min_lock_days"] = json!(365);
        assert!(pigeon_kit::options::validate(&options(), &v).is_empty());
        let p = selected(v.as_object().unwrap()).unwrap().policy;
        assert!(p.require_rendition);
        assert_eq!(p.min_lock_days, 365);
        v["require_rendition"] = json!("yes");
        assert!(!pigeon_kit::options::validate(&options(), &v).is_empty());
    }

    #[test]
    fn a_selection_may_name_no_grace() {
        let mut v = options_value();
        v["grace_days"] = json!(0);
        assert!(pigeon_kit::options::validate(&options(), &v).is_empty());
        assert_eq!(
            selected(v.as_object().unwrap()).unwrap().policy.grace_days,
            0
        );
        v["grace_days"] = json!(366);
        assert!(!pigeon_kit::options::validate(&options(), &v).is_empty());
    }

    #[test]
    fn what_does_not_hold_is_said_where() {
        let mut v = options_value();
        v["keys"][0]["read_secret"] = json!("${DEHYDRATE_READ_KEY_ID}");
        v["keys"][0]["lock_secret"] = Value::Null;
        let e = selected(v.as_object().unwrap()).unwrap_err().to_string();
        assert!(e.contains("named twice"), "{e}");
        assert!(e.contains("named whole"), "{e}");
        let mut v = options_value();
        v["keys"] = json!([]);
        let e = selected(v.as_object().unwrap()).unwrap_err().to_string();
        assert!(e.contains("has no keys row"), "{e}");
        let mut v = options_value();
        v["sources"][0]["to_account"] = json!("r2:home-a");
        assert!(selected(v.as_object().unwrap()).is_err());
        let mut v = options_value();
        v["min_lock_days"] = json!(0);
        assert!(selected(v.as_object().unwrap()).is_err());
    }
}
