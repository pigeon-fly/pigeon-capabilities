use pigeon_content::{Kind, Reason, Verdict};
use pigeon_content_archive::Flag;
use pigeon_content_manifest::*;

fn origin(key: &str) -> Origin {
    Origin {
        account: "backblaze:home-a".into(),
        bucket: "example-source-bucket".into(),
        key: key.into(),
        etag: None,
        listed_size: 10,
        modified: None,
        mail: None,
    }
}

fn line(key: &str, chain: &[u64], verdict: Verdict) -> ManifestLine {
    let o = origin(key);
    ManifestLine {
        id: line_id(&o, chain),
        member: (!chain.is_empty()).then(|| Member {
            parent_sha256: "a".repeat(64),
            path: "m".into(),
            raw_name: "m".into(),
            index: chain[chain.len() - 1],
            depth: chain.len() as u32,
            chain: chain.to_vec(),
        }),
        origin: o,
        sha256: "b".repeat(64),
        blake3: String::new(),
        size: 10,
        mime: "text/plain".into(),
        kind: Kind::Text,
        norm_name: "m".into(),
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
fn a_large_archive_spans_parts_and_resumes_inside_it() {
    let mut lines = vec![line("example/a.txt", &[], Verdict::Upload)];
    lines.push(line("example/big.zip", &[], Verdict::Upload));
    for i in 0..(PART_LINES as u64 + 10) {
        lines.push(line("example/big.zip", &[i], Verdict::Upload));
    }
    let settled = Checkpoint {
        seq: 7,
        after_key: Some("example/a.txt".into()),
        ..Checkpoint::default()
    };
    let parts = cut("run-a", &lines, 1, &settled, None);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].lines as usize, PART_LINES);
    assert_eq!(parts[0].key, "ingest/runs/run-a/manifest/00000007.jsonl");
    // Both checkpoints resume after the whole object, and name the one still open.
    for (n, p) in parts.iter().enumerate() {
        assert_eq!(p.checkpoint.seq, 8 + n as u64);
        assert_eq!(p.checkpoint.after_key.as_deref(), Some("example/a.txt"));
        assert_eq!(p.checkpoint.inside.as_deref(), Some("example/big.zip"));
    }
    let back: Vec<ManifestLine> = parts
        .iter()
        .flat_map(|p| parse(&p.body).expect("parts parse"))
        .collect();
    assert_eq!(back, lines);
}

#[test]
fn whole_objects_are_never_split() {
    let lines: Vec<ManifestLine> = (0..(PART_LINES + 5))
        .map(|i| line(&format!("example/{i:05}"), &[], Verdict::Upload))
        .collect();
    let now = Checkpoint {
        seq: 0,
        after_key: Some("example/last".into()),
        ..Checkpoint::default()
    };
    let parts = cut(
        "run-a",
        &lines,
        lines.len(),
        &Checkpoint::default(),
        Some(&now),
    );
    assert_eq!(parts.len(), 1);
    assert_eq!(
        parts[0].checkpoint.after_key.as_deref(),
        Some("example/last")
    );
    assert_eq!(parts[0].checkpoint.inside, None);
}

#[test]
fn a_long_line_is_bounded() {
    let mut l = line("example/a.txt", &[], Verdict::Failed);
    l.error = Some("x".repeat(LINE_BYTES * 2));
    let text = bound_line(&mut l);
    assert!(text.len() <= LINE_BYTES);
    assert_eq!(l.error.as_ref().map(String::len), Some(FIELD_BYTES));
}

#[test]
fn an_older_line_reads() {
    let old = r#"{"id":"x","origin":{"account":"a","bucket":"b","key":"k","etag":null,"listed_size":1,"modified":null},"member":null,"sha256":"","blake3":"","size":1,"mime":"","kind":"other","norm_name":"k","simhash":null,"verdict":"skipped","reason":"flagged","flags":["encrypted"],"hints":[],"r2_key":null,"error":null,"at_ms":0}"#;
    let l: ManifestLine = serde_json::from_str(old).expect("an older line");
    assert_eq!(l.flags, vec![Flag::Encrypted]);
    assert!(l.extracted.is_none() && l.transform.is_empty());
}

#[test]
fn run_ids_and_keys() {
    let id = run_id(
        "20261204",
        "backblaze:home-a",
        "Example_Source_Bucket",
        0xabcdef,
    );
    assert_eq!(id, "20261204-backblaze-home-a-example-source-bucket-abcdef");
    let long = run_id("20261204", "s3:x", &"b".repeat(200), 1);
    assert_eq!(long.len(), NEW_RUN_MAX);
    assert!(long.starts_with("20261204-s3-x-bbb"), "{long}");
    assert!(long.ends_with("b-000001") && valid_run(&long));
    // A hosted run's id from a long imported bucket's name (seen live at 87 characters, so
    // `-2` passed the 88 a sharded run's id may have): at most 80, its date, its kind and
    // its hex kept, so it is continued and split.
    let hosted = run_id(
        "20261224",
        "r2:home-a-home-a",
        "home-a-temp-pigeon-dev-photos-a-and-more-data-2026-12-21",
        0x8e046b,
    );
    assert!(hosted.len() <= NEW_RUN_MAX, "{hosted}");
    assert!(hosted.starts_with("20261224-r2-home-a-home-a-home-a-temp-"));
    assert!(
        hosted.ends_with("-8e046b") && !hosted.contains("--"),
        "{hosted}"
    );
    // A short one is as it was.
    assert_eq!(
        run_id("20261204", "r2:a", "b", 0x10),
        "20261204-r2-a-b-000010"
    );
    assert_eq!(manifest_part(&part_key("run-a", 42)), Some(("run-a", 42)));
    assert_eq!(manifest_part("ingest/runs/run-a/manifest/42.jsonl"), None);
    assert_eq!(
        manifest_part("ingest/runs/../manifest/00000001.jsonl"),
        None
    );
    assert!(is_fenced(&fenced("run-a")));
}

#[test]
fn shard_counters_add_up_and_the_report_stays_bounded() {
    let mut a = Counters {
        listed: 2,
        uploaded_bytes: 5,
        ..Counters::default()
    };
    a.add(&Counters {
        listed: 3,
        transform_none: 1,
        ..Counters::default()
    });
    assert_eq!((a.listed, a.uploaded_bytes, a.transform_none), (5, 5, 1));

    let mut tally = Tally::default();
    let mut big = line("example/a.txt", &[], Verdict::Failed);
    big.error = Some("e".repeat(100_000));
    for _ in 0..LIST_CAP + 10 {
        tally.record(&big, false, false);
    }
    assert_eq!(tally.failures.len(), LIST_CAP);
    let mut report = tally.report(&Ending {
        run: "run-a".into(),
        state: RunState::Failed,
        dry_run: false,
        started_ms: 0,
        finished_ms: 1000,
        continues: None,
        budget_spent: false,
        error: Some("stalled".into()),
    });
    assert_eq!(report.error.as_deref(), Some("stalled"));
    assert_eq!(report.counters.failed, (LIST_CAP + 10) as u64);
    assert!(report.bounded().len() <= PART_BYTES);
    assert!(report.failures.len() < LIST_CAP);
}

#[test]
fn duplicates_are_grouped() {
    let mut tally = Tally::resume(Counters::default(), 1);
    let one = line("example/a", &[], Verdict::Upload);
    let mut other = line("example/b", &[], Verdict::Duplicate);
    tally.record(&one, false, false);
    tally.record(&other, false, false);
    other.sha256 = "c".repeat(64);
    tally.record(&other, false, false);
    // The cap keeps one group: the second hash is not tracked.
    assert_eq!(tally.top_duplicates(), vec![("b".repeat(64), 2, 10)]);
}
