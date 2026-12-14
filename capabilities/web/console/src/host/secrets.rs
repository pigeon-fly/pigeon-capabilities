//! Worker secrets entered with the passkey (plan.md B2; design.md, "The three writes"): the
//! value for a slot a selection names (`${NAME}`) becomes the space Worker's secret `NAME`.
//! It is never shown, logged, kept in a bucket, a proposal, an audit record or an outcome:
//! the console keeps only that a slot was set, when and by whom ([`SecretSet`]), and, for a
//! value the command line holds, the slot and the value's hash until the owner approves
//! ([`SecretWaiting`]).
//!
//! Two ways in, one binding (`writes::bind_with`, the slot and the value's hash):
//!
//! - **On the page**: the owner pastes the value and confirms with the passkey in one
//!   ceremony: [`SECRET_BEGIN`] with `{capability, slot, hash}`, then [`SECRET_FINISH`] with
//!   `{capability, slot, value, assertion}`; the host sets it within that request.
//! - **From the command line** (`pigeon secret set <capability> <slot>`, the value on stdin):
//!   [`SECRET_PROPOSE`] with `{capability, slot, hash}` on the proposer key; the owner
//!   approves it in Settings › Secrets ([`SECRET_APPROVE_BEGIN`], [`SECRET_APPROVE_FINISH`]);
//!   then the command line sends the value once ([`SECRET_PUT`], `{id, value}`), checked
//!   against the approved hash, and the host sets it within that request. The value waits
//!   only in the command line's memory.
//!
//! **A headless space** (plan.md F2) has no page, so its approvers approve from theirs: the
//! command line proposes and puts as above, on its proposer key; the space shares its slots
//! and the hashes waiting ([`SharedSecrets`], the read `web.console.secrets`); the approver's
//! console approves a waiting hash with the passkey ([`REMOTE_SECRET_BEGIN`],
//! [`REMOTE_SECRET_FINISH`], the passkey bound by [`RemoteSecret::purpose`]: kind `secret`,
//! the space, the waiting id, the slot and the hash) and posts an `identity.oauth::approval`
//! assertion to [`FEDERATION_SECRET`], its `approval` the waiting id and its `digest`
//! [`approval_digest`] (the space, capability, slot and hash). Clearing a slot only narrows:
//! the owner's session is enough here ([`SECRET_CLEAR`]) and on an approver's console
//! ([`REMOTE_SECRET_CLEAR`]), which sends a refusal-shaped assertion (no passkey, `approve`
//! false) to [`FEDERATION_SECRET_CLEAR`], its digest [`clear_digest`]. Each path takes only
//! its own: a digest of one kind never matches another's.

use pigeon_identity_passkeys::{purpose, write_digest};
use pigeon_kit::Digest;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{KEY, esc, times};
use crate::writes::Slot;

/// The owner's ceremony on the page: `{capability, slot, hash}` gets the passkey's options.
pub const SECRET_BEGIN: &str = "/_pigeon/console/secrets/begin";
/// `{capability, slot, value, assertion}`: the value set as the Worker's secret.
pub const SECRET_FINISH: &str = "/_pigeon/console/secrets/finish";
/// The owner approves a secret the command line proposed: `{id}`, then `{id, assertion}`.
pub const SECRET_APPROVE_BEGIN: &str = "/_pigeon/console/secrets/approve/begin";
pub const SECRET_APPROVE_FINISH: &str = "/_pigeon/console/secrets/approve/finish";
/// The command line, on its proposer key: [`SecretProposal`], answered `{id, expires_ms}`.
pub const SECRET_PROPOSE: &str = "/_pigeon/console/secrets/propose";
/// The command line, on its proposer key, once approved: [`SecretPut`].
pub const SECRET_PUT: &str = "/_pigeon/console/secrets/put";
/// Settings' Secrets: [`secrets_section`].
pub const SETTINGS_SECRETS: &str = "/_pigeon/console/view/secrets";
/// The owner clears a slot, signed in (it only narrows): [`SlotRef`].
pub const SECRET_CLEAR: &str = "/_pigeon/console/secrets/clear";

/// Where an approver on another platform sends their approval of a secret waiting here:
/// `{"assertion": …}`, an `identity.oauth::approval` assertion for [`approval_digest`].
pub const FEDERATION_SECRET: &str = "/_pigeon/federation/secret";
/// Where an approver on another platform clears a slot here: `{"assertion": …}`, a refusal-
/// shaped `identity.oauth::approval` assertion for [`clear_digest`].
pub const FEDERATION_SECRET_CLEAR: &str = "/_pigeon/federation/secret/clear";
/// The owner's console, approving a trusted space's waiting secret: the passkey ceremony's two
/// steps ([`RemoteSecret`], then [`RemoteSecretFinish`]).
pub const REMOTE_SECRET_BEGIN: &str = "/_pigeon/console/remote/secret/begin";
pub const REMOTE_SECRET_FINISH: &str = "/_pigeon/console/remote/secret/finish";
/// The owner's console, clearing a trusted space's slot, signed in: [`RemoteSecretClear`].
pub const REMOTE_SECRET_CLEAR: &str = "/_pigeon/console/remote/secret/clear";

/// The passkey ceremony's action for a secret approved across platforms: never another
/// ceremony's, so neither's challenge answers the other's.
pub const SECRET_REMOTE: &str = "secret-remote";

/// How long a secret the command line proposed waits for the owner, and then for its value.
pub const SECRET_WAIT_MS: i64 = 15 * 60_000;

/// Where they are kept, under the console's prefix.
pub mod at {
    /// That `name` was set: [`super::SecretSet`].
    pub fn secret(name: &str) -> String {
        format!("_pigeon/console/secrets/set/{name}.json")
    }
    pub const SECRETS: &str = "_pigeon/console/secrets/set/";
    /// A secret the command line proposed: [`super::SecretWaiting`].
    pub fn waiting(id: &str) -> String {
        format!("_pigeon/console/secrets/waiting/{id}.json")
    }
    pub const WAITING: &str = "_pigeon/console/secrets/waiting/";
}

/// That a Worker secret was set through the console: never its value, nor its hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretSet {
    pub name: String,
    pub capability: String,
    pub set_ms: i64,
    /// The person whose passkey set it.
    pub by: String,
}

/// Who approved a waiting secret, with which passkey, when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretApproval {
    pub person: String,
    pub credential: String,
    pub at_ms: i64,
}

/// A secret the command line proposed: the slot and the value's hash (SHA-256, base64url,
/// `identity.passkeys::value_hash`), never the value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretWaiting {
    pub id: String,
    pub capability: String,
    pub slot: String,
    pub hash: String,
    /// The proposer key's id.
    pub by: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<SecretApproval>,
    /// Its value was sent and taken: never again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub used: bool,
}

impl SecretWaiting {
    /// Whether it still waits for the owner, or (approved) for its value.
    pub fn open(&self, now_ms: i64) -> bool {
        !self.used && now_ms < self.expires_ms
    }

    /// Where it is, in a word.
    pub fn word(&self, now_ms: i64) -> &'static str {
        match (self.used, self.open(now_ms), &self.approved) {
            (true, _, _) => "used",
            (_, false, _) => "expired",
            (_, true, None) => "waiting",
            (_, true, Some(_)) => "approved",
        }
    }
}

/// What the command line proposes: the slot and the value's hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretProposal {
    pub capability: String,
    pub slot: String,
    pub hash: String,
}

/// What the command line sends once the owner approved: the value, once. No `Debug`: it is
/// never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretPut {
    pub id: String,
    pub value: String,
}

/// A slot, as a clear names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotRef {
    pub capability: String,
    pub slot: String,
}

/// A slot as another platform's console reads it (`secrets`): whether it is set, when, by
/// whom. Never a value or its hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSlot {
    pub capability: String,
    pub slot: String,
    pub set: bool,
    #[serde(default)]
    pub set_ms: Option<i64>,
    #[serde(default)]
    pub by: Option<String>,
}

/// A secret the command line proposed, as another platform's console reads it: the slot and
/// the value's hash, never the value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedWaiting {
    pub id: String,
    pub capability: String,
    pub slot: String,
    pub hash: String,
    /// The proposer key's id.
    pub by: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// `waiting` (for an approver) or `approved` (for its value).
    pub status: String,
}

/// The `secrets` read's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSecrets {
    pub slots: Vec<SharedSlot>,
    pub waiting: Vec<SharedWaiting>,
}

/// The `secrets` read: each slot and whether it is set; the secrets still open at `now_ms`,
/// newest first.
pub fn shared_secrets(
    slots: &[(Slot, Option<SecretSet>)],
    waiting: &[SecretWaiting],
    now_ms: i64,
) -> SharedSecrets {
    let mut open: Vec<SharedWaiting> = waiting
        .iter()
        .filter(|w| w.open(now_ms))
        .map(|w| SharedWaiting {
            id: w.id.clone(),
            capability: w.capability.clone(),
            slot: w.slot.clone(),
            hash: w.hash.clone(),
            by: w.by.clone(),
            created_ms: w.created_ms,
            expires_ms: w.expires_ms,
            status: w.word(now_ms).to_owned(),
        })
        .collect();
    open.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
    SharedSecrets {
        slots: slots
            .iter()
            .map(|(s, set)| SharedSlot {
                capability: s.capability.clone(),
                slot: s.name.clone(),
                set: set.is_some(),
                set_ms: set.as_ref().map(|x| x.set_ms),
                by: set.as_ref().map(|x| x.by.clone()),
            })
            .collect(),
        waiting: open,
    }
}

/// The `digest` an approval assertion for a secret carries: the space it waits in, the slot
/// and the value's hash. The waiting id is the assertion's `approval`.
pub fn approval_digest(space: &str, capability: &str, slot: &str, hash: &str) -> String {
    Digest::of(
        "web.console.secret",
        &json!({"kind": "secret", "space": space, "capability": capability, "slot": slot, "hash": hash}),
    )
    .to_string()
}

/// The `digest` a clear's assertion carries: the space and the slot. Its `approval` is the
/// slot's name.
pub fn clear_digest(space: &str, capability: &str, slot: &str) -> String {
    Digest::of(
        "web.console.secret.clear",
        &json!({"kind": "secret-clear", "space": space, "capability": capability, "slot": slot}),
    )
    .to_string()
}

/// A secret waiting on another platform, as the owner approves it here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteSecret {
    pub platform: String,
    pub space: String,
    /// The waiting id there.
    pub id: String,
    pub capability: String,
    pub slot: String,
    /// The value's hash its card showed.
    pub hash: String,
}

impl RemoteSecret {
    /// The challenge purpose of `person`'s passkey for it: kind `secret`, that platform,
    /// space and waiting id, the slot and the hash.
    pub fn purpose(&self, person: &str) -> String {
        let d = write_digest(
            SECRET_REMOTE,
            person,
            &json!({"kind": "secret", "platform": self.platform.to_ascii_lowercase(),
                "space": self.space, "waiting": self.id}),
            &json!({"capability": self.capability, "slot": self.slot, "hash": self.hash}),
            None,
        );
        purpose(SECRET_REMOTE, &d)
    }

    /// The assertion's `digest`: [`approval_digest`].
    pub fn digest(&self) -> String {
        approval_digest(&self.space, &self.capability, &self.slot, &self.hash)
    }
}

/// The owner's passkey assertion for a [`RemoteSecret`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteSecretFinish {
    #[serde(flatten)]
    pub target: RemoteSecret,
    pub assertion: serde_json::Value,
}

/// A slot on another platform, as the owner clears it here (signed in).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteSecretClear {
    pub platform: String,
    pub space: String,
    pub capability: String,
    pub slot: String,
}

impl RemoteSecretClear {
    /// The assertion's `digest`: [`clear_digest`].
    pub fn digest(&self) -> String {
        clear_digest(&self.space, &self.capability, &self.slot)
    }
}

/// What [`FEDERATION_SECRET`] and [`FEDERATION_SECRET_CLEAR`] are sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretAssertion {
    pub assertion: String,
}

/// A slot as Settings shows it: whether it is set, and when, by whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotView<'a> {
    pub slot: &'a Slot,
    pub set: Option<&'a SecretSet>,
}

/// Settings' Secrets: each slot a selection names, `set` (when, by whom) or `not set`, with a
/// field and "Set with passkey"; then each secret the command line proposed that waits for
/// the owner, with "Approve with passkey". Never a value.
pub fn secrets_section(slots: &[SlotView<'_>], waiting: &[SecretWaiting], now_ms: i64) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Capabilities</p><h2>Secrets</h2>\
         <p class=\"meta\">A value is set as the Worker's secret with your passkey; it is never \
         shown again, here or anywhere.</p>",
    );
    if slots.is_empty() {
        h.push_str("<p class=\"empty\">No capability's settings name a secret.</p>");
    } else {
        h.push_str(
            "<div class=\"scroll\"><table><thead><tr><th>Capability</th><th>Secret</th>\
             <th>State</th><th><span class=\"sr\">Set</span></th></tr></thead><tbody>",
        );
        for v in slots {
            let s = v.slot;
            let state = match v.set {
                Some(set) => format!(
                    "set <span class=\"meta\">{} by {}</span> \
                     <button type=\"button\" class=\"btn btn-quiet\" data-secret-clear>Clear</button>",
                    times::in_text(set.set_ms, now_ms),
                    esc(&set.by)
                ),
                None => "not set".to_owned(),
            };
            let id = esc(&format!("secret-{}-{}", s.capability, s.name));
            h.push_str(&format!(
                "<tr data-capability=\"{c}\" data-slot=\"{n}\"><td><code>{c}</code></td>\
                 <td><code>{n}</code> <span class=\"meta\">{o}</span></td><td>{state}</td>\
                 <td><label class=\"sr\" for=\"{id}\">Value of {n}</label>\
                 <input id=\"{id}\" type=\"password\" autocomplete=\"off\" spellcheck=\"false\"> \
                 <button type=\"button\" class=\"btn\" data-secret-set>{KEY}Set with passkey</button></td></tr>",
                c = esc(&s.capability),
                n = esc(&s.name),
                o = esc(&s.option),
            ));
        }
        h.push_str("</tbody></table></div>");
    }
    let open: Vec<&SecretWaiting> = waiting
        .iter()
        .filter(|w| w.open(now_ms) && w.approved.is_none())
        .collect();
    if !open.is_empty() {
        h.push_str("<h3>From the command line</h3><ul>");
        for w in open {
            h.push_str(&format!(
                "<li><code>{}</code> for <code>{}</code>, proposed {} by <code>{}</code>; expires \
                 {}. <button type=\"button\" class=\"btn btn-primary\" \
                 data-secret-approve=\"{}\">{KEY}Approve with passkey</button></li>",
                esc(&w.slot),
                esc(&w.capability),
                times::in_text(w.created_ms, now_ms),
                esc(&w.by),
                times::until_in_text(w.expires_ms, now_ms),
                esc(&w.id),
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str("</section>\n");
    h
}

/// A trusted space's secrets, when it shares them: each slot set or not, with Clear when set
/// (signed in: it only narrows); each hash waiting for an approver, with the first characters
/// of its hash, to compare with what the command line printed, and Approve with passkey.
/// The space there decides whether this one may.
pub fn peer_secrets(p: &super::federation::PeerRead, now_ms: i64) -> String {
    let Some(s) = &p.secrets else {
        return String::new();
    };
    let data = format!(
        "data-platform=\"{}\" data-space=\"{}\"",
        esc(&p.platform),
        esc(&p.space)
    );
    let mut h = String::from("<div class=\"peer-secrets\"><h4>Secrets</h4>");
    if s.slots.is_empty() {
        h.push_str("<p>No capability's settings name a secret.</p>");
    } else {
        h.push_str("<ul>");
        for x in &s.slots {
            let state = match (x.set, x.set_ms) {
                (true, Some(at)) => format!(
                    "set {} by {} <button type=\"button\" class=\"btn btn-quiet\" data-remote-secret-clear {data} \
                     data-capability=\"{}\" data-slot=\"{}\">Clear</button>",
                    times::in_text(at, now_ms),
                    esc(x.by.as_deref().unwrap_or("")),
                    esc(&x.capability),
                    esc(&x.slot),
                ),
                (true, None) => "set".to_owned(),
                (false, _) => "not set".to_owned(),
            };
            h.push_str(&format!(
                "<li><code>{}</code> of <code>{}</code>: {state}</li>",
                esc(&x.slot),
                esc(&x.capability)
            ));
        }
        h.push_str("</ul>");
    }
    for w in s.waiting.iter().filter(|w| w.status == "waiting") {
        h.push_str(&format!(
            "<p><code>{slot}</code> of <code>{cap}</code> from the command line (key <code>{by}</code>), \
             hash <code>{short}&hellip;</code>; expires {until}. \
             <button type=\"button\" class=\"btn btn-primary\" data-remote-secret-approve {data} \
             data-id=\"{id}\" data-capability=\"{cap}\" data-slot=\"{slot}\" data-hash=\"{hash}\">{KEY}Approve with passkey</button></p>",
            slot = esc(&w.slot),
            cap = esc(&w.capability),
            by = esc(&w.by),
            short = esc(&w.hash.chars().take(12).collect::<String>()),
            until = times::until_in_text(w.expires_ms, now_ms),
            id = esc(&w.id),
            hash = esc(&w.hash),
        ));
    }
    h.push_str("</div>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_shows_set_or_not_set_and_what_waits() {
        let a = Slot {
            capability: "buckets.hydrate".into(),
            option: "source_key".into(),
            name: "SOURCE_SECRET".into(),
        };
        let b = Slot {
            name: "OTHER_SECRET".into(),
            ..a.clone()
        };
        let set = SecretSet {
            name: "SOURCE_SECRET".into(),
            capability: "buckets.hydrate".into(),
            set_ms: 0,
            by: "owner".into(),
        };
        let w = SecretWaiting {
            id: "00ab".into(),
            capability: "buckets.hydrate".into(),
            slot: "OTHER_SECRET".into(),
            hash: "h".repeat(43),
            by: "cli-key".into(),
            created_ms: 0,
            expires_ms: SECRET_WAIT_MS,
            approved: None,
            used: false,
        };
        let h = secrets_section(
            &[
                SlotView {
                    slot: &a,
                    set: Some(&set),
                },
                SlotView {
                    slot: &b,
                    set: None,
                },
            ],
            std::slice::from_ref(&w),
            1,
        );
        assert!(h.contains("<td>set <span"));
        assert!(h.contains("<td>not set</td>"));
        assert!(h.contains("data-secret-approve=\"00ab\""));
        assert!(!h.contains(&w.hash), "the hash is never shown");
        assert_eq!(w.word(1), "waiting");
        assert_eq!(w.word(SECRET_WAIT_MS), "expired");
        let none = secrets_section(&[], &[w], SECRET_WAIT_MS);
        assert!(none.contains("No capability") && !none.contains("data-secret-approve"));
    }

    fn waiting(id: &str, created_ms: i64) -> SecretWaiting {
        SecretWaiting {
            id: id.into(),
            capability: "buckets.hydrate".into(),
            slot: "SOURCE_SECRET".into(),
            hash: "h".repeat(43),
            by: "cli-key".into(),
            created_ms,
            expires_ms: created_ms + SECRET_WAIT_MS,
            approved: None,
            used: false,
        }
    }

    #[test]
    fn the_shared_read_lists_slots_and_open_hashes_never_a_value() {
        let slot = Slot {
            capability: "buckets.hydrate".into(),
            option: "source_key".into(),
            name: "SOURCE_SECRET".into(),
        };
        let set = SecretSet {
            name: "SOURCE_SECRET".into(),
            capability: "buckets.hydrate".into(),
            set_ms: 5,
            by: "owner".into(),
        };
        let mut used = waiting("00cc", 3);
        used.used = true;
        let r = shared_secrets(
            &[(slot.clone(), Some(set)), (slot, None)],
            &[waiting("00aa", 1), waiting("00bb", 2), used],
            10,
        );
        assert_eq!(r.slots.len(), 2);
        assert!(r.slots[0].set && r.slots[0].set_ms == Some(5));
        assert!(!r.slots[1].set && r.slots[1].by.is_none());
        let ids: Vec<&str> = r.waiting.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["00bb", "00aa"], "open ones, newest first");
        assert_eq!(r.waiting[0].status, "waiting");
        let later = shared_secrets(&[], &[waiting("00aa", 1)], 1 + SECRET_WAIT_MS);
        assert!(later.waiting.is_empty(), "an expired one is not shared");
    }

    #[test]
    fn each_kind_binds_its_own_digest_and_passkey() {
        let t = RemoteSecret {
            platform: "Home-B.example.test".into(),
            space: "home-b".into(),
            id: "00aa".into(),
            capability: "buckets.hydrate".into(),
            slot: "SOURCE_SECRET".into(),
            hash: "h".repeat(43),
        };
        let p = t.purpose("owner");
        assert!(p.starts_with("console:write:secret-remote:v1:"), "{p}");
        let mut other = t.clone();
        other.hash = "g".repeat(43);
        assert_ne!(other.purpose("owner"), p, "the hash is bound");
        assert_ne!(other.digest(), t.digest());
        let mut elsewhere = t.clone();
        elsewhere.id = "00bb".into();
        assert_ne!(elsewhere.purpose("owner"), p, "the waiting id is bound");
        assert_ne!(t.purpose("someone"), p, "the person is bound");
        let mut lower = t.clone();
        lower.platform = "home-b.example.test".into();
        assert_eq!(lower.purpose("owner"), p);
        assert!(t.digest().starts_with("v1:"));
        let c = RemoteSecretClear {
            platform: t.platform.clone(),
            space: t.space.clone(),
            capability: t.capability.clone(),
            slot: t.slot.clone(),
        };
        assert_ne!(c.digest(), t.digest());
        assert_ne!(
            clear_digest("home-c", "buckets.hydrate", "SOURCE_SECRET"),
            c.digest(),
            "the space is bound"
        );
    }

    #[test]
    fn a_trusted_space_s_secrets_are_listed_with_approve_and_clear() {
        let mut p = super::super::federation::PeerRead {
            space: "home-b".into(),
            platform: "home-b.example.test".into(),
            proposals: None,
            account: None,
            proposers: None,
            secrets: None,
            imports: None,
            approver: true,
            errors: vec![],
            tools: vec![],
        };
        assert_eq!(peer_secrets(&p, 0), "");
        p.secrets = Some(SharedSecrets {
            slots: vec![
                SharedSlot {
                    capability: "buckets.hydrate".into(),
                    slot: "SOURCE_SECRET".into(),
                    set: true,
                    set_ms: Some(0),
                    by: Some("owner@home-a.example.test".into()),
                },
                SharedSlot {
                    capability: "buckets.hydrate".into(),
                    slot: "SOURCE_KEY_ID".into(),
                    set: false,
                    set_ms: None,
                    by: None,
                },
            ],
            waiting: shared_secrets(&[], &[waiting("00aa", 0)], 1).waiting,
        });
        let h = peer_secrets(&p, 0);
        assert!(h.contains("data-remote-secret-clear"));
        assert_eq!(h.matches("data-remote-secret-clear").count(), 1);
        assert!(h.contains("data-remote-secret-approve") && h.contains("data-id=\"00aa\""));
        assert!(h.contains("<code>SOURCE_KEY_ID</code> of <code>buckets.hydrate</code>: not set"));
    }
}
