//! SimHash: a 64-bit fingerprint of a text whose bits differ little between texts that differ
//! little. A hint (`near_text`), recorded and never decisive: two files are the same only by
//! SHA-256.
//!
//! The text is cut into words (runs of letters and digits, lowercased); each run of
//! [`SHINGLE`] words in a row is hashed with BLAKE3 (its first 8 bytes, little-endian) and
//! votes on every bit; a bit is set where the votes for it are more than against.

use crate::blake3::Blake3;

/// Words in one shingle.
pub const SHINGLE: usize = 3;
/// Bits two fingerprints may differ by and still hint `near_text`.
pub const NEAR_BITS: u32 = 3;

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn hash(shingle: &[String]) -> u64 {
    let mut h = Blake3::new();
    for (i, w) in shingle.iter().enumerate() {
        if i > 0 {
            h.update(b" ");
        }
        h.update(w.as_bytes());
    }
    let d = h.finalize();
    u64::from_le_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

/// The SimHash of `text` as 16 lowercase hex; none for a text with no words. A text of fewer
/// than [`SHINGLE`] words is one shingle.
pub fn simhash(text: &str) -> Option<String> {
    let words = words(text);
    if words.is_empty() {
        return None;
    }
    let mut votes = [0i64; 64];
    let mut vote = |h: u64| {
        for (bit, v) in votes.iter_mut().enumerate() {
            *v += if h >> bit & 1 == 1 { 1 } else { -1 };
        }
    };
    if words.len() < SHINGLE {
        vote(hash(&words));
    } else {
        for s in words.windows(SHINGLE) {
            vote(hash(s));
        }
    }
    let fp = votes
        .iter()
        .enumerate()
        .filter(|(_, v)| **v > 0)
        .fold(0u64, |fp, (bit, _)| fp | 1 << bit);
    Some(format!("{fp:016x}"))
}

/// The bits two fingerprints differ by; none when either is not 16 hex.
pub fn distance(a: &str, b: &str) -> Option<u32> {
    let parse = |s: &str| {
        (s.len() == 16)
            .then(|| u64::from_str_radix(s, 16).ok())
            .flatten()
    };
    Some((parse(a)? ^ parse(b)?).count_ones())
}

/// Whether two fingerprints are near: [`NEAR_BITS`] apart or fewer.
pub fn near(a: &str, b: &str) -> bool {
    distance(a, b).is_some_and(|d| d <= NEAR_BITS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "The quick brown fox jumps over the lazy dog while the cat sleeps by the \
        warm fire and the rain falls softly on the old roof of the quiet house near the river \
        where children play every summer afternoon until the sun goes down behind the hills";

    #[test]
    fn it_is_stable_and_ignores_case_and_punctuation() {
        let a = simhash(TEXT).expect("words");
        assert_eq!(a.len(), 16);
        assert_eq!(simhash(TEXT).as_deref(), Some(a.as_str()));
        let shouted = TEXT.to_uppercase().replace(' ', " ,, ");
        assert_eq!(simhash(&shouted).as_deref(), Some(a.as_str()));
    }

    #[test]
    fn a_small_edit_is_near_and_another_text_is_not() {
        let a = simhash(TEXT).expect("words");
        let edited = TEXT.replace("lazy dog", "lazy hound");
        let b = simhash(&edited).expect("words");
        let d = distance(&a, &b).expect("hex");
        assert!(d <= 12, "an edit of one word moved {d} bits");
        let other = simhash(
            "Invoices are due within thirty days of receipt; late payment incurs a fee of two \
             percent per month on the balance outstanding, payable to the account below.",
        )
        .expect("words");
        assert!(distance(&a, &other).expect("hex") > d);
        assert!(near(&a, &a));
    }

    #[test]
    fn no_words_no_fingerprint() {
        assert_eq!(simhash(""), None);
        assert_eq!(simhash(" .,;\n"), None);
        assert!(simhash("one").is_some());
        assert_eq!(distance("zz", "00"), None);
    }
}
