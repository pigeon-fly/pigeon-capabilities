//! The contract's fixtures, `fixtures/contract/`: what a client is sent, as the Swift app's
//! tests decode it (docs/apps.md). Each is exactly what these types write; the panel is drawn
//! from blocks and answers here, and the page draws the same values.

// The test reads the fixtures from disk, as `pigeon-testing` does.
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::path::Path;

use pigeon_kit::console::{Block, parse};
use pigeon_kit::{Problem, Problems};
use pigeon_web_blocks::data::render_console;
use pigeon_web_console::contract::{
    Answer, ApprovalBegin, Area, Card, Cards, Drawn, Manifest, PanelRead, PanelRef, SpaceEntry,
    SpaceRef, VERSION, draw, drawn_problems, html, panel_id,
};
use pigeon_web_console::{codes, reads};
use serde::Serialize;
use serde_json::{Value, json};

/// 2026-12-04T10:00:00Z.
const NOW: i64 = 1_796_378_400_000;

fn fixture<T: Serialize>(name: &str, answer: &Answer<T>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/contract")
        .join(name);
    let mut want = serde_json::to_string_pretty(answer).expect("json");
    want.push('\n');
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(have, want, "{} is not what is sent now", path.display());
}

/// Every type of block, by the schema a capability writes.
const PANEL: &str = r#"
[[panel]]
area = "transfers"
title = "Every block"

[[panel.block]]
type = "stat"
field = "bytes"
label = "Stored"
format = "bytes"
source = { tool = "example.status" }

[[panel.block]]
type = "status"
field = "state"
label = "Application key"
detail = "why"
source = { tool = "example.status" }

[[panel.block]]
type = "table"
rows = "runs"
columns = [
  { field = "source", label = "From", format = "code" },
  { field = "state", label = "State", format = "state" },
  { field = "messages", label = "Messages", format = "count" },
  { field = "at", label = "Started", format = "ago" },
  { field = "page", label = "Page", format = "link" },
]
source = { tool = "example.status" }

[[panel.block]]
type = "table"
rows = "none"
columns = [{ field = "source", label = "From" }]
empty = "No imports yet."
source = { tool = "example.status" }

[[panel.block]]
type = "list"
items = "zones"
title = "name"
detail = "use"
source = { tool = "example.status" }

[[panel.block]]
type = "keyvalue"
rows = [
  { field = "last", label = "Last run", format = "time" },
  { field = "took", label = "Took", format = "duration" },
  { field = "spend", label = "Spent", format = "money" },
  { field = "whole", label = "Whole", format = "bool" },
  { field = "nothing", label = "Next" },
]
source = { tool = "example.status" }

[[panel.block]]
type = "diff"
before = "was"
after = "is"
source = { tool = "example.status" }

[[panel.block]]
type = "chart"
series = "days"
x = "day"
y = "usd"
kind = "bar"
format = "money"
source = { tool = "example.status" }

[[panel.block]]
type = "timeline"
items = "events"
source = { tool = "example.status" }
"#;

fn answer() -> Value {
    json!({
        "bytes": 1_610_612_736_i64,
        "state": "expires_soon",
        "why": "It expires in 9 days.",
        "runs": [
            {"source": "user@example.test", "state": "running", "messages": 12034,
             "at": "2026-12-04T09:48:00Z", "page": "https://example.test/runs/1"},
            {"source": "archive", "state": "failed", "page": "/runs/2"},
            {"source": "notes", "state": "draft", "messages": 3, "page": "javascript:alert(1)"},
        ],
        "none": [],
        "zones": [
            {"name": "example.test", "use": "the site and mail"},
            {"name": "example.org", "use": "a redirect"},
        ],
        "last": "2026-12-04T09:48:00Z",
        "took": 5_400_000,
        "spend": 4.5,
        "whole": true,
        "was": "title = \"Home\"",
        "is": "title = \"Home A\"",
        "days": [{"day": "2026-12-01", "usd": 1.5}, {"day": "2026-12-02", "usd": 3}],
        "events": [
            {"track": "log", "colour": "accent", "label": "Imported 12,034 messages",
             "sublabel": "from archive", "from": {"year": 2026, "month": 12, "day": 4}},
            {"track": "log", "colour": "accent", "label": "Made", "from": {"year": 2025, "month": 3}},
        ],
    })
}

fn blocks() -> Vec<Block> {
    parse("panel", PANEL).expect("a schema").panels[0]
        .blocks
        .clone()
}

fn not_read() -> Problems {
    Problems::one(Problem::error(
        codes::READ,
        "the console does not read example.other in home-a",
    ))
}

#[test]
fn a_panel_with_every_block() {
    let mut drawn: Vec<Drawn> = blocks().iter().map(|b| draw(b, &answer(), NOW)).collect();
    drawn.push(drawn_problems(&not_read()));
    let types: BTreeSet<String> = drawn
        .iter()
        .map(|d| {
            let j = serde_json::to_value(d).expect("json");
            j["type"].as_str().expect("a type").to_owned()
        })
        .collect();
    assert_eq!(
        types,
        [
            "stat", "status", "table", "list", "keyvalue", "diff", "chart", "timeline", "problems"
        ]
        .map(str::to_owned)
        .into(),
        "the fixture shows every type of block"
    );
    let text = serde_json::to_string(&drawn).expect("json");
    assert!(!text.contains("\"href\":\"javascript"));
    fixture(
        "panel_read.json",
        &Answer::Ok(PanelRead {
            space: "home-a".into(),
            panel: panel_id("example", "Every block"),
            at_ms: NOW,
            blocks: drawn,
        }),
    );
}

#[test]
fn the_other_answers() {
    let home = |via: &str| SpaceEntry {
        id: "home-a".into(),
        title: "Home A".into(),
        via: via.into(),
    };
    let panel =
        |capability: &str, title: &str, description: &str, propose: Option<&str>| PanelRef {
            id: panel_id(capability, title),
            title: title.into(),
            description: description.into(),
            propose: propose.map(str::to_owned),
        };
    fixture(
        "manifest.json",
        &Answer::Ok(Manifest {
            contract: VERSION,
            space: SpaceRef {
                id: "home-a".into(),
                title: "Home A".into(),
            },
            spaces: vec![home("this console")],
            areas: vec![
                Area {
                    id: "spaces".into(),
                    title: "Spaces".into(),
                    panels: vec![panel(
                        "spaces",
                        "The record",
                        "What this space is.",
                        Some("pigeon spaces set --space <space>"),
                    )],
                },
                Area {
                    id: "email".into(),
                    title: "Email".into(),
                    panels: vec![panel("email.receive", "Receiving", "", None)],
                },
            ],
            waiting: 2,
        }),
    );
    let card = |id: &str, title: &str, lines: &[&str], digest: &str| Card {
        id: id.into(),
        space: "home-a".into(),
        title: title.into(),
        lines: lines.iter().map(|l| (*l).to_owned()).collect(),
        digest: digest.repeat(32),
        status: "waiting".into(),
        asked_by: "laptop".into(),
        asked_ms: NOW - 60_000,
        expires_ms: NOW + 86_400_000,
    };
    fixture(
        "approvals.json",
        &Answer::Ok(Cards {
            cards: vec![
                card(
                    "p-20261204-0958-1a2b",
                    "Bring home-a to its record",
                    &["create r2 bucket home-a-mail", "note nothing is deleted"],
                    "ab",
                ),
                card(
                    "p-20261204-0959-3c4d",
                    "Start an import",
                    &["change up to 1,000 objects"],
                    "cd",
                ),
            ],
        }),
    );
    fixture(
        "begin.json",
        &Answer::Ok(ApprovalBegin {
            challenge: "c3ludGhldGljLWNoYWxsZW5nZS1mb3ItdGVzdHMtb25seQ".into(),
            rp_id: "home-a.example.test".into(),
            allow: vec!["Y3JlZC1h".into(), "Y3JlZC1i".into()],
            digest: "ab".repeat(32),
        }),
    );
    let mut p = not_read();
    p.push(Problem::error(codes::SIGN_IN, "Sign in again."));
    fixture("problems.json", &Answer::<Cards>::problems(&p));
}

/// The page draws the contract's values as it draws the answer's: every console fixture of
/// `web.blocks`, and every block above.
#[test]
fn the_page_and_the_contract_agree() {
    let mut cases: Vec<(String, Block, Value, i64)> = blocks()
        .into_iter()
        .map(|b| (format!("{b:?}"), b, answer(), NOW))
        .collect();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../blocks/fixtures/tools");
    let mut found = 0;
    for e in std::fs::read_dir(dir).expect("the fixtures") {
        let path = e.expect("a file").path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !name.starts_with("console-") {
            continue;
        }
        let toml: Value =
            toml::from_str(&std::fs::read_to_string(&path).expect("text")).expect("toml");
        let input = &toml["input"];
        cases.push((
            name,
            serde_json::from_value(input["block"].clone()).expect("a block"),
            input["answer"].clone(),
            input["now_ms"].as_i64().unwrap_or(NOW),
        ));
        found += 1;
    }
    assert!(found >= 5);
    for (name, block, answer, now) in &cases {
        let page = render_console(block, answer, Some(*now));
        let sent = html(&draw(block, answer, *now));
        if matches!(block, Block::Timeline { .. }) {
            // The page's timeline has its own markup (tracks, bars): the words are the same.
            for w in ["Imported 12,034 messages", "from archive", "Made"] {
                assert!(page.contains(w) && sent.contains(w), "{w}");
            }
            continue;
        }
        assert_eq!(page, sent, "{name}");
    }
    let p = not_read();
    assert_eq!(
        reads::render(&cases[0].1, Err(&p), NOW),
        html(&drawn_problems(&p))
    );
}
