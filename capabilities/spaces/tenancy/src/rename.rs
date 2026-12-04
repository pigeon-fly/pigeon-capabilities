//! Renaming the home space's id. The steps come from what is stored now, so a second run finds
//! nothing to do and a run that stopped part way plans only what remains; each step is safe to
//! run again. The old id's key is left a [`Tombstone`] naming the new id: while it is there,
//! reads naming the old id are answered for the new one ([`alias_of`]), until the compat window
//! ends and a later change removes the alias. The aliases themselves are the host's input,
//! never written here.

use pigeon_kit::{Address, Problem, Problems, Subject};
use pigeon_spaces::Record;
use pigeon_spaces::record::Account;
use serde::{Deserialize, Serialize};

use crate::{NAME, codes};

/// The write a home rename is made by.
pub const RENAME: &str = "rename_home";

/// How long old ids are answered after a rename: 30 days.
pub const COMPAT_MS: i64 = 30 * 24 * 3_600_000;

/// The key a space's record is kept at.
pub fn record_key(id: &str) -> String {
    format!("space:{id}")
}

/// The id `id` is an old name of, by `aliases` (`(old, new)` pairs), if it is one.
pub fn alias_of<'a>(aliases: &'a [(String, String)], id: &str) -> Option<&'a str> {
    aliases
        .iter()
        .find(|(from, _)| from == id)
        .map(|(_, to)| to.as_str())
}

/// What the old record's key holds once the rename has run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tombstone {
    /// The id the space has now.
    pub renamed_to: String,
    /// The id it had: this key's.
    pub renamed_from: String,
    pub renamed_ms: i64,
    /// Until when old ids are answered.
    pub compat_until_ms: i64,
    /// The approval the person gave with their passkey.
    pub approval: String,
}

impl Tombstone {
    /// The tombstone written at `now_ms` for the approved rename `from` → `to`.
    pub fn new(from: &str, to: &str, approval: &str, now_ms: i64) -> Self {
        Tombstone {
            renamed_to: to.to_owned(),
            renamed_from: from.to_owned(),
            renamed_ms: now_ms,
            compat_until_ms: now_ms.saturating_add(COMPAT_MS),
            approval: approval.to_owned(),
        }
    }
}

/// What a record key holds: a tombstone, or a record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Stored {
    Tombstone(Tombstone),
    Record(Box<Record>),
}

/// One state key's value under the old id and under the new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenKey {
    pub from: String,
    pub to: String,
    /// The value's digest under each, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
}

/// What is stored now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seen {
    /// What the old id's key holds.
    #[serde(default)]
    pub old: Option<Stored>,
    /// What the new id's key holds.
    #[serde(default)]
    pub new: Option<Stored>,
    /// The spaces index.
    #[serde(default)]
    pub index: Vec<String>,
    /// The space's other state keys.
    #[serde(default)]
    pub keys: Vec<SeenKey>,
    /// The open approvals whose subject names the old id.
    #[serde(default)]
    pub approvals: Vec<String>,
    /// The jobs attributed to the old id.
    #[serde(default)]
    pub jobs: u64,
}

/// One step of the rename.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Write the renamed record (its id the new one, a version on) at the new key.
    WriteRecord { key: String, record: Box<Record> },
    /// Write `from`'s value at `to` (unless `to` already holds it), then forget `from`.
    MoveKey { from: String, to: String },
    /// Expire the open approvals whose subject is the old id: their digests name it.
    ExpireApprovals { subject: String, ids: Vec<String> },
    /// The index names `to` and no longer `from`.
    SwapIndex { from: String, to: String },
    /// Attribute the old id's jobs to the new one.
    ReattributeJobs { from: String, to: String, jobs: u64 },
    /// Replace the old record with a [`Tombstone`] naming `renamed_to`.
    Tombstone {
        key: String,
        renamed_from: String,
        renamed_to: String,
    },
    /// Something is in the way: nothing runs.
    Blocked { why: String },
}

impl Step {
    /// Whether it stops the plan.
    pub fn stops(&self) -> bool {
        matches!(self, Step::Blocked { .. })
    }

    /// The step in words.
    pub fn line(&self) -> String {
        match self {
            Step::WriteRecord { key, record } => {
                format!(
                    "write the renamed record at {key} (version {})",
                    record.version
                )
            }
            Step::MoveKey { from, to } => format!("move {from} to {to}"),
            Step::ExpireApprovals { subject, ids } => {
                format!("expire {} open approvals naming {subject}", ids.len())
            }
            Step::SwapIndex { from, to } => format!("list {to} in the index in place of {from}"),
            Step::ReattributeJobs { from, to, jobs } => {
                format!("attribute {jobs} jobs of {from} to {to}")
            }
            Step::Tombstone {
                key, renamed_to, ..
            } => format!("leave a tombstone at {key} naming {renamed_to}"),
            Step::Blocked { why } => format!("stop: {why}"),
        }
    }
}

fn blocked(why: String) -> Vec<Step> {
    vec![Step::Blocked { why }]
}

/// The home record renamed: id `to`, a version on, the rest the same.
pub fn renamed(record: &Record, to: &str) -> Record {
    let mut next = record.clone();
    next.id = to.to_owned();
    next.version = record.version.saturating_add(1);
    next
}

/// The steps renaming the home space `from` → `to`, from what is stored now. Empty when the
/// rename has run and nothing remains; one blocked step when it may not run: the old id is not
/// the home space, the new id is not one of its zones, the new key holds a different record,
/// or a state key already holds a different value under the new id.
pub fn plan(seen: &Seen, from: &str, to: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut tombstone = false;
    match (&seen.old, &seen.new) {
        (None, Some(Stored::Record(n))) if n.account == Account::Home && n.id == to => {
            return steps;
        }
        (None, _) => return blocked(format!("there is no space {from}")),
        (Some(Stored::Tombstone(t)), Some(Stored::Record(n)))
            if t.renamed_to == to && n.id == to && n.account == Account::Home => {}
        (Some(Stored::Tombstone(t)), _) => {
            return blocked(format!(
                "space {from} was renamed to {}, but {to} holds no home record",
                t.renamed_to
            ));
        }
        (Some(Stored::Record(old)), new) => {
            if old.account != Account::Home {
                return blocked(format!("space {from} is not the home space"));
            }
            if !old.zones.iter().any(|z| z.name.eq_ignore_ascii_case(to)) {
                let zones: Vec<&str> = old.zones.iter().map(|z| z.name.as_str()).collect();
                return blocked(format!(
                    "{to} is not one of the home space's zones ({}): the home id must be one of them",
                    zones.join(", ")
                ));
            }
            let next = renamed(old, to);
            match new {
                None => steps.push(Step::WriteRecord {
                    key: record_key(to),
                    record: Box::new(next),
                }),
                Some(Stored::Record(n)) if **n == next => {}
                Some(Stored::Record(n)) => {
                    return blocked(format!(
                        "{to} already exists as a different record (version {}, account {}); \
                         nothing was changed",
                        n.version,
                        n.account.kind()
                    ));
                }
                Some(Stored::Tombstone(_)) => {
                    return blocked(format!("{to} is itself a renamed id"));
                }
            }
            tombstone = true;
        }
    }
    for k in &seen.keys {
        match (&k.old, &k.new) {
            (None, _) => {}
            (Some(a), Some(b)) if a != b => {
                return blocked(format!(
                    "{} already holds a different value than {}; nothing was changed",
                    k.to, k.from
                ));
            }
            _ => steps.push(Step::MoveKey {
                from: k.from.clone(),
                to: k.to.clone(),
            }),
        }
    }
    if !seen.approvals.is_empty() {
        steps.push(Step::ExpireApprovals {
            subject: from.to_owned(),
            ids: seen.approvals.clone(),
        });
    }
    if seen.index.iter().any(|i| i == from) || !seen.index.iter().any(|i| i == to) {
        steps.push(Step::SwapIndex {
            from: from.to_owned(),
            to: to.to_owned(),
        });
    }
    if seen.jobs > 0 {
        steps.push(Step::ReattributeJobs {
            from: from.to_owned(),
            to: to.to_owned(),
            jobs: seen.jobs,
        });
    }
    if tombstone {
        steps.push(Step::Tombstone {
            key: record_key(from),
            renamed_from: from.to_owned(),
            renamed_to: to.to_owned(),
        });
    }
    steps
}

/// The change a `rename_home` subject carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub from: String,
    pub to: String,
    pub steps: Vec<Step>,
    pub lines: Vec<String>,
}

/// The subject that renames the home space, made in it: `spaces.tenancy.rename` when a step
/// stops the plan or nothing is left to do. Its basis is the old record's digest (or the
/// tombstone's, part way).
pub fn subject(seen: &Seen, from: &str, to: &str) -> Result<Subject, Problems> {
    let steps = plan(seen, from, to);
    let refuse = |m: String| Problems::one(Problem::error(codes::RENAME, m));
    if let Some(Step::Blocked { why }) = steps.iter().find(|s| s.stops()) {
        return Err(refuse(format!("the home space cannot be renamed: {why}")));
    }
    if steps.is_empty() {
        return Err(refuse(format!("{from} is already renamed to {to}")));
    }
    let basis = match &seen.old {
        Some(Stored::Record(r)) => pigeon_spaces::digest(r)?.to_string(),
        Some(Stored::Tombstone(t)) => {
            pigeon_kit::change::Digest::of_typed("spaces.tenancy.tombstone", t)?.to_string()
        }
        None => String::new(),
    };
    let change = Change {
        from: from.to_owned(),
        to: to.to_owned(),
        lines: steps.iter().map(Step::line).collect(),
        steps,
    };
    Ok(Subject::typed(Address::new(from, NAME, RENAME), &change)?
        .observed(format!("record:{from}"), basis))
}
