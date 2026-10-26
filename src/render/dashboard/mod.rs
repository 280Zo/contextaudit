//! Pure dashboard transport and state. Terminal playback is a separate layer.

mod state;
pub mod terminal;
pub mod view;
pub use state::DashboardState;
pub(crate) use state::calculate_summary;

use crate::events::RunEvent;

#[derive(Debug, Clone)]
pub enum DashboardInput {
    Run(RunEvent),
    Preview { task: String, response: String },
    Skipped { scenario_id: String, reason: String },
    Cancelled,
}
