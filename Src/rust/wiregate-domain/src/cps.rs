// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! AmneziaWG CPS (Custom Protocol Signature) scrambling.
//!
//! The algorithm intentionally mirrors the Python implementation, including
//! CPython's MT19937 seeding, so existing generated patterns and golden
//! vectors stay reproducible.

use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};

pub const CPS_MAX_PAYLOAD_BYTES: usize = 1200;

static HEX_BLOB_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(<b\s+0x)([0-9a-fA-F]+)(>)").expect("valid regex"));
static RANDOM_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<(r|rc|rd)\s+(\d+)>").expect("valid regex"));
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<(b\s+0x[0-9a-fA-F]+|c|t|r\s+\d+|rc\s+\d+|rd\s+\d+)>").expect("valid regex")
});
static T_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<t>").expect("valid regex"));
static C_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<c>").expect("valid regex"));

/// CPython-compatible `random.Random` subset used by the CPS scrambler.
pub struct PythonRandom {
    mt: [u32; 624],
    index: usize,
}

/// Minimal CPython set emulation, used because CPS byte mutations iterate a
/// Python `set` and the table order affects which random byte lands where.
struct PySetOrder {
    table: Vec<Option<u32>>,
    used: usize,
    fill: usize,
    mask: usize,
}

impl PySetOrder {
    fn new() -> Self {
        Self {
            table: vec![None; 8],
            used: 0,
            fill: 0,
            mask: 7,
        }
    }

    fn slot_for(table: &[Option<u32>], mask: usize, value: u32) -> usize {
        let mut slot = (value as usize) & mask;
        let mut perturb = value as usize;
        while let Some(existing) = table[slot] {
            if existing == value {
                return slot;
            }
            slot = (slot.wrapping_mul(5) + 1 + perturb) & mask;
            perturb >>= 5;
        }
        slot
    }

    fn insert(&mut self, value: u32) {
        let existing = Self::slot_for(&self.table, self.mask, value);
        if self.table[existing].is_some() {
            return;
        }
        if (self.fill + 1) * 3 >= (self.mask + 1) * 2 {
            let mut new_size = (self.used * 4).max(8);
            new_size = new_size.next_power_of_two();
            self.resize(new_size);
        }
        let slot = Self::slot_for(&self.table, self.mask, value);
        self.table[slot] = Some(value);
        self.fill += 1;
        self.used += 1;
    }

    fn resize(&mut self, new_size: usize) {
        let old = std::mem::replace(&mut self.table, vec![None; new_size]);
        self.mask = new_size - 1;
        self.used = 0;
        self.fill = 0;
        for value in old.into_iter().flatten() {
            let slot = Self::slot_for(&self.table, self.mask, value);
            self.table[slot] = Some(value);
            self.used += 1;
            self.fill += 1;
        }
    }

    fn values(&self) -> impl Iterator<Item = u32> + '_ {
        self.table.iter().filter_map(|value| *value)
    }
}

impl PythonRandom {
    pub fn from_seed_int(seed: u64) -> Self {
        let mut key = Vec::with_capacity(2);
        let mut n = seed;
        while n > 0 {
            key.push((n & 0xffff_ffff) as u32);
            n >>= 32;
        }
        if key.is_empty() {
            key.push(0);
        }
        let mut rng = Self {
            mt: [0; 624],
            index: 624,
        };
        rng.init_by_array(&key);
        rng
    }

    pub fn from_seed_str(seed: &str) -> Self {
        let digest = Sha256::digest(seed.as_bytes());
        let mut first = [0u8; 8];
        first.copy_from_slice(&digest[..8]);
        Self::from_seed_int(u64::from_be_bytes(first))
    }

    fn init_genrand(&mut self, seed: u32) {
        self.mt[0] = seed;
        for i in 1..624 {
            self.mt[i] = 1_812_433_253u32
                .wrapping_mul(self.mt[i - 1] ^ (self.mt[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        self.index = 624;
    }

    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19_650_218);
        let mut i = 1usize;
        let mut j = 0usize;
        let k = 624.max(key.len());
        for _ in 0..k {
            self.mt[i] = (self.mt[i]
                ^ ((self.mt[i - 1] ^ (self.mt[i - 1] >> 30)).wrapping_mul(1_664_525)))
            .wrapping_add(key[j])
            .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= 624 {
                self.mt[0] = self.mt[623];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..623 {
            self.mt[i] = (self.mt[i]
                ^ ((self.mt[i - 1] ^ (self.mt[i - 1] >> 30)).wrapping_mul(1_566_083_941)))
            .wrapping_sub(i as u32);
            i += 1;
            if i >= 624 {
                self.mt[0] = self.mt[623];
                i = 1;
            }
        }
        self.mt[0] = 0x8000_0000;
    }

    fn twist(&mut self) {
        for i in 0..624 {
            let y = (self.mt[i] & 0x8000_0000) | (self.mt[(i + 1) % 624] & 0x7fff_ffff);
            self.mt[i] =
                self.mt[(i + 397) % 624] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908_b0df } else { 0 };
        }
        self.index = 0;
    }

    pub fn next_u32(&mut self) -> u32 {
        if self.index >= 624 {
            self.twist();
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    pub fn random(&mut self) -> f64 {
        let a = (self.next_u32() >> 5) as f64;
        let b = (self.next_u32() >> 6) as f64;
        (a * 67_108_864.0 + b) * (1.0 / 9_007_199_254_740_992.0)
    }

    fn getrandbits_u32(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        self.next_u32() >> (32 - k)
    }

    pub fn randbelow(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        // Python's getrandbits(1) still draws a word even for n == 1.
        let k = 32 - n.leading_zeros();
        loop {
            let r = self.getrandbits_u32(k);
            if r < n {
                return r;
            }
        }
    }

    pub fn randint(&mut self, low: i32, high: i32) -> i32 {
        debug_assert!(low <= high);
        let width = (high - low + 1) as u32;
        low + self.randbelow(width) as i32
    }

    pub fn choice<'a, T>(&mut self, values: &'a [T]) -> &'a T {
        &values[self.randbelow(values.len() as u32) as usize]
    }
}

pub fn cps_payload_byte_size(pattern: &str) -> usize {
    if pattern.trim().is_empty() {
        return 0;
    }
    let mut total = 0usize;
    for capture in HEX_BLOB_RE.captures_iter(pattern) {
        total += capture[2].len() / 2;
    }
    for capture in RANDOM_TAG_RE.captures_iter(pattern) {
        total += capture[2].parse::<usize>().unwrap_or(0);
    }
    total += T_RE.find_iter(pattern).count() * 4;
    total += C_RE.find_iter(pattern).count() * 4;
    total
}

pub fn fit_cps_pattern(pattern: &str, max_bytes: usize) -> String {
    if pattern.trim().is_empty() || cps_payload_byte_size(pattern) <= max_bytes {
        return pattern.to_string();
    }

    let mut result = pattern.to_string();
    for _ in 0..256 {
        if cps_payload_byte_size(&result) <= max_bytes {
            break;
        }

        let blob = HEX_BLOB_RE
            .captures_iter(&result)
            .max_by_key(|capture| capture[2].len());
        if let Some(capture) = blob {
            let hex_range = capture.get(2).expect("hex group").range();
            let hex = capture.get(2).expect("hex group").as_str();
            let over = cps_payload_byte_size(&result).saturating_sub(max_bytes);
            let keep_bytes = ((hex.len() / 2).saturating_sub(over)).max(1);
            let cut = (keep_bytes * 2).min(hex.len());
            let new_hex = if cut < 2 {
                hex[..2.min(hex.len())].to_string()
            } else {
                hex[..cut].to_string()
            };
            result.replace_range(hex_range, &new_hex);
            continue;
        }

        let random = RANDOM_TAG_RE
            .captures_iter(&result)
            .max_by_key(|capture| capture[2].parse::<usize>().unwrap_or(0));
        if let Some(capture) = random {
            let length_range = capture.get(2).expect("length group").range();
            let length = capture[2].parse::<usize>().unwrap_or(0);
            let over = cps_payload_byte_size(&result).saturating_sub(max_bytes);
            let new_len = length.saturating_sub(over).max(1);
            result.replace_range(length_range, &new_len.to_string());
            continue;
        }
        break;
    }
    result
}

pub fn scramble_cps_pattern(pattern: &str, seed: &str) -> String {
    if pattern.trim().is_empty() {
        return pattern.to_string();
    }

    let mut rng = PythonRandom::from_seed_str(seed);
    let tags: Vec<&str> = TAG_RE
        .captures_iter(pattern)
        .map(|capture| capture.get(1).expect("tag").as_str())
        .collect();
    if tags.is_empty() {
        return fit_cps_pattern(pattern, CPS_MAX_PAYLOAD_BYTES);
    }

    let mut scrambled = String::new();
    for tag in tags {
        let tag = tag.trim();
        if let Some(hex_val) = tag
            .strip_prefix("b 0x")
            .or_else(|| tag.strip_prefix("b 0X"))
        {
            if hex_val.len() >= 2 {
                let mut hex_bytes: Vec<String> = hex_val
                    .as_bytes()
                    .chunks(2)
                    .map(|chunk| String::from_utf8_lossy(chunk).to_string())
                    .collect();
                let num_bytes_to_modify = (hex_bytes.len() / 10).clamp(1, 10);
                let mut positions = PySetOrder::new();
                while positions.used < num_bytes_to_modify && positions.used < hex_bytes.len() {
                    let pos = rng.randint(0, hex_bytes.len() as i32 - 1) as u32;
                    positions.insert(pos);
                }
                for pos in positions.values() {
                    hex_bytes[pos as usize] = format!("{:02x}", rng.randint(0, 255));
                }
                scrambled.push_str(&format!("<b 0x{}>", hex_bytes.concat()));
            } else {
                scrambled.push_str(&format!("<{tag}>"));
            }
        } else if tag == "c" || tag == "t" {
            scrambled.push_str(&format!("<{tag}>"));
        } else if tag.starts_with("r ") || tag.starts_with("rc ") || tag.starts_with("rd ") {
            let mut parts = tag.split_whitespace();
            let kind = parts.next().unwrap_or("r");
            if let Some(length) = parts.next().and_then(|value| value.parse::<i32>().ok()) {
                let variation = (length as f64 * 0.25) as i32;
                let new_length = (length + rng.randint(-variation, variation)).clamp(1, 1000);
                scrambled.push_str(&format!("<{kind} {new_length}>"));
            } else {
                scrambled.push_str(&format!("<{tag}>"));
            }
        } else {
            scrambled.push_str(&format!("<{tag}>"));
        }
    }

    if rng.random() < 0.3 {
        let extra = ["r", "rc", "rd"][rng.randbelow(3) as usize];
        let extra_length = rng.randint(8, 32);
        scrambled.push_str(&format!("<{extra} {extra_length}>"));
    }

    fit_cps_pattern(&scrambled, CPS_MAX_PAYLOAD_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_size_counts_tags() {
        assert_eq!(cps_payload_byte_size("<b 0x474554><c><r 16>"), 23);
        assert_eq!(cps_payload_byte_size("<t><rd 8>"), 12);
    }

    #[test]
    fn python_rng_sequence() {
        let mut rng = PythonRandom::from_seed_str("iface_I1");
        let values: Vec<i32> = (0..8).map(|_| rng.randint(0, 255)).collect();
        assert_eq!(values, [119, 58, 49, 230, 63, 219, 55, 171]);
        let mut rng = PythonRandom::from_seed_str("iface_I1");
        let values: Vec<f64> = (0..4).map(|_| rng.random()).collect();
        assert!((values[0] - 0.995337059441).abs() < 1e-9);
        assert!((values[1] - 0.233274457881).abs() < 1e-9);
    }

    #[test]
    fn golden_vectors() {
        let cases = [
            (
                "<b 0x474554><c><r 16>",
                "iface_I1",
                "<b 0x474577><c><r 13><rd 22>",
            ),
            (
                "<b 0x0102030405060708><t><rc 24>",
                "peer_I2",
                "<b 0x0102032505060708><t><rc 21>",
            ),
            ("<b 0xdeadbeef><rd 12>", "iface_I3", "<b 0x4dadbeef><rd 11>"),
            ("<b 0x00><c><r 1>", "iface_I4", "<b 0x5f><c><r 1>"),
        ];
        for (pattern, seed, expected) in cases {
            assert_eq!(scramble_cps_pattern(pattern, seed), expected);
        }
    }

    #[test]
    fn fits_oversized_payload() {
        let pattern = format!("<b 0x{}><r 100>", "ab".repeat(1000));
        let fitted = fit_cps_pattern(&pattern, CPS_MAX_PAYLOAD_BYTES);
        assert!(cps_payload_byte_size(&fitted) <= CPS_MAX_PAYLOAD_BYTES);
    }
}
