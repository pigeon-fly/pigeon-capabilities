//! Delegations: a registry hands a label to a zone lender (plan.md L, "The delegation
//! statement").
//!
//! A registration (the registry's `[[lend]]` row) names in `delegate` which space may lend its
//! label, under which zone, for what. The registry's Worker signs one [`Delegation`] per
//! `delegate` row with its lending key ([`sign`], the same Ed25519 key and primitives as the
//! lend signature in [`crate::lend`]) and serves them as [`Statements`] through the shared
//! read `spaces.names.delegations`. The zone lender verifies them against the registry's key
//! it pins ([`Statements::verify`]) and serves a row only while one covers it
//! ([`check_delegated`], [`LeaseTable::delegated`](crate::LeaseTable::delegated)).
//!
//! **Replacement.** For one label, lender and zone the newest statement (`iat_ms`) wins: a
//! narrower `for` signed later narrows, and one with no `for` withdraws. A registration whose
//! `delegate` no longer names a lender yields no statement for it ([`statements_for`]), so the
//! lender loses the label at its next read.
//!
//! The signed bytes ([`Delegation::canonical`]) are [`VERSION`], a newline, then the
//! statement as JSON with its keys sorted: `{"for":[..],"iat_ms":..,"label":..,"lender":..,
//! "to":..,"zone":..}`.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, Signer as _};
use pigeon_kit::{Problem, Problems};
use pigeon_spaces::{Lend, Record};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::lend::{Lender, public_key};

/// The first line of every signed statement.
pub const VERSION: &str = "pigeon-delegation:v1";

/// One statement: `lender` may lend `label` under `zone` to `to` for `uses`, as of `iat_ms`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegation {
    /// The label, lowercase: `rough-pear`.
    pub label: String,
    /// The space the label is registered to.
    pub to: String,
    /// The zone lender's space id.
    pub lender: String,
    /// The zone it lends the label under, lowercase.
    pub zone: String,
    /// What it may lend the label for, sorted; none withdraws the delegation.
    #[serde(rename = "for")]
    pub uses: Vec<String>,
    /// When the registry signed it, in Unix milliseconds: the newest wins.
    pub iat_ms: u64,
}

impl Delegation {
    /// The bytes signed: [`VERSION`], a newline, the statement as JSON with sorted keys.
    pub fn canonical(&self) -> Vec<u8> {
        let fields: BTreeMap<&str, Value> = BTreeMap::from([
            ("for", Value::from(self.uses.clone())),
            ("iat_ms", Value::from(self.iat_ms)),
            ("label", Value::from(self.label.clone())),
            ("lender", Value::from(self.lender.clone())),
            ("to", Value::from(self.to.clone())),
            ("zone", Value::from(self.zone.clone())),
        ]);
        let mut out = format!("{VERSION}\n").into_bytes();
        out.extend(serde_json::to_vec(&fields).unwrap_or_default());
        out
    }

    /// What a newer statement replaces it on: its label, lender and zone, lowercase.
    pub fn key(&self) -> (String, String, String) {
        (
            self.label.to_ascii_lowercase(),
            self.lender.to_ascii_lowercase(),
            self.zone.to_ascii_lowercase(),
        )
    }
}

/// A statement and the registry's signature over [`Delegation::canonical`], base64url without
/// padding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    pub delegation: Delegation,
    pub sig: String,
}

/// What the registry serves through `spaces.names.delegations`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Statements {
    #[serde(default)]
    pub statements: Vec<Signed>,
}

/// `d` signed with the lending key's 32-byte `seed`.
pub fn sign(seed: [u8; 32], d: &Delegation) -> Signed {
    sign_with(&Lender::from_seed(seed), d)
}

/// `d` signed with the lending key (the Worker's `LEND_KEY`, [`Lender::from_secret`]).
pub fn sign_with(lender: &Lender, d: &Delegation) -> Signed {
    Signed {
        delegation: d.clone(),
        sig: B64.encode(lender.signing_key().sign(&d.canonical()).to_bytes()),
    }
}

fn bad_signature(message: String) -> Problems {
    Problems::one(Problem::error(codes::DELEGATION_SIGNATURE, message))
}

/// The statement, when its signature verifies under the registry's public key
/// (`public_b64`: base64url without padding, as `[registry] key` pins it).
pub fn verify(public_b64: &str, s: &Signed) -> Result<Delegation, Problems> {
    let key = public_key(public_b64)
        .ok_or_else(|| bad_signature("the registry's key is not pinned or does not read".into()))?;
    let sig = B64
        .decode(s.sig.trim())
        .ok()
        .and_then(|b| <[u8; 64]>::try_from(b).ok())
        .map(|b| Signature::from_bytes(&b))
        .ok_or_else(|| bad_signature("a delegation's signature does not read".into()))?;
    key.verify_strict(&s.delegation.canonical(), &sig)
        .map_err(|_| {
            bad_signature(format!(
                "the delegation of {}.{} to {} is not signed by the registry's key",
                s.delegation.label, s.delegation.zone, s.delegation.lender
            ))
        })?;
    Ok(s.delegation.clone())
}

impl Statements {
    /// Each of `delegations` signed with the lending key.
    pub fn sign(lender: &Lender, delegations: &[Delegation]) -> Self {
        Statements {
            statements: delegations.iter().map(|d| sign_with(lender, d)).collect(),
        }
    }

    /// Every statement, verified under the registry's key: all of them, or a problem. One that
    /// does not verify refuses the whole answer, so the zone lender serves nothing a forged
    /// answer would have kept.
    pub fn verify(&self, public_b64: &str) -> Result<Vec<Delegation>, Problems> {
        self.statements
            .iter()
            .map(|s| verify(public_b64, s))
            .collect()
    }

    /// Only the statements for `lender`: what the registry serves a zone lender, which is
    /// told of no other lender's labels.
    pub fn only_for(&self, lender: &str) -> Self {
        Statements {
            statements: self
                .statements
                .iter()
                .filter(|s| s.delegation.lender.eq_ignore_ascii_case(lender))
                .cloned()
                .collect(),
        }
    }
}

/// What a registry's record promises, signed at `iat_ms`: one [`Delegation`] per `delegate`
/// row of each registration (a `[[lend]]` without `registry`), its uses sorted, in order. A
/// lender a registration no longer names gets none.
pub fn statements_for(record: &Record, iat_ms: u64) -> Vec<Delegation> {
    let mut out: Vec<Delegation> = record
        .lend
        .iter()
        .filter(|l| l.registry.is_none())
        .flat_map(|l| {
            l.delegate.iter().map(move |d| {
                let mut uses: Vec<String> = d.uses.iter().map(|u| u.to_ascii_lowercase()).collect();
                uses.sort();
                uses.dedup();
                Delegation {
                    label: l.name.to_ascii_lowercase(),
                    to: l.to.clone(),
                    lender: d.lender.clone(),
                    zone: d.zone.trim_end_matches('.').to_ascii_lowercase(),
                    uses,
                    iat_ms,
                }
            })
        })
        .collect();
    out.sort();
    out
}

/// The statement in force for each label, lender and zone: the newest; of two signed at the
/// same time, the narrower.
pub fn newest(statements: &[Delegation]) -> BTreeMap<(String, String, String), &Delegation> {
    let mut out: BTreeMap<(String, String, String), &Delegation> = BTreeMap::new();
    for d in statements {
        let k = d.key();
        let replace = out.get(&k).is_none_or(|cur| {
            d.iat_ms > cur.iat_ms || (d.iat_ms == cur.iat_ms && d.uses.len() < cur.uses.len())
        });
        if replace {
            out.insert(k, d);
        }
    }
    out
}

/// Whether a statement in force covers `label` under `zone` lent by `lender` to `to` for
/// `uses`: one for the label, this lender and this zone, naming `to`, its `for` holding every
/// one of `uses`. A withdrawn statement (no `for`) covers nothing.
pub fn check_covered(
    label: &str,
    zone: &str,
    to: &str,
    uses: &[String],
    lender: &str,
    statements: &[Delegation],
) -> Result<(), Problems> {
    let host = format!("{label}.{zone}").to_ascii_lowercase();
    let key = (
        label.to_ascii_lowercase(),
        lender.to_ascii_lowercase(),
        zone.trim_end_matches('.').to_ascii_lowercase(),
    );
    let in_force = newest(statements);
    let Some(d) = in_force.get(&key).filter(|d| !d.uses.is_empty()) else {
        return Err(Problems::one(
            Problem::error(
                codes::DELEGATION_MISSING,
                format!(
                    "{host}: the registry delegates {label} to {lender} under {zone} for nothing"
                ),
            )
            .with("host", host.as_str()),
        ));
    };
    if !d.to.eq_ignore_ascii_case(to) {
        return Err(Problems::one(
            Problem::error(
                codes::DELEGATION_TO,
                format!(
                    "{host} is lent to {to}, but the registry registers {label} to {}",
                    d.to
                ),
            )
            .with("host", host.as_str()),
        ));
    }
    let beyond: Vec<&str> = uses
        .iter()
        .filter(|u| !d.uses.iter().any(|x| x.eq_ignore_ascii_case(u)))
        .map(String::as_str)
        .collect();
    if !beyond.is_empty() {
        return Err(Problems::one(
            Problem::error(
                codes::DELEGATION_FOR,
                format!(
                    "{host} is lent for {}, beyond its delegation ({})",
                    beyond.join(", "),
                    d.uses.join(", ")
                ),
            )
            .with("host", host.as_str()),
        ));
    }
    Ok(())
}

/// Whether `row` of `lender`'s record keeps within the registry's `statements`
/// ([`check_covered`]: its label, `to`, zone, and `for` within). A row that names no registry
/// needs none.
pub fn check_delegated(
    row: &Lend,
    lender: &Record,
    statements: &[Delegation],
) -> Result<(), Problems> {
    if row.registry.is_none() {
        return Ok(());
    }
    let Some(zone) = row.zone.as_deref().or(lender.primary_zone()) else {
        return Err(Problems::one(Problem::error(
            codes::DELEGATION_MISSING,
            format!("`{}` is lent under no zone", row.name),
        )));
    };
    check_covered(&row.name, zone, &row.to, &row.uses, &lender.id, statements)
}

/// Every row of `lender`'s record that names a registry and goes past its delegation, each at
/// its path (`lend.<i>`).
pub fn check_record(lender: &Record, statements: &[Delegation]) -> Problems {
    let mut out = Problems::new();
    for (i, row) in lender.lend.iter().enumerate() {
        if let Err(p) = check_delegated(row, lender, statements) {
            for problem in p {
                out.push(problem.at_path(format!("lend.{i}")));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
