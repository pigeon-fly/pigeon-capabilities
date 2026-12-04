//! The records `spaces/core` migrates from today's layouts decide calls as today's grants did:
//! the side-by-side check a stand-up runs, on the fixtures.
#![allow(clippy::unwrap_used)]

use pigeon_identity_membership::{Access, Role};
use pigeon_kit::declare::tool;
use pigeon_spaces::Record;
use pigeon_spaces_federation::{Caller, Offered, Offers, Rules, Via, permitted, reach};

fn record(id: &str) -> Record {
    let text = match id {
        "home-a" => include_str!("../../core/fixtures/migrated/home-a.toml"),
        "tenant-a" => include_str!("../../core/fixtures/migrated/tenant-a.toml"),
        "incumbent-a" => include_str!("../../core/fixtures/migrated/incumbent-a.toml"),
        _ => include_str!("../../core/fixtures/migrated/tenant-b.toml"),
    };
    pigeon_spaces::parse(text).unwrap()
}

fn access() -> Access {
    Access::new("person-b", Some("home-a"))
        .space("home-a", Some(Role::Owner))
        .space("tenant-a", Some(Role::Viewer))
        .space("incumbent-a", Some(Role::Operator))
        .space("tenant-b", Some(Role::Viewer))
}

fn offers() -> Offers {
    let reads = ["droplet_jobs", "droplet_job", "droplet_status"];
    let tools: Vec<Offered> = reads
        .iter()
        .map(|t| Offered {
            capability: "cloud.digitalocean".into(),
            tool: tool(*t).read().shareable(),
        })
        .collect();
    ["home-a", "tenant-a", "incumbent-a", "tenant-b"]
        .iter()
        .map(|s| (s.to_string(), tools.clone()))
        .collect()
}

#[test]
fn migrated_grants_reach_what_todays_grants_reached() {
    let home = record("home-a");
    let peers = [
        record("tenant-a"),
        record("incumbent-a"),
        record("tenant-b"),
    ];
    let rules = Rules::default();

    // A registered app: tenant-a's all-apps grant covers it; incumbent-a names app-b only.
    let any = reach(
        &Caller::new("person-b", "app-c", true),
        &home,
        &peers,
        &access(),
        &offers(),
        &rules,
    );
    let ids: Vec<&str> = any.spaces.iter().map(|s| s.space.as_str()).collect();
    assert_eq!(ids, ["home-a", "tenant-a"]);
    assert_eq!(any.spaces[1].via, Via::Shared);
    assert_eq!(any.spaces[1].tools, ["cloud.digitalocean.droplet_jobs"]);

    let named = reach(
        &Caller::new("person-b", "app-b", true),
        &home,
        &peers,
        &access(),
        &offers(),
        &rules,
    );
    let incumbent = named.space("incumbent-a").unwrap();
    assert_eq!(
        incumbent.tools,
        [
            "cloud.digitalocean.droplet_jobs",
            "cloud.digitalocean.droplet_status"
        ]
    );
    assert_eq!(incumbent.role, Role::Operator);
    let call = &incumbent.addresses()[1];
    assert!(named.lists(call));
    assert_eq!(
        call.to_string(),
        "incumbent-a:cloud.digitalocean.droplet_status"
    );

    // An unregistered app is covered by neither an all-apps grant nor a named one.
    let manual = reach(
        &Caller::new("person-b", "app-d", false),
        &home,
        &peers,
        &access(),
        &offers(),
        &rules,
    );
    assert_eq!(manual.spaces.len(), 1);

    // The reverse direction stays refused.
    let back = permitted(
        &pigeon_kit::Address::new("home-a", "cloud.digitalocean", "droplet_jobs"),
        &Caller::new("person-b", "app-b", true),
        &peers[1],
        &home,
        &access(),
        &tool("droplet_jobs").read().shareable(),
        &rules,
    );
    assert!(back.is_err());
}
