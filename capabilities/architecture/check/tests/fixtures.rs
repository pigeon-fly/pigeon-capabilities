//! The tool fixtures.

use pigeon_architecture_check::Check;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Check, "fixtures/tools");
}
