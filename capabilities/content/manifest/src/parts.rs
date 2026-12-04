//! Manifest parts: the open lines of a run cut into immutable JSON-lines parts, and the
//! checkpoints between them. Ported from the platform's `ingest/engine.rs` (`checkpoint`).

use serde::{Deserialize, Serialize};

use crate::line::{ManifestLine, bound_line};
use crate::run::{Checkpoint, PART_BYTES, PART_LINES, part_key};

/// One part to write, and the checkpoint to write after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub seq: u64,
    pub key: String,
    /// JSON lines, each ending in `\n`.
    pub body: String,
    /// Lines in it.
    pub lines: u64,
    /// The checkpoint written once the part is: `seq` the next part's.
    pub checkpoint: Checkpoint,
}

/// The parts of `lines` for run `run`, from part `settled.seq`.
///
/// `lines[..settled_lines]` are whole listed objects, `settled` the checkpoint at their end;
/// the rest belong to one object (its key `lines[settled_lines].origin.key`) whose end is
/// `now`, the checkpoint once it is recorded, or `None` while it is still open. A part holds
/// at most [`PART_LINES`] lines and [`PART_BYTES`] bytes, and is cut only inside the last
/// object: a part that ends inside it is followed by a checkpoint naming it in `inside`, with
/// the counters of the last whole object, so a run stopped there records it again whole into
/// new parts and never counts it twice. Every line's JSON is bounded ([`bound_line`]).
pub fn cut(
    run: &str,
    lines: &[ManifestLine],
    settled_lines: usize,
    settled: &Checkpoint,
    now: Option<&Checkpoint>,
) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut body = String::new();
    let mut count = 0u64;
    let mut seq = settled.seq;
    let inside = lines.get(settled_lines).map(|l| l.origin.key.clone());
    // `end`: the index the part ends before; past `settled_lines`, it ends inside the object.
    let close = |body: &mut String, count: &mut u64, seq: &mut u64, end: usize| {
        let open = Checkpoint {
            inside: inside.clone().filter(|_| end > settled_lines),
            ..settled.clone()
        };
        let mark = match now {
            Some(now) if end == lines.len() => now.clone(),
            _ => open,
        };
        let part = Part {
            seq: *seq,
            key: part_key(run, *seq),
            body: std::mem::take(body),
            lines: std::mem::take(count),
            checkpoint: Checkpoint {
                seq: *seq + 1,
                ..mark
            },
        };
        *seq += 1;
        part
    };
    for (i, l) in lines.iter().enumerate() {
        let text = bound_line(&mut l.clone());
        if i >= settled_lines
            && count > 0
            && (count as usize >= PART_LINES || body.len() + text.len() + 1 > PART_BYTES)
        {
            parts.push(close(&mut body, &mut count, &mut seq, i));
        }
        body.push_str(&text);
        body.push('\n');
        count += 1;
    }
    if count > 0 {
        parts.push(close(&mut body, &mut count, &mut seq, lines.len()));
    }
    parts
}

/// The lines of a part's body; a line that does not parse is an error naming its number.
pub fn parse(body: &str) -> Result<Vec<ManifestLine>, (usize, String)> {
    body.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| serde_json::from_str(l).map_err(|e| (i + 1, e.to_string())))
        .collect()
}
