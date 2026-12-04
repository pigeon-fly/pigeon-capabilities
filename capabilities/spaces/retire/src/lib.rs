//! Retire a space (design.md, "A space's life: `plan`, `retire`, `tenancy`"; mapping.md,
//! `instances`: retire). The host observes, this crate decides, the host applies each step in
//! order and journals it.
//!
//! - [`plan::plan`]: the ordered teardown of what pigeon made, and nothing else: its leases
//!   ended and their names put aside, federation with each peer revoked, each bucket's data
//!   kept or exported before it is emptied, custom domains, routes and DNS removed, the
//!   workers.dev address turned off and the Worker deleted, the buckets emptied and deleted,
//!   the console's OAuth client and relying party forgotten, site users removed, pigeon's
//!   settings and link forgotten, and the record last. The home space is never retired, nor a
//!   space another depends on; a bucket that holds data and has no fate stops the plan.
//! - [`propose::subject`]: the plan as the one subject of `retire`: destructive, never
//!   delegable.
//! - [`journal::Journal`]: the approved run, as a machine that resumes where it stopped.
//! - [`after::after`]: the other spaces' records and the lenders' name ledgers once its peer
//!   steps are done.
#![forbid(unsafe_code)]

pub mod after;
pub mod journal;
pub mod plan;
pub mod propose;
pub mod step;

use std::collections::BTreeMap;

use pigeon_kit::declare::{Effect, MachineSpec, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool, write};
use pigeon_spaces::Record;
use serde::Deserialize;
use serde_json::{Value, json};

pub use after::{After, after};
pub use journal::Journal;
pub use plan::{Fate, Inputs, Plan, SiteUser, dependents, plan, refusal, sharing_account};
pub use propose::{Change, Planned, RETIRE, subject};
pub use step::Step;

/// The component's name.
pub const NAME: &str = "spaces.retire";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// A step stops the plan: something depends on the space, its data has no fate, or its
    /// account cannot be read.
    pub const BLOCKED: Code = Code::new("spaces.retire.blocked");
    /// The home space is never retired.
    pub const HOME: Code = Code::new("spaces.retire.home");
    /// A journal that does not hold: unapproved, or not ending with the record.
    pub const JOURNAL: Code = Code::new("spaces.retire.journal");

    /// Every code, with what it means.
    pub const ALL: &[(Code, &str)] = &[
        (BLOCKED, "A step stops the retire plan."),
        (HOME, "The home space is never retired."),
        (
            JOURNAL,
            "A retire journal is unapproved, or does not end with the space's record.",
        ),
    ];
}

/// What `spaces.retire` is: its tools, its `retire` write, its run and its problems.
pub fn declaration() -> Declaration {
    let obj = json!({"type": "object"});
    let inputs = json!({"type": "object", "required": ["record"], "properties": {
        "record": obj, "others": {"type": "array"}, "account": obj, "ledger": obj,
        "objects": obj, "data": obj, "site_users": {"type": "array"},
        "settings": {"type": "array", "items": {"type": "string"}},
        "linked": {"type": "boolean"}, "keep_link": {"type": "boolean"}
    }});
    let mut d = Declaration::new(
        NAME,
        "Retire a space: an ordered teardown of what pigeon made, data kept or exported first, journalled",
        pigeon_kit::version!(),
    )
    .depends("spaces", "^0.1")
    .depends("spaces.names", "^0.1")
    .depends("spaces.plan", "^0.1")
    .machine(MachineSpec {
        effects: ["apply", "stuck"].map(str::to_owned).to_vec(),
        max_idle_ms: None,
    })
    .tool(
        tool("plan")
            .read()
            .describe("The ordered steps that retire a space: leases, federation, data, the account's things, pigeon's state, the record last.")
            .input(inputs.clone()),
    )
    .tool(
        tool("after")
            .read()
            .describe("The other spaces' records and lenders' name ledgers once a retire plan's lease and federation steps are done.")
            .input(json!({"type": "object", "required": ["record", "steps"], "properties": {
                "record": obj, "others": {"type": "array"}, "names": obj,
                "steps": {"type": "array"}
            }})),
    )
    .tool(
        tool(RETIRE)
            .write()
            .describe("Retire a space: the one subject of its whole teardown, for the person's passkey.")
            .input(inputs),
    )
    .write(
        write(RETIRE)
            .summary("Retire a space: remove what pigeon made for it, and its record")
            .change(json!({"type": "object", "required": ["space", "plan", "steps"], "properties": {
                "space": {"type": "string"}, "plan": {"type": "string"},
                "account_id": {"type": "string"},
                "steps": {"type": "array", "items": {"type": "object", "required": ["effects", "do"]}},
                "lines": {"type": "array", "items": {"type": "string"}}
            }}))
            .effects(&[Effect::Create, Effect::Delete, Effect::Purge, Effect::Revoke]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `spaces.retire` as a pure capability.
pub struct Retirer;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AfterArgs {
    record: Record,
    #[serde(default)]
    others: Vec<Record>,
    #[serde(default)]
    names: BTreeMap<String, pigeon_spaces_names::Ledger>,
    steps: Vec<Step>,
}

impl Pure for Retirer {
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
            "after" => {
                let a: AfterArgs = args(input)?;
                output(&after(&a.record, &a.others, &a.names, &a.steps, today)?)
            }
            RETIRE => {
                let i: Inputs = args(input)?;
                let p = plan(&i, today)?;
                let s = subject(&p, &i)?;
                output(&json!({"plan": p.digest, "subject": s}))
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
