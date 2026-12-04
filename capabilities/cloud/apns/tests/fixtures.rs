//! The tool fixtures.

use pigeon_cloud_apns::Apns;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Apns, "fixtures/tools");
}
