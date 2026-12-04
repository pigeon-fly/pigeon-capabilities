//! Which account a space lives in (design.md, "A space's life: `plan`, `retire`, `tenancy`";
//! mapping.md, `instances`: tenancy, account move, zone move, rename).
//!
//! - [`index`]: a shared account's reservation index (who holds which Worker, bucket, zone,
//!   hostname and secret slot), with no overlaps; admitting a space, releasing it, and both
//!   halves of a move.
//! - [`moving`]: moving a space to another account: what may move, the record it becomes, what
//!   happens later to each source resource, and the move made on both indexes at once, so
//!   neither account sees half a move.
//! - [`zone`]: the zone move: the snapshot's portable records, what recreating them does, the
//!   data store's copy made idempotent and verified, and the owner's checklist.
//! - [`rename`]: renaming the home space's id, planned from what is stored, resumable, with a
//!   tombstone for the old id.
#![forbid(unsafe_code)]

pub mod index;
pub mod moving;
pub mod rename;
pub mod zone;

use pigeon_kit::declare::{Effect, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool, write};
use pigeon_spaces::Record;
use pigeon_spaces_plan::Ledger;
use serde::Deserialize;
use serde_json::{Value, json};

pub use index::{Claim, Departed, Index, Kind, Resource, overlaps, resources};
pub use moving::{Fate, MOVE, Pinned, Stage, Transition, move_problem, transition};
pub use rename::RENAME;
pub use zone::{DnsActions, DnsRecord, RECREATE, checklist, dns_actions, portable};

/// The component's name.
pub const NAME: &str = "spaces.tenancy";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// A resource overlaps one another space holds.
    pub const CLAIMED: Code = Code::new("spaces.tenancy.claimed");
    /// What the plan read has changed since.
    pub const STALE: Code = Code::new("spaces.tenancy.stale");
    /// The record does not name the account, or the account is not one it may go to.
    pub const ACCOUNT: Code = Code::new("spaces.tenancy.account");
    /// The space cannot move.
    pub const MOVE: Code = Code::new("spaces.tenancy.move");
    /// A source resource has no planned step after the move.
    pub const FATE: Code = Code::new("spaces.tenancy.fate");
    /// The stage does not match the move.
    pub const STAGE: Code = Code::new("spaces.tenancy.stage");
    /// A table or row the data copy does not carry.
    pub const SQL: Code = Code::new("spaces.tenancy.sql");
    /// Nothing to recreate, or a record left for the owner.
    pub const DNS: Code = Code::new("spaces.tenancy.dns");
    /// The home space cannot be renamed so.
    pub const RENAME: Code = Code::new("spaces.tenancy.rename");

    /// Every code, with what it means.
    pub const ALL: &[(Code, &str)] = &[
        (CLAIMED, "A resource overlaps one another space holds."),
        (STALE, "What the plan read has changed since."),
        (
            ACCOUNT,
            "The record does not name the account, or the account is not one it may go to.",
        ),
        (MOVE, "The space cannot move to another account."),
        (
            FATE,
            "A source resource has no planned step after the move.",
        ),
        (STAGE, "The stage does not match the move."),
        (SQL, "A table or row the data copy does not carry."),
        (
            DNS,
            "Nothing to recreate, or a record held differently is left for the owner.",
        ),
        (RENAME, "The home space cannot be renamed so."),
    ];
}

/// What `spaces.tenancy` is: its tools, its writes and its problems.
pub fn declaration() -> Declaration {
    let obj = json!({"type": "object"});
    let s = json!({"type": "string"});
    let arr = json!({"type": "array"});
    let moving = json!({"type": "object", "required": ["pinned", "record", "source", "destination", "stage"], "properties": {
        "pinned": obj, "record": obj, "ledger": obj, "source": obj, "destination": obj, "stage": obj
    }});
    let recreate = json!({"type": "object", "required": ["space", "zone", "zone_id", "snapshot", "seen"], "properties": {
        "space": s, "zone": s, "zone_id": s, "snapshot": arr, "hostnames": arr, "seen": arr
    }});
    let renaming = json!({"type": "object", "required": ["seen", "from", "to"], "properties": {
        "seen": obj, "from": s, "to": s
    }});
    let mut d = Declaration::new(
        NAME,
        "Which account a space lives in: the shared account's reservation index, moving a space between accounts, the zone move, the home rename",
        pigeon_kit::version!(),
    )
    .depends("spaces", "^0.1")
    .depends("spaces.plan", "^0.1")
    .tool(
        tool("resources")
            .read()
            .describe("What a space's record reserves in its account: Worker, buckets, zones, hostnames, its secret namespace.")
            .input(json!({"type": "object", "required": ["record"], "properties": {"record": obj}})),
    )
    .tool(
        tool("admit")
            .read()
            .describe("A shared account's index once a space joins it, or every overlap that refuses it.")
            .input(json!({"type": "object", "required": ["index", "record", "revision"], "properties": {
                "index": obj, "record": obj, "revision": {"type": "integer"}
            }})),
    )
    .tool(
        tool("release")
            .read()
            .describe("A shared account's index once a space leaves it for good.")
            .input(json!({"type": "object", "required": ["index", "space", "revision"], "properties": {
                "index": obj, "space": s, "revision": {"type": "integer"}
            }})),
    )
    .tool(
        tool("move_check")
            .read()
            .describe("Whether a space may move to another account, and what happens later to each source resource.")
            .input(json!({"type": "object", "required": ["record"], "properties": {"record": obj, "ledger": obj}})),
    )
    .tool(
        tool(MOVE)
            .write()
            .describe("Move a space to another account: the record and both indexes in one change.")
            .input(moving),
    )
    .tool(
        tool("zone_dns")
            .read()
            .describe("A zone snapshot's portable records, and what recreating them in the destination zone does.")
            .input(json!({"type": "object", "required": ["zone", "snapshot"], "properties": {
                "zone": s, "snapshot": arr, "hostnames": arr, "seen": arr
            }})),
    )
    .tool(
        tool("zone_checklist")
            .read()
            .describe("The owner's ordered checklist for a zone move, from what was observed.")
            .input(json!({"type": "object", "required": ["state"], "properties": {"state": obj}})),
    )
    .tool(
        tool("copy_sql")
            .read()
            .describe("A data store's copy: its tables and indexes made idempotent, its rows as INSERT OR IGNORE batches.")
            .input(json!({"type": "object", "properties": {"schema": arr, "tables": arr}})),
    )
    .tool(
        tool("copy_verify")
            .read()
            .describe("How many rows of a source table the destination does not hold.")
            .input(json!({"type": "object", "required": ["columns", "source", "destination"], "properties": {
                "columns": arr, "source": arr, "destination": arr
            }})),
    )
    .tool(
        tool(RECREATE)
            .write()
            .describe("Recreate a moved zone's records in the destination: only those it lacks, never one held differently.")
            .input(recreate),
    )
    .tool(
        tool("rename_plan")
            .read()
            .describe("The steps that rename the home space's id, from what is stored now.")
            .input(renaming.clone()),
    )
    .tool(
        tool(RENAME)
            .write()
            .describe("Rename the home space's id: the record, its keys, open approvals, the index and a tombstone.")
            .input(renaming),
    )
    .write(
        write(MOVE)
            .summary("Move a space to another account")
            .change(json!({"type": "object", "required": ["pinned", "worker", "bucket", "record", "fates"]}))
            .effects(&[Effect::Update]),
    )
    .write(
        write(RECREATE)
            .summary("Recreate a moved zone's DNS records in the destination")
            .change(json!({"type": "object", "required": ["zone", "zone_id", "create"]}))
            .effects(&[Effect::Create]),
    )
    .write(
        write(RENAME)
            .summary("Rename the home space's id")
            .change(json!({"type": "object", "required": ["from", "to", "steps"]}))
            .effects(&[Effect::Create, Effect::Update, Effect::Overwrite, Effect::Revoke]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `spaces.tenancy` as a pure capability.
pub struct Tenancy;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordArgs {
    record: Record,
    #[serde(default)]
    ledger: Ledger,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmitArgs {
    index: Index,
    record: Record,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseArgs {
    index: Index,
    space: String,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveArgs {
    pinned: Pinned,
    record: Record,
    #[serde(default)]
    ledger: Ledger,
    source: Index,
    destination: Index,
    stage: Stage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DnsArgs {
    #[serde(default)]
    space: String,
    zone: String,
    #[serde(default)]
    zone_id: String,
    snapshot: Vec<DnsRecord>,
    #[serde(default)]
    hostnames: Vec<String>,
    #[serde(default)]
    seen: Vec<DnsRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    table: String,
    columns: Vec<String>,
    #[serde(default)]
    rows: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyArgs {
    #[serde(default)]
    schema: Vec<String>,
    #[serde(default)]
    tables: Vec<Table>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyArgs {
    columns: Vec<String>,
    source: Vec<Value>,
    destination: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameArgs {
    seen: rename::Seen,
    from: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateArgs {
    state: zone::ZoneState,
}

impl Pure for Tenancy {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "resources" => {
                let a: RecordArgs = args(input)?;
                output(&json!({"resources": resources(&a.record)}))
            }
            "admit" => {
                let a: AdmitArgs = args(input)?;
                output(&json!({"index": a.index.admit(&a.record, a.revision)?}))
            }
            "release" => {
                let a: ReleaseArgs = args(input)?;
                output(&json!({"index": a.index.release(&a.space, a.revision)?}))
            }
            "move_check" => {
                let a: RecordArgs = args(input)?;
                let problem = move_problem(&a.record);
                let fates = moving::fates(&a.record, &a.ledger);
                output(&json!({
                    "movable": problem.is_none() && fates.is_ok(),
                    "problem": problem,
                    "fates": fates.as_ref().ok(),
                    "refused": fates.err(),
                }))
            }
            MOVE => {
                let a: MoveArgs = args(input)?;
                let t = transition(
                    &a.pinned,
                    &a.record,
                    &a.ledger,
                    &a.source,
                    &a.destination,
                    &a.stage,
                    env.day_utc(),
                )?;
                let s = moving::subject(&a.pinned, &a.record, &a.stage, &t)?;
                output(&json!({"transition": t, "subject": s}))
            }
            "zone_dns" => {
                let a: DnsArgs = args(input)?;
                let wanted = portable(&a.snapshot, &a.zone, &a.hostnames);
                let actions = dns_actions(&wanted, &a.seen);
                output(&json!({"portable": wanted, "actions": actions}))
            }
            "zone_checklist" => {
                let a: StateArgs = args(input)?;
                output(&json!({"checklist": checklist(&a.state)}))
            }
            "copy_sql" => {
                let a: CopyArgs = args(input)?;
                let schema = a
                    .schema
                    .iter()
                    .map(|s| zone::idempotent_create(s))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut batches = Vec::new();
                for t in &a.tables {
                    batches.extend(zone::insert_batches(&t.table, &t.columns, &t.rows)?);
                }
                output(&json!({"schema": schema, "batches": batches}))
            }
            "copy_verify" => {
                let a: VerifyArgs = args(input)?;
                let missing = zone::missing_rows(&a.source, &a.destination, &a.columns);
                output(&json!({"missing": missing, "verified": missing == 0}))
            }
            RECREATE => {
                let a: DnsArgs = args(input)?;
                let wanted = portable(&a.snapshot, &a.zone, &a.hostnames);
                let actions = dns_actions(&wanted, &a.seen);
                let s = zone::recreate_subject(&a.space, &a.zone, &a.zone_id, &a.seen, &actions)?;
                output(&json!({"actions": actions, "subject": s}))
            }
            "rename_plan" => {
                let a: RenameArgs = args(input)?;
                let steps = rename::plan(&a.seen, &a.from, &a.to);
                output(&json!({
                    "done": steps.is_empty(),
                    "stopped": steps.iter().any(rename::Step::stops),
                    "lines": steps.iter().map(rename::Step::line).collect::<Vec<_>>(),
                    "steps": steps,
                }))
            }
            RENAME => {
                let a: RenameArgs = args(input)?;
                output(&json!({"subject": rename::subject(&a.seen, &a.from, &a.to)?}))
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
    fn no_grant_approves_a_tenancy_write() {
        let d = super::declaration();
        for w in [super::MOVE, super::RECREATE, super::RENAME] {
            let write = d.find_write(w).expect("declared");
            assert!(!write.delegable_at_all(), "{w}");
        }
    }
}
