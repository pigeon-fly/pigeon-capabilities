//! The zone move of a moved space: snapshot the zone's DNS in the source account, copy the data
//! store into the destination and verify it, recreate the records the destination lacks, and
//! the owner's ordered checklist. The registrar move itself stays the owner's.

use std::collections::BTreeSet;

use pigeon_kit::{Address, Problem, Problems, Subject};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{NAME, codes};

/// The write that recreates the snapshot's records in the destination zone.
pub const RECREATE: &str = "zone_recreate";

/// The most parameters one `INSERT` binds.
pub const MAX_PARAMS: usize = 90;

/// One DNS record as a snapshot keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsRecord {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub ttl: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxied: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u64>,
    /// Made by Cloudflare for a product (a Worker custom domain, Email Routing): it comes back
    /// with that product, never copied.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed: bool,
}

impl DnsRecord {
    /// A record as Cloudflare's DNS API answers it.
    pub fn from_api(row: &Value) -> Option<Self> {
        Some(DnsRecord {
            kind: row["type"].as_str()?.to_ascii_uppercase(),
            name: row["name"].as_str()?.to_ascii_lowercase(),
            content: row["content"].as_str()?.to_owned(),
            ttl: row["ttl"].as_u64().unwrap_or(1),
            proxied: row["proxied"].as_bool(),
            priority: row["priority"].as_u64(),
            managed: row["meta"]["read_only"] == true
                || row["meta"]["email_routing"] == true
                || row["meta"]["origin_worker_id"].is_string(),
        })
    }
}

/// The snapshot's records the destination zone should hold: not Cloudflare-managed, not the
/// zone's SOA or apex NS, not the address of a hostname a Worker custom domain serves, and not
/// Email Routing's own MX, SPF and DKIM, which turning Email Routing on adds again.
pub fn portable(dns: &[DnsRecord], zone: &str, hostnames: &[String]) -> Vec<DnsRecord> {
    let zone = zone.to_ascii_lowercase();
    dns.iter()
        .filter(|r| !r.managed)
        .filter(|r| r.kind != "SOA" && !(r.kind == "NS" && r.name == zone))
        .filter(|r| {
            !(matches!(r.kind.as_str(), "A" | "AAAA" | "CNAME")
                && hostnames.iter().any(|h| h.eq_ignore_ascii_case(&r.name)))
        })
        .filter(|r| {
            !(r.kind == "MX"
                && r.content
                    .to_ascii_lowercase()
                    .ends_with(".mx.cloudflare.net"))
        })
        .filter(|r| {
            !(r.kind == "TXT"
                && r.name == zone
                && r.content.contains("include:_spf.mx.cloudflare.net"))
        })
        .filter(|r| {
            !(r.kind == "TXT"
                && r.name.starts_with("cf20")
                && r.name.ends_with(&format!("._domainkey.{zone}")))
        })
        .cloned()
        .collect()
}

/// What recreating `wanted` in a zone holding `seen` does: the records to create, how many are
/// there already, and the names left alone because a different record holds them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsActions {
    #[serde(default)]
    pub create: Vec<DnsRecord>,
    #[serde(default)]
    pub present: usize,
    #[serde(default)]
    pub conflicts: Vec<String>,
}

/// The actions that make `seen` hold `wanted`, never touching a record already there.
pub fn dns_actions(wanted: &[DnsRecord], seen: &[DnsRecord]) -> DnsActions {
    let mut out = DnsActions::default();
    for record in wanted {
        let same_name = |r: &&DnsRecord| r.name.eq_ignore_ascii_case(&record.name);
        if seen
            .iter()
            .filter(same_name)
            .any(|r| r.kind == record.kind && r.content.eq_ignore_ascii_case(&record.content))
        {
            out.present += 1;
            continue;
        }
        let blocked = seen.iter().filter(same_name).any(|r| {
            r.kind == "CNAME"
                || record.kind == "CNAME"
                || (r.kind == record.kind && record.kind == "A" && r.proxied != record.proxied)
        });
        if blocked {
            out.conflicts.push(format!(
                "{} {} ({})",
                record.kind, record.name, record.content
            ));
        } else {
            out.create.push(record.clone());
        }
    }
    out
}

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn sql(msg: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::SQL, msg))
}

/// A table's or index's `CREATE` statement made safe to run on a database that may already
/// have it. Triggers, views, virtual and `WITHOUT ROWID` tables are refused: the copy carries
/// plain tables and their indexes only.
pub fn idempotent_create(statement: &str) -> Result<String, Problems> {
    let trimmed = statement.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper.contains("WITHOUT ROWID") {
        return Err(sql(
            "a WITHOUT ROWID table is outside what the copy carries",
        ));
    }
    for (plain, keep) in [
        ("CREATE TABLE IF NOT EXISTS ", true),
        ("CREATE INDEX IF NOT EXISTS ", true),
        ("CREATE UNIQUE INDEX IF NOT EXISTS ", true),
        ("CREATE TABLE ", false),
        ("CREATE INDEX ", false),
        ("CREATE UNIQUE INDEX ", false),
    ] {
        if upper.starts_with(plain) {
            if keep {
                return Ok(trimmed.to_owned());
            }
            let head = &plain[..plain.len() - 1];
            return Ok(format!("{head} IF NOT EXISTS {}", &trimmed[plain.len()..]));
        }
    }
    Err(sql(
        "only plain tables and indexes are copied; a trigger, view or virtual table needs a decision",
    ))
}

/// One `INSERT OR IGNORE` statement and its parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub sql: String,
    pub params: Vec<Value>,
}

/// `rows` of `table` as `INSERT OR IGNORE` statements of at most [`MAX_PARAMS`] parameters
/// each: an existing row with the same key is never overwritten. Only text, numbers and nulls.
pub fn insert_batches(
    table: &str,
    columns: &[String],
    rows: &[Value],
) -> Result<Vec<Batch>, Problems> {
    if !identifier(table) || columns.is_empty() || !columns.iter().all(|c| identifier(c)) {
        return Err(sql(format!(
            "table {table} has a name the copy does not carry"
        )));
    }
    if columns.len() > MAX_PARAMS {
        return Err(sql(format!(
            "table {table} has too many columns for one statement"
        )));
    }
    let per = (MAX_PARAMS / columns.len()).max(1);
    let names = columns
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(",");
    let one = format!("({})", vec!["?"; columns.len()].join(","));
    let mut out = Vec::new();
    for chunk in rows.chunks(per) {
        let mut params = Vec::new();
        for row in chunk {
            for column in columns {
                let value = row.get(column).cloned().unwrap_or(Value::Null);
                if value.is_array() || value.is_object() {
                    return Err(sql(format!(
                        "table {table} holds a value the copy does not carry"
                    )));
                }
                params.push(value);
            }
        }
        let values = vec![one.as_str(); chunk.len()].join(",");
        out.push(Batch {
            sql: format!("INSERT OR IGNORE INTO \"{table}\" ({names}) VALUES {values}"),
            params,
        });
    }
    Ok(out)
}

fn row_key(row: &Value, columns: &[String]) -> String {
    Value::Array(
        columns
            .iter()
            .map(|c| row.get(c).cloned().unwrap_or(Value::Null))
            .collect(),
    )
    .to_string()
}

/// How many `source` rows the destination does not hold exactly (by every column): the copy
/// is verified when none are missing.
pub fn missing_rows(source: &[Value], destination: &[Value], columns: &[String]) -> usize {
    let held: BTreeSet<String> = destination.iter().map(|r| row_key(r, columns)).collect();
    source
        .iter()
        .filter(|r| !held.contains(&row_key(r, columns)))
        .count()
}

/// What the host observed, for [`checklist`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneState {
    pub zone: String,
    /// The space is linked to the destination account.
    #[serde(default)]
    pub linked: bool,
    /// The zone was snapshotted in the source.
    #[serde(default)]
    pub snapshot: bool,
    /// A copy of the data store completed and was verified.
    #[serde(default)]
    pub copied: bool,
    /// The zone is still in the source account.
    #[serde(default)]
    pub in_source: bool,
    /// The zone's status in the destination, when it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_status: Option<String>,
    /// The destination index still lists the zone as arriving.
    #[serde(default)]
    pub arriving: bool,
    /// From the snapshot, once the zone is active in the destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<DnsActions>,
    /// Each custom domain and whether it is attached to the moved Worker.
    #[serde(default)]
    pub domains: Vec<(String, bool)>,
    /// The staged bucket still holds the stage's live release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<bool>,
}

/// One item of the checklist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub step: String,
    /// Who does it: `owner`, `owner (passkey)`, `owner (dashboard)`, `pigeon`, `pigeon (passkey)`.
    pub who: String,
    /// `done` or `pending`.
    pub status: String,
    pub detail: String,
}

fn item(step: &str, who: &str, done: bool, detail: String) -> Item {
    Item {
        step: step.into(),
        who: who.into(),
        status: if done { "done" } else { "pending" }.into(),
        detail,
    }
}

/// The owner's ordered checklist for the zone move, from what was observed.
pub fn checklist(s: &ZoneState) -> Vec<Item> {
    let active = s.destination_status.as_deref() == Some("active");
    let dns_done = s
        .dns
        .as_ref()
        .is_some_and(|d| d.create.is_empty() && d.conflicts.is_empty());
    let domains_done = !s.domains.is_empty() && s.domains.iter().all(|(_, on)| *on);
    vec![
        item(
            "link",
            "owner",
            s.linked,
            "Link the moved space to the destination account.".into(),
        ),
        item(
            "snapshot",
            "pigeon",
            s.snapshot,
            format!(
                "Snapshot {} in the source account: its DNS records.",
                s.zone
            ),
        ),
        item(
            "copy",
            "pigeon (passkey)",
            s.copied,
            "Copy the data store into the destination and verify it: no row missing.".into(),
        ),
        item(
            "registrar",
            "owner (dashboard)",
            active && !s.in_source,
            format!(
                "Add {} as a zone in the destination account, turn off DNSSEC, then move the \
                 registrar domain from the source account and accept it in the destination.",
                s.zone
            ),
        ),
        item(
            "arrived",
            "pigeon",
            active && !s.arriving,
            "Once the zone is active in the destination, record it as arrived.".into(),
        ),
        item(
            "recreate",
            "pigeon (passkey)",
            dns_done,
            match &s.dns {
                Some(d) => format!(
                    "{} records to create, {} present, {} left for you{}",
                    d.create.len(),
                    d.present,
                    d.conflicts.len(),
                    if d.conflicts.is_empty() {
                        ".".to_owned()
                    } else {
                        format!(": {}.", d.conflicts.join("; "))
                    }
                ),
                None => "Waits for the zone to be active in the destination.".into(),
            },
        ),
        item(
            "apply",
            "pigeon (passkey)",
            domains_done,
            "The space's plan in the destination: its full Worker and custom domains.".into(),
        ),
        item(
            "verify",
            "pigeon",
            domains_done && s.release == Some(true),
            "The staged live release, and the custom domains on the moved Worker.".into(),
        ),
        item(
            "cleanup",
            "owner (later)",
            false,
            "The source account's Worker and buckets stay until a separate cleanup approval."
                .into(),
        ),
    ]
}

/// The change a `zone_recreate` subject carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recreate {
    pub zone: String,
    pub zone_id: String,
    pub create: Vec<DnsRecord>,
}

/// The subject that recreates `actions.create` in the destination zone of `space`;
/// `spaces.tenancy.dns` when there is nothing to create or a conflict is left for the owner.
/// Its basis is the destination zone's records as read.
pub fn recreate_subject(
    space: &str,
    zone: &str,
    zone_id: &str,
    seen: &[DnsRecord],
    actions: &DnsActions,
) -> Result<Subject, Problems> {
    if !actions.conflicts.is_empty() {
        let mut p = Problems::new();
        for c in &actions.conflicts {
            p.push(Problem::error(
                codes::DNS,
                format!("{c} is held by a different record in the destination: yours to decide"),
            ));
        }
        return Err(p);
    }
    if actions.create.is_empty() {
        return Err(Problems::one(Problem::error(
            codes::DNS,
            "the destination zone already holds every record",
        )));
    }
    let change = Recreate {
        zone: zone.to_owned(),
        zone_id: zone_id.to_owned(),
        create: actions.create.clone(),
    };
    let mut seen = seen.to_vec();
    seen.sort_by(|a, b| (&a.name, &a.kind, &a.content).cmp(&(&b.name, &b.kind, &b.content)));
    let basis = pigeon_kit::change::Digest::of_typed("spaces.tenancy.dns", &seen)?;
    Ok(
        Subject::typed(Address::new(space, NAME, RECREATE), &change)?
            .observed(format!("dns:{zone}"), basis.to_string()),
    )
}
