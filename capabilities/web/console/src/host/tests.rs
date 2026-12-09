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
        space: "home-a",
        name: "home-a.example.test",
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
    assert!(body.contains(
        "<article class=\"card proposal approved\" data-space=\"home-a\" data-state=\"closed\">"
    ));
    assert!(body.contains("add the &lt;bucket&gt; space-mail"));
    assert!(body.contains("Run 1970-01-01T00:00:00Z: Applied &mdash; a &lt;reason&gt;"));
    assert!(body.contains("&lt;laptop&gt;") && body.contains("<code>host propose</code>"));
    assert!(body.contains("no MINT_KEY yet") && body.contains("3 message(s)"));
    assert!(!body.contains("<script>") && !body.contains("style="));
    assert!(!body.contains("Trusted spaces"));
    assert_eq!(js().headers()[0].1, "text/javascript; charset=utf-8");
    assert!(css().body().starts_with(pigeon_web::look::LOOK_CSS));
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
            proposers: None,
            approver: true,
            errors: vec![],
        },
        PeerRead {
            space: "home-c".into(),
            platform: "platform-c.example.test".into(),
            proposals: None,
            account: None,
            proposers: None,
            approver: false,
            errors: vec!["no <answer>".into()],
        },
    ];
    let body = page(&View {
        space: "home-a",
        name: "home-a.example.test",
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
        space: "home-a",
        name: "home-a.example.test",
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
        space: "home-a",
        name: "home-a.example.test",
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

#[test]
fn the_page_wears_the_platforms_look_and_approves_in_place() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let open = ProposalView {
        id: "p1",
        status: "waiting",
        created_ms: 0,
        by: "owner",
        expires_ms: 1,
        digest: "v1:4be0d9c2aa00e83f19c7",
        lines: &lines,
        kinds: &kinds,
        approval: None,
        outcome: None,
        open: true,
    };
    let view = View {
        space: "home-a",
        name: "home-a.example.test",
        mint_key: true,
        account_read_ms: None,
        mail: 0,
        proposals: vec![open],
        passkeys: &[],
        tokens: vec![],
        proposers: &[],
        propose_command: "host propose",
        peers: &[],
    };
    let body = page(&view).body();
    // The top bar: the wordmark accented from its first dot, the signed-in dot, the switcher
    // on All spaces with this space in it, and Sign out.
    assert!(body.contains("<span class=\"wm\">home-a<em>.example.test</em></span>"));
    assert!(body.contains("aria-label=\"Signed in with passkey\""));
    assert!(
        body.contains("<span class=\"sw-name\">All spaces</span><span class=\"sw-n\">1</span>")
    );
    assert!(body.contains("data-space=\"home-a\" aria-pressed=\"false\""));
    assert!(body.contains("id=\"signout\""));
    // One card waiting, its three last rows: the answers, the passkey's ask, and what came of it.
    assert!(body.contains("<h1 id=\"waiting\">Waiting for you</h1>"));
    assert!(body.contains("data-state=\"waiting\""));
    for row in ["when-waiting", "when-signing", "when-done"] {
        assert!(body.contains(&format!("class=\"foot {row}\"")), "{row}");
    }
    assert!(body.contains(
        "<code class=\"digest\" title=\"v1:4be0d9c2aa00e83f19c7\">v1:4be0\u{2026}19c7</code>"
    ));
    assert!(body.contains("You sign <code>v1:4be0d9c2aa00e83f19c7</code>"));
    assert!(!body.contains("style=") && !body.contains("<script>"));
    assert!(!body.contains("Decided"));
    // The script moves a card through those states, and the style sheet shows each.
    assert!(
        SCRIPT.contains("state(el, \"signing\")") && SCRIPT.contains("dataset.state = \"done\"")
    );
    assert!(STYLE.contains("[data-state=\"signing\"] .when-signing"));
    assert!(!STYLE.contains("url(") && !STYLE.contains("@import"));
    // Nothing waiting: said so.
    let none = page(&View {
        proposals: vec![],
        ..view
    })
    .body();
    assert!(none.contains("Nothing waits for you."));
}

#[test]
fn unchanged_lines_fold_into_one() {
    let lines: Vec<String> = [
        "bucket a is as it should be",
        "publish site main",
        "bucket b is as it should be",
    ]
    .map(String::from)
    .into();
    let kinds: Vec<String> = ["unchanged", "change", "unchanged"]
        .map(String::from)
        .into();
    let h = super::lines_list(&lines, &kinds);
    assert_eq!(h.matches("<span class=\"kind\">").count(), 2, "{h}");
    assert!(
        h.find("publish site main").unwrap() < h.find("2 resources").unwrap(),
        "{h}"
    );
    assert!(
        h.contains("<details class=\"text\"><summary>2 resources</summary>"),
        "{h}"
    );
    assert!(h.contains("<li>bucket a is as it should be</li><li>bucket b is as it should be</li>"));
    let one = super::lines_list(&lines[..1], &kinds[..1]);
    assert!(one.contains("1 resource</summary>"), "{one}");
    assert!(!super::lines_list(&lines[1..2], &kinds[1..2]).contains("unchanged"));
}

#[test]
fn a_trusted_space_s_proposer_keys_are_added_and_revoked_with_a_passkey() {
    use super::federation::{
        PeerRead, REMOTE_PROPOSER_BEGIN, REMOTE_PROPOSER_FINISH, SharedProposer,
    };
    let mut peer = PeerRead {
        space: "home-b".into(),
        platform: "platform-b.example.test".into(),
        proposals: None,
        account: None,
        proposers: None,
        approver: true,
        errors: vec![],
    };
    let view = |peers: &[PeerRead]| {
        page(&View {
            space: "home-a",
            name: "home-a.example.test",
            mint_key: true,
            account_read_ms: None,
            mail: 0,
            proposals: vec![],
            passkeys: &[],
            tokens: vec![],
            proposers: &[],
            propose_command: "host propose",
            peers,
        })
        .body()
    };
    // Not shared: no list, but a request can still be pasted.
    let body = view(std::slice::from_ref(&peer));
    assert!(body.contains(
        "data-proposer-add data-platform=\"platform-b.example.test\" data-space=\"home-b\""
    ));
    assert!(body.contains("class=\"proposer-request\""));
    assert!(!body.contains("data-proposer-revoke"));
    peer.proposers = Some(vec![
        SharedProposer {
            id: "3f1c0e6b2a9d".into(),
            label: "<laptop>".into(),
            created_ms: 0,
            expires_ms: 0,
            revoked: false,
        },
        SharedProposer {
            id: "00aa11bb22cc".into(),
            label: "ci".into(),
            created_ms: 0,
            expires_ms: 0,
            revoked: true,
        },
    ]);
    let body = view(std::slice::from_ref(&peer));
    assert!(body.contains("<code>3f1c0e6b2a9d</code> &lt;laptop&gt;"));
    assert!(body.contains(
        "data-proposer-revoke data-platform=\"platform-b.example.test\" data-space=\"home-b\" \
         data-id=\"3f1c0e6b2a9d\""
    ));
    assert!(
        !body.contains("data-id=\"00aa11bb22cc\""),
        "revoked already"
    );
    assert!(!body.contains("<script>") && !body.contains("style=\""));
    assert!(SCRIPT.contains(REMOTE_PROPOSER_BEGIN) && SCRIPT.contains(REMOTE_PROPOSER_FINISH));
    assert!(SCRIPT.contains("[data-proposer-add]") && SCRIPT.contains("[data-proposer-revoke]"));
}
