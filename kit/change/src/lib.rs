//! One subject for every approval (docs/design.md, "Approvals: one subject, one executor").
//!
//! A [`Subject`] is an addressed, typed change and the basis it was proposed on: what the
//! proposer observed ([`Observed`]), checked again before it runs. A [`Bundle`] is subjects in
//! order with one digest, approved in one ceremony.
//!
//! Digests are over meaning, not storage: [`canonical`] JSON (object keys sorted at every depth,
//! no whitespace; ported from the platform's approval module), hashed with SHA-256 under a
//! schema version and a kind. The text form is `v1:<64 hex>`; a change of encoding bumps
//! [`DIGEST_SCHEMA`], and old approvals expire rather than migrate.
//!
//! ```
//! use pigeon_kit_address::Address;
//! use pigeon_kit_change::{Observed, Subject};
//! use serde_json::json;
//!
//! let s = Subject::new(
//!     Address::new("home-a", "web.console", "mount"),
//!     json!({"mount": "subdomain", "subdomain": "console"}),
//! )
//! .observed("record", "v1:00");
//! let reordered = Subject::new(
//!     Address::new("home-a", "web.console", "mount"),
//!     json!({"subdomain": "console", "mount": "subdomain"}),
//! )
//! .observed("record", "v1:00");
//! assert_eq!(s.digest(), reordered.digest());       // keys' order is not meaning
//! assert!(s.digest().to_string().starts_with("v1:"));
//! ```
#![forbid(unsafe_code)]

use std::fmt;
use std::str::FromStr;

use pigeon_kit_address::Address;
use pigeon_kit_problem::{Next, Problem, Problems, codes};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// The digest schema this build writes. Bumped when the canonical encoding or the hashing
/// changes; a digest of another schema is never equal to one of this.
pub const DIGEST_SCHEMA: u32 = 1;

/// `v` with object keys sorted at every depth.
pub fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, inner)| (k.clone(), sorted(inner)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// JSON with object keys sorted at every depth, no whitespace: the form a digest is taken of.
///
/// Numbers are written as `serde_json` writes them, so `1` and `1.0` differ: a typed change
/// always serializes a field the same way.
pub fn canonical(v: &Value) -> String {
    serde_json::to_string(&sorted(v)).unwrap_or_default()
}

/// The canonical encoding of any serializable value.
pub fn encode<T: Serialize + ?Sized>(value: &T) -> Result<String, Problems> {
    Ok(canonical(&to_value(value)?))
}

/// `value` as JSON, or a `change.encoding` problem (a map with keys that are not strings).
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, Problems> {
    serde_json::to_value(value).map_err(|e| {
        Problems::one(Problem::error(
            codes::change::ENCODING,
            format!("the value has no canonical encoding: {e}"),
        ))
    })
}

/// A digest: SHA-256 over the canonical encoding, with its schema version.
///
/// Written `v1:<64 lowercase hex>`. The kind (`"subject"`, `"bundle"`, `"snapshot"`, …) is mixed
/// into the hash, so digests of different kinds of thing never collide.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest {
    schema: u32,
    hex: String,
}

impl Digest {
    /// The digest of `value` as a thing of `kind`, under [`DIGEST_SCHEMA`].
    pub fn of(kind: &str, value: &Value) -> Self {
        Self::of_text(kind, &canonical(value))
    }

    /// The digest of a serializable value as a thing of `kind`.
    pub fn of_typed<T: Serialize + ?Sized>(kind: &str, value: &T) -> Result<Self, Problems> {
        Ok(Self::of_text(kind, &encode(value)?))
    }

    /// The digest of an already canonical text.
    pub fn of_text(kind: &str, canonical_text: &str) -> Self {
        let mut h = Sha256::new();
        h.update(format!("pigeon.digest.v{DIGEST_SCHEMA}\n{kind}\n").as_bytes());
        h.update(canonical_text.as_bytes());
        Digest {
            schema: DIGEST_SCHEMA,
            hex: hex::encode(h.finalize()),
        }
    }

    /// The schema it was taken under.
    pub fn schema(&self) -> u32 {
        self.schema
    }

    /// The SHA-256, as 64 lowercase hex digits.
    pub fn hex(&self) -> &str {
        &self.hex
    }

    /// Whether it was taken under the schema this build writes.
    pub fn is_current(&self) -> bool {
        self.schema == DIGEST_SCHEMA
    }

    /// Parses `v<schema>:<64 hex>`.
    pub fn parse(s: &str) -> Result<Self, Problems> {
        let bad = || {
            Problems::one(
                Problem::error(
                    codes::change::DIGEST,
                    format!("`{s}` is not a digest: write v1: and 64 lowercase hex digits"),
                )
                .with("digest", s),
            )
        };
        let (schema, hex) = s
            .strip_prefix('v')
            .and_then(|r| r.split_once(':'))
            .ok_or_else(bad)?;
        let schema: u32 = schema.parse().map_err(|_| bad())?;
        if schema == 0
            || hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(bad());
        }
        Ok(Digest {
            schema,
            hex: hex.to_owned(),
        })
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}:{}", self.schema, self.hex)
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({self})")
    }
}

impl FromStr for Digest {
    type Err = Problems;
    fn from_str(s: &str) -> Result<Self, Problems> {
        Digest::parse(s)
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Digest::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Something the proposer saw, checked again before the change runs: "the space changed since
/// you approved" when it no longer holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    /// What was observed, in the write's own words: `record`, `account.workers`, `branch.main`.
    pub what: String,
    /// Its digest when observed: a [`Digest`]'s text, a commit id, an ETag; any stable text.
    pub digest: String,
}

impl Observed {
    pub fn new(what: impl Into<String>, digest: impl Into<String>) -> Self {
        Observed {
            what: what.into(),
            digest: digest.into(),
        }
    }
}

/// An addressed change: one write, in one space, with what it was proposed on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subject {
    /// The space, capability and write.
    pub to: Address,
    /// The change, typed by the write's declaration (its `change_schema`).
    pub change: Value,
    /// What the proposer observed.
    #[serde(default)]
    pub basis: Vec<Observed>,
}

impl Subject {
    /// A subject with no basis yet.
    pub fn new(to: Address, change: Value) -> Self {
        Subject {
            to,
            change,
            basis: Vec::new(),
        }
    }

    /// A subject whose change is a typed value.
    pub fn typed<T: Serialize + ?Sized>(to: Address, change: &T) -> Result<Self, Problems> {
        Ok(Subject::new(to, to_value(change)?))
    }

    /// Adds something observed.
    pub fn observed(mut self, what: impl Into<String>, digest: impl Into<String>) -> Self {
        self.basis.push(Observed::new(what, digest));
        self
    }

    /// Its digest: over the address, the change and the basis, as kind `subject`.
    pub fn digest(&self) -> Digest {
        Digest::of("subject", &self.value())
    }

    fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// The change, decoded as `T`.
    pub fn change_as<T: serde::de::DeserializeOwned>(&self) -> Result<T, Problems> {
        serde_json::from_value(self.change.clone()).map_err(|e| {
            Problems::one(
                Problem::error(
                    codes::change::ENCODING,
                    format!("the change does not decode: {e}"),
                )
                .at_path("change"),
            )
        })
    }

    /// Observations in `now` that differ from this basis (by `what`), each an
    /// `approval.stale` problem with what was observed and what is so now. Observations the
    /// basis has but `now` lacks are stale too.
    pub fn stale(&self, now: &[Observed]) -> Problems {
        let mut out = Problems::new();
        for (i, seen) in self.basis.iter().enumerate() {
            let current = now.iter().find(|o| o.what == seen.what);
            if current.is_none_or(|c| c.digest != seen.digest) {
                out.push(
                    Problem::error(
                        codes::approval::STALE,
                        format!("{} changed since it was proposed", seen.what),
                    )
                    .at_path(format!("basis.{i}"))
                    .with("what", seen.what.as_str())
                    .with("expected", seen.digest.as_str())
                    .with(
                        "observed",
                        current.map_or(Value::Null, |c| Value::String(c.digest.clone())),
                    ),
                );
            }
        }
        out
    }
}

/// Subjects in order, approved together with one digest and one ceremony.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bundle(pub Vec<Subject>);

impl Bundle {
    /// The bundle's digest: over the list in order, as kind `bundle`.
    pub fn digest(&self) -> Digest {
        Digest::of(
            "bundle",
            &serde_json::to_value(&self.0).unwrap_or(Value::Null),
        )
    }

    /// Each subject's own digest, in order.
    pub fn digests(&self) -> Vec<Digest> {
        self.0.iter().map(Subject::digest).collect()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<Subject>> for Bundle {
    fn from(v: Vec<Subject>) -> Self {
        Bundle(v)
    }
}

/// A problem's [`Next::Propose`] for `subjects`.
pub fn propose(subjects: &[Subject]) -> Next {
    Next::Propose(serde_json::to_value(subjects).unwrap_or(Value::Array(Vec::new())))
}

/// The subjects a [`Next::Propose`] holds; `None` for any other next step.
pub fn proposed(next: &Next) -> Option<Result<Vec<Subject>, Problems>> {
    match next {
        Next::Propose(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
            Problems::one(Problem::error(
                codes::change::ENCODING,
                format!("the proposal does not hold subjects: {e}"),
            ))
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_sorts_every_depth() {
        let v = json!({"b": [{"z": 1, "a": 2}], "a": {"y": null, "x": "é"}});
        assert_eq!(
            canonical(&v),
            r#"{"a":{"x":"é","y":null},"b":[{"a":2,"z":1}]}"#
        );
        assert_eq!(
            encode(&vec![3, 1]).unwrap(),
            "[3,1]",
            "arrays keep their order"
        );
    }

    /// Golden digests: changing the encoding or hashing shows here, and needs a new schema.
    #[test]
    fn golden_digests() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../fixtures/digests.json")).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let value = &case["value"];
            assert_eq!(canonical(value), case["canonical"].as_str().unwrap());
            let kind = case["kind"].as_str().unwrap();
            assert_eq!(
                Digest::of(kind, value).to_string(),
                case["digest"].as_str().unwrap(),
                "{kind} {value}"
            );
        }
    }

    #[test]
    fn digests_parse_and_separate_kinds() {
        let d = Digest::of("subject", &json!({}));
        assert_eq!(Digest::parse(&d.to_string()).unwrap(), d);
        assert_ne!(d, Digest::of("bundle", &json!({})));
        assert!(d.is_current());
        for bad in [
            "",
            "v1",
            "v1:abc",
            "1:00",
            "v0:",
            &format!("v1:{}", "A".repeat(64)),
        ] {
            assert_eq!(
                Digest::parse(bad).unwrap_err().codes(),
                ["change.digest"],
                "{bad}"
            );
        }
        let v2 = Digest::parse(&format!("v2:{}", "0".repeat(64))).unwrap();
        assert!(!v2.is_current());
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(serde_json::from_value::<Digest>(json).unwrap(), d);
    }

    #[test]
    fn subjects_bundles_and_staleness() {
        let to = Address::new("home-a", "spaces", "set");
        let s = Subject::new(to.clone(), json!({"pin": "^1"})).observed("record", "v1:aa");
        let t = Subject::new(to, json!({"pin": "^2"})).observed("record", "v1:aa");
        assert_ne!(s.digest(), t.digest());
        let one = Bundle(vec![s.clone(), t.clone()]);
        let other = Bundle(vec![t.clone(), s.clone()]);
        assert_ne!(one.digest(), other.digest(), "order is meaning in a bundle");
        assert_eq!(one.digests(), vec![s.digest(), t.digest()]);

        assert!(s.stale(&[Observed::new("record", "v1:aa")]).is_empty());
        let stale = s.stale(&[Observed::new("record", "v1:bb")]);
        assert_eq!(stale.codes(), ["approval.stale"]);
        let p = stale.iter().next().unwrap();
        assert_eq!(p.data["expected"], "v1:aa");
        assert_eq!(p.data["observed"], "v1:bb");
        assert_eq!(s.stale(&[]).codes(), ["approval.stale"]);

        let next = propose(std::slice::from_ref(&s));
        assert_eq!(proposed(&next).unwrap().unwrap(), vec![s.clone()]);
        assert!(proposed(&Next::AskPerson).is_none());
        let wire = serde_json::to_value(&s).unwrap();
        assert_eq!(
            wire,
            json!({
                "to": {"space": {"id": "home-a"}, "capability": "spaces", "tool": "set"},
                "change": {"pin": "^1"},
                "basis": [{"what": "record", "digest": "v1:aa"}]
            })
        );
        #[derive(Deserialize, Debug, PartialEq)]
        struct Pin {
            pin: String,
        }
        assert_eq!(s.change_as::<Pin>().unwrap().pin, "^1");
        assert!(s.change_as::<Vec<u8>>().is_err());
    }
}
