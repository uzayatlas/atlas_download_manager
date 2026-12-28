//! A QR code encoder for the QR window (`rememberQrCodePainter` of qrose): byte mode, the
//! smallest version 1 to 40 that holds the text at error correction level M, the mask with
//! the lowest penalty (ISO/IEC 18004). Written here because no QR crate is in the offline
//! cargo cache.

/// The modules of a QR code, `true` for dark; `size` x `size`, without the quiet zone.
pub struct QrCode {
    pub size: usize,
    modules: Vec<bool>,
    function: Vec<bool>,
}

/// Error correction codewords per block and block counts, level M, versions 1 to 40.
const ECC_PER_BLOCK: [usize; 40] = [
    10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28,
    28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
];
const BLOCKS: [usize; 40] = [
    1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25,
    26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
];
/// Format bits of level M.
const LEVEL_BITS: u32 = 0;

impl QrCode {
    /// `None` when the text does not fit in version 40.
    pub fn encode(text: &str) -> Option<QrCode> {
        let data = text.as_bytes();
        let (version, capacity) = (1..=40).find_map(|v| {
            let capacity = data_codewords(v) * 8;
            let count_bits = if v < 10 { 8 } else { 16 };
            (4 + count_bits + data.len() * 8 <= capacity).then_some((v, capacity))
        })?;
        let mut bits = Bits::default();
        bits.push(0b0100, 4);
        bits.push(data.len() as u32, if version < 10 { 8 } else { 16 });
        for b in data {
            bits.push(u32::from(*b), 8);
        }
        bits.push(0, (capacity - bits.len()).min(4));
        let pad = (8 - bits.len() % 8) % 8;
        bits.push(0, pad);
        let mut codewords = bits.bytes();
        for pad in [0xEC, 0x11].iter().cycle() {
            if codewords.len() * 8 >= capacity {
                break;
            }
            codewords.push(*pad);
        }
        let all = interleave(version, &codewords);
        let size = version * 4 + 17;
        let mut qr = QrCode {
            size,
            modules: vec![false; size * size],
            function: vec![false; size * size],
        };
        qr.draw_function_patterns(version);
        qr.draw_codewords(&all);
        let mut best = (u32::MAX, 0);
        for mask in 0..8 {
            qr.apply_mask(mask);
            qr.draw_format(mask);
            let penalty = qr.penalty();
            if penalty < best.0 {
                best = (penalty, mask);
            }
            qr.apply_mask(mask);
        }
        qr.apply_mask(best.1);
        qr.draw_format(best.1);
        Some(qr)
    }

    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.modules[y * self.size + x] = dark;
        self.function[y * self.size + x] = true;
    }

    fn draw_function_patterns(&mut self, version: usize) {
        let size = self.size;
        for i in 0..size {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        self.draw_finder(3, 3);
        self.draw_finder(size - 4, 3);
        self.draw_finder(3, size - 4);
        let positions = alignment_positions(version);
        let n = positions.len();
        for (i, x) in positions.iter().enumerate() {
            for (j, y) in positions.iter().enumerate() {
                let corner = (i == 0 && j == 0) || (i == 0 && j == n - 1) || (i == n - 1 && j == 0);
                if !corner {
                    for dy in -2i32..=2 {
                        for dx in -2i32..=2 {
                            let d = dx.abs().max(dy.abs());
                            self.set((*x as i32 + dx) as usize, (*y as i32 + dy) as usize, d != 1);
                        }
                    }
                }
            }
        }
        // Reserve the format areas; `draw_format` writes them.
        self.draw_format(0);
        if version >= 7 {
            let mut rem = version as u32;
            for _ in 0..12 {
                rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
            }
            let bits = ((version as u32) << 12) | rem;
            for i in 0..18 {
                let dark = (bits >> i) & 1 == 1;
                let (a, b) = (size - 11 + i % 3, i / 3);
                self.set(a, b, dark);
                self.set(b, a, dark);
            }
        }
    }

    fn draw_finder(&mut self, cx: usize, cy: usize) {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                if x < 0 || y < 0 || x >= self.size as i32 || y >= self.size as i32 {
                    continue;
                }
                let d = dx.abs().max(dy.abs());
                self.set(x as usize, y as usize, d != 2 && d != 4);
            }
        }
    }

    fn draw_format(&mut self, mask: u32) {
        let bits = format_bits(mask);
        let bit = |i: u32| (bits >> i) & 1 == 1;
        let size = self.size;
        for i in 0..6 {
            self.set(8, i, bit(i as u32));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i as u32));
        }
        for i in 0..8 {
            self.set(size - 1 - i, 8, bit(i as u32));
        }
        for i in 8..15 {
            self.set(8, size - 15 + i, bit(i as u32));
        }
        self.set(8, size - 8, true);
    }

    fn draw_codewords(&mut self, data: &[u8]) {
        let size = self.size;
        let mut i = 0;
        let mut right = size as i32 - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..size {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = ((right + 1) & 2) == 0;
                    let y = if upward { size - 1 - vert } else { vert };
                    if !self.function[y * size + x] && i < data.len() * 8 {
                        self.modules[y * size + x] = (data[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        i += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u32) {
        let size = self.size;
        for y in 0..size {
            for x in 0..size {
                let invert = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                if invert && !self.function[y * size + x] {
                    self.modules[y * size + x] ^= true;
                }
            }
        }
    }

    /// The four penalty rules of ISO/IEC 18004 8.8.2.
    fn penalty(&self) -> u32 {
        let size = self.size;
        let mut result = 0;
        let line = |get: &dyn Fn(usize) -> bool| -> u32 {
            let mut p = 0;
            let mut run = 1;
            for i in 1..size {
                if get(i) == get(i - 1) {
                    run += 1;
                    if run == 5 {
                        p += 3;
                    } else if run > 5 {
                        p += 1;
                    }
                } else {
                    run = 1;
                }
            }
            // Finder-like 1:1:3:1:1 runs with four light modules on one side.
            let pattern = [true, false, true, true, true, false, true];
            for i in 0..size.saturating_sub(6) {
                if (0..7).all(|k| get(i + k) == pattern[k]) {
                    let before = (i >= 4) && (i - 4..i).all(|k| !get(k));
                    let after = i + 11 <= size && (i + 7..i + 11).all(|k| !get(k));
                    if before || after {
                        p += 40;
                    }
                }
            }
            p
        };
        for y in 0..size {
            result += line(&|x| self.dark(x, y));
        }
        for x in 0..size {
            result += line(&|y| self.dark(x, y));
        }
        for y in 0..size - 1 {
            for x in 0..size - 1 {
                let c = self.dark(x, y);
                if c == self.dark(x + 1, y)
                    && c == self.dark(x, y + 1)
                    && c == self.dark(x + 1, y + 1)
                {
                    result += 3;
                }
            }
        }
        let dark = self.modules.iter().filter(|m| **m).count();
        let total = size * size;
        // Each 5 % away from half is 10 points.
        let k = (dark * 20)
            .abs_diff(total * 10)
            .div_ceil(total)
            .saturating_sub(1);
        result + k as u32 * 10
    }
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn push(&mut self, value: u32, count: usize) {
        for i in (0..count).rev() {
            self.0.push((value >> i) & 1 == 1);
        }
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn bytes(&self) -> Vec<u8> {
        self.0
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |b, bit| (b << 1) | u8::from(*bit)))
            .collect()
    }
}

/// The 15 format bits of level M and a mask (BCH(15,5) and the 0x5412 mask).
fn format_bits(mask: u32) -> u32 {
    let data = (LEVEL_BITS << 3) | mask;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((data << 10) | rem) ^ 0x5412
}

fn alignment_positions(version: usize) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let size = version * 4 + 17;
    let step = if version == 32 {
        26
    } else {
        (version * 4 + count * 2 + 1) / (count * 2 - 2) * 2
    };
    let mut result: Vec<usize> = (0..count - 1).map(|i| size - 7 - i * step).collect();
    result.push(6);
    result.reverse();
    result
}

/// All data and error correction modules of a version, less the remainder bits.
fn raw_modules(version: usize) -> usize {
    let mut result = (16 * version + 128) * version + 64;
    if version >= 2 {
        let count = version / 7 + 2;
        result -= (25 * count - 10) * count - 55;
        if version >= 7 {
            result -= 36;
        }
    }
    result
}

fn data_codewords(version: usize) -> usize {
    raw_modules(version) / 8 - ECC_PER_BLOCK[version - 1] * BLOCKS[version - 1]
}

/// Splits the data in blocks, adds each block's error correction and interleaves them.
fn interleave(version: usize, data: &[u8]) -> Vec<u8> {
    let blocks = BLOCKS[version - 1];
    let ecc = ECC_PER_BLOCK[version - 1];
    let raw = raw_modules(version) / 8;
    let short_blocks = blocks - raw % blocks;
    let short_len = raw / blocks;
    let divisor = rs_divisor(ecc);
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut at = 0;
    for i in 0..blocks {
        let len = short_len - ecc + usize::from(i >= short_blocks);
        let mut block = data[at..at + len].to_vec();
        at += len;
        let rem = rs_remainder(&block, &divisor);
        if i < short_blocks {
            block.push(0);
        }
        block.extend(rem);
        parts.push(block);
    }
    let mut result = Vec::with_capacity(raw);
    for i in 0..parts[0].len() {
        for (j, p) in parts.iter().enumerate() {
            // The padding byte of a short block is not sent.
            if i != short_len - ecc || j >= short_blocks {
                result.push(p[i]);
            }
        }
    }
    result
}

fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u16 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= u16::from((y >> i) & 1) * u16::from(x);
    }
    z as u8
}

fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = gf_mul(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = gf_mul(root, 2);
    }
    result
}

fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for b in data {
        let factor = b ^ result.remove(0);
        result.push(0);
        for (r, d) in result.iter_mut().zip(divisor) {
            *r ^= gf_mul(*d, factor);
        }
    }
    result
}

/// `MultiQRCode.createId`: the CRC-32 of the text in base 36, its last four digits.
fn crc_id(text: &str) -> String {
    let mut crc = 0xFFFF_FFFFu32;
    for b in text.as_bytes() {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    let mut value = u64::from(!crc);
    let mut digits = Vec::new();
    loop {
        digits.push(std::char::from_digit((value % 36) as u32, 36).unwrap_or('0'));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    let text: String = digits.iter().rev().collect();
    text[text.len().saturating_sub(4)..].to_string()
}

/// `QRCodeCreator.createQRCode`: one code up to 700 characters, else chunks of 600 with the
/// `<qr_id/index/total>` prefix.
pub fn chunks(content: &str) -> Vec<String> {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= 700 {
        return vec![content.to_string()];
    }
    let id = crc_id(content);
    let parts: Vec<String> = chars.chunks(600).map(|c| c.iter().collect()).collect();
    let total = parts.len();
    parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| format!("<qr_{id}/{i}/{total}>{p}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reed_solomon_of_hello_world_1m() {
        // The data codewords of "HELLO WORLD", 1-M, and their error correction (thonky.com).
        let data = [
            32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17,
        ];
        let ecc = rs_remainder(&data, &rs_divisor(10));
        assert_eq!(ecc, [196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
    }

    #[test]
    fn format_and_version_bits() {
        // Level M, mask 0..: the table of ISO/IEC 18004 Annex C.
        assert_eq!(format_bits(0), 0b101010000010010);
        assert_eq!(format_bits(5), 0b100000011001110);
        assert_eq!(alignment_positions(7), [6, 22, 38]);
        assert_eq!(alignment_positions(32), [6, 34, 60, 86, 112, 138]);
        assert_eq!(data_codewords(1), 16);
        assert_eq!(data_codewords(40), 2334);
    }

    #[test]
    fn sizes_and_chunks() {
        assert_eq!(QrCode::encode("hello").expect("qr").size, 21);
        let long = "x".repeat(1000);
        assert!(QrCode::encode(&long).expect("qr").size > 21);
        assert!(QrCode::encode(&"x".repeat(3000)).is_none());
        let parts = chunks(&"a".repeat(1300));
        assert_eq!(parts.len(), 3);
        assert!(parts[0].starts_with("<qr_"));
        assert!(parts[2].ends_with(&"a".repeat(100)));
        assert_eq!(chunks("short"), ["short"]);
        // java.util.zip.CRC32 of "123456789" is cbf43926, 1kl8mjq in base 36.
        assert_eq!(crc_id("123456789"), "8mjq");
    }
}
