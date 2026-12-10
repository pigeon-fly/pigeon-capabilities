//! Numbers as a chart writes them.

use serde::{Deserialize, Serialize};

/// How a chart writes its values: on the axis, in hover cards, the headline and the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// `1,234`, `12.5`: at most two decimals, thousands grouped.
    #[default]
    Count,
    /// `+23`, `-4`, `0`: a change; a hover card adds "since" the first row's `x`.
    Signed,
    /// `12.5%`: the values are percentages already (`12.5` is 12.5%, not 1250%).
    Percent,
}

impl Format {
    /// `v` in this format.
    pub fn write(self, v: f64) -> String {
        match self {
            Format::Count => count(v),
            Format::Signed => signed(v),
            Format::Percent => format!("{}%", count(v)),
        }
    }

    /// A difference between two values in this format: always signed (`+122`, `-3.5%`).
    pub fn delta(self, v: f64) -> String {
        match self {
            Format::Percent => format!("{}%", signed(v)),
            _ => signed(v),
        }
    }
}

/// `v` rounded to two decimals, without trailing zeros, and never `-0`.
pub fn short(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    };
    if s == "-0" { "0".into() } else { s }
}

/// `v` as [`short`], its whole part grouped in thousands: `1,234.5`.
pub fn count(v: f64) -> String {
    let s = short(v);
    let (sign, rest) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s.as_str()),
    };
    let (whole, frac) = match rest.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (rest, None),
    };
    let mut out = String::from(sign);
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// `v` as [`count`] with its sign: `+23`, `-4`, and `0` with none.
pub fn signed(v: f64) -> String {
    let s = count(v);
    if s == "0" || s.starts_with('-') {
        s
    } else {
        format!("+{s}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_short() {
        assert_eq!(short(155.0), "155");
        assert_eq!(short(0.1 + 0.2), "0.3");
        assert_eq!(short(-0.001), "0");
        assert_eq!(count(1234567.25), "1,234,567.25");
        assert_eq!(count(-1234.0), "-1,234");
        assert_eq!(signed(23.0), "+23");
        assert_eq!(signed(0.0), "0");
        assert_eq!(signed(-4.5), "-4.5");
        assert_eq!(Format::Percent.write(12.5), "12.5%");
        assert_eq!(Format::Percent.delta(2.0), "+2%");
        assert_eq!(Format::Count.delta(-3.0), "-3");
    }
}
