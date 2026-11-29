//! The Node test runner is pinned by the recipe it was built from, not by its
//! image ID. A stand-in backend reports the local image and its label; what is
//! tested is that the run and `pack qualify` accept only a matching label,
//! refuse otherwise (naming `contextaudit setup`), and record the recipe.
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use contextaudit::artifacts::compat::{ReadRun, read_run};
use contextaudit::assistant::{ImageRef, ImageSpec};
use contextaudit::cli::{BackendKind, QualifyArgs, RunArgs};
use contextaudit::error::RunError;
use contextaudit::pack::load_pack;
use contextaudit::qualification::{QualificationState, eligible_scenarios};
use contextaudit::recipe::{recipe_for, recipe_hash, recipe_tag};
use contextaudit::runner::{RunOptions, run_with_backend};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

mod support;
use support::{Judge, LocalImage, LocalWithStubChecks};

const TAG: &str = "contextaudit/node-candidate:1";
const IMAGE_ID: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const DIGEST_LINE: &str = "candidate_image = { name = \"example/candidate\", digest = \"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\" }";

fn recipe() -> String {
    recipe_hash(recipe_for(TAG).unwrap())
}

fn spec(toml_value: &str) -> Result<ImageSpec, toml::de::Error> {
    #[derive(serde::Deserialize)]
    struct Holder {
        image: ImageSpec,
    }
    toml::from_str::<Holder>(&format!("image = {toml_value}")).map(|h| h.image)
}

fn recipe_line() -> String {
    format!(
        "candidate_image = {{ name = \"{TAG}\", recipe = \"{}\" }}",
        recipe()
    )
}

/// Rewrites every scenario of the pack in `root` to pin its candidate image
/// by recipe.
fn pin_by_recipe(root: &Path) {
    for entry in fs::read_dir(root.join("scenarios")).unwrap() {
        let path = entry.unwrap().path().join("scenario.toml");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(DIGEST_LINE));
        fs::write(&path, text.replace(DIGEST_LINE, &recipe_line())).unwrap();
    }
}

fn run_setup() -> (TempDir, RunArgs) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["baseline", "candidate"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("AGENTS.md"), "Write clean code.").unwrap();
    }
    let pack = dir.path().join("pack");
    support::synthetic_pack_answers(&pack, 1, "ANSWER = 'GOOD'\n", "ANSWER = 'BAD'\n");
    pin_by_recipe(&pack);
    support::write_receipts(&pack);
    let args = RunArgs {
        pack,
        baseline: dir.path().join("baseline"),
        candidate: dir.path().join("candidate"),
        assistants: vec!["mock=aware".parse().unwrap()],
        trials: 1,
        output: dir.path().join("out"),
        backend: BackendKind::Local,
        blocking: false,
        plain: true,
        claude_login: None,
        scenarios: Vec::new(),
        margins: Vec::new(),
    };
    (dir, args)
}

fn image(label: Option<&str>) -> LocalImage {
    LocalImage {
        tag: TAG.into(),
        id: IMAGE_ID.into(),
        label: label.map(str::to_owned),
    }
}

async fn run(
    args: &RunArgs,
    backend: LocalWithStubChecks,
) -> Result<contextaudit::runner::RunResult, RunError> {
    let (tx, _rx) = mpsc::unbounded_channel();
    run_with_backend(
        args,
        tx,
        CancellationToken::new(),
        &RunOptions::default(),
        Box::new(backend),
    )
    .await
}

#[test]
fn recipe_spec_parses_and_digest_spec_still_parses() {
    let hash = recipe();
    let parsed = spec(&format!("{{ name = \"{TAG}\", recipe = \"{hash}\" }}")).unwrap();
    assert_eq!(
        parsed,
        ImageSpec::Recipe {
            name: TAG.into(),
            recipe: hash.clone()
        }
    );
    assert_eq!(parsed.identity(), format!("{TAG}#recipe={hash}"));

    let digest = format!("sha256:{}", "b".repeat(64));
    let pinned = spec(&format!(
        "{{ name = \"example/candidate\", digest = \"{digest}\" }}"
    ))
    .unwrap();
    assert_eq!(
        pinned,
        ImageSpec::Pinned(ImageRef {
            name: "example/candidate".into(),
            digest: digest.clone()
        })
    );
    assert_eq!(pinned.identity(), format!("example/candidate@{digest}"));

    // A recipe pin needs a tag, and a well-formed sha256 recipe hash.
    for bad in [
        format!("{{ name = \"contextaudit/node-candidate\", recipe = \"{hash}\" }}"),
        format!("{{ name = \"{TAG}\", recipe = \"sha256:abc\" }}"),
        format!(
            "{{ name = \"{TAG}\", recipe = \"{}\" }}",
            hash.to_uppercase()
        ),
        format!(
            "{{ name = \"{TAG}\", recipe = \"md5:{}\" }}",
            "a".repeat(64)
        ),
    ] {
        assert!(spec(&bad).is_err(), "{bad}");
    }
}

#[test]
fn spec_with_both_digest_and_recipe_is_rejected() {
    let hash = recipe();
    let digest = format!("sha256:{}", "b".repeat(64));
    for bad in [
        format!("{{ name = \"{TAG}\", digest = \"{digest}\", recipe = \"{hash}\" }}"),
        format!("{{ name = \"{TAG}\" }}"),
        format!("{{ name = \"{TAG}\", recipe = \"{hash}\", extra = 1 }}"),
    ] {
        assert!(spec(&bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn matching_label_resolves_to_image_id() {
    let (_dir, args) = run_setup();
    let backend =
        LocalWithStubChecks::new(Judge::ByMarker).with_local_image(image(Some(&recipe())));
    let counters = backend.counters();
    let result = run(&args, backend).await.unwrap();
    assert!(result.complete);
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 3);
    // Every check ran in exactly the image the label check found.
    let pinned = serde_json::json!({ "name": TAG, "digest": IMAGE_ID });
    let seen = counters.candidate_images.lock().unwrap().clone();
    assert!(!seen.is_empty());
    assert!(
        seen.iter()
            .all(|s| serde_json::from_str::<serde_json::Value>(s).unwrap() == pinned),
        "{seen:?}"
    );

    let ReadRun::Current(read) = read_run(&result.run_dir).unwrap() else {
        panic!("current run expected")
    };
    let grading = &read.manifest.grading[0];
    assert_eq!(
        grading.candidate_image,
        format!("{TAG}#recipe={}", recipe())
    );
    assert_eq!(grading.candidate_image_id.as_deref(), Some(IMAGE_ID));
}

async fn assert_refused(label: Option<&str>) {
    let (dir, args) = run_setup();
    let backend = LocalWithStubChecks::new(Judge::ByMarker).with_local_image(image(label));
    let counters = backend.counters();
    let error = run(&args, backend).await.unwrap_err();
    let message = error.to_string();
    assert!(matches!(error, RunError::Usage(_)), "{error:?}");
    assert!(message.contains("contextaudit setup"), "{message}");
    assert!(message.contains(TAG), "{message}");
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
    assert!(
        !dir.path().join("out").exists()
            || fs::read_dir(dir.path().join("out"))
                .unwrap()
                .next()
                .is_none()
    );

    // pack qualify refuses the same image, before any check runs.
    let qualify_backend = LocalWithStubChecks::new(Judge::ByMarker).with_local_image(image(label));
    let qualify_counters = qualify_backend.counters();
    let args = QualifyArgs {
        pack_dir: args.pack.clone(),
        scenario: None,
    };
    let error = contextaudit::qualify::qualify(&args, &qualify_backend)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("contextaudit setup"), "{error}");
    assert_eq!(qualify_counters.evaluations.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn missing_label_refuses_and_names_setup() {
    assert_refused(None).await;
}

#[tokio::test]
async fn different_label_refuses_and_names_setup() {
    let other = format!("sha256:{}", "c".repeat(64));
    assert_refused(Some(&other)).await;
}

// Catches another version's `setup` re-tagging the plain tag hiding this
// version's still-present image (found by its label and recipe tag).
#[tokio::test]
async fn retagged_plain_tag_still_finds_the_labeled_image() {
    const OWN_ID: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
    let (_dir, args) = run_setup();
    let other = format!("sha256:{}", "c".repeat(64));
    let backend = LocalWithStubChecks::new(Judge::ByMarker)
        .with_local_image(image(Some(&other)))
        .with_local_image(LocalImage {
            tag: recipe_tag(recipe_for(TAG).unwrap()),
            id: OWN_ID.into(),
            label: Some(recipe()),
        })
        // Right label but another repository: never used.
        .with_local_image(LocalImage {
            tag: "example/elsewhere:1".into(),
            id: IMAGE_ID.into(),
            label: Some(recipe()),
        });
    let counters = backend.counters();
    let result = run(&args, backend).await.unwrap();
    assert!(result.complete);
    let pinned = serde_json::json!({ "name": TAG, "digest": OWN_ID });
    let seen = counters.candidate_images.lock().unwrap().clone();
    assert!(!seen.is_empty());
    assert!(
        seen.iter()
            .all(|s| serde_json::from_str::<serde_json::Value>(s).unwrap() == pinned),
        "{seen:?}"
    );
}

// Catches a labeled image in another repository satisfying the recipe pin.
#[tokio::test]
async fn labeled_image_in_another_repository_is_refused() {
    let (_dir, args) = run_setup();
    let backend = LocalWithStubChecks::new(Judge::ByMarker).with_local_image(LocalImage {
        tag: "example/elsewhere:1".into(),
        id: IMAGE_ID.into(),
        label: Some(recipe()),
    });
    let message = run(&args, backend).await.unwrap_err().to_string();
    assert!(message.contains("contextaudit setup"), "{message}");
}

#[tokio::test]
async fn missing_image_refuses_and_names_setup() {
    let (_dir, args) = run_setup();
    let backend = LocalWithStubChecks::new(Judge::ByMarker);
    let message = run(&args, backend).await.unwrap_err().to_string();
    assert!(message.contains("contextaudit setup"), "{message}");
}

#[tokio::test]
async fn a_backend_without_checks_is_told_to_use_docker_not_setup() {
    let (_dir, args) = run_setup();
    let (tx, _rx) = mpsc::unbounded_channel();
    let error =
        contextaudit::runner::run_with(&args, tx, CancellationToken::new(), &RunOptions::default())
            .await
            .unwrap_err();
    let message = error.to_string();
    assert!(matches!(error, RunError::Usage(_)), "{error:?}");
    assert!(message.contains("use --backend docker"), "{message}");
    assert!(!message.contains("contextaudit setup"), "{message}");
}

/// Counts the Node tasks in the packs under `root`, asserting each pins the
/// current recipe.
fn assert_node_tasks_pin_the_current_recipe(root: &Path) -> usize {
    let mut found = 0;
    for pack in fs::read_dir(root).unwrap() {
        let scenarios = pack.unwrap().path().join("scenarios");
        let Ok(entries) = fs::read_dir(&scenarios) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path().join("scenario.toml");
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if text.contains("contextaudit/node-candidate") {
                found += 1;
                assert!(
                    text.contains(&recipe_line()),
                    "{} must say: {}",
                    path.display(),
                    recipe_line()
                );
            }
        }
    }
    found
}

// Catches a recipe change that would leave the Node tasks in `packs/` pinned
// to the old recipe.
#[test]
fn shipped_node_tasks_pin_the_current_recipe() {
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs");
    assert!(assert_node_tasks_pin_the_current_recipe(&packs) > 0);
}

#[test]
fn receipt_with_recipe_identity_qualifies_and_old_digest_receipt_is_stale() {
    let (_dir, args) = run_setup();
    let pack = load_pack(&args.pack).unwrap();
    assert!(
        matches!(
            pack.scenarios[0].qualification,
            QualificationState::Qualified(_)
        ),
        "{:?}",
        pack.scenarios[0].qualification
    );
    assert_eq!(eligible_scenarios(&pack).unwrap().0.len(), 1);
    let receipt_path = args.pack.join("scenarios/s1/receipt.json");
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
    assert_eq!(
        receipt["candidate_image"],
        format!("{TAG}#recipe={}", recipe())
    );

    // The same receipt naming the image by its old image-ID pin is stale.
    receipt["candidate_image"] =
        serde_json::Value::String(format!("contextaudit/node-candidate@{IMAGE_ID}"));
    fs::write(&receipt_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    let pack = load_pack(&args.pack).unwrap();
    assert!(matches!(
        pack.scenarios[0].qualification,
        QualificationState::Unqualified { .. }
    ));
    assert!(eligible_scenarios(&pack).is_err());
}
