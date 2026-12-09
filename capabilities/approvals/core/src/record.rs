//! An approval: one bundle of subjects, one digest, one approver set, used once.
//!
//! Ported from the platform's `pigeon_core::approval`: approved for exactly one digest, only by
//! the parties its set asks for, expiring while it waits and again once approved, and run
//! once. What was seven mechanisms (a tool call, a space draft, a plan, a card, a console
//! write, a delegated grant, a landing) is one record over a [`Bundle`] of
//! [`Subject`](pigeon_kit::Subject)s.
//!
//! ```text
//!             decide(approve) by every party           claim (policy, basis again)
//!  proposed ───────────────────────────────▶ approved ─────────────────────────────▶ executed
//!     │  │                                    │  │  │
//!     │  └── decide(deny) ──▶ denied ◀────────┘  │  └── basis changed ──▶ stale
//!     └───── past expires_ms ──▶ expired ◀───────┘      policy refuses ──▶ denied
//! ```

use pigeon_kit::change::{Bundle, Digest, Subject};
use pigeon_kit::declare::Effect;
use pigeon_kit::env::{DAY_MS, Env, MINUTE_MS};
use pigeon_kit::problem::{Code, Problem, Problems, codes};
use pigeon_policy::{ApproverSet, Party};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How long a proposal of each kind may wait for its approvers, and how long it may then wait
/// to run. Ported from the platform's lifetimes: a call 10 minutes, a plan 30 minutes, a draft
/// or a card 7 days; once approved, 10 minutes to run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifetime {
    /// A single call, proposed by whoever is waiting to make it.
    #[default]
    Call,
    /// A plan of steps, against what was observed.
    Plan,
    /// A draft or a card that a person reads at their pace.
    Draft,
}

/// A call waits 10 minutes.
pub const CALL_TTL_MS: i64 = 10 * MINUTE_MS;
/// A plan waits 30 minutes.
pub const PLAN_TTL_MS: i64 = 30 * MINUTE_MS;
/// A draft or a card waits 7 days.
pub const DRAFT_TTL_MS: i64 = 7 * DAY_MS;
/// Once approved, it must run within 10 minutes (after its hold, when a delegate approved it).
pub const USE_TTL_MS: i64 = 10 * MINUTE_MS;
/// How long a delegated approval is held before it may run, unless its grant says otherwise
/// (open question 24): long enough to read the notice and stop it.
pub const DEFAULT_HOLD_MS: i64 = 15 * MINUTE_MS;
/// The shortest hold a grant may set: every delegated decision can be stopped.
pub const MIN_HOLD_MS: i64 = MINUTE_MS;
/// The longest hold a grant may set.
pub const MAX_HOLD_MS: i64 = DAY_MS;
/// The most proposals one proposer may have waiting at once.
pub const MAX_PENDING_PER_PROPOSER: usize = 5;
/// The most subjects in one bundle.
pub const MAX_SUBJECTS: usize = 64;

impl Lifetime {
    /// How long it may wait for its approvers.
    pub fn pending_ms(self) -> i64 {
        match self {
            Lifetime::Call => CALL_TTL_MS,
            Lifetime::Plan => PLAN_TTL_MS,
            Lifetime::Draft => DRAFT_TTL_MS,
        }
    }
}

/// Where an approval stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting for its approvers.
    Proposed,
    /// Every party approved; waiting to run.
    Approved,
    /// An approver, or the policy when it ran, refused it.
    Denied,
    /// It waited too long, or its digest is of an older schema.
    Expired,
    /// What its proposer observed is no longer so.
    Stale,
    /// Claimed to run, once: its `run` says how it went.
    Executed,
}

impl State {
    /// Whether it has ended: nothing more happens to it but its run.
    pub fn ended(self) -> bool {
        !matches!(self, State::Proposed | State::Approved)
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Proposed => "proposed",
            State::Approved => "approved",
            State::Denied => "denied",
            State::Expired => "expired",
            State::Stale => "stale",
            State::Executed => "executed",
        }
    }
}

/// How an approver approved.
///
/// On the wire: `"passkey"`, `"policy"`, `"session"`, `{"grant": "<grant id>"}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// With their passkey, bound to [`Approval::purpose`].
    #[default]
    Passkey,
    /// The policy needed no approver.
    Policy,
    /// A delegate, under a delegation grant (`approvals.grants`), standing in for a party.
    Grant(String),
    /// Signed in, without a passkey: enough to refuse or stop, which only narrow (open
    /// question 25), never to approve.
    Session,
    /// On another platform, which vouched for it with a signed approval
    /// (`identity.oauth::approval`): the owner of a space there, filling that party's slot
    /// ([`Approval::decide_remote`]). An approval needs `passkey`; a refusal does not.
    Remote { platform: String, passkey: bool },
}

/// An approval or refusal from another platform, as the host read it from a checked
/// assertion (`identity.oauth::approval::Verified`): what [`Approval::decide_remote`] takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    /// The approver's platform, as this one's trust row names it.
    pub platform: String,
    /// The person, as their platform names them.
    pub person: String,
    /// The space there whose owner they are.
    pub space: String,
    /// The space here the change is to.
    pub target: String,
    /// The approval's id here.
    pub approval: String,
    pub digest: String,
    pub approve: bool,
    pub passkey: bool,
}

/// Who answers, as the host has verified them: an id and the parties they hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approver {
    /// A person's or an agent's id.
    pub id: String,
    /// The parties they may fill: the owner of a space, a delegate.
    pub holds: Vec<Party>,
    #[serde(default)]
    pub via: Via,
    /// Under a grant: how long its approval is held before it may run
    /// ([`DEFAULT_HOLD_MS`] when not given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_ms: Option<i64>,
    /// Under a grant: the waivable bars it lifts (only `expose`, when the grant names it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waives: Vec<Effect>,
}

impl Approver {
    /// The owner of `space`, with their passkey.
    pub fn owner(id: impl Into<String>, space: &pigeon_kit::SpaceRef) -> Self {
        Approver {
            id: id.into(),
            holds: vec![Party::Owner(space.clone())],
            via: Via::Passkey,
            hold_ms: None,
            waives: Vec::new(),
        }
    }

    /// Whether they answer under a grant.
    pub fn delegated(&self) -> bool {
        matches!(self.via, Via::Grant(_))
    }
}

/// One answer, kept on the approval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decided {
    /// The approver's id (`policy` when the policy needed no one).
    pub by: String,
    /// The slot it filled (an approval), or the party it refused as (a denial).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party: Option<Party>,
    pub approve: bool,
    pub via: Via,
    pub at_ms: i64,
    /// Why, in the approver's words (a delegate always gives one).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Under a grant: the bars it lifted, checked again when it runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waives: Vec<Effect>,
}

/// How an approval ended other than by running: a code and a line for people.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    pub code: Code,
    pub message: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

/// How its one run went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Done,
    Failed,
}

/// Its one run, by the host's executor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// The idempotency key's stem: `<id>/<digest hex, 16>`; each subject's is `<key>/<index>`.
    pub key: String,
    pub status: RunStatus,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
    /// Each subject's answer, in order, as far as it ran ([`kept_result`]).
    #[serde(default)]
    pub results: Vec<Value>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Problems::is_empty")]
    pub problems: Problems,
    /// How to reverse what ran, subject by subject ([`crate::undo`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undo: Vec<Undo>,
}

/// How one subject that ran is reversed: by an ordinary proposal of `subject`, which the
/// write's answer gave (`undo` in its answer). None when it gave no way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Undo {
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Subject>,
    /// In words, when there is no subject.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// One approval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    /// The subjects, in order. Sensitive values are sealed ([`crate::sensitive::seal`]).
    pub bundle: Bundle,
    /// The bundle's digest: what every approver signs.
    pub digest: Digest,
    /// Each subject's write's change schema, digested when proposed: a write whose change
    /// changed shape since expires the approval rather than migrating it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schemas: Vec<Digest>,
    /// Who must approve.
    pub approvers: ApproverSet,
    /// Who proposed it.
    pub proposer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    pub state: State,
    #[serde(default)]
    pub lifetime: Lifetime,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// The policy rule that decided it when proposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decided>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
    /// The approval whose run proposed this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// What keeps it from delegates ([`crate::floor`]), worked out when it was filed; none
    /// when it was not, and then no delegate may approve it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<Vec<crate::floor::Bar>>,
    /// When a delegate's approval completed it: it may not run before this, and the person
    /// may stop it until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_until_ms: Option<i64>,
}

/// What a proposer files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// The subjects, in order: one for a call, several for a card.
    pub subjects: Vec<pigeon_kit::Subject>,
    /// `person:…`, `ai-agent:planner`, `machine:email.backfill`.
    pub proposer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default)]
    pub lifetime: Lifetime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

fn problem(code: Code, a: &Approval, message: String) -> Problem {
    Problem::error(code, message)
        .with("id", a.id.as_str())
        .with("state", a.state.name())
}

/// A new approval's id: `apr-` and 16 hex digits from the env.
pub fn new_id(env: &Env) -> String {
    format!("apr-{}", hex_of(&env.bytes::<8>("approvals.id")))
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Approval {
    /// A new approval of `proposal`, for `approvers`, at the env's time. With no approvers it
    /// is approved at once, by the policy (`rule`), and must run within [`USE_TTL_MS`].
    pub fn new(
        env: &Env,
        proposal: Proposal,
        approvers: ApproverSet,
        rule: Option<String>,
        schemas: Vec<Digest>,
    ) -> Approval {
        let bundle = Bundle(proposal.subjects);
        let now = env.now_ms;
        let mut a = Approval {
            id: new_id(env),
            digest: bundle.digest(),
            bundle,
            schemas,
            approvers,
            proposer: proposal.proposer,
            reason: proposal.reason,
            state: State::Proposed,
            lifetime: proposal.lifetime,
            created_ms: now,
            expires_ms: now.saturating_add(proposal.lifetime.pending_ms()),
            rule,
            decisions: Vec::new(),
            run: None,
            ended: None,
            after: proposal.after,
            floor: None,
            held_until_ms: None,
        };
        if a.approvers.is_empty() {
            a.state = State::Approved;
            a.expires_ms = now.saturating_add(USE_TTL_MS);
            a.decisions.push(Decided {
                by: "policy".into(),
                party: None,
                approve: true,
                via: Via::Policy,
                at_ms: now,
                reason: a.rule.clone().unwrap_or_default(),
                waives: Vec::new(),
            });
        }
        a
    }

    /// The passkey challenge's purpose, binding a signature to this record and digest.
    pub fn purpose(&self) -> String {
        format!("approvals:{}:{}", self.id, self.digest)
    }

    /// The slots filled so far, by approving decisions.
    pub fn filled(&self) -> Vec<Party> {
        self.decisions
            .iter()
            .filter(|d| d.approve)
            .filter_map(|d| d.party.clone())
            .collect()
    }

    /// The parties still to approve.
    pub fn missing(&self) -> Vec<Party> {
        self.approvers.missing(&self.filled())
    }

    /// Whether it is approved and held at `now_ms`: a delegate approved it, and its hold
    /// has not passed.
    pub fn is_held(&self, now_ms: i64) -> bool {
        self.state == State::Approved && self.held_until_ms.is_some_and(|t| now_ms < t)
    }

    /// The approving decisions made under a grant.
    pub fn delegated(&self) -> impl Iterator<Item = &Decided> {
        self.decisions
            .iter()
            .filter(|d| d.approve && matches!(d.via, Via::Grant(_)))
    }

    /// The person (an owner of the set) stops it while it is held: it is refused before it
    /// runs. Signed in is enough (stopping only narrows); `approvals.held` when it is not
    /// held, `approval.approver` when they hold no owner's party of it.
    pub fn stop(&mut self, by: &Approver, reason: &str, now_ms: i64) -> Result<(), Problems> {
        self.open(now_ms)?;
        if !self.is_held(now_ms) {
            return Err(Problems::one(problem(
                crate::codes::HELD,
                self,
                format!("approval {} is not held: there is nothing to stop", self.id),
            )));
        }
        let owner = self
            .approvers
            .parties()
            .iter()
            .find(|p| matches!(p, Party::Owner(_)) && by.holds.contains(p) && !by.delegated());
        if owner.is_none() {
            return Err(Problems::one(
                problem(
                    codes::approval::APPROVER,
                    self,
                    format!("only the person stops {}", self.id),
                )
                .with("approver", by.id.as_str()),
            ));
        }
        self.decide(by, false, &self.digest.to_string(), reason, now_ms)
    }

    /// Ends it in `state` with `code` and a message; answers the problem to report.
    pub fn end(
        &mut self,
        state: State,
        code: Code,
        message: impl Into<String>,
        data: Value,
    ) -> Problem {
        let message = message.into();
        self.state = state;
        self.ended = Some(Ended {
            code: code.clone(),
            message: message.clone(),
            data: data.clone(),
        });
        let mut p = problem(code, self, message);
        if let Value::Object(m) = data {
            for (k, v) in m {
                p = p.with(k, v);
            }
        }
        p
    }

    /// Whether it is past its time and not yet ended.
    pub fn is_due(&self, now_ms: i64) -> bool {
        !self.state.ended() && now_ms >= self.expires_ms
    }

    /// Marks it expired when it is past its time, or its digest is of an older schema;
    /// answers whether it did.
    pub fn expire(&mut self, now_ms: i64) -> bool {
        if self.state.ended() {
            return false;
        }
        if !self.digest.is_current() {
            self.end(
                State::Expired,
                codes::approval::EXPIRED,
                "it was made under an older digest schema: propose it again",
                json!({"schema": self.digest.schema()}),
            );
            return true;
        }
        if now_ms >= self.expires_ms {
            self.end(
                State::Expired,
                codes::approval::EXPIRED,
                "it waited too long",
                json!({"expires_ms": self.expires_ms}),
            );
            return true;
        }
        false
    }

    /// Refuses it when it has ended, expiring it first when it is due.
    pub fn open(&mut self, now_ms: i64) -> Result<(), Problems> {
        self.expire(now_ms);
        let code = match self.state {
            State::Proposed | State::Approved => return Ok(()),
            State::Executed => codes::approval::USED,
            State::Denied => codes::approval::DENIED,
            State::Expired => codes::approval::EXPIRED,
            State::Stale => codes::approval::STALE,
        };
        let message = match &self.ended {
            Some(e) => format!("approval {} has ended: {}", self.id, e.message),
            None => format!(
                "approval {} is {}: every approval is used once",
                self.id,
                self.state.name()
            ),
        };
        Err(Problems::one(problem(code, self, message)))
    }

    /// `approver` approves (`approve`) or refuses it, having signed for `digest`, at `now_ms`.
    ///
    /// Only an open approval is answered. An approval must be for this digest; it fills one
    /// slot of the set the approver holds and no one has filled, one slot per approver;
    /// once every slot is filled it is approved and must run within [`USE_TTL_MS`]. A refusal
    /// by anyone holding a party of the set denies it, before it runs.
    pub fn decide(
        &mut self,
        approver: &Approver,
        approve: bool,
        digest: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), Problems> {
        self.open(now_ms)?;
        let no_passkey = match &approver.via {
            Via::Session => true,
            Via::Remote { passkey, .. } => !passkey,
            _ => false,
        };
        if approve && no_passkey {
            return Err(Problems::one(
                problem(
                    codes::approval::APPROVER,
                    self,
                    format!(
                        "approving {} takes a passkey; signed in, {} may only refuse or stop it",
                        self.id, approver.id
                    ),
                )
                .with("approver", approver.id.as_str()),
            ));
        }
        if approve && approver.delegated() {
            self.may_delegate(approver, reason)?;
        }
        if approve && digest != self.digest.to_string() {
            return Err(Problems::one(
                problem(
                    codes::approval::DIGEST,
                    self,
                    format!("approval {} is for another digest", self.id),
                )
                .with("expected", self.digest.to_string())
                .with("signed", digest),
            ));
        }
        if approve && self.state == State::Approved {
            return Err(Problems::one(problem(
                codes::approval::USED,
                self,
                format!("approval {} is already approved", self.id),
            )));
        }
        let wrong = |why: String| {
            Problems::one(
                problem(codes::approval::APPROVER, self, why)
                    .with("approver", approver.id.as_str())
                    .with("holds", json!(approver.holds))
                    .with("missing", json!(self.missing())),
            )
        };
        if !approve {
            let party = self
                .approvers
                .parties()
                .iter()
                .find(|want| approver.holds.iter().any(|h| want.filled_by(h)))
                .cloned()
                .ok_or_else(|| {
                    wrong(format!(
                        "{} is not one of those who approve {}",
                        approver.id, self.id
                    ))
                })?;
            let held = self.is_held(now_ms);
            self.decisions.push(Decided {
                by: approver.id.clone(),
                party: Some(party),
                approve: false,
                via: approver.via.clone(),
                at_ms: now_ms,
                reason: reason.to_owned(),
                waives: Vec::new(),
            });
            let message = if held {
                format!("{} stopped it during its hold, before it ran", approver.id)
            } else {
                format!("{} refused it", approver.id)
            };
            self.end(
                State::Denied,
                codes::approval::DENIED,
                message,
                json!({"by": approver.id, "held": held}),
            );
            return Ok(());
        }
        if self
            .decisions
            .iter()
            .any(|d| d.approve && d.by == approver.id)
        {
            return Err(wrong(format!(
                "{} has already approved {}: one approver fills one slot",
                approver.id, self.id
            )));
        }
        let missing = self.missing();
        let slot = missing
            .iter()
            .find(|want| approver.holds.contains(want))
            .or_else(|| {
                missing
                    .iter()
                    .find(|want| approver.holds.iter().any(|h| want.filled_by(h)))
            })
            .cloned()
            .ok_or_else(|| {
                wrong(format!(
                    "{} holds no party {} still needs ({})",
                    approver.id,
                    self.id,
                    ApproverSet::of(missing.clone()).words()
                ))
            })?;
        self.decisions.push(Decided {
            by: approver.id.clone(),
            party: Some(slot),
            approve: true,
            via: approver.via.clone(),
            at_ms: now_ms,
            reason: reason.to_owned(),
            waives: if approver.delegated() {
                approver.waives.clone()
            } else {
                Vec::new()
            },
        });
        if self.missing().is_empty() {
            self.state = State::Approved;
            let from = if self.delegated().next().is_some() {
                let hold = approver
                    .hold_ms
                    .unwrap_or(DEFAULT_HOLD_MS)
                    .clamp(MIN_HOLD_MS, MAX_HOLD_MS);
                let until = now_ms.saturating_add(hold);
                self.held_until_ms = Some(until);
                until
            } else {
                now_ms
            };
            self.expires_ms = from.saturating_add(USE_TTL_MS);
        }
        Ok(())
    }

    /// Answers it with a decision made on another platform (see [`Remote`]): the approval
    /// must be this one, every subject must be in `remote.target` on this platform, and the
    /// party filled is the owner of `remote.space` there. The rest is [`Approval::decide`]'s:
    /// the digest, a slot of the set still open, a passkey to approve.
    pub fn decide_remote(
        &mut self,
        remote: &Remote,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), Problems> {
        let wrong = |why: String| {
            Problems::one(
                problem(codes::approval::APPROVER, self, why)
                    .with("platform", remote.platform.as_str())
                    .with("approval", remote.approval.as_str()),
            )
        };
        if remote.approval != self.id {
            return Err(wrong(format!(
                "the decision from {} is for approval {}, not {}",
                remote.platform, remote.approval, self.id
            )));
        }
        if let Some(s) = self
            .bundle
            .0
            .iter()
            .find(|s| !s.to.space.is_local() || s.to.space.id != remote.target)
        {
            return Err(wrong(format!(
                "the decision from {} is for {}, but {} changes {}",
                remote.platform, remote.target, self.id, s.to.space
            )));
        }
        let approver = Approver {
            id: remote.person.clone(),
            holds: vec![Party::Owner(pigeon_kit::SpaceRef::remote(
                remote.platform.clone(),
                remote.space.clone(),
            ))],
            via: Via::Remote {
                platform: remote.platform.clone(),
                passkey: remote.passkey,
            },
            hold_ms: None,
            waives: Vec::new(),
        };
        self.decide(&approver, remote.approve, &remote.digest, reason, now_ms)
    }

    /// Whether a delegate may approve it at all: a reason given, the floor worked out when it
    /// was filed, no bar the delegate's grant does not lift, and the person alone asked for.
    fn may_delegate(&self, approver: &Approver, reason: &str) -> Result<(), Problems> {
        if reason.trim().is_empty() {
            return Err(Problems::one(
                problem(
                    crate::codes::REASON,
                    self,
                    format!("{} must say why it approves {}", approver.id, self.id),
                )
                .with("approver", approver.id.as_str()),
            ));
        }
        let Some(bars) = &self.floor else {
            return Err(Problems::one(problem(
                codes::approval::FLOOR,
                self,
                format!(
                    "{} was filed without its floor worked out, so it stays with the person",
                    self.id
                ),
            )));
        };
        if !matches!(self.approvers.parties(), [Party::Owner(_)]) {
            return Err(Problems::one(
                problem(
                    codes::approval::FLOOR,
                    self,
                    format!(
                        "{} needs {}: a delegate stands in only for the person alone",
                        self.id,
                        self.approvers.words()
                    ),
                )
                .with("why", "parties"),
            ));
        }
        crate::floor::refuse(&self.id, bars, &approver.waives)
    }
}

/// Whether `proposer` may file another proposal, given the approvals kept: at most
/// [`MAX_PENDING_PER_PROPOSER`] waiting at once, and a bundle of 1 to [`MAX_SUBJECTS`].
pub fn admit(kept: &[Approval], proposal: &Proposal, now_ms: i64) -> Result<(), Problems> {
    let n = proposal.subjects.len();
    if n == 0 || n > MAX_SUBJECTS {
        return Err(Problems::one(
            Problem::error(
                crate::codes::BUNDLE,
                format!("a proposal holds 1 to {MAX_SUBJECTS} subjects, not {n}"),
            )
            .at_path("subjects"),
        ));
    }
    let waiting = kept
        .iter()
        .filter(|a| {
            a.proposer == proposal.proposer && a.state == State::Proposed && !a.is_due(now_ms)
        })
        .count();
    if waiting >= MAX_PENDING_PER_PROPOSER {
        return Err(Problems::one(
            Problem::error(
                crate::codes::TOO_MANY,
                format!(
                    "{} already has {waiting} proposals waiting; at most {MAX_PENDING_PER_PROPOSER}",
                    proposal.proposer
                ),
            )
            .with("waiting", waiting),
        ));
    }
    Ok(())
}

/// The longest answer a run keeps, as canonical JSON.
pub const RESULT_MAX: usize = 8 * 1024;

/// An answer as a run keeps it: when too long, only a note saying so. (Sensitive values never
/// reach it: the executor's answers are the host's tool answers, which carry none.)
pub fn kept_result(v: &Value) -> Value {
    if pigeon_kit::change::canonical(v).len() > RESULT_MAX {
        json!({"truncated": true, "note": "the answer was too long to keep; read the state again"})
    } else {
        v.clone()
    }
}
