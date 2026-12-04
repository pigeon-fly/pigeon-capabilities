//! `apply` is computed: a subject that only makes or updates passes the floor, so a grant may
//! approve it; the subject that removes is destructive and stays with the person.
#![allow(clippy::unwrap_used)]

use pigeon_approvals::floor::{Bar, Why, subject_bars};
use pigeon_kit::fixtures::{ToolFixture, parse};
use pigeon_kit::{Env, Pure, Subject};
use pigeon_spaces_plan::{APPLY, Planner, declaration};

fn subjects(name: &str, text: &str) -> Vec<Subject> {
    let f: ToolFixture = parse(name, text).unwrap();
    let out = Planner::call(&Env::test(), "apply", &f.input).unwrap();
    serde_json::from_value(out["subjects"].clone()).unwrap()
}

fn bars(subject: &Subject, index: usize) -> Vec<Bar> {
    let d = declaration();
    let write = d.find_write(APPLY).unwrap();
    assert!(write.delegable_at_all());
    subject_bars(index, subject, write).unwrap()
}

#[test]
fn creates_may_be_delegated_and_removals_stay_with_the_person() {
    let s = subjects(
        "apply-console-off.toml",
        include_str!("../fixtures/tools/apply-console-off.toml"),
    );
    assert_eq!(s.len(), 2);
    let making = bars(&s[0], 0);
    assert!(making.is_empty(), "{making:?}");
    let removing = bars(&s[1], 1);
    assert!(!removing.is_empty());
    assert!(removing.iter().all(|b| b.why == Why::Destructive));
}

#[test]
fn mail_creates_may_be_delegated() {
    let s = subjects(
        "apply-mail.toml",
        include_str!("../fixtures/tools/apply-mail.toml"),
    );
    assert_eq!(s.len(), 1);
    let b = bars(&s[0], 0);
    assert!(b.is_empty(), "{b:?}");
}

#[test]
fn mail_removals_stay_with_the_person() {
    let s = subjects(
        "apply-mail-off.toml",
        include_str!("../fixtures/tools/apply-mail-off.toml"),
    );
    assert_eq!(s.len(), 1);
    let b = bars(&s[0], 0);
    assert!(!b.is_empty());
    assert!(b.iter().all(|b| b.why == Why::Destructive));
}

#[test]
fn a_cutover_adopts_under_a_grant() {
    let s = subjects(
        "apply-cutover.toml",
        include_str!("../fixtures/tools/apply-cutover.toml"),
    );
    assert_eq!(s.len(), 1);
    let b = bars(&s[0], 0);
    assert!(b.is_empty(), "{b:?}");
}
