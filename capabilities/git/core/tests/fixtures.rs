//! The tool fixtures, and reads over real `git bundle create` output.

use pigeon_git::{Git, Object, bundle, object, pack};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Git, "fixtures/tools");
}

#[test]
fn a_bundle_reads_to_its_files() {
    let data = include_bytes!("../fixtures/bundles/full.bundle");
    let b = bundle::parse(data).unwrap();
    let objects = pack::objects(b.pack).unwrap();
    let tip = b.tip().unwrap();
    assert_eq!(
        pack::read_path(&objects, &tip, "a.txt").unwrap().as_deref(),
        Some(b"hello\nworld\n".as_slice())
    );
    assert_eq!(pack::read_path(&objects, &tip, "nope").unwrap(), None);
    let limits = pack::TreeLimits {
        max_files: 10,
        max_bytes: 1024,
        max_depth: 4,
        max_path: 64,
    };
    let files = pack::read_tree(&objects, &tip, None, &limits).unwrap();
    let names: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(names, ["a.txt", "d/b.txt"]);
    let tight = pack::TreeLimits {
        max_files: 1,
        ..limits
    };
    assert_eq!(
        pack::read_tree(&objects, &tip, None, &tight)
            .unwrap_err()
            .codes(),
        ["git.malformed"]
    );
}

#[test]
fn a_thin_pack_resolves_against_what_the_receiver_has() {
    let full = include_bytes!("../fixtures/bundles/full.bundle");
    let thin = include_bytes!("../fixtures/bundles/thin.bundle");
    let have = pack::objects(bundle::parse(full).unwrap().pack).unwrap();
    let b = bundle::parse(thin).unwrap();
    let alone = pack::objects(b.pack).unwrap();
    let with = pack::objects_with(b.pack, &have).unwrap();
    assert!(with.unresolved <= alone.unresolved);
}

#[test]
fn a_cut_bundle_is_refused() {
    let data = include_bytes!("../fixtures/bundles/full.bundle");
    let cut = &data[..data.len() - 1];
    assert_eq!(bundle::parse(cut).unwrap_err().codes(), ["git.malformed"]);
    assert!(pack::objects(&data[..40]).is_err());
}

#[test]
fn written_objects_read_back() {
    let blob = Object::blob(b"hello\n");
    let tree = Object::tree(&[("a.txt".into(), blob.id())]).unwrap();
    let commit = Object::commit(
        &tree.id(),
        &[],
        "Person B <user@example.test>",
        "Person B <user@example.test>",
        1_796_378_400,
        "First",
    )
    .unwrap();
    let p = object::pack(&[blob.clone(), tree.clone(), commit.clone()]);
    let objects = pack::objects(&p).unwrap();
    assert_eq!(objects.by_id.len(), 3);
    assert_eq!(
        pack::read_path(&objects, &commit.id(), "a.txt").unwrap(),
        Some(b"hello\n".to_vec())
    );
    assert!(Object::commit(&tree.id(), &[], "", "x", 0, "m").is_err());
}

#[test]
fn an_oversized_bundle_is_too_large() {
    let text = "A".repeat(bundle::MAX / 3 * 4 + 16);
    assert_eq!(
        bundle::decode(&text).unwrap_err().codes(),
        ["git.too_large"]
    );
}
