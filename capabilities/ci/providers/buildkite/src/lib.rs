//! ci.buildkite: Buildkite as a CI connector. What pigeon needs in Buildkite (a cluster, hosted
//! queues, one pipeline, the webhook to the CI gateway and the MCP portal server), compared with
//! what is there as a plan of steps ([`setup`]), the iOS pipelines' steps ([`ios`]), a build
//! asked for ([`builds`]) and the checks on a job's identity token ([`oidc`]). Pure: the host
//! calls Buildkite's API, checks signatures and applies the plan.
#![forbid(unsafe_code)]

pub mod builds;
pub mod ios;
pub mod oidc;
pub mod setup;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The problem codes `ci.buildkite` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// The iOS pipelines are off.
    pub const OFF: Code = Code::new("ci.buildkite.off");
    /// A pipeline breaks a rule.
    pub const PIPELINE: Code = Code::new("ci.buildkite.pipeline");
    /// A build could not be asked for or read.
    pub const BUILD: Code = Code::new("ci.buildkite.build");
    /// A job's identity token is not the build's.
    pub const TOKEN: Code = Code::new("ci.buildkite.token");
}

/// What `ci.buildkite` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "ci.buildkite",
        "Buildkite as a CI connector: its setup planned against what is there, and the iOS pipelines.",
        pigeon_kit::version!(),
    )
    .depends("ci", "^0.1")
    .tool(
        tool("setup_plan")
            .read()
            .describe("Compare what pigeon declares with what Buildkite shows and pigeon recorded: one step per resource. Never adopts, changes or deletes what is not pigeon's.")
            .input(json!({
                "type": "object",
                "properties": {
                    "declared": {"type": "object"},
                    "hook_key": {"type": "string"},
                    "token": {"type": "string"},
                    "seen": {"type": "array"},
                    "owned": {"type": "array"},
                    "scopes": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["declared", "seen", "owned", "scopes"]
            })),
    )
    .tool(
        tool("ios_pipelines")
            .read()
            .describe("The iOS build and release pipelines as YAML, each checked.")
            .input(json!({
                "type": "object",
                "properties": {"ios": {"type": "object"}}
            })),
    )
    .tool(
        tool("setup_apply")
            .write()
            .describe("Apply an approved setup plan: create and update pigeon's own Buildkite resources.")
            .input(json!({"type": "object"})),
    )
    .write(
        write("setup_apply")
            .summary("Create or update pigeon's Buildkite cluster, queues, pipeline, webhook and portal server.")
            .effects(&[Effect::Create, Effect::Update]),
    )
    .problem(code(codes::OFF).summary("the iOS pipelines are off"))
    .problem(code(codes::PIPELINE).summary("a pipeline breaks a rule"))
    .problem(code(codes::BUILD).summary("a build could not be asked for, or its answer does not read"))
    .problem(code(codes::TOKEN).summary("a job's identity token is not from the build expected"))
    .placement(Placement::Inline)
}

/// `ci.buildkite` as a pure capability.
pub struct Buildkite;

#[derive(Deserialize)]
struct PlanArgs {
    declared: setup::Declared,
    /// The webhook key's hash.
    #[serde(default)]
    hook_key: String,
    /// The API token's hash.
    #[serde(default)]
    token: String,
    seen: Vec<setup::Seen>,
    owned: Vec<setup::Owned>,
    scopes: Vec<String>,
}

#[derive(Deserialize)]
struct IosArgs {
    #[serde(default)]
    ios: Option<ios::Ios>,
}

impl Pure for Buildkite {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "setup_plan" => {
                let a: PlanArgs = args(input)?;
                let wants = setup::wants(&a.declared, &a.hook_key, &a.token);
                let missing = setup::missing_scopes(&a.scopes);
                let steps = setup::plan(&wants, &a.seen, &a.owned, &missing);
                output(&json!({ "missing_scopes": missing, "steps": steps }))
            }
            "ios_pipelines" => {
                let a: IosArgs = args(input)?;
                let (build, release) = ios::pipelines(a.ios.as_ref())?;
                output(&json!({
                    "build": {"name": build.name, "yaml": ios::yaml(&build)},
                    "release": {"name": release.name, "yaml": ios::yaml(&release)},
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
