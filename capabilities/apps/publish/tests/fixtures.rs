//! The tool fixtures.

use pigeon_apps_publish::Tools;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
}
