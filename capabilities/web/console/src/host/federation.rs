//! What a host's console needs to read across platforms (plan.md, "Owned through federation";
//! F2), pure: the two reads it shares, the paths it answers them on, who the console's caller
//! is, and which peers its record reads. The decisions are `spaces.federation`'s; the host
//! signs, sends, keeps tokens and answers.
//!
//! ```text
//! this console                                   the peer (another platform)
//! permitted_out → sign (TRUST_KEY) ──POST TOKEN──▶ exchange → issue, keep the token's hash
//!                 ◀── access_token (5 minutes) ──
//! ──POST CALL {tool}, Bearer access_token──────▶ permitted_in → the read's answer
//! ```
//!
//! Every call is decided again on the peer against its records as they are then, so a removed
//! `[[share]]` or `[[trust]]` row ends it at once; this side drops a peer whose `[[accept]]`
//! or `[[trust]]` row is gone before it asks.
//!
//! A proposer key crosses the same way an approval does, and only by its hash: the command
//! line makes a key, keeps it, and prints a request ([`ProposerRequest`]); the owner pastes it
//! here under the trusted space, confirms with their passkey ([`REMOTE_PROPOSER_BEGIN`],
//! [`REMOTE_PROPOSER_FINISH`]); this platform signs an `identity.oauth::proposer` assertion and
//! sends it to [`PROPOSER`] there, which keeps the record by the hash. A revocation names the
//! key by its id, as [`PROPOSERS`] lists it.

use pigeon_identity_membership::{Access, Role};
use pigeon_identity_oauth::proposer::{
    self as oauth_proposer, ID_LEN, clean_label, is_hash, key_id,
};
use pigeon_identity_passkeys::{ProposerBinding, b64url, proposer_purpose, unb64url};
use pigeon_kit::address::SpaceRef;
use pigeon_kit::declare::ToolSpec;
use pigeon_kit::{Address, Declaration, Problem, Problems};
use pigeon_spaces::Record;
use pigeon_spaces_federation::Caller;
use serde::{Deserialize, Serialize};

use super::{OWNER, PROPOSER_TTL_MS};
use crate::{NAME, codes};

/// The read of a space's proposals another platform's console shows.
pub const PROPOSALS: &str = "proposals";
/// The read of the executor's last look at the space's account.
pub const ACCOUNT: &str = "account";
/// The read of the space's proposer keys: each one's id, label and dates, never its hash.
pub const PROPOSERS: &str = "proposers";
/// The read of the space's secret slots and the hashes waiting for an approver
/// (`host::secrets::SharedSecrets`): never a value.
pub const SECRETS: &str = "secrets";
/// The read of the space's import runs (`host::imports::shared::SharedRuns`): each run's
/// state, timestamps and counts, never its source, a key or an error's text.
pub const IMPORTS: &str = "imports";
/// Every shared read.
pub const SHARED: &[&str] = &[PROPOSALS, ACCOUNT, PROPOSERS, SECRETS, IMPORTS];
/// The shared reads an `[[accept]]` row that lists none reads. `proposers`, `secrets` and
/// `imports` are read only where the row names them: a peer on an older runtime does not
/// answer them.
pub const DEFAULT_READS: &[&str] = &[PROPOSALS, ACCOUNT];

/// Where another platform exchanges its assertion for a token (RFC 8693, as JSON).
pub const TOKEN: &str = "/_pigeon/federation/token";
/// Where a token's call is answered: `{"tool": "web.console.proposals"}`.
pub const CALL: &str = "/_pigeon/federation/call";
/// Where exchanged tokens are kept, by hash, until they expire.
pub const TOKENS: &str = "_pigeon/federation/tokens/";

/// Where another platform sends a decision on a proposal waiting here: `{"assertion": …}`,
/// an `identity.oauth::approval` assertion its trust key signed.
pub const APPROVE: &str = "/_pigeon/federation/approve";

/// The owner's console, deciding on a trusted space's proposal: the passkey ceremony's two
/// steps ([`RemoteTarget`], then [`RemoteFinish`]), and a refusal (signed in, no passkey).
pub const REMOTE_BEGIN: &str = "/_pigeon/console/remote/begin";
pub const REMOTE_FINISH: &str = "/_pigeon/console/remote/finish";
pub const REMOTE_REJECT: &str = "/_pigeon/console/remote/reject";

/// Where another platform sends a proposer key for a space here, or its revocation:
/// `{"assertion": …}` ([`Proposer`]), an `identity.oauth::proposer` assertion its trust key
/// signed. Its owner must be one of the host's approvers.
pub const PROPOSER: &str = "/_pigeon/federation/proposer";

/// The owner's console, issuing or revoking a trusted space's proposer key: the passkey
/// ceremony's two steps ([`RemoteProposer`], answered [`RemoteProposerBegun`]; then
/// [`RemoteProposerFinish`]).
pub const REMOTE_PROPOSER_BEGIN: &str = "/_pigeon/console/remote/proposer/begin";
pub const REMOTE_PROPOSER_FINISH: &str = "/_pigeon/console/remote/proposer/finish";

/// The app a console calls through, as a `[[share]]` or `[[accept]]` row names it. A grant
/// across platforms names its app (`*` never crosses).
pub const APP: &str = "console";

/// The object an exchanged token is kept at.
pub fn token_key(hash: &str) -> String {
    format!("{TOKENS}{hash}")
}

/// A platform's issuer: the origin of its name.
pub fn issuer(name: &str) -> String {
    format!("https://{}", name.to_ascii_lowercase())
}

/// A shared read's full name, as rows and scopes write it: `web.console.proposals`.
pub fn full(tool: &str) -> String {
    format!("{NAME}.{tool}")
}

/// The shared read a full name names, if it is one.
pub fn shared(full_name: &str) -> Option<&'static str> {
    let tool = full_name.strip_prefix(NAME)?.strip_prefix('.')?;
    SHARED.iter().copied().find(|t| *t == tool)
}

/// A shared read's declaration, as `spaces.federation::permitted_in` checks it.
pub fn spec(declaration: &Declaration, tool: &str) -> Option<ToolSpec> {
    declaration.find_tool(tool).cloned()
}

/// The console's caller: its owner, through the console.
pub fn caller() -> Caller {
    Caller::new(OWNER, APP, false)
}

/// The owner's access: the owner of `space`, the one space of this platform.
pub fn owner_access(space: &str) -> Access {
    Access::new(OWNER, Some(space)).space(space, Some(Role::Owner))
}

/// What a call names: the read, in the peer's space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub tool: String,
}

/// A peer this console reads: a space on a platform the record trusts, which the record
/// accepts reads from for the owner through the console.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    /// The peer space's id on its platform.
    pub space: String,
    /// Its platform's name.
    pub platform: String,
    /// Its issuer: where its endpoints are.
    pub origin: String,
    /// The shared reads accepted, by short name.
    pub tools: Vec<String>,
}

impl Peer {
    /// The address of one of its reads.
    pub fn address(&self, tool: &str) -> Address {
        Address {
            space: SpaceRef::remote(self.platform.clone(), self.space.clone()),
            capability: NAME.into(),
            tool: tool.into(),
        }
    }
}

/// Whether `record` shares the read `tool` (short name: `imports`) with `person` of `space`
/// on `platform` through the console: a `[[share]]` row for them listing it. What a call
/// that acts on what a read shows (plan.md F3) checks besides its signature.
pub fn shares(record: &Record, space: &str, platform: &str, person: &str, tool: &str) -> bool {
    let name = full(tool);
    record.share.iter().any(|s| {
        s.person == person
            && s.app == APP
            && s.tools.contains(&name)
            && SpaceRef::parse(&s.peer).is_ok_and(|p| {
                p.id == space
                    && p.platform
                        .as_deref()
                        .is_some_and(|x| x.eq_ignore_ascii_case(platform))
            })
    })
}

/// The peers `record` reads: each `[[accept]]` row for the owner through the console naming a
/// space on a platform a `[[trust]]` row trusts, with the shared reads it accepts
/// ([`DEFAULT_READS`] when the row lists none).
pub fn peers(record: &Record) -> Vec<Peer> {
    let mut out: Vec<Peer> = Vec::new();
    for a in &record.accept {
        if a.person != OWNER || a.app != APP {
            continue;
        }
        let Ok(peer) = SpaceRef::parse(&a.peer) else {
            continue;
        };
        let Some(platform) = peer.platform.as_deref() else {
            continue;
        };
        let Some(trust) = record.trusts(platform) else {
            continue;
        };
        let tools: Vec<String> = SHARED
            .iter()
            .filter(|t| match &a.tools {
                Some(ts) => ts.contains(&full(t)),
                None => DEFAULT_READS.contains(t),
            })
            .map(|t| (*t).to_owned())
            .collect();
        if tools.is_empty() {
            continue;
        }
        let platform = trust.platform.to_ascii_lowercase();
        match out
            .iter_mut()
            .find(|p| p.platform == platform && p.space == peer.id)
        {
            Some(p) => {
                for t in tools {
                    if !p.tools.contains(&t) {
                        p.tools.push(t);
                    }
                }
            }
            None => out.push(Peer {
                space: peer.id.clone(),
                platform,
                origin: trust.issuer.clone(),
                tools,
            }),
        }
    }
    out
}

/// A proposal as another platform's console reads it (`proposals`): what it would do, where
/// it is and, when a proposer key filed it, which key ([`super::proposer_words`]); never its
/// inputs, how it was approved or any other proposer's name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedProposal {
    pub id: String,
    /// The proposer key that filed it, in words: its label and id (`claude (dea7f4ebe1e6)`,
    /// plan.md I3), or its id when it has no label. None for a proposal filed otherwise (the
    /// owner, a delegate's name, an approver's own start) and from a space before 0.8.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub status: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub digest: String,
    pub lines: Vec<String>,
    pub kinds: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub approved_ms: Option<i64>,
    #[serde(default)]
    pub outcome: Option<SharedOutcome>,
    /// For a capability write's proposal, its write (`buckets.hydrate.start`): approved as a
    /// write ([`RemoteKind::Write`]), its lines the write's card (subject, job, budget). None
    /// for a host plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<String>,
}

impl SharedProposal {
    /// What its approval is: a host plan's, or a capability write's.
    pub fn kind(&self) -> RemoteKind {
        if self.write.is_some() {
            RemoteKind::Write
        } else {
            RemoteKind::Plan
        }
    }
}

/// What a proposal approved from another platform is, as the owner's passkey binds it here
/// (plan.md F1): a ceremony for one is never taken for the other. The assertion sent there is
/// the same for both (`identity.oauth::approval`, whose claims never change): its digest is
/// the plan's, or the write approval's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteKind {
    /// A host plan.
    #[default]
    Plan,
    /// A capability write (`buckets.hydrate.start`).
    Write,
}

impl RemoteKind {
    pub fn word(self) -> &'static str {
        match self {
            RemoteKind::Plan => "plan",
            RemoteKind::Write => "write",
        }
    }
}

/// How a shared proposal's run ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedOutcome {
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub at_ms: i64,
}

/// The `proposals` read's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedProposals {
    pub proposals: Vec<SharedProposal>,
    /// Whether the space that read them approves them (the host's `approvers`).
    #[serde(default)]
    pub approver: bool,
}

/// A proposal waiting on another platform, as the owner decides on it here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteTarget {
    pub platform: String,
    pub space: String,
    /// The proposal's id there.
    pub id: String,
    /// The digest its card showed: the plan's, or the write approval's.
    pub digest: String,
    /// What it is: the passkey binds it, so a ceremony for a plan is never one for a write.
    pub kind: RemoteKind,
}

/// The owner's passkey assertion for a [`RemoteTarget`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteFinish {
    #[serde(flatten)]
    pub target: RemoteTarget,
    pub assertion: serde_json::Value,
}

/// What [`APPROVE`] is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    pub assertion: String,
}

/// What [`PROPOSER`] is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposer {
    pub assertion: String,
}

/// What the owner's console read from one peer: the reads that answered, and why any did not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PeerRead {
    pub space: String,
    pub platform: String,
    /// Newest first; none when the read is not shared or did not answer.
    pub proposals: Option<Vec<SharedProposal>>,
    /// The `account` read's answer.
    pub account: Option<serde_json::Value>,
    /// The `proposers` read's answer, newest first; none when it is not shared or did not
    /// answer.
    #[serde(default)]
    pub proposers: Option<Vec<SharedProposer>>,
    /// The `secrets` read's answer; none when it is not shared or did not answer.
    #[serde(default)]
    pub secrets: Option<super::secrets::SharedSecrets>,
    /// The `imports` read's answer; none when it is not shared or did not answer.
    #[serde(default)]
    pub imports: Option<super::imports::shared::SharedRuns>,
    /// Whether this space approves its proposals.
    #[serde(default)]
    pub approver: bool,
    /// What went wrong, said to the owner only.
    pub errors: Vec<String>,
    /// The shared reads asked for, by short name.
    #[serde(default)]
    pub tools: Vec<String>,
}

impl PeerRead {
    pub fn new(peer: &Peer) -> PeerRead {
        PeerRead {
            space: peer.space.clone(),
            platform: peer.platform.clone(),
            proposals: None,
            account: None,
            proposers: None,
            secrets: None,
            imports: None,
            approver: false,
            errors: Vec::new(),
            tools: peer.tools.clone(),
        }
    }

    /// When the peer's executor last read its account.
    pub fn account_read_ms(&self) -> Option<i64> {
        self.account.as_ref()?.get("read_at_ms")?.as_i64()
    }
}

/// A proposer key as another platform's console reads it (`proposers`): its id, never its
/// hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedProposer {
    /// The first [`ID_LEN`] hex characters of its hash.
    pub id: String,
    pub label: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub revoked: bool,
}

/// The `proposers` read's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedProposers {
    pub proposers: Vec<SharedProposer>,
}

/// The `proposers` read from the keys as kept, by hash (or by id): newest first, each named
/// by its id only.
pub fn proposers_view(kept: &[(String, super::Proposer)]) -> SharedProposers {
    let mut proposers: Vec<SharedProposer> = kept
        .iter()
        .map(|(h, p)| SharedProposer {
            id: key_id(h).to_owned(),
            label: p.label.clone(),
            created_ms: p.created_ms,
            expires_ms: p.expires_ms,
            revoked: p.revoked,
        })
        .collect();
    proposers.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
    SharedProposers { proposers }
}

/// The record kept for a proposer key another platform issued (checked by
/// `spaces.federation::proposer_in`, its owner one of the approvers), at `now_ms`: by
/// `v.key_hash`, at `host::at::proposer`. None for a revocation.
pub fn proposer_record(v: &oauth_proposer::Verified, now_ms: i64) -> Option<super::Proposer> {
    (!v.revoke).then(|| super::Proposer {
        label: v.label.clone(),
        created_ms: now_ms,
        expires_ms: v.expires_ms,
        revoked: false,
    })
}

fn refused(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::PROPOSER, why))
}

/// The one kept hash whose id is `id`: what a revocation ends. None, or more than one (two
/// keys whose hashes begin alike), is refused, so a revocation never ends the wrong key.
pub fn revoked_hash<'a>(
    hashes: impl IntoIterator<Item = &'a str>,
    id: &str,
) -> Result<&'a str, Problems> {
    if !oauth_proposer::is_id(id) {
        return Err(refused(format!(
            "a key's id is {ID_LEN} lowercase hex characters"
        )));
    }
    let mut found = hashes.into_iter().filter(|h| is_hash(h) && key_id(h) == id);
    match (found.next(), found.next()) {
        (Some(h), None) => Ok(h),
        (None, _) => Err(refused(format!("no proposer key {id}"))),
        (Some(_), Some(_)) => Err(refused(format!(
            "more than one proposer key is {id}: revoke it where it was made"
        ))),
    }
}

/// The request the command line prints for a proposer key it made, and the owner pastes into
/// their console under the trusted space, one line:
///
/// ```text
/// pigeon-proposer:v1:<space>@<platform>:<key_hash>:<label, base64url without padding>
/// ```
///
/// The space and platform are the key's target (the space it proposes to); the hash is the
/// key's SHA-256, 64 lowercase hex; the label is at most 60 characters, none of them control
/// characters, and may be empty. Only the hash crosses: the key stays where it was made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposerRequest {
    pub space: String,
    pub platform: String,
    pub key_hash: String,
    pub label: String,
}

/// A request's first part.
pub const REQUEST_PREFIX: &str = "pigeon-proposer:v1:";

impl ProposerRequest {
    /// The request for `key_hash` to `space@platform`, its label cleaned
    /// (`identity.oauth::proposer::clean_label`) and its platform in lower case.
    pub fn new(space: &str, platform: &str, key_hash: &str, label: &str) -> Result<Self, Problems> {
        let r = ProposerRequest {
            space: space.to_owned(),
            platform: platform.to_ascii_lowercase(),
            key_hash: key_hash.to_owned(),
            label: clean_label(label),
        };
        r.check()?;
        Ok(r)
    }

    /// The one line the command line prints.
    pub fn text(&self) -> String {
        format!(
            "{REQUEST_PREFIX}{}@{}:{}:{}",
            self.space,
            self.platform,
            self.key_hash,
            b64url(self.label.as_bytes())
        )
    }

    /// Reads a pasted request (surrounding space trimmed); anything else is refused.
    pub fn parse(text: &str) -> Result<Self, Problems> {
        let bad = |why: &str| refused(format!("this is not a proposer key's request: {why}"));
        let rest = text
            .trim()
            .strip_prefix(REQUEST_PREFIX)
            .ok_or_else(|| bad(&format!("it does not begin {REQUEST_PREFIX}")))?;
        let parts: Vec<&str> = rest.split(':').collect();
        let [target, key_hash, label] = parts.as_slice() else {
            return Err(bad("it is not <space>@<platform>:<key hash>:<label>"));
        };
        let target = SpaceRef::parse(target).map_err(|_| bad("its target is not a space"))?;
        let Some(platform) = target.platform.clone() else {
            return Err(bad("its target names no platform (<space>@<platform>)"));
        };
        let label = unb64url(label, "label")
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| bad("its label is not base64url text"))?;
        let r = ProposerRequest {
            space: target.id,
            platform,
            key_hash: (*key_hash).to_owned(),
            label,
        };
        r.check()?;
        Ok(r)
    }

    fn check(&self) -> Result<(), Problems> {
        let target = format!("{}@{}", self.space, self.platform);
        if SpaceRef::parse(&target)
            .ok()
            .is_none_or(|t| t.id != self.space || t.platform.as_deref() != Some(&self.platform))
            || self.platform != self.platform.to_ascii_lowercase()
        {
            return Err(refused(format!("{target} is not a space on a platform")));
        }
        if !is_hash(&self.key_hash) {
            return Err(refused(
                "a proposer key is named by its SHA-256: 64 lowercase hex",
            ));
        }
        if clean_label(&self.label) != self.label {
            return Err(refused(
                "a label is at most 60 characters, none of them control characters",
            ));
        }
        Ok(())
    }
}

/// The owner's console, issuing a proposer key for a trusted space (`request`, the pasted
/// [`ProposerRequest`] text) or revoking one (`id`, as [`PROPOSERS`] lists it): exactly one.
/// [`REMOTE_PROPOSER_BEGIN`] is sent it as is and answers [`RemoteProposerBegun`];
/// [`REMOTE_PROPOSER_FINISH`] is sent it again with the expiry begin answered and the passkey's
/// assertion ([`RemoteProposerFinish`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteProposer {
    /// The trusted space's platform.
    pub platform: String,
    /// The trusted space.
    pub space: String,
    /// To issue: the request the command line printed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request: String,
    /// To revoke: the key's id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// When the key ends, as begin answered it; 0 at begin and to revoke.
    #[serde(default)]
    pub expires_ms: i64,
}

impl RemoteProposer {
    /// The expiry begin answers at `now_ms`: [`PROPOSER_TTL_MS`] on, or 0 to revoke.
    pub fn expiry(&self, now_ms: i64) -> i64 {
        if self.request.is_empty() {
            0
        } else {
            now_ms + PROPOSER_TTL_MS
        }
    }

    /// What the passkey binds, read from the body: the request, which must be for this
    /// trusted space, or the id; with the expiry it carries (at begin, [`Self::expiry`]).
    pub fn binding(&self) -> Result<ProposerBinding, Problems> {
        let platform = self.platform.to_ascii_lowercase();
        match (self.request.is_empty(), self.id.is_empty()) {
            (false, true) => {
                let r = ProposerRequest::parse(&self.request)?;
                if r.space != self.space || r.platform != platform {
                    return Err(refused(format!(
                        "the request is for {}@{}, not {}@{platform}",
                        r.space, r.platform, self.space
                    )));
                }
                Ok(ProposerBinding {
                    platform,
                    space: r.space,
                    key_hash: r.key_hash,
                    label: r.label,
                    expires_ms: self.expires_ms,
                    revoke: false,
                })
            }
            (true, false) => {
                if !oauth_proposer::is_id(&self.id) {
                    return Err(refused(format!(
                        "a key's id is {ID_LEN} lowercase hex characters"
                    )));
                }
                Ok(ProposerBinding {
                    platform,
                    space: self.space.clone(),
                    key_hash: self.id.clone(),
                    label: String::new(),
                    expires_ms: 0,
                    revoke: true,
                })
            }
            _ => Err(refused(
                "a proposer key is issued from a request or revoked by its id: one of them",
            )),
        }
    }

    /// The challenge purpose of `person`'s ceremony for it
    /// (`identity.passkeys::proposer_purpose`).
    pub fn purpose(&self, person: &str) -> Result<String, Problems> {
        Ok(proposer_purpose(person, &self.binding()?))
    }

    /// What is signed once `person`, owner of `home` here, confirmed it with their passkey.
    pub fn decision(&self, person: &str, home: &str) -> Result<oauth_proposer::Decision, Problems> {
        let b = self.binding()?;
        Ok(oauth_proposer::Decision {
            person: person.to_owned(),
            space: home.to_owned(),
            target: b.space,
            key_hash: b.key_hash,
            label: b.label,
            expires_ms: b.expires_ms,
            revoke: b.revoke,
            passkey: true,
        })
    }
}

/// What [`REMOTE_PROPOSER_BEGIN`] answers: the browser's options for the passkey, and the
/// expiry finish is sent back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteProposerBegun {
    pub options: serde_json::Value,
    pub expires_ms: i64,
}

/// The owner's passkey assertion for a [`RemoteProposer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteProposerFinish {
    #[serde(flatten)]
    pub target: RemoteProposer,
    pub assertion: serde_json::Value,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    const KEY: &str =
        "BJqZivj_I0AisOMo6Zvfju7ZHcwg1yTw35QgJkA1tdyH_DHAjCq4SfEDmFZi4F6jLSJRSnPJnX1ib0OWg4zRpiY";

    fn record(extra: &str) -> Record {
        pigeon_spaces::parse(&format!(
            "id = \"home-a\"\ntitle = \"Home A\"\naccount = {{ kind = \"home\" }}\n\n\
             [[trust]]\nplatform = \"platform-b.example.test\"\nowner = \"home-b\"\n\
             issuer = \"https://platform-b.example.test\"\nkeys = [{{ kid = \"k1\", public = \"{KEY}\" }}]\n\n{extra}"
        ))
        .unwrap()
    }

    #[test]
    fn a_peer_is_an_accepted_space_on_a_trusted_platform() {
        let r = record(
            "[[accept]]\npeer = \"home-b@platform-b.example.test\"\nperson = \"owner\"\napp = \"console\"\n\
             tools = [\"web.console.proposals\"]\n\n\
             [[accept]]\npeer = \"home-c@platform-c.example.test\"\nperson = \"owner\"\napp = \"console\"\n\n\
             [[accept]]\npeer = \"home-b@platform-b.example.test\"\nperson = \"someone\"\napp = \"console\"\n",
        );
        let p = peers(&r);
        assert_eq!(
            p,
            vec![Peer {
                space: "home-b".into(),
                platform: "platform-b.example.test".into(),
                origin: "https://platform-b.example.test".into(),
                tools: vec![PROPOSALS.into()],
            }]
        );
        let a = p[0].address(PROPOSALS);
        assert_eq!(a.space.platform.as_deref(), Some("platform-b.example.test"));
        assert_eq!((a.capability.as_str(), a.tool.as_str()), (NAME, PROPOSALS));
    }

    #[test]
    fn an_accept_without_tools_reads_both_and_the_names_round_trip() {
        let r = record(
            "[[accept]]\npeer = \"home-b@platform-b.example.test\"\nperson = \"owner\"\napp = \"console\"\n",
        );
        assert_eq!(peers(&r)[0].tools, vec![PROPOSALS, ACCOUNT]);
        let named = record(
            "[[accept]]\npeer = \"home-b@platform-b.example.test\"\nperson = \"owner\"\napp = \"console\"\n\
             tools = [\"web.console.proposals\", \"web.console.proposers\"]\n",
        );
        assert_eq!(peers(&named)[0].tools, vec![PROPOSALS, PROPOSERS]);
        assert_eq!(shared(&full(ACCOUNT)), Some(ACCOUNT));
        assert_eq!(shared("web.console.answer"), None);
        assert_eq!(shared("web.consoleproposals"), None);
        assert_eq!(
            issuer("Blue-Fig.Example.Test"),
            "https://blue-fig.example.test"
        );
        let d = crate::declaration();
        for t in SHARED {
            let s = spec(&d, t).expect("declared");
            assert!(s.shareable && s.access == pigeon_kit::declare::Access::Read);
        }
        let access = owner_access("home-a");
        assert_eq!(access.exact_role("home-a"), Some(Role::Owner));
        assert_eq!(caller().app, APP);
    }

    /// A placeholder key hash, never a real key's.
    const HASH: &str = "3f1c0e6b2a9d4e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f";

    fn kept(
        h: &str,
        label: &str,
        created_ms: i64,
        revoked: bool,
    ) -> (String, super::super::Proposer) {
        (
            h.to_owned(),
            super::super::Proposer {
                label: label.into(),
                created_ms,
                expires_ms: created_ms + PROPOSER_TTL_MS,
                revoked,
            },
        )
    }

    #[test]
    fn the_proposers_read_names_keys_by_id_only() {
        let other = format!("00{}", &HASH[2..]);
        let v = proposers_view(&[kept(HASH, "laptop", 1, false), kept(&other, "ci", 2, true)]);
        assert_eq!(
            v.proposers,
            vec![
                SharedProposer {
                    id: "00".to_owned() + &HASH[2..12],
                    label: "ci".into(),
                    created_ms: 2,
                    expires_ms: 2 + PROPOSER_TTL_MS,
                    revoked: true,
                },
                SharedProposer {
                    id: HASH[..12].into(),
                    label: "laptop".into(),
                    created_ms: 1,
                    expires_ms: 1 + PROPOSER_TTL_MS,
                    revoked: false,
                },
            ]
        );
        let text = serde_json::to_string(&v).unwrap();
        assert!(
            !text.contains(HASH) && !text.contains(&HASH[..13]),
            "{text}"
        );
        assert_eq!(PROPOSER_TTL_MS, oauth_proposer::MAX_TTL_MS);
    }

    #[test]
    fn the_proposers_read_is_declared_read_and_shareable() {
        let d = crate::declaration();
        let s = spec(&d, PROPOSERS).expect("declared");
        assert!(s.shareable && s.access == pigeon_kit::declare::Access::Read);
        assert_eq!(full(PROPOSERS), "web.console.proposers");
        assert_eq!(shared("web.console.proposers"), Some(PROPOSERS));
    }

    #[test]
    fn a_request_round_trips_and_anything_else_is_refused() {
        let r =
            ProposerRequest::new("tenant-a", "Example.Test", HASH, "laptop: work\u{7}").unwrap();
        assert_eq!(r.platform, "example.test");
        assert_eq!(r.label, "laptop: work");
        let text = r.text();
        assert!(text.starts_with("pigeon-proposer:v1:tenant-a@example.test:"));
        assert_eq!(ProposerRequest::parse(&format!("  {text}\n")).unwrap(), r);
        let empty = ProposerRequest::new("tenant-a", "example.test", HASH, "").unwrap();
        assert!(empty.text().ends_with(':'));
        assert_eq!(ProposerRequest::parse(&empty.text()).unwrap(), empty);

        let label = |s: &str| b64url(s.as_bytes());
        for bad in [
            String::new(),
            format!("pigeon-proposer:v2:tenant-a@example.test:{HASH}:"),
            format!("pigeon-proposer:v1:tenant-a:{HASH}:"),
            format!("pigeon-proposer:v1:Tenant A@example.test:{HASH}:"),
            format!("pigeon-proposer:v1:tenant-a@Example.test:{HASH}:"),
            format!(
                "pigeon-proposer:v1:tenant-a@example.test:{}:",
                HASH.to_uppercase()
            ),
            format!("pigeon-proposer:v1:tenant-a@example.test:{}:", &HASH[..12]),
            format!("pigeon-proposer:v1:tenant-a@example.test:{HASH}"),
            format!(
                "pigeon-proposer:v1:tenant-a@example.test:{HASH}:{}:x",
                label("a")
            ),
            format!("pigeon-proposer:v1:tenant-a@example.test:{HASH}:***"),
            format!(
                "pigeon-proposer:v1:tenant-a@example.test:{HASH}:{}",
                label(&"x".repeat(61))
            ),
            format!(
                "pigeon-proposer:v1:tenant-a@example.test:{HASH}:{}",
                label("a\nb")
            ),
            format!(
                "pigeon-proposer:v1:tenant-a@example.test:{HASH}:{}",
                b64url(&[0xff, 0xfe])
            ),
        ] {
            assert_eq!(
                ProposerRequest::parse(&bad).unwrap_err().codes(),
                ["web.console.proposer"],
                "{bad}"
            );
        }
        assert!(ProposerRequest::new("tenant-a", "example.test", "abc", "x").is_err());
    }

    #[test]
    fn the_ceremony_binds_the_request_for_this_space_or_an_id() {
        let text = ProposerRequest::new("tenant-a", "example.test", HASH, "laptop")
            .unwrap()
            .text();
        let mut t = RemoteProposer {
            platform: "example.test".into(),
            space: "tenant-a".into(),
            request: text.clone(),
            id: String::new(),
            expires_ms: 0,
        };
        t.expires_ms = t.expiry(1_000);
        assert_eq!(t.expires_ms, 1_000 + PROPOSER_TTL_MS);
        let b = t.binding().unwrap();
        assert_eq!(
            (b.key_hash.as_str(), b.label.as_str(), b.revoke),
            (HASH, "laptop", false)
        );
        let d = t.decision("person-b", "home-b").unwrap();
        assert_eq!(
            (d.space.as_str(), d.target.as_str()),
            ("home-b", "tenant-a")
        );
        assert!(d.passkey && !d.revoke);
        let p = t.purpose("person-b").unwrap();
        assert!(p.starts_with("console:write:proposer-remote:v1:"));
        let mut later = t.clone();
        later.expires_ms += 1;
        assert_ne!(later.purpose("person-b").unwrap(), p, "the expiry is bound");

        let finish: RemoteProposerFinish = serde_json::from_value(serde_json::json!({
            "platform": "example.test", "space": "tenant-a", "request": text,
            "expires_ms": t.expires_ms, "assertion": {"id": "c1"}
        }))
        .unwrap();
        assert_eq!(finish.target.purpose("person-b").unwrap(), p);

        let mut elsewhere = t.clone();
        elsewhere.space = "tenant-b".into();
        assert_eq!(
            elsewhere.binding().unwrap_err().codes(),
            ["web.console.proposer"]
        );

        let revoke = RemoteProposer {
            platform: "example.test".into(),
            space: "tenant-a".into(),
            request: String::new(),
            id: HASH[..12].into(),
            expires_ms: 0,
        };
        assert_eq!(revoke.expiry(1_000), 0);
        let b = revoke.binding().unwrap();
        assert!(b.revoke && b.key_hash == HASH[..12] && b.expires_ms == 0);
        assert_ne!(revoke.purpose("person-b").unwrap(), p);

        let mut both = revoke.clone();
        both.request = text;
        let mut neither = revoke.clone();
        neither.id.clear();
        let mut full_hash = revoke.clone();
        full_hash.id = HASH.into();
        for bad in [both, neither, full_hash] {
            assert_eq!(bad.binding().unwrap_err().codes(), ["web.console.proposer"]);
        }
    }

    #[test]
    fn a_revocation_ends_one_key_or_none() {
        let a = HASH.to_owned();
        let b = format!("{}0000", &HASH[..60]);
        let c = format!("ff{}", &HASH[2..]);
        let hashes = [a.as_str(), c.as_str()];
        assert_eq!(revoked_hash(hashes, &HASH[..12]).unwrap(), HASH);
        assert!(revoked_hash([c.as_str()], &HASH[..12]).is_err());
        assert!(
            revoked_hash([a.as_str(), b.as_str()], &HASH[..12]).is_err(),
            "ambiguous"
        );
        assert!(revoked_hash(hashes, HASH).is_err(), "an id, not a hash");
    }

    #[test]
    fn a_kept_record_follows_the_assertion() {
        let v = oauth_proposer::Verified {
            platform: "platform-b.example.test".into(),
            person: "person-b".into(),
            space: "home-b".into(),
            target: "tenant-a".into(),
            key_hash: HASH.into(),
            label: "laptop".into(),
            expires_ms: 9_000,
            revoke: false,
            jti: "j1".into(),
            jti_until_ms: 1,
        };
        let r = proposer_record(&v, 5).unwrap();
        assert_eq!(
            (r.label.as_str(), r.created_ms, r.expires_ms, r.revoked),
            ("laptop", 5, 9_000, false)
        );
        let mut v = v;
        v.revoke = true;
        assert!(proposer_record(&v, 5).is_none());
    }
}
