//! Every `console.toml` shipped so far, as one catalogue: `check_catalogue` holds each to its
//! declaration and to the context the host fills (`$record`, `$table`, ...), and the console's
//! read list is derived from them.

use pigeon_kit::Declaration;
use pigeon_kit::console::{ConsoleSchema, parse};
use pigeon_kit_testing::assert_clean;
use pigeon_web_console::reads::{check_catalogue, read_list};

fn entry(d: Declaration, text: &str) -> (Declaration, ConsoleSchema) {
    let schema = parse(&format!("{}/console.toml", d.name), text).expect("console.toml");
    (d, schema)
}

fn catalogue() -> Vec<(Declaration, ConsoleSchema)> {
    vec![
        entry(
            pigeon_approvals::declaration(),
            include_str!("../../../approvals/core/console.toml"),
        ),
        entry(
            pigeon_spaces::declaration(),
            include_str!("../../../spaces/core/console.toml"),
        ),
        entry(
            pigeon_spaces_catalogue::declaration(),
            include_str!("../../../spaces/catalogue/console.toml"),
        ),
        entry(
            pigeon_spaces_federation::declaration(),
            include_str!("../../../spaces/federation/console.toml"),
        ),
        entry(
            pigeon_web::declaration(),
            include_str!("../../core/console.toml"),
        ),
        entry(
            pigeon_web_routes::declaration(),
            include_str!("../../routes/console.toml"),
        ),
        entry(
            pigeon_web_console::declaration(),
            include_str!("../console.toml"),
        ),
        entry(
            pigeon_apps_publish::declaration(),
            include_str!("../../../apps/publish/console.toml"),
        ),
    ]
}

#[test]
fn every_shipped_schema_checks_as_one_catalogue() {
    let catalogue = catalogue();
    assert_clean("catalogue", check_catalogue(&catalogue));
    let reads: Vec<String> = read_list(&catalogue)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        reads,
        [
            "approvals.plan",
            "spaces.validate",
            "spaces.digest",
            "spaces.catalogue.resolve",
            "spaces.catalogue.listing",
            "spaces.federation.reach",
            "web.site_toml",
            "web.routes.check",
            "web.console.plan",
            "apps.publish.app",
        ]
    );
}
