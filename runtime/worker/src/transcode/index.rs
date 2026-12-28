//! The content index as a transcode reads and writes it, in the space's `Importer` object: the
//! distinct sources of its `sightings`, and a table beside them, `renditions`, with one row for
//! each record in the bucket (`content.renditions::Row`): which copy was made of which source.
//! The records are the truth; the table is made from them, and can be made again.

use pigeon_content::valid_sha256;
use pigeon_content_renditions::Row;
use pigeon_media_transcode::Entry;
use serde_json::{Value, json};

/// Most sources a page answers.
pub const PAGE_MAX: u32 = 1000;

/// A source as the index groups it: its SHA-256, its size, and every media type its sightings
/// give it, a comma between.
pub type Grouped = (String, u64, String);

/// The index's tables, as a transcode needs them.
pub trait RenditionsDb {
    /// Makes the table and the SHA-256 index, if not made.
    fn rendition_tables(&self) -> Result<(), String>;
    /// The distinct sources after `after`, by SHA-256.
    fn sources(&self, after: &str, limit: u32) -> Result<Vec<Grouped>, String>;
    fn put_rendition(&self, row: &Row) -> Result<(), String>;
}

/// The media type to take as the hint, of those its sightings give: one that says media first.
fn hint(mimes: &str) -> &str {
    let media = |m: &&str| {
        ["video/", "audio/", "image/"]
            .iter()
            .any(|t| m.starts_with(t))
    };
    let all = || mimes.split(',').map(str::trim);
    all()
        .find(media)
        .or_else(|| all().find(|m| *m == "application/octet-stream" || m.is_empty()))
        .or_else(|| all().next())
        .unwrap_or_default()
}

/// The space's object's answer to a machine stepped elsewhere (`/transcode-index`):
/// `{"sources": {"after"?, "limit"}}` or `{"row": Row}`.
pub fn answer_index<D: RenditionsDb>(db: &D, body: &Value) -> Result<Value, String> {
    db.rendition_tables()?;
    if let Some(ask) = body.get("sources") {
        let after = ask["after"].as_str().unwrap_or_default();
        let limit = ask["limit"].as_u64().and_then(|n| u32::try_from(n).ok());
        let limit = limit.unwrap_or(PAGE_MAX).clamp(1, PAGE_MAX);
        let mut rows = db.sources(after, limit + 1)?;
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let sources: Vec<Entry> = rows
            .into_iter()
            .map(|(sha256, size, mimes)| Entry {
                sha256,
                size,
                mime: hint(&mimes).to_owned(),
            })
            .collect();
        return Ok(json!({ "sources": sources, "more": more }));
    }
    if let Some(row) = body.get("row") {
        let row: Row = serde_json::from_value(row.clone()).map_err(|e| e.to_string())?;
        if !valid_sha256(&row.source_sha256) {
            return Err("a source is named by its SHA-256".into());
        }
        db.put_rendition(&row)?;
        return Ok(json!({ "ok": true }));
    }
    Err("the space's object answers sources or a row".into())
}

#[cfg(test)]
mod tests {
    use super::hint;

    #[test]
    fn the_hint_says_media_when_any_sighting_does() {
        assert_eq!(hint("application/pdf,video/mp4"), "video/mp4");
        assert_eq!(
            hint("text/plain,application/octet-stream"),
            "application/octet-stream"
        );
        assert_eq!(hint("application/pdf"), "application/pdf");
        assert_eq!(hint(""), "");
    }
}
