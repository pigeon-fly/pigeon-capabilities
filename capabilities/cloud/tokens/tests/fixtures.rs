//! The tool fixtures.

use pigeon_cloud_tokens::Tokens;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Tokens, "fixtures/tools");
}
