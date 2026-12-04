//! How the platform's Workers are doing, from metrics, logs and billable usage: the queries to
//! send and how their answers fold. The host mints the tokens, sends the queries and reads
//! the records.

use std::collections::BTreeMap;

use pigeon_kit::Problems;
use serde_json::{Value, json};

/// The longest a message is kept, in characters.
const MESSAGE_CHARS: usize = 200;
/// How many error messages are kept per Worker.
const TOP_ERRORS: usize = 5;
/// Workers list price, dollars per million requests, before included usage.
const PER_MILLION_REQUESTS: f64 = 0.30;
/// Workers list price, dollars per million CPU milliseconds, before included usage.
const PER_MILLION_CPU_MS: f64 = 0.02;

/// The GraphQL query for per-script invocations, and its variables, for `account` between the
/// ISO times `from` and `to`.
pub fn graphql_query(account: &str, from: &str, to: &str) -> Value {
    let query = "query($tag: string, $from: Time, $to: Time) { viewer { accounts(filter: \
        {accountTag: $tag}) { workersInvocationsAdaptive(limit: 10000, filter: \
        {datetime_geq: $from, datetime_leq: $to}) { sum { requests errors subrequests } \
        quantiles { cpuTimeP50 cpuTimeP99 wallTimeP50 wallTimeP99 } \
        dimensions { scriptName status datetimeHour } } } } }";
    json!({ "query": query, "variables": { "tag": account, "from": from, "to": to } })
}

/// What one script did in the window.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Script {
    pub requests: f64,
    pub errors: f64,
    pub by_status: BTreeMap<String, f64>,
    cpu_p50_weighted: f64,
    pub cpu_p99_us: f64,
    wall_p50_weighted: f64,
    pub wall_p99_us: f64,
}

impl Script {
    /// The error rate, 0 when there were no requests.
    pub fn error_rate(&self) -> f64 {
        if self.requests > 0.0 {
            self.errors / self.requests
        } else {
            0.0
        }
    }

    /// The script as JSON. Times are answered in milliseconds; Cloudflare gives microseconds.
    pub fn public(&self) -> Value {
        let p50 = |w: f64| {
            if self.requests > 0.0 {
                w / self.requests / 1000.0
            } else {
                0.0
            }
        };
        json!({
            "requests": self.requests, "errors": self.errors, "error_rate": self.error_rate(),
            "by_status": self.by_status,
            "cpu_ms_p50": p50(self.cpu_p50_weighted), "cpu_ms_p99": self.cpu_p99_us / 1000.0,
            "wall_ms_p50": p50(self.wall_p50_weighted), "wall_ms_p99": self.wall_p99_us / 1000.0,
        })
    }

    /// The CPU milliseconds the window used, roughly: the median times the requests.
    pub fn cpu_ms_estimate(&self) -> f64 {
        self.cpu_p50_weighted / 1000.0
    }
}

/// Folds the GraphQL answer's rows (one per script and status) into one entry per script.
/// The median is weighted by requests and the p99 is the largest, since quantiles cannot be
/// merged exactly.
pub fn fold_invocations(answer: &Value) -> BTreeMap<String, Script> {
    let rows = answer["data"]["viewer"]["accounts"][0]["workersInvocationsAdaptive"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out: BTreeMap<String, Script> = BTreeMap::new();
    for row in &rows {
        let Some(name) = row["dimensions"]["scriptName"].as_str() else {
            continue;
        };
        let n = |v: &Value| v.as_f64().unwrap_or(0.0);
        let s = out.entry(name.to_string()).or_default();
        let requests = n(&row["sum"]["requests"]);
        s.requests += requests;
        s.errors += n(&row["sum"]["errors"]);
        let status = row["dimensions"]["status"].as_str().unwrap_or("unknown");
        *s.by_status.entry(status.to_string()).or_default() += requests;
        let q = &row["quantiles"];
        s.cpu_p50_weighted += n(&q["cpuTimeP50"]) * requests;
        s.wall_p50_weighted += n(&q["wallTimeP50"]) * requests;
        s.cpu_p99_us = s.cpu_p99_us.max(n(&q["cpuTimeP99"]));
        s.wall_p99_us = s.wall_p99_us.max(n(&q["wallTimeP99"]));
    }
    out
}

/// The fewest requests in the two hours after a deploy for a spike to be judged.
const SPIKE_MIN_REQUESTS: f64 = 20.0;
/// The fewest errors in the two hours after a deploy that can count as a spike.
const SPIKE_MIN_ERRORS: f64 = 3.0;
/// How many times the window's error rate the rate after a deploy must exceed.
const SPIKE_FACTOR: f64 = 2.0;
/// One hour in milliseconds.
const HOUR_MS: i64 = 3_600_000;

/// Milliseconds since the epoch for exactly `YYYY-MM-DDTHH:MM:SSZ`, or None for any other text.
fn parse_utc(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> {
        let part = text.get(a..z)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, s) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    // Days from civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + s * 1000)
}

/// Per script, per hour start (ms, UTC): (requests, errors). Rows without a readable
/// `datetimeHour` are skipped.
pub fn fold_hourly(answer: &Value) -> BTreeMap<String, BTreeMap<i64, (f64, f64)>> {
    let rows = answer["data"]["viewer"]["accounts"][0]["workersInvocationsAdaptive"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out: BTreeMap<String, BTreeMap<i64, (f64, f64)>> = BTreeMap::new();
    for row in &rows {
        let (Some(name), Some(hour)) = (
            row["dimensions"]["scriptName"].as_str(),
            row["dimensions"]["datetimeHour"]
                .as_str()
                .and_then(parse_utc),
        ) else {
            continue;
        };
        let e = out
            .entry(name.to_string())
            .or_default()
            .entry(hour)
            .or_default();
        e.0 += row["sum"]["requests"].as_f64().unwrap_or(0.0);
        e.1 += row["sum"]["errors"].as_f64().unwrap_or(0.0);
    }
    out
}

/// Deploys that succeeded and were followed by an error spike: in the hour bucket holding
/// `finished_at` plus the next one, at least 20 requests, at least 3 errors and an error rate
/// above twice `window_rate`.
pub fn spike_after_deploy(
    hourly: &BTreeMap<i64, (f64, f64)>,
    deploys: &[Value],
    window_rate: f64,
) -> Vec<Value> {
    let ok = "succeeded";
    let mut out = Vec::new();
    for d in deploys {
        let Some(finished) = d["finished_at"].as_i64() else {
            continue;
        };
        if d["state"] != ok {
            continue;
        }
        let start = finished.div_euclid(HOUR_MS) * HOUR_MS;
        let (mut requests, mut errors) = (0.0, 0.0);
        for key in [start, start + HOUR_MS] {
            if let Some((r, e)) = hourly.get(&key) {
                requests += r;
                errors += e;
            }
        }
        let rate = if requests > 0.0 {
            errors / requests
        } else {
            0.0
        };
        if requests >= SPIKE_MIN_REQUESTS
            && errors >= SPIKE_MIN_ERRORS
            && rate > SPIKE_FACTOR * window_rate
        {
            out.push(json!({
                "deploy": d["id"], "landing": d["landing"], "commit": d["commit"],
                "finished_at": finished, "requests_after": requests,
                "errors_after": errors, "rate_after": rate, "window_rate": window_rate,
            }));
        }
    }
    out
}

/// The logs query body: error lines counted by Worker and message, between `from_ms` and
/// `to_ms`. `id` is any ad-hoc query id.
pub fn telemetry_query(id: &str, from_ms: i64, to_ms: i64) -> Value {
    json!({
        "queryId": id,
        "timeframe": { "from": from_ms, "to": to_ms },
        "view": "calculations",
        "limit": 50,
        "parameters": {
            "calculations": [{ "operator": "count" }],
            "filters": [{ "key": "$metadata.level", "operation": "eq", "type": "string", "value": "error" }],
            "groupBys": [
                { "type": "string", "value": "$metadata.service" },
                { "type": "string", "value": "$metadata.message" }
            ],
        },
    })
}

/// The logs query body that counts every event by Worker, any level: which Workers' logs hold
/// anything in the window.
pub fn telemetry_services_query(id: &str, from_ms: i64, to_ms: i64) -> Value {
    json!({
        "queryId": id,
        "timeframe": { "from": from_ms, "to": to_ms },
        "view": "calculations",
        "limit": 100,
        "parameters": {
            "calculations": [{ "operator": "count" }],
            "groupBys": [{ "type": "string", "value": "$metadata.service" }],
        },
    })
}

/// The Workers that [`telemetry_services_query`]'s result has any events for.
pub fn fold_services(result: &Value) -> std::collections::BTreeSet<String> {
    result["calculations"][0]["aggregates"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| row["groups"].as_array().into_iter().flatten())
        .filter(|g| g["key"] == "$metadata.service")
        .filter_map(|g| g["value"].as_str().map(str::to_string))
        .collect()
}

/// Folds the logs query's result into the top five messages per Worker, each redacted
/// ([`redact`]) and cut to 200 characters. Groups are read as `{key, value}` pairs next to a `count`.
pub fn fold_errors(result: &Value) -> BTreeMap<String, Vec<Value>> {
    fold_errors_top(result, TOP_ERRORS)
}

/// The most error messages `observability_errors` keeps per Worker.
const ERRORS_MAX_LIMIT: usize = 20;
/// The longest Worker name `observability_errors` accepts, in bytes.
const ERRORS_MAX_WORKER: usize = 100;
/// What `observability_errors` says about its missing `run` filter.
const NO_RUN_FILTER: &str = "no run filter exists: log lines carry no run tag, so errors cannot \
                             be narrowed to one AI agent run";

/// The checked arguments of `observability_errors`: the Worker script to keep, the window in
/// hours and the most messages per Worker.
#[derive(Debug, PartialEq)]
pub struct ErrorsArgs {
    /// One script name, or `None` for every Worker.
    pub worker: Option<String>,
    /// The window, 1 to 168 hours.
    pub hours: u64,
    /// The most messages kept per Worker, 1 to 20.
    pub limit: usize,
}

/// Checks `observability_errors`'s arguments. `hours` is capped like the summary's (1 to 168,
/// 24 by default) and `limit` is 1 to 20 (5 by default). A value of the wrong type is refused.
pub fn errors_args(args: &Value) -> Result<ErrorsArgs, Problems> {
    let worker = match &args["worker"] {
        Value::Null => None,
        Value::String(s) if !s.trim().is_empty() && s.len() <= ERRORS_MAX_WORKER => {
            Some(s.trim().to_string())
        }
        _ => {
            return Err(crate::invalid(format!(
                "`worker` must be a script name of 1 to {ERRORS_MAX_WORKER} bytes"
            )));
        }
    };
    let whole = |key: &str, default: u64| -> Result<u64, Problems> {
        match &args[key] {
            Value::Null => Ok(default),
            v => v.as_u64().ok_or_else(|| {
                crate::invalid(format!("`{key}` must be a whole number, 1 or more"))
            }),
        }
    };
    Ok(ErrorsArgs {
        worker,
        hours: whole("hours", 24)?.clamp(1, 168),
        limit: (whole("limit", TOP_ERRORS as u64)?.clamp(1, ERRORS_MAX_LIMIT as u64)) as usize,
    })
}

/// The answer of `observability_errors` from folded data. `scripts` is the metrics fold (counts
/// and `by_status`), `messages` the log fold, `known` the platform's script names. A `worker`
/// that is not known answers no Workers and lists the known names.
pub fn errors_answer(
    scripts: &BTreeMap<String, Script>,
    messages: &BTreeMap<String, Vec<Value>>,
    known: &[String],
    ask: &ErrorsArgs,
) -> Value {
    let mut names: std::collections::BTreeSet<String> = known.iter().cloned().collect();
    names.extend(scripts.keys().cloned());
    names.extend(messages.keys().cloned());
    let listed: Vec<String> = names.iter().cloned().collect();
    let chosen: Vec<&String> = match &ask.worker {
        Some(w) => names.get(w).into_iter().collect(),
        None => names.iter().collect(),
    };
    let workers: Vec<Value> = chosen
        .into_iter()
        .map(|name| {
            let s = scripts.get(name).cloned().unwrap_or_default();
            let top: Vec<Value> = messages
                .get(name)
                .map(|m| m.iter().take(ask.limit).cloned().collect())
                .unwrap_or_default();
            json!({
                "script": name, "requests": s.requests, "errors": s.errors,
                "by_status": s.by_status, "top_errors": top,
            })
        })
        .collect();
    let mut out = json!({
        "window_hours": ask.hours,
        "workers": workers,
        "run_filter": NO_RUN_FILTER,
    });
    if ask.worker.is_some() && workers_empty(&out) {
        out["known_workers"] = json!(listed);
        out["note"] = json!("no Worker has that script name; known names are listed");
    }
    out
}

/// Whether `answer` lists no Workers.
fn workers_empty(answer: &Value) -> bool {
    answer["workers"].as_array().is_none_or(Vec::is_empty)
}

/// [`fold_errors`] keeping `keep` messages per Worker.
pub fn fold_errors_top(result: &Value, keep: usize) -> BTreeMap<String, Vec<Value>> {
    let rows = result["calculations"][0]["aggregates"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out: BTreeMap<String, Vec<(f64, String)>> = BTreeMap::new();
    for row in &rows {
        let mut service = None;
        let mut message = String::new();
        for g in row["groups"].as_array().into_iter().flatten() {
            let value = g["value"].as_str().unwrap_or_default();
            match g["key"].as_str() {
                Some("$metadata.service") => service = Some(value.to_string()),
                Some("$metadata.message") => message = value.to_string(),
                _ => {}
            }
        }
        if let Some(service) = service {
            let count = row["count"].as_f64().unwrap_or(0.0);
            out.entry(service).or_default().push((count, message));
        }
    }
    out.into_iter()
        .map(|(service, mut v)| {
            v.sort_by(|a, b| b.0.total_cmp(&a.0));
            let top = v
                .into_iter()
                .take(keep)
                .map(|(count, m)| json!({ "count": count, "message": cut(&redact(&m)) }))
                .collect();
            (service, top)
        })
        .collect()
}

/// The characters that can be part of a URL, an email or a token: what [`redact`] looks at.
fn wordy(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._%+-/=:@?&~#".contains(c)
}

/// Whether `piece` looks like a secret: 20 characters or more of letters, digits, `_`, `-` and
/// `.`, with both letters and digits. Tokens, keys, JWTs, hex and UUID ids all match; words and
/// version numbers do not.
fn secret_like(piece: &str) -> bool {
    piece.len() >= 20
        && piece
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
        && piece.chars().any(|c| c.is_ascii_digit())
        && piece.chars().any(|c| c.is_ascii_alphabetic())
}

/// One run of [`wordy`] characters, redacted: a URL query becomes `?[query]`, an email
/// `[email]`, and each piece between `/`, `:`, `=`, `&`, `?`, `#`, `@`, `+`, `%` or `~` that is
/// [`secret_like`] becomes `[redacted]`.
fn redact_run(run: &str) -> String {
    let (head, query) = match run.find('?') {
        Some(i) if run[i..].len() > 1 => (&run[..i], true),
        _ => (run, false),
    };
    let at = head.find('@');
    if at.is_some_and(|i| i > 0 && head[i + 1..].contains('.')) && !head.contains("://") {
        return "[email]".to_string();
    }
    let mut out = String::new();
    let mut piece = String::new();
    let flush = |piece: &mut String, out: &mut String| {
        out.push_str(if secret_like(piece) {
            "[redacted]"
        } else {
            piece
        });
        piece.clear();
    };
    for c in head.chars() {
        if "/:=&?#@+%~".contains(c) {
            flush(&mut piece, &mut out);
            out.push(c);
        } else {
            piece.push(c);
        }
    }
    flush(&mut piece, &mut out);
    if query {
        out.push_str("?[query]");
    }
    out
}

/// `text` with what could be a secret or a person taken out: URL queries (one-use codes ride in
/// them), emails, and token-like strings. Error-level log lines are returned word for word
/// otherwise, and an upstream error or an uncaught exception can carry a response body.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    for c in text.chars() {
        if wordy(c) {
            run.push(c);
        } else {
            if !run.is_empty() {
                out.push_str(&redact_run(&run));
                run.clear();
            }
            out.push(c);
        }
    }
    if !run.is_empty() {
        out.push_str(&redact_run(&run));
    }
    out
}

/// `text` cut to 200 characters.
pub fn cut(text: &str) -> String {
    text.chars().take(MESSAGE_CHARS).collect()
}

/// Billable usage rows kept to the whitelisted FOCUS fields, summed per `ServiceName` and
/// `ConsumedUnit`, so requests and CPU time never add together. Every
/// other field, such as the billing account's name and id, is dropped.
pub fn fold_billing(result: &Value) -> Vec<Value> {
    let rows = result
        .as_array()
        .or_else(|| result["data"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut by: BTreeMap<(String, String), Value> = BTreeMap::new();
    for row in &rows {
        let Some(name) = row["ServiceName"].as_str() else {
            continue;
        };
        // Live rows often carry an empty `ConsumedUnit` (Workers requests, Durable Objects
        // requests): fall back to `PricingUnit`, then `ChargeDescription`, so two meters of one
        // service never add together under an empty unit.
        let unit = ["ConsumedUnit", "PricingUnit", "ChargeDescription"]
            .iter()
            .filter_map(|k| row[*k].as_str())
            .find(|s| !s.trim().is_empty())
            .unwrap_or("unspecified");
        let entry = by
            .entry((name.to_string(), unit.to_string()))
            .or_insert_with(|| {
                let mut kept =
                    json!({ "ServiceName": name, "ConsumedQuantity": 0.0, "BilledCost": 0.0 });
                kept["ConsumedUnit"] = json!(unit);
                for k in [
                    "ServiceFamilyName",
                    "BillingCurrency",
                    "ChargePeriodStart",
                    "ChargePeriodEnd",
                ] {
                    if let Some(s) = row[k].as_str() {
                        kept[k] = json!(s);
                    }
                }
                kept
            });
        for k in ["ConsumedQuantity", "BilledCost"] {
            let add = number(&row[k]);
            entry[k] = json!(entry[k].as_f64().unwrap_or(0.0) + add);
        }
    }
    by.into_values().collect()
}

/// A number that Cloudflare may send as a JSON number or a string.
fn number(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0.0)
}

/// The Workers list-price estimate in dollars for `requests` and `cpu_ms`, before included usage.
pub fn workers_estimate(requests: f64, cpu_ms: f64) -> f64 {
    requests / 1e6 * PER_MILLION_REQUESTS + cpu_ms / 1e6 * PER_MILLION_CPU_MS
}
