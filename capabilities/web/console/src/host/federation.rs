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

use pigeon_identity_membership::{Access, Role};
use pigeon_kit::address::SpaceRef;
use pigeon_kit::declare::ToolSpec;
use pigeon_kit::{Address, Declaration};
use pigeon_spaces::Record;
use pigeon_spaces_federation::Caller;
use serde::{Deserialize, Serialize};

use super::OWNER;
use crate::NAME;

/// The read of a space's proposals another platform's console shows.
pub const PROPOSALS: &str = "proposals";
/// The read of the executor's last look at the space's account.
pub const ACCOUNT: &str = "account";
/// Both shared reads.
pub const SHARED: &[&str] = &[PROPOSALS, ACCOUNT];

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

/// The peers `record` reads: each `[[accept]]` row for the owner through the console naming a
/// space on a platform a `[[trust]]` row trusts, with the shared reads it accepts (every one,
/// when the row lists none).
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
            .filter(|t| a.tools.as_ref().is_none_or(|ts| ts.contains(&full(t))))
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

/// A proposal as another platform's console reads it (`proposals`): what it would do and
/// where it is, never its inputs, who sent it or how it was approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedProposal {
    pub id: String,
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
    /// The plan's digest its card showed.
    pub digest: String,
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

/// What the owner's console read from one peer: the reads that answered, and why any did not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PeerRead {
    pub space: String,
    pub platform: String,
    /// Newest first; none when the read is not shared or did not answer.
    pub proposals: Option<Vec<SharedProposal>>,
    /// The `account` read's answer.
    pub account: Option<serde_json::Value>,
    /// Whether this space approves its proposals.
    #[serde(default)]
    pub approver: bool,
    /// What went wrong, said to the owner only.
    pub errors: Vec<String>,
}

impl PeerRead {
    pub fn new(peer: &Peer) -> PeerRead {
        PeerRead {
            space: peer.space.clone(),
            platform: peer.platform.clone(),
            proposals: None,
            account: None,
            approver: false,
            errors: Vec::new(),
        }
    }

    /// When the peer's executor last read its account.
    pub fn account_read_ms(&self) -> Option<i64> {
        self.account.as_ref()?.get("read_at_ms")?.as_i64()
    }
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
}
