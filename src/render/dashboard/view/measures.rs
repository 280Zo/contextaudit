//! Display rows for the candidate-vs-baseline comparison.
//!
//! Intervals, margins and assessments come from the calculated summary. Only
//! descriptive means for the Baseline/Candidate columns are derived here, with
//! no resampling, over the same usable pairs the summary compares.

use serde::Serialize;
use std::collections::BTreeMap;

use crate::measure::{Change, MeasureId};
use crate::trial::{Outcome, TrialRecord};
use crate::variant::Variant;
use crate::verdict::{PairSummary, change_name};

#[derive(Serialize)]
pub(crate) struct Measure {
    pub label: &'static str,
    pub short: &'static str,
    pub baseline: String,
    pub candidate: String,
    pub change: String,
    pub interval: String,
    pub margin: String,
    pub assessment: Change,
}

impl Measure {
    pub fn assessment_text(&self) -> &'static str {
        change_name(self.assessment)
    }
}

pub(crate) struct Measures {
    pub shown: Vec<Measure>,
    /// Effort or cost nobody reported; they stay absent rather than zero.
    pub unreported: Vec<&'static str>,
}

struct Spec {
    id: MeasureId,
    label: &'static str,
    short: &'static str,
    optional: bool,
    format: fn(f64) -> String,
}

const SPECS: [Spec; 6] = [
    Spec {
        id: MeasureId::PassRate,
        label: "Scenario pass rate",
        short: "Pass rate",
        optional: false,
        format: percent,
    },
    Spec {
        id: MeasureId::InputTokens,
        label: "Input tokens",
        short: "Input",
        optional: false,
        format: grouped,
    },
    Spec {
        id: MeasureId::OutputTokens,
        label: "Output tokens",
        short: "Output",
        optional: false,
        format: grouped,
    },
    Spec {
        id: MeasureId::Time,
        label: "Assistant time",
        short: "Time",
        optional: false,
        format: seconds,
    },
    Spec {
        id: MeasureId::Effort,
        label: "Effort (turns)",
        short: "Effort",
        optional: true,
        format: turns,
    },
    Spec {
        id: MeasureId::Cost,
        label: "Cost (USD)",
        short: "Cost",
        optional: true,
        format: cost,
    },
];

pub(crate) fn measures(pair: &PairSummary, records: &[TrialRecord]) -> Measures {
    let pairs = usable_pairs(records, pair);
    let mut out = Measures {
        shown: Vec::new(),
        unreported: Vec::new(),
    };
    for spec in &SPECS {
        let means = means(&pairs, spec.id);
        if spec.optional && means.is_none() {
            out.unreported.push(spec.short);
            continue;
        }
        let result = pair.candidate_vs_baseline.measures.get(&spec.id);
        let unit = if spec.id == MeasureId::PassRate {
            "pp"
        } else {
            "%"
        };
        let (change, interval) = match result.and_then(|r| r.interval) {
            Some(i) => (
                signed(i.estimate * 100.0, unit),
                format!(
                    "[{}, {}]{unit}",
                    plain(i.low * 100.0),
                    plain(i.high * 100.0)
                ),
            ),
            None => ("—".into(), "—".into()),
        };
        let margin = result.map_or_else(
            || "—".into(),
            |r| format!("±{}{unit}", trimmed(r.margin * 100.0)),
        );
        out.shown.push(Measure {
            label: spec.label,
            short: spec.short,
            baseline: means.map_or_else(|| "—".into(), |m| (spec.format)(m.0)),
            candidate: means.map_or_else(|| "—".into(), |m| (spec.format)(m.1)),
            change,
            interval,
            margin,
            assessment: result.map_or(Change::Absent, |r| r.change),
        });
    }
    out
}

type Pairs<'a> = Vec<(&'a TrialRecord, &'a TrialRecord)>;

fn usable_pairs<'a>(records: &'a [TrialRecord], pair: &PairSummary) -> Pairs<'a> {
    let side = |variant| {
        records
            .iter()
            .filter(|r| {
                r.variant == variant
                    && r.assistant == pair.assistant
                    && r.model == pair.model
                    && matches!(r.outcome, Outcome::Pass | Outcome::Fail)
            })
            .map(|r| ((r.scenario_id.as_str(), r.trial_index), r))
            .collect::<BTreeMap<_, _>>()
    };
    let candidate = side(Variant::Candidate);
    side(Variant::Baseline)
        .into_iter()
        .filter_map(|(key, base)| candidate.get(&key).map(|c| (base, *c)))
        .collect()
}

fn value(record: &TrialRecord, id: MeasureId) -> Option<f64> {
    match id {
        MeasureId::PassRate => Some(f64::from(u8::from(record.outcome == Outcome::Pass))),
        MeasureId::InputTokens => record.usage.total_input_tokens().map(|v| v as f64),
        MeasureId::OutputTokens => record.usage.output_tokens.map(|v| v as f64),
        MeasureId::Cost => record.usage.cost_usd,
        MeasureId::Time => Some(record.elapsed_ms as f64),
        MeasureId::Effort => record.usage.turns.map(f64::from),
    }
}

fn means(pairs: &Pairs<'_>, id: MeasureId) -> Option<(f64, f64)> {
    let values: Vec<(f64, f64)> = pairs
        .iter()
        .filter_map(|(a, b)| Some((value(a, id)?, value(b, id)?)))
        .collect();
    let n = values.len();
    (n > 0).then(|| {
        (
            values.iter().map(|v| v.0).sum::<f64>() / n as f64,
            values.iter().map(|v| v.1).sum::<f64>() / n as f64,
        )
    })
}

fn trimmed(x: f64) -> String {
    let text = format!("{x:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

fn plain(x: f64) -> String {
    if !x.is_finite() {
        "?".into()
    } else if x.abs() < 0.05 {
        "0".into()
    } else if x.abs() >= 10.0 {
        format!("{x:+.0}")
    } else {
        format!("{x:+.1}")
    }
}

fn signed(x: f64, unit: &str) -> String {
    if x.is_finite() {
        format!("{}{unit}", plain(x))
    } else {
        "—".into()
    }
}

fn percent(x: f64) -> String {
    let pct = x * 100.0;
    if (pct - pct.round()).abs() < 1e-9 {
        format!("{pct:.0}%")
    } else {
        format!("{pct:.1}%")
    }
}

fn grouped(x: f64) -> String {
    let digits = (x.max(0.0).round() as u64).to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn seconds(ms: f64) -> String {
    format!("{:.1}s", ms / 1000.0)
}

fn turns(x: f64) -> String {
    trimmed(x)
}

fn cost(x: f64) -> String {
    format!("{x:.4}")
}
