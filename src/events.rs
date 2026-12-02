//! Progress events streamed from the runner to a renderer.

use crate::trial::TrialRecord;
use crate::variant::Variant;
use crate::verdict::Summary;

/// One step of a run. `index` is the 0-based position of the work item.
#[derive(Debug, Clone)]
pub enum RunEvent {
    Coverage {
        report: crate::qualification::CoverageReport,
    },
    RunStarted {
        run_id: String,
        total: usize,
    },
    /// A line about the run to show before the first trial.
    Notice {
        message: String,
    },
    TrialStarted {
        index: usize,
        assistant: String,
        model: Option<String>,
        scenario_id: String,
        variant: Variant,
        trial_index: u32,
    },
    TrialFinished {
        index: usize,
        record: Box<TrialRecord>,
    },
    RunFinished {
        summary: Summary,
        complete: bool,
        /// The readable result also written to `report.md`; `None` in replays.
        report: Option<Box<crate::report::RunReport>>,
    },
}
