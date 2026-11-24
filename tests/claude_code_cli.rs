//! The claude-code assistant's credential flow at the command line. Every case
//! uses a made-up home folder with made-up files, so a real login or config on
//! this machine is never read, and none of them reaches Docker or a network.

use std::os::unix::fs::PermissionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

use assert_cmd::Command;
use predicates::str::contains;

const KEY: &str = "sk-ant-test-KEYSENTINEL-1234";
const ACCESS: &str = "acc-test-ACCESSSENTINEL-5678";
const REFRESH: &str = "ref-test-REFRESHSENTINEL-9012";
const LONG: &str = "sk-ant-oat01-LONGSENTINEL-0123456789abcdefghij";

struct Setup {
    dir: tempfile::TempDir,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for variant in ["baseline", "candidate"] {
            let folder = dir.path().join(variant);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("CLAUDE.md"), format!("# {variant}\n")).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("home/.config/contextaudit")).unwrap();
        std::fs::create_dir_all(dir.path().join("home/.claude")).unwrap();
        Self { dir }
    }

    fn home(&self) -> std::path::PathBuf {
        self.dir.path().join("home")
    }

    fn private_file(&self, relative: &str, text: &str, mode: u32) {
        let path = self.home().join(relative);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn config(&self, mode: u32) {
        self.private_file(
            ".config/contextaudit/config.toml",
            &format!("[claude-code]\napi_key = \"{KEY}\"\n"),
            mode,
        );
    }

    fn login(&self, expires_in_minutes: u64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        self.private_file(
            ".claude/.credentials.json",
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{ACCESS}","refreshToken":"{REFRESH}","expiresAt":{}}}}}"#,
                now + expires_in_minutes * 60_000
            ),
            0o600,
        );
    }

    fn run(&self) -> Command {
        let mut command = Command::cargo_bin("contextaudit").expect("binary builds");
        command
            .args(["run", "--assistant", "claude-code", "--pack"])
            .arg(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/packs/information-security"),
            )
            .arg("--baseline")
            .arg(self.dir.path().join("baseline"))
            .arg("--candidate")
            .arg(self.dir.path().join("candidate"))
            .arg("--output")
            .arg(self.dir.path().join("out"))
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
            // Never reach a real Docker daemon from these tests.
            .env("DOCKER_HOST", "unix:///nonexistent.sock");
        command
    }

    fn nothing_was_written(&self) -> bool {
        !self.dir.path().join("out").exists()
    }

    /// A stand-in `claude` that answers `setup-token` with `body`, on a PATH
    /// of its own, so the real `claude` is never run.
    fn fake_claude(&self, body: &str) -> String {
        let bin = self.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("claude");
        std::fs::write(
            &script,
            format!("#!/bin/sh\n[ \"$1\" = setup-token ] || exit 9\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        format!("{}:/usr/bin:/bin", bin.display())
    }
}

fn everything(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn assert_no_secret(text: &str) {
    for secret in [KEY, ACCESS, REFRESH, "SENTINEL-BAD"] {
        assert!(!text.contains(secret), "a secret leaked: {text}");
    }
}

#[test]
fn nothing_configured_lists_every_way_to_fix_it_with_this_machines_config_path() {
    let setup = Setup::new();
    let output = setup
        .run()
        .assert()
        .code(2)
        .stderr(contains("ANTHROPIC_API_KEY"))
        .stderr(contains("--claude-login"))
        .stderr(contains("claude setup-token"))
        .stderr(contains("chmod 600"))
        .get_output()
        .clone();
    let text = everything(&output);
    assert!(text.contains(".config/contextaudit/config.toml"), "{text}");
    assert!(setup.nothing_was_written());
}

#[test]
fn a_candidate_folder_with_only_agents_md_is_refused_before_anything_runs() {
    let setup = Setup::new();
    let candidate = setup.dir.path().join("candidate");
    std::fs::remove_file(candidate.join("CLAUDE.md")).unwrap();
    std::fs::write(candidate.join("AGENTS.md"), "# candidate\n").unwrap();
    let output = setup
        .run()
        .env("ANTHROPIC_API_KEY", KEY)
        .args(["--backend", "docker"])
        .assert()
        .code(2)
        .stderr(contains("candidate folder has AGENTS.md"))
        .stderr(contains("CLAUDE.md"))
        .get_output()
        .clone();
    let text = everything(&output);
    assert!(!text.contains("Docker is not available"), "{text}");
    assert_no_secret(&text);
    assert!(setup.nothing_was_written());
}

#[test]
fn an_unusable_api_key_is_refused_without_echoing_it() {
    let setup = Setup::new();
    let output = setup
        .run()
        .env("ANTHROPIC_API_KEY", "has a space SENTINEL-BAD")
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
    assert!(setup.nothing_was_written());
}

#[test]
fn a_config_file_others_can_read_is_refused() {
    let setup = Setup::new();
    setup.config(0o644);
    let output = setup
        .run()
        .assert()
        .code(2)
        .stderr(contains("chmod 600"))
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
}

#[test]
fn a_private_config_key_is_used_and_named_but_never_shown() {
    let setup = Setup::new();
    setup.config(0o600);
    let output = setup
        .run()
        .args(["--backend", "docker"])
        .assert()
        .failure()
        .stderr(contains(
            "Claude credential: an API key from your contextaudit config file",
        ))
        .stderr(contains("Docker is not available"))
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
    assert!(setup.nothing_was_written());
}

#[test]
fn an_environment_api_key_is_used_and_named_but_never_shown() {
    let setup = Setup::new();
    let output = setup
        .run()
        .args(["--backend", "docker"])
        .env("ANTHROPIC_API_KEY", KEY)
        .assert()
        .failure()
        .stderr(contains(
            "an API key from the environment variable ANTHROPIC_API_KEY",
        ))
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
}

#[test]
fn the_claude_login_is_not_used_without_permission() {
    let setup = Setup::new();
    setup.login(180);
    let output = setup
        .run()
        .assert()
        .code(2)
        .stderr(contains("--claude-login short"))
        .stderr(contains("--claude-login long"))
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
    assert!(setup.nothing_was_written());
}

#[test]
fn with_the_flag_only_the_access_token_of_the_login_is_used_and_never_shown() {
    let setup = Setup::new();
    setup.login(180);
    let output = setup
        .run()
        .args(["--claude-login", "short", "--backend", "docker"])
        .assert()
        .failure()
        .stderr(contains(
            "Claude credential: your Claude login (short-lived token",
        ))
        .stderr(contains("Docker is not available"))
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
}

#[test]
fn a_login_about_to_expire_is_refused_with_how_to_refresh_it() {
    let setup = Setup::new();
    setup.login(5);
    let output = setup
        .run()
        .args(["--claude-login", "short"])
        .assert()
        .code(2)
        .stderr(contains("minutes left"))
        .stderr(contains("--claude-login long"))
        .get_output()
        .clone();
    assert_no_secret(&everything(&output));
}

#[test]
fn a_long_run_creates_a_token_with_claude_setup_token_and_hides_it() {
    let setup = Setup::new();
    setup.login(5);
    let path = setup.fake_claude(&format!("echo 'Opening browser...'\necho '{LONG}'"));
    let output = setup
        .run()
        .args(["--claude-login", "long", "--backend", "docker"])
        .env("PATH", path)
        .assert()
        .failure()
        .stderr(contains("Opening browser..."))
        .stderr(contains("[token hidden]"))
        .stderr(contains(
            "Claude credential: a long-lived token created with `claude setup-token`",
        ))
        .stderr(contains("Docker is not available"))
        .get_output()
        .clone();
    let text = everything(&output);
    assert_no_secret(&text);
    assert!(!text.contains("LONGSENTINEL"), "{text}");
    assert!(setup.nothing_was_written());
}

#[test]
fn a_long_run_whose_setup_token_fails_stops_before_anything_runs() {
    let setup = Setup::new();
    setup.login(180);
    let path = setup.fake_claude("echo 'Authorization cancelled.'\nexit 1");
    setup
        .run()
        .args(["--claude-login", "long"])
        .env("PATH", path)
        .assert()
        .code(2)
        .stderr(contains("`claude setup-token` did not produce a token"))
        .stderr(contains("status 1"));
    assert!(setup.nothing_was_written());
}

#[test]
fn the_local_backend_is_still_refused_and_no_secret_appears() {
    let setup = Setup::new();
    let output = setup
        .run()
        .args(["--backend", "local"])
        .env("ANTHROPIC_API_KEY", KEY)
        .assert()
        .failure()
        .get_output()
        .clone();
    let text = everything(&output);
    assert_no_secret(&text);
    assert!(
        text.contains("isolat") || text.contains("--backend docker"),
        "{text}"
    );
    assert!(setup.nothing_was_written());
}
