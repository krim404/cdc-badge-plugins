//! \file
//! \brief FNV-1a 64-bit hash.

pub const FNV_SEED: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// \brief Continue an FNV-1a 64-bit hash over `bytes`, starting from `seed`.
pub fn fnv1a64(seed: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(seed, |h, &b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert_eq!(fnv1a64(FNV_SEED, b""), FNV_SEED);
        assert_eq!(fnv1a64(FNV_SEED, b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(FNV_SEED, b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn chaining_equals_concat() {
        let h = fnv1a64(fnv1a64(FNV_SEED, b"foo"), b"bar");
        assert_eq!(h, fnv1a64(FNV_SEED, b"foobar"));
    }
}
