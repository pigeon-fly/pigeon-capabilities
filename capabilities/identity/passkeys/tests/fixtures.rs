//! The fixtures are the contract (kit/fixtures).

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_identity_passkeys::Passkeys, "fixtures/tools");
}
