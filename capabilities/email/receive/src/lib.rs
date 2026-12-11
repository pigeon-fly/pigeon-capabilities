//! `email.receive`: receiving mail (design.md, "Domains and roles"; plan.md, "Rollout 1", R0).
//! Email Routing hands each message for the space's domain to the space's Worker; this crate
//! decides and plans, the Worker does the I/O.
//!
//! - [`Settings`] (`capabilities."email.receive".options`): `domain`, `addresses`,
//!   `catch_all`, `forward_to`, `forward_scope`, and `domains` (several mail domains, each
//!   a [`DomainOptions`] row over those); [`option_specs`] and [`Settings::from_options`];
//!   [`Settings::mail_domains`] and [`Settings::for_domain`].
//! - [`decide()`](decide::decide): from the envelope, reject (with a reason safe to send) or
//!   store in a mailbox, forward or not (loops, self-forwards and unverified destinations
//!   refused), read whole or by the large path.
//! - [`store::store`]: a message read whole, as content: puts by SHA-256, `content.manifest`
//!   lines, the index's [`Record`]; dedupe by the raw bytes' SHA-256, with the Message-ID
//!   fingerprint as a hint; a delivery record once forwarded.
//! - [`Large`]: the large path as a machine: stream to the bucket in chunks, publish in
//!   parts, parse by ranges.
//! - [`reparse`]: a page of failed messages as a plan, and one message parsed again.
//! - Tools: read `status`, `addresses`, `decide`, `store`, `reparse_plan`; writes
//!   `addresses_set` and `forward_set` (update), `destination_add` (create, expose: it sends
//!   mail outward), `reparse` (update).
#![forbid(unsafe_code)]

pub mod codes;
pub mod decide;
pub mod large;
pub mod reparse;
pub mod settings;
pub mod store;

pub use decide::{
    BUFFERED_MAX, Context, Decision, Envelope, Forward, Handover, LENT_LOCAL, LOOP_HEADER, Path,
    ROUTING_MAX_MESSAGE, Why, decide, handover, loop_marks,
};
pub use large::{Answer, Ask, Large, Receipt};
pub use reparse::{Failed, PagePlan, Sighting, page, reparse};
pub use settings::{
    CATCH_ALL, DomainOptions, Scope, Settings, option_specs, valid_destination, valid_local,
};
pub use store::{Arrival, Delivery, Held, Plan, Put, Record, delivery, forward_error, store};

use base64::Engine;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, MachineSpec, Placement, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "email.receive";

/// What `email.receive` is: its options, tools, writes, machine and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Receives the space's mail from Email Routing: listed addresses and the catch-all, forwarding, storing each message as content, large messages and reparsing.",
        pigeon_kit::version!(),
    )
    .depends("content", "^0.1")
    .depends("content.manifest", "^0.1")
    .depends("email", "^0.1")
    .depends("transfer", "^0.1")
    .placement(Placement::Inline)
    .machine(MachineSpec {
        effects: [
            "stage",
            "head",
            "publish",
            "read",
            "extract",
            "write",
            "cleanup",
            "checkpoint",
        ]
        .map(str::to_owned)
        .to_vec(),
        max_idle_ms: Some(large::MAX_IDLE_MS),
    });
    for spec in option_specs() {
        d = d.option(spec);
    }
    d = d
        .tool(
            tool("status")
                .read()
                .describe("The space's mail: on or off, its domain, addresses, catch-all and forwarding, with whether the destination is verified.")
                .input(obj(&["space"])),
        )
        .tool(
            tool("addresses")
                .read()
                .describe("Each address that receives mail, its mailbox and whether it is forwarded, as rows.")
                .input(obj(&["options"])),
        )
        .tool(
            tool("decide")
                .read()
                .describe("What becomes of a message, from its envelope: rejected, or stored and forwarded or not.")
                .input(obj(&["context", "envelope"])),
        )
        .tool(
            tool("handover")
                .read()
                .describe("What becomes of a message a lender handed over for a lent name, from its raw bytes: the same path as one from Email Routing.")
                .input(obj(&["context", "handover"])),
        )
        .tool(
            tool("store")
                .read()
                .describe("What storing a message read whole writes: its blobs, derived objects, manifest lines and record.")
                .input(obj(&["arrival"])),
        )
        .tool(
            tool("reparse_plan")
                .read()
                .describe("A page of messages whose parse failed: which are parsed again, and which passed by and why.")
                .input(obj(&["items"])),
        )
        .tool(
            tool("addresses_set")
                .write()
                .describe("List or unlist addresses, or turn the catch-all on or off; of one mail domain when `domain` names it.")
                .input(obj(&["space", "options"])),
        )
        .tool(
            tool("forward_set")
                .write()
                .describe("Set or clear where mail is forwarded, and which mail; of one mail domain when `domain` names it.")
                .input(obj(&["space", "options"])),
        )
        .tool(
            tool("destination_add")
                .write()
                .describe("Add a forward destination to the account's Email Routing; Cloudflare asks its owner to verify it.")
                .input(obj(&["space", "email"])),
        )
        .tool(
            tool("reparse")
                .write()
                .describe("Parse again the kept messages whose parse failed, a page at a time.")
                .input(obj(&["space", "run"])),
        )
        .write(
            write("addresses_set")
                .summary("Change which addresses of the space receive mail")
                .effects(&[Does::Update]),
        )
        .write(
            write("forward_set")
                .summary("Change where the space's mail is forwarded")
                .effects(&[Does::Update]),
        )
        .write(
            write("destination_add")
                .summary("Add an address mail may be forwarded to: mail then leaves the space")
                .effects(&[Does::Create, Does::Expose]),
        )
        .write(
            write("reparse")
                .summary("Parse kept messages again and update what was derived from them")
                .effects(&[Does::Update]),
        );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `email.receive`'s tools.
pub struct Tools;

/// One destination address of the account's Email Routing, as its API lists it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Destination {
    pub email: String,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    space: String,
    #[serde(default)]
    options: Option<Value>,
    #[serde(default)]
    primary_zone: Option<String>,
    #[serde(default)]
    destinations: Option<Vec<Destination>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressesArgs {
    options: Value,
    #[serde(default)]
    primary_zone: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideArgs {
    #[serde(default)]
    options: Option<Value>,
    context: Context,
    envelope: Envelope,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoverArgs {
    #[serde(default)]
    options: Option<Value>,
    context: Context,
    handover: Handover,
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    raw_base64: Option<String>,
}

/// The message's bytes, given as text or base64.
fn raw_bytes(raw: Option<String>, raw_base64: Option<String>) -> Result<Vec<u8>, Problems> {
    match (raw, raw_base64) {
        (Some(t), None) => Ok(t.into_bytes()),
        (None, Some(b)) => base64::engine::general_purpose::STANDARD
            .decode(b.trim())
            .map_err(|_| {
                Problems::one(
                    Problem::error(codes::RAW, "raw_base64 is not base64").at_path("raw_base64"),
                )
            }),
        _ => Err(Problems::one(Problem::error(
            codes::RAW,
            "give the message as raw (text) or raw_base64",
        ))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreArgs {
    arrival: Arrival,
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    raw_base64: Option<String>,
    #[serde(default)]
    held: Held,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReparsePlanArgs {
    #[serde(default)]
    after: Option<String>,
    items: Vec<Failed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressesSetArgs {
    space: String,
    options: Value,
    #[serde(default)]
    primary_zone: Option<String>,
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
    #[serde(default)]
    catch_all: Option<bool>,
    /// The mail domain to change (a row of `domains`); the top level when unset.
    #[serde(default)]
    domain: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardSetArgs {
    space: String,
    options: Value,
    #[serde(default)]
    primary_zone: Option<String>,
    /// The destination; null stops forwarding.
    to: Option<String>,
    #[serde(default)]
    scope: Option<Scope>,
    /// The mail domain to change (a row of `domains`); the top level when unset.
    #[serde(default)]
    domain: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DestinationArgs {
    space: String,
    email: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReparseArgs {
    space: String,
    run: String,
    #[serde(default)]
    after: Option<String>,
}

fn change_problem(message: String, at: &str) -> Problem {
    Problem::error(codes::CHANGE, message).at_path(at.to_owned())
}

/// The addresses as rows: each listed one, then the catch-all.
pub fn address_rows(s: &Settings, domain: &str) -> Vec<Value> {
    let forwarded =
        |listed: bool| s.forward_to.is_some() && (listed || s.forward_scope == Scope::All);
    let row = |address: String, mailbox: &str, forwarded: bool| {
        let mut r = json!({ "address": address, "domain": domain, "mailbox": mailbox, "forwarded": forwarded });
        if forwarded && let Some(to) = &s.forward_to {
            r["forward_to"] = json!(to);
        }
        r
    };
    let mut rows: Vec<Value> = s
        .addresses
        .iter()
        .map(|local| row(format!("{local}@{domain}"), local, forwarded(true)))
        .collect();
    if s.catch_all {
        rows.push(row(format!("*@{domain}"), CATCH_ALL, forwarded(false)));
    }
    rows
}

/// Each mail domain with its effective settings, as rows.
pub fn domain_rows(s: &Settings, primary_zone: Option<&str>) -> Vec<Value> {
    s.mail_domains(primary_zone)
        .iter()
        .filter_map(|d| s.for_domain(d, primary_zone).map(|e| (d, e)))
        .map(|(d, e)| {
            let mut r = json!({
                "domain": d,
                "addresses": e.addresses,
                "catch_all": e.catch_all,
                "forward_scope": e.forward_scope.word(),
            });
            if let Some(to) = &e.forward_to {
                r["forward_to"] = json!(to);
            }
            r
        })
        .collect()
}

/// The row of `domains` a write changes: `None` for the top level (no `domain` given, or the
/// one domain of settings without `domains`); a problem when `domain` is no mail domain.
fn row_named(
    s: &Settings,
    domain: Option<&str>,
    primary_zone: Option<&str>,
) -> Result<Option<String>, Problems> {
    let Some(d) = domain else {
        return Ok(None);
    };
    let d = settings::normal_domain(d);
    if !s.mail_domains(primary_zone).contains(&d) {
        return Err(Problems::one(change_problem(
            format!("{d} is not a domain this space receives mail on"),
            "domain",
        )));
    }
    Ok((!s.domains.is_empty()).then_some(d))
}

fn subject(space: &str, tool: &str, change: &Value) -> Result<Value, Problems> {
    let s = Subject::typed(Address::new(space, NAME, tool), change)?;
    output(&json!({ "subjects": [s] }))
}

fn not_set_up_problem() -> Problems {
    Problems::one(Problem::error(
        codes::NOT_SET_UP,
        "the space has no domain to receive mail on: set `domain` or give the primary zone",
    ))
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "status" => {
                let a: StatusArgs = args(input)?;
                let Some(options) = a.options else {
                    return output(&json!({ "space": a.space, "enabled": false }));
                };
                let s = Settings::from_options(&options)?;
                let primary = a.primary_zone.as_deref();
                let domain = s.mail_domains(primary).into_iter().next();
                let verified = match (&s.forward_to, &a.destinations) {
                    (Some(to), Some(list)) => {
                        json!(
                            list.iter()
                                .any(|d| d.verified && d.email.eq_ignore_ascii_case(to))
                        )
                    }
                    _ => Value::Null,
                };
                let problems = s.problems(a.primary_zone.as_deref());
                let mut mailboxes: Vec<String> = Vec::new();
                let mut catch_all = false;
                for d in s.mail_domains(primary) {
                    let Some(e) = s.for_domain(&d, primary) else {
                        continue;
                    };
                    for a in e.addresses {
                        if !mailboxes.contains(&a) {
                            mailboxes.push(a);
                        }
                    }
                    catch_all |= e.catch_all;
                }
                if s.mail_domains(primary).is_empty() {
                    mailboxes = s.addresses.clone();
                    catch_all = s.catch_all;
                }
                if catch_all {
                    mailboxes.push(CATCH_ALL.to_owned());
                }
                output(&json!({
                    "space": a.space,
                    "enabled": domain.is_some(),
                    "domain": domain,
                    "addresses": s.addresses,
                    "catch_all": s.catch_all,
                    "forward_to": s.forward_to,
                    "forward_scope": s.forward_to.as_ref().map(|_| s.forward_scope.word()),
                    "verified": verified,
                    "mailboxes": mailboxes,
                    "domains": domain_rows(&s, primary),
                    "problems": problems,
                }))
            }
            "addresses" => {
                let a: AddressesArgs = args(input)?;
                let s = Settings::from_options(&a.options)?;
                let primary = a.primary_zone.as_deref();
                let domains = s.mail_domains(primary);
                let domain = domains.first().cloned().ok_or_else(not_set_up_problem)?;
                let rows: Vec<Value> = domains
                    .iter()
                    .filter_map(|d| s.for_domain(d, primary).map(|e| address_rows(&e, d)))
                    .flatten()
                    .collect();
                output(&json!({
                    "domain": domain,
                    "addresses": rows,
                    "domains": domain_rows(&s, primary),
                }))
            }
            "decide" => {
                let a: DecideArgs = args(input)?;
                let s = a.options.as_ref().map(Settings::from_options).transpose()?;
                output(&decide(s.as_ref(), &a.context, &a.envelope))
            }
            "handover" => {
                let a: HandoverArgs = args(input)?;
                let s = a.options.as_ref().map(Settings::from_options).transpose()?;
                let raw = raw_bytes(a.raw, a.raw_base64)?;
                output(&handover(s.as_ref(), &a.context, &a.handover, &raw))
            }
            "store" => {
                let a: StoreArgs = args(input)?;
                let raw = raw_bytes(a.raw, a.raw_base64)?;
                if raw.is_empty() {
                    return Err(Problems::one(Problem::error(codes::EMPTY, decide::EMPTY)));
                }
                let (plan, _) = store(&a.arrival, &raw, &a.held)?;
                output(&plan)
            }
            "reparse_plan" => {
                let a: ReparsePlanArgs = args(input)?;
                output(&page(a.after.as_deref(), &a.items)?)
            }
            "addresses_set" => {
                let a: AddressesSetArgs = args(input)?;
                let all = Settings::from_options(&a.options)?;
                let primary = a.primary_zone.as_deref();
                let row = row_named(&all, a.domain.as_deref(), primary)?;
                // The settings the change is made on: the row's effective ones, or the top level.
                let mut s = match &row {
                    Some(d) => all.for_domain(d, primary).unwrap_or_default(),
                    None => all.clone(),
                };
                let mut out = Problems::new();
                for (i, local) in a.add.iter().enumerate() {
                    let local = local.trim().to_ascii_lowercase();
                    if s.listed(&local) {
                        out.push(change_problem(
                            format!("{local} is already listed"),
                            &format!("add.{i}"),
                        ));
                    } else {
                        s.addresses.push(local);
                    }
                }
                for (i, local) in a.remove.iter().enumerate() {
                    let local = local.trim().to_ascii_lowercase();
                    match s.addresses.iter().position(|l| *l == local) {
                        Some(at) => {
                            s.addresses.remove(at);
                        }
                        None => out.push(change_problem(
                            format!("{local} is not listed"),
                            &format!("remove.{i}"),
                        )),
                    }
                }
                if let Some(c) = a.catch_all {
                    s.catch_all = c;
                }
                if a.add.is_empty() && a.remove.is_empty() && a.catch_all.is_none() {
                    out.push(change_problem(
                        "give addresses to add or remove, or catch_all".into(),
                        "",
                    ));
                }
                if let Some(d) = &row {
                    let mut changed = all.clone();
                    let r = changed.domains.entry(d.clone()).or_default();
                    if !a.add.is_empty() || !a.remove.is_empty() {
                        r.addresses = Some(s.addresses);
                    }
                    if a.catch_all.is_some() {
                        r.catch_all = a.catch_all;
                    }
                    s = changed;
                }
                out.extend(s.problems(primary));
                out.check()?;
                subject(
                    &a.space,
                    "addresses_set",
                    &json!({ "options": s.to_options() }),
                )
            }
            "forward_set" => {
                let a: ForwardSetArgs = args(input)?;
                let mut s = Settings::from_options(&a.options)?;
                let to =
                    a.to.map(|t| t.trim().to_ascii_lowercase())
                        .filter(|t| !t.is_empty());
                match row_named(&s, a.domain.as_deref(), a.primary_zone.as_deref())? {
                    Some(d) => {
                        let r = s.domains.entry(d).or_default();
                        r.forward_to = to;
                        if let Some(scope) = a.scope {
                            r.forward_scope = Some(scope);
                        }
                    }
                    None => {
                        s.forward_to = to;
                        if let Some(scope) = a.scope {
                            s.forward_scope = scope;
                        }
                    }
                }
                s.problems(a.primary_zone.as_deref()).check()?;
                subject(
                    &a.space,
                    "forward_set",
                    &json!({ "options": s.to_options() }),
                )
            }
            "destination_add" => {
                let a: DestinationArgs = args(input)?;
                let email = a.email.trim().to_ascii_lowercase();
                if !valid_destination(&email) {
                    return Err(Problems::one(
                        Problem::error(
                            codes::DESTINATION,
                            format!("\"{email}\" is not a forward destination address."),
                        )
                        .at_path("email"),
                    ));
                }
                subject(&a.space, "destination_add", &json!({ "email": email }))
            }
            "reparse" => {
                let a: ReparseArgs = args(input)?;
                if let Some(after) = &a.after
                    && !reparse::valid_cursor(after)
                {
                    return Err(Problems::one(
                        Problem::error(
                            codes::CURSOR,
                            "a reparse cursor is 64 lowercase hex digits",
                        )
                        .at_path("after"),
                    ));
                }
                subject(
                    &a.space,
                    "reparse",
                    &json!({ "run": a.run, "after": a.after, "page": reparse::PAGE }),
                )
            }
            _ => Err(unknown_tool(&declaration(), name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use pigeon_kit::declare::Effect;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn adding_a_destination_exposes_and_nothing_destroys() {
        let d = super::declaration();
        let add = d.find_write("destination_add").expect("destination_add");
        assert!(add.effects.contains(&Effect::Expose));
        assert!(d.writes.iter().all(|w| !w.destructive()));
    }
}
