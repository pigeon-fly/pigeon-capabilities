//! `web.console`: the console as a capability a space turns on or off (design.md, "The
//! console, per space").
//!
//! - [`mount`]: its options (`mount = "subdomain" | "path"`, a subdomain by default) and the
//!   checks that place it, through `web.routes` (`console.zone`, `console.path_taken`,
//!   `console.shared_origin_scripts`).
//! - [`plan`]: what `spaces.plan` needs to serve it: the bundle (`site`'s `console` variant),
//!   the route, the OAuth client of the platform for its origin (`identity.oauth`) and the
//!   passkey relying party for its domain (`identity.passkeys`); or, off, a headless space.
//! - [`writes`]: its three passkey-bound writes: a secret, an answer to a card, a revoke.
//! - [`spaces`]: every space one console shows (`spaces.federation::reach` and
//!   `identity.membership`), with the panels each may read.
//! - [`reads`]: the derived read list, the `"$name"` context a source's arguments take, and a
//!   block drawn from its read's answer.
//! - [`contract`]: those blocks as data, their values in words: what an app is sent
//!   (docs/apps.md), and the page draws.
//! - [`cli`]: the CLI's read and proposal commands, generated from the declarations.
//! - [`ceremony`]: a headless space's passkey ceremonies, on the platform's fixed page.
//! - [`render`]: the switcher, the cards and the revoke form, as the runtime script places them.
//! - [`host`]: the console a host serves on its own name until the runtime's: its paths, the
//!   records it keeps, who a request is from, its replies and its page; [`host::secrets`],
//!   Worker secrets a selection names, entered with the passkey.
//!
//! The static bundle itself (pages, CSS, `schema.json`, the one runtime script) is `site`'s
//! `console` variant, built from each capability's `console.toml`.
#![forbid(unsafe_code)]

pub mod ceremony;
pub mod cli;
pub mod contract;
pub mod host;
pub mod mount;
pub mod plan;
pub mod reads;
pub mod render;
pub mod spaces;
pub mod writes;

use std::collections::BTreeSet;

use pigeon_identity_membership::Access;
use pigeon_kit::console::ConsoleSchema;
use pigeon_kit::declare::{Approvers, Effect, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool, write};
use pigeon_spaces::Record;
use pigeon_spaces_federation::{Caller, Offers, Rules};
use pigeon_web_routes::Table;
use serde::Deserialize;
use serde_json::{Value, json};

pub use ceremony::{Ceremony, Request as CeremonyRequest};
pub use cli::{Command, commands, propose_hint};
pub use mount::{Placed, place};
pub use plan::{PlanInputs, Served, plan_inputs};
pub use spaces::{Choice, How, choices};
pub use writes::{Bound, Slot, Step, Write, bind, bind_with, selected_slots, slot_selected};

/// The component's name.
pub const NAME: &str = "web.console";

/// `web.console`'s problem codes. The mount's are `kit`'s `console.*` (through `web.routes`).
pub mod codes {
    use pigeon_kit::Code;

    /// A write's body is wrong: a missing field, a value at begin, a bad digest.
    pub const WRITE: Code = Code::new("web.console.write");
    /// A read the console may not make: not on the read list, or not in a space it shows.
    pub const READ: Code = Code::new("web.console.read");
    /// A source's argument names nothing the host fills, or a required input is not given.
    pub const CONTEXT: Code = Code::new("web.console.context");
    /// A ceremony request is wrong: its way back is not the CLI's loopback address.
    pub const CEREMONY: Code = Code::new("web.console.ceremony");
    /// A proposer key's request or revocation is wrong: not a request, for another space, or
    /// an id that names no one key.
    pub const PROPOSER: Code = Code::new("web.console.proposer");
    /// A contract call from nobody signed in, or with a token that has ended.
    pub const SIGN_IN: Code = Code::new("web.console.sign_in");
    /// A contract call that asks for nothing this space answers, or a body it cannot read.
    pub const REQUEST: Code = Code::new("web.console.request");
    /// A card that cannot be answered: closed, not found, or its passkey not taken.
    pub const APPROVAL: Code = Code::new("web.console.approval");

    pub const ALL: &[(Code, &str)] = &[
        (WRITE, "A console write's body is wrong."),
        (READ, "The console may not make this read."),
        (CONTEXT, "A source's arguments are not all given."),
        (CEREMONY, "A ceremony request is wrong."),
        (PROPOSER, "A proposer key's request or revocation is wrong."),
        (SIGN_IN, "Nobody is signed in to the console's contract."),
        (REQUEST, "A contract call the console does not answer."),
        (APPROVAL, "A card cannot be answered."),
    ];
}

/// One capability as the console shows it: its declaration and its schema.
#[derive(Clone, Debug, PartialEq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub declaration: Declaration,
    #[serde(default)]
    pub schema: ConsoleSchema,
}

/// Entries as pairs.
pub fn pairs(entries: &[Entry]) -> Vec<(Declaration, ConsoleSchema)> {
    entries
        .iter()
        .map(|e| (e.declaration.clone(), e.schema.clone()))
        .collect()
}

/// What `web.console` is: its options, tools, writes and problems.
pub fn declaration() -> Declaration {
    let obj = json!({"type": "object"});
    let write_input = json!({"type": "object", "required": ["step", "person", "space"], "properties": {
        "step": {"enum": ["begin", "finish"]}, "person": {"type": "string"}, "space": {"type": "string"},
        "capability": {"type": "string"}, "slot": {"type": "string"}, "hash": {"type": "string"},
        "value": {"type": "string"}, "approval": {"type": "string"}, "digest": {"type": "string"},
        "answer": {"enum": ["approve", "refuse"]}, "grant": {"type": "string"}, "catalogue": {"type": "array"}
    }});
    let mut d = Declaration::new(
        NAME,
        "The console as a capability: its mount, its three passkey-bound writes, its plan inputs, every space it shows, and the CLI's commands from declarations.",
        pigeon_kit::version!(),
    )
    .depends("web.routes", "^0.1")
    .depends("identity.passkeys", "^0.1")
    .depends("identity.oauth", "^0.1")
    .depends("spaces.federation", "^0.1")
    .tool(
        tool("plan")
            .read()
            .describe("Where the console answers and what serving it needs (bundle, route, OAuth client, passkey relying party); or headless.")
            .input(json!({"type": "object", "required": ["space", "table"], "properties": {
                "space": {"type": "string"}, "table": obj, "scripted": {"type": "array"}, "pin": {"type": "string"}
            }})),
    )
    .tool(
        tool("spaces")
            .read()
            .describe("Every space this console shows the person, how it reaches each, and the tools it may read there.")
            .input(json!({"type": "object", "required": ["caller", "source", "access", "offers"], "properties": {
                "caller": obj, "source": obj, "records": {"type": "array"}, "access": obj, "offers": obj, "rules": obj
            }})),
    )
    .tool(
        tool("commands")
            .read()
            .describe("The CLI's read and proposal commands, generated from the declarations.")
            .input(json!({"type": "object", "required": ["declarations"], "properties": {"declarations": {"type": "array"}}})),
    )
    .tool(
        tool("check")
            .read()
            .describe("Checks the console schemas of a catalogue against their declarations, and lists the reads they make.")
            .input(json!({"type": "object", "required": ["catalogue"], "properties": {"catalogue": {"type": "array"}}})),
    )
    .tool(
        tool("ceremony")
            .read()
            .describe("The platform's ceremony page for one card or one slot of a headless space, and the way back to the CLI.")
            .input(json!({"type": "object", "required": ["request", "platform"], "properties": {"request": obj, "platform": {"type": "string"}}})),
    )
    .tool(
        tool("secret")
            .write()
            .describe("Enter a value into a capability's declared secret slot, with a passkey.")
            .input(write_input.clone()),
    )
    .write(
        write("secret")
            .summary("Enter a secret")
            .effects(&[Effect::Overwrite])
            .sensitive(&["value"])
            .approvers(Approvers::Person),
    )
    .tool(
        tool("revoke")
            .write()
            .describe("End a delegation grant at once, with a passkey.")
            .input(write_input.clone()),
    )
    .write(
        write("revoke")
            .summary("Revoke a delegation")
            .effects(&[Effect::Revoke])
            .approvers(Approvers::Person),
    )
    .tool(
        tool(host::federation::PROPOSALS)
            .read()
            .shareable()
            .describe("The space's proposals, newest first: each one's status, digest, the plan's lines, and its approval if it has one. What another platform's console shows beside its own.")
            .input(json!({"type": "object", "properties": {}})),
    )
    .tool(
        tool(host::federation::ACCOUNT)
            .read()
            .shareable()
            .describe("The executor's last read of the space's account: when it read it, the Workers, buckets and zones it saw, and pigeon's ledger.")
            .input(json!({"type": "object", "properties": {}})),
    )
    .tool(
        tool(host::federation::PROPOSERS)
            .read()
            .shareable()
            .describe("The space's proposer keys, newest first: each one's id (the first 12 hex characters of its hash, never the hash), label, when it was made and ends, and whether it is revoked.")
            .input(json!({"type": "object", "properties": {}})),
    )
    .tool(
        tool(host::federation::SECRETS)
            .read()
            .shareable()
            .describe("The space's secret slots (set or not, when, by whom) and the values' hashes waiting for an approver (id, capability, slot, hash, proposer key, when proposed and until): never a value.")
            .input(json!({"type": "object", "properties": {}})),
    )
    .tool(
        tool(host::federation::IMPORTS)
            .read()
            .shareable()
            .describe("The space's most recent import runs: each one's id, state, when it was queued, started, updated and ended, its counters (objects, bytes, new, unchanged, duplicates, conflicts, failed, skipped), rate and time left, and how many conflicts and failures; never its source, a key, a manifest line or an error's text.")
            .input(json!({"type": "object", "properties": {}})),
    )
    .tool(
        tool("answer")
            .approve()
            .describe("Approve or refuse an approval card, bound to its digest, with a passkey.")
            .input(write_input),
    )
    .placement(Placement::Inline);
    for o in mount::options() {
        d = d.option(o);
    }
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `web.console` as a pure capability.
pub struct Console;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    space: String,
    table: Table,
    #[serde(default)]
    scripted: BTreeSet<String>,
    #[serde(default = "pin")]
    pin: String,
}

fn pin() -> String {
    "^1".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpacesArgs {
    caller: Caller,
    source: Record,
    #[serde(default)]
    records: Vec<Record>,
    access: Access,
    offers: Offers,
    #[serde(default)]
    rules: Rules,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandsArgs {
    declarations: Vec<Declaration>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    catalogue: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CeremonyArgs {
    request: CeremonyRequest,
    platform: String,
}

/// A write's arguments: the step, the person, the write's own fields, and the catalogue.
#[derive(Deserialize)]
struct WriteArgs {
    step: Step,
    person: String,
    #[serde(flatten)]
    write: Value,
    #[serde(default)]
    catalogue: Vec<Entry>,
}

impl Pure for Console {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "plan" => {
                let a: PlanArgs = args(input)?;
                output(&plan_inputs(&a.space, &a.table, &a.scripted, &a.pin)?)
            }
            "spaces" => {
                let a: SpacesArgs = args(input)?;
                output(&json!({
                    "spaces": choices(&a.caller, &a.source, &a.records, &a.access, &a.offers, &a.rules)
                }))
            }
            "commands" => {
                let a: CommandsArgs = args(input)?;
                output(&json!({ "commands": commands(&a.declarations) }))
            }
            "check" => {
                let a: CheckArgs = args(input)?;
                let all = pairs(&a.catalogue);
                reads::check_catalogue(&all).check()?;
                let reads: Vec<String> = reads::read_list(&all)
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                output(&json!({ "reads": reads }))
            }
            "ceremony" => {
                let a: CeremonyArgs = args(input)?;
                a.request.check()?;
                output(&json!({ "url": a.request.url(&a.platform), "done": a.request.back(true) }))
            }
            "secret" | "revoke" | "answer" => {
                let a: WriteArgs = args(input)?;
                let mut body = a.write;
                if let Value::Object(o) = &mut body {
                    o.insert("write".into(), json!(name));
                }
                let w: Write = args(&body)?;
                let b = bind(&w, a.step, &a.person, &pairs(&a.catalogue))?;
                output(&json!({ "bound": b, "then": writes::then(&w) }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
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
}
