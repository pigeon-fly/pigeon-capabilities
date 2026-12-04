//! The model of the platform: its parts, Workers, hostnames, links, outside services and
//! resources, as the host builds it from the sources and records, and the allow-listed public
//! view of it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scan::{RouteKind, ToolCall};

/// One source file, by its path from the repository root.
#[derive(Deserialize, Clone, Debug)]
pub struct Source {
    /// Its path from the repository root.
    pub path: String,
    /// Its text.
    pub text: String,
}

/// The platform, as its code and capabilities describe it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Model {
    /// The capabilities, then the building blocks.
    pub parts: Vec<Part>,
    /// Source modules and their live hosting, for the authenticated inventory.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inventory: Vec<Value>,
    pub workers: Vec<Worker>,
    pub hostnames: Vec<Hostname>,
    /// How the Workers reach each other: service bindings, and Durable Objects another Worker
    /// hosts.
    pub links: Vec<Link>,
    /// Services outside the platform's Workers, from the capabilities' footprints.
    pub externals: Vec<Dependency>,
    pub resources: Resources,
    /// The versions the hosted capabilities declare, by name, without changelogs.
    pub versions: Vec<VersionRow>,
    /// How many files it was read from, and a digest of them.
    pub files: usize,
    pub digest: String,
    /// The commit it was built from (`PIGEON_COMMIT` at build time); empty for a local build.
    pub commit: String,
    /// Set only on one instance's own architecture (the host's instance model): the instance it
    /// describes. Absent from the platform's, so `/architecture.json` is unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<InstanceRef>,
    /// How each route checks its caller, as declared beside it. Not in the public view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub route_kinds: Vec<RouteKind>,
    /// Which Worker calls which other Worker's MCP tools. Not in the public view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

/// The instance an instance's own architecture describes.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct InstanceRef {
    pub id: String,
    pub title: String,
    pub home: bool,
}

/// One declared component's version, as the architecture shows it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct VersionRow {
    /// The component's name, such as `instances.site_worker`.
    pub name: String,
    /// Its kind, such as `capability`.
    pub kind: String,
    /// The newest version this build serves.
    pub version: String,
    /// The Worker that serves it.
    pub worker: String,
}

/// A capability or a building block.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Part {
    pub name: String,
    /// A capability, rather than a building block.
    pub capability: bool,
    pub summary: String,
    /// A capability's MCP tools; a block's public functions and types.
    pub interface: Vec<String>,
    /// The blocks and capabilities it is built from.
    pub calls: Vec<String>,
    pub permissions: Vec<String>,
    /// The hosting Worker's bindings and queues (from its wrangler.toml) its code names.
    pub bindings: Vec<String>,
}

/// A Worker of the platform.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Worker {
    /// Its script name, such as `pigeon-sites`.
    pub name: String,
    /// Its name in ci/workers.toml, such as `sites`; none for a Worker the map does not list.
    pub lane: Option<String>,
    /// The CI job that deploys it.
    pub deploy_job: Option<String>,
    /// The steps that run after it deploys.
    pub after: Vec<String>,
    /// Where its facts were read from.
    pub source: String,
    pub workers_dev: bool,
    pub routes: Vec<String>,
    pub tools: Vec<String>,
    /// `fetch`, `queue`, `scheduled`.
    pub handlers: Vec<String>,
    pub secrets: Vec<String>,
    /// The Cron Triggers in its wrangler.toml.
    pub crons: Vec<String>,
    /// Its service bindings.
    pub services: Vec<Service>,
    /// Its Durable Object bindings, with the Worker that hosts each class.
    pub objects: Vec<WorkerObject>,
    /// Its container classes.
    pub containers: Vec<String>,
    /// The queues it produces to or consumes.
    pub queues: Vec<QueueUse>,
    /// The Worker whose `/mcp` serves these tools, when it is not this one.
    pub merged_into: Option<String>,
    /// The capabilities it runs.
    pub uses: Vec<String>,
    /// The capability that publishes it, for a Worker with no code of its own.
    pub published_by: Option<String>,
}

/// A Durable Object binding of a Worker.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct WorkerObject {
    pub binding: String,
    pub class: String,
    /// The script of the Worker that hosts the class.
    pub owner: String,
}

/// A queue a Worker produces to or consumes.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct QueueUse {
    pub queue: String,
    /// `produces` or `consumes`.
    pub role: String,
}

/// One Worker reaching another.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Link {
    pub from: String,
    pub to: String,
    /// The binding's name, and for an object its class.
    pub via: String,
    /// `service binding` or `Durable Object`.
    pub kind: String,
}

/// A service outside the platform's Workers.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Dependency {
    pub name: String,
    pub kind: String,
    pub detail: String,
    /// The capability that depends on it.
    pub by: String,
    /// Where it runs: `account`, `outside` or `container`; empty when undeclared.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// The service it is reached through, by name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub through: String,
    /// What the platform sends it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub out: String,
    /// What it sends the platform.
    #[serde(rename = "in", skip_serializing_if = "String::is_empty")]
    pub inbound: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Hostname {
    pub host: String,
    pub worker: String,
    /// The capability that serves it.
    pub by: String,
    /// The service tokens Access admits; empty when public.
    pub access: Vec<String>,
    /// Set only in the public view, where `access` is cleared: the host is behind Access.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub behind_access: bool,
    /// Paths on it Access lets everyone through.
    pub public_paths: Vec<String>,
    /// Where it redirects to, when the host answers only with a redirect (an instance record's
    /// `redirects`); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Resources {
    pub zone: Option<String>,
    pub secrets: Vec<String>,
    pub queues: Vec<String>,
    pub repos: Vec<String>,
    pub mirrors: Vec<String>,
    /// Durable Objects, as `BINDING (Class)`, from wrangler.toml.
    pub objects: Vec<String>,
    /// Containers, as `Class (image key: image)`, from wrangler.toml.
    pub containers: Vec<String>,
    /// AI gateways, by ID.
    pub gateways: Vec<String>,
    /// Every permission a minted token can hold.
    pub permissions: Vec<String>,
    /// Bindings and queues wrangler.toml declares that no code names: drift to remove.
    pub unused: Vec<String>,
    /// R2 buckets: set only on one instance's own architecture (its sites' bucket), so the
    /// platform's model and `/architecture.json` are unchanged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<String>,
}

/// The part of the model fit for the public apex. It is an allow-list: each field is copied by
/// name, so a field added to the model later stays out until it is added here. It holds no
/// Access token names, permissions, repositories, mirrors, source paths or external details.
pub fn public(m: &Model) -> Model {
    let zone = m.resources.zone.clone();
    let on_zone = |host: &str| {
        zone.as_deref().is_some_and(|z| {
            host.eq_ignore_ascii_case(z)
                || host
                    .to_ascii_lowercase()
                    .ends_with(&format!(".{}", z.to_ascii_lowercase()))
        })
    };
    Model {
        parts: m
            .parts
            .iter()
            .map(|p| Part {
                name: p.name.clone(),
                capability: p.capability,
                summary: p.summary.clone(),
                interface: p.interface.clone(),
                calls: p.calls.clone(),
                permissions: Vec::new(),
                bindings: Vec::new(),
            })
            .collect(),
        workers: m
            .workers
            .iter()
            .map(|w| Worker {
                name: w.name.clone(),
                lane: w.lane.clone(),
                deploy_job: w.deploy_job.clone(),
                after: w.after.clone(),
                source: String::new(),
                workers_dev: w.workers_dev,
                routes: w.routes.clone(),
                tools: w.tools.clone(),
                handlers: w.handlers.clone(),
                secrets: w.secrets.clone(),
                crons: w.crons.clone(),
                services: w.services.clone(),
                objects: w.objects.clone(),
                containers: w.containers.clone(),
                queues: w.queues.clone(),
                merged_into: w.merged_into.clone(),
                uses: w.uses.clone(),
                published_by: w.published_by.clone(),
            })
            .collect(),
        hostnames: m
            .hostnames
            .iter()
            .filter(|h| on_zone(&h.host))
            .map(|h| Hostname {
                host: h.host.clone(),
                worker: h.worker.clone(),
                by: h.by.clone(),
                access: Vec::new(),
                behind_access: h.behind_access || !h.access.is_empty(),
                public_paths: h.public_paths.clone(),
                redirect: h.redirect.clone(),
            })
            .collect(),
        links: m.links.clone(),
        externals: m
            .externals
            .iter()
            .map(|e| Dependency {
                name: e.name.clone(),
                kind: e.kind.clone(),
                detail: String::new(),
                by: e.by.clone(),
                place: String::new(),
                through: String::new(),
                out: String::new(),
                inbound: String::new(),
            })
            .collect(),
        resources: Resources {
            zone: m.resources.zone.clone(),
            secrets: m.resources.secrets.clone(),
            queues: m.resources.queues.clone(),
            repos: Vec::new(),
            mirrors: Vec::new(),
            objects: m.resources.objects.clone(),
            containers: m.resources.containers.clone(),
            gateways: m.resources.gateways.clone(),
            permissions: Vec::new(),
            unused: Vec::new(),
            buckets: Vec::new(),
        },
        inventory: Vec::new(),
        versions: m.versions.clone(),
        files: m.files,
        digest: m.digest.clone(),
        commit: m.commit.clone(),
        instance: None,
        route_kinds: Vec::new(),
        tool_calls: Vec::new(),
    }
}

/// The public view as the apex's drawing draws it: [`public`], with where each service runs
/// and what it is reached through, so services sit in the right row. Never served as JSON:
/// `/architecture.json` stays [`public`]'s.
pub fn public_drawable(m: &Model) -> Model {
    let mut shown = public(m);
    for e in &mut shown.externals {
        if let Some(full) = m.externals.iter().find(|x| x.name == e.name) {
            e.place.clone_from(&full.place);
            e.through.clone_from(&full.through);
        }
    }
    shown
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Service {
    pub binding: String,
    /// The bound Worker's script name.
    pub service: String,
}
