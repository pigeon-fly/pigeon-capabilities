//! What ffprobe says of a file, as a [`Probe`].

use pigeon_content::Kind;
use pigeon_kit::{Problem, Problems};
use pigeon_media::{Picture, Probe, Rate, Sound};
use serde::Deserialize;

use crate::codes;

#[derive(Deserialize, Default)]
struct Answer {
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    format: Format,
}

#[derive(Deserialize, Default)]
struct Format {
    duration: Option<String>,
}

#[derive(Deserialize, Default)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize, Default)]
struct SideData {
    rotation: Option<f64>,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    sample_aspect_ratio: Option<String>,
    pix_fmt: Option<String>,
    color_transfer: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    channels: Option<u16>,
    sample_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

/// `num/den` or `num:den`, neither zero.
fn ratio(s: Option<&str>, by: char) -> Option<(u32, u32)> {
    let (a, b) = s?.split_once(by)?;
    let (a, b) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0 && b > 0).then_some((a, b))
}

/// `12.345678` seconds as milliseconds, with no float.
fn millis(s: Option<&str>) -> Option<u64> {
    let s = s?;
    let (whole, part) = s.split_once('.').unwrap_or((s, ""));
    let digits: String = part.chars().chain("000".chars()).take(3).collect();
    let whole: u64 = whole.parse().ok()?;
    whole.checked_mul(1000)?.checked_add(digits.parse().ok()?)
}

/// The bits a sample has, by the pixel format's name: `yuv420p10le` is 10, `yuv420p` is 8.
fn depth(pix_fmt: &str) -> u8 {
    let name = pix_fmt
        .strip_suffix("le")
        .or_else(|| pix_fmt.strip_suffix("be"));
    match name {
        Some(n) if n.ends_with("16") => 16,
        Some(n) if n.ends_with("14") => 14,
        Some(n) if n.ends_with("12") => 12,
        Some(n) if n.ends_with("10") => 10,
        Some(n) if n.ends_with('9') => 9,
        _ => 8,
    }
}

/// Clockwise degrees to turn it for showing. ffprobe counts the other way, and may say -90.
fn turned(rotation: f64) -> u16 {
    let quarters = (-rotation / 90.0).round().rem_euclid(4.0);
    match quarters {
        1.0 => 90,
        2.0 => 180,
        3.0 => 270,
        _ => 0,
    }
}

/// The probe of a file sniffed as `kind` and `mime`, `size` bytes long, from the JSON that
/// [`crate::probe_command`] prints. A cover picture is not a picture. Pixels that are not
/// square are counted by the width they show.
pub fn read(kind: Kind, mime: &str, size: u64, answer: &str) -> Result<Probe, Problems> {
    let a: Answer = serde_json::from_str(answer).map_err(|e| {
        Problems::one(Problem::error(
            codes::ANSWER,
            format!("ffprobe's answer does not read: {e}"),
        ))
    })?;
    let of = |what: &str| {
        a.streams
            .iter()
            .find(|s| s.codec_type.as_deref() == Some(what) && s.disposition.attached_pic == 0)
    };
    let (moving, heard) = (of("video"), of("audio"));
    let picture = moving.and_then(|s| {
        let (width, height) = (s.width?, s.height?);
        let shown = match ratio(s.sample_aspect_ratio.as_deref(), ':') {
            Some((x, y)) if x != y => {
                let wide = (u64::from(width) * u64::from(x) + u64::from(y) / 2) / u64::from(y);
                u32::try_from(wide).unwrap_or(width).max(1)
            }
            _ => width,
        };
        let rate = ratio(s.avg_frame_rate.as_deref(), '/')
            .or_else(|| ratio(s.r_frame_rate.as_deref(), '/'));
        Some(Picture {
            codec: s.codec_name.clone().unwrap_or_default(),
            width: shown,
            height,
            rotation: s
                .side_data_list
                .iter()
                .find_map(|d| d.rotation)
                .map_or(0, turned),
            bit_depth: depth(s.pix_fmt.as_deref().unwrap_or_default()),
            hdr: matches!(
                s.color_transfer.as_deref(),
                Some("arib-std-b67" | "smpte2084")
            ),
            rate: rate.map(|(num, den)| Rate { num, den }),
            animated: false,
        })
    });
    let sound = heard.and_then(|s| {
        Some(Sound {
            codec: s.codec_name.clone().unwrap_or_default(),
            channels: s.channels.filter(|c| *c > 0)?,
            sample_rate: s.sample_rate.as_deref()?.parse().ok()?,
        })
    });
    let duration_ms = millis(a.format.duration.as_deref())
        .or_else(|| millis(moving.or(heard).and_then(|s| s.duration.as_deref())));
    Ok(Probe {
        kind,
        mime: mime.to_owned(),
        size,
        duration_ms,
        picture,
        sound,
    })
}

/// The likeness ffmpeg's `ssim` filter reports on its last line (`… All:0.973210 (15.7)`), in
/// thousandths, rounded down.
pub fn read_likeness(stderr: &str) -> Result<u16, Problems> {
    let all = stderr
        .lines()
        .rev()
        .filter(|l| l.contains("SSIM"))
        .find_map(|l| l.split("All:").nth(1))
        .and_then(|r| r.split_whitespace().next());
    let thousandths = match all.map(|s| s.split_once('.').unwrap_or((s, ""))) {
        Some(("1", _)) => Some(1000),
        Some(("0", part)) => part.get(..3).and_then(|d| d.parse().ok()),
        _ => None,
    };
    thousandths
        .ok_or_else(|| Problems::one(Problem::error(codes::ANSWER, "ffmpeg reported no likeness")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_without_a_float() {
        assert_eq!(millis(Some("70.003267")), Some(70_003));
        assert_eq!(millis(Some("5")), Some(5000));
        assert_eq!(millis(Some("0.5")), Some(500));
        assert_eq!(millis(Some("N/A")), None);
        assert_eq!(ratio(Some("0/0"), '/'), None);
        assert_eq!(ratio(Some("30000/1001"), '/'), Some((30000, 1001)));
    }

    #[test]
    fn depths_and_turns() {
        for (name, bits) in [
            ("yuv420p", 8),
            ("yuvj420p", 8),
            ("yuv420p10le", 10),
            ("yuv422p12be", 12),
            ("gray16le", 16),
            ("nv12", 8),
            ("", 8),
        ] {
            assert_eq!(depth(name), bits, "{name}");
        }
        for (said, turn) in [
            (0.0, 0),
            (-90.0, 90),
            (90.0, 270),
            (180.0, 180),
            (-180.0, 180),
            (270.0, 90),
        ] {
            assert_eq!(turned(said), turn, "{said}");
        }
    }

    #[test]
    fn a_likeness_is_rounded_down() {
        let line =
            "[Parsed_ssim_4 @ 0x5] SSIM Y:0.98 (17) U:0.99 (20) V:0.99 (20) All:0.973910 (15.7)";
        assert_eq!(read_likeness(&format!("frame=30\n{line}\n")).unwrap(), 973);
        assert_eq!(read_likeness("SSIM All:1.000000 (inf)").unwrap(), 1000);
        assert_eq!(
            read_likeness("nothing").unwrap_err().codes(),
            [codes::ANSWER.as_str()]
        );
    }
}
