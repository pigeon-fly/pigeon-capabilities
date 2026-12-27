//! `media`: how media is made lighter, without the tools that do it.
//!
//! - **Probe**: a file as a tool read it ([`Probe`]).
//! - **Recipes** are data with a version and a digest ([`Recipe`]). [`choose`] gives a file its
//!   recipe by its streams; [`worth`] says whether the result is kept.
//! - **Pieces**: a video is encoded in [`pieces`] that start on keyframes and are counted in
//!   frames, so a stopped run goes on from the last one stored.
//! - **Verify**: [`verify`] compares a rendition with its source.
#![forbid(unsafe_code)]

pub mod codes;
pub mod frame;
pub mod probe;
pub mod recipe;
pub mod verify;

pub use frame::{Frame, PIECE_BYTES, Piece, frame, pieces};
pub use probe::{Picture, Probe, Rate, Sound};
pub use recipe::{Keep, Make, Recipe, choose, easy_to_read, worth};
pub use verify::{LENGTH_MS, LIKE, Measured, verify};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `media` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "media",
        "How media is made lighter: which recipe a file gets, its size and pieces, and when the result is verified.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("plan")
            .read()
            .describe("The recipe a probed file gets, with a video's frame and pieces, or why none.")
            .input(json!({
                "type": "object",
                "required": ["probe"],
                "properties": { "probe": { "type": "object" } }
            })),
    )
    .tool(
        tool("verify")
            .read()
            .describe("Whether a rendition shows what its source shows, and whether it is kept.")
            .input(json!({
                "type": "object",
                "required": ["source", "made", "measured"],
                "properties": {
                    "source": { "type": "object" },
                    "made": { "type": "object" },
                    "measured": { "type": "object" }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `media`'s tools.
pub struct Media;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    probe: Probe,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyArgs {
    source: Probe,
    made: Probe,
    measured: Measured,
}

impl Pure for Media {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "plan" => {
                let a: PlanArgs = args(input)?;
                let recipe = match choose(&a.probe)? {
                    Ok(r) => r,
                    Err(keep) => return Ok(json!({ "keep": output(&keep)? })),
                };
                let mut out = json!({
                    "recipe": { "name": recipe.name, "version": recipe.version,
                                "digest": recipe.digest()?.to_string() },
                    "mime": recipe.mime(),
                });
                if let (Make::Video(r), Some(p)) = (&recipe.make, &a.probe.picture) {
                    let f = frame(p, r);
                    out["frame"] = output(&f)?;
                    if let Some(ms) = a.probe.duration_ms {
                        out["pieces"] = json!(pieces(ms, &f, r).len());
                    }
                }
                Ok(out)
            }
            "verify" => {
                let a: VerifyArgs = args(input)?;
                let recipe = match choose(&a.source)? {
                    Ok(r) => r,
                    Err(keep) => return Ok(json!({ "keep": output(&keep)? })),
                };
                let delta = verify(&a.source, &recipe, &a.made, &a.measured)?;
                let mut out = json!({ "worth": worth(&a.source, a.made.size) });
                if let Some(ms) = delta {
                    out["duration_delta_ms"] = json!(ms);
                }
                Ok(out)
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
