//! `identity.oauth`: OAuth 2.1 as the MCP authorization spec asks, for the platform and its
//! clients (the CLI, the iOS app, agents, and each console origin).
//!
//! - [`server`]: the metadata, client registration, the authorization request (PKCE S256
//!   only, the redirect matched **exactly**), codes, the token endpoint's grants and checks,
//!   and tokens kept only as hashes.
//! - [`client`]: discovery, the loopback callback, and [`ConsoleClient`], the one client per
//!   console origin (`https://console.example.test/callback`).
//! - [`urls`]: origins and form encoding.
//!
//! Ported from the platform's `pigeon_core::oauth` and its `oauth` capability, and from
//! `pigeon-cli`'s `auth.rs` (its pure parts). Randomness (PKCE verifiers, states, tokens,
//! ports) comes from the [`Env`]; storing clients, codes and tokens is the host's.
//! - [`exchange`]: the token exchange between platforms (RFC 8693): the assertion a platform
//!   signs, and every check the other makes before it issues a short, scoped token. Off until
//!   a platform is trusted (open question 10: it stays off until the stand-up).
//! - [`approval`]: an approval across platforms: the person's own platform vouches that they
//!   approved (with their passkey) or refused a change waiting on another, signed with the key
//!   its trust row names, of a type no call's assertion shares.
//! - [`proposer`]: a proposer key issued (or revoked) across platforms: the owner's platform
//!   vouches, with the same key and their passkey, for a key's hash, label and expiry, of a
//!   type neither an approval nor a call's assertion shares.
#![forbid(unsafe_code)]

pub mod approval;
pub mod client;
pub mod exchange;
pub mod proposer;
pub mod server;
pub mod urls;

pub use client::{Callback, ConsoleClient, Metadata, callback, parse_metadata};
pub use server::{
    AuthorizeRequest, Client, ClientRequest, CodeRecord, Grant, Pkce, TokenRecord, authorize,
    challenge_of, check_code, check_refresh, grant, grant_code, hash, issue_pair, pkce_matches,
    register, resource_metadata, server_metadata,
};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "identity.oauth";

/// `identity.oauth`'s problem codes. The last part is the OAuth error word a host answers
/// (RFC 6749), except `url` and `metadata`, which are a client's.
pub mod codes {
    use pigeon_kit::Code;

    pub const INVALID_REQUEST: Code = Code::new("identity.oauth.invalid_request");
    pub const INVALID_CLIENT: Code = Code::new("identity.oauth.invalid_client");
    pub const INVALID_REDIRECT_URI: Code = Code::new("identity.oauth.invalid_redirect_uri");
    pub const INVALID_GRANT: Code = Code::new("identity.oauth.invalid_grant");
    pub const UNSUPPORTED_GRANT_TYPE: Code = Code::new("identity.oauth.unsupported_grant_type");
    pub const UNSUPPORTED_RESPONSE_TYPE: Code =
        Code::new("identity.oauth.unsupported_response_type");
    /// A URL a client is given is not an origin, or not HTTPS.
    pub const URL: Code = Code::new("identity.oauth.url");
    /// The server's metadata is not usable: no S256, or an endpoint that is not HTTPS.
    pub const METADATA: Code = Code::new("identity.oauth.metadata");
    /// An exchange's audience is not this platform (RFC 8693).
    pub const INVALID_TARGET: Code = Code::new("identity.oauth.invalid_target");
    /// An exchange asks for more than its assertion grants, or for nothing shared.
    pub const INVALID_SCOPE: Code = Code::new("identity.oauth.invalid_scope");
    /// An assertion's issuer is not a platform this one trusts.
    pub const EXCHANGE_UNTRUSTED: Code = Code::new("identity.oauth.exchange.untrusted");
    /// An assertion's key is unknown, not ES256, or its signature does not verify.
    pub const EXCHANGE_SIGNATURE: Code = Code::new("identity.oauth.exchange.signature");
    /// An assertion has expired, lives too long, or is issued ahead.
    pub const EXCHANGE_EXPIRED: Code = Code::new("identity.oauth.exchange.expired");
    /// An assertion's `jti` was used already.
    pub const EXCHANGE_REPLAYED: Code = Code::new("identity.oauth.exchange.replayed");
    /// An assertion names no app it acts for.
    pub const EXCHANGE_ACTOR: Code = Code::new("identity.oauth.exchange.actor");
    /// A subject token that is not an assertion.
    pub const EXCHANGE_MALFORMED: Code = Code::new("identity.oauth.exchange.malformed");
    /// An approval from another platform is not one (`approval`).
    pub const APPROVAL_MALFORMED: Code = Code::new("identity.oauth.approval.malformed");
    /// An approval from another platform was made without a passkey.
    pub const APPROVAL_PASSKEY: Code = Code::new("identity.oauth.approval.passkey");
    /// A proposer key's assertion from another platform is not one (`proposer`).
    pub const PROPOSER_MALFORMED: Code = Code::new("identity.oauth.proposer.malformed");
    /// A proposer key from another platform was issued or revoked without a passkey.
    pub const PROPOSER_PASSKEY: Code = Code::new("identity.oauth.proposer.passkey");
    /// A proposer key is not named by its hash (64 lowercase hex), or a revocation by its id.
    pub const PROPOSER_KEY: Code = Code::new("identity.oauth.proposer.key");
    /// A proposer key's label is too long or holds control characters.
    pub const PROPOSER_LABEL: Code = Code::new("identity.oauth.proposer.label");
    /// A proposer key ends before it is issued or past the cap; or a revocation names an expiry.
    pub const PROPOSER_EXPIRY: Code = Code::new("identity.oauth.proposer.expiry");

    pub const ALL: &[(Code, &str)] = &[
        (
            INVALID_REQUEST,
            "The request is missing something, or is not PKCE S256.",
        ),
        (INVALID_CLIENT, "The client is not registered."),
        (
            INVALID_REDIRECT_URI,
            "The redirect is not HTTPS, or not exactly one the client registered.",
        ),
        (
            INVALID_GRANT,
            "The code or refresh token is used, expired, or another client's.",
        ),
        (UNSUPPORTED_GRANT_TYPE, "The grant type is not offered."),
        (
            UNSUPPORTED_RESPONSE_TYPE,
            "Only the code response type is offered.",
        ),
        (URL, "Not an HTTPS origin."),
        (METADATA, "The server's metadata is not usable."),
        (INVALID_TARGET, "The assertion is for another platform."),
        (
            INVALID_SCOPE,
            "The exchange asks for more than its assertion grants, or for nothing shared.",
        ),
        (
            EXCHANGE_UNTRUSTED,
            "The assertion's issuer is not a trusted platform.",
        ),
        (
            EXCHANGE_SIGNATURE,
            "The assertion's key is unknown, or its signature does not verify.",
        ),
        (
            EXCHANGE_EXPIRED,
            "The assertion has expired, lives too long, or is issued ahead.",
        ),
        (EXCHANGE_REPLAYED, "The assertion was used already."),
        (EXCHANGE_ACTOR, "The assertion names no app it acts for."),
        (EXCHANGE_MALFORMED, "The subject token is not an assertion."),
        (
            APPROVAL_MALFORMED,
            "The approval from another platform is not one.",
        ),
        (
            APPROVAL_PASSKEY,
            "An approval from another platform takes the person's passkey there.",
        ),
        (
            PROPOSER_MALFORMED,
            "The proposer key from another platform is not one.",
        ),
        (
            PROPOSER_PASSKEY,
            "A proposer key from another platform takes the person's passkey there.",
        ),
        (
            PROPOSER_KEY,
            "The proposer key is not named by its hash, or its revocation by its id.",
        ),
        (
            PROPOSER_LABEL,
            "The proposer key's label is too long or holds control characters.",
        ),
        (
            PROPOSER_EXPIRY,
            "The proposer key's expiry is out of bounds.",
        ),
    ];
}

/// What `identity.oauth` is: its tools and problems.
pub fn declaration() -> Declaration {
    let obj = json!({"type": "object"});
    let s = json!({"type": "string"});
    let mut d = Declaration::new(
        NAME,
        "OAuth for the platform and its clients: metadata, PKCE, redirect checks, codes and tokens, and a client per console origin.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("metadata")
            .read()
            .callerless()
            .describe("The authorization server and protected resource metadata of an issuer.")
            .input(json!({"type": "object", "required": ["issuer"], "properties": {"issuer": s, "resource": s}})),
    )
    .tool(
        tool("register")
            .read()
            .callerless()
            .describe("Checks a client's registration request: its redirect URIs and name.")
            .input(json!({"type": "object", "required": ["body"], "properties": {"body": obj}})),
    )
    .tool(
        tool("console_client")
            .read()
            .describe("The OAuth client of a console at an origin and mount: its one exact redirect.")
            .input(json!({"type": "object", "required": ["origin"], "properties": {"origin": s, "mount": s}})),
    )
    .tool(
        tool("authorize")
            .read()
            .describe("Checks an authorization request against its client: exact redirect, code, PKCE S256.")
            .input(json!({"type": "object", "required": ["query"], "properties": {"client": obj, "query": s}})),
    )
    .tool(
        tool("token")
            .read()
            .describe("Checks a token request against the stored code or refresh token, and issues the pair; or checks another platform's assertion (RFC 8693) and issues a short, scoped token.")
            .input(json!({"type": "object", "required": ["form"], "properties": {
                "form": s, "code": obj, "refresh": obj, "service_user_id": s, "exchange": obj
            }})),
    )
    .tool(
        tool("callback")
            .read()
            .describe("Reads what the browser brings back to a client's callback.")
            .input(json!({"type": "object", "required": ["path", "query", "state"], "properties": {
                "path": s, "query": s, "state": s, "callback_path": s
            }})),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `identity.oauth` as a pure capability.
pub struct OAuth;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetadataArgs {
    issuer: String,
    #[serde(default)]
    resource: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterArgs {
    body: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsoleArgs {
    origin: String,
    #[serde(default = "root")]
    mount: String,
}

fn root() -> String {
    "/".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeArgs {
    #[serde(default)]
    client: Option<Client>,
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenArgs {
    form: String,
    #[serde(default)]
    code: Option<CodeRecord>,
    #[serde(default)]
    refresh: Option<TokenRecord>,
    #[serde(default)]
    service_user_id: String,
    /// What a token exchange is checked against: this platform's issuer, the trusted
    /// platforms, the `jti`s seen, the tools shared. Absent: no platform is trusted.
    #[serde(default)]
    exchange: exchange::Expect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallbackArgs {
    path: String,
    query: String,
    state: String,
    #[serde(default = "callback_path")]
    callback_path: String,
}

fn callback_path() -> String {
    "/callback".into()
}

impl Pure for OAuth {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "metadata" => {
                let a: MetadataArgs = args(input)?;
                let issuer = urls::normalize_host(&a.issuer)?;
                let resource = a.resource.unwrap_or_else(|| format!("{issuer}/mcp"));
                output(&json!({
                    "server": server_metadata(&issuer),
                    "resource": resource_metadata(&resource, &issuer),
                }))
            }
            "register" => {
                let a: RegisterArgs = args(input)?;
                output(&register(&a.body)?)
            }
            "console_client" => {
                let a: ConsoleArgs = args(input)?;
                let c = ConsoleClient::new(&a.origin, &a.mount)?;
                output(&json!({ "client": c, "registration": c.registration() }))
            }
            "authorize" => {
                let a: AuthorizeArgs = args(input)?;
                let q = urls::parse_query(a.query.trim_start_matches('?'));
                output(&authorize(a.client.as_ref(), &q)?)
            }
            "token" => {
                let a: TokenArgs = args(input)?;
                let g = grant(&urls::parse_query(&a.form))?;
                let (client_id, service_user) = match &g {
                    Grant::AuthorizationCode { client_id, .. } => {
                        check_code(a.code.as_ref(), &g, env.now_ms)?;
                        (client_id.clone(), a.service_user_id.clone())
                    }
                    Grant::RefreshToken { client_id, .. } => {
                        check_refresh(a.refresh.as_ref(), &g, env.now_ms)?;
                        let su = a.refresh.map(|r| r.service_user_id).unwrap_or_default();
                        (client_id.clone(), su)
                    }
                    Grant::TokenExchange(r) => {
                        let v = exchange::check(r, &a.exchange, env.now_ms)?;
                        let (record, answer) = exchange::issue(env, &v);
                        return output(&json!({
                            "grant": g_type(&g),
                            "keep": record,
                            "seen": { "jti": v.jti, "until_ms": v.jti_until_ms },
                            "answer": answer,
                        }));
                    }
                };
                let (rows, answer) = issue_pair(env, &client_id, &service_user);
                output(&json!({ "grant": g_type(&g), "keep": rows, "answer": answer }))
            }
            "callback" => {
                let a: CallbackArgs = args(input)?;
                output(&callback(&a.path, &a.query, &a.state, &a.callback_path))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

fn g_type(g: &Grant) -> &'static str {
    match g {
        Grant::AuthorizationCode { .. } => "authorization_code",
        Grant::RefreshToken { .. } => "refresh_token",
        Grant::TokenExchange(_) => "token_exchange",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn the_whole_flow() {
        let env = Env::test();
        let client = Client {
            id: "c1".into(),
            name: "Console (console.example.test)".into(),
            redirect_uris: vec!["https://console.example.test/callback".into()],
        };
        let pkce = Pkce::new(&env);
        let url = urls::authorize_url(
            "https://example.test/oauth/authorize",
            "c1",
            "https://console.example.test/callback",
            &pkce.challenge,
            "st",
        );
        let q = urls::parse_query(url.split_once('?').unwrap().1);
        let r = authorize(Some(&client), &q).unwrap();
        let (code_row, to) = grant_code(&env, &r);
        let back = to.split_once('?').unwrap().1;
        let Callback::Code { code } = callback("/callback", back, "st", "/callback") else {
            panic!("no code in {to}");
        };
        let g = Grant::AuthorizationCode {
            code,
            client_id: "c1".into(),
            redirect_uri: "https://console.example.test/callback".into(),
            code_verifier: pkce.verifier.clone(),
        };
        check_code(Some(&code_row), &g, env.now_ms).unwrap();
        assert!(check_code(Some(&code_row), &g, code_row.expires_ms).is_err());
        let (rows, answer) = issue_pair(&env, "c1", "su-1");
        assert_eq!(
            rows[1].hash,
            hash(answer["refresh_token"].as_str().unwrap())
        );
        let refresh = Grant::RefreshToken {
            refresh_token: answer["refresh_token"].as_str().unwrap().into(),
            client_id: "c1".into(),
        };
        check_refresh(Some(&rows[1]), &refresh, env.now_ms).unwrap();
        assert!(
            check_refresh(Some(&rows[0]), &refresh, env.now_ms).is_err(),
            "an access token is not a refresh token"
        );
    }
}
