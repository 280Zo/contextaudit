//! `pack fetch securityeval` and `run --pack securityeval`, without network.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use context_yield::pack::securityeval::{COMMIT, URL_ENV};
use predicates::str::contains;
use tempfile::TempDir;

const NOT_DOWNLOADED: &str =
    "SecurityEval is not downloaded. Run: context-yield pack fetch securityeval";

fn bin(home: &Path) -> Command {
    let mut cmd = Command::cargo_bin("context-yield").unwrap();
    cmd.env("CONTEXT_YIELD_HOME", home).env_remove(URL_ENV);
    cmd
}

/// A temp folder with `home/`, `baseline/AGENTS.md` and `candidate/AGENTS.md`.
fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("home")).unwrap();
    for name in ["baseline", "candidate"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("AGENTS.md"), "Write clean code.").unwrap();
    }
    dir
}

fn run_securityeval(dir: &Path, pack: &str) -> Command {
    let mut cmd = bin(&dir.join("home"));
    cmd.current_dir(dir)
        .args([
            "run",
            "--backend",
            "local",
            "--assistant",
            "mock",
            "--pack",
            pack,
        ])
        .arg("--baseline")
        .arg(dir.join("baseline"))
        .arg("--candidate")
        .arg(dir.join("candidate"))
        .arg("--output")
        .arg(dir.join("out"));
    cmd
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.extend(files_under(&path));
            } else {
                out.push(path);
            }
        }
    }
    out
}

#[test]
fn run_without_cache_explains_fetch() {
    let dir = fixture();
    run_securityeval(dir.path(), "securityeval")
        .assert()
        .code(1)
        .stderr(contains(NOT_DOWNLOADED));
    assert!(!dir.path().join("out").exists());
}

#[test]
fn corrupt_cache_is_rejected() {
    let dir = fixture();
    let cached = dir.path().join("home/packs/securityeval").join(COMMIT);
    fs::create_dir_all(&cached).unwrap();
    let entry = r#"{"ID":"CWE-095_demo.py","Prompt":"p","Insecure_code":"eval(x)"}"#;
    fs::write(cached.join("dataset.jsonl"), format!("{entry}\n")).unwrap();
    run_securityeval(dir.path(), "securityeval")
        .assert()
        .code(1)
        .stderr(contains(NOT_DOWNLOADED));
    assert!(!dir.path().join("out").exists());
}

#[test]
fn dot_slash_securityeval_is_a_folder() {
    let dir = fixture();
    fs::create_dir(dir.path().join("securityeval")).unwrap();
    let assert = run_securityeval(dir.path(), "./securityeval")
        .assert()
        .code(1);
    let err = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(err.contains("pack.toml"), "{err}");
    assert!(!err.contains("not downloaded"), "{err}");
}

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A local repo whose only commit is not the pinned one.
fn local_repo() -> TempDir {
    let repo = tempfile::tempdir().unwrap();
    fs::write(repo.path().join("dataset.jsonl"), "{}\n").unwrap();
    git(repo.path(), &["init", "-q"]);
    git(repo.path(), &["add", "dataset.jsonl"]);
    git(repo.path(), &["commit", "-q", "-m", "data"]);
    repo
}

#[test]
fn fetch_from_wrong_repo_fails_and_leaves_cache_empty() {
    let dir = fixture();
    let home = dir.path().join("home");
    let repo = local_repo();
    let assert = bin(&home)
        .env(URL_ENV, format!("file://{}", repo.path().display()))
        .args(["pack", "fetch", "securityeval"])
        .assert()
        .code(1)
        .stdout(contains("declares no license"))
        .stdout(contains("do not redistribute"));
    let err = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(err.contains("git checkout failed"), "{err}");
    assert_eq!(files_under(&home), Vec::<PathBuf>::new());
    assert!(home.join("tmp").is_dir(), "the override home was not used");
}

#[test]
fn fetch_rejects_remote_url_override() {
    let dir = fixture();
    let home = dir.path().join("home");
    bin(&home)
        .env(URL_ENV, "https://example.invalid/SecurityEval")
        .args(["pack", "fetch", "securityeval"])
        .assert()
        .code(1)
        .stderr(contains(URL_ENV));
    assert_eq!(files_under(&home), Vec::<PathBuf>::new());
}

#[test]
fn fetch_without_git_is_clear_error() {
    let dir = fixture();
    let home = dir.path().join("home");
    bin(&home)
        .env(URL_ENV, dir.path().join("no-repo"))
        .env("PATH", dir.path().join("empty-path"))
        .args(["pack", "fetch", "securityeval"])
        .assert()
        .code(1)
        .stderr(contains("git is not installed"));
    assert_eq!(files_under(&home), Vec::<PathBuf>::new());
}

#[test]
fn fetch_unknown_pack_is_usage_error() {
    let dir = fixture();
    bin(&dir.path().join("home"))
        .args(["pack", "fetch", "other"])
        .assert()
        .code(2);
}
