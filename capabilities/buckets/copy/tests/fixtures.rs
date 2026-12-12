//! The tool fixtures.

use pigeon_buckets_copy::Tools;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
}
