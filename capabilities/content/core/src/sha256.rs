//! SHA-256 that can be saved and taken up again in another process (plan.md V6: a large object
//! hashed across alarms). `sha2`'s `Sha256` keeps its state private, so this keeps the
//! midstate itself (eight words, the length, and the bytes of a block not yet full) and
//! advances it with `sha2::compress256`, the same function `Sha256` uses: the hash of the same
//! bytes, whatever they were cut into and wherever it was saved.

use sha2::digest::generic_array::GenericArray;

const IV: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// An incremental SHA-256 whose state can be saved ([`Sha256Hash::state`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sha256Hash {
    h: [u32; 8],
    /// Bytes given so far.
    len: u64,
    /// The bytes of the block being filled (fewer than 64).
    tail: Vec<u8>,
}

impl Default for Sha256Hash {
    fn default() -> Self {
        Self::new()
    }
}

/// A [`Sha256Hash`] as it stands.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sha256State {
    /// The eight words, as 64 hex (big-endian).
    pub h: String,
    /// The bytes hashed so far.
    pub len: u64,
    /// The bytes of a block not yet full, as hex (fewer than 64).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tail: String,
}

fn compress(h: &mut [u32; 8], blocks: &[u8]) {
    let blocks: Vec<GenericArray<u8, _>> = blocks
        .chunks_exact(64)
        .map(GenericArray::clone_from_slice)
        .collect();
    sha2::compress256(h, &blocks);
}

impl Sha256Hash {
    pub fn new() -> Self {
        Sha256Hash {
            h: IV,
            len: 0,
            tail: Vec::new(),
        }
    }

    /// Hashes `input` after what came before.
    pub fn update(&mut self, mut input: &[u8]) -> &mut Self {
        self.len = self.len.wrapping_add(input.len() as u64);
        if !self.tail.is_empty() {
            let take = (64 - self.tail.len()).min(input.len());
            self.tail.extend_from_slice(&input[..take]);
            input = &input[take..];
            if self.tail.len() < 64 {
                return self;
            }
            let block = std::mem::take(&mut self.tail);
            compress(&mut self.h, &block);
        }
        let whole = input.len() - input.len() % 64;
        // In pieces, so no large copy is held at once.
        for piece in input[..whole].chunks(64 * 1024) {
            compress(&mut self.h, piece);
        }
        self.tail.extend_from_slice(&input[whole..]);
        self
    }

    /// The 32-byte hash of everything given.
    pub fn finalize(&self) -> [u8; 32] {
        let mut h = self.h;
        let mut last = self.tail.clone();
        last.push(0x80);
        while last.len() % 64 != 56 {
            last.push(0);
        }
        last.extend_from_slice(&self.len.wrapping_mul(8).to_be_bytes());
        compress(&mut h, &last);
        let mut out = [0u8; 32];
        for (o, w) in out.chunks_exact_mut(4).zip(h.iter()) {
            o.copy_from_slice(&w.to_be_bytes());
        }
        out
    }

    /// The hash as 64 lowercase hex.
    pub fn hex(&self) -> String {
        hex::encode(self.finalize())
    }

    /// The bytes hashed so far.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether nothing was hashed yet.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The hash as it stands, to be taken up again by [`Sha256Hash::restore`].
    pub fn state(&self) -> Sha256State {
        Sha256State {
            h: hex::encode(
                self.h
                    .iter()
                    .flat_map(|w| w.to_be_bytes())
                    .collect::<Vec<u8>>(),
            ),
            len: self.len,
            tail: hex::encode(&self.tail),
        }
    }

    /// The hash [`Sha256Hash::state`] saved; refused when it does not read.
    pub fn restore(s: &Sha256State) -> Result<Sha256Hash, pigeon_kit::Problems> {
        Self::read(s).map_err(|why| {
            pigeon_kit::Problems::one(pigeon_kit::Problem::error(crate::codes::STATE, why))
        })
    }

    fn read(s: &Sha256State) -> Result<Sha256Hash, String> {
        let words = hex::decode(&s.h).map_err(|e| e.to_string())?;
        if words.len() != 32 {
            return Err("a SHA-256 state is 32 bytes".into());
        }
        let tail = hex::decode(&s.tail).map_err(|e| e.to_string())?;
        if tail.len() >= 64 || (s.len % 64) as usize != tail.len() {
            return Err("the bytes held do not match the length".into());
        }
        let mut h = [0u32; 8];
        for (w, c) in h.iter_mut().zip(words.chunks_exact(4)) {
            *w = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        Ok(Sha256Hash {
            h,
            len: s.len,
            tail,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn input(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn it_hashes_as_sha2_does_in_any_pieces() {
        for len in [0, 1, 55, 56, 63, 64, 65, 119, 128, 1000, 70_000] {
            let bytes = input(len);
            let want = hex::encode(Sha256::digest(&bytes));
            for piece in [1, 3, 64, 100, 65_536] {
                let mut h = Sha256Hash::new();
                for p in bytes.chunks(piece) {
                    h.update(p);
                }
                assert_eq!(h.hex(), want, "length {len} in pieces of {piece}");
            }
        }
    }

    #[test]
    fn a_hash_saved_and_restored_anywhere_ends_as_one_in_one_pass() {
        let bytes = input(5000);
        let want = hex::encode(Sha256::digest(&bytes));
        for cut in [0, 1, 63, 64, 65, 1024, 4999, 5000] {
            let mut h = Sha256Hash::new();
            h.update(&bytes[..cut]);
            let saved = serde_json::to_string(&h.state()).expect("saved");
            let mut again = Sha256Hash::restore(&serde_json::from_str(&saved).expect("read"))
                .expect("restored");
            again.update(&bytes[cut..]);
            assert_eq!(again.hex(), want, "cut at {cut}");
        }
        let mut bad = Sha256Hash::new().update(b"abc").state();
        bad.len = 4;
        assert!(Sha256Hash::restore(&bad).is_err());
    }
}
