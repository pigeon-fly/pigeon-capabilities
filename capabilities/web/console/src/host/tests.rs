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

/// Mon 14 Dec 2026, 09:00 UTC: when the test pages are drawn.
const NOW: i64 = 1_797_238_800_000;
const MIN: i64 = 60_000;

fn view<'a>(waiting: Vec<ProposalView<'a>>, past: Vec<ProposalView<'a>>, total: usize) -> View<'a> {
    View {
        space: "home-a",
        name: "home-a.example.test",
        now_ms: NOW,
        waiting,
        running: timeline::Running::default(),
        past: Paged {
            items: past
                .into_iter()
                .map(|p| timeline::PastItem {
                    at_ms: p.created_ms,
                    item: timeline::Past::Proposal(p),
                })
                .collect(),
            page: 0,
            total,
            size: PAST_PAGE,
        },
        peers: false,
        apps: false,
        new_run: timeline::NewRun::default(),
    }
}

fn body_of(r: &Reply) -> (String, Value) {
    match r {
        Reply::Json { body, .. } => (body["html"].as_str().unwrap_or("").to_owned(), body.clone()),
        other => (other.body(), Value::Null),
    }
}

fn proposal<'a>(
    id: &'a str,
    status: &'a str,
    lines: &'a [String],
    kinds: &'a [String],
) -> ProposalView<'a> {
    ProposalView {
        id,
        status,
        created_ms: NOW - 30 * MIN,
        by: "owner",
        expires_ms: NOW + 90 * MIN,
        digest: "v1:00",
        lines,
        kinds,
        approval: None,
        outcome: None,
        open: status == "waiting",
        held: None,
    }
}

fn head(run: &'static str, status: &'static str) -> imports::RunHead<'static> {
    imports::RunHead {
        run,
        status,
        account: "backblaze:home-a",
        bucket: "photos-a",
        prefix: "private/2024/",
        dry_run: false,
        queued_ms: NOW - 26 * MIN,
        approved_by: "owner",
        updated_ms: Some(NOW - MIN),
        stop_asked_ms: None,
        progress: None,
        timings: None,
        error: None,
        continues: None,
        shards: 1,
        parent: None,
        scanning: false,
        scan: None,
        missing: false,
    }
}

/// A hydration under way: 64,210 of 108,554 objects checked, 25 minutes in, 25 to go.
fn live() -> imports::RunRow<'static> {
    let mut r = imports::row(head("r-live", "running"), None, None);
    r.started_ms = Some(NOW - 25 * MIN);
    r.counters = Some(pigeon_content_manifest::Counters {
        listed: 64_210,
        listed_bytes: 131_200_000_000,
        uploaded: 40_000,
        duplicates: 10_000,
        unchanged: 14_000,
        ..Default::default()
    });
    r.total = Some((108_554, 218_600_000_000));
    r.eta_s = Some(25 * 60);
    r
}

/// A hydration that ended two days ago.
fn ended() -> imports::RunRow<'static> {
    let mut r = imports::row(head("r-old", "done"), None, None);
    r.started_ms = Some(NOW - 2 * 24 * 60 * MIN - 60 * MIN);
    r.updated_ms = Some(NOW - 2 * 24 * 60 * MIN);
    r.counters = Some(pigeon_content_manifest::Counters {
        listed: 10,
        uploaded: 10,
        ..Default::default()
    });
    r
}

fn copy(run: &'static str, status: &'static str) -> copies::CopyRow<'static> {
    copies::CopyRow {
        run,
        status,
        asked: None,
        retry_of: None,
        bucket: "pigeon-import-home-a",
        source: "backblaze:home-a photos-a/private/".into(),
        objects: 100,
        transferred: 40,
        skipped: 0,
        failed: 0,
        approved_by: "owner",
        queued_ms: NOW - 10 * MIN,
        updated_ms: Some(NOW - MIN),
        ends_ms: Some(NOW + 50 * MIN),
        error: None,
    }
}

/// The page with something in every section: one proposal waiting, one being applied, a
/// hydration and an import under way, and in the past a decided proposal, an ended
/// hydration and an ended import.
fn full<'a>(lines: &'a [String], kinds: &'a [String]) -> View<'a> {
    let mut v = view(vec![proposal("p-wait", "waiting", lines, kinds)], vec![], 0);
    v.running = timeline::Running {
        proposals: vec![proposal("p-apply", "approved, queued", lines, kinds)],
        runs: vec![live()],
        copies: vec![copy("c-live", "copying")],
    };
    let mut decided = proposal("p-done", "applied", lines, kinds);
    decided.created_ms = NOW - 3 * 60 * MIN;
    decided.approval = Some((decided.created_ms + 2 * MIN, "key-one"));
    decided.outcome = Some((decided.created_ms + 2 * MIN + 3_000, "Applied".into(), None));
    let mut done = copy("c-old", "done");
    done.transferred = 100;
    v.past = Paged {
        items: vec![
            timeline::PastItem {
                at_ms: NOW - 3 * 60 * MIN,
                item: timeline::Past::Proposal(decided),
            },
            timeline::PastItem {
                at_ms: NOW - 24 * 60 * MIN,
                item: timeline::Past::Copy(done),
            },
            timeline::PastItem {
                at_ms: NOW - 2 * 24 * 60 * MIN,
                item: timeline::Past::Run(Box::new(ended())),
            },
        ],
        page: 0,
        total: 3,
        size: PAST_PAGE,
    };
    v
}

/// `(running now, past activity)` of a page: the parts between their headings.
fn sections(body: &str) -> (&str, &str, &str) {
    let running = body.find("<section id=\"running\"").unwrap();
    let past = body.find("<section id=\"past\"").unwrap();
    let settings = body.find("<main id=\"settings\"").unwrap();
    (
        &body[..running],
        &body[running..past],
        &body[past..settings],
    )
}

#[test]
fn the_page_escapes_every_value_and_offers_only_what_waits() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let mut open = proposal("p<1>", "waiting", &lines, &kinds);
    open.created_ms = NOW - 5 * MIN;
    open.expires_ms = NOW + 2 * 60 * MIN;
    let done = ProposalView {
        id: "p2",
        status: "applied",
        open: false,
        approval: Some((NOW - 28 * MIN, "key-one")),
        outcome: Some((NOW - 28 * MIN + 3_000, "Applied".into(), Some("a <reason>"))),
        ..proposal("p2", "applied", &lines, &kinds)
    };
    let body = page(&view(vec![open], vec![done], 1)).body();
    assert!(body.contains("data-approve=\"p&lt;1&gt;\""));
    assert!(!body.contains("data-approve=\"p2\""));
    // Approve all (0.21.1) is offered above the cards while one waits; each card's button
    // names the digest the batch lists.
    let all = body.find("id=\"approve-all\">").expect("Approve all");
    assert!(all < body.find("id=\"waiting-cards\"").unwrap());
    assert!(body.contains("data-approve=\"p&lt;1&gt;\" data-id=\"p&lt;1&gt;\" data-digest="));
    let none = page(&view(vec![], vec![], 1)).body();
    assert!(none.contains("id=\"approve-all\" hidden>"));
    assert!(
        matches!(super::js(), Reply::Asset { body, .. } if body.contains("/_pigeon/console/approve-all/begin"))
    );
    // The decided one is in Past activity, a `<details>` that opens to its card.
    assert!(body.contains(
        "<details class=\"item past-item\" data-space=\"home-a\" data-kind=\"proposal\""
    ));
    assert!(body.contains(
        "<article class=\"card proposal applied\" data-space=\"home-a\" data-kind=\"proposal\" data-state=\"closed\">"
    ));
    assert!(body.contains("add the &lt;bucket&gt; space-mail"));
    // Each step a gap from the one before.
    assert!(
        body.contains(
            " \u{b7} approved 2 minutes later with passkey <code>key-one</code> \u{b7} ran 3 seconds \
             after that: Applied &mdash; a &lt;reason&gt;."
        ),
        "{body}"
    );
    // The waiting one: when it was proposed, and when it expires, in words.
    assert!(
        body.contains(">5 min ago</time> by owner; expires <time"),
        "{body}"
    );
    assert!(
        body.contains(">in 2 hours, today at 11:00 UTC</time>"),
        "{body}"
    );
    assert!(!body.contains("<script>") && !body.contains("style="));
    // Settings are not on the first load: one page of sections in their order, each a card
    // naming it until Settings is opened and it is read; minted tokens are not among them.
    assert!(!body.contains("MINT_KEY") && !body.contains("<dl>"));
    let order: Vec<usize> = ["space", "passkeys", "proposers", "secrets", "grants"]
        .iter()
        .map(|id| {
            body.find(&format!(
                "<div class=\"panel\" id=\"{id}\" data-panel=\"{id}\">"
            ))
            .expect(id)
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    assert!(!body.contains("data-panel=\"tokens\""));
    assert!(body.contains(
        "<section class=\"card\"><h2>Proposer keys</h2><p class=\"meta\">Reading&hellip;</p>"
    ));
    assert!(!body.contains("data-panel=\"peers\"") && !body.contains("peers-status"));
    assert!(!body.contains("data-tab="));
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
            expires_ms: NOW + 3 * 24 * 60 * MIN,
            revoked: false,
        },
    )];
    let h = proposers_section("home-a", &proposers, "host propose", NOW);
    assert!(h.contains("&lt;laptop&gt;") && h.contains("<code>host propose</code>"));
    assert!(h.contains("data-revoke-proposer=\"k1\"") && h.contains("id=\"new-proposer\""));
    // One table across spaces: this space's rows first, the trusted spaces' added after.
    assert!(h.contains(
        "<tbody id=\"proposer-rows\"><tr data-space=\"home-a\"><td><code>home-a</code></td>"
    ));
    assert!(h.contains("id=\"proposer-issue\""));
    assert!(
        h.contains("expires <time") && h.contains("Thu 17 Dec (UTC), in 3 days"),
        "{h}"
    );
    let space = SpaceView {
        space: "home-<a>",
        mint_key: false,
        account_read_ms: None,
        mail: (3, false),
        runtime: "0.4.1",
        console: "on",
        site: Some("0.2.4"),
        now_ms: NOW,
    };
    let h = space_section(&space);
    assert!(h.contains("<code>home-&lt;a&gt;</code>") && h.contains("no MINT_KEY yet"));
    assert!(h.contains("3 messages <span class=\"meta\">counted, not listed</span>"));
    assert!(
        h.contains("runtime <code>0.4.1</code>") && h.contains("site template <code>0.2.4</code>")
    );
    assert!(h.contains("<dt>Account read</dt><dd>never"));
    let read = space_section(&SpaceView {
        account_read_ms: Some(NOW - 10 * MIN),
        ..space.clone()
    });
    assert!(read.contains(">10 min ago</time>"), "{read}");
    let more = space_section(&SpaceView {
        mail: (1000, true),
        ..space
    });
    assert!(more.contains("1000+ messages"));
}

#[test]
fn past_activity_is_paged_by_day_and_older_pages_are_read_on_request() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let ids: Vec<String> = (0..5).map(|i| format!("p{i}")).collect();
    let cards: Vec<ProposalView<'_>> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| ProposalView {
            created_ms: NOW - (i as i64) * 12 * 60 * MIN,
            ..proposal(id, "applied", &lines, &kinds)
        })
        .collect();
    let body = page(&view(vec![], cards.clone(), 12)).body();
    assert_eq!(body.matches("class=\"item past-item\"").count(), 5);
    // Grouped by day, each headed in words: today, yesterday, then the day and how long ago,
    // said in UTC without the script.
    assert_eq!(body.matches("<section class=\"day\"").count(), 3, "{body}");
    assert!(body.contains("data-w=\"day\">Today</time>"), "{body}");
    assert!(body.contains(">Yesterday</time>"), "{body}");
    assert!(
        body.contains(">Saturday 12 December \u{b7} 2 days ago (UTC)</time>"),
        "{body}"
    );
    assert!(body.contains("data-past-older=\"1\">Show older</button>"));
    assert!(body.contains("<p id=\"nothing-past\" class=\"empty card\" hidden>"));
    assert!(body.contains("Nothing waits for you."));

    // The last page, as the script reads it.
    let last = Paged {
        items: cards[..2]
            .iter()
            .map(|p| timeline::PastItem {
                at_ms: p.created_ms,
                item: timeline::Past::Proposal(p.clone()),
            })
            .collect(),
        page: 1,
        total: 12,
        size: PAST_PAGE,
    };
    let (html, j) = body_of(&timeline::past_view("home-a", &last, NOW));
    assert_eq!(html.matches("class=\"item past-item\"").count(), 2);
    assert_eq!(
        (j["page"].as_u64(), j["more"].as_bool()),
        (Some(1), Some(false))
    );

    // One page: Show older is hidden. Nothing past: said so.
    let one = page(&view(vec![], cards[..1].to_vec(), 1)).body();
    assert!(one.contains("data-past-older=\"1\" hidden>Show older"));
    let none = page(&view(vec![], vec![], 0)).body();
    assert!(none.contains(
        "<p id=\"nothing-past\" class=\"empty card\">Nothing has happened here yet.</p>"
    ));

    // `?page=N` counts from 1; anything else is the first.
    assert_eq!(page_number("/_pigeon/console/view/past?page=3"), 2);
    assert_eq!(page_number("/_pigeon/console/view/past?x=1&page=1"), 0);
    assert_eq!(page_number("/_pigeon/console/view/past?page=x"), 0);
    assert_eq!(page_number(PAST), 0);
}

#[test]
fn a_running_run_is_only_under_running_now_and_an_ended_one_only_under_past_activity() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let body = page(&full(&lines, &kinds)).body();
    let (waiting, running, past) = sections(&body);
    for (run, here) in [
        ("data-run=\"r-live\"", running),
        ("data-run=\"c-live\"", running),
        ("data-run=\"r-old\"", past),
        ("data-run=\"c-old\"", past),
    ] {
        assert!(here.contains(run), "{run}");
        assert_eq!(body.matches(run).count(), 1, "{run} once");
    }
    assert!(!waiting.contains("data-run="));
    // A proposal being applied is running; one decided is past; one waiting waits.
    assert!(running.contains("Proposal <code>p-apply</code>") && !past.contains("p-apply"));
    assert!(past.contains("Proposal <code>p-done</code>") && !running.contains("p-done"));
    assert!(waiting.contains("data-approve=\"p-wait\"") && !running.contains("p-wait"));
    assert!(running.contains("<p id=\"nothing-runs\" class=\"empty card\" hidden>"));
    // The proposal's steps, each a gap from the one before.
    assert!(past.contains("approved 2 minutes later with passkey <code>key-one</code> \u{b7} ran 3 seconds after that: Applied."));
    // The ended run's summary says how it ended, and it opens to its figures.
    assert!(past.contains("<span class=\"chip st-done\">done</span> <span class=\"what\">Hydration <code>r-old</code></span>"));
    assert!(past.contains("data-run-more=\"r-old\""));
    // Nothing running: said so.
    let quiet = page(&view(vec![], vec![], 0)).body();
    assert!(quiet.contains("<p id=\"nothing-runs\" class=\"empty card\">Nothing is running.</p>"));
}

#[test]
fn a_running_run_says_its_progress_in_numbers() {
    let mut r = live();
    let card = timeline::run_card("home-a", &r, NOW);
    assert!(
        card.contains("<p class=\"label\">Checked so far</p><p class=\"big\">59%</p>"),
        "{card}"
    );
    assert!(
        card.contains("64,210 of 108,554 objects \u{b7} 131.2 of 218.6 GB"),
        "{card}"
    );
    assert!(
        card.contains("<p class=\"label\">Time left</p><p class=\"big\">About 25 min</p>"),
        "{card}"
    );
    assert!(card.contains("Started <time"), "{card}");
    assert!(card.contains(">25 min ago</time>, done <time"), "{card}");
    assert!(card.contains(">around 09:25 UTC</time>"), "{card}");
    assert!(card.contains("<p class=\"label\">Problems</p><p class=\"big\">None</p>"));
    // What it found adds up to what it checked, and with what is left, to the total.
    assert!(card.contains("<h4>What it found in the 64,210 checked</h4>"));
    for li in [
        "<li><b>40,000</b> copied in</li>",
        "<li><b>24,000</b> already there</li>",
        "<li><b>210</b> otherwise decided</li>",
        "<li><b>44,344</b> still to check</li>",
    ] {
        assert!(card.contains(li), "{li}: {card}");
    }
    assert_eq!(40_000 + 24_000 + 210, 64_210);
    assert_eq!(64_210 + 44_344, 108_554);
    // Numbers, not bars.
    assert!(!card.contains("<progress") && !card.contains("<meter"));
    // Stop after this batch, and Stop now (which asks the stop first).
    assert!(card.contains("data-run-stop=\"r-live\">Stop after this batch</button>"));
    assert!(card.contains("data-run-halt=\"r-live\" data-stop-first"));
    // Its shards: one line, and a table on request.
    let shard = |listed| {
        let mut s = imports::row(
            imports::RunHead {
                parent: Some("r-live"),
                ..head("r-live-1", "running")
            },
            None,
            None,
        );
        s.counters = Some(pigeon_content_manifest::Counters {
            listed,
            ..Default::default()
        });
        s
    };
    r.shards = vec![shard(40_000), shard(24_210)];
    let card = timeline::run_card("home-a", &r, NOW);
    assert!(
        card.contains("2 shards, all running \u{b7} furthest shard 1 (73%) \u{b7} furthest behind shard 2 (44%)"),
        "{card}"
    );
    assert!(card.contains("<details class=\"shards\"><summary>Each shard</summary>"));
    assert!(
        card.contains("<tr><td>2</td><td>24,210 of 54,277</td><td>44%</td><td>running</td></tr>"),
        "{card}"
    );
    // Problems, counted and highlighted.
    if let Some(c) = r.counters.as_mut() {
        c.conflicts = 2;
        c.failed = 1;
    }
    let card = timeline::run_card("home-a", &r, NOW);
    assert!(card.contains("<div class=\"figure problems hot\"><p class=\"label\">Problems</p><p class=\"big\">3</p>\
         <p class=\"meta\">2 conflicts, 1 failed</p>"), "{card}");
    assert!(card.contains("<li class=\"hot\"><b>3</b> with problems</li>"));
    // Without a scan of its source the total is not known, and it says so.
    r.total = None;
    let card = timeline::run_card("home-a", &r, NOW);
    assert!(
        card.contains("<p class=\"big\">64,210</p>") && card.contains("the total is not known")
    );
    // A stopping run: Stop now only. A shard: no actions of its own.
    let stopping = imports::row(head("r-s", "stopping"), None, None);
    let acts = timeline::run_actions(&stopping);
    assert!(acts.contains("data-run-halt=\"r-s\"") && !acts.contains("data-run-stop"));
    assert_eq!(timeline::run_actions(&shard(1)), "");
    // The helpers, alone.
    assert_eq!(
        timeline::bytes_of(131_200_000_000, 218_600_000_000),
        "131.2 of 218.6 GB"
    );
    assert_eq!(timeline::about(30), "Under a minute");
    assert_eq!(timeline::about(3 * 3600 + 5 * 60), "About 3 h 5 min");
}

#[test]
fn filters_narrow_every_section_and_their_counts_match() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let body = page(&full(&lines, &kinds)).body();
    let (waiting, running, past) = sections(&body);
    // Each item of each section carries its space and its kind, once.
    let w = waiting
        .matches(
            "<article class=\"card proposal waiting\" data-space=\"home-a\" data-kind=\"proposal\"",
        )
        .count();
    let r = running.matches("<article class=\"card run\" data-space=\"home-a\" data-kind=\"run\"").count()
        + running.matches("<article class=\"card proposal approved\" data-space=\"home-a\" data-kind=\"proposal\"").count();
    let p = past
        .matches("<details class=\"item past-item\" data-space=\"home-a\" data-kind=\"")
        .count();
    assert_eq!((w, r, p), (1, 3, 3));
    // The chips: hidden without the script, each counting what the page holds.
    assert!(body.contains("<div id=\"filters\" class=\"filters\" hidden>"));
    assert!(body.contains(
        "data-filter-space=\"\" aria-pressed=\"true\">All spaces <span class=\"n\">7</span>"
    ));
    assert!(body.contains(
        "data-filter-space=\"home-a\" aria-pressed=\"false\">home-a <span class=\"n\">7</span>"
    ));
    for k in [
        "\"\" aria-pressed=\"true\">Everything",
        "\"proposal\" aria-pressed=\"false\">Proposals",
        "\"run\" aria-pressed=\"false\">Runs",
    ] {
        assert!(body.contains(&format!("data-filter-kind={k}")), "{k}");
    }
    // The script filters each section's items, counted once each (a past item's card is
    // not another), hides a day left empty, and counts the chips from what it filters.
    for s in [
        "#waiting-cards > [data-kind], #running-items > [data-kind], #past-days .past-item",
        "a.hidden = !keep;",
        "d.hidden = !d.querySelector(\".past-item:not([hidden])\")",
        "counts.set(a.dataset.space",
        "Nothing here matches the filters.",
    ] {
        assert!(SCRIPT.contains(s) || body.contains(s), "{s}");
    }
    // A trusted space's items carry its space and kind the same way.
    let peer = peer_with_runs();
    let (_, j) = body_of(&peers_view(std::slice::from_ref(&peer), NOW));
    let running = j["running"].as_str().unwrap();
    let past = j["past"].as_str().unwrap();
    assert_eq!(
        running
            .matches("data-space=\"home-b\" data-kind=\"run\"")
            .count(),
        1,
        "{running}"
    );
    assert_eq!(
        past.matches("<details class=\"item past-item\" data-space=\"home-b\" data-kind=\"")
            .count(),
        2,
        "{past}"
    );
    assert_eq!(j["spaces"][0]["space"], "home-b");
}

fn peer_with_runs() -> federation::PeerRead {
    use super::federation::{IMPORTS, PeerRead, SECRETS, SharedOutcome, SharedProposal};
    use super::imports::shared::{SharedCounters, SharedRun, SharedRuns, SharedSelection};
    use super::secrets::{SharedSecrets, SharedWaiting};
    let run = |id: &str, status: &str| SharedRun {
        run: id.into(),
        status: status.into(),
        created_ms: NOW - 60 * MIN,
        started_ms: Some(NOW - 50 * MIN),
        updated_ms: Some(NOW - MIN),
        ended_ms: None,
        counters: Some(SharedCounters {
            objects: 1_200,
            bytes: 3_000_000,
            new: 1_000,
            unchanged: 150,
            duplicates: 50,
            ..Default::default()
        }),
        read_rate: None,
        eta_s: Some(600),
        conflicts: 0,
        failures: 0,
        error: true,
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
    };
    let mut ended = run("r-2", "done");
    ended.ended_ms = Some(NOW - 2 * 60 * MIN);
    PeerRead {
        space: "home-b".into(),
        platform: "home-b.example.test".into(),
        proposals: Some(vec![SharedProposal {
            id: "pb".into(),
            by: Some("owner".into()),
            status: "applied".into(),
            created_ms: NOW - 3 * 60 * MIN,
            expires_ms: NOW,
            digest: "d1".into(),
            lines: vec!["add the bucket b".into()],
            kinds: vec!["add".into()],
            notes: vec![],
            approved_ms: Some(NOW - 3 * 60 * MIN + MIN),
            outcome: Some(SharedOutcome {
                status: "Applied".into(),
                reason: None,
                at_ms: NOW - 3 * 60 * MIN + MIN + 3_000,
            }),
            write: None,
        }]),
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
                created_ms: NOW - MIN,
                expires_ms: NOW + 14 * MIN,
                status: "waiting".into(),
            }],
        }),
        imports: Some(SharedRuns {
            runs: vec![run("r-1", "running"), ended],
            total: 2,
            selection: Some(SharedSelection {
                account: "backblaze:home-b".into(),
                bucket: "photos-b".into(),
                ..SharedSelection::default()
            }),
        }),
        approver: true,
        errors: vec![],
        tools: vec![IMPORTS.into(), SECRETS.into(), "proposals".into()],
    }
}

#[test]
fn a_trusted_space_s_runs_join_the_timeline_only_when_it_shares_imports() {
    use super::federation::SECRETS;
    let peer = peer_with_runs();
    let (settings, j) = body_of(&peers_view(std::slice::from_ref(&peer), NOW));
    // Its run under way is under Running now, in numbers, with what may be asked of it there.
    let running = j["running"].as_str().unwrap();
    assert!(
        running.contains("data-run=\"r-1\"")
            && running.contains("<span class=\"tag\">on home-b</span>")
    );
    assert!(running.contains("<p class=\"big\">1,200</p>"), "{running}");
    assert!(running.contains("<p class=\"label\">Time left</p><p class=\"big\">About 10 min</p>"));
    assert!(
        running.contains("data-remote-run-stop")
            && running.contains("data-remote-run-halt data-stop-first")
    );
    // Its error is said to be there, never its text.
    assert!(running.contains("It has an error line, read on that space only."));
    // Its ended run and its decided proposal are past, steps as gaps.
    let past = j["past"].as_str().unwrap();
    assert!(past.contains("data-run=\"r-2\"") && !running.contains("r-2"));
    assert!(past.contains("Proposal <code>pb</code> on home-b"));
    assert!(
        past.contains("approved 1 minute later \u{b7} ran: Applied 3 seconds after that"),
        "{past}"
    );
    // Its run's whole view, for an old link; its time by effect, escaped.
    let run = j["runs"]["home-b"]["r-1"].as_str().unwrap();
    assert!(run.contains("<code>r-1</code>"));
    assert!(
        run.contains("2.0 GB read, 2.5 MB/s, 1.3 objects/s"),
        "{run}"
    );
    assert!(run.contains("&lt;b&gt;odd&lt;/b&gt;") && !run.contains("<b>odd</b>"));
    // New run offers a hydration of it, its source read only.
    let forms = j["forms"].as_str().unwrap();
    assert!(forms.contains("data-new-kind=\"hydration\" data-new-space=\"home-b\""));
    assert!(forms.contains("readonly") && forms.contains("data-remote-run-check"));
    // Its keys are approved under Settings' Secrets; Trusted spaces carries no run.
    assert!(
        j["secrets"]
            .as_str()
            .unwrap()
            .contains("data-remote-secret-approve")
    );
    assert!(!settings.contains("data-remote-secret-approve") && !settings.contains("data-run"));
    // Without `web.console.imports` shared, no run at all: not running, not past, not linked.
    let mut keys_only = peer.clone();
    keys_only.tools = vec![SECRETS.into(), "proposals".into()];
    let (_, j) = body_of(&peers_view(&[keys_only], NOW));
    let all = j.to_string();
    assert!(
        !all.contains("data-run=") && !all.contains("data-remote-run"),
        "{all}"
    );
    assert_eq!(j["runs"], json!({}));
    assert_eq!(j["forms"], "");
    assert!(
        j["past"]
            .as_str()
            .unwrap()
            .contains("Proposal <code>pb</code>")
    );
    assert!(
        j["secrets"]
            .as_str()
            .unwrap()
            .contains("data-remote-secret-approve")
    );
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
                created_ms: NOW - 10 * MIN,
                expires_ms: NOW + 50 * MIN,
                digest: "d1".into(),
                lines: vec!["add the <bucket> b".into()],
                kinds: vec!["add".into()],
                notes: vec![],
                approved_ms: Some(NOW - 9 * MIN),
                outcome: Some(SharedOutcome {
                    status: "Applied".into(),
                    reason: None,
                    at_ms: NOW - 9 * MIN,
                }),
                write: None,
            }]),
            account: Some(serde_json::json!({"read_at_ms": NOW - 5 * MIN})),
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
    assert!(body.contains("<body data-peers=\"true\">") && body.contains("id=\"peers-status\""));
    // Trusted spaces come last in Settings.
    let grants = body.find("data-panel=\"grants\"").unwrap();
    assert!(
        body.find("data-panel=\"peers\"")
            .is_some_and(|p| p > grants)
    );
    assert!(!body.contains("home-b"));

    let (html, j) = body_of(&peers_view(&peers, NOW));
    assert!(html.contains("<h2>Trusted spaces</h2>"));
    assert!(html.contains("<code>home-b</code> on platform-b.example.test"));
    assert!(
        html.contains(
            "Shares <code>web.console.proposals</code>, <code>web.console.account</code>"
        )
    );
    assert!(html.contains("<p>Its account last read <time"), "{html}");
    assert!(html.contains(">5 min ago</time>"), "{html}");
    assert!(html.contains("no &lt;answer&gt;"));
    // No proposal history in Settings: the decided one is on the timeline.
    assert!(!html.contains("Proposal"));
    let past = j["past"].as_str().unwrap();
    assert!(
        past.contains("Proposal <code>p&lt;1&gt;</code> on home-b"),
        "{past}"
    );
    // Who proposed it, as the space says: an agent's key by its label (plan.md I3).
    assert!(
        past.contains("by claude &lt;a&gt; (dea7f4ebe1e6) \u{b7} approved 1 minute later"),
        "{past}"
    );
    assert!(past.contains("add the &lt;bucket&gt; b"));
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
        ps[0].approved_ms = None;
        ps[0].outcome = None;
    }
    let (_, j) = body_of(&peers_view(&waiting, NOW));
    assert!(j["waiting"].as_str().unwrap().contains(
        "data-remote-approve data-platform=\"platform-b.example.test\" data-space=\"home-b\" \
         data-id=\"p&lt;1&gt;\" data-digest=\"d1\" data-kind=\"plan\""
    ));
    assert_eq!(j["spaces"][0]["waiting"], 1);
    assert_eq!(j["past"], "");
    // Being applied there: under Running now.
    let mut applying = peers.clone();
    if let Some(ps) = applying[0].proposals.as_mut() {
        ps[0].status = "approved, queued".into();
        ps[0].outcome = None;
    }
    let (_, j) = body_of(&peers_view(&applying, NOW));
    assert!(
        j["running"]
            .as_str()
            .unwrap()
            .contains("data-space=\"home-b\" data-kind=\"proposal\"")
    );
    assert_eq!(j["past"], "");
    // A capability write is approved as one, and says which.
    let mut write = waiting.clone();
    if let Some(ps) = write[0].proposals.as_mut() {
        ps[0].write = Some("buckets.hydrate.start".into());
    }
    let (_, j) = body_of(&peers_view(&write, NOW));
    let card = j["waiting"].as_str().unwrap();
    assert!(card.contains("data-kind=\"write\""), "{card}");
    assert!(
        card.contains(" by claude &lt;a&gt; (dea7f4ebe1e6); expires"),
        "{card}"
    );
    assert!(
        card.contains("write <code>buckets.hydrate.start</code>"),
        "{card}"
    );
    waiting[0].approver = false;
    let (_, j) = body_of(&peers_view(&waiting, NOW));
    assert!(!j.to_string().contains("data-remote-approve"));
}

#[test]
fn settings_sections_carry_what_the_page_did() {
    let key = |id: &str| Stored {
        credential: serde_json::from_value(json!({
            "id": id, "point": "AA", "sign_count": 0, "person": "owner",
            "rp_id": "home-a.example.test"
        }))
        .expect("a credential"),
        added_ms: NOW - 3 * 24 * 60 * MIN,
        how: "enrolment".into(),
    };
    let two = vec![key("cred-a"), key("cred-<b>")];
    let h = passkeys_section(&two, "cred-a", NOW);
    assert!(h.contains("id=\"add-passkey\""));
    assert!(h.contains("data-passkey-remove=\"cred-&lt;b&gt;\""));
    assert!(
        !h.contains("data-passkey-remove=\"cred-a\""),
        "the one signed in with"
    );
    assert!(h.contains(">Fri 11 Dec (UTC), 3 days ago</time>"), "{h}");
    // The last passkey is never offered for removal.
    assert!(!passkeys_section(&two[1..], "cred-a", NOW).contains("data-passkey-remove"));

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
    let h = tokens_section(&tokens, NOW);
    assert_eq!(h.matches("<tr><td><code>tok-").count(), 10);
    assert!(h.contains("data-tokens=\"0\">&larr; Newer") && h.contains("data-tokens=\"2\">Older"));
    assert!(h.contains("Page 2 of 3"));
    let empty: Paged<TokenView<'_>> = Paged {
        items: vec![],
        page: 0,
        total: 0,
        size: TOKENS_PAGE,
    };
    assert!(tokens_section(&empty, NOW).contains("No token minted yet."));

    // Every path the script reads or posts to is one the console answers.
    for path in [
        PEERS,
        PAST,
        VIEW,
        imports::RUN_VIEW,
        copies::COPY_VIEW,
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
        SETTINGS_PROPOSERS,
        secrets::SETTINGS_SECRETS,
        grants::SETTINGS_GRANTS,
    ] {
        let tab = p.strip_prefix(VIEW).unwrap();
        assert!(body.contains(&format!("data-panel=\"{tab}\"")), "{tab}");
    }
    // Reads are same-origin `fetch`es, which the content policy allows.
    assert!(CSP.contains("connect-src 'self'") && SCRIPT.contains("fetch(path"));
}

/// Settings is about access to the space: none of its sections lists a run or a proposal.
#[test]
fn settings_renders_no_run_or_proposal_history() {
    let peer = peer_with_runs();
    let (settings, j) = body_of(&peers_view(std::slice::from_ref(&peer), NOW));
    let proposers = vec![(
        "k1".to_owned(),
        Proposer {
            label: "laptop".into(),
            created_ms: 0,
            expires_ms: NOW + MIN,
            revoked: false,
        },
    )];
    let space = SpaceView {
        space: "home-a",
        mint_key: true,
        account_read_ms: Some(NOW - MIN),
        mail: (3, false),
        runtime: "0.4.1",
        console: "on",
        site: None,
        now_ms: NOW,
    };
    let parts = [
        settings,
        j["proposers"]["rows"].as_str().unwrap().to_owned(),
        j["proposers"]["issue"].as_str().unwrap().to_owned(),
        j["secrets"].as_str().unwrap().to_owned(),
        space_section(&space),
        passkeys_section(&[], "cred-a", NOW),
        proposers_section("home-a", &proposers, "host propose", NOW),
        grants::grants_section(&[], NOW),
        secrets::secrets_section(&[], &[], NOW),
    ];
    for h in parts {
        for never in [
            "data-run",
            "past-item",
            "Proposal <code>",
            "Hydration",
            "data-kind=",
            "pb",
            "r-1",
        ] {
            assert!(!h.contains(never), "{never} in {h}");
        }
    }
    let body = page(&view(vec![], vec![], 0)).body();
    let settings = &body[body.find("<main id=\"settings\"").unwrap()..];
    assert!(!settings.contains("data-run") && !settings.contains("Proposal"));
}

/// Whether `text` holds an ISO time: `dddd-dd-ddTdd:dd`.
fn iso_in(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    let d = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let c = |i: usize, ch: u8| b.get(i) == Some(&ch);
    (0..b.len()).find_map(|i| {
        let iso = (0..4).all(|k| d(i + k))
            && c(i + 4, b'-')
            && d(i + 5)
            && d(i + 6)
            && c(i + 7, b'-')
            && d(i + 8)
            && d(i + 9)
            && (c(i + 10, b'T') || c(i + 10, b' '))
            && d(i + 11)
            && d(i + 12)
            && c(i + 13, b':');
        iso.then(|| &text[i..(i + 16).min(text.len())])
    })
}

/// What a page shows: its text, without its tags (and so without their attributes).
fn visible(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for ch in html.chars() {
        match ch {
            '<' => tag = true,
            '>' if tag => {
                tag = false;
                out.push(' ');
            }
            _ if !tag => out.push(ch),
            _ => {}
        }
    }
    out
}

#[test]
fn no_rendered_console_page_shows_an_iso_time() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let mut v = full(&lines, &kinds);
    v.new_run = timeline::NewRun {
        hydrate: Some(imports::StartForm {
            account: "backblaze:home-a".into(),
            bucket: "photos-a".into(),
            ..Default::default()
        }),
        rate: None,
        import: None,
    };
    let body = page(&v).body();
    // The times are there, as `<time>`s with their moment in an attribute.
    assert!(body.contains("<time datetime=\"20") && iso_in(&body).is_some());
    let peer = peer_with_runs();
    let (_, j) = body_of(&peers_view(std::slice::from_ref(&peer), NOW));
    let mut pages = vec![("page", body.clone())];
    for k in ["waiting", "running", "past", "forms", "secrets", "html"] {
        pages.push((k, j[k].as_str().unwrap_or("").to_owned()));
    }
    pages.push((
        "peer run",
        j["runs"]["home-b"]["r-1"].as_str().unwrap().to_owned(),
    ));
    pages.push((
        "past page",
        body_of(&timeline::past_view("home-a", &v.past, NOW)).0,
    ));
    pages.push(("run", imports::run_section(&live(), None, NOW)));
    pages.push(("ended run", imports::run_section(&ended(), None, NOW)));
    pages.push((
        "import",
        copies::copy_section(
            &copy("c-live", "copying"),
            &copies::CopyDetail::default(),
            NOW,
        ),
    ));
    let space = SpaceView {
        space: "home-a",
        mint_key: true,
        account_read_ms: Some(NOW - 3 * 24 * 60 * MIN),
        mail: (3, false),
        runtime: "0.4.1",
        console: "on",
        site: None,
        now_ms: NOW,
    };
    pages.push(("space", space_section(&space)));
    for (name, html) in pages {
        let text = visible(&html);
        assert_eq!(iso_in(&text), None, "{name}: {text}");
    }
}

#[test]
fn new_run_replaces_the_hydrations_view_and_old_links_open_proposals() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let mut v = full(&lines, &kinds);
    let source = copies::SourceView {
        account: "backblaze:home-a".into(),
        endpoint: "https://s3.example.test".into(),
        bucket: "photos-a".into(),
        prefix: String::new(),
        max_minutes: 60,
    };
    v.new_run = timeline::NewRun {
        hydrate: Some(imports::StartForm {
            account: "backblaze:home-a".into(),
            endpoint: "https://s3.example.test".into(),
            bucket: "photos-a".into(),
            ..Default::default()
        }),
        rate: None,
        import: Some(Ok(&source)),
    };
    let body = page(&v).body();
    // No Hydrations or Imports view: Proposals and Settings only.
    for gone in [
        "id=\"view-hydrations\"",
        "id=\"view-imports\"",
        "<main id=\"hydrations\"",
        "<main id=\"imports\"",
    ] {
        assert!(!body.contains(gone), "{gone}");
    }
    // New run sits with Running now: a hydration or an import of this space, the source read
    // only, Check and Propose; the choice is the script's.
    let (_, running, _) = sections(&body);
    assert!(running.contains("<details id=\"new-run\" class=\"sheet\"><summary class=\"btn btn-primary\">New run</summary>"));
    assert!(running.contains("<p class=\"row choose\" hidden>"));
    assert!(running.contains(
        "<div class=\"new-form\" data-new-kind=\"hydration\" data-new-space=\"home-a\">"
    ));
    assert!(
        running.contains(
            "<div class=\"new-form\" data-new-kind=\"import\" data-new-space=\"home-a\">"
        )
    );
    assert!(
        running.contains("id=\"run-check\">Check</button>")
            && running.contains(">Propose</button>")
    );
    let form = &running[running.find("data-new-kind=\"hydration\"").unwrap()
        ..running.find("data-new-kind=\"import\"").unwrap()];
    assert!(
        form.contains("value=\"photos-a\"") && form.contains("readonly"),
        "{form}"
    );
    assert!(running.contains("<p class=\"empty\" id=\"new-run-none\" hidden>"));
    // Nothing selected: said so.
    let none = page(&view(vec![], vec![], 0)).body();
    assert!(none.contains("<p class=\"empty\" id=\"new-run-none\">"));
    // An old link to a run opens Proposals and that run.
    for s in [
        "h.startsWith(\"#hydrations/\")",
        "h.startsWith(\"#imports/\")",
        "#run-focus",
        "j.runs[at.space]",
    ] {
        assert!(SCRIPT.contains(s) || body.contains(s), "{s}");
    }
    assert!(body.contains("<section id=\"run-focus\" class=\"focus\" hidden"));
    // Times are said again in the viewer's zone, once a minute.
    assert!(SCRIPT.contains("setInterval(() => rewrite(), MIN)"));
    assert!(SCRIPT.contains("time[datetime]"));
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
    let view = |peers: &[PeerRead]| {
        let (_, j) = body_of(&peers_view(peers, NOW));
        format!(
            "{}{}",
            j["proposers"]["rows"].as_str().unwrap(),
            j["proposers"]["issue"].as_str().unwrap()
        )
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
    assert!(body.contains("<td><code>3f1c0e6b2a9d</code></td><td>&lt;laptop&gt;</td>"));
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
        body.contains("by claude &lt;bot&gt; (dea7f4ebe1e6); expires"),
        "{body}"
    );
}

/// An hour's reads under a read grant (`buckets.read`, plan.md Q) is a Past item of its own
/// kind, escaped, filtered as `reads`; a read grant's Revoke posts to the read routes.
#[test]
fn an_hour_s_reads_under_a_read_grant_join_past_activity() {
    let lines = lines();
    let kinds = vec!["create".to_owned()];
    let mut v = full(&lines, &kinds);
    v.past.items.insert(
        0,
        timeline::PastItem {
            at_ms: NOW - 2 * 60 * MIN,
            item: timeline::Past::Reads(timeline::ReadsRow {
                grant: "read-1",
                key: "a2f2545dfc56",
                bucket: "photos<a>",
                words: "listed 3 pages and read 2 KiB".into(),
            }),
        },
    );
    v.past.total += 1;
    let body = page(&v).body();
    let (_, _, past) = sections(&body);
    assert!(
        past.contains(
            "<details class=\"item past-item\" data-space=\"home-a\" data-kind=\"reads\""
        )
    );
    assert!(past.contains(
        "Key <code>a2f2545dfc56</code> listed 3 pages and read 2 KiB from <code>photos&lt;a&gt;</code>"
    ));
    assert!(past.contains("Under read grant <code>read-1</code>"));
    assert!(!past.contains("photos<a>"));
    assert!(body.contains("data-filter-kind=\"reads\" aria-pressed=\"false\">Reads"));
    assert!(SCRIPT.contains("on(\"[data-read-revoke]\""));
    assert!(
        SCRIPT.contains("\"/_pigeon/console/buckets/revoke\", { grant: el.dataset.readRevoke }")
    );
}
