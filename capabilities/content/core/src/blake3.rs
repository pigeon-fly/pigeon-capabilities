//! BLAKE3 (hash mode, 32-byte output), pure and incremental: what a host computes beside
//! SHA-256 while it stages a file, and what SimHash hashes its shingles with. A plain port of
//! the specification's reference implementation, checked against the official test vectors.
//! No SIMD and no threads: about as fast as SHA-256 in WebAssembly, which is what hosts run.

const OUT_LEN: usize = 32;
const BLOCK_LEN: usize = 64;
const CHUNK_LEN: usize = 1024;

const CHUNK_START: u32 = 1 << 0;
const CHUNK_END: u32 = 1 << 1;
const PARENT: u32 = 1 << 2;
const ROOT: u32 = 1 << 3;

const IV: [u32; 8] = [
    0x6A09_E667,
    0xBB67_AE85,
    0x3C6E_F372,
    0xA54F_F53A,
    0x510E_527F,
    0x9B05_688C,
    0x1F83_D9AB,
    0x5BE0_CD19,
];

const MSG_PERMUTATION: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];

#[allow(clippy::too_many_arguments)]
fn g(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, mx: u32, my: u32) {
    s[a] = s[a].wrapping_add(s[b]).wrapping_add(mx);
    s[d] = (s[d] ^ s[a]).rotate_right(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_right(12);
    s[a] = s[a].wrapping_add(s[b]).wrapping_add(my);
    s[d] = (s[d] ^ s[a]).rotate_right(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_right(7);
}

fn round(s: &mut [u32; 16], m: &[u32; 16]) {
    g(s, 0, 4, 8, 12, m[0], m[1]);
    g(s, 1, 5, 9, 13, m[2], m[3]);
    g(s, 2, 6, 10, 14, m[4], m[5]);
    g(s, 3, 7, 11, 15, m[6], m[7]);
    g(s, 0, 5, 10, 15, m[8], m[9]);
    g(s, 1, 6, 11, 12, m[10], m[11]);
    g(s, 2, 7, 8, 13, m[12], m[13]);
    g(s, 3, 4, 9, 14, m[14], m[15]);
}

fn permute(m: &mut [u32; 16]) {
    let mut p = [0u32; 16];
    for (i, w) in p.iter_mut().enumerate() {
        *w = m[MSG_PERMUTATION[i]];
    }
    *m = p;
}

fn compress(
    cv: &[u32; 8],
    block: &[u32; 16],
    counter: u64,
    block_len: u32,
    flags: u32,
) -> [u32; 16] {
    let mut s = [
        cv[0],
        cv[1],
        cv[2],
        cv[3],
        cv[4],
        cv[5],
        cv[6],
        cv[7],
        IV[0],
        IV[1],
        IV[2],
        IV[3],
        counter as u32,
        (counter >> 32) as u32,
        block_len,
        flags,
    ];
    let mut m = *block;
    for r in 0..7 {
        round(&mut s, &m);
        if r < 6 {
            permute(&mut m);
        }
    }
    for i in 0..8 {
        s[i] ^= s[i + 8];
        s[i + 8] ^= cv[i];
    }
    s
}

fn first_8(words: [u32; 16]) -> [u32; 8] {
    let mut out = [0u32; 8];
    out.copy_from_slice(&words[..8]);
    out
}

fn words_of(block: &[u8; BLOCK_LEN]) -> [u32; 16] {
    let mut words = [0u32; 16];
    for (w, b) in words.iter_mut().zip(block.chunks_exact(4)) {
        *w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    }
    words
}

struct Output {
    cv: [u32; 8],
    block: [u32; 16],
    counter: u64,
    block_len: u32,
    flags: u32,
}

impl Output {
    fn chaining_value(&self) -> [u32; 8] {
        first_8(compress(
            &self.cv,
            &self.block,
            self.counter,
            self.block_len,
            self.flags,
        ))
    }

    fn root_hash(&self) -> [u8; OUT_LEN] {
        let words = compress(&self.cv, &self.block, 0, self.block_len, self.flags | ROOT);
        let mut out = [0u8; OUT_LEN];
        for (o, w) in out.chunks_exact_mut(4).zip(words.iter()) {
            o.copy_from_slice(&w.to_le_bytes());
        }
        out
    }
}

#[derive(Clone)]
struct ChunkState {
    cv: [u32; 8],
    counter: u64,
    block: [u8; BLOCK_LEN],
    block_len: usize,
    blocks_compressed: usize,
}

impl ChunkState {
    fn new(counter: u64) -> Self {
        ChunkState {
            cv: IV,
            counter,
            block: [0; BLOCK_LEN],
            block_len: 0,
            blocks_compressed: 0,
        }
    }

    fn len(&self) -> usize {
        BLOCK_LEN * self.blocks_compressed + self.block_len
    }

    fn start_flag(&self) -> u32 {
        if self.blocks_compressed == 0 {
            CHUNK_START
        } else {
            0
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        while !input.is_empty() {
            if self.block_len == BLOCK_LEN {
                let words = words_of(&self.block);
                self.cv = first_8(compress(
                    &self.cv,
                    &words,
                    self.counter,
                    BLOCK_LEN as u32,
                    self.start_flag(),
                ));
                self.blocks_compressed += 1;
                self.block = [0; BLOCK_LEN];
                self.block_len = 0;
            }
            let take = (BLOCK_LEN - self.block_len).min(input.len());
            self.block[self.block_len..self.block_len + take].copy_from_slice(&input[..take]);
            self.block_len += take;
            input = &input[take..];
        }
    }

    fn output(&self) -> Output {
        Output {
            cv: self.cv,
            block: words_of(&self.block),
            counter: self.counter,
            block_len: self.block_len as u32,
            flags: self.start_flag() | CHUNK_END,
        }
    }
}

fn parent(left: [u32; 8], right: [u32; 8]) -> Output {
    let mut block = [0u32; 16];
    block[..8].copy_from_slice(&left);
    block[8..].copy_from_slice(&right);
    Output {
        cv: IV,
        block,
        counter: 0,
        block_len: BLOCK_LEN as u32,
        flags: PARENT,
    }
}

/// An incremental BLAKE3 hash: [`Blake3::update`] with the bytes in order, then
/// [`Blake3::hex`].
#[derive(Clone)]
pub struct Blake3 {
    chunk: ChunkState,
    stack: Vec<[u32; 8]>,
}

impl Default for Blake3 {
    fn default() -> Self {
        Self::new()
    }
}

impl Blake3 {
    pub fn new() -> Self {
        Blake3 {
            chunk: ChunkState::new(0),
            stack: Vec::new(),
        }
    }

    fn add_chunk(&mut self, mut cv: [u32; 8], mut total: u64) {
        while total & 1 == 0 {
            let Some(left) = self.stack.pop() else { break };
            cv = parent(left, cv).chaining_value();
            total >>= 1;
        }
        self.stack.push(cv);
    }

    /// Hashes `input` after what came before.
    pub fn update(&mut self, mut input: &[u8]) -> &mut Self {
        while !input.is_empty() {
            if self.chunk.len() == CHUNK_LEN {
                let cv = self.chunk.output().chaining_value();
                let total = self.chunk.counter + 1;
                self.add_chunk(cv, total);
                self.chunk = ChunkState::new(total);
            }
            let take = (CHUNK_LEN - self.chunk.len()).min(input.len());
            self.chunk.update(&input[..take]);
            input = &input[take..];
        }
        self
    }

    /// The 32-byte hash of everything given.
    pub fn finalize(&self) -> [u8; OUT_LEN] {
        let mut out = self.chunk.output();
        for left in self.stack.iter().rev() {
            out = parent(*left, out.chaining_value());
        }
        out.root_hash()
    }

    /// The hash as 64 lowercase hex.
    pub fn hex(&self) -> String {
        hex::encode(self.finalize())
    }
}

/// A [`Blake3`] as it stands, to be taken up again in another process (plan.md V6: a large
/// object hashed across alarms): the chunk being hashed (its chaining value, counter, the
/// block held and how many blocks it compressed) and the stack of finished subtrees' chaining
/// values. Exact: [`Blake3::restore`] continues as the hash would have.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blake3State {
    /// The chunk's chaining value, as 64 hex (eight words, little-endian).
    pub cv: String,
    /// The chunk's index.
    pub counter: u64,
    /// The block held, as hex (at most 64 bytes).
    pub block: String,
    pub blocks_compressed: u32,
    /// The finished subtrees' chaining values, oldest first, each as 64 hex.
    pub stack: Vec<String>,
}

fn words_hex(w: &[u32; 8]) -> String {
    hex::encode(w.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())
}

fn hex_words(s: &str) -> Result<[u32; 8], String> {
    let b = hex::decode(s).map_err(|e| e.to_string())?;
    if b.len() != 32 {
        return Err("a chaining value is 32 bytes".into());
    }
    let mut w = [0u32; 8];
    for (x, c) in w.iter_mut().zip(b.chunks_exact(4)) {
        *x = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    }
    Ok(w)
}

impl Blake3 {
    /// The hash as it stands, to be taken up again by [`Blake3::restore`].
    pub fn state(&self) -> Blake3State {
        Blake3State {
            cv: words_hex(&self.chunk.cv),
            counter: self.chunk.counter,
            block: hex::encode(&self.chunk.block[..self.chunk.block_len]),
            blocks_compressed: u32::try_from(self.chunk.blocks_compressed).unwrap_or(u32::MAX),
            stack: self.stack.iter().map(words_hex).collect(),
        }
    }

    /// The hash [`Blake3::state`] saved; refused when it does not read.
    pub fn restore(s: &Blake3State) -> Result<Blake3, pigeon_kit::Problems> {
        Self::read(s).map_err(|why| {
            pigeon_kit::Problems::one(pigeon_kit::Problem::error(crate::codes::STATE, why))
        })
    }

    fn read(s: &Blake3State) -> Result<Blake3, String> {
        let held = hex::decode(&s.block).map_err(|e| e.to_string())?;
        if held.len() > BLOCK_LEN {
            return Err("a block is at most 64 bytes".into());
        }
        let blocks = usize::try_from(s.blocks_compressed).map_err(|e| e.to_string())?;
        if blocks * BLOCK_LEN + held.len() > CHUNK_LEN {
            return Err("a chunk is at most 1024 bytes".into());
        }
        let mut block = [0u8; BLOCK_LEN];
        block[..held.len()].copy_from_slice(&held);
        Ok(Blake3 {
            chunk: ChunkState {
                cv: hex_words(&s.cv)?,
                counter: s.counter,
                block,
                block_len: held.len(),
                blocks_compressed: blocks,
            },
            stack: s
                .stack
                .iter()
                .map(|h| hex_words(h))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// The BLAKE3 of `bytes`, as 64 lowercase hex.
pub fn blake3_hex(bytes: &[u8]) -> String {
    Blake3::new().update(bytes).hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The official vectors (BLAKE3-team/BLAKE3, `test_vectors/test_vectors.json`, hash mode,
    /// first 32 bytes): the input is 0, 1, …, 250 repeated.
    const VECTORS: &[(usize, &str)] = &[
        (
            0,
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
        ),
        (
            1,
            "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213",
        ),
        (
            2,
            "7b7015bb92cf0b318037702a6cdd81dee41224f734684c2c122cd6359cb1ee63",
        ),
        (
            3,
            "e1be4d7a8ab5560aa4199eea339849ba8e293d55ca0a81006726d184519e647f",
        ),
        (
            4,
            "f30f5ab28fe047904037f77b6da4fea1e27241c5d132638d8bedce9d40494f32",
        ),
        (
            5,
            "b40b44dfd97e7a84a996a91af8b85188c66c126940ba7aad2e7ae6b385402aa2",
        ),
        (
            6,
            "06c4e8ffb6872fad96f9aaca5eee1553eb62aed0ad7198cef42e87f6a616c844",
        ),
        (
            7,
            "3f8770f387faad08faa9d8414e9f449ac68e6ff0417f673f602a646a891419fe",
        ),
        (
            8,
            "2351207d04fc16ade43ccab08600939c7c1fa70a5c0aaca76063d04c3228eaeb",
        ),
        (
            63,
            "e9bc37a594daad83be9470df7f7b3798297c3d834ce80ba85d6e207627b7db7b",
        ),
        (
            64,
            "4eed7141ea4a5cd4b788606bd23f46e212af9cacebacdc7d1f4c6dc7f2511b98",
        ),
        (
            65,
            "de1e5fa0be70df6d2be8fffd0e99ceaa8eb6e8c93a63f2d8d1c30ecb6b263dee",
        ),
        (
            127,
            "d81293fda863f008c09e92fc382a81f5a0b4a1251cba1634016a0f86a6bd640d",
        ),
        (
            128,
            "f17e570564b26578c33bb7f44643f539624b05df1a76c81f30acd548c44b45ef",
        ),
        (
            129,
            "683aaae9f3c5ba37eaaf072aed0f9e30bac0865137bae68b1fde4ca2aebdcb12",
        ),
        (
            1023,
            "10108970eeda3eb932baac1428c7a2163b0e924c9a9e25b35bba72b28f70bd11",
        ),
        (
            1024,
            "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7",
        ),
        (
            1025,
            "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444",
        ),
        (
            2048,
            "e776b6028c7cd22a4d0ba182a8bf62205d2ef576467e838ed6f2529b85fba24a",
        ),
        (
            2049,
            "5f4d72f40d7a5f82b15ca2b2e44b1de3c2ef86c426c95c1af0b6879522563030",
        ),
        (
            3072,
            "b98cb0ff3623be03326b373de6b9095218513e64f1ee2edd2525c7ad1e5cffd2",
        ),
        (
            3073,
            "7124b49501012f81cc7f11ca069ec9226cecb8a2c850cfe644e327d22d3e1cd3",
        ),
        (
            4096,
            "015094013f57a5277b59d8475c0501042c0b642e531b0a1c8f58d2163229e969",
        ),
        (
            4097,
            "9b4052b38f1c5fc8b1f9ff7ac7b27cd242487b3d890d15c96a1c25b8aa0fb995",
        ),
        (
            5120,
            "9cadc15fed8b5d854562b26a9536d9707cadeda9b143978f319ab34230535833",
        ),
        (
            5121,
            "628bd2cb2004694adaab7bbd778a25df25c47b9d4155a55f8fbd79f2fe154cff",
        ),
        (
            6144,
            "3e2e5b74e048f3add6d21faab3f83aa44d3b2278afb83b80b3c35164ebeca205",
        ),
        (
            6145,
            "f1323a8631446cc50536a9f705ee5cb619424d46887f3c376c695b70e0f0507f",
        ),
        (
            7168,
            "61da957ec2499a95d6b8023e2b0e604ec7f6b50e80a9678b89d2628e99ada77a",
        ),
        (
            7169,
            "a003fc7a51754a9b3c7fae0367ab3d782dccf28855a03d435f8cfe74605e7817",
        ),
        (
            8192,
            "aae792484c8efe4f19e2ca7d371d8c467ffb10748d8a5a1ae579948f718a2a63",
        ),
        (
            8193,
            "bab6c09cb8ce8cf459261398d2e7aef35700bf488116ceb94a36d0f5f1b7bc3b",
        ),
        (
            16384,
            "f875d6646de28985646f34ee13be9a576fd515f76b5b0a26bb324735041ddde4",
        ),
        (
            31744,
            "62b6960e1a44bcc1eb1a611a8d6235b6b4b78f32e7abc4fb4c6cdcce94895c47",
        ),
        (
            102400,
            "bc3e3d41a1146b069abffad3c0d44860cf664390afce4d9661f7902e7943e085",
        ),
    ];

    fn input(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn the_official_vectors_hash_whole() {
        for (len, want) in VECTORS {
            assert_eq!(blake3_hex(&input(*len)), *want, "length {len}");
        }
    }

    #[test]
    fn a_hash_saved_and_restored_anywhere_ends_as_one_in_one_pass() {
        for (len, want) in VECTORS {
            let bytes = input(*len);
            for cut in [0, 1, 63, 64, 1023, 1024, 1025, 4096, *len / 2, *len] {
                let cut = cut.min(*len);
                let mut h = Blake3::new();
                h.update(&bytes[..cut]);
                let saved = serde_json::to_string(&h.state()).expect("saved");
                let mut again = Blake3::restore(&serde_json::from_str(&saved).expect("read"))
                    .expect("restored");
                again.update(&bytes[cut..]);
                assert_eq!(again.hex(), *want, "length {len} cut at {cut}");
            }
        }
    }

    #[test]
    fn the_official_vectors_hash_in_uneven_pieces() {
        for (len, want) in VECTORS {
            let bytes = input(*len);
            for piece in [1, 7, 64, 1000, 1024, 4099] {
                let mut h = Blake3::new();
                for p in bytes.chunks(piece) {
                    h.update(p);
                }
                assert_eq!(h.hex(), *want, "length {len} in pieces of {piece}");
            }
        }
    }
}
