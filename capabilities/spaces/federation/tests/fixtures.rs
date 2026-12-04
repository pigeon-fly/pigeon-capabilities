//! The fixtures are the contract (kit/fixtures): the platform's federation canary, ported.

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_spaces_federation::Federation, "fixtures/tools");
}
