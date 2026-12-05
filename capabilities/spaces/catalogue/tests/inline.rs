//! A host of one space's offer: every declaration inline, the parts it meets itself dropped.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_kit::declare::{Declaration, Placement};
use pigeon_spaces_catalogue::inline;

#[test]
fn an_inline_offer_drops_what_the_host_meets_itself() {
    let d = Declaration::new("thing", "A thing", pigeon_kit::version!())
        .depends("web", "^0.2")
        .depends("other", "^0.1");
    let offer = inline(vec![d], &["web"]);
    let v = serde_json::to_value(&offer).expect("json");
    let text = v.to_string();
    assert!(text.contains("\"other\""), "{text}");
    assert!(!text.contains("\"web\""), "{text}");
    assert!(text.contains(&serde_json::to_string(&Placement::Inline).unwrap()));
}
