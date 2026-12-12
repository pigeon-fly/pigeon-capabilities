//! The temporary bucket's name (plan.md S, "Names"): `<space>-temp-<source>-<YYYY-MM-DD>`,
//! the day the import is approved (UTC), as R2 takes it ([`temp_bucket`]).

use pigeon_kit::{Day, Problem, Problems};
use sha2::{Digest as _, Sha256};

use crate::codes;

/// The longest R2 bucket name.
pub const BUCKET_MAX: usize = 63;
/// The shortest.
pub const BUCKET_MIN: usize = 3;
/// What a temporary bucket's name holds between the space and the source.
pub const TEMP: &str = "-temp-";
/// Hex digits of the source's SHA-256 a cut name ends with.
pub const HASH_HEX: usize = 6;
/// The most imports of one source a day: `-2` to `-99`.
pub const REPEATS_MAX: u32 = 99;

/// Whether `s` is an R2 bucket name: 3 to 63 of `a-z`, `0-9` and `-`, no hyphen at either end.
pub fn valid_bucket(s: &str) -> bool {
    (BUCKET_MIN..=BUCKET_MAX).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// `s` in R2's characters: lowercased, every character but `a-z` and `0-9` a `-`, runs of `-`
/// as one, and none at either end. `Photos_A.2026` is `photos-a-2026`.
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() {
            c
        } else {
            '-'
        };
        if !(c == '-' && (out.is_empty() || out.ends_with('-'))) {
            out.push(c);
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// What every temporary bucket of `space` starts with: `<space>-temp-`.
pub fn temp_prefix(space: &str) -> String {
    format!("{}{TEMP}", sanitize(space))
}

/// The first [`HASH_HEX`] hex digits of the SHA-256 of `source`, as given.
fn short_hash(source: &str) -> String {
    Sha256::digest(source.as_bytes())
        .iter()
        .take(HASH_HEX / 2)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn refuse(message: String, space: &str, source: &str) -> Problems {
    Problems::one(
        Problem::error(codes::NAME, message)
            .with("space", space)
            .with("source", source),
    )
}

/// The name for the `repeat`th import of `source` on `day` (1 is the first, then `-2`, …).
fn candidate(space: &str, source: &str, day: Day, repeat: u32) -> Result<String, Problems> {
    let head = temp_prefix(space);
    let src = sanitize(source);
    if head.len() == TEMP.len() || src.is_empty() {
        return Err(refuse(
            format!("`{space}` and `{source}` must each hold a letter or digit to name a bucket"),
            space,
            source,
        ));
    }
    let tail = if repeat > 1 {
        format!("-{repeat}")
    } else {
        String::new()
    };
    let dated = format!("{head}{src}-{day}{tail}");
    if dated.len() <= BUCKET_MAX {
        return Ok(dated);
    }
    let plain = format!("{head}{src}{tail}");
    if plain.len() <= BUCKET_MAX {
        return Ok(plain);
    }
    let room = BUCKET_MAX
        .checked_sub(head.len() + 1 + HASH_HEX + tail.len())
        .filter(|r| *r > 0)
        .ok_or_else(|| {
            refuse(
                format!("the space `{space}` leaves no room for a source in a bucket's name"),
                space,
                source,
            )
        })?;
    // `src` is ASCII, so any cut is on a character.
    let cut = src[..room].trim_end_matches('-');
    Ok(format!("{head}{cut}-{}{tail}", short_hash(source)))
}

/// The temporary bucket of an import of `source` into `space`, approved on `day`, given the
/// account's bucket names (`existing`):
///
/// - the space and the source in R2's characters ([`sanitize`]);
/// - `<space>-temp-<source>-<YYYY-MM-DD>` if it fits 63 characters;
/// - else `<space>-temp-<source>`;
/// - else the source cut, ending `-<6 hex of the SHA-256 of the source as given>`, so two
///   long sources never share a name;
/// - a name in `existing` is never given: the next repeat ends `-2`, `-3`, … to `-99` (the
///   rules above then apply with that ending counted, so a repeat may drop the date).
///
/// Refused (`buckets.import.name`): a space or source with no letter or digit, a space that
/// leaves no room, or every repeat taken.
pub fn temp_bucket<S: AsRef<str>>(
    space: &str,
    source: &str,
    day: Day,
    existing: &[S],
) -> Result<String, Problems> {
    for repeat in 1..=REPEATS_MAX {
        let name = candidate(space, source, day, repeat)?;
        if !existing.iter().any(|e| e.as_ref() == name) {
            return Ok(name);
        }
    }
    Err(refuse(
        format!("{source} has been imported {REPEATS_MAX} times on {day}: every name is taken"),
        space,
        source,
    ))
}

#[cfg(test)]
mod tests {
    use pigeon_kit::env::parse_date;

    use super::*;

    fn day() -> Day {
        parse_date("2026-12-13").expect("a date")
    }

    const NONE: &[&str] = &[];

    #[test]
    fn the_plan_s_example() {
        assert_eq!(
            temp_bucket("home-a", "photos-a", day(), NONE).expect("a name"),
            "home-a-temp-photos-a-2026-12-13"
        );
    }

    #[test]
    fn a_source_is_put_in_r2_s_characters() {
        for (source, part) in [
            ("Photos_A", "photos-a"),
            ("photos.a", "photos-a"),
            ("--photos--a--", "photos-a"),
            ("PHOTOS a/2026", "photos-a-2026"),
            ("fotos-ü", "fotos"),
            ("a", "a"),
        ] {
            let n = temp_bucket("home-a", source, day(), NONE).expect(source);
            assert_eq!(n, format!("home-a-temp-{part}-2026-12-13"), "{source}");
            assert!(valid_bucket(&n), "{n}");
        }
        assert_eq!(sanitize("Ünïcode"), "n-code");
        assert_eq!(sanitize("___"), "");
    }

    #[test]
    fn the_date_is_dropped_when_it_does_not_fit() {
        // `home-a-temp-` is 12, `-2026-12-13` 11: a source of 40 fits with the date (63).
        let fits = "s".repeat(40);
        let n = temp_bucket("home-a", &fits, day(), NONE).expect("dated");
        assert_eq!(n.len(), 63);
        assert!(n.ends_with("-2026-12-13"));
        // 41 does not: without the date, up to 51.
        for len in [41, 51] {
            let s = "s".repeat(len);
            let n = temp_bucket("home-a", &s, day(), NONE).expect("plain");
            assert_eq!(n, format!("home-a-temp-{s}"));
        }
    }

    #[test]
    fn a_long_source_is_cut_and_ends_with_its_hash() {
        let a = format!("{}-a", "s".repeat(60));
        let b = format!("{}-b", "s".repeat(60));
        let na = temp_bucket("home-a", &a, day(), NONE).expect("a");
        let nb = temp_bucket("home-a", &b, day(), NONE).expect("b");
        assert_eq!(na.len(), 63);
        assert!(valid_bucket(&na) && valid_bucket(&nb));
        assert_ne!(na, nb, "two long sources never share a name");
        assert_eq!(&na[..na.len() - 7], &nb[..nb.len() - 7]);
        assert_eq!(
            na,
            format!("home-a-temp-{}-{}", "s".repeat(44), short_hash(&a))
        );
        // The hash is of the source as given, so names differing only in case differ.
        let upper = temp_bucket("home-a", &a.to_uppercase(), day(), NONE).expect("A");
        assert_ne!(upper, na);
        // A cut that ends on a hyphen leaves it out.
        let hy = format!("{}-{}", "s".repeat(43), "t".repeat(30));
        let n = temp_bucket("home-a", &hy, day(), NONE).expect("hyphen");
        assert_eq!(
            n,
            format!("home-a-temp-{}-{}", "s".repeat(43), short_hash(&hy))
        );
        assert!(valid_bucket(&n));
    }

    #[test]
    fn short_hash_is_six_hex_of_sha256() {
        // SHA-256("abc") = ba7816bf…
        assert_eq!(short_hash("abc"), "ba7816");
    }

    #[test]
    fn a_repeat_the_same_day_ends_with_its_count() {
        let first = "home-a-temp-photos-a-2026-12-13";
        assert_eq!(
            temp_bucket("home-a", "photos-a", day(), &[first]).expect("second"),
            "home-a-temp-photos-a-2026-12-13-2"
        );
        let taken = [first, "home-a-temp-photos-a-2026-12-13-2", "other"];
        assert_eq!(
            temp_bucket("home-a", "photos-a", day(), &taken).expect("third"),
            "home-a-temp-photos-a-2026-12-13-3"
        );
        // Another day's import is not a repeat.
        assert_eq!(
            temp_bucket(
                "home-a",
                "photos-a",
                parse_date("2026-12-14").expect("d"),
                &taken
            )
            .expect("next day"),
            "home-a-temp-photos-a-2026-12-14"
        );
        // A repeat counts its ending: a source that fits dated alone drops the date at `-2`.
        let s = "s".repeat(40);
        let dated = temp_bucket("home-a", &s, day(), NONE).expect("dated");
        let again = temp_bucket("home-a", &s, day(), &[dated.as_str()]).expect("again");
        assert_eq!(again, format!("home-a-temp-{s}-2"));
        // And a cut one keeps its hash before the count.
        let long = "s".repeat(70);
        let cut = temp_bucket("home-a", &long, day(), NONE).expect("cut");
        let cut2 = temp_bucket("home-a", &long, day(), &[cut.as_str()]).expect("cut 2");
        assert!(
            cut2.ends_with(&format!("-{}-2", short_hash(&long))),
            "{cut2}"
        );
        assert_eq!(cut2.len(), 63);
    }

    #[test]
    fn refusals() {
        let code = |r: Result<String, Problems>| r.expect_err("refused").codes().join(",");
        assert_eq!(
            code(temp_bucket("home-a", "___", day(), NONE)),
            "buckets.import.name"
        );
        assert_eq!(
            code(temp_bucket("", "photos", day(), NONE)),
            "buckets.import.name"
        );
        let space = "s".repeat(50);
        assert_eq!(
            code(temp_bucket(&space, &"p".repeat(20), day(), NONE)),
            "buckets.import.name"
        );
        let all: Vec<String> = (1..=REPEATS_MAX)
            .map(|r| candidate("home-a", "photos-a", day(), r).expect("name"))
            .collect();
        assert_eq!(
            code(temp_bucket("home-a", "photos-a", day(), &all)),
            "buckets.import.name"
        );
    }

    #[test]
    fn every_name_made_is_valid() {
        let sources = [
            "a",
            "Photos",
            "x.y_z",
            &"q".repeat(40),
            &"q".repeat(52),
            &"q".repeat(200),
        ];
        for space in ["home-a", "Home_B", &"h".repeat(30)] {
            for source in sources {
                let mut taken: Vec<String> = Vec::new();
                for _ in 0..12 {
                    let n = temp_bucket(space, source, day(), &taken).expect("a name");
                    assert!(valid_bucket(&n), "{space} {source}: {n}");
                    assert!(n.starts_with(&temp_prefix(space)), "{n}");
                    assert!(!taken.contains(&n));
                    taken.push(n);
                }
            }
        }
    }

    #[test]
    fn r2_names() {
        for good in ["abc", "a-b", &"a".repeat(63), "0ab"] {
            assert!(valid_bucket(good), "{good}");
        }
        for bad in ["ab", "-ab", "ab-", "aBc", "a_b", "a.b", &"a".repeat(64)] {
            assert!(!valid_bucket(bad), "{bad}");
        }
    }
}
