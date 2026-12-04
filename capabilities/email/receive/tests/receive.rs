//! The receiving fixtures: tools and the large path's transcripts.

use pigeon_email_receive::{Large, Tools};

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
    pigeon_kit_testing::check_transcripts!(Large, "fixtures/runs");
}

use pigeon_email_receive::large::{Answer, Ask, Effect, Outcome};
use pigeon_email_receive::{
    Arrival, Held, Scope, Settings, delivery, forward_error, reparse, store,
};
use pigeon_kit::{Env, Machine, Reply, Step};
use serde_json::json;

const RAW: &str = "From: sender@example-b.test\r\nTo: hello@example.test\r\nSubject: Photos\r\nMessage-ID: <m3@example-b.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe photo is attached.\r\n--b1\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=\"photo.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\r\n--b1--\r\n";

fn arrival() -> Arrival {
    Arrival {
        domain: "example.test".into(),
        mailbox: "hello".into(),
        to: "hello@example.test".into(),
        from: "sender@example-b.test".into(),
        at_ms: 1_796_292_000_000,
    }
}

/// A host that answers every effect from `RAW`, saving and loading the machine between
/// steps when `resume` is set.
fn drive(resume: bool) -> pigeon_email_receive::Receipt {
    let raw = RAW.as_bytes();
    let start =
        json!({"space": "home-a", "arrival": arrival(), "size": raw.len(), "chunk_bytes": 128});
    let mut m = Large::load(start).expect("start");
    let env = Env::test();
    let mut outcome = None;
    for _ in 0..100 {
        if resume {
            m = Large::load(m.save()).expect("resumes");
        }
        match m.step(&env, outcome.take()) {
            Step::Done(r) => return r,
            Step::Wait => panic!("waits"),
            Step::Do(effects) => {
                outcome = Some(match &effects[0] {
                    Effect::Common(_) => Outcome::Reply(Reply::Done),
                    Effect::Ask(Ask::Stage { chunk_bytes, .. }) => {
                        Outcome::Answer(Answer::Staged {
                            content: pigeon_email::ContentRef::of(raw),
                            chunks: (raw.len() as u64).div_ceil(*chunk_bytes),
                        })
                    }
                    Effect::Ask(Ask::Head { .. }) => Outcome::Answer(Answer::Head { head: None }),
                    Effect::Ask(Ask::Read { offset, length, .. }) => {
                        Outcome::Answer(Answer::Bytes {
                            text: None,
                            base64: Some(base64_of(
                                &raw[*offset as usize..(*offset + *length) as usize],
                            )),
                        })
                    }
                    Effect::Ask(Ask::Extract {
                        start,
                        end,
                        encoding,
                        ..
                    }) => {
                        let mut d = pigeon_email::stream::Decode::default();
                        let out = d.update(*encoding, &raw[*start as usize..*end as usize], true);
                        Outcome::Answer(Answer::Extracted {
                            content: pigeon_email::ContentRef::of(&out),
                            held: false,
                            malformed: false,
                        })
                    }
                    Effect::Ask(_) => Outcome::Reply(Reply::Done),
                });
            }
        }
    }
    panic!("never ends")
}

fn base64_of(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}

#[test]
fn the_large_path_keeps_what_reading_whole_keeps() {
    let (plan, _) = store(&arrival(), RAW.as_bytes(), &Held::new()).expect("stored");
    for resume in [false, true] {
        let receipt = drive(resume);
        let record = receipt.record.expect("a record");
        assert_eq!(record.item_id, plan.record.item_id);
        assert_eq!(record.fingerprint, plan.record.fingerprint);
        assert_eq!(record.message_id_key, plan.record.message_id_key);
        assert_eq!(record.attachments, plan.record.attachments);
        assert!(record.parsed);
    }
}

#[test]
fn the_options_read_with_their_defaults() {
    let s = Settings::from_options(&json!({"addresses": ["Hello"]})).expect("settings");
    assert_eq!(s.addresses, ["hello"]);
    assert!(s.catch_all);
    assert_eq!(s.forward_scope, Scope::Listed);
    assert_eq!(s.forward_to, None);
    assert_eq!(Settings::from_options(&s.to_options()).expect("again"), s);
    let fly = json!({"addresses": ["hello"], "catch_all": true, "forward_to": "user@example-b.test", "forward_scope": "listed"});
    let s = Settings::from_options(&fly).expect("a pigeon-fly-shaped record");
    assert_eq!(s.destinations(), ["user@example-b.test"]);
    assert!(s.problems(Some("example.test")).is_empty());
    let errs = pigeon_kit::options::resolve(&pigeon_email_receive::declaration().options, &fly);
    assert!(errs.is_ok(), "the catalogue resolves the options");
}

#[test]
fn a_reparse_writes_only_what_is_derived() {
    let raw = RAW.as_bytes();
    let id = pigeon_email::ContentRef::of(raw).sha256;
    let source = pigeon_email::Source::EmailRouting {
        envelope_from: String::new(),
        envelope_to: "hello@example.test".into(),
    };
    let (plan, blobs) = reparse(&id, raw, source.clone(), &Held::new())
        .expect("reads")
        .expect("parses");
    assert!(plan.lines.is_empty());
    assert!(plan.duplicate);
    let whats: Vec<_> = plan.puts.iter().map(|p| p.what).collect();
    use pigeon_email_receive::store::What;
    assert_eq!(whats, [What::Attachment, What::Text, What::Message]);
    assert_eq!(blobs.len(), 3);
    assert!(reparse(&id, b"no headers", source.clone(), &Held::new()).is_err());
    let bad = pigeon_email::ContentRef::of(b"no headers").sha256;
    assert!(
        reparse(&bad, b"no headers", source, &Held::new())
            .expect("reads")
            .is_none()
    );
}

#[test]
fn a_refused_forward_is_recorded_without_the_address() {
    let (plan, _) = store(&arrival(), RAW.as_bytes(), &Held::new()).expect("stored");
    let d = delivery(
        &plan.record,
        Some("user@example-b.test"),
        false,
        Some("Error: destination address user@example-b.test not verified"),
    );
    assert_eq!(
        d.error.as_deref(),
        Some("Email Routing refused the forward: destination address [address] not verified")
    );
    assert_eq!(
        serde_json::to_value(d.outcome).expect("json"),
        "forward_failed"
    );
    assert_eq!(
        forward_error("", "user@example-b.test"),
        "Email Routing refused the forward"
    );
}
