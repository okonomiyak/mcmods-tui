//! jar のハッシュ計算。
//!
//! - Modrinth: ファイル全体の SHA1
//! - CurseForge: 空白系バイト (0x09, 0x0A, 0x0D, 0x20) を取り除いたバイト列の
//!   MurmurHash2 (32bit, seed = 1)

use sha1::{Digest, Sha1};

/// ファイル内容の SHA1 を小文字 16 進文字列で返す。
pub fn sha1_hex(data: &[u8]) -> String {
    hex::encode(Sha1::digest(data))
}

/// CurseForge のフィンガープリントを計算する。
pub fn curseforge_fingerprint(data: &[u8]) -> u32 {
    let normalized: Vec<u8> = data
        .iter()
        .copied()
        .filter(|b| !matches!(b, 0x09 | 0x0A | 0x0D | 0x20))
        .collect();
    murmur2(&normalized, 1)
}

/// MurmurHash2 (Austin Appleby のリファレンス実装と同じ、32bit 版)。
pub fn murmur2(data: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1_e995;
    const R: u32 = 24;

    let mut h = seed ^ (data.len() as u32);
    let mut chunks = data.chunks_exact(4);
    for chunk in &mut chunks {
        let mut k = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }

    let rest = chunks.remainder();
    if rest.len() >= 3 {
        h ^= u32::from(rest[2]) << 16;
    }
    if rest.len() >= 2 {
        h ^= u32::from(rest[1]) << 8;
    }
    if !rest.is_empty() {
        h ^= u32::from(rest[0]);
        h = h.wrapping_mul(M);
    }

    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    // 期待値は Austin Appleby のリファレンス実装 (C) を cc でビルドして取得した。
    #[test]
    fn murmur2_matches_reference_seed1() {
        let cases: [(&str, u32); 8] = [
            ("", 1540447798),
            ("a", 626045324),
            ("ab", 1692487918),
            ("abc", 1621425345),
            ("abcd", 3376380438),
            ("abcde", 3469237630),
            ("hello world", 2213174766),
            ("The quick brown fox jumps over the lazy dog", 504383975),
        ];
        for (s, want) in cases {
            assert_eq!(murmur2(s.as_bytes(), 1), want, "input {s:?}");
        }
    }

    #[test]
    fn murmur2_matches_reference_seed0() {
        assert_eq!(murmur2(b"a", 0), 2456313694);
        assert_eq!(murmur2(b"abc", 0), 324500635);
        assert_eq!(murmur2(b"hello world", 0), 1151865881);
    }

    #[test]
    fn murmur2_all_byte_values() {
        let b: Vec<u8> = (0..=255u8).collect();
        assert_eq!(murmur2(&b, 1), 253525554);
    }

    #[test]
    fn fingerprint_strips_whitespace() {
        assert_eq!(curseforge_fingerprint(b"hello world\n foo\t\r"), 1776490315);
        assert_eq!(curseforge_fingerprint(b"helloworldfoo"), 1776490315);
    }

    #[test]
    fn sha1_known_vector() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }
}
