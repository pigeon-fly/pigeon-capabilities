//! The fixtures are the contract (kit/fixtures).

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_spaces_catalogue::Catalogue, "fixtures/tools");
}
