//! The tool fixtures are the contract (kit/fixtures).

use pigeon_spaces_plan::Planner;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Planner, "fixtures/tools");
}
