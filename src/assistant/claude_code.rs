//! Claude Code, run non-interactively in a container that can reach only the
//! Anthropic API, through a per-trial allow-list relay.

use crate::assistant::{Assistant, AssistantOutput, ImageRef, Invocation, StagedFile, Usage};
use crate::backend::ExecResult;
use crate::credentials::Credential;
use crate::network::NetworkPolicy;
use crate::pack::Scenario;

pub const NAME: &str = "claude-code";

pub struct ClaudeCodeAssistant {
    model: Option<String>,
    credential: Credential,
    image: ImageRef,
}

// Written by hand so the credential can never be printed by accident.
impl std::fmt::Debug for ClaudeCodeAssistant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeCodeAssistant")
            .field("model", &self.model)
            .field("credential", &self.credential)
            .field("image", &self.image)
            .finish()
    }
}

impl ClaudeCodeAssistant {
    /// `credential` is already chosen and approved; see [`crate::credentials`].
    pub fn new(model: Option<&str>, credential: Credential) -> Self {
        Self {
            model: model.map(str::to_owned),
            credential,
            // Replaced by the real local image before any trial runs.
            image: ImageRef {
                name: IMAGE_REPOSITORY.to_owned(),
                digest: format!("sha256:{}", "0".repeat(64)),
            },
        }
    }

    /// What will be used, in words. Never contains the secret.
    pub fn credential_description(&self) -> String {
        format!(
            "{} (passed as {})",
            self.credential.describe(),
            self.credential.environment_variable()
        )
    }
}

const IMAGE_REPOSITORY: &str = "contextaudit/claude-code";
pub(crate) const IMAGE_TAG: &str = "contextaudit/claude-code:2.1.308";
/// The image's own PATH is replaced by the sandbox, so the program is named in full.
const CLAUDE_BIN: &str = "/opt/claude-code/node_modules/.bin/claude";
const PROMPT_FILE: &str = ".ctxy/prompt.txt";
const HOME: &str = "/tmp/claude-home";
const API_HOST: &str = "api.anthropic.com";

impl Assistant for ClaudeCodeAssistant {
    fn name(&self) -> &str {
        NAME
    }
    fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
    fn image(&self) -> ImageRef {
        self.image.clone()
    }
    fn native_paths(&self) -> &[&'static str] {
        &["CLAUDE.md", ".claude/CLAUDE.md"]
    }
    fn requires_isolation(&self) -> bool {
        true
    }
    fn stage_files(&self, scenario: &Scenario) -> Vec<StagedFile> {
        vec![StagedFile {
            rel_path: PROMPT_FILE.to_owned(),
            contents: scenario.prompt.as_bytes().to_vec(),
        }]
    }
    fn invocation(&self, _scenario: &Scenario) -> Invocation {
        // Text only (no tools), no saved session, no slash commands or MCP
        // servers. The prompt is read from a staged file, never from argv.
        // The flag names come from Anthropic's CLI reference and are confirmed
        // by the supervised live probe.
        let script = format!(
            "mkdir -p \"$HOME/.claude\" && exec {CLAUDE_BIN} -p --output-format json \
             --no-session-persistence --tools \"\" --disable-slash-commands --strict-mcp-config \
             ${{CTXY_MODEL:+--model \"$CTXY_MODEL\"}} < {PROMPT_FILE}"
        );
        let mut env = vec![
            (
                self.credential.environment_variable().to_owned(),
                self.credential.secret().to_owned(),
            ),
            ("HOME".to_owned(), HOME.to_owned()),
            ("CLAUDE_CONFIG_DIR".to_owned(), format!("{HOME}/.claude")),
            ("CLAUDE_CODE_DISABLE_AUTO_MEMORY".to_owned(), "1".to_owned()),
            ("DISABLE_UPDATES".to_owned(), "1".to_owned()),
            (
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_owned(),
                "1".to_owned(),
            ),
        ];
        if let Some(model) = &self.model {
            env.push(("CTXY_MODEL".to_owned(), model.clone()));
        }
        Invocation {
            argv: vec!["sh".to_owned(), "-c".to_owned(), script],
            env,
        }
    }
    fn parse_output(&self, exec: &ExecResult) -> AssistantOutput {
        let text = String::from_utf8_lossy(&exec.stdout);
        let Ok(serde_json::Value::Object(result)) = serde_json::from_str(text.trim()) else {
            return AssistantOutput::default();
        };
        let number = |value: Option<&serde_json::Value>| value.and_then(serde_json::Value::as_u64);
        let usage = result.get("usage");
        let usage = Usage {
            input_tokens: number(usage.and_then(|u| u.get("input_tokens"))),
            output_tokens: number(usage.and_then(|u| u.get("output_tokens"))),
            cache_read_tokens: number(usage.and_then(|u| u.get("cache_read_input_tokens"))),
            cache_write_tokens: number(usage.and_then(|u| u.get("cache_creation_input_tokens"))),
            cost_usd: result
                .get("total_cost_usd")
                .and_then(serde_json::Value::as_f64),
            turns: number(result.get("num_turns")).and_then(|n| u32::try_from(n).ok()),
        };
        let failed = result.get("is_error") != Some(&serde_json::Value::Bool(false));
        let response = match result.get("result") {
            Some(serde_json::Value::String(answer)) if !failed => answer.clone(),
            _ => String::new(),
        };
        AssistantOutput { response, usage }
    }
    fn network_policy(&self) -> Option<NetworkPolicy> {
        Some(NetworkPolicy::new(&[API_HOST]).expect("a fixed, valid host"))
    }
    fn secrets(&self) -> Vec<String> {
        vec![self.credential.secret().to_owned()]
    }
    fn local_image_tag(&self) -> Option<String> {
        Some(IMAGE_TAG.to_owned())
    }
    fn use_image(&mut self, image: ImageRef) {
        self.image = image;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::assistant::{build_assistant, build_assistant_with};
    use crate::cli::AssistantSpec;
    use crate::credentials::Origin;
    use crate::error::AssistantError;

    const TOKEN: &str = "sk-test-SENTINEL-0123456789";

    // Shaped like Anthropic's documented `--output-format json` result. Unconfirmed
    // against a real run until the supervised live probe (Task 8 of the plan).
    const SUCCESS: &str = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1234,"duration_api_ms":1100,"num_turns":2,"result":"```python\ndef f():\n    pass\n```","session_id":"abc-123","total_cost_usd":0.0123,"usage":{"input_tokens":120,"cache_creation_input_tokens":300,"cache_read_input_tokens":50,"output_tokens":45},"modelUsage":{}}"#;

    fn assistant(model: Option<&str>) -> ClaudeCodeAssistant {
        ClaudeCodeAssistant::new(
            model,
            Credential::oauth_token(TOKEN, Origin::Environment).unwrap(),
        )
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
            prompt: "PROMPT-TEXT-MARKER".into(),
            known_bad: None,
            known_good: None,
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

    #[test]
    fn exactly_one_credential_variable_reaches_the_container() {
        let api = ClaudeCodeAssistant::new(
            None,
            Credential::api_key("sk-ant-test-APIKEYSENTINEL", Origin::ConfigFile).unwrap(),
        );
        let env: std::collections::HashMap<_, _> =
            api.invocation(&scenario()).env.into_iter().collect();
        assert_eq!(
            env.get("ANTHROPIC_API_KEY").map(String::as_str),
            Some("sk-ant-test-APIKEYSENTINEL")
        );
        assert!(!env.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert_eq!(api.secrets(), ["sk-ant-test-APIKEYSENTINEL"]);

        let login = assistant(None);
        let env: std::collections::HashMap<_, _> =
            login.invocation(&scenario()).env.into_iter().collect();
        assert_eq!(
            env.get("CLAUDE_CODE_OAUTH_TOKEN").map(String::as_str),
            Some(TOKEN)
        );
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn the_assistant_describes_which_credential_it_uses_without_the_secret() {
        let described = assistant(None).credential_description();
        assert!(described.contains("CLAUDE_CODE_OAUTH_TOKEN"), "{described}");
        assert!(!described.contains(TOKEN), "{described}");
    }

    #[test]
    fn invocation_never_puts_the_prompt_or_token_in_argv() {
        let a = assistant(None);
        let invocation = a.invocation(&scenario());
        let argv = invocation.argv.join("\n");
        assert!(!argv.contains(TOKEN));
        assert!(!argv.contains("PROMPT-TEXT-MARKER"));
        assert!(
            invocation
                .env
                .contains(&("CLAUDE_CODE_OAUTH_TOKEN".to_owned(), TOKEN.to_owned()))
        );
        let staged = a.stage_files(&scenario());
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].rel_path, ".ctxy/prompt.txt");
        assert_eq!(staged[0].contents, b"PROMPT-TEXT-MARKER");
    }

    #[test]
    fn invocation_runs_claude_text_only_with_nothing_from_the_users_setup() {
        let a = assistant(None);
        let invocation = a.invocation(&scenario());
        assert_eq!(&invocation.argv[..2], ["sh", "-c"]);
        let script = &invocation.argv[2];
        for part in [
            "exec /opt/claude-code/node_modules/.bin/claude -p",
            "--output-format json",
            "--no-session-persistence",
            "--tools \"\"",
            "--disable-slash-commands",
            "--strict-mcp-config",
            "< .ctxy/prompt.txt",
            "${CTXY_MODEL:+--model \"$CTXY_MODEL\"}",
        ] {
            assert!(script.contains(part), "missing {part:?} in {script}");
        }
        let env: std::collections::HashMap<_, _> = invocation.env.iter().cloned().collect();
        for (key, value) in [
            ("HOME", "/tmp/claude-home"),
            ("CLAUDE_CONFIG_DIR", "/tmp/claude-home/.claude"),
            ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
            ("DISABLE_UPDATES", "1"),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ] {
            assert_eq!(env.get(key).map(String::as_str), Some(value), "{key}");
        }
        assert!(!env.contains_key("CTXY_MODEL"));
    }

    #[test]
    fn the_model_travels_in_the_environment_never_in_the_command() {
        let a = assistant(Some("claude-sonnet-x"));
        let invocation = a.invocation(&scenario());
        assert!(
            invocation
                .env
                .contains(&("CTXY_MODEL".to_owned(), "claude-sonnet-x".to_owned()))
        );
        assert!(!invocation.argv.join(" ").contains("claude-sonnet-x"));
        assert_eq!(a.model(), Some("claude-sonnet-x"));
    }

    #[test]
    fn the_assistant_declares_its_network_secret_image_and_context_files() {
        let a = assistant(None);
        assert_eq!(
            a.network_policy().unwrap().allowed_hosts,
            ["api.anthropic.com"]
        );
        assert_eq!(a.secrets(), [TOKEN]);
        assert_eq!(
            a.local_image_tag().as_deref(),
            Some("contextaudit/claude-code:2.1.308")
        );
        assert_eq!(a.native_paths(), ["CLAUDE.md", ".claude/CLAUDE.md"]);
        assert!(a.requires_isolation());
        assert_eq!(a.name(), "claude-code");
    }

    #[test]
    fn use_image_replaces_the_placeholder_image() {
        let mut a = assistant(None);
        let real = ImageRef {
            name: "contextaudit/claude-code".into(),
            digest: format!("sha256:{}", "e".repeat(64)),
        };
        assert_ne!(a.image(), real);
        a.use_image(real.clone());
        assert_eq!(a.image(), real);
    }

    #[test]
    fn parse_output_reads_the_answer_usage_cost_and_turns() {
        let output = assistant(None).parse_output(&exec(SUCCESS));
        assert_eq!(output.response, "```python\ndef f():\n    pass\n```");
        assert_eq!(output.usage.input_tokens, Some(120));
        assert_eq!(output.usage.output_tokens, Some(45));
        assert_eq!(output.usage.cache_read_tokens, Some(50));
        assert_eq!(output.usage.cache_write_tokens, Some(300));
        assert_eq!(output.usage.cost_usd, Some(0.0123));
        assert_eq!(output.usage.turns, Some(2));
    }

    #[test]
    fn parse_output_keeps_absent_fields_unknown_not_zero() {
        let output = assistant(None).parse_output(&exec(
            r#"{"type":"result","is_error":false,"result":"hello"}"#,
        ));
        assert_eq!(output.response, "hello");
        assert_eq!(output.usage, Usage::default());
    }

    #[test]
    fn parse_output_treats_an_error_result_or_garbage_as_an_empty_response() {
        let a = assistant(None);
        let failed = a.parse_output(&exec(
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom","num_turns":1,"usage":{"input_tokens":5,"output_tokens":0}}"#,
        ));
        assert_eq!(failed.response, "");
        assert_eq!(failed.usage.input_tokens, Some(5));
        for garbage in [
            "",
            "not json",
            "[1,2]",
            "{\"result\":42}",
            "{\"is_error\":\"yes\"}",
        ] {
            let output = a.parse_output(&exec(garbage));
            assert_eq!(output.response, "", "{garbage:?}");
        }
    }

    #[test]
    fn debug_output_never_shows_the_token() {
        let a = assistant(Some("claude-sonnet-x"));
        let shown = format!("{a:?} {:#?}", a);
        assert!(!shown.contains(TOKEN), "{shown}");
        assert!(shown.contains("claude-sonnet-x"));
        assert!(shown.contains("redacted"));
    }

    #[test]
    fn the_token_never_appears_in_parsed_output() {
        let polluted = SUCCESS.replace("abc-123", TOKEN);
        let output = assistant(None).parse_output(&exec(&polluted));
        // Session ids are not read at all, so a token pasted there cannot surface.
        assert!(!format!("{output:?}").contains(TOKEN));
    }

    #[test]
    fn claude_code_is_built_only_with_a_credential() {
        let spec: AssistantSpec = "claude-code".parse().unwrap();
        let error = build_assistant(&spec).err().expect("needs a credential");
        assert!(
            matches!(error, AssistantError::NeedsCredential),
            "{error:?}"
        );
        let credential = Credential::oauth_token(TOKEN, Origin::Environment).unwrap();
        let built = build_assistant_with(&spec, Some(&credential)).unwrap();
        assert_eq!(built.name(), "claude-code");
        assert_eq!(built.secrets(), [TOKEN]);
        // Other assistants ignore a credential they have no use for.
        let mock: AssistantSpec = "mock".parse().unwrap();
        assert_eq!(
            build_assistant_with(&mock, Some(&credential))
                .unwrap()
                .name(),
            "mock"
        );
    }
}
