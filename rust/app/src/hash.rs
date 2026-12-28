//! `HashUtil`: the file checksums of the checksum window and of `FileChecksum`.
//!
//! SHA-2 comes from the `sha2` crate; MD5 (RFC 1321) and SHA-1 (RFC 3174) are written here
//! because their crates are not in the offline cargo cache. Both are tested against the RFC
//! vectors below.

use sha2::Digest;
use std::io::Read;
use std::path::Path;

/// `MessageDigest.getInstance(algorithm)`: the names Java's SUN provider takes, case ignored.
pub enum Hasher {
    Md5(Md5),
    Sha1(Sha1),
    Sha224(sha2::Sha224),
    Sha256(sha2::Sha256),
    Sha384(sha2::Sha384),
    Sha512(sha2::Sha512),
}

impl Hasher {
    pub fn new(algorithm: &str) -> Option<Hasher> {
        Some(match algorithm.to_ascii_uppercase().as_str() {
            "MD5" => Hasher::Md5(Md5::new()),
            "SHA-1" | "SHA1" | "SHA" => Hasher::Sha1(Sha1::new()),
            "SHA-224" | "SHA224" => Hasher::Sha224(sha2::Sha224::new()),
            "SHA-256" | "SHA256" => Hasher::Sha256(sha2::Sha256::new()),
            "SHA-384" | "SHA384" => Hasher::Sha384(sha2::Sha384::new()),
            "SHA-512" | "SHA512" => Hasher::Sha512(sha2::Sha512::new()),
            _ => return None,
        })
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Md5(h) => h.update(data),
            Hasher::Sha1(h) => h.update(data),
            Hasher::Sha224(h) => h.update(data),
            Hasher::Sha256(h) => h.update(data),
            Hasher::Sha384(h) => h.update(data),
            Hasher::Sha512(h) => h.update(data),
        }
    }

    /// The digest in lower case hex (`"%02x".format`).
    pub fn hex(self) -> String {
        let bytes: Vec<u8> = match self {
            Hasher::Md5(h) => h.finish().to_vec(),
            Hasher::Sha1(h) => h.finish().to_vec(),
            Hasher::Sha224(h) => h.finalize().to_vec(),
            Hasher::Sha256(h) => h.finalize().to_vec(),
            Hasher::Sha384(h) => h.finalize().to_vec(),
            Hasher::Sha512(h) => h.finalize().to_vec(),
        };
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// `HashUtil.fileHash`: reads the file in 8 KiB blocks and reports each new percent.
pub fn file_hash(
    algorithm: &str,
    file: &Path,
    mut on_percent: impl FnMut(i32),
) -> Result<String, String> {
    let mut hasher =
        Hasher::new(algorithm).ok_or_else(|| format!("{algorithm} MessageDigest not available"))?;
    let mut f = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buffer = vec![0u8; 8192];
    let mut processed = 0u64;
    let mut last = 0;
    loop {
        let n = f.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        processed += n as u64;
        // `calcPercent`: 0 for an empty file.
        let percent = processed
            .saturating_mul(100)
            .checked_div(size)
            .map_or(0, |p| p as i32);
        if percent != last {
            on_percent(percent);
            last = percent;
        }
    }
    Ok(hasher.hex())
}

/// Padding shared by MD5 (length little endian) and SHA-1 (big endian): a block buffer.
struct Blocks {
    buffer: [u8; 64],
    filled: usize,
    length: u64,
}

impl Blocks {
    fn new() -> Self {
        Blocks {
            buffer: [0; 64],
            filled: 0,
            length: 0,
        }
    }

    fn update(&mut self, mut data: &[u8], mut block: impl FnMut(&[u8; 64])) {
        self.length = self.length.wrapping_add(data.len() as u64);
        while !data.is_empty() {
            let take = (64 - self.filled).min(data.len());
            self.buffer[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled == 64 {
                block(&self.buffer);
                self.filled = 0;
            }
        }
    }

    fn finish(mut self, big_endian: bool, mut block: impl FnMut(&[u8; 64])) {
        let bits = self.length.wrapping_mul(8);
        let length = if big_endian {
            bits.to_be_bytes()
        } else {
            bits.to_le_bytes()
        };
        let mut tail = vec![0x80u8];
        let pad = (55usize.wrapping_sub(self.filled)) % 64;
        tail.extend(std::iter::repeat_n(0u8, pad));
        tail.extend_from_slice(&length);
        self.length = 0;
        let filled = self.filled;
        let mut buffer = self.buffer;
        let mut at = filled;
        for b in tail {
            buffer[at] = b;
            at += 1;
            if at == 64 {
                block(&buffer);
                at = 0;
            }
        }
    }
}

pub struct Md5 {
    state: [u32; 4],
    blocks: Blocks,
}

const MD5_S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

fn md5_block(state: &mut [u32; 4], block: &[u8; 64]) {
    let m: Vec<u32> = block
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let [mut a, mut b, mut c, mut d] = *state;
    for (i, shift) in MD5_S.iter().enumerate() {
        let (f, g) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        // K[i] = floor(|sin(i + 1)| * 2^32).
        let k = ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
        let rotated = a
            .wrapping_add(f)
            .wrapping_add(k)
            .wrapping_add(m[g])
            .rotate_left(*shift);
        a = d;
        d = c;
        c = b;
        b = b.wrapping_add(rotated);
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d]) {
        *s = s.wrapping_add(v);
    }
}

impl Md5 {
    pub fn new() -> Self {
        Md5 {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            blocks: Blocks::new(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let state = &mut self.state;
        self.blocks.update(data, |b| md5_block(state, b));
    }

    pub fn finish(mut self) -> [u8; 16] {
        let state = &mut self.state;
        self.blocks.finish(false, |b| md5_block(state, b));
        let mut out = [0u8; 16];
        for (i, s) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&s.to_le_bytes());
        }
        out
    }
}

pub struct Sha1 {
    state: [u32; 5],
    blocks: Blocks,
}

fn sha1_block(state: &mut [u32; 5], block: &[u8; 64]) {
    let mut w = [0u32; 80];
    for (wi, c) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *wi = u32::from_be_bytes(*c);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for (i, wi) in w.iter().enumerate() {
        let (f, k) = match i / 20 {
            0 => ((b & c) | (!b & d), 0x5a82_7999),
            1 => (b ^ c ^ d, 0x6ed9_eba1),
            2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
            _ => (b ^ c ^ d, 0xca62_c1d6),
        };
        let t = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(*wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = t;
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d, e]) {
        *s = s.wrapping_add(v);
    }
}

impl Sha1 {
    pub fn new() -> Self {
        Sha1 {
            state: [
                0x6745_2301,
                0xefcd_ab89,
                0x98ba_dcfe,
                0x1032_5476,
                0xc3d2_e1f0,
            ],
            blocks: Blocks::new(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let state = &mut self.state;
        self.blocks.update(data, |b| sha1_block(state, b));
    }

    pub fn finish(mut self) -> [u8; 20] {
        let state = &mut self.state;
        self.blocks.finish(true, |b| sha1_block(state, b));
        let mut out = [0u8; 20];
        for (i, s) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&s.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(algorithm: &str, data: &[u8]) -> String {
        let mut h = Hasher::new(algorithm).expect("algorithm");
        h.update(data);
        h.hex()
    }

    #[test]
    fn md5_rfc_1321_vectors() {
        let cases = [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(hex("MD5", input.as_bytes()), expected, "{input}");
        }
    }

    #[test]
    fn sha1_rfc_3174_vectors() {
        assert_eq!(
            hex("SHA-1", b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(
                "sha1",
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            ),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            hex("SHA-1", &million),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
        assert_eq!(
            hex("SHA-1", b""),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
    }

    #[test]
    fn split_updates_match_one_update() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
        for algorithm in ["MD5", "SHA-1", "SHA-256", "SHA-512"] {
            let mut h = Hasher::new(algorithm).expect("algorithm");
            for chunk in data.chunks(63) {
                h.update(chunk);
            }
            assert_eq!(h.hex(), hex(algorithm, &data), "{algorithm}");
        }
    }

    #[test]
    fn sha2_and_unknown_names() {
        assert_eq!(
            hex("SHA-256", b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(Hasher::new("CRC32").is_none());
        let dir = std::env::temp_dir().join("atlas-hash-test");
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("f.bin");
        std::fs::write(&file, vec![1u8; 20_000]).expect("write");
        let mut percents = Vec::new();
        let h = file_hash("MD5", &file, |p| percents.push(p)).expect("hash");
        assert_eq!(h, hex("MD5", &[1u8; 20_000]));
        assert_eq!(percents.last(), Some(&100));
        assert!(file_hash("CRC32", &file, |_| {}).is_err());
    }
}
