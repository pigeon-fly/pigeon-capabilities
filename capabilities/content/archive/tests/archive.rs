use pigeon_content::Verdict;
use pigeon_content_archive::*;

fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|s| s.to_string()).collect()
}

#[test]
fn classifies_by_content_first() {
    let iwork = classify("a.zip", &names(&["Index/Document.iwa"]), None).expect("iwork");
    assert_eq!(iwork.container, Container::Iwork);
    let apk = classify("a.apk", &names(&["AndroidManifest.xml"]), None).expect("apk");
    assert!(!apk.document);
    assert!(classify("a.apk", &names(&["x"]), None).is_none());
    let nupkg = classify("a.nupkg", &names(&["[Content_Types].xml"]), None).expect("nupkg");
    assert!(!nupkg.document);
    // A `mimetype` member that is not first, or not a media type, is no signature.
    assert!(classify("a.odt", &names(&["x", "mimetype"]), Some("a/b")).is_none());
    assert!(classify("a.odt", &names(&["mimetype"]), Some("not a type")).is_none());
    assert_eq!(extension("dir.d/archive.TAR"), "tar");
    assert_eq!(extension(".hidden"), "");
}

#[test]
fn the_budget_is_shared_by_nested_archives() {
    let limits = Limits {
        max_total_bytes: 100,
        ..Limits::default()
    };
    // A larger archive earns more: four times its own size.
    assert_eq!(limits.for_archive(1000, u64::MAX).max_total_bytes, 4000);
    assert_eq!(limits.for_archive(10, 50).max_total_bytes, 50);
    let mut budget = Budget::new(limits);
    let one = Raw {
        name: "a".into(),
        size: 60,
        compressed: 60,
        dir: false,
        encrypted: false,
        symlink: false,
    };
    let outer = plan(
        10,
        std::slice::from_ref(&one),
        1 << 30,
        &mut budget,
        false,
        false,
    );
    assert!(outer.complete());
    let inner = plan(10, &[one], 1 << 30, &mut budget, false, false);
    assert_eq!(inner.flags, vec![Flag::BombSuspect]);
}

#[test]
fn a_small_member_past_the_ratio_is_read_and_a_large_one_stops() {
    let raw = |size, compressed| Raw {
        name: "a.sqlite".into(),
        size,
        compressed,
        dir: false,
        encrypted: false,
        symlink: false,
    };
    // A mostly-empty database: 5 MiB from 15 KB, about 349:1, under the 64 MiB floor.
    let mut budget = Budget::new(Limits::default().for_archive(15_029, u64::MAX));
    let walk = plan(
        15_029,
        &[raw(5 << 20, 15_029)],
        1 << 30,
        &mut budget,
        false,
        false,
    );
    assert!(walk.complete());
    // Over the floor and past 200:1: a bomb, whatever the budget.
    let mut budget = Budget::new(Limits::default());
    let walk = plan(
        1000,
        &[raw(65 << 20, 1000)],
        1 << 30,
        &mut budget,
        false,
        false,
    );
    assert_eq!(walk.flags, vec![Flag::BombSuspect]);
}

#[test]
fn flags_round_trip_through_the_index_column() {
    assert_eq!(
        Flag::parse_list("unsafe_path,,bomb_suspect,unknown"),
        vec![Flag::UnsafePath, Flag::BombSuspect]
    );
    assert!(Flag::OverSpool.reopens() && !Flag::OverSpool.breaks());
}

#[test]
fn a_reopened_zip_waits_on_its_members() {
    let facts = Facts::of(pigeon_content::Kind::Archive, true);
    assert!(holds(false, &facts, Verdict::Duplicate, 0, 3, true));
    assert!(!holds(true, &facts, Verdict::Upload, 0, 3, false));
    assert!(zip_fate(Verdict::Duplicate, 0, 3, true).open);
    let over = Facts {
        over_spool: true,
        ..facts
    };
    let f = fate(&over, Verdict::Upload, 0, 3, false);
    assert!(f.not_opened && f.flags.is_empty() && !f.open);
}
