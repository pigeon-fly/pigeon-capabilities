//! This capability's `console.toml`: it checks against the declaration (`kit::console::check`),
//! and every field a block shows is in what its read tool answers to the read fixtures.

use std::collections::BTreeMap;
use std::path::Path;

use pigeon_kit::Pure;
use pigeon_kit::console::{check, check_fields, parse};
use pigeon_kit::declare::Access;
use pigeon_kit::fixtures::{ToolFixture, parse as fixture};
use pigeon_kit_testing::{TEXT, assert_clean, read_dir};
use pigeon_spaces_federation::Federation;
use serde_json::Value;

#[test]
fn the_console_schema_checks() {
    let schema = parse("console.toml", include_str!("../console.toml")).expect("console.toml");
    let d = Federation::declaration();
    assert_clean("console.toml", check(&schema, &d));

    // A sample answer per read tool: its first fixture (by name) that answers.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/tools");
    let mut samples: BTreeMap<String, Value> = BTreeMap::new();
    for (name, text) in read_dir(&dir, &TEXT).expect("fixtures") {
        let f: ToolFixture = fixture(&name, &text).expect("a tool fixture");
        let full = format!("{}.{}", d.name, f.tool);
        let read = d
            .tools
            .iter()
            .any(|t| t.name == f.tool && t.access == Access::Read);
        if !read || samples.contains_key(&full) {
            continue;
        }
        let env = f.env.env().expect("its env");
        if let Ok(out) = Federation::call(&env, &f.tool, &f.input) {
            samples.insert(full, out);
        }
    }
    for tool in pigeon_kit::console::sources(&schema) {
        assert!(
            samples.contains_key(&tool.to_string()),
            "no fixture answers {tool}"
        );
    }
    assert_clean("console.toml", check_fields(&schema, &samples));
}
