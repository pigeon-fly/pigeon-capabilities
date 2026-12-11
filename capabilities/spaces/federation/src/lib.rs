//! Calls across spaces: who may reach which tool.
//!
//! Every call is addressed to a space ([`Address`]), and every crossing between spaces is a grant.
//! This crate is the decision, with the I/O taken out: the host reads both records and the person's
//! memberships on every call, asks [`permitted`] (or [`reach`] for the list a connection shows),
//! dispatches in the destination's own scope, and logs the [`Permit`] it got. Nothing here holds a
//! credential, and arguments are never part of a decision or its record.
//!
//! A call across spaces needs all of these, as today:
//!
//! - the tool is declared `read` and `shareable` (writes are never shared);
//! - the same person, with a role of `viewer` or above held exactly (a platform admin's implied
//!   `owner` does not count) in both spaces;
//! - the destination's `[[share]]` names the source, the person, the app (or `*`, every app the
//!   person registered) and the tool;
//! - the source's `[[accept]]` names the destination, the person and the app, and the tool when
//!   it lists tools;
//! - the direction [`Rules`] allow: by default home to linked only.
//!
//! A local call (the destination is the source) needs the person's role for the tool's access
//! in that space, as every call does.
//!
//! Calls across platforms are [`platform`]'s: built pure, and off unless
//! [`Rules::across_platforms`] is set (open question 10: it stays off until the stand-up).
#![forbid(unsafe_code)]

pub mod platform;

pub use platform::{
    Incoming, Outbound, approval_in, approval_out, exchange, permitted_in, permitted_out,
    proposer_in, proposer_out,
};

use std::collections::{BTreeMap, BTreeSet};

use pigeon_identity_membership::{Access, Role, refusal};
use pigeon_kit::address::{SpaceRef, ToolRef};
use pigeon_kit::codes::federation as fed;
use pigeon_kit::declare::{Access as ToolAccess, ToolSpec, tool};
use pigeon_kit::env::Env;
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::{Address, Declaration, Problem, Problems};
use pigeon_spaces::record::ALL_APPS;
use pigeon_spaces::{Accept, Record, Share};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "spaces.federation";

/// The registry's delegations (`spaces.names`' `delegations`, declared `read` and
/// `shareable`): a registry's `[[share]]` names it for each zone lender, and the zone lender's
/// `[[accept]]` reads it (plan.md L).
pub const DELEGATIONS: &str = "spaces.names.delegations";

/// The shared reads federation knows outside the console's own (`web.console`'s
/// `proposals`, `account` and the rest, which its host lists): a host answers a call for one
/// of these with the capability that declares it.
pub const SHARED_READS: &[&str] = &[DELEGATIONS];

/// The shared read `full_name` (`capability.tool`) names among [`SHARED_READS`], if it is one.
pub fn shared_read(full_name: &str) -> Option<&'static str> {
    SHARED_READS.iter().copied().find(|t| *t == full_name)
}

/// Who is calling: the person, and the app (OAuth client) they call through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    /// The person's id.
    pub person: String,
    /// The app's id.
    pub app: String,
    /// Whether the person registered the app: an `app = "*"` grant covers only such apps.
    #[serde(default)]
    pub registered: bool,
}

impl Caller {
    /// A person calling through `app`.
    pub fn new(person: impl Into<String>, app: impl Into<String>, registered: bool) -> Self {
        Caller {
            person: person.into(),
            app: app.into(),
            registered,
        }
    }
}

/// Which way calls may cross when both sides grant (open question 9, docs/design.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// From the home space to a linked space only: the default.
    #[default]
    HomeToLinked,
    /// Between any two spaces, linked ones included.
    Any,
}

/// The rules a policy sets for calls across spaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    /// Which way calls may cross.
    pub direction: Direction,
    /// Whether calls may cross to and from other platforms the home space trusts. Off by
    /// default, and off until the stand-up decides (open question 10).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub across_platforms: bool,
}

/// How a call was allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// In the caller's own space, by their role.
    Local,
    /// Into a peer, by its `share` and the source's `accept`.
    Shared,
    /// From a space on another platform, by an exchanged token and the destination's `share`.
    Platform,
}

/// An allowed call, and what the host logs for it: source, destination, person, app, tool and
/// how. Never arguments, results or credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permit {
    /// How it was allowed.
    pub via: Via,
    /// The space the connection belongs to.
    pub source: String,
    /// The space the call runs in, and whose scope it is dispatched with.
    pub destination: String,
    /// The person.
    pub person: String,
    /// The app.
    pub app: String,
    /// `capability.tool`.
    pub tool: String,
    /// The person's role in the destination (held exactly, for a shared call).
    pub role: Role,
}

fn one(code: pigeon_kit::Code, message: String) -> Problems {
    Problems::one(Problem::error(code, message))
}

/// Whether `caller`, connected to `source`, may call `call` in `destination`.
///
/// `tool` is the destination's declaration of the tool the address names; `access` the
/// person's memberships as they are now. Refusals use the `federation.*` codes; a local call
/// refused for its role uses `identity.membership.*`.
pub fn permitted(
    call: &Address,
    caller: &Caller,
    source: &Record,
    destination: &Record,
    access: &Access,
    tool: &ToolSpec,
    rules: &Rules,
) -> Result<Permit, Problems> {
    let name = format!("{}.{}", call.capability, call.tool);
    if let Some(platform) = &call.space.platform {
        if !rules.across_platforms {
            return Err(platform::off());
        }
        return Err(Problems::one(
            Problem::error(
                fed::PLATFORM,
                format!("a call to a space on {platform} is decided by `permitted_out`, and there by the exchange"),
            )
            .with("why", "elsewhere"),
        ));
    }
    for id in [&destination.id, &source.id] {
        if !access.knows(id) {
            return Err(one(
                fed::UNKNOWN_SPACE,
                format!("there is no space `{id}` here"),
            ));
        }
    }
    if call.space.id != destination.id {
        return Err(one(
            fed::UNKNOWN_SPACE,
            format!(
                "the call is addressed to `{}`, but the record read is `{}`'s",
                call.space.id, destination.id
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
    if caller.person != access.person {
        return Err(one(
            fed::NOT_MEMBER,
            format!("the memberships read are not {}'s", caller.person),
        ));
    }
    let permit = |via, role| Permit {
        via,
        source: source.id.clone(),
        destination: destination.id.clone(),
        person: caller.person.clone(),
        app: caller.app.clone(),
        tool: name.clone(),
        role,
    };

    if source.id == destination.id {
        let need = Role::needed_for(tool.access);
        return match access.role(&source.id) {
            Some(have) if have >= need => Ok(permit(Via::Local, have)),
            have => Err(Problems::one(refusal(&source.id, need, have))),
        };
    }

    let mut out = Problems::new();
    if tool.access != ToolAccess::Read || !tool.shareable {
        out.push(
            Problem::error(
                fed::NOT_SHAREABLE,
                format!("{name} is not declared read and shareable, so no peer may call it"),
            )
            .with("tool", name.as_str()),
        );
    }
    if rules.direction == Direction::HomeToLinked && !(source.is_home() && !destination.is_home()) {
        out.push(
            Problem::error(
                fed::NOT_GRANTED,
                format!(
                    "calls cross from the home space to a linked space only; {} to {} is refused",
                    source.id, destination.id
                ),
            )
            .with("why", "direction"),
        );
    }
    let mut role = None;
    for space in [&source.id, &destination.id] {
        match access.exact_role(space) {
            Some(r) if r >= Role::Viewer => {
                if *space == destination.id {
                    role = Some(r);
                }
            }
            _ => out.push(
                Problem::error(
                    fed::NOT_MEMBER,
                    format!(
                        "{} is not a member of {space}; an admin's role does not count across spaces",
                        caller.person
                    ),
                )
                .with("space", space.as_str()),
            ),
        }
    }
    out.extend(shared(destination, source, caller, &name));
    out.extend(accepted(source, destination, caller, &name));
    match role {
        Some(r) if out.is_empty() => Ok(permit(Via::Shared, r)),
        _ => Err(out),
    }
}

fn covers(app: &str, caller: &Caller) -> bool {
    if app == ALL_APPS {
        caller.registered
    } else {
        app == caller.app
    }
}

fn not_granted(space: &str, message: String, tool: &str) -> Problem {
    Problem::error(fed::NOT_GRANTED, message)
        .with("space", space)
        .with("tool", tool)
}

fn app_outside(space: &str, caller: &Caller) -> Problem {
    let why = if caller.registered {
        ""
    } else {
        " (`*` covers only apps the person registered)"
    };
    Problem::error(
        fed::APP,
        format!(
            "{space}'s grant to {} does not cover the app {}{why}",
            caller.person, caller.app
        ),
    )
    .with("space", space)
    .with("app", caller.app.as_str())
}

/// The destination's half, or why it is missing: a `[[share]]` row for the source, the person, the app and the tool.
fn shared(destination: &Record, source: &Record, caller: &Caller, tool: &str) -> Option<Problem> {
    let rows: Vec<&Share> = destination
        .share
        .iter()
        .filter(|s| s.peer == source.id && s.person == caller.person)
        .collect();
    if rows.is_empty() {
        return Some(not_granted(
            &destination.id,
            format!(
                "{} shares nothing with {} for {}",
                destination.id, source.id, caller.person
            ),
            tool,
        ));
    }
    let apps: Vec<&Share> = rows
        .into_iter()
        .filter(|s| covers(&s.app, caller))
        .collect();
    if apps.is_empty() {
        return Some(app_outside(&destination.id, caller));
    }
    if apps.iter().any(|s| s.tools.iter().any(|t| t == tool)) {
        None
    } else {
        Some(not_granted(
            &destination.id,
            format!(
                "{} does not share {tool} with {}",
                destination.id, source.id
            ),
            tool,
        ))
    }
}

/// The source's half, or why it is missing: an `[[accept]]` row for the destination, the person and the app, listing
/// the tool or no tools at all.
fn accepted(source: &Record, destination: &Record, caller: &Caller, tool: &str) -> Option<Problem> {
    let rows: Vec<&Accept> = source
        .accept
        .iter()
        .filter(|a| a.peer == destination.id && a.person == caller.person)
        .collect();
    if rows.is_empty() {
        return Some(not_granted(
            &source.id,
            format!(
                "{} does not accept calls into {} for {}",
                source.id, destination.id, caller.person
            ),
            tool,
        ));
    }
    let apps: Vec<&Accept> = rows
        .into_iter()
        .filter(|a| covers(&a.app, caller))
        .collect();
    if apps.is_empty() {
        return Some(app_outside(&source.id, caller));
    }
    let listed = |a: &&Accept| {
        a.tools
            .as_ref()
            .is_none_or(|ts| ts.iter().any(|t| t == tool))
    };
    if apps.iter().any(listed) {
        None
    } else {
        Some(not_granted(
            &source.id,
            format!(
                "{} does not accept {tool} from {}",
                source.id, destination.id
            ),
            tool,
        ))
    }
}

/// A tool a space runs, as its capability declares it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offered {
    /// The capability's component name.
    pub capability: String,
    /// The tool's declaration.
    pub tool: ToolSpec,
}

/// The tools each space runs, by space id: what `spaces.catalogue` resolved for each.
pub type Offers = BTreeMap<String, Vec<Offered>>;

/// One space a connection reaches, and the tools it may call there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reached {
    /// The space's id.
    pub space: String,
    /// How the connection reaches it.
    pub via: Via,
    /// The person's role there.
    pub role: Role,
    /// `capability.tool`, sorted.
    pub tools: Vec<String>,
}

impl Reached {
    /// The tools as addresses in this space.
    pub fn addresses(&self) -> Vec<Address> {
        self.tools
            .iter()
            .filter_map(|t| ToolRef::parse(t).ok())
            .map(|t| t.in_space(SpaceRef::local(self.space.clone())))
            .collect()
    }
}

/// Every space and tool a connection may call: its own space first, then each peer by id. A
/// space with no tool the caller may call is left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// The connection's space.
    pub source: String,
    /// What it reaches.
    pub spaces: Vec<Reached>,
}

impl Reach {
    /// The space `id`, when reached.
    pub fn space(&self, id: &str) -> Option<&Reached> {
        self.spaces.iter().find(|s| s.space == id)
    }

    /// Whether `call` is in the list. A host still asks [`permitted`] on the call itself, with
    /// the records read again: a list a client holds may be old.
    pub fn lists(&self, call: &Address) -> bool {
        let name = format!("{}.{}", call.capability, call.tool);
        call.space.is_local()
            && self
                .space(&call.space.id)
                .is_some_and(|s| s.tools.contains(&name))
    }
}

/// What `caller`, connected to `source`, reaches: [`permitted`] over every tool each space
/// offers. `peers` are the other spaces' records; a space named twice counts once.
pub fn reach(
    caller: &Caller,
    source: &Record,
    peers: &[Record],
    access: &Access,
    offers: &Offers,
    rules: &Rules,
) -> Reach {
    let mut others: Vec<&Record> = peers.iter().filter(|p| p.id != source.id).collect();
    others.sort_by(|a, b| a.id.cmp(&b.id));
    others.dedup_by(|a, b| a.id == b.id);
    let mut spaces = Vec::new();
    for destination in std::iter::once(source).chain(others) {
        let mut tools = BTreeSet::new();
        let mut found = None;
        for o in offers.get(&destination.id).into_iter().flatten() {
            let call = Address::new(
                destination.id.clone(),
                o.capability.clone(),
                o.tool.name.clone(),
            );
            if let Ok(p) = permitted(&call, caller, source, destination, access, &o.tool, rules) {
                found = Some((p.via, p.role));
                tools.insert(p.tool);
            }
        }
        if let Some((via, role)) = found {
            spaces.push(Reached {
                space: destination.id.clone(),
                via,
                role,
                tools: tools.into_iter().collect(),
            });
        }
    }
    Reach {
        source: source.id.clone(),
        spaces,
    }
}

/// What `spaces.federation` is: its tools, writes, options and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        NAME,
        "Calls across spaces: who may reach which tool",
        pigeon_kit::version!(),
    )
    .tool(
        tool("permitted")
            .read()
            .describe("Whether a caller connected to one space may call an addressed tool")
            .input(json!({
                "type": "object",
                "required": ["call", "caller", "source", "destination", "access", "tool"],
                "properties": {
                    "call": {"type": "string"},
                    "caller": {"type": "object"},
                    "source": {"type": "object"},
                    "destination": {"type": "object"},
                    "access": {"type": "object"},
                    "tool": {"type": "object"},
                    "rules": {"type": "object"}
                }
            })),
    )
    .tool(
        tool("permitted_out")
            .read()
            .describe("Whether a caller here may call a space on another platform the home space trusts, and what the host signs for it")
            .input(json!({
                "type": "object",
                "required": ["call", "caller", "source", "home", "access"],
                "properties": {
                    "call": {"type": "string"},
                    "caller": {"type": "object"},
                    "source": {"type": "object"},
                    "home": {"type": "object"},
                    "access": {"type": "object"},
                    "rules": {"type": "object"},
                    "issuer": {"type": "string"}
                }
            })),
    )
    .tool(
        tool("exchange")
            .read()
            .describe("Checks another platform's token exchange for a call into a space here: the assertion, then the grant")
            .input(json!({
                "type": "object",
                "required": ["form", "home", "destination", "incoming"],
                "properties": {
                    "form": {"type": "string"},
                    "home": {"type": "object"},
                    "destination": {"type": "object"},
                    "incoming": {"type": "object"},
                    "rules": {"type": "object"}
                }
            })),
    )
    .tool(
        tool("permitted_in")
            .read()
            .describe("Whether a call carrying another platform's exchanged token may run here, decided again on every call")
            .input(json!({
                "type": "object",
                "required": ["call", "token", "home", "destination", "tool"],
                "properties": {
                    "call": {"type": "string"},
                    "token": {"type": "object"},
                    "home": {"type": "object"},
                    "destination": {"type": "object"},
                    "tool": {"type": "object"},
                    "rules": {"type": "object"}
                }
            })),
    )
    .tool(
        tool("reach")
            .read()
            .describe("Every space and tool a connection may call")
            .input(json!({
                "type": "object",
                "required": ["caller", "source", "access", "offers"],
                "properties": {
                    "caller": {"type": "object"},
                    "source": {"type": "object"},
                    "peers": {"type": "array"},
                    "access": {"type": "object"},
                    "offers": {"type": "object"},
                    "rules": {"type": "object"}
                }
            })),
    )
}

/// `spaces.federation` as a pure capability.
pub struct Federation;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PermittedArgs {
    #[serde(with = "pigeon_kit::address::as_text")]
    call: Address,
    caller: Caller,
    source: Record,
    destination: Record,
    access: Access,
    tool: ToolSpec,
    #[serde(default)]
    rules: Rules,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutArgs {
    #[serde(with = "pigeon_kit::address::as_text")]
    call: Address,
    caller: Caller,
    source: Record,
    home: Record,
    access: Access,
    #[serde(default)]
    rules: Rules,
    /// This platform's issuer: given, the answer carries the claims to sign.
    #[serde(default)]
    issuer: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExchangeArgs {
    form: String,
    home: Record,
    destination: Record,
    incoming: Incoming,
    #[serde(default)]
    rules: Rules,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InArgs {
    #[serde(with = "pigeon_kit::address::as_text")]
    call: Address,
    token: pigeon_identity_oauth::exchange::Exchanged,
    home: Record,
    destination: Record,
    tool: ToolSpec,
    #[serde(default)]
    rules: Rules,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReachArgs {
    caller: Caller,
    source: Record,
    #[serde(default)]
    peers: Vec<Record>,
    access: Access,
    offers: Offers,
    #[serde(default)]
    rules: Rules,
}

impl Pure for Federation {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "permitted_out" => {
                let a: OutArgs = args(input)?;
                let out =
                    permitted_out(&a.call, &a.caller, &a.source, &a.home, &a.access, &a.rules)?;
                let claims = a.issuer.as_deref().map(|i| out.claims(env, i));
                output(&json!({ "outbound": out, "claims": claims }))
            }
            "exchange" => {
                let a: ExchangeArgs = args(input)?;
                let form = pigeon_identity_oauth::urls::parse_query(&a.form);
                let pigeon_identity_oauth::Grant::TokenExchange(request) =
                    pigeon_identity_oauth::grant(&form)?
                else {
                    return Err(one(
                        pigeon_identity_oauth::codes::UNSUPPORTED_GRANT_TYPE,
                        "only a token exchange is checked here".into(),
                    ));
                };
                let v = exchange(
                    &request,
                    &a.home,
                    &a.destination,
                    &a.incoming,
                    &a.rules,
                    env.now_ms,
                )?;
                let (keep, answer) = pigeon_identity_oauth::exchange::issue(env, &v);
                output(&json!({
                    "keep": keep,
                    "seen": { "jti": v.jti, "until_ms": v.jti_until_ms },
                    "answer": answer,
                }))
            }
            "permitted_in" => {
                let a: InArgs = args(input)?;
                output(&permitted_in(
                    &a.call,
                    &a.token,
                    &a.home,
                    &a.destination,
                    &a.tool,
                    &a.rules,
                    env.now_ms,
                )?)
            }
            "permitted" => {
                let a: PermittedArgs = args(input)?;
                output(&permitted(
                    &a.call,
                    &a.caller,
                    &a.source,
                    &a.destination,
                    &a.access,
                    &a.tool,
                    &a.rules,
                )?)
            }
            "reach" => {
                let a: ReachArgs = args(input)?;
                output(&reach(
                    &a.caller, &a.source, &a.peers, &a.access, &a.offers, &a.rules,
                ))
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
