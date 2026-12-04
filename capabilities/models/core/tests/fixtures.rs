//! The tool fixtures, and a stream read in any split.
#![allow(clippy::unwrap_used)]

use pigeon_models::stream::Reading;
use pigeon_models::{Dialect, ModelIds, Models, capabilities, jobs};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Models, "fixtures/tools");
}

#[test]
fn a_stream_reads_the_same_split_anywhere() {
    let events = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":1}}}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"abc\"}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
    .as_bytes();
    let mut whole = Reading::default();
    whole.feed(Dialect::Anthropic, events);
    whole.end(Dialect::Anthropic);
    for at in [1, 7, 50, events.len() - 1] {
        let mut split = Reading::default();
        split.feed(Dialect::Anthropic, &events[..at]);
        split.feed(Dialect::Anthropic, &events[at..]);
        split.end(Dialect::Anthropic);
        assert_eq!(split.reply(), whole.reply());
    }
    assert_eq!(whole.reply().text, "abc");
}

#[test]
fn model_ids_follow_their_rule() {
    assert!(ModelIds::WorkersAi.check("@cf/org/model-1").is_ok());
    assert!(ModelIds::WorkersAi.check("@cf/org/model/x").is_err());
    assert!(ModelIds::Plain.check("gpt:6").is_ok());
    assert!(ModelIds::Plain.check("a b").is_err());
}

#[test]
fn a_dated_model_reads_as_its_family() {
    assert_eq!(
        capabilities::of("claude-sonnet-5-5-20261101"),
        capabilities::of("claude-sonnet-5-5")
    );
}

#[test]
fn jobs_are_limited() {
    assert!(jobs::may_submit(jobs::MAX_OPEN).is_err());
    assert_eq!(jobs::to_start("default", 3, 10), 1);
    assert_eq!(jobs::to_start("nowhere", 0, 10), 0);
    assert_eq!(
        jobs::timeout_ms(&serde_json::json!(15))
            .unwrap_err()
            .codes(),
        ["models.job"]
    );
    assert_eq!(
        jobs::expires_at(0, Some(1_000)),
        1_000 + jobs::KEPT_AFTER_READ_MS
    );
}
