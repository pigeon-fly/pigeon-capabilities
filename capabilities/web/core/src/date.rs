//! A date as a page's front matter writes it: `2025-01-02`, `2025-01-02T03:04:05Z` or with an
//! offset. Kept as written, so a feed prints it as the author meant (from the platform's
//! `blog` template's `Date`).

use serde::{Deserialize, Serialize};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A date from front matter.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Date {
    /// Year, month (1 to 12), day, hour, minute, second, as written.
    pub ymdhms: (u16, u8, u8, u8, u8, u8),
    /// The offset from UTC in minutes, 0 when none was written.
    pub offset_min: i16,
    /// Whether a time was written or only a date.
    pub has_time: bool,
}

fn digits(s: &str, n: usize) -> Option<u16> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn days_in(year: u16, month: u8) -> u8 {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Date {
    /// Parses `YYYY-MM-DD`, optionally followed by `T` (or a space) and `HH:MM[:SS[.frac]]` and
    /// `Z` or `±HH:MM`. `None` when it is not such a date, or names a day that does not exist.
    pub fn parse(s: &str) -> Option<Date> {
        let s = s.trim();
        let (date, rest) = if s.len() > 10 {
            (s.get(..10)?, s.get(10..)?)
        } else {
            (s, "")
        };
        let mut p = date.split('-');
        let y = digits(p.next()?, 4)?;
        let m = u8::try_from(digits(p.next()?, 2)?).ok()?;
        let d = u8::try_from(digits(p.next()?, 2)?).ok()?;
        if p.next().is_some() || y == 0 || !(1..=12).contains(&m) || d == 0 || d > days_in(y, m) {
            return None;
        }
        if rest.is_empty() {
            return Some(Date {
                ymdhms: (y, m, d, 0, 0, 0),
                offset_min: 0,
                has_time: false,
            });
        }
        let rest = rest.strip_prefix(['T', 't', ' '])?;
        let (time, offset) = match rest.find(['Z', 'z', '+', '-']) {
            Some(i) => (rest.get(..i)?, rest.get(i..)?),
            None => (rest, ""),
        };
        let mut t = time.split(':');
        let h = u8::try_from(digits(t.next()?, 2)?).ok()?;
        let mi = u8::try_from(digits(t.next()?, 2)?).ok()?;
        let sec = match t.next() {
            Some(sec) => {
                let whole = sec.split('.').next()?;
                u8::try_from(digits(whole, 2)?).ok()?
            }
            None => 0,
        };
        if t.next().is_some() || h > 23 || mi > 59 || sec > 60 {
            return None;
        }
        let offset_min = match offset {
            "" | "Z" | "z" => 0,
            o => {
                let sign: i16 = if o.starts_with('-') { -1 } else { 1 };
                let (oh, om) = o.get(1..)?.split_once(':')?;
                let (oh, om) = (digits(oh, 2)?, digits(om, 2)?);
                if oh > 23 || om > 59 {
                    return None;
                }
                sign * i16::try_from(oh * 60 + om).ok()?
            }
        };
        Some(Date {
            ymdhms: (y, m, d, h, mi, sec),
            offset_min,
            has_time: true,
        })
    }

    /// The year.
    pub fn year(&self) -> u16 {
        self.ymdhms.0
    }

    /// `%Y-%m-%d`.
    pub fn ymd(&self) -> String {
        let (y, m, d, ..) = self.ymdhms;
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// RFC 3339 with the offset as `+00:00`: `2025-01-02T03:04:05+00:00` (Atom).
    pub fn iso(&self) -> String {
        let (_, _, _, h, mi, s) = self.ymdhms;
        format!(
            "{}T{h:02}:{mi:02}:{s:02}{}",
            self.ymd(),
            self.offset(':', false)
        )
    }

    /// The sitemap's `lastmod`: RFC 3339 (`Z` for UTC) when a time was written, else the date.
    pub fn lastmod(&self) -> String {
        if !self.has_time {
            return self.ymd();
        }
        let (_, _, _, h, mi, s) = self.ymdhms;
        format!(
            "{}T{h:02}:{mi:02}:{s:02}{}",
            self.ymd(),
            self.offset(':', true)
        )
    }

    /// RFC 822, as RSS wants: `Thu, 02 Jan 2025 03:04:05 +0000`.
    pub fn rfc822(&self) -> String {
        const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
        let (y, m, d, h, mi, s) = self.ymdhms;
        let local = Date {
            ymdhms: (y, m, d, 0, 0, 0),
            offset_min: 0,
            has_time: false,
        };
        let days = local.instant().div_euclid(86_400);
        let weekday = DAYS[usize::try_from(days.rem_euclid(7)).unwrap_or(0)];
        let month = &MONTHS[usize::from(m).saturating_sub(1).min(11)][..3];
        format!(
            "{weekday}, {d:02} {month} {y:04} {h:02}:{mi:02}:{s:02} {}",
            self.offset('\0', false).replace('\0', "")
        )
    }

    /// `2 January 2025`.
    pub fn long(&self) -> String {
        let (y, m, d, ..) = self.ymdhms;
        format!(
            "{d} {} {y}",
            MONTHS[usize::from(m).saturating_sub(1).min(11)]
        )
    }

    /// `2025 Jan 2`: the year, the month's first three letters, the day without padding.
    pub fn short(&self) -> String {
        let (y, m, d, ..) = self.ymdhms;
        format!(
            "{y} {} {d}",
            &MONTHS[usize::from(m).saturating_sub(1).min(11)][..3]
        )
    }

    fn offset(&self, sep: char, z: bool) -> String {
        if z && self.offset_min == 0 {
            return "Z".into();
        }
        let sign = if self.offset_min < 0 { '-' } else { '+' };
        let m = self.offset_min.unsigned_abs();
        format!("{sign}{:02}{sep}{:02}", m / 60, m % 60)
    }

    /// Seconds since 1970-01-01T00:00:00Z, for ordering dates with different offsets.
    pub fn instant(&self) -> i64 {
        let (y, m, d, h, mi, s) = self.ymdhms;
        let (y, m) = (i64::from(y), i64::from(m));
        let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
        let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + i64::from(d) - 719_469;
        days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s)
            - i64::from(self.offset_min) * 60
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        let d = Date::parse("2025-01-02").expect("a date");
        assert_eq!(d.iso(), "2025-01-02T00:00:00+00:00");
        assert_eq!(d.lastmod(), "2025-01-02");
        assert_eq!(d.rfc822(), "Thu, 02 Jan 2025 00:00:00 +0000");
        assert_eq!(d.instant(), 1_735_776_000);
        let t = Date::parse("2025-01-02T03:04:05+01:30").expect("a time");
        assert_eq!(t.lastmod(), "2025-01-02T03:04:05+01:30");
        assert_eq!(t.instant(), 1_735_776_000 + 3 * 3600 + 4 * 60 + 5 - 90 * 60);
        assert_eq!(d.long(), "2 January 2025");
        assert_eq!(d.short(), "2025 Jan 2");
        assert_eq!(
            Date::parse("2026-09-10").map(|d| d.short()).as_deref(),
            Some("2026 Sep 10")
        );
        assert!(Date::parse("2025-02-30").is_none());
        assert!(Date::parse("2025-1-2").is_none());
        assert_eq!(
            Date::parse("1970-01-01T00:00:00Z").map(|d| d.instant()),
            Some(0)
        );
    }
}
