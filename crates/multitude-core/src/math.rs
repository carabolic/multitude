//! Elementary functions that return the same bits on every platform.
//!
//! The standard library versions have platform dependent precision. These use only
//! operations that IEEE 754 defines exactly, and are accurate to a few units in the last place.

use std::f64::consts::{LN_2, SQRT_2};

// ln 2 split so that `k * LN2_HI` is exact for every exponent k.
const LN2_HI: f64 = 6.931_471_803_691_238e-1;
const LN2_LO: f64 = 1.908_214_929_270_587_7e-10;

/// Coefficients 2/3, 2/5, ... of 2 atanh(s) / s - 2 in powers of s^2.
const ATANH: [f64; 11] = [
    2.0 / 3.0,
    2.0 / 5.0,
    2.0 / 7.0,
    2.0 / 9.0,
    2.0 / 11.0,
    2.0 / 13.0,
    2.0 / 15.0,
    2.0 / 17.0,
    2.0 / 19.0,
    2.0 / 21.0,
    2.0 / 23.0,
];

/// Natural logarithm of a positive, finite, normal number.
///
/// Returns NaN for negative numbers and NaN input, and negative infinity for zero.
pub fn ln(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x == f64::INFINITY {
        return x;
    }
    if x < f64::MIN_POSITIVE {
        // Subnormal: scale by 2^54 first.
        return ln(x * 18_014_398_509_481_984.0) - 54.0 * LN_2;
    }
    // x = m * 2^k with m in [sqrt(1/2), sqrt(2))
    let bits = x.to_bits();
    let mut k = (bits >> 52) as i64 - 1023;
    let mut m = f64::from_bits((bits & ((1 << 52) - 1)) | (1023 << 52));
    if m >= SQRT_2 {
        m *= 0.5;
        k += 1;
    }
    let k = k as f64;
    k * LN2_HI + (ln_1p_small(m - 1.0) + k * LN2_LO)
}

/// `ln(1 + x)`, accurate for small `x`, for `x > -1`.
pub fn ln_1p(x: f64) -> f64 {
    if (-0.29..=0.41).contains(&x) {
        ln_1p_small(x)
    } else {
        ln(1.0 + x)
    }
}

/// `ln(1 + f)` for 1 + f roughly in [sqrt(1/2), sqrt(2)].
fn ln_1p_small(f: f64) -> f64 {
    // With s = f / (2 + f): ln(1 + f) = 2 atanh(s) = 2s + s * R(s^2), |s| < 0.172.
    // Rearranged as f - (f^2/2 - s (f^2/2 + R)) so the leading term is exact.
    let s = f / (2.0 + f);
    let z = s * s;
    let r = ATANH.iter().rev().fold(0.0, |r, c| z * (c + r));
    let half = 0.5 * f * f;
    f - (half - s * (half + r))
}

/// `e^x`.
pub fn exp(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x > 709.782_712_893_384 {
        return f64::INFINITY;
    }
    if x < -745.133_219_101_941_1 {
        return 0.0;
    }
    // x = k ln2 + r with |r| <= ln2 / 2
    let k = (x / LN_2 + 0.5).floor();
    let r = (x - k * LN2_HI) - k * LN2_LO;
    let mut sum = 1.0;
    let mut n = 14.0;
    while n >= 1.0 {
        sum = 1.0 + r * sum / n;
        n -= 1.0;
    }
    // Scale in two steps so that neither factor overflows or becomes subnormal early.
    let k = k as i64;
    let first = k / 2;
    sum * power_of_two(first) * power_of_two(k - first)
}

fn power_of_two(k: i64) -> f64 {
    f64::from_bits(((1023 + k) as u64) << 52)
}

/// `ln(a!) - ln(b!)`.
///
/// Subtracting two separately computed logarithms loses all precision for large arguments;
/// this stays accurate when `a` and `b` are close.
pub(crate) fn ln_factorial_ratio(a: u64, b: u64) -> f64 {
    if a < b {
        return -ln_factorial_ratio(b, a);
    }
    if a - b <= 8 {
        // At most eight factors below 2^64: the product cannot overflow.
        return ln((b + 1..=a).map(|i| i as f64).product());
    }
    if b < 16 {
        return ln_factorial_ratio(a, 16) + ln((b + 1..=16).map(|i| i as f64).product());
    }
    // Stirling: ln n! = (n + 1/2) ln n - n + ln(2 pi)/2 + tail(n)
    let (x, y, d) = (a as f64, b as f64, (a - b) as f64);
    (y + 0.5) * ln_1p(d / y) + d * ln(x) - d + (stirling_tail(x) - stirling_tail(y))
}

fn stirling_tail(n: f64) -> f64 {
    let z = 1.0 / (n * n);
    (1.0 / 12.0 - z * (1.0 / 360.0 - z * (1.0 / 1260.0 - z * (1.0 / 1680.0 - z / 1188.0)))) / n
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)] // std serves as the reference here
mod tests {
    use super::*;
    use crate::Key;

    fn assert_close(actual: f64, expected: f64, relative: f64, what: f64) {
        let error = (actual - expected).abs();
        assert!(
            error <= relative * expected.abs(),
            "at {what:e}: {actual:e} vs {expected:e}"
        );
    }

    #[test]
    fn agrees_with_std_to_a_few_ulps() {
        let mut stream = Key::root(1).stream(0);
        for _ in 0..200_000 {
            let positive = f64::from_bits(stream.below(0x7ff0_0000_0000_0000 - 1) + 1);
            assert_close(ln(positive), positive.ln(), 1e-15, positive);
            let near_one = 0.5 + stream.unit();
            assert_close(ln(near_one), near_one.ln(), 1e-15, near_one);
            let small = (stream.unit() - 0.5) * 1e-3;
            assert_close(ln_1p(small), small.ln_1p(), 1e-15, small);
            let wide = stream.unit() * 5.0 - 0.99;
            assert_close(ln_1p(wide), wide.ln_1p(), 1e-13, wide);
            let exponent = stream.unit() * 1400.0 - 700.0;
            assert_close(exp(exponent), exponent.exp(), 2e-15, exponent);
        }
    }

    #[test]
    fn edge_cases() {
        assert_eq!(ln(1.0), 0.0);
        assert_eq!(ln(0.0), f64::NEG_INFINITY);
        assert!(ln(-1.0).is_nan() && ln(f64::NAN).is_nan() && exp(f64::NAN).is_nan());
        assert_eq!(exp(0.0), 1.0);
        assert_eq!((exp(1000.0), exp(-1000.0)), (f64::INFINITY, 0.0));
        assert!(exp(709.7).is_finite() && exp(-744.0) > 0.0);
    }

    #[test]
    fn factorial_ratio_matches_direct_summation() {
        for (a, b) in [
            (0, 0),
            (1, 0),
            (20, 0),
            (17, 16),
            (300, 5),
            (5000, 16),
            (5000, 4000),
        ] {
            let direct: f64 = (b + 1..=a).map(|i| (i as f64).ln()).sum();
            assert!(
                (ln_factorial_ratio(a, b) - direct).abs() <= 1e-13 * direct.max(1.0),
                "{a} {b}"
            );
            assert_eq!(ln_factorial_ratio(b, a), -ln_factorial_ratio(a, b));
        }
    }

    #[test]
    fn factorial_ratio_stays_accurate_for_huge_arguments() {
        let b = 1u64 << 47;
        let direct: f64 = (b + 1..=b + 100_000).map(|i| (i as f64).ln()).sum();
        assert_close(ln_factorial_ratio(b + 100_000, b), direct, 1e-12, 0.0);
    }
}
