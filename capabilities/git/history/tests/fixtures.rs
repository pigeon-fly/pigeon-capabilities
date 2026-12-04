#![allow(clippy::unwrap_used)]

use base64::Engine as _;
use pigeon_git::object::{self, Object};
use pigeon_git_history::{
    History, Main, Rules, Step, Store, apply_steps, main_against, plan, refusal, rewrite,
    stale_deletes, updated,
};
use serde_json::json;

const WHO: &str = "Person B <user@example.test>";

/// Two commits: the first names tenant-a in a file, a file name and its message; the second
/// takes it out of the tree again.
fn history() -> (Vec<u8>, String) {
    let named = Object::blob(b"hello tenant-a\n");
    let other = Object::blob(b"plain\n");
    let t1 = Object::tree(&[
        ("a.txt".into(), named.id()),
        ("tenant-a.md".into(), other.id()),
    ])
    .unwrap();
    let c1 = Object::commit(&t1.id(), &[], WHO, WHO, 0, "Add tenant-a").unwrap();
    let t2 = Object::tree(&[("a.txt".into(), other.id())]).unwrap();
    let c2 = Object::commit(&t2.id(), &[c1.id()], WHO, WHO, 1, "Scrub").unwrap();
    let tip = c2.id();
    (object::pack(&[named, other, t1, c1, t2, c2]), tip)
}

fn map() -> Vec<(String, String)> {
    vec![("tenant-a".into(), "tenant-x".into())]
}

#[test]
fn a_history_comes_clean_and_keeps_its_tip_tree() {
    let (pack, tip) = history();
    let rules = Rules::new(&map(), &[]).unwrap();
    let mut store = Store::open(&pack, 1024).unwrap();
    let o = rewrite(&mut store, &tip, &rules).unwrap();
    assert_eq!(o.commits, 2);
    assert_eq!(o.commits_rewritten, 2);
    assert_eq!(o.files_rewritten, 1);
    assert_eq!(o.residue.total(), 0);
    assert_eq!(o.old_tree, o.new_tree);
    assert!(refusal(&o).is_empty());
    let (subject, lines) = plan("home-a", "pigeon", "main", &o, &map()).unwrap();
    assert_eq!(subject.to.to_string(), "home-a:git.history.rewrite");
    assert_eq!(subject.basis[0].digest, tip);
    let text = serde_json::to_string(&subject).unwrap() + &lines.concat();
    assert!(!text.contains("tenant-a"), "the plan never shows the map");
    // The rewritten objects read back, and no commit message names the term.
    let rewritten = pigeon_git::pack::objects(&o.pack).unwrap();
    for (kind, data) in rewritten.by_id.values() {
        if *kind == 1 {
            assert!(!String::from_utf8_lossy(data).contains("tenant-a"));
        }
    }
}

#[test]
fn a_tree_still_holding_a_term_is_refused() {
    let named = Object::blob(b"tenant-a\n");
    let t = Object::tree(&[("a.txt".into(), named.id())]).unwrap();
    let c = Object::commit(&t.id(), &[], WHO, WHO, 0, "m").unwrap();
    let pack = object::pack(&[named, t, c.clone()]);
    let rules = Rules::new(&map(), &[]).unwrap();
    let o = rewrite(&mut Store::open(&pack, 1024).unwrap(), &c.id(), &rules).unwrap();
    assert_eq!(refusal(&o).codes(), ["git.history.tree_not_clean"]);
}

#[test]
fn a_placeholder_holding_a_denied_string_is_refused() {
    let bad = vec![("tenant-a".to_owned(), "tenant-a-x".to_owned())];
    assert_eq!(
        Rules::new(&bad, &[]).unwrap_err().codes(),
        ["git.history.invalid"]
    );
    let privacy = pigeon_policy_privacy::Rules::new(["tenant-x"]);
    assert!(
        Rules::new(&map(), &[])
            .unwrap()
            .with_privacy(&map(), privacy)
            .is_err()
    );
}

#[test]
fn applying_follows_where_main_is() {
    let change = pigeon_git_history::Change {
        repo: "pigeon".into(),
        branch: "main".into(),
        old_tip: "a".into(),
        new_tip: "b".into(),
        map_digest: "d".into(),
        pack_key: "k".into(),
        pack_sha256: "s".into(),
        pack_bytes: 1,
        commits: 2,
        commits_rewritten: 2,
    };
    assert_eq!(main_against(Some("b"), "a", "b"), Main::New);
    let fresh = apply_steps(&change, Some("a")).unwrap();
    assert!(fresh.iter().any(|s| matches!(s, Step::Push(_))));
    let resumed = apply_steps(&change, Some("b")).unwrap();
    assert!(!resumed.iter().any(|s| matches!(s, Step::Push(_))));
    assert_eq!(
        apply_steps(&change, Some("c")).unwrap_err().codes(),
        ["git.history.moved"]
    );
    let refs = [
        ("refs/heads/main".to_owned(), "a".to_owned()),
        ("refs/heads/claude/x".to_owned(), "c".to_owned()),
    ]
    .into_iter()
    .collect();
    assert_eq!(stale_deletes(&refs).len(), 1);
    assert!(updated(&["ok refs/heads/main".into()], "refs/heads/main").is_ok());
    assert_eq!(
        updated(&["ng refs/heads/main protected".into()], "refs/heads/main")
            .unwrap_err()
            .codes(),
        ["git.history.refused"]
    );
}

#[test]
fn the_plan_tool() {
    use pigeon_kit::Pure;
    let (pack, tip) = history();
    let input = json!({
        "space": "home-a", "repo": "pigeon", "branch": "main",
        "pack": base64::engine::general_purpose::STANDARD.encode(&pack),
        "tip": tip,
        "map": [["tenant-a", "tenant-x"]],
    });
    let out = History::call(&pigeon_kit::Env::test(), "plan", &input).unwrap();
    assert_eq!(out["outcome"]["commits_rewritten"], 2);
    assert_eq!(out["subject"]["change"]["commits"], 2);
}

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(History, "fixtures/tools");
}
