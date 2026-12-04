//! The authorization server's pure parts, from the platform's `oauth` capability and
//! `pigeon_core::oauth`: its metadata, client registration (RFC 7591), the authorization
//! request (PKCE S256 only, the redirect matched exactly), and the token endpoint's checks.
//! Codes, tokens and clients are stored by the host, as hashes.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::codes;
use crate::urls::{field, url_allowed, with_query};

/// How long an access token lives, in milliseconds.
pub const ACCESS_TTL_MS: i64 = 60 * 60 * 1000;
/// How long a refresh token lives.
pub const REFRESH_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// How long an authorization code may be exchanged.
pub const CODE_TTL_MS: i64 = 5 * 60 * 1000;
/// A long-lived token for an agent with no browser: 90 days by default, a year at most.
pub const ISSUED_DEFAULT_DAYS: i64 = 90;
pub const ISSUED_MAX_DAYS: i64 = 365;

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn refuse(code: pigeon_kit::Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}

/// The resource metadata (RFC 9728) of `resource`, served by `issuer`'s authorization server.
pub fn resource_metadata(resource: &str, issuer: &str) -> Value {
    json!({
        "resource": resource,
        "authorization_servers": [issuer],
        "bearer_methods_supported": ["header"],
    })
}

/// The authorization server metadata (RFC 8414) of `issuer`, its endpoints under `/oauth/`.
pub fn server_metadata(issuer: &str) -> Value {
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/oauth/authorize"),
        "token_endpoint": format!("{issuer}/oauth/token"),
        "registration_endpoint": format!("{issuer}/oauth/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
    })
}

/// The `WWW-Authenticate` value that sends an unauthenticated client to its metadata.
pub fn www_authenticate(resource_metadata_url: &str) -> String {
    format!(r#"Bearer resource_metadata="{resource_metadata_url}""#)
}

/// How a token, code or secret is kept: base64url(SHA-256).
pub fn hash(secret: &str) -> String {
    b64(&Sha256::digest(secret.as_bytes()))
}

/// The S256 challenge of `verifier`: base64url(SHA-256(verifier)).
pub fn challenge_of(verifier: &str) -> String {
    hash(verifier)
}

/// Whether `verifier` answers PKCE `challenge`.
pub fn pkce_matches(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len()) && challenge_of(verifier) == challenge
}

/// A PKCE pair: a 64-character verifier from the [`Env`], and its S256 challenge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new(env: &Env) -> Self {
        let bytes: [u8; 48] = env.bytes("identity.oauth.pkce");
        let verifier = b64(&bytes);
        let challenge = challenge_of(&verifier);
        Pkce {
            verifier,
            challenge,
        }
    }
}

/// A fresh `state`: 32 bytes from the [`Env`], base64url.
pub fn new_state(env: &Env) -> String {
    b64(&env.bytes::<32>("identity.oauth.state"))
}

/// A new token with `prefix` (`pgn_at_`, `pgn_rt_`, `pgn_code_`) from the [`Env`], and the hash
/// it is kept as. `label` keeps two tokens of one call apart.
pub fn token(env: &Env, prefix: &str, label: &str) -> (String, String) {
    let t = format!(
        "{prefix}{}",
        b64(&env.bytes::<32>(&format!("identity.oauth.token:{prefix}:{label}")))
    );
    let h = hash(&t);
    (t, h)
}

/// A client's registration request (RFC 7591), checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientRequest {
    pub client_name: String,
    pub redirect_uris: Vec<String>,
}

/// Checks a registration body: redirect URIs present, each HTTPS or HTTP to the loopback
/// address; the name trimmed of control characters, 60 characters at most.
pub fn register(body: &Value) -> Result<ClientRequest, Problems> {
    let uris: Vec<String> = body["redirect_uris"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|u| u.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if uris.is_empty() || !uris.iter().all(|u| url_allowed(u)) {
        return Err(refuse(
            codes::INVALID_REDIRECT_URI,
            "redirect_uris must be HTTPS, or HTTP to the loopback address",
        ));
    }
    if uris.iter().any(|u| u.contains('#')) {
        return Err(refuse(
            codes::INVALID_REDIRECT_URI,
            "a redirect URI has no fragment",
        ));
    }
    Ok(ClientRequest {
        client_name: sanitize_name(body["client_name"].as_str().unwrap_or("MCP client")),
        redirect_uris: uris,
    })
}

/// `name` made safe for a client name: no control characters, trimmed, 60 characters at most.
pub fn sanitize_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| !c.is_control()).collect();
    let s: String = s.trim().chars().take(60).collect();
    let s = s.trim();
    if s.is_empty() {
        "client".into()
    } else {
        s.to_owned()
    }
}

/// A registered client, as the host keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
}

/// The registration's answer.
pub fn registered(client: &Client) -> Value {
    json!({
        "client_id": client.id,
        "client_name": client.name,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    })
}

/// An authorization request, checked, kept while the person signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizeRequest {
    pub client_id: String,
    pub redirect_uri: String,
    pub challenge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// Checks an authorization request's query against its client: the redirect is **exactly** one
/// the client registered, the code response type, and a PKCE S256 challenge.
pub fn authorize(
    client: Option<&Client>,
    query: &[(String, String)],
) -> Result<AuthorizeRequest, Problems> {
    let client_id = field(query, "client_id")
        .filter(|c| !c.is_empty())
        .ok_or_else(|| refuse(codes::INVALID_REQUEST, "the request names no client"))?;
    let client = client
        .filter(|c| c.id == client_id)
        .ok_or_else(|| refuse(codes::INVALID_CLIENT, "this client is not registered"))?;
    let redirect = field(query, "redirect_uri")
        .ok_or_else(|| refuse(codes::INVALID_REQUEST, "the request names no redirect"))?;
    if !client.redirect_uris.iter().any(|u| u == redirect) {
        return Err(Problems::one(
            Problem::error(
                codes::INVALID_REDIRECT_URI,
                "this redirect is not one the client registered (they must match exactly)",
            )
            .with("redirect_uri", redirect),
        ));
    }
    if field(query, "response_type") != Some("code") {
        return Err(refuse(
            codes::UNSUPPORTED_RESPONSE_TYPE,
            "only the code response type is supported",
        ));
    }
    if field(query, "code_challenge_method") != Some("S256") {
        return Err(refuse(
            codes::INVALID_REQUEST,
            "a PKCE S256 code challenge is required",
        ));
    }
    let challenge = field(query, "code_challenge")
        .filter(|c| c.len() == 43)
        .ok_or_else(|| {
            refuse(
                codes::INVALID_REQUEST,
                "the request has no S256 code challenge",
            )
        })?;
    Ok(AuthorizeRequest {
        client_id: client.id.clone(),
        redirect_uri: redirect.to_owned(),
        challenge: challenge.to_owned(),
        state: field(query, "state").map(str::to_owned),
    })
}

/// A code, as the host keeps it (by its hash) until it is exchanged once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeRecord {
    pub hash: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub challenge: String,
    pub expires_ms: i64,
}

/// The person allowed the request: a one-time code to keep, and where the browser goes.
pub fn grant_code(env: &Env, r: &AuthorizeRequest) -> (CodeRecord, String) {
    let (code, code_hash) = token(env, "pgn_code_", &r.client_id);
    let mut fields = vec![("code", code.as_str())];
    if let Some(s) = &r.state {
        fields.push(("state", s.as_str()));
    }
    let to = with_query(&r.redirect_uri, &fields);
    (
        CodeRecord {
            hash: code_hash,
            client_id: r.client_id.clone(),
            redirect_uri: r.redirect_uri.clone(),
            challenge: r.challenge.clone(),
            expires_ms: env.now_ms + CODE_TTL_MS,
        },
        to,
    )
}

/// What a token request asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "grant_type", rename_all = "snake_case")]
pub enum Grant {
    AuthorizationCode {
        code: String,
        client_id: String,
        redirect_uri: String,
        code_verifier: String,
    },
    RefreshToken {
        refresh_token: String,
        client_id: String,
    },
    /// Another platform's assertion, exchanged for a scoped token (RFC 8693).
    TokenExchange(crate::exchange::Request),
}

/// The URN of RFC 8693's token exchange: federation across platforms ([`crate::exchange`]).
pub const TOKEN_EXCHANGE: &str = crate::exchange::GRANT_TYPE;

/// Reads a token request's form. A token exchange is read here and checked by
/// [`crate::exchange::check`], which refuses it while no platform is trusted.
pub fn grant(form: &[(String, String)]) -> Result<Grant, Problems> {
    let f = |k: &str| field(form, k).unwrap_or("").to_owned();
    let opt = |k: &str| field(form, k).map(str::to_owned);
    match field(form, "grant_type").unwrap_or("") {
        "authorization_code" => Ok(Grant::AuthorizationCode {
            code: f("code"),
            client_id: f("client_id"),
            redirect_uri: f("redirect_uri"),
            code_verifier: f("code_verifier"),
        }),
        "refresh_token" => Ok(Grant::RefreshToken {
            refresh_token: f("refresh_token"),
            client_id: f("client_id"),
        }),
        TOKEN_EXCHANGE => Ok(Grant::TokenExchange(crate::exchange::Request {
            subject_token: f("subject_token"),
            subject_token_type: f("subject_token_type"),
            audience: opt("audience"),
            scope: opt("scope"),
            requested_token_type: opt("requested_token_type"),
        })),
        other => Err(Problems::one(
            Problem::error(
                codes::UNSUPPORTED_GRANT_TYPE,
                format!("grant type `{other}` is not supported"),
            )
            .with("grant_type", other),
        )),
    }
}

/// Checks a code exchange against the code the host took (once) by the code's hash: the same
/// client and exact redirect, in time, and the PKCE verifier.
pub fn check_code(stored: Option<&CodeRecord>, grant: &Grant, now_ms: i64) -> Result<(), Problems> {
    let Grant::AuthorizationCode {
        code,
        client_id,
        redirect_uri,
        code_verifier,
    } = grant
    else {
        return Err(refuse(codes::INVALID_REQUEST, "not a code exchange"));
    };
    let stored = stored
        .filter(|s| s.hash == hash(code) && s.expires_ms > now_ms)
        .ok_or_else(|| refuse(codes::INVALID_GRANT, "the code is used or has expired"))?;
    if &stored.client_id != client_id || &stored.redirect_uri != redirect_uri {
        return Err(refuse(
            codes::INVALID_GRANT,
            "the code was issued for another client or redirect",
        ));
    }
    if !pkce_matches(code_verifier, &stored.challenge) {
        return Err(refuse(
            codes::INVALID_GRANT,
            "the code verifier does not match",
        ));
    }
    Ok(())
}

/// A token, as the host keeps it (by its hash).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRecord {
    pub hash: String,
    /// `access` or `refresh`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    /// The service user the client acts as, linked to the person who allowed it.
    pub service_user_id: String,
    pub expires_ms: i64,
}

/// Checks a refresh against the refresh token the host found by its hash: live, and the same
/// client. The old one is removed when new ones are issued (rotation).
pub fn check_refresh(
    stored: Option<&TokenRecord>,
    grant: &Grant,
    now_ms: i64,
) -> Result<(), Problems> {
    let Grant::RefreshToken {
        refresh_token,
        client_id,
    } = grant
    else {
        return Err(refuse(codes::INVALID_REQUEST, "not a refresh"));
    };
    match stored {
        Some(s)
            if s.kind == "refresh"
                && s.hash == hash(refresh_token)
                && s.expires_ms > now_ms
                && &s.client_id == client_id =>
        {
            Ok(())
        }
        _ => Err(refuse(
            codes::INVALID_GRANT,
            "the refresh token is unknown or has expired",
        )),
    }
}

/// A new access and refresh token for a client's service user: the records to keep and the
/// token endpoint's answer (the only place the tokens appear).
pub fn issue_pair(env: &Env, client_id: &str, service_user_id: &str) -> (Vec<TokenRecord>, Value) {
    let (access, access_hash) = token(env, "pgn_at_", client_id);
    let (refresh, refresh_hash) = token(env, "pgn_rt_", client_id);
    let rows = [
        (access_hash, "access", ACCESS_TTL_MS),
        (refresh_hash, "refresh", REFRESH_TTL_MS),
    ]
    .into_iter()
    .map(|(hash, kind, ttl)| TokenRecord {
        hash,
        kind: kind.into(),
        client_id: client_id.into(),
        service_user_id: service_user_id.into(),
        expires_ms: env.now_ms + ttl,
    })
    .collect();
    let answer = json!({
        "access_token": access,
        "token_type": "Bearer",
        "expires_in": ACCESS_TTL_MS / 1000,
        "refresh_token": refresh,
    });
    (rows, answer)
}

/// The days a directly issued token lives: 90 by default, between 1 and 365.
pub fn issued_days(asked: Option<i64>) -> i64 {
    asked
        .unwrap_or(ISSUED_DEFAULT_DAYS)
        .clamp(1, ISSUED_MAX_DAYS)
}

/// The OAuth error word (RFC 6749) for a problem of this crate, and the body a host sends.
pub fn error_body(problems: &Problems) -> Value {
    let p = problems.iter().next();
    // An exchange's own refusals are a bad subject token: RFC 8693 answers invalid_request.
    let word = p
        .and_then(|p| p.code.as_str().strip_prefix("identity.oauth."))
        .filter(|w| !w.starts_with("exchange."))
        .unwrap_or("invalid_request");
    json!({
        "error": word,
        "error_description": p.map(|p| p.message.to_string()).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_both_ways() {
        let env = Env::test();
        let p = Pkce::new(&env);
        assert_eq!(p.verifier.len(), 64);
        assert!(pkce_matches(&p.verifier, &p.challenge));
        assert!(!pkce_matches("short", &challenge_of("short")));
        // RFC 7636's example.
        assert_eq!(
            challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_ne!(new_state(&env), p.verifier);
        let (a, ah) = token(&env, "pgn_at_", "c1");
        assert!(a.starts_with("pgn_at_"));
        assert_eq!(hash(&a), ah);
        assert_ne!(token(&env, "pgn_at_", "c2").0, a);
    }

    #[test]
    fn days() {
        assert_eq!(issued_days(None), 90);
        assert_eq!(issued_days(Some(0)), 1);
        assert_eq!(issued_days(Some(1000)), 365);
    }

    #[test]
    fn error_words() {
        let p = refuse(codes::INVALID_GRANT, "gone");
        assert_eq!(error_body(&p)["error"], "invalid_grant");
        let p = refuse(codes::EXCHANGE_REPLAYED, "again");
        assert_eq!(error_body(&p)["error"], "invalid_request");
    }
}
