//! `email`'s tool fixtures, and the range walk over a message read in pieces.

use pigeon_email::stream::{Decode, MimeWalk, Role, TransferEncoding};
use pigeon_email::{Source, Tools, parse};

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
}

const MIXED: &str = "From: user@example.test\r\nSubject: parts\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhello\r\n--b\r\nContent-Type: application/octet-stream\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"a.bin\"\r\n\r\nAAECAw==\r\n--b--\r\n";

#[test]
fn the_walk_finds_the_same_parts_however_the_bytes_are_cut() {
    let whole = {
        let mut w = MimeWalk::default();
        w.update(MIXED.as_bytes(), true);
        w
    };
    assert_eq!(whole.bodies.len(), 2);
    assert_eq!(whole.bodies[0].role, Role::Text);
    assert_eq!(whole.bodies[1].role, Role::Attachment);
    assert!(whole.warnings.is_empty(), "{:?}", whole.warnings);
    for cut in [1, 3, 7, 64] {
        let mut w = MimeWalk::default();
        let bytes = MIXED.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let end = (at + cut).min(bytes.len());
            // A walk saves between reads, as a host does between range fetches.
            let saved = serde_json::to_string(&w).expect("it saves");
            w = serde_json::from_str(&saved).expect("it loads");
            w.update(&bytes[at..end], end == bytes.len());
            at = end;
        }
        assert_eq!(w, whole, "cut every {cut} bytes");
    }
    let b = &whole.bodies[1];
    let body = &MIXED.as_bytes()
        [usize::try_from(b.start).expect("fits")..usize::try_from(b.end).expect("fits")];
    assert_eq!(b.encoding, TransferEncoding::Base64);
    let mut d = Decode::default();
    let mut out = d.update(TransferEncoding::Base64, &body[..3], false);
    out.extend(d.update(TransferEncoding::Base64, &body[3..], true));
    assert_eq!(out, [0, 1, 2, 3]);
    assert!(!d.malformed);
}

#[test]
fn parsing_is_deterministic_and_keeps_every_header() {
    let a = parse(MIXED.as_bytes(), Source::Upload { name: None }).expect("parses");
    let b = parse(MIXED.as_bytes(), Source::Upload { name: None }).expect("parses");
    assert_eq!(a, b);
    assert_eq!(a.message.headers.len(), 3);
    assert_eq!(a.message.attachments[0].content.size, 4);
    assert_eq!(a.blobs.len(), 1);
}
