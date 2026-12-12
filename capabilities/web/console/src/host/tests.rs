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

fn view<'a>(
    waiting: Vec<ProposalView<'a>>,
    decided: Vec<ProposalView<'a>>,
    total: usize,
) -> View<'a> {
    View {
        space: "home-a",
        name: "home-a.example.test",
        waiting,
        decided: Paged {
            items: decided,
            page: 0,
            total,
            size: DECIDED_PAGE,
        },
        peers: false,
        imports: false,
        copies: false,
    }
}

fn body_of(r: &Reply) -> (String, Value) {
    match r {
        Reply::Json { body, .. } => (body["html"].as_str().unwrap_or("").to_owned(), body.clone()),
        other => (other.body(), Value::Null),
    }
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
        held: None,
    };
    let done = ProposalView {
        id: "p2",
        status: "approved, queued",
        open: false,
        approval: Some((0, "key-one")),
        outcome: Some((0, "Applied".into(), Some("a <reason>"))),
        ..open.clone()
    };
    let body = page(&view(vec![open], vec![done], 1)).body();
    assert!(body.contains("data-approve=\"p&lt;1&gt;\""));
    assert!(!body.contains("data-approve=\"p2\""));
    assert!(body.contains(
        "<article class=\"card proposal approved\" data-space=\"home-a\" data-state=\"closed\">"
    ));
    assert!(body.contains("add the &lt;bucket&gt; space-mail"));
    assert!(body.contains("Run 1970-01-01T00:00:00Z: Applied &mdash; a &lt;reason&gt;"));
    assert!(!body.contains("<script>") && !body.contains("style="));
    // Settings are not on the first load: one page of sections in their order, each a card
    // naming it until Settings is opened and it is read.
    assert!(!body.contains("MINT_KEY") && !body.contains("<dl>"));
    let order: Vec<usize> = ["space", "passkeys", "proposers", "tokens"]
        .iter()
        .map(|id| {
            body.find(&format!(
                "<div class=\"panel\" id=\"{id}\" data-panel=\"{id}\">"
            ))
            .expect(id)
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    assert!(body.contains(
        "<section class=\"card\"><h2>Proposer keys</h2><p class=\"meta\">Reading&hellip;</p>"
    ));
    assert!(!body.contains("data-panel=\"peers\"") && !body.contains("peers-status"));
    assert!(!body.contains("Read when you open them") && !body.contains("data-tab="));
    assert_eq!(js().headers()[0].1, "text/javascript; charset=utf-8");
    assert!(css().body().starts_with(pigeon_web::look::LOOK_CSS));
    // The column is a site's, in px (the console's type is 13px, so not in rem).
    assert!(css().body().contains(":root{--page:1076px}"));

    // Settings' sections, each escaped.
    let proposers = vec![(
        "k1".to_owned(),
        Proposer {
            label: "<laptop>".into(),
            created_ms: 0,
            expires_ms: 0,
            revoked: false,
        },
    )];
    let h = proposers_section(&proposers, "host propose");
    assert!(h.contains("&lt;laptop&gt;") && h.contains("<code>host propose</code>"));
    assert!(h.contains("data-revoke-proposer=\"k1\"") && h.contains("id=\"new-proposer\""));
    let space = SpaceView {
        space: "home-<a>",
        mint_key: false,
        account_read_ms: None,
        mail: (3, false),
        runtime: "0.4.1",
        console: "on",
        site: Some("0.2.4"),
    };
    let h = space_section(&space);
    assert!(h.contains("<code>home-&lt;a&gt;</code>") && h.contains("no MINT_KEY yet"));
    assert!(h.contains("3 messages <span class=\"meta\">counted, not listed</span>"));
    assert!(
        h.contains("runtime <code>0.4.1</code>") && h.contains("site template <code>0.2.4</code>")
    );
    assert!(h.contains("<dt>Account read</dt><dd>never"));
    let more = space_section(&SpaceView {
        mail: (1000, true),
        ..space
    });
    assert!(more.contains("1000+ messages"));
}

#[test]
fn decided_is_paged_and_older_pages_are_read_when_opened() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let ids: Vec<String> = (0..5).map(|i| format!("p{i}")).collect();
    let cards: Vec<ProposalView<'_>> = ids
        .iter()
        .map(|id| ProposalView {
            id,
            status: "applied",
            created_ms: 0,
            by: "owner",
            expires_ms: 1,
            digest: "v1:00",
            lines: &lines,
            kinds: &kinds,
            approval: None,
            outcome: None,
            open: false,
            held: None,
        })
        .collect();
    let body = page(&view(vec![], cards.clone(), 12)).body();
    assert!(body.contains("data-page=\"0\" data-pages=\"3\""));
    assert!(body.contains("<span class=\"meta range\">1\u{2013}5 of 12 decided</span>"));
    assert!(body.contains(
        "<span class=\"meta where\">Page 1 of 3 &middot; older pages load when you open them</span>"
    ));
    assert!(body.contains("data-decided=\"0\" disabled>&larr; Newer"));
    assert!(body.contains("data-decided=\"1\">Older &rarr;"));
    assert_eq!(body.matches("data-state=\"closed\"").count(), 5);
    assert!(body.contains("Nothing waits for you."));

    // The last page, as the script reads it.
    let last = Paged {
        items: cards[..2].to_vec(),
        page: 2,
        total: 12,
        size: DECIDED_PAGE,
    };
    let (html, j) = body_of(&decided_view("home-a", &last));
    assert_eq!(html.matches("<article").count(), 2);
    assert_eq!(
        (j["page"].as_u64(), j["pages"].as_u64()),
        (Some(2), Some(3))
    );
    assert_eq!(j["range"], "11\u{2013}12 of 12 decided");

    // One page: no pager to show. None decided: no section.
    let one = page(&view(vec![], cards[..1].to_vec(), 1)).body();
    assert!(one.contains("<nav class=\"pager\" aria-label=\"Decided pages\" hidden>"));
    let none = page(&view(vec![], vec![], 0)).body();
    assert!(!none.contains("Decided"));

    // `?page=N` counts from 1; anything else is the first.
    assert_eq!(page_number("/_pigeon/console/view/decided?page=3"), 2);
    assert_eq!(page_number("/_pigeon/console/view/decided?x=1&page=1"), 0);
    assert_eq!(page_number("/_pigeon/console/view/decided?page=x"), 0);
    assert_eq!(page_number(DECIDED), 0);
}

#[test]
fn settings_sections_carry_what_the_page_did() {
    let key = |id: &str| Stored {
        credential: serde_json::from_value(json!({
            "id": id, "point": "AA", "sign_count": 0, "person": "owner",
            "rp_id": "home-a.example.test"
        }))
        .expect("a credential"),
        added_ms: 0,
        how: "enrolment".into(),
    };
    let two = vec![key("cred-a"), key("cred-<b>")];
    let h = passkeys_section(&two, "cred-a");
    assert!(h.contains("id=\"add-passkey\""));
    assert!(h.contains("data-passkey-remove=\"cred-&lt;b&gt;\""));
    assert!(
        !h.contains("data-passkey-remove=\"cred-a\""),
        "the one signed in with"
    );
    // The last passkey is never offered for removal.
    assert!(!passkeys_section(&two[1..], "cred-a").contains("data-passkey-remove"));

    let ids: Vec<String> = (0..10).map(|i| format!("tok-{i}")).collect();
    let tokens = Paged {
        items: ids
            .iter()
            .map(|id| TokenView {
                id,
                purpose: "write",
                proposal: None,
                minted_ms: 0,
                expires_on: None,
                revoked: true,
            })
            .collect(),
        page: 1,
        total: 25,
        size: TOKENS_PAGE,
    };
    let h = tokens_section(&tokens);
    assert_eq!(h.matches("<tr><td><code>tok-").count(), 10);
    assert!(h.contains("data-tokens=\"0\">&larr; Newer") && h.contains("data-tokens=\"2\">Older"));
    assert!(h.contains("Page 2 of 3"));
    let empty: Paged<TokenView<'_>> = Paged {
        items: vec![],
        page: 0,
        total: 0,
        size: TOKENS_PAGE,
    };
    assert!(tokens_section(&empty).contains("No token minted yet."));

    // Every path the script reads or posts to is one the console answers.
    for path in [
        PEERS,
        DECIDED,
        VIEW,
        PASSKEY_REMOVE_BEGIN,
        PASSKEY_REMOVE_FINISH,
        federation::REMOTE_BEGIN,
        federation::REMOTE_FINISH,
        federation::REMOTE_REJECT,
    ] {
        assert!(SCRIPT.contains(path), "{path}");
    }
    let body = page(&view(vec![], vec![], 0)).body();
    for p in [
        SETTINGS_SPACE,
        SETTINGS_PASSKEYS,
        SETTINGS_TOKENS,
        SETTINGS_PROPOSERS,
    ] {
        let tab = p.strip_prefix(VIEW).unwrap();
        assert!(body.contains(&format!("data-panel=\"{tab}\"")), "{tab}");
    }
    // Reads are same-origin `fetch`es, which the content policy allows.
    assert!(CSP.contains("connect-src 'self'") && SCRIPT.contains("fetch(path"));
}

#[test]
fn a_trusted_space_s_proposals_are_read_after_the_page() {
    use super::federation::{PeerRead, SharedOutcome, SharedProposal};
    let peers = vec![
        PeerRead {
            space: "home-b".into(),
            platform: "platform-b.example.test".into(),
            proposals: Some(vec![SharedProposal {
                id: "p<1>".into(),
                by: Some("claude <a> (dea7f4ebe1e6)".into()),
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
                write: None,
            }]),
            account: Some(serde_json::json!({"read_at_ms": 0})),
            proposers: None,
            secrets: None,
            imports: None,
            approver: true,
            errors: vec![],
            tools: vec!["proposals".into(), "account".into()],
        },
        PeerRead {
            space: "home-c".into(),
            platform: "platform-c.example.test".into(),
            proposals: None,
            account: None,
            proposers: None,
            secrets: None,
            imports: None,
            approver: false,
            errors: vec!["no <answer>".into()],
            tools: vec![],
        },
    ];
    // The first load only says they are being read.
    let mut first = view(vec![], vec![], 0);
    first.peers = true;
    let body = page(&first).body();
    assert!(
        body.contains("<body data-peers=\"true\" data-imports=\"false\">")
            && body.contains("id=\"peers-status\"")
    );
    // Trusted spaces come last in Settings.
    let tokens = body.find("data-panel=\"tokens\"").unwrap();
    assert!(
        body.find("data-panel=\"peers\"")
            .is_some_and(|p| p > tokens)
    );
    assert!(!body.contains("home-b"));

    let (html, j) = body_of(&peers_view(&peers, false));
    assert!(html.contains("<h2>Trusted spaces</h2>"));
    assert!(html.contains("<code>home-b</code> on platform-b.example.test"));
    assert!(
        html.contains(
            "Shares <code>web.console.proposals</code>, <code>web.console.account</code>"
        )
    );
    assert!(html.contains("Proposal <code>p&lt;1&gt;</code>"));
    // Who proposed it, as the space says: an agent's key by its label (plan.md I3).
    assert!(
        html.contains("by claude &lt;a&gt; (dea7f4ebe1e6), waits until"),
        "{html}"
    );
    assert!(html.contains("add the &lt;bucket&gt; b"));
    assert!(html.contains("Its account read 1970-01-01T00:00:00Z."));
    assert!(html.contains("no &lt;answer&gt;"));
    assert_eq!(j["count"], 2);
    assert_eq!(
        j["spaces"],
        json!([
            {"space": "home-b", "platform": "platform-b.example.test", "waiting": 0},
            {"space": "home-c", "platform": "platform-c.example.test", "waiting": 0}
        ])
    );
    // Applied already: no button here, and never the local one.
    assert_eq!(j["waiting"], "");
    assert!(
        !j.to_string().contains("data-approve=") && !j.to_string().contains("data-remote-approve")
    );
    // A waiting one, where this space approves: approved here, sent there.
    let mut waiting = peers.clone();
    if let Some(ps) = waiting[0].proposals.as_mut() {
        ps[0].status = "waiting".into();
    }
    let (_, j) = body_of(&peers_view(&waiting, false));
    assert!(j["waiting"].as_str().unwrap().contains(
        "data-remote-approve data-platform=\"platform-b.example.test\" data-space=\"home-b\" \
         data-id=\"p&lt;1&gt;\" data-digest=\"d1\" data-kind=\"plan\""
    ));
    assert_eq!(j["spaces"][0]["waiting"], 1);
    // A capability write is approved as one, and says which.
    let mut write = waiting.clone();
    if let Some(ps) = write[0].proposals.as_mut() {
        ps[0].write = Some("buckets.hydrate.start".into());
    }
    let (_, j) = body_of(&peers_view(&write, false));
    let card = j["waiting"].as_str().unwrap();
    assert!(card.contains("data-kind=\"write\""), "{card}");
    assert!(
        card.contains(" by claude &lt;a&gt; (dea7f4ebe1e6); waits"),
        "{card}"
    );
    assert!(
        card.contains("write <code>buckets.hydrate.start</code>"),
        "{card}"
    );
    waiting[0].approver = false;
    let (_, j) = body_of(&peers_view(&waiting, false));
    assert!(!j.to_string().contains("data-remote-approve"));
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
        held: None,
    };
    let body = page(&view(vec![open], vec![], 0)).body();
    // The top bar: the wordmark accented from its first dot, the signed-in dot, the switcher
    // on All spaces with this space in it, Sign out; Proposals and Settings beside the wordmark.
    assert!(body.contains("<span class=\"wm\">home-a<em>.example.test</em></span>"));
    assert!(body.contains("aria-label=\"Signed in with passkey\""));
    assert!(
        body.contains("<span class=\"sw-name\">All spaces</span><span class=\"sw-n\">1</span>")
    );
    assert!(body.contains("data-space=\"home-a\" aria-pressed=\"false\""));
    assert!(
        body.contains("<a id=\"view-proposals\" href=\"#\" aria-current=\"page\">Proposals</a>")
    );
    assert!(body.contains(
        "<a id=\"view-settings\" href=\"#settings\" aria-current=\"false\">Settings</a>"
    ));
    let brand = body.find("<div class=\"brand\">").unwrap();
    let right = body.find("<div class=\"right\">").unwrap();
    let views = body.find("class=\"views\"").unwrap();
    assert!(
        brand < views && views < right,
        "Proposals and Settings sit with the wordmark"
    );
    assert!(body.find("<details class=\"switcher\">").unwrap() > right);
    assert!(!body.contains("settings-link"));
    assert!(body.contains("id=\"signout\""));
    // Signed out, the page goes to the gate the answer names (`[gate] path`).
    assert!(SCRIPT.contains("const g = r && r.gate;"));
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
    assert!(body.contains("<p id=\"nothing-waits\" class=\"empty card\" hidden>"));
    // The script moves a card through those states, and the style sheet shows each.
    assert!(
        SCRIPT.contains("state(el, \"signing\")") && SCRIPT.contains("dataset.state = \"done\"")
    );
    assert!(STYLE.contains("[data-state=\"signing\"] .when-signing"));
    assert!(STYLE.contains("[hidden]{display:none!important}"));
    assert!(!STYLE.contains("url(") && !STYLE.contains("@import"));
    // Nothing waiting: said so.
    let none = page(&view(vec![], vec![], 0)).body();
    assert!(
        none.contains("<p id=\"nothing-waits\" class=\"empty card\">Nothing waits for you.</p>")
    );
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
        secrets: None,
        imports: None,
        approver: true,
        errors: vec![],
        tools: vec![],
    };
    let view = |peers: &[PeerRead]| body_of(&peers_view(peers, false)).0;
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

#[test]
fn imports_are_one_view_with_a_tab_for_this_space_and_each_trusted_space() {
    use super::federation::{IMPORTS, PeerRead, SECRETS};
    use super::imports::shared::{SharedRun, SharedRuns, SharedSelection};
    use super::secrets::{SharedSecrets, SharedWaiting};
    let peer = PeerRead {
        space: "home-b".into(),
        platform: "home-b.example.test".into(),
        proposals: None,
        account: None,
        proposers: None,
        secrets: Some(SharedSecrets {
            slots: vec![],
            waiting: vec![SharedWaiting {
                id: "00aa".into(),
                capability: "buckets.hydrate".into(),
                slot: "SOURCE_SECRET".into(),
                hash: "h".repeat(43),
                by: "cli-key".into(),
                created_ms: 0,
                expires_ms: 1,
                status: "waiting".into(),
            }],
        }),
        imports: Some(SharedRuns {
            runs: vec![SharedRun {
                run: "r-1".into(),
                status: "running".into(),
                created_ms: 0,
                started_ms: None,
                updated_ms: None,
                ended_ms: None,
                counters: None,
                read_rate: None,
                eta_s: None,
                conflicts: 0,
                failures: 0,
                error: false,
                // As the space sent it; a name the sender would not share is still escaped.
                timings: Some({
                    let mut t = pigeon_content_manifest::Timings {
                        bytes_read: 2_000_000_000,
                        bytes_per_s: 2_500_000.0,
                        objects_per_s: 1.3,
                        ..Default::default()
                    };
                    t.add("stage", 780_000, 2_000_000_000);
                    t.add("<b>odd</b>", 20_000, 0);
                    t
                }),
                shards: Vec::new(),
                scan: None,
            }],
            total: 1,
            selection: Some(SharedSelection {
                account: "backblaze:home-b".into(),
                bucket: "photos-b".into(),
                ..SharedSelection::default()
            }),
        }),
        approver: true,
        errors: vec![],
        tools: vec![IMPORTS.into(), SECRETS.into()],
    };
    // The page says whether this space has a tab of its own.
    let mut v = view(vec![], vec![], 0);
    v.peers = true;
    v.imports = true;
    let body = page(&v).body();
    assert!(body.contains("<body data-peers=\"true\" data-imports=\"true\">"));
    assert!(body.contains("<main id=\"hydrations\" hidden aria-label=\"Hydrations\""));

    // The trusted spaces' read carries the tab bar and each tab, with its runs' views.
    let (settings, j) = body_of(&peers_view(std::slice::from_ref(&peer), true));
    let tabs = j["tabs"].as_str().unwrap();
    assert!(tabs.contains("href=\"#hydrations\" data-tab=\"\"") && tabs.contains("This space"));
    assert!(tabs.contains("href=\"#hydrations/@home-b\" data-tab=\"home-b\""));
    let tab = &j["imports"][0];
    assert_eq!(
        (tab["space"].as_str(), tab["platform"].as_str()),
        (Some("home-b"), Some("home-b.example.test"))
    );
    let html = tab["html"].as_str().unwrap();
    assert!(
        html.contains("href=\"#hydrations/@home-b/r-1\"") && html.contains("data-remote-run-stop")
    );
    assert!(html.contains("readonly") && html.contains(".pigeon/space.toml"));
    let run = tab["runs"]["r-1"].as_str().unwrap();
    assert!(run.contains("<code>r-1</code>"));
    // Its time by effect (plan.md T0), escaped: bytes read, MB/s, objects/s.
    assert!(
        run.contains("2.0 GB read, 2.5 MB/s, 1.3 objects/s"),
        "{run}"
    );
    assert!(
        run.contains("<code>stage</code></td><td>1</td><td>13 min</td><td>98%</td>"),
        "{run}"
    );
    assert!(run.contains("&lt;b&gt;odd&lt;/b&gt;") && !run.contains("<b>odd</b>"));
    // Its keys are approved in the tab, and Settings links to it instead: one place only.
    assert!(html.contains("data-remote-secret-approve"));
    assert!(!settings.contains("data-remote-secret-approve"));
    assert!(!settings.contains("data-remote-run-"));
    assert!(settings.contains("<a href=\"#hydrations/@home-b\">Its hydrations and keys</a>"));
    // Without a tab of its own, this space is not in the bar; with one tab, there is no bar.
    let (_, j) = body_of(&peers_view(std::slice::from_ref(&peer), false));
    assert_eq!(j["tabs"], "");
    // A trusted space whose imports this console does not read keeps its keys in Settings.
    let mut keys_only = peer.clone();
    keys_only.tools = vec![SECRETS.into()];
    keys_only.imports = None;
    let (settings, j) = body_of(&peers_view(&[keys_only], true));
    assert!(settings.contains("data-remote-secret-approve"));
    assert_eq!(j["imports"], json!([]));

    // The script routes `#hydrations`, `#hydrations/@<space>` and `#hydrations/@<space>/<run>`, opens
    // the first trusted space when this space has no tab, and calls each remote path.
    for s in [
        "document.body.dataset.imports === \"true\"",
        "parts[0].startsWith(\"@\")",
        "tabs.find(x => x.space === at.space) : tabs[0]",
        "t.runs[at.run]",
        "/_pigeon/console/view/runs?page=",
        "/_pigeon/console/view/run?run=",
    ] {
        assert!(SCRIPT.contains(s), "{s}");
    }
    assert!(STYLE.contains(".views.tabs{"));
}

/// An agent's proposals are told apart by its key's label (plan.md I3): the label before the
/// key's id wherever the proposer is shown; the owner, a delegate's name or a remote person
/// as filed; a label is never put on what is not a key's id.
#[test]
fn a_proposer_key_s_label_names_its_proposals() {
    assert_eq!(
        proposer_words("dea7f4ebe1e6", Some("claude")),
        "claude (dea7f4ebe1e6)"
    );
    assert_eq!(proposer_words("dea7f4ebe1e6", Some("  ")), "dea7f4ebe1e6");
    assert_eq!(proposer_words("dea7f4ebe1e6", None), "dea7f4ebe1e6");
    assert_eq!(proposer_words("owner", Some("claude")), "owner");
    assert_eq!(
        proposer_words("ai-agent:planner", Some("claude")),
        "ai-agent:planner"
    );
    assert!(!is_proposer_id("DEA7F4EBE1E6") && !is_proposer_id("dea7f4ebe1e"));
    // The card says it, escaped.
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let by = proposer_words("dea7f4ebe1e6", Some("claude <bot>"));
    let p = ProposalView {
        id: "p1",
        status: "waiting",
        created_ms: 0,
        by: &by,
        expires_ms: 1,
        digest: "v1:00",
        lines: &lines,
        kinds: &kinds,
        approval: None,
        outcome: None,
        open: true,
        held: None,
    };
    let body = page(&view(vec![p], vec![], 0)).body();
    assert!(
        body.contains("by claude &lt;bot&gt; (dea7f4ebe1e6); waits until"),
        "{body}"
    );
}

#[test]
fn the_imports_view_is_linked_only_where_it_is_carried() {
    let without = page(&view(vec![], vec![], 0)).body();
    assert!(!without.contains("id=\"view-imports\"") && !without.contains("<main id=\"imports\""));
    let mut v = view(vec![], vec![], 0);
    v.copies = true;
    let with = page(&v).body();
    assert!(
        with.contains(
            "<a id=\"view-imports\" href=\"#imports\" aria-current=\"false\">Imports</a>"
        )
    );
    assert!(with.contains("<main id=\"imports\" hidden aria-label=\"Imports\">"));
    assert!(with.contains("id=\"imports-body\""));
    // Hydrations keep their own tab and name.
    assert!(with.contains(">Hydrations</a>"));
}
