//! Paired percentile bootstrap and McNemar's exact test.

use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

/// Resamples used for every reported interval.
pub const RESAMPLES: usize = 10_000;
/// Seed for every bootstrap, so runs are reproducible.
pub const SEED: u64 = 42;
/// Two-sided coverage of every interval.
const CONFIDENCE: f64 = 0.95;

/// A point estimate with a 95% percentile interval.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interval {
    pub estimate: f64,
    pub low: f64,
    pub high: f64,
}

/// Mean of `deltas` with a bootstrap interval. Empty input gives NaN.
pub fn bootstrap_mean(deltas: &[f64], resamples: usize, seed: u64) -> Interval {
    let mean = |idx: &mut dyn Iterator<Item = usize>| {
        let (sum, n) = idx.fold((0.0, 0usize), |(s, n), i| (s + deltas[i], n + 1));
        Some(sum / n as f64)
    };
    bootstrap(deltas.len(), resamples, seed, mean).unwrap_or(Interval {
        estimate: f64::NAN,
        low: f64::NAN,
        high: f64::NAN,
    })
}

/// `Σ deltas / Σ weights` with a bootstrap interval; each resample is
/// normalized by its own weight sum. `None` when the input is empty.
pub fn bootstrap_weighted_mean(
    deltas: &[f64],
    weights: &[f64],
    resamples: usize,
    seed: u64,
) -> Option<Interval> {
    assert_eq!(deltas.len(), weights.len());
    let stat = |idx: &mut dyn Iterator<Item = usize>| {
        let (d, w) = idx.fold((0.0, 0.0), |(d, w), i| (d + deltas[i], w + weights[i]));
        (w > 0.0).then(|| d / w)
    };
    bootstrap(deltas.len(), resamples, seed, stat)
}

/// Relative change of means, `mean(cand) / mean(base) - 1`, with pairs
/// resampled together. `None` when the input is empty or `mean(base)` is 0;
/// resamples whose base mean is 0 are skipped.
pub fn bootstrap_ratio(
    base: &[f64],
    cand: &[f64],
    resamples: usize,
    seed: u64,
) -> Option<Interval> {
    assert_eq!(base.len(), cand.len());
    let stat = |idx: &mut dyn Iterator<Item = usize>| {
        let (b, c) = idx.fold((0.0, 0.0), |(b, c), i| (b + base[i], c + cand[i]));
        (b != 0.0).then(|| c / b - 1.0)
    };
    bootstrap(base.len(), resamples, seed, stat)
}

/// Runs `stat` on the full sample and on `resamples` index resamples.
/// `None` when `n` is 0 or `stat` is undefined on the full sample.
fn bootstrap(
    n: usize,
    resamples: usize,
    seed: u64,
    stat: impl Fn(&mut dyn Iterator<Item = usize>) -> Option<f64>,
) -> Option<Interval> {
    if n == 0 {
        return None;
    }
    let estimate = stat(&mut (0..n))?;
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let mut values: Vec<f64> = Vec::with_capacity(resamples);
    for _ in 0..resamples {
        let mut idx = (0..n).map(|_| rng.random_range(0..n));
        if let Some(v) = stat(&mut idx).filter(|v| v.is_finite()) {
            values.push(v);
        }
    }
    if values.is_empty() {
        return Some(Interval {
            estimate,
            low: estimate,
            high: estimate,
        });
    }
    values.sort_by(f64::total_cmp);
    let tail = (1.0 - CONFIDENCE) / 2.0;
    Some(Interval {
        estimate,
        low: percentile(&values, tail),
        high: percentile(&values, 1.0 - tail),
    })
}

/// Nearest-rank percentile of sorted, non-empty `values`.
fn percentile(values: &[f64], p: f64) -> f64 {
    let rank = (p * (values.len() - 1) as f64).round() as usize;
    values[rank.min(values.len() - 1)]
}

/// Two-sided exact McNemar p-value for discordant counts `b01` and `b10`.
pub fn mcnemar_exact(b01: u64, b10: u64) -> f64 {
    let n = b01 + b10;
    if n == 0 {
        return 1.0;
    }
    let k = b01.min(b10);
    // Binomial(n, 0.5) lower tail up to k, summed in log space.
    let mut ln_term = -(n as f64) * std::f64::consts::LN_2;
    let mut tail = ln_term.exp();
    for i in 0..k {
        ln_term += ((n - i) as f64).ln() - ((i + 1) as f64).ln();
        tail += ln_term.exp();
    }
    (2.0 * tail).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_constant_deltas_gives_point_interval() {
        let i = bootstrap_mean(&[0.5; 20], 1_000, SEED);
        assert_eq!((i.estimate, i.low, i.high), (0.5, 0.5, 0.5));
    }

    #[test]
    fn bootstrap_is_deterministic_for_seed() {
        let deltas: Vec<f64> = (0..30).map(|i| f64::from(i % 7) - 2.5).collect();
        let a = bootstrap_mean(&deltas, 2_000, SEED);
        let b = bootstrap_mean(&deltas, 2_000, SEED);
        assert_eq!(a, b);
        assert!(a.low < a.estimate && a.estimate < a.high, "{a:?}");
        let c = bootstrap_mean(&deltas, 2_000, 7);
        assert_ne!(a, c);
    }

    #[test]
    fn mcnemar_known_values() {
        assert!((mcnemar_exact(0, 10) - 0.001953125).abs() < 1e-6);
        assert!((mcnemar_exact(10, 0) - 0.001953125).abs() < 1e-6);
        assert_eq!(mcnemar_exact(5, 5), 1.0);
        assert_eq!(mcnemar_exact(0, 0), 1.0);
        // Large n must not underflow to 0.
        let p = mcnemar_exact(1000, 1100);
        assert!(p > 0.0 && p < 0.05, "{p}");
    }

    #[test]
    fn ratio_is_relative_change_of_means() {
        let base = [100.0; 12];
        let cand = [112.0; 12];
        let i = bootstrap_ratio(&base, &cand, 500, SEED).unwrap();
        assert!((i.estimate - 0.12).abs() < 1e-12);
        assert!((i.low - 0.12).abs() < 1e-12 && (i.high - 0.12).abs() < 1e-12);
        assert_eq!(bootstrap_ratio(&[0.0; 3], &[1.0; 3], 100, SEED), None);
        assert_eq!(bootstrap_ratio(&[], &[], 100, SEED), None);
    }

    #[test]
    fn weighted_mean_normalizes_by_weight_sum() {
        // Pair weights 10 and 5; deltas are weight × (cand − base).
        let deltas = [10.0, 0.0, -5.0];
        let weights = [10.0, 10.0, 5.0];
        let i = bootstrap_weighted_mean(&deltas, &weights, 500, SEED).unwrap();
        assert!((i.estimate - 5.0 / 25.0).abs() < 1e-12);
        assert!(i.low <= i.estimate && i.estimate <= i.high);
        assert!(i.low >= -1.0 && i.high <= 1.0, "{i:?}");
    }
}
