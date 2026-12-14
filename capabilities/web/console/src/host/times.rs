//! Times as words, everywhere in the console: one pure helper, [`words`], from a moment and
//! the time it is read at, and the `<time>` element each is drawn as ([`at`]).
//!
//! The server writes the words in UTC and says so (`Today at 08:40 UTC`, `Sat 12 Dec (UTC), 2
//! days ago`); the element carries
//! the moment (`datetime`, never shown) and its exact time (`title`, in UTC). The console's one
//! script writes the same words again in the viewer's own zone, and once a minute again for
//! those that are relative ([`super::SCRIPT`], `rewrite`). No ISO string is ever visible.
//!
//! | How far | Words |
//! |---|---|
//! | under a minute | `just now`, `in under a minute` |
//! | under an hour | `25 min ago`, `in 25 min` |
//! | ahead, under a day | `in 23 hours` |
//! | the same day | `Today at 08:40` |
//! | the day before, or after | `Yesterday at 00:15`, `Tomorrow at 09:17` |
//! | within 6 days | `Sun 13 Dec, 2 days ago`, `Fri 18 Dec, in 4 days` |
//! | further | `11 Mar 2027` |
//!
//! An expiry says both how long and when, once that is more than an hour off (`in 23 hours,
//! tomorrow at 09:17`, [`Style::Until`]); a time later today says only its clock (`around
//! 09:52`, [`Style::Clock`]); a day of the timeline says its day (`Sunday 13 December · 2 days ago`,
//! [`day`]). The steps of one item are gaps from the one before ([`gap`]: `approved 2 minutes
//! later · applied 3 seconds after that`).

use pigeon_kit::env::Day;

use super::esc;

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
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

/// A moment's calendar parts, in UTC.
struct Parts {
    day: i64,
    year: i64,
    month: usize,
    date: u32,
    weekday: usize,
    hour: i64,
    minute: i64,
    second: i64,
}

fn parts(ms: i64) -> Parts {
    let d = Day::of_ms(ms);
    let (year, month, date) = d.ymd();
    let rem = ms - d.start_ms();
    Parts {
        day: d.0,
        year,
        month: (month as usize).saturating_sub(1).min(11),
        date,
        // 1970-01-01 was a Thursday.
        weekday: (d.0 + 4).rem_euclid(7) as usize,
        hour: rem / HOUR,
        minute: rem % HOUR / MINUTE,
        second: rem % MINUTE / SECOND,
    }
}

fn clock(p: &Parts) -> String {
    format!("{:02}:{:02}", p.hour, p.minute)
}

fn short_day(p: &Parts) -> String {
    format!(
        "{} {} {}",
        &WEEKDAYS[p.weekday][..3],
        p.date,
        &MONTHS[p.month][..3]
    )
}

fn plural(n: i64, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// How a moment is said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// [`words`].
    At,
    /// An expiry: how long, then when, once that is more than an hour off.
    Until,
    /// A time to come today by its clock (`around 09:52`); [`words`] otherwise.
    Clock,
}

impl Style {
    fn attr(self) -> &'static str {
        match self {
            Style::At => "",
            Style::Until => " data-w=\"until\"",
            Style::Clock => " data-w=\"clock\"",
        }
    }
}

/// `moment_ms` in words as read at `now_ms`, in UTC (the table in the module's comment).
pub fn words(moment_ms: i64, now_ms: i64) -> String {
    phrase(moment_ms, now_ms).0
}

/// The words and whether they name a clock or a day (so the zone matters), not only how long.
fn phrase(moment_ms: i64, now_ms: i64) -> (String, bool) {
    let ahead = moment_ms - now_ms;
    if ahead <= 0 {
        let ago = -ahead;
        if ago < MINUTE {
            return ("just now".into(), false);
        }
        if ago < HOUR {
            return (format!("{} min ago", ago / MINUTE), false);
        }
    } else {
        if ahead < MINUTE {
            return ("in under a minute".into(), false);
        }
        if ahead < HOUR {
            return (format!("in {} min", (ahead + MINUTE - 1) / MINUTE), false);
        }
        if ahead < DAY {
            return (format!("in {}", plural(ahead / HOUR, "hour")), false);
        }
    }
    let m = parts(moment_ms);
    let n = parts(now_ms);
    let days = m.day - n.day;
    let w = match days {
        0 => format!("Today at {}", clock(&m)),
        -1 => format!("Yesterday at {}", clock(&m)),
        1 => format!("Tomorrow at {}", clock(&m)),
        -6..=-2 => format!("{}, {} days ago", short_day(&m), -days),
        2..=6 => format!("{}, in {days} days", short_day(&m)),
        _ => format!("{} {} {}", m.date, &MONTHS[m.month][..3], m.year),
    };
    (w, true)
}

/// An expiry in words: [`words`], and when it falls once that is more than an hour off and
/// within a day (`in 23 hours, tomorrow at 09:17`).
pub fn until(moment_ms: i64, now_ms: i64) -> String {
    until_phrase(moment_ms, now_ms).0
}

fn until_phrase(moment_ms: i64, now_ms: i64) -> (String, bool) {
    let ahead = moment_ms - now_ms;
    let (w, abs) = phrase(moment_ms, now_ms);
    if (HOUR..DAY).contains(&ahead) {
        let m = parts(moment_ms);
        let when = if m.day == parts(now_ms).day {
            "today"
        } else {
            "tomorrow"
        };
        return (format!("{w}, {when} at {}", clock(&m)), true);
    }
    (w, abs)
}

/// A time to come by its clock when it is later today (`around 09:52`), else [`words`].
pub fn clock_or_words(moment_ms: i64, now_ms: i64) -> String {
    clock_phrase(moment_ms, now_ms).0
}

fn clock_phrase(moment_ms: i64, now_ms: i64) -> (String, bool) {
    let m = parts(moment_ms);
    if moment_ms >= now_ms && m.day == parts(now_ms).day {
        (format!("around {}", clock(&m)), true)
    } else {
        phrase(moment_ms, now_ms)
    }
}

/// The exact moment, in UTC: `Sunday 13 December 2026, 08:40:12 UTC`.
pub fn exact(ms: i64) -> String {
    let p = parts(ms);
    format!(
        "{} {} {} {}, {:02}:{:02}:{:02} UTC",
        WEEKDAYS[p.weekday], p.date, MONTHS[p.month], p.year, p.hour, p.minute, p.second
    )
}

/// The moment as `<time>`'s `datetime`: never shown.
fn iso(ms: i64) -> String {
    pigeon_kit::env::format_time(ms)
}

fn element(ms: i64, style: Style, lower: bool, (w, absolute): (String, bool)) -> String {
    let w = if lower { lowered(&w) } else { w };
    format!(
        "<time datetime=\"{}\" title=\"{}\"{}{}>{}</time>",
        esc(&iso(ms)),
        esc(&exact(ms)),
        style.attr(),
        if lower { " data-lc" } else { "" },
        esc(&if absolute { labelled(&w) } else { w }),
    )
}

/// Words of a UTC clock or day, labelled so: `Today at 08:40 UTC`, `Sat 12 Dec (UTC), 2 days
/// ago`, `7 Dec 2026 (UTC)`.
fn labelled(w: &str) -> String {
    if w.ends_with(|c: char| c.is_ascii_digit()) && w.contains(':') {
        format!("{w} UTC")
    } else if let Some((day, rest)) = w.split_once(", ") {
        format!("{day} (UTC), {rest}")
    } else {
        format!("{w} (UTC)")
    }
}

/// `Today`, `Yesterday` and `Tomorrow` in a sentence.
fn lowered(w: &str) -> String {
    for word in ["Today", "Yesterday", "Tomorrow"] {
        if let Some(rest) = w.strip_prefix(word) {
            return format!("{}{rest}", word.to_lowercase());
        }
    }
    w.to_owned()
}

/// `moment_ms` as the page draws it, read at `now_ms`, starting a line:
/// `<time datetime="…" title="… UTC">Today at 08:40 UTC</time>`.
pub fn at(moment_ms: i64, now_ms: i64) -> String {
    element(moment_ms, Style::At, false, phrase(moment_ms, now_ms))
}

/// [`at`] within a sentence: `today at 08:40 UTC`.
pub fn in_text(moment_ms: i64, now_ms: i64) -> String {
    element(moment_ms, Style::At, true, phrase(moment_ms, now_ms))
}

/// An expiry within a sentence ([`until`]).
pub fn until_in_text(moment_ms: i64, now_ms: i64) -> String {
    element(
        moment_ms,
        Style::Until,
        true,
        until_phrase(moment_ms, now_ms),
    )
}

/// A time to come within a sentence ([`clock_or_words`]).
pub fn clock_in_text(moment_ms: i64, now_ms: i64) -> String {
    element(
        moment_ms,
        Style::Clock,
        true,
        clock_phrase(moment_ms, now_ms),
    )
}

/// A day of the timeline, in words: `Today`, `Yesterday`, `Sunday 13 December · 2 days ago`
/// (its year too when it is not this one's).
pub fn day_words(day_ms: i64, now_ms: i64) -> String {
    let d = parts(day_ms);
    let n = parts(now_ms);
    let days = n.day - d.day;
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => {
            let year = if d.year == n.year {
                String::new()
            } else {
                format!(" {}", d.year)
            };
            let name = format!(
                "{} {} {}{year}",
                WEEKDAYS[d.weekday], d.date, MONTHS[d.month]
            );
            if days > 1 {
                format!("{name} \u{b7} {days} days ago")
            } else {
                name
            }
        }
    }
}

/// The UTC day `ms` falls in, as `YYYY-MM-DD`: what the timeline groups by.
pub fn day_key(ms: i64) -> String {
    Day::of_ms(ms).to_string()
}

/// A day of the timeline as the page draws it ([`day_words`], `UTC` when it is not today or
/// yesterday).
pub fn day(ms: i64, now_ms: i64) -> String {
    let w = day_words(ms, now_ms);
    let utc = !matches!(w.as_str(), "Today" | "Yesterday");
    format!(
        "<time datetime=\"{}\" data-w=\"day\">{}{}</time>",
        esc(&day_key(ms)),
        esc(&w),
        if utc { " (UTC)" } else { "" }
    )
}

/// How long from `from_ms` to `to_ms`, in words: `3 seconds`, `2 minutes`, `1 hour`, `4 days`.
pub fn gap(from_ms: i64, to_ms: i64) -> String {
    let d = (to_ms - from_ms).max(0);
    if d < MINUTE {
        plural(d / SECOND, "second")
    } else if d < HOUR {
        plural(d / MINUTE, "minute")
    } else if d < DAY {
        plural(d / HOUR, "hour")
    } else {
        plural(d / DAY, "day")
    }
}

/// An item's steps after its first, each a gap from the one before: `approved 2 minutes
/// later · applied 3 seconds after that`. `steps` are `(what, when)`, in order.
pub fn steps(first_ms: i64, steps: &[(&str, i64)]) -> String {
    let mut prev = first_ms;
    let mut out = Vec::new();
    for (i, (what, at)) in steps.iter().enumerate() {
        let after = if i == 0 { "later" } else { "after that" };
        out.push(format!("{what} {} {after}", gap(prev, *at)));
        prev = *at;
    }
    out.join(" \u{b7} ")
}

/// `n` with its thousands apart: `64,210`.
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 14 December 2026, 09:00 UTC.
    const NOW: i64 = 1_797_238_800_000;

    #[test]
    fn the_helper_s_table() {
        assert_eq!(exact(NOW), "Monday 14 December 2026, 09:00:00 UTC");
        let cases: [(i64, &str); 20] = [
            (0, "just now"),
            (-59 * SECOND, "just now"),
            (-MINUTE, "1 min ago"),
            (-25 * MINUTE, "25 min ago"),
            (-59 * MINUTE, "59 min ago"),
            (-(HOUR + 20 * MINUTE), "Today at 07:40"),
            (-9 * HOUR, "Today at 00:00"),
            (-(8 * HOUR + 45 * MINUTE), "Today at 00:15"),
            (-(9 * HOUR + 15 * MINUTE), "Yesterday at 23:45"),
            (-(32 * HOUR + 45 * MINUTE), "Yesterday at 00:15"),
            (-2 * DAY, "Sat 12 Dec, 2 days ago"),
            (-6 * DAY, "Tue 8 Dec, 6 days ago"),
            (-7 * DAY, "7 Dec 2026"),
            (30 * SECOND, "in under a minute"),
            (25 * MINUTE, "in 25 min"),
            (HOUR, "in 1 hour"),
            (23 * HOUR, "in 23 hours"),
            (DAY + HOUR, "Tomorrow at 10:00"),
            (4 * DAY, "Fri 18 Dec, in 4 days"),
            (87 * DAY, "11 Mar 2027"),
        ];
        for (d, w) in cases {
            assert_eq!(words(NOW + d, NOW), w, "{d}");
        }
        // An expiry says when, too, once it is more than an hour off and within a day.
        assert_eq!(until(NOW + 25 * MINUTE, NOW), "in 25 min");
        assert_eq!(
            until(NOW + 24 * HOUR - 43 * MINUTE, NOW),
            "in 23 hours, tomorrow at 08:17"
        );
        assert_eq!(until(NOW + 3 * HOUR, NOW), "in 3 hours, today at 12:00");
        // A time to come today by its clock.
        assert_eq!(clock_or_words(NOW + 52 * MINUTE, NOW), "around 09:52");
        assert_eq!(clock_or_words(NOW + 20 * HOUR, NOW), "in 20 hours");
        // Days of the timeline.
        assert_eq!(day_words(NOW, NOW), "Today");
        assert_eq!(day_words(NOW - DAY, NOW), "Yesterday");
        assert_eq!(
            day_words(NOW - 2 * DAY, NOW),
            "Saturday 12 December \u{b7} 2 days ago"
        );
        assert_eq!(
            day_words(NOW - 400 * DAY, NOW),
            "Sunday 9 November 2025 \u{b7} 400 days ago"
        );
        assert_eq!(day_key(NOW), "2026-12-14");
        // Steps as gaps from the one before.
        assert_eq!(
            steps(
                NOW,
                &[
                    ("approved", NOW + 2 * MINUTE),
                    ("applied", NOW + 2 * MINUTE + 3 * SECOND)
                ]
            ),
            "approved 2 minutes later \u{b7} applied 3 seconds after that"
        );
        assert_eq!(gap(NOW, NOW + SECOND), "1 second");
        assert_eq!(gap(NOW, NOW + 3 * DAY), "3 days");
        assert_eq!(count(64_210), "64,210");
        assert_eq!(count(108_554), "108,554");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_000_000), "1,000,000");
    }

    #[test]
    fn a_time_is_drawn_in_utc_and_said_so_with_its_moment_unshown() {
        let h = at(NOW - 2 * HOUR, NOW);
        assert_eq!(
            h,
            "<time datetime=\"2026-12-14T07:00:00Z\" title=\"Monday 14 December 2026, 07:00:00 UTC\">\
             Today at 07:00 UTC</time>"
        );
        // Relative words need no zone.
        assert!(at(NOW - 5 * MINUTE, NOW).contains(">5 min ago</time>"));
        assert!(in_text(NOW - 2 * HOUR, NOW).contains(" data-lc>today at 07:00 UTC</time>"));
        assert!(
            until_in_text(NOW + 3 * HOUR, NOW)
                .contains(" data-w=\"until\" data-lc>in 3 hours, today at 12:00 UTC</time>")
        );
        assert!(
            day(NOW - 2 * DAY, NOW)
                .contains(">Saturday 12 December \u{b7} 2 days ago (UTC)</time>")
        );
        assert!(at(NOW - 2 * DAY, NOW).contains(">Sat 12 Dec (UTC), 2 days ago</time>"));
        assert!(at(NOW - 30 * DAY, NOW).contains(">14 Nov 2026 (UTC)</time>"));
        assert!(clock_in_text(NOW + 52 * MINUTE, NOW).contains(">around 09:52 UTC</time>"));
        assert!(at(NOW - 5 * MINUTE, NOW).contains(">5 min ago</time>"));
    }
}
