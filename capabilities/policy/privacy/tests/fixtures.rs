//! The tool fixtures, and the generic patterns. The patterns' inputs are built at run time from
//! pieces, so no line of this repository holds one (the public mirror scans added lines).
#![allow(clippy::unwrap_used)]

use pigeon_policy_privacy::lists::{self, Action, Ask, Proposal};
use pigeon_policy_privacy::{
    Kind, List, Privacy, Rules, Sources, problems, scan_line, scan_message, sources,
};
use serde_json::json;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Privacy, "fixtures/tools");
}

fn kinds(line: &str) -> Vec<Kind> {
    scan_line(line, &Rules::default())
}

#[test]
fn hex_ids_that_are_not_placeholders() {
    let id = ["0123456789abcdef", "fedcba9876543210"].concat();
    assert_eq!(kinds(&format!("account {id}")), [Kind::HexId]);
    let zeros = format!("{}{}", "0".repeat(31), "1");
    assert!(kinds(&zeros).is_empty());
    let run = "ab".repeat(16);
    assert!(kinds(&run).is_empty(), "a repeated run is a placeholder");
}

#[test]
fn addresses_that_are_not_placeholders() {
    let at = "@";
    let real = format!("someone{at}mail.zz");
    assert_eq!(kinds(&real), [Kind::Email]);
    for ok in [
        format!("user{at}example.test"),
        format!("x{at}host.invalid"),
        format!("noreply{at}anthropic.com"),
        format!("1+b{at}users.noreply.github.com"),
    ] {
        assert!(kinds(&ok).is_empty(), "{ok}");
    }
}

#[test]
fn personal_paths_and_session_ids() {
    let home = format!("/{}/{}/notes", "home", "person-b");
    assert_eq!(kinds(&home), [Kind::PersonalPath]);
    assert!(kinds(&format!("/{}/{}/x", "home", "runner")).is_empty());
    let export = format!("{}{}/", "takeout-", "person-b");
    assert_eq!(kinds(&export), [Kind::PersonalPath]);
    assert!(kinds("example/takeout-2025-12-29/").is_empty());
    let session = format!("{}{}", "session_", "A1".repeat(12));
    assert_eq!(kinds(&format!("see {session}")), [Kind::SessionId]);
    assert!(kinds(&format!("Claude-Session: https://claude.ai/code/{session}")).is_empty());
}

#[test]
fn authorship_trailers_are_exempt() {
    let at = "@";
    let who = format!("Person B <b{at}mail.zz>");
    let message =
        format!("Subject\n\nCo-Authored-By: {who}\nreach b{at}mail.zz\nother q{at}mail.zz\n");
    let found = scan_message(
        "c1",
        &message,
        std::slice::from_ref(&who),
        &Rules::default(),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].line, 5);
    assert_eq!(found[0].kind, Kind::Email);
}

#[test]
fn findings_are_problems_that_never_hold_the_text() {
    let rules = Rules::new(["tenant-a"]);
    let found = pigeon_policy_privacy::scan_text("a.md", "x\nhello tenant-a\n", &rules);
    let p = problems(&found);
    assert_eq!(p.codes(), ["policy.privacy.finding"]);
    let one = p.iter().next().unwrap();
    assert!(!one.message.contains("tenant-a") || one.message.contains("placeholder"));
    assert_eq!(one.data["kind"], "deny-list");
    assert!(!serde_json::to_string(&one.data).unwrap().contains("hello"));
}

#[test]
fn records_give_terms_by_kind() {
    let id = ["0123456789abcdef", "fedcba9876543210"].concat();
    let record = json!({
        "id": "tenant-a/site",
        "worker": "tenant-a-site",
        "account_id": id,
        "zones": ["tenant-a.test"],
        "connections": [{"name": "bucket-q", "kind": "s3"}],
        "note": "free text is not a term",
    });
    let s = sources::sources_from(&[record], &["Person Bravo".into()], &[]);
    assert!(s.fixed.contains(&"tenant-a/site".to_owned()));
    assert!(s.fixed.contains(&id));
    assert!(s.fixed.contains(&"Person Bravo".to_owned()));
    assert!(s.named.contains(&"tenant-a.test".to_owned()));
    assert!(s.named.contains(&"bucket-q".to_owned()));
    assert!(s.words.contains(&"tenant-a-site".to_owned()));
    assert!(s.words.contains(&"Bravo".to_owned()));
    assert!(!s.words.contains(&"free text is not a term".to_owned()));
    assert_eq!(
        sources::parse_list(&json!("[\"a\",\"b\"]")),
        ["a".to_owned(), "b".to_owned()]
    );
}

#[test]
fn an_approved_change_is_checked_again_when_it_runs() {
    let none = Sources::default();
    let Proposal::Subject { subject, .. } = lists::propose(
        "home-a",
        List::Exempt,
        &Ask {
            term: Some("incumbent".into()),
            ..Ask::default()
        },
        &[],
        &none,
    )
    .unwrap() else {
        panic!("a subject")
    };
    let change: lists::Change = subject.change_as().unwrap();
    assert_eq!(change.action, Action::Add);
    assert_eq!(lists::apply(&change, &[], &none).unwrap(), ["incumbent"]);
    // Since it was proposed, a record came to name it whole: refused now.
    let now = Sources {
        named: vec!["incumbent".into()],
        ..Sources::default()
    };
    assert_eq!(
        lists::apply(&change, &[], &now).unwrap_err().codes(),
        ["policy.privacy.whole_identifier"]
    );
    let mut swapped = change.clone();
    swapped.term = Some("other".into());
    assert_eq!(
        lists::apply(&swapped, &[], &none).unwrap_err().codes(),
        ["policy.privacy.term_changed"]
    );
    // The basis is the list's digest: a list changed since is stale.
    let stale = subject.stale(&[lists::observed(List::Exempt, &["x".into()])]);
    assert_eq!(stale.codes(), ["approval.stale"]);
    assert!(
        subject
            .stale(&[lists::observed(List::Exempt, &[])])
            .is_empty()
    );
}

#[test]
fn the_list_writes_keep_the_term_sensitive_and_undelegable() {
    let d = pigeon_policy_privacy::declaration();
    for w in ["exempt_set", "terms_set"] {
        let w = d.find_write(w).unwrap();
        assert_eq!(w.sensitive, ["term"]);
        assert!(w.delegable.is_empty());
    }
}

#[test]
fn a_packs_new_commits_are_scanned_for_what_they_add() {
    use pigeon_git::object::{self, Object};
    let who = "Person B <user@example.test>";
    let old = Object::blob(b"tenant-a was here\n");
    let t1 = Object::tree(&[("a.txt".into(), old.id())]).unwrap();
    let c1 = Object::commit(&t1.id(), &[], who, who, 0, "base").unwrap();
    // The old line moves down (not a finding); a new line names the space.
    let new = Object::blob(b"intro\ntenant-a was here\nand tenant-a again\n");
    let t2 = Object::tree(&[("a.txt".into(), new.id())]).unwrap();
    let c2 = Object::commit(&t2.id(), &[c1.id()], who, who, 1, "Mention tenant-a").unwrap();
    let all = [old, t1, c1.clone(), new, t2, c2.clone()];
    let objects = pigeon_git::pack::objects(&object::pack(&all)).unwrap();
    let rules = Rules::new(["tenant-a"]);
    let commits = pigeon_policy_privacy::scan::new_commits(&objects, &c2.id(), &[c1.id()]);
    assert_eq!(commits, [c2.id()]);
    let report =
        pigeon_policy_privacy::scan_commits(&objects, &commits, Some(&c1.id()), &c2.id(), &rules)
            .unwrap();
    let at: Vec<(String, usize)> = report
        .findings
        .iter()
        .map(|f| (f.file.clone(), f.line))
        .collect();
    assert_eq!(
        at,
        [
            ("a.txt".to_owned(), 3),
            (format!("commit {} message", c2.id()), 1)
        ]
    );
    assert_eq!(pigeon_policy_privacy::refusal(&report).len(), 2);
}
