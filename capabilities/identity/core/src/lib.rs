//! People and users (mapping.md, `users`: user and link rules; `console` session rules).
//!
//! Identity is platform-level: one sign-in and one set of passkeys per person, kept by the
//! host. This crate decides; the host stores and runs.
//!
//! - [`user`]: the kinds of user (`standard`, `service`, `site:<host>`), who a caller acts as
//!   ([`person_of`]), the name rule, and the rules for creating users (only the platform's
//!   first person is an admin from the start), removing passkeys (never the last), changing
//!   admins (the last admin stays) and removing people (an admin's, never oneself).
//! - [`issue`]: enrolment links, link requests and console session tokens, from `Env`'s
//!   randomness, each short-lived and used once.
//! - [`people`]: the people list, and what removing one takes away, in words.
//! - [`session`]: the console's session cookie, freshness and request guard.
//! - [`propose`]: each write as its subject: `invite`, `bootstrap`, `link`, `unlink`,
//!   `remove`, `set_admin`, `remove_passkey` (all `trust`) and `rename`.
#![forbid(unsafe_code)]

pub mod issue;
pub mod people;
pub mod propose;
pub mod session;
pub mod user;

use pigeon_kit::declare::{Effect, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool, write};
use serde::Deserialize;
use serde_json::{Value, json};

pub use issue::{Enrolment, Link, LinkRequest};
pub use people::{People, Removal, people, removal_lines};
pub use user::{Caller, Kind, User, person_of};

/// The component's name.
pub const NAME: &str = "identity";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// A name that is empty, too long, or holds control characters.
    pub const NAME: Code = Code::new("identity.name");
    /// Only an admin does this.
    pub const ADMIN_ONLY: Code = Code::new("identity.admin_only");
    /// A person's last passkey stays.
    pub const LAST_PASSKEY: Code = Code::new("identity.last_passkey");
    /// The platform's last admin stays one.
    pub const LAST_ADMIN: Code = Code::new("identity.last_admin");
    /// No one removes themselves.
    pub const SELF_REMOVAL: Code = Code::new("identity.self_removal");
    /// A site binding where none belongs, or none where one does.
    pub const SCOPE: Code = Code::new("identity.scope");
    /// Only the platform's first person is an admin from the start.
    pub const BOOTSTRAP: Code = Code::new("identity.bootstrap");
    /// An enrolment link or link request that is used or has expired.
    pub const EXPIRED: Code = Code::new("identity.expired");
    /// The caller acts as no person.
    pub const NOT_PERSON: Code = Code::new("identity.not_person");
    /// A user of the wrong kind for this.
    pub const KIND: Code = Code::new("identity.kind");
    /// A link request someone other than its person tries to approve.
    pub const LINK: Code = Code::new("identity.link");

    /// Every code, with what it means.
    pub const ALL: &[(Code, &str)] = &[
        (
            NAME,
            "A name is 1 to 64 characters, none of them control characters.",
        ),
        (ADMIN_ONLY, "Only an admin does this."),
        (LAST_PASSKEY, "A person's last passkey stays."),
        (LAST_ADMIN, "The platform's last admin stays one."),
        (SELF_REMOVAL, "No one removes themselves."),
        (
            SCOPE,
            "Only a site user has, and needs, an approved site binding.",
        ),
        (
            BOOTSTRAP,
            "Only the platform's first person is an admin from the start.",
        ),
        (
            EXPIRED,
            "The enrolment link or link request is used or has expired.",
        ),
        (NOT_PERSON, "The caller acts as no person."),
        (KIND, "A user of the wrong kind for this."),
        (LINK, "Only the person a link request names approves it."),
    ];
}

/// What `identity` is: its tools, its writes and its problems.
pub fn declaration() -> Declaration {
    let obj = json!({"type": "object"});
    let s = json!({"type": "string"});
    let b = json!({"type": "boolean"});
    let arr = json!({"type": "array"});
    let int = json!({"type": "integer"});
    let actor = |extra: Value| {
        let mut props = json!({"home": s, "actor": obj, "admin": b});
        if let (Some(p), Some(e)) = (props.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        json!({"type": "object", "required": ["home", "actor"], "properties": props})
    };
    let mut d = Declaration::new(
        NAME,
        "People and users: invite, enrol, link, unlink, remove, admins, and the console's session rules",
        pigeon_kit::version!(),
    )
    .tool(
        tool("person_of")
            .read()
            .describe("The person a caller acts as: themselves, or the person a service user is linked to.")
            .input(json!({"type": "object", "required": ["caller"], "properties": {"caller": obj}})),
    )
    .tool(
        tool("check_name")
            .read()
            .describe("A display name as the forms accept it, trimmed.")
            .input(json!({"type": "object", "required": ["name"], "properties": {"name": s}})),
    )
    .tool(
        tool("people")
            .read()
            .describe("The people list: each person's passkeys and the apps acting for them.")
            .input(json!({"type": "object", "required": ["users"], "properties": {
                "users": arr, "links": arr, "passkeys": arr, "clients": arr, "admins": arr
            }})),
    )
    .tool(
        tool("removal_lines")
            .read()
            .describe("What removing a person takes away, in plain words.")
            .input(json!({"type": "object", "required": ["removal"], "properties": {"removal": obj}})),
    )
    .tool(
        tool("enrolment")
            .read()
            .describe("A new enrolment link for a person or a site user, valid 15 minutes.")
            .input(json!({"type": "object", "required": ["user"], "properties": {"user": obj, "site_scope": s}})),
    )
    .tool(
        tool("enrol")
            .read()
            .describe("The user an enrolment link adds a passkey to, if it is unused, unexpired and asked for under its site binding.")
            .input(json!({"type": "object", "required": ["enrolment", "code"], "properties": {
                "enrolment": obj, "code": s, "site_scope": s
            }})),
    )
    .tool(
        tool("link_request")
            .read()
            .describe("A new request for a service user to act for a person, valid 15 minutes.")
            .input(json!({"type": "object", "required": ["service", "person"], "properties": {"service": obj, "person": obj}})),
    )
    .tool(
        tool("session")
            .read()
            .describe("The console session: the token in a Cookie header, whether a stored session is fresh, and whether a POST passes the guard.")
            .input(json!({"type": "object", "properties": {
                "cookie": s, "created_ms": int, "last_seen_ms": int, "origin": s, "host": s,
                "content_type": s, "by_bearer": b
            }})),
    )
    .tool(
        tool("session_token")
            .read()
            .describe("A new console session token, and the Set-Cookie value that starts it.")
            .input(json!({"type": "object", "required": ["user_id"], "properties": {"user_id": s}})),
    );
    let writes: [(&str, &str, &[Effect], bool, Value); 8] = [
        (
            propose::INVITE,
            "Invite a person by name",
            &[Effect::Create],
            true,
            actor(json!({"name": s})),
        ),
        (
            propose::BOOTSTRAP,
            "Make the platform's first person, its first admin",
            &[Effect::Create],
            true,
            json!({"type": "object", "required": ["home", "name", "people"], "properties": {
                "home": s, "name": s, "people": int
            }}),
        ),
        (
            propose::LINK,
            "Let an app or agent act for the person who approves it",
            &[Effect::Create],
            true,
            json!({"type": "object", "required": ["home", "request", "approver", "passkey_id"], "properties": {
                "home": s, "request": obj, "approver": obj, "passkey_id": s
            }}),
        ),
        (
            propose::UNLINK,
            "Stop an app or agent acting for a person",
            &[Effect::Revoke],
            true,
            actor(json!({"link": obj})),
        ),
        (
            propose::REMOVE,
            "Remove a person and all that is theirs",
            &[Effect::Delete, Effect::Revoke],
            true,
            actor(json!({"admins": arr, "removal": obj})),
        ),
        (
            propose::SET_ADMIN,
            "Make a person an admin, or a member again",
            &[Effect::Update],
            true,
            actor(json!({"admins": arr, "target": obj, "make": b})),
        ),
        (
            propose::REMOVE_PASSKEY,
            "Remove a passkey",
            &[Effect::Revoke],
            true,
            actor(json!({"owner": s, "owner_keys": int, "passkey_id": s})),
        ),
        (
            propose::RENAME,
            "Rename a user",
            &[Effect::Update],
            false,
            actor(json!({"target": obj, "name": s})),
        ),
    ];
    for (name, summary, effects, trust, input) in writes {
        d = d.tool(tool(name).write().describe(summary).input(input));
        let w = write(name)
            .summary(summary)
            .change(json!({"type": "object"}))
            .effects(effects);
        d = d.write(if trust { w.trust() } else { w });
    }
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `identity` as a pure capability.
pub struct Identity;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor {
    home: String,
    actor: Caller,
    #[serde(default)]
    admin: bool,
    #[serde(default)]
    admins: Vec<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    link: Option<people::Linked>,
    #[serde(default)]
    removal: Option<Removal>,
    #[serde(default)]
    target: Option<User>,
    #[serde(default)]
    make: bool,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    owner_keys: usize,
    #[serde(default)]
    passkey_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BootstrapArgs {
    home: String,
    name: String,
    people: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkArgs {
    home: String,
    request: LinkRequest,
    approver: User,
    passkey_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PeopleArgs {
    users: Vec<User>,
    #[serde(default)]
    links: Vec<people::Linked>,
    #[serde(default)]
    passkeys: Vec<people::Passkey>,
    #[serde(default)]
    clients: Vec<String>,
    #[serde(default)]
    admins: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionArgs {
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    created_ms: Option<i64>,
    #[serde(default)]
    last_seen_ms: Option<i64>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    by_bearer: bool,
}

fn missing(what: &str) -> Problems {
    Problems::one(
        pigeon_kit::Problem::error(
            pigeon_kit::problem::codes::wire::BAD_REQUEST,
            format!("`{what}` is needed"),
        )
        .at_path(what.to_owned()),
    )
}

fn need<T>(v: Option<T>, what: &str) -> Result<T, Problems> {
    v.ok_or_else(|| missing(what))
}

impl Pure for Identity {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        let subject = |s: pigeon_kit::Subject| output(&json!({"subject": s}));
        match name {
            "person_of" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    caller: Caller,
                }
                let a: A = args(input)?;
                let p = person_of(&a.caller);
                output(&json!({"acts_as_person": p.is_some(), "person": p}))
            }
            "check_name" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    name: String,
                }
                let a: A = args(input)?;
                output(&json!({"name": user::name(&a.name)?}))
            }
            "people" => {
                let a: PeopleArgs = args(input)?;
                output(&people(
                    &a.users,
                    &a.links,
                    &a.passkeys,
                    &a.clients,
                    &a.admins,
                ))
            }
            "removal_lines" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    removal: Removal,
                }
                let a: A = args(input)?;
                output(&json!({"lines": removal_lines(&a.removal)}))
            }
            "enrolment" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    user: User,
                    #[serde(default)]
                    site_scope: Option<String>,
                }
                let a: A = args(input)?;
                output(&issue::enrolment(env, &a.user, a.site_scope.as_deref())?)
            }
            "enrol" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    enrolment: Enrolment,
                    code: String,
                    #[serde(default)]
                    site_scope: Option<String>,
                }
                let a: A = args(input)?;
                let user_id =
                    issue::take(&a.enrolment, &a.code, a.site_scope.as_deref(), env.now_ms)?;
                output(&json!({"user_id": user_id}))
            }
            "link_request" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    service: User,
                    person: User,
                }
                let a: A = args(input)?;
                output(&issue::link_request(env, &a.service, &a.person)?)
            }
            "session" => {
                let a: SessionArgs = args(input)?;
                let token = a.cookie.as_deref().and_then(session::token_from);
                let fresh = match (a.created_ms, a.last_seen_ms) {
                    (Some(c), Some(l)) => Some(session::fresh(c, l, env.now_ms)),
                    _ => None,
                };
                let admitted = a.host.as_deref().map(|h| {
                    session::admitted(
                        a.origin.as_deref(),
                        h,
                        a.content_type.as_deref(),
                        a.by_bearer,
                    )
                });
                output(&json!({"token": token, "fresh": fresh, "admitted": admitted}))
            }
            "session_token" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct A {
                    user_id: String,
                }
                let a: A = args(input)?;
                let token = issue::session_token(env, &a.user_id);
                output(&json!({"cookie": session::cookie(&token), "token": token}))
            }
            propose::INVITE => {
                let a: Actor = args(input)?;
                subject(propose::invite(
                    &a.home,
                    &a.actor,
                    a.admin,
                    &need(a.name, "name")?,
                )?)
            }
            propose::BOOTSTRAP => {
                let a: BootstrapArgs = args(input)?;
                subject(propose::bootstrap(&a.home, &a.name, a.people)?)
            }
            propose::LINK => {
                let a: LinkArgs = args(input)?;
                subject(propose::link(
                    &a.home,
                    &a.request,
                    &a.approver,
                    &a.passkey_id,
                    env.now_ms,
                )?)
            }
            propose::UNLINK => {
                let a: Actor = args(input)?;
                subject(propose::unlink(
                    &a.home,
                    &a.actor,
                    a.admin,
                    &need(a.link, "link")?,
                )?)
            }
            propose::REMOVE => {
                let a: Actor = args(input)?;
                subject(propose::remove(
                    &a.home,
                    &a.actor,
                    a.admin,
                    &a.admins,
                    &need(a.removal, "removal")?,
                )?)
            }
            propose::SET_ADMIN => {
                let a: Actor = args(input)?;
                subject(propose::set_admin(
                    &a.home,
                    &a.actor,
                    a.admin,
                    &a.admins,
                    &need(a.target, "target")?,
                    a.make,
                )?)
            }
            propose::REMOVE_PASSKEY => {
                let a: Actor = args(input)?;
                subject(propose::remove_passkey(
                    &a.home,
                    &a.actor,
                    a.admin,
                    &need(a.owner, "owner")?,
                    a.owner_keys,
                    &need(a.passkey_id, "passkey_id")?,
                )?)
            }
            propose::RENAME => {
                let a: Actor = args(input)?;
                subject(propose::rename(
                    &a.home,
                    &a.actor,
                    a.admin,
                    &need(a.target, "target")?,
                    &need(a.name, "name")?,
                )?)
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
