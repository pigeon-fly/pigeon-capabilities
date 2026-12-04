//! The tool fixtures.

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_models_openai::OpenAi, "fixtures/tools");
}
