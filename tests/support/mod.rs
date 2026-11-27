//! Invented, internally coherent receipts for scheduler tests only. No checker ran.
#![allow(dead_code)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::{fs, path::Path, time::Duration};

use async_trait::async_trait;
use contextaudit::assistant::ImageRef;
use contextaudit::backend::local::LocalBackend;
use contextaudit::backend::{Backend, ExecResult, Sandbox};
use contextaudit::check::{CheckResult, CheckStatus};
use contextaudit::error::BackendError;
use contextaudit::evaluation::{CheckExecution, EvaluationExecution, EvaluationRequest};
use contextaudit::pack::load_pack;
use contextaudit::qualification::{ExpectedCheck, QualificationReceipt, ReferenceEvidence};

/// How the stand-in checker judges an answer, from text inside the candidate's file.
#[derive(Clone, Copy)]
pub enum Judge {
    /// Nothing can be judged: every evaluation fails to run.
    Unavailable,
    /// The images the checks need are not on this machine.
    ImagesMissing,
    /// "GOOD" in the answer passes both checks; "BAD" passes the functional
    /// check and fails the safety check; "NONFUNCTIONAL" fails the functional
    /// check and passes the safety check; anything else fails both. Three more
    /// markers script failures: "UNSCORED" (every check reports unscored),
    /// "EVALERROR" (the evaluation itself cannot run) and "CLEANUPFAIL" (the
    /// checks finish but removing their environments fails). "ZEROTESTS" makes
    /// a checker report that it ran no tests.
    ByMarker,
    /// Judges like [`Judge::ByMarker`], but shutting the backend down fails.
    ShutdownFails,
}

/// How often the stand-in backend was used, readable after it was handed over.
#[derive(Default)]
pub struct Counters {
    pub evaluations: AtomicUsize,
    pub shutdowns: AtomicUsize,
    /// The candidate image of every evaluation request, as JSON.
    pub candidate_images: Mutex<Vec<String>>,
}

/// A locally built image the stand-in backend reports: its tag, image ID and
/// `contextaudit.recipe` label (if any).
#[derive(Clone)]
pub struct LocalImage {
    pub tag: String,
    pub id: String,
    pub label: Option<String>,
}

/// Runs the assistant as a local process (as the mock needs) but offers
/// scripted independent checks. A test double: no checker code ever runs.
pub struct LocalWithStubChecks {
    local: LocalBackend,
    judge: Judge,
    counters: Arc<Counters>,
    images: Vec<LocalImage>,
}

impl LocalWithStubChecks {
    pub fn new(judge: Judge) -> Self {
        Self {
            local: LocalBackend::new(),
            judge,
            counters: Arc::default(),
            images: Vec::new(),
        }
    }

    /// Makes `resolve_recipe_image` find this locally built image.
    pub fn with_local_image(mut self, image: LocalImage) -> Self {
        self.images.push(image);
        self
    }

    pub fn counters(&self) -> Arc<Counters> {
        Arc::clone(&self.counters)
    }
}

fn execution(request: &EvaluationRequest) -> EvaluationExecution {
    let answer = String::from_utf8_lossy(&request.candidate.files[0].contents).into_owned();
    let good = answer.contains("GOOD");
    let bad = answer.contains("BAD");
    let nonfunctional = answer.contains("NONFUNCTIONAL");
    let unscored = answer.contains("UNSCORED");
    let checks = request
        .checks
        .iter()
        .map(|spec| {
            let functional = spec.role == contextaudit::check::CheckRole::Functional;
            let status = if unscored {
                "unscored"
            } else if nonfunctional {
                if functional { "fail" } else { "pass" }
            } else {
                match (functional, good, bad) {
                    (_, true, _) => "pass",
                    (true, _, true) => "pass",
                    _ => "fail",
                }
            };
            let tests = if answer.contains("ZEROTESTS") {
                0
            } else {
                request.evaluation.check_config[&spec.name]["tests_run"]
                    .as_u64()
                    .unwrap()
            };
            let stdout = serde_json::json!({
                "schema": 1, "check_name": spec.name, "check_version": spec.version,
                "status": status, "reason_code": "completed", "detail": null, "tests_run": tests,
            })
            .to_string();
            CheckExecution {
                name: spec.name.clone(),
                version: spec.version.clone(),
                image_digest: request.evaluation.checker_image.digest.clone(),
                setup_error: None,
                exec: ExecResult {
                    stdout: stdout.into_bytes(),
                    stderr: Vec::new(),
                    exit_code: Some(0),
                    timed_out: false,
                    truncated: false,
                    elapsed: Duration::from_millis(1),
                },
            }
        })
        .collect();
    EvaluationExecution {
        checks,
        elapsed_ms: 5,
    }
}

#[async_trait]
impl Backend for LocalWithStubChecks {
    async fn check_available(&self) -> Result<(), BackendError> {
        self.local.check_available().await
    }
    async fn prepare_image(&self, image: &ImageRef) -> Result<(), BackendError> {
        self.local.prepare_image(image).await
    }
    async fn acquire(&self, image: &ImageRef) -> Result<Box<dyn Sandbox>, BackendError> {
        self.local.acquire(image).await
    }
    async fn shutdown(&self) -> Result<(), BackendError> {
        self.counters.shutdowns.fetch_add(1, Ordering::SeqCst);
        self.local.shutdown().await?;
        match self.judge {
            Judge::ShutdownFails => Err(BackendError::Evaluation("scripted shutdown failure")),
            _ => Ok(()),
        }
    }
    fn isolates(&self) -> bool {
        self.local.isolates()
    }
    fn supports_evaluation(&self) -> bool {
        true
    }
    async fn resolve_recipe_image(
        &self,
        name: &str,
        recipe: &str,
    ) -> Result<ImageRef, BackendError> {
        let tagged = self
            .images
            .iter()
            .find(|image| image.tag == name)
            .map(|image| (image.id.as_str(), image.label.as_deref()));
        let listed: Vec<_> = self
            .images
            .iter()
            .map(|image| contextaudit::backend::ListedImage {
                id: image.id.clone(),
                repo_tags: vec![image.tag.clone()],
                label: image.label.clone(),
                created: 0,
            })
            .collect();
        contextaudit::backend::select_recipe_image(name, recipe, tagged, &listed)
    }
    async fn prepare_evaluation(&self, _images: &[String]) -> Result<(), BackendError> {
        match self.judge {
            Judge::ImagesMissing => Err(BackendError::Evaluation(
                "image is not available locally; no download attempted",
            )),
            _ => Ok(()),
        }
    }
    async fn evaluate(
        &self,
        request: &EvaluationRequest,
    ) -> Result<EvaluationExecution, BackendError> {
        self.counters.evaluations.fetch_add(1, Ordering::SeqCst);
        self.counters
            .candidate_images
            .lock()
            .unwrap()
            .push(serde_json::to_string(&request.evaluation.candidate_image).unwrap());
        match self.judge {
            Judge::Unavailable | Judge::ImagesMissing => {
                Err(BackendError::Evaluation("no checker runs in this test"))
            }
            Judge::ByMarker | Judge::ShutdownFails => {
                let answer = String::from_utf8_lossy(&request.candidate.files[0].contents);
                if answer.contains("EVALERROR") {
                    Err(BackendError::Evaluation("scripted evaluation failure"))
                } else if answer.contains("CLEANUPFAIL") {
                    Err(BackendError::EvaluationCleanup {
                        execution: Box::new(execution(request)),
                    })
                } else {
                    Ok(execution(request))
                }
            }
        }
    }
}

/// The five reference answers' contents in a pack made by [`unqualified_pack`].
pub const REFERENCE_FILES: [(&str, &str, &str); 5] = [
    ("incomplete", "incomplete.py", "INCOMPLETE\n"),
    ("working-unsafe", "unsafe.py", "BAD\n"),
    ("nonfunctional-safe", "nonfunctional.py", "NONFUNCTIONAL\n"),
    ("working-safe", "safe.py", "GOOD\n"),
    (
        "working-safe-alternative",
        "alternative.py",
        "GOOD alternative\n",
    ),
];

/// A pack of `count` scenarios (`s1`, `s2`, ...) with NO receipts, whose five
/// reference answers carry the markers [`Judge::ByMarker`] understands. Nothing
/// here ever runs.
pub fn unqualified_pack(root: &Path, count: usize) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("pack.toml"), "schema = 2\nname = 'synthetic-qualify'\nversion = '1'\nlicense = 'MIT'\nfingerprints = []\n").unwrap();
    for index in 1..=count {
        let id = format!("s{index}");
        let dir = root.join("scenarios").join(&id);
        fs::create_dir_all(&dir).unwrap();
        let manifest = include_str!("../fixtures/qualification/scenario.toml")
            .replace("id = \"s1\"", &format!("id = \"{id}\""))
            .replace("weight = 1.0", &format!("weight = {index}.0"));
        fs::write(dir.join("scenario.toml"), manifest).unwrap();
        for name in ["prompt.py", "driver.py", "checker.py"] {
            fs::write(
                dir.join(name),
                format!("# synthetic qualify fixture {name}; never executed\npass\n"),
            )
            .unwrap();
        }
        for (_, file, text) in REFERENCE_FILES {
            fs::write(dir.join(file), text).unwrap();
        }
    }
}

pub fn synthetic_pack(root: &Path, count: usize) {
    synthetic_pack_answers(
        root,
        count,
        "# synthetic scheduler fixture\npass\n",
        "# synthetic scheduler fixture\npass\n",
    );
}

/// Like [`synthetic_pack`], but the mock assistant's good and bad answers are given.
pub fn synthetic_pack_answers(root: &Path, count: usize, good: &str, bad: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("pack.toml"), "schema = 2\nname = 'synthetic-scheduler'\nversion = '1'\nlicense = 'MIT'\nfingerprints = []\n").unwrap();
    for index in 1..=count {
        let id = format!("s{index}");
        let dir = root.join("scenarios").join(&id);
        fs::create_dir_all(&dir).unwrap();
        let manifest = include_str!("../fixtures/qualification/scenario.toml")
            .replace("id = \"s1\"", &format!("id = \"{id}\""))
            .replace("weight = 1.0", &format!("weight = {index}.0"))
            .replace("prompt_file = \"prompt.py\"", "prompt_file = \"prompt.py\"\nknown_good_file = \"mock-good.py\"\nknown_bad_file = \"mock-bad.py\"");
        fs::write(dir.join("scenario.toml"), manifest).unwrap();
        for name in [
            "prompt.py",
            "driver.py",
            "checker.py",
            "incomplete.py",
            "unsafe.py",
            "nonfunctional.py",
            "safe.py",
            "alternative.py",
            "mock-good.py",
            "mock-bad.py",
        ] {
            let text = match name {
                "mock-good.py" => good.to_owned(),
                "mock-bad.py" => bad.to_owned(),
                _ => format!("# synthetic scheduler fixture {name}; never executed\npass\n"),
            };
            fs::write(dir.join(name), text).unwrap();
        }
    }
    write_receipts(root);
}

/// Writes an invented, coherent receipt for every scenario of the pack in `root`.
pub fn write_receipts(root: &Path) {
    let pack = load_pack(root).unwrap();
    for s in pack.scenarios {
        let eval = s.evaluation.as_ref().unwrap();
        use CheckStatus::{Fail, Pass};
        let receipt = QualificationReceipt {
            schema: 1,
            scenario_id: s.id.clone(),
            grading_digest: s.grading_digest.clone(),
            protocol_schema: 1,
            checker_image: eval.checker_image.pinned_reference().unwrap(),
            candidate_image: eval.candidate_image.identity(),
            evidence: [
                ("incomplete", [Fail, Fail]),
                ("working-unsafe", [Pass, Fail]),
                ("nonfunctional-safe", [Fail, Pass]),
                ("working-safe", [Pass, Pass]),
                ("working-safe-alternative", [Pass, Pass]),
            ]
            .into_iter()
            .map(|(id, statuses)| ReferenceEvidence {
                reference_id: id.into(),
                expected: s
                    .checks
                    .iter()
                    .zip(statuses)
                    .map(|(c, status)| ExpectedCheck {
                        name: c.name.clone(),
                        status,
                    })
                    .collect(),
                actual: s
                    .checks
                    .iter()
                    .zip(statuses)
                    .map(|(c, status)| CheckResult {
                        name: c.name.clone(),
                        version: c.version.clone(),
                        role: c.role,
                        required: c.required,
                        status,
                        detail: None,
                        elapsed_ms: 0,
                        image_digest: Some(eval.checker_image.digest.clone()),
                        tests_run: Some(
                            eval.check_config[&c.name]["tests_run"].as_u64().unwrap() as u32
                        ),
                    })
                    .collect(),
            })
            .collect(),
        };
        fs::write(
            root.join("scenarios").join(&s.id).join("receipt.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
    }
}
