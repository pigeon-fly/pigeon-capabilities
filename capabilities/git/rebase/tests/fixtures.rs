#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, HashMap};

use pigeon_git::object::{self, Object};
use pigeon_git::pack::{self, Objects};
use pigeon_git_rebase::{Rebase, apply, changes, commit};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Rebase, "fixtures/tools");
}

const WHO: &str = "Person B <user@example.test>";

/// A commit of `files` (path to text) on `parents`, its objects added to `all`.
fn commit_of(all: &mut Vec<Object>, files: &[(&str, &str)], parents: &[String]) -> String {
    let mut dirs: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    for (path, text) in files {
        let blob = Object::blob(text.as_bytes());
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        dirs.entry(dir.to_owned())
            .or_default()
            .push(("100644".into(), name.into(), blob.id()));
        all.push(blob);
    }
    let mut root = dirs.remove("").unwrap_or_default();
    for (dir, entries) in dirs {
        let t = pigeon_git_rebase::tree(&entries).unwrap();
        root.push(("40000".into(), dir, t.id()));
        all.push(t);
    }
    let t = pigeon_git_rebase::tree(&root).unwrap();
    let c = Object::commit(&t.id(), parents, WHO, WHO, 1_796_378_400, "m").unwrap();
    let id = c.id();
    all.push(t);
    all.push(c);
    id
}

fn objects(all: &[Object]) -> Objects {
    pack::objects(&object::pack(all)).unwrap()
}

#[test]
fn a_branch_is_laid_onto_a_main_that_moved() {
    let mut all = Vec::new();
    let base = commit_of(&mut all, &[("a.txt", "a\n"), ("d/b.txt", "b\n")], &[]);
    let main = commit_of(
        &mut all,
        &[("a.txt", "A\n"), ("d/b.txt", "b\n")],
        std::slice::from_ref(&base),
    );
    let branch = commit_of(
        &mut all,
        &[("a.txt", "a\n"), ("d/b.txt", "B\n"), ("d/c.txt", "c\n")],
        std::slice::from_ref(&base),
    );
    let objs = objects(&all);
    let parents: HashMap<String, Vec<String>> = pigeon_git_rebase::parents(&objs);
    assert_eq!(
        pigeon_git_rebase::merge_base(&parents, &branch, &main).as_deref(),
        Some(base.as_str())
    );
    let changed = changes(&objs, &base, &branch).unwrap();
    assert_eq!(
        changed.keys().map(String::as_str).collect::<Vec<_>>(),
        ["d/b.txt", "d/c.txt"]
    );
    let (tree, new_trees) = apply(&objs, &main, &changed).unwrap();
    let original = &objs.by_id[&branch].1;
    let rebased = commit(original, &tree, &main, WHO, 1_796_378_460).unwrap();
    let mut more = all.clone();
    more.extend(new_trees);
    more.push(rebased.clone());
    let objs = objects(&more);
    let read = |p: &str| pack::read_path(&objs, &rebased.id(), p).unwrap();
    assert_eq!(read("a.txt").as_deref(), Some(b"A\n".as_slice()));
    assert_eq!(read("d/b.txt").as_deref(), Some(b"B\n".as_slice()));
    assert_eq!(read("d/c.txt").as_deref(), Some(b"c\n".as_slice()));
}

#[test]
fn a_change_under_a_file_is_refused() {
    let mut all = Vec::new();
    let base = commit_of(&mut all, &[("a.txt", "a\n")], &[]);
    let objs = objects(&all);
    let mut bad = BTreeMap::new();
    bad.insert(
        "a.txt/inner".to_owned(),
        Some((
            "100644".to_owned(),
            "ce013625030ba8dba906f756967f9e9ca394464a".to_owned(),
        )),
    );
    assert_eq!(
        apply(&objs, &base, &bad).unwrap_err().codes(),
        ["git.rebase.invalid"]
    );
}
