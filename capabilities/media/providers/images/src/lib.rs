//! `media.images`: the libvips commands that read and shrink pictures, and what their answers
//! say. It runs nothing: a host does, in the container of `containers/media`, on a file it has
//! put there.
//!
//! - [`header_command`] and [`read`]: a picture as a `media` probe.
//! - [`shrink_command`]: its rendition. [`reference_command`]: the same picture without loss,
//!   which `media.ffmpeg::compare_pictures_command` sets the rendition against.
#![forbid(unsafe_code)]

use pigeon_content::Kind;
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::problem::Code;
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use pigeon_media::recipe::PictureRecipe;
use pigeon_media::{Make, Picture, Probe, recipe};
use serde::Deserialize;
use serde_json::{Value, json};

/// A tool's answer does not read.
pub const ANSWER: Code = Code::new("media.images.answer");
/// A command was asked for something it cannot do.
pub const COMMAND: Code = Code::new("media.images.command");

const CODES: &[(Code, &str)] = &[
    (ANSWER, "A tool's answer does not read."),
    (COMMAND, "A command was asked for something it cannot do."),
];

fn refuse(what: &str) -> Problems {
    Problems::one(Problem::error(COMMAND, what))
}

/// An absolute path libvips takes as it is: `[` would begin a loader's options.
fn file(path: &str) -> Result<&str, Problems> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-');
    if path.starts_with('/') && path.bytes().all(plain) {
        Ok(path)
    } else {
        Err(refuse("a picture is an absolute path of a-z, 0-9 and /._-"))
    }
}

/// Everything libvips tells of a picture, every tag included, for [`read`]. The host keeps the
/// whole answer: a rendition carries no tag.
pub fn header_command(source: &str) -> Result<Vec<String>, Problems> {
    Ok(["vipsheader", "-a", file(source)?]
        .map(str::to_owned)
        .into())
}

fn shrink(source: &str, r: &PictureRecipe, to: String) -> Result<Vec<String>, Problems> {
    if r.colour != "srgb" {
        return Err(refuse("only sRGB is made"));
    }
    // `>`: never enlarged. It turns the picture upright unless told not to.
    Ok(vec![
        "vipsthumbnail".into(),
        file(source)?.into(),
        "--size".into(),
        format!("{0}x{0}>", r.long_edge),
        "--export-profile".into(),
        "srgb".into(),
        "--output".into(),
        to,
    ])
}

/// Makes a picture's rendition at `to`, a `.webp`.
pub fn shrink_command(source: &str, r: &PictureRecipe, to: &str) -> Result<Vec<String>, Problems> {
    if r.encoder != "libwebp" || !to.ends_with(".webp") {
        return Err(refuse("only WebP is made, at a path ending in .webp"));
    }
    shrink(source, r, format!("{}[Q={},strip]", file(to)?, r.quality))
}

/// Makes the same picture without loss at `to`, a `.png`.
pub fn reference_command(
    source: &str,
    r: &PictureRecipe,
    to: &str,
) -> Result<Vec<String>, Problems> {
    if !to.ends_with(".png") {
        return Err(refuse("a reference is a .png"));
    }
    shrink(source, r, format!("{}[compression=1,strip]", file(to)?))
}

/// The probe of a picture sniffed as `mime`, `size` bytes long, from what [`header_command`]
/// prints.
pub fn read(mime: &str, size: u64, answer: &str) -> Result<Probe, Problems> {
    let field = |name: &str| {
        answer
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
            .map(str::trim)
    };
    let number = |name: &str| field(name).and_then(|v| v.parse::<u32>().ok());
    let missing = |name: &str| {
        Problems::one(Problem::error(
            ANSWER,
            format!("vipsheader's answer has no {name}"),
        ))
    };
    let loader = field("vips-loader").ok_or_else(|| missing("vips-loader"))?;
    let codec = match field("heif-compression") {
        Some(c) => c,
        None => loader
            .split("load")
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(loader),
    };
    let bits = number("bits-per-sample").unwrap_or(match field("format") {
        Some("uchar" | "char") | None => 8,
        Some("ushort" | "short") => 16,
        Some(_) => 32,
    });
    // EXIF's orientations: 3 and 4 are half a turn, 5 to 8 lie on their side.
    let rotation = match number("orientation") {
        Some(3 | 4) => 180,
        Some(5 | 6) => 90,
        Some(7 | 8) => 270,
        _ => 0,
    };
    // A HEIC's other images are a burst's or a depth map's: the primary one is the picture.
    let animated = !loader.starts_with("heif") && number("n-pages").is_some_and(|n| n > 1);
    Ok(Probe {
        kind: Kind::Image,
        mime: mime.to_owned(),
        size,
        duration_ms: None,
        picture: Some(Picture {
            codec: codec.to_owned(),
            width: number("width").ok_or_else(|| missing("width"))?,
            height: number("height").ok_or_else(|| missing("height"))?,
            rotation,
            bit_depth: u8::try_from(bits).unwrap_or(8),
            hdr: false,
            rate: None,
            animated,
        }),
        sound: None,
    })
}

/// What `media.images` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "media.images",
        "The libvips commands that read and shrink pictures, and what their answers say.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("read")
            .read()
            .describe("A picture's probe, from what vipsheader printed.")
            .input(json!({
                "type": "object",
                "required": ["mime", "size", "answer"],
                "properties": {
                    "mime": { "type": "string" },
                    "size": { "type": "integer" },
                    "answer": { "type": "string" }
                }
            })),
    )
    .tool(
        tool("commands")
            .read()
            .describe("The commands that read a picture and make its rendition.")
            .input(json!({
                "type": "object",
                "required": ["source"],
                "properties": { "source": { "type": "string" } }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in CODES {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `media.images`' tools.
pub struct Images;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    mime: String,
    size: u64,
    answer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandsArgs {
    source: String,
}

impl Pure for Images {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "read" => {
                let a: ReadArgs = args(input)?;
                output(&read(&a.mime, a.size, &a.answer)?)
            }
            "commands" => {
                let a: CommandsArgs = args(input)?;
                let Make::Picture(r) = recipe::picture().make else {
                    return Err(refuse("the picture recipe makes no picture"));
                };
                Ok(json!({ "commands": [
                    header_command(&a.source)?,
                    shrink_command(&a.source, &r, "/work/out.webp")?,
                    reference_command(&a.source, &r, "/work/reference.png")?,
                ] }))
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
    fn a_picture_is_a_plain_path() {
        for bad in ["-a", "p.jpg", "/w/p.jpg[shrink=8]", "/w/a b.jpg", ""] {
            assert_eq!(
                header_command(bad).unwrap_err().codes(),
                [COMMAND.as_str()],
                "{bad}"
            );
        }
    }
}
