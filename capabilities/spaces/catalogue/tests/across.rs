//! From declarations, an offer and records to one addressed view: resolve each space, hand the
//! tools to `spaces.federation::reach`, and view what the caller reaches.
#![allow(clippy::unwrap_used)]

use pigeon_identity_membership::{Access, Role};
use pigeon_kit::declare::{Declaration, Offer, Offered, Placement, tool};
use pigeon_kit::{OptionSpec, Version};
use pigeon_spaces::record::{Accept, Share};
use pigeon_spaces::{Account, Record, Selection};
use pigeon_spaces_catalogue::{offers, resolve, view};
use pigeon_spaces_federation::{Caller, Rules, reach};

fn offer() -> Offer {
    let jobs = Declaration::new("cloud.digitalocean", "Droplets", Version::new(0, 3, 0))
        .tool(tool("droplet_jobs").read().shareable())
        .tool(tool("droplet_create").write());
    let console = Declaration::new("web.console", "The console", Version::new(1, 0, 0))
        .option(OptionSpec::enumeration("mount", &["subdomain", "path"]))
        .tool(tool("pages").read());
    Offer::new(vec![Offered::new(console, Placement::Inline)]).with_remote(
        "platform-a",
        &["/mcp"],
        vec![jobs],
    )
}

fn space(id: &str, account: Account) -> Record {
    let mut r = Record::new(id, id, account);
    r.capabilities
        .insert("cloud.digitalocean".into(), Selection::default());
    r
}

#[test]
fn one_view_across_the_spaces_a_caller_reaches() {
    let mut home = space("home-a", Account::Home);
    home.accept.push(Accept {
        peer: "tenant-a".into(),
        person: "person-b".into(),
        app: "*".into(),
        tools: None,
    });
    let mut tenant = space("tenant-a", Account::Linked { account_id: None });
    tenant.share.push(Share {
        peer: "home-a".into(),
        person: "person-b".into(),
        app: "*".into(),
        tools: vec!["cloud.digitalocean.droplet_jobs".into()],
    });
    let resolved = [
        resolve(&offer(), &home).unwrap(),
        resolve(&offer(), &tenant).unwrap(),
    ];
    let access = Access::new("person-b", Some("home-a"))
        .space("home-a", Some(Role::Operator))
        .space("tenant-a", Some(Role::Viewer));
    let caller = Caller::new("person-b", "app-a", true);
    let reached = reach(
        &caller,
        &home,
        std::slice::from_ref(&tenant),
        &access,
        &offers(&resolved),
        &Rules::default(),
    );
    let seen = view(&resolved, &reached);
    let tools: Vec<&str> = seen
        .spaces
        .iter()
        .flat_map(|s| s.capabilities.iter().flat_map(|c| c.tools.iter()))
        .map(String::as_str)
        .collect();
    assert_eq!(
        tools,
        [
            "home-a:cloud.digitalocean.droplet_create",
            "home-a:cloud.digitalocean.droplet_jobs",
            "tenant-a:cloud.digitalocean.droplet_jobs",
        ]
    );
}

#[test]
fn settings_problems_sit_at_their_path_in_the_record() {
    let mut r = Record::new("tenant-a", "Tenant A", Account::Linked { account_id: None });
    let mut s = Selection::default();
    s.options.insert("mount".into(), "elsewhere".into());
    r.capabilities.insert("web.console".into(), s);
    let p = resolve(&offer(), &r).unwrap_err();
    let at: Vec<String> = p
        .iter()
        .filter_map(|p| p.at.as_ref())
        .map(|l| l.to_string())
        .collect();
    assert_eq!(at, ["capabilities.web.console.options.mount"]);
}
