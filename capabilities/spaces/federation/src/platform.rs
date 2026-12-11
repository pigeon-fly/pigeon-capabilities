//! Calls across platforms (design.md, "Transport": the `platform` executor; open question 10).
//!
//! Built pure, and **off**: [`Rules::across_platforms`](crate::Rules) is false by default and
//! stays so until the stand-up decides to turn it on. Off, every call to or from another
//! platform is refused with `federation.platform`. On, a crossing needs all of these:
//!
//! - **trust**: the home space's record holds a `[[trust]]` row for the other platform, which
//!   both platforms' owners approved (`spaces.trust`, a two-party trust write);
//! - **out** ([`permitted_out`]): the caller holds an exact role (viewer or above) in the
//!   source, whose `[[accept]]` names the remote space (`tenant-a@platform-b.example.test`),
//!   the person and the app (named: `*` covers only apps registered here, and never crosses),
//!   and the tool. The host then signs an assertion ([`Outbound::claims`]) and exchanges it
//!   there; the client's token never crosses;
//! - **in** ([`exchange`]): the assertion checks out (`identity.oauth::exchange::check`: the
//!   trusted issuer and key, the signature, this platform as audience, in time, an unseen
//!   `jti`, the actor, a scope never wider), and the destination's `[[share]]` names the
//!   remote space, the person as that platform names them, the app by name, and the tools;
//! - **each call** ([`permitted_in`]): the exchanged token is live, the trust is still there,
//!   the tool is declared read and shareable, in the token's scope and still shared. Records
//!   are read again on every call, so a revoke on either side, or of the trust, ends it at once.
//!
//! The direction rule (`home_to_linked`) is about spaces of one platform; across platforms
//! both owners' trust and both sides' grants decide.

use pigeon_approvals::Remote;
use pigeon_identity_membership::{Access, Role};
use pigeon_identity_oauth::exchange::{self, Claims, Exchanged, Expect, Key, Trusted, Verified};
use pigeon_identity_oauth::{approval, proposer};
use pigeon_kit::address::SpaceRef;
use pigeon_kit::codes::federation as fed;
use pigeon_kit::declare::{Access as ToolAccess, ToolSpec};
use pigeon_kit::env::Env;
use pigeon_kit::{Address, Problem, Problems};
use pigeon_spaces::record::ALL_APPS;
use pigeon_spaces::{Record, Share, Trust};
use serde::{Deserialize, Serialize};

use crate::{Caller, Permit, Rules, Via};

fn one(code: pigeon_kit::Code, message: String) -> Problems {
    Problems::one(Problem::error(code, message))
}

/// `federation.platform` for calls across platforms while they are off.
pub fn off() -> Problems {
    Problems::one(
        Problem::error(
            fed::PLATFORM,
            "calls across platforms are off (open question 10: decided at the stand-up)",
        )
        .with("why", "off"),
    )
}

fn untrusted(platform: &str) -> Problems {
    Problems::one(
        Problem::error(
            fed::PLATFORM,
            format!("{platform} is not a platform this one trusts"),
        )
        .with("why", "untrusted")
        .with("platform", platform),
    )
}

/// The rules a host runs calls across platforms by: on only for a host that federates
/// (`federation = true`, so it holds a trust key) whose home record trusts at least one
/// platform. On, each call still needs the row for its own platform ([`permitted_out`],
/// [`exchange`], [`approval_in`]), so a platform no row names stays refused.
pub fn rules_for(home: &Record, federates: bool) -> Rules {
    Rules {
        across_platforms: federates && home.is_home() && !home.trust.is_empty(),
        ..Rules::default()
    }
}

/// The trusted platforms as the exchange takes them, from the home space's `[[trust]]` rows:
/// one per issuer a row names, its `issuer` and then each of its `aliases`
/// (`Trust::issues_as`), each with the row's platform label and keys. So an assertion whose
/// `iss` is an alias verifies against the same keys and is answered as the same platform; an
/// `iss` no row names is refused as before.
pub fn trusted(home: &Record) -> Vec<Trusted> {
    home.trust
        .iter()
        .flat_map(|t| {
            std::iter::once(t.issuer.as_str())
                .chain(t.aliases.iter().map(String::as_str))
                .map(move |iss| trusted_one(t, iss))
        })
        .collect()
}

fn trusted_one(t: &Trust, issuer: &str) -> Trusted {
    Trusted {
        platform: t.platform.to_ascii_lowercase(),
        issuer: issuer.to_owned(),
        keys: t
            .keys
            .iter()
            .map(|k| Key {
                kid: k.kid.clone(),
                public: k.public.clone(),
            })
            .collect(),
    }
}

fn home_trust<'a>(home: &'a Record, platform: &str) -> Result<&'a Trust, Problems> {
    if !home.is_home() {
        return Err(one(
            fed::PLATFORM,
            format!(
                "{} is not the home space: only its record says which platforms are trusted",
                home.id
            ),
        ));
    }
    home.trusts(platform).ok_or_else(|| untrusted(platform))
}

/// A call out to another platform, allowed here: what the host signs and sends there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outbound {
    /// The other platform.
    pub platform: String,
    /// Its issuer: the assertion's audience.
    pub audience: String,
    /// The source space here.
    pub source: String,
    /// The destination space, as the other platform names it (no `@`).
    pub target: String,
    pub person: String,
    pub app: String,
    /// `capability.tool`.
    pub tool: String,
    /// The person's role in the source.
    pub role: Role,
}

impl Outbound {
    /// The assertion's claims, issued by `issuer` (this platform's) now, for this call.
    pub fn claims(&self, env: &Env, issuer: &str) -> Claims {
        Claims::new(
            env,
            issuer,
            &self.audience,
            &self.person,
            &self.app,
            &self.source,
            &self.target,
            std::slice::from_ref(&self.tool),
        )
    }
}

/// Whether `caller`, connected to `source` here, may call `call`, a space on another
/// platform (see the module). `home` is the home space's record, which holds the trust.
pub fn permitted_out(
    call: &Address,
    caller: &Caller,
    source: &Record,
    home: &Record,
    access: &Access,
    rules: &Rules,
) -> Result<Outbound, Problems> {
    if !rules.across_platforms {
        return Err(off());
    }
    let Some(platform) = call.space.platform.as_deref() else {
        return Err(one(
            fed::PLATFORM,
            format!(
                "{} is a space of this platform: ask `permitted`",
                call.space
            ),
        ));
    };
    let trust = home_trust(home, platform)?;
    let name = format!("{}.{}", call.capability, call.tool);
    if caller.person != access.person {
        return Err(one(
            fed::NOT_MEMBER,
            format!("the memberships read are not {}'s", caller.person),
        ));
    }
    let mut out = Problems::new();
    let role = match access.exact_role(&source.id) {
        Some(r) if r >= Role::Viewer => Some(r),
        _ => {
            out.push(
                Problem::error(
                    fed::NOT_MEMBER,
                    format!(
                        "{} is not a member of {}; an admin's role does not count across spaces",
                        caller.person, source.id
                    ),
                )
                .with("space", source.id.as_str()),
            );
            None
        }
    };
    let peer = call.space.to_string();
    let rows: Vec<_> = source
        .accept
        .iter()
        .filter(|a| a.peer.eq_ignore_ascii_case(&peer) && a.person == caller.person)
        .collect();
    if rows.is_empty() {
        out.push(
            Problem::error(
                fed::NOT_GRANTED,
                format!(
                    "{} does not accept calls into {peer} for {}",
                    source.id, caller.person
                ),
            )
            .with("space", source.id.as_str())
            .with("tool", name.as_str()),
        );
    } else {
        let apps: Vec<_> = rows.into_iter().filter(|a| a.app == caller.app).collect();
        if apps.is_empty() {
            out.push(app_named(&source.id, caller));
        } else if !apps
            .iter()
            .any(|a| a.tools.as_ref().is_none_or(|ts| ts.contains(&name)))
        {
            out.push(
                Problem::error(
                    fed::NOT_GRANTED,
                    format!("{} does not accept {name} from {peer}", source.id),
                )
                .with("space", source.id.as_str())
                .with("tool", name.as_str()),
            );
        }
    }
    match role {
        Some(role) if out.is_empty() => Ok(Outbound {
            platform: trust.platform.to_ascii_lowercase(),
            audience: trust.issuer.clone(),
            source: source.id.clone(),
            target: call.space.id.clone(),
            person: caller.person.clone(),
            app: caller.app.clone(),
            tool: name,
            role,
        }),
        _ => Err(out),
    }
}

fn app_named(space: &str, caller: &Caller) -> Problem {
    Problem::error(
        fed::APP,
        format!(
            "{space}'s grant to {} does not name the app {}; across platforms a grant names its app (`*` never crosses)",
            caller.person, caller.app
        ),
    )
    .with("space", space)
    .with("app", caller.app.as_str())
}

/// The destination's `[[share]]` rows for a space on another platform, a person as that
/// platform names them and an app by name.
fn shares<'a>(
    destination: &'a Record,
    peer: &str,
    person: &str,
    app: &str,
) -> impl Iterator<Item = &'a Share> + 'a {
    let peer = peer.to_ascii_lowercase();
    let (person, app) = (person.to_owned(), app.to_owned());
    destination.share.iter().filter(move |s| {
        s.peer.to_ascii_lowercase() == peer
            && s.person == person
            && s.app != ALL_APPS
            && s.app == app
    })
}

/// What the destination knows to check an exchange: a token request from another platform.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Incoming {
    /// This platform's issuer: the audience an assertion must name.
    pub audience: String,
    /// The `jti`s seen and not yet expired.
    pub seen: Vec<String>,
}

/// Checks another platform's token request for a call into `destination` here: the
/// assertion (`identity.oauth`), then the destination's grant. `home` holds the trust.
/// The host issues the token with `identity.oauth::exchange::issue` and keeps the `jti`.
pub fn exchange(
    request: &exchange::Request,
    home: &Record,
    destination: &Record,
    incoming: &Incoming,
    rules: &Rules,
    now_ms: i64,
) -> Result<Verified, Problems> {
    if !rules.across_platforms {
        return Err(off());
    }
    if !home.is_home() {
        return Err(one(
            fed::PLATFORM,
            format!(
                "{} is not the home space: only its record says which platforms are trusted",
                home.id
            ),
        ));
    }
    let mut expect = Expect {
        audience: incoming.audience.clone(),
        trusted: trusted(home),
        seen: incoming.seen.clone(),
        shared: Vec::new(),
    };
    // Who asks, read before it is checked: only to find the grant it would use.
    let claims = exchange::read(&request.subject_token)?.claims;
    let platform = home
        .trust
        .iter()
        .find(|t| t.issues_as(&claims.iss))
        .map(|t| t.platform.to_ascii_lowercase());
    let mut granted = Vec::new();
    if let Some(p) = &platform {
        let peer = SpaceRef::remote(p.clone(), claims.space.clone()).to_string();
        for s in shares(destination, &peer, &claims.sub, &claims.act.sub) {
            granted.extend(s.tools.iter().cloned());
        }
    }
    // The assertion is checked in full first, so nothing about grants is told to a caller
    // that is not who it says.
    expect.shared = if granted.is_empty() {
        claims.tools().into_iter().collect()
    } else {
        granted.clone()
    };
    let verified = exchange::check(request, &expect, now_ms)?;
    if verified.target != destination.id {
        return Err(one(
            fed::UNKNOWN_SPACE,
            format!(
                "the assertion is for `{}`, but the record read is `{}`'s",
                verified.target, destination.id
            ),
        ));
    }
    if granted.is_empty() {
        let from = SpaceRef::remote(verified.platform.clone(), verified.space.clone());
        return Err(Problems::one(
            Problem::error(
                fed::NOT_GRANTED,
                format!(
                    "{} shares nothing with {from} for {} through {}",
                    destination.id, verified.subject, verified.app
                ),
            )
            .with("space", destination.id.as_str()),
        ));
    }
    Ok(verified)
}

/// Whether a call carrying an exchanged token may run in `destination`, decided again on
/// every call against the records as they are now (see the module).
pub fn permitted_in(
    call: &Address,
    token: &Exchanged,
    home: &Record,
    destination: &Record,
    tool: &ToolSpec,
    rules: &Rules,
    now_ms: i64,
) -> Result<Permit, Problems> {
    if !rules.across_platforms {
        return Err(off());
    }
    home_trust(home, &token.platform)?;
    if token.expires_ms <= now_ms {
        return Err(one(
            pigeon_identity_oauth::codes::EXCHANGE_EXPIRED,
            "the exchanged token has expired: the other platform asks again".into(),
        ));
    }
    if !call.space.is_local() || call.space.id != destination.id || token.target != destination.id {
        return Err(one(
            fed::UNKNOWN_SPACE,
            format!(
                "the token is for `{}`; the call is addressed to `{}` and the record read is `{}`'s",
                token.target, call.space, destination.id
            ),
        ));
    }
    if tool.name != call.tool {
        return Err(one(
            pigeon_kit::codes::wire::UNKNOWN_TOOL,
            format!(
                "the declaration given is `{}`'s, not `{}`'s",
                tool.name, call.tool
            ),
        ));
    }
    let name = format!("{}.{}", call.capability, call.tool);
    if tool.access != ToolAccess::Read || !tool.shareable {
        return Err(Problems::one(
            Problem::error(
                fed::NOT_SHAREABLE,
                format!("{name} is not declared read and shareable, so no peer may call it"),
            )
            .with("tool", name.as_str()),
        ));
    }
    let source = SpaceRef::remote(token.platform.clone(), token.space.clone()).to_string();
    let not_granted = |why: String| {
        Problems::one(
            Problem::error(fed::NOT_GRANTED, why)
                .with("space", destination.id.as_str())
                .with("tool", name.as_str()),
        )
    };
    if !token.scope.contains(&name) {
        return Err(not_granted(format!(
            "the token was not exchanged for {name}"
        )));
    }
    if !shares(destination, &source, &token.subject, &token.app).any(|s| s.tools.contains(&name)) {
        return Err(not_granted(format!(
            "{} no longer shares {name} with {source} for {} through {}",
            destination.id, token.subject, token.app
        )));
    }
    Ok(Permit {
        via: Via::Platform,
        source,
        destination: destination.id.clone(),
        person: token.subject.clone(),
        app: token.app.clone(),
        tool: name,
        role: Role::Viewer,
    })
}

/// Where an approval made here for a change waiting on `platform` goes: that platform's
/// issuer, the approval assertion's audience. Refused while calls across platforms are off, or
/// when the home space does not trust `platform`. The host then signs
/// `identity.oauth::approval::Claims` with its trust key, after the person's passkey.
pub fn approval_out(home: &Record, platform: &str, rules: &Rules) -> Result<String, Problems> {
    if !rules.across_platforms {
        return Err(off());
    }
    Ok(home_trust(home, platform)?.issuer.clone())
}

/// Checks an approval or refusal another platform signed for a change waiting here
/// (`identity.oauth::approval::check`, against the home space's trust), and answers it as
/// the approvals take it: `Approval::decide_remote` then decides whether it fills a slot.
/// The host keeps the assertion's `jti` until it expires.
pub fn approval_in(
    jwt: &str,
    home: &Record,
    incoming: &Incoming,
    rules: &Rules,
    now_ms: i64,
) -> Result<(Remote, approval::Verified), Problems> {
    if !rules.across_platforms {
        return Err(off());
    }
    if !home.is_home() {
        return Err(one(
            fed::PLATFORM,
            format!(
                "{} is not the home space: only its record says which platforms are trusted",
                home.id
            ),
        ));
    }
    let expect = approval::Expect {
        audience: incoming.audience.clone(),
        trusted: trusted(home),
        seen: incoming.seen.clone(),
    };
    let v = approval::check(jwt, &expect, now_ms)?;
    let remote = Remote {
        platform: v.platform.clone(),
        person: v.person.clone(),
        space: v.space.clone(),
        target: v.target.clone(),
        approval: v.approval.clone(),
        digest: v.digest.clone(),
        approve: v.approve,
        passkey: v.passkey,
    };
    Ok((remote, v))
}

/// Where a proposer key issued (or revoked) here for a space on `platform` goes: that
/// platform's issuer, the proposer assertion's audience. Refused while calls across platforms
/// are off, or when the home space does not trust `platform`. The host then signs
/// `identity.oauth::proposer::Claims` with its trust key, after the person's passkey.
pub fn proposer_out(home: &Record, platform: &str, rules: &Rules) -> Result<String, Problems> {
    approval_out(home, platform, rules)
}

/// Checks a proposer key another platform signed for a space here
/// (`identity.oauth::proposer::check`, against the home space's trust). Whether the person
/// may issue keys for the target is the host's to decide, as for an approval: the owner of
/// `space@platform` must be one of its approvers (`HostSettings::approves`). The host then
/// keeps or revokes the key's record by its hash (or, to revoke, its id), and keeps the
/// assertion's `jti` until it expires.
pub fn proposer_in(
    jwt: &str,
    home: &Record,
    incoming: &Incoming,
    rules: &Rules,
    now_ms: i64,
) -> Result<proposer::Verified, Problems> {
    if !rules.across_platforms {
        return Err(off());
    }
    if !home.is_home() {
        return Err(one(
            fed::PLATFORM,
            format!(
                "{} is not the home space: only its record says which platforms are trusted",
                home.id
            ),
        ));
    }
    let expect = proposer::Expect {
        audience: incoming.audience.clone(),
        trusted: trusted(home),
        seen: incoming.seen.clone(),
    };
    proposer::check(jwt, &expect, now_ms)
}
