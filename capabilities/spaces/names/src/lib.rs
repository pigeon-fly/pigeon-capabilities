//! `spaces.names`: lending a first-level subdomain of a space's zone to another space (design.md,
//! "Names: lending a subdomain to another space").
//!
//! - [`words`]: the two word lists and the refused compounds; a name is `first-second`
//!   (`rough-pear`), `first-first-second` once a zone is close to full (open question 20).
//! - [`generate()`](generate::generate): a new name from [`Env`]'s entropy, never from a space's
//!   id, so nothing about the borrower can be read from it; one seed, one name; tried again on
//!   a clash with what is [`Taken`]: reserved labels, labels the lender uses, names lent, and
//!   names given back in the last [`REUSE_DAYS`] days ([`Ledger`]).
//! - [`lease`]: a lease is one subject (`<lender>:spaces.names:lease`) with the borrower as its
//!   `peer`, approved by both spaces' owners; [`lease::grant`] writes both records' rows.
//!   The lender `end`s it and the borrower `release`s it with one passkey; past its `until` it
//!   expires. A lent name is never passed to another space or lent onward, and only a lease's
//!   two parties are ever told of it.
//! - [`plan`]: the lender's wildcard DNS record, route and lease table; the borrower's
//!   borrowed zones and their limits; and what the lender's Worker forwards (open question 19).
//! - [`lend`]: the lending protocol, v1: the lease table the lender's Worker reads, its answers,
//!   requests signed for the borrower's origin and the borrower's check of them, mail handed
//!   over.
//! - [`delegation`]: a registry's delegation of a label to a zone lender, signed with its
//!   lending key and served through the shared read `spaces.names.delegations`; a zone
//!   lender's row is served only while one covers it.
#![forbid(unsafe_code)]

pub mod delegation;
pub mod generate;
pub mod lease;
pub mod ledger;
pub mod lend;
pub mod plan;
pub mod reserved;
pub mod stand_in;
pub mod words;

use pigeon_kit::declare::{Approvers, Effect, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool, write};
use pigeon_spaces::Record;
use serde::Deserialize;
use serde_json::{Value, json};

pub use delegation::{Delegation, Statements, check_delegated, statements_for};
pub use generate::{Taken, Why, check, generate};
pub use lease::{
    CreateChange, Created, Ending, Lease, LeaseChange, NewSpace, Offer, Pair, Proposed,
    check_change, create, expired, finish, grant, leases_for, lookup, propose, propose_end,
    register_pair,
};
pub use ledger::{Aside, Ledger, REUSE_DAYS};
pub use plan::{
    BorrowerPlan, Forwarding, LeaseTable, LenderPlan, Limits, MailForwarding, MailMirror, MailName,
    borrower_plan, check_borrower, lender_plan, mail_domain,
};
pub use words::Words;

/// The component's name.
pub const NAME: &str = "spaces.names";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// Not one lowercase DNS label.
    pub const LABEL: Code = Code::new("spaces.names.label");
    /// A reserved label.
    pub const RESERVED: Code = Code::new("spaces.names.reserved");
    /// A label the lending space already uses.
    pub const USED: Code = Code::new("spaces.names.used");
    /// A name lent already.
    pub const LEASED: Code = Code::new("spaces.names.leased");
    /// A name given back, kept aside for 180 days.
    pub const ASIDE: Code = Code::new("spaces.names.aside");
    /// No free name was found.
    pub const FULL: Code = Code::new("spaces.names.full");
    /// The word lists are not well formed.
    pub const WORDS: Code = Code::new("spaces.names.words");
    /// The zone is not one the lender owns.
    pub const ZONE: Code = Code::new("spaces.names.zone");
    /// The borrower is the lender, or no space of this platform.
    pub const PEER: Code = Code::new("spaces.names.peer");
    /// What the name is for is missing, unknown or not lent yet.
    pub const USE: Code = Code::new("spaces.names.use");
    /// The lease's end day is not after today, or it has passed.
    pub const UNTIL: Code = Code::new("spaces.names.until");
    /// No lease that is the asker's to see: the answer for a name never given too.
    pub const UNKNOWN: Code = Code::new("spaces.names.unknown");
    /// The other party's ending: the lender ends, the borrower releases.
    pub const PARTY: Code = Code::new("spaces.names.party");
    /// A lent name moved to another space.
    pub const TRANSFER: Code = Code::new("spaces.names.transfer");
    /// A borrowed name lent onward.
    pub const ONWARD: Code = Code::new("spaces.names.onward");
    /// A lease only one record holds.
    pub const HALF: Code = Code::new("spaces.names.half");
    /// A borrowed name used beyond its lease's limits.
    pub const LIMIT: Code = Code::new("spaces.names.limit");
    /// Mail on a lent name: a zone with no room for another mail domain (30, its apex
    /// included).
    pub const MAIL: Code = Code::new("spaces.names.mail");
    /// A label taken in the registry, though free in the zone.
    pub const REGISTERED: Code = Code::new("spaces.names.registered");
    /// A zone lender's row with no delegation in force: none signed, withdrawn, or for
    /// another lender or zone.
    pub const DELEGATION_MISSING: Code = Code::new("spaces.names.delegation.missing");
    /// A zone lender's row lent to another space than the registry registers the label to.
    pub const DELEGATION_TO: Code = Code::new("spaces.names.delegation.to");
    /// A zone lender's row lent for more than its delegation.
    pub const DELEGATION_FOR: Code = Code::new("spaces.names.delegation.for");
    /// A delegation not signed by the registry's key, or a key that does not read.
    pub const DELEGATION_SIGNATURE: Code = Code::new("spaces.names.delegation.signature");

    /// Every code, with what it means.
    pub const ALL: &[(Code, &str)] = &[
        (LABEL, "Not one lowercase DNS label."),
        (RESERVED, "A reserved label."),
        (USED, "A label the lending space uses."),
        (LEASED, "A name lent already."),
        (ASIDE, "A name given back, kept aside for 180 days."),
        (FULL, "No free name was found."),
        (WORDS, "The word lists are not well formed."),
        (ZONE, "Not a zone the lender owns."),
        (PEER, "The borrower is the lender, or no space here."),
        (USE, "What the name is for is missing or not lent yet."),
        (UNTIL, "The end day is not after today, or has passed."),
        (UNKNOWN, "No lease that is yours to see."),
        (PARTY, "The lender ends a lease; the borrower releases it."),
        (TRANSFER, "A lent name never moves to another space."),
        (ONWARD, "A borrowed name is never lent onward."),
        (HALF, "A lease only one record holds."),
        (LIMIT, "A borrowed name used beyond its lease."),
        (
            MAIL,
            "A zone holds at most 30 mail domains, its apex included.",
        ),
        (REGISTERED, "A label taken in the registry."),
        (
            DELEGATION_MISSING,
            "No delegation from the registry covers the row.",
        ),
        (
            DELEGATION_TO,
            "The registry registers the label to another space.",
        ),
        (DELEGATION_FOR, "Lent for more than the registry delegates."),
        (DELEGATION_SIGNATURE, "Not signed by the registry's key."),
    ];
}

fn object() -> Value {
    json!({"type": "object"})
}

/// What `spaces.names` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    let records = json!({"type": "array", "items": object()});
    let mut d = Declaration::new(
        NAME,
        "Lent subdomains: generated names, two-party leases, reserved labels",
        pigeon_kit::version!(),
    )
    .tool(
        tool("generate")
            .read()
            .describe("A new name in one of the lender's zones, free on today's date.")
            .input(json!({"type": "object", "required": ["lender"], "properties": {
                "lender": object(), "zone": {"type": "string"}, "ledger": object(),
                "reserved": {"type": "array", "items": {"type": "string"}},
                "registry": {"type": "array", "items": {"type": "string"}}
            }})),
    )
    .tool(
        tool("check")
            .read()
            .describe("Whether a label may be lent in one of the lender's zones, and if not why.")
            .input(json!({"type": "object", "required": ["name", "lender"], "properties": {
                "name": {"type": "string"}, "lender": object(), "zone": {"type": "string"},
                "ledger": object(), "reserved": {"type": "array", "items": {"type": "string"}},
                "registry": {"type": "array", "items": {"type": "string"}}
            }})),
    )
    .tool(
        tool("lookup")
            .read()
            .describe("A lease, to its lender or borrower only.")
            .input(json!({"type": "object", "required": ["asker", "host", "records"], "properties": {
                "asker": {"type": "string"}, "host": {"type": "string"}, "records": records
            }})),
    )
    .tool(
        tool("leases")
            .read()
            .describe("The leases a space lends or borrows; never anyone else's.")
            .input(json!({"type": "object", "required": ["asker", "records"], "properties": {
                "asker": {"type": "string"}, "records": records
            }})),
    )
    .tool(
        tool("lender_plan")
            .read()
            .describe("The lender's wildcard DNS record and route per zone, and its lease table.")
            .input(json!({"type": "object", "required": ["lender", "borrowers"], "properties": {
                "lender": object(), "borrowers": records,
                "cookies": {"type": "array", "items": {"type": "string"}}
            }})),
    )
    .tool(
        tool("borrower_plan")
            .read()
            .describe("The borrower's borrowed zones and their limits, checked against its record.")
            .input(json!({"type": "object", "required": ["borrower", "lenders"], "properties": {
                "borrower": object(), "lenders": records
            }})),
    )
    .tool(
        tool("forward")
            .read()
            .describe("What the lender's Worker does with a request for a lent name.")
            .input(json!({"type": "object", "required": ["table", "host", "method", "path"], "properties": {
                "table": object(), "host": {"type": "string"}, "method": {"type": "string"},
                "path": {"type": "string"}, "cookie": {"type": "string"}
            }})),
    )
    .tool(
        tool("forward_mail")
            .read()
            .describe("What the lender's Worker does with mail for an address of a lent name.")
            .input(json!({"type": "object", "required": ["table", "recipient"], "properties": {
                "table": object(), "recipient": {"type": "string"}
            }})),
    )
    .tool(
        tool("delegations")
            .read()
            .shareable()
            .describe("The delegations a registry's record promises: per registration's `delegate` row, the label, the space it is registered to, the zone lender, its zone and what for. The registry's Worker signs them with its lending key; a zone lender reads only its own.")
            .input(json!({"type": "object", "required": ["registry"], "properties": {
                "registry": object(), "lender": {"type": "string"}
            }})),
    )
    .tool(
        tool("check_change")
            .read()
            .describe("Whether a record change moves a lent name or lends a borrowed one onward.")
            .input(json!({"type": "object", "required": ["next"], "properties": {
                "current": object(), "next": object()
            }})),
    )
    .placement(Placement::Inline);
    for (name, summary, effects, approvers) in [
        (
            "lease",
            "Lend a new name to another space: both owners approve",
            &[Effect::Create, Effect::Expose][..],
            Approvers::BothSpaces,
        ),
        (
            "create",
            "Create a space named by a new lent name, with its lease",
            &[Effect::Create, Effect::Expose][..],
            Approvers::Person,
        ),
        (
            "end",
            "End a lease of a name this space lends",
            &[Effect::Revoke][..],
            Approvers::Person,
        ),
        (
            "release",
            "Give back a name this space borrows",
            &[Effect::Revoke][..],
            Approvers::Person,
        ),
    ] {
        d = d.tool(tool(name).write().describe(summary)).write(
            write(name)
                .summary(summary)
                .effects(effects)
                .approvers(approvers),
        );
    }
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `spaces.names` as a pure capability.
pub struct Names;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZoneArgs {
    #[serde(default)]
    name: Option<String>,
    lender: Record,
    #[serde(default)]
    zone: Option<String>,
    #[serde(default)]
    ledger: Ledger,
    #[serde(default)]
    reserved: Vec<String>,
    /// The registry's taken labels, for a zone lender under one.
    #[serde(default)]
    registry: Vec<String>,
}

impl ZoneArgs {
    fn taken(&self, env: &Env) -> Result<Taken, Problems> {
        let zone = self
            .zone
            .clone()
            .or_else(|| self.lender.primary_zone().map(str::to_owned))
            .filter(|z| self.lender.zones.iter().any(|x| &x.name == z))
            .ok_or_else(|| {
                Problems::one(
                    pigeon_kit::Problem::error(
                        codes::ZONE,
                        "the zone is not one of the lender's own",
                    )
                    .at_path("zone"),
                )
            })?;
        Ok(Taken::of(
            &zone,
            &self.lender,
            &self.ledger,
            &self.reserved,
            env.day_utc(),
        )
        .with_registry(&self.registry))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskArgs {
    asker: String,
    #[serde(default)]
    host: Option<String>,
    records: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LenderArgs {
    lender: Record,
    borrowers: Vec<Record>,
    #[serde(default)]
    cookies: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BorrowerArgs {
    borrower: Record,
    lenders: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardArgs {
    table: LeaseTable,
    host: String,
    method: String,
    path: String,
    /// The request's `Cookie` header: a gate session cookie in it lets a `gate` lease forward.
    #[serde(default)]
    cookie: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardMailArgs {
    table: LeaseTable,
    recipient: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    lender: Record,
    space: NewSpace,
    #[serde(default)]
    ledger: Ledger,
    #[serde(default)]
    reserved: Vec<String>,
    /// The ids of the platform's spaces: a new name is none of them.
    #[serde(default)]
    spaces: Vec<String>,
    #[serde(default)]
    zone: Option<String>,
    #[serde(rename = "for")]
    uses: Vec<pigeon_web_routes::Use>,
    #[serde(default)]
    until: Option<pigeon_kit::Day>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegationsArgs {
    registry: Record,
    #[serde(default)]
    lender: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeArgs {
    #[serde(default)]
    current: Option<Record>,
    next: Record,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaseArgs {
    lender: Record,
    borrower: Record,
    #[serde(default)]
    ledger: Ledger,
    #[serde(default)]
    reserved: Vec<String>,
    #[serde(default)]
    zone: Option<String>,
    #[serde(rename = "for")]
    uses: Vec<pigeon_web_routes::Use>,
    #[serde(default)]
    until: Option<pigeon_kit::Day>,
    #[serde(default)]
    replaces: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndArgs {
    asker: String,
    host: String,
    lender: Record,
    borrower: Record,
}

impl Pure for Names {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        let today = env.day_utc();
        match name {
            "generate" => {
                let a: ZoneArgs = args(input)?;
                let taken = a.taken(env)?;
                let name = generate(env, &taken, &Words::builtin())?;
                output(&json!({"name": name, "host": format!("{name}.{}", taken.zone)}))
            }
            "check" => {
                let a: ZoneArgs = args(input)?;
                let taken = a.taken(env)?;
                let label = a.name.clone().unwrap_or_default();
                check(&label, &taken)?;
                output(&json!({"ok": true, "host": format!("{label}.{}", taken.zone)}))
            }
            "lookup" => {
                let a: AskArgs = args(input)?;
                let host = a.host.unwrap_or_default();
                let lease = lookup(&a.asker, &host, &a.records, today)?;
                output(&json!({"lease": lease}))
            }
            "leases" => {
                let a: AskArgs = args(input)?;
                output(&json!({"leases": leases_for(&a.asker, &a.records)}))
            }
            "lender_plan" => {
                let a: LenderArgs = args(input)?;
                output(&lender_plan(&a.lender, &a.borrowers, &a.cookies, today)?)
            }
            "borrower_plan" => {
                let a: BorrowerArgs = args(input)?;
                let plan = borrower_plan(&a.borrower, &a.lenders, today);
                check_borrower(&a.borrower, &plan.limits).check()?;
                output(&plan)
            }
            "forward" => {
                let a: ForwardArgs = args(input)?;
                let session = pigeon_web_routes::gate::has_session(&a.cookie);
                output(
                    &a.table
                        .forward(&a.host, &a.method, &a.path, session, env.now_ms),
                )
            }
            "forward_mail" => {
                let a: ForwardMailArgs = args(input)?;
                output(&a.table.forward_mail(&a.recipient, env.now_ms))
            }
            "create" => {
                let a: CreateArgs = args(input)?;
                let offer = Offer {
                    zone: a.zone,
                    uses: a.uses,
                    until: a.until,
                    replaces: None,
                };
                output(&create(
                    env,
                    &a.lender,
                    &a.space,
                    &a.ledger,
                    &offer,
                    &a.reserved,
                    &a.spaces,
                    &Words::builtin(),
                )?)
            }
            "delegations" => {
                let a: DelegationsArgs = args(input)?;
                let iat = u64::try_from(env.now_ms).unwrap_or(0);
                let delegations: Vec<Delegation> = statements_for(&a.registry, iat)
                    .into_iter()
                    .filter(|d| {
                        a.lender
                            .as_deref()
                            .is_none_or(|l| d.lender.eq_ignore_ascii_case(l))
                    })
                    .collect();
                output(&json!({"delegations": delegations}))
            }
            "check_change" => {
                let a: ChangeArgs = args(input)?;
                check_change(a.current.as_ref(), &a.next).into_result(json!({"ok": true}))
            }
            "lease" => {
                let a: LeaseArgs = args(input)?;
                let offer = Offer {
                    zone: a.zone,
                    uses: a.uses,
                    until: a.until,
                    replaces: a.replaces,
                };
                let p = propose(
                    env,
                    &a.lender,
                    &a.borrower,
                    &a.ledger,
                    &offer,
                    &a.reserved,
                    &Words::builtin(),
                )?;
                output(&p)
            }
            "end" | "release" => {
                let a: EndArgs = args(input)?;
                let ending = if name == "end" {
                    Ending::End
                } else {
                    Ending::Release
                };
                let subject = propose_end(ending, &a.asker, &a.host, &a.lender, &a.borrower)?;
                output(&json!({"subject": subject}))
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

    #[test]
    fn the_delegations_are_a_shared_read() {
        let d = super::declaration();
        let t = d.find_tool("delegations").expect("declared");
        assert!(t.shareable && t.access == pigeon_kit::declare::Access::Read);
    }
}
