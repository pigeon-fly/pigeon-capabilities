//! The tool fixtures.

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_models_anthropic::Anthropic, "fixtures/tools");
}
