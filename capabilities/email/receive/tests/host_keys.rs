//! What a host keeps besides the crate's own keys, and how it reads a staged message back.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_email_receive::Settings;
use pigeon_email_receive::large::{chunk_key, staged_reads};
use pigeon_email_receive::store::{What, delivery_key, line_key, record_key};

#[test]
fn the_index_keys() {
    assert_eq!(record_key("i1"), "index/records/i1.json");
    assert_eq!(line_key("l1"), "index/lines/l1.json");
    assert_eq!(delivery_key("i1", 7), "index/deliveries/i1/7.json");
    assert_eq!(chunk_key("p/", 3), "p/00000003");
    assert_eq!(What::Raw.content_type(), "message/rfc822");
    assert_eq!(What::Message.content_type(), "application/json");
}

#[test]
fn a_staged_range_is_read_across_its_chunks() {
    assert_eq!(staged_reads(64, 0, 64), [(0, 0, 64)]);
    assert_eq!(staged_reads(64, 60, 10), [(0, 60, 4), (1, 0, 6)]);
    assert_eq!(
        staged_reads(64, 10, 150),
        [(0, 10, 54), (1, 0, 64), (2, 0, 32)]
    );
    assert!(staged_reads(64, 5, 0).is_empty());
}

#[test]
fn settings_come_from_a_selection_that_holds() {
    assert!(Settings::of_selection(None).is_none());
    let bad = serde_json::Map::from_iter([("nonsense".to_owned(), serde_json::json!(1))]);
    assert!(Settings::of_selection(Some(&bad)).is_none());
}
