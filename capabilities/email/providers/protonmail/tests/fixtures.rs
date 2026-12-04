//! `email.protonmail`'s tool fixtures. Every listing, label and message is made up.

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(pigeon_email_protonmail::Tools, "fixtures/tools");
}
