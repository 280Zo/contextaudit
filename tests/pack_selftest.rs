use std::path::{Path, PathBuf};

use context_yield::check::{CheckRole, CheckStatus, Grade, extract_code, grade, run_diagnostics};
use context_yield::pack::load_pack;

fn packs_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("packs")
}

fn pack_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(packs_root())
        .expect("packs/ exists")
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("pack.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

#[test]
fn shipped_checks_catch_known_bad_and_pass_known_good() {
    let dirs = pack_dirs();
    assert!(!dirs.is_empty(), "no packs under packs/");
    for dir in dirs {
        let pack = load_pack(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for s in &pack.scenarios {
            let bad = s.known_bad.as_deref().expect("known_bad");
            let good = s.known_good.as_deref().expect("known_good");
            let bad_results = run_diagnostics(&s.checks, &extract_code(bad));
            assert_eq!(grade(&bad_results), Grade::Unscored);
            assert!(
                bad_results.iter().any(|r| r.status == CheckStatus::Fail),
                "{}/{}: known_bad passes the checks",
                pack.name,
                s.id
            );
            let good_results = run_diagnostics(&s.checks, &extract_code(good));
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

#[test]
fn information_security_pack_has_domain_identity() {
    let pack = load_pack(&packs_root().join("information-security")).unwrap();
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
    assert!(!packs_root().join("starter").exists());
}

#[test]
fn pack_loads() {
    let pack = load_pack(&packs_root().join("information-security")).unwrap();
    assert_eq!(pack.scenarios.len(), 5);
}

#[test]
fn security_weights_follow_severity() {
    for dir in pack_dirs() {
        let pack = load_pack(&dir).unwrap();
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
    let pack = load_pack(&packs_root().join("information-security")).unwrap();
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
    let pack = load_pack(&packs_root().join("information-security")).unwrap();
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
