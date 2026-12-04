//! The tool fixtures, and the state machine and lanes checked as a whole.
#![allow(clippy::unwrap_used)]

use pigeon_git_land::lanes::{self, Deploy, DeployState, Merged};
use pigeon_git_land::state::{self, GatedChange, Seen, State};
use pigeon_git_land::{Land, Landing, subject, workers};

const MAP: &str = include_str!("../fixtures/workers.toml");

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Land, "fixtures/tools");
}

#[test]
fn every_move_next_answers_is_allowed_and_terminal_states_stay() {
    for from in State::ALL {
        for to in State::ALL {
            if state::allowed(from, to) {
                assert!(!from.terminal(), "{} moves on", from.name());
            }
        }
        assert_eq!(State::named(from.name()), Some(from));
    }
    assert!(state::allowed(State::Merging, State::Testing));
    assert!(!state::allowed(State::Merged, State::Cancelled));
}

#[test]
fn the_happy_path_lands() {
    let mut s = State::Checking;
    for seen in [
        Seen::Checked,
        Seen::JobEnded { passed: true },
        Seen::Start,
        Seen::Merged,
        Seen::Start,
        Seen::JobEnded { passed: true },
    ] {
        s = state::next(s, false, &seen).unwrap();
    }
    assert_eq!(s, State::Landed);
}

fn gated(after: &str) -> Vec<GatedChange> {
    vec![(
        "ci/runner/test.sh".into(),
        Some(("100755".into(), "a".repeat(40))),
        Some(("100755".into(), after.repeat(40))),
    )]
}

#[test]
fn an_approval_holds_only_for_the_same_gated_change() {
    let a = state::gated_digest(&gated("b"));
    let b = state::gated_digest(&gated("c"));
    assert_ne!(a, b);
    // An entry whose before equals its after is dropped.
    let same = state::gated_digest(&gated("a"));
    assert_eq!(same, state::gated_digest(&[]));
    assert!(state::approval_holds(true, Some(&a), Some(&a)));
    assert!(!state::approval_holds(true, Some(&a), Some(&b)));
    assert!(!state::approval_holds(true, None, Some(&a)));
    assert!(!state::approval_holds(false, Some(&a), Some(&a)));
}

#[test]
fn the_subject_binds_the_gated_digest_and_observes_main() {
    let landing = Landing {
        space: "home-a".into(),
        branch: "codex/gate".into(),
        commit: "2".repeat(40),
        base: "1".repeat(40),
        main: "1".repeat(40),
        changed: vec!["ci/a.sh".into(), ".pigeon/policy.toml".into()],
        gated: gated("b"),
    };
    let (subject, lines) = subject(&landing).unwrap();
    assert_eq!(subject.to.to_string(), "home-a:git.land.land");
    assert_eq!(
        subject.change["gated_digest"],
        serde_json::json!(state::gated_digest(&gated("b")))
    );
    assert_eq!(subject.basis.len(), 1);
    assert!(lines.iter().any(|l| l.contains("passkey")));
    assert!(lines.iter().any(|l| l.contains("delegate")));
}

#[test]
fn a_proxy_first_landing_holds_every_other_lane() {
    let map = workers::parse(MAP).unwrap();
    let a = map.classify(&["proxy/allow.rs", "workers/mail/a.rs"]);
    assert!(a.proxy_first);
    let l = Merged {
        id: "l1".into(),
        merged_at: 10,
        commit: "1".repeat(40),
        workers: a.workers.iter().cloned().collect(),
        ordered: a.ordered,
        proxy_first: a.proxy_first,
    };
    let starts = lanes::starts("core", std::slice::from_ref(&l), &[], &[]);
    let names: Vec<&str> = starts.iter().map(|s| s.worker.as_str()).collect();
    assert_eq!(names, ["proxy"]);
    let done = [Deploy {
        worker: "proxy".into(),
        covers: 10,
        state: DeployState::Succeeded,
        incident: false,
    }];
    let starts = lanes::starts("core", &[l], &done, &[]);
    let names: Vec<&str> = starts.iter().map(|s| s.worker.as_str()).collect();
    assert_eq!(names, ["mail"]);
}

#[test]
fn no_more_than_the_parallel_limit_start() {
    let l = Merged {
        id: "l1".into(),
        merged_at: 10,
        commit: "1".repeat(40),
        workers: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        ordered: false,
        proxy_first: false,
    };
    assert_eq!(
        lanes::starts("core", &[l], &[], &[]).len(),
        lanes::MAX_PARALLEL_DEPLOYS
    );
}

#[test]
fn a_lockfile_change_of_members_only_is_not_shared() {
    let before = "version = 4\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n";
    let after = "version = 4\n[[package]]\nname = \"a\"\nversion = \"0.2.0\"\n";
    assert!(workers::lock_members_only(before, after));
    let registry =
        "version = 4\n[[package]]\nname = \"x\"\nversion = \"1.0.0\"\nsource = \"registry\"\n";
    assert!(!workers::lock_members_only(before, registry));
    assert!(!workers::lock_members_only("= nope", after));
}

#[test]
fn the_note_is_one_clean_line() {
    let n = state::note(
        "l 1",
        State::Landed,
        "person-b",
        Some("t1"),
        None,
        None,
        "2026-01-01T00:00:00Z",
    );
    assert_eq!(n.lines().count(), 1);
    assert!(n.starts_with("landing l_1 state=landed by=person-b test=t1 deploy=- "));
}
