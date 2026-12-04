//! The record's meaning, its digest and its diff.
//!
//! An approval is bound to a record's digest, so the digest is over what the record means, not
//! how it is written: the canonical encoding (`kit::change`), the version left out (it is not
//! part of a change), and every list whose order means nothing (zones, sites, routes, access,
//! shares, accepts, leases, trusted platforms, and the hosts, people and tools inside them) sorted. Two records
//! that differ only in such order, or in a default written out or left out, have one digest.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::change::{canonical, sorted};
use pigeon_kit::{Digest, Problems};
use serde::Serialize;
use serde_json::Value;

use crate::record::Record;

/// The kind a record's digest is taken as.
pub const DIGEST_KIND: &str = "spaces.record";

/// The row lists of a record, and the lists inside a row, whose order means nothing.
const SETS: &[&str] = &[
    "zone", "site", "route", "access", "share", "accept", "lend", "borrow", "trust",
];
const INNER: &[&str] = &["hosts", "allow", "tools", "for", "keys"];

fn sort_set(v: &mut Value) {
    if let Value::Array(items) = v {
        items.sort_by_cached_key(canonical);
    }
}

/// The record as its meaning: canonical JSON, the version left out, order-free lists sorted.
pub fn meaning(record: &Record) -> Result<Value, Problems> {
    let mut v = pigeon_kit::change::to_value(record)?;
    if let Value::Object(m) = &mut v {
        m.remove("version");
        for key in SETS {
            if let Some(Value::Array(rows)) = m.get_mut(*key) {
                for row in rows.iter_mut() {
                    if let Value::Object(r) = row {
                        for inner in INNER {
                            if let Some(list) = r.get_mut(*inner) {
                                sort_set(list);
                            }
                        }
                    }
                }
            }
            if let Some(list) = m.get_mut(*key) {
                sort_set(list);
            }
        }
    }
    Ok(sorted(&v))
}

/// The record's digest: `v1:<hex>` over its [`meaning`].
pub fn digest(record: &Record) -> Result<Digest, Problems> {
    Ok(Digest::of(DIGEST_KIND, &meaning(record)?))
}

/// One difference between two records.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// The dotted path of the value: `route.0.hosts.1`, `capabilities.web.console.options.mount`.
    pub path: String,
    /// The old value, or null when it was absent.
    pub from: Value,
    /// The new value, or null when it is now absent.
    pub to: Value,
}

fn flatten(prefix: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
    match value {
        // An empty object is a value of its own: a capability turned on with every setting at
        // its default must show as a change.
        Value::Object(map) if map.is_empty() && !prefix.is_empty() => {
            out.insert(prefix.to_owned(), value.clone());
        }
        Value::Object(map) => {
            for (k, child) in map {
                flatten(&pigeon_kit::problem::join_path(prefix, k), child, out);
            }
        }
        Value::Array(items) if items.is_empty() => {}
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                flatten(&format!("{prefix}.{i}"), child, out);
            }
        }
        leaf => {
            if !prefix.is_empty() {
                out.insert(prefix.to_owned(), leaf.clone());
            }
        }
    }
}

fn leaves(record: &Record) -> Result<BTreeMap<String, Value>, Problems> {
    let mut out = BTreeMap::new();
    flatten("", &meaning(record)?, &mut out);
    Ok(out)
}

fn has_children(leaves: &BTreeMap<String, Value>, path: &str) -> bool {
    let dot = format!("{path}.");
    leaves.keys().any(|k| k.starts_with(&dot))
}

/// The leaf values that differ between two records' meanings, by path. Rows are compared in
/// their sorted order, so a reordered list is no change.
///
/// An empty object is a leaf of its own; one that was `{}` and gains settings shows only the
/// added settings, and one whose settings all go while it stays shows only the removed ones.
pub fn diff(old: Option<&Record>, new: &Record) -> Result<Vec<Change>, Problems> {
    let a = match old {
        Some(o) => leaves(o)?,
        None => BTreeMap::new(),
    };
    let b = leaves(new)?;
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    let empty = |v: &Value| v.as_object().is_some_and(|m| m.is_empty());
    let mut out = Vec::new();
    for key in keys {
        let from = a.get(key).cloned().unwrap_or(Value::Null);
        let to = b.get(key).cloned().unwrap_or(Value::Null);
        let filled = empty(&from) && to.is_null() && has_children(&b, key);
        let emptied = from.is_null() && empty(&to) && has_children(&a, key);
        if from != to && !filled && !emptied {
            out.push(Change {
                path: key.clone(),
                from,
                to,
            });
        }
    }
    Ok(out)
}

/// Whether `next` changes what this space shares or accepts: a two-party change, approved by
/// the owners of both spaces (design.md, "`spaces/core`: grants are part of the record").
pub fn federation_changed(current: Option<&Record>, next: &Record) -> bool {
    match current {
        Some(c) => rows(&c.share) != rows(&next.share) || rows(&c.accept) != rows(&next.accept),
        None => !next.share.is_empty() || !next.accept.is_empty(),
    }
}

/// Whether `next` changes what this space lends or borrows: a two-party lease.
pub fn leases_changed(current: Option<&Record>, next: &Record) -> bool {
    match current {
        Some(c) => rows(&c.lend) != rows(&next.lend) || rows(&c.borrow) != rows(&next.borrow),
        None => !next.lend.is_empty() || !next.borrow.is_empty(),
    }
}

fn rows<T: Serialize>(list: &[T]) -> BTreeSet<String> {
    list.iter()
        .filter_map(|r| pigeon_kit::change::encode(r).ok())
        .collect()
}
