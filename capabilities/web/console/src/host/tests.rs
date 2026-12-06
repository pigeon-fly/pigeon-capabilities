#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

fn lines() -> Vec<String> {
    vec!["add the <bucket> space-mail".into()]
}

#[test]
fn every_reply_carries_the_consoles_headers() {
    let r = Reply::Redirect {
        location: PAGE.into(),
    };
    let h = r.headers();
    assert_eq!(r.status(), 303);
    assert!(h.contains(&("content-security-policy".into(), CSP.into())));
    assert!(h.contains(&("cache-control".into(), "no-store".into())));
    assert!(h.contains(&("location".into(), PAGE.into())));
    let j = Reply::Json {
        status: 200,
        body: json!({"ok": true}),
        set_cookie: Some(session_cookie("s1")),
    };
    assert_eq!(
        j.set_cookie(),
        Some("__Host-pigeon-gate=s1; Path=/; Max-Age=43200; HttpOnly; Secure; SameSite=Strict")
    );
    assert_eq!(
        Reply::error(403, "no").body(),
        r#"{"error":"no","ok":false}"#
    );
    assert_eq!(Reply::parse::<State>(b"{").unwrap_err().status(), 400);
    assert_eq!(
        serde_json::to_string(&State::default()).unwrap(),
        STATE_EMPTY
    );
}

#[test]
fn keys_are_read_from_their_headers_and_never_logged() {
    assert_eq!(bearer(Some("Bearer  k1 ")), Some("k1"));
    assert_eq!(bearer(Some("Basic k1")), None);
    assert_eq!(bearer(Some("Bearer ")), None);
    let hint = proposer_hint(Some("Bearer k1")).unwrap();
    assert_eq!(hint.len(), 12);
    assert!(hash("k1").starts_with(&hint));
    let req = Req {
        method: "GET",
        path: "/console/?a=1",
        cookie: None,
        authorization: None,
        origin: None,
        body: b"",
    };
    assert_eq!(req.bare(), PAGE);
    assert!(!Who::Nobody.is_owner());
    assert_eq!(at::stage("ab"), "_pigeon/stage/ab");
}

#[test]
fn the_page_escapes_every_value_and_offers_only_what_waits() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let open = ProposalView {
        id: "p<1>",
        status: "waiting",
        created_ms: 0,
        by: "owner",
        expires_ms: 1,
        digest: "v1:00",
        lines: &lines,
        kinds: &kinds,
        approval: None,
        outcome: None,
        open: true,
    };
    let done = ProposalView {
        id: "p2",
        status: "approved, queued",
        open: false,
        approval: Some((0, "key-one")),
        outcome: Some((0, "Applied".into(), Some("a <reason>"))),
        ..open.clone()
    };
    let proposers = vec![(
        "k1".to_owned(),
        Proposer {
            label: "<laptop>".into(),
            created_ms: 0,
            expires_ms: 0,
            revoked: false,
        },
    )];
    let body = page(&View {
        mint_key: false,
        account_read_ms: None,
        mail: 3,
        proposals: vec![open, done],
        passkeys: &[],
        tokens: vec![],
        proposers: &proposers,
        propose_command: "host propose",
        peers: &[],
    })
    .body();
    assert!(body.contains("data-approve=\"p&lt;1&gt;\""));
    assert!(!body.contains("data-approve=\"p2\""));
    assert!(body.contains("<article class=\"proposal approved\">"));
    assert!(body.contains("add the &lt;bucket&gt; space-mail"));
    assert!(body.contains("Run 1970-01-01T00:00:00Z: Applied &mdash; a &lt;reason&gt;"));
    assert!(body.contains("&lt;laptop&gt;") && body.contains("<code>host propose</code>"));
    assert!(body.contains("no MINT_KEY yet") && body.contains("3 message(s)"));
    assert!(!body.contains("<script>") && !body.contains("style="));
    assert!(!body.contains("Trusted spaces"));
    assert_eq!(js().headers()[0].1, "text/javascript; charset=utf-8");
    assert!(css().body().starts_with("body{"));
}

#[test]
fn a_trusted_space_s_proposals_are_shown_read_only() {
    use super::federation::{PeerRead, SharedOutcome, SharedProposal};
    let peers = vec![
        PeerRead {
            space: "home-b".into(),
            platform: "platform-b.example.test".into(),
            proposals: Some(vec![SharedProposal {
                id: "p<1>".into(),
                status: "applied".into(),
                created_ms: 0,
                expires_ms: 0,
                digest: "d1".into(),
                lines: vec!["add the <bucket> b".into()],
                kinds: vec!["add".into()],
                notes: vec![],
                approved_ms: Some(0),
                outcome: Some(SharedOutcome {
                    status: "Applied".into(),
                    reason: None,
                    at_ms: 0,
                }),
            }]),
            account: Some(serde_json::json!({"read_at_ms": 0})),
            approver: true,
            errors: vec![],
        },
        PeerRead {
            space: "home-c".into(),
            platform: "platform-c.example.test".into(),
            proposals: None,
            account: None,
            approver: false,
            errors: vec!["no <answer>".into()],
        },
    ];
    let body = page(&View {
        mint_key: true,
        account_read_ms: None,
        mail: 0,
        proposals: vec![],
        passkeys: &[],
        tokens: vec![],
        proposers: &[],
        propose_command: "host propose",
        peers: &peers,
    })
    .body();
    assert!(body.contains("<h2>Trusted spaces</h2>"));
    assert!(body.contains("<code>home-b</code> on platform-b.example.test"));
    assert!(body.contains("Proposal <code>p&lt;1&gt;</code>"));
    assert!(body.contains("add the &lt;bucket&gt; b"));
    assert!(body.contains("Its account read 1970-01-01T00:00:00Z."));
    assert!(body.contains("no &lt;answer&gt;"));
    // Applied already: no button here, and never the local one.
    assert!(!body.contains("data-approve=\"p&lt;1&gt;\""));
    assert!(!body.contains("data-remote-approve"));
    // A waiting one, where this space approves: approved here, sent there.
    let mut waiting = peers.clone();
    if let Some(ps) = waiting[0].proposals.as_mut() {
        ps[0].status = "waiting".into();
    }
    let body = page(&View {
        mint_key: true,
        account_read_ms: None,
        mail: 0,
        proposals: vec![],
        passkeys: &[],
        tokens: vec![],
        proposers: &[],
        propose_command: "host propose",
        peers: &waiting,
    })
    .body();
    assert!(body.contains(
        "data-remote-approve data-platform=\"platform-b.example.test\" data-space=\"home-b\" \
         data-id=\"p&lt;1&gt;\" data-digest=\"d1\""
    ));
    waiting[0].approver = false;
    let body = page(&View {
        mint_key: true,
        account_read_ms: None,
        mail: 0,
        proposals: vec![],
        passkeys: &[],
        tokens: vec![],
        proposers: &[],
        propose_command: "host propose",
        peers: &waiting,
    })
    .body();
    assert!(!body.contains("data-remote-approve"));
}
