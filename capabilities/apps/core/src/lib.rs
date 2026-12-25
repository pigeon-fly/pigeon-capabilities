//! `apps`: a space's own app. What the space's repository says of it ([`App`],
//! `.pigeon/app.toml`), its icon ([`icon::check`]), and one release with its states and the
//! steps it takes ([`Release`]). Pure: the host keeps the records and does the I/O.
#![forbid(unsafe_code)]

pub mod app;
pub mod codes;
pub mod icon;
pub mod release;

pub use app::{APP_TOML, App, valid_accent, valid_commit, valid_name, valid_sha256, valid_version};
pub use release::{
    Build, IPA_MAX, Ipa, Release, STALE_MS, State, Upload, WHY_MAX, next_build_number, valid_id,
};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "apps";

/// What `apps` is: its tools and problems.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        NAME,
        "A space's own app: what .pigeon/app.toml says, its icon, a release and its states, build numbers.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("check")
            .read()
            .describe("Reads .pigeon/app.toml's text: what the app shows, or every value it does not take.")
            .input(json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]})),
    )
    .tool(
        tool("next_build_number")
            .read()
            .describe("The next build number: one more than the highest of App Store Connect's and the space's own.")
            .input(json!({"type": "object", "properties": {
                "theirs": {"type": "integer"}, "ours": {"type": "integer"}}})),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `apps`' tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NumberArgs {
    #[serde(default)]
    theirs: Option<u64>,
    #[serde(default)]
    ours: Option<u64>,
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "check" => {
                let a: CheckArgs = args(input)?;
                output(&json!({ "app": App::parse(&a.text)? }))
            }
            "next_build_number" => {
                let a: NumberArgs = args(input)?;
                output(&json!({ "build_number": next_build_number(a.theirs, a.ours) }))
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
