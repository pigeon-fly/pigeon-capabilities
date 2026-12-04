//! cloud: cloud providers' APIs as data. A change planned as data ([`plan`]) and its subject,
//! how a provider's state differs from the plan, one redactor for provider errors ([`redact`])
//! and Scaleway IAM's requests and answers ([`iam`]). The host sends the requests and holds the
//! secrets.
#![forbid(unsafe_code)]

pub mod iam;
pub mod plan;
pub mod redact;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use plan::{Action, Plan, PlanPayload, differences};

/// The problem codes of `cloud`.
pub mod codes {
    use pigeon_kit::Code;

    /// A provider's answer is not what it should be.
    pub const ANSWER: Code = Code::new("cloud.answer");
    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("cloud.invalid");
}

pub(crate) fn answer(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, message))
}

fn invalid(message: impl Into<String>, at: &str) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message).at_path(at.to_string()))
}

/// What `cloud` is: its tools, writes and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "cloud",
        "Cloud providers' APIs as data: planned changes, differences, redaction and IAM answers.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("plan_subject")
            .read()
            .describe("The subject a planned change is approved as, and its line.")
            .input(json!({
                "type": "object",
                "properties": {"space": {"type": "string"}, "plan": {"type": "object"}},
                "required": ["space", "plan"]
            })),
    )
    .tool(
        tool("differences")
            .read()
            .shareable()
            .describe("How a provider's state differs from what a plan expected, path by path.")
            .input(json!({
                "type": "object",
                "properties": {"expected": {}, "actual": {}},
                "required": ["expected", "actual"]
            })),
    )
    .tool(
        tool("redact")
            .read()
            .describe("A provider's error with known secrets and access-key shapes hidden.")
            .input(json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "known": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["text"]
            })),
    )
    .tool(
        tool("iam_request")
            .read()
            .describe("A Scaleway IAM request for the host to send, its auth header aside.")
            .input(json!({
                "type": "object",
                "properties": {
                    "method": {"type": "string"},
                    "path": {"type": "string"},
                    "query": {"type": "array"},
                    "body": {"type": "object"}
                },
                "required": ["method", "path"]
            })),
    )
    .tool(
        tool("iam_read")
            .read()
            .describe(
                "Read a Scaleway IAM answer: a key, keys, a new key, applications, policies, an \
                 id or an error. A secret key never comes back.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "kind": {"enum": ["key", "keys", "new_key", "applications", "policies", "id", "error"]},
                    "answer": {}
                },
                "required": ["kind", "answer"]
            })),
    )
    .tool(
        tool("apply")
            .write()
            .describe("Make an approved change, read the provider again and answer differences.")
            .input(json!({"type": "object"})),
    )
    .write(
        write("apply")
            .summary("Create or delete a provider's resource as a plan describes.")
            .change(json!({
                "type": "object",
                "properties": {
                    "provider": {"type": "string"},
                    "kind": {"type": "string"},
                    "action": {"enum": ["create", "delete"]},
                    "args": {},
                    "before": {}
                },
                "required": ["provider", "kind", "action", "args", "before"]
            }))
            .effects(&[Effect::Create, Effect::Delete])
            .delegable(&["provider", "kind"]),
    )
    .problem(code(codes::ANSWER).summary("a provider's answer is not what it should be"))
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .placement(Placement::Inline)
}

/// The pure tools of `cloud`.
pub struct Cloud;

#[derive(Deserialize)]
struct SubjectArgs {
    space: String,
    plan: PlanPayload,
}

#[derive(Deserialize)]
struct DiffArgs {
    expected: Value,
    actual: Value,
}

#[derive(Deserialize)]
struct RedactArgs {
    text: String,
    #[serde(default)]
    known: Vec<String>,
}

#[derive(Deserialize)]
struct RequestArgs {
    method: String,
    path: String,
    #[serde(default)]
    query: Vec<(String, String)>,
    #[serde(default)]
    body: Option<Value>,
}

#[derive(Deserialize)]
struct ReadArgs {
    kind: String,
    answer: Value,
}

fn iam_read(a: &ReadArgs) -> Result<Value, Problems> {
    let v = &a.answer;
    Ok(match a.kind.as_str() {
        "key" => iam::parse_key(v)?.to_json(),
        "keys" => {
            let (keys, total) = iam::parse_keys(v)?;
            let keys: Vec<Value> = keys.iter().map(iam::ApiKey::to_json).collect();
            json!({"keys": keys, "total": total})
        }
        "new_key" => {
            // The secret is the host's to keep: answer only that it came.
            let new = iam::parse_new_key(v)?;
            json!({"key": new.key.to_json(), "secret": true})
        }
        "applications" => {
            let apps: Vec<Value> = iam::parse_applications(v)?
                .iter()
                .map(iam::Application::to_json)
                .collect();
            json!({"applications": apps})
        }
        "policies" => {
            let policies: Vec<Value> = iam::parse_policies(v)?
                .iter()
                .map(|p| json!({"id": p.id, "name": p.name, "application_id": p.application_id}))
                .collect();
            json!({"policies": policies})
        }
        "id" => json!({"id": iam::parse_id(v)?}),
        "error" => {
            let body = v
                .as_str()
                .ok_or_else(|| invalid("an error answer is its body text", "answer"))?;
            json!({"message": iam::error_message(body)})
        }
        other => return Err(invalid(format!("no answer kind `{other}`"), "kind")),
    })
}

impl Pure for Cloud {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "plan_subject" => {
                let a: SubjectArgs = args(input)?;
                let subject = a.plan.subject(&a.space)?;
                output(&json!({"subject": subject, "line": a.plan.line()}))
            }
            "differences" => {
                let a: DiffArgs = args(input)?;
                output(&json!({"differences": differences(&a.expected, &a.actual)}))
            }
            "redact" => {
                let a: RedactArgs = args(input)?;
                let known: Vec<&str> = a.known.iter().map(String::as_str).collect();
                output(&json!({"text": redact::redact(&a.text, &known)}))
            }
            "iam_request" => {
                let a: RequestArgs = args(input)?;
                if !a.path.starts_with('/') {
                    return Err(invalid("`path` starts with `/`", "path"));
                }
                let query: Vec<(&str, &str)> = a
                    .query
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                output(&iam::request(&a.method, &a.path, &query, a.body.as_ref()))
            }
            "iam_read" => {
                let a: ReadArgs = args(input)?;
                let mut out = iam_read(&a)?;
                iam::strip_secrets(&mut out);
                output(&out)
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
