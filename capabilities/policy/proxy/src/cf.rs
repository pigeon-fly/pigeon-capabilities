//! The Cloudflare API proxy's allowlist: `/cf/client/v4/…` in front of the API, for callers
//! holding a proxy credential. It passes on only the calls `wrangler deploy` of one Worker
//! makes, each on that Worker of the account (and, for its containers, only its own container
//! namespaces and images in the account's registry, checked in the call's body too), and
//! refuses everything else. Pure: the host mints and revokes the per-call tokens, sends the
//! calls and writes the audit lines.
//!
//! The deploy job of an artifact lane (a workers map entry with `artifact`) holds a deploy grant
//! naming its bucket, not a Worker. Such a grant reaches only [`artifact_call`]'s calls: reading
//! the bucket's record (and creating that bucket, by name alone), and reading and writing the
//! build's objects in that bucket, `{prefix}/{digest}/{module}` and `{prefix}/current.json`
//! (whose body must be a build's manifest).

use base64::Engine as _;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codes;

/// Where the proxy is mounted, standing for the API's `/client/v4`.
pub const PREFIX: &str = "/cf/client/v4";

/// Why a job token is turned away from this proxy.
const JOB_TOKEN_REFUSED: &str = "a job token reaches this proxy only as the deploy job of a landing that is deploying its commit";

/// An artifact lane, as the workers map declares it: the bucket its build goes to (its map
/// entry's `script`) and the folder in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactLane {
    pub bucket: String,
    pub prefix: String,
}

fn refusal(code: pigeon_kit::Code, message: String) -> Problems {
    Problems::one(Problem::error(code, message))
}

/// The answer of `GET /cf/grant`, as a status and a message: `method` is the request method,
/// `job_token` whether the bearer is a CI job token, `granted` whether that token is the deploy
/// grant of the live landing deploying its commit.
pub fn grant_answer(method: &str, job_token: bool, granted: bool) -> (u16, &'static str) {
    if method != "GET" {
        (405, "only GET answers /cf/grant")
    } else if !job_token {
        (403, "/cf/grant answers only a CI job token")
    } else if !granted {
        (403, JOB_TOKEN_REFUSED)
    } else {
        (
            200,
            "this job token is the deploy grant of the landing deploying its commit",
        )
    }
}

/// The `result` of a 200 answer of `GET /cf/grant`: that the grant is held, why, and the account
/// and Secrets Store the deploy is for. The Workers' committed wrangler.toml files name neither
/// (placeholders stand in, since the repository is public); the deploy job fills them in from
/// here (ci/deploy/deploy.sh), and only a held deploy grant is answered them.
pub fn grant_result(message: &str, account: &str, secrets_store: &str) -> Value {
    json!({
        "granted": true,
        "message": message,
        "account": account,
        "secrets_store": secrets_store,
    })
}

/// How large a request body may be: a Worker upload (uncompressed multipart,
/// the Worker's wasm included). 48 MiB is still well under the proxy Worker's
/// 128 MB memory, since the body is buffered once.
pub const BODY_MAX: usize = 48 * 1024 * 1024;

/// One call the proxy passes on.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Allowed {
    /// Its HTTP method, matched exactly.
    pub method: &'static str,
    /// Its path after [`PREFIX`]: literal segments, `{account}` and `{script}`.
    pub path: &'static str,
    /// The `key=value` pairs its query may carry; `{queue}` stands for a queue the Worker
    /// binds.
    pub query: &'static [&'static str],
    /// The pairs of `query` it must carry.
    pub needs: &'static [&'static str],
    /// The account permissions the token minted for it holds.
    pub permissions: &'static [&'static str],
    /// What its body must be.
    pub body: BodyRule,
}

/// Reading the Worker.
pub const READ: &[&str] = &["Workers Scripts Read"];
/// Changing the Worker.
pub const WRITE: &[&str] = &["Workers Scripts Write"];
/// Reading an R2 bucket's own record (not its objects).
pub const R2_READ: &[&str] = &["Workers R2 Storage Read"];
/// Reading the Worker's container applications.
pub const CONTAINERS_READ: &[&str] = &["Workers Containers Read"];
/// Preparing its container image, and creating or changing its container applications.
pub const CONTAINERS_WRITE: &[&str] = &["Workers Containers Write"];
/// Looking up a queue the Worker produces to.
pub const QUEUES: &[&str] = &["Queues Read"];
/// Uploading the Worker, which binds Secrets Store secrets.
pub const UPLOAD: &[&str] = &["Workers Scripts Write", "Secrets Store Write"];

/// The calls `wrangler deploy` makes (wrangler 4.166.0, recorded against a stand-in API and
/// read in its source).
pub const ALLOWED: [Allowed; 19] = [
    // Whether the Worker exists, and its migration tag.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/services/{script}",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // The Worker's secrets, so a deploy can't drop one bound in the config.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/scripts/{script}/secrets",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // Its deployments, to warn about gradual rollouts.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/scripts/{script}/deployments",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // Its settings, such as tags.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/scripts/{script}/settings",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // Uploads a version, when no Durable Object migration is pending.
    Allowed {
        method: "POST",
        path: "/accounts/{account}/workers/scripts/{script}/versions",
        query: &["bindings_inherit=strict"],
        needs: &[],
        permissions: UPLOAD,
        body: BodyRule::Any,
    },
    // Deploys that version.
    Allowed {
        method: "POST",
        path: "/accounts/{account}/workers/scripts/{script}/deployments",
        query: &[],
        needs: &[],
        permissions: WRITE,
        body: BodyRule::Any,
    },
    // Settings outside versions: logpush, tail consumers, observability, tags.
    Allowed {
        method: "PATCH",
        path: "/accounts/{account}/workers/scripts/{script}/script-settings",
        query: &[],
        needs: &[],
        permissions: WRITE,
        body: BodyRule::Any,
    },
    // Uploads and deploys at once, when a migration is pending.
    Allowed {
        method: "PUT",
        path: "/accounts/{account}/workers/scripts/{script}",
        query: &["excludeScript=true", "bindings_inherit=strict"],
        needs: &[],
        permissions: UPLOAD,
        body: BodyRule::Any,
    },
    // Its workers.dev settings.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/workers/{script}",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // Whether each queue the Worker produces to exists, looked up by name (wrangler's
    // `ensureQueuesExistByConfig`). Only with the name of a queue the Worker binds.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/queues",
        query: &["name={queue}", "page=1"],
        needs: &["name={queue}"],
        permissions: QUEUES,
        body: BodyRule::Any,
    },
    // Containers (a `[[containers]]` block; wrangler's `deployDurableObjectContainerApplications`
    // after the upload, which a Worker with containers always makes by the `PUT` above).
    // Readies the container image, polled until ready; only an image under this account's
    // registry.
    Allowed {
        method: "POST",
        path: "/accounts/{account}/containers/image-preparations",
        query: &[],
        needs: &[],
        permissions: CONTAINERS_WRITE,
        body: BodyRule::Image,
    },
    // The uploaded version, for the namespace ids of its Durable Object bindings.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/scripts/{script}/versions/{version}",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // The container application of one of this Worker's container classes, by namespace id.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/containers/applications/{namespace}",
        query: &[],
        needs: &[],
        permissions: CONTAINERS_READ,
        body: BodyRule::Any,
    },
    // Creates it, on the first deploy: only for one of those namespaces.
    Allowed {
        method: "POST",
        path: "/accounts/{account}/containers/applications",
        query: &[],
        needs: &[],
        permissions: CONTAINERS_WRITE,
        body: BodyRule::ApplicationCreate,
    },
    // Changes its settings, when the config's differ.
    Allowed {
        method: "PATCH",
        path: "/accounts/{account}/containers/applications/{namespace}",
        query: &[],
        needs: &[],
        permissions: CONTAINERS_WRITE,
        body: BodyRule::ApplicationPatch,
    },
    // An R2 bucket a Worker binds: `wrangler deploy` reads the bucket's record ([[r2_buckets]])
    // before the upload. The bucket's own record only, never its objects, and any bucket name:
    // the allowed name cannot come from the config being deployed, which the deploying proxy
    // has not built yet.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/r2/buckets/{bucket}",
        query: &[],
        needs: &[],
        permissions: R2_READ,
        body: BodyRule::Any,
    },
    // The account's workers.dev subdomain, read when a Worker's config turns workers.dev on
    // (the Durable Object rehearsal's throwaway Workers do). Read only: it names the account's
    // subdomain, nothing more.
    Allowed {
        method: "GET",
        path: "/accounts/{account}/workers/subdomain",
        query: &[],
        needs: &[],
        permissions: READ,
        body: BodyRule::Any,
    },
    // Keeps workers.dev and preview URLs off, as the config says.
    Allowed {
        method: "POST",
        path: "/accounts/{account}/workers/scripts/{script}/subdomain",
        query: &[],
        needs: &[],
        permissions: WRITE,
        body: BodyRule::Any,
    },
    // Sets the Worker's cron triggers, as its config's [triggers] says.
    Allowed {
        method: "PUT",
        path: "/accounts/{account}/workers/scripts/{script}/schedules",
        query: &[],
        needs: &[],
        permissions: WRITE,
        body: BodyRule::Any,
    },
];

/// Whether a path segment is plain: not empty, not a dot segment, only `[A-Za-z0-9_-]`.
fn plain(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// What the proxy's calls may name: the account, the Worker, the queues it produces to and
/// the Durable Object namespaces of its container classes.
pub struct Scope<'a> {
    /// The account id.
    pub account: &'a str,
    /// The Worker script a call may name.
    pub script: &'a str,
    /// The queues it produces to.
    pub queues: &'a [&'a str],
    /// Found by the proxy itself, and only for container application calls; empty otherwise.
    pub namespaces: &'a [&'a str],
}

/// Whether `s` is an R2 bucket name: 3 to 63 of `[a-z0-9-]`, starting and ending alphanumeric.
fn is_bucket(s: &str) -> bool {
    let b = s.as_bytes();
    (3..=63).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
}

/// Whether `s` is a Worker version id: a UUID, with or without its hyphens.
fn is_version(s: &str) -> bool {
    let hex = s.bytes().filter(|b| *b != b'-').count();
    (s.len() == 36 || s.len() == 32)
        && hex == 32
        && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        && (s.len() == 32 || [8, 13, 18, 23].iter().all(|i| s.as_bytes()[*i] == b'-'))
}

/// The Worker script a call names in its path (`.../workers/scripts/{s}`, `.../services/{s}`
/// or `.../workers/workers/{s}`), if it names one.
pub fn target_script(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(PREFIX)?;
    let parts: Vec<&str> = rest.split('/').skip(1).collect();
    match parts.as_slice() {
        [
            "accounts",
            _,
            "workers",
            "scripts" | "services" | "workers",
            s,
            ..,
        ] => Some(s),
        _ => None,
    }
}

/// Whether `segments` match `pattern` one to one.
fn matches(pattern: &str, segments: &[&str], scope: &Scope<'_>) -> bool {
    let parts: Vec<&str> = pattern.split('/').skip(1).collect();
    parts.len() == segments.len()
        && parts.iter().zip(segments).all(|(p, s)| match *p {
            "{account}" => *s == scope.account,
            "{script}" => *s == scope.script,
            "{version}" => is_version(s),
            "{namespace}" => scope.namespaces.contains(s),
            "{bucket}" => is_bucket(s),
            literal => *s == literal,
        })
}

/// Whether every pair of `query` is one `entry` allows, none repeated.
fn query_ok(entry: &Allowed, query: Option<&str>, queues: &[&str]) -> bool {
    // Whether `piece` is the pair `pattern` stands for.
    let is = |pattern: &str, piece: &str| {
        if pattern.contains("{queue}") {
            queues
                .iter()
                .any(|q| pattern.replace("{queue}", q) == piece)
        } else {
            pattern == piece
        }
    };
    let pieces: Vec<&str> = match query.filter(|q| !q.is_empty()) {
        Some(q) => q.split('&').collect(),
        None => Vec::new(),
    };
    let mut seen: Vec<&str> = Vec::new();
    for piece in &pieces {
        if !entry.query.iter().any(|p| is(p, piece)) || seen.contains(piece) {
            return false;
        }
        seen.push(piece);
    }
    entry
        .needs
        .iter()
        .all(|need| pieces.iter().any(|piece| is(need, piece)))
}

/// The allowed call `method path?query` is, within `scope`; or why it isn't one. `path` is the raw request path, [`PREFIX`] included.
pub fn allowed(
    method: &str,
    path: &str,
    query: Option<&str>,
    scope: &Scope<'_>,
) -> Result<&'static Allowed, Problems> {
    let refused = |rest: &str| {
        refusal(
            codes::REFUSED,
            format!("pigeon's proxy does not allow {method} {rest}"),
        )
    };
    let rest = path.strip_prefix(PREFIX).ok_or_else(|| refused(path))?;
    let segments: Vec<&str> = rest
        .strip_prefix('/')
        .ok_or_else(|| refused(rest))?
        .split('/')
        .collect();
    if !segments.iter().all(|s| plain(s)) {
        return Err(refused(rest));
    }
    let entry = ALLOWED
        .iter()
        .find(|e| e.method == method && matches(e.path, &segments, scope))
        .ok_or_else(|| refused(rest))?;
    if !query_ok(entry, query, scope.queues) {
        return Err(refusal(
            codes::QUERY,
            "pigeon's proxy does not allow this query".into(),
        ));
    }
    Ok(entry)
}

/// A call the deploy job of an artifact lane may make, on its own bucket in this account only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactCall {
    /// `GET /accounts/{account}/r2/buckets/{bucket}`: whether the bucket is there.
    Bucket,
    /// `POST /accounts/{account}/r2/buckets` with `{"name": bucket}` and nothing else: makes the
    /// bucket on the lane's first run ([`create_bucket_ok`]).
    CreateBucket,
    /// `GET .../objects/{prefix}/{digest}/{module}` or `.../objects/{prefix}/current.json`: what
    /// is already there.
    Read,
    /// `PUT .../objects/{prefix}/{digest}/{module}`: a module of a build.
    WriteModule,
    /// `PUT .../objects/{prefix}/current.json`: the manifest naming the newest build, written
    /// after its modules ([`manifest_ok`]).
    WriteCurrent,
}

/// The object key a [`Read`](ArtifactCall::Read), [`WriteModule`](ArtifactCall::WriteModule) or
/// [`WriteCurrent`](ArtifactCall::WriteCurrent) call names: its path after `.../objects/`, such as
/// `data-worker/current.json`. Only for a path [`artifact_call`] took.
pub fn artifact_key<'p>(path: &'p str, account: &str, lane: &ArtifactLane) -> Option<&'p str> {
    let objects = format!(
        "{PREFIX}/accounts/{account}/r2/buckets/{}/objects/",
        lane.bucket
    );
    path.strip_prefix(objects.as_str())
        .filter(|k| !k.is_empty())
}

/// Cloudflare's answer to reading an object that is not there: 404, with the REST API's error
/// (10007, "The specified key does not exist."), as the build script reads it.
pub fn object_missing() -> (u16, Value) {
    (
        404,
        json!({
            "success": false,
            "errors": [{ "code": 10007, "message": "The specified key does not exist." }],
            "messages": [],
            "result": null,
        }),
    )
}

/// The answer to `call` once done through the binding, for every call but a read that found
/// its object (whose answer is the object's bytes): 200 in the REST API's envelope. The bucket's
/// record names the bucket; creating it is answered as done, since the bucket is bound, and
/// a Worker binding a missing bucket does not deploy; a write answers an empty result.
pub fn artifact_done(call: ArtifactCall, lane: &ArtifactLane) -> (u16, Value) {
    let result = match call {
        ArtifactCall::Bucket | ArtifactCall::CreateBucket => json!({ "name": lane.bucket }),
        ArtifactCall::Read | ArtifactCall::WriteModule | ArtifactCall::WriteCurrent => json!({}),
    };
    (
        200,
        json!({ "success": true, "errors": [], "messages": [], "result": result }),
    )
}

/// The manifest's key in an artifact lane's folder.
pub const MANIFEST: &str = "current.json";

/// Whether `s` is a build's digest: 64 lowercase hex.
fn is_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `s` is a module's name in a build, such as `index.js` or `index_bg.wasm`: 1 to 128
/// of `[A-Za-z0-9._-]`, starting with a letter or digit.
pub fn is_module(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The artifact call `method path?query` is for `lane` in `account`, or why it isn't one. `path`
/// is the raw request path, [`PREFIX`] included. No query is allowed.
pub fn artifact_call(
    method: &str,
    path: &str,
    query: Option<&str>,
    account: &str,
    lane: &ArtifactLane,
) -> Result<ArtifactCall, Problems> {
    let refused = || {
        refusal(
            codes::REFUSED,
            format!("pigeon's proxy does not allow {method} {path} for this build"),
        )
    };
    if query.is_some_and(|q| !q.is_empty()) {
        return Err(refusal(
            codes::QUERY,
            "pigeon's proxy does not allow this query".into(),
        ));
    }
    let rest = path.strip_prefix(PREFIX).ok_or_else(refused)?;
    let segments: Vec<&str> = rest
        .strip_prefix('/')
        .ok_or_else(refused)?
        .split('/')
        .collect();
    if !account.is_empty() && method == "POST" && segments == ["accounts", account, "r2", "buckets"]
    {
        return Ok(ArtifactCall::CreateBucket);
    }
    let bucket = ["accounts", account, "r2", "buckets", lane.bucket.as_str()];
    if account.is_empty() || segments.len() < bucket.len() || segments[..5] != bucket {
        return Err(refused());
    }
    let call = match (method, &segments[5..]) {
        ("GET", []) => ArtifactCall::Bucket,
        ("GET", ["objects", p, MANIFEST]) if *p == lane.prefix => ArtifactCall::Read,
        ("PUT", ["objects", p, MANIFEST]) if *p == lane.prefix => ArtifactCall::WriteCurrent,
        ("GET", ["objects", p, d, m]) if *p == lane.prefix && is_digest(d) && is_module(m) => {
            ArtifactCall::Read
        }
        ("PUT", ["objects", p, d, m]) if *p == lane.prefix && is_digest(d) && is_module(m) => {
            ArtifactCall::WriteModule
        }
        _ => return Err(refused()),
    };
    Ok(call)
}

/// Whether `body` creates `lane`'s bucket and no other: `{"name": bucket}`, nothing else (no
/// location hint, jurisdiction or storage class).
pub fn create_bucket_ok(body: &[u8], lane: &ArtifactLane) -> Result<(), Problems> {
    let obj = json_object(body)?;
    if obj.len() == 1 && obj.get("name").and_then(Value::as_str) == Some(lane.bucket.as_str()) {
        Ok(())
    } else {
        body_refused("only the lane's own bucket, by name alone")
    }
}

/// Whether `body` is a build's manifest, as an instance plan reads it:
/// `{"digest", "main", "modules": [{"name", "content_type"}]}` with nothing else, a digest of 64
/// lowercase hex, one or more modules of distinct names, each a JavaScript module or WASM, and
/// `main` one of them.
pub fn manifest_ok(body: &[u8]) -> Result<(), Problems> {
    let obj = json_object(body)?;
    if obj.len() != 3 {
        return body_refused("a manifest holds digest, main and modules only");
    }
    if !obj
        .get("digest")
        .and_then(Value::as_str)
        .is_some_and(is_digest)
    {
        return body_refused("the manifest's digest is not 64 lowercase hex");
    }
    let Some(Value::Array(modules)) = obj.get("modules") else {
        return body_refused("the manifest's modules are not a list");
    };
    let mut names: Vec<&str> = Vec::new();
    for m in modules {
        let Value::Object(m) = m else {
            return body_refused("a module is not an object");
        };
        let name = m.get("name").and_then(Value::as_str);
        let kind = m.get("content_type").and_then(Value::as_str);
        let ok = m.len() == 2
            && name.is_some_and(is_module)
            && matches!(
                kind,
                Some("application/javascript+module" | "application/wasm")
            );
        if !ok {
            return body_refused("a module is not a name and a JavaScript or WASM content type");
        }
        if let Some(n) = name {
            if names.contains(&n) {
                return body_refused("a module is listed twice");
            }
            names.push(n);
        }
    }
    let main = obj.get("main").and_then(Value::as_str);
    if names.is_empty() || !main.is_some_and(|m| names.contains(&m)) {
        return body_refused("the manifest's main is not one of its modules");
    }
    Ok(())
}

/// The first problem's message.
fn first(p: &Problems) -> String {
    p.iter()
        .next()
        .map(|p| p.message.clone())
        .unwrap_or_default()
}

/// The calls in `recorded` the proxy would refuse within `scope`, each with why. A recorded call
/// is one line, `METHOD /path?query`, the path after the API's `/client/v4`, and optionally
/// ` body=<base64>` holding its JSON body, which is then checked against the call's body rule:
/// what a stand-in API writes while a real `wrangler deploy` runs against it.
pub fn unlisted(recorded: &[&str], scope: &Scope<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for line in recorded.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        let (call, body) = match line.split_once(" body=") {
            Some((c, b)) => (c, Some(b)),
            None => (line, None),
        };
        let Some((method, target)) = call.split_once(' ') else {
            out.push(format!("{line}: not a recorded call"));
            continue;
        };
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (target, None),
        };
        let entry = match allowed(method, &format!("{PREFIX}{path}"), query, scope) {
            Ok(e) => e,
            Err(why) => {
                out.push(format!("{call}: {}", first(&why)));
                continue;
            }
        };
        let Some(body) = body else { continue };
        match base64::engine::general_purpose::STANDARD_NO_PAD.decode(body.trim_end_matches('=')) {
            Ok(bytes) => {
                if let Err(why) = body_ok(entry.body, &bytes, scope) {
                    out.push(format!("{call}: {}", first(&why)));
                }
            }
            Err(_) => out.push(format!("{call}: its recorded body is not base64")),
        }
    }
    out
}

/// What a call's JSON body must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyRule {
    /// Anything: the body is not JSON, or needs no check.
    Any,
    /// `{"image": "registry.cloudflare.com/<account>/<name>[:<tag>|@sha256:<64 hex>]"}`.
    Image,
    /// A container application created for one of the scope's namespaces.
    ApplicationCreate,
    /// Changes to an existing application's settings.
    ApplicationPatch,
}

const BODY_REFUSED: &str = "pigeon's proxy does not allow this body: ";

/// The settings an application may be created with or changed to.
const SETTINGS_KEYS: [&str; 6] = [
    "configuration",
    "observability",
    "instances",
    "max_instances",
    "constraints",
    "rollout_active_grace_period",
];

fn body_refused(why: &str) -> Result<(), Problems> {
    Err(refusal(codes::BODY, format!("{BODY_REFUSED}{why}")))
}

/// Whether `image` is in `account`'s Cloudflare registry: a name, then a tag or a digest.
fn image_ok(image: &str, account: &str) -> bool {
    if account.is_empty() || account.contains('/') {
        return false;
    }
    let prefix = format!("registry.cloudflare.com/{account}/");
    let Some(rest) = image.strip_prefix(prefix.as_str()) else {
        return false;
    };
    let (name, suffix_ok) = if let Some((name, digest)) = rest.split_once('@') {
        let ok = digest.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        (name, ok)
    } else if let Some((name, tag)) = rest.split_once(':') {
        let ok = !tag.is_empty()
            && tag.len() <= 128
            && tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        (name, ok)
    } else {
        (rest, true)
    };
    suffix_ok
        && !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'/' | b'-')
        })
        && !name.contains("..")
        && !name.contains("//")
        && !name.starts_with('/')
        && !name.ends_with('/')
}

fn json_object(body: &[u8]) -> Result<serde_json::Map<String, Value>, Problems> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(refusal(
            codes::BODY,
            format!("{BODY_REFUSED}not a JSON object"),
        )),
    }
}

/// A `configuration.image`, when there is one, must be in the account's registry.
fn configuration_ok(obj: &serde_json::Map<String, Value>, account: &str) -> Result<(), Problems> {
    match obj.get("configuration") {
        None => Ok(()),
        Some(Value::Object(c)) => match c.get("image") {
            None => Ok(()),
            Some(Value::String(s)) if image_ok(s, account) => Ok(()),
            Some(_) => body_refused("an image outside the account's registry"),
        },
        Some(_) => body_refused("configuration is not an object"),
    }
}

/// Whether `body` is what `rule` allows, within `scope`.
pub fn body_ok(rule: BodyRule, body: &[u8], scope: &Scope<'_>) -> Result<(), Problems> {
    match rule {
        BodyRule::Any => Ok(()),
        BodyRule::Image => {
            let obj = json_object(body)?;
            if obj.len() != 1 {
                return body_refused("only an image is expected");
            }
            match obj.get("image") {
                Some(Value::String(s)) if image_ok(s, scope.account) => Ok(()),
                _ => body_refused("an image outside the account's registry"),
            }
        }
        BodyRule::ApplicationCreate => {
            let obj = json_object(body)?;
            let known = |k: &str| {
                matches!(k, "name" | "scheduling_policy" | "durable_objects")
                    || SETTINGS_KEYS.contains(&k)
            };
            if !obj.keys().all(|k| known(k)) {
                return body_refused("an unexpected field");
            }
            if obj.get("scheduling_policy").and_then(Value::as_str) != Some("durable_object") {
                return body_refused("scheduling_policy must be durable_object");
            }
            match obj.get("durable_objects") {
                Some(Value::Object(d))
                    if d.len() == 1
                        && d.get("namespace_id")
                            .and_then(Value::as_str)
                            .is_some_and(|ns| scope.namespaces.contains(&ns)) => {}
                _ => return body_refused("not one of this Worker's container namespaces"),
            }
            let name_ok = obj.get("name").and_then(Value::as_str).is_some_and(|n| {
                !n.is_empty()
                    && n.len() <= 128
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            });
            if !name_ok {
                return body_refused("a bad application name");
            }
            configuration_ok(&obj, scope.account)
        }
        BodyRule::ApplicationPatch => {
            let obj = json_object(body)?;
            if obj.keys().any(|k| !SETTINGS_KEYS.contains(&k.as_str())) {
                return body_refused("an unexpected field");
            }
            configuration_ok(&obj, scope.account)
        }
    }
}

/// What a Worker's `wrangler.toml` says its deploy touches outside its own script: the queues it
/// produces to and its container classes, in file order. Empty when the text does not parse.
pub fn deploy_scope(wrangler: &str) -> (Vec<String>, Vec<String>) {
    #[derive(Deserialize, Default)]
    struct Raw {
        #[serde(default)]
        queues: Queues,
        #[serde(default)]
        containers: Vec<Container>,
    }
    #[derive(Deserialize, Default)]
    struct Queues {
        #[serde(default)]
        producers: Vec<Producer>,
    }
    #[derive(Deserialize)]
    struct Producer {
        queue: Option<String>,
    }
    #[derive(Deserialize)]
    struct Container {
        class_name: String,
    }
    let raw: Raw = toml::from_str(wrangler).unwrap_or_default();
    (
        raw.queues
            .producers
            .into_iter()
            .filter_map(|p| p.queue)
            .collect(),
        raw.containers.into_iter().map(|c| c.class_name).collect(),
    )
}

/// The ids of the namespaces in `listed` (the API's list) that belong to `script`'s `classes`.
pub fn namespaces_of(listed: &Value, script: &str, classes: &[String]) -> Vec<String> {
    listed
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| {
            n["script"].as_str() == Some(script)
                && n["class"]
                    .as_str()
                    .is_some_and(|c| classes.iter().any(|k| k == c))
        })
        .filter_map(|n| n["id"].as_str().map(String::from))
        .collect()
}
