//! A small deterministic generator (SplitMix64) for what a page draws at random: the hero's
//! typed words' order and its walks. Seeded from the page's seed (`Context::seed`), so the same
//! content at the same commit renders the same bytes. The algorithm is `branding`'s, number for
//! number, so the same seed draws the same order and the same paths as `fly@1` did.

/// SplitMix64.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator from `seed`.
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// An integer in `lo..=hi` (`lo` when `hi < lo`).
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % ((hi - lo + 1) as u64)) as i32
    }

    /// Whether an event of probability `p` happens.
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
}

/// `words` shuffled by `rng` (Fisher–Yates from the end), then `last` when set: `branding`'s
/// `order`, draw for draw.
pub fn order(words: &[String], last: Option<&str>, rng: &mut Rng) -> Vec<String> {
    let mut head: Vec<String> = words.to_vec();
    for k in (1..head.len()).rev() {
        let j = (rng.next_u64() % (k as u64 + 1)) as usize;
        head.swap(k, j);
    }
    head.extend(last.map(str::to_string));
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_splitmix64() {
        // SplitMix64's reference values for seed 0.
        let mut r = Rng::new(0);
        assert_eq!(r.next_u64(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(r.next_u64(), 0x6E78_9E6A_A1B9_65F4);
    }

    /// `fly@1`'s order of its words for seed 7.
    #[test]
    fn the_same_seed_shuffles_as_fly_did() {
        let words: Vec<String> = [
            "emails.",
            "photos.",
            "videos.",
            "voice recordings.",
            "bank statements.",
            "screenshots.",
        ]
        .map(String::from)
        .to_vec();
        let o = order(&words, Some("uncertainty."), &mut Rng::new(7));
        assert_eq!(
            o,
            [
                "photos.",
                "screenshots.",
                "emails.",
                "videos.",
                "bank statements.",
                "voice recordings.",
                "uncertainty."
            ]
        );
    }

    #[test]
    fn the_last_word_stays_last() {
        let words: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let o = order(&words[..3], Some("d"), &mut Rng::new(7));
        assert_eq!(o.last().map(String::as_str), Some("d"));
        let mut sorted = o[..3].to_vec();
        sorted.sort();
        assert_eq!(sorted, ["a", "b", "c"]);
    }
}
