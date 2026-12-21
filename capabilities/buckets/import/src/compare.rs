//! The source and the temporary bucket compared by key and size ([`compare`], and [`Merge`]
//! for listings read a page at a time). ETags are not compared: Super Slurper does not keep
//! them ("ETags are not guaranteed to be equal", Cloudflare's docs).
//!
//! The comparison lives in `buckets` core ([`pigeon_buckets::compare`]) since 0.1.7, shared
//! with the export; its paths here are kept. A listing that would never go on is refused under
//! this job's own code, `buckets.import.list` ([`crate::codes::LIST`]), as before.

pub use pigeon_buckets::compare::{
    Comparison, KEYS_MAX, Listed, Merge, Reading, Side, SizeDiffers, compare,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The run's state and report read and write as 0.1.6 wrote them, through this crate's
    /// paths (the shapes are pinned field by field in `buckets` core).
    #[test]
    fn a_state_written_before_the_move_reads_and_writes_the_same() {
        const MERGE: &str = r#"{"source":{"next":"s1","done":false,"last":"e"},"target":{"held":[{"key":"f","size":6}],"next":"t2","done":false,"last":"f"},"found":{"source_objects":5,"source_bytes":15,"target_objects":4,"target_bytes":42,"same":2,"missing":2,"extra":1,"size_differs":1,"missing_keys":[{"key":"b","size":2},{"key":"e","size":5}],"extra_keys":[{"key":"d/a.docx-x","size":7}],"size_keys":[{"key":"c","source":3,"target":30}],"repeated":1,"reordered":1,"unplaced":1,"unplaced_keys":[{"key":"a","size":1}]},"compared":"e"}"#;
        let m: crate::Merge = serde_json::from_str(MERGE).expect("reads");
        assert_eq!(serde_json::to_string(&m).expect("json"), MERGE);
        let c: crate::Comparison = serde_json::to_value(&m.found)
            .and_then(serde_json::from_value)
            .expect("reads");
        assert_eq!(c, m.found);
        assert!(!c.same());
        assert_eq!(
            serde_json::to_string(&crate::Side::Target).expect("json"),
            r#""target""#
        );
        assert_eq!(KEYS_MAX, 10_000);
    }
}
