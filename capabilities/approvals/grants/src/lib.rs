//! Delegation grants (design.md, "Delegation, generally"; "Delegation: agents deciding for
//! you").
//!
//! Ported from the platform's `pigeon_core::approval_grant`, which allowed one hard-coded
//! shape (a DigitalOcean `data_ingest_plan` on one space). A [`Grant`] now lets one delegate
//! approve, for the owner of one space, subjects whose address matches an [`Allow`]'s pattern,
//! within [`Limit`]s on the fields the write declares `delegable`, until an expiry, for a
//! number of uses, under [`Delegation`] rules: who may propose, `self_approve`, a rate, the
//! hold before a delegated approval runs, and how the person is told. Any capability opts in
//! by declaring delegable fields; today's DigitalOcean grant is a preset ([`presets`]).
//!
//! A grant is made, renewed and widened only by the person: [`proposal`] files it as a subject
//! of the `grant` write, which is a trust change, so the floor keeps it from every delegate and
//! the policy asks for the person's passkey. Revoking is instant ([`revoke`]): it only
//! narrows, so the person signed in is enough (open question 25).
//!
//! [`check`] answers the [`Approver`] a delegate approves as (the owner's slot, `via` the
//! grant, with the grant's hold and the bars it lifts), or why it may not: the grant revoked
//! (`approval.revoked`), expired, used up, for another delegate, space or address, a limit
//! exceeded, a spend with no bound, a proposer it does not allow, its own proposal, over its
//! rate (`approval.grant`, with `why`), or the floor (`approval.floor`: see
//! `pigeon_approvals::floor`; only an `expose` an allow names is lifted). [`recheck`] is the
//! same at run time, after the hold.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

pub mod presets;

use pigeon_approvals::executor::{Current, GrantNow, requests};
use pigeon_approvals::floor::{self, Bar};
use pigeon_approvals::record::{DEFAULT_HOLD_MS, Lifetime, MAX_HOLD_MS, MIN_HOLD_MS};
use pigeon_approvals::{Approval, Approver, Proposal, Via};
use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::{Subject, canonical};
use pigeon_kit::declare::{Effect, WriteSpec};
use pigeon_kit::env::{DAY_MS, Duration, Env, HOUR_MS, format_time};
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::options::{at, parse_bytes};
use pigeon_kit::problem::{Problem, Problems, codes};
use pigeon_kit::{Declaration, tool, write};
use pigeon_policy::{AddressPattern, NamePattern, Party};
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
    /// `buckets.import.*`, `email.backfill.start`: the space is the grant's.
    pub address: AddressPattern,
    /// By the change's dotted field path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limits: BTreeMap<String, Limit>,
    /// Whether it may publish or share (`Expose`): named here, or never (open question 23).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expose: bool,
}

/// How the person is told of what a delegate approved for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notify {
    /// Each approval, as it is made (and so while it is held).
    #[default]
    Each,
    /// Once a day, a summary.
    Daily,
    /// Not told; the timeline still shows each.
    None,
}

/// Delegation's own rules, kept on the grant.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegation {
    /// Who may propose what the delegate approves (`ai-agent:planner`, `machine:*`). Empty:
    /// anyone but the delegate itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposers: Vec<NamePattern>,
    /// Whether the delegate may approve its own proposals. Off by default: agents check each
    /// other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_approve: bool,
    /// The most approvals in any hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals_per_hour: Option<u32>,
    /// How long a delegated approval waits before it may run, so the person can stop it
    /// (`15m` when not given; 1 minute to 1 day).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<Duration>,
    #[serde(default)]
    pub notify: Notify,
}

impl Delegation {
    /// The hold, in milliseconds.
    pub fn hold_ms(&self) -> i64 {
        self.hold.map_or(DEFAULT_HOLD_MS, |d| {
            i64::try_from(d.as_ms()).unwrap_or(i64::MAX)
        })
    }
}

fn null_is_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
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
    /// When each was approved, in order (for `approvals_per_hour`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_ms: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<String>,
    /// Delegation's own rules: proposers, `self_approve`, rate, hold, notices.
    #[serde(
        default,
        deserialize_with = "null_is_default",
        skip_serializing_if = "is_default_rules"
    )]
    pub rules: Delegation,
}

fn is_default_rules(r: &Delegation) -> bool {
    *r == Delegation::default()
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

/// A host's own rules, checked after the grant's and its [`Delegation`]'s; they may only add
/// refusals. [`NoRules`] adds none.
pub trait Rules {
    /// Why `grant` may not approve `approval` for `approver_id`, if it may not.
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
        let hold = self.rules.hold_ms();
        if !(MIN_HOLD_MS..=MAX_HOLD_MS).contains(&hold) {
            bad(
                "rules.hold",
                "a hold is 1 minute to 1 day: every delegated approval can be stopped".into(),
            );
        }
        if self
            .rules
            .approvals_per_hour
            .is_some_and(|n| n == 0 || n > MAX_USES)
        {
            bad(
                "rules.approvals_per_hour",
                format!("approvals_per_hour is 1 to {MAX_USES}"),
            );
        }
        for (i, a) in self.allow.iter().enumerate() {
            let named: Vec<&str> = floor::TRUST_CAPABILITIES
                .iter()
                .copied()
                .filter(|cap| {
                    a.address
                        .matches(&Address::new(self.space.to_string(), *cap, "any"))
                })
                .collect();
            if !named.is_empty() {
                out.push(
                    Problem::error(
                        codes::approval::FLOOR,
                        format!(
                            "`{}` would cover {}: a grant never covers the policy, grants, \
                             identity or trust between spaces",
                            a.address,
                            named.join(", ")
                        ),
                    )
                    .at_path(format!("allow.{i}.address")),
                );
            }
        }
        out
    }

    /// Its standing now, as the executor checks it again ([`GrantNow`]).
    pub fn now(&self) -> GrantNow {
        GrantNow {
            id: self.id.clone(),
            expires_ms: self.expires_ms,
            revoked_ms: self.revoked_ms,
        }
    }

    /// Why it no longer stands at `now_ms` for `approver_id` (revoked, expired, another
    /// delegate), uses aside: what is checked again when an approval made under it runs.
    pub fn stands(&self, approver_id: &str, now_ms: i64) -> Result<(), Problems> {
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
        if self.delegate != approver_id {
            return Err(Problems::one(grant_problem(
                self,
                "delegate",
                format!("grant {} is for another delegate", self.id),
            )));
        }
        Ok(())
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

    /// Why `approver_id` may not use it at `now_ms`, if it may not: it [`stands`](Self::stands)
    /// and has a use left.
    pub fn usable(&self, approver_id: &str, now_ms: i64) -> Result<(), Problems> {
        if self.revoked_ms.is_none() && now_ms < self.expires_ms && self.uses_left == 0 {
            return Err(Problems::one(grant_problem(
                self,
                "used_up",
                format!("grant {} is used up", self.id),
            )));
        }
        self.stands(approver_id, now_ms)
    }

    /// Why it does not cover `subject` of `write`, if it does not (see the crate's docs).
    /// Expose is lifted where the allow names it.
    pub fn covers(&self, subject: &Subject, write: &WriteSpec, usage: &Usage) -> Problems {
        self.covering(subject, write, usage)
            .err()
            .unwrap_or_default()
    }

    /// The bars it lifts for `subject` of `write` (`expose`, when the allow names it), or why
    /// it does not cover it.
    fn covering(
        &self,
        subject: &Subject,
        write: &WriteSpec,
        usage: &Usage,
    ) -> Result<Vec<Effect>, Problems> {
        let mut out = Problems::new();
        let bars = floor::subject_bars(0, subject, write)?;
        let allow = self.allow.iter().find(|a| a.address.matches(&subject.to));
        let named_expose = allow.is_some_and(|a| a.expose);
        let left: Vec<&Bar> = bars
            .iter()
            .filter(|b| !(named_expose && b.why == floor::Why::Expose))
            .collect();
        if let Some(b) = left.first() {
            out.push(
                Problem::error(
                    codes::approval::FLOOR,
                    format!(
                        "{} stays with the person: {}",
                        subject.to.tool_ref(),
                        b.message
                    ),
                )
                .at(subject.to.location())
                .with("why", json!(b.why)),
            );
            return Err(out);
        }
        if write.delegable.is_empty() {
            out.push(
                Problem::error(
                    codes::approval::FLOOR,
                    format!(
                        "{} stays with the person: its write declares nothing delegable",
                        subject.to.tool_ref()
                    ),
                )
                .at(subject.to.location())
                .with("why", "undelegable"),
            );
            return Err(out);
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
            return Err(out);
        }
        let Some(allow) = allow else {
            out.push(
                grant_problem(
                    self,
                    "address",
                    format!("grant {} does not allow {}", self.id, subject.to.tool_ref()),
                )
                .at(subject.to.location()),
            );
            return Err(out);
        };
        let effects = floor::effects_of(subject, write)?;
        if effects.contains(&Effect::Spend) && !allow.limits.values().any(|l| l.max.is_some()) {
            out.push(
                grant_problem(
                    self,
                    "unbounded_spend",
                    format!(
                        "{} costs money, and grant {} sets no maximum for it",
                        subject.to.tool_ref(),
                        self.id
                    ),
                )
                .at(subject.to.location()),
            );
        }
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
        let lifted = if named_expose && effects.contains(&Effect::Expose) {
            vec![Effect::Expose]
        } else {
            Vec::new()
        };
        out.into_result(lifted)
    }

    /// Why its [`Delegation`] rules refuse `approval` for `approver_id` at `now_ms`: a
    /// proposer it does not name, its own proposal without `self_approve`, over its rate.
    pub fn rules_refuse(&self, approval: &Approval, approver_id: &str, now_ms: i64) -> Problems {
        let mut out = Problems::new();
        let r = &self.rules;
        if !r.self_approve && approval.proposer == approver_id {
            out.push(grant_problem(
                self,
                "self_approve",
                format!(
                    "{approver_id} proposed {} itself: under grant {} another agent proposes",
                    approval.id, self.id
                ),
            ));
        }
        if !r.proposers.is_empty() && !r.proposers.iter().any(|p| p.matches(&approval.proposer)) {
            out.push(grant_problem(
                self,
                "proposer",
                format!(
                    "grant {} does not cover proposals by {}",
                    self.id, approval.proposer
                ),
            ));
        }
        if let Some(n) = r.approvals_per_hour {
            let recent = self
                .used_ms
                .iter()
                .filter(|t| now_ms.saturating_sub(**t) < HOUR_MS)
                .count();
            if recent >= n as usize {
                out.push(
                    grant_problem(
                        self,
                        "rate",
                        format!("grant {} allows {n} approvals an hour", self.id),
                    )
                    .with("recent", recent),
                );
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

/// Whether `approver_id`, under `grant`, may approve `approval` at `now_ms`: the grant
/// usable, the approval asking only for the grant's owner (a subject where another party is
/// required stays with the people), every subject covered and past the floor (the policy's
/// `[[floor]]` too), the grant's [`Delegation`] rules and the host's `rules` content. Answers
/// the approver to pass to [`Approval::decide`], with the grant's hold and the bars it lifts.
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
    let waives = covered(grant, approval, current, usage)?;
    let mut out = grant.rules_refuse(approval, approver_id, now_ms);
    out.extend(rules.check(grant, approval, approver_id, now_ms));
    out.into_result(Approver {
        id: approver_id.to_owned(),
        holds: vec![grant.party()],
        via: Via::Grant(grant.id.clone()),
        hold_ms: Some(grant.rules.hold_ms()),
        waives,
    })
}

/// Checked again when an approval made under `grant` runs, after its hold: the grant still
/// stands (not revoked, not expired; its use was taken when it approved), and still covers
/// every subject within its limits, with `usage` as counted today, past the floor.
pub fn recheck(
    grant: &Grant,
    approver_id: &str,
    approval: &Approval,
    current: &Current,
    usage: &Usage,
    now_ms: i64,
) -> Result<(), Problems> {
    grant.stands(approver_id, now_ms)?;
    covered(grant, approval, current, usage).map(|_| ())
}

/// The bars lifted when `grant` covers every subject of `approval`, or why it does not.
fn covered(
    grant: &Grant,
    approval: &Approval,
    current: &Current,
    usage: &Usage,
) -> Result<Vec<Effect>, Problems> {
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
            .with("approvers", json!(approval.approvers))
            .with("why", "parties"),
        ));
    }
    let writes = current.writes_for(&approval.bundle.0)?;
    let mut out = Problems::new();
    let mut waives: Vec<Effect> = Vec::new();
    for (i, (s, w)) in approval.bundle.0.iter().zip(&writes).enumerate() {
        match grant.covering(s, w, usage) {
            Ok(lifted) => {
                for e in lifted {
                    if !waives.contains(&e) {
                        waives.push(e);
                    }
                }
            }
            Err(p) => out.extend(p.under(&format!("bundle.{i}"))),
        }
    }
    let policy = current.parsed_policy().map_err(|p| p.under("policy"))?;
    for k in policy.kept_from_delegates(&requests(&approval.proposer, &approval.bundle.0, &writes))
    {
        out.push(
            Problem::error(
                codes::approval::FLOOR,
                format!(
                    "the policy keeps it from delegates ({}): {}",
                    k.rule, k.reason
                ),
            )
            .at_path(format!("bundle.{}", k.index))
            .with("why", "policy")
            .with("rule", k.rule.as_str()),
        );
    }
    out.into_result(waives)
}

/// Takes one use of `grant` for approval `approval_id`, after the approval was decided.
pub fn take(grant: &mut Grant, approval_id: &str, now_ms: i64) -> Result<(), Problems> {
    grant.usable(&grant.delegate.clone(), now_ms)?;
    grant.uses_left -= 1;
    grant.used.push(approval_id.to_owned());
    grant.used_ms.push(now_ms);
    Ok(())
}

/// Revokes it, at once, by `by`: only the person whose grant it is. Revoking only narrows, so
/// signed in is enough (open question 25); revoking again changes nothing.
pub fn revoke(grant: &mut Grant, by: &str, now_ms: i64) -> Result<(), Problems> {
    if by != grant.person {
        return Err(Problems::one(
            Problem::error(
                codes::approval::APPROVER,
                format!("only {} revokes grant {}", grant.person, grant.id),
            )
            .with("grant", grant.id.as_str())
            .with("by", by),
        ));
    }
    if grant.revoked_ms.is_none() {
        grant.revoked_ms = Some(now_ms);
        grant.revoked_by = Some(by.to_owned());
    }
    Ok(())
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

/// The proposal that makes, renews or widens `grant`: one subject of the `grant` write in its
/// space, carrying the grant. It is a trust change, so the floor keeps it from every delegate
/// and the policy asks for the person's passkey.
pub fn proposal(grant: &Grant, proposer: &str) -> Proposal {
    Proposal {
        subjects: vec![Subject::new(
            Address::new(grant.space.to_string(), NAME, "grant"),
            serde_json::to_value(grant).unwrap_or(Value::Null),
        )],
        proposer: proposer.to_owned(),
        reason: format!("let {} approve for you, within limits", grant.delegate),
        lifetime: Lifetime::Draft,
        after: None,
    }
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

fn minutes(ms: i64) -> String {
    let m = ms / 60_000;
    if m % 60 == 0 {
        format!("{} h", m / 60)
    } else {
        format!("{m} min")
    }
}

/// What the person reads before approving the grant: what is allowed, how, and apart, what
/// never is.
pub fn lines(g: &Grant) -> Vec<String> {
    let mut out = vec![format!(
        "Let {} approve, for the owner of {}, without you:",
        g.delegate, g.space
    )];
    for a in &g.allow {
        let mut limits: Vec<String> = a.limits.iter().map(|(f, l)| limit_words(f, l)).collect();
        if a.expose {
            limits.push("publishing or sharing allowed".into());
        }
        out.push(if limits.is_empty() {
            format!("- {}", a.address)
        } else {
            format!("- {}, with {}", a.address, limits.join("; "))
        });
    }
    let r = &g.rules;
    let mut how = vec![if r.self_approve {
        "It may approve its own proposals.".to_owned()
    } else {
        "It never approves its own proposals.".to_owned()
    }];
    if !r.proposers.is_empty() {
        let names: Vec<String> = r.proposers.iter().map(ToString::to_string).collect();
        how.push(format!("Only proposals by {}.", names.join(", ")));
    }
    if let Some(n) = r.approvals_per_hour {
        how.push(format!("At most {n} an hour."));
    }
    how.push(format!(
        "Each waits {} before it runs; you can stop it until then.",
        minutes(r.hold_ms())
    ));
    how.push(
        match r.notify {
            Notify::Each => "You are told of each.",
            Notify::Daily => "You are told once a day.",
            Notify::None => "You are not told; the timeline shows each.",
        }
        .to_owned(),
    );
    out.push(how.join(" "));
    out.push(format!(
        "At most {} approval(s), until {}. Revoke any time.",
        g.uses_left,
        format_time(g.expires_ms)
    ));
    out.push(format!(
        "Never, whatever this grant says: {}. Those wait for you.",
        floor::NEVER.join("; ")
    ));
    out
}

/// This capability's name.
pub const NAME: &str = "approvals.grants";

/// What `approvals.grants` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        NAME,
        "Delegation grants: a delegate approves for the person, within an address pattern, declared limits, a hold, an expiry and uses.",
        pigeon_kit::version!(),
    )
    .depends("approvals", "^0.2")
    .depends("policy", "^0.1")
    .tool(tool("validate").read().describe("Checks a grant before the person approves it, and against the writes the host carries."))
    .tool(tool("check").read().describe("Whether a delegate may approve an approval under a grant: the approver it approves as, or why not."))
    .tool(tool("recheck").read().describe("Whether an approval made under a grant may still run, after its hold: the grant, its limits and the floor again."))
    .tool(tool("describe").read().describe("The grant in words, as the person reads it before approving."))
    .tool(tool("propose").read().describe("The proposal that makes, renews or widens a grant: it waits for the person's passkey."))
    .tool(tool("preset").read().describe("A grant from a preset: today's DigitalOcean import grant."))
    .tool(tool("grant").write().describe("Keeps a grant the person approved."))
    .tool(tool("revoke").write().describe("Revokes a grant at once; it only narrows."))
    .write(
        write("grant")
            .summary("Let {delegate} approve for the owner of {space}, until {expires_ms}")
            .effects(&[Effect::Create, Effect::Update])
            .trust(),
    )
    .write(
        write("revoke")
            .summary("Revoke grant {id}")
            .effects(&[Effect::Revoke])
            .trust(),
    )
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeArgs {
    grant: Grant,
    proposer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeArgs {
    grant: Grant,
    by: String,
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
            "recheck" => {
                let a: CheckArgs = args(input)?;
                recheck(
                    &a.grant,
                    &a.approver,
                    &a.approval,
                    &a.current,
                    &a.usage,
                    env.now_ms,
                )?;
                output(&json!({"ok": true}))
            }
            "describe" => {
                let a: ValidateArgs = args(input)?;
                output(&json!({"lines": lines(&a.grant)}))
            }
            "propose" => {
                let a: ProposeArgs = args(input)?;
                a.grant.validate(env.now_ms).check()?;
                output(
                    &json!({"proposal": proposal(&a.grant, &a.proposer), "lines": lines(&a.grant)}),
                )
            }
            "preset" => {
                let p: presets::Preset = args(input)?;
                let g = p.grant(env.now_ms)?;
                output(&json!({"grant": g, "lines": lines(&g)}))
            }
            "grant" => {
                // The approved subject's change: the grant to keep, checked once more.
                let g: Grant = args(input)?;
                g.validate(env.now_ms).check()?;
                output(&g)
            }
            "revoke" => {
                let RevokeArgs { mut grant, by } = args(input)?;
                revoke(&mut grant, &by, env.now_ms)?;
                output(&grant)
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
