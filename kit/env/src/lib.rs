//! Time and randomness are inputs (docs/design.md, "`kit::env`").
//!
//! Every entry point (`Pure::call`, `Machine::step`) takes an [`Env`]: the host's clock, in UTC
//! milliseconds, and 32 bytes fresh from the host's secure random source for every call. Pure
//! code never reads a clock or the OS's randomness; it expands [`Env::entropy`] by label with
//! [`Env::rng`], so no two uses share a stream, and tests fix both.
//!
//! ```
//! use pigeon_kit_env::{Env, RngCore, parse_duration};
//!
//! let env = Env::test();                       // 2026-12-04T10:00:00Z, seed 00…01
//! assert_eq!(env.day_utc().to_string(), "2026-12-04");
//! let a = env.rng("webauthn.challenge").next_u64();
//! let b = env.rng("spaces.names").next_u64();
//! assert_ne!(a, b);                            // domain-separated
//! assert_eq!(a, Env::test().rng("webauthn.challenge").next_u64()); // and exact in tests
//! let later = env.after(parse_duration("15m").unwrap());
//! assert_eq!(later.now_ms - env.now_ms, 900_000);
//! ```
#![forbid(unsafe_code)]

use std::fmt;

use hmac::{Hmac, Mac};
use pigeon_kit_problem::{Problem, Problems, codes};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Sha256;

pub use rand_chacha::ChaCha20Rng;
pub use rand_core::{RngCore, SeedableRng};

/// Milliseconds in a second, minute, hour and day.
pub const SECOND_MS: i64 = 1_000;
pub const MINUTE_MS: i64 = 60 * SECOND_MS;
pub const HOUR_MS: i64 = 60 * MINUTE_MS;
pub const DAY_MS: i64 = 24 * HOUR_MS;

/// The time [`Env::test`] is at: 2026-12-04T10:00:00Z.
pub const TEST_NOW_MS: i64 = 1_796_378_400_000;

/// The label prefix mixed into every RNG seed; a new scheme would change it.
const RNG_DOMAIN: &str = "pigeon.kit.env.rng.v1\n";

/// What a pure call is given by its host: the time and fresh entropy.
#[derive(Clone, PartialEq, Eq)]
pub struct Env {
    /// UTC milliseconds since the Unix epoch, from the host.
    pub now_ms: i64,
    /// Fresh from the host's secure random source, every call. Fixed in tests.
    pub entropy: [u8; 32],
}

impl fmt::Debug for Env {
    /// The entropy is never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Env")
            .field("now", &format_time(self.now_ms))
            .field("entropy", &"…")
            .finish()
    }
}

impl Env {
    /// An env at `now_ms` with `entropy`: what a host builds for each call.
    pub const fn new(now_ms: i64, entropy: [u8; 32]) -> Self {
        Env { now_ms, entropy }
    }

    /// The fixed test env: [`TEST_NOW_MS`] (2026-12-04T10:00:00Z) and the seed `00…01`.
    pub const fn test() -> Self {
        Env::new(TEST_NOW_MS, seed_of(1))
    }

    /// A test env at `now_ms` with the seed `00…01`.
    pub const fn at(now_ms: i64) -> Self {
        Env::new(now_ms, seed_of(1))
    }

    /// An env from a fixture's `now` (RFC 3339, UTC or with an offset) and `seed` (up to 64
    /// hex digits, padded on the left with zeros: `"01"` is `00…01`).
    pub fn from_fixture(now: &str, seed: &str) -> Result<Self, Problems> {
        let now_ms = parse_time(now).map_err(|p| p.under("env.now"))?;
        let entropy = parse_seed(seed).map_err(|p| p.under("env.seed"))?;
        Ok(Env::new(now_ms, entropy))
    }

    /// The same entropy at another time.
    pub fn with_now(&self, now_ms: i64) -> Self {
        Env::new(now_ms, self.entropy)
    }

    /// The same entropy, `d` later.
    pub fn after(&self, d: Duration) -> Self {
        self.with_now(self.now_ms.saturating_add(d.as_ms_i64()))
    }

    /// This env, but never earlier than `seen_ms`: a machine passes the latest time it has
    /// seen, so a skewed clock or another host on resume cannot run time backwards.
    pub fn not_before(&self, seen_ms: i64) -> Self {
        self.with_now(later_of(self.now_ms, seen_ms))
    }

    /// A random stream for one use, named by `label` (`"webauthn.challenge"`): seeded with
    /// HMAC-SHA256 keyed by the entropy over the label, so streams of different labels are
    /// independent and none reveals the entropy.
    pub fn rng(&self, label: &str) -> ChaCha20Rng {
        ChaCha20Rng::from_seed(self.seed(label))
    }

    /// `N` random bytes for `label`.
    pub fn bytes<const N: usize>(&self, label: &str) -> [u8; N] {
        let mut out = [0u8; N];
        self.rng(label).fill_bytes(&mut out);
        out
    }

    /// A random number below `bound` (`bound > 0`), uniform, for `label`.
    pub fn below(&self, label: &str, bound: u64) -> u64 {
        uniform_below(&mut self.rng(label), bound)
    }

    fn seed(&self, label: &str) -> [u8; 32] {
        // HMAC accepts a key of any length; 32 bytes cannot fail.
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.entropy)
            .unwrap_or_else(|_| <Hmac<Sha256> as Mac>::new(&Default::default()));
        mac.update(RNG_DOMAIN.as_bytes());
        mac.update(label.as_bytes());
        mac.finalize().into_bytes().into()
    }

    /// The UTC day it is.
    pub fn day_utc(&self) -> Day {
        Day::of_ms(self.now_ms)
    }
}

/// A uniform number below `bound` from `rng`, by rejection (no modulo bias). `0` for a bound
/// of `0`.
pub fn uniform_below(rng: &mut impl RngCore, bound: u64) -> u64 {
    if bound == 0 {
        return 0;
    }
    let zone = u64::MAX - (u64::MAX % bound);
    loop {
        let x = rng.next_u64();
        if x < zone {
            return x % bound;
        }
    }
}

/// 32 bytes, all zero but the last eight, which hold `n` big-endian.
pub const fn seed_of(n: u64) -> [u8; 32] {
    let mut out = [0u8; 32];
    let b = n.to_be_bytes();
    let mut i = 0;
    while i < 8 {
        out[24 + i] = b[i];
        i += 1;
    }
    out
}

/// A seed from up to 64 hex digits, padded on the left with zeros. `…` and `_` are ignored, so
/// `"00…01"` reads as `01`.
pub fn parse_seed(s: &str) -> Result<[u8; 32], Problems> {
    let digits: String = s
        .chars()
        .filter(|c| !matches!(c, '…' | '_' | ' '))
        .collect();
    let bad = || {
        Problems::one(
            Problem::error(
                codes::env::SEED,
                format!("`{s}` is not a seed: write up to 64 hex digits, such as 00…01"),
            )
            .with("seed", s),
        )
    };
    if digits.is_empty() || digits.len() > 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let padded = format!("{digits:0>64}");
    let bytes = hex::decode(padded).map_err(|_| bad())?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// The later of two times: what a machine uses so time never goes backwards within a run.
pub const fn later_of(a_ms: i64, b_ms: i64) -> i64 {
    if a_ms > b_ms { a_ms } else { b_ms }
}

// ---------------------------------------------------------------------------------------------
// Days and times, UTC.
// ---------------------------------------------------------------------------------------------

/// A UTC day, as days since 1970-01-01. "Per day" limits reset at midnight UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub i64);

impl Day {
    /// The day `ms` falls in.
    pub const fn of_ms(ms: i64) -> Self {
        Day(ms.div_euclid(DAY_MS))
    }

    /// The day of a calendar date (no checking: see [`parse_date`]).
    pub const fn from_ymd(year: i64, month: u32, day: u32) -> Self {
        Day(days_from_civil(year, month, day))
    }

    /// Its calendar date.
    pub const fn ymd(&self) -> (i64, u32, u32) {
        civil_from_days(self.0)
    }

    /// Its first millisecond.
    pub const fn start_ms(&self) -> i64 {
        self.0 * DAY_MS
    }

    /// The first millisecond of the next day.
    pub const fn end_ms(&self) -> i64 {
        (self.0 + 1) * DAY_MS
    }

    /// The day after.
    pub const fn next(&self) -> Self {
        Day(self.0 + 1)
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.ymd();
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

impl Serialize for Day {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Day {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        parse_date(&text).map_err(serde::de::Error::custom)
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of days since 1970-01-01.
const fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

const fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

fn time_problem(s: &str, why: &str) -> Problems {
    Problems::one(
        Problem::error(
            codes::env::TIME,
            format!("`{s}` is not a time: {why}; write it as 2026-12-04T10:00:00Z"),
        )
        .with("time", s),
    )
}

fn digits(s: &str, what: &str, whole: &str) -> Result<u32, Problems> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(time_problem(whole, &format!("the {what} is not a number")));
    }
    s.parse()
        .map_err(|_| time_problem(whole, &format!("the {what} is too large")))
}

/// A date, `YYYY-MM-DD`.
pub fn parse_date(s: &str) -> Result<Day, Problems> {
    let parts: Vec<&str> = s.trim().split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return Err(time_problem(s, "a date is YYYY-MM-DD"));
    }
    let y = i64::from(digits(parts[0], "year", s)?);
    let m = digits(parts[1], "month", s)?;
    let d = digits(parts[2], "day", s)?;
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return Err(time_problem(s, "no such date"));
    }
    Ok(Day::from_ymd(y, m, d))
}

/// An RFC 3339 time, as UTC milliseconds: `2026-12-04T10:00:00Z`,
/// `2026-12-04T10:00:00.250Z`, `2026-12-04T11:00:00+01:00`. A bare date is its midnight UTC.
pub fn parse_time(s: &str) -> Result<i64, Problems> {
    let t = s.trim();
    let Some((date, rest)) = t.split_once(['T', 't', ' ']) else {
        return Ok(parse_date(t)?.start_ms());
    };
    let day = parse_date(date)?;
    let (clock, offset_ms) = if let Some(c) = rest.strip_suffix(['Z', 'z']) {
        (c, 0)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (c, off) = rest.split_at(i);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let Some((h, m)) = off[1..].split_once(':') else {
            return Err(time_problem(s, "an offset is +HH:MM"));
        };
        let (h, m) = (digits(h, "offset", s)?, digits(m, "offset", s)?);
        if h > 23 || m > 59 {
            return Err(time_problem(s, "no such offset"));
        }
        (
            c,
            sign * (i64::from(h) * HOUR_MS + i64::from(m) * MINUTE_MS),
        )
    } else {
        return Err(time_problem(s, "a time ends in Z or an offset"));
    };
    let (hms, frac) = match clock.split_once('.') {
        Some((hms, frac)) => (hms, Some(frac)),
        None => (clock, None),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.len() != 2) {
        return Err(time_problem(s, "a clock time is HH:MM:SS"));
    }
    let (h, mi, se) = (
        digits(parts[0], "hour", s)?,
        digits(parts[1], "minute", s)?,
        digits(parts[2], "second", s)?,
    );
    if h > 23 || mi > 59 || se > 60 {
        return Err(time_problem(s, "no such clock time"));
    }
    let ms = match frac {
        None => 0,
        Some(f) if !f.is_empty() && f.len() <= 9 => {
            let padded = format!("{f:0<3}");
            i64::from(digits(&padded[..3], "fraction", s)?)
        }
        Some(_) => return Err(time_problem(s, "a fraction has 1 to 9 digits")),
    };
    Ok(day.start_ms()
        + i64::from(h) * HOUR_MS
        + i64::from(mi) * MINUTE_MS
        + i64::from(se.min(59)) * SECOND_MS
        + ms
        - offset_ms)
}

/// UTC milliseconds as RFC 3339: `2026-12-04T10:00:00Z`, with `.mmm` when not whole seconds.
pub fn format_time(ms: i64) -> String {
    let day = Day::of_ms(ms);
    let rem = ms - day.start_ms();
    let (h, m, s, milli) = (
        rem / HOUR_MS,
        rem % HOUR_MS / MINUTE_MS,
        rem % MINUTE_MS / SECOND_MS,
        rem % SECOND_MS,
    );
    if milli == 0 {
        format!("{day}T{h:02}:{m:02}:{s:02}Z")
    } else {
        format!("{day}T{h:02}:{m:02}:{s:02}.{milli:03}Z")
    }
}

/// A time relative to `base_ms` (`"+16m"`, `"-1d"`) or absolute (RFC 3339): how a fixture
/// moves time between steps.
pub fn parse_at(s: &str, base_ms: i64) -> Result<i64, Problems> {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix('+') {
        Ok(base_ms.saturating_add(parse_duration(rest)?.as_ms_i64()))
    } else if let Some(rest) = t.strip_prefix('-') {
        Ok(base_ms.saturating_sub(parse_duration(rest)?.as_ms_i64()))
    } else {
        parse_time(t)
    }
}

// ---------------------------------------------------------------------------------------------
// Durations.
// ---------------------------------------------------------------------------------------------

/// A length of time, in milliseconds. Written `500ms`, `30s`, `15m`, `1h30m`, `30d`, `2w`.
///
/// On the wire it is its text (`"1h30m"`); a whole number of milliseconds also reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration(u64);

impl Duration {
    pub const ZERO: Duration = Duration(0);

    pub const fn from_ms(ms: u64) -> Self {
        Duration(ms)
    }
    pub const fn seconds(n: u64) -> Self {
        Duration(n.saturating_mul(1_000))
    }
    pub const fn minutes(n: u64) -> Self {
        Duration(n.saturating_mul(60_000))
    }
    pub const fn hours(n: u64) -> Self {
        Duration(n.saturating_mul(3_600_000))
    }
    pub const fn days(n: u64) -> Self {
        Duration(n.saturating_mul(86_400_000))
    }

    /// Milliseconds.
    pub const fn as_ms(&self) -> u64 {
        self.0
    }

    /// Milliseconds, as a signed time difference (saturating).
    pub const fn as_ms_i64(&self) -> i64 {
        if self.0 > i64::MAX as u64 {
            i64::MAX
        } else {
            self.0 as i64
        }
    }
}

const UNITS: [(&str, u64); 6] = [
    ("w", 7 * 86_400_000),
    ("d", 86_400_000),
    ("h", 3_600_000),
    ("m", 60_000),
    ("s", 1_000),
    ("ms", 1),
];

impl fmt::Display for Duration {
    /// The largest units first: `1h30m`, `30d`, `0s`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 0 {
            return f.write_str("0s");
        }
        let mut left = self.0;
        for (unit, size) in UNITS {
            if left >= size {
                write!(f, "{}{unit}", left / size)?;
                left %= size;
            }
        }
        Ok(())
    }
}

/// A duration: one or more `<number><unit>` (`ms`, `s`, `m`, `h`, `d`, `w`), such as `15m`,
/// `30d`, `1h30m`. Spaces between parts are allowed.
pub fn parse_duration(s: &str) -> Result<Duration, Problems> {
    let bad = |why: &str| {
        Problems::one(
            Problem::error(
                codes::env::DURATION,
                format!("`{s}` is not a duration: {why}; write such as 15m, 30d or 1h30m"),
            )
            .with("duration", s),
        )
    };
    let text: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return Err(bad("it is empty"));
    }
    let mut total: u64 = 0;
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let n_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n_len == 0 {
            return Err(bad("each part starts with a number"));
        }
        let (n, after) = rest.split_at(n_len);
        let u_len = after.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (unit, next) = after.split_at(u_len);
        let size = UNITS
            .iter()
            .find(|(u, _)| *u == unit)
            .map(|(_, size)| *size)
            .ok_or_else(|| bad(&format!("`{unit}` is not a unit (ms, s, m, h, d, w)")))?;
        let n: u64 = n.parse().map_err(|_| bad("a number is too large"))?;
        total = n
            .checked_mul(size)
            .and_then(|v| total.checked_add(v))
            .ok_or_else(|| bad("it is too long"))?;
        rest = next;
    }
    Ok(Duration(total))
}

impl std::str::FromStr for Duration {
    type Err = Problems;
    fn from_str(s: &str) -> Result<Self, Problems> {
        parse_duration(s)
    }
}

impl Serialize for Duration {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Duration {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Text {
            Ms(u64),
            Text(String),
        }
        match Text::deserialize(d)? {
            Text::Ms(ms) => Ok(Duration(ms)),
            Text::Text(t) => parse_duration(&t).map_err(serde::de::Error::custom),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_env_is_fixed() {
        assert_eq!(parse_time("2026-12-04T10:00:00Z").unwrap(), TEST_NOW_MS);
        let env = Env::test();
        assert_eq!(format_time(env.now_ms), "2026-12-04T10:00:00Z");
        assert_eq!(env.entropy[31], 1);
        assert_eq!(
            Env::from_fixture("2026-12-04T10:00:00Z", "00…01").unwrap(),
            env
        );
        assert!(!format!("{env:?}").contains("[0"), "entropy not printed");
    }

    #[test]
    fn rngs_are_labelled_and_exact() {
        let env = Env::test();
        let a: [u8; 16] = env.bytes("a");
        assert_eq!(a, Env::test().bytes::<16>("a"));
        assert_ne!(a, env.bytes::<16>("b"));
        let other = Env::new(TEST_NOW_MS, seed_of(2));
        assert_ne!(a, other.bytes::<16>("a"), "another entropy, another stream");
        // Pinned: a change of scheme shows here.
        assert_eq!(hex::encode(env.bytes::<8>("kit.env.test")), PINNED.trim());
        for _ in 0..100 {
            assert!(env.below("x", 7) < 7);
        }
        assert_eq!(env.below("x", 0), 0);
    }
    const PINNED: &str = include_str!("../fixtures/rng-kit.env.test.txt");

    #[test]
    fn days() {
        let env = Env::test();
        let day = env.day_utc();
        assert_eq!(day.to_string(), "2026-12-04");
        assert_eq!(day.end_ms() - day.start_ms(), DAY_MS);
        assert_eq!(Day::of_ms(day.end_ms()), day.next());
        assert_eq!(Day::of_ms(day.end_ms() - 1), day);
        assert_eq!(Day::of_ms(-1).to_string(), "1969-12-31");
        assert_eq!(Day(0).to_string(), "1970-01-01");
        assert_eq!(parse_date("2024-02-29").unwrap().to_string(), "2024-02-29");
        for bad in [
            "2023-02-29",
            "2026-13-01",
            "2026-1-01",
            "26-01-01",
            "2026-01-32",
        ] {
            assert!(parse_date(bad).is_err(), "{bad}");
        }
        for d in [-800_000, -1, 0, 1, 19_000, 20_791, 2_000_000] {
            let (y, m, dd) = Day(d).ymd();
            assert_eq!(Day::from_ymd(y, m, dd), Day(d));
        }
    }

    #[test]
    fn times() {
        let t = |s: &str| parse_time(s).unwrap();
        assert_eq!(t("2026-12-04T11:00:00+01:00"), TEST_NOW_MS);
        assert_eq!(t("2026-12-04T09:30:00-00:30"), TEST_NOW_MS);
        assert_eq!(t("2026-12-04T10:00:00.25Z"), TEST_NOW_MS + 250);
        assert_eq!(t("2026-12-04"), TEST_NOW_MS - 10 * HOUR_MS);
        assert_eq!(format_time(TEST_NOW_MS + 250), "2026-12-04T10:00:00.250Z");
        assert_eq!(format_time(0), "1970-01-01T00:00:00Z");
        for bad in [
            "",
            "2026-12-04T10:00:00",
            "2026-12-04T25:00:00Z",
            "2026-12-04T10:00Z",
            "x",
        ] {
            let p = parse_time(bad).unwrap_err();
            assert!(p.has(codes::env::TIME.as_str()), "{bad}");
        }
        assert_eq!(parse_at("+16m", 0).unwrap(), 16 * MINUTE_MS);
        assert_eq!(parse_at("-1d", DAY_MS).unwrap(), 0);
        assert_eq!(parse_at("2026-12-04T10:00:00Z", 0).unwrap(), TEST_NOW_MS);
    }

    #[test]
    fn durations() {
        let d = |s: &str| parse_duration(s).unwrap();
        assert_eq!(d("15m"), Duration::minutes(15));
        assert_eq!(d("30d"), Duration::days(30));
        assert_eq!(d("1h30m"), Duration::minutes(90));
        assert_eq!(d("1h 30m"), Duration::minutes(90));
        assert_eq!(d("500ms").as_ms(), 500);
        assert_eq!(d("2w"), Duration::days(14));
        assert_eq!(Duration::minutes(90).to_string(), "1h30m");
        assert_eq!(Duration::ZERO.to_string(), "0s");
        assert_eq!(Duration::from_ms(1_500).to_string(), "1s500ms");
        for bad in ["", "m", "15", "15x", "1.5h", "-1m", "99999999999999999999d"] {
            let p = parse_duration(bad).unwrap_err();
            assert_eq!(p.codes(), ["env.duration"], "{bad}");
        }
        let json = serde_json::to_value(Duration::minutes(15)).unwrap();
        assert_eq!(json, serde_json::json!("15m"));
        let back: Duration = serde_json::from_value(json).unwrap();
        assert_eq!(back, Duration::minutes(15));
        let ms: Duration = serde_json::from_value(serde_json::json!(1000)).unwrap();
        assert_eq!(ms, Duration::seconds(1));
    }

    #[test]
    fn time_never_goes_backwards() {
        let env = Env::test();
        assert_eq!(later_of(1, 2), 2);
        assert_eq!(env.not_before(env.now_ms + 5).now_ms, env.now_ms + 5);
        assert_eq!(env.not_before(env.now_ms - 5).now_ms, env.now_ms);
        assert_eq!(
            env.after(Duration::minutes(16)).now_ms,
            env.now_ms + 16 * MINUTE_MS
        );
    }

    #[test]
    fn seeds() {
        assert_eq!(parse_seed("01").unwrap(), seed_of(1));
        assert_eq!(parse_seed(&"ff".repeat(32)).unwrap(), [0xff; 32]);
        assert!(parse_seed("").is_err());
        assert!(parse_seed("zz").is_err());
        assert!(parse_seed(&"0".repeat(65)).is_err());
    }
}
