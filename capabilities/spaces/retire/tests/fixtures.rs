use pigeon_spaces_retire::{Journal, Retirer};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Retirer, "fixtures/tools");
}

#[test]
fn runs() {
    pigeon_kit_testing::check_transcripts!(Journal, "fixtures/runs");
}
