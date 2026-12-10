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

use serde::{Deserialize, Serialize};

use super::{KEY, esc, time};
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
                    "set <span class=\"meta\">{} by {}</span>",
                    esc(&time(set.set_ms)),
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
                "<li><code>{}</code> for <code>{}</code>, proposed {} by <code>{}</code>; waits \
                 until {}. <button type=\"button\" class=\"btn btn-primary\" \
                 data-secret-approve=\"{}\">{KEY}Approve with passkey</button></li>",
                esc(&w.slot),
                esc(&w.capability),
                esc(&time(w.created_ms)),
                esc(&w.by),
                esc(&time(w.expires_ms)),
                esc(&w.id),
            ));
        }
        h.push_str("</ul>");
    }
    h.push_str("</section>\n");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_shows_set_or_not_set_and_what_waits() {
        let a = Slot {
            capability: "buckets.import".into(),
            option: "source_key".into(),
            name: "SOURCE_SECRET".into(),
        };
        let b = Slot {
            name: "OTHER_SECRET".into(),
            ..a.clone()
        };
        let set = SecretSet {
            name: "SOURCE_SECRET".into(),
            capability: "buckets.import".into(),
            set_ms: 0,
            by: "owner".into(),
        };
        let w = SecretWaiting {
            id: "00ab".into(),
            capability: "buckets.import".into(),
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
}
