//! policy.proxy: what the platform's proxies let through. The Cloudflare API proxy's allowlist
//! for `wrangler deploy` and artifact lanes ([`cf`]), the git proxy's routes and ref-update
//! rules ([`git`]), and which bearer and host reach which path ([`access`]). Pure: the host
//! mints tokens, forwards requests and writes the audit lines these rules describe.
#![forbid(unsafe_code)]

pub mod access;
pub mod cf;
pub mod git;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The problem codes `policy.proxy` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// The call or request is not one the proxy passes on.
    pub const REFUSED: Code = Code::new("policy.proxy.refused");
    /// The call's query is not one it allows.
    pub const QUERY: Code = Code::new("policy.proxy.query");
    /// The call's body is not what its rule allows.
    pub const BODY: Code = Code::new("policy.proxy.body");
    /// The policy refuses the ref update.
    pub const POLICY: Code = Code::new("policy.proxy.policy");
}

/// What `policy.proxy` is: its tools and problems.
pub fn declaration() -> Declaration {
    let scope = json!({
        "type": "object",
        "properties": {
            "account": {"type": "string"},
            "script": {"type": "string"},
            "queues": {"type": "array", "items": {"type": "string"}},
            "namespaces": {"type": "array", "items": {"type": "string"}}
        },
        "required": ["account", "script"]
    });
    Declaration::new(
        "policy.proxy",
        "What the platform's proxies let through: the deploy allowlist, artifact lanes, git routes and ref updates.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("cf_call")
            .read()
            .shareable()
            .describe("Whether the Cloudflare API proxy passes on a call within a Worker's scope, and with which permissions; a JSON body is checked against the call's rule.")
            .input(json!({
                "type": "object",
                "properties": {
                    "method": {"type": "string"},
                    "path": {"type": "string"},
                    "query": {"type": "string"},
                    "scope": scope,
                    "body": {"type": "string"}
                },
                "required": ["method", "path", "scope"]
            })),
    )
    .tool(
        tool("artifact_call")
            .read()
            .describe("Whether an artifact lane's deploy grant may make a call on its own bucket; a bucket creation or manifest body is checked too.")
            .input(json!({
                "type": "object",
                "properties": {
                    "method": {"type": "string"},
                    "path": {"type": "string"},
                    "query": {"type": "string"},
                    "account": {"type": "string"},
                    "lane": {"type": "object"},
                    "body": {"type": "string"}
                },
                "required": ["method", "path", "account", "lane"]
            })),
    )
    .tool(
        tool("unlisted")
            .read()
            .describe("The recorded calls of a real deploy the allowlist would refuse, each with why.")
            .input(json!({
                "type": "object",
                "properties": {
                    "recorded": {"type": "array", "items": {"type": "string"}},
                    "scope": scope
                },
                "required": ["recorded", "scope"]
            })),
    )
    .tool(
        tool("deploy_scope")
            .read()
            .describe("The queues and container classes a Worker's wrangler.toml says its deploy touches.")
            .input(json!({
                "type": "object",
                "properties": {"wrangler": {"type": "string"}},
                "required": ["wrangler"]
            })),
    )
    .tool(
        tool("git_route")
            .read()
            .describe("What a request to the git proxy is on a repository, compared exactly.")
            .input(json!({
                "type": "object",
                "properties": {
                    "method": {"type": "string"},
                    "path": {"type": "string"},
                    "query": {"type": "string"},
                    "namespace": {"type": "string"},
                    "repo": {"type": "string"}
                },
                "required": ["method", "path", "namespace", "repo"]
            })),
    )
    .tool(
        tool("git_update")
            .read()
            .describe("What a pushed ref update is to the policy, and given its answers, whether it streams or must move forward.")
            .input(json!({
                "type": "object",
                "properties": {
                    "command": {"type": "object"},
                    "protected": {"type": "string"},
                    "push": {"type": "object"},
                    "rewrite": {"type": "object"}
                },
                "required": ["command", "protected"]
            })),
    )
    .tool(
        tool("reaches")
            .read()
            .shareable()
            .describe("Whether a bearer of a kind reaches a path, and whether a host serves it.")
            .input(json!({
                "type": "object",
                "properties": {
                    "kind": {"type": "string"},
                    "path": {"type": "string"},
                    "host": {"type": "string"},
                    "proxy_host": {"type": "string"}
                },
                "required": ["kind", "path"]
            })),
    )
    .problem(code(codes::REFUSED).summary("the call or request is not one the proxy passes on"))
    .problem(code(codes::QUERY).summary("the call's query is not one it allows"))
    .problem(code(codes::BODY).summary("the call's body is not what its rule allows"))
    .problem(code(codes::POLICY).summary("the policy refuses the ref update"))
    .placement(Placement::Inline)
}

/// `policy.proxy` as a pure capability.
pub struct Proxy;

#[derive(Deserialize)]
struct ScopeArgs {
    account: String,
    script: String,
    #[serde(default)]
    queues: Vec<String>,
    #[serde(default)]
    namespaces: Vec<String>,
}

#[derive(Deserialize)]
struct CfArgs {
    method: String,
    path: String,
    #[serde(default)]
    query: Option<String>,
    scope: ScopeArgs,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Deserialize)]
struct ArtifactArgs {
    method: String,
    path: String,
    #[serde(default)]
    query: Option<String>,
    account: String,
    lane: cf::ArtifactLane,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Deserialize)]
struct UnlistedArgs {
    recorded: Vec<String>,
    scope: ScopeArgs,
}

#[derive(Deserialize)]
struct WranglerArgs {
    wrangler: String,
}

#[derive(Deserialize)]
struct RouteArgs {
    method: String,
    path: String,
    #[serde(default)]
    query: Option<String>,
    namespace: String,
    repo: String,
}

#[derive(Deserialize)]
struct UpdateArgs {
    command: git::Command,
    protected: String,
    #[serde(default)]
    push: Option<git::Answer>,
    #[serde(default)]
    rewrite: Option<git::Answer>,
}

#[derive(Deserialize)]
struct ReachArgs {
    kind: String,
    path: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    proxy_host: Option<String>,
}

fn with_scope<T>(s: &ScopeArgs, f: impl FnOnce(&cf::Scope<'_>) -> T) -> T {
    let queues: Vec<&str> = s.queues.iter().map(String::as_str).collect();
    let namespaces: Vec<&str> = s.namespaces.iter().map(String::as_str).collect();
    f(&cf::Scope {
        account: &s.account,
        script: &s.script,
        queues: &queues,
        namespaces: &namespaces,
    })
}

impl Pure for Proxy {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "cf_call" => {
                let a: CfArgs = args(input)?;
                let entry = with_scope(&a.scope, |scope| -> Result<_, Problems> {
                    let entry = cf::allowed(&a.method, &a.path, a.query.as_deref(), scope)?;
                    if let Some(body) = &a.body {
                        cf::body_ok(entry.body, body.as_bytes(), scope)?;
                    }
                    Ok(entry)
                })?;
                output(&json!({
                    "allowed": true,
                    "permissions": entry.permissions,
                    "body": entry.body,
                }))
            }
            "artifact_call" => {
                let a: ArtifactArgs = args(input)?;
                let call =
                    cf::artifact_call(&a.method, &a.path, a.query.as_deref(), &a.account, &a.lane)?;
                let body = a.body.as_deref().unwrap_or_default().as_bytes();
                match call {
                    cf::ArtifactCall::CreateBucket => cf::create_bucket_ok(body, &a.lane)?,
                    cf::ArtifactCall::WriteCurrent => cf::manifest_ok(body)?,
                    _ => {}
                }
                let key = cf::artifact_key(&a.path, &a.account, &a.lane);
                output(&json!({ "call": call, "key": key }))
            }
            "unlisted" => {
                let a: UnlistedArgs = args(input)?;
                let lines: Vec<&str> = a.recorded.iter().map(String::as_str).collect();
                let refused = with_scope(&a.scope, |scope| cf::unlisted(&lines, scope));
                output(&json!({ "refused": refused }))
            }
            "deploy_scope" => {
                let a: WranglerArgs = args(input)?;
                let (queues, containers) = cf::deploy_scope(&a.wrangler);
                output(&json!({ "queues": queues, "containers": containers }))
            }
            "git_route" => {
                let a: RouteArgs = args(input)?;
                let call = git::route(
                    &a.method,
                    &a.path,
                    a.query.as_deref(),
                    &a.namespace,
                    &a.repo,
                )?;
                output(&json!(call))
            }
            "git_update" => {
                let a: UpdateArgs = args(input)?;
                let (kind, target) = git::update(&a.command, &a.protected);
                let may_rewrite = git::may_rewrite(&a.command, &a.protected);
                let rule = match &a.push {
                    Some(push) => Some(git::check(
                        &a.command,
                        &a.protected,
                        push,
                        a.rewrite.as_ref(),
                    )?),
                    None => None,
                };
                output(&json!({
                    "kind": kind,
                    "target": target,
                    "may_rewrite": may_rewrite,
                    "rule": rule,
                }))
            }
            "reaches" => {
                let a: ReachArgs = args(input)?;
                let served = match (&a.host, &a.proxy_host) {
                    (Some(h), Some(p)) => Some(access::host_serves(h, p, &a.path)),
                    _ => None,
                };
                output(&json!({
                    "reaches": access::reaches(&a.kind, &a.path),
                    "served": served,
                }))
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
