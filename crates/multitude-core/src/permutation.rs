use crate::key::mul_high;
use crate::{Error, Key, MAX_ROWS};

const ROUNDS: usize = 8;
/// Up to this size the permutation is a stored, perfectly uniform shuffle.
const TABLE_LIMIT: u64 = 1024;

/// A random-looking bijection on `0..len`, with constant-time access in both directions.
///
/// Use it to shuffle rows or to generate unique keys in random order without storing them.
///
/// It is a statistical shuffle, not encryption: do not rely on it to hide the input.
#[derive(Debug, Clone)]
pub struct Permutation {
    len: u64,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Table {
        forward: Box<[u16]>,
        backward: Box<[u16]>,
    },
    /// Feistel network on the grid `left * right >= len`. Values that fall outside `0..len`
    /// are sent through again ("cycle walking"); the grid is so tight that this is rare.
    Feistel {
        left: u64,
        right: u64,
        keys: [u64; ROUNDS],
    },
}

impl Permutation {
    /// A permutation of `0..len`.
    pub fn new(key: Key, len: u64) -> Result<Self, Error> {
        if len > MAX_ROWS {
            return Err(Error::TooManyRows);
        }
        let mut stream = key.stream(len);
        let kind = if len <= TABLE_LIMIT {
            let mut forward: Box<[u16]> = (0..len as u16).collect();
            for i in (1..forward.len()).rev() {
                forward.swap(i, stream.below(i as u64 + 1) as usize);
            }
            let mut backward = vec![0; forward.len()].into_boxed_slice();
            for (from, &to) in forward.iter().enumerate() {
                backward[usize::from(to)] = from as u16;
            }
            Kind::Table { forward, backward }
        } else {
            let mut left = len.isqrt();
            if left * left < len {
                left += 1;
            }
            Kind::Feistel {
                left,
                right: len.div_ceil(left),
                keys: std::array::from_fn(|_| stream.next_u64()),
            }
        };
        Ok(Permutation { len, kind })
    }

    /// Number of elements.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether there are no elements.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Where `index` is sent.
    ///
    /// # Panics
    /// If `index` is not below [`len`](Self::len).
    #[inline]
    pub fn apply(&self, index: u64) -> u64 {
        assert!(
            index < self.len,
            "index {index} out of range 0..{}",
            self.len
        );
        match &self.kind {
            Kind::Table { forward, .. } => u64::from(forward[index as usize]),
            Kind::Feistel { left, right, keys } => {
                let mut value = index;
                loop {
                    let (mut l, mut r) = (value / right, value % right);
                    for pair in keys.chunks_exact(2) {
                        l = add_mod(l, round(r, pair[0], *left), *left);
                        r = add_mod(r, round(l, pair[1], *right), *right);
                    }
                    value = l * right + r;
                    if value < self.len {
                        return value;
                    }
                }
            }
        }
    }

    /// The index that [`apply`](Self::apply) sends to `value`.
    ///
    /// # Panics
    /// If `value` is not below [`len`](Self::len).
    #[inline]
    pub fn invert(&self, value: u64) -> u64 {
        assert!(
            value < self.len,
            "value {value} out of range 0..{}",
            self.len
        );
        match &self.kind {
            Kind::Table { backward, .. } => u64::from(backward[value as usize]),
            Kind::Feistel { left, right, keys } => {
                let mut index = value;
                loop {
                    let (mut l, mut r) = (index / right, index % right);
                    for pair in keys.chunks_exact(2).rev() {
                        r = sub_mod(r, round(l, pair[1], *right), *right);
                        l = sub_mod(l, round(r, pair[0], *left), *left);
                    }
                    index = l * right + r;
                    if index < self.len {
                        return index;
                    }
                }
            }
        }
    }
}

/// Keyed hash of `value` into `0..bound`.
#[inline]
fn round(value: u64, key: u64, bound: u64) -> u64 {
    // Two multiply-xorshift steps with the constants of SplitMix64's finaliser.
    let mut x = value ^ key;
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mul_high(x ^ (x >> 31), bound)
}

#[inline]
fn add_mod(a: u64, b: u64, modulus: u64) -> u64 {
    let sum = a + b;
    if sum >= modulus { sum - modulus } else { sum }
}

#[inline]
fn sub_mod(a: u64, b: u64, modulus: u64) -> u64 {
    if a >= b { a - b } else { a + modulus - b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_a_bijection_with_correct_inverse() {
        for len in [
            0, 1, 2, 3, 1000, 1024, 1025, 1026, 4096, 5000, 65_537, 200_000,
        ] {
            let p = Permutation::new(Key::root(5), len).unwrap();
            let mut seen = vec![false; len as usize];
            for i in 0..len {
                let value = p.apply(i);
                assert!(
                    !std::mem::replace(&mut seen[value as usize], true),
                    "{len}: {value} twice"
                );
                assert_eq!(p.invert(value), i);
            }
        }
    }

    #[test]
    fn round_trips_at_the_size_limit() {
        let p = Permutation::new(Key::root(5), MAX_ROWS).unwrap();
        for i in (0..1000).chain(MAX_ROWS - 1000..MAX_ROWS) {
            assert_eq!(p.invert(p.apply(i)), i);
        }
        assert_eq!(
            Permutation::new(Key::root(5), MAX_ROWS + 1).unwrap_err(),
            Error::TooManyRows
        );
    }

    #[test]
    fn small_orders_are_equally_likely() {
        // Six orders of three elements, each expected 5000 times; sd is 65.
        let mut counts = std::collections::HashMap::new();
        for seed in 0..30_000 {
            let p = Permutation::new(Key::root(seed), 3).unwrap();
            *counts
                .entry([p.apply(0), p.apply(1), p.apply(2)])
                .or_insert(0i32) += 1;
        }
        assert_eq!(counts.len(), 6);
        assert!(
            counts.values().all(|c| (c - 5000).abs() < 300),
            "{counts:?}"
        );
    }

    /// Consecutive inputs must land in independent regions of the output.
    #[test]
    fn neighbours_are_scattered() {
        const CELLS: u64 = 16;
        for len in [1025u64, 10_007, 1 << 20, 1_000_000_007] {
            let mut counts = [0f64; (CELLS * CELLS) as usize];
            let mut n = 0.0;
            for seed in 0..100 {
                let p = Permutation::new(Key::root(seed), len).unwrap();
                for i in 0..1000 {
                    let a = p.apply(i) * CELLS / len;
                    let b = p.apply(i + 1) * CELLS / len;
                    counts[(a * CELLS + b) as usize] += 1.0;
                    n += 1.0;
                }
            }
            let e = n / counts.len() as f64;
            let chi2: f64 = counts.iter().map(|c| (c - e) * (c - e) / e).sum();
            // 255 degrees of freedom, standard deviation 22.6.
            assert!(chi2 < 255.0 + 5.0 * 22.6, "{len}: {chi2}");
        }
    }
}
