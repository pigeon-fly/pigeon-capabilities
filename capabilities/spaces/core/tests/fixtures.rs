//! The tool fixtures are the contract (kit/fixtures).

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_spaces::Spaces, "fixtures/tools");
}
