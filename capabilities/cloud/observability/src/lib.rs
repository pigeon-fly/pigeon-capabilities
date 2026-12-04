//! cloud.observability: how the platform's Workers are doing. The metrics and logs queries to
//! send, and how their answers, the deploys and billable usage fold into a summary, error
//! lists and spikes after deploys ([`summary`]). The host mints tokens and sends the queries.
#![forbid(unsafe_code)]

pub mod summary;

use std::collections::BTreeMap;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

pub use summary::Script;

/// The problem codes of `cloud.observability`.
pub mod codes {
    use pigeon_kit::Code;

    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("cloud.observability.invalid");
}

pub(crate) fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// What `cloud.observability` is: its tools and problems. It only reads.
pub fn declaration() -> Declaration {
    Declaration::new(
        "cloud.observability",
        "How the platform's Workers are doing: metrics and logs queries, errors, spikes and usage.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("metrics_query")
            .read()
            .describe("The GraphQL query for per-Worker invocations in a window.")
            .input(json!({
                "type": "object",
                "properties": {
                    "account": {"type": "string"},
                    "from": {"type": "string"},
                    "to": {"type": "string"}
                },
                "required": ["account", "from", "to"]
            })),
    )
    .tool(
        tool("logs_query")
            .read()
            .describe(
                "The logs query: error lines by Worker and message, or every Worker's events.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "from_ms": {"type": "integer"},
                    "to_ms": {"type": "integer"},
                    "services": {"type": "boolean"}
                },
                "required": ["id", "from_ms", "to_ms"]
            })),
    )
    .tool(
        tool("summary")
            .read()
            .describe(
                "Fold a metrics answer, a logs result, deploys and billable usage: per Worker, \
                 spikes after deploys, usage rows and the list-price estimate.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "metrics": {"type": "object"},
                    "logs": {"type": "object"},
                    "deploys": {"type": "array"},
                    "billing": {}
                },
                "required": ["metrics"]
            })),
    )
    .tool(
        tool("errors")
            .read()
            .describe("The errors of one Worker or every Worker, from a metrics answer and logs.")
            .input(json!({
                "type": "object",
                "properties": {
                    "metrics": {"type": "object"},
                    "logs": {"type": "object"},
                    "known": {"type": "array", "items": {"type": "string"}},
                    "worker": {"type": "string"},
                    "hours": {"type": "integer"},
                    "limit": {"type": "integer"}
                },
                "required": ["metrics", "logs"]
            })),
    )
    .tool(
        tool("redact")
            .read()
            .shareable()
            .describe("A log line with URL queries, emails and token-like strings taken out.")
            .input(json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            })),
    )
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .placement(Placement::Inline)
}

/// The pure tools of `cloud.observability`.
pub struct Observability;

#[derive(Deserialize)]
struct MetricsArgs {
    account: String,
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct LogsArgs {
    id: String,
    from_ms: i64,
    to_ms: i64,
    #[serde(default)]
    services: bool,
}

#[derive(Deserialize)]
struct SummaryArgs {
    metrics: Value,
    #[serde(default)]
    logs: Value,
    #[serde(default)]
    deploys: Vec<Value>,
    #[serde(default)]
    billing: Value,
}

#[derive(Deserialize)]
struct TextArgs {
    text: String,
}

fn summarise(a: &SummaryArgs) -> Value {
    let scripts = summary::fold_invocations(&a.metrics);
    let hourly = summary::fold_hourly(&a.metrics);
    let errors = summary::fold_errors(&a.logs);
    let (mut requests, mut cpu_ms) = (0.0, 0.0);
    let mut workers = BTreeMap::new();
    for (name, s) in &scripts {
        requests += s.requests;
        cpu_ms += s.cpu_ms_estimate();
        let mut w = s.public();
        let deploys: Vec<Value> = a
            .deploys
            .iter()
            .filter(|d| d["worker"].as_str() == Some(name.as_str()))
            .cloned()
            .collect();
        let empty = BTreeMap::new();
        let spikes = summary::spike_after_deploy(
            hourly.get(name).unwrap_or(&empty),
            &deploys,
            s.error_rate(),
        );
        w["spikes"] = json!(spikes);
        w["top_errors"] = json!(errors.get(name).cloned().unwrap_or_default());
        workers.insert(name.clone(), w);
    }
    json!({
        "workers": workers,
        "estimate_usd": summary::workers_estimate(requests, cpu_ms),
        "billing": summary::fold_billing(&a.billing),
    })
}

impl Pure for Observability {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "metrics_query" => {
                let a: MetricsArgs = args(input)?;
                output(&summary::graphql_query(&a.account, &a.from, &a.to))
            }
            "logs_query" => {
                let a: LogsArgs = args(input)?;
                if a.to_ms <= a.from_ms {
                    return Err(invalid("`to_ms` comes after `from_ms`"));
                }
                let body = if a.services {
                    summary::telemetry_services_query(&a.id, a.from_ms, a.to_ms)
                } else {
                    summary::telemetry_query(&a.id, a.from_ms, a.to_ms)
                };
                output(&body)
            }
            "summary" => output(&summarise(&args(input)?)),
            "errors" => {
                let ask = summary::errors_args(input)?;
                let scripts = summary::fold_invocations(&input["metrics"]);
                let messages = summary::fold_errors_top(&input["logs"], ask.limit);
                let known: Vec<String> = input["known"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|k| k.as_str().map(String::from))
                    .collect();
                output(&summary::errors_answer(&scripts, &messages, &known, &ask))
            }
            "redact" => {
                let a: TextArgs = args(input)?;
                output(&json!({"text": summary::cut(&summary::redact(&a.text))}))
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
