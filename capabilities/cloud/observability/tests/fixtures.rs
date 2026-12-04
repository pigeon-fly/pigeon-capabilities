//! The tool fixtures.

use pigeon_cloud_observability::Observability;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Observability, "fixtures/tools");
}
