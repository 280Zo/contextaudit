//! `pack add`, `pack list`, `pack remove` and `run --pack <installed name>`,
//! with local folders and local git repositories only.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use tempfile::TempDir;
mod support;

const RECORD: &str = ".contextaudit-source.toml";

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

fn bin(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("contextaudit").unwrap();
    cmd.env("CONTEXTAUDIT_HOME", dir.join("home"))
        .env("DOCKER_HOST", "unix:///nonexistent.sock")
        .current_dir(dir);
    cmd
}

/// A valid one-scenario pack at `root` named `name`.
fn pack(root: &Path, name: &str) {
    support::synthetic_pack(root, 1);
    let manifest = root.join("pack.toml");
    let text = fs::read_to_string(&manifest)
        .unwrap()
        .replace("synthetic-scheduler", name);
    fs::write(manifest, text).unwrap();
}

fn installed(dir: &Path) -> PathBuf {
    dir.join("home/installed-packs")
}

fn entries(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .map(|read| {
            read.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn add(dir: &Path, source: &str) -> assert_cmd::assert::Assert {
    bin(dir).args(["pack", "add", source]).assert()
}

fn stderr(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stderr.clone()).unwrap()
}

fn stdout(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stdout.clone()).unwrap()
}

fn run(dir: &Path, pack: &str) -> assert_cmd::assert::Assert {
    bin(dir)
        .args(["run", "--assistant", "mock=aware", "--pack", pack])
        .arg("--baseline")
        .arg(dir.join("baseline"))
        .arg("--candidate")
        .arg(dir.join("candidate"))
        .arg("--output")
        .arg(dir.join("out"))
        .assert()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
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
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Commits everything in `repo` and returns the commit.
fn commit_all(repo: &Path) -> String {
    git(repo, &["init", "-q"]);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "packs"]);
    git(repo, &["rev-parse", "HEAD"])
}

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

#[test]
fn add_folder_then_run_resolves_by_name() {
    let dir = fixture();
    let src = dir.path().join("src-pack");
    pack(&src, "demo-pack");
    let assert = add(dir.path(), src.to_str().unwrap()).code(0);
    assert!(stdout(&assert).contains("demo-pack"), "{}", stdout(&assert));
    let dest = installed(dir.path()).join("demo-pack");
    assert!(dest.join("pack.toml").is_file());
    let record: toml::Table = fs::read_to_string(dest.join(RECORD))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        record["source"].as_str(),
        Some(fs::canonicalize(&src).unwrap().to_str().unwrap())
    );
    assert!(record.get("commit").is_none());
    assert!(
        chrono::DateTime::parse_from_rfc3339(record["added"].as_str().unwrap()).is_ok(),
        "{record:?}"
    );
    // The record file does not change what the pack is.
    assert_eq!(
        contextaudit::pack::load_pack(&dest).unwrap().hash,
        contextaudit::pack::load_pack(&src).unwrap().hash
    );

    // The pack loads by name; the run then stops at the missing Docker.
    let err = stderr(&run(dir.path(), "demo-pack").code(1));
    assert!(err.starts_with("Docker is not available:"), "{err}");
}

#[test]
fn existing_folder_beats_installed_name() {
    let dir = fixture();
    let src = dir.path().join("src-pack");
    pack(&src, "demo-pack");
    add(dir.path(), src.to_str().unwrap()).code(0);
    // A local folder with the same name is used, even though it is no pack.
    fs::create_dir(dir.path().join("demo-pack")).unwrap();
    let err = stderr(&run(dir.path(), "demo-pack").code(1));
    assert!(err.contains("pack.toml"), "{err}");
    assert!(!err.contains("Docker"), "{err}");
}

#[test]
fn add_git_records_commit() {
    let dir = fixture();
    let repo = dir.path().join("repo");
    pack(&repo, "git-pack");
    let commit = commit_all(&repo);
    let url = file_url(&repo);
    let assert = add(dir.path(), &url).code(0);
    assert!(stdout(&assert).contains(&commit), "{}", stdout(&assert));
    let dest = installed(dir.path()).join("git-pack");
    assert!(!dest.join(".git").exists(), "the clone's .git was copied");
    let record: toml::Table = fs::read_to_string(dest.join(RECORD))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(record["source"].as_str(), Some(url.as_str()));
    assert_eq!(record["commit"].as_str(), Some(commit.as_str()));
    assert_eq!(entries(&installed(dir.path())), ["git-pack"]);
}

#[test]
fn add_git_subfolder() {
    let dir = fixture();
    let repo = dir.path().join("repo");
    pack(&repo.join("packs/one"), "one");
    pack(&repo.join("packs/two"), "two");
    let commit = commit_all(&repo);
    let source = format!("{}#packs/two", file_url(&repo));
    add(dir.path(), &source).code(0);
    assert_eq!(entries(&installed(dir.path())), ["two"]);
    let record: toml::Table = fs::read_to_string(installed(dir.path()).join("two").join(RECORD))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(record["source"].as_str(), Some(source.as_str()));
    assert_eq!(record["commit"].as_str(), Some(commit.as_str()));

    let missing = format!("{}#packs/three", file_url(&repo));
    add(dir.path(), &missing).code(1);
    assert_eq!(entries(&installed(dir.path())), ["two"]);
}

#[test]
fn subfolder_with_dotdot_or_absolute_is_refused_before_clone() {
    let dir = fixture();
    // No repository exists here: a clone attempt would fail with a git error.
    let url = file_url(&dir.path().join("no-repo"));
    for sub in ["../x", "a/../../x", "/abs", "", "a//b"] {
        let assert = add(dir.path(), &format!("{url}#{sub}")).code(1);
        let err = stderr(&assert);
        assert!(err.contains("subfolder"), "{sub}: {err}");
        assert!(!err.contains("git clone"), "{sub}: {err}");
    }
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());
}

#[test]
fn unsupported_url_schemes_are_refused() {
    let dir = fixture();
    for source in [
        "ext::sh -c touch% /tmp/opencode/pwned",
        "http://example.invalid/packs.git",
        "fd::17",
        "https://user:token@example.invalid/packs.git",
        "ssh://u:token@example.invalid/x",
        "git@u:token@example.invalid:x",
        "file://u:token@example.invalid/x",
    ] {
        let assert = add(dir.path(), source).code(1);
        let err = stderr(&assert);
        assert!(err.contains("not accepted"), "{source}: {err}");
        assert!(!err.contains("token"), "{source}: {err}");
    }
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn control_characters_in_the_source_are_not_printed() {
    let dir = fixture();
    let src = dir.path().join("src-\u{1b}[31m-pack");
    pack(&src, "ctrl-pack");
    let added = stdout(&add(dir.path(), src.to_str().unwrap()).code(0));
    assert!(!added.contains('\u{1b}'), "{added:?}");
    assert!(added.contains("src-?[31m-pack"), "{added:?}");
    let listed = stdout(&bin(dir.path()).args(["pack", "list"]).assert().code(0));
    assert!(!listed.contains('\u{1b}'), "{listed:?}");
    assert!(listed.contains("src-?[31m-pack"), "{listed:?}");
}

#[test]
fn hosts_starting_with_dash_are_refused_before_clone() {
    let dir = fixture();
    for source in ["ssh://-oProxyCommand=x/y", "git@-oFoo:x", "ssh://u@-ofoo/x"] {
        let assert = add(dir.path(), source).code(1);
        let err = stderr(&assert);
        assert!(err.contains("must not start with '-'"), "{source}: {err}");
        assert!(!err.contains("git clone"), "{source}: {err}");
    }
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn symlink_in_source_is_refused_and_nothing_installed() {
    let dir = fixture();
    let src = dir.path().join("src-pack");
    pack(&src, "linked");
    let outside = dir.path().join("outside.txt");
    fs::write(&outside, "outside").unwrap();
    std::os::unix::fs::symlink(&outside, src.join("scenarios/s1/extra.txt")).unwrap();
    let err = stderr(&add(dir.path(), src.to_str().unwrap()).code(1));
    assert!(err.contains("symlink"), "{err}");
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());

    // The same through git.
    let repo = dir.path().join("repo");
    fs::rename(&src, &repo).unwrap();
    commit_all(&repo);
    let err = stderr(&add(dir.path(), &file_url(&repo)).code(1));
    assert!(err.contains("symlink"), "{err}");
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());

    // A symlinked source folder itself is refused too.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&repo, &link).unwrap();
    let err = stderr(&add(dir.path(), link.to_str().unwrap()).code(1));
    assert!(err.contains("symlink"), "{err}");
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());
}

#[test]
fn second_add_needs_force() {
    let dir = fixture();
    let src = dir.path().join("src-pack");
    pack(&src, "demo-pack");
    add(dir.path(), src.to_str().unwrap()).code(0);
    let dest = installed(dir.path()).join("demo-pack");
    fs::write(src.join("notes.md"), "second").unwrap();

    let err = stderr(&add(dir.path(), src.to_str().unwrap()).code(1));
    assert!(err.contains("--force"), "{err}");
    assert!(!dest.join("notes.md").exists());

    // A forced add of an invalid copy keeps the old one.
    let broken = dir.path().join("broken");
    pack(&broken, "demo-pack");
    fs::remove_file(broken.join("scenarios/s1/prompt.py")).unwrap();
    bin(dir.path())
        .args(["pack", "add", "--force", broken.to_str().unwrap()])
        .assert()
        .code(1);
    assert!(dest.join("scenarios/s1/prompt.py").is_file());

    bin(dir.path())
        .args(["pack", "add", "--force", src.to_str().unwrap()])
        .assert()
        .code(0);
    assert_eq!(fs::read_to_string(dest.join("notes.md")).unwrap(), "second");
    assert_eq!(entries(&installed(dir.path())), ["demo-pack"]);
}

#[test]
fn list_is_sorted_and_remove_deletes() {
    let dir = fixture();
    let empty = bin(dir.path()).args(["pack", "list"]).assert().code(0);
    assert!(stdout(&empty).contains("No packs"), "{}", stdout(&empty));
    for name in ["zeta", "alpha", "mid-1"] {
        let src = dir.path().join(format!("src-{name}"));
        pack(&src, name);
        add(dir.path(), src.to_str().unwrap()).code(0);
    }
    let listed = stdout(&bin(dir.path()).args(["pack", "list"]).assert().code(0));
    let names: Vec<&str> = listed
        .lines()
        .map(|line| line.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "mid-1", "zeta"], "{listed}");
    assert!(listed.contains("src-alpha"), "{listed}");

    bin(dir.path())
        .args(["pack", "remove", "mid-1"])
        .assert()
        .code(0);
    assert_eq!(entries(&installed(dir.path())), ["alpha", "zeta"]);
    let err = stderr(
        &bin(dir.path())
            .args(["pack", "remove", "mid-1"])
            .assert()
            .code(1),
    );
    assert!(err.contains("contextaudit pack list"), "{err}");

    // Names that could reach outside the installed packs are refused.
    fs::create_dir(dir.path().join("home/keep")).unwrap();
    for bad in ["../keep", "..", "/tmp", "Alpha", "a/b"] {
        bin(dir.path())
            .args(["pack", "remove", bad])
            .assert()
            .code(1);
    }
    assert!(dir.path().join("home/keep").is_dir());
    assert_eq!(entries(&installed(dir.path())), ["alpha", "zeta"]);
}

#[test]
fn unknown_pack_name_mentions_pack_list() {
    let dir = fixture();
    let err = stderr(&run(dir.path(), "not-installed").code(1));
    assert!(err.contains("contextaudit pack list"), "{err}");
    assert!(!dir.path().join("out").exists());
}

#[test]
fn invalid_pack_is_refused() {
    let dir = fixture();
    // Not a pack at all.
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let err = stderr(&add(dir.path(), empty.to_str().unwrap()).code(1));
    assert!(err.contains("pack.toml"), "{err}");
    // A valid pack whose name cannot be a folder name.
    for name in ["Bad Name", "../escape", "securityeval"] {
        let src = dir.path().join(format!("src-{}", name.len()));
        let _ = fs::remove_dir_all(&src);
        pack(&src, name);
        let err = stderr(&add(dir.path(), src.to_str().unwrap()).code(1));
        assert!(err.contains("pack name"), "{name}: {err}");
    }
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());
}

#[test]
fn missing_git_says_git_is_required() {
    let dir = fixture();
    let err = stderr(
        &bin(dir.path())
            .env("PATH", dir.path().join("empty-path"))
            .args(["pack", "add", "https://example.invalid/packs.git"])
            .assert()
            .code(1),
    );
    assert!(err.contains("`git` is required"), "{err}");
    assert_eq!(entries(&installed(dir.path())), Vec::<String>::new());
}
