//! `web.charts`' problem codes.

use pigeon_kit::problem::Code;

/// The spec is not TOML, has a key it does not know, a kind it cannot draw, or a value of the
/// wrong shape (`range`, `headline`).
pub const PARSE: Code = Code::new("web.charts.parse");
/// `source` is not a `.csv` file under `content/`, names a file the site lacks, or is set with
/// `data` (or neither is set).
pub const SOURCE: Code = Code::new("web.charts.source");
/// `x` or `y` names no column, a row has the wrong number of cells, or a `y` cell is not a
/// number.
pub const FIELD: Code = Code::new("web.charts.field");
/// A marker, tick or delta names an `x` the rows lack, or the zones are not ascending (or more
/// than four).
pub const NOTE: Code = Code::new("web.charts.note");
/// There are no rows, or more than [`crate::MAX_ROWS`].
pub const EMPTY: Code = Code::new("web.charts.empty");

/// Every code, with its summary, for the declaration.
pub const ALL: &[(Code, &str)] = &[
    (PARSE, "A chart's spec does not parse."),
    (
        SOURCE,
        "A chart's rows are not one CSV file under content/ or inline data.",
    ),
    (FIELD, "A chart's columns or cells do not fit its spec."),
    (
        NOTE,
        "A chart's notes name rows it lacks, or its zones do not ascend.",
    ),
    (EMPTY, "A chart has no rows, or too many."),
];
