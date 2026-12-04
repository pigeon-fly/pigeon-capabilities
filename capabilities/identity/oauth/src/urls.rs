//! URLs, origins and form encoding, shared by the server and its clients. From the platform's
//! `pigeon_core::oauth` (`form`, `encode`, `redirect_allowed`) and the CLI's `auth.rs`
//! (`url_allowed`, `normalize_host`, `parse_query`, `authorize_url`).

use pigeon_kit::{Problem, Problems};

use crate::codes;

/// Whether `url` is plain HTTP to the loopback address (`127.0.0.1`, `localhost`, `[::1]`).
pub fn loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let name = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    matches!(name.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

/// Whether `url` may be talked to or redirected to: HTTPS, or plain HTTP only to the loopback
/// address (a CLI's callback, tests).
pub fn url_allowed(url: &str) -> bool {
    url.starts_with("https://") || loopback_http(url)
}

/// `host` as an origin without a trailing slash; plain HTTP only to the loopback address.
pub fn normalize_host(host: &str) -> Result<String, Problems> {
    let host = host.trim().trim_end_matches('/');
    let bad = |why: String| Problems::one(Problem::error(codes::URL, why).with("host", host));
    let rest = host
        .strip_prefix("https://")
        .or_else(|| host.strip_prefix("http://"))
        .ok_or_else(|| {
            bad(format!(
                "`{host}` is not a URL: give an origin such as https://example.test"
            ))
        })?;
    if rest.is_empty() || rest.contains(['/', '?', '#', '@']) {
        return Err(bad(format!(
            "`{host}` is not an origin: give the scheme and host only"
        )));
    }
    if !url_allowed(host) {
        return Err(bad(format!(
            "`{host}` uses plain HTTP: only HTTPS is allowed (HTTP only to 127.0.0.1)"
        )));
    }
    Ok(host.to_owned())
}

/// The origin of an absolute `https://` or loopback URL: scheme and authority.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    (!authority.is_empty() && !authority.contains('@')).then(|| format!("{scheme}://{authority}"))
}

/// `value` percent-encoded for a URL query (everything but the unreserved characters).
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b));
            }
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `s` percent-decoded (`+` is a space).
pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The fields of a query string or an `application/x-www-form-urlencoded` body, decoded.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// The first value of field `key`.
pub fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// `base` with `fields` added to its query.
pub fn with_query(base: &str, fields: &[(&str, &str)]) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    let query: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect();
    format!("{base}{sep}{}", query.join("&"))
}

/// The URL that sends a person to sign in and allow a client (PKCE S256).
pub fn authorize_url(
    endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    challenge: &str,
    state: &str,
) -> String {
    with_query(
        endpoint,
        &[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(url_allowed("https://example.test"));
        assert!(url_allowed("http://127.0.0.1:5000/callback"));
        assert!(url_allowed("http://[::1]:5000/callback"));
        assert!(!url_allowed("http://127.0.0.1.example.test/callback"));
        assert!(!url_allowed("http://example.test"));
        assert_eq!(
            normalize_host("https://example.test/").unwrap(),
            "https://example.test"
        );
        assert_eq!(
            normalize_host("example.test").unwrap_err().codes(),
            ["identity.oauth.url"]
        );
        assert!(normalize_host("https://example.test/x").is_err());
        assert!(normalize_host("http://example.test").is_err());
        assert_eq!(
            origin_of("https://console.example.test/callback?x=1").as_deref(),
            Some("https://console.example.test")
        );
    }

    #[test]
    fn encoding() {
        assert_eq!(encode("a b/c~"), "a%20b%2Fc~");
        assert_eq!(decode("a+b%2Fc%zz"), "a b/c%zz");
        let f = parse_query("code=a%2Bb&state=s&x");
        assert_eq!(field(&f, "code"), Some("a+b"));
        assert_eq!(field(&f, "x"), Some(""));
        assert_eq!(
            authorize_url(
                "https://example.test/oauth/authorize",
                "c1",
                "http://127.0.0.1:5000/callback",
                "ch",
                "st"
            ),
            "https://example.test/oauth/authorize?response_type=code&client_id=c1&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcallback&code_challenge=ch&code_challenge_method=S256&state=st"
        );
    }
}
