//! Hierarchical keys and the counter-based random function behind everything else.

/// Identifies one source of randomness, such as "the region column of customer".
///
/// Keys are derived from *names*, never from declaration order, so adding a table or
/// column does not change the data of any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(u64);

impl Key {
    /// The root key for a user supplied seed.
    pub fn root(seed: u64) -> Self {
        Key(philox([seed, 0], 0x6d75_6c74_6974_7564)[0]) // "multitud"
    }

    /// Derives the key for a named child.
    ///
    /// The hierarchy matters: `child("a").child("bc")` differs from `child("ab").child("c")`.
    pub fn child(self, name: &str) -> Self {
        // Chain the name through the block function in 8-byte words. Starting from the
        // length keeps names that differ only in trailing zero bytes apart.
        let mut state = philox([name.len() as u64, 1], self.0);
        for chunk in name.as_bytes().chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            state = philox([state[0] ^ u64::from_le_bytes(word), state[1]], self.0);
        }
        Key(state[0])
    }

    /// The random stream belonging to one position, typically a row number.
    ///
    /// Streams of different positions never overlap, however much is drawn from them.
    #[inline]
    pub fn stream(self, position: u64) -> Stream {
        Stream {
            key: self.0,
            position,
            block: 0,
            spare: None,
        }
    }

    /// The raw 64-bit value of this key.
    pub fn to_bits(self) -> u64 {
        self.0
    }
}

/// An unbounded sequence of random values for one key and position.
#[derive(Debug, Clone)]
pub struct Stream {
    key: u64,
    position: u64,
    block: u64,
    spare: Option<u64>,
}

impl Stream {
    /// Next 64 uniformly random bits.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        if let Some(value) = self.spare.take() {
            return value;
        }
        let [first, second] = philox([self.block, self.position], self.key);
        self.block += 1;
        self.spare = Some(second);
        first
    }

    /// Uniform integer in `0..bound`.
    ///
    /// Uses one draw; the deviation from uniformity is at most `bound / 2^64`.
    ///
    /// # Panics
    /// If `bound` is zero.
    #[inline]
    pub fn below(&mut self, bound: u64) -> u64 {
        assert!(bound > 0, "empty range");
        mul_high(self.next_u64(), bound)
    }

    /// Uniform float strictly between 0 and 1.
    #[inline]
    pub fn unit(&mut self) -> f64 {
        // 52 bits plus a half: both the sum and the product are exact.
        const SCALE: f64 = 1.0 / (1u64 << 52) as f64;
        ((self.next_u64() >> 12) as f64 + 0.5) * SCALE
    }
}

#[inline]
pub(crate) fn mul_high(a: u64, b: u64) -> u64 {
    ((u128::from(a) * u128::from(b)) >> 64) as u64
}

/// Philox2x64-10 (Salmon et al., SC'11): a bijection on 128-bit counters for each key.
#[inline]
fn philox(mut counter: [u64; 2], mut key: u64) -> [u64; 2] {
    for _ in 0..10 {
        let product = u128::from(counter[0]) * 0xD2B7_4407_B1CE_6E93;
        counter = [(product >> 64) as u64 ^ key ^ counter[1], product as u64];
        key = key.wrapping_add(0x9E37_79B9_7F4A_7C15);
    }
    counter
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn philox_matches_the_random123_reference_vectors() {
        assert_eq!(philox([0, 0], 0), [0xca00a0459843d731, 0x66c24222c9a845b5]);
        assert_eq!(
            philox([u64::MAX; 2], u64::MAX),
            [0x65b021d60cd8310f, 0x4d02f3222f86df20]
        );
        assert_eq!(
            philox([0x243f6a8885a308d3, 0x13198a2e03707344], 0xa4093822299f31d0),
            [0x0a5e742c2997341c, 0xb0f883d38000de5d]
        );
    }

    #[test]
    fn similar_names_get_different_keys() {
        let root = Key::root(1);
        let mut names: Vec<String> = (0..10_000).map(|i| format!("column_{i}")).collect();
        names.extend(["", "\0", "\0\0", "a", "a\0", "abcdefgh", "abcdefgh\0"].map(String::from));
        let keys: HashSet<_> = names.iter().map(|n| root.child(n)).collect();
        assert_eq!(keys.len(), names.len());
        assert_ne!(root.child("a").child("bc"), root.child("ab").child("c"));
        assert_ne!(root.child(""), root);
        assert_ne!(Key::root(0), Key::root(1));
    }

    #[test]
    fn unit_is_strictly_inside_the_interval() {
        // Extremes of the conversion, independent of what the generator happens to draw.
        for bits in [0, u64::MAX] {
            let mut stream = Stream {
                key: 0,
                position: 0,
                block: 0,
                spare: Some(bits),
            };
            let value = stream.unit();
            assert!(value > 0.0 && value < 1.0, "{value}");
        }
    }

    #[test]
    fn below_is_uniform_across_rows() {
        // Chi-squared with 9 degrees of freedom; 33.7 is the 0.0001 quantile.
        let key = Key::root(7).child("x");
        let mut counts = [0f64; 10];
        for row in 0..100_000 {
            counts[key.stream(row).below(10) as usize] += 1.0;
        }
        let chi2: f64 = counts.iter().map(|c| (c - 1e4) * (c - 1e4) / 1e4).sum();
        assert!(chi2 < 33.7, "{chi2}");
    }
}
