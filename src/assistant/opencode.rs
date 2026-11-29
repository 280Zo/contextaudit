//! OpenCode V2 with one installed Ollama model, reached through the socket gate.

use serde_json::{Value, json};

use crate::assistant::{Assistant, AssistantOutput, ImageRef, Invocation, StagedFile, Usage};
use crate::backend::ExecResult;
use crate::error::AssistantError;
use crate::local_model::LocalModel;
use crate::pack::Scenario;

pub const NAME: &str = "opencode";
pub(crate) const IMAGE_TAG: &str = "contextaudit/opencode:2.1.3";
const HOME: &str = "/tmp/opencode-home";
const LAUNCHER: &str = include_str!("../../assistants/opencode/run.mjs");
const HOSTED_LAUNCHER: &str = include_str!("../../assistants/opencode/hosted.mjs");

pub(crate) struct HostedOpenCode {
    selector: String,
    model: crate::hosted_model::HostedModel,
    image: ImageRef,
}

impl HostedOpenCode {
    pub(crate) fn new(selector: Option<&str>) -> Result<Self, AssistantError> {
        let selector = selector.ok_or(AssistantError::HostedModelSelector)?;
        let model = crate::hosted_model::HostedModel::parse(selector)
            .ok_or(AssistantError::HostedModelSelector)?;
        Ok(Self {
            selector: selector.into(),
            model,
            image: unresolved_image(),
        })
    }
}

impl Assistant for HostedOpenCode {
    fn name(&self) -> &str {
        "opencode-hosted"
    }
    fn model(&self) -> Option<&str> {
        Some(&self.selector)
    }
    fn image(&self) -> ImageRef {
        self.image.clone()
    }
    fn native_paths(&self) -> &[&'static str] {
        &["AGENTS.md"]
    }
    fn requires_isolation(&self) -> bool {
        true
    }
    fn hosted_model(&self) -> Option<&crate::hosted_model::HostedModel> {
        Some(&self.model)
    }
    fn local_image_tag(&self) -> Option<String> {
        Some(IMAGE_TAG.into())
    }
    fn use_image(&mut self, image: ImageRef) {
        self.image = image;
    }
    fn stage_files(&self, scenario: &Scenario) -> Vec<StagedFile> {
        vec![
            StagedFile {
                rel_path: ".ctxy/prompt.txt".into(),
                contents: scenario.prompt.as_bytes().to_vec(),
            },
            StagedFile {
                rel_path: ".ctxy/hosted.mjs".into(),
                contents: HOSTED_LAUNCHER.as_bytes().to_vec(),
            },
        ]
    }
    fn invocation(&self, _: &Scenario) -> Invocation {
        Invocation {
            argv: vec!["node".into(), ".ctxy/hosted.mjs".into()],
            env: Vec::new(),
        }
    }
    fn parse_output(&self, exec: &ExecResult) -> AssistantOutput {
        if exec.truncated {
            return AssistantOutput::default();
        }
        AssistantOutput {
            response: std::str::from_utf8(&exec.stdout)
                .unwrap_or_default()
                .to_owned(),
            usage: Usage::default(),
        }
    }
}

#[derive(Debug)]
pub struct OpenCodeAssistant {
    model: LocalModel,
    image: ImageRef,
}

impl OpenCodeAssistant {
    pub fn new(model: Option<&str>) -> Result<Self, AssistantError> {
        Ok(Self {
            model: LocalModel::new(model.ok_or(AssistantError::NeedsModel)?)?,
            image: unresolved_image(),
        })
    }

    fn config(&self) -> Value {
        let reference = format!("ollama/{}", self.model.model);
        json!({
            "$schema": "https://opencode.ai/config.json",
            "model": reference,
            "update": "disable",
            "snapshots": false,
            "compaction": {"auto": false},
            "plugins": ["-opencode.provider.ollama", "-opencode.provider.lmstudio", "-opencode.provider.vllm"],
            "permissions": [{"action": "*", "resource": "*", "effect": "deny"}],
            "policies": [
                {"action": "provider.use", "resource": "*", "effect": "deny"},
                {"action": "provider.use", "resource": "ollama", "effect": "allow"},
                {"action": "tool.use", "resource": "*", "effect": "deny"}
            ],
            "agents": {
                "build": {"permissions": [{"action": "*", "resource": "*", "effect": "deny"}]},
                "title": {"model": reference},
                "summary": {"model": reference}
            },
            "providers": {
                "ollama": {
                    "name": "Local Ollama (socket gate)",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": {"baseURL": "http://127.0.0.1:11434/v1"},
                    "models": {
                        &self.model.model: {
                            "modelID": self.model.model,
                            "capabilities": {"tools": false, "input": ["text"], "output": ["text"]},
                            "limit": {"context": 32768, "input": 24576, "output": 8192}
                        }
                    }
                }
            }
        })
    }
}

fn unresolved_image() -> ImageRef {
    ImageRef {
        name: "contextaudit/opencode".into(),
        digest: format!("sha256:{}", "0".repeat(64)),
    }
}

impl Assistant for OpenCodeAssistant {
    fn name(&self) -> &str {
        NAME
    }
    fn model(&self) -> Option<&str> {
        Some(&self.model.model)
    }
    fn image(&self) -> ImageRef {
        self.image.clone()
    }
    fn native_paths(&self) -> &[&'static str] {
        &["AGENTS.md"]
    }
    fn requires_isolation(&self) -> bool {
        true
    }
    fn local_model(&self) -> Option<LocalModel> {
        Some(self.model.clone())
    }
    fn local_image_tag(&self) -> Option<String> {
        Some(IMAGE_TAG.into())
    }
    fn use_image(&mut self, image: ImageRef) {
        self.image = image;
    }
    fn stage_files(&self, scenario: &Scenario) -> Vec<StagedFile> {
        vec![
            StagedFile {
                rel_path: ".ctxy/prompt.txt".into(),
                contents: scenario.prompt.as_bytes().to_vec(),
            },
            StagedFile {
                rel_path: ".ctxy/opencode.json".into(),
                contents: self.config().to_string().into_bytes(),
            },
            StagedFile {
                rel_path: ".ctxy/run.mjs".into(),
                contents: LAUNCHER.as_bytes().to_vec(),
            },
        ]
    }
    fn invocation(&self, _scenario: &Scenario) -> Invocation {
        let mut env = vec![
            ("HOME".into(), HOME.into()),
            ("CTXY_MODEL".into(), self.model.model.clone()),
            ("OPENCODE_DISABLE_FREE_MODELS".into(), "1".into()),
            ("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into()),
        ];
        for (name, subdir) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_STATE_HOME", "state"),
        ] {
            env.push((name.into(), format!("{HOME}/{subdir}")));
        }
        Invocation {
            argv: vec!["node".into(), ".ctxy/run.mjs".into()],
            env,
        }
    }
    fn parse_output(&self, exec: &ExecResult) -> AssistantOutput {
        parse_output(&exec.stdout)
    }
}

fn parse_output(stdout: &[u8]) -> AssistantOutput {
    let Ok(text) = std::str::from_utf8(stdout) else {
        return AssistantOutput::default();
    };
    let mut response = String::new();
    let mut message = None;
    let mut usage = None;
    let mut failed = false;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            return AssistantOutput::default();
        };
        match event["type"].as_str() {
            Some("error") => failed = true,
            Some("text") => {
                let part = &event["part"];
                let id = part["messageID"].as_str().map(str::to_owned);
                if id != message {
                    response.clear();
                    message = id;
                }
                if let Some(text) = part["text"].as_str() {
                    response.push_str(text);
                }
            }
            Some("ctxy_usage") => {
                if usage.is_some() {
                    return AssistantOutput::default();
                }
                let tokens = &event["tokens"];
                let turns = event["turns"].as_u64().and_then(|n| u32::try_from(n).ok());
                failed |= event["outcome"] != "succeeded" || turns.is_none_or(|n| n == 0);
                usage = Some(Usage {
                    input_tokens: tokens["input"].as_u64(),
                    output_tokens: tokens["output"].as_u64(),
                    cache_read_tokens: tokens["cache"]["read"].as_u64(),
                    cache_write_tokens: tokens["cache"]["write"].as_u64(),
                    cost_usd: None,
                    turns,
                });
            }
            _ => {}
        }
    }
    let Some(usage) = usage else {
        return AssistantOutput::default();
    };
    if failed {
        response.clear();
    }
    AssistantOutput { response, usage }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::{Assistant, build_assistant};
    use crate::backend::fake::FakeBackend;
    use crate::cli::AssistantSpec;
    use crate::error::AssistantError;

    fn scenario() -> crate::pack::Scenario {
        crate::pack::load_pack(std::path::Path::new("packs/information-security"))
            .unwrap()
            .scenarios
            .remove(0)
    }

    #[test]
    fn a_model_is_required_and_no_credential_is_needed() {
        assert!(matches!(
            OpenCodeAssistant::new(None),
            Err(AssistantError::NeedsModel)
        ));
        let spec: AssistantSpec = "opencode=llama3.1:8b".parse().unwrap();
        let assistant = build_assistant(&spec).unwrap();
        assert_eq!(assistant.local_model().unwrap().model, "llama3.1:8b");
        assert!(assistant.secrets().is_empty());
        assert!(OpenCodeAssistant::new(Some("bad model")).is_err());
        assert_eq!(assistant.native_paths(), &["AGENTS.md"]);
        assert!(assistant.requires_isolation());
        assert_eq!(
            assistant.local_image_tag().as_deref(),
            Some("contextaudit/opencode:2.1.3")
        );
    }

    #[test]
    fn config_is_v2_local_only_text_only_and_at_most_32k() {
        let a = OpenCodeAssistant::new(Some("llama3.1:8b")).unwrap();
        let files = a.stage_files(&scenario());
        let config = files
            .iter()
            .find(|f| f.rel_path == ".ctxy/opencode.json")
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&config.contents).unwrap();
        assert_eq!(v["model"], "ollama/llama3.1:8b");
        assert_eq!(v["update"], "disable");
        assert_eq!(
            v["providers"]["ollama"]["settings"]["baseURL"],
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            v["providers"]["ollama"]["models"]["llama3.1:8b"]["limit"]["context"],
            32768
        );
        assert_eq!(
            v["providers"]["ollama"]["models"]["llama3.1:8b"]["capabilities"]["tools"],
            false
        );
        assert_eq!(
            v["permissions"][0],
            serde_json::json!({"action":"*","resource":"*","effect":"deny"})
        );
        assert_eq!(v["policies"][0]["effect"], "deny");
        for old in ["provider", "permission", "autoupdate", "small_model"] {
            assert!(v.get(old).is_none());
        }
    }

    #[test]
    fn invocation_and_staging_keep_prompt_bytes_out_of_commands() {
        let a = OpenCodeAssistant::new(Some("llama3.1:8b")).unwrap();
        let mut s = scenario();
        s.prompt = "quotes '\" $HOME `echo dangerous`\n--model remote/paid\n\n".into();
        let inv = a.invocation(&s);
        assert_eq!(inv.argv, ["node", ".ctxy/run.mjs"]);
        assert!(!inv.argv.join(" ").contains(&s.prompt));
        let env: std::collections::HashMap<_, _> = inv.env.into_iter().collect();
        assert_eq!(env["HOME"], "/tmp/opencode-home");
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
        ] {
            assert!(env[name].starts_with("/tmp/opencode-home/"));
        }
        let files = a.stage_files(&s);
        assert_eq!(
            files
                .iter()
                .find(|f| f.rel_path == ".ctxy/prompt.txt")
                .unwrap()
                .contents,
            s.prompt.as_bytes()
        );
    }

    // V2 text event plus our normalized footer from the native session export.
    const SUCCESS: &str = concat!(
        "{\"type\":\"text\",\"part\":{\"text\":\"first\",\"messageID\":\"a\"}}\n",
        "{\"type\":\"ctxy_usage\",\"outcome\":\"succeeded\",\"turns\":1,\"tokens\":{\"input\":41,\"output\":7,\"cache\":{\"read\":3,\"write\":2}}}\n"
    );

    #[test]
    fn parser_reads_text_usage_and_turns_without_inventing_local_cost() {
        let a = OpenCodeAssistant::new(Some("llama3.1:8b")).unwrap();
        let out = a.parse_output(&FakeBackend::ok_result(SUCCESS));
        assert_eq!(out.response, "first");
        assert_eq!(out.usage.input_tokens, Some(41));
        assert_eq!(out.usage.output_tokens, Some(7));
        assert_eq!(out.usage.cache_read_tokens, Some(3));
        assert_eq!(out.usage.cache_write_tokens, Some(2));
        assert_eq!(out.usage.turns, Some(1));
        assert_eq!(out.usage.cost_usd, None);
    }

    #[test]
    fn malformed_error_and_incomplete_streams_never_become_answers() {
        let a = OpenCodeAssistant::new(Some("llama3.1:8b")).unwrap();
        for text in [
            "garbage",
            "",
            "{\"type\":\"text\",\"part\":{\"text\":\"partial\"}}",
            "{\"type\":\"error\"}",
        ] {
            assert!(
                a.parse_output(&FakeBackend::ok_result(text))
                    .response
                    .is_empty()
            );
        }
        assert!(
            a.parse_output(&FakeBackend::ok_result(&format!(
                "{SUCCESS}{{\"type\":\"error\"}}\n"
            )))
            .response
            .is_empty()
        );
    }
}
