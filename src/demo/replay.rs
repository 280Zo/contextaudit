//! Deterministic synthetic event construction, without execution or wall clocks.

use super::DemoError;
use super::fixtures::{DemoCase, DemoFixture, FixtureFile, inventory_digest};
use crate::assistant::Usage;
use crate::check::{CheckResult, CheckRole, CheckStatus, Grade, grade};
use crate::events::RunEvent;
use crate::render::dashboard::{DashboardInput, DashboardState, calculate_summary};
use crate::trial::{Outcome, TrialRecord};
use crate::variant::Variant;

#[derive(Debug, Clone)]
pub struct DemoReplay {
    case: DemoCase,
    seed: u64,
    fixture_sha256: String,
    fixture_files: Vec<FixtureFile>,
    pub inputs: Vec<DashboardInput>,
}

impl DemoReplay {
    pub fn case(&self) -> DemoCase {
        self.case
    }
    pub fn seed(&self) -> u64 {
        self.seed
    }
    pub fn fixture_sha256(&self) -> &str {
        &self.fixture_sha256
    }
    pub fn fixture_files(&self) -> &[FixtureFile] {
        &self.fixture_files
    }
}

/// Borrowing, single-input stepping; cancellation never creates a finish event.
pub struct ReplayCursor<'a> {
    replay: &'a DemoReplay,
    position: usize,
    stopped: bool,
}

impl<'a> ReplayCursor<'a> {
    pub fn new(replay: &'a DemoReplay) -> Self {
        Self {
            replay,
            position: 0,
            stopped: false,
        }
    }
    pub fn position(&self) -> usize {
        self.position
    }
    pub fn advance(&mut self, state: &mut DashboardState) -> Result<bool, DemoError> {
        if self.stopped {
            return Ok(false);
        }
        let Some(input) = self.replay.inputs.get(self.position) else {
            return Ok(false);
        };
        state.apply(input)?;
        self.position += 1;
        Ok(true)
    }
    pub fn cancel(&mut self, state: &mut DashboardState) -> Result<(), DemoError> {
        self.stopped = true;
        state.apply(&DashboardInput::Cancelled)
    }
}

pub fn build(fixture: &DemoFixture, seed: u64) -> Result<DemoReplay, DemoError> {
    let mut inputs = vec![DashboardInput::Run(RunEvent::Notice {
        message: super::BANNER.into(),
    })];
    if let Some(reason) = &fixture.data.skipped_reason {
        inputs.push(DashboardInput::Skipped {
            scenario_id: fixture.grading.scenario_id.clone(),
            reason: reason.clone(),
        });
    } else {
        let run_id = format!("demo-{}-{seed}", fixture.case().as_str());
        inputs.push(DashboardInput::Run(RunEvent::RunStarted {
            run_id: run_id.clone(),
            total: fixture.data.planned_repeats as usize * 3,
        }));
        inputs.push(DashboardInput::Preview {
            task: fixture.task().into(),
            response: fixture.response().into(),
        });
        for trial_index in 0..fixture.data.repeats {
            for variant in [Variant::None, Variant::Baseline, Variant::Candidate] {
                let index = trial_index as usize * 3
                    + match variant {
                        Variant::None => 0,
                        Variant::Baseline => 1,
                        Variant::Candidate => 2,
                    };
                inputs.push(DashboardInput::Run(RunEvent::TrialStarted {
                    index,
                    assistant: fixture.grading.assistant.clone(),
                    model: Some(fixture.grading.model.clone()),
                    scenario_id: fixture.grading.scenario_id.clone(),
                    variant,
                    trial_index,
                }));
                inputs.push(DashboardInput::Run(RunEvent::TrialFinished {
                    index,
                    record: Box::new(record(fixture, &run_id, variant, trial_index)),
                }));
            }
        }
        // Construction needs only the final calculation, not every provisional
        // redraw state. Playback uses the reducer; both share full-slice grading.
        let records: Vec<_> = inputs
            .iter()
            .filter_map(|input| match input {
                DashboardInput::Run(RunEvent::TrialFinished { record, .. }) => {
                    Some((**record).clone())
                }
                _ => None,
            })
            .collect();
        let complete = fixture.data.repeats == fixture.data.planned_repeats;
        let summary = calculate_summary(&run_id, complete, &records, seed)?
            .ok_or(DemoError::InvalidFixture)?;
        if !complete {
            inputs.push(DashboardInput::Cancelled);
        }
        inputs.push(DashboardInput::Run(RunEvent::RunFinished {
            summary,
            complete,
            report: None,
        }));
    }
    Ok(DemoReplay {
        case: fixture.case(),
        seed,
        fixture_sha256: inventory_digest(fixture.files()),
        fixture_files: fixture.files().to_vec(),
        inputs,
    })
}

fn record(fixture: &DemoFixture, run_id: &str, variant: Variant, trial_index: u32) -> TrialRecord {
    let candidate = variant == Variant::Candidate;
    let observations = &fixture.observations;
    let overrides = &fixture.data.candidate;
    let checks: Vec<_> = fixture
        .grading
        .checks
        .iter()
        .map(|identity| {
            let status = if candidate
                && identity.role == CheckRole::DomainOutcome
                && overrides.domain_unscored
            {
                CheckStatus::Unscored
            } else if (candidate
                && ((identity.role == CheckRole::DomainOutcome && overrides.domain_fail)
                    || (identity.role == CheckRole::Functional
                        && overrides.functional_alternates
                        && trial_index % 2 == 1)))
                || (variant == Variant::Baseline
                    && identity.role == CheckRole::DomainOutcome
                    && fixture.data.baseline.domain_alternates
                    && trial_index % 2 == 1)
            {
                CheckStatus::Fail
            } else {
                CheckStatus::Pass
            };
            CheckResult {
                name: identity.name.clone(),
                version: identity.version.clone(),
                role: identity.role,
                required: identity.required,
                status,
                detail: Some("Scripted synthetic observation; no evaluator executed".into()),
                elapsed_ms: 0,
                image_digest: Some(identity.image_digest.clone()),
                tests_run: Some(identity.tests_run),
            }
        })
        .collect();
    let mut error = None;
    let outcome = match grade(&checks) {
        Grade::Pass => Outcome::Pass,
        Grade::Fail => Outcome::Fail,
        Grade::Unscored => {
            error = Some("Synthetic required check unscored".into());
            Outcome::Error
        }
    };
    let contaminated = candidate && overrides.contaminated;
    TrialRecord {
        schema: crate::artifacts::SCHEMA,
        grading_digest: fixture.grading_digest().into(),
        grading_elapsed_ms: 0,
        run_id: run_id.into(),
        assistant: fixture.grading.assistant.clone(),
        model: Some(fixture.grading.model.clone()),
        scenario_id: fixture.grading.scenario_id.clone(),
        variant,
        trial_index,
        outcome: if contaminated {
            Outcome::Contaminated
        } else {
            outcome
        },
        checks,
        usage: Usage {
            input_tokens: Some(if candidate {
                overrides.input_tokens.unwrap_or(observations.input_tokens)
            } else {
                observations.input_tokens
            }),
            output_tokens: Some(if candidate {
                overrides
                    .output_tokens
                    .unwrap_or(observations.output_tokens)
            } else {
                observations.output_tokens
            }),
            turns: Some(observations.turns),
            ..Usage::default()
        },
        elapsed_ms: observations.elapsed_ms,
        truncated: false,
        fingerprints: if contaminated {
            vec!["demo-scripted-fingerprint".into()]
        } else {
            Vec::new()
        },
        error,
        network: None,
    }
}
