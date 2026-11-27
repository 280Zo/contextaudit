//! Precomputed browser replay. JavaScript displays these states, not verdict rules.
use serde_json::{Value, json};

use super::fixtures::{DemoCase, load};
use super::replay::build;
use super::{BANNER, DemoError};
use crate::render::dashboard::DashboardState;
use crate::render::dashboard::view::measures::measures;
use crate::variant::Variant;

pub fn data(seed: u64) -> Result<Value, DemoError> {
    let mut cases = Vec::new();
    for case in DemoCase::ALL {
        let fixture = load(case)?;
        let replay = build(&fixture, seed)?;
        let mut state = DashboardState::new(seed);
        let mut frames = vec![frame(&state)];
        for input in &replay.inputs {
            state.apply(input)?;
            frames.push(frame(&state));
        }
        cases.push(json!({
            "id": case.as_str(),
            "fixture_sha256": replay.fixture_sha256(),
            "files": replay.fixture_files().iter().map(|f| json!({"path": f.path(), "sha256": f.sha256()})).collect::<Vec<_>>(),
            "task": fixture.task(),
            "response": fixture.response(),
            "frames": frames,
        }));
    }
    Ok(json!({
        "kind": "contextaudit-browser-demo", "schema": 1, "synthetic": true,
        "warning": BANNER, "tool_version": env!("CARGO_PKG_VERSION"), "seed": seed, "cases": cases,
    }))
}

fn frame(state: &DashboardState) -> Value {
    let pair = state.summary().and_then(|s| s.pairs.first());
    let shown = pair.map(|p| measures(p, state.records()));
    let phase = if state.cancelled() {
        "cancelled"
    } else if state.complete() {
        "final"
    } else if !state.skipped().is_empty() && state.records().is_empty() {
        "skipped"
    } else if state.finalized() {
        "incomplete"
    } else {
        "provisional"
    };
    let per_variant: Vec<_> = [Variant::None, Variant::Baseline, Variant::Candidate]
        .iter()
        .map(|v| state.records().iter().filter(|r| r.variant == *v).count())
        .collect();
    let trial = state.current_trial().map(str::to_owned).or_else(|| {
        state.records().last().map(|r| {
            DashboardState::display_text(&format!(
                "{} · {} · repeat {}",
                r.scenario_id,
                crate::render::plain::variant_name(r.variant),
                r.trial_index + 1,
            ))
        })
    });
    json!({
        "phase": phase, "complete": state.complete(),
        "verdict": pair.map(|p| p.verdict),
        "pair_label": pair.map(|p| DashboardState::display_text(&format!("{} / {}", p.assistant, p.model.as_deref().unwrap_or("unspecified")))),
        "reasons": pair.map(|p| p.reasons.iter().map(|s| DashboardState::display_text(s)).collect::<Vec<_>>()).unwrap_or_default(),
        "pairs": pair.map_or(0, |p| p.candidate_vs_baseline.n_pairs),
        "rows": shown.as_ref().map(|m| &m.shown),
        "unreported": shown.as_ref().map(|m| &m.unreported),
        "scheduled": state.scheduled(), "counts": state.counts(), "per_variant": per_variant,
        "trial": trial, "checks": state.checks(), "error": state.reason(), "skipped": state.skipped(),
        "preview_visible": !state.task_preview().is_empty() || !state.response_preview().is_empty(),
    })
}

/// Escape HTML delimiters even in an inert JSON script; JSON quotes alone are not enough.
pub fn render(template: &str, data: &Value) -> Result<String, DemoError> {
    const SLOT: &str = "__CONTEXTAUDIT_DATA__";
    if template.matches(SLOT).count() != 1 || data["schema"] != 1 || data["synthetic"] != true {
        return Err(DemoError::InvalidFixture);
    }
    let encoded = serde_json::to_string(data)
        .map_err(|_| DemoError::InvalidFixture)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(template.replacen(SLOT, &encoded, 1))
}
