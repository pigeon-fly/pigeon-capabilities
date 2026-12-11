//! The y axis: its bounds and the values its gridlines mark.

/// The y axis.
#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    /// The value at the bottom of the plot.
    pub lo: f64,
    /// The value at the top.
    pub hi: f64,
    /// The values a gridline marks, low to high.
    pub ticks: Vec<f64>,
}

/// About this many gaps between gridlines.
const GAPS: f64 = 4.0;

/// A round step (1, 2 or 5 times a power of ten) near `span / 4`.
pub fn step(span: f64) -> f64 {
    let raw = if span > 0.0 { span / GAPS } else { 1.0 };
    let mag = 10f64.powf(raw.log10().floor());
    let r = raw / mag;
    let nice = if r < 1.5 {
        1.0
    } else if r < 3.0 {
        2.0
    } else if r < 7.0 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

/// The axis for `values`: `range` if given, else from zero (or the lowest value, if below) to
/// the highest, each bound out to a whole step. Gridlines at each whole step within.
pub fn scale(values: &[f64], range: Option<(f64, f64)>) -> Scale {
    let (lo, hi, step) = match range {
        Some((lo, hi)) => (lo, hi, step(hi - lo)),
        None => {
            let min = values.iter().copied().fold(0.0_f64, f64::min);
            let max = values.iter().copied().fold(0.0_f64, f64::max);
            let s = step(max - min);
            let lo = (min / s).floor() * s;
            let mut hi = (max / s).ceil() * s;
            if hi <= lo {
                hi = lo + s;
            }
            (lo, hi, s)
        }
    };
    let eps = step * 1e-9;
    let first = ((lo - eps) / step).ceil() as i64;
    let mut ticks = Vec::new();
    let mut k = first;
    loop {
        let t = k as f64 * step;
        if t > hi + eps || ticks.len() > 24 {
            break;
        }
        ticks.push(if t.abs() < eps { 0.0 } else { t });
        k += 1;
    }
    Scale { lo, hi, ticks }
}

impl Scale {
    /// Where `v` sits, from the top (0) to the bottom (1).
    pub fn y(&self, v: f64) -> f64 {
        (self.hi - v) / (self.hi - self.lo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_round() {
        assert_eq!(step(86.0), 20.0);
        assert_eq!(step(135.0), 50.0);
        assert_eq!(step(4.0), 1.0);
        assert_eq!(step(0.0), 1.0);
    }

    #[test]
    fn the_axis_starts_at_zero_unless_a_range_is_given() {
        let s = scale(&[12.0, 47.0, 31.0], None);
        assert_eq!((s.lo, s.hi), (0.0, 50.0));
        assert_eq!(s.ticks, vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
        let s = scale(&[-12.0, 30.0], None);
        assert_eq!((s.lo, s.hi), (-20.0, 30.0));
        let s = scale(&[120.0], Some((110.0, 196.0)));
        assert_eq!(s.ticks, vec![120.0, 140.0, 160.0, 180.0]);
        let s = scale(&[0.0, 0.0], None);
        assert_eq!((s.lo, s.hi), (0.0, 1.0));
    }
}
