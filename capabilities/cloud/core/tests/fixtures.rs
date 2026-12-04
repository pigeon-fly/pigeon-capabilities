//! The tool fixtures.

use pigeon_cloud::Cloud;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Cloud, "fixtures/tools");
}

#[test]
fn a_secret_key_never_shows_in_debug() {
    let key = pigeon_cloud::iam::SecretKey::new("placeholder-secret");
    assert!(!format!("{key:?}").contains("placeholder-secret"));
}
