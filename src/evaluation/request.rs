//! Pure validation before a backend may allocate execution resources.
use std::collections::BTreeSet;

use super::{EvaluationRequest, adapters, protocol};
use crate::assistant::{ImageSpec, StagedFile};
use crate::candidate::CandidateBundle;
use crate::check::CheckMethod;
use crate::error::BackendError;
use crate::pack::Scenario;
use protocol::CommandRequest;

/// Builds the request for one answer: the scenario's own trusted files plus the
/// tool's shipped scripts, and only the executable checks. Regex diagnostics
/// never run in a container. A recipe-pinned candidate image is replaced by
/// the exact image `resolved` holds for it.
pub(crate) fn from_scenario(
    scenario: &Scenario,
    candidate: CandidateBundle,
    resolved: &super::ResolvedImages,
) -> Result<EvaluationRequest, BackendError> {
    let mut evaluation = scenario
        .evaluation
        .clone()
        .ok_or_else(|| invalid("scenario has no independent check contract"))?;
    if let ImageSpec::Recipe { .. } = &evaluation.candidate_image {
        let image = resolved
            .get(&evaluation.candidate_image.identity())
            .ok_or_else(|| invalid("the candidate image was not checked against its recipe"))?;
        evaluation.candidate_image = ImageSpec::Pinned(image.clone());
    }
    let stage = |paths: &[String], script: (&str, &str)| -> Result<Vec<StagedFile>, BackendError> {
        let mut files = Vec::new();
        for path in paths {
            let contents = scenario
                .assets
                .get(path)
                .ok_or_else(|| invalid("a declared check file is missing"))?;
            files.push(StagedFile {
                rel_path: path.clone(),
                contents: contents.clone(),
            });
        }
        files.push(StagedFile {
            rel_path: script.0.into(),
            contents: script.1.as_bytes().to_vec(),
        });
        Ok(files)
    };
    let checker_files = stage(
        &evaluation.checker_files,
        (adapters::CHECK_PATH, adapters::CHECK_PY),
    )?;
    let driver_files = stage(
        &evaluation.driver_files,
        adapters::service(evaluation.runtime),
    )?;
    let checks = scenario
        .checks
        .iter()
        .filter(|check| matches!(check.method, CheckMethod::Command { .. }))
        .cloned()
        .collect();
    Ok(EvaluationRequest {
        scenario_id: scenario.id.clone(),
        grading_digest: scenario.grading_digest.clone(),
        candidate,
        evaluation,
        checks,
        checker_files,
        driver_files,
    })
}

pub(crate) struct Prepared {
    pub request: EvaluationRequest,
    pub messages: Vec<Vec<u8>>,
    pub checker_image: String,
    pub candidate_image: String,
}

fn invalid(reason: &'static str) -> BackendError {
    BackendError::Evaluation(reason)
}

fn paths_valid<'a>(
    files: impl Iterator<Item = &'a StagedFile>,
    max_files: usize,
    max_bytes: usize,
) -> bool {
    let mut total = 0usize;
    let mut paths = BTreeSet::new();
    for (index, file) in files.enumerate() {
        if index >= max_files {
            return false;
        }
        let path = &file.rel_path;
        if path.len() > 1024
            || path.contains(':')
            || path.chars().any(char::is_control)
            || crate::backend::check_rel_path(path).is_err()
            || path.split('/').any(|part| part.len() > 255)
            || !paths.insert(path.as_str())
            || file.contents.len() > 1_048_576
        {
            return false;
        }
        total = total.saturating_add(file.contents.len());
        if total > max_bytes {
            return false;
        }
    }
    for path in &paths {
        let mut parent = *path;
        while let Some((prefix, _)) = parent.rsplit_once('/') {
            if paths.contains(prefix) {
                return false;
            }
            parent = prefix;
        }
    }
    true
}

pub(crate) fn prepare_request(request: &EvaluationRequest) -> Result<Prepared, BackendError> {
    if !protocol::safe_id(&request.scenario_id)
        || !crate::verdict::valid_digest(&request.grading_digest)
        || request.evaluation.protocol != "contextaudit-check-v1"
        || request.checks.is_empty()
        || request.candidate.files.is_empty()
        || !paths_valid(request.candidate.files.iter(), 64, 4 * 1_048_576)
    {
        return Err(invalid("invalid evaluation input"));
    }
    protocol::encode_bounded(
        &(&request.evaluation, &request.checks),
        crate::pack::MAX_EVALUATION_BYTES,
    )
    .map_err(|_| invalid("evaluation metadata exceeds limit"))?;
    protocol::validate_argv(&request.evaluation.candidate_argv)
        .map_err(|_| invalid("invalid candidate command"))?;
    if !request
        .candidate
        .files
        .iter()
        .any(|f| f.rel_path == request.evaluation.target_file)
    {
        return Err(invalid("missing declared candidate target"));
    }
    let trusted = request.driver_files.iter().chain(&request.checker_files);
    if !paths_valid(
        trusted,
        crate::pack::MAX_PACK_FILES,
        crate::pack::MAX_PACK_BYTES as usize,
    ) {
        return Err(invalid("invalid trusted check assets"));
    }
    let candidate = request.candidate.files.iter().chain(&request.driver_files);
    if !paths_valid(
        candidate,
        64 + crate::pack::MAX_PACK_FILES,
        4 * 1_048_576 + crate::pack::MAX_PACK_BYTES as usize,
    ) {
        return Err(invalid("candidate and driver paths collide"));
    }
    // The tool's own scripts are always staged and are never declared by a
    // scenario; their bytes must be exactly the embedded, fingerprinted ones.
    // The candidate side gets exactly the service of the declared runtime.
    let (service_path, service_bytes) = adapters::service(request.evaluation.runtime);
    let all_reserved = [
        adapters::SERVICE_PATH,
        adapters::SERVICE_NODE_PATH,
        adapters::CHECK_PATH,
    ];
    if request
        .evaluation
        .driver_files
        .iter()
        .chain(&request.evaluation.checker_files)
        .any(|path| all_reserved.contains(&path.as_str()))
    {
        return Err(invalid("scenario declares a reserved file name"));
    }
    for (files, declared, reserved, embedded) in [
        (
            &request.driver_files,
            &request.evaluation.driver_files,
            service_path,
            service_bytes,
        ),
        (
            &request.checker_files,
            &request.evaluation.checker_files,
            adapters::CHECK_PATH,
            adapters::CHECK_PY,
        ),
    ] {
        if declared.iter().any(|path| path == reserved) {
            return Err(invalid("scenario declares a reserved file name"));
        }
        let mut expected: BTreeSet<_> = declared.iter().map(String::as_str).collect();
        let declared_count = expected.len();
        expected.insert(reserved);
        let actual: BTreeSet<_> = files.iter().map(|f| f.rel_path.as_str()).collect();
        if declared_count != declared.len() || expected != actual {
            return Err(invalid("undeclared or missing check assets"));
        }
        let shipped = files.iter().find(|f| f.rel_path == reserved);
        if shipped.is_none_or(|f| f.contents != embedded.as_bytes()) {
            return Err(invalid("shipped check script was altered"));
        }
    }
    let mut names = BTreeSet::new();
    let mut messages = Vec::new();
    for spec in &request.checks {
        if !names.insert(&spec.name) {
            return Err(invalid("duplicate check identity"));
        }
        let mut config = request
            .evaluation
            .check_config
            .get(&spec.name)
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if let crate::check::CheckMethod::PythonAst { rules } = &spec.method {
            if config.is_null() {
                config = serde_json::json!({});
            }
            let object = config
                .as_object_mut()
                .ok_or_else(|| invalid("invalid analysis configuration"))?;
            object.insert(
                "rules".into(),
                serde_json::to_value(rules).expect("rule IDs serialize"),
            );
        }
        messages.push(
            CommandRequest::new(spec, "candidate", config)
                .and_then(|request| request.encode())
                .map_err(|_| invalid("invalid checker request"))?,
        );
    }
    if request
        .evaluation
        .check_config
        .keys()
        .any(|name| !names.contains(name))
    {
        return Err(invalid("unknown check configuration"));
    }
    let image = |reference: &crate::assistant::ImageRef| -> Result<String, BackendError> {
        let value =
            serde_json::to_value(reference).map_err(|_| invalid("invalid image identity"))?;
        let parsed: crate::assistant::ImageRef =
            serde_json::from_value(value).map_err(|_| invalid("invalid image identity"))?;
        parsed
            .pinned_reference()
            .map_err(|_| invalid("invalid image identity"))
    };
    // Only an exact image runs; a recipe pin must have been resolved first.
    let ImageSpec::Pinned(candidate_image) = &request.evaluation.candidate_image else {
        return Err(invalid(
            "the candidate image was not checked against its recipe",
        ));
    };
    Ok(Prepared {
        request: request.clone(),
        messages,
        checker_image: image(&request.evaluation.checker_image)?,
        candidate_image: image(candidate_image)?,
    })
}
