//! The tool fixtures, and the job state machine checked as a whole.
#![allow(clippy::unwrap_used)]

use pigeon_ci::class::{self, size_for};
use pigeon_ci::state::{self, Next, Report, State};
use pigeon_ci::{Ci, Needs, Size};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Ci, "fixtures/tools");
}

#[test]
fn every_move_a_report_makes_is_allowed() {
    let reports = [
        Report::Started,
        Report::Finished { passed: true },
        Report::Finished { passed: false },
        Report::Cancelled,
        Report::TimedOut,
        Report::Infra { why: "lost".into() },
    ];
    for s in [State::Queued, State::Dispatched, State::Running] {
        for r in &reports {
            for attempt in 1..=state::MAX_ATTEMPTS {
                if let Next::Move(to) = state::on_report(s, attempt, r) {
                    assert!(state::allowed(s, to), "{s:?} -> {to:?}");
                }
            }
        }
        if let Next::Move(to) = state::on_cancel(s) {
            assert!(state::allowed(s, to));
        }
    }
}

#[test]
fn sizes_grow_with_the_job() {
    assert_eq!(size_for(2, 8), Some(Size::Small));
    assert_eq!(size_for(3, 8), Some(Size::Medium));
    assert_eq!(size_for(16, 64), Some(Size::Xlarge));
    assert_eq!(size_for(17, 1), None);
    let big = Needs {
        cpu: 32,
        ..Needs::default()
    };
    assert_eq!(
        class::class_for(&big).unwrap_err().codes(),
        ["ci.uncovered"]
    );
}
