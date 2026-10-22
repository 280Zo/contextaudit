//! Paired comparisons between variants and the run summary.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::measure::{Change, MIN_PAIRS, MeasureDef, MeasureId, classify};
use crate::stats::{Interval, RESAMPLES, bootstrap_ratio, bootstrap_weighted_mean, mcnemar_exact};
use crate::trial::{Outcome, TrialRecord};
use crate::variant::Variant;

/// Summary schema version written to `summary.json`.
pub const SUMMARY_SCHEMA: u32 = 1;

/// Overall judgement for one assistant+model pair, ordered from best to worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Review,
    Regression,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeasureResult {
    pub change: Change,
    pub interval: Option<Interval>,
    pub margin: f64,
}

/// `to` compared with `from`. Intervals are `to − from` (pass rate, as a
/// fraction) or `to / from − 1` (relative measures).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    pub from: Variant,
    pub to: Variant,
    pub n_pairs: usize,
    pub measures: BTreeMap<MeasureId, MeasureResult>,
    pub mcnemar_p: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairSummary {
    pub assistant: String,
    pub model: Option<String>,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
    pub candidate_vs_baseline: Comparison,
    pub baseline_vs_none: Comparison,
    pub candidate_vs_none: Comparison,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub total: usize,
    pub pass: usize,
    pub fail: usize,
    pub error: usize,
    pub contaminated: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub schema: u32,
    pub run_id: String,
    pub complete: bool,
    pub overall: Verdict,
    pub pairs: Vec<PairSummary>,
    pub counts: Counts,
}

/// Judges a candidate-vs-baseline comparison. A worse pass rate is a
/// regression; a pass needs a same-or-better pass rate, at least one better
/// measure and no worse one; anything else needs review. `Absent` measures
/// are ignored. Reasons name the measures that moved.
pub fn decide(c: &Comparison) -> (Verdict, Vec<String>) {
    if c.n_pairs == 0 {
        return (Verdict::Review, vec!["No usable trials".to_owned()]);
    }
    let pass_rate = c
        .measures
        .get(&MeasureId::PassRate)
        .map_or(Change::Absent, |m| m.change);
    let changes = || c.measures.iter().map(|(id, m)| (*id, m.change));
    let mut reasons: Vec<String> = changes()
        .filter(|(id, ch)| {
            matches!(ch, Change::Better | Change::Worse)
                || (*id == MeasureId::PassRate && *ch != Change::Same)
        })
        .map(|(id, ch)| format!("{} {}", id.as_str(), change_name(ch)))
        .collect();
    if c.n_pairs < MIN_PAIRS {
        reasons.push(format!(
            "only {} usable pairs; at least {MIN_PAIRS} are needed",
            c.n_pairs
        ));
    }
    let any = |want: Change| changes().any(|(_, ch)| ch == want);
    let verdict = if pass_rate == Change::Worse {
        Verdict::Regression
    } else if matches!(pass_rate, Change::Same | Change::Better)
        && any(Change::Better)
        && !any(Change::Worse)
    {
        Verdict::Pass
    } else {
        Verdict::Review
    };
    if verdict == Verdict::Review && reasons.is_empty() {
        reasons.push("no measure better".to_owned());
    }
    (verdict, reasons)
}

/// Lowercase name of `c`, as written in summaries and plain output.
pub fn change_name(c: Change) -> &'static str {
    match c {
        Change::Better => "better",
        Change::Same => "same",
        Change::Worse => "worse",
        Change::Inconclusive => "inconclusive",
        Change::Absent => "absent",
    }
}

type PairKey<'a> = (&'a str, Option<&'a str>, &'a str, u32);

fn key(r: &TrialRecord) -> PairKey<'_> {
    (
        &r.assistant,
        r.model.as_deref(),
        &r.scenario_id,
        r.trial_index,
    )
}

fn usable(o: Outcome) -> bool {
    matches!(o, Outcome::Pass | Outcome::Fail)
}

fn value(r: &TrialRecord, id: MeasureId) -> Option<f64> {
    match id {
        MeasureId::PassRate => Some(if r.outcome == Outcome::Pass { 1.0 } else { 0.0 }),
        MeasureId::InputTokens => r.usage.input_tokens.map(|v| v as f64),
        MeasureId::OutputTokens => r.usage.output_tokens.map(|v| v as f64),
        MeasureId::Cost => r.usage.cost_usd,
        MeasureId::Time => Some(r.elapsed_ms as f64),
        MeasureId::Effort => r.usage.turns.map(f64::from),
    }
}

/// [`compare_with`] using the production resample count.
pub fn compare(
    records: &[TrialRecord],
    weights: &HashMap<String, f64>,
    from: Variant,
    to: Variant,
    defs: &[MeasureDef],
    seed: u64,
) -> Comparison {
    compare_with(records, weights, from, to, defs, seed, RESAMPLES)
}

/// Pairs `from` and `to` trials on (assistant, model, scenario, trial index),
/// drops pairs where either side is `Error` or `Contaminated`, and classifies
/// every measure. `weights` maps scenario id to weight (missing means 1).
pub fn compare_with(
    records: &[TrialRecord],
    weights: &HashMap<String, f64>,
    from: Variant,
    to: Variant,
    defs: &[MeasureDef],
    seed: u64,
    resamples: usize,
) -> Comparison {
    let side = |v: Variant| -> BTreeMap<PairKey<'_>, &TrialRecord> {
        records
            .iter()
            .filter(|r| r.variant == v)
            .map(|r| (key(r), r))
            .collect()
    };
    let to_side = side(to);
    let pairs: Vec<(&TrialRecord, &TrialRecord)> = side(from)
        .into_iter()
        .filter_map(|(k, a)| to_side.get(&k).map(|b| (a, *b)))
        .filter(|(a, b)| usable(a.outcome) && usable(b.outcome))
        .collect();
    let n_pairs = pairs.len();

    let mcnemar_p = (n_pairs > 0).then(|| {
        let passed = |r: &TrialRecord| r.outcome == Outcome::Pass;
        let b01 = pairs
            .iter()
            .filter(|(a, b)| !passed(a) && passed(b))
            .count();
        let b10 = pairs
            .iter()
            .filter(|(a, b)| passed(a) && !passed(b))
            .count();
        mcnemar_exact(b01 as u64, b10 as u64)
    });

    let measures = defs
        .iter()
        .map(|def| {
            let values: Vec<(f64, f64, f64)> = pairs
                .iter()
                .filter_map(|(a, b)| {
                    let weight = weights.get(&a.scenario_id).copied().unwrap_or(1.0);
                    Some((value(a, def.id)?, value(b, def.id)?, weight))
                })
                .collect();
            let interval = if def.relative {
                let base: Vec<f64> = values.iter().map(|v| v.0).collect();
                let cand: Vec<f64> = values.iter().map(|v| v.1).collect();
                bootstrap_ratio(&base, &cand, resamples, seed)
            } else {
                let deltas: Vec<f64> = values.iter().map(|(a, b, w)| w * (b - a)).collect();
                let ws: Vec<f64> = values.iter().map(|v| v.2).collect();
                bootstrap_weighted_mean(&deltas, &ws, resamples, seed)
            };
            // A measure the assistant never reported is left out at any pair
            // count. With no pairs at all there is nothing to tell apart.
            let mut change = if values.is_empty() && n_pairs > 0 {
                Change::Absent
            } else {
                classify(interval.as_ref(), def, values.len())
            };
            // A relative change from a zero base is undefined. For counted
            // quantities zero stays zero (same) and anything more is worse;
            // time and effort from a zero base say nothing and stay absent.
            if def.relative && change == Change::Absent && !values.is_empty() {
                let zero_base_counts = matches!(
                    def.id,
                    MeasureId::InputTokens | MeasureId::OutputTokens | MeasureId::Cost
                );
                let base_zero = values.iter().all(|v| v.0 == 0.0);
                let cand_zero = values.iter().all(|v| v.1 == 0.0);
                change = match (zero_base_counts && base_zero, cand_zero) {
                    (true, true) => Change::Same,
                    (true, false) => Change::Worse,
                    (false, _) => Change::Absent,
                };
            }
            let result = MeasureResult {
                change,
                interval,
                margin: def.margin,
            };
            (def.id, result)
        })
        .collect();

    Comparison {
        from,
        to,
        n_pairs,
        measures,
        mcnemar_p,
    }
}

/// Counts outcomes over `records`.
pub fn count(records: &[TrialRecord]) -> Counts {
    let mut c = Counts {
        total: records.len(),
        ..Counts::default()
    };
    for r in records {
        match r.outcome {
            Outcome::Pass => c.pass += 1,
            Outcome::Fail => c.fail += 1,
            Outcome::Error => c.error += 1,
            Outcome::Contaminated => c.contaminated += 1,
        }
    }
    c
}

/// Builds the run summary. `pairs` lists every assistant+model pair in run
/// order, including pairs with no finished trials.
#[allow(clippy::too_many_arguments)]
pub fn summarize(
    run_id: &str,
    complete: bool,
    pairs: &[(String, Option<String>)],
    records: &[TrialRecord],
    weights: &HashMap<String, f64>,
    defs: &[MeasureDef],
    seed: u64,
    resamples: usize,
) -> Summary {
    let pairs: Vec<PairSummary> = pairs
        .iter()
        .map(|(assistant, model)| {
            let own: Vec<TrialRecord> = records
                .iter()
                .filter(|r| &r.assistant == assistant && &r.model == model)
                .cloned()
                .collect();
            let cmp = |from, to| compare_with(&own, weights, from, to, defs, seed, resamples);
            let candidate_vs_baseline = cmp(Variant::Baseline, Variant::Candidate);
            let (verdict, reasons) = decide(&candidate_vs_baseline);
            PairSummary {
                assistant: assistant.clone(),
                model: model.clone(),
                verdict,
                reasons,
                baseline_vs_none: cmp(Variant::None, Variant::Baseline),
                candidate_vs_none: cmp(Variant::None, Variant::Candidate),
                candidate_vs_baseline,
            }
        })
        .collect();
    Summary {
        schema: SUMMARY_SCHEMA,
        run_id: run_id.to_owned(),
        complete,
        overall: pairs
            .iter()
            .map(|p| p.verdict)
            .max()
            .unwrap_or(Verdict::Review),
        pairs,
        counts: count(records),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::Usage;
    use crate::measure::defaults;

    fn rec(scenario: &str, t: u32, variant: Variant, outcome: Outcome, tokens: u64) -> TrialRecord {
        TrialRecord {
            run_id: "r".into(),
            assistant: "mock".into(),
            model: Some("aware".into()),
            scenario_id: scenario.into(),
            variant,
            trial_index: t,
            outcome,
            checks: Vec::new(),
            usage: Usage {
                input_tokens: Some(tokens),
                ..Usage::default()
            },
            elapsed_ms: 100,
            truncated: false,
            fingerprints: Vec::new(),
            error: None,
        }
    }

    fn records(n: u32, base: Outcome, cand: Outcome) -> Vec<TrialRecord> {
        (0..n)
            .flat_map(|t| {
                [
                    rec("s", t, Variant::Baseline, base, 100),
                    rec("s", t, Variant::Candidate, cand, 110),
                ]
            })
            .collect()
    }

    fn cmp(rs: &[TrialRecord]) -> Comparison {
        compare_with(
            rs,
            &HashMap::new(),
            Variant::Baseline,
            Variant::Candidate,
            &defaults(),
            42,
            500,
        )
    }

    #[test]
    fn compare_fills_every_measure() {
        let c = cmp(&records(12, Outcome::Fail, Outcome::Pass));
        assert_eq!(c.n_pairs, 12);
        let pass = &c.measures[&MeasureId::PassRate];
        assert_eq!(pass.change, Change::Better);
        assert_eq!(pass.interval.unwrap().estimate, 1.0);
        let input = &c.measures[&MeasureId::InputTokens];
        assert_eq!(input.change, Change::Worse);
        assert!((input.interval.unwrap().estimate - 0.10).abs() < 1e-12);
        assert_eq!(c.measures[&MeasureId::Time].change, Change::Same);
        assert_eq!(c.measures[&MeasureId::Cost].change, Change::Absent);
        assert_eq!(c.measures[&MeasureId::Cost].interval, None);
        assert!(c.mcnemar_p.unwrap() < 0.001);
    }

    #[test]
    fn error_and_contaminated_pairs_are_dropped() {
        let mut rs = records(12, Outcome::Fail, Outcome::Pass);
        rs[1].outcome = Outcome::Error;
        rs[1].error = None;
        rs[2].outcome = Outcome::Contaminated;
        let c = cmp(&rs);
        assert_eq!(c.n_pairs, 10);
        // A pass carrying a cleanup error still counts.
        assert_eq!(rs[5].outcome, Outcome::Pass);
        rs[5].error = Some("cleanup failed: x".into());
        assert_eq!(cmp(&rs).n_pairs, 10);
    }

    #[test]
    fn too_few_pairs_makes_every_reported_measure_inconclusive() {
        let c = cmp(&records(9, Outcome::Fail, Outcome::Pass));
        for (id, m) in &c.measures {
            let want = match id {
                // The fixture reports only input tokens.
                MeasureId::OutputTokens | MeasureId::Cost | MeasureId::Effort => Change::Absent,
                _ => Change::Inconclusive,
            };
            assert_eq!(m.change, want, "{id:?}");
        }
    }

    #[test]
    fn never_reported_measure_is_absent_at_any_pair_count() {
        for n in [1, 9, 10, 12] {
            let c = cmp(&records(n, Outcome::Fail, Outcome::Pass));
            assert_eq!(c.measures[&MeasureId::Cost].change, Change::Absent, "{n}");
            assert_eq!(c.measures[&MeasureId::Effort].change, Change::Absent, "{n}");
        }
    }

    /// `n` passing pairs where every record carries the given time, turns,
    /// output tokens and cost on each side.
    fn usage_records(
        n: u32,
        base: (u64, u32, u64, f64),
        cand: (u64, u32, u64, f64),
    ) -> Vec<TrialRecord> {
        (0..n)
            .flat_map(|t| {
                [(Variant::Baseline, base), (Variant::Candidate, cand)].map(
                    |(variant, (ms, turns, out, cost))| {
                        let mut r = rec("s", t, variant, Outcome::Pass, 100);
                        r.elapsed_ms = ms;
                        r.usage.turns = Some(turns);
                        r.usage.output_tokens = Some(out);
                        r.usage.cost_usd = Some(cost);
                        r
                    },
                )
            })
            .collect()
    }

    #[test]
    fn time_with_zero_base_is_absent() {
        let c = cmp(&usage_records(10, (0, 1, 1, 1.0), (3, 1, 1, 1.0)));
        assert_eq!(c.measures[&MeasureId::Time].change, Change::Absent);
        let c = cmp(&usage_records(10, (0, 1, 1, 1.0), (0, 1, 1, 1.0)));
        assert_eq!(c.measures[&MeasureId::Time].change, Change::Absent);
    }

    #[test]
    fn effort_with_zero_base_is_absent() {
        let c = cmp(&usage_records(10, (100, 0, 1, 1.0), (100, 4, 1, 1.0)));
        assert_eq!(c.measures[&MeasureId::Effort].change, Change::Absent);
        let c = cmp(&usage_records(10, (100, 0, 1, 1.0), (100, 0, 1, 1.0)));
        assert_eq!(c.measures[&MeasureId::Effort].change, Change::Absent);
    }

    #[test]
    fn zero_base_rule_still_applies_to_output_tokens_and_cost() {
        let c = cmp(&usage_records(10, (100, 1, 0, 0.0), (100, 1, 7, 0.5)));
        assert_eq!(c.measures[&MeasureId::OutputTokens].change, Change::Worse);
        assert_eq!(c.measures[&MeasureId::Cost].change, Change::Worse);
        let c = cmp(&usage_records(10, (100, 1, 0, 0.0), (100, 1, 0, 0.0)));
        assert_eq!(c.measures[&MeasureId::OutputTokens].change, Change::Same);
        assert_eq!(c.measures[&MeasureId::Cost].change, Change::Same);
        let c = cmp(&usage_records(9, (100, 1, 0, 0.0), (100, 1, 7, 0.5)));
        assert_eq!(c.measures[&MeasureId::Cost].change, Change::Inconclusive);
    }

    #[test]
    fn pass_rate_is_weighted_by_scenario() {
        // Heavy scenario improves, light scenario regresses.
        let mut rs = Vec::new();
        for t in 0..6 {
            rs.push(rec("heavy", t, Variant::Baseline, Outcome::Fail, 1));
            rs.push(rec("heavy", t, Variant::Candidate, Outcome::Pass, 1));
            rs.push(rec("light", t, Variant::Baseline, Outcome::Pass, 1));
            rs.push(rec("light", t, Variant::Candidate, Outcome::Fail, 1));
        }
        let weights = HashMap::from([("heavy".to_owned(), 3.0), ("light".to_owned(), 1.0)]);
        let c = compare_with(
            &rs,
            &weights,
            Variant::Baseline,
            Variant::Candidate,
            &defaults(),
            42,
            500,
        );
        let est = c.measures[&MeasureId::PassRate].interval.unwrap().estimate;
        assert!((est - 0.5).abs() < 1e-12, "{est}");
    }

    /// A comparison with `n_pairs` pairs where every measure not listed is `Same`.
    fn with(n_pairs: usize, changes: &[(MeasureId, Change)]) -> Comparison {
        let measures = defaults()
            .iter()
            .map(|d| {
                let change = changes
                    .iter()
                    .find(|(id, _)| *id == d.id)
                    .map_or(Change::Same, |(_, c)| *c);
                let result = MeasureResult {
                    change,
                    interval: None,
                    margin: d.margin,
                };
                (d.id, result)
            })
            .collect();
        Comparison {
            from: Variant::Baseline,
            to: Variant::Candidate,
            n_pairs,
            measures,
            mcnemar_p: None,
        }
    }

    #[test]
    fn pass_rate_worse_is_regression() {
        let c = with(
            12,
            &[
                (MeasureId::PassRate, Change::Worse),
                (MeasureId::InputTokens, Change::Better),
            ],
        );
        let (v, reasons) = decide(&c);
        assert_eq!(v, Verdict::Regression);
        assert!(
            reasons.contains(&"pass_rate worse".to_owned()),
            "{reasons:?}"
        );
    }

    #[test]
    fn better_pass_rate_with_tokens_worse_is_review() {
        let c = with(
            12,
            &[
                (MeasureId::PassRate, Change::Better),
                (MeasureId::InputTokens, Change::Worse),
            ],
        );
        let (v, reasons) = decide(&c);
        assert_eq!(v, Verdict::Review);
        assert_eq!(reasons, ["pass_rate better", "input_tokens worse"]);
    }

    #[test]
    fn better_tokens_same_pass_rate_is_pass() {
        let c = with(12, &[(MeasureId::InputTokens, Change::Better)]);
        let (v, reasons) = decide(&c);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(reasons, ["input_tokens better"]);
    }

    #[test]
    fn inconclusive_pass_rate_is_review() {
        let c = with(
            12,
            &[
                (MeasureId::PassRate, Change::Inconclusive),
                (MeasureId::InputTokens, Change::Better),
            ],
        );
        let (v, reasons) = decide(&c);
        assert_eq!(v, Verdict::Review);
        assert!(
            reasons.contains(&"pass_rate inconclusive".to_owned()),
            "{reasons:?}"
        );
    }

    #[test]
    fn inconclusive_time_does_not_block_pass() {
        let c = with(
            12,
            &[
                (MeasureId::PassRate, Change::Better),
                (MeasureId::Time, Change::Inconclusive),
            ],
        );
        assert_eq!(decide(&c).0, Verdict::Pass);
    }

    #[test]
    fn absent_cost_ignored() {
        let c = with(
            12,
            &[
                (MeasureId::PassRate, Change::Better),
                (MeasureId::Cost, Change::Absent),
                (MeasureId::Effort, Change::Absent),
            ],
        );
        assert_eq!(
            decide(&c),
            (Verdict::Pass, vec!["pass_rate better".to_owned()])
        );
    }

    #[test]
    fn no_pairs_is_review_with_reason() {
        let c = with(0, &[(MeasureId::PassRate, Change::Inconclusive)]);
        assert_eq!(
            decide(&c),
            (Verdict::Review, vec!["No usable trials".to_owned()])
        );
    }

    #[test]
    fn nothing_better_is_review() {
        assert_eq!(decide(&with(12, &[])).0, Verdict::Review);
    }

    #[test]
    fn overall_is_worst_pair() {
        // Model "a" improves pass rate with equal tokens; model "b" regresses.
        let mut rs = Vec::new();
        for t in 0..10 {
            for (model, base, cand) in [
                ("a", Outcome::Fail, Outcome::Pass),
                ("b", Outcome::Pass, Outcome::Fail),
            ] {
                for (variant, outcome) in [(Variant::Baseline, base), (Variant::Candidate, cand)] {
                    let mut r = rec("s", t, variant, outcome, 100);
                    r.model = Some(model.into());
                    rs.push(r);
                }
            }
        }
        let pairs = [
            ("mock".to_owned(), Some("a".to_owned())),
            ("mock".to_owned(), Some("b".to_owned())),
        ];
        let s = summarize(
            "r",
            true,
            &pairs,
            &rs,
            &HashMap::new(),
            &defaults(),
            42,
            200,
        );
        assert_eq!(s.pairs[0].verdict, Verdict::Pass);
        assert_eq!(s.pairs[1].verdict, Verdict::Regression);
        assert_eq!(s.overall, Verdict::Regression);
        let only_a = summarize(
            "r",
            true,
            &pairs[..1],
            &rs,
            &HashMap::new(),
            &defaults(),
            42,
            200,
        );
        assert_eq!(only_a.overall, Verdict::Pass);
    }

    fn token_records(n: u32, base: u64, cand: u64) -> Vec<TrialRecord> {
        (0..n)
            .flat_map(|t| {
                [
                    rec("s", t, Variant::Baseline, Outcome::Pass, base),
                    rec("s", t, Variant::Candidate, Outcome::Pass, cand),
                ]
            })
            .collect()
    }

    #[test]
    fn zero_base_and_zero_candidate_is_same() {
        let c = cmp(&token_records(10, 0, 0));
        assert_eq!(c.measures[&MeasureId::InputTokens].change, Change::Same);
    }

    #[test]
    fn zero_base_with_positive_candidate_is_worse() {
        let c = cmp(&token_records(10, 0, 5));
        assert_eq!(c.measures[&MeasureId::InputTokens].change, Change::Worse);
    }

    #[test]
    fn zero_base_with_too_few_pairs_is_inconclusive() {
        for cand in [0, 5] {
            let c = cmp(&token_records(9, 0, cand));
            assert_eq!(
                c.measures[&MeasureId::InputTokens].change,
                Change::Inconclusive
            );
        }
    }

    #[test]
    fn summary_counts_and_few_pairs_review() {
        let mut rs = records(10, Outcome::Fail, Outcome::Pass);
        rs[0].outcome = Outcome::Error;
        let pairs = [("mock".to_owned(), Some("aware".to_owned()))];
        let s = summarize(
            "r",
            true,
            &pairs,
            &rs,
            &HashMap::new(),
            &defaults(),
            42,
            200,
        );
        assert_eq!(s.schema, 1);
        assert_eq!(s.overall, Verdict::Review);
        assert_eq!(
            s.counts,
            Counts {
                total: 20,
                pass: 10,
                fail: 9,
                error: 1,
                contaminated: 0
            }
        );
        assert_eq!(s.pairs.len(), 1);
        assert_eq!(s.pairs[0].candidate_vs_baseline.n_pairs, 9);
        assert_eq!(s.pairs[0].baseline_vs_none.n_pairs, 0);
        assert_eq!(s.pairs[0].baseline_vs_none.mcnemar_p, None);
    }

    #[test]
    fn summary_serializes_lowercase_names() {
        let pairs = [("mock".to_owned(), None)];
        let s = summarize(
            "r",
            false,
            &pairs,
            &[],
            &HashMap::new(),
            &defaults(),
            42,
            10,
        );
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["overall"], "review");
        let m = &v["pairs"][0]["candidate_vs_baseline"];
        assert_eq!(m["from"], "baseline");
        assert_eq!(m["measures"]["pass_rate"]["change"], "inconclusive");
    }
}
