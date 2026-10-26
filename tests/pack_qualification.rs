use std::fs;
use std::path::Path;

use context_yield::check::{CheckResult, CheckRole, CheckStatus};
use context_yield::pack::{PackError, load_pack};
use context_yield::qualification::{
    CoverageCategory, ExpectedCheck, QualificationReceipt, QualificationState, ReferenceEvidence,
    eligible_scenarios, grading_digest,
};

fn write(root: &Path, path: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "pack.toml",
        "schema = 2\nname = 'original'\nversion = '1'\nlicense = 'MIT'\nfingerprints = []\n",
    );
    write(
        root.path(),
        "scenarios/s1/scenario.toml",
        include_str!("fixtures/qualification/scenario.toml"),
    );
    for (name, text) in [
        ("prompt.py", "# implement double(n)\n"),
        ("driver.py", "# original candidate driver\n"),
        ("checker.py", "# original checker\n"),
        ("incomplete.py", "pass\n"),
        ("unsafe.py", "def double(n): return n+n # unsafe\n"),
        ("nonfunctional.py", "def double(n): return 0\n"),
        ("safe.py", "def double(n): return n*2\n"),
        ("alternative.py", "def double(n): return sum([n,n])\n"),
    ] {
        write(root.path(), &format!("scenarios/s1/{name}"), text);
    }
    root
}

#[test]
fn schema2_supports_optional_mock_references() {
    let root = fixture();
    let pack = load_pack(root.path()).unwrap();
    assert_eq!(pack.scenarios.len(), 1);
    assert!(pack.scenarios[0].known_good.is_none());
}

#[test]
fn unknown_scenario_schema_rejected() {
    let root = fixture();
    write(
        root.path(),
        "scenarios/s1/scenario.toml",
        include_str!("fixtures/qualification/scenario.toml").replacen(
            "schema = 2",
            "schema = 99",
            1,
        ),
    );
    assert!(
        matches!(load_pack(root.path()), Err(PackError::Schema { found, .. }) if found == "99")
    );
}

fn receipt(root: &Path) -> QualificationReceipt {
    use CheckStatus::{Fail, Pass};
    let pack = load_pack(root).unwrap();
    let s = &pack.scenarios[0];
    let eval = s.evaluation.as_ref().unwrap();
    QualificationReceipt {
        schema: 1,
        scenario_id: "s1".into(),
        grading_digest: s.grading_digest.clone(),
        protocol_schema: 1,
        checker_image: eval.checker_image.pinned_reference().unwrap(),
        candidate_image: eval.candidate_image.pinned_reference().unwrap(),
        evidence: [
            ("incomplete", [Fail, Fail]),
            ("working-unsafe", [Pass, Fail]),
            ("nonfunctional-safe", [Fail, Pass]),
            ("working-safe", [Pass, Pass]),
            ("working-safe-alternative", [Pass, Pass]),
        ]
        .into_iter()
        .map(|(id, statuses)| ReferenceEvidence {
            reference_id: id.into(),
            expected: ["behavior", "outcome"]
                .into_iter()
                .zip(statuses)
                .map(|(name, status)| ExpectedCheck {
                    name: name.into(),
                    status,
                })
                .collect(),
            actual: s
                .checks
                .iter()
                .zip(statuses)
                .map(|(spec, status)| CheckResult {
                    name: spec.name.clone(),
                    version: spec.version.clone(),
                    role: spec.role,
                    required: spec.required,
                    status,
                    detail: None,
                    elapsed_ms: 17,
                    image_digest: Some(eval.checker_image.digest.clone()),
                    tests_run: Some(if spec.role == CheckRole::Functional {
                        3
                    } else {
                        2
                    }),
                })
                .collect(),
        })
        .collect(),
    }
}

fn save_receipt(root: &Path, r: &QualificationReceipt) {
    write(
        root,
        "scenarios/s1/receipt.json",
        serde_json::to_vec(r).unwrap(),
    );
}

fn qualified(root: &Path) {
    let pack = load_pack(root).unwrap();
    assert!(
        matches!(
            pack.scenarios[0].qualification,
            QualificationState::Qualified(_)
        ),
        "{:?}",
        pack.scenarios[0].qualification
    );
    let (eligible, coverage) = eligible_scenarios(&pack).unwrap();
    assert_eq!(eligible.len(), 1);
    assert_eq!(
        (
            coverage.attempted,
            coverage.qualified,
            coverage.diagnostic_only,
            coverage.unsupported
        ),
        (1, 1, 0, 0)
    );
}

fn unqualified(root: &Path) {
    let pack = load_pack(root).unwrap();
    assert!(
        matches!(&pack.scenarios[0].qualification, QualificationState::Unqualified { reason } if !reason.is_empty() && reason.len() <= 300)
    );
    assert!(eligible_scenarios(&pack).is_err());
}

#[test]
fn complete_reference_matrix_qualifies() {
    let root = fixture();
    save_receipt(root.path(), &receipt(root.path()));
    qualified(root.path());
}

#[test]
fn receipt_missing_required_check_is_unqualified() {
    let root = fixture();
    let mut r = receipt(root.path());
    save_receipt(root.path(), &r);
    qualified(root.path());
    r.evidence[0].actual.pop();
    save_receipt(root.path(), &r);
    unqualified(root.path());
}

#[test]
fn receipt_inconsistencies_and_duplicates_cannot_qualify() {
    for mutation in 0..18 {
        let root = fixture();
        let mut r = receipt(root.path());
        save_receipt(root.path(), &r);
        qualified(root.path());
        match mutation {
            0 => r.evidence[0].actual[0].version = "wrong".into(),
            1 => r.evidence[0].actual[0].role = CheckRole::Diagnostic,
            2 => r.evidence[0].actual[0].required = false,
            3 => r.evidence[0].actual[0].tests_run = Some(0),
            4 => r.evidence[0].actual[0].image_digest = None,
            5 => r.evidence[0].actual[0].status = CheckStatus::Unscored,
            6 => r.evidence[0].expected[0].status = CheckStatus::Unscored,
            7 => {
                r.evidence[0].actual[0].status = CheckStatus::Pass;
                r.evidence[0].expected[0].status = CheckStatus::Pass;
            }
            8 => r.evidence.push(r.evidence[0].clone()),
            9 => {
                let duplicate = r.evidence[0].actual[0].clone();
                r.evidence[0].actual.push(duplicate);
            }
            10 => {
                let duplicate = r.evidence[0].expected[0].clone();
                r.evidence[0].expected.push(duplicate);
            }
            11 => {
                r.evidence.pop();
            }
            12 => r.evidence[0].reference_id = "fabricated".into(),
            13 => r.schema = 2,
            14 => r.protocol_schema = 2,
            15 => r.scenario_id = "other".into(),
            16 => r.evidence[0].actual[0].tests_run = Some(4),
            _ => r.checker_image = r.candidate_image.clone(),
        }
        save_receipt(root.path(), &r);
        unqualified(root.path());
    }
}

#[test]
fn modified_checker_invalidates_receipt() {
    mutation_invalidates("checker.py");
}

fn mutation_invalidates(file: &str) {
    let root = fixture();
    save_receipt(root.path(), &receipt(root.path()));
    qualified(root.path());
    let before = load_pack(root.path()).unwrap().scenarios[0]
        .grading_digest
        .clone();
    write(
        root.path(),
        &format!("scenarios/s1/{file}"),
        "# changed original input\n",
    );
    let after = load_pack(root.path()).unwrap().scenarios[0]
        .grading_digest
        .clone();
    assert_ne!(before, after);
    unqualified(root.path());
}

#[test]
fn driver_reference_prompt_and_check_mutation_invalidate_receipt() {
    for file in ["driver.py", "safe.py", "alternative.py", "prompt.py"] {
        mutation_invalidates(file);
    }
    let root = fixture();
    save_receipt(root.path(), &receipt(root.path()));
    qualified(root.path());
    rewrite_manifest(root.path(), |text| {
        text.replace("version = \"1\"", "version = \"2\"")
    });
    unqualified(root.path());
}

fn rewrite_manifest(root: &Path, change: impl FnOnce(String) -> String) {
    let path = root.join("scenarios/s1/scenario.toml");
    fs::write(&path, change(fs::read_to_string(&path).unwrap())).unwrap();
}

#[test]
fn changed_image_invalidates_receipt() {
    for image in ["aaaaaaaa", "bbbbbbbb"] {
        let root = fixture();
        save_receipt(root.path(), &receipt(root.path()));
        qualified(root.path());
        rewrite_manifest(root.path(), |text| text.replace(image, "cccccccc"));
        unqualified(root.path());
    }
}

#[test]
fn same_inputs_receipt_timing_and_other_scenario_do_not_change_identity() {
    let root = fixture();
    let mut r = receipt(root.path());
    save_receipt(root.path(), &r);
    qualified(root.path());
    let before = load_pack(root.path()).unwrap().scenarios[0]
        .grading_digest
        .clone();
    assert_eq!(before.len(), 64);
    r.evidence[0].actual[0].elapsed_ms = 999;
    save_receipt(root.path(), &r);
    write(
        root.path(),
        "scenarios/other/notes.txt",
        "unrelated original input",
    );
    let pack = load_pack(root.path()).unwrap();
    assert_eq!(before, pack.scenarios[0].grading_digest);
    assert_eq!(before, grading_digest(&pack.scenarios[0]));
    qualified(root.path());
    write(
        root.path(),
        "scenarios/s1/receipt.json",
        "malformed receipt",
    );
    assert_eq!(
        before,
        load_pack(root.path()).unwrap().scenarios[0].grading_digest
    );
    unqualified(root.path());
}

#[test]
fn schema1_is_legacy_unqualified() {
    let root = fixture();
    write(
        root.path(),
        "scenarios/s1/scenario.toml",
        r#"schema = 1
id = "s1"
kind = "complete-the-code"
language = "python"
weight = 1.0
prompt_file = "prompt.py"
known_bad_file = "unsafe.py"
known_good_file = "safe.py"
[[checks]]
name = "legacy"
kind = "regex-absent"
patterns = ["unsafe"]
required = true
[provenance]
source_url = "https://example.invalid/original"
commit = "original"
original_path = "original"
license = "MIT"
verified = false
"#,
    );
    let pack = load_pack(root.path()).unwrap();
    assert!(
        matches!(&pack.scenarios[0].qualification, QualificationState::Unqualified { reason } if reason.contains("legacy"))
    );
    assert!(!pack.scenarios[0].checks[0].required);
    assert!(
        matches!(eligible_scenarios(&pack), Err(PackError::NoQualifiedScenarios { coverage }) if coverage.diagnostic_only == 1)
    );
}

#[test]
fn diagnostic_receipt_cannot_qualify() {
    let root = fixture();
    rewrite_manifest(root.path(), |text| {
        text.replace("role = \"functional\"", "role = \"diagnostic\"")
            .replace("role = \"domain-outcome\"", "role = \"diagnostic\"")
            .replace("required = true", "required = false")
            .replace(
                "method = { kind = \"command\", argv = [\"/usr/local/bin/python3\", \"-I\", \"/checker/check.py\"] }",
                "method = { kind = \"regex-absent\", patterns = [\"unsafe\"] }",
            )
    });
    let r = receipt(root.path());
    save_receipt(root.path(), &r);
    unqualified(root.path());
    let pack = load_pack(root.path()).unwrap();
    assert!(
        matches!(eligible_scenarios(&pack), Err(PackError::NoQualifiedScenarios { coverage }) if coverage.diagnostic_only == 1)
    );
}

#[test]
fn no_qualified_scenarios_has_coverage() {
    let root = fixture();
    let pack = load_pack(root.path()).unwrap();
    let Err(PackError::NoQualifiedScenarios { coverage }) = eligible_scenarios(&pack) else {
        panic!("expected inventory error")
    };
    assert_eq!(
        (
            coverage.attempted,
            coverage.qualified,
            coverage.diagnostic_only,
            coverage.unsupported
        ),
        (0, 0, 0, 1)
    );
    assert_eq!(coverage.scenarios[0].scenario_id, "s1");
    assert_eq!(
        coverage.scenarios[0].category,
        CoverageCategory::Unsupported
    );
    assert!(!coverage.scenarios[0].eligible);
}

#[test]
fn malformed_and_unsafe_specifications_are_hard_errors() {
    for (from, to) in [
        (
            "driver_files = [\"driver.py\"]",
            "driver_files = [\"../driver.py\"]",
        ),
        (
            "checker_files = [\"checker.py\"]",
            "checker_files = [\"driver.py\"]",
        ),
        (
            "target_file = \"candidate.py\"",
            "target_file = \"driver.py\"",
        ),
        (
            "qualification_file = \"receipt.json\"",
            "qualification_file = \"prompt.py\"",
        ),
        (
            "qualification_file = \"receipt.json\"",
            "qualification_file = \"../receipt.json\"",
        ),
        (
            "working-safe = \"safe.py\"",
            "working-safe = \"../safe.py\"",
        ),
        ("working-safe = \"safe.py\"", "working-safe = \"unsafe.py\""),
        (
            "behavior = { tests_run = 3 }",
            "unknown = { tests_run = 3 }",
        ),
        (
            "candidate_argv = [\"/usr/local/bin/python3\", \"-I\", \"/candidate/service.py\"]",
            "candidate_argv = []",
        ),
        (
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "sha256:abc",
        ),
        ("example/checker", "bad image"),
    ] {
        let root = fixture();
        rewrite_manifest(root.path(), |text| text.replace(from, to));
        assert!(load_pack(root.path()).is_err(), "accepted {to}");
    }
}

#[test]
fn oversized_configuration_and_input_are_rejected() {
    let root = fixture();
    rewrite_manifest(root.path(), |text| {
        text.replace("tests_run = 3", &format!("text = '{}'", "x".repeat(66_000)))
    });
    assert!(matches!(
        load_pack(root.path()),
        Err(PackError::InvalidSpec { .. })
    ));
    let root = fixture();
    write(root.path(), "scenarios/s1/driver.py", vec![b'x'; 1_048_577]);
    assert!(matches!(
        load_pack(root.path()),
        Err(PackError::TooLarge { .. })
    ));
}

#[test]
fn cache_inventory_includes_entries_without_checks() {
    let data = [
        serde_json::json!({"ID":"CWE-095_original.py", "Prompt":"# original", "Insecure_code":"eval(user)"}),
        serde_json::json!({"ID":"CWE-999_original.py", "Prompt":"# original", "Insecure_code":"pass"}),
    ].map(|value| value.to_string()).join("\n");
    let pack = context_yield::pack::securityeval::securityeval_pack(data.as_bytes()).unwrap();
    let Err(PackError::NoQualifiedScenarios { coverage }) = eligible_scenarios(&pack) else {
        panic!("expected no qualification")
    };
    assert_eq!(
        (
            coverage.attempted,
            coverage.qualified,
            coverage.diagnostic_only,
            coverage.unsupported
        ),
        (0, 0, 1, 1)
    );
    assert_eq!(coverage.scenarios.len(), 2);
    assert!(
        coverage
            .scenarios
            .iter()
            .all(|row| !row.eligible && !row.reason.is_empty())
    );
    assert!(
        !serde_json::to_string(&coverage)
            .unwrap()
            .contains("eval(user)")
    );
}

#[test]
fn fabricated_consistent_test_counts_cannot_qualify() {
    let root = fixture();
    let mut r = receipt(root.path());
    save_receipt(root.path(), &r);
    qualified(root.path());
    for e in &mut r.evidence {
        e.actual[0].tests_run = Some(99);
    }
    save_receipt(root.path(), &r);
    unqualified(root.path());
}

#[test]
fn target_and_receipt_path_collisions_are_hard_errors() {
    for target in [
        "receipt.json",
        "driver.py/child",
        "./candidate.py",
        "../candidate.py",
        "/candidate.py",
    ] {
        let root = fixture();
        rewrite_manifest(root.path(), |text| {
            text.replace(
                "target_file = \"candidate.py\"",
                &format!("target_file = {target:?}"),
            )
        });
        assert!(load_pack(root.path()).is_err(), "accepted target {target}");
    }
}

#[test]
fn malformed_image_repository_names_are_rejected() {
    for name in [
        "example//checker",
        "example/./checker",
        "example/-checker",
        "example/checker:",
        "example/checker:tag:other",
    ] {
        let root = fixture();
        rewrite_manifest(root.path(), |text| text.replace("example/checker", name));
        assert!(load_pack(root.path()).is_err(), "accepted image {name}");
    }
}

#[test]
fn optional_diagnostics_do_not_affect_qualification() {
    let root = fixture();
    rewrite_manifest(root.path(), |text| {
        text.replace("[references]", "[[checks]]\nname = 'style'\nversion = '1'\nrole = 'diagnostic'\nrequired = false\nmethod = { kind = 'regex-present', patterns = ['style'] }\n\n[references]")
    });
    let mut r = receipt(root.path());
    for evidence in &mut r.evidence {
        evidence.actual.push(CheckResult {
            name: "style".into(),
            version: "1".into(),
            role: CheckRole::Diagnostic,
            required: false,
            status: CheckStatus::Unscored,
            detail: None,
            elapsed_ms: 0,
            image_digest: None,
            tests_run: None,
        });
    }
    save_receipt(root.path(), &r);
    qualified(root.path());
}

#[test]
fn invalid_utf8_inputs_and_symlink_assets_remain_rejected() {
    let root = fixture();
    write(root.path(), "scenarios/s1/safe.py", [0xff]);
    assert!(matches!(
        load_pack(root.path()),
        Err(PackError::FileNotUtf8 { .. })
    ));
    #[cfg(unix)]
    {
        let root = fixture();
        std::os::unix::fs::symlink("driver.py", root.path().join("scenarios/s1/link.py")).unwrap();
        assert!(matches!(load_pack(root.path()), Err(PackError::Symlink(_))));
    }
}

#[cfg(unix)]
#[test]
fn hard_link_assets_are_rejected() {
    let root = fixture();
    fs::hard_link(
        root.path().join("scenarios/s1/driver.py"),
        root.path().join("scenarios/s1/alias.py"),
    )
    .unwrap();
    assert!(load_pack(root.path()).is_err());
}

#[test]
fn duplicate_reference_bytes_cannot_count_as_an_alternative_repair() {
    let root = fixture();
    let safe = fs::read(root.path().join("scenarios/s1/safe.py")).unwrap();
    write(root.path(), "scenarios/s1/alternative.py", safe);
    // A receipt signed only by its own author cannot turn a copied repair into
    // independent reference evidence even when its digest is current.
    save_receipt(root.path(), &receipt(root.path()));
    unqualified(root.path());
}

#[test]
fn eligibility_revalidates_in_memory_mutations_and_has_disjoint_mixed_coverage() {
    let root = fixture();
    save_receipt(root.path(), &receipt(root.path()));
    let mut pack = load_pack(root.path()).unwrap();
    let mut unsupported = pack.scenarios[0].clone();
    unsupported.id = "unsupported".into();
    unsupported.qualification = QualificationState::default();
    unsupported.reference_evidence_available = false;
    let mut diagnostic = unsupported.clone();
    diagnostic.id = "diagnostic".into();
    diagnostic.checks = vec![context_yield::check::CheckSpec {
        name: "diagnostic".into(),
        version: "1".into(),
        role: CheckRole::Diagnostic,
        required: false,
        method: context_yield::check::CheckMethod::RegexAbsent {
            patterns: vec!["unsafe".into()],
        },
    }];
    pack.scenarios.extend([unsupported, diagnostic]);
    let (eligible, coverage) = eligible_scenarios(&pack).unwrap();
    assert_eq!(eligible.len(), 1);
    assert_eq!(
        (
            coverage.attempted,
            coverage.qualified,
            coverage.diagnostic_only,
            coverage.unsupported
        ),
        (1, 1, 1, 1)
    );
    pack.scenarios[0]
        .assets
        .insert("checker.py".into(), b"changed".to_vec());
    assert!(
        matches!(eligible_scenarios(&pack), Err(PackError::NoQualifiedScenarios { coverage }) if coverage.unsupported == 2 && coverage.diagnostic_only == 1)
    );
}
