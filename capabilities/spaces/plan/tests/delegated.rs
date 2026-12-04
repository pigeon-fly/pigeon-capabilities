//! `apply` is computed: a subject that only makes or updates passes the floor, so a grant may
//! approve it; the subject that removes is destructive and stays with the person.
#![allow(clippy::unwrap_used)]

use pigeon_approvals::floor::{Why, subject_bars};
use pigeon_kit::fixtures::{ToolFixture, parse};
use pigeon_kit::{Env, Pure, Subject};
use pigeon_spaces_plan::{APPLY, Planner, declaration};

#[test]
fn creates_may_be_delegated_and_removals_stay_with_the_person() {
    let text = include_str!("../fixtures/tools/apply-console-off.toml");
    let f: ToolFixture = parse("apply-console-off.toml", text).unwrap();
    let out = Planner::call(&Env::test(), "apply", &f.input).unwrap();
    let subjects: Vec<Subject> = serde_json::from_value(out["subjects"].clone()).unwrap();
    assert_eq!(subjects.len(), 2);
    let d = declaration();
    let write = d.find_write(APPLY).unwrap();
    assert!(write.delegable_at_all());

    let making = subject_bars(0, &subjects[0], write).unwrap();
    assert!(making.is_empty(), "{making:?}");

    let removing = subject_bars(1, &subjects[1], write).unwrap();
    assert!(!removing.is_empty());
    assert!(removing.iter().all(|b| b.why == Why::Destructive));
}
