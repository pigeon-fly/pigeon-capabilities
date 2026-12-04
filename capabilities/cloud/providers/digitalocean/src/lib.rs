//! cloud.digitalocean: DigitalOcean Droplets for the bounded runner health check, as data. The
//! requests, which ones the token may make, how each answer reads and the cost estimate
//! ([`droplet`]). The host holds the token and sends.
#![forbid(unsafe_code)]

pub mod droplet;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The problem codes of `cloud.digitalocean`.
pub mod codes {
    use pigeon_kit::Code;

    /// DigitalOcean's answer is not one the job can trust.
    pub const ANSWER: Code = Code::new("cloud.digitalocean.answer");
    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("cloud.digitalocean.invalid");
}

pub(crate) fn answer(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, message))
}

pub(crate) fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// What `cloud.digitalocean` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    let op = json!({"enum": ["create", "lookup", "observe", "delete"]});
    Declaration::new(
        "cloud.digitalocean",
        "DigitalOcean Droplets for the runner health check: requests, answers and cost.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("job_name")
            .read()
            .describe("A fresh health-check job name.")
            .input(json!({"type": "object"})),
    )
    .tool(
        tool("request")
            .read()
            .describe("The Droplet request for one step of a job, its auth header aside.")
            .input(json!({
                "type": "object",
                "properties": {
                    "op": op,
                    "name": {"type": "string"},
                    "id": {"type": "integer"},
                    "script": {"type": "string"}
                },
                "required": ["op", "name"]
            })),
    )
    .tool(
        tool("read")
            .read()
            .describe("Read DigitalOcean's answer to one step of a job.")
            .input(json!({
                "type": "object",
                "properties": {
                    "op": op,
                    "name": {"type": "string"},
                    "id": {"type": "integer"},
                    "answered": {"type": "boolean"},
                    "status": {"type": "integer"},
                    "body": {"type": "string"}
                },
                "required": ["op", "name"]
            })),
    )
    .tool(
        tool("allowed")
            .read()
            .shareable()
            .describe("Whether the health check's token may make a request.")
            .input(json!({
                "type": "object",
                "properties": {"method": {"type": "string"}, "url": {"type": "string"}},
                "required": ["method", "url"]
            })),
    )
    .tool(
        tool("estimate")
            .read()
            .describe("A Droplet's prorated cost from its start to its deletion or now.")
            .input(json!({
                "type": "object",
                "properties": {
                    "start_ms": {"type": "integer"},
                    "deleted_ms": {"type": "integer"}
                },
                "required": ["start_ms"]
            })),
    )
    .tool(
        tool("droplet_job")
            .write()
            .describe("Run the health check: make a tagged Droplet, watch it and delete it.")
            .input(json!({"type": "object"})),
    )
    .write(
        write("droplet_job")
            .summary(
                "Make one tagged Droplet for a health check, paid by the hour, then delete it.",
            )
            .effects(&[Effect::Create, Effect::Spend, Effect::Delete]),
    )
    .problem(code(codes::ANSWER).summary("DigitalOcean's answer is not one the job can trust"))
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .placement(Placement::Inline)
}

/// The pure tools of `cloud.digitalocean`.
pub struct DigitalOcean;

#[derive(Deserialize)]
struct StepArgs {
    op: String,
    name: String,
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    script: String,
    #[serde(default = "yes")]
    answered: bool,
    #[serde(default)]
    status: u16,
    #[serde(default)]
    body: String,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct AllowedArgs {
    method: String,
    url: String,
}

#[derive(Deserialize)]
struct EstimateArgs {
    start_ms: u64,
    #[serde(default)]
    deleted_ms: Option<u64>,
}

fn id(a: &StepArgs) -> Result<u64, Problems> {
    a.id.ok_or_else(|| invalid(format!("`{}` needs the Droplet's `id`", a.op)))
}

fn request(a: &StepArgs) -> Result<droplet::Request, Problems> {
    match a.op.as_str() {
        "create" => droplet::create(&a.name, &a.script),
        "lookup" => droplet::lookup(&a.name),
        "observe" => droplet::observe(&a.name, id(a)?),
        "delete" => droplet::delete(&a.name, id(a)?),
        other => Err(invalid(format!("no step `{other}`"))),
    }
}

fn read(a: &StepArgs) -> Result<Value, Problems> {
    Ok(match a.op.as_str() {
        "create" => json!(droplet::read_create(a.answered, a.status, &a.body, &a.name)),
        "lookup" => json!({"id": droplet::read_lookup(a.status, &a.body, &a.name)?}),
        "observe" => json!(droplet::read_observe(a.status, &a.body, &a.name, id(a)?)?),
        "delete" => {
            droplet::read_delete(a.status)?;
            json!({"requested": true})
        }
        other => return Err(invalid(format!("no step `{other}`"))),
    })
}

impl Pure for DigitalOcean {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "job_name" => output(&json!({"name": droplet::job_name(&env.entropy)})),
            "request" => output(&request(&args(input)?)?),
            "read" => read(&args(input)?),
            "allowed" => {
                let a: AllowedArgs = args(input)?;
                output(&json!({"allowed": droplet::allowed(&a.method, &a.url)}))
            }
            "estimate" => {
                let a: EstimateArgs = args(input)?;
                let now = u64::try_from(env.now_ms).unwrap_or(0);
                let e = droplet::compute_estimate(a.start_ms, now, a.deleted_ms)
                    .ok_or_else(|| invalid("the Droplet ends before it starts"))?;
                output(&e)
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
