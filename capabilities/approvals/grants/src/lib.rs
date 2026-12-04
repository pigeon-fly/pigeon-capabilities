//! Delegation grants, generally (design.md, "Delegation, generally"; "The grant").
//!
//! Ported from the platform's `pigeon_core::approval_grant`, which allowed one hard-coded
//! shape (a DigitalOcean `data_ingest_plan` on one space). A [`Grant`] now lets one delegate
//! approve, for the owner of one space, subjects whose address matches an [`Allow`]'s pattern,
//! within [`Limit`]s on the fields the write declares `delegable`, until an expiry, for a
//! number of uses. Any capability opts in by declaring delegable fields; today's DigitalOcean
//! grant is a fixture (`fixtures/tools/check-digitalocean.toml`).
//!
//! [`check`] answers the [`Approver`] a delegate approves as (the owner's slot, `via` the
//! grant), or why it may not: the grant revoked (`approval.revoked`), expired, used up, for
//! another delegate, space or address, or a limit exceeded (`approval.grant`), or the write
//! not delegable at all: destructive, sensitive, needing more than the person, or declaring
//! nothing delegable (`approval.floor`).
//!
//! Delegation's own rules (who may propose, `self_approve`, the hold, rates, notices) are P6's;
//! they plug in through [`Rules`], and the grant keeps them in [`Grant::rules`].
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use pigeon_approvals::executor::Current;
use pigeon_approvals::{Approval, Approver, Via};
use pigeon_kit::address::SpaceRef;
use pigeon_kit::change::{Subject, canonical};
use pigeon_kit::declare::WriteSpec;
use pigeon_kit::env::{DAY_MS, Env, format_time};
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::options::{at, parse_bytes};
use pigeon_kit::problem::{Problem, Problems, codes};
use pigeon_kit::{Declaration, tool};
use pigeon_policy::{AddressPattern, Party};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

/// The longest a grant lasts: 30 days; renewing takes the passkey again.
pub const MAX_TTL_MS: i64 = 30 * DAY_MS;
/// The most uses one grant has.
pub const MAX_USES: u32 = 1000;

/// A number a limit bounds: a plain number, or a size (`"500 GB"`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Quantity(pub f64);

impl Quantity {
    /// A value as a quantity: a number, or text that is a size or a number.
    pub fn of(v: &Value) -> Option<f64> {
        match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .or_else(|| parse_bytes(s).map(|b| b as f64)),
            _ => None,
        }
        .filter(|f| f.is_finite())
    }
}

impl<'de> Deserialize<'de> for Quantity {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Quantity::of(&v)
            .map(Quantity)
            .ok_or_else(|| serde::de::Error::custom(format!("`{v}` is not a number or a size")))
    }
}

/// A bound on one delegable field of the change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    /// At most this (a number or a size), per subject, or per day with `per_day`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Quantity>,
    /// Exactly this value (lists compare as sets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<Value>,
    /// One of these values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub one_of: Vec<Value>,
    /// `max` bounds the day's total, with what the host has counted today ([`Usage`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub per_day: bool,
}

/// What a grant allows: an address pattern and limits on delegable fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allow {
    /// `buckets.import.*`, `email.import.start`: the space is the grant's.
    pub address: AddressPattern,
    /// By the change's dotted field path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limits: BTreeMap<String, Limit>,
}

/// A grant the person approved with their passkey, as the host keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    /// The person who approved it, and whose approvals it stands in for.
    pub person: String,
    /// The space whose owner's slot its delegate fills.
    #[serde(with = "space_text")]
    pub space: SpaceRef,
    /// The delegate (an agent) that may approve.
    pub delegate: String,
    /// What it allows; anything else still waits for the person.
    pub allow: Vec<Allow>,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// How many approvals it has left.
    pub uses_left: u32,
    /// The approvals approved under it, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<String>,
    /// Delegation's own rules (P6: proposers, `self_approve`, hold, rates, notices), kept as
    /// given and checked by a [`Rules`].
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub rules: Value,
}

mod space_text {
    use pigeon_kit::address::SpaceRef;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &SpaceRef, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SpaceRef, D::Error> {
        let text = String::deserialize(d)?;
        SpaceRef::parse(&text)
            .map_err(|_| serde::de::Error::custom(format!("`{text}` is not a space")))
    }
}

/// What the host has counted today under a grant, by field: the sums `per_day` limits add to.
pub type Usage = BTreeMap<String, f64>;

/// Delegation's own rules, checked after the grant's: P6 adds them. [`NoRules`] adds none.
pub trait Rules {
    /// Why `grant` may not approve `subject` of `write` for `approver_id`, if it may not.
    fn check(&self, grant: &Grant, approval: &Approval, approver_id: &str, now_ms: i64)
    -> Problems;
}

/// No rules beyond the grant's own.
pub struct NoRules;

impl Rules for NoRules {
    fn check(&self, _: &Grant, _: &Approval, _: &str, _: i64) -> Problems {
        Problems::new()
    }
}

fn grant_problem(g: &Grant, why: &str, message: String) -> Problem {
    Problem::error(codes::approval::GRANT, message)
        .with("grant", g.id.as_str())
        .with("why", why)
}

impl Grant {
    /// The party its delegate fills.
    pub fn party(&self) -> Party {
        Party::Owner(self.space.clone())
    }

    /// Why it may not be made at `now_ms`, if it may not: a delegate, a space, at least one
    /// allow, each limit bounding something, an expiry after now and at most
    /// [`MAX_TTL_MS`] away, 1 to [`MAX_USES`] uses.
    pub fn validate(&self, now_ms: i64) -> Problems {
        let mut out = Problems::new();
        let mut bad = |at: &str, m: String| {
            out.push(Problem::error(codes::approval::GRANT, m).at_path(at.to_owned()));
        };
        if self.delegate.trim().is_empty() {
            bad(
                "delegate",
                "the grant must name the delegate it is for".into(),
            );
        }
        if self.allow.is_empty() {
            bad(
                "allow",
                "the grant allows nothing; name at least one address".into(),
            );
        }
        for (i, a) in self.allow.iter().enumerate() {
            for (field, l) in &a.limits {
                if l.max.is_none() && l.equals.is_none() && l.one_of.is_empty() {
                    bad(
                        &format!("allow.{i}.limits.{field}"),
                        format!(
                            "the limit on `{field}` bounds nothing: give max, equals or one_of"
                        ),
                    );
                }
                if l.per_day && l.max.is_none() {
                    bad(
                        &format!("allow.{i}.limits.{field}"),
                        format!("`{field}` is per day but has no max"),
                    );
                }
            }
        }
        if self.expires_ms <= now_ms {
            bad("expires_ms", "the grant's expiry has passed".into());
        }
        if self.expires_ms > now_ms.saturating_add(MAX_TTL_MS) {
            bad("expires_ms", "a grant lasts at most 30 days".into());
        }
        if self.uses_left == 0 || self.uses_left > MAX_USES {
            bad("uses_left", format!("a grant has 1 to {MAX_USES} uses"));
        }
        out
    }

    /// Problems where a limit names a field no write the allow matches declares delegable,
    /// or an allow matches no delegable write the host carries.
    pub fn validate_against(&self, current: &Current) -> Problems {
        let mut out = Problems::new();
        for (i, a) in self.allow.iter().enumerate() {
            let matched: Vec<&WriteSpec> = current
                .writes
                .iter()
                .filter(|d| {
                    pigeon_kit::address::ToolRef::parse(&d.tool)
                        .is_ok_and(|t| a.address.matches_tool(&t))
                })
                .map(|d| &d.write)
                .filter(|w| w.delegable_at_all())
                .collect();
            if matched.is_empty() {
                out.push(
                    Problem::error(
                        codes::approval::FLOOR,
                        format!("`{}` matches no write a delegate may approve", a.address),
                    )
                    .at_path(format!("allow.{i}.address")),
                );
            }
            for field in a.limits.keys() {
                if !matched.iter().any(|w| w.delegable.contains(field)) {
                    out.push(
                        Problem::error(
                            codes::approval::GRANT,
                            format!(
                                "no write `{}` matches declares `{field}` delegable",
                                a.address
                            ),
                        )
                        .at_path(format!("allow.{i}.limits.{field}")),
                    );
                }
            }
        }
        out
    }

    /// Why `approver_id` may not use it at `now_ms`, if it may not.
    pub fn usable(&self, approver_id: &str, now_ms: i64) -> Result<(), Problems> {
        if self.revoked_ms.is_some() {
            return Err(Problems::one(
                Problem::error(
                    codes::approval::REVOKED,
                    format!("grant {} was revoked", self.id),
                )
                .with("grant", self.id.as_str()),
            ));
        }
        if now_ms >= self.expires_ms {
            return Err(Problems::one(grant_problem(
                self,
                "expired",
                format!("grant {} has expired", self.id),
            )));
        }
        if self.uses_left == 0 {
            return Err(Problems::one(grant_problem(
                self,
                "used_up",
                format!("grant {} is used up", self.id),
            )));
        }
        if self.delegate != approver_id {
            return Err(Problems::one(grant_problem(
                self,
                "delegate",
                format!("grant {} is for another delegate", self.id),
            )));
        }
        Ok(())
    }

    /// Why it does not cover `subject` of `write`, if it does not (see the crate's docs).
    pub fn covers(&self, subject: &Subject, write: &WriteSpec, usage: &Usage) -> Problems {
        let mut out = Problems::new();
        if !write.delegable_at_all() {
            let why = if write.destructive() {
                "it overwrites, deletes, purges or revokes"
            } else if !write.sensitive.is_empty() {
                "it carries a secret"
            } else if write.approvers != pigeon_kit::declare::Approvers::Person {
                "another party must approve it too"
            } else {
                "its write declares nothing delegable"
            };
            out.push(
                Problem::error(
                    codes::approval::FLOOR,
                    format!("{} stays with the person: {why}", subject.to.tool_ref()),
                )
                .at(subject.to.location()),
            );
            return out;
        }
        if subject.to.space != self.space {
            out.push(
                grant_problem(
                    self,
                    "space",
                    format!(
                        "grant {} is for {}, not {}",
                        self.id, self.space, subject.to.space
                    ),
                )
                .at(subject.to.location()),
            );
            return out;
        }
        let Some(allow) = self.allow.iter().find(|a| a.address.matches(&subject.to)) else {
            out.push(
                grant_problem(
                    self,
                    "address",
                    format!("grant {} does not allow {}", self.id, subject.to.tool_ref()),
                )
                .at(subject.to.location()),
            );
            return out;
        };
        for (field, limit) in &allow.limits {
            if !write.delegable.contains(field) {
                out.push(
                    grant_problem(
                        self,
                        "undeclared",
                        format!(
                            "{} does not declare `{field}` delegable",
                            subject.to.tool_ref()
                        ),
                    )
                    .at_path(format!("change.{field}")),
                );
                continue;
            }
            if let Some(p) = limit_problem(self, field, limit, at(&subject.change, field), usage) {
                out.push(p.at_path(format!("change.{field}")));
            }
        }
        out
    }
}

fn as_set(v: &Value) -> Value {
    match v {
        Value::Array(a) => {
            let mut items: Vec<String> = a.iter().map(canonical).collect();
            items.sort();
            items.dedup();
            json!(items)
        }
        other => json!(canonical(other)),
    }
}

fn limit_problem(g: &Grant, field: &str, l: &Limit, v: &Value, usage: &Usage) -> Option<Problem> {
    if let Some(want) = &l.equals
        && as_set(want) != as_set(v)
    {
        return Some(grant_problem(
            g,
            "limit",
            format!("`{field}` is not the granted value"),
        ));
    }
    if !l.one_of.is_empty() && !l.one_of.iter().any(|o| as_set(o) == as_set(v)) {
        return Some(grant_problem(
            g,
            "limit",
            format!("`{field}` is not one of the granted values"),
        ));
    }
    if let Some(Quantity(max)) = l.max {
        let Some(n) = Quantity::of(v) else {
            return Some(grant_problem(
                g,
                "limit",
                format!("`{field}` is not set to a number, and the grant bounds it"),
            ));
        };
        let total = if l.per_day {
            n + usage.get(field).copied().unwrap_or(0.0)
        } else {
            n
        };
        if total > max {
            let per = if l.per_day { " today" } else { "" };
            return Some(
                grant_problem(
                    g,
                    "limit",
                    format!("`{field}` would be {total}{per}, over the granted {max}"),
                )
                .with("limit", max)
                .with("value", total),
            );
        }
    }
    None
}

/// Whether `approver_id`, under `grant`, may approve `approval` at `now_ms`: the grant usable,
/// the approval asking only for the grant's owner (a subject where another party is required
/// stays with the people), every subject covered, and `rules` content. Answers the approver to
/// pass to [`Approval::decide`].
pub fn check(
    grant: &Grant,
    approver_id: &str,
    approval: &Approval,
    current: &Current,
    usage: &Usage,
    rules: &dyn Rules,
    now_ms: i64,
) -> Result<Approver, Problems> {
    grant.usable(approver_id, now_ms)?;
    if approval.approvers.parties() != [grant.party()] {
        return Err(Problems::one(
            Problem::error(
                codes::approval::FLOOR,
                format!(
                    "approval {} needs {}: a delegate stands in only for the person alone",
                    approval.id,
                    approval.approvers.words()
                ),
            )
            .with("approvers", json!(approval.approvers)),
        ));
    }
    let writes = current.writes_for(&approval.bundle.0)?;
    let mut out = Problems::new();
    for (i, (s, w)) in approval.bundle.0.iter().zip(&writes).enumerate() {
        out.extend(grant.covers(s, w, usage).under(&format!("bundle.{i}")));
    }
    out.extend(rules.check(grant, approval, approver_id, now_ms));
    out.into_result(Approver {
        id: approver_id.to_owned(),
        holds: vec![grant.party()],
        via: Via::Grant(grant.id.clone()),
        hold_ms: None,
        waives: Vec::new(),
    })
}

/// Takes one use of `grant` for approval `approval_id`, after the approval was decided.
pub fn take(grant: &mut Grant, approval_id: &str, now_ms: i64) -> Result<(), Problems> {
    grant.usable(&grant.delegate.clone(), now_ms)?;
    grant.uses_left -= 1;
    grant.used.push(approval_id.to_owned());
    Ok(())
}

/// Revokes it, at once: revoking only narrows.
pub fn revoke(grant: &mut Grant, by: &str, now_ms: i64) {
    if grant.revoked_ms.is_none() {
        grant.revoked_ms = Some(now_ms);
        grant.revoked_by = Some(by.to_owned());
    }
}

/// Today's usage after `approval` runs under `grant`: each `per_day` field's value added.
pub fn spend(grant: &Grant, approval: &Approval, mut usage: Usage) -> Usage {
    for s in &approval.bundle.0 {
        if let Some(a) = grant.allow.iter().find(|a| a.address.matches(&s.to)) {
            for (field, l) in &a.limits {
                if l.per_day
                    && let Some(n) = Quantity::of(at(&s.change, field))
                {
                    *usage.entry(field.clone()).or_insert(0.0) += n;
                }
            }
        }
    }
    usage
}

fn limit_words(field: &str, l: &Limit) -> String {
    let mut parts = Vec::new();
    if let Some(v) = &l.equals {
        parts.push(format!("`{field}` exactly {v}"));
    }
    if !l.one_of.is_empty() {
        let vs: Vec<String> = l.one_of.iter().map(Value::to_string).collect();
        parts.push(format!("`{field}` one of {}", vs.join(", ")));
    }
    if let Some(Quantity(m)) = l.max {
        parts.push(format!(
            "`{field}` at most {m}{}",
            if l.per_day { " a day" } else { "" }
        ));
    }
    parts.join(", ")
}

/// What the person reads before approving the grant: what is allowed, and apart, what never is.
pub fn lines(g: &Grant) -> Vec<String> {
    let mut out = vec![format!(
        "Let {} approve, for the owner of {}, without you:",
        g.delegate, g.space
    )];
    for a in &g.allow {
        let limits: Vec<String> = a.limits.iter().map(|(f, l)| limit_words(f, l)).collect();
        out.push(if limits.is_empty() {
            format!("- {}", a.address)
        } else {
            format!("- {}, with {}", a.address, limits.join("; "))
        });
    }
    out.push(format!(
        "At most {} approval(s), until {}. Revoke any time.",
        g.uses_left,
        format_time(g.expires_ms)
    ));
    out.push(
        "Never, whatever this grant says: anything that overwrites, deletes, purges or revokes; \
         anything with a secret; anything another party must approve too. Those wait for you."
            .into(),
    );
    out
}

/// What `approvals.grants` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        "approvals.grants",
        "Delegation grants: a delegate approves for the person, within an address pattern, declared limits, an expiry and uses.",
        pigeon_kit::version!(),
    )
    .depends("approvals", "^0.1")
    .depends("policy", "^0.1")
    .tool(tool("validate").read().describe("Checks a grant before the person approves it, and against the writes the host carries."))
    .tool(tool("check").read().describe("Whether a delegate may approve an approval under a grant: the approver it approves as, or why not."))
    .tool(tool("describe").read().describe("The grant in words, as the person reads it before approving."))
}

/// The grants' pure steps as tools.
pub struct Grants;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidateArgs {
    grant: Grant,
    #[serde(default)]
    current: Option<Current>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    grant: Grant,
    approver: String,
    approval: Approval,
    current: Current,
    #[serde(default)]
    usage: Usage,
}

impl Pure for Grants {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "validate" => {
                let a: ValidateArgs = args(input)?;
                let mut p = a.grant.validate(env.now_ms);
                if let Some(c) = &a.current {
                    p.extend(a.grant.validate_against(c));
                }
                p.check()?;
                output(&json!({"ok": true, "lines": lines(&a.grant)}))
            }
            "check" => {
                let a: CheckArgs = args(input)?;
                let approver = check(
                    &a.grant,
                    &a.approver,
                    &a.approval,
                    &a.current,
                    &a.usage,
                    &NoRules,
                    env.now_ms,
                )?;
                output(&approver)
            }
            "describe" => {
                let a: ValidateArgs = args(input)?;
                output(&json!({"lines": lines(&a.grant)}))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn tool_fixtures() {
        pigeon_kit_testing::check_tools!(Grants, "fixtures/tools");
    }

    #[test]
    fn quantities() {
        assert_eq!(Quantity::of(&json!("500 GB")), Some(500e9));
        assert_eq!(Quantity::of(&json!(50)), Some(50.0));
        assert_eq!(Quantity::of(&json!("12.5")), Some(12.5));
        assert_eq!(Quantity::of(&json!("lots")), None);
        assert_eq!(as_set(&json!(["b", "a", "a"])), as_set(&json!(["a", "b"])));
    }
}
