//! The console's three writes (design.md, "The three writes"), each bound to the person's
//! passkey: entering a secret, answering an approval, revoking a delegation. Every other
//! change is proposed from the CLI or MCP and arrives as an approval card.
//!
//! Each write has a `begin` and a `finish`. `begin` checks the body and answers what the
//! passkey is bound to; `finish` takes the same body with the passkey's answer and works the
//! binding out again from what it is sent now, so a changed body finds no challenge
//! (`identity.passkeys::redeem`). A secret's value is bound only as its hash: the browser sends
//! `{hash}` to begin and `{value}` to finish, and the value never enters a record.

use pigeon_identity_passkeys::{purpose, value_hash, write_digest};
use pigeon_kit::console::ConsoleSchema;
use pigeon_kit::{Declaration, Digest, Problem, Problems};
use pigeon_spaces::Record;
use pigeon_spaces::record::placeholder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;

/// Which step of a ceremony a body is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Begin,
    Finish,
}

/// The person's answer to an approval card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Approve,
    Refuse,
}

/// A write, as the console's runtime script posts it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "snake_case", deny_unknown_fields)]
pub enum Write {
    /// A value for a capability's declared secret slot: `hash` to begin, `value` to finish.
    Secret {
        space: String,
        capability: String,
        slot: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// An answer to an approval card, bound to the card's digest.
    Answer {
        space: String,
        approval: String,
        digest: String,
        answer: Answer,
    },
    /// Ends a delegation grant at once; approvals not yet run under it are refused.
    Revoke { space: String, grant: String },
}

impl Write {
    /// Its action's name, in the challenge's purpose.
    pub fn action(&self) -> &'static str {
        match self {
            Write::Secret { .. } => "secret",
            Write::Answer { .. } => "answer",
            Write::Revoke { .. } => "revoke",
        }
    }

    /// The space it is made in.
    pub fn space(&self) -> &str {
        match self {
            Write::Secret { space, .. }
            | Write::Answer { space, .. }
            | Write::Revoke { space, .. } => space,
        }
    }
}

/// What a write's passkey is bound to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bound {
    pub action: String,
    pub target: Value,
    /// The change as bound: a secret only as its hash.
    pub change: Value,
    pub digest: Digest,
    /// The challenge's purpose: `console:write:<action>:<digest>`.
    pub purpose: String,
}

fn bad(why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::WRITE, why))
}

fn hash_like(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A secret slot the capability's schema shows and its declaration declares.
fn slot_declared(
    capability: &str,
    slot: &str,
    catalogue: &[(Declaration, ConsoleSchema)],
) -> Result<(), Problems> {
    let found = catalogue.iter().any(|(d, s)| {
        d.name == capability
            && d.secrets.iter().any(|x| x.name == slot)
            && s.secrets.iter().any(|x| x.name == slot)
    });
    if found {
        Ok(())
    } else {
        Err(Problems::one(
            Problem::error(
                pigeon_kit::codes::console::SECRET,
                format!("{capability} has no secret slot `{slot}` in the console"),
            )
            .with("capability", capability)
            .with("slot", slot),
        ))
    }
}

/// Checks a write's body at `step` for `person`, and answers its binding. `catalogue` is the
/// host's offer with each capability's console schema: a secret goes only into a declared slot.
pub fn bind(
    write: &Write,
    step: Step,
    person: &str,
    catalogue: &[(Declaration, ConsoleSchema)],
) -> Result<Bound, Problems> {
    bind_with(write, step, person, &|capability, slot| {
        slot_declared(capability, slot, catalogue)
    })
}

/// [`bind`] with the host's own check of a secret's slot (`slot(capability, slot)`): a hosted
/// Worker takes the slots its record's selections name ([`slot_selected`]).
pub fn bind_with(
    write: &Write,
    step: Step,
    person: &str,
    slot_ok: &dyn Fn(&str, &str) -> Result<(), Problems>,
) -> Result<Bound, Problems> {
    if write.space().trim().is_empty() || person.trim().is_empty() {
        return Err(bad("a write names its space, and is made by a person"));
    }
    let (target, change, anchor) = match write {
        Write::Secret {
            space,
            capability,
            slot,
            hash,
            value,
        } => {
            slot_ok(capability, slot)?;
            let bound_hash = match (step, hash, value) {
                (_, None, Some(v)) if v.trim().is_empty() => return Err(bad("the value is empty")),
                (_, None, Some(v)) => value_hash(v),
                (Step::Begin, Some(h), None) if hash_like(h) => h.clone(),
                (Step::Begin, Some(_), None) => {
                    return Err(bad("the hash is not a SHA-256 in base64url"));
                }
                (Step::Finish, Some(_), None) => return Err(bad("finish sends the value")),
                _ => return Err(bad("send the value's hash or the value, one of them")),
            };
            (
                json!({"space": space, "capability": capability, "slot": slot}),
                json!({"hash": bound_hash}),
                None,
            )
        }
        Write::Answer {
            space,
            approval,
            digest,
            answer,
        } => {
            let d =
                Digest::parse(digest).map_err(|_| bad("the card's digest is not one (v1:…)"))?;
            if approval.trim().is_empty() {
                return Err(bad("the answer names its approval"));
            }
            (
                json!({"space": space, "approval": approval}),
                json!({"answer": answer}),
                Some(d.to_string()),
            )
        }
        Write::Revoke { space, grant } => {
            if grant.trim().is_empty() {
                return Err(bad("the revoke names its grant"));
            }
            (json!({"space": space, "grant": grant}), json!({}), None)
        }
    };
    let digest = write_digest(write.action(), person, &target, &change, anchor.as_deref());
    Ok(Bound {
        action: write.action().into(),
        purpose: purpose(write.action(), &digest),
        target,
        change,
        digest,
    })
}

/// A secret slot a selection names: an option of capability `capability` whose value is
/// exactly `${name}` (`spaces.core`'s placeholder). The host keeps the value as the Worker's
/// secret `name`; the record holds only the name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Slot {
    pub capability: String,
    pub option: String,
    pub name: String,
}

/// Every secret slot the record's selections name, by capability and name.
pub fn selected_slots(record: &Record) -> Vec<Slot> {
    let mut out: Vec<Slot> = record
        .capabilities
        .iter()
        .flat_map(|(capability, s)| {
            let mut found = Vec::new();
            for (option, value) in &s.options {
                placeholders_in(value, option, &mut found);
            }
            found.into_iter().map(move |(option, name)| Slot {
                capability: capability.clone(),
                option,
                name,
            })
        })
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.capability == b.capability && a.name == b.name);
    out
}

/// Every `${NAME}` in `value`, an option's value, with the option's path (`keys[0].read_key_id`
/// for one in a table of an array: `buckets.dehydrate` names its keys in `[[options.keys]]` rows,
/// 0.11.7).
fn placeholders_in(value: &serde_json::Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        serde_json::Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                placeholders_in(v, &format!("{path}[{i}]"), out);
            }
        }
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                placeholders_in(v, &format!("{path}.{k}"), out);
            }
        }
        v => {
            if let Some(name) = placeholder(v) {
                out.push((path.to_owned(), name.to_owned()));
            }
        }
    }
}

/// Whether `capability`'s selection in `record` names the secret `slot` (`${slot}`).
pub fn slot_selected(record: &Record, capability: &str, slot: &str) -> Result<(), Problems> {
    if selected_slots(record)
        .iter()
        .any(|s| s.capability == capability && s.name == slot)
    {
        return Ok(());
    }
    Err(Problems::one(
        Problem::error(
            pigeon_kit::codes::console::SECRET,
            format!("no option of {capability}'s selection names ${{{slot}}}"),
        )
        .with("capability", capability)
        .with("slot", slot),
    ))
}

/// What the host does once a write's passkey verifies: seal a secret, answer an approval, or
/// end a grant. Only a secret carries its value, and only here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "then", rename_all = "snake_case")]
pub enum Then {
    /// Seal the value into the Secrets Store under the capability's slot, in the space.
    Seal {
        space: String,
        capability: String,
        slot: String,
    },
    /// `approvals.decide` for the person, on the card's digest.
    Decide {
        space: String,
        approval: String,
        digest: String,
        approve: bool,
    },
    /// `approvals.grants`' revoke, at once.
    Revoke { space: String, grant: String },
}

/// What the host does after a verified `finish`.
pub fn then(write: &Write) -> Then {
    match write {
        Write::Secret {
            space,
            capability,
            slot,
            ..
        } => Then::Seal {
            space: space.clone(),
            capability: capability.clone(),
            slot: slot.clone(),
        },
        Write::Answer {
            space,
            approval,
            digest,
            answer,
        } => Then::Decide {
            space: space.clone(),
            approval: approval.clone(),
            digest: digest.clone(),
            approve: *answer == Answer::Approve,
        },
        Write::Revoke { space, grant } => Then::Revoke {
            space: space.clone(),
            grant: grant.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::declare::secret;
    use pigeon_kit::{Version, console::parse};

    fn catalogue() -> Vec<(Declaration, ConsoleSchema)> {
        let d = Declaration::new("buckets.backblaze", "B2", Version::new(1, 0, 0))
            .secret(secret("application_key"));
        let s = parse(
            "console.toml",
            "[[secret]]\nname = \"application_key\"\nlabel = \"Key\"\n",
        )
        .unwrap();
        vec![(d, s)]
    }

    fn secret_write(hash: Option<&str>, value: Option<&str>) -> Write {
        Write::Secret {
            space: "home-a".into(),
            capability: "buckets.backblaze".into(),
            slot: "application_key".into(),
            hash: hash.map(Into::into),
            value: value.map(Into::into),
        }
    }

    #[test]
    fn a_secret_is_bound_by_its_hash() {
        let c = catalogue();
        let h = value_hash("k1");
        let begin = bind(&secret_write(Some(&h), None), Step::Begin, "person-b", &c).unwrap();
        let finish = bind(
            &secret_write(None, Some("k1")),
            Step::Finish,
            "person-b",
            &c,
        )
        .unwrap();
        assert_eq!(begin.purpose, finish.purpose);
        assert!(!serde_json::to_string(&finish).unwrap().contains("k1\""));
        let other = bind(
            &secret_write(None, Some("k2")),
            Step::Finish,
            "person-b",
            &c,
        )
        .unwrap();
        assert_ne!(
            begin.purpose, other.purpose,
            "a changed value finds no challenge"
        );
        assert_eq!(
            bind(&secret_write(Some(&h), None), Step::Finish, "person-b", &c)
                .unwrap_err()
                .codes(),
            ["web.console.write"]
        );
        let undeclared = Write::Secret {
            space: "home-a".into(),
            capability: "buckets.backblaze".into(),
            slot: "other".into(),
            hash: Some(h),
            value: None,
        };
        assert_eq!(
            bind(&undeclared, Step::Begin, "person-b", &c)
                .unwrap_err()
                .codes(),
            ["console.secret"]
        );
        assert!(matches!(
            then(&secret_write(None, Some("k1"))),
            Then::Seal { .. }
        ));
    }

    #[test]
    fn a_secret_named_in_a_row_of_an_option_is_a_slot() {
        let record = pigeon_spaces::parse(
            "id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n\
             [capabilities.\"buckets.dehydrate\".options]\ngrace_days = 7\n\
             [[capabilities.\"buckets.dehydrate\".options.keys]]\n\
             account = \"backblaze:home-a\"\nread_key_id = \"${READ_KEY_ID}\"\n\
             lock_secret = \"${LOCK_SECRET}\"\n",
        )
        .unwrap();
        let slots = selected_slots(&record);
        assert_eq!(
            slots
                .iter()
                .map(|s| (s.option.as_str(), s.name.as_str()))
                .collect::<Vec<_>>(),
            [
                ("keys[0].lock_secret", "LOCK_SECRET"),
                ("keys[0].read_key_id", "READ_KEY_ID"),
            ]
        );
        assert!(slot_selected(&record, "buckets.dehydrate", "READ_KEY_ID").is_ok());
        assert!(slot_selected(&record, "buckets.dehydrate", "OTHER").is_err());
    }

    #[test]
    fn a_hosted_secret_goes_only_into_a_slot_a_selection_names() {
        let record = pigeon_spaces::parse(
            "id = \"home-a\"\ntitle = \"home-a\"\naccount = { kind = \"home\" }\n\
             [capabilities.\"buckets.hydrate\".options]\nsource_key = \"${SOURCE_SECRET}\"\n\
             bucket = \"example-bucket\"\nother = \"${not_a_name}\"\n",
        )
        .unwrap();
        assert_eq!(
            selected_slots(&record),
            [Slot {
                capability: "buckets.hydrate".into(),
                option: "source_key".into(),
                name: "SOURCE_SECRET".into(),
            }]
        );
        let slot = |c: &str, s: &str| slot_selected(&record, c, s);
        let w = |slot: &str, hash: Option<&str>, value: Option<&str>| Write::Secret {
            space: "home-a".into(),
            capability: "buckets.hydrate".into(),
            slot: slot.into(),
            hash: hash.map(Into::into),
            value: value.map(Into::into),
        };
        let h = value_hash("k1");
        let begin = bind_with(
            &w("SOURCE_SECRET", Some(&h), None),
            Step::Begin,
            "owner",
            &slot,
        )
        .unwrap();
        let finish = bind_with(
            &w("SOURCE_SECRET", None, Some("k1")),
            Step::Finish,
            "owner",
            &slot,
        )
        .unwrap();
        assert_eq!(begin.purpose, finish.purpose);
        assert_eq!(begin.change, json!({"hash": h}));
        for other in ["OTHER", "not_a_name", "LEND_KEY"] {
            assert_eq!(
                bind_with(&w(other, Some(&h), None), Step::Begin, "owner", &slot)
                    .unwrap_err()
                    .codes(),
                ["console.secret"],
                "{other}"
            );
        }
    }

    #[test]
    fn answers_and_revokes() {
        let d = format!("v1:{}", "a".repeat(64));
        let w = Write::Answer {
            space: "home-a".into(),
            approval: "apr-1".into(),
            digest: d.clone(),
            answer: Answer::Approve,
        };
        let b = bind(&w, Step::Begin, "person-b", &[]).unwrap();
        assert!(b.purpose.starts_with("console:write:answer:v1:"));
        let answer = |answer: Answer, digest: &str| Write::Answer {
            space: "home-a".into(),
            approval: "apr-1".into(),
            digest: digest.into(),
            answer,
        };
        let refuse = answer(Answer::Refuse, &d);
        assert_ne!(
            bind(&refuse, Step::Begin, "person-b", &[]).unwrap().digest,
            b.digest
        );
        assert!(matches!(then(&w), Then::Decide { approve: true, .. }));
        let r = Write::Revoke {
            space: "home-a".into(),
            grant: "grant-1".into(),
        };
        assert_eq!(
            bind(&r, Step::Finish, "person-b", &[]).unwrap().action,
            "revoke"
        );
        let bad_digest = answer(Answer::Approve, "nope");
        assert_eq!(
            bind(&bad_digest, Step::Begin, "person-b", &[])
                .unwrap_err()
                .codes(),
            ["web.console.write"]
        );
    }
}
