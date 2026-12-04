//! models.billing: what model calls cost. One table of model prices with cost and estimate
//! maths ([`prices`]), the gateway's cost per day and model family ([`daily`]), and a
//! provider's own billed usage read from its reports and reconciled with the gateway's
//! ([`billing`]). Pure: the host reads the logs and the reports.
#![forbid(unsafe_code)]

pub mod billing;
pub mod daily;
pub mod prices;

use std::collections::BTreeMap;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The problem codes `models.billing` answers with.
pub mod codes {
    use pigeon_kit::Code;

    /// A key does not have the shape of an Admin API key.
    pub const KEY: Code = Code::new("models.billing.key");
    /// A day or window cannot be read.
    pub const DAY: Code = Code::new("models.billing.day");
}

/// What `models.billing` is: its tools and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        "models.billing",
        "What model calls cost: prices, cost and estimates, cost per day and family, and a provider's billed usage reconciled.",
        pigeon_kit::version!(),
    )
    .depends("models", "^0.1")
    .tool(
        tool("cost")
            .read()
            .shareable()
            .describe("What a finished turn cost from its usage, in micro-dollars, with its cache part; or an upper estimate before it runs.")
            .input(json!({
                "type": "object",
                "properties": {
                    "model": {"type": "string"},
                    "usage": {"type": "object"},
                    "input_tokens": {"type": "integer"},
                    "max_tokens": {"type": "integer"}
                },
                "required": ["model"]
            })),
    )
    .tool(
        tool("daily")
            .read()
            .describe("The gateway's logs summed by UTC day and model family over the days ending today.")
            .input(json!({
                "type": "object",
                "properties": {
                    "logs": {"type": "array"},
                    "today": {"type": "string"},
                    "days": {"type": "integer"}
                },
                "required": ["logs", "today", "days"]
            })),
    )
    .tool(
        tool("report")
            .read()
            .describe("A provider's usage and cost report pages read into days.")
            .input(json!({
                "type": "object",
                "properties": {
                    "days": {"type": "array", "items": {"type": "string"}},
                    "usage": {"type": "array"},
                    "cost": {"type": "array"},
                    "unavailable": {"type": "array"}
                },
                "required": ["days"]
            })),
    )
    .tool(
        tool("reconcile")
            .read()
            .describe("The gateway's cost against the provider's, per day, with why they differ.")
            .input(json!({
                "type": "object",
                "properties": {
                    "gateway": {"type": "object"},
                    "truncated": {"type": "boolean"},
                    "provider": {"type": "object"},
                    "days": {"type": "array", "items": {"type": "string"}},
                    "today": {"type": "string"}
                },
                "required": ["gateway", "provider", "days", "today"]
            })),
    )
    .tool(
        tool("admin_key")
            .read()
            .describe("Whether a value has the shape of a key that reads Anthropic's Admin API. Never answers the value.")
            .input(json!({
                "type": "object",
                "properties": {"value": {"type": "string"}},
                "required": ["value"]
            })),
    )
    .problem(code(codes::KEY).summary("a key does not have the shape of an Admin API key"))
    .problem(code(codes::DAY).summary("a day or window cannot be read"))
    .placement(Placement::Inline)
}

/// `models.billing` as a pure capability.
pub struct Billing;

#[derive(Deserialize)]
struct CostArgs {
    model: String,
    #[serde(default)]
    usage: Option<Value>,
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    max_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct DailyArgs {
    logs: Vec<daily::Log>,
    today: String,
    days: usize,
}

#[derive(Deserialize)]
struct ReportArgs {
    days: Vec<String>,
    #[serde(default)]
    usage: Vec<Value>,
    #[serde(default)]
    cost: Vec<Value>,
    #[serde(default)]
    unavailable: Vec<Value>,
}

#[derive(Deserialize)]
struct ReconcileArgs {
    gateway: Value,
    #[serde(default)]
    truncated: bool,
    provider: Value,
    days: Vec<String>,
    today: String,
}

#[derive(Deserialize)]
struct KeyArgs {
    value: String,
}

/// The most days a window may hold.
pub const MAX_DAYS: usize = 366;

fn bad_day(message: impl Into<String>, at: &str) -> Problems {
    Problems::one(Problem::error(codes::DAY, message).at_path(at.to_string()))
}

impl Pure for Billing {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "cost" => {
                let a: CostArgs = args(input)?;
                let model = prices::canonical_model(&a.model);
                match (&a.usage, a.input_tokens, a.max_tokens) {
                    (Some(usage), _, _) => output(&json!({
                        "model": model,
                        "cost_micros": prices::cost_micros(&a.model, usage),
                        "cache_micros": prices::cache_cost_micros(
                            &a.model,
                            prices::cache_tokens(usage)
                        ),
                    })),
                    (None, Some(input), Some(max)) => output(&json!({
                        "model": model,
                        "estimate_micros": prices::estimate_micros(&a.model, input, max),
                        "price": prices::price_at(&a.model, input),
                    })),
                    _ => output(&json!({ "model": model, "price": prices::price(&a.model) })),
                }
            }
            "daily" => {
                let a: DailyArgs = args(input)?;
                if daily::day_of(&a.today) != Some(a.today.as_str()) {
                    return Err(bad_day("`today` must be a date, YYYY-MM-DD", "today"));
                }
                if a.days == 0 || a.days > MAX_DAYS {
                    return Err(bad_day(format!("`days` must be 1 to {MAX_DAYS}"), "days"));
                }
                output(&daily::daily(&a.logs, &a.today, a.days))
            }
            "report" => {
                let a: ReportArgs = args(input)?;
                let mut by_day: BTreeMap<String, billing::Day> = BTreeMap::new();
                let mut more = Vec::new();
                for page in &a.usage {
                    more.push(json!({"usage": billing::add_usage(&mut by_day, page)}));
                }
                for page in &a.cost {
                    more.push(json!({"cost": billing::add_cost(&mut by_day, page)}));
                }
                let mut answer = billing::answer(&a.days, &by_day, &a.unavailable);
                answer["pages"] = Value::Array(more);
                output(&answer)
            }
            "reconcile" => {
                let a: ReconcileArgs = args(input)?;
                output(&billing::reconcile(
                    &a.gateway,
                    a.truncated,
                    &a.provider,
                    &a.days,
                    &a.today,
                ))
            }
            "admin_key" => {
                let a: KeyArgs = args(input)?;
                billing::admin_key_shape(&a.value)?;
                output(&json!({ "shape": "ok" }))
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
