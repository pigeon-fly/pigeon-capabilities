//! Every identity write but `rename` changes who may sign in, approve or act, and is declared
//! `trust`: the floor keeps it the person's own, never a grant's. `rename` is not declared so,
//! but the floor treats the whole `identity` capability as trust, so it is barred too.
#![allow(clippy::unwrap_used)]

use pigeon_approvals::floor::{Why, subject_bars};
use pigeon_identity::{Identity, declaration, propose};
use pigeon_kit::fixtures::{ToolFixture, parse};
use pigeon_kit::{Env, Pure, Subject};

fn subject(name: &str, text: &str) -> Subject {
    let f: ToolFixture = parse(name, text).unwrap();
    let env = f.env.env().unwrap_or_else(|_| Env::test());
    let out = Identity::call(&env, &f.tool, &f.input).unwrap();
    serde_json::from_value(out["subject"].clone()).unwrap()
}

#[test]
fn trust_writes_are_barred_and_rename_by_its_capability() {
    let d = declaration();
    for (tool, file, text) in [
        (
            propose::INVITE,
            "invite.toml",
            include_str!("../fixtures/tools/invite.toml"),
        ),
        (
            propose::LINK,
            "link.toml",
            include_str!("../fixtures/tools/link.toml"),
        ),
        (
            propose::UNLINK,
            "unlink.toml",
            include_str!("../fixtures/tools/unlink.toml"),
        ),
        (
            propose::REMOVE,
            "remove.toml",
            include_str!("../fixtures/tools/remove.toml"),
        ),
        (
            propose::SET_ADMIN,
            "set-admin.toml",
            include_str!("../fixtures/tools/set-admin.toml"),
        ),
    ] {
        let write = d.find_write(tool).unwrap();
        assert!(write.trust && !write.delegable_at_all(), "{tool}");
        let bars = subject_bars(0, &subject(file, text), write).unwrap();
        assert!(bars.iter().any(|b| b.why == Why::Trust), "{tool}: {bars:?}");
    }
    let rename = d.find_write(propose::RENAME).unwrap();
    assert!(!rename.trust);
    let s = subject("rename.toml", include_str!("../fixtures/tools/rename.toml"));
    let bars = subject_bars(0, &s, rename).unwrap();
    assert!(
        bars.iter().all(|b| b.why == Why::Trust) && !bars.is_empty(),
        "{bars:?}"
    );
}
