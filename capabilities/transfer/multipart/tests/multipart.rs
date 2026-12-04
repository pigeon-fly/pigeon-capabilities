//! A multipart upload across a resume, with parts sent ahead, and the slot's starts.

use pigeon_content::blob_key;
use pigeon_transfer::{ChainDigest, PART_BYTES, sha256_hex};
use pigeon_transfer_multipart::{
    AfterHead, Begin, Checkpoint, PartAction, Reconciliation, Saved, Started, Write, after_head,
    begin, canary_part, canary_sha256, is_canary_key, opened, reconcile,
};

const ID: &str = "0000000000000000000000000000000000000000000000000000000000000001";
const ETAG: &str = "0123456789abcdef0123456789abcdef";

fn body() -> Vec<u8> {
    let size = 2 * PART_BYTES as usize + 1000;
    (0..size).map(|i| (i % 251) as u8).collect()
}

fn write_of(body: &[u8]) -> Write {
    let sha = sha256_hex(body);
    Write::new(&blob_key(&sha).expect("a key"), body.len() as u64, ID).expect("a write")
}

fn part(body: &[u8], n: u32) -> &[u8] {
    let start = (n as usize - 1) * PART_BYTES as usize;
    let end = (start + PART_BYTES as usize).min(body.len());
    &body[start..end]
}

#[test]
fn parts_in_order_across_a_resume_then_complete() {
    let body = body();
    let w = write_of(&body);
    assert_eq!(w.parts(), 3);
    let mut c = Checkpoint::new(w);
    assert_eq!(c.next_parts(4), [1, 2, 3]);
    assert_eq!(c.pin(1, part(&body, 1)).unwrap(), PartAction::Upload);
    c.confirm(1, part(&body, 1), &format!("\"{ETAG}\""))
        .unwrap();
    assert_eq!(c.verified(), 1);
    assert!(
        c.completion_xml()
            .unwrap_err()
            .has("transfer.multipart.incomplete")
    );

    // The checkpoint is saved and the upload resumes elsewhere.
    let saved = serde_json::to_string(&c).unwrap();
    let mut c: Checkpoint = serde_json::from_str(&saved).unwrap();
    assert_eq!(c.next_parts(1), [2]);
    // Part 1 again is a replay; other bytes for it are refused.
    assert_eq!(c.pin(1, part(&body, 1)).unwrap(), PartAction::Replay);
    let mut wrong = part(&body, 1).to_vec();
    wrong[0] ^= 1;
    assert!(c.pin(1, &wrong).unwrap_err().has("transfer.multipart.part"));

    c.confirm(2, part(&body, 2), ETAG).unwrap();
    // The last part must finish the object's digest.
    let mut bad_tail = part(&body, 3).to_vec();
    bad_tail[999] ^= 1;
    assert!(c.pin(3, &bad_tail).is_err());
    c.confirm(3, part(&body, 3), ETAG).unwrap();
    let xml = c.completion_xml().unwrap();
    assert!(xml.starts_with("<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>"));
    assert_eq!(xml.matches("<Part>").count(), 3);
    assert!(
        c.confirm(1, part(&body, 1), "nope")
            .unwrap_err()
            .has("transfer.multipart.etag")
    );
}

#[test]
fn parts_sent_ahead_join_the_chain_in_order() {
    let body = body();
    let mut c = Checkpoint::new(write_of(&body));
    // Part 2 arrives first, with the state its sender computed for part 1.
    let mut prefix = ChainDigest::default();
    prefix.update(part(&body, 1)).unwrap();
    let p2 = c.prove(2, part(&body, 2), Some(prefix.clone())).unwrap();
    assert_eq!(c.pin_proof(&p2), Some(PartAction::Upload));
    c.confirm_proof(&p2, ETAG).unwrap();
    assert_eq!(c.verified(), 0, "not yet: part 1 is missing");
    assert_eq!(c.next_parts(4), [1, 3]);
    // A different prefix for part 2 contradicts the pin.
    let wrong = c.prove(2, part(&body, 2), Some(ChainDigest::default()));
    assert!(
        wrong.is_none(),
        "a prefix of the wrong length proves nothing"
    );
    c.confirm(1, part(&body, 1), ETAG).unwrap();
    assert_eq!(c.verified(), 2, "part 2 joins once part 1 is in");
    assert_eq!(
        c.prefix_for(3),
        Some({
            let mut d = prefix;
            d.update(part(&body, 2)).unwrap();
            d.state_hex()
        })
    );
}

#[test]
fn writes_are_blobs_over_one_part() {
    let sha = "ab".repeat(32);
    let key = blob_key(&sha).unwrap();
    assert!(
        Write::new(&key, PART_BYTES, ID)
            .unwrap_err()
            .has("transfer.multipart.write")
    );
    assert!(Write::new("other/key", PART_BYTES + 1, ID).is_err());
    assert!(Write::new(&key, PART_BYTES + 1, "short").is_err());
    let w = Write::new(&key, PART_BYTES + 1, ID).unwrap();
    assert_eq!(
        reconcile(&w, Some((w.size, Some(&sha), Some(ID)))),
        Reconciliation::Ours
    );
    assert_eq!(
        reconcile(&w, Some((w.size, Some(&sha), None))),
        Reconciliation::AlreadyPresent
    );
    assert_eq!(reconcile(&w, None), Reconciliation::Unresolved);
}

#[test]
fn the_canary_is_its_own() {
    let a = canary_sha256(b"nonce-a");
    assert_ne!(a, canary_sha256(b"nonce-b"));
    assert!(canary_part(b"n", 4).is_none());
    assert_eq!(canary_part(b"n", 3).unwrap().len() as u64, PART_BYTES / 2);
    let w = Write::canary(&a, ID).unwrap();
    assert!(is_canary_key(&w.key()));
    assert!(!is_canary_key(&blob_key(&a).unwrap()));
}

#[test]
fn one_of_two_starts_initiates() {
    let sha = "cd".repeat(32);
    let w = Write::new(&blob_key(&sha).unwrap(), PART_BYTES + 5, ID).unwrap();
    // No row: look at the bucket, then initiate.
    assert_eq!(begin(None, &w, 1_000), Begin::Head(w.clone()));
    let AfterHead::Initiate(starting) = after_head(None, &w, Reconciliation::Unresolved, 1_000)
    else {
        panic!("initiates")
    };
    // A second start within the lease is told to ask again.
    assert_eq!(
        begin(Some(&starting), &w, 2_000),
        Begin::Answer(Started::InProgress)
    );
    // After the lease, it reclaims with the first write's identity.
    assert_eq!(begin(Some(&starting), &w, 40_000), Begin::Head(w.clone()));
    let AfterHead::Answer { next, started } =
        after_head(Some(&starting), &w, Reconciliation::Ours, 40_000)
    else {
        panic!("answers")
    };
    assert_eq!(started, Started::Published);
    assert!(matches!(next, Some(Saved::Published { .. })));
    let open = opened(w.clone(), "upload-1");
    assert_eq!(begin(Some(&open), &w, 0), Begin::Answer(Started::Open));
    let other = Write::new(&blob_key(&sha).unwrap(), PART_BYTES + 6, ID).unwrap();
    assert_eq!(
        begin(Some(&open), &other, 0),
        Begin::Answer(Started::Different)
    );
    assert_eq!(
        after_head(None, &w, Reconciliation::AlreadyPresent, 0),
        AfterHead::Answer {
            next: None,
            started: Started::Exists
        }
    );
}

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(pigeon_transfer_multipart::Multipart, "fixtures/tools");
}
