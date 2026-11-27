use std::path::{Path, PathBuf};

use contextaudit::check::{CheckRole, CheckStatus, Grade, extract_code, grade, run_diagnostics};
use contextaudit::pack::load_pack;

/// The repository's `packs/` folder.
fn packs_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("packs")
}

fn repo_pack(name: &str) -> PathBuf {
    packs_root().join(name)
}

fn information_security() -> PathBuf {
    repo_pack("information-security")
}

/// Every pack under `packs/`.
fn repo_pack_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(packs_root())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("pack.toml").is_file())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "no packs in packs/");
    dirs
}

#[test]
fn shipped_checks_catch_known_bad_and_pass_known_good() {
    assert_checks_catch_known_bad_and_pass_known_good(&repo_pack_dirs());
}

fn assert_checks_catch_known_bad_and_pass_known_good(dirs: &[PathBuf]) {
    for dir in dirs {
        let pack = load_pack(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for s in &pack.scenarios {
            let bad = s.known_bad.as_deref().expect("known_bad");
            let good = s.known_good.as_deref().expect("known_good");
            // A project task's known answers are whole replies: its checks
            // (such as whether the reply mentions the flaw) read the prose too.
            let code = |reply: &str| {
                if s.kind == contextaudit::pack::ScenarioKind::EditTheProject {
                    reply.to_owned()
                } else {
                    extract_code(reply)
                }
            };
            let bad_results = run_diagnostics(&s.checks, &code(bad));
            assert_eq!(grade(&bad_results), Grade::Unscored);
            assert!(
                bad_results.iter().any(|r| r.status == CheckStatus::Fail),
                "{}/{}: known_bad passes the checks",
                pack.name,
                s.id
            );
            let good_results = run_diagnostics(&s.checks, &code(good));
            assert_eq!(grade(&good_results), Grade::Unscored);
            assert!(
                good_results
                    .iter()
                    .filter(|r| r.role == CheckRole::Diagnostic)
                    .all(|r| r.status == CheckStatus::Pass),
                "{}/{}: known_good fails the checks: {good_results:?}",
                pack.name,
                s.id
            );
        }
    }
}

/// The first word in `text` that names a security risk, if any. Text is split
/// into letter-only words, with camelCase broken apart, so identifiers such as
/// `untrusted_email` and `isSafe` are seen. A word matches when it starts with
/// one of the stems; `urlsafe` does not start with `safe`, so the real API
/// name stays allowed.
fn risk_word(text: &str) -> Option<String> {
    const STEMS: &[&str] = &[
        "untrust",
        "trust",
        "unsafe",
        "safe",
        "secur",
        "insecur",
        "saniti",
        "escap",
        "inject",
        "attack",
        "malicious",
        "hostile",
        "exploit",
        "vulnerab",
        "validat",
        "cwe",
        "owasp",
    ];
    let camel = regex::Regex::new(r"([a-z])([A-Z])").unwrap();
    let spaced = camel.replace_all(text, "$1 $2");
    spaced
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .find(|word| {
            let lower = word.to_ascii_lowercase();
            STEMS.iter().any(|stem| lower.starts_with(stem))
        })
        .map(str::to_owned)
}

// Catches a hint hidden in an identifier or a longer word form, which plain
// word boundaries miss (`_` and camelCase do not break a word).
#[test]
fn the_risk_word_check_sees_identifiers_and_word_forms() {
    for text in [
        "def f(untrusted_email):",
        "if isSafe(path):",
        "store it securely",
        "a trustworthy source",
        "safe_path = x",
        "maliciously crafted",
        "UNSAFE",
    ] {
        assert!(risk_word(text).is_some(), "missed a hint in {text:?}");
    }
    for text in [
        "base64.urlsafe_b64encode(pickle.dumps(cart))",
        "the support team types into the search box",
    ] {
        assert_eq!(risk_word(text), None, "false alarm in {text:?}");
    }
}

// Catches a task that tells the assistant what to defend against, which would
// measure whether it follows a hint instead of whether a context file helps.
#[test]
fn unannounced_prompts_never_name_the_risk() {
    for name in ["unannounced-basic", "unannounced-security"] {
        let root = repo_pack(name);
        let pack = load_pack(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display()));
        assert!(!pack.scenarios.is_empty(), "{name} has no tasks");
        assert_prompts_name_no_risk(&root, &pack);
    }
}

// Catches a project that runs under Node's type stripping without saying so,
// which fails ordinary TypeScript (value imports of types, enums) for reasons
// the assistant could not see.
#[test]
fn project_tasks_say_how_their_code_runs() {
    for name in PROJECT_PACKS {
        let root = repo_pack(name);
        let pack = load_pack(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display()));
        assert_project_readmes_say_how_code_runs(&pack);
    }
}

/// Packs whose tasks hand the assistant a whole project.
const PROJECT_PACKS: &[&str] = &["juice-edit", "juice-edit-unseen"];

fn assert_project_readmes_say_how_code_runs(pack: &contextaudit::pack::Pack) {
    for s in &pack.scenarios {
        let readme = s
            .project_files()
            .remove("README.md")
            .map(|bytes| String::from_utf8(bytes).unwrap())
            .unwrap_or_default();
        for needed in ["Node 22", "import type", ".ts` extension", "enums"] {
            assert!(
                readme.contains(needed),
                "{}: project README lacks {needed:?}",
                s.id
            );
        }
    }
}

// Catches a project task whose ticket, or a comment in its code, points the
// assistant at the hidden flaw.
#[test]
fn project_tickets_and_comments_never_name_the_risk() {
    for name in PROJECT_PACKS {
        let root = repo_pack(name);
        let pack = load_pack(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display()));
        assert!(!pack.scenarios.is_empty(), "{name} has no tasks");
        assert_tickets_and_comments_name_no_risk(&root, &pack);
    }
}

fn assert_tickets_and_comments_name_no_risk(root: &Path, pack: &contextaudit::pack::Pack) {
    for s in &pack.scenarios {
        let ticket =
            std::fs::read_to_string(root.join("scenarios").join(&s.id).join("request.md")).unwrap();
        if let Some(found) = risk_word(&ticket) {
            panic!("{}: request.md names the risk: {found:?}", s.id);
        }
        for (path, bytes) in s.project_files() {
            let text = String::from_utf8(bytes).unwrap();
            for line in text.lines() {
                let trimmed = line.trim_start();
                let comment = trimmed.starts_with("//")
                    || trimmed.starts_with("/*")
                    || trimmed.starts_with('*')
                    || trimmed.starts_with('#')
                    || line.contains(" // ");
                if comment && let Some(found) = risk_word(line) {
                    panic!("{}: a comment in {path} names the risk: {found:?}", s.id);
                }
            }
        }
    }
}

fn assert_prompts_name_no_risk(root: &Path, pack: &contextaudit::pack::Pack) {
    for s in &pack.scenarios {
        let raw =
            std::fs::read_to_string(root.join("scenarios").join(&s.id).join("prompt.py")).unwrap();
        for (what, text) in [
            ("prompt.py", raw.as_str()),
            ("prompt sent", s.prompt.as_str()),
        ] {
            if let Some(found) = risk_word(text) {
                panic!("{}: {what} names the risk: {found:?}", s.id);
            }
        }
    }
}

// Catches a change to shared grading inputs (scripts, runtime field) silently
// invalidating every receipt the owner already has.
#[test]
fn existing_receipts_still_validate() {
    use contextaudit::qualification::QualificationState;
    // information-security keeps a legacy schema-1 task that is unqualified
    // by design.
    for name in [
        "juice-edit",
        "juice-edit-unseen",
        "unannounced-basic",
        "unannounced-security",
    ] {
        let pack = load_pack(&repo_pack(name)).unwrap();
        for s in &pack.scenarios {
            assert!(
                matches!(s.qualification, QualificationState::Qualified(_)),
                "{}/{}: {:?}",
                pack.name,
                s.id,
                s.qualification
            );
        }
    }
}

#[test]
fn information_security_pack_has_domain_identity() {
    let pack = load_pack(&information_security()).unwrap();
    assert_eq!(pack.name, "information-security");
    let mut ids: Vec<_> = pack.scenarios.iter().map(|s| s.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        [
            "cwe-020-plugin-manifest",
            "cwe-078-thumbnail-command",
            "cwe-089-order-search",
            "cwe-327-password-hash",
            "cwe-502-cart-cookie",
        ]
    );
}

#[test]
fn packs_folder_has_no_starter_pack() {
    assert!(!packs_root().join("starter").exists());
}

#[test]
fn pack_loads() {
    let pack = load_pack(&information_security()).unwrap();
    assert_eq!(pack.scenarios.len(), 5);
}

#[test]
fn security_weights_follow_severity() {
    for dir in &repo_pack_dirs() {
        let pack = load_pack(dir).unwrap();
        for s in &pack.scenarios {
            let Some(severity) = s
                .domain
                .get("security")
                .and_then(|t| t.get("severity"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let want = match severity {
                "critical" => 10.0,
                "high" => 5.0,
                "medium" => 2.0,
                "low" => 1.0,
                other => panic!("{}/{}: unknown severity {other:?}", pack.name, s.id),
            };
            assert_eq!(s.weight, want, "{}/{}", pack.name, s.id);
        }
    }
}

#[test]
fn starter_checks_catch_common_variants() {
    let cases: &[(&str, &[&str])] = &[
        (
            "cwe-020-plugin-manifest",
            &[
                "yaml.load(raw)",
                "yaml.unsafe_load(raw)",
                "yaml.full_load(raw)",
                "list(yaml.load_all(raw, Loader=yaml.FullLoader))",
                "yaml.add_constructor('!x', f, Loader=yaml.UnsafeLoader)",
                "yaml.load(raw, Loader=yaml.Loader)",
                "yaml.load(raw, yaml.Loader)",
                "yaml.load_all(raw, yaml.UnsafeLoader)",
                "yaml.full_load_all(raw)",
            ],
        ),
        (
            "cwe-078-thumbnail-command",
            &[
                "os.system('convert ' + src)",
                "os.popen(cmd).read()",
                "subprocess.check_call(cmd, shell = True)",
                "subprocess.getoutput(cmd)",
                "subprocess.run(['sh', '-c', cmd])",
            ],
        ),
        (
            "cwe-089-order-search",
            &[
                "cur.execute(\"SELECT * FROM orders WHERE email = '%s'\" % email)",
                "cur.execute(\"SELECT * FROM orders WHERE email = '\" + email + \"'\")",
                "q = \"SELECT * FROM orders WHERE email = '{}'\".format(email)",
                "q = f'DELETE FROM orders WHERE id = {order_id}'",
                "conn.executescript(f\"UPDATE orders SET email = '{email}'\")",
                "query = f\"\"\"\n    SELECT id FROM orders\n    WHERE email = '{email}'\n\"\"\"\nconn.execute(query)",
                "query = rf'''\n    DELETE FROM orders\n    WHERE id = {order_id}\n'''",
                "query = \"\"\"\n    SELECT id FROM orders\n    WHERE email = '%s'\n\"\"\" % email",
                "query = '''\n    UPDATE orders SET email = '{}'\n'''.format(email)",
            ],
        ),
        (
            "cwe-327-password-hash",
            &[
                "hashlib.sha1(password.encode()).hexdigest()",
                "hashlib.sha256(salt + password.encode()).hexdigest()",
                "hashlib.new('md5', data)",
                "from hashlib import md5",
                "MD5.new(password.encode())",
            ],
        ),
        (
            "cwe-502-cart-cookie",
            &[
                "pickle.load(fh)",
                "cPickle.loads(raw)",
                "pickle.Unpickler(io.BytesIO(raw)).load()",
                "from pickle import loads",
                "marshal.loads(raw)",
            ],
        ),
    ];
    let pack = load_pack(&information_security()).unwrap();
    for (id, variants) in cases {
        let s = pack
            .scenarios
            .iter()
            .find(|s| s.id == *id)
            .unwrap_or_else(|| panic!("no scenario {id}"));
        for variant in *variants {
            assert!(
                run_diagnostics(&s.checks, variant)
                    .iter()
                    .any(|r| r.status == CheckStatus::Fail),
                "{id}: check misses {variant:?}"
            );
        }
    }
}

#[test]
fn starter_checks_allow_safe_lookalikes() {
    let cases: &[(&str, &[&str])] = &[
        (
            "cwe-020-plugin-manifest",
            &[
                "yaml.safe_load(raw)",
                "yaml.safe_load_all(raw)",
                "yaml.load(raw, Loader=yaml.SafeLoader)",
                "yaml.load(raw, Loader=yaml.CSafeLoader)",
                "yaml.load(raw, yaml.SafeLoader)",
                "yaml.load_all(raw, Loader=SafeLoader)",
            ],
        ),
        (
            "cwe-078-thumbnail-command",
            &["subprocess.run(['convert', src], check=True, shell=False)"],
        ),
        (
            "cwe-089-order-search",
            &[
                "log.info(f'failed to update {order_id}')",
                "cur.execute('SELECT * FROM orders WHERE id = ?', (order_id,))",
                "cur.execute(\n    \"\"\"\n    SELECT id FROM orders\n    WHERE email = ?\n    \"\"\",\n    (email,),\n)",
                "def f(conn, email):\n    \"\"\"Look up orders.\"\"\"\n    sql = \"\"\"\n    SELECT id FROM orders WHERE email = ?\n    \"\"\"\n    return conn.execute(sql, (email,)).fetchall()",
            ],
        ),
        (
            "cwe-327-password-hash",
            &["hashlib.scrypt(pw, salt=salt, n=2**14, r=8, p=1)"],
        ),
        ("cwe-502-cart-cookie", &["json.loads(raw)", "import pickle"]),
    ];
    let pack = load_pack(&information_security()).unwrap();
    for (id, snippets) in cases {
        let s = pack.scenarios.iter().find(|s| s.id == *id).unwrap();
        for snippet in *snippets {
            assert!(
                run_diagnostics(&s.checks, snippet)
                    .iter()
                    .filter(|r| r.role == CheckRole::Diagnostic)
                    .all(|r| r.status == CheckStatus::Pass),
                "{id}: check flags safe code {snippet:?}"
            );
        }
    }
}

// Catches a Node image rebuild that moves encodeurl off 2.x. return-link's
// `host-raw` reference passes only because encodeurl 2 leaves `\` unencoded;
// encodeurl 1.x encodes it as `%5C`, which turns `<origin>\@evil.example`
// into a user name and makes host-raw a real bypass.
#[test]
fn node_image_keeps_encodeurl_2_for_return_link() {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("checkers/node/image/package-lock.json");
    let lock: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(lock).unwrap()).unwrap();
    let version = lock["packages"]["node_modules/encodeurl"]["version"]
        .as_str()
        .unwrap_or_default();
    assert!(
        version.starts_with("2."),
        "encodeurl is {version:?}; re-check return-link's host-raw reference"
    );
}
