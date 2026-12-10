//! The library's API: where problems point, the native entry, and that a chart always draws the
//! same bytes. Placeholder series only.

use pigeon_kit::problem::{Location, Problems};
use pigeon_web_charts::{
    Chart, Format, Headline, Kind, Marker, Point, STYLESHEET, Spec, check, fence, parse, relocate,
    render,
};

fn at(p: &Problems) -> Vec<(String, String, u32)> {
    p.iter()
        .map(|p| match &p.at {
            Some(Location::File { path, line, .. }) => (p.code.to_string(), path.clone(), *line),
            _ => (p.code.to_string(), String::new(), 0),
        })
        .collect()
}

const INLINE: &str = "title = \"Visits per month\"
kind = \"dots\"
x = \"month\"
y = \"visits\"
markers = [{ at = \"Jan\", label = \"Start\" }, { at = \"Jun\", label = \"Nothing\" }]
data = \"\"\"
month,visits
Jan,3
Feb,many
Mar,5
\"\"\"
";

#[test]
fn a_bad_cell_in_inline_data_is_at_its_line_of_the_fence() {
    let r = fence(INLINE, 0, |_| None);
    assert_eq!(
        at(&r.problems),
        vec![("web.charts.field".into(), String::new(), 9)]
    );
    assert!(r.html.is_empty() && r.css.is_empty());
    let moved = relocate(r.problems, "content/posts/a.md", 20);
    assert_eq!(
        at(&moved),
        vec![("web.charts.field".into(), "content/posts/a.md".into(), 28)]
    );
}

#[test]
fn a_note_naming_a_missing_row_is_at_its_marker() {
    let body = INLINE.replace("Feb,many", "Feb,4");
    let r = fence(&body, 0, |_| None);
    assert_eq!(
        at(&r.problems),
        vec![("web.charts.note".into(), String::new(), 5)]
    );
}

#[test]
fn a_bad_cell_in_a_source_file_is_at_the_file() {
    let body = "title = \"T\"\nkind = \"line\"\nx = \"d\"\ny = \"v\"\nsource = \"charts/v.csv\"\n";
    let spec = parse(body).expect("parses");
    let file = "d,v\n1,2\n\n2,x\n";
    let p = check(&spec, |path| {
        (path == "content/charts/v.csv").then_some(file)
    })
    .expect_err("not a number");
    assert_eq!(
        at(&p),
        vec![("web.charts.field".into(), "content/charts/v.csv".into(), 4)]
    );
    let p = check(&spec, |_| None).expect_err("missing");
    assert_eq!(at(&p), vec![("web.charts.source".into(), String::new(), 5)]);
    // Moving fence problems leaves a source file's alone.
    let p = check(&spec, |_| Some(file)).expect_err("not a number");
    assert_eq!(
        at(&relocate(p, "content/posts/a.md", 3)),
        vec![("web.charts.field".into(), "content/charts/v.csv".into(), 4)]
    );
}

#[test]
fn the_native_entry_draws_rows_it_is_given() {
    let mut spec = Spec::new("Requests per day", Kind::Line, "day", "requests");
    spec.format = Format::Count;
    spec.headline = Some(Headline::Delta {
        from: "Mon".into(),
        to: "Wed".into(),
        note: String::new(),
    });
    spec.markers = vec![Marker {
        at: "Tue".into(),
        label: "Deploy".into(),
    }];
    let points = ["Mon", "Tue", "Wed"]
        .iter()
        .zip([1200.0, 1350.5, 1800.0])
        .map(|(x, y)| Point { x: (*x).into(), y })
        .collect();
    let chart = Chart::new(spec.clone(), points).expect("checks");
    let a = render(&chart, 4);
    assert!(a.problems.is_empty());
    assert!(
        a.html
            .starts_with("<figure class=\"chart\" aria-labelledby=\"ch4-t\">")
    );
    assert!(
        a.html.contains("<span class=\"ch-num\">+600</span>"),
        "{}",
        a.html
    );
    assert!(a.html.contains("<td>1,350.5</td>"), "{}", a.html);
    assert!(a.css.contains(".ch4-p1{left:50%;"), "{}", a.css);
    // The same chart, the same bytes; another index, other names.
    assert_eq!(render(&chart, 4), a);
    assert!(!render(&chart, 5).html.contains("ch4-"));
    // No rows, or a marker the rows lack.
    let p = Chart::new(spec.clone(), vec![]).expect_err("empty");
    assert!(p.has("web.charts.empty"), "{p}");
    let p = Chart::new(
        spec,
        vec![Point {
            x: "Mon".into(),
            y: 1.0,
        }],
    )
    .expect_err("no Tue");
    assert!(p.has("web.charts.note"), "{p}");
}

#[test]
fn nothing_is_styled_inline_and_the_stylesheet_uses_theme_tokens() {
    let body = INLINE
        .replace("Feb,many", "Feb,4")
        .replace(", { at = \"Jun\", label = \"Nothing\" }", "");
    let r = fence(&body, 0, |_| None);
    assert!(r.problems.is_empty(), "{}", r.problems);
    assert!(!r.html.contains("style="), "{}", r.html);
    assert!(!r.html.contains("<script"), "{}", r.html);
    for line in STYLESHEET.lines() {
        assert!(!line.contains('#'), "a colour that is not a token: {line}");
    }
}
