//! The git proxy's rules: `/git/{namespace}/{repo}.git/` in front of the source repository. A
//! request is routed exactly, nothing decoded; each ref update of a push is checked before
//! anything is sent on; a CI job's fetch reaches only its own commit. Pure: the host streams
//! the bodies, mints the git tokens and asks `policy` for each update's decision.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// The all-zero id: no commit (a created or deleted ref's other side).
pub const ZERO: &str = "0000000000000000000000000000000000000000";

/// A git smart-HTTP service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    /// Fetches.
    UploadPack,
    /// Pushes.
    ReceivePack,
}

impl Service {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Service::UploadPack => "git-upload-pack",
            Service::ReceivePack => "git-receive-pack",
        }
    }

    fn from_name(s: &str) -> Option<Service> {
        match s {
            "git-upload-pack" => Some(Service::UploadPack),
            "git-receive-pack" => Some(Service::ReceivePack),
            _ => None,
        }
    }
}

/// A request the proxy forwards: a service's refs, or a call to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "call", content = "service")]
pub enum Call {
    /// `GET info/refs?service=…`.
    Refs(Service),
    /// `POST <service>`.
    Rpc(Service),
}

fn refused(message: &str) -> Problems {
    Problems::one(Problem::error(codes::REFUSED, message))
}

/// What request `method path?query` is on repository `namespace/repo`, compared exactly, with
/// nothing decoded: `GET .../info/refs?service=<service>` or `POST .../<service>`.
pub fn route(
    method: &str,
    path: &str,
    query: Option<&str>,
    namespace: &str,
    repo: &str,
) -> Result<Call, Problems> {
    let rest = path
        .strip_prefix("/git/")
        .and_then(|r| r.strip_prefix(namespace))
        .and_then(|r| r.strip_prefix('/'))
        .and_then(|r| r.strip_prefix(repo))
        .and_then(|r| r.strip_prefix(".git"))
        .filter(|r| r.is_empty() || r.starts_with('/'))
        .ok_or_else(|| refused("not this repository"))?;
    if rest == "/info/refs" {
        let service = query
            .and_then(|q| q.strip_prefix("service="))
            .and_then(Service::from_name)
            .ok_or_else(|| refused("not a git path"))?;
        if method != "GET" {
            return Err(refused("wrong method"));
        }
        return Ok(Call::Refs(service));
    }
    let service = rest
        .strip_prefix('/')
        .and_then(Service::from_name)
        .ok_or_else(|| refused("not a git path"))?;
    if !matches!(query, None | Some("")) {
        return Err(refused("not a git path"));
    }
    if method != "POST" {
        return Err(refused("wrong method"));
    }
    Ok(Call::Rpc(service))
}

/// Whether `name` is a well-formed ref: git's `check-ref-format` rules, made stricter.
pub fn refname_ok(name: &str) -> bool {
    if name.len() > 255 || !name.starts_with("refs/") {
        return false;
    }
    if name.contains("..") || name.contains("@{") || name.contains("//") {
        return false;
    }
    if name.ends_with('/') || name.ends_with('.') {
        return false;
    }
    let bad_byte = name.bytes().any(|b| {
        b < 0x20 || b == 0x7f || matches!(b, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
    });
    !bad_byte
        && name
            .split('/')
            .all(|c| !c.is_empty() && !c.starts_with('.') && !c.ends_with(".lock"))
}

/// One ref update of a push: `old new name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub old: String,
    pub new: String,
    pub name: String,
}

/// What a ref update is to the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Moving the protected branch.
    MoveMain,
    /// Deleting a ref.
    DeleteBranch,
    /// Pushing a ref.
    PushBranch,
    /// Moving a branch to a commit whose history does not hold its old tip.
    RewriteBranch,
}

/// How an allowed ref update is pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// Streamed as it comes.
    Stream,
    /// Read whole first, to check it moves forward.
    FastForward,
}

/// The policy's target for a ref: the branch name without `refs/heads/`, or the whole name of
/// any other ref.
pub fn target(name: &str) -> String {
    name.strip_prefix("refs/heads/").unwrap_or(name).to_string()
}

/// What ref update `c` is to the policy before the push is sent on: moving the protected
/// branch, deleting a ref, or pushing one, with its target. Whether a push is a rewrite needs
/// the branch's history: see [`may_rewrite`].
pub fn update(c: &Command, protected: &str) -> (Kind, String) {
    let kind = if c.name == protected {
        Kind::MoveMain
    } else if c.new == ZERO {
        Kind::DeleteBranch
    } else {
        Kind::PushBranch
    };
    (kind, target(&c.name))
}

/// Whether ref update `c` moves an existing branch other than the protected one to another
/// existing commit: a push, or a rewrite (force-push) when `old` is not in `new`'s history.
pub fn may_rewrite(c: &Command, protected: &str) -> bool {
    c.name != protected && c.old != ZERO && c.new != ZERO
}

/// What the policy answered for an update: whether it allows it, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub allow: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub rule: Option<String>,
}

/// Whether ref update `c` is allowed, and how, given the policy's answer for it as [`update`]
/// names it (`push`), and, when it [`may_rewrite`], for it as a rewrite (`rewrite`). Allowed as
/// both, it is streamed; allowed only as a push, it is read whole first and refused unless it
/// moves forward.
pub fn check(
    c: &Command,
    protected: &str,
    push: &Answer,
    rewrite: Option<&Answer>,
) -> Result<Rule, Problems> {
    if !refname_ok(&c.name) {
        return Err(Problems::one(
            Problem::error(codes::REFUSED, "not a valid ref name").with("ref", c.name.clone()),
        ));
    }
    if !push.allow {
        let why = match &push.rule {
            Some(rule) => format!("{} (policy rule {rule})", push.reason),
            None => format!("{} (the policy)", push.reason),
        };
        return Err(Problems::one(
            Problem::error(codes::POLICY, why).with("ref", c.name.clone()),
        ));
    }
    if !may_rewrite(c, protected) {
        return Ok(Rule::Stream);
    }
    Ok(match rewrite {
        Some(a) if a.allow => Rule::Stream,
        _ => Rule::FastForward,
    })
}

/// Why a push outside a git-only credential's `prefix` is refused: an app's session credential
/// pushes only under its namespace (`prefix` ends in `/`), an AI agent run's grant only its
/// run's branches.
pub fn outside_why(prefix: &str) -> String {
    if prefix.ends_with('/') {
        format!("this app's session credential pushes only branches under {prefix}, never main")
    } else {
        format!("this run's git grant pushes only {prefix} and {prefix}-…")
    }
}

/// An upload-pack request, as far as a job's fetch is checked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadRequest {
    /// The protocol v2 command; `None` for protocol v0.
    #[serde(default)]
    pub command: Option<String>,
    /// The objects it wants.
    #[serde(default)]
    pub wants: Vec<String>,
}

/// Whether a job may make upload-pack request `asked`, given `allowed` for each wanted object:
/// a fetch (protocol v0, or v2's `fetch`) wanting at least one object, every one allowed, or a
/// v2 `ls-refs` wanting nothing. Any other v2 command is refused.
pub fn job_fetch_allowed(
    asked: &UploadRequest,
    allowed: impl Fn(&str) -> bool,
) -> Result<(), Problems> {
    match asked.command.as_deref() {
        None | Some("fetch") => {
            if asked.wants.is_empty() {
                return Err(refused("a job's fetch must want its commit"));
            }
            if asked.wants.iter().all(|w| allowed(w)) {
                Ok(())
            } else {
                Err(refused("a job token fetches only its own commit"))
            }
        }
        Some("ls-refs") if asked.wants.is_empty() => Ok(()),
        _ => Err(refused("a job token can only fetch")),
    }
}
