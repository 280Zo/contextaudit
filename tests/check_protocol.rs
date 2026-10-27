use std::time::Duration;

use context_yield::backend::ExecResult;
use context_yield::check::{CheckMethod, CheckRole, CheckSpec, CheckStatus};
use context_yield::evaluation::CheckExecution;
use context_yield::evaluation::protocol::{
    CommandRequest, MAX_REQUEST_BYTES, MAX_STREAM_BYTES, decode_result, validate_argv,
    validate_check,
};
use serde_json::json;

fn spec() -> CheckSpec {
    CheckSpec {
        name: "functional".into(),
        version: "1".into(),
        role: CheckRole::Functional,
        required: true,
        method: CheckMethod::Command {
            argv: vec![
                "/usr/local/bin/python3".into(),
                "-I".into(),
                "/checker/check.py".into(),
            ],
        },
    }
}

fn response(status: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema": 1, "check_name": "functional", "check_version": "1",
        "status": status, "reason_code": "completed", "detail": null, "tests_run": 3,
    }))
    .unwrap()
}

fn execution(stdout: Vec<u8>) -> CheckExecution {
    CheckExecution {
        name: "functional".into(),
        version: "1".into(),
        image_digest: format!("sha256:{}", "a".repeat(64)),
        setup_error: None,
        exec: ExecResult {
            stdout,
            stderr: vec![],
            exit_code: Some(0),
            timed_out: false,
            truncated: false,
            elapsed: Duration::from_millis(12),
        },
    }
}

fn assert_unscored(spec: &CheckSpec, execution: &CheckExecution) {
    let result = decode_result(spec, execution);
    assert_eq!(result.status, CheckStatus::Unscored);
    let detail = result
        .detail
        .as_deref()
        .expect("unscored has an explanation");
    assert!(detail.len() <= 1024);
    assert!(!detail.contains("PRIVATE_SOURCE"));
    assert!(!detail.contains("PRIVATE_STDERR"));
}

#[test]
fn completed_pass_and_assertion_failure_keep_host_metadata() {
    for (status, expected) in [("pass", CheckStatus::Pass), ("fail", CheckStatus::Fail)] {
        let mut run = execution(response(status));
        run.exec.stderr = b"PRIVATE_STDERR".to_vec();
        let result = decode_result(&spec(), &run);
        assert_eq!(result.status, expected);
        assert_eq!(result.tests_run, Some(3));
        assert_eq!(result.name, "functional");
        assert_eq!(result.version, "1");
        assert_eq!(result.role, CheckRole::Functional);
        assert!(result.required);
        assert_eq!(
            result.image_digest.as_deref(),
            Some(run.image_digest.as_str())
        );
        assert_eq!(result.elapsed_ms, 12);
        assert!(!result.detail.unwrap().contains("PRIVATE_STDERR"));
    }
}

#[test]
fn a_setup_failure_is_unscored_even_with_a_valid_pass_response() {
    let mut run = execution(response("pass"));
    run.setup_error = Some("PRIVATE_SOURCE could not start".into());
    let result = decode_result(&spec(), &run);
    assert_eq!(result.status, CheckStatus::Unscored);
    assert_eq!(result.tests_run, None);
    let detail = result.detail.unwrap();
    assert!(detail.contains("setup"), "{detail}");
    assert!(!detail.contains("PRIVATE_SOURCE"), "{detail}");
}

#[test]
fn execution_failure_cannot_be_overridden_by_success_json() {
    for mode in 0..9 {
        let mut run = execution(response(if mode == 1 { "fail" } else { "pass" }));
        run.exec.stderr = b"PRIVATE_STDERR".to_vec();
        match mode {
            0 | 1 => run.exec.exit_code = Some(1),
            2 => run.exec.exit_code = None,
            3 => run.exec.timed_out = true,
            4 => run.exec.truncated = true,
            5 => run.exec.elapsed = Duration::from_millis(30_001),
            6 => run.name = "other".into(),
            7 => run.version = "2".into(),
            _ => run.image_digest = "PRIVATE_SOURCE".into(),
        }
        assert_unscored(&spec(), &run);
    }
}

#[test]
fn malformed_extra_duplicate_and_forged_response_fields_are_unscored() {
    let base = String::from_utf8(response("pass")).unwrap();
    for bytes in [
        b"PRIVATE_SOURCE".to_vec(),
        vec![0xff, 0xfe],
        format!("{base}\n{base}").into_bytes(),
        format!("PRIVATE_SOURCE\n{base}").into_bytes(),
        format!("{base}\nPRIVATE_SOURCE").into_bytes(),
        base.replacen('{', "{\"status\":\"fail\",", 1).into_bytes(),
        base.replacen('{', "{\"schema\":1,", 1).into_bytes(),
        base.replacen('{', "{\"check_name\":\"functional\",", 1)
            .into_bytes(),
        base.replacen('{', "{\"role\":\"diagnostic\",", 1)
            .into_bytes(),
        base.replacen('{', "{\"required\":false,", 1).into_bytes(),
        base.replacen('{', "{\"image_digest\":\"forged\",", 1)
            .into_bytes(),
        base.replacen('{', "{\"elapsed_ms\":0,", 1).into_bytes(),
    ] {
        assert_unscored(&spec(), &execution(bytes));
    }
    for (key, value) in [
        ("schema", json!(2)),
        ("check_name", json!("other")),
        ("check_version", json!("2")),
        ("status", json!("PRIVATE_SOURCE")),
        ("reason_code", json!("PRIVATE_SOURCE\n")),
        ("tests_run", json!(-1)),
        ("tests_run", json!(u64::from(u32::MAX) + 1)),
    ] {
        let mut body: serde_json::Value = serde_json::from_slice(&response("pass")).unwrap();
        body[key] = value;
        assert_unscored(&spec(), &execution(serde_json::to_vec(&body).unwrap()));
    }
}

#[test]
fn zero_tests_never_establishes_a_functional_or_domain_result() {
    for role in [CheckRole::Functional, CheckRole::DomainOutcome] {
        for status in ["pass", "fail"] {
            let mut check = spec();
            check.role = role;
            let mut body: serde_json::Value = serde_json::from_slice(&response(status)).unwrap();
            body["tests_run"] = 0.into();
            assert_unscored(&check, &execution(serde_json::to_vec(&body).unwrap()));
        }
    }
}

// Catches an unscored trial that cannot be diagnosed afterwards.
#[test]
fn an_unscored_result_keeps_its_reason_code_but_not_its_detail() {
    let mut body: serde_json::Value = serde_json::from_slice(&response("pass")).unwrap();
    body["status"] = "unscored".into();
    body["reason_code"] = "tests-errored".into();
    body["detail"] = "PRIVATE_SOURCE".into();
    let result = decode_result(&spec(), &execution(serde_json::to_vec(&body).unwrap()));
    assert_eq!(result.status, CheckStatus::Unscored);
    assert_eq!(
        result.detail.as_deref(),
        Some("checker reported an unscored result (tests-errored)")
    );
}

#[test]
fn ast_diagnostics_and_explicit_unscored_results_can_report_zero_tests() {
    let mut check = spec();
    check.role = CheckRole::Diagnostic;
    check.required = false;
    check.method = CheckMethod::PythonAst {
        rules: vec!["yaml-loader".into()],
    };
    let mut body: serde_json::Value = serde_json::from_slice(&response("pass")).unwrap();
    body["tests_run"] = 0.into();
    assert_eq!(
        decode_result(&check, &execution(serde_json::to_vec(&body).unwrap())).status,
        CheckStatus::Pass
    );
    body["status"] = "unscored".into();
    body["detail"] = "PRIVATE_SOURCE".into();
    let result = decode_result(&spec(), &execution(serde_json::to_vec(&body).unwrap()));
    assert_eq!(result.status, CheckStatus::Unscored);
    assert_eq!(result.tests_run, Some(0));
    assert!(!result.detail.unwrap().contains("PRIVATE_SOURCE"));
}

#[test]
fn stream_limits_count_all_bytes_including_json_and_whitespace() {
    let mut bytes = response("pass");
    bytes.resize(MAX_STREAM_BYTES, b' ');
    let mut run = execution(bytes);
    run.exec.stderr = vec![b'x'; MAX_STREAM_BYTES];
    assert_eq!(decode_result(&spec(), &run).status, CheckStatus::Pass);
    run.exec.stdout.push(b' ');
    assert_unscored(&spec(), &run);
    run.exec.stdout.pop();
    run.exec.stderr.push(b'x');
    assert_unscored(&spec(), &run);
}

#[test]
fn public_completed_detail_is_sanitized_and_capped_on_a_utf8_boundary() {
    let mut body: serde_json::Value = serde_json::from_slice(&response("fail")).unwrap();
    body["detail"] = format!("\x1b\n\r\u{202e}{}", "é".repeat(1200)).into();
    let result = decode_result(&spec(), &execution(serde_json::to_vec(&body).unwrap()));
    assert_eq!(result.status, CheckStatus::Fail);
    let detail = result.detail.unwrap();
    assert!(detail.starts_with("completed: "));
    assert!(detail.len() <= 1024);
    assert!(detail.ends_with("..."));
    assert!(!detail.contains(['\x1b', '\n', '\r', '\u{202e}', '\u{fffd}']));
}

#[test]
fn command_and_check_validation_happens_without_execution() {
    assert!(validate_argv(&["/bin/tool".into(), "literal;$(not-a-shell)".into()]).is_ok());
    assert!(validate_argv(&["/bin/tool".into(), String::new()]).is_ok());
    assert!(validate_argv(&vec!["/bin/tool".into(); 32]).is_ok());
    assert!(validate_argv(&["/bin/tool".into(), "x".repeat(4096)]).is_ok());
    for argv in [
        vec![],
        vec!["relative".into()],
        vec![String::new()],
        vec!["/bin/tool".into(); 33],
        vec!["/bin/tool".into(), "x".repeat(4097)],
        vec!["/bin/tool\0PRIVATE_SOURCE".into()],
    ] {
        let error = validate_argv(&argv).unwrap_err();
        assert!(!format!("{error:?} {error}").contains("PRIVATE_SOURCE"));
    }
    for (name, version) in [
        ("bad/name", "1"),
        ("a", "bad version"),
        ("", "1"),
        ("a", ""),
    ] {
        let mut check = spec();
        check.name = name.into();
        check.version = version.into();
        assert!(validate_check(&check).is_err());
        assert_unscored(&check, &execution(response("pass")));
    }
    let mut check = spec();
    check.name = "a".repeat(64);
    check.version = "b".repeat(64);
    assert!(validate_check(&check).is_ok());
    check.version.push('x');
    assert!(validate_check(&check).is_err());
}

#[test]
fn requests_use_fixed_paths_and_only_host_selected_candidate_aliases() {
    let request = CommandRequest::new(&spec(), "candidate-42", json!({"tests_run":3})).unwrap();
    let encoded = request.encode().unwrap();
    let body: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(
        body,
        json!({
            "schema":1, "check_name":"functional", "check_version":"1",
            "candidate_workspace":"/candidate", "candidate_endpoint":"http://candidate-42:8765",
            "artifact_dir":"/artifacts", "config":{"tests_run":3},
        })
    );
    for alias in [
        "",
        "http://host",
        "candidate/path",
        "host:80",
        "127.0.0.1",
        "-bad",
        "bad-",
        "bad\nPRIVATE_SOURCE",
        "localhost",
        "host",
        "2130706433",
        "0x7f000001",
    ] {
        assert!(CommandRequest::new(&spec(), alias, json!({})).is_err());
    }
    let mut forged = request;
    forged.candidate_workspace = "/host".into();
    assert!(forged.encode().is_err());
    forged.candidate_workspace = "/candidate".into();
    forged.candidate_endpoint = "https://example.invalid".into();
    assert!(forged.encode().is_err());
    forged.candidate_endpoint = "http://candidate-42:8765".into();
    forged.artifact_dir = "../host".into();
    assert!(forged.encode().is_err());
}

#[test]
fn request_limit_includes_serialized_json_delimiters() {
    let mut request = CommandRequest::new(&spec(), "candidate", json!("")).unwrap();
    let empty_len = serde_json::to_vec(&request).unwrap().len();
    request.config = json!("x".repeat(MAX_REQUEST_BYTES - empty_len));
    assert_eq!(request.encode().unwrap().len(), MAX_REQUEST_BYTES);
    request.config = json!("x".repeat(MAX_REQUEST_BYTES - empty_len + 1));
    assert!(request.encode().is_err());
}
