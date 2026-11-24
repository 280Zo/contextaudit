use contextaudit::artifacts::compat::{ReadRun, read_run};
use contextaudit::artifacts::{Manifest, TrialLog, write_json};
use contextaudit::trial::TrialRecord;

fn current() -> tempfile::TempDir {
    let mut manifest: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/artifacts-v1/manifest.json")).unwrap();
    manifest["schema"] = 2.into();
    manifest["coverage"] =
        serde_json::to_value(contextaudit::qualification::CoverageReport::default()).unwrap();
    manifest["grading"] = serde_json::json!([{
        "scenario_id": "s", "grading_digest": "a".repeat(64), "protocol_schema": 1,
        "checker_image": format!("checker@sha256:{}", "b".repeat(64)),
        "candidate_image": format!("candidate@sha256:{}", "c".repeat(64)),
    }]);
    let manifest: Manifest = serde_json::from_value(manifest).unwrap();
    let mut row: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/artifacts-v1/trials.jsonl")).unwrap();
    row["schema"] = 2.into();
    row["grading_digest"] = "a".repeat(64).into();
    row["grading_elapsed_ms"] = 7.into();
    row["checks"] = serde_json::json!([{
        "name": "functional", "version": "1", "role": "functional", "required": true,
        "status": "fail", "detail": null, "elapsed_ms": 1,
        "image_digest": format!("sha256:{}", "b".repeat(64)), "tests_run": 1,
    }]);
    let record: TrialRecord = serde_json::from_value(row).unwrap();
    let mut summary: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/artifacts-v1/summary.json")).unwrap();
    summary["schema"] = 2.into();
    let dir = tempfile::tempdir().unwrap();
    write_json(&dir.path().join("manifest.json"), &manifest).unwrap();
    write_json(&dir.path().join("summary.json"), &summary).unwrap();
    TrialLog::create(dir.path())
        .unwrap()
        .append(&record)
        .unwrap();
    dir
}

fn mutate(dir: &tempfile::TempDir, name: &str, f: impl FnOnce(&mut serde_json::Value)) {
    let path = dir.path().join(name);
    let mut value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    f(&mut value);
    std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn assert_unscored_inventory_rejected(diagnostic: bool) {
    for outcome in ["pass", "fail"] {
        let dir = current();
        mutate(&dir, "trials.jsonl", |v| {
            v["outcome"] = outcome.into();
            v["checks"] = if diagnostic {
                serde_json::json!([{
                    "name": "diagnostic", "version": "1", "role": "diagnostic", "required": false,
                    "status": "pass", "detail": null, "elapsed_ms": 1,
                    "image_digest": null, "tests_run": null,
                }])
            } else {
                serde_json::json!([])
            };
        });
        assert!(
            read_run(dir.path()).is_err(),
            "diagnostic={diagnostic} {outcome}"
        );
    }
}

#[test]
fn empty_scored_claims_are_rejected() {
    assert_unscored_inventory_rejected(false);
}

#[test]
fn diagnostic_only_scored_claims_are_rejected() {
    assert_unscored_inventory_rejected(true);
}

#[test]
fn scored_outcome_disagreement_is_rejected_not_reinterpreted() {
    for (outcome, status) in [("pass", "fail"), ("fail", "pass")] {
        let dir = current();
        mutate(&dir, "trials.jsonl", |v| {
            v["outcome"] = outcome.into();
            v["checks"][0]["status"] = status.into();
        });
        assert!(read_run(dir.path()).is_err());
    }
}

#[test]
fn scored_evidence_requires_a_manifest_grading_declaration() {
    for outcome in ["fail", "error", "contaminated"] {
        let dir = current();
        mutate(&dir, "manifest.json", |v| {
            v["grading"] = serde_json::json!([])
        });
        mutate(&dir, "trials.jsonl", |v| v["outcome"] = outcome.into());
        assert!(read_run(dir.path()).is_err(), "{outcome}");
    }
}

#[test]
fn partial_fail_plus_unscored_is_inspectable_only_without_a_scored_claim() {
    let dir = current();
    mutate(&dir, "trials.jsonl", |v| {
        let mut pending = v["checks"][0].clone();
        pending["name"] = "pending".into();
        pending["status"] = "unscored".into();
        pending["image_digest"] = serde_json::Value::Null;
        pending["tests_run"] = serde_json::Value::Null;
        v["checks"].as_array_mut().unwrap().push(pending);
    });
    assert!(read_run(dir.path()).is_err());
    mutate(&dir, "trials.jsonl", |v| v["outcome"] = "error".into());
    let ReadRun::Current(read) = read_run(dir.path()).unwrap() else {
        panic!("not current")
    };
    assert_eq!(read.trials[0].outcome, contextaudit::trial::Outcome::Error);
    assert_eq!(
        read.trials[0].checks[0].status,
        contextaudit::check::CheckStatus::Fail
    );
    assert_eq!(
        read.trials[0].checks[1].status,
        contextaudit::check::CheckStatus::Unscored
    );
}

#[test]
fn unknown_scored_scenario_cannot_bypass_declared_grading() {
    let dir = current();
    mutate(&dir, "trials.jsonl", |v| {
        v["scenario_id"] = "unknown".into();
        v["grading_digest"] = "d".repeat(64).into();
    });
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn scored_check_cannot_omit_its_checker_image_link() {
    let dir = current();
    mutate(&dir, "trials.jsonl", |v| {
        v["checks"][0]["image_digest"] = serde_json::Value::Null
    });
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn diagnostic_and_entirely_unscored_records_roundtrip_without_runtime_declaration() {
    for diagnostic in [true, false] {
        for outcome in ["error", "contaminated"] {
            let dir = current();
            mutate(&dir, "manifest.json", |v| {
                v["grading"] = serde_json::json!([])
            });
            mutate(&dir, "trials.jsonl", |v| {
                v["outcome"] = outcome.into();
                v["checks"][0]["image_digest"] = serde_json::Value::Null;
                if diagnostic {
                    v["checks"][0]["role"] = "diagnostic".into();
                    v["checks"][0]["required"] = false.into();
                } else {
                    v["checks"][0]["status"] = "unscored".into();
                }
            });
            let ReadRun::Current(read) = read_run(dir.path()).unwrap() else {
                panic!("not current")
            };
            assert!(read.manifest.grading.is_empty());
            assert_eq!(read.trials[0].checks.len(), 1);
        }
    }
}

#[test]
fn current_writer_roundtrip_has_one_schema_and_separate_timing_usage() {
    let dir = current();
    let text = std::fs::read_to_string(dir.path().join("trials.jsonl")).unwrap();
    assert_eq!(text.matches("\"schema\"").count(), 1);
    let ReadRun::Current(run) = read_run(dir.path()).unwrap() else {
        panic!("current read as legacy")
    };
    assert_eq!(run.manifest.schema, 2);
    assert_eq!(run.summary.schema, 2);
    assert_eq!(run.trials[0].elapsed_ms, 123);
    assert_eq!(run.trials[0].grading_elapsed_ms, 7);
    assert_eq!(run.trials[0].usage.input_tokens, None);
    assert_eq!(run.trials[0].usage.cost_usd, None);
    let serialized = serde_json::to_string(&run.trials[0]).unwrap();
    assert_eq!(serialized.matches("\"schema\"").count(), 1);
}

#[test]
fn a_record_without_network_evidence_serializes_exactly_as_before() {
    let dir = current();
    let ReadRun::Current(run) = read_run(dir.path()).unwrap() else {
        panic!("current read as legacy")
    };
    assert_eq!(run.trials[0].network, None);
    let serialized = serde_json::to_string(&run.trials[0]).unwrap();
    assert!(!serialized.contains("network"), "{serialized}");
}

#[test]
fn network_evidence_roundtrips_and_unknown_evidence_fields_are_rejected() {
    let dir = current();
    let path = dir.path().join("trials.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut row: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
    row["network"] = serde_json::json!({
        "allowed": {"api.example.test": 3},
        "refused": {"other.test": 1},
    });
    std::fs::write(&path, format!("{row}\n")).unwrap();
    let ReadRun::Current(run) = read_run(dir.path()).unwrap() else {
        panic!("current read as legacy")
    };
    let evidence = run.trials[0].network.as_ref().expect("evidence kept");
    assert_eq!(evidence.allowed["api.example.test"], 3);
    assert_eq!(evidence.refused["other.test"], 1);

    row["network"]["extra"] = 1.into();
    std::fs::write(&path, format!("{row}\n")).unwrap();
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn duplicate_trial_rows_are_rejected_instead_of_overwriting_pair_evidence() {
    let dir = current();
    let path = dir.path().join("trials.jsonl");
    let original = std::fs::read_to_string(&path).unwrap();
    std::fs::write(path, format!("{original}{original}")).unwrap();
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn incomplete_check_test_counts_remain_inspectable_with_completed_results() {
    let dir = current();
    let path = dir.path().join("trials.jsonl");
    let original = std::fs::read_to_string(&path).unwrap();
    let mut partial: TrialRecord = serde_json::from_str(&original).unwrap();
    partial.trial_index += 1;
    partial.outcome = contextaudit::trial::Outcome::Error;
    partial.checks[0].status = contextaudit::check::CheckStatus::Unscored;
    partial.checks[0].tests_run = Some(0);
    std::fs::write(
        path,
        format!("{original}{}\n", serde_json::to_string(&partial).unwrap()),
    )
    .unwrap();
    let ReadRun::Current(read) =
        read_run(dir.path()).expect("partial checks must not erase usable evidence")
    else {
        panic!("current run expected")
    };
    assert_eq!(read.trials.len(), 2);
    assert_eq!(read.trials[0].checks[0].tests_run, Some(1));
    assert_eq!(read.trials[1].checks[0].tests_run, Some(0));
    assert_eq!(read.trials[1].outcome, contextaudit::trial::Outcome::Error);
}

#[test]
fn unknown_and_mixed_versions_in_valid_artifacts_are_rejected() {
    for file in ["manifest.json", "summary.json", "trials.jsonl"] {
        for schema in [1, 3, 999] {
            let dir = current();
            mutate(&dir, file, |v| v["schema"] = schema.into());
            assert!(read_run(dir.path()).is_err(), "{file} {schema}");
        }
    }
}

#[test]
fn current_required_fields_are_never_default_filled() {
    for (file, fields) in [
        ("manifest.json", vec!["coverage", "grading"]),
        (
            "trials.jsonl",
            vec!["schema", "grading_digest", "grading_elapsed_ms"],
        ),
    ] {
        for field in fields {
            let dir = current();
            mutate(&dir, file, |v| {
                v.as_object_mut().unwrap().remove(field);
            });
            assert!(read_run(dir.path()).is_err(), "{file} {field}");
        }
    }
}

#[test]
fn duplicate_schema_and_identity_keys_are_rejected() {
    for (file, key, value) in [
        ("manifest.json", "schema", "2".to_owned()),
        ("summary.json", "schema", "2".to_owned()),
        ("trials.jsonl", "schema", "2".to_owned()),
        ("trials.jsonl", "scenario_id", "\"s\"".to_owned()),
        (
            "trials.jsonl",
            "grading_digest",
            format!("\"{}\"", "a".repeat(64)),
        ),
    ] {
        let dir = current();
        let path = dir.path().join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            path,
            text.replacen('{', &format!("{{\"{key}\":{value},"), 1),
        )
        .unwrap();
        assert!(read_run(dir.path()).is_err(), "{file} {key}");
    }
    let dir = current();
    let path = dir.path().join("manifest.json");
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "\"protocol_schema\": 1",
        "\"protocol_schema\": 1, \"protocol_schema\": 1",
    );
    std::fs::write(path, text).unwrap();
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn manifest_trial_mismatches_and_duplicate_identities_are_rejected() {
    for mode in 0..5 {
        let dir = current();
        mutate(&dir, "manifest.json", |v| match mode {
            0 => v["grading"][0]["grading_digest"] = "d".repeat(64).into(),
            1 => v["grading"][0]["protocol_schema"] = 99.into(),
            2 => v["grading"][0]["checker_image"] = "unpinned".into(),
            3 => {
                let identity = v["grading"][0].clone();
                v["grading"].as_array_mut().unwrap().push(identity);
            }
            _ => v["grading"][0]["grading_digest"] = "".into(),
        });
        assert!(read_run(dir.path()).is_err(), "mode {mode}");
    }
}

#[test]
fn renamed_trial_scenario_cannot_reuse_a_declared_manifest_digest() {
    let dir = current();
    mutate(&dir, "trials.jsonl", |v| {
        v["scenario_id"] = "renamed".into()
    });
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn malformed_input_errors_never_quote_content_or_unknown_fields() {
    for bad in [
        "{\"schema\":2,\"SECRET-CANDIDATE\":",
        "{\"schema\":\"SECRET-CANDIDATE\"}",
        "{\"schema\":2,\"SECRET-CANDIDATE\":true}",
    ] {
        let dir = current();
        std::fs::write(dir.path().join("trials.jsonl"), bad).unwrap();
        let error = read_run(dir.path()).unwrap_err();
        for message in [error.to_string(), format!("{error:?}")] {
            assert!(!message.contains("SECRET"));
            assert!(message.len() < 300);
        }
    }
}

#[test]
fn oversized_jsonl_record_is_rejected_with_bounded_error() {
    let dir = current();
    std::fs::write(
        dir.path().join("trials.jsonl"),
        vec![b' '; contextaudit::artifacts::compat::MAX_RECORD_BYTES as usize + 1],
    )
    .unwrap();
    assert!(
        read_run(dir.path())
            .unwrap_err()
            .to_string()
            .contains("4 MiB")
    );
}

#[test]
fn oversized_envelope_is_rejected_with_bounded_error() {
    let dir = current();
    std::fs::write(
        dir.path().join("manifest.json"),
        vec![b' '; contextaudit::artifacts::compat::MAX_ENVELOPE_BYTES as usize + 1],
    )
    .unwrap();
    assert!(
        read_run(dir.path())
            .unwrap_err()
            .to_string()
            .contains("16 MiB")
    );
}

#[test]
fn duplicate_check_identity_keys_and_manifest_image_mismatch_are_rejected() {
    let check = serde_json::json!({
        "name": "check", "version": "1", "role": "functional", "required": true,
        "status": "fail", "detail": null, "elapsed_ms": 3,
        "image_digest": format!("sha256:{}", "d".repeat(64)), "tests_run": 1,
    });
    let dir = current();
    mutate(&dir, "trials.jsonl", |v| {
        v["checks"] = serde_json::json!([check])
    });
    assert!(
        read_run(dir.path())
            .unwrap_err()
            .to_string()
            .contains("checker image mismatch")
    );
    let path = dir.path().join("trials.jsonl");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\"version\":\"1\"", "\"version\":\"1\",\"version\":\"1\"");
    std::fs::write(path, text).unwrap();
    assert!(
        read_run(dir.path())
            .unwrap_err()
            .to_string()
            .contains("malformed or incomplete")
    );
}

#[test]
fn mixed_trial_digests_are_rejected_even_with_same_manifest_identity() {
    let dir = current();
    let path = dir.path().join("trials.jsonl");
    let original = std::fs::read_to_string(&path).unwrap();
    let mut record: TrialRecord = serde_json::from_str(&original).unwrap();
    record.variant = contextaudit::variant::Variant::Candidate;
    record.grading_digest = "d".repeat(64);
    std::fs::write(
        path,
        format!("{original}{}\n", serde_json::to_string(&record).unwrap()),
    )
    .unwrap();
    assert!(
        read_run(dir.path())
            .unwrap_err()
            .to_string()
            .contains("mixed scenario grading digests")
    );
}

#[test]
fn invalid_row_error_locates_the_record_without_quoting_input() {
    let dir = current();
    let path = dir.path().join("trials.jsonl");
    let original = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        format!("{original}{{\"schema\":99,\"SECRET-CANDIDATE\":true}}\n"),
    )
    .unwrap();
    let message = read_run(dir.path()).unwrap_err().to_string();
    assert!(message.contains("trials.jsonl"));
    assert!(message.contains("record 2"));
    assert!(message.contains("supported: 1 legacy, 2 current"));
    assert!(!message.contains("SECRET"));
}

fn run(manifest: &str, row: &str, summary: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("manifest.json", manifest),
        ("trials.jsonl", row),
        ("summary.json", summary),
    ] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

#[test]
fn unknown_envelope_schema_is_rejected() {
    let dir = run(r#"{"schema":99}"#, "", r#"{"schema":99}"#);
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn mixed_row_schema_is_rejected() {
    let dir = run(r#"{"schema":2}"#, "{\"schema\":1}\n", r#"{"schema":2}"#);
    assert!(read_run(dir.path()).is_err());
}

#[test]
fn schema_one_remains_separate_boolean_evidence() {
    let dir = run(
        include_str!("fixtures/artifacts-v1/manifest.json"),
        include_str!("fixtures/artifacts-v1/trials.jsonl"),
        include_str!("fixtures/artifacts-v1/summary.json"),
    );
    let ReadRun::Legacy(legacy) = read_run(dir.path()).unwrap() else {
        panic!("legacy evidence was upgraded")
    };
    assert!(!legacy.trials[0].checks[0].passed);
    assert!(legacy.trials[0].checks[0].required);
}

#[test]
fn recipe_candidate_identities_are_accepted_and_malformed_ones_rejected() {
    let recipe = format!("sha256:{}", "d".repeat(64));
    let id = serde_json::json!(format!("sha256:{}", "e".repeat(64)));
    let good = serde_json::json!(format!("node-candidate:1#recipe={recipe}"));
    let pinned = serde_json::json!(format!("candidate@sha256:{}", "c".repeat(64)));
    for (image, image_id, ok) in [
        (good.clone(), Some(id.clone()), true),
        (good.clone(), None, true),
        (good.clone(), Some(serde_json::json!("sha256:abc")), false),
        (pinned.clone(), Some(id.clone()), false),
        (
            serde_json::json!(format!("node-candidate#recipe={recipe}")),
            Some(id.clone()),
            false,
        ),
        (
            serde_json::json!("node-candidate:1#recipe=sha256:abc"),
            None,
            false,
        ),
    ] {
        let dir = current();
        mutate(&dir, "manifest.json", |v| {
            v["grading"][0]["candidate_image"] = image.clone();
            if let Some(image_id) = &image_id {
                v["grading"][0]["candidate_image_id"] = image_id.clone();
            }
        });
        assert_eq!(read_run(dir.path()).is_ok(), ok, "{image} {image_id:?}");
    }
}
