use std::collections::BTreeSet;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::cli::MarginOverride;
use crate::error::ParseError;
use crate::stats::Interval;

/// Fewest usable pairs before any measure can be judged.
pub const MIN_PAIRS: usize = 10;

/// A quantity compared between variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasureId {
    PassRate,
    InputTokens,
    OutputTokens,
    Cost,
    Time,
    Effort,
}

impl MeasureId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PassRate => "pass_rate",
            Self::InputTokens => "input_tokens",
            Self::OutputTokens => "output_tokens",
            Self::Cost => "cost",
            Self::Time => "time",
            Self::Effort => "effort",
        }
    }
}

impl FromStr for MeasureId {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pass_rate" => Ok(Self::PassRate),
            "input_tokens" => Ok(Self::InputTokens),
            "output_tokens" => Ok(Self::OutputTokens),
            "cost" => Ok(Self::Cost),
            "time" => Ok(Self::Time),
            "effort" => Ok(Self::Effort),
            other => Err(ParseError::UnknownMeasure(other.to_owned())),
        }
    }
}

/// How a measure is judged. `margin` is a fraction: a relative change for
/// `relative` measures, an absolute difference (percentage points / 100) otherwise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasureDef {
    pub id: MeasureId,
    pub higher_is_better: bool,
    pub margin: f64,
    pub relative: bool,
    pub can_block: bool,
}

/// The built-in measures with their default margins.
pub fn defaults() -> Vec<MeasureDef> {
    let cost_like = |id, margin| MeasureDef {
        id,
        higher_is_better: false,
        margin,
        relative: true,
        can_block: false,
    };
    vec![
        MeasureDef {
            id: MeasureId::PassRate,
            higher_is_better: true,
            margin: 0.02,
            relative: false,
            can_block: true,
        },
        cost_like(MeasureId::InputTokens, 0.05),
        cost_like(MeasureId::OutputTokens, 0.05),
        cost_like(MeasureId::Cost, 0.05),
        cost_like(MeasureId::Time, 0.20),
        cost_like(MeasureId::Effort, 0.20),
    ]
}

/// Applies `--margin` overrides to `defs`. A measure named twice is an error
/// naming the measure.
pub fn apply_overrides(
    mut defs: Vec<MeasureDef>,
    overrides: &[MarginOverride],
) -> Result<Vec<MeasureDef>, String> {
    let mut seen = BTreeSet::new();
    for o in overrides {
        if !seen.insert(o.measure) {
            return Err(format!(
                "--margin given more than once for {}",
                o.measure.as_str()
            ));
        }
        for def in defs.iter_mut().filter(|d| d.id == o.measure) {
            def.margin = o.value;
        }
    }
    Ok(defs)
}

/// How a measure moved between two variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Better,
    Same,
    Worse,
    Inconclusive,
    Absent,
}

/// Classifies `interval` (to minus from, or relative change) for `def`.
/// `n_pairs` is the number of pairs behind the interval.
pub fn classify(interval: Option<&Interval>, def: &MeasureDef, n_pairs: usize) -> Change {
    if n_pairs < MIN_PAIRS {
        return Change::Inconclusive;
    }
    let Some(i) = interval else {
        return Change::Absent;
    };
    let (estimate, low, high) = if def.higher_is_better {
        (i.estimate, i.low, i.high)
    } else {
        (-i.estimate, -i.high, -i.low)
    };
    let margin = def.margin;
    if low > 0.0 && estimate >= margin {
        Change::Better
    } else if high < 0.0 && -estimate >= margin {
        Change::Worse
    } else if low >= -margin && high <= margin {
        Change::Same
    } else {
        Change::Inconclusive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(id: MeasureId) -> MeasureDef {
        *defaults().iter().find(|d| d.id == id).unwrap()
    }

    fn iv(estimate: f64, low: f64, high: f64) -> Interval {
        Interval {
            estimate,
            low,
            high,
        }
    }

    #[test]
    fn nine_pairs_is_inconclusive() {
        let big = iv(0.5, 0.4, 0.6);
        let d = def(MeasureId::PassRate);
        assert_eq!(classify(Some(&big), &d, 9), Change::Inconclusive);
        assert_eq!(classify(None, &d, 9), Change::Inconclusive);
        assert_eq!(classify(Some(&big), &d, 10), Change::Better);
    }

    #[test]
    fn zero_change_is_same() {
        let d = def(MeasureId::InputTokens);
        assert_eq!(classify(Some(&iv(0.0, 0.0, 0.0)), &d, 30), Change::Same);
        assert_eq!(classify(Some(&iv(0.0, -0.01, 0.01)), &d, 30), Change::Same);
    }

    #[test]
    fn tokens_up_12pct_is_worse() {
        let d = def(MeasureId::InputTokens);
        assert!(!d.higher_is_better);
        assert_eq!(classify(Some(&iv(0.12, 0.11, 0.13)), &d, 30), Change::Worse);
        assert_eq!(
            classify(Some(&iv(-0.12, -0.13, -0.11)), &d, 30),
            Change::Better
        );
    }

    #[test]
    fn pass_rate_up_10pp_is_better() {
        let d = def(MeasureId::PassRate);
        assert_eq!(
            classify(Some(&iv(0.10, 0.05, 0.15)), &d, 30),
            Change::Better
        );
        assert_eq!(
            classify(Some(&iv(-0.10, -0.15, -0.05)), &d, 30),
            Change::Worse
        );
    }

    #[test]
    fn small_significant_change_below_margin_is_inconclusive() {
        let mut d = def(MeasureId::PassRate);
        d.margin = 0.02;
        assert_eq!(
            classify(Some(&iv(0.01, 0.005, 0.03)), &d, 30),
            Change::Inconclusive
        );
    }

    #[test]
    fn missing_cost_is_absent() {
        assert_eq!(classify(None, &def(MeasureId::Cost), 30), Change::Absent);
    }

    #[test]
    fn defaults_follow_global_margins() {
        let margins: Vec<(MeasureId, f64, bool)> = defaults()
            .iter()
            .map(|d| (d.id, d.margin, d.can_block))
            .collect();
        assert_eq!(
            margins,
            [
                (MeasureId::PassRate, 0.02, true),
                (MeasureId::InputTokens, 0.05, false),
                (MeasureId::OutputTokens, 0.05, false),
                (MeasureId::Cost, 0.05, false),
                (MeasureId::Time, 0.20, false),
                (MeasureId::Effort, 0.20, false),
            ]
        );
    }

    #[test]
    fn overrides_replace_margin_and_reject_duplicates() {
        let time = MarginOverride {
            measure: MeasureId::Time,
            value: 10.0,
        };
        let defs = apply_overrides(defaults(), &[time]).unwrap();
        assert_eq!(def_in(&defs, MeasureId::Time).margin, 10.0);
        assert_eq!(def_in(&defs, MeasureId::Cost).margin, 0.05);
        let err = apply_overrides(defaults(), &[time, time]).unwrap_err();
        assert!(err.contains("time"), "{err}");
    }

    fn def_in(defs: &[MeasureDef], id: MeasureId) -> MeasureDef {
        *defs.iter().find(|d| d.id == id).unwrap()
    }
}
