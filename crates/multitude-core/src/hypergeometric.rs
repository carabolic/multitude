//! Hypergeometric sampling: how many of `draws` items taken without replacement from
//! `good + bad` items are good?

use crate::key::Stream;
use crate::math::{exp, ln, ln_factorial_ratio};

/// Below this standard deviation, walking outwards from the mode beats rejection.
const INVERSION_LIMIT: f64 = 12.0;

pub(crate) fn sample(good: u64, bad: u64, draws: u64, stream: &mut Stream) -> u64 {
    let total = good + bad;
    debug_assert!(draws <= total);
    let min = draws.saturating_sub(bad);
    let max = good.min(draws);
    if min == max {
        return min;
    }
    // Symmetries reduce the problem to the smaller colour and the smaller sample.
    let rare = good.min(bad);
    let sampled = draws.min(total - draws);
    let hits = sample_reduced(rare, total - rare, sampled, stream);
    let good_in_sample = if good <= bad { hits } else { sampled - hits };
    if draws == sampled {
        good_in_sample
    } else {
        good - good_in_sample
    }
}

/// Requires `rare <= common` and `draws <= (rare + common) / 2`, both non-zero.
fn sample_reduced(rare: u64, common: u64, draws: u64, stream: &mut Stream) -> u64 {
    let total = rare + common;
    let (n, t) = (draws as f64, total as f64);
    let p = rare as f64 / t;
    let mean = n * p;
    let variance = mean * (common as f64 / t) * ((total - draws) as f64 / (total - 1) as f64);
    let mode = ((u128::from(draws) + 1) * (u128::from(rare) + 1) / (u128::from(total) + 2)) as u64;
    // Here draws <= common, so the support is 0..=max.
    let max = rare.min(draws);

    if variance < INVERSION_LIMIT * INVERSION_LIMIT {
        inversion(rare, common, draws, mode, max, stream)
    } else {
        rejection(rare, common, draws, mode, max, mean, variance, stream)
    }
}

/// Exact inversion, visiting values in order of distance from the mode.
fn inversion(rare: u64, common: u64, draws: u64, mode: u64, max: u64, stream: &mut Stream) -> u64 {
    // P(mode) = C(rare, mode) C(common, draws - mode) / C(rare + common, draws)
    let total = rare + common;
    let ln_p = ln_factorial_ratio(rare, rare - mode) - ln_factorial_ratio(mode, 0)
        + ln_factorial_ratio(common, common - (draws - mode))
        + ln_factorial_ratio(draws, draws - mode)
        - ln_factorial_ratio(total, total - draws);
    let p_mode = exp(ln_p);
    let ratio_up = |k: u64| {
        // P(k + 1) / P(k)
        ((rare - k) as f64 * (draws - k) as f64)
            / ((k + 1) as f64 * (common + k + 1 - draws) as f64)
    };
    let mut remaining = stream.unit() - p_mode;
    let (mut low, mut high) = (mode, mode);
    let (mut p_low, mut p_high) = (p_mode, p_mode);
    while remaining > 0.0 {
        if high < max {
            p_high *= ratio_up(high);
            high += 1;
            remaining -= p_high;
            if remaining <= 0.0 {
                return high;
            }
        }
        if low > 0 {
            low -= 1;
            p_low /= ratio_up(low);
            remaining -= p_low;
            if remaining <= 0.0 {
                return low;
            }
        }
        // Rounding can leave a sliver of probability unassigned.
        if (high == max || p_high < 1e-20) && (low == 0 || p_low < 1e-20) {
            break;
        }
    }
    mode
}

/// Ratio-of-uniforms rejection (Stadlober's HRUA), constant expected time.
#[allow(clippy::too_many_arguments)]
fn rejection(
    rare: u64,
    common: u64,
    draws: u64,
    mode: u64,
    max: u64,
    mean: f64,
    variance: f64,
    stream: &mut Stream,
) -> u64 {
    const D1: f64 = 1.715_527_769_921_413_5; // 2 sqrt(2 / e)
    const D2: f64 = 0.898_916_162_058_898_8; // 3 - 2 sqrt(3 / e)
    let centre = mean + 0.5;
    let deviation = (variance + 0.5).sqrt();
    let width = D1 * deviation + D2;
    let bound = (max as f64 + 1.0).min((centre + 16.0 * deviation).floor());
    loop {
        let u = stream.unit();
        let v = stream.unit();
        let x = centre + width * (v - 0.5) / u;
        if x < 0.0 || x >= bound {
            continue;
        }
        let k = x as u64;
        // ln(P(k) / P(mode))
        let ln_p = ln_factorial_ratio(mode, k)
            + ln_factorial_ratio(rare - mode, rare - k)
            + ln_factorial_ratio(draws - mode, draws - k)
            + ln_factorial_ratio(common + mode - draws, common + k - draws);
        if u * (4.0 - u) - 3.0 <= ln_p {
            return k; // quick accept
        }
        if u * (u - ln_p) >= 1.0 {
            continue; // quick reject
        }
        if 2.0 * ln(u) <= ln_p {
            return k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Key;

    fn probabilities(good: u64, bad: u64, draws: u64) -> Vec<f64> {
        let total = good + bad;
        (0..=draws)
            .map(|k| {
                if k > good || draws - k > bad {
                    return 0.0;
                }
                exp(
                    ln_factorial_ratio(good, good - k) - ln_factorial_ratio(k, 0)
                        + ln_factorial_ratio(bad, bad - (draws - k))
                        + ln_factorial_ratio(draws, draws - k)
                        - ln_factorial_ratio(total, total - draws),
                )
            })
            .collect()
    }

    /// Chi-squared test against the exact distribution.
    #[test]
    fn follows_the_exact_distribution() {
        const SAMPLES: u64 = 200_000;
        // Small, skewed, mirrored in each symmetry, and large enough for rejection.
        let cases = [
            (5, 7, 4),
            (7, 5, 9),
            (3, 1000, 500),
            (1000, 3, 700),
            (400, 600, 300),
            (5_000, 5_000, 5_000),
            (30_000, 10_000, 5_000),
            (1_000_000, 2_000_000, 2_500_000),
        ];
        for (case, (good, bad, draws)) in cases.into_iter().enumerate() {
            let key = Key::root(3)
                .child("hypergeometric")
                .child(&case.to_string());
            let expected = probabilities(good, bad, draws);
            assert!((expected.iter().sum::<f64>() - 1.0).abs() < 1e-8);
            let mut counts = vec![0u64; expected.len()];
            for i in 0..SAMPLES {
                counts[sample(good, bad, draws, &mut key.stream(i)) as usize] += 1;
            }
            // Merge neighbouring outcomes until each group expects at least 20 samples.
            let (mut chi2, mut groups) = (0.0, 0.0);
            let (mut e, mut o) = (0.0, 0.0);
            for (p, &count) in expected.iter().zip(&counts) {
                e += p * SAMPLES as f64;
                o += count as f64;
                if e >= 20.0 {
                    chi2 += (o - e) * (o - e) / e;
                    groups += 1.0;
                    (e, o) = (0.0, 0.0);
                }
            }
            let freedom: f64 = groups - 1.0;
            let limit = freedom + 4.5 * (2.0 * freedom).sqrt() + 8.0;
            assert!(
                groups >= 2.0 && chi2 < limit,
                "{good}/{bad}/{draws}: {chi2} > {limit}"
            );
        }
    }

    #[test]
    fn has_the_right_moments_at_extreme_sizes() {
        let (good, bad, draws) = (1u64 << 46, 3u64 << 46, 1u64 << 47);
        let key = Key::root(9);
        let n = 20_000;
        let (t, p) = ((good + bad) as f64, 0.25);
        let mean = draws as f64 * p;
        let variance = mean * (1.0 - p) * (t - draws as f64) / (t - 1.0);
        let (mut sum, mut squares) = (0.0, 0.0);
        for i in 0..n {
            let z = (sample(good, bad, draws, &mut key.stream(i)) as f64 - mean) / variance.sqrt();
            sum += z;
            squares += z * z;
        }
        assert!((sum / n as f64).abs() < 4.0 / (n as f64).sqrt());
        assert!((squares / n as f64 - 1.0).abs() < 4.0 * (2.0 / n as f64).sqrt());
    }

    #[test]
    fn degenerate_cases() {
        let mut s = Key::root(0).stream(0);
        assert_eq!(sample(0, 10, 5, &mut s), 0);
        assert_eq!(sample(10, 0, 5, &mut s), 5);
        assert_eq!(sample(10, 10, 0, &mut s), 0);
        assert_eq!(sample(10, 10, 20, &mut s), 10);
    }
}
