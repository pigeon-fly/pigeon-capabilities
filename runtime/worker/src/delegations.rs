//! A zone lender's delegations, and the mail its leases last received (plan.md L4).
//!
//! **Delegations.** A space with `[registry]` lends a label under its zone only while the
//! registry delegates it (`spaces.names::delegation`). Its console fetches the registry's
//! signed statements through federation (`spaces.names.delegations`,
//! [`Console::fetch_delegations`](crate::console::Console)) every [`EVERY_MS`] on the
//! executor's alarm and when a plan is made, verifies them all or nothing against `[registry]
//! key`, and keeps them at [`KEY`] in the data bucket ([`Kept`]). A fetch that fails, or whose
//! answer does not verify, keeps the last good set and says why. Every lent request and message
//! is answered from the lease table as the statements in force leave it ([`serving`]): a row
//! whose statement is gone or narrower answers as a name never given at once. Before the first
//! fetch nothing a registry names is served.
//!
//! **Mail per lease.** Each message handed over for a lease, or kept for the own lease, marks
//! the lease's last message at [`lease_mail_key`]; `pigeon status` shows it, so the owner sees
//! when an old address has gone quiet.

use pigeon_spaces_names::delegation::{Delegation, Statements, newest};
use pigeon_spaces_names::lend::Leases;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::{Store, get_json, put_json};

/// Where the last good statements are kept, in the data bucket.
pub const KEY: &str = "_pigeon/delegations.json";

/// How often the statements are fetched: the plan's ten minutes.
pub const EVERY_MS: i64 = 10 * 60 * 1000;

/// Where each lease's last message is marked, by host.
pub const LEASE_MAIL: &str = "_pigeon/lease-mail/";

/// The statements as last fetched: the last set that verified, when, and the last try's
/// outcome.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// The registry's statements, signed, as they last verified.
    #[serde(default)]
    pub statements: Statements,
    /// When they were fetched; none before the first good fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_ms: Option<i64>,
    /// When a fetch was last tried, good or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_ms: Option<i64>,
    /// Why the last try kept the set before, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Kept {
    /// The statements in force under the registry's `key`: every one, verified again; none
    /// when they do not verify (nothing a registry names is served then).
    pub fn delegations(&self, key: &str) -> Vec<Delegation> {
        self.statements.verify(key).unwrap_or_default()
    }

    /// How many delegations are in force for `lender`: the newest statement per label and
    /// zone, not withdrawn.
    pub fn in_force(&self, key: &str, lender: &str) -> usize {
        let all = self.delegations(key);
        newest(&all)
            .values()
            .filter(|d| d.lender.eq_ignore_ascii_case(lender) && !d.uses.is_empty())
            .count()
    }

    /// Whether a fetch is due at `now_ms`: none tried yet, or the last [`EVERY_MS`] ago.
    pub fn due(&self, now_ms: i64) -> bool {
        self.tried_ms.is_none_or(|t| now_ms - t >= EVERY_MS)
    }

    /// When the next fetch is due.
    pub fn next_ms(&self) -> i64 {
        self.tried_ms.map_or(0, |t| t + EVERY_MS)
    }
}

/// How long before a plan the statements are fetched again: a plan made within a minute of
/// the last try uses the set kept.
pub const PLAN_FETCH_MS: i64 = 60 * 1000;

impl Kept {
    /// Whether a plan at `now_ms` fetches first ([`PLAN_FETCH_MS`]).
    pub fn due_for_plan(&self, now_ms: i64) -> bool {
        self.tried_ms.is_none_or(|t| now_ms - t >= PLAN_FETCH_MS)
    }
}

/// Whether `method` on `path` (bare) makes a plan: a proposal, or the dry plan.
pub fn plans(method: &str, path: &str) -> bool {
    method.eq_ignore_ascii_case("POST")
        && (path == "/_pigeon/console/proposals" || path == crate::console::proposals::PLAN_PATH)
}

/// What a fetch leaves kept at `now_ms`: the registry's answer when every statement in it
/// verifies under `key`; else the set before, with why.
pub fn take(before: Kept, answer: Result<Statements, String>, key: &str, now_ms: i64) -> Kept {
    let checked = answer.and_then(|s| match s.verify(key) {
        Ok(_) => Ok(s),
        Err(p) => Err(format!("the registry's statements do not verify: {p}")),
    });
    match checked {
        Ok(statements) => Kept {
            statements,
            fetched_ms: Some(now_ms),
            tried_ms: Some(now_ms),
            error: None,
        },
        Err(e) => Kept {
            tried_ms: Some(now_ms),
            error: Some(e),
            ..before
        },
    }
}

/// The statements kept, or none yet.
pub async fn read<S: Store>(store: &S) -> Result<Kept, String> {
    Ok(get_json::<S, Kept>(store, KEY)
        .await?
        .map(|(k, _)| k)
        .unwrap_or_default())
}

/// Keeps `kept`.
pub async fn keep<S: Store>(store: &S, kept: &Kept) -> Result<(), String> {
    put_json(store, KEY, kept).await
}

/// The lease table a lender answers from: rows that name a registry only while
/// `delegations` cover them (`LeaseTable::delegated`), for a space that pins one; the table
/// as it is otherwise.
pub fn serving(
    leases: &Leases,
    lender: &str,
    registry: bool,
    delegations: &[Delegation],
) -> Leases {
    if !registry {
        return leases.clone();
    }
    let table = leases.table.delegated(lender, delegations);
    let origins = leases
        .origins
        .iter()
        .filter(|(h, _)| table.rows.contains_key(*h))
        .map(|(h, o)| (h.clone(), o.clone()))
        .collect();
    Leases { table, origins }
}

/// The last message a lease received.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseMail {
    pub last_ms: i64,
}

/// Where `host`'s last message is marked.
pub fn lease_mail_key(host: &str) -> String {
    format!(
        "{LEASE_MAIL}{}.json",
        host.trim().trim_end_matches('.').to_ascii_lowercase()
    )
}

/// Marks a message received for the lease `host` at `now_ms`.
pub async fn mail_seen<S: Store>(store: &S, host: &str, now_ms: i64) -> Result<(), String> {
    put_json(store, &lease_mail_key(host), &LeaseMail { last_ms: now_ms }).await
}

/// The status read's `delegations`: when they were fetched and tried, how many are in force,
/// and why the last try kept the set before. None for a space without `[registry]`.
pub fn status(kept: &Kept, key: &str, lender: &str) -> Value {
    json!({
        "fetched_ms": kept.fetched_ms,
        "tried_ms": kept.tried_ms,
        "in_force": kept.in_force(key, lender),
        "error": kept.error,
    })
}

#[cfg(test)]
mod tests;
