//! What a space runs, resolved, and one view across the spaces a caller reaches.
//!
//! Three things meet here (design.md, "Declarations, the catalogue and spaces"): each
//! capability's **declaration** (kit types, in its crate), the host's **offer** (what it carries,
//! at which versions, where each may run; linked crates and the declarations remote Workers
//! sent), and the space's **selection** (its record's `[capabilities.<name>]`: pin, placement,
//! options). [`resolve`] puts them together for one space: the version each pin picks, the
//! placement and the Worker it runs in, the checked settings with defaults filled, and the
//! tools. The platform's `catalogue::problems` (no home-only capability off home, only offered
//! placements, what each needs beside it) is part of it.
//!
//! [`view`] then gives one catalogue across every space a caller reaches
//! (`spaces.federation::reach`), with tools already addressed: the console, the MCP tool list
//! and the CLI read the same list. [`listing`] is the offer itself, for `capabilities_versions`.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use pigeon_identity_membership::Role;
use pigeon_kit::declare::{Declaration, Offer, Offered, Placement, ToolSpec, code, tool};
use pigeon_kit::env::Env;
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::{Problem, Problems, Requirement, Version};
use pigeon_spaces::Record;
use pigeon_spaces_federation as federation;
use pigeon_spaces_federation::{Reach, Via};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The component's name.
pub const NAME: &str = "spaces.catalogue";

/// The problem codes `spaces.catalogue` raises; a name the host does not carry is
/// `version.unknown`, a pin that does not parse `version.requirement`, and settings are
/// `options.*`.
pub mod codes {
    use pigeon_kit::Code;

    /// The host carries the capability, but no version the pin allows.
    pub const NO_VERSION: Code = Code::new("spaces.catalogue.no_version");
    /// The placement is not one the declaration and the offer allow.
    pub const PLACEMENT: Code = Code::new("spaces.catalogue.placement");
    /// A home-only capability on a space that is not home.
    pub const HOME_ONLY: Code = Code::new("spaces.catalogue.home_only");
    /// A capability it depends on is not on beside it, or not at a version it accepts.
    pub const NEEDS: Code = Code::new("spaces.catalogue.needs");

    /// Every code, with its summary.
    pub const ALL: &[(Code, &str)] = &[
        (NO_VERSION, "No version the host carries matches the pin."),
        (PLACEMENT, "The placement is not one offered."),
        (HOME_ONLY, "A home-only capability off the home space."),
        (NEEDS, "A capability it needs is not on beside it."),
    ];
}

/// One capability a space runs, resolved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// The component name.
    pub name: String,
    /// The version served to this space: the newest the host carries that the pin allows.
    pub version: Version,
    /// The build that serves it (the crate's own version; it may serve older ones).
    pub build: Version,
    /// Where it runs.
    pub placement: Placement,
    /// The Worker it runs in, when known: the space's own for inline, `<space>-<name>` for its
    /// own Worker, the remote Worker's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Its settings, checked, with defaults filled.
    pub options: Map<String, Value>,
    /// Its tools.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolSpec>,
}

/// What a space runs: every capability its record turns on, resolved, by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resolved {
    /// The space's id.
    pub space: String,
    /// Whether it is the home space.
    pub home: bool,
    /// The capabilities, sorted by name.
    pub entries: Vec<Entry>,
}

impl Resolved {
    /// The capability `name`, when the space runs it.
    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }
}

/// What a host of one space offers: each declaration inline in the space's Worker, with the
/// dependencies the host meets itself (`met`: the parts it links in for every space, and
/// what it does not serve) dropped.
pub fn inline(declarations: Vec<Declaration>, met: &[&str]) -> Offer {
    Offer::new(
        declarations
            .into_iter()
            .map(|mut d| {
                d.depends.retain(|dep| !met.contains(&dep.name.as_str()));
                Offered::new(d, Placement::Inline)
            })
            .collect(),
    )
}

/// The name of capability `name`'s own Worker in space `id`'s account: `<space>-<capability>`,
/// with `/` and `.` as `-` (the platform's `own_worker_name`, for dotted names).
pub fn own_worker_name(id: &str, name: &str) -> String {
    format!("{id}-{name}").replace(['/', '.'], "-")
}

fn pick<'a>(offered: &[&'a Offered], pin: Option<&Requirement>) -> Option<(&'a Offered, Version)> {
    offered.iter().find_map(|o| {
        o.declaration
            .served()
            .into_iter()
            .find(|v| pin.is_none_or(|r| r.matches(v)))
            .map(|v| (*o, v))
    })
}

fn is_remote(o: &Offered) -> Option<&Placement> {
    o.placements
        .allowed
        .iter()
        .find(|p| matches!(p, Placement::Remote { .. }))
}

/// What `record` runs on a host offering `offer`, or every reason it cannot.
pub fn resolve(offer: &Offer, record: &Record) -> Result<Resolved, Problems> {
    let mut out = Problems::new();
    let mut picked: BTreeMap<&str, (&Offered, Version)> = BTreeMap::new();
    for (name, selection) in &record.capabilities {
        let at = format!("capabilities.{name}");
        let offered = offer.find(name);
        if offered.is_empty() {
            out.push(
                Problem::error(
                    pigeon_kit::codes::version::UNKNOWN,
                    format!("this host does not carry {name}"),
                )
                .at_path(at),
            );
            continue;
        }
        let pin = match selection.pin.as_deref().map(Requirement::parse).transpose() {
            Ok(p) => p,
            Err(p) => {
                out.extend(p.under(&format!("{at}.pin")));
                continue;
            }
        };
        let Some((o, version)) = pick(&offered, pin.as_ref()) else {
            let carried: Vec<String> = offered
                .iter()
                .flat_map(|o| o.declaration.served())
                .map(|v| v.to_string())
                .collect();
            out.push(
                Problem::error(
                    codes::NO_VERSION,
                    format!(
                        "{name} {} is not carried here; this host serves {}",
                        selection.pin.as_deref().unwrap_or_default(),
                        carried.join(", ")
                    ),
                )
                .at_path(format!("{at}.pin")),
            );
            continue;
        };
        picked.insert(name.as_str(), (o, version));
    }

    let mut entries = Vec::new();
    for (name, (o, version)) in &picked {
        let at = format!("capabilities.{name}");
        let Some(selection) = record.capabilities.get(*name) else {
            continue;
        };
        let d = &o.declaration;
        if (d.placement.home_only || o.placements.home_only) && !record.is_home() {
            out.push(
                Problem::error(
                    codes::HOME_ONLY,
                    format!("{name} is home-only: only the home space may turn it on"),
                )
                .at_path(at.clone()),
            );
            continue;
        }
        let placement = match (is_remote(o), selection.placement) {
            (Some(remote), None) => Some(remote.clone()),
            (Some(Placement::Remote { worker, .. }), Some(p)) => {
                out.push(
                    Problem::error(
                        codes::PLACEMENT,
                        format!(
                            "{name} runs in the Worker {worker}, which sent its declaration; \
                             leave its placement out, not {}",
                            p.as_str()
                        ),
                    )
                    .at_path(format!("{at}.placement")),
                );
                None
            }
            (_, Some(p)) => {
                let p = p.placement();
                if d.placement.allows(&p) && o.placements.allows(&p) {
                    Some(p)
                } else {
                    let offered: Vec<&str> = o
                        .placements
                        .allowed
                        .iter()
                        .filter(|a| d.placement.allows(a))
                        .map(Placement::kind)
                        .collect();
                    out.push(
                        Problem::error(
                            codes::PLACEMENT,
                            format!(
                                "{name} cannot run {} here: it is offered {}",
                                p.kind(),
                                offered.join(" or ")
                            ),
                        )
                        .at_path(format!("{at}.placement")),
                    );
                    None
                }
            }
            (None, None) => o
                .placements
                .allowed
                .iter()
                .find(|a| d.placement.allows(a))
                .cloned(),
        };
        let options = match pigeon_kit::options::resolve(&d.options, &options_value(selection)) {
            Ok(m) => Some(m),
            Err(p) => {
                out.extend(p.under(&format!("{at}.options")));
                None
            }
        };
        for dep in &d.depends {
            let need = match dep.parsed() {
                Ok(r) => r,
                Err(p) => {
                    out.extend(p);
                    continue;
                }
            };
            let have = picked.get(dep.name.as_str()).map(|(_, v)| v);
            if !have.is_some_and(|v| need.matches(v)) {
                let you = match have {
                    Some(v) => format!("it is at {v}"),
                    None => "it is not on".into(),
                };
                out.push(
                    Problem::error(
                        codes::NEEDS,
                        format!(
                            "{name} needs {} {} on beside it; {you}",
                            dep.name, dep.requirement
                        ),
                    )
                    .at_path(at.clone())
                    .with("needs", dep.name.as_str()),
                );
            }
        }
        if let (Some(placement), Some(options)) = (placement, options) {
            let worker = match &placement {
                Placement::Inline => record
                    .worker
                    .clone()
                    .or_else(|| pigeon_spaces::check::worker_for(record)),
                Placement::OwnWorker => Some(own_worker_name(&record.id, name)),
                Placement::Remote { worker, .. } => Some(worker.clone()),
            };
            entries.push(Entry {
                name: (*name).to_owned(),
                version: *version,
                build: d.version,
                placement,
                worker,
                options,
                tools: d.tools.clone(),
            });
        }
    }
    out.check()?;
    Ok(Resolved {
        space: record.id.clone(),
        home: record.is_home(),
        entries,
    })
}

fn options_value(selection: &pigeon_spaces::Selection) -> Value {
    Value::Object(selection.options.clone())
}

/// The tools each resolved space runs, as `spaces.federation::reach` takes them.
pub fn offers(resolved: &[Resolved]) -> federation::Offers {
    resolved
        .iter()
        .map(|r| {
            let tools = r
                .entries
                .iter()
                .flat_map(|e| {
                    e.tools.iter().map(|t| federation::Offered {
                        capability: e.name.clone(),
                        tool: t.clone(),
                    })
                })
                .collect();
            (r.space.clone(), tools)
        })
        .collect()
}

/// One capability in the view, with the tools the caller may call, addressed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    /// The component name.
    pub name: String,
    /// The version the space is served.
    pub version: Version,
    /// `inline`, `own_worker` or `remote`.
    pub placement: String,
    /// `space:capability.tool`, sorted.
    pub tools: Vec<String>,
}

/// One space in the view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpaceView {
    /// The space's id: the `space` of every address under it.
    pub space: String,
    /// How the connection reaches it.
    pub via: Via,
    /// The person's role there.
    pub role: Role,
    /// The capabilities with at least one tool the caller may call, by name.
    pub capabilities: Vec<Seen>,
}

/// One catalogue across the spaces a caller reaches: `federated_instances` as a list of spaces,
/// and the patched `instance` argument as each address's space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    /// The connection's space.
    pub source: String,
    /// The spaces, in the order `reach` gave them.
    pub spaces: Vec<SpaceView>,
}

/// The view `reach` gives over what each space runs: a space the reach names but no
/// resolution covers is left out, and so is every tool the reach does not list.
pub fn view(resolved: &[Resolved], reach: &Reach) -> View {
    let mut spaces = Vec::new();
    for reached in &reach.spaces {
        let Some(r) = resolved.iter().find(|r| r.space == reached.space) else {
            continue;
        };
        let capabilities: Vec<Seen> = r
            .entries
            .iter()
            .filter_map(|e| {
                let mut tools: Vec<String> = e
                    .tools
                    .iter()
                    .map(|t| format!("{}.{}", e.name, t.name))
                    .filter(|t| reached.tools.contains(t))
                    .map(|t| format!("{}:{t}", r.space))
                    .collect();
                tools.sort();
                (!tools.is_empty()).then(|| Seen {
                    name: e.name.clone(),
                    version: e.version,
                    placement: e.placement.kind().to_owned(),
                    tools,
                })
            })
            .collect();
        spaces.push(SpaceView {
            space: r.space.clone(),
            via: reached.via,
            role: reached.role,
            capabilities,
        });
    }
    View {
        source: reach.source.clone(),
        spaces,
    }
}

/// One row of an offer, as `capabilities_versions` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// The component name.
    pub name: String,
    /// The build's version.
    pub version: Version,
    /// Every version it serves, newest first.
    pub serves: Vec<Version>,
    /// `linked` (a crate the host links) or `remote` (declared by another Worker).
    pub source: String,
    /// The placements a space may give it: `inline`, `own_worker`, `remote`.
    pub placements: Vec<String>,
    /// For a remote one, its Worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Only the home space may turn it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub home_only: bool,
}

/// The offer, one row per entry, by name and newest version first.
pub fn listing(offer: &Offer) -> Vec<Row> {
    let mut rows: Vec<Row> = offer
        .entries
        .iter()
        .map(|o| {
            let d = &o.declaration;
            let remote = is_remote(o);
            Row {
                name: d.name.clone(),
                version: d.version,
                serves: d.served(),
                source: if remote.is_some() { "remote" } else { "linked" }.into(),
                placements: o
                    .placements
                    .allowed
                    .iter()
                    .filter(|p| remote.is_some() || d.placement.allows(p))
                    .map(|p| p.kind().to_owned())
                    .collect(),
                worker: match remote {
                    Some(Placement::Remote { worker, .. }) => Some(worker.clone()),
                    _ => None,
                },
                home_only: d.placement.home_only || o.placements.home_only,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name).then(b.version.cmp(&a.version)));
    rows
}

/// What `spaces.catalogue` is: its tools, writes, options and problems.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        NAME,
        "What a space runs, resolved, and one view across the spaces a caller reaches",
        pigeon_kit::version!(),
    )
    .depends("spaces", "^0.1")
    .depends("spaces.federation", "^0.1")
    .tool(
        tool("resolve")
            .read()
            .describe("What a space runs on a host: version per pin, placement, settings, tools")
            .input(json!({
                "type": "object",
                "required": ["offer", "record"],
                "properties": {"offer": {"type": "object"}, "record": {"type": "object"}}
            })),
    )
    .tool(
        tool("view")
            .read()
            .describe("One catalogue across the spaces a caller reaches, tools addressed")
            .input(json!({
                "type": "object",
                "required": ["resolved", "reach"],
                "properties": {"resolved": {"type": "array"}, "reach": {"type": "object"}}
            })),
    )
    .tool(
        tool("listing")
            .read()
            .describe("What a host offers: each capability's versions and placements")
            .input(json!({
                "type": "object",
                "required": ["offer"],
                "properties": {"offer": {"type": "object"}}
            })),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `spaces.catalogue` as a pure capability.
pub struct Catalogue;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveArgs {
    offer: Offer,
    record: Record,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewArgs {
    resolved: Vec<Resolved>,
    reach: Reach,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListingArgs {
    offer: Offer,
}

impl Pure for Catalogue {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "resolve" => {
                let a: ResolveArgs = args(input)?;
                output(&resolve(&a.offer, &a.record)?)
            }
            "view" => {
                let a: ViewArgs = args(input)?;
                output(&view(&a.resolved, &a.reach))
            }
            "listing" => {
                let a: ListingArgs = args(input)?;
                output(&json!({ "rows": listing(&a.offer) }))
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
