//! Presets: grants of a known shape, built from a few answers.
//!
//! `digitalocean` is today's one hard-coded grant (`pigeon_core::approval_grant`), made a
//! preset of the general grant: a DigitalOcean import into one space, through one connection,
//! of an exact set of keys (in any order; never a prefix), live or a dry run, with or without
//! keeping archives, within a live-byte cap, a cost bound and optionally a time limit, for at
//! most a day and three uses. Its limits are the platform's.

use std::collections::BTreeMap;

use pigeon_kit::address::SpaceRef;
use pigeon_kit::env::{DAY_MS, Duration};
use pigeon_kit::problem::{Problem, Problems, codes};
use pigeon_policy::AddressPattern;
use serde::Deserialize;
use serde_json::json;

use crate::{Allow, Delegation, Grant, Limit, Quantity};

/// The write a DigitalOcean import grant covers.
pub const DIGITALOCEAN_WRITE: &str = "buckets.import.start";
/// The longest a DigitalOcean grant lasts: a day.
pub const DIGITALOCEAN_TTL_MS: i64 = DAY_MS;
/// Its most uses.
pub const DIGITALOCEAN_USES: u32 = 3;
/// Its most exact keys.
pub const DIGITALOCEAN_KEYS: usize = 1000;
/// Its most cost per run, in US dollars.
pub const DIGITALOCEAN_USD: f64 = 100.0;

/// A preset and its answers: `{"preset": "digitalocean", …}`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "preset", rename_all = "snake_case")]
pub enum Preset {
    Digitalocean(DigitalOcean),
}

impl Preset {
    /// The grant it makes, at `now_ms`, or why it may not be made.
    pub fn grant(&self, now_ms: i64) -> Result<Grant, Problems> {
        match self {
            Preset::Digitalocean(d) => d.grant(now_ms),
        }
    }
}

fn space_of<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SpaceRef, D::Error> {
    let text = String::deserialize(d)?;
    SpaceRef::parse(&text).map_err(|_| serde::de::Error::custom(format!("`{text}` is not a space")))
}

/// The answers for a DigitalOcean import grant.
#[derive(Clone, Debug, Deserialize)]
pub struct DigitalOcean {
    pub id: String,
    pub person: String,
    #[serde(deserialize_with = "space_of")]
    pub space: SpaceRef,
    pub delegate: String,
    /// The one connection the import reads through.
    pub connection: String,
    /// The exact keys.
    pub keys: Vec<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub keep_archives: bool,
    /// The most a live run writes.
    pub max_live_bytes: Quantity,
    /// The most a run's cost bound may be, in US dollars.
    pub cost_usd: f64,
    /// The most minutes a run may last, when limited.
    #[serde(default)]
    pub max_minutes: Option<u32>,
    #[serde(default = "one")]
    pub uses: u32,
    pub expires_ms: i64,
    #[serde(default)]
    pub hold: Option<Duration>,
}

fn one() -> u32 {
    1
}

impl DigitalOcean {
    /// The grant, checked against the platform's limits.
    pub fn grant(&self, now_ms: i64) -> Result<Grant, Problems> {
        let mut out = Problems::new();
        let mut bad = |at: &str, m: String| {
            out.push(Problem::error(codes::approval::GRANT, m).at_path(at.to_owned()));
        };
        let mut keys = self.keys.clone();
        keys.sort();
        keys.dedup();
        if keys.is_empty() {
            bad(
                "keys",
                "the grant must name the exact keys; a prefix is never delegated".into(),
            );
        }
        if keys.len() > DIGITALOCEAN_KEYS {
            bad(
                "keys",
                format!("a grant names at most {DIGITALOCEAN_KEYS} keys"),
            );
        }
        if keys.iter().any(|k| k.is_empty() || k.len() > 1024) {
            bad("keys", "each key is 1 to 1024 bytes".into());
        }
        if self.connection.trim().is_empty() || self.connection.len() > 200 {
            bad("connection", "the grant must name one connection".into());
        }
        if self.max_live_bytes.0 <= 0.0 {
            bad(
                "max_live_bytes",
                "max_live_bytes must be more than 0".into(),
            );
        }
        if !self.cost_usd.is_finite() || self.cost_usd <= 0.0 || self.cost_usd > DIGITALOCEAN_USD {
            bad(
                "cost_usd",
                format!("cost_usd must be more than 0 and at most {DIGITALOCEAN_USD}"),
            );
        }
        if self.max_minutes.is_some_and(|m| m == 0 || m > 24 * 60) {
            bad("max_minutes", "max_minutes is 1 to 1440".into());
        }
        if self.uses == 0 || self.uses > DIGITALOCEAN_USES {
            bad("uses", format!("a grant has 1 to {DIGITALOCEAN_USES} uses"));
        }
        if self.expires_ms > now_ms.saturating_add(DIGITALOCEAN_TTL_MS) {
            bad("expires_ms", "this grant lasts at most 24 hours".into());
        }
        out.check()?;
        let equals = |v| Limit {
            equals: Some(v),
            ..Limit::default()
        };
        let max = |q: f64| Limit {
            max: Some(Quantity(q)),
            ..Limit::default()
        };
        let mut limits = BTreeMap::from([
            ("provider".to_owned(), equals(json!("digitalocean"))),
            ("connection".to_owned(), equals(json!(self.connection))),
            ("keys".to_owned(), equals(json!(keys))),
            ("dry_run".to_owned(), equals(json!(self.dry_run))),
            (
                "keep_archives".to_owned(),
                equals(json!(self.keep_archives)),
            ),
            ("cost_usd".to_owned(), max(self.cost_usd)),
        ]);
        if !self.dry_run {
            limits.insert("max_live_bytes".into(), max(self.max_live_bytes.0));
        }
        if let Some(m) = self.max_minutes {
            limits.insert("max_minutes".into(), max(f64::from(m)));
        }
        let g = Grant {
            id: self.id.clone(),
            person: self.person.clone(),
            space: self.space.clone(),
            delegate: self.delegate.clone(),
            allow: vec![Allow {
                address: AddressPattern::parse(DIGITALOCEAN_WRITE)?,
                limits,
                expose: false,
            }],
            created_ms: now_ms,
            expires_ms: self.expires_ms,
            uses_left: self.uses,
            used: Vec::new(),
            used_ms: Vec::new(),
            revoked_ms: None,
            revoked_by: None,
            rules: Delegation {
                hold: self.hold,
                ..Delegation::default()
            },
        };
        g.validate(now_ms).check()?;
        Ok(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::env::HOUR_MS;

    #[test]
    fn todays_limits_hold() {
        let now = 1_796_378_400_000;
        let base = json!({
            "preset": "digitalocean", "id": "grant-1", "person": "person-b", "space": "home-a",
            "delegate": "ai-agent:executor", "connection": "conn-1",
            "keys": ["example/takeout-2025-12-29/b.zip", "example/takeout-2025-12-29/a.zip"],
            "max_live_bytes": "500 GB", "cost_usd": 50, "expires_ms": now + HOUR_MS
        });
        let p: Preset = serde_json::from_value(base.clone()).unwrap();
        let g = p.grant(now).unwrap();
        assert_eq!(
            g.allow[0].limits["keys"].equals.as_ref().unwrap()[0],
            "example/takeout-2025-12-29/a.zip"
        );
        let mut over = base;
        over["cost_usd"] = json!(150);
        over["uses"] = json!(4);
        over["expires_ms"] = json!(now + 2 * DAY_MS);
        let p: Preset = serde_json::from_value(over).unwrap();
        assert_eq!(p.grant(now).unwrap_err().len(), 3);
    }
}
