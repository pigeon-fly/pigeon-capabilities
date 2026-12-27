//! `media.ffmpeg`: the FFmpeg commands that probe, encode, join and check media, and what their
//! answers say. It runs nothing: a host does, in the container of `containers/media`.
//!
//! - [`probe_command`] and [`read`]: a file as a `media` probe.
//! - [`piece_command`], [`track_command`], [`join_list`] and [`join_command`]: a video, by its
//!   recipe. [`sound_command`]: a sound file.
//! - [`decode_command`], [`compare_piece_command`], [`compare_pictures_command`] and
//!   [`read_likeness`]: what `media::verify` needs measured.
#![forbid(unsafe_code)]

pub mod codes;
pub mod command;
pub mod read;

pub use command::{
    SAMPLE_FRAMES, compare_pictures_command, compare_piece_command, decode_command, join_command,
    join_list, piece_command, probe_command, sound_command, track_command,
};
pub use read::{read, read_likeness};

use pigeon_content::Kind;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problems, Pure, tool};
use pigeon_media::{Make, Probe, choose, frame, pieces};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `media.ffmpeg` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "media.ffmpeg",
        "The FFmpeg commands that probe, encode, join and check media, and what their answers say.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("read")
            .read()
            .describe("A file's probe, from what ffprobe printed.")
            .input(json!({
                "type": "object",
                "required": ["kind", "mime", "size", "answer"],
                "properties": {
                    "kind": { "type": "string" },
                    "mime": { "type": "string" },
                    "size": { "type": "integer" },
                    "answer": { "type": "object" }
                }
            })),
    )
    .tool(
        tool("commands")
            .read()
            .describe("The commands that make a probed video's or sound file's rendition.")
            .input(json!({
                "type": "object",
                "required": ["probe", "source"],
                "properties": { "probe": { "type": "object" }, "source": { "type": "string" } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `media.ffmpeg`'s tools.
pub struct Ffmpeg;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    kind: Kind,
    mime: String,
    size: u64,
    answer: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandsArgs {
    probe: Probe,
    source: String,
}

/// The commands for a file, its pieces under `/work`.
fn commands(probe: &Probe, source: &str) -> Result<Vec<Vec<String>>, Problems> {
    let Ok(recipe) = choose(probe)? else {
        return Ok(vec![]);
    };
    Ok(match (&recipe.make, &probe.picture) {
        (Make::Sound(r), _) => vec![sound_command(source, r, "/work/out.ogg")?],
        (Make::Video(r), Some(p)) => {
            let f = frame(p, r);
            let mut out = Vec::new();
            for piece in pieces(probe.duration_ms.unwrap_or(0), &f, r) {
                let to = format!("/work/{:05}.ts", piece.index);
                out.push(piece_command(source, p, &f, &piece, r, &to)?);
            }
            let track = probe.sound.as_ref().map(|_| "/work/sound.m4a");
            if let Some(t) = track {
                out.push(track_command(source, r, t)?);
            }
            out.push(join_command("/work/list.txt", track, "/work/out.mp4")?);
            out.push(decode_command("/work/out.mp4")?);
            out
        }
        _ => vec![],
    })
}

impl Pure for Ffmpeg {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "read" => {
                let a: ReadArgs = args(input)?;
                output(&read(a.kind, &a.mime, a.size, &a.answer.to_string())?)
            }
            "commands" => {
                let a: CommandsArgs = args(input)?;
                Ok(json!({ "commands": commands(&a.probe, &a.source)? }))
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
