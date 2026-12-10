//! The fixtures are the contract (kit/fixtures): the federation canary.

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_spaces_federation::Federation, "fixtures/tools");
}
