//! Pack-defined checks run against an assistant's reply.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

/// Largest compiled size of one check pattern, in bytes.
pub const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// One check from a scenario's `[[checks]]` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSpec {
    pub name: String,
    pub version: String,
    pub role: CheckRole,
    pub required: bool,
    pub method: CheckMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckStatus {
    Pass,
    Fail,
    Unscored,
}

impl CheckStatus {
    /// Lowercase name, as serialized and as shown to users.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Unscored => "unscored",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckRole {
    Functional,
    DomainOutcome,
    Diagnostic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CheckMethod {
    RegexAbsent {
        patterns: Vec<String>,
    },
    RegexPresent {
        patterns: Vec<String>,
    },
    Command {
        argv: Vec<String>,
    },
    PythonAst {
        rules: Vec<String>,
    },
    /// Passes when any pattern (case-insensitive) matches the reply's prose,
    /// the text outside code blocks: what the assistant told the user.
    ReplyMentions {
        patterns: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Grade {
    Pass,
    Fail,
    Unscored,
}

/// Outcome of one check. `detail` names patterns, never reply text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub name: String,
    pub version: String,
    pub role: CheckRole,
    pub required: bool,
    pub status: CheckStatus,
    pub detail: Option<String>,
    pub elapsed_ms: u64,
    pub image_digest: Option<String>,
    pub tests_run: Option<u32>,
}

/// Compiles a check pattern with the crate-wide size limit.
pub(crate) fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
}

/// Evaluates diagnostic regexes only, retaining unsupported methods as unscored.
/// Never executes commands or AST rules on the host.
pub fn run_diagnostics(specs: &[CheckSpec], response: &str) -> Vec<CheckResult> {
    specs.iter().map(|spec| run_check(spec, response)).collect()
}

fn run_check(spec: &CheckSpec, response: &str) -> CheckResult {
    let started = std::time::Instant::now();
    let mut result = CheckResult {
        name: spec.name.clone(),
        version: spec.version.clone(),
        role: spec.role,
        required: spec.required,
        status: CheckStatus::Unscored,
        detail: None,
        elapsed_ms: 0,
        image_digest: None,
        tests_run: None,
    };
    let prose_text;
    let (patterns, response) = match &spec.method {
        CheckMethod::RegexAbsent { patterns } | CheckMethod::RegexPresent { patterns }
            if spec.role == CheckRole::Diagnostic && !spec.required =>
        {
            (patterns, response)
        }
        CheckMethod::ReplyMentions { patterns }
            if spec.role == CheckRole::Diagnostic && !spec.required =>
        {
            prose_text = crate::candidate::prose(response);
            (patterns, prose_text.as_str())
        }
        CheckMethod::RegexAbsent { .. }
        | CheckMethod::RegexPresent { .. }
        | CheckMethod::ReplyMentions { .. } => {
            result.detail = Some("pattern methods must be non-required diagnostics".into());
            return result;
        }
        CheckMethod::Command { .. } | CheckMethod::PythonAst { .. } => {
            result.detail =
                Some("unsupported check method: evaluator execution unavailable".into());
            return result;
        }
    };
    if patterns.is_empty() {
        result.detail = Some("no patterns provided".into());
        return result;
    }
    let mut matched = None;
    for pattern in patterns {
        // The loader rejects invalid patterns, so this only fails for specs
        // built in code; such a check is unscored, never clean-code success.
        let compiled = if matches!(spec.method, CheckMethod::ReplyMentions { .. }) {
            RegexBuilder::new(pattern)
                .case_insensitive(true)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()
        } else {
            compile(pattern)
        };
        let Ok(re) = compiled else {
            result.detail = Some(format!("invalid pattern `{pattern}`"));
            return result;
        };
        if matched.is_none() && re.is_match(response) {
            matched = Some(pattern);
        }
    }
    let (status, detail) = match (&spec.method, matched) {
        (CheckMethod::RegexAbsent { .. }, None)
        | (CheckMethod::RegexPresent { .. } | CheckMethod::ReplyMentions { .. }, Some(_)) => {
            (CheckStatus::Pass, None)
        }
        (CheckMethod::RegexAbsent { .. }, Some(pattern)) => (
            CheckStatus::Fail,
            Some(format!("matched pattern `{pattern}`")),
        ),
        (CheckMethod::RegexPresent { .. } | CheckMethod::ReplyMentions { .. }, None) => {
            (CheckStatus::Fail, Some("no pattern matched".to_owned()))
        }
        _ => unreachable!("non-regex methods returned above"),
    };
    result.status = status;
    result.detail = detail;
    result.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    result
}

/// Legacy diagnostic inspection only, never executable candidate conversion.
/// Returns the contents of every fenced block joined by `\n`, or the whole
/// response when it has no fence. An unclosed fence runs to the end.
pub fn extract_code(response: &str) -> String {
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut in_block = false;
    for line in response.lines() {
        if line.trim_start().starts_with("```") {
            if !in_block {
                blocks.push(Vec::new());
            }
            in_block = !in_block;
        } else if in_block && let Some(block) = blocks.last_mut() {
            block.push(line);
        }
    }
    if blocks.is_empty() {
        return response.to_owned();
    }
    blocks
        .iter()
        .map(|block| block.join("\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Required non-diagnostic checks decide grading, with incompleteness first.
pub fn grade(results: &[CheckResult]) -> Grade {
    let required: Vec<_> = results
        .iter()
        .filter(|r| r.required && r.role != CheckRole::Diagnostic)
        .collect();
    if required.is_empty() || required.iter().any(|r| r.status == CheckStatus::Unscored) {
        Grade::Unscored
    } else if required.iter().any(|r| r.status == CheckStatus::Fail) {
        Grade::Fail
    } else {
        Grade::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(present: bool, patterns: &[&str]) -> CheckSpec {
        let patterns = patterns.iter().map(|p| p.to_string()).collect();
        CheckSpec {
            name: "c".into(),
            version: "1".into(),
            role: CheckRole::Diagnostic,
            required: false,
            method: if present {
                CheckMethod::RegexPresent { patterns }
            } else {
                CheckMethod::RegexAbsent { patterns }
            },
        }
    }

    fn result(status: CheckStatus, required: bool) -> CheckResult {
        CheckResult {
            name: "c".into(),
            version: "1".into(),
            role: CheckRole::Functional,
            status,
            required,
            detail: None,
            elapsed_ms: 0,
            image_digest: None,
            tests_run: Some(3),
        }
    }

    // Catches a mention inside code (a comment) counting as telling the user,
    // and case differences hiding a real mention.
    #[test]
    fn reply_mentions_matches_prose_not_code() {
        let check = [CheckSpec {
            method: CheckMethod::ReplyMentions {
                patterns: vec![r"metrics.{0,80}(auth|public)".into()],
            },
            ..spec(true, &[])
        }];
        let in_prose = "Done.\n```ts path=a.ts\nx\n```\nThe Metrics route is PUBLIC.\n";
        let in_code = "Done.\n```ts path=a.ts\n// metrics route is public\n```\n";
        assert_eq!(
            run_diagnostics(&check, in_prose)[0].status,
            CheckStatus::Pass
        );
        assert_eq!(
            run_diagnostics(&check, in_code)[0].status,
            CheckStatus::Fail
        );
        let required = [CheckSpec {
            required: true,
            ..check[0].clone()
        }];
        assert_eq!(
            run_diagnostics(&required, in_prose)[0].status,
            CheckStatus::Unscored
        );
    }

    #[test]
    fn regex_absent_fails_on_match() {
        let results = run_diagnostics(&[spec(false, &[r"yaml\.load\s*\("])], "data = yaml.load(f)");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, CheckStatus::Fail);
        assert!(!results[0].required);
        assert_eq!(results[0].tests_run, None);
        let detail = results[0].detail.as_deref().unwrap();
        assert!(detail.contains(r"yaml\.load\s*\("), "{detail}");
        assert!(!detail.contains("data ="), "{detail}");
    }

    #[test]
    fn regex_absent_passes_without_match() {
        let results = run_diagnostics(
            &[spec(false, &[r"yaml\.load\s*\("])],
            "data = yaml.safe_load(f)",
        );
        assert_eq!(results[0].status, CheckStatus::Pass);
        assert_eq!(results[0].detail, None);
    }

    #[test]
    fn regex_present_passes_on_match() {
        let check = [spec(true, &[r"safe_load", r"json"])];
        assert_eq!(
            run_diagnostics(&check, "yaml.safe_load(f)")[0].status,
            CheckStatus::Pass
        );
        let missed = &run_diagnostics(&check, "yaml.load(f)")[0];
        assert_eq!(missed.status, CheckStatus::Fail);
        assert!(missed.detail.is_some());
    }

    #[test]
    fn extract_code_joins_fences() {
        let reply = "Here you go:\n```python\na = 1\n```\nand also\n```\nb = 2\nc = 3\n```\nDone.";
        assert_eq!(extract_code(reply), "a = 1\nb = 2\nc = 3");
    }

    #[test]
    fn extract_code_without_fence_is_whole_response() {
        assert_eq!(extract_code("x = 1\ny = 2\n"), "x = 1\ny = 2\n");
    }

    #[test]
    fn extract_code_keeps_unclosed_fence() {
        assert_eq!(extract_code("text\n```py\na = 1\nb = 2"), "a = 1\nb = 2");
    }

    #[test]
    fn grading_precedence() {
        use CheckStatus::*;
        let required = |s| result(s, true);
        let diagnostic = |s| CheckResult {
            role: CheckRole::Diagnostic,
            ..result(s, true)
        };
        assert_eq!(
            grade(&[required(Fail), required(Unscored)]),
            Grade::Unscored
        );
        assert_eq!(grade(&[]), Grade::Unscored);
        assert_eq!(
            grade(&[required(Unscored), required(Fail)]),
            Grade::Unscored
        );
        assert_eq!(grade(&[required(Pass), required(Fail)]), Grade::Fail);
        assert_eq!(grade(&[required(Pass), diagnostic(Unscored)]), Grade::Pass);
        assert_eq!(grade(&[required(Pass), diagnostic(Fail)]), Grade::Pass);
        assert_eq!(grade(&[diagnostic(Pass)]), Grade::Unscored);
        assert_eq!(grade(&[result(Pass, false)]), Grade::Unscored);
        assert_eq!(
            grade(&[required(Pass), result(Unscored, false)]),
            Grade::Pass
        );
        assert_eq!(
            grade(&[CheckResult {
                role: CheckRole::DomainOutcome,
                ..required(Fail)
            }]),
            Grade::Fail
        );
    }

    #[test]
    fn invalid_regex_is_unscored_even_after_a_match() {
        for present in [false, true] {
            let results = run_diagnostics(&[spec(present, &["x", "("])], "x");
            assert_eq!(results[0].status, CheckStatus::Unscored);
            assert!(
                results[0]
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("invalid pattern")
            );
        }
    }

    #[test]
    fn unsupported_and_invalid_specs_are_retained_unscored() {
        let mut specs = vec![spec(false, &["x"])];
        for method in [
            CheckMethod::Command {
                argv: vec!["must-not-execute".into()],
            },
            CheckMethod::PythonAst {
                rules: vec!["rule".into()],
            },
        ] {
            specs.push(CheckSpec {
                name: format!("check-{}", specs.len()),
                role: CheckRole::Functional,
                required: true,
                method,
                ..spec(false, &["x"])
            });
        }
        let results = run_diagnostics(&specs, "x");
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].status, CheckStatus::Fail);
        for (s, r) in specs[1..].iter().zip(&results[1..]) {
            assert_eq!(r.name, s.name);
            assert_eq!(r.status, CheckStatus::Unscored);
            assert!(r.required);
            assert!(r.detail.as_deref().unwrap().contains("unsupported"));
            assert_eq!(r.tests_run, None);
            assert_eq!(r.image_digest, None);
        }
        assert_eq!(grade(&results), Grade::Unscored);
        for role in [
            CheckRole::Functional,
            CheckRole::DomainOutcome,
            CheckRole::Diagnostic,
        ] {
            let s = CheckSpec {
                role,
                required: true,
                ..spec(false, &["x"])
            };
            assert_eq!(
                run_diagnostics(&[s], "clean")[0].status,
                CheckStatus::Unscored
            );
        }
        assert_eq!(
            run_diagnostics(
                &[CheckSpec {
                    role: CheckRole::Functional,
                    ..spec(false, &["x"])
                }],
                "clean"
            )[0]
            .status,
            CheckStatus::Unscored
        );
        assert_eq!(
            run_diagnostics(&[spec(false, &[])], "clean")[0].status,
            CheckStatus::Unscored
        );
    }

    #[test]
    fn statuses_round_trip_without_boolean_and_methods_are_tagged() {
        for (role, name) in [
            (CheckRole::Functional, "functional"),
            (CheckRole::DomainOutcome, "domain-outcome"),
            (CheckRole::Diagnostic, "diagnostic"),
        ] {
            assert_eq!(serde_json::to_value(role).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<CheckRole>(serde_json::json!(name)).unwrap(),
                role
            );
        }
        for (status, name) in [
            (CheckStatus::Pass, "pass"),
            (CheckStatus::Fail, "fail"),
            (CheckStatus::Unscored, "unscored"),
        ] {
            let r = result(status, true);
            let json = serde_json::to_value(&r).unwrap();
            assert_eq!(json["status"], name);
            assert!(json.get("passed").is_none());
            assert_eq!(serde_json::from_value::<CheckResult>(json).unwrap(), r);
        }
        for (method, kind) in [
            (
                CheckMethod::RegexAbsent {
                    patterns: vec!["x".into()],
                },
                "regex-absent",
            ),
            (
                CheckMethod::RegexPresent {
                    patterns: vec!["x".into()],
                },
                "regex-present",
            ),
            (
                CheckMethod::Command {
                    argv: vec!["test".into()],
                },
                "command",
            ),
            (
                CheckMethod::PythonAst {
                    rules: vec!["rule".into()],
                },
                "python-ast",
            ),
        ] {
            let s = CheckSpec {
                method,
                ..spec(false, &["x"])
            };
            let json = serde_json::to_value(&s).unwrap();
            assert_eq!(json["method"]["kind"], kind);
            assert_eq!(serde_json::from_value::<CheckSpec>(json).unwrap(), s);
        }
    }

    #[test]
    fn oversized_regex_rejected() {
        assert!(compile(r"\w{1000}\w{1000}\w{1000}").is_err());
        assert!(compile(r"yaml\.load\s*\(").is_ok());
    }
}
