//! Running a host's plan, the parts that do no I/O: how a run was authorized
//! ([`Authorization`]), whether a plan made again is the approved one and may run
//! ([`check_approved`]), the order its steps run in ([`in_order`]), and the Worker bundle it
//! uploads ([`BundleRef`]). The host runs each step against its provider. Moved from the
//! hosts' own `apply.rs` (plan.md, "H: hosts as data", H1).

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{HostPlan, HostStep};
use crate::codes;
use crate::step::Step;

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::RUN, message))
}

/// How a plan was authorized to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Authorization {
    /// An apply on a long-lived key a person holds: a host's stand-up, before there is an
    /// executor to approve anything.
    Bootstrap,
    /// A plan the owner approved with a passkey, applied by the executor on a key minted for
    /// it.
    Approved {
        proposal: String,
        digest: String,
        person: String,
    },
}

impl Authorization {
    /// What it is, in words; `bootstrap` names the key a bootstrap runs on.
    pub fn words(&self, bootstrap: &str) -> String {
        match self {
            Authorization::Bootstrap => format!("bootstrap, on {bootstrap}"),
            Authorization::Approved {
                proposal, person, ..
            } => format!("proposal {proposal}, approved by {person}'s passkey"),
        }
    }

    /// Whether it authorizes `plan`: an approval only for the digest it names.
    pub fn check(&self, plan: &HostPlan) -> Result<(), Problems> {
        match self {
            Authorization::Bootstrap => Ok(()),
            Authorization::Approved { digest, .. } if *digest == plan.digest => Ok(()),
            Authorization::Approved { digest, .. } => Err(problem(format!(
                "the approval is for plan {digest}, not {}",
                plan.digest
            ))),
        }
    }
}

/// Whether `fresh` (planned now) has the digest `approved` and can run: it is not stopped.
pub fn check_approved(approved: &str, fresh: &HostPlan) -> Result<(), Problems> {
    if approved != fresh.digest {
        return Err(problem(format!(
            "the plan changed since it was made (approved {approved}, now {}): the account, the \
             record, the site or the Worker differ; plan again",
            fresh.digest
        )));
    }
    if fresh.stopped {
        return Err(problem(format!(
            "the plan is stopped: {}",
            fresh
                .lines
                .iter()
                .filter(|l| l.starts_with("stop"))
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    Ok(())
}

/// The steps of `plan` that change something, in the order they run: as planned, but the
/// upload of `upload_last` (the Worker running the apply, which replaces itself) last.
pub fn in_order<'a>(plan: &'a HostPlan, upload_last: Option<&str>) -> Vec<&'a HostStep> {
    let is_own = |s: &HostStep| {
        matches!(
            (s, upload_last),
            (HostStep::Space(Step::UploadWorker { name, .. }), Some(own)) if name == own
        )
    };
    let mut steps: Vec<&HostStep> = plan.changes().filter(|s| !is_own(s)).collect();
    steps.extend(plan.changes().filter(|s| is_own(s)).take(1));
    steps
}

/// The Worker bundle's files, in upload order: `index.js` (the main module) and
/// `index_bg.wasm`.
pub const BUNDLE_FILES: &[(&str, &str)] = &[
    ("index.js", "application/javascript+module"),
    ("index_bg.wasm", "application/wasm"),
];

/// A release's own description, a third module after [`BUNDLE_FILES`] (plan.md, D1): the
/// runtime's version and the version of each capability its Worker runs inline. Uploaded as a
/// text module nothing imports; the pinned digest covers it as it covers the others.
pub const RELEASE_FILE: (&str, &str) = ("release.json", "text/plain");

/// The content type a bundle's module `name` is uploaded as, if it is one.
pub fn content_type(name: &str) -> Option<&'static str> {
    BUNDLE_FILES
        .iter()
        .chain(std::iter::once(&RELEASE_FILE))
        .find(|(n, _)| *n == name)
        .map(|(_, t)| *t)
}

/// What a release carries ([`RELEASE_FILE`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    /// The runtime's version (`pigeon-runtime-worker`'s).
    pub version: String,
    /// Each capability its Worker runs inline, by name, at its version.
    pub inline: BTreeMap<String, String>,
}

impl Release {
    /// Reads the file's bytes.
    pub fn parse(bytes: &[u8]) -> Result<Release, Problems> {
        serde_json::from_slice(bytes)
            .map_err(|e| problem(format!("{} does not read: {e}", RELEASE_FILE.0)))
    }

    /// The file's text: pretty JSON and a newline, as a release folder keeps it.
    pub fn text(&self) -> String {
        let mut t = serde_json::to_string_pretty(self).unwrap_or_default();
        t.push('\n');
        t
    }
}

/// One module of the bundle, by its bytes' SHA-256 (where it is staged).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRef {
    pub name: String,
    pub content_type: String,
    pub sha256: String,
}

/// The Worker bundle a plan uploads: its modules by hash and, when it is staged for an
/// executor, its digest (the plan's `bundle`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub modules: Vec<ModuleRef>,
}

/// The digest of a bundle: every module's name and bytes, in order, and the plain-text value
/// it is uploaded with (a forward destination) when there is one.
pub fn bundle_digest<'a>(
    modules: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    forward_to: Option<&str>,
) -> String {
    let mut h = Sha256::new();
    for (name, bytes) in modules {
        h.update(name.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_be_bytes());
        h.update(bytes);
    }
    if let Some(f) = forward_to {
        h.update(b"\0FORWARD_TO\0");
        h.update(f.as_bytes());
    }
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// Whether `bytes` are what was staged as `sha256`.
pub fn check_staged(sha256: &str, bytes: &[u8]) -> Result<(), Problems> {
    if pigeon_web::publish::sha256_hex(bytes) != sha256 {
        return Err(problem(format!(
            "the object staged as {sha256} is not those bytes"
        )));
    }
    Ok(())
}

impl BundleRef {
    /// Whether its modules are [`BUNDLE_FILES`], in order, then perhaps [`RELEASE_FILE`].
    pub fn check_files(&self) -> Result<(), Problems> {
        let names: Vec<&str> = self.modules.iter().map(|m| m.name.as_str()).collect();
        let want: Vec<&str> = BUNDLE_FILES.iter().map(|(n, _)| *n).collect();
        let mut with_release = want.clone();
        with_release.push(RELEASE_FILE.0);
        if names != want && names != with_release {
            return Err(problem(format!(
                "the bundle is {names:?}, not {want:?} (and perhaps {})",
                RELEASE_FILE.0
            )));
        }
        Ok(())
    }

    /// The digest its loaded modules make with `forward_to`; refused when it names another.
    pub fn check_loaded<'a>(
        &self,
        modules: impl IntoIterator<Item = (&'a str, &'a [u8])>,
        forward_to: Option<&str>,
    ) -> Result<String, Problems> {
        let d = bundle_digest(modules, forward_to);
        match &self.digest {
            Some(want) if *want != d => Err(problem(format!(
                "the bundle's modules make {d}, not {want}"
            ))),
            _ => Ok(d),
        }
    }
}
