//! How the Worker answers a container's reads of the source in its hand: `GET` and `HEAD` of
//! `http://media.internal/<sha256>`, whole or one range. Nothing else has an answer.

/// What a request gets, for an object of `size` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The whole of it, `200`.
    Whole,
    /// `length` bytes from `offset`, `206`.
    Some { offset: u64, length: u64 },
    /// No such bytes, `416`.
    None,
}

/// Reads a `Range` header. One that is not a single byte range is as if it were not there.
pub fn part(range: Option<&str>, size: u64) -> Part {
    let Some((from, to)) = range
        .and_then(|r| r.trim().strip_prefix("bytes="))
        .filter(|r| !r.contains(','))
        .and_then(|r| r.split_once('-'))
    else {
        return Part::Whole;
    };
    let number = |s: &str| s.trim().parse::<u64>().ok();
    let (offset, end) = match (number(from), number(to)) {
        // The last bytes.
        (None, Some(n)) if from.trim().is_empty() => (size.saturating_sub(n), size),
        (Some(a), None) if to.trim().is_empty() => (a, size),
        (Some(a), Some(b)) if a <= b => (a, b.saturating_add(1).min(size)),
        _ => return Part::Whole,
    };
    if offset >= end {
        return Part::None;
    }
    Part::Some {
        offset,
        length: end - offset,
    }
}

/// The source a path names.
pub fn named(path: &str) -> Option<&str> {
    path.strip_prefix('/')
        .filter(|s| pigeon_content::valid_sha256(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_read_as_the_tools_send_them() {
        let some = |offset, length| Part::Some { offset, length };
        for (range, want) in [
            (None, Part::Whole),
            (Some("bytes=0-"), some(0, 100)),
            (Some("bytes=90-"), some(90, 10)),
            (Some("bytes=10-19"), some(10, 10)),
            (Some("bytes=90-500"), some(90, 10)),
            (Some("bytes=-5"), some(95, 5)),
            (Some("bytes=-500"), some(0, 100)),
            (Some("bytes=100-"), Part::None),
            (Some("bytes=-0"), Part::None),
            (Some("bytes=5-2"), Part::Whole),
            (Some("bytes=0-1,5-6"), Part::Whole),
            (Some("lines=1-2"), Part::Whole),
            (Some("bytes=x-2"), Part::Whole),
        ] {
            assert_eq!(part(range, 100), want, "{range:?}");
        }
        assert_eq!(part(Some("bytes=0-"), 0), Part::None);
    }

    #[test]
    fn only_a_sha_256_is_a_name() {
        let sha = "ab".repeat(32);
        assert_eq!(named(&format!("/{sha}")), Some(sha.as_str()));
        for p in ["/", "", "/blobs/sha256/x", "/../ab"] {
            assert_eq!(named(p), None);
        }
    }
}
