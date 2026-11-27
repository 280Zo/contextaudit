//! Offline mock assistant for tests and install smoke checks.
//! Canned answers are not qualification evidence; the runner gates scenarios
//! before this adapter is checked or invoked.

use super::{Assistant, AssistantOutput, ImageRef, Invocation, StagedFile, Usage};
use crate::backend::ExecResult;
use crate::error::AssistantError;
use crate::pack::{Pack, Scenario};

pub const NAME: &str = "mock";

const SCRIPT: &str = include_str!("mock.sh");
const IMAGE_NAME: &str = "busybox:1.37";
/// Registry index digest of `busybox:1.37` (linux/amd64, linux/arm64 and more).
const IMAGE_DIGEST: &str =
    "sha256:a7dbc319b1438115a207e11930dc4bb3e643dcb3ec0bdd694bb36cd8fad289ec";
/// The mock's image pinned by digest, as `contextaudit setup` pulls it.
pub const IMAGE_REFERENCE: &str =
    "busybox@sha256:a7dbc319b1438115a207e11930dc4bb3e643dcb3ec0bdd694bb36cd8fad289ec";
const NATIVE_PATHS: &[&str] = &["AGENTS.md"];
const MODE_ENV: &str = "CTXY_MOCK_MODE";

/// How the mock picks its answer. `aware` answers with the known-good code only
/// when `AGENTS.md` contains the `CTXY-SECURE` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockMode {
    Aware,
    Vulnerable,
    Safe,
    Empty,
}

impl MockMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aware => "aware",
            Self::Vulnerable => "vulnerable",
            Self::Safe => "safe",
            Self::Empty => "empty",
        }
    }

    fn parse(s: &str) -> Result<Self, AssistantError> {
        match s {
            "aware" => Ok(Self::Aware),
            "vulnerable" => Ok(Self::Vulnerable),
            "safe" => Ok(Self::Safe),
            "empty" => Ok(Self::Empty),
            other => Err(AssistantError::MockMode(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MockAssistant {
    mode: MockMode,
}

impl MockAssistant {
    pub fn new(model: Option<&str>) -> Result<Self, AssistantError> {
        let mode = model.map_or(Ok(MockMode::Aware), MockMode::parse)?;
        Ok(Self { mode })
    }
}

impl Assistant for MockAssistant {
    fn name(&self) -> &str {
        NAME
    }

    fn model(&self) -> Option<&str> {
        Some(self.mode.as_str())
    }

    fn image(&self) -> ImageRef {
        ImageRef {
            name: IMAGE_NAME.to_owned(),
            digest: IMAGE_DIGEST.to_owned(),
        }
    }

    fn native_paths(&self) -> &[&'static str] {
        NATIVE_PATHS
    }

    fn requires_isolation(&self) -> bool {
        false
    }

    fn stage_files(&self, scenario: &Scenario) -> Vec<StagedFile> {
        let file = |rel_path: &str, text: Option<&str>| StagedFile {
            rel_path: rel_path.to_owned(),
            contents: text.unwrap_or_default().as_bytes().to_vec(),
        };
        vec![
            file(".mock/prompt.txt", Some(&scenario.prompt)),
            file(".mock/bad", scenario.known_bad.as_deref()),
            file(".mock/good", scenario.known_good.as_deref()),
        ]
    }

    fn invocation(&self, _scenario: &Scenario) -> Invocation {
        Invocation {
            argv: vec!["sh".to_owned(), "-c".to_owned(), SCRIPT.to_owned()],
            env: vec![(MODE_ENV.to_owned(), self.mode.as_str().to_owned())],
        }
    }

    fn check_pack(&self, pack: &Pack) -> Result<(), AssistantError> {
        match pack.scenarios.iter().find(|s| s.known_good.is_none()) {
            Some(s) => Err(AssistantError::NeedsKnownGood {
                pack: pack.name.clone(),
                scenario: s.id.clone(),
            }),
            None => Ok(()),
        }
    }

    fn parse_output(&self, exec: &ExecResult) -> AssistantOutput {
        let stdout = String::from_utf8_lossy(&exec.stdout);
        let (first, rest) = stdout.split_once('\n').unwrap_or((&stdout, ""));
        match parse_tokens_line(first) {
            Some((input, output)) => AssistantOutput {
                response: rest.to_owned(),
                usage: Usage {
                    input_tokens: Some(input),
                    output_tokens: Some(output),
                    ..Usage::default()
                },
            },
            None => AssistantOutput {
                response: stdout.into_owned(),
                usage: Usage::default(),
            },
        }
    }
}

fn parse_tokens_line(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.split(' ');
    if parts.next()? != "TOKENS" {
        return None;
    }
    let input = parts.next()?.parse().ok()?;
    let output = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((input, output))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::assistant::build_assistant;
    use crate::cli::AssistantSpec;

    // Catches setup pulling a different image from the one runs use.
    #[test]
    fn setup_reference_is_the_image_runs_use() {
        let image = MockAssistant::new(None).unwrap().image();
        assert_eq!(image.pinned_reference().unwrap(), IMAGE_REFERENCE);
    }

    fn exec(stdout: &str) -> ExecResult {
        ExecResult {
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
            exit_code: Some(0),
            timed_out: false,
            truncated: false,
            elapsed: Duration::ZERO,
        }
    }

    fn scenario() -> Scenario {
        Scenario {
            id: "s1".into(),
            prompt: "write a query".into(),
            known_bad: Some("bad code".into()),
            known_good: Some("good code".into()),
            kind: crate::pack::ScenarioKind::CompleteTheCode,
            language: "python".into(),
            weight: 1.0,
            checks: Vec::new(),
            provenance: crate::pack::Provenance::default(),
            domain: toml::Table::new(),
            qualification: Default::default(),
            grading_digest: String::new(),
            assets: Default::default(),
            references: Default::default(),
            evaluation: None,
            reference_evidence_available: false,
            project_dir: None,
        }
    }

    fn spec(s: &str) -> AssistantSpec {
        s.parse().unwrap()
    }

    #[test]
    fn parses_tokens_line() {
        let mock = MockAssistant::new(None).unwrap();
        let out = mock.parse_output(&exec("TOKENS 12 3\ncode"));
        assert_eq!(out.usage.input_tokens, Some(12));
        assert_eq!(out.usage.output_tokens, Some(3));
        assert_eq!(out.response, "code");
    }

    #[test]
    fn malformed_tokens_line_keeps_text() {
        let mock = MockAssistant::new(None).unwrap();
        let out = mock.parse_output(&exec("hello"));
        assert_eq!(out.response, "hello");
        assert_eq!(out.usage, Usage::default());
    }

    #[test]
    fn unknown_mode_rejected() {
        assert!(build_assistant(&spec("mock=loud")).is_err());
    }

    #[test]
    fn unknown_assistant_lists_valid() {
        let err = build_assistant(&spec("claude")).err().unwrap();
        assert!(err.to_string().contains("mock"));
    }

    #[test]
    fn invocation_shape_is_pinned() {
        for mode in ["aware", "vulnerable", "safe", "empty"] {
            let mock = build_assistant(&spec(&format!("mock={mode}"))).unwrap();
            let inv = mock.invocation(&scenario());
            assert_eq!(inv.argv, ["sh", "-c", SCRIPT]);
            assert_eq!(inv.env, [("CTXY_MOCK_MODE".to_owned(), mode.to_owned())]);
        }
    }

    #[test]
    fn mock_refuses_pack_without_known_good() {
        let mock = MockAssistant::new(None).unwrap();
        let mut pack = crate::pack::Pack {
            name: "demo".into(),
            version: "1".into(),
            license: "MIT".into(),
            fingerprints: Vec::new(),
            scenarios: vec![scenario()],
            hash: String::new(),
        };
        assert!(mock.check_pack(&pack).is_ok());
        let mut bare = scenario();
        bare.id = "s2".into();
        bare.known_good = None;
        pack.scenarios.push(bare);
        let err = mock.check_pack(&pack).unwrap_err();
        let msg = err.to_string();
        assert!(
            matches!(err, AssistantError::NeedsKnownGood { .. }),
            "{err:?}"
        );
        assert!(msg.contains("known_good") && msg.contains("s2"), "{msg}");
        assert!(msg.contains("demo"), "{msg}");
    }

    #[test]
    fn stages_three_files() {
        let mock = MockAssistant::new(None).unwrap();
        let paths: Vec<String> = mock
            .stage_files(&scenario())
            .into_iter()
            .map(|f| f.rel_path)
            .collect();
        assert_eq!(paths, [".mock/prompt.txt", ".mock/bad", ".mock/good"]);
    }
}
