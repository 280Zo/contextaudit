//! Explicit legacy inspection and current-evidence read boundaries.
//!
//! Envelopes are limited to 16 MiB each; JSONL is read incrementally with a
//! 4 MiB per-record limit. There is no whole-run byte limit. Returned typed
//! records still require memory proportional to the number of trials.
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use serde::{Deserialize, de::DeserializeOwned};

use super::{
    AssistantInfo, MANIFEST_FILE, Manifest, PackInfo, SCHEMA, SUMMARY_FILE, Settings, TRIALS_FILE,
    Variants, io_err,
};
use crate::assistant::Usage;
use crate::error::RunError;
use crate::trial::{Outcome, TrialRecord};
use crate::variant::Variant;
use crate::verdict::{Summary, valid_digest, validate_grading_identity};

pub const MAX_ENVELOPE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_RECORD_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
pub enum ReadRun {
    Legacy(LegacyRun),
    Current(CurrentRun),
}

#[derive(Debug)]
pub struct CurrentRun {
    pub manifest: Manifest,
    pub summary: Summary,
    pub trials: Vec<TrialRecord>,
}

/// Legacy evidence is intentionally not convertible to current TrialRecord.
#[derive(Debug)]
pub struct LegacyRun {
    pub manifest: LegacyManifest,
    pub summary: Summary,
    pub trials: Vec<LegacyTrial>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyManifest {
    pub schema: u32,
    pub tool_version: String,
    pub created_at: String,
    pub complete: bool,
    pub pack: PackInfo,
    pub variants: Variants,
    pub assistants: Vec<AssistantInfo>,
    pub settings: Settings,
    pub backend: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyTrial {
    pub schema: u32,
    pub run_id: String,
    pub assistant: String,
    pub model: Option<String>,
    pub scenario_id: String,
    pub variant: Variant,
    pub trial_index: u32,
    pub outcome: Outcome,
    pub checks: Vec<LegacyCheck>,
    pub usage: Usage,
    pub elapsed_ms: u64,
    pub truncated: bool,
    pub fingerprints: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyCheck {
    pub name: String,
    pub passed: bool,
    pub required: bool,
    pub detail: Option<String>,
}

// Deserialize directly from bytes twice, never through Value: both the probe
// and the typed DTO reject duplicate schema keys; DTOs reject identity-key
// duplicates too. Parser messages may contain input, so never propagate them.
#[derive(Deserialize)]
struct Schema {
    schema: u32,
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RunError> {
    serde_json::from_slice(bytes).map_err(|_| {
        RunError::Evidence(
            "malformed or incomplete artifact JSON (check required fields and duplicate keys)",
        )
    })
}

fn at(artifact: &'static str, record: usize) -> impl FnOnce(RunError) -> RunError {
    move |error| match error {
        RunError::Evidence(reason) => RunError::Artifact {
            artifact,
            record,
            reason,
        },
        other => other,
    }
}

fn version(bytes: &[u8]) -> Result<u32, RunError> {
    let schema = decode::<Schema>(bytes)?.schema;
    if !matches!(schema, 1 | SCHEMA) {
        return Err(RunError::Evidence(
            "unsupported artifact schema (supported: 1 legacy, 2 current)",
        ));
    }
    Ok(schema)
}

fn envelope(path: &Path) -> Result<Vec<u8>, RunError> {
    let file = File::open(path).map_err(io_err("read", path))?;
    let mut bytes = Vec::new();
    file.take(MAX_ENVELOPE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io_err("read", path))?;
    if bytes.len() as u64 > MAX_ENVELOPE_BYTES {
        return Err(RunError::Evidence("artifact envelope exceeds 16 MiB limit"));
    }
    Ok(bytes)
}

pub fn read_run(dir: &Path) -> Result<ReadRun, RunError> {
    let manifest_bytes = envelope(&dir.join(MANIFEST_FILE)).map_err(at(MANIFEST_FILE, 0))?;
    let schema = version(&manifest_bytes).map_err(at(MANIFEST_FILE, 0))?;
    let summary_bytes = envelope(&dir.join(SUMMARY_FILE)).map_err(at(SUMMARY_FILE, 0))?;
    if version(&summary_bytes).map_err(at(SUMMARY_FILE, 0))? != schema {
        return Err(RunError::Evidence("mixed manifest/summary schemas"));
    }
    let summary: Summary = decode(&summary_bytes).map_err(at(SUMMARY_FILE, 0))?;
    let path = dir.join(TRIALS_FILE);
    let mut reader = BufReader::new(File::open(&path).map_err(io_err("read", &path))?);
    let mut current = Vec::new();
    let mut legacy = Vec::new();
    let mut bytes = Vec::new();
    let mut record = 0;
    loop {
        bytes.clear();
        let count = reader
            .by_ref()
            .take(MAX_RECORD_BYTES + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(io_err("read", &path))?;
        if count == 0 {
            break;
        }
        record += 1;
        if count as u64 > MAX_RECORD_BYTES {
            return Err(at(TRIALS_FILE, record)(RunError::Evidence(
                "trial record exceeds 4 MiB limit",
            )));
        }
        if version(&bytes).map_err(at(TRIALS_FILE, record))? != schema {
            return Err(at(TRIALS_FILE, record)(RunError::Evidence(
                "mixed manifest/trial schemas",
            )));
        }
        if schema == SCHEMA {
            current.push(decode::<TrialRecord>(&bytes).map_err(at(TRIALS_FILE, record))?);
        } else {
            legacy.push(decode::<LegacyTrial>(&bytes).map_err(at(TRIALS_FILE, record))?);
        }
    }
    if schema == 1 {
        let manifest = decode(&manifest_bytes).map_err(at(MANIFEST_FILE, 0))?;
        if legacy.iter().any(|r| r.run_id != summary.run_id) {
            return Err(RunError::Evidence("mixed legacy run identities"));
        }
        return Ok(ReadRun::Legacy(LegacyRun {
            manifest,
            summary,
            trials: legacy,
        }));
    }
    let manifest: Manifest = decode(&manifest_bytes).map_err(at(MANIFEST_FILE, 0))?;
    validate_grading_identity(&current)?;
    validate_manifest_identity(&manifest, &current)?;
    if current.iter().any(|r| r.run_id != summary.run_id) {
        return Err(RunError::Evidence("mixed current run identities"));
    }
    Ok(ReadRun::Current(CurrentRun {
        manifest,
        summary,
        trials: current,
    }))
}

fn validate_manifest_identity(
    manifest: &Manifest,
    records: &[TrialRecord],
) -> Result<(), RunError> {
    let mut identities = std::collections::HashMap::new();
    let mut digests = std::collections::HashMap::new();
    for identity in &manifest.grading {
        if identity.scenario_id.is_empty()
            || !valid_digest(&identity.grading_digest)
            || identity.protocol_schema != crate::qualification::PROTOCOL_SCHEMA
            || !pinned_image(&identity.checker_image)
            || !candidate_image(
                &identity.candidate_image,
                identity.candidate_image_id.as_deref(),
            )
            || identities.insert(&identity.scenario_id, identity).is_some()
            || digests
                .insert(&identity.grading_digest, &identity.scenario_id)
                .is_some()
        {
            return Err(RunError::Evidence(
                "malformed, duplicate or unsupported manifest grading identity",
            ));
        }
    }
    for record in records {
        let scored_evidence = record.checks.iter().any(|check| {
            check.role != crate::check::CheckRole::Diagnostic
                && check.status != crate::check::CheckStatus::Unscored
        });
        if scored_evidence && !identities.contains_key(&record.scenario_id) {
            return Err(RunError::Evidence(
                "scored evaluator evidence requires a manifest grading declaration",
            ));
        }
        if digests
            .get(&record.grading_digest)
            .is_some_and(|scenario| *scenario != &record.scenario_id)
        {
            return Err(RunError::Evidence(
                "manifest/trial scenario identity mismatch",
            ));
        }
        if let Some(identity) = identities.get(&record.scenario_id) {
            if identity.grading_digest != record.grading_digest {
                return Err(RunError::Evidence(
                    "manifest/trial grading identity mismatch",
                ));
            }
            let digest = identity
                .checker_image
                .rsplit_once('@')
                .expect("checked pinned image")
                .1;
            if record.checks.iter().any(|c| {
                c.image_digest.as_deref().is_some_and(|d| d != digest)
                    || (c.role != crate::check::CheckRole::Diagnostic
                        && c.status != crate::check::CheckStatus::Unscored
                        && c.image_digest.as_deref() != Some(digest))
            }) {
                return Err(RunError::Evidence("manifest/trial checker image mismatch"));
            }
        }
    }
    Ok(())
}

/// A pinned candidate image (with no resolved ID), or a recipe identity whose
/// resolved image ID, if recorded, is a sha256 digest.
fn candidate_image(image: &str, id: Option<&str>) -> bool {
    let Some((name, recipe)) = image.split_once("#recipe=") else {
        return id.is_none() && pinned_image(image);
    };
    let parsed = serde_json::from_value::<crate::assistant::ImageSpec>(
        serde_json::json!({ "name": name, "recipe": recipe }),
    );
    parsed.ok().is_some_and(|spec| spec.identity() == image)
        && id.is_none_or(crate::assistant::is_sha256)
}

fn pinned_image(image: &str) -> bool {
    let Some((name, digest)) = image.split_once('@') else {
        return false;
    };
    // Reuse the existing strict ImageRef parser and canonical pinning rules.
    let parsed = serde_json::from_value::<crate::assistant::ImageRef>(
        serde_json::json!({ "name": name, "digest": digest }),
    );
    parsed
        .ok()
        .and_then(|reference| reference.pinned_reference().ok())
        .as_deref()
        == Some(image)
}
