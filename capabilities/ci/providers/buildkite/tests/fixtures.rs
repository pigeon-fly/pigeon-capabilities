//! The tool fixtures, and the rendered pipelines' shape.
#![allow(clippy::unwrap_used)]

use pigeon_ci_buildkite::Buildkite;
use pigeon_ci_buildkite::ios::{self, Ios};
use pigeon_ci_buildkite::setup;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Buildkite, "fixtures/tools");
}

fn settings() -> Ios {
    Ios {
        host: "platform.example.test".into(),
        build_pipeline: "example-ios".into(),
        release_pipeline: "example-ios-release".into(),
        queue: "example-macos".into(),
        sign_queue: "example-macos-sign".into(),
        release_branch: "main".into(),
    }
}

#[test]
fn rendered_pipelines_keep_their_shape() {
    let (build, release) = ios::pipelines(Some(&settings())).unwrap();
    for p in [&build, &release] {
        let y = ios::yaml(p);
        assert!(ios::shape(&y).is_empty(), "{y}");
    }
    assert!(!ios::shape("steps:\n\tbad\n").is_empty());
}

#[test]
fn a_label_with_a_colon_is_refused() {
    let mut p = ios::build_pipeline(&settings());
    p.steps[0].label = "iOS: build".into();
    let found = ios::validate(&p, &["example-macos"], &[]);
    assert!(found.iter().any(|e| e.contains("label holds")));
}

#[test]
fn ids_are_filled_only_where_a_string_is_exactly_one() {
    let v = serde_json::json!({"a": "${cluster}", "b": ["${pipeline}", "x ${cluster}"]});
    let f = setup::fill(&v, &[("cluster", "c1"), ("pipeline", "p1")]);
    assert_eq!(
        f,
        serde_json::json!({"a": "c1", "b": ["p1", "x ${cluster}"]})
    );
}

#[test]
fn a_macos_queue_carries_its_image() {
    let d = setup::Declared {
        org: "example".into(),
        cluster: "pigeon".into(),
        pipeline: "pigeon-ci".into(),
        queues: vec![("mac".into(), "MACOS_ARM64_M4_6X28".into())],
        macos: Some(("TAHOE_26_6".into(), "26.6".into())),
        repository: "https://example.test/x.git".into(),
        steps: String::new(),
        hook_url: "https://platform.example.test/ci/hook".into(),
        host: "platform.example.test".into(),
        portal: Some(("bk".into(), "https://mcp.example.test".into())),
    };
    let wants = setup::wants(&d, "h", "t");
    let queue = wants.iter().find(|w| w.kind == setup::Kind::Queue).unwrap();
    assert_eq!(
        queue.create["hostedAgents"]["platformSettings"]["macos"]["xcodeVersion"],
        "26.6"
    );
    let portal = wants.last().unwrap();
    assert_eq!(portal.kind, setup::Kind::PortalServer);
    assert_eq!(portal.secret.as_deref(), Some("t"));
}
