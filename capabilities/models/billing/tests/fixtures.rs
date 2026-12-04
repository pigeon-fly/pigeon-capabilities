//! The tool fixtures, and the day maths.

use pigeon_models_billing::daily::{day_of, days_ending, family_of};
use pigeon_models_billing::prices::{canonical_model, price};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_models_billing::Billing, "fixtures/tools");
}

#[test]
fn windows_cross_months_and_leap_days() {
    assert_eq!(
        days_ending("2028-03-01", 3),
        ["2028-02-28", "2028-02-29", "2028-03-01"]
    );
    assert_eq!(days_ending("2027-01-01", 2), ["2026-12-31", "2027-01-01"]);
    assert!(days_ending("nope", 2).is_empty());
    assert_eq!(day_of("2026-12-04T10:00:00Z"), Some("2026-12-04"));
    assert_eq!(day_of("2026-12-32"), None);
}

#[test]
fn names_read_the_same_in_any_form() {
    assert_eq!(
        canonical_model("anthropic/Claude-Opus-5.5"),
        "claude-opus-5-5"
    );
    assert_eq!(price("claude-opus-5-5-20261101"), price("claude-opus-5-5"));
    assert_eq!(family_of("cf-openai", "gpt-6.1-terra"), "OpenAI");
}
