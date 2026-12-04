//! Declared sensitive fields (`WriteSpec::sensitive`), not guessed from names.
//!
//! A write declares dotted paths into its change (`connection.key`). A path covers itself and
//! everything below it; list indices are skipped when matching, so `connections.key` covers
//! `connections.0.key`; a `*` part matches any one part. An approval never keeps a secret: the
//! change is [`seal`]ed before its digest is taken, each sensitive value replaced by
//! `{"sealed": "<digest>"}`, and the host, which keeps the value, checks it against the seal
//! ([`seal_matches`]) when it runs. Cards and audit records show [`HIDDEN`] instead.

use pigeon_kit::change::Digest;
use serde_json::{Map, Value, json};

/// Shown in place of a sensitive value.
pub const HIDDEN: &str = "‹hidden›";

/// The key a sealed value is kept under.
pub const SEALED: &str = "sealed";

fn parts(path: &str) -> Vec<&str> {
    path.split('.')
        .filter(|p| !p.is_empty() && !p.bytes().all(|b| b.is_ascii_digit()))
        .collect()
}

/// Whether the dotted `path` (`connections.0.key`) is, or is under, one of `declared`.
pub fn is_sensitive(path: &str, declared: &[String]) -> bool {
    let have = parts(path);
    declared.iter().any(|d| {
        let want: Vec<&str> = d.split('.').filter(|p| !p.is_empty()).collect();
        !want.is_empty()
            && want.len() <= have.len()
            && want.iter().zip(&have).all(|(w, h)| *w == "*" || w == h)
    })
}

/// Whether `v` is a sealed value.
pub fn is_sealed(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|m| m.len() == 1 && m.get(SEALED).is_some_and(Value::is_string))
}

/// The seal of a value: `{"sealed": "v1:<hex>"}`.
pub fn seal_of(v: &Value) -> Value {
    json!({ SEALED: Digest::of("sensitive", v).to_string() })
}

fn walk(v: &Value, at: &str, declared: &[String], f: &dyn Fn(&Value) -> Value) -> Value {
    if !at.is_empty() && is_sensitive(at, declared) {
        return f(v);
    }
    let join = |k: &str| {
        if at.is_empty() {
            k.to_owned()
        } else {
            format!("{at}.{k}")
        }
    };
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, inner)| (k.clone(), walk(inner, &join(k), declared, f)))
                .collect::<Map<String, Value>>(),
        ),
        Value::Array(a) => Value::Array(
            a.iter()
                .enumerate()
                .map(|(i, inner)| walk(inner, &join(&i.to_string()), declared, f))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `change` with every sensitive value sealed (a sealed value stays as it is).
pub fn seal(change: &Value, declared: &[String]) -> Value {
    walk(change, "", declared, &|v| {
        if is_sealed(v) { v.clone() } else { seal_of(v) }
    })
}

/// `change` with every sensitive value, sealed or not, shown as [`HIDDEN`].
pub fn hide(change: &Value, declared: &[String]) -> Value {
    walk(change, "", declared, &|_| Value::String(HIDDEN.into()))
}

/// Whether `actual` (with its secrets) is what `sealed` was sealed from: equal outside the
/// sensitive fields, and each sensitive value hashing to its seal.
pub fn seal_matches(sealed: &Value, actual: &Value, declared: &[String]) -> bool {
    seal(actual, declared) == *sealed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_paths() {
        let d = vec!["connection.key".to_owned(), "tokens.*.secret".to_owned()];
        assert!(is_sensitive("connection.key", &d));
        assert!(is_sensitive("connection.key.id", &d));
        assert!(!is_sensitive("connection", &d));
        assert!(!is_sensitive("connection.key_id", &d));
        assert!(is_sensitive("tokens.0.github.secret", &d));
        assert!(!is_sensitive("tokens.0.github.name", &d));
        assert!(!is_sensitive("value", &d), "never by name");
    }

    #[test]
    fn seal_hide_and_match() {
        let d = vec!["connection.key".to_owned()];
        let change = json!({"connection": {"id": "conn-1", "key": "example-key"}, "bucket": "example-source-bucket"});
        let sealed = seal(&change, &d);
        assert!(is_sealed(&sealed["connection"]["key"]));
        assert_eq!(sealed["connection"]["id"], "conn-1");
        assert_eq!(seal(&sealed, &d), sealed, "sealing twice changes nothing");
        assert!(seal_matches(&sealed, &change, &d));
        let other = json!({"connection": {"id": "conn-1", "key": "another"}, "bucket": "example-source-bucket"});
        assert!(!seal_matches(&sealed, &other, &d));
        assert_eq!(hide(&sealed, &d)["connection"]["key"], HIDDEN);
        assert!(!sealed.to_string().contains("example-key"));
    }
}
