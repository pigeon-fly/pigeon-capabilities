//! `apps.publish`: releases a space's own iOS app, as approved writes.
//!
//! - `identity` ([`IdentitySpec`]): the signing identity, made or renewed: the Worker's own key,
//!   a distribution certificate, an App Store profile.
//! - `start` ([`StartSpec`]): one release: a build on a Mac at one commit, signed, uploaded to
//!   App Store Connect.
//!
//! Both are state machines without I/O: the host keeps a record, asks [`IdentityRun::next`] or
//! [`start::next`] what to do, does it, and keeps the record again. Which code may be signed,
//! and when, is a person's to approve: neither write is a delegate's.
#![forbid(unsafe_code)]

pub mod codes;
pub mod identity;
pub mod settings;
pub mod start;

pub use identity::{Identity, IdentityRun, IdentitySpec, IdentityStep, Stage};
pub use settings::{Settings, options};
pub use start::{Next, StartSpec, next};

use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// The component's name.
pub const NAME: &str = "apps.publish";
/// The Worker secret holding the distribution key: made by the Worker, never entered.
pub const DIST_KEY: &str = "APPLE_DIST_KEY";

pub(crate) fn no(code: pigeon_kit::Code, why: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, why))
}

/// What both writes' changes name.
fn ids(space: &str, run: &str, bundle_id: &str, team_id: &str) -> Problems {
    let mut out = Problems::new();
    let mut must = |ok: bool, path: &str, why: &str| {
        if !ok {
            out.push(Problem::error(codes::JOB, why).at_path(path));
        }
    };
    must(!space.is_empty(), "space", "the space is named");
    must(
        pigeon_apps::valid_id(run),
        "run",
        "an id is 1 to 64 of a-z, 0-9 and -",
    );
    must(
        pigeon_apps_apple::valid_bundle_id(bundle_id),
        "bundle_id",
        "a bundle id is letters, digits and - in parts with dots",
    );
    must(
        pigeon_apps_apple::valid_ten(team_id),
        "team_id",
        "a team id is ten capitals and digits",
    );
    out
}

/// A new run's id: the day, what it is, and six hex characters of `env`'s chance.
pub fn new_run(env: &Env, what: &str) -> String {
    let day = pigeon_kit::env::format_time(env.now_ms);
    let day: String = day.chars().take(10).filter(|c| *c != '-').collect();
    let [a, b, c] = env.bytes::<3>(NAME);
    format!("{day}-{what}-{a:02x}{b:02x}{c:02x}")
}

/// What `apps.publish` is: its options, tools, writes and problems.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        NAME,
        "Releases a space's own iOS app: its signing identity and each release, as approved writes.",
        pigeon_kit::version!(),
    )
    .depends("apps", "^0.1")
    .depends("apps.apple", "^0.1")
    .tool(
        tool("app")
            .read()
            .describe("The app a space's record selects: its ids, its builder and what it may do; never a secret.")
            .input(json!({"type": "object", "properties": {"record": {"type": "object"}}, "required": ["record"]})),
    )
    .tool(
        tool("identity")
            .write()
            .describe("Make or renew the app's signing identity.")
            .input(json!({"type": "object", "required": ["job"]})),
    )
    .tool(
        tool("start")
            .write()
            .describe("Release the app: build it at a commit, sign it and upload it to App Store Connect.")
            .input(json!({"type": "object", "required": ["job"]})),
    )
    .write(
        write("identity")
            .summary("Make or renew the app's signing identity at Apple; the key and certificate there are kept while they hold")
            .effects(&[Effect::Create, Effect::Update]),
    )
    .write(
        write("start")
            .summary("Build the app at a commit, sign it and upload it to App Store Connect")
            .effects(&[Effect::Create, Effect::Spend, Effect::Expose]),
    )
    .placement(Placement::Inline);
    for spec in options() {
        d = d.option(spec);
    }
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `apps.publish`' tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppArgs {
    record: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobArgs<T> {
    job: T,
}

/// The app of a record (as JSON): its rows, or that it selects none.
fn app(record: &Value) -> Value {
    let none = Map::new();
    let options = record["capabilities"][NAME]["options"].as_object();
    let o = options.unwrap_or(&none);
    let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let on = |k: &str| o.get(k).and_then(Value::as_bool).unwrap_or(false);
    json!({
        "selected": options.is_some(),
        "bundle_id": text("bundle_id"),
        "team_id": text("team_id"),
        "builder": match text("buildkite_org") {
            "" => String::new(),
            org => format!("{org}/{}", text("buildkite_pipeline")),
        },
        "sign_in": on("sign_in"),
        "push": on("push"),
    })
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "app" => {
                let a: AppArgs = args(input)?;
                output(&app(&a.record))
            }
            "identity" => {
                let a: JobArgs<IdentitySpec> = args(input)?;
                a.job.check().into_result(())?;
                let s = Subject::typed(Address::new(&a.job.space, NAME, "identity"), &a.job)?;
                output(&json!({ "subjects": [s], "says": a.job.says() }))
            }
            "start" => {
                let a: JobArgs<StartSpec> = args(input)?;
                a.job.check().into_result(())?;
                let s = Subject::typed(Address::new(&a.job.space, NAME, "start"), &a.job)?;
                output(&json!({ "subjects": [s], "says": a.job.says() }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn neither_write_destroys_or_is_a_delegates() {
        for w in declaration().writes {
            assert!(!w.destructive(), "{}", w.name);
            assert!(w.delegable.is_empty(), "{}", w.name);
        }
    }

    #[test]
    fn a_run_is_named_by_its_day() {
        let env = Env {
            now_ms: 1_798_156_800_000,
            entropy: [7; 32],
        };
        let r = new_run(&env, "app");
        assert!(
            r.starts_with("20261225-app-") && pigeon_apps::valid_id(&r),
            "{r}"
        );
    }
}
