//! What a host issues once a write is approved, from the platform's randomness (`Env`): a
//! person's enrolment link, a service user's link request, a console session token. Each is
//! short-lived and used once; the host keeps only what it needs to check the answer.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pigeon_kit::{Env, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::session::PREFIX;
use crate::user::{Kind, User};

/// How long an enrolment link stays usable: 15 minutes.
pub const ENROL_TTL_MS: i64 = 15 * 60 * 1000;
/// How long a link request stays usable: 15 minutes.
pub const REQUEST_TTL_MS: i64 = 15 * 60 * 1000;

fn random(env: &Env, label: &str) -> String {
    URL_SAFE_NO_PAD.encode(env.bytes::<24>(label))
}

fn no(code: pigeon_kit::Code, msg: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, msg))
}

/// An enrolment link: whoever opens it before `expires_ms` adds a passkey to `user_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolment {
    pub code: String,
    pub user_id: String,
    pub expires_ms: i64,
    /// A site user's approved site binding; none for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_scope: Option<String>,
}

/// A new enrolment link for `user`: a person, or a site user with its site binding. A service
/// user has no passkeys.
pub fn enrolment(env: &Env, user: &User, site_scope: Option<&str>) -> Result<Enrolment, Problems> {
    match (&user.kind, site_scope) {
        (Kind::Standard, None) | (Kind::Site(_), Some(_)) => {}
        (Kind::Service, _) => {
            return Err(no(
                codes::KIND,
                "a service user has no passkeys to enrol: it signs in with OAuth",
            ));
        }
        _ => {
            return Err(no(
                codes::SCOPE,
                "only a site user's enrolment carries a site binding, and it always does",
            ));
        }
    }
    Ok(Enrolment {
        code: random(env, &format!("identity.enrol:{}", user.id)),
        user_id: user.id.clone(),
        expires_ms: env.now_ms.saturating_add(ENROL_TTL_MS),
        site_scope: site_scope.map(str::to_owned),
    })
}

/// The user an enrolment adds a passkey to, when `code` is its code, it has not expired at
/// `now_ms`, and it is asked for under the same site binding; else `identity.expired`, the same
/// answer whichever is wrong.
pub fn take(
    e: &Enrolment,
    code: &str,
    site_scope: Option<&str>,
    now_ms: i64,
) -> Result<String, Problems> {
    if e.code != code || now_ms >= e.expires_ms || e.site_scope.as_deref() != site_scope {
        return Err(no(
            codes::EXPIRED,
            "this enrolment link is used or has expired",
        ));
    }
    Ok(e.user_id.clone())
}

/// A service user's request to act for a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkRequest {
    pub id: String,
    pub service_user_id: String,
    pub standard_user_id: String,
    pub expires_ms: i64,
}

/// A new request for `service` to act for `person`.
pub fn link_request(env: &Env, service: &User, person: &User) -> Result<LinkRequest, Problems> {
    if service.kind != Kind::Service || !person.is_person() {
        return Err(no(
            codes::KIND,
            "a service user asks to act for a person, and no one else",
        ));
    }
    Ok(LinkRequest {
        id: random(env, &format!("identity.link:{}:{}", service.id, person.id)),
        service_user_id: service.id.clone(),
        standard_user_id: person.id.clone(),
        expires_ms: env.now_ms.saturating_add(REQUEST_TTL_MS),
    })
}

/// A service user acting for a person, approved with one of the person's passkeys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub service_user_id: String,
    pub standard_user_id: String,
    pub approved_ms: i64,
    /// The passkey it was approved with.
    pub approved_with: String,
}

/// The link `approver` makes by approving `request` with passkey `passkey_id` at `now_ms`: only
/// the person it names, before it expires.
pub fn approve_link(
    request: &LinkRequest,
    approver: &User,
    passkey_id: &str,
    now_ms: i64,
) -> Result<Link, Problems> {
    if now_ms >= request.expires_ms {
        return Err(no(
            codes::EXPIRED,
            "this link request is used or has expired",
        ));
    }
    if !approver.is_person() || approver.id != request.standard_user_id {
        return Err(no(
            codes::LINK,
            "only the person a link request names approves it",
        ));
    }
    Ok(Link {
        service_user_id: request.service_user_id.clone(),
        standard_user_id: request.standard_user_id.clone(),
        approved_ms: now_ms,
        approved_with: passkey_id.to_owned(),
    })
}

/// A new console session token: [`PREFIX`] and 32 random base64url characters.
pub fn session_token(env: &Env, user_id: &str) -> String {
    format!(
        "{PREFIX}{}",
        random(env, &format!("identity.session:{user_id}"))
    )
}
