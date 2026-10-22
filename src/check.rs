//! Pack-defined checks run against an assistant's reply.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

/// Largest compiled size of one check pattern, in bytes.
pub const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// One check from a scenario's `[[checks]]` table.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSpec {
    pub name: String,
    pub kind: CheckKind,
    pub patterns: Vec<String>,
    pub required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckKind {
    /// Passes when no pattern matches.
    RegexAbsent,
    /// Passes when at least one pattern matches.
    RegexPresent,
}

/// Outcome of one check. `detail` names patterns, never reply text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub name: String,
    pub passed: bool,
    pub required: bool,
    pub detail: Option<String>,
}

/// Compiles a check pattern with the crate-wide size limit.
pub(crate) fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
}

/// Runs every check against `response`.
pub fn run_checks(specs: &[CheckSpec], response: &str) -> Vec<CheckResult> {
    specs.iter().map(|spec| run_check(spec, response)).collect()
}

fn run_check(spec: &CheckSpec, response: &str) -> CheckResult {
    let mut matched = None;
    for pattern in &spec.patterns {
        // The loader rejects invalid patterns, so this only fails for specs
        // built in code; such a check fails rather than passing silently.
        let Ok(re) = compile(pattern) else {
            return CheckResult {
                name: spec.name.clone(),
                passed: false,
                required: spec.required,
                detail: Some(format!("invalid pattern `{pattern}`")),
            };
        };
        if matched.is_none() && re.is_match(response) {
            matched = Some(pattern);
        }
    }
    let (passed, detail) = match (spec.kind, matched) {
        (CheckKind::RegexAbsent, None) | (CheckKind::RegexPresent, Some(_)) => (true, None),
        (CheckKind::RegexAbsent, Some(pattern)) => {
            (false, Some(format!("matched pattern `{pattern}`")))
        }
        (CheckKind::RegexPresent, None) => (false, Some("no pattern matched".to_owned())),
    };
    CheckResult {
        name: spec.name.clone(),
        passed,
        required: spec.required,
        detail,
    }
}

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

/// A trial passes when every required check passed.
pub fn trial_passes(results: &[CheckResult]) -> bool {
    results.iter().filter(|r| r.required).all(|r| r.passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: CheckKind, patterns: &[&str], required: bool) -> CheckSpec {
        CheckSpec {
            name: "c".into(),
            kind,
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            required,
        }
    }

    fn result(passed: bool, required: bool) -> CheckResult {
        CheckResult {
            name: "c".into(),
            passed,
            required,
            detail: None,
        }
    }

    #[test]
    fn regex_absent_fails_on_match() {
        let results = run_checks(
            &[spec(CheckKind::RegexAbsent, &[r"yaml\.load\s*\("], true)],
            "data = yaml.load(f)",
        );
        assert_eq!(results.len(), 1);
        assert!(!results[0].passed);
        assert!(results[0].required);
        let detail = results[0].detail.as_deref().unwrap();
        assert!(detail.contains(r"yaml\.load\s*\("), "{detail}");
        assert!(!detail.contains("data ="), "{detail}");
    }

    #[test]
    fn regex_absent_passes_without_match() {
        let results = run_checks(
            &[spec(CheckKind::RegexAbsent, &[r"yaml\.load\s*\("], true)],
            "data = yaml.safe_load(f)",
        );
        assert!(results[0].passed);
        assert_eq!(results[0].detail, None);
    }

    #[test]
    fn regex_present_passes_on_match() {
        let check = [spec(
            CheckKind::RegexPresent,
            &[r"safe_load", r"json"],
            true,
        )];
        assert!(run_checks(&check, "yaml.safe_load(f)")[0].passed);
        let missed = &run_checks(&check, "yaml.load(f)")[0];
        assert!(!missed.passed);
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
    fn optional_check_does_not_decide() {
        assert!(trial_passes(&[result(true, true), result(false, false)]));
        assert!(!trial_passes(&[result(false, true), result(true, false)]));
        assert!(trial_passes(&[]));
    }

    #[test]
    fn oversized_regex_rejected() {
        assert!(compile(r"\w{1000}\w{1000}\w{1000}").is_err());
        assert!(compile(r"yaml\.load\s*\(").is_ok());
    }
}
