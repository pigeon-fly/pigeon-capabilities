#![allow(clippy::unwrap_used)]

use pigeon_git::object::{self, Object};
use pigeon_git::{bundle, pack};
use pigeon_git_changelog::{Changelog, advance, landings, walk, wants_event};
use serde_json::json;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Changelog, "fixtures/tools");
}

const TIP: &str = "e666e16914ab59abb79c694bf02895e44903e948";
const ROOT: &str = "709199ec9e9d50c28d01f183e795a884651cf60f";

fn fetched() -> pack::Objects {
    let data = include_bytes!("../../core/fixtures/bundles/full.bundle");
    pack::objects(bundle::parse(data).unwrap().pack).unwrap()
}

#[test]
fn main_walks_to_entries_and_advances() {
    let objects = fetched();
    let all = walk(&objects, TIP, None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].subject, "Second");
    assert_eq!(all[0].unix, 1_796_378_400);
    let full = advance(None, ROOT, &objects).unwrap();
    assert!(full.rebuilt);
    let next = advance(Some(full.state), TIP, &objects).unwrap();
    assert_eq!((next.added, next.rebuilt), (1, false));
    assert_eq!(next.state.entries.len(), 2);
    let same = advance(Some(next.state), TIP, &objects).unwrap();
    assert_eq!(same.added, 0);
    assert_eq!(
        walk(
            &objects,
            TIP,
            Some("0000000000000000000000000000000000000001")
        )
        .unwrap_err()
        .codes(),
        ["git.changelog.history"]
    );
}

#[test]
fn notes_name_landings() {
    let note = Object::blob(b"landing l-0001 state=landed\n");
    let tree = Object::tree(&[(TIP.to_owned(), note.id())]).unwrap();
    let who = "Person B <user@example.test>";
    let commit = Object::commit(&tree.id(), &[], who, who, 0, "notes").unwrap();
    let objects = pack::objects(&object::pack(&[note, tree, commit.clone()])).unwrap();
    let map = landings(&objects, &commit.id()).unwrap();
    assert_eq!(map[TIP], "l-0001");
    assert_eq!(
        landings(&objects, ROOT).unwrap_err().codes(),
        ["git.changelog.missing"]
    );
}

#[test]
fn it_follows_main_and_the_notes() {
    let e = |r: &str| json!({"payload": {"ref": r, "repo": "pigeon"}});
    assert!(wants_event("pigeon", "main", &e("refs/heads/main")));
    assert!(wants_event("pigeon", "main", &e("refs/notes/land")));
    assert!(!wants_event("pigeon", "main", &e("refs/heads/claude/x")));
    assert!(!wants_event("other", "main", &e("refs/heads/main")));
}
