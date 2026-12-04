use pigeon_content_retention::*;

fn archive(members: u64, nested: &[&str]) -> ArchiveFacts {
    ArchiveFacts {
        lines: vec![ArchiveLine {
            sighting: "1".repeat(64),
            verdict: "not_kept".into(),
            reason: "extracted".into(),
            flags: String::new(),
            members: Some(members),
            member_bytes: Some(members * 10),
            reopened: false,
        }],
        members: Members {
            total: members,
            bytes: members * 10,
            held: members - nested.len() as u64,
            nested: nested.len() as u64,
            ..Members::default()
        },
        nested: nested.iter().map(|s| s.to_string()).collect(),
    }
}

fn facts(sha: &str) -> BlobFacts {
    BlobFacts {
        sha256: sha.into(),
        blob: Some(IndexedBlob {
            size: 100,
            mime: ZIP.into(),
            kind: "archive".into(),
            r2_key: pigeon_content::blob_key(sha).expect("a key"),
            blake3: String::new(),
        }),
        sightings: 1,
        covered: 1,
        ..BlobFacts::default()
    }
}

#[test]
fn a_nested_archive_is_proven_the_same_way() {
    let (outer, inner) = ("a".repeat(64), "b".repeat(64));
    let run = RunEvidence {
        run: "run-a".into(),
        parts: 1,
    };
    let mut f = facts(&outer);
    f.archives.insert(outer.clone(), archive(3, &[&inner]));
    f.archives.insert(inner.clone(), archive(2, &[]));
    let e = judge(&run, &f).expect("eligible");
    assert_eq!(e.nested, vec![inner.clone()]);

    // An inner archive that lost a member keeps the outer one.
    let mut bad = archive(2, &[]);
    bad.members.bad = 1;
    bad.members.held = 1;
    f.archives.insert(inner.clone(), bad);
    assert_eq!(
        judge(&run, &f).map_err(|r| r.reason),
        Err("nested_unproven".to_string())
    );

    // An archive that contains itself proves nothing.
    f.archives.insert(outer.clone(), archive(1, &[&outer]));
    assert_eq!(
        judge(&run, &f).map_err(|r| r.reason),
        Err("nested_unproven".to_string())
    );
}

#[test]
fn an_open_tombstone_stops_a_second_delete() {
    let sha = "a".repeat(64);
    let mut f = facts(&sha);
    f.archives.insert(sha.clone(), archive(1, &[]));
    f.tombstones = vec!["open".into()];
    let run = RunEvidence {
        run: "run-a".into(),
        parts: 1,
    };
    assert_eq!(
        judge(&run, &f).map_err(|r| r.reason),
        Err("already_deleted".to_string())
    );
    f.tombstones = vec!["restored".into()];
    assert!(judge(&run, &f).is_ok());
}
