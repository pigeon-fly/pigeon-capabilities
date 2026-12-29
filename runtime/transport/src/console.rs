//! What the command line and the Worker's console agree on: the executor's snapshot of the
//! account that a proposal is planned against, and the plain-text bindings a bundle's digest
//! covers; what a proposal sends and how a plan is shown across the two (a dry plan, a
//! refusal); and the compatibility file beside a release.

use std::collections::BTreeMap;

use pigeon_cloud_cloudflare::machine::executor::space_binding;
use pigeon_cloud_cloudflare::machine::run::{digest_with, texts};
use pigeon_kit::Digest;
use pigeon_kit::declare::{Offer, Placement};
use pigeon_spaces_host::Read;
use pigeon_spaces_plan::host::proposal::Inputs;
use pigeon_spaces_plan::host::{HostPlan, HostStep};
use serde::{Deserialize, Serialize};

/// The environment variable holding a proposer key, when the session's proxy does not
/// inject it.
pub const PROPOSE_KEY_ENV: &str = "PIGEON_PROPOSE_KEY";

/// How a proposer key starts: the runtime's, then the first borrower's own (still taken). A
/// key is the first of these and 32 random bytes, base64url; it is kept by its SHA-256.
pub const PROPOSER_PREFIXES: &[&str] = &["pgp_", "wbp_"];

/// Where a space's console answers its status: the Worker's version and routes, and the
/// newest proposals' outcomes (read with a proposer key, `pigeon status`).
pub const STATUS_PATH: &str = "/_pigeon/console/status";

/// Where the command line asks the executor to read the account again, looking for zones a
/// proposal will name that the space's record does not yet (`{"zones": [...]}`).
pub const READ_PATH: &str = "/_pigeon/console/read";

/// Where a proposer asks the console what it would plan for a proposal's inputs, storing
/// nothing (a dry run: [`PlanAsked`] in, a [`PlanView`] out). Answered for the same keys as a
/// proposal.
pub const PLAN_PATH: &str = "/_pigeon/console/plan";

/// What a console's status lists under `features`, beyond what worker 0.4.0 answered: it
/// reads a proposal's `read_at_ms` ([`Submission`]) ...
pub const FEATURE_READ_AT: &str = "read_at_ms";
/// ... and answers the dry plan at [`PLAN_PATH`] ...
pub const FEATURE_PLAN: &str = "plan";
/// ... and takes a capability write's subject as a proposal at [`WRITE_PATH`].
pub const FEATURE_WRITES: &str = "writes";

/// Where a proposer proposes a capability write's subject ([`WriteSubmission`]) in place of a
/// host plan: `<space>:buckets.hydrate.start` with its job. The console checks it against what
/// the runtime carries and the capability's own check, files it with `approvals` and waits
/// for the owner's passkey.
pub const WRITE_PATH: &str = "/_pigeon/console/proposals/write";

/// What a capability write's proposal sends ([`WRITE_PATH`]): one subject, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteSubmission {
    pub subject: pigeon_kit::change::Subject,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The subjects approved with it, in order (0.21.12): only a write that asks for them
    /// takes any (`buckets.dehydrate.start` and its `content.dehydrate.<mode>`). Left out
    /// when empty, so a submission without them reads and digests as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<pigeon_kit::change::Subject>,
}

/// Secrets entered with the passkey (plan.md B2): `web.console::host::secrets`'
/// `SECRET_PROPOSE` and `SECRET_PUT`, and the status's `secrets`.
pub const FEATURE_SECRET: &str = "secret";
/// Delegation grants hosted (plan.md B7): `web.console::host::grants`' `GRANTS` and a
/// delegate's approval under a grant (`approve_delegated_path`), and the status's `grants` and
/// each proposal's `held`.
pub const FEATURE_DELEGATED: &str = "delegated";
/// Secrets for a headless console (plan.md F2): `SECRET_PROPOSE` and `SECRET_PUT` answered
/// there, the hash approved from an approver's console through federation.
pub const FEATURE_SECRET_REMOTE: &str = "secret_remote";
/// A proposer proposes a stopped or idle run's continuation from its checkpoint (plan.md I2):
/// `web.console::host::imports`' `RUN_RESTART` answered for a proposer key, as the console's
/// Restart is for the owner (`pigeon hydrate restart`).
pub const FEATURE_RESTART: &str = "restart";
/// Bucket imports (plan.md S4): `web.console::host::copies`' `COPY_STATUS`, `COPY_STOP`,
/// `COPY_RESUME` and `COPY_ABANDON` answered for a proposer key, and `buckets.import.start`
/// run by the executor (`pigeon import`).
pub const FEATURE_IMPORT: &str = "import";
/// `web.console::host::copies`' `COPY_COMPARE`: an ended import's buckets compared again
/// (`pigeon import compare`).
pub const FEATURE_IMPORT_COMPARE: &str = "import_compare";
/// A retry of an ended import into its temporary bucket (`buckets.import` 0.1.8,
/// `retry_of`): the executor checks the bucket instead of creating it (`pigeon import retry`),
/// and the console's `COPY_RETRY` proposes one for the owner.
pub const FEATURE_IMPORT_RETRY: &str = "import_retry";
/// A space's git host in Artifacts (plan.md A2, A5): git tokens at [`crate::git::TOKEN_PATH`]
/// and landings at [`crate::git::LAND_PATH`].
pub const FEATURE_GIT: &str = "git";
/// A read asked at [`READ_PATH`] with `artifacts` reads the space's Artifacts as the record's
/// own, so a proposal moving the repository there can be planned (plan.md A3).
pub const FEATURE_READ_ARTIFACTS: &str = "read_artifacts";
/// Reads of the space's bound buckets under a read grant (plan.md Q): `buckets.read.grant`
/// and `revoke` run by the executor, and [`crate::buckets`]' routes answered for a proposer
/// key (`pigeon bucket`).
pub const FEATURE_BUCKET_READ: &str = "bucket_read";
/// Bucket exports into Backblaze B2: `buckets.export.start` and `stop` run by the space's
/// `Importer`, and `web.console::host::exports`' `EXPORT_STATUS`, `EXPORT_STOP` and
/// `EXPORT_RESUME` answered for a proposer key (`pigeon export`).
pub const FEATURE_EXPORT: &str = "export";
/// Dehydrates (0.21.12): `buckets.dehydrate.start` with its `content.dehydrate.<mode>` write
/// (a [`WriteSubmission`]'s `also`) and `stop` run by the space's `Importer`, and
/// `web.console::host::dehydrate`'s routes answered for a proposer key (`pigeon dehydrate`).
pub const FEATURE_DEHYDRATE: &str = "dehydrate";
/// Transcodes: `media.transcode.start` and `stop` run by the space's `Importer` and `Transcoder`
/// objects, and `web.console::host::transcodes`' routes answered for a proposer key (`pigeon
/// transcode`).
pub const FEATURE_TRANSCODE: &str = "transcode";
/// The space's own app: `apps.publish.identity` and `start` run by the executor, and
/// [`crate::apps::APPS_STATUS`] answered for a proposer key (`pigeon app`).
pub const FEATURE_APPS: &str = "apps";
/// Hydrate failures and their retry (0.22.1): `web.console::host::imports`' `RUN_FAILURES`
/// and `RUN_RETRY` answered for a proposer key (`pigeon hydrate failures`, `retry`), and
/// `buckets.hydrate` 0.5.6's named keys looked for first, sharded, and missing scans.
pub const FEATURE_HYDRATE_RETRY: &str = "hydrate_retry";
/// A dehydrated original's lighter copy (0.23.4): `buckets::KeyAsk::lighter` and
/// `buckets::BytesAsk::lighter` taken, and the `410` of one naming its copy (`pigeon bucket
/// head`, `read`, `get`).
pub const FEATURE_LIGHTER: &str = "lighter_copy";
/// Every feature this build's console has, as its status lists them.
pub const FEATURES: &[&str] = &[
    FEATURE_READ_AT,
    FEATURE_PLAN,
    FEATURE_WRITES,
    FEATURE_SECRET,
    FEATURE_DELEGATED,
    FEATURE_SECRET_REMOTE,
    FEATURE_RESTART,
    FEATURE_IMPORT,
    FEATURE_IMPORT_COMPARE,
    FEATURE_IMPORT_RETRY,
    FEATURE_GIT,
    FEATURE_READ_ARTIFACTS,
    FEATURE_BUCKET_READ,
    FEATURE_EXPORT,
    FEATURE_DEHYDRATE,
    FEATURE_TRANSCODE,
    FEATURE_APPS,
    FEATURE_HYDRATE_RETRY,
    FEATURE_LIGHTER,
];

/// The file beside a release's bundle (`runtime/releases/<v>/compat.json`; never in the
/// bundle, since `release.json` takes no other key) naming the Workers whose planning that
/// release's command line shares ([`Compat`]).
pub const COMPAT_FILE: &str = "compat.json";

/// What a release's [`COMPAT_FILE`] says: the live Worker versions that plan a proposal as
/// this release's command line does (the same planning crates), so a proposal it makes
/// against one of them is not refused for its digest. Always holds the release itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compat {
    pub plans_from: Vec<String>,
}

impl Compat {
    /// Reads the file's bytes.
    pub fn parse(bytes: &[u8]) -> Result<Compat, String> {
        serde_json::from_slice(bytes).map_err(|e| format!("{COMPAT_FILE} does not read: {e}"))
    }

    /// Whether Worker `version` plans as this release's command line does.
    pub fn plans_like(&self, version: &str) -> bool {
        self.plans_from.iter().any(|v| v == version)
    }
}

/// What a proposal sends: spaces.plan's `Submitted` and, to a console whose status lists
/// [`FEATURE_READ_AT`], the `read_at_ms` of the read the command line planned against, so a
/// refusal says whether the read moved or the planning differs. Sent without it to a console
/// that does not list it (`Submitted` takes no other key there).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub inputs: Inputs,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at_ms: Option<i64>,
}

/// What the dry plan ([`PLAN_PATH`]) takes: a proposal without its digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanAsked {
    pub inputs: Inputs,
}

/// A plan as a console shows it to the command line, in its dry plan and in the refusal of a
/// proposal planned otherwise: who planned it and against which read, the inline versions it
/// planned with, each step's kind, digest and line, the publishes' counts, the approval's
/// bundle and the route table. Enough to tell two plans apart; never a value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanView {
    /// The runtime version that planned it.
    pub worker: String,
    /// The read of the account it was planned against.
    #[serde(default)]
    pub read_at_ms: Option<i64>,
    /// The inline capabilities' versions it planned with (a release's, plan.md D1).
    #[serde(default)]
    pub inline: BTreeMap<String, String>,
    pub digest: String,
    #[serde(default)]
    pub steps: Vec<StepView>,
    #[serde(default)]
    pub publish: Vec<PublishView>,
    #[serde(default)]
    pub approval_bundle: String,
    #[serde(default)]
    pub routes: String,
    #[serde(default)]
    pub stopped: bool,
    /// How many steps change something.
    #[serde(default)]
    pub changes: usize,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One step of a [`PlanView`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepView {
    pub kind: String,
    /// [`step_digest`].
    pub digest: String,
    pub line: String,
}

/// A publish step's counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishView {
    pub site: String,
    pub bucket: String,
    pub put: usize,
    pub delete: usize,
}

impl PlanView {
    /// `plan` as runtime `worker` planned it with `offer`, against the read of `read_at_ms`.
    pub fn of(worker: &str, read_at_ms: Option<i64>, plan: &HostPlan, offer: &Offer) -> Self {
        PlanView {
            worker: worker.to_owned(),
            read_at_ms,
            inline: inline_versions(offer),
            digest: plan.digest.clone(),
            steps: plan
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| StepView {
                    kind: s.kind().to_owned(),
                    digest: step_digest(s),
                    line: plan.lines.get(i).cloned().unwrap_or_else(|| s.line()),
                })
                .collect(),
            publish: plan
                .steps
                .iter()
                .filter_map(|s| match s {
                    HostStep::Publish(p) => Some(PublishView {
                        site: p.site.clone(),
                        bucket: p.bucket.clone(),
                        put: p.put.len(),
                        delete: p.delete.len(),
                    }),
                    _ => None,
                })
                .collect(),
            approval_bundle: plan.approval.bundle.clone(),
            routes: plan.routes.clone(),
            stopped: plan.stopped,
            changes: plan.changes().count(),
            notes: plan.notes.clone(),
        }
    }
}

/// A step's digest, over the step as planned (its canonical JSON): two plans' steps with the
/// same digest are the same step.
pub fn step_digest(step: &HostStep) -> String {
    match Digest::of_typed("host.step", step) {
        Ok(d) => d.to_string(),
        Err(_) => Digest::of_text("host.step", &format!("{step:?}")).to_string(),
    }
}

/// The capabilities `offer` runs inline, by name, at their versions (a `release.json`'s
/// `inline`).
pub fn inline_versions(offer: &Offer) -> BTreeMap<String, String> {
    offer
        .entries
        .iter()
        .filter(|e| e.placements.allowed.contains(&Placement::Inline))
        .map(|e| {
            (
                e.declaration.name.clone(),
                e.declaration.version.to_string(),
            )
        })
        .collect()
}

/// The executor's last read of the account, which `propose` plans against.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub read: Read,
    pub read_at_ms: i64,
}

/// The plain-text bindings a space's Worker is uploaded with: its forward destination, and
/// the record and settings as `PIGEON_SPACE`.
pub fn space_texts(
    forward_to: Option<&str>,
    record: &str,
    settings: &str,
) -> Vec<(String, String)> {
    texts(forward_to, Some(&space_binding(record, settings)))
}

/// The digest of a bundle's modules uploaded with `texts`.
pub fn bundle_digest<'a>(
    modules: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    texts: &[(String, String)],
) -> String {
    digest_with(modules, texts)
}
