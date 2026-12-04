//! A client's side: the CLI's (from `pigeon-cli`'s `auth.rs`: discovery, the loopback
//! callback, registration) and the console's, which is an OAuth client of the platform **per
//! console origin** (design.md, "The space serves it").

use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;
use crate::urls::{field, origin_of, parse_query, url_allowed};

/// The parts of the authorization server metadata a client uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: String,
}

/// The metadata in `body`, checked: PKCE S256 offered, every endpoint HTTPS (or loopback).
pub fn parse_metadata(body: &Value) -> Result<Metadata, Problems> {
    let s256 = body["code_challenge_methods_supported"]
        .as_array()
        .is_some_and(|a| a.iter().any(|m| m == "S256"));
    if !s256 {
        return Err(Problems::one(Problem::error(
            codes::METADATA,
            "the server does not offer PKCE S256",
        )));
    }
    let endpoint = |k: &str| -> Result<String, Problems> {
        let e = body[k].as_str().ok_or_else(|| {
            Problems::one(Problem::error(codes::METADATA, format!("no {k}")).at_path(k))
        })?;
        if !url_allowed(e) {
            return Err(Problems::one(
                Problem::error(codes::METADATA, format!("{k} `{e}` is not HTTPS")).at_path(k),
            ));
        }
        Ok(e.to_owned())
    };
    Ok(Metadata {
        authorization_endpoint: endpoint("authorization_endpoint")?,
        token_endpoint: endpoint("token_endpoint")?,
        registration_endpoint: endpoint("registration_endpoint")?,
    })
}

/// How many loopback redirect URIs the CLI registers, on random ports.
pub const REDIRECT_COUNT: usize = 4;
const PORTS: std::ops::RangeInclusive<u16> = 49152..=65535;

/// The CLI's redirect URI for `port`.
pub fn loopback_redirect(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

/// The port of a loopback redirect URI.
pub fn port_of(uri: &str) -> Option<u16> {
    let rest = uri.strip_prefix("http://127.0.0.1:")?;
    rest.split('/').next()?.parse().ok()
}

/// `count` distinct ports of the dynamic range, from the [`Env`]. The CLI binds the first free.
pub fn ports(env: &Env, count: usize) -> Vec<u16> {
    let span = u64::from(PORTS.end() - PORTS.start()) + 1;
    let mut out: Vec<u16> = Vec::with_capacity(count);
    let mut i = 0u32;
    while out.len() < count {
        let n = env.below(&format!("identity.oauth.port:{i}"), span);
        let port = PORTS.start() + u16::try_from(n).unwrap_or(0);
        if !out.contains(&port) {
            out.push(port);
        }
        i += 1;
    }
    out
}

/// A registration request's body.
pub fn registration_body(name: &str, redirect_uris: &[String]) -> Value {
    json!({
        "client_name": name,
        "redirect_uris": redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    })
}

/// What the browser brings back to a client's callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "callback", rename_all = "snake_case")]
pub enum Callback {
    /// The code to exchange.
    Code { code: String },
    /// The server refused; the reason, without control characters, 300 characters at most.
    Denied { why: String },
    /// Not the sign-in this client waits for (another path, another state, no code): keep
    /// waiting.
    Ignored { why: String },
}

/// Reads a callback request's path and query for the sign-in with `state`.
pub fn callback(path: &str, query: &str, state: &str, callback_path: &str) -> Callback {
    if path != callback_path {
        return Callback::Ignored {
            why: "not the callback".into(),
        };
    }
    let fields = parse_query(query);
    if field(&fields, "state") != Some(state) {
        return Callback::Ignored {
            why: "this is not the sign-in being waited for".into(),
        };
    }
    if let Some(error) = field(&fields, "error") {
        let description = field(&fields, "error_description").unwrap_or("");
        let why = if description.is_empty() {
            error.to_owned()
        } else {
            format!("{error}: {description}")
        };
        return Callback::Denied {
            why: why.chars().filter(|c| !c.is_control()).take(300).collect(),
        };
    }
    match field(&fields, "code") {
        Some(code) if !code.is_empty() => Callback::Code {
            code: code.to_owned(),
        },
        _ => Callback::Ignored {
            why: "the callback has no code".into(),
        },
    }
}

/// The console's client registration for its origin: one client per console origin, with one
/// redirect, `<origin><mount>callback`, which the authorization request must name exactly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleClient {
    /// `https://console.example.test`.
    pub origin: String,
    pub client_name: String,
    pub redirect_uri: String,
}

impl ConsoleClient {
    /// The client of a console at `origin`, mounted at `mount` (`/` on a subdomain,
    /// `/console/` on a path).
    pub fn new(origin: &str, mount: &str) -> Result<ConsoleClient, Problems> {
        let host = origin.strip_prefix("https://");
        let bare = host.is_some_and(|h| !h.is_empty() && !h.contains(['/', '?', '#', '@']));
        if !bare {
            return Err(Problems::one(
                Problem::error(
                    codes::INVALID_REDIRECT_URI,
                    format!("a console's origin is https:// and a host, not `{origin}`"),
                )
                .with("origin", origin),
            ));
        }
        if !mount.starts_with('/') || !mount.ends_with('/') || mount.contains("//") {
            return Err(Problems::one(
                Problem::error(
                    codes::INVALID_REDIRECT_URI,
                    format!("`{mount}` is not a mount such as / or /console/"),
                )
                .with("mount", mount),
            ));
        }
        Ok(ConsoleClient {
            origin: origin.to_owned(),
            client_name: format!("Console ({})", host.unwrap_or_default()),
            redirect_uri: format!("{origin}{mount}callback"),
        })
    }

    /// Its registration request.
    pub fn registration(&self) -> Value {
        registration_body(&self.client_name, std::slice::from_ref(&self.redirect_uri))
    }

    /// Whether a client the platform holds is this console's: the very same one redirect.
    pub fn matches(&self, redirect_uris: &[String]) -> bool {
        redirect_uris.len() == 1
            && redirect_uris[0] == self.redirect_uri
            && origin_of(&redirect_uris[0]).as_deref() == Some(self.origin.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata() {
        let m = parse_metadata(&crate::server::server_metadata("https://example.test")).unwrap();
        assert_eq!(m.token_endpoint, "https://example.test/oauth/token");
        let mut v = crate::server::server_metadata("https://example.test");
        v["code_challenge_methods_supported"] = json!(["plain"]);
        assert_eq!(
            parse_metadata(&v).unwrap_err().codes(),
            ["identity.oauth.metadata"]
        );
        let v = crate::server::server_metadata("http://example.test");
        assert!(parse_metadata(&v).is_err());
    }

    #[test]
    fn ports_and_redirects() {
        let p = ports(&Env::test(), REDIRECT_COUNT);
        assert_eq!(p.len(), 4);
        assert!(p.iter().all(|p| *p >= 49152));
        assert_eq!(port_of(&loopback_redirect(50000)), Some(50000));
    }

    #[test]
    fn callbacks() {
        assert_eq!(
            callback("/callback", "code=c&state=s", "s", "/callback"),
            Callback::Code { code: "c".into() }
        );
        assert!(matches!(
            callback("/x", "code=c&state=s", "s", "/callback"),
            Callback::Ignored { .. }
        ));
        assert!(matches!(
            callback("/callback", "code=c&state=t", "s", "/callback"),
            Callback::Ignored { .. }
        ));
        assert_eq!(
            callback(
                "/callback",
                "error=access_denied&error_description=no%0A&state=s",
                "s",
                "/callback"
            ),
            Callback::Denied {
                why: "access_denied: no".into()
            }
        );
    }

    #[test]
    fn a_console_client_per_origin() {
        let c = ConsoleClient::new("https://console.example.test", "/").unwrap();
        assert_eq!(c.redirect_uri, "https://console.example.test/callback");
        let p = ConsoleClient::new("https://example.test", "/console/").unwrap();
        assert_eq!(p.redirect_uri, "https://example.test/console/callback");
        assert!(c.matches(std::slice::from_ref(&c.redirect_uri)));
        assert!(!c.matches(std::slice::from_ref(&p.redirect_uri)));
        assert!(ConsoleClient::new("http://console.example.test", "/").is_err());
        assert!(ConsoleClient::new("https://example.test", "console").is_err());
    }
}
