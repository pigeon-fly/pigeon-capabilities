use std::collections::BTreeSet;

use pigeon_content::State;
use pigeon_content_dehydrate::*;
use pigeon_kit::Env;

const NOW: i64 = 1_796_378_400_000;

fn map() -> SourceMap {
    SourceMap {
        exported: None,
        rules: vec![Rule {
            from_account: "r2:home-a".into(),
            from_bucket: "photos-a".into(),
            from_prefix: String::new(),
            to: To {
                account: "backblaze:home-a".into(),
                bucket: "photos-copy-a".into(),
                prefix: "from-r2/".into(),
            },
        }],
    }
}

fn sha(c: char) -> String {
    c.to_string().repeat(64)
}

fn blob(c: char) -> Blob {
    Blob {
        sha256: sha(c),
        size: 100,
        sightings: vec![Sighting {
            account: "r2:home-a".into(),
            bucket: "photos-a".into(),
            key: format!("2024/{c}.jpg"),
            member: None,
        }],
        ..Blob::default()
    }
}

fn hashed(c: char) -> Evidence {
    Evidence {
        level: Level::Hashed,
        size: 100,
        sha256: Some(sha(c)),
        retain_until_ms: Some(NOW + 120 * DAY_MS),
        mode: Some("governance".into()),
        at_ms: NOW,
        by_run: None,
    }
}

fn reason(v: &Verdict) -> Option<&'static str> {
    v.reason().map(Reason::name)
}

fn verdict(b: &Blob, mail: &[String], facts: Option<&Evidence>) -> Verdict {
    let mail: BTreeSet<String> = mail.iter().cloned().collect();
    judge(b, &map(), &mail, facts, &Policy::default(), NOW)
}

#[test]
fn a_proven_locked_copy_is_dehydratable_at_its_mapped_key() {
    let v = verdict(&blob('a'), &[], Some(&hashed('a')));
    match v {
        Verdict::Dehydratable {
            location, digest, ..
        } => {
            assert_eq!(location.key, "from-r2/2024/a.jpg");
            assert_eq!(location.bucket, "photos-copy-a");
            assert_eq!(digest.len(), 64);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn mail_keeps_a_blob_whatever_its_copy() {
    let v = verdict(&blob('a'), &[sha('a')], Some(&hashed('a')));
    assert_eq!(reason(&v), Some("mail"));
}

#[test]
fn a_missing_short_or_different_copy_keeps_it() {
    assert_eq!(reason(&verdict(&blob('a'), &[], None)), Some("no_copy"));
    let mut short = hashed('a');
    short.size = 99;
    assert_eq!(
        reason(&verdict(&blob('a'), &[], Some(&short))),
        Some("size_differs")
    );
    let mut other = hashed('a');
    other.sha256 = Some(sha('b'));
    assert_eq!(
        reason(&verdict(&blob('a'), &[], Some(&other))),
        Some("hash_differs")
    );
    // A claimed SHA-256 that differs is as good as a read one.
    other.level = Level::Sized;
    assert_eq!(
        reason(&verdict(&blob('a'), &[], Some(&other))),
        Some("hash_differs")
    );
    let mut unmapped = blob('a');
    unmapped.sightings[0].bucket = "elsewhere-a".into();
    assert_eq!(
        reason(&verdict(&unmapped, &[], Some(&hashed('a')))),
        Some("no_copy")
    );
}

#[test]
fn a_sized_copy_is_unverified_unless_the_policy_allows_it() {
    let mut sized = hashed('a');
    sized.level = Level::Sized;
    assert_eq!(
        reason(&verdict(&blob('a'), &[], Some(&sized))),
        Some("unverified")
    );
    let lax = Policy {
        require: Level::Sized,
        ..Policy::default()
    };
    let v = judge(
        &blob('a'),
        &map(),
        &BTreeSet::new(),
        Some(&sized),
        &lax,
        NOW,
    );
    assert_eq!(reason(&v), None);
}

#[test]
fn a_lock_short_of_ninety_days_or_none_is_unlocked() {
    let mut e = hashed('a');
    e.retain_until_ms = Some(NOW + 89 * DAY_MS);
    assert_eq!(
        reason(&verdict(&blob('a'), &[], Some(&e))),
        Some("unlocked")
    );
    e.retain_until_ms = Some(NOW + 90 * DAY_MS);
    assert_eq!(reason(&verdict(&blob('a'), &[], Some(&e))), None);
    e.mode = None;
    assert_eq!(
        reason(&verdict(&blob('a'), &[], Some(&e))),
        Some("unlocked")
    );
    let p = Policy::default();
    assert_eq!(p.lock_until(NOW), NOW + (90 + 7 + 7) * DAY_MS);
    assert!(
        Policy {
            min_lock_days: 0,
            ..p.clone()
        }
        .check()
        .codes()
        .contains(&"content.dehydrate.policy")
    );
}

#[test]
fn quarantine_and_other_tombstones_keep_it() {
    let mut q = blob('a');
    q.quarantined = true;
    assert_eq!(
        reason(&verdict(&q, &[], Some(&hashed('a')))),
        Some("quarantined")
    );
    let mut t = blob('a');
    t.tombstones = vec![
        pigeon_content::Tombstone::new(
            &Env::at(NOW),
            &sha('a'),
            "removed by the owner",
            "apr-1",
            1,
        )
        .expect("a tombstone"),
    ];
    assert_eq!(
        reason(&verdict(&t, &[], Some(&hashed('a')))),
        Some("tombstoned_other")
    );
}

#[test]
fn a_member_is_proven_through_its_zip_and_a_manifest_line() {
    let zip = sha('z');
    let mut b = blob('m');
    b.sightings = vec![Sighting {
        account: "r2:home-a".into(),
        bucket: "photos-a".into(),
        key: "2024/t.zip!/x/m.jpg".into(),
        member: Some(MemberOf {
            zip_sha256: zip.clone(),
            zip_size: 5000,
            path: String::new(),
            in_manifest: true,
        }),
    }];
    let mut e = hashed('z');
    e.size = 5000;
    let v = verdict(&b, &[], Some(&e));
    match &v {
        Verdict::Dehydratable { location, .. } => assert_eq!(location.key, "from-r2/2024/t.zip"),
        other => panic!("{other:?}"),
    }
    let t = target(&b, &map()).expect("a target");
    assert_eq!(t.member.as_deref(), Some("x/m.jpg"));
    // No manifest line: not proven.
    if let Some(m) = b.sightings[0].member.as_mut() {
        m.in_manifest = false;
    }
    assert_eq!(reason(&verdict(&b, &[], Some(&e))), Some("unverified"));
    // A whole-object sighting is preferred.
    let mut both = b.clone();
    both.sightings.push(blob('m').sightings[0].clone());
    assert_eq!(target(&both, &map()).expect("a target").member, None);
}

fn rows(cs: &[char]) -> Vec<Row> {
    cs.iter()
        .map(|c| Row {
            blob: blob(*c),
            facts: Some(hashed(*c)),
        })
        .collect()
}

fn tombstoned(cs: &[char]) -> (Review, Vec<pigeon_content::Tombstone>) {
    let r = review(&rows(cs), &map(), &BTreeSet::new(), &Policy::default(), NOW).expect("review");
    let change = tombstone_change(&r, &Policy::default()).expect("a change");
    let ts = tombstones(&Env::at(NOW), &change, "apr-1", Some(&r)).expect("tombstones");
    (r, ts)
}

#[test]
fn purge_only_after_the_grace_on_the_same_evidence() {
    let (r, ts) = tombstoned(&['a', 'b']);
    assert_eq!(ts.len(), 2);
    assert!(
        ts.iter()
            .all(|t| t.reason == DEHYDRATED && t.evidence.len() == 64)
    );
    // Before the grace.
    let early = purge_change(&ts, &r, NOW + DAY_MS).expect_err("too early");
    assert_eq!(early.codes(), ["content.not_yet", "content.not_yet"]);
    // After it, on the same evidence.
    let later = NOW + 8 * DAY_MS;
    let fresh = review(
        &rows(&['a', 'b']),
        &map(),
        &BTreeSet::new(),
        &Policy::default(),
        later,
    )
    .expect("review");
    let p = purge_change(&ts, &fresh, later).expect("a purge");
    assert_eq!(p.items.len(), 2);
    assert!(p.items.iter().all(|i| i.key.starts_with("blobs/sha256/")));
    let done = purged(&p, &ts, later).expect("purged");
    assert!(done.iter().all(|t| t.state == State::Purged));
}

#[test]
fn changed_evidence_or_new_mail_refuses_the_purge() {
    let (_, ts) = tombstoned(&['a']);
    let later = NOW + 8 * DAY_MS;
    // The copy was replaced by another of the same size and hash claim... read back otherwise.
    let mut changed = rows(&['a']);
    if let Some(f) = changed[0].facts.as_mut() {
        f.level = Level::Sized;
    }
    let lax = Policy {
        require: Level::Sized,
        ..Policy::default()
    };
    let fresh = review(&changed, &map(), &BTreeSet::new(), &lax, later).expect("review");
    assert_eq!(
        purge_change(&ts, &fresh, later).expect_err("stale").codes(),
        ["content.dehydrate.stale"]
    );
    // A mail line now references it.
    let mail: BTreeSet<String> = [sha('a')].into_iter().collect();
    let fresh = review(&rows(&['a']), &map(), &mail, &Policy::default(), later).expect("review");
    let p = purge_change(&ts, &fresh, later).expect_err("mail keeps it");
    assert_eq!(p.codes(), ["content.dehydrate.stale"]);
}

#[test]
fn tombstones_refuse_a_stale_review() {
    let r = review(
        &rows(&['a']),
        &map(),
        &BTreeSet::new(),
        &Policy::default(),
        NOW,
    )
    .expect("r");
    let change = tombstone_change(&r, &Policy::default()).expect("a change");
    let mut moved = rows(&['a']);
    if let Some(f) = moved[0].facts.as_mut() {
        f.size = 1;
    }
    let fresh = review(&moved, &map(), &BTreeSet::new(), &Policy::default(), NOW).expect("r");
    assert_eq!(
        tombstones(&Env::at(NOW), &change, "apr-1", Some(&fresh))
            .expect_err("stale")
            .codes(),
        ["content.dehydrate.stale"]
    );
    let none = review(&[], &map(), &BTreeSet::new(), &Policy::default(), NOW).expect("r");
    assert_eq!(
        tombstone_change(&none, &Policy::default())
            .expect_err("none")
            .codes(),
        ["content.dehydrate.none"]
    );
}

#[test]
fn restore_before_and_after_a_purge() {
    let (r, ts) = tombstoned(&['a', 'b']);
    let at = |c: char| {
        r.eligible
            .iter()
            .find(|e| e.item.sha256 == sha(c))
            .map(|e| e.item.location.clone())
            .expect("a location")
    };
    let mut dehydrated: Vec<Dehydrated> = ts
        .iter()
        .map(|t| Dehydrated {
            sha256: t.sha256.clone(),
            location: at(t.sha256.chars().next().unwrap_or('a')),
            tombstone: t.clone(),
        })
        .collect();
    let change = RestoreChange {
        sha256s: vec![sha('a'), sha('b')],
    };
    // Before the purge: reopened, nothing to read back.
    let before = restore(&change, &dehydrated, NOW + 1).expect("restore");
    assert_eq!(before.restored.len(), 2);
    assert!(before.hydrate.is_empty());
    // After b's purge: a is reopened, b read back from its B2 key.
    let later = NOW + 8 * DAY_MS;
    dehydrated[1].tombstone.purged(later).expect("purged");
    let after = restore(&change, &dehydrated, later).expect("restore");
    assert_eq!(after.restored.len(), 1);
    assert_eq!(
        after.hydrate,
        vec![HydrateKeys {
            account: "backblaze:home-a".into(),
            bucket: "photos-copy-a".into(),
            keys: vec!["from-r2/2024/b.jpg".into()],
        }]
    );
    let nothing = RestoreChange {
        sha256s: vec![sha('c')],
    };
    assert_eq!(
        restore(&nothing, &dehydrated, later)
            .expect_err("not dehydrated")
            .codes(),
        ["content.dehydrate.not_dehydrated"]
    );
}

/// A grace of 0 (0.1.2) is a policy, for a shorten; a tombstone is never written with one.
#[test]
fn a_grace_of_zero_is_never_a_tombstone_s() {
    let none = Policy {
        grace_days: 0,
        ..Policy::default()
    };
    assert!(none.check().is_empty(), "{}", none.check());
    let too_long = Policy {
        grace_days: 366,
        ..Policy::default()
    };
    assert_eq!(too_long.check().codes(), ["content.dehydrate.policy"]);
    let r = review(&rows(&['a']), &map(), &BTreeSet::new(), &none, NOW).expect("a review");
    let e = tombstone_change(&r, &none).unwrap_err();
    assert_eq!(e.codes(), ["content.dehydrate.policy"]);
    // Nor from a change made some other way.
    let mut change = tombstone_change(&r, &Policy::default()).expect("a change");
    change.grace_ms = 0;
    let env = Env::test().with_now(NOW);
    let e = tombstones(&env, &change, "a-1", None).unwrap_err();
    assert_eq!(e.codes(), ["content.dehydrate.policy"]);
}

#[test]
fn a_policy_may_keep_every_blob_without_a_lighter_copy() {
    let policy = Policy {
        require_rendition: true,
        min_lock_days: 100,
        ..Policy::default()
    };
    let none = BTreeSet::new();
    let judged = |b: &Blob| judge(b, &map(), &none, Some(&hashed('a')), &policy, NOW);
    let mut b = blob('a');
    // Proven and locked, and still kept: nothing lighter stands in for it.
    assert_eq!(reason(&judged(&b)), Some("no_rendition"));
    b.rendition = Some(Rendition {
        sha256: sha('b'),
        size: 10,
    });
    let with = judged(&b);
    assert_eq!(reason(&with), None);
    // What is approved is the evidence of the copy in B2, as it was without the rule.
    let (Verdict::Dehydratable { digest: x, .. }, Verdict::Dehydratable { digest: y, .. }) =
        (with, verdict(&blob('a'), &[], Some(&hashed('a'))))
    else {
        panic!("both may go");
    };
    assert_eq!(x, y);
    // Its own rules still hold: the lighter copy is no proof of the original's.
    let v = judge(&b, &map(), &none, None, &policy, NOW);
    assert_eq!(reason(&v), Some("no_copy"));
}

#[test]
fn a_policy_without_the_rule_is_written_as_before() {
    let v = serde_json::to_value(Policy::default()).unwrap();
    assert_eq!(
        v,
        serde_json::json!({ "require": "hashed", "min_lock_days": 90, "grace_days": 7 })
    );
}

#[test]
fn an_exported_bucket_holds_every_blob_at_its_own_key() {
    let m = SourceMap {
        rules: Vec::new(),
        exported: Some(To {
            account: "backblaze:home-a".into(),
            bucket: "home-a-copy".into(),
            prefix: "r2/".into(),
        }),
    };
    assert!(m.check().is_empty(), "{}", m.check());
    let mut b = blob('a');
    let t = target(&b, &m).expect("a target");
    let key = pigeon_content::blob_key(&sha('a')).unwrap();
    assert_eq!(t.location.key, format!("r2/{key}"));
    assert_eq!((t.sha256, t.size, t.member), (sha('a'), b.size, None));
    // Whatever it was seen as, or if it was seen nowhere a rule names; before every rule.
    b.sightings.clear();
    assert!(target(&b, &m).is_some());
    let both = SourceMap {
        rules: map().rules,
        ..m.clone()
    };
    let t = target(&blob('a'), &both).expect("a target");
    assert_eq!(
        (t.location.bucket.as_str(), t.rule),
        ("home-a-copy", both.rules.len())
    );
    // A map of neither is refused, and one without it is written as before.
    assert!(!SourceMap::default().check().is_empty());
    assert!(
        serde_json::to_value(map())
            .unwrap()
            .get("exported")
            .is_none()
    );
    let bad = SourceMap {
        exported: Some(To {
            account: "r2:home-a".into(),
            ..m.exported.unwrap()
        }),
        ..SourceMap::default()
    };
    assert!(!bad.check().is_empty());
}
