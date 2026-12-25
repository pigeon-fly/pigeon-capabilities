//! `contract.toml` is the contract's types: what the Swift generator reads is what these types
//! write (docs/apps.md), and its colours are the page's.

use std::collections::BTreeSet;

use pigeon_web_console::contract::*;
use pigeon_web_console::host::STYLE;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    tones: Vec<String>,
    drawn: Vec<(String, String)>,
    shape: Vec<Shape>,
    look: Look,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    name: String,
    fields: Vec<(String, String)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Look {
    colours: Vec<(String, String, String, String)>,
    radius: u16,
    radius_small: u16,
    spacing: std::collections::BTreeMap<String, u16>,
}

fn file() -> File {
    toml::from_str(include_str!("../contract.toml")).expect("contract.toml")
}

const TONES: [Tone; 5] = [Tone::Ok, Tone::Warn, Tone::Bad, Tone::Info, Tone::Muted];

fn v(text: &str) -> Value {
    Value {
        text: text.into(),
        ..Value::default()
    }
}
fn full_value() -> Value {
    Value {
        text: "running".into(),
        tone: Some(Tone::Info),
        href: Some("https://example.test/".into()),
        at_ms: Some(1),
        code: true,
    }
}

/// Every shape by name, with every field and with only those it must have.
fn samples() -> Vec<(&'static str, Json, Json)> {
    fn pair<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
        name: &'static str,
        full: T,
        sparse: T,
    ) -> (&'static str, Json, Json) {
        let to = |t: T| {
            let j = serde_json::to_value(&t).expect("json");
            assert_eq!(
                serde_json::from_value::<T>(j.clone()).expect("back"),
                t,
                "{name}"
            );
            j
        };
        (name, to(full), to(sparse))
    }
    fn same<T: Clone + Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
        name: &'static str,
        t: T,
    ) -> (&'static str, Json, Json) {
        pair(name, t.clone(), t)
    }
    let problem = Said {
        code: "web.console.read".into(),
        message: "Not read here.".into(),
    };
    let panel = PanelRef {
        id: "spaces/the-record".into(),
        title: "The record".into(),
        description: "What it is.".into(),
        propose: Some("spaces.set".into()),
    };
    let area = Area {
        id: "spaces".into(),
        title: "Spaces".into(),
        panels: vec![panel.clone()],
    };
    let here = SpaceRef {
        id: "home-a".into(),
        title: "Home A".into(),
    };
    let entry = SpaceEntry {
        id: "home-a".into(),
        title: "Home A".into(),
        via: "this console".into(),
    };
    let card = Card {
        id: "p-1".into(),
        space: "home-a".into(),
        title: "A change".into(),
        lines: vec!["create a bucket".into()],
        digest: "ab".into(),
        status: "open".into(),
        asked_by: "laptop".into(),
        asked_ms: 1,
        expires_ms: 2,
    };
    let item = ListItem {
        title: v("a"),
        detail: Some(v("b")),
    };
    let event = TimelineItem {
        at_ms: Some(1),
        title: "a".into(),
        detail: Some("b".into()),
    };
    let row = KeyValueRow {
        label: "a".into(),
        value: v("b"),
    };
    let column = TableColumn {
        label: "a".into(),
        numeric: true,
    };
    let point = ChartPoint {
        x: "a".into(),
        y: 1.5,
        label: "1.5".into(),
    };
    vec![
        same("Problem", problem.clone()),
        same("SpaceRef", here.clone()),
        same("SpaceEntry", entry.clone()),
        pair(
            "PanelRef",
            panel.clone(),
            PanelRef {
                propose: None,
                ..panel
            },
        ),
        same("Area", area.clone()),
        same(
            "Manifest",
            Manifest {
                contract: VERSION,
                space: here,
                spaces: vec![entry],
                areas: vec![area],
                waiting: 1,
            },
        ),
        same(
            "PanelRead",
            PanelRead {
                space: "home-a".into(),
                panel: "p".into(),
                at_ms: 1,
                blocks: vec![Drawn::Diff(Diff {
                    before: "a".into(),
                    after: "b".into(),
                })],
            },
        ),
        pair("Value", full_value(), v("a")),
        same(
            "Stat",
            Stat {
                label: "a".into(),
                value: v("b"),
            },
        ),
        pair(
            "Status",
            Status {
                label: "a".into(),
                value: v("b"),
                detail: Some(v("c")),
            },
            Status {
                label: "a".into(),
                value: v("b"),
                detail: None,
            },
        ),
        same("TableColumn", column.clone()),
        same(
            "Table",
            Table {
                columns: vec![column],
                rows: vec![vec![v("a")]],
                empty: "Nothing yet.".into(),
            },
        ),
        pair(
            "ListItem",
            item.clone(),
            ListItem {
                detail: None,
                ..item.clone()
            },
        ),
        same(
            "List",
            List {
                items: vec![item],
                empty: "Nothing yet.".into(),
            },
        ),
        same("KeyValueRow", row.clone()),
        same("KeyValue", KeyValue { rows: vec![row] }),
        same(
            "Diff",
            Diff {
                before: "a".into(),
                after: "b".into(),
            },
        ),
        same("ChartPoint", point.clone()),
        same(
            "Chart",
            Chart {
                kind: ChartKind::Bar,
                points: vec![point],
            },
        ),
        pair(
            "TimelineItem",
            event.clone(),
            TimelineItem {
                at_ms: None,
                detail: None,
                ..event.clone()
            },
        ),
        same("Timeline", Timeline { items: vec![event] }),
        same(
            "ProblemList",
            ProblemList {
                items: vec![problem],
            },
        ),
        same("Card", card.clone()),
        same("Cards", Cards { cards: vec![card] }),
        same(
            "ApprovalBegin",
            ApprovalBegin {
                challenge: "c".into(),
                rp_id: "example.test".into(),
                allow: vec!["cred-a".into()],
                digest: "ab".into(),
            },
        ),
        same(
            "Decided",
            Decided {
                status: "approved".into(),
            },
        ),
        same("Registered", Registered { registered: true }),
    ]
}

/// Whether `j` is what a field of type `kind` holds.
fn fits(f: &File, kind: &str, j: &Json) -> bool {
    if let Some(of) = kind.strip_prefix('[').and_then(|k| k.strip_suffix(']')) {
        return j
            .as_array()
            .is_some_and(|a| a.iter().all(|j| fits(f, of, j)));
    }
    match kind {
        "text" => j.is_string(),
        "bool" => j.is_boolean(),
        "count" => j.is_u64(),
        "ms" => j.is_i64(),
        "number" => j.is_f64(),
        "tone" => f.tones.iter().any(|t| *j == json!(t)),
        "block" => f
            .drawn
            .iter()
            .find(|(t, _)| j["type"] == *t)
            .is_some_and(|(_, shape)| {
                let mut j = j.clone();
                j.as_object_mut().expect("an object").remove("type");
                shaped(f, shape, &j)
            }),
        shape => shaped(f, shape, j),
    }
}

/// Whether `j` has shape `name`: each field it must have, and none the file lacks.
fn shaped(f: &File, name: &str, j: &Json) -> bool {
    let shape = f.shape.iter().find(|s| s.name == name).expect(name);
    let Some(o) = j.as_object() else { return false };
    o.keys()
        .all(|k| shape.fields.iter().any(|(key, _)| key == k))
        && shape.fields.iter().all(|(key, kind)| match o.get(key) {
            Some(j) => fits(f, kind.trim_end_matches('?'), j),
            None => kind.ends_with('?'),
        })
}

#[test]
fn the_file_is_the_types() {
    let f = file();
    assert_eq!(f.version, VERSION);
    assert_eq!(
        TONES
            .map(|t| serde_json::to_value(t).expect("json"))
            .to_vec(),
        f.tones.iter().map(|t| json!(t)).collect::<Vec<_>>()
    );
    let samples = samples();
    let of: BTreeSet<&str> = samples.iter().map(|s| s.0).collect();
    assert_eq!(of, f.shape.iter().map(|s| s.name.as_str()).collect());
    assert_eq!(samples.len(), f.shape.len(), "a shape is there twice");
    for (name, full, sparse) in &samples {
        assert!(shaped(&f, name, full), "{name}: {full}");
        let shape = f.shape.iter().find(|s| s.name == *name).expect(name);
        let keys = |j: &Json| -> BTreeSet<String> {
            j.as_object().expect("an object").keys().cloned().collect()
        };
        let fields = |optional: bool| -> BTreeSet<String> {
            shape
                .fields
                .iter()
                .filter(|(_, k)| optional || !k.ends_with('?'))
                .map(|(key, _)| key.clone())
                .collect()
        };
        assert_eq!(keys(full), fields(true), "{name}");
        assert_eq!(keys(sparse), fields(false), "{name}");
    }
}

#[test]
fn every_block_type_has_its_tag() {
    let f = file();
    let e = String::new;
    let every = [
        Drawn::Stat(Stat {
            label: e(),
            value: v(""),
        }),
        Drawn::Status(Status {
            label: e(),
            value: v(""),
            detail: None,
        }),
        Drawn::Table(Table {
            columns: vec![],
            rows: vec![],
            empty: e(),
        }),
        Drawn::List(List {
            items: vec![],
            empty: e(),
        }),
        Drawn::KeyValue(KeyValue { rows: vec![] }),
        Drawn::Diff(Diff {
            before: e(),
            after: e(),
        }),
        Drawn::Chart(Chart {
            kind: ChartKind::Line,
            points: vec![],
        }),
        Drawn::Timeline(Timeline { items: vec![] }),
        Drawn::Problems(ProblemList { items: vec![] }),
    ];
    // A new variant fails to compile here, then the lengths fail until it is in both.
    for d in &every {
        match d {
            Drawn::Stat(_)
            | Drawn::Status(_)
            | Drawn::Table(_)
            | Drawn::List(_)
            | Drawn::KeyValue(_)
            | Drawn::Diff(_)
            | Drawn::Chart(_)
            | Drawn::Timeline(_)
            | Drawn::Problems(_) => {}
        }
    }
    let tags: Vec<String> = every
        .iter()
        .map(|d| {
            let j = serde_json::to_value(d).expect("json");
            j["type"].as_str().expect("a type").to_owned()
        })
        .collect();
    assert_eq!(
        tags,
        f.drawn.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>()
    );
    assert!(fits(
        &f,
        "[block]",
        &serde_json::to_value(&every).expect("json")
    ));
}

/// The fixtures the Swift tests decode have the file's shapes too.
#[test]
fn the_fixtures_are_shaped() {
    let f = file();
    for (text, kind) in [
        (
            include_str!("../fixtures/contract/manifest.json"),
            "Manifest",
        ),
        (
            include_str!("../fixtures/contract/panel_read.json"),
            "PanelRead",
        ),
        (include_str!("../fixtures/contract/approvals.json"), "Cards"),
        (
            include_str!("../fixtures/contract/begin.json"),
            "ApprovalBegin",
        ),
    ] {
        let j: Json = serde_json::from_str(text).expect("json");
        assert!(fits(&f, kind, &j["ok"]), "{kind}");
    }
    let j: Json =
        serde_json::from_str(include_str!("../fixtures/contract/problems.json")).expect("json");
    assert!(fits(&f, "[Problem]", &j["problems"]));
}

/// A custom property's value in the page's light and dark `:root` rules.
fn property(var: &str) -> (Option<&'static str>, Option<&'static str>) {
    let (mut light, mut dark) = (None, None);
    for (at, _) in STYLE.match_indices(":root{") {
        let rule = STYLE[at + ":root{".len()..]
            .split('}')
            .next()
            .unwrap_or_default();
        let value = rule.split(';').find_map(|d| {
            d.split_once(':')
                .filter(|(k, _)| k.trim().strip_prefix("--") == Some(var))
                .map(|(_, v)| v.trim())
        });
        let slot = if STYLE[..at].ends_with("@media (prefers-color-scheme:dark){") {
            &mut dark
        } else {
            &mut light
        };
        *slot = value.or(*slot);
    }
    (light, dark)
}

#[test]
fn the_look_is_the_pages() {
    let look = file().look;
    assert!(look.colours.len() >= 10);
    for (name, var, light, dark) in &look.colours {
        assert_eq!(
            property(var),
            (Some(light.as_str()), Some(dark.as_str())),
            "{name}: `--{var}` in the page's style sheet"
        );
    }
    let px = |n: u16| format!("{n}px");
    assert_eq!(property("radius").0, Some(px(look.radius).as_str()));
    assert_eq!(
        property("radius-sm").0,
        Some(px(look.radius_small).as_str())
    );
    for (name, n) in &look.spacing {
        assert!(STYLE.contains(&px(*n)), "{name}");
    }
}
