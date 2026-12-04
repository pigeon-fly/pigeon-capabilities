//! The tool fixtures, and the run's actions checked against its transitions.
#![allow(clippy::unwrap_used)]

use pigeon_agents::Agents;
use pigeon_agents::run::{self, Action, Job, State, View};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Agents, "fixtures/tools");
}

#[test]
fn every_end_a_live_run_takes_is_allowed() {
    let live = [
        State::Queued,
        State::Preparing,
        State::Running,
        State::Waiting,
    ];
    for state in live {
        for stop_asked in [false, true] {
            for reported in [None, Some(State::Done), Some(State::Failed)] {
                for nudges in 0..=run::MAX_NUDGES {
                    let v = View {
                        state,
                        stop_asked,
                        paused: false,
                        job: None,
                        calls: &[],
                        turns: 2,
                        stop_reason: Some("end_turn"),
                        reported,
                        nudges,
                        user_last: false,
                        last_turn: false,
                        waiting: None,
                    };
                    if let Action::End(to) = run::next(&v) {
                        assert!(run::allowed(state, to), "{state:?} -> {to:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_pending_turn_is_polled_less_often_as_it_ages() {
    let at = |ms| {
        let v = View {
            state: State::Running,
            stop_asked: false,
            paused: false,
            job: Some((Job::Pending, ms)),
            calls: &[],
            turns: 1,
            stop_reason: None,
            reported: None,
            nudges: 0,
            user_last: false,
            last_turn: false,
            waiting: None,
        };
        match run::next(&v) {
            Action::Poll { after_ms } => after_ms,
            other => panic!("{other:?}"),
        }
    };
    assert!(at(0) <= at(10_000) && at(10_000) <= at(60_000));
}

#[test]
fn a_long_result_is_cut_on_a_char_boundary() {
    let text = "é".repeat(pigeon_agents::transcript::MAX_RESULT_BYTES);
    let cut = pigeon_agents::transcript::cut(&text, None);
    assert!(cut.len() < text.len());
}
