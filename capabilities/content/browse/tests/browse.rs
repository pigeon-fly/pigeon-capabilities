use pigeon_content::{Kind, Reason, Verdict};
use pigeon_content_browse::*;
use pigeon_content_manifest::{ManifestLine, Member, Origin, line_id};

fn line(key: &str, chain: &[u64], kind: Kind, verdict: Verdict) -> ManifestLine {
    let origin = Origin {
        account: "backblaze:home-a".into(),
        bucket: "example-source-bucket".into(),
        key: key.into(),
        etag: None,
        listed_size: 10,
        modified: None,
        mail: None,
    };
    ManifestLine {
        id: line_id(&origin, chain),
        member: (!chain.is_empty()).then(|| Member {
            parent_sha256: "a".repeat(64),
            path: format!("m{}", chain[chain.len() - 1]),
            raw_name: String::new(),
            index: chain[chain.len() - 1],
            depth: chain.len() as u32,
            chain: chain.to_vec(),
        }),
        origin,
        sha256: "b".repeat(64),
        blake3: String::new(),
        size: 10,
        mime: String::new(),
        kind,
        norm_name: String::new(),
        simhash: None,
        verdict,
        reason: Reason::New,
        flags: vec![],
        hints: vec![],
        r2_key: None,
        error: None,
        at_ms: 0,
        not_opened: None,
        transform: vec![],
        extracted: None,
    }
}

#[test]
fn a_nested_member_hangs_under_its_occurrences() {
    let key = "example/takeout-2025-12-29/photos.zip";
    // The member comes first: its archives are placeholders until their own lines arrive.
    let lines = [
        line(key, &[1, 0], Kind::Image, Verdict::Upload),
        line(key, &[1], Kind::Archive, Verdict::NotKept),
        line(key, &[], Kind::Archive, Verdict::Upload),
    ];
    let p = project_lines(&lines, false);
    assert_eq!(p.omitted, 0);
    // Two entries: the not-kept inner archive has none.
    assert_eq!(p.entries.len(), 2);
    assert!(p.nodes.iter().all(|n| !n.synthetic));
    let folders: Vec<&str> = p
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Folder)
        .map(|n| n.name.as_str())
        .collect();
    assert_eq!(folders.len(), 2);
    assert!(folders.contains(&"example") && folders.contains(&"takeout-2025-12-29"));
    let member = &p.entries[0];
    let outer = occurrence(&lines[2].id);
    let inner = occurrence(&lines[1].id);
    assert_eq!(member.scopes.len(), 3 + 2 + 3);
    assert_eq!(member.scopes[5], outer);
    assert_eq!(member.scopes[6], inner);
    assert_eq!(project_lines(&lines, true), Projection::default());
}

#[test]
fn replay_waits_for_whole_lines() {
    let (lines, used) = replay_frame(b"one\ntwo\nthr", false);
    assert_eq!((lines.len(), used), (2, 8));
    let (lines, used) = replay_frame(b"thr", true);
    assert_eq!((lines, used), (vec![&b"thr"[..]], 3));
}
