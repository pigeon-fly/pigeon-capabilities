//! Where the deny-list's terms come from: the records the host holds, read at runtime and never
//! kept (ported from the platform's `privacy` capability). The host reads the records, people
//! and its own configuration ids; this module sorts their values into [`Sources`].

use serde_json::Value;

use crate::scan::Sources;

/// Keys whose string values in a space's record are whole identifiers: zones and domains,
/// accounts, buckets, connections, addresses and provider ids. The owner's exempt list never
/// drops one ([`Sources::named`]).
pub const NAMED_KEYS: &[&str] = &[
    "zones",
    "zone",
    "account_id",
    "account",
    "bucket",
    "buckets",
    "connection",
    "address",
    "addresses",
    "domain",
    "domains",
    "project_id",
    "client_id",
    "app_id",
    "installation_id",
    "server_id",
];

/// Keys whose string values in a record name it less directly: its Worker, its repository and
/// project. Dropped when made of the platform's own words, or exempt by the owner
/// ([`Sources::words`]).
pub const WORD_KEYS: &[&str] = &["worker", "owner", "repo", "namespace", "project"];

/// Keys that name an item inside a record's `connections`.
pub const CONNECTION_KEYS: &[&str] = &["id", "name", "label", "bucket"];

fn looks_hex_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `s` is a UUID (8-4-4-4-12 hex), such as a provider's project id.
fn looks_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether `s` is an email address: something, `@`, and a domain with a dot.
fn looks_email(s: &str) -> bool {
    s.rsplit_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && domain.contains('.') && !domain.starts_with('.')
    })
}

fn collect(v: &Value, key: &str, in_connections: bool, out: &mut Sources) {
    match v {
        Value::String(s) if s.is_empty() => {}
        Value::String(s) => {
            let at = s.contains('@') && !s.contains(char::is_whitespace);
            if looks_hex_id(s) || looks_uuid(s) || (at && looks_email(s)) {
                out.fixed.push(s.clone());
            } else if NAMED_KEYS.contains(&key)
                || (in_connections && CONNECTION_KEYS.contains(&key))
            {
                out.named.push(s.clone());
            } else if WORD_KEYS.contains(&key) || at {
                // Another value with an `@`, such as a template's `<name>@<version>`.
                out.words.push(s.clone());
            }
        }
        Value::Array(items) => {
            for i in items {
                collect(i, key, in_connections, out);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                collect(v, k, in_connections || key == "connections", out);
            }
        }
        _ => {}
    }
}

/// What a space's record (its JSON) gives the deny-list, by kind: its id (fixed) and the parts
/// of a namespaced id (words); every 32-hex id, UUID or email address it holds (fixed); the
/// values of its identifier keys ([`NAMED_KEYS`]) and every name inside its `connections`
/// (named); the values of [`WORD_KEYS`] (words).
pub fn record_sources(record: &Value, out: &mut Sources) {
    if let Some(id) = record["id"].as_str() {
        out.fixed.push(id.to_string());
        if id.contains('/') {
            out.words.extend(id.split('/').map(str::to_string));
        }
    }
    collect(record, "", false, out);
}

/// What people's display names give the deny-list: each whole name (fixed), and each word of
/// it four letters or longer (words).
pub fn people_sources(names: &[String], out: &mut Sources) {
    for n in names {
        let n = n.trim();
        if n.is_empty() {
            continue;
        }
        out.fixed.push(n.to_string());
        out.words.extend(
            n.split(|c: char| c.is_whitespace() || c == ',')
                .filter(|w| w.chars().count() >= 4 && w.chars().all(char::is_alphabetic))
                .map(str::to_string),
        );
    }
}

/// Where the terms come from: space records, people's names and the host's own identifiers
/// (its account, secrets store, app and OAuth client ids: fixed).
pub fn sources_from(records: &[Value], people: &[String], accounts: &[String]) -> Sources {
    let mut s = Sources::default();
    for r in records {
        record_sources(r, &mut s);
    }
    people_sources(people, &mut s);
    s.fixed.extend(accounts.iter().cloned());
    s
}

/// The entries of a list as a setting holds them: a JSON array of strings, or its text.
pub fn parse_list(kept: &Value) -> Vec<String> {
    let parsed: Value = match kept {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    parsed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect()
}
