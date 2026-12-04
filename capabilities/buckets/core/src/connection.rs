//! Named connections to source buckets, and what a provider's refusal may say. Ported from the
//! platform's `capabilities/ingest/connections.rs`.

/// Whether `name` is a connection name: 1 to 48 of `a-z0-9-`, starting with a letter and
/// ending with a letter or digit.
pub fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// What may be shown of a provider's refusal: its status, its `<Code>` and `<Region>`, each
/// cut to 64 plain characters. Never its message, which can echo a key or a path.
pub fn provider_refusal(status: u16, body: &str) -> String {
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        body.find(&open).and_then(|start| {
            let rest = &body[start + open.len()..];
            rest.find(&close).map(|end| rest[..end].to_string())
        })
    };
    let clean = |v: String| -> Option<String> {
        let v: String = v
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .take(64)
            .collect();
        (!v.is_empty()).then_some(v)
    };
    let mut out = format!("HTTP {status}");
    if let Some(code) = tag("Code").and_then(clean) {
        out.push_str(": ");
        out.push_str(&code);
    }
    if let Some(region) = tag("Region").and_then(clean) {
        out.push_str(", region ");
        out.push_str(&region);
    }
    out
}
