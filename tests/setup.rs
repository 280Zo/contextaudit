//! `contextaudit setup`: the step plan, and refusing without Docker.

use assert_cmd::Command;
use contextaudit::assistant::mock::IMAGE_REFERENCE as MOCK_IMAGE;
use contextaudit::cli::{SetupArgs, SetupAssistant};
use contextaudit::error::ExitCode;
use contextaudit::network::RELAY_IMAGE;
use contextaudit::setup::{PackImage, SetupStep, plan};
use predicates::str::contains;

/// Each step as text, `build <tag>` or `pull <reference>`.
fn describe(steps: &[SetupStep]) -> Vec<String> {
    steps
        .iter()
        .map(|step| match step {
            SetupStep::Build(recipe) => format!("build {}", recipe.image),
            SetupStep::Pull { image, pack: None } => format!("pull {image}"),
            SetupStep::Pull {
                image,
                pack: Some(pack),
            } => format!("pull {image} for {pack}"),
        })
        .collect()
}

#[test]
fn plan_defaults_to_both_assistants_and_node() {
    let args = SetupArgs { assistants: vec![] };
    assert_eq!(
        describe(&plan(&args, &[])),
        [
            "build contextaudit/claude-code:2.1.308".to_owned(),
            "build contextaudit/opencode:2.1.3".to_owned(),
            "build contextaudit/node-candidate:1".to_owned(),
            format!("pull {RELAY_IMAGE}"),
            format!("pull {MOCK_IMAGE}"),
        ]
    );
}

#[test]
fn plan_with_one_assistant_builds_it_and_node() {
    let args = SetupArgs {
        assistants: vec![SetupAssistant::Opencode],
    };
    assert_eq!(
        describe(&plan(&args, &[])),
        [
            "build contextaudit/opencode:2.1.3".to_owned(),
            "build contextaudit/node-candidate:1".to_owned(),
            format!("pull {RELAY_IMAGE}"),
            format!("pull {MOCK_IMAGE}"),
        ]
    );
    let args = SetupArgs {
        assistants: vec![SetupAssistant::ClaudeCode, SetupAssistant::ClaudeCode],
    };
    assert_eq!(
        describe(&plan(&args, &[])),
        [
            "build contextaudit/claude-code:2.1.308".to_owned(),
            "build contextaudit/node-candidate:1".to_owned(),
            format!("pull {RELAY_IMAGE}"),
            format!("pull {MOCK_IMAGE}"),
        ]
    );
}

#[test]
fn plan_pulls_relay_and_pack_images_once() {
    let python = format!("python@sha256:{}", "b".repeat(64));
    let ruby = format!("ruby@sha256:{}", "c".repeat(64));
    let needed = |pack: &str, image: &str| PackImage {
        pack: pack.to_owned(),
        image: image.to_owned(),
    };
    let packs = [
        needed("one", &python),
        needed("one", RELAY_IMAGE),
        needed("one", "contextaudit/node-candidate:1"),
        needed("two", "busybox:1.37"),
        needed("two", MOCK_IMAGE),
        needed("two", &ruby),
        needed("two", &python),
    ];
    let steps = describe(&plan(&SetupArgs { assistants: vec![] }, &packs));
    assert_eq!(
        steps[3..],
        [
            format!("pull {RELAY_IMAGE}"),
            format!("pull {MOCK_IMAGE}"),
            format!("pull {python} for one"),
            format!("pull {ruby} for two"),
        ]
    );
    assert_eq!(steps.len(), 7);
}

#[test]
fn setup_without_docker_fails_before_any_step() {
    let assert = Command::cargo_bin("contextaudit")
        .unwrap()
        .env("DOCKER_HOST", "unix:///nonexistent.sock")
        .arg("setup")
        .assert()
        .code(ExitCode::Usage as i32)
        .stderr(contains("Docker"))
        .stderr(contains("setup needs Docker"));
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    assert!(!stdout.contains("Building"), "{stdout}");
    assert!(!stdout.contains("Pulling"), "{stdout}");
    assert!(!stdout.contains("already"), "{stdout}");
}

#[test]
fn setup_help_mentions_network() {
    Command::cargo_bin("contextaudit")
        .unwrap()
        .args(["setup", "--help"])
        .assert()
        .success()
        .stdout(contains("network"))
        .stdout(contains("Docker"));
}
