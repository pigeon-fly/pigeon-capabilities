//! The tool fixtures, and the public view's allow-list.

use pigeon_architecture_scan::Scan;
use pigeon_architecture_scan::model::{self, Model};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Scan, "fixtures/tools");
}

#[test]
fn the_public_view_holds_no_private_fields() {
    let mut m = Model::default();
    m.resources.repos.push("example/repo".into());
    m.resources.buckets.push("example-source-bucket".into());
    m.resources.permissions.push("Workers Scripts Write".into());
    m.route_kinds.push(Default::default());
    m.tool_calls.push(Default::default());
    let shown = model::public(&m);
    assert!(shown.resources.repos.is_empty());
    assert!(shown.resources.buckets.is_empty());
    assert!(shown.resources.permissions.is_empty());
    assert!(shown.route_kinds.is_empty() && shown.tool_calls.is_empty());
}
