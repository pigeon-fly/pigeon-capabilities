//! A chart's rows: read from CSV ([`csv`]), checked against the spec ([`check`]), ready to draw
//! ([`Chart`]).

use pigeon_kit::problem::{Problem, Problems};

use crate::codes;
use crate::spec::{Headline, Rows, Spec};

/// The most rows a chart draws; beyond that, it belongs in a page block with a summary.
pub const MAX_ROWS: usize = 400;

/// Where a source file lives, under the repository: `content/` and the spec's `source`.
pub const CONTENT: &str = "content/";

/// One row: its name on the x axis and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub x: String,
    pub y: f64,
}

/// A spec and its rows, checked: what [`crate::render`] draws.
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub spec: Spec,
    pub points: Vec<Point>,
}

impl Chart {
    /// A chart from rows the caller has already: a page block's data, say. Checks what does
    /// not depend on where the rows came from: `web.charts.empty` (none, or more than
    /// [`MAX_ROWS`]) and `web.charts.note` (a marker, tick or delta naming an `x` the rows
    /// lack; zones not ascending, or more than four). `spec.rows` is not read.
    pub fn new(spec: Spec, points: Vec<Point>) -> Result<Chart, Problems> {
        let mut problems = Problems::new();
        if points.is_empty() {
            problems.push(
                Problem::error(codes::EMPTY, "the chart has no rows").at_file(
                    "",
                    spec.lines.data.max(spec.lines.source),
                    0,
                ),
            );
        } else if points.len() > MAX_ROWS {
            problems.push(
                Problem::error(
                    codes::EMPTY,
                    format!(
                        "the chart has {} rows, more than {MAX_ROWS}: draw a summary of them instead",
                        points.len()
                    ),
                )
                .at_file("", spec.lines.data.max(spec.lines.source), 0)
                .with("rows", points.len())
                .with("max", MAX_ROWS),
            );
        }
        if problems.is_empty() {
            let has = |x: &str| points.iter().any(|p| p.x == x);
            let lines = &spec.lines;
            let mut lacks = |what: String, x: &str, line: u32| {
                problems.push(
                    Problem::error(
                        codes::NOTE,
                        format!("{what} names `{x}`, which no row's `{}` is", spec.x),
                    )
                    .at_file("", line, 0),
                );
            };
            for (i, m) in spec.markers.iter().enumerate() {
                if !has(&m.at) {
                    lacks(
                        format!("marker `{}`", m.label),
                        &m.at,
                        lines.markers.get(i).copied().unwrap_or(0),
                    );
                }
            }
            for t in &spec.ticks {
                if !has(t) {
                    lacks("a tick".into(), t, lines.ticks);
                }
            }
            if let Some(Headline::Delta { from, to, .. }) = &spec.headline {
                for x in [from, to] {
                    if !has(x) {
                        lacks("the headline's delta".into(), x, lines.headline);
                    }
                }
            }
        }
        if spec.zones.len() > 4 {
            problems.push(
                Problem::error(
                    codes::NOTE,
                    format!(
                        "zones has {} thresholds; up to four make five steps of the accent",
                        spec.zones.len()
                    ),
                )
                .at_file("", spec.lines.zones, 0),
            );
        } else if spec.zones.windows(2).any(|w| w[0] >= w[1]) {
            problems.push(
                Problem::error(
                    codes::NOTE,
                    "zones are thresholds, each higher than the one before",
                )
                .at_file("", spec.lines.zones, 0),
            );
        }
        problems.into_result(Chart { spec, points })
    }
}

/// A CSV row: the line (from 1) it starts on, and its cells.
pub type CsvRow = (u32, Vec<String>);

/// A CSV text's header and rows, each row with the line it starts on. Cells are trimmed;
/// `"…"` quotes a cell (with `""` for a quote, and commas or line breaks in it); blank lines
/// are skipped. The only problem is a quote left open, as `(line, message)`.
pub fn csv(text: &str) -> Result<Vec<CsvRow>, (u32, String)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut line = 1u32;
    let mut start = 1u32;
    let mut chars = text.chars().peekable();
    let end_cell = |cell: &mut String, was_quoted: &mut bool, row: &mut Vec<String>| {
        let c = std::mem::take(cell);
        row.push(if *was_quoted { c } else { c.trim().to_string() });
        *was_quoted = false;
    };
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    cell.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    cell.push('\n');
                }
                c => cell.push(c),
            }
            continue;
        }
        match c {
            '"' if cell.trim().is_empty() => {
                cell.clear();
                quoted = true;
                was_quoted = true;
            }
            ',' => end_cell(&mut cell, &mut was_quoted, &mut row),
            '\r' => {}
            '\n' => {
                end_cell(&mut cell, &mut was_quoted, &mut row);
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push((start, std::mem::take(&mut row)));
                }
                row.clear();
                line += 1;
                start = line;
            }
            c if was_quoted => {
                if !c.is_whitespace() {
                    cell.push(c);
                }
            }
            c => cell.push(c),
        }
    }
    if quoted {
        return Err((start, "a quoted cell is not closed".into()));
    }
    if !cell.is_empty() || !row.is_empty() || was_quoted {
        end_cell(&mut cell, &mut was_quoted, &mut row);
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push((start, row));
        }
    }
    Ok(rows)
}

/// Whether `source` is a `.csv` file's path under `content/`: relative, `/`-separated, no
/// empty, `.` or `..` part.
pub fn is_source_path(source: &str) -> bool {
    !source.is_empty()
        && !source.contains('\\')
        && source.ends_with(".csv")
        && source
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Checks a spec against its rows: from `data`, or from the file `source` names, which `file`
/// gives by its repository path (`content/` + `source`). Problems: `web.charts.source` (not a
/// `.csv` path under `content/`, or no such file), `web.charts.field` (`x` or `y` names no
/// column, a row with the wrong number of cells, a `y` cell that is not a number) and those of
/// [`Chart::new`]. A problem in inline data is at its line of the fence's body (an empty path);
/// one in a source file is at the file's path and line.
pub fn check<'a>(spec: &Spec, file: impl Fn(&str) -> Option<&'a str>) -> Result<Chart, Problems> {
    let (text, path, first) = match &spec.rows {
        Rows::Data(text) => (text.as_str(), String::new(), spec.lines.data.max(1)),
        Rows::Source(source) => {
            let at = spec.lines.source;
            if !is_source_path(source) {
                return Err(Problems::one(
                    Problem::error(
                        codes::SOURCE,
                        format!(
                            "source `{source}` is not a .csv file under content/: write its path from there, as `charts/<name>.csv`"
                        ),
                    )
                    .at_file("", at, 0),
                ));
            }
            let path = format!("{CONTENT}{source}");
            let Some(text) = file(&path) else {
                return Err(Problems::one(
                    Problem::error(
                        codes::SOURCE,
                        format!("source `{source}`: the site has no file {path}"),
                    )
                    .at_file("", at, 0),
                ));
            };
            (text, path, 1)
        }
    };
    let here = |line: u32| line + first - 1;
    let rows = csv(text).map_err(|(line, message)| {
        Problems::one(Problem::error(codes::FIELD, message).at_file(path.clone(), here(line), 0))
    })?;
    let Some(((_, header), body)) = rows.split_first() else {
        return Err(Problems::one(
            Problem::error(
                codes::EMPTY,
                "the chart's rows are empty: not even a header",
            )
            .at_file(path.clone(), here(1), 0),
        ));
    };
    let mut problems = Problems::new();
    // A column the header lacks is the spec's mistake: at its `x` or `y` line.
    let column = |name: &str, line: u32, problems: &mut Problems| {
        let at = header.iter().position(|h| h == name);
        if at.is_none() {
            problems.push(
                Problem::error(
                    codes::FIELD,
                    format!(
                        "no column is named `{name}`; the columns are {}",
                        header
                            .iter()
                            .map(|h| format!("`{h}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
                .at_file("", line, 0),
            );
        }
        at
    };
    let xi = column(&spec.x, spec.lines.x, &mut problems);
    let yi = column(&spec.y, spec.lines.y, &mut problems);
    let (Some(xi), Some(yi)) = (xi, yi) else {
        return Err(problems);
    };
    let mut points = Vec::with_capacity(body.len());
    for (line, cells) in body {
        if cells.len() != header.len() {
            problems.push(
                Problem::error(
                    codes::FIELD,
                    format!(
                        "this row has {} cells; the header has {}",
                        cells.len(),
                        header.len()
                    ),
                )
                .at_file(path.clone(), here(*line), 0),
            );
            continue;
        }
        let (x, raw) = (&cells[xi], &cells[yi]);
        match raw.parse::<f64>() {
            Ok(y) if y.is_finite() => points.push(Point { x: x.clone(), y }),
            _ => problems.push(
                Problem::error(
                    codes::FIELD,
                    format!("`{}` of `{x}` is `{raw}`, not a number", spec.y),
                )
                .at_file(path.clone(), here(*line), 0),
            ),
        }
    }
    problems.check()?;
    Chart::new(spec.clone(), points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_reads_quotes_and_skips_blank_lines() {
        let rows = csv("a, b\n\n\"x, \"\"y\"\"\",2\r\nlast,3").expect("reads");
        assert_eq!(
            rows,
            vec![
                (1, vec!["a".to_string(), "b".to_string()]),
                (3, vec!["x, \"y\"".to_string(), "2".to_string()]),
                (4, vec!["last".to_string(), "3".to_string()]),
            ]
        );
        assert_eq!(
            csv("a\n\"open\n"),
            Err((2, "a quoted cell is not closed".into()))
        );
    }

    #[test]
    fn source_paths_stay_under_content() {
        assert!(is_source_path("charts/visits.csv"));
        for bad in [
            "/charts/a.csv",
            "../a.csv",
            "charts//a.csv",
            "charts/a.md",
            "",
            "a\\b.csv",
        ] {
            assert!(!is_source_path(bad), "{bad}");
        }
    }
}
