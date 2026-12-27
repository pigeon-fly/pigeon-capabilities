//! The commands, as argument lists: nothing passes through a shell.
//!
//! A source is read where it is, by HTTP ranges or from a file. Everything made is a file in the
//! container, and the host stores it from there: ffmpeg ends before a `PUT` of its own is
//! answered, so its exit would not say that the output is kept.

use pigeon_kit::{Problem, Problems};
use pigeon_media::recipe::{SoundRecipe, VideoRecipe};
use pigeon_media::{Frame, Picture, Piece};

use crate::codes;

/// Frames compared at each place [`compare_piece`] looks.
pub const SAMPLE_FRAMES: u64 = 30;

/// A path or an address a command may name: an absolute path, or an `http://` address.
/// Anything else could read as an option, or as another of ffmpeg's protocols.
fn place(s: &str) -> Result<String, Problems> {
    let plain = s.bytes().all(|b| b.is_ascii_graphic());
    if plain && (s.starts_with('/') || s.starts_with("http://")) {
        return Ok(s.to_owned());
    }
    Err(Problems::one(
        Problem::error(
            codes::COMMAND,
            "a command names an absolute path or an http:// address, with no space",
        )
        .with("place", s.chars().take(200).collect::<String>()),
    ))
}

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split_whitespace().map(str::to_owned)
}

fn ffmpeg() -> Vec<String> {
    words("ffmpeg -nostdin -hide_banner -v error -y").collect()
}

/// `-i`, with the protocols a source may lead to: a file that is really a playlist reaches
/// nothing else.
fn input(out: &mut Vec<String>, source: &str) -> Result<(), Problems> {
    out.extend(words("-protocol_whitelist file,http,tcp -i"));
    out.push(place(source)?);
    Ok(())
}

/// A time of `us` microseconds, as ffmpeg reads it.
fn seconds(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// Everything ffprobe tells of a file, every tag included, as JSON for [`crate::read`]. The
/// host keeps the whole answer: a rendition carries no tag.
pub fn probe_command(source: &str) -> Result<Vec<String>, Problems> {
    let mut out: Vec<String> =
        words("ffprobe -hide_banner -v error -show_format -show_streams -of json").collect();
    input(&mut out, source)?;
    Ok(out)
}

/// The filters that bring a source's frames to `f`: its rate, its size, square pixels, and
/// standard colour. ffmpeg turns it upright before them.
fn filters(picture: &Picture, f: &Frame, r: &VideoRecipe) -> Result<String, Problems> {
    let mut chain = vec![
        // From the seek itself, so a piece whose first frame comes late still starts on time.
        format!("fps={}/{}:start_time=0", f.rate.num, f.rate.den),
        format!("scale={}:{}:flags=bicubic", f.width, f.height),
        "setsar=1".to_owned(),
    ];
    if picture.hdr {
        if r.tonemap != "hable-bt709" {
            return Err(Problems::one(Problem::error(
                codes::COMMAND,
                format!("no way to map HDR as `{}`", r.tonemap),
            )));
        }
        chain.extend(
            [
                "zscale=pin=bt2020:min=bt2020nc:t=linear:npl=100",
                "format=gbrpf32le",
                "zscale=p=bt709",
                "tonemap=hable:desat=0",
                "zscale=t=bt709:m=bt709:r=tv",
            ]
            .map(str::to_owned),
        );
    }
    chain.push(format!("format={}", r.pixels));
    Ok(chain.join(","))
}

/// Encodes one piece of a video, with no sound, as MPEG-TS at `to`.
pub fn piece_command(
    source: &str,
    picture: &Picture,
    f: &Frame,
    p: &Piece,
    r: &VideoRecipe,
    to: &str,
) -> Result<Vec<String>, Problems> {
    let mut out = ffmpeg();
    out.extend(["-ss".to_owned(), seconds(p.start_us)]);
    input(&mut out, source)?;
    // `V` is a video that is not a cover picture.
    out.extend(words("-map 0:V:0 -vf"));
    out.push(filters(picture, f, r)?);
    out.extend(words(&format!(
        "-frames:v {} -c:v {} -preset {} -crf {} -maxrate {}k -bufsize {}k -pix_fmt {} \
         -g {key} -keyint_min {key} -sc_threshold 0 -threads {}",
        p.frames,
        r.encoder,
        r.preset,
        r.crf,
        r.max_kbps,
        r.buffer_kbits,
        r.pixels,
        r.threads,
        key = f.key_frames,
    )));
    if picture.hdr {
        out.extend(words(
            "-color_primaries bt709 -color_trc bt709 -colorspace bt709 -color_range tv",
        ));
    }
    out.extend(words(
        "-map_metadata -1 -map_chapters -1 -flags:v +bitexact -fflags +bitexact -f mpegts",
    ));
    out.push(place(to)?);
    Ok(out)
}

/// Encodes a video's sound, whole, as an M4A at `to`: joined pieces of AAC would each carry
/// its encoder's own silence.
pub fn track_command(source: &str, r: &VideoRecipe, to: &str) -> Result<Vec<String>, Problems> {
    let mut out = ffmpeg();
    input(&mut out, source)?;
    out.extend(words(&format!(
        "-map 0:a:0 -vn -c:a {} -b:a {}k -ac {} -ar 48000 -threads 1 -map_metadata -1 \
         -map_chapters -1 -flags:a +bitexact -fflags +bitexact -f mp4",
        r.sound_encoder, r.sound_kbps, r.sound_channels
    )));
    out.push(place(to)?);
    Ok(out)
}

/// The list [`join_command`] reads: the pieces, in order.
pub fn join_list(pieces: &[String]) -> Result<String, Problems> {
    let mut out = String::from("ffconcat version 1.0\n");
    for p in pieces {
        let p = place(p)?;
        if !p.starts_with('/') || p.contains(['\'', '\\']) {
            return Err(Problems::one(
                Problem::error(codes::COMMAND, "a joined piece is a plain file").with("place", p),
            ));
        }
        out.push_str(&format!("file '{p}'\n"));
    }
    Ok(out)
}

/// Joins the pieces in `list` and the sound, if any, into an MP4 at `to`, encoding nothing. Its
/// index comes first, so a player can start before it has the file.
pub fn join_command(list: &str, track: Option<&str>, to: &str) -> Result<Vec<String>, Problems> {
    let mut out = ffmpeg();
    out.extend(words("-f concat -safe 0 -i"));
    out.push(place(list)?);
    if let Some(t) = track {
        out.push("-i".into());
        out.push(place(t)?);
    }
    out.extend(words("-map 0:v:0"));
    if track.is_some() {
        out.extend(words("-map 1:a:0"));
    }
    out.extend(words(
        "-c copy -map_metadata -1 -map_chapters -1 -fflags +bitexact -movflags +faststart -f mp4",
    ));
    out.push(place(to)?);
    Ok(out)
}

/// Encodes a sound file, whole, as Ogg Opus at `to`.
pub fn sound_command(source: &str, r: &SoundRecipe, to: &str) -> Result<Vec<String>, Problems> {
    let mut out = ffmpeg();
    input(&mut out, source)?;
    out.extend(words(&format!(
        "-map 0:a:0 -vn -c:a {} -b:a {}k -ac {} -ar {} -threads 1 -map_metadata -1 \
         -map_chapters -1 -flags:a +bitexact -fflags +bitexact -f ogg",
        r.encoder, r.kbps, r.channels, r.sample_rate
    )));
    out.push(place(to)?);
    Ok(out)
}

/// Decodes a whole file and keeps nothing: it ends with 0, and says nothing, only when every
/// frame decodes.
pub fn decode_command(file: &str) -> Result<Vec<String>, Problems> {
    let mut out: Vec<String> = words("ffmpeg -nostdin -hide_banner -v error -xerror").collect();
    input(&mut out, file)?;
    out.extend(words("-map 0 -fps_mode passthrough -f null -"));
    Ok(out)
}

/// Compares the first [`SAMPLE_FRAMES`] of piece `p` of a finished video with the source's,
/// brought to the same size, rate and colour. [`crate::read_likeness`] reads its stderr.
pub fn compare_piece_command(
    source: &str,
    made: &str,
    picture: &Picture,
    f: &Frame,
    p: &Piece,
    r: &VideoRecipe,
) -> Result<Vec<String>, Problems> {
    let mut out: Vec<String> = words("ffmpeg -nostdin -hide_banner -v info -nostats").collect();
    let at = seconds(p.start_us);
    for s in [source, made] {
        out.extend(["-ss".to_owned(), at.clone()]);
        input(&mut out, s)?;
    }
    let n = p.frames.min(SAMPLE_FRAMES);
    // Numbered from 0 on both sides, so frame is set against frame.
    let number = format!(
        "trim=end_frame={n},settb={}/{},setpts=N",
        f.rate.den, f.rate.num
    );
    out.push("-lavfi".into());
    out.push(format!(
        "[0:V:0]{},{number}[a];[1:v:0]fps={}/{}:start_time=0,format={},{number}[b];[a][b]ssim",
        filters(picture, f, r)?,
        f.rate.num,
        f.rate.den,
        r.pixels,
    ));
    out.extend(words("-f null -"));
    Ok(out)
}

/// Compares two pictures of one size. [`crate::read_likeness`] reads its stderr.
pub fn compare_pictures_command(a: &str, b: &str) -> Result<Vec<String>, Problems> {
    let mut out: Vec<String> = words("ffmpeg -nostdin -hide_banner -v info -nostats").collect();
    input(&mut out, a)?;
    input(&mut out, b)?;
    out.extend(words(
        "-lavfi [0:v:0]format=yuv420p[a];[1:v:0]format=yuv420p[b];[a][b]ssim -frames:v 1 -f null -",
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_names_only_plain_places() {
        for bad in [
            "-i",
            "source.mp4",
            "concat:/a|/b",
            "/tmp/a b",
            "https://x/",
            "",
            "/tmp/é",
        ] {
            assert_eq!(
                probe_command(bad).unwrap_err().codes(),
                [codes::COMMAND.as_str()],
                "{bad}"
            );
        }
        assert!(probe_command("http://media.internal/source").is_ok());
        assert!(join_list(&["/w/it's.ts".into()]).is_err());
        assert!(join_list(&["http://media.internal/p".into()]).is_err());
    }

    #[test]
    fn times_are_exact() {
        assert_eq!(seconds(60_060_000), "60.060000");
        assert_eq!(seconds(7), "0.000007");
    }
}
