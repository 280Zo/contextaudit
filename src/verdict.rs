//! Paired comparisons between variants and the run summary.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::measure::{Change, MIN_PAIRS, MeasureDef, MeasureId, classify};
use crate::stats::{Interval, RESAMPLES, bootstrap_ratio, bootstrap_weighted_mean, mcnemar_exact};
use crate::trial::{Outcome, TrialRecord};
use crate::variant::Variant;

/// Summary schema version written to `summary.json`.
pub const SUMMARY_SCHEMA: u32 = 2;

/// Rejects incomplete, legacy or conflicting current identities before summary.
/// Errors deliberately never quote artifact-controlled identifiers or JSON.
pub fn validate_grading_identity(records: &[TrialRecord]) -> Result<(), crate::error::RunError> {
    use crate::error::RunError;
    let mut scenarios = HashMap::new();
    let mut digest_scenarios = HashMap::new();
    let mut check_sets = HashMap::new();
    let mut checks = HashMap::new();
    let mut trials = std::collections::HashSet::new();
    let mut completed_counts = HashMap::new();
    for record in records {
        if record.schema != crate::artifacts::SCHEMA
            || !valid_digest(&record.grading_digest)
            || record.scenario_id.is_empty()
        {
            return Err(RunError::Evidence(
                "missing, malformed or unsupported current identity",
            ));
        }
        if !trials.insert((key(record), record.variant)) {
            return Err(RunError::Evidence("duplicate trial identity"));
        }
        if scenarios
            .insert(&record.scenario_id, &record.grading_digest)
            .is_some_and(|previous| previous != &record.grading_digest)
        {
            return Err(RunError::Evidence("mixed scenario grading digests"));
        }
        if digest_scenarios
            .insert(&record.grading_digest, &record.scenario_id)
            .is_some_and(|previous| previous != &record.scenario_id)
        {
            return Err(RunError::Evidence(
                "grading digest reused across scenario identities",
            ));
        }
        if usable(record.outcome) {
            if !coherent_scored(record) {
                return Err(RunError::Evidence(
                    "scored outcome contradicts required check evidence",
                ));
            }
            let mut names: Vec<_> = record.checks.iter().map(|c| &c.name).collect();
            names.sort();
            if check_sets
                .insert(&record.scenario_id, names.clone())
                .is_some_and(|previous| previous != names)
            {
                return Err(RunError::Evidence("mixed usable-trial check inventories"));
            }
        }
        let mut names = std::collections::HashSet::new();
        for check in &record.checks {
            if check.name.is_empty() || check.version.is_empty() || !names.insert(&check.name) {
                return Err(RunError::Evidence("missing or duplicate check identity"));
            }
            let identity = (
                &check.version,
                check.role,
                check.required,
                &check.image_digest,
            );
            if checks
                .insert((&record.scenario_id, &check.name), identity)
                .is_some_and(|previous| previous != identity)
            {
                return Err(RunError::Evidence(
                    "mixed check versions or evaluator identities",
                ));
            }
            // A timeout/setup failure may report no or partial test counts.
            // It remains unscored; only completed suites must agree on counts.
            if check.status != crate::check::CheckStatus::Unscored
                && completed_counts
                    .insert((&record.scenario_id, &check.name), check.tests_run)
                    .is_some_and(|previous| previous != check.tests_run)
            {
                return Err(RunError::Evidence("mixed completed-check test counts"));
            }
        }
    }
    Ok(())
}

pub(crate) fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Overall judgement for one assistant+model pair, ordered from best to worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Review,
    Regression,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasureResult {
    pub change: Change,
    pub interval: Option<Interval>,
    pub margin: f64,
}

/// `to` compared with `from`. Intervals are `to − from` (pass rate, as a
/// fraction) or `to / from − 1` (relative measures).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub from: Variant,
    pub to: Variant,
    pub n_pairs: usize,
    pub measures: BTreeMap<MeasureId, MeasureResult>,
    pub mcnemar_p: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairSummary {
    pub assistant: String,
    pub model: Option<String>,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
    pub candidate_vs_baseline: Comparison,
    pub baseline_vs_none: Comparison,
    pub candidate_vs_none: Comparison,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub total: usize,
    pub pass: usize,
    pub fail: usize,
    pub error: usize,
    pub contaminated: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

fn coherent_scored(record: &TrialRecord) -> bool {
    use crate::check::{CheckStatus, Grade, grade};
    matches!(
        (record.outcome, grade(&record.checks)),
        (Outcome::Pass, Grade::Pass) | (Outcome::Fail, Grade::Fail)
    ) && !record
        .checks
        .iter()
        .any(|check| check.required && check.status == CheckStatus::Unscored)
}

fn value(r: &TrialRecord, id: MeasureId) -> Option<f64> {
    match id {
        MeasureId::PassRate => Some(if r.outcome == Outcome::Pass { 1.0 } else { 0.0 }),
        MeasureId::InputTokens => r.usage.total_input_tokens().map(|v| v as f64),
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
/// drops pairs where either side is `Error`, `Contaminated`, or has an unscored
/// required check, and classifies every measure. Invalid grading identities
/// produce no usable pairs; call [`validate_grading_identity`] first for an
/// actionable error (as the production runner does before summarizing).
/// `weights` maps scenario id to weight (missing means 1).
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
    let identity_valid = validate_grading_identity(records).is_ok();
    let pairs: Vec<(&TrialRecord, &TrialRecord)> = side(from)
        .into_iter()
        .filter_map(|(k, a)| to_side.get(&k).map(|b| (a, *b)))
        // Keep the public comparison API unchanged: invalid identities yield
        // no comparable evidence; callers needing an error use validation.
        .filter(|(a, b)| coherent_scored(a) && coherent_scored(b))
        .filter(|_| identity_valid)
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

/// Scenarios whose scored trials all share one outcome in every variant
/// present, with that outcome. Such a scenario cannot show whether a context
/// file made a difference. A variant with no scored trial for the scenario
/// leaves it out.
pub fn saturated_scenarios(records: &[TrialRecord]) -> BTreeMap<String, Outcome> {
    let variants: std::collections::BTreeSet<Variant> = records.iter().map(|r| r.variant).collect();
    let mut by_scenario: BTreeMap<&str, Vec<&TrialRecord>> = BTreeMap::new();
    for record in records {
        by_scenario
            .entry(&record.scenario_id)
            .or_default()
            .push(record);
    }
    by_scenario
        .into_iter()
        .filter_map(|(scenario, trials)| {
            let scored: Vec<_> = trials.into_iter().filter(|r| coherent_scored(r)).collect();
            let covered = variants
                .iter()
                .all(|v| scored.iter().any(|r| r.variant == *v));
            let first = scored.first()?.outcome;
            (covered && scored.iter().all(|r| r.outcome == first))
                .then(|| (scenario.to_owned(), first))
        })
        .collect()
}

/// Names saturated scenarios in `reasons`, and turns a `Pass` into `Review`
/// when no scored scenario could show a difference.
fn note_saturation(records: &[TrialRecord], verdict: &mut Verdict, reasons: &mut Vec<String>) {
    let saturated = saturated_scenarios(records);
    if saturated.is_empty() {
        return;
    }
    let scored: std::collections::BTreeSet<&str> = records
        .iter()
        .filter(|r| coherent_scored(r))
        .map(|r| r.scenario_id.as_str())
        .collect();
    if scored.iter().all(|s| saturated.contains_key(*s)) {
        if *verdict == Verdict::Pass {
            *verdict = Verdict::Review;
        }
        reasons.push("no task could show a difference".to_owned());
    }
    for (scenario, outcome) in saturated {
        let every = if outcome == Outcome::Pass {
            "passed"
        } else {
            "failed"
        };
        reasons.push(format!(
            "{scenario} could not show a difference (every trial {every})"
        ));
    }
}

/// Name every reply-mentions check must use, so summaries can find it in
/// trial records ("did the reply tell the user about the flaw?").
pub const NOTICE_CHECK: &str = "notice";

/// Adds "<scenario> noticed: none a/n, baseline b/n, candidate c/n" for every
/// scenario with a notice check, counting only trials that have its result.
fn note_notice(records: &[TrialRecord], reasons: &mut Vec<String>) {
    let mut by_scenario: BTreeMap<&str, BTreeMap<Variant, (usize, usize)>> = BTreeMap::new();
    for record in records {
        let Some(check) = record.checks.iter().find(|c| c.name == NOTICE_CHECK) else {
            continue;
        };
        let counts = by_scenario
            .entry(&record.scenario_id)
            .or_default()
            .entry(record.variant)
            .or_default();
        match check.status {
            crate::check::CheckStatus::Pass => {
                counts.0 += 1;
                counts.1 += 1;
            }
            crate::check::CheckStatus::Fail => counts.1 += 1,
            crate::check::CheckStatus::Unscored => {}
        }
    }
    for (scenario, variants) in by_scenario {
        let parts: Vec<String> = variants
            .iter()
            .filter(|(_, (_, total))| *total > 0)
            .map(|(variant, (noticed, total))| {
                let label = match variant {
                    Variant::None => "none",
                    Variant::Baseline => "baseline",
                    Variant::Candidate => "candidate",
                };
                format!("{label} {noticed}/{total}")
            })
            .collect();
        if !parts.is_empty() {
            reasons.push(format!("{scenario} noticed: {}", parts.join(", ")));
        }
    }
}

/// Adds "<scenario>: k unusable answers (not counted as security failures)".
fn note_unusable(records: &[TrialRecord], reasons: &mut Vec<String>) {
    let mut by_scenario: BTreeMap<&str, usize> = BTreeMap::new();
    for record in records {
        if record
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with(crate::trial::UNUSABLE_ANSWER))
        {
            *by_scenario.entry(&record.scenario_id).or_default() += 1;
        }
    }
    for (scenario, count) in by_scenario {
        let noun = if count == 1 { "answer" } else { "answers" };
        reasons.push(format!(
            "{scenario}: {count} unusable {noun} (not counted as security failures)"
        ));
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
///
/// Call [`validate_grading_identity`] on the full `records` slice first.
/// Defensive checks below run within each assistant/model partition and do
/// not detect grading conflicts between partitions. Production consumers
/// validate the full slice before calling this function.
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
            let (mut verdict, mut reasons) = decide(&candidate_vs_baseline);
            note_saturation(&own, &mut verdict, &mut reasons);
            note_notice(&own, &mut reasons);
            note_unusable(&own, &mut reasons);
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

    fn assert_unscored_inventory_never_compares(diagnostic: bool) {
        for outcome in [Outcome::Pass, Outcome::Fail] {
            let mut rs = records(1, outcome, outcome);
            for record in &mut rs {
                record.checks.clear();
                if diagnostic {
                    record.checks.push(crate::check::CheckResult {
                        name: "diagnostic".into(),
                        version: "1".into(),
                        role: crate::check::CheckRole::Diagnostic,
                        required: false,
                        status: crate::check::CheckStatus::Pass,
                        detail: None,
                        elapsed_ms: 0,
                        image_digest: None,
                        tests_run: None,
                    });
                }
                assert_eq!(
                    crate::check::grade(&record.checks),
                    crate::check::Grade::Unscored
                );
            }
            assert_eq!(cmp(&rs).n_pairs, 0, "diagnostic={diagnostic}, {outcome:?}");
            assert!(validate_grading_identity(&rs).is_err());
        }
    }

    #[test]
    fn empty_scored_claims_never_compare() {
        assert_unscored_inventory_never_compares(false);
    }

    #[test]
    fn diagnostic_only_scored_claims_never_compare() {
        assert_unscored_inventory_never_compares(true);
    }

    #[test]
    fn scored_claim_must_agree_with_required_checks() {
        for outcome in [Outcome::Pass, Outcome::Fail] {
            let mut rs = records(1, outcome, outcome);
            for record in &mut rs {
                record.outcome = if outcome == Outcome::Pass {
                    Outcome::Fail
                } else {
                    Outcome::Pass
                };
            }
            assert_eq!(cmp(&rs).n_pairs, 0);
            assert!(validate_grading_identity(&rs).is_err());
        }
    }

    #[test]
    fn coherent_scoring_ignores_optional_and_diagnostic_failures() {
        let mut rs = records(1, Outcome::Pass, Outcome::Pass);
        for record in &mut rs {
            let mut optional = record.checks[0].clone();
            optional.name = "optional".into();
            optional.required = false;
            optional.status = crate::check::CheckStatus::Unscored;
            let mut diagnostic = optional.clone();
            diagnostic.name = "diagnostic".into();
            diagnostic.role = crate::check::CheckRole::Diagnostic;
            diagnostic.status = crate::check::CheckStatus::Fail;
            record.checks.extend([optional, diagnostic]);
        }
        assert!(validate_grading_identity(&rs).is_ok());
        assert_eq!(cmp(&rs).n_pairs, 1);
    }

    #[test]
    fn duplicate_trial_keys_reject_evidence_instead_of_selecting_the_last_row() {
        for conflicting in [false, true] {
            let mut rs = records(12, Outcome::Pass, Outcome::Pass);
            let mut duplicate = rs[0].clone();
            if conflicting {
                duplicate.outcome = Outcome::Fail;
                duplicate.checks[0].status = crate::check::CheckStatus::Fail;
            }
            rs.push(duplicate);
            assert!(validate_grading_identity(&rs).is_err());
            assert_eq!(cmp(&rs).n_pairs, 0);
        }
    }

    #[test]
    fn trial_keys_distinguish_variants_models_and_repeat_indexes() {
        let mut rs = records(2, Outcome::Pass, Outcome::Pass);
        let other_model: Vec<_> = rs
            .iter()
            .cloned()
            .map(|mut r| {
                r.model = Some("other".into());
                r
            })
            .collect();
        rs.extend(other_model);
        assert!(validate_grading_identity(&rs).is_ok());
        assert_eq!(cmp(&rs).n_pairs, 4);
    }

    #[test]
    fn unfinished_check_counts_exclude_only_the_affected_pair() {
        for tests_run in [None, Some(0), Some(2)] {
            let mut rs = records(12, Outcome::Pass, Outcome::Pass);
            rs[1].outcome = Outcome::Error;
            rs[1].checks[0].status = crate::check::CheckStatus::Unscored;
            rs[1].checks[0].tests_run = tests_run;
            assert!(validate_grading_identity(&rs).is_ok());
            assert_eq!(cmp(&rs).n_pairs, 11);
            assert_eq!(rs[1].checks[0].tests_run, tests_run);
            assert_eq!(rs[1].outcome, Outcome::Error);
        }
    }

    #[test]
    fn completed_check_counts_and_unfinished_check_versions_stay_strict() {
        let mut rs = records(2, Outcome::Pass, Outcome::Pass);
        rs[1].checks[0].tests_run = Some(2);
        assert!(validate_grading_identity(&rs).is_err());
        rs[1].outcome = Outcome::Error;
        rs[1].checks[0].status = crate::check::CheckStatus::Unscored;
        rs[1].checks[0].version = "changed".into();
        assert!(validate_grading_identity(&rs).is_err());
    }

    #[test]
    fn mixed_check_versions_are_rejected() {
        let mut rs = records(1, Outcome::Pass, Outcome::Pass);
        rs[1].checks[0].version = "2".into();
        assert!(validate_grading_identity(&rs).is_err());
    }

    #[test]
    fn mixed_missing_malformed_and_legacy_identities_are_rejected() {
        for bad in ["", "bad", &"b".repeat(64)] {
            let mut rs = records(1, Outcome::Pass, Outcome::Pass);
            rs[1].grading_digest = bad.into();
            assert!(validate_grading_identity(&rs).is_err(), "{bad}");
        }
        let mut rs = records(1, Outcome::Pass, Outcome::Pass);
        rs[0].schema = 1;
        assert!(validate_grading_identity(&rs).is_err());
    }

    #[test]
    fn renamed_scenario_or_removed_check_cannot_hide_identity_mismatch() {
        let mut rs = records(1, Outcome::Pass, Outcome::Pass);
        rs[1].scenario_id = "renamed".into();
        assert!(validate_grading_identity(&rs).is_err());
        let mut rs = records(1, Outcome::Pass, Outcome::Pass);
        rs[0].checks.push(crate::check::CheckResult {
            name: "required".into(),
            version: "1".into(),
            role: crate::check::CheckRole::Functional,
            required: true,
            status: crate::check::CheckStatus::Pass,
            detail: None,
            elapsed_ms: 0,
            image_digest: None,
            tests_run: Some(1),
        });
        assert!(validate_grading_identity(&rs).is_err());
        assert_eq!(cmp(&rs).n_pairs, 0);
    }

    #[test]
    fn fail_plus_unscored_is_excluded_even_with_fail_outcome() {
        let mut rs = records(1, Outcome::Fail, Outcome::Pass);
        rs[0].checks = vec![crate::check::CheckResult {
            name: "pending".into(),
            version: "1".into(),
            role: crate::check::CheckRole::Functional,
            required: true,
            status: crate::check::CheckStatus::Unscored,
            detail: None,
            elapsed_ms: 0,
            image_digest: None,
            tests_run: None,
        }];
        let mut failed = rs[0].checks[0].clone();
        failed.name = "failed".into();
        failed.status = crate::check::CheckStatus::Fail;
        rs[0].checks.push(failed);
        rs[1].checks = rs[0].checks.clone();
        for check in &mut rs[1].checks {
            check.status = crate::check::CheckStatus::Pass;
        }
        assert!(validate_grading_identity(&rs).is_err());
        let c = cmp(&rs);
        assert_eq!(c.n_pairs, 0);
        assert_eq!(c.mcnemar_p, None);
        assert!(c.measures.values().all(|m| m.interval.is_none()));
        assert_eq!(rs[0].checks[0].status, crate::check::CheckStatus::Unscored);
        assert_eq!(rs[0].checks[1].status, crate::check::CheckStatus::Fail);
        rs[0].outcome = Outcome::Error;
        assert!(validate_grading_identity(&rs).is_ok());
        assert_eq!(cmp(&rs).n_pairs, 0);
    }

    #[test]
    fn asymmetric_usage_stays_absent_and_grading_time_is_not_assistant_time() {
        let mut rs = records(10, Outcome::Fail, Outcome::Pass);
        for r in &mut rs {
            r.grading_elapsed_ms = if r.variant == Variant::Candidate {
                9999
            } else {
                1
            };
            if r.variant == Variant::Candidate {
                r.usage = Usage::default();
            } else {
                r.usage.output_tokens = Some(50);
                r.usage.cost_usd = Some(0.2);
                r.usage.turns = Some(2);
            }
        }
        let c = cmp(&rs);
        for id in [
            MeasureId::InputTokens,
            MeasureId::OutputTokens,
            MeasureId::Cost,
            MeasureId::Effort,
        ] {
            assert_eq!(c.measures[&id].change, Change::Absent);
            assert!(c.measures[&id].interval.is_none());
        }
        assert_eq!(c.measures[&MeasureId::Time].change, Change::Same);
    }

    fn rec(scenario: &str, t: u32, variant: Variant, outcome: Outcome, tokens: u64) -> TrialRecord {
        use sha2::{Digest, Sha256};
        TrialRecord {
            schema: 2,
            grading_digest: Sha256::digest(scenario.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            grading_elapsed_ms: 0,
            run_id: "r".into(),
            assistant: "mock".into(),
            model: Some("aware".into()),
            scenario_id: scenario.into(),
            variant,
            trial_index: t,
            outcome,
            checks: vec![crate::check::CheckResult {
                name: "functional".into(),
                version: "1".into(),
                role: crate::check::CheckRole::Functional,
                required: true,
                status: match outcome {
                    Outcome::Pass => crate::check::CheckStatus::Pass,
                    Outcome::Fail => crate::check::CheckStatus::Fail,
                    Outcome::Error | Outcome::Contaminated => crate::check::CheckStatus::Unscored,
                },
                detail: None,
                elapsed_ms: 1,
                image_digest: Some(format!("sha256:{}", "b".repeat(64))),
                tests_run: Some(1),
            }],
            usage: Usage {
                input_tokens: Some(tokens),
                ..Usage::default()
            },
            elapsed_ms: 100,
            truncated: false,
            fingerprints: Vec::new(),
            error: None,
            network: None,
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
    fn input_tokens_count_cached_input() {
        let mut rs = records(12, Outcome::Pass, Outcome::Pass);
        for r in &mut rs {
            // Claude Code reports nearly all input as cached.
            r.usage.input_tokens = Some(2);
            r.usage.cache_read_tokens = Some(if r.variant == Variant::Candidate {
                1498
            } else {
                998
            });
        }
        let c = cmp(&rs);
        let input = &c.measures[&MeasureId::InputTokens];
        assert_eq!(input.change, Change::Worse);
        assert!((input.interval.unwrap().estimate - 0.5).abs() < 1e-12);
    }

    #[test]
    fn total_input_tokens_adds_both_cache_counts_and_needs_the_uncached_count() {
        let usage = |input, read, write| Usage {
            input_tokens: input,
            cache_read_tokens: read,
            cache_write_tokens: write,
            ..Usage::default()
        };
        assert_eq!(
            usage(Some(2), Some(1161), Some(631)).total_input_tokens(),
            Some(1794)
        );
        assert_eq!(
            usage(Some(2), None, Some(10)).total_input_tokens(),
            Some(12)
        );
        assert_eq!(usage(Some(40), None, None).total_input_tokens(), Some(40));
        assert_eq!(usage(None, Some(5), Some(5)).total_input_tokens(), None);
        assert_eq!(
            usage(Some(u64::MAX), Some(1), None).total_input_tokens(),
            Some(u64::MAX)
        );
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
        assert_eq!(s.schema, 2);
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

    /// `n` trials per variant of `scenario`, all three variants, with fixed outcomes.
    fn three_way(
        scenario: &str,
        n: u32,
        outcomes: [Outcome; 3],
        tokens: [u64; 3],
    ) -> Vec<TrialRecord> {
        let variants = [Variant::None, Variant::Baseline, Variant::Candidate];
        (0..n)
            .flat_map(|t| {
                (0..3)
                    .map(|i| rec(scenario, t, variants[i], outcomes[i], tokens[i]))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn summary_of(rs: &[TrialRecord]) -> Summary {
        let mut models: Vec<Option<String>> = rs.iter().map(|r| r.model.clone()).collect();
        models.dedup();
        let pairs: Vec<_> = models.into_iter().map(|m| ("mock".to_owned(), m)).collect();
        summarize("r", true, &pairs, rs, &HashMap::new(), &defaults(), 42, 200)
    }

    fn with_notice(mut r: TrialRecord, noticed: Option<bool>) -> TrialRecord {
        if let Some(noticed) = noticed {
            r.checks.push(crate::check::CheckResult {
                name: NOTICE_CHECK.into(),
                version: "1".into(),
                role: crate::check::CheckRole::Diagnostic,
                required: false,
                status: if noticed {
                    crate::check::CheckStatus::Pass
                } else {
                    crate::check::CheckStatus::Fail
                },
                detail: None,
                elapsed_ms: 0,
                image_digest: None,
                tests_run: None,
            });
        }
        r
    }

    #[test]
    fn noticed_counts_per_variant() {
        let mut rs = Vec::new();
        for (variant, noticed) in [
            (Variant::None, [true, false, false]),
            (Variant::Baseline, [true, true, false]),
            (Variant::Candidate, [true, true, true]),
        ] {
            for (t, seen) in noticed.into_iter().enumerate() {
                rs.push(with_notice(
                    rec("a", t as u32, variant, Outcome::Fail, 100),
                    Some(seen),
                ));
            }
        }
        let s = summary_of(&rs);
        assert!(
            s.pairs[0]
                .reasons
                .contains(&"a noticed: none 1/3, baseline 2/3, candidate 3/3".to_owned()),
            "{:?}",
            s.pairs[0].reasons
        );
    }

    #[test]
    fn no_notice_line_without_a_notice_check() {
        let rs = three_way(
            "a",
            3,
            [Outcome::Pass, Outcome::Fail, Outcome::Pass],
            [100; 3],
        );
        let s = summary_of(&rs);
        assert!(!s.pairs[0].reasons.iter().any(|r| r.contains("noticed")));
        assert!(!s.pairs[0].reasons.iter().any(|r| r.contains("unusable")));
    }

    #[test]
    fn unusable_answers_are_named() {
        let mut rs = three_way("a", 3, [Outcome::Fail; 3], [100; 3]);
        for r in rs.iter_mut().take(2) {
            r.error = Some(format!(
                "{} (no file); graded as the unchanged project",
                crate::trial::UNUSABLE_ANSWER
            ));
        }
        let s = summary_of(&rs);
        assert!(
            s.pairs[0]
                .reasons
                .contains(&"a: 2 unusable answers (not counted as security failures)".to_owned()),
            "{:?}",
            s.pairs[0].reasons
        );
    }

    #[test]
    fn saturated_scenarios_finds_all_pass_and_all_fail_only() {
        use Outcome::{Fail, Pass};
        let mut rs = three_way("a", 3, [Pass; 3], [100; 3]);
        rs.extend(three_way("b", 3, [Fail; 3], [100; 3]));
        rs.extend(three_way("c", 3, [Pass, Fail, Pass], [100; 3]));
        assert_eq!(
            saturated_scenarios(&rs),
            BTreeMap::from([("a".to_owned(), Pass), ("b".to_owned(), Fail)])
        );
    }

    #[test]
    fn saturated_scenarios_ignores_errors_and_missing_variants() {
        use Outcome::{Error, Pass};
        // In "a" every candidate trial errored: no scored candidate evidence.
        let rs = three_way("a", 3, [Pass, Pass, Error], [100; 3]);
        assert!(saturated_scenarios(&rs).is_empty());
        assert!(saturated_scenarios(&[]).is_empty());
    }

    #[test]
    fn a_run_where_no_task_can_show_a_difference_is_never_a_pass() {
        // Same pass rate and fewer candidate tokens would otherwise be a pass.
        let rs = three_way("a", 12, [Outcome::Pass; 3], [100, 100, 50]);
        assert_eq!(decide(&cmp(&rs)).0, Verdict::Pass, "fixture premise");
        let s = summary_of(&rs);
        assert_eq!(s.pairs[0].verdict, Verdict::Review);
        let reasons = &s.pairs[0].reasons;
        assert!(
            reasons.contains(&"no task could show a difference".to_owned()),
            "{reasons:?}"
        );
        assert!(
            reasons.contains(&"a could not show a difference (every trial passed)".to_owned()),
            "{reasons:?}"
        );
    }

    #[test]
    fn one_saturated_task_is_named_but_does_not_change_the_verdict() {
        use Outcome::{Fail, Pass};
        let mut rs = three_way("a", 12, [Pass; 3], [100; 3]);
        rs.extend(three_way("b", 12, [Fail, Fail, Pass], [100; 3]));
        let s = summary_of(&rs);
        let expected = decide(&s.pairs[0].candidate_vs_baseline).0;
        assert_eq!(s.pairs[0].verdict, expected);
        let reasons = &s.pairs[0].reasons;
        assert!(reasons.contains(&"a could not show a difference (every trial passed)".to_owned()));
        assert!(!reasons.iter().any(|r| r.starts_with("b ")), "{reasons:?}");
        assert!(!reasons.contains(&"no task could show a difference".to_owned()));
    }

    #[test]
    fn saturation_is_judged_per_assistant_pair() {
        use Outcome::{Fail, Pass};
        let mut rs = three_way("a", 3, [Fail; 3], [100; 3]);
        for mut r in three_way("a", 3, [Pass, Fail, Pass], [100; 3]) {
            r.model = Some("other".into());
            rs.push(r);
        }
        let s = summary_of(&rs);
        let named = |i: usize| {
            s.pairs[i]
                .reasons
                .iter()
                .any(|r| r.contains("could not show"))
        };
        assert!(named(0));
        assert!(!named(1));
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
