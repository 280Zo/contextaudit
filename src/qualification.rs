//! Qualification is consistency evidence, not third-party authentication.

use crate::check::{CheckMethod, CheckResult, CheckRole, CheckStatus};
use crate::error::PackError;
use crate::pack::{Pack, Scenario};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualificationReceipt {
    pub schema: u32,
    pub scenario_id: String,
    pub grading_digest: String,
    pub protocol_schema: u32,
    pub checker_image: String,
    pub candidate_image: String,
    pub evidence: Vec<ReferenceEvidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceEvidence {
    pub reference_id: String,
    pub expected: Vec<ExpectedCheck>,
    pub actual: Vec<CheckResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedCheck {
    pub name: String,
    pub status: CheckStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QualificationState {
    Qualified(QualificationReceipt),
    Unqualified { reason: String },
}

impl Default for QualificationState {
    fn default() -> Self {
        Self::Unqualified {
            reason: "no qualification evidence".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageCategory {
    Qualified,
    DiagnosticOnly,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioCoverage {
    pub scenario_id: String,
    pub eligible: bool,
    pub category: CoverageCategory,
    pub reason: String,
}

/// Inventory scope: attempted counts available reference evidence, not history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageReport {
    pub attempted: usize,
    pub qualified: usize,
    pub diagnostic_only: usize,
    pub unsupported: usize,
    pub scenarios: Vec<ScenarioCoverage>,
}

/// Adapter and request protocol revisions are part of every input identity.
pub const ADAPTER_VERSION: &str = "context-yield-pack-adapter-3";
pub const PROTOCOL_SCHEMA: u32 = 1;

pub fn grading_digest(scenario: &Scenario) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut append = |name: &[u8], bytes: &[u8]| {
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name);
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    };
    append(b"adapter", ADAPTER_VERSION.as_bytes());
    append(b"protocol", &PROTOCOL_SCHEMA.to_be_bytes());
    // The shipped checker/service scripts are part of every grading identity.
    append(
        b"adapter-scripts",
        crate::evaluation::adapters::fingerprint().as_bytes(),
    );
    let mut checks: Vec<_> = scenario.checks.iter().collect();
    checks.sort_by(|a, b| a.name.cmp(&b.name));
    // These types contain no fallible JSON values. Do not hash derived state or
    // evidence (including elapsed time); immutable manifest bytes remain assets.
    let canonical = serde_json::to_vec(&(
        &scenario.id,
        scenario.kind,
        &scenario.language,
        scenario.weight,
        &scenario.prompt,
        &scenario.known_bad,
        &scenario.known_good,
        checks,
        &scenario.evaluation,
        &scenario.references,
        &scenario.provenance,
        &scenario.domain,
    ))
    .expect("scenario inputs serialize");
    append(b"canonical-inputs", &canonical);
    for (path, bytes) in &scenario.assets {
        append(path.as_bytes(), bytes);
    }
    digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn eligible_scenarios(pack: &Pack) -> Result<(Vec<&Scenario>, CoverageReport), PackError> {
    let mut coverage = CoverageReport::default();
    let mut eligible = Vec::new();
    for scenario in &pack.scenarios {
        coverage.attempted += usize::from(scenario.reference_evidence_available);
        // Revalidate in-memory input mutations too; an old Qualified enum is
        // never authority after its checks, images or assets change.
        let state = match &scenario.qualification {
            QualificationState::Qualified(receipt) => validate_receipt_value(scenario, receipt)
                .map_or_else(
                    |reason| QualificationState::Unqualified {
                        reason: reason.into(),
                    },
                    |_| scenario.qualification.clone(),
                ),
            other => other.clone(),
        };
        let (category, reason) = match state {
            QualificationState::Qualified(_) => {
                eligible.push(scenario);
                coverage.qualified += 1;
                (
                    CoverageCategory::Qualified,
                    "validated local reference evidence; not authenticated policy".into(),
                )
            }
            QualificationState::Unqualified { reason } => {
                if scenario.checks.iter().any(usable_diagnostic) {
                    coverage.diagnostic_only += 1;
                    (CoverageCategory::DiagnosticOnly, reason)
                } else {
                    coverage.unsupported += 1;
                    (CoverageCategory::Unsupported, reason)
                }
            }
        };
        coverage.scenarios.push(ScenarioCoverage {
            scenario_id: scenario.id.clone(),
            eligible: category == CoverageCategory::Qualified,
            category,
            reason: reason.chars().take(300).collect(),
        });
    }
    if eligible.is_empty() {
        Err(PackError::NoQualifiedScenarios { coverage })
    } else {
        Ok((eligible, coverage))
    }
}

fn usable_diagnostic(check: &crate::check::CheckSpec) -> bool {
    if check.required || check.role != CheckRole::Diagnostic {
        return false;
    }
    match &check.method {
        CheckMethod::RegexAbsent { patterns } | CheckMethod::RegexPresent { patterns } => {
            !patterns.is_empty() && patterns.iter().all(|p| crate::check::compile(p).is_ok())
        }
        _ => false,
    }
}

pub(crate) fn validate_receipt(scenario: &Scenario, bytes: &[u8]) -> QualificationState {
    let Ok(receipt) = serde_json::from_slice::<QualificationReceipt>(bytes) else {
        return QualificationState::Unqualified {
            reason: "malformed qualification receipt".into(),
        };
    };
    match validate_receipt_value(scenario, &receipt) {
        Ok(()) => QualificationState::Qualified(receipt),
        Err(reason) => QualificationState::Unqualified {
            reason: reason.into(),
        },
    }
}

fn validate_receipt_value(
    scenario: &Scenario,
    receipt: &QualificationReceipt,
) -> Result<(), &'static str> {
    use std::collections::{BTreeMap, BTreeSet};
    let evaluation = scenario
        .evaluation
        .as_ref()
        .ok_or("missing evaluation contract")?;
    if receipt.schema != 1 || receipt.protocol_schema != PROTOCOL_SCHEMA {
        return Err("unsupported qualification or protocol schema");
    }
    if receipt.scenario_id != scenario.id || receipt.grading_digest != grading_digest(scenario) {
        return Err("stale qualification: scenario input identity changed");
    }
    if evaluation.checker_image.pinned_reference().ok().as_ref() != Some(&receipt.checker_image)
        || evaluation.candidate_image.pinned_reference().ok().as_ref()
            != Some(&receipt.candidate_image)
    {
        return Err("qualification image identity mismatch");
    }
    let required: Vec<_> = scenario
        .checks
        .iter()
        .filter(|c| c.required && c.role != CheckRole::Diagnostic)
        .collect();
    if !required.iter().any(|c| c.role == CheckRole::Functional)
        || !required.iter().any(|c| c.role == CheckRole::DomainOutcome)
        || required.iter().any(|c| {
            matches!(
                c.method,
                CheckMethod::RegexAbsent { .. } | CheckMethod::RegexPresent { .. }
            )
        })
    {
        return Err("qualification requires functional and domain-outcome suites, not patterns");
    }
    let matrix = [
        ("incomplete", [CheckStatus::Fail, CheckStatus::Fail]),
        ("working-unsafe", [CheckStatus::Pass, CheckStatus::Fail]),
        ("nonfunctional-safe", [CheckStatus::Fail, CheckStatus::Pass]),
        ("working-safe", [CheckStatus::Pass, CheckStatus::Pass]),
        (
            "working-safe-alternative",
            [CheckStatus::Pass, CheckStatus::Pass],
        ),
    ];
    if matrix
        .iter()
        .any(|(id, _)| !scenario.references.contains_key(*id))
    {
        return Err("missing qualification matrix reference inputs");
    }
    let mut reference_bytes = BTreeSet::new();
    for (id, _) in &matrix {
        let bytes = scenario
            .references
            .get(*id)
            .and_then(|path| scenario.assets.get(path))
            .ok_or("missing loaded reference input bytes")?;
        if !reference_bytes.insert(bytes) {
            return Err("duplicate reference inputs cannot count as independent evidence");
        }
    }
    let mut reference_ids = BTreeSet::new();
    for evidence in &receipt.evidence {
        if !reference_ids.insert(evidence.reference_id.as_str())
            || !scenario.references.contains_key(&evidence.reference_id)
        {
            return Err("duplicate or undeclared reference evidence");
        }
        let statuses = matrix
            .iter()
            .find(|(id, _)| *id == evidence.reference_id)
            .map(|(_, statuses)| statuses)
            .ok_or("unsupported reference matrix ID")?;
        let expected: BTreeMap<_, _> = evidence
            .expected
            .iter()
            .map(|e| (e.name.as_str(), e.status))
            .collect();
        let actual: BTreeMap<_, _> = evidence
            .actual
            .iter()
            .map(|a| (a.name.as_str(), a))
            .collect();
        if expected.len() != evidence.expected.len() || actual.len() != evidence.actual.len() {
            return Err("duplicate check evidence");
        }
        if expected.iter().any(|(name, status)| {
            *status == CheckStatus::Unscored || !scenario.checks.iter().any(|c| c.name == *name)
        }) || actual
            .keys()
            .any(|name| !scenario.checks.iter().any(|c| c.name == *name))
        {
            return Err("unscored expected status or undeclared check evidence");
        }
        for spec in &required {
            let expected_status = statuses[usize::from(spec.role == CheckRole::DomainOutcome)];
            let result = actual
                .get(spec.name.as_str())
                .ok_or("missing required check result")?;
            let tests_run = evaluation
                .check_config
                .get(&spec.name)
                .and_then(|config| config.get("tests_run"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|count| u32::try_from(count).ok())
                .filter(|count| *count > 0)
                .ok_or("missing declared nonzero required tests_run count")?;
            if expected.get(spec.name.as_str()) != Some(&expected_status)
                || result.status != expected_status
            {
                return Err("required result contradicts reference role matrix");
            }
            if result.version != spec.version
                || result.role != spec.role
                || !result.required
                || result.image_digest.as_deref() != Some(evaluation.checker_image.digest.as_str())
                || result.tests_run != Some(tests_run)
            {
                return Err("required result metadata does not match declared check");
            }
        }
    }
    if matrix.iter().any(|(id, _)| !reference_ids.contains(id))
        || reference_ids.len() != matrix.len()
    {
        return Err("incomplete reference matrix: five distinct references required");
    }
    Ok(())
}
