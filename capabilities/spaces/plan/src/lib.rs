//! Set a space up and keep it in step (design.md, "A space's life: `plan`, `retire`, `tenancy`").
//! The host observes the account, this crate decides the steps, the host applies them once
//! approved.
//!
//! - [`plan::plan`]: from the record, its resolved catalogue and the account, the ordered steps
//!   (its Worker with the route table, lease table and console bundle; buckets; custom domains;
//!   a lending zone's wildcard; the console's OAuth client and relying party), each `ok`, a
//!   change, a conflict never touched, or blocked.
//! - [`propose::subjects`]: the plan as subjects of the `computed` write `apply`: what only
//!   makes or updates apart from what removes, so the first may be delegated and the second
//!   stays with the person.
//! - [`check`]: the problems of a record edit before it is proposed: a lent name moved or lent
//!   onward, a borrowed name used beyond its lease, a route table or console mount that does not
//!   hold.
//! - [`host::make`]: a host of one space's plan: the space's steps with its mail bucket, its
//!   site's publish, a new Worker version when its code changed, a lender's lease table and
//!   lending key, cut to a stage, with its digest and the approval it would be asked as.
//! - [`account`]: what the host reads ([`Account`]), what pigeon made ([`Ledger`]), and the
//!   observation keys each step's basis names.
#![forbid(unsafe_code)]

pub mod account;
pub mod artifacts;
pub mod host;
pub mod mail;
pub mod plan;
pub mod propose;
pub mod step;

use pigeon_kit::declare::{Effect, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool, write};
use pigeon_spaces::Record;
use pigeon_spaces_catalogue::Resolved;
use serde::Deserialize;
use serde_json::{Value, json};

pub use account::{Account, Adoptable, Ledger};
pub use mail::Mail;
pub use plan::{Inputs, Plan, Tables, plan, table};
pub use propose::{APPLY, Change, Planned, subjects};
pub use step::{Held, Step};

/// The component's name.
pub const NAME: &str = "spaces.plan";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// A step stops the plan: a conflict, or something the person must do first.
    pub const STOPPED: Code = Code::new("spaces.plan.stopped");
    /// The home space's plan needs the platform's own names.
    pub const HOME: Code = Code::new("spaces.plan.home");
    /// The record's rows do not make a route table.
    pub const TABLE: Code = Code::new("spaces.plan.table");
    /// `email.receive`'s options do not hold.
    pub const MAIL: Code = Code::new("spaces.plan.mail");
    /// A host's plan cannot be made: a site with no build, a record that lends with no Worker.
    pub const HOST: Code = Code::new("spaces.plan.host");
    /// A host's plan may not run: not the approved one, stopped, or its bytes not what was
    /// staged.
    pub const RUN: Code = Code::new("spaces.plan.run");

    /// Every code, with what it means.
    pub const ALL: &[(Code, &str)] = &[
        (STOPPED, "A step stops the plan."),
        (
            HOME,
            "The home space's plan needs the platform's own names.",
        ),
        (TABLE, "The record's rows do not make a route table."),
        (MAIL, "The record's mail options do not hold."),
        (HOST, "A host's plan cannot be made from what it was given."),
        (
            RUN,
            "A host's plan may not run: not the approved one, stopped, or its bytes not as staged.",
        ),
    ];
}

/// The problems of `next` in place of `current` that a plan would refuse, found before it is
/// proposed: mail options that do not hold (`spaces.plan.mail`), a lent name moved to another space or lent onward (`spaces.names`), a borrowed
/// name used beyond its lease, and a route table or console mount that does not hold
/// (`web.routes`, `web.console`). `peers` are the records of the spaces it lends to or borrows
/// from.
pub fn check(
    current: Option<&Record>,
    next: &Record,
    peers: &[Record],
    resolved: Option<&Resolved>,
    today: pigeon_kit::Day,
) -> Problems {
    let mut out = pigeon_spaces_names::check_change(current, next);
    let borrowed = pigeon_spaces_names::borrower_plan(next, peers, today);
    out.extend(pigeon_spaces_names::check_borrower(next, &borrowed.limits));
    match table(next, &borrowed.zones, resolved) {
        Ok(t) => {
            if let Err(p) = pigeon_web_console::place(&t, &Default::default()) {
                out.extend(p);
            }
        }
        Err(p) => out.extend(p),
    }
    match mail::wanted(next, resolved, &borrowed.limits) {
        Ok(m) => out.extend(mail::notes(next, &m)),
        Err(p) => out.extend(p),
    }
    out
}

/// What `spaces.plan` is: its tools, its `apply` write and its problems.
pub fn declaration() -> Declaration {
    let obj = json!({"type": "object"});
    let inputs = json!({"type": "object", "required": ["record", "resolved"], "properties": {
        "record": obj, "resolved": obj, "peers": {"type": "array"}, "account": obj,
        "ledger": obj, "adopt": obj, "rules": obj, "scripted": {"type": "array"},
        "lender_cookies": {"type": "array"}
    }});
    let mut d = Declaration::new(
        NAME,
        "Set a space up and keep it in step: its host steps from its record, diffed against its account",
        pigeon_kit::version!(),
    )
    .depends("spaces", "^0.1")
    .depends("spaces.catalogue", "^0.1")
    .depends("spaces.names", "^0.1")
    .depends("web.routes", "^0.1")
    .depends("web.console", "^0.1")
    .depends("web", "^0.3")
    .tool(
        tool("plan")
            .read()
            .describe("The steps that set a space up and keep it in step, diffed against what its account holds.")
            .input(inputs.clone()),
    )
    .tool(
        tool("table")
            .read()
            .describe("A space's route table from its record: own zones, borrowed names, routes, private paths, lends, the console.")
            .input(json!({"type": "object", "required": ["record"], "properties": {
                "record": obj, "peers": {"type": "array"}, "resolved": obj
            }})),
    )
    .tool(
        tool("check")
            .read()
            .describe("The problems a plan would refuse in a record edit: names moved or lent onward, borrowed names beyond their lease, routes, the console.")
            .input(json!({"type": "object", "required": ["next"], "properties": {
                "current": obj, "next": obj, "peers": {"type": "array"}, "resolved": obj
            }})),
    )
    .tool(
        tool("observe")
            .read()
            .describe("What each observation key holds in an account now: the basis the executor checks again.")
            .input(json!({"type": "object", "required": ["account", "what"], "properties": {
                "account": obj, "what": {"type": "array", "items": {"type": "string"}}
            }})),
    )
    .tool(
        tool("ledger")
            .read()
            .describe("The ledger once these steps are done.")
            .input(json!({"type": "object", "required": ["steps"], "properties": {
                "ledger": obj, "steps": {"type": "array"}
            }})),
    )
    .tool(
        tool(propose::APPLY)
            .write()
            .describe("Apply a plan: the subjects that make and update apart from those that remove.")
            .input(inputs),
    )
    .write(
        write(propose::APPLY)
            .summary("Apply a space's plan in its account")
            .change(json!({"type": "object", "required": ["space", "plan", "kinds", "steps"], "properties": {
                "space": {"type": "string"}, "plan": {"type": "string"},
                "account_id": {"type": "string"},
                "kinds": {"type": "array", "items": {"type": "string"}},
                "steps": {"type": "array", "items": {"type": "object", "required": ["effects", "do"]}},
                "lines": {"type": "array", "items": {"type": "string"}}
            }}))
            .effects(&[Effect::Create, Effect::Update, Effect::Delete, Effect::Revoke])
            .computed()
            .delegable(&["space", "kinds"]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `spaces.plan` as a pure capability.
pub struct Planner;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableArgs {
    record: Record,
    #[serde(default)]
    peers: Vec<Record>,
    #[serde(default)]
    resolved: Option<Resolved>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    #[serde(default)]
    current: Option<Record>,
    next: Record,
    #[serde(default)]
    peers: Vec<Record>,
    #[serde(default)]
    resolved: Option<Resolved>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObserveArgs {
    account: Account,
    what: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerArgs {
    #[serde(default)]
    ledger: Ledger,
    steps: Vec<Step>,
}

impl Pure for Planner {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        let today = env.day_utc();
        match name {
            "plan" => {
                let i: Inputs = args(input)?;
                let p = plan(&i, today)?;
                output(&json!({
                    "lines": p.lines(),
                    "stopped": p.stopped(),
                    "changes": p.changes().count(),
                    "plan": p,
                }))
            }
            "table" => {
                let a: TableArgs = args(input)?;
                let borrowed = pigeon_spaces_names::borrower_plan(&a.record, &a.peers, today);
                output(&json!({"table": table(&a.record, &borrowed.zones, a.resolved.as_ref())?}))
            }
            "check" => {
                let a: CheckArgs = args(input)?;
                let found = check(
                    a.current.as_ref(),
                    &a.next,
                    &a.peers,
                    a.resolved.as_ref(),
                    today,
                );
                if found.has_errors() {
                    return Err(found);
                }
                output(&json!({"valid": true, "notes": found}))
            }
            "observe" => {
                let a: ObserveArgs = args(input)?;
                output(&json!({"observed": a.account.observe(a.what.iter().map(String::as_str))}))
            }
            "ledger" => {
                let a: LedgerArgs = args(input)?;
                let after = a.steps.iter().fold(a.ledger, |l, s| l.after(s));
                output(&json!({"digest": after.digest()?, "ledger": after}))
            }
            "apply" => {
                let i: Inputs = args(input)?;
                let p = plan(&i, today)?;
                let s = subjects(&p, &i.record, &i.account)?;
                output(&json!({"plan": p.digest, "unchanged": s.is_empty(), "subjects": s}))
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
