//! `protocol` over real captures: `fixtures/protocol/capture.sh` asked local git's
//! `git http-backend` for each exchange a landing makes (Person B's commits: canonical `main`
//! A, B; the work fork's `feature` C on B and `diverged` D on A).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use pigeon_git::protocol::{
    self, Advert, RECEIVE_PACK, UPLOAD_PACK, forward, parse_advert, receive_report,
    receive_request, upload_pack, upload_pack_with, upload_request,
};

const A: &str = "ad00f02dbdf092b13aff73d297791ab99101c636";
const B: &str = "9de77fcd9d282ce8894a7e7801b34464ac5d09c9";
const C: &str = "3e0e1a12635b9d56343595f026e564fcba747863";
const D: &str = "76d2599df12a259d7a9bc5bc0eb002f6a0f767b3";

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../fixtures/protocol/", $name)).as_slice()
    };
}

fn work() -> Advert {
    parse_advert(fixture!("work-info-refs.bin"), UPLOAD_PACK).unwrap()
}

fn canonical() -> Advert {
    parse_advert(fixture!("canonical-info-refs.bin"), RECEIVE_PACK).unwrap()
}

#[test]
fn the_advertisements_read_to_refs_and_capabilities() {
    let w = work();
    assert_eq!(w.get("refs/heads/feature"), Some(C));
    assert_eq!(w.get("refs/heads/diverged"), Some(D));
    assert_eq!(w.get("refs/heads/main"), Some(B));
    assert!(w.has("side-band-64k") && w.has("ofs-delta") && w.has("agent"));
    let c = canonical();
    assert_eq!(c.refs, [("refs/heads/main".to_owned(), B.to_owned())]);
    assert!(c.has("report-status") && c.has("quiet"));
    // The other service's advertisement is refused.
    assert!(parse_advert(fixture!("work-info-refs.bin"), RECEIVE_PACK).is_err());
}

#[test]
fn the_upload_request_is_the_one_git_answered() {
    assert_eq!(
        upload_request(C, Some(B), &work()).unwrap(),
        fixture!("upload-feature-request.bin")
    );
    assert_eq!(
        upload_request(D, Some(B), &work()).unwrap(),
        fixture!("upload-diverged-request.bin")
    );
    // No side band 64k: refused.
    let mut bare = work();
    bare.caps.retain(|c| c != "side-band-64k");
    assert!(upload_request(C, Some(B), &bare).is_err());
}

#[test]
fn a_branch_on_main_is_forward_and_a_diverged_one_is_behind() {
    let pack = upload_pack(fixture!("upload-feature-response.bin")).unwrap();
    assert!(pack.starts_with(b"PACK"));
    assert!(forward(&pack, B, C).unwrap());
    let pack = upload_pack(fixture!("upload-diverged-response.bin")).unwrap();
    assert!(!forward(&pack, B, D).unwrap());
    // A pack over the cap is refused.
    assert_eq!(
        upload_pack_with(fixture!("upload-feature-response.bin"), 64)
            .unwrap_err()
            .codes(),
        ["git.too_large"]
    );
}

#[test]
fn the_push_moves_main_from_its_old_value_and_a_stale_one_is_refused() {
    let pack = upload_pack(fixture!("upload-feature-response.bin")).unwrap();
    let c = canonical();
    assert_eq!(
        receive_request(B, C, "refs/heads/main", &c, &pack).unwrap(),
        fixture!("receive-ok-request.bin")
    );
    assert_eq!(
        receive_request(A, C, "refs/heads/main", &c, &pack).unwrap(),
        fixture!("receive-stale-request.bin")
    );
    let ok = receive_report(fixture!("receive-ok-response.bin"), true).unwrap();
    assert!(ok.moved("refs/heads/main"), "{ok:?}");
    let stale = receive_report(fixture!("receive-stale-response.bin"), true).unwrap();
    assert!(!stale.moved("refs/heads/main"));
    assert_eq!(
        stale.refs["refs/heads/main"].as_deref(),
        Some("failed to update ref")
    );
    assert!(
        stale.said[0].contains("cannot lock ref"),
        "{:?}",
        stale.said
    );
    // A pack over the cap is never sent.
    let big = vec![0u8; protocol::PACK_MAX + 1];
    assert!(receive_request(B, C, "refs/heads/main", &c, &big).is_err());
}
