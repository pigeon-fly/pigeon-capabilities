use pigeon_spaces_tenancy::Tenancy;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Tenancy, "fixtures/tools");
}
