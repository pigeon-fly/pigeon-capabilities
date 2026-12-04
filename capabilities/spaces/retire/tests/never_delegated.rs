//! `retire` is destructive and declares no delegable fields: no grant ever approves it, and the
//! floor bars its subject as destructive.
#![allow(clippy::unwrap_used)]

use pigeon_approvals::floor::{Why, subject_bars};
use pigeon_kit::fixtures::{ToolFixture, parse};
use pigeon_kit::{Env, Pure, Subject};
use pigeon_spaces_retire::{RETIRE, Retirer, declaration};

#[test]
fn a_retire_is_never_delegated() {
    let d = declaration();
    let write = d.find_write(RETIRE).unwrap();
    assert!(write.destructive());
    assert!(!write.delegable_at_all());

    let text = include_str!("../fixtures/tools/retire-subject.toml");
    let f: ToolFixture = parse("retire-subject.toml", text).unwrap();
    let out = Retirer::call(&Env::test(), RETIRE, &f.input).unwrap();
    let subject: Subject = serde_json::from_value(out["subject"].clone()).unwrap();
    let bars = subject_bars(0, &subject, write).unwrap();
    assert!(bars.iter().any(|b| b.why == Why::Destructive), "{bars:?}");
}
