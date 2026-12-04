//! The owner's two private lists, changed only with the owner's passkey (ported from the
//! platform's `privacy_lists`): a change is a `kit::change::Subject` for the write
//! `policy.privacy.exempt_set` or `policy.privacy.terms_set`. The term is the write's one
//! `sensitive` field: cards, audit records and answers show only its list, its SHA-256 prefix
//! and its length. Changes to the lists change policy, so the floor keeps them with the person:
//! they declare nothing delegable.

use pigeon_kit::{Address, Observed, Problem, Problems, Subject};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;
use crate::scan::{List, Sources, add_refusal, normalize, term_digest};

/// How many hex characters of a term's SHA-256 a card or answer shows.
pub const SHOWN_HEX: usize = 12;
/// The shortest SHA-256 prefix that names an entry to remove.
pub const MIN_PREFIX: usize = 8;

/// Add or remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Add,
    Remove,
}

/// What a person asks: a term to add or remove, or (to remove) a SHA-256 prefix.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub remove: bool,
}

/// The typed change of a list write: the term travels only when it is added, as the write's
/// sensitive field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub list: List,
    pub action: Action,
    pub sha256: String,
    pub length: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
}

/// What a proposal comes to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "applies", rename_all = "snake_case")]
pub enum Proposal {
    /// A subject to approve with the owner's passkey.
    Subject {
        subject: Subject,
        lines: Vec<String>,
    },
    /// Nothing to change: already on (or not on) the list, or no entry matched.
    Nothing { note: String },
}

/// The write a list's changes go through.
pub fn write_name(list: List) -> &'static str {
    match list {
        List::Exempt => "exempt_set",
        List::Terms => "terms_set",
    }
}

/// The digest of a list's entries, as the basis a change is proposed on.
pub fn list_digest(entries: &[String]) -> String {
    let mut sorted: Vec<String> = entries.iter().map(|e| normalize(e)).collect();
    sorted.sort();
    sorted.dedup();
    pigeon_kit::Digest::of("policy.privacy.list", &json!(sorted)).to_string()
}

fn short(sha256: &str) -> &str {
    &sha256[..sha256.len().min(SHOWN_HEX)]
}

/// The entries of `entries` whose SHA-256 starts with `prefix` (lowercase hex).
pub fn matching<'a>(entries: &'a [String], prefix: &str) -> Vec<&'a String> {
    entries
        .iter()
        .filter(|e| term_digest(e).starts_with(prefix))
        .collect()
}

/// The change `ask` would make to `list` (whose entries are `entries`) in `space`, as a subject
/// on the list's current digest, or why not. `sources` are the records' terms now: a whole
/// identifier is never exempt.
pub fn propose(
    space: &str,
    list: List,
    ask: &Ask,
    entries: &[String],
    sources: &Sources,
) -> Result<Proposal, Problems> {
    let entries: Vec<String> = entries.iter().map(|e| normalize(e)).collect();
    let (sha, length, term) = match (&ask.term, &ask.sha256) {
        (Some(term), None) => {
            let t = normalize(term);
            if !ask.remove {
                add_refusal(list, &t, sources).check()?;
            }
            (
                term_digest(&t),
                t.chars().count(),
                (!ask.remove).then_some(t),
            )
        }
        (None, Some(prefix)) if ask.remove => {
            let prefix = prefix.trim().to_ascii_lowercase();
            if prefix.len() < MIN_PREFIX || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Problems::one(
                    Problem::error(
                        codes::PREFIX,
                        format!("`sha256` is at least {MIN_PREFIX} hex characters"),
                    )
                    .at_path("sha256"),
                ));
            }
            match matching(&entries, &prefix).as_slice() {
                [one] => (term_digest(one), one.chars().count(), None),
                [] => {
                    return Ok(Proposal::Nothing {
                        note: "No entry of the list has that SHA-256.".into(),
                    });
                }
                _ => {
                    return Err(Problems::one(
                        Problem::error(
                            codes::PREFIX,
                            "more than one entry has that prefix: give more of it",
                        )
                        .at_path("sha256"),
                    ));
                }
            }
        }
        _ => {
            return Err(Problems::one(
                Problem::error(
                    pigeon_kit::codes::wire::BAD_REQUEST,
                    "give `term` (or, to remove, `sha256` with `remove: true`)",
                )
                .at_path("args"),
            ));
        }
    };
    let present = entries.iter().any(|e| term_digest(e) == sha);
    if present != ask.remove {
        return Ok(Proposal::Nothing {
            note: if ask.remove {
                "The entry is not on the list.".into()
            } else {
                "The entry is already on the list.".into()
            },
        });
    }
    let change = Change {
        list,
        action: if ask.remove {
            Action::Remove
        } else {
            Action::Add
        },
        sha256: sha,
        length,
        term,
    };
    let lines = summary_lines(&change);
    let subject = Subject::typed(
        Address::new(space, "policy.privacy", write_name(list)),
        &change,
    )?
    .observed(format!("list.{}", list.as_str()), list_digest(&entries));
    Ok(Proposal::Subject { subject, lines })
}

/// What the owner reads on the card: the list, the action, a SHA-256 prefix and the length.
/// Never the term.
pub fn summary_lines(change: &Change) -> Vec<String> {
    let what = match change.list {
        List::Exempt => "the private exempt list (generic words the privacy check allows)",
        List::Terms => "the private extra-terms list (terms the privacy check denies)",
    };
    let verb = match change.action {
        Action::Remove => "Remove an entry from",
        Action::Add => "Add an entry to",
    };
    vec![
        format!("{verb} {what}."),
        format!(
            "Entry sha256 {}…, {} characters. The term is never shown here.",
            short(&change.sha256),
            change.length
        ),
    ]
}

/// The list after an approved change, checked again as it runs: the term (when added) must
/// still be the one approved and still allowed by `sources` now.
pub fn apply(
    change: &Change,
    entries: &[String],
    sources: &Sources,
) -> Result<Vec<String>, Problems> {
    let mut out: Vec<String> = entries.iter().map(|e| normalize(e)).collect();
    match change.action {
        Action::Add => {
            let term = change
                .term
                .as_deref()
                .map(normalize)
                .filter(|t| term_digest(t) == change.sha256)
                .ok_or_else(|| {
                    Problems::one(Problem::error(
                        codes::TERM_CHANGED,
                        "the term is not the one approved: propose it again",
                    ))
                })?;
            add_refusal(change.list, &term, sources).check()?;
            if !out.contains(&term) {
                out.push(term);
            }
        }
        Action::Remove => out.retain(|e| term_digest(e) != change.sha256),
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// The answer of a status read: counts, and the exempt entries' SHA-256 prefixes when asked.
/// Never a term.
pub fn status(
    exempt: &[String],
    terms: &[String],
    deny_terms: usize,
    vocabulary: usize,
    hashes: bool,
) -> Value {
    let mut out = json!({
        "exempt": { "entries": exempt.len() },
        "terms": { "entries": terms.len() },
        "deny_terms": deny_terms,
        "vocabulary": vocabulary,
    });
    if hashes {
        let mut h: Vec<String> = exempt
            .iter()
            .map(|e| short(&term_digest(e)).to_string())
            .collect();
        h.sort();
        out["exempt"]["sha256"] = json!(h);
    }
    out
}

/// An `Observed` for a list as it is now, to check a subject's basis against.
pub fn observed(list: List, entries: &[String]) -> Observed {
    Observed::new(format!("list.{}", list.as_str()), list_digest(entries))
}
