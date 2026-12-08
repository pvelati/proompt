//! Stable content hashes for reports, history, caches, and benchmark baselines.
//!
//! FNV-1a (64-bit) is used because, unlike `std::hash::DefaultHasher`, its output is fixed across
//! Rust versions and platforms. It is not collision-resistant against adversaries: hashes identify
//! content for reproducibility; they are never used for security decisions.

const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a 64-bit hash of `bytes`.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(OFFSET, |h, b| (h ^ u64::from(*b)).wrapping_mul(PRIME))
}

/// Hash rendered as `fnv1a64:` followed by 16 lowercase hex digits.
pub fn content_hash(text: &str) -> String {
    format!("fnv1a64:{:016x}", fnv1a64(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_reference_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(content_hash("a"), "fnv1a64:af63dc4c8601ec8c");
    }
}
