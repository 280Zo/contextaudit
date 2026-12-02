//! Pure verdict-first drawing of [`DashboardState`]. No terminal I/O, clock or
//! statistics: everything shown is read from state, and every string taken
//! from raw summary or record fields passes through `display_text` first.

pub(crate) mod measures;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Gauge, Paragraph, Row, Table, Wrap};

use self::measures::{Measure, measures};
use super::DashboardState;
use crate::demo::BANNER;
use crate::measure::Change;
use crate::variant::Variant;
use crate::verdict::{PairSummary, Verdict};

/// Smallest size that gets the full layout; anything smaller is stacked.
pub const FULL_WIDTH: u16 = 80;
pub const FULL_HEIGHT: u16 = 24;
/// Footer text. Playback (D4) is responsible for honoring these keys.
pub const CONTROLS_HINT: &str =
    "Space pause/resume · → step · ↑/↓ scroll · f freeze · [ ] pair · q quit";

const TERMINAL: Color = Color::Rgb(0x20, 0x35, 0x3d);
const PANEL: Color = Color::Rgb(0x26, 0x3f, 0x47);
const LINE: Color = Color::Rgb(0x4a, 0x63, 0x69);
const TEXT: Color = Color::Rgb(0xf0, 0xf6, 0xf4);
const MUTED: Color = Color::Rgb(0xb8, 0xce, 0xce);
const GREEN: Color = Color::Rgb(0x69, 0xd5, 0xb0);
const AMBER: Color = Color::Rgb(0xf1, 0xcc, 0x80);
const RED: Color = Color::Rgb(0xff, 0xaa, 0xa1);
const BLUE: Color = Color::Rgb(0x99, 0xcd, 0xdd);
const BANNER_INK: Color = Color::Rgb(0x30, 0x2a, 0x1f);

pub fn draw(frame: &mut Frame<'_>, state: &DashboardState) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    frame.render_widget(Block::new().style(Style::new().fg(TEXT).bg(TERMINAL)), area);
    if area.width >= FULL_WIDTH && area.height >= FULL_HEIGHT {
        full(frame, area, state);
    } else {
        compact(frame, area, state);
    }
}

fn full(frame: &mut Frame<'_>, area: Rect, state: &DashboardState) {
    // A finished live run shows its report and task table, not the measures.
    let report = state.report().filter(|_| state.live());
    let shown = if report.is_some() {
        None
    } else {
        pair(state).map(|p| measures(p, state.records()))
    };
    let live_table = shown.is_none() && state.live() && !state.records().is_empty();
    let head_rows = report.map_or(2, |r| {
        ((r.headline.len() + usize::from(r.status.is_some())) as u16).clamp(2, 7)
    });
    let fallback_rows = if live_table {
        // Header, one row per task, and the total.
        (state.task_progress().len() as u16 + 2).clamp(4, 12)
    } else {
        7
    };
    let table_rows = shown
        .as_ref()
        .map_or(fallback_rows, |m| m.shown.len() as u16 + 1);
    let [
        banner,
        head,
        body,
        notes,
        work,
        gauge,
        running,
        variants,
        counts,
        controls,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(head_rows),
        Constraint::Length(table_rows),
        Constraint::Length(3),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(banner_line(area.width, state.live()), banner);
    let head_lines = match report {
        Some(report) => report_lines(report),
        None => vec![verdict_line(state), pair_line(state)],
    };
    frame.render_widget(Paragraph::new(head_lines), head);
    match &shown {
        Some(measures) => {
            frame.render_widget(table(&measures.shown, area.width), body);
            frame.render_widget(
                Paragraph::new(note_lines(state, measures)).wrap(Wrap { trim: false }),
                notes,
            );
        }
        None if live_table => frame.render_widget(live_task_table(state), body.union(notes)),
        _ => frame.render_widget(
            Paragraph::new(empty_lines(state)).wrap(Wrap { trim: false }),
            body.union(notes),
        ),
    }
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Min(0)]).areas(work);
    if state.live() {
        let block = panel("Run information");
        let inner = block.inner(left);
        frame.render_widget(block, left);
        let lines = run_information_lines(state, usize::from(inner.height));
        frame.render_widget(Paragraph::new(lines), inner);
    } else {
        let [task, response] =
            Layout::vertical([Constraint::Ratio(2, 5), Constraint::Ratio(3, 5)]).areas(left);
        preview(frame, task, "Task", state.task_preview(), state.scroll());
        preview(
            frame,
            response,
            "Response · never executed",
            state.response_preview(),
            state.scroll(),
        );
    }
    let block = panel(if state.live() {
        "Last trial's checks"
    } else {
        "Check observations · scripted"
    });
    let inner = block.inner(right);
    frame.render_widget(block, right);
    frame.render_widget(
        Paragraph::new(observation_lines(state)).wrap(Wrap { trim: false }),
        inner,
    );
    frame.render_widget(progress(state), gauge);
    frame.render_widget(Paragraph::new(running_line(state)), running);
    frame.render_widget(Paragraph::new(variant_line(state)), variants);
    frame.render_widget(Paragraph::new(count_line(state)), counts);
    frame.render_widget(Paragraph::new(controls_line(state)), controls);
}

/// Stacked panels: synthetic label, state and progress always come first.
fn compact(frame: &mut Frame<'_>, area: Rect, state: &DashboardState) {
    // Fixed rows in priority order; rows beyond the buffer collapse to nothing.
    let row = |index: u16| {
        Rect::new(area.x, area.y.saturating_add(index), area.width, 1).intersection(area)
    };
    let (banner, verdict, gauge) = (row(0), row(1), row(2));
    let rest = Rect::new(
        area.x,
        area.y.saturating_add(3),
        area.width,
        area.height.saturating_sub(3),
    )
    .intersection(area);
    frame.render_widget(banner_line(0, state.live()), banner);
    frame.render_widget(Paragraph::new(verdict_line(state)), verdict);
    frame.render_widget(progress(state), gauge);

    let height = usize::from(rest.height);
    if state.live() {
        let mut lines = state.report().map(report_lines).unwrap_or_default();
        lines.extend([running_line(state), controls_line(state), count_line(state)]);
        if pair(state).is_some() {
            lines.push(pair_line(state));
        } else {
            let cell = |(pass, done): (usize, usize)| {
                if done == 0 {
                    "—".to_owned()
                } else {
                    format!("{pass}/{done}")
                }
            };
            for (id, [none, baseline, candidate]) in state.task_progress() {
                lines.push(Line::raw(format!(
                    " {}  none {} · baseline {} · candidate {}",
                    flat(&id),
                    cell(none),
                    cell(baseline),
                    cell(candidate)
                )));
            }
        }
        lines.extend(observation_lines(state).into_iter().take(2));
        lines.extend(state.notices().iter().map(|notice| Line::raw(flat(notice))));
        frame.render_widget(Paragraph::new(lines), rest);
        return;
    }
    let mut lines = vec![Line::styled(
        format!("Resize to {FULL_WIDTH}×{FULL_HEIGHT} for the full dashboard"),
        Style::new().fg(AMBER),
    )];
    match pair(state) {
        Some(p) => {
            let shown = measures(p, state.records());
            lines.push(pair_line(state));
            lines.extend(note_lines(state, &shown).into_iter().take(1));
            lines.extend(shown.shown.iter().map(compact_measure));
        }
        None => lines.extend(empty_lines(state).into_iter().take(2)),
    }
    for (title, text) in [
        ("Task", state.task_preview()),
        ("Response", state.response_preview()),
    ] {
        lines.push(Line::styled(title, Style::new().fg(BLUE).bold()));
        lines.extend(visible(text, state.scroll(), 2).map(|l| Line::raw(l.to_owned())));
    }
    lines.extend(observation_lines(state).into_iter().take(2));
    lines.push(running_line(state));
    lines.push(variant_line(state));
    lines.push(count_line(state));
    lines.push(Line::styled(CONTROLS_HINT, Style::new().fg(MUTED)));
    lines.truncate(height);
    frame.render_widget(Paragraph::new(lines), rest);
}

fn controls_line(state: &DashboardState) -> Line<'static> {
    let hint = if state.cancelling() {
        "Ctrl+C again to exit at once"
    } else if state.live() {
        "Ctrl+C to cancel"
    } else {
        CONTROLS_HINT
    };
    Line::styled(hint, Style::new().fg(MUTED))
}

fn banner_line(width: u16, live: bool) -> Paragraph<'static> {
    if live {
        return Paragraph::new("contextaudit · LIVE RUN")
            .style(Style::new().fg(TERMINAL).bg(GREEN).bold());
    }
    let mut spans = vec![Span::styled(BANNER, Style::new().bold())];
    if width >= FULL_WIDTH {
        spans.push(Span::raw(
            "  Scripted values. No assistant or checker is running.",
        ));
    }
    Paragraph::new(Line::from(spans)).style(Style::new().fg(BANNER_INK).bg(AMBER))
}

/// Raw strings are evidence; drawing always sanitizes and keeps one line.
fn flat(text: &str) -> String {
    DashboardState::display_text(text).replace('\n', " ")
}

fn pair(state: &DashboardState) -> Option<&PairSummary> {
    state.summary()?.pairs.get(state.selected_pair())
}

struct Headline {
    word: &'static str,
    qualifier: &'static str,
    tone: Color,
    cancelled: bool,
}

fn headline(state: &DashboardState) -> Headline {
    let plain = |word, qualifier, tone| Headline {
        word,
        qualifier,
        tone,
        cancelled: false,
    };
    if let Some(p) = pair(state) {
        let (word, tone) = match p.verdict {
            Verdict::Pass => ("PASS", GREEN),
            Verdict::Review => ("REVIEW", AMBER),
            Verdict::Regression => ("REGRESSION", RED),
        };
        let (qualifier, settled) = if state.complete() {
            ("final", true)
        } else if state.cancelled() || state.finalized() {
            ("incomplete", false)
        } else {
            ("provisional", false)
        };
        return Headline {
            word,
            qualifier,
            tone: if !settled && p.verdict == Verdict::Pass {
                AMBER
            } else {
                tone
            },
            cancelled: state.cancelled(),
        };
    }
    if state.cancelled() {
        plain("CANCELLED", "incomplete", AMBER)
    } else if state.cancelling() {
        plain("CANCELLING", "saving partial results", AMBER)
    } else if state.live() {
        plain("LIVE", "verdict pending", BLUE)
    } else if !state.records().is_empty() {
        plain("UNAVAILABLE", "comparison unavailable", AMBER)
    } else if !state.skipped().is_empty() {
        plain("NOT RUN", "no trials scheduled", AMBER)
    } else {
        plain("WAITING", "no results yet", BLUE)
    }
}

fn verdict_line(state: &DashboardState) -> Line<'static> {
    let h = headline(state);
    let mut spans = vec![
        Span::styled(format!(" {}", h.word), Style::new().fg(h.tone).bold()),
        Span::styled(format!("  {}", h.qualifier), Style::new().fg(AMBER)),
    ];
    if h.cancelled {
        spans.push(Span::styled(
            "  CANCELLED",
            Style::new().fg(AMBER).add_modifier(Modifier::BOLD),
        ));
    }
    Line::from(spans)
}

fn pair_line(state: &DashboardState) -> Line<'static> {
    let Some(p) = pair(state) else {
        return Line::default();
    };
    let model = p
        .model
        .as_deref()
        .map_or_else(|| "unspecified".into(), flat);
    let mut tail = String::from("  candidate compared with baseline");
    let total = state.summary().map_or(0, |s| s.pairs.len());
    if total > 1 {
        tail.push_str(&format!(" · pair {}/{total}", state.selected_pair() + 1));
    }
    Line::from(vec![
        Span::styled(
            format!(" {} / {model}", flat(&p.assistant)),
            Style::new().fg(TEXT).bold(),
        ),
        Span::styled(tail, Style::new().fg(MUTED)),
    ])
}

fn tone(change: Change) -> Color {
    match change {
        Change::Better => GREEN,
        Change::Worse => RED,
        Change::Inconclusive => AMBER,
        Change::Same => TEXT,
        Change::Absent => MUTED,
    }
}

fn table(rows: &[Measure], width: u16) -> Table<'static> {
    let wide = width >= 100;
    let widths = if wide {
        [22, 10, 10, 8, 16, 7, 12]
    } else {
        [18, 8, 9, 7, 14, 6, 12]
    }
    .map(Constraint::Length);
    let head = Style::new().fg(MUTED).bold();
    let header = Row::new(
        [
            "Measure",
            "Baseline",
            "Candidate",
            "Change",
            "Interval 95%",
            "Margin",
            "Assessment",
        ]
        .map(|title| Cell::from(title).style(head)),
    );
    let body = rows.iter().map(|m| {
        Row::new([
            Cell::from(m.label),
            Cell::from(m.baseline.clone()),
            Cell::from(m.candidate.clone()),
            Cell::from(m.change.clone()),
            Cell::from(m.interval.clone()).style(Style::new().fg(MUTED)),
            Cell::from(m.margin.clone()).style(Style::new().fg(MUTED)),
            Cell::from(m.assessment_text()).style(Style::new().fg(tone(m.assessment)).bold()),
        ])
    });
    Table::new(body, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().bg(PANEL))
}

/// The report's result line in bold, then its cost and other lines.
fn report_lines(report: &crate::report::RunReport) -> Vec<Line<'static>> {
    report
        .status
        .iter()
        .chain(&report.headline)
        .map(|line| {
            let style = if line.contains("Result:") {
                Style::new().fg(TEXT).bold()
            } else if line.starts_with("Run cancelled") || line.starts_with("Run incomplete") {
                Style::new().fg(AMBER).bold()
            } else {
                Style::new().fg(MUTED)
            };
            Line::styled(format!(" {}", flat(line)), style)
        })
        .collect()
}

fn progress_cell((pass, done): (usize, usize)) -> Cell<'static> {
    if done == 0 {
        return Cell::from("—").style(Style::new().fg(MUTED));
    }
    let color = if pass == 0 { RED } else { GREEN };
    Cell::from(format!("{pass}/{done} pass")).style(Style::new().fg(color))
}

/// Passes so far per task and variant, before the final verdict exists.
fn live_task_table(state: &DashboardState) -> Table<'static> {
    let tasks = state.task_progress();
    let head = Style::new().fg(MUTED).bold();
    let header = Row::new(
        ["Task", "No file", "Baseline", "Candidate"].map(|title| Cell::from(title).style(head)),
    );
    let mut total = [(0, 0); 3];
    let mut body: Vec<Row<'static>> = tasks
        .iter()
        .map(|(id, cells)| {
            for (sum, cell) in total.iter_mut().zip(cells) {
                sum.0 += cell.0;
                sum.1 += cell.1;
            }
            Row::new(
                std::iter::once(Cell::from(flat(id)))
                    .chain(cells.iter().copied().map(progress_cell)),
            )
        })
        .collect();
    body.push(
        Row::new(
            std::iter::once(Cell::from("All tasks").style(Style::new().bold()))
                .chain(total.into_iter().map(progress_cell)),
        )
        .style(Style::new().bold()),
    );
    Table::new(
        body,
        [
            Constraint::Min(18),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(12),
        ],
    )
    .header(header)
    .column_spacing(2)
    .style(Style::new().bg(PANEL))
}

/// Run id, then the most recent finished trials, newest first.
fn run_information_lines(state: &DashboardState, height: usize) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(vec![
            Span::styled("Run ", Style::new().fg(MUTED)),
            Span::raw(flat(state.run_id())),
        ]),
        Line::styled("Latest trials", Style::new().fg(BLUE).bold()),
    ];
    let tokens = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |n| n.to_string());
    for record in state.records().iter().rev().take(height.saturating_sub(2)) {
        let (word, color) = match record.outcome {
            crate::trial::Outcome::Pass => ("PASS", GREEN),
            crate::trial::Outcome::Fail => ("FAIL", RED),
            crate::trial::Outcome::Error => ("ERROR", AMBER),
            crate::trial::Outcome::Contaminated => ("CONTAMINATED", AMBER),
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{word:<5} "), Style::new().fg(color).bold()),
            Span::raw(format!(
                "{} · {} · t{} ",
                flat(&record.scenario_id),
                crate::render::plain::variant_name(record.variant),
                record.trial_index
            )),
            Span::styled(
                format!(
                    "{:.1}s in={} out={}",
                    record.elapsed_ms as f64 / 1000.0,
                    tokens(record.usage.total_input_tokens()),
                    tokens(record.usage.output_tokens)
                ),
                Style::new().fg(MUTED),
            ),
        ]));
    }
    if state.records().is_empty() {
        lines.push(Line::styled(
            "No trials finished yet",
            Style::new().fg(MUTED),
        ));
    }
    lines.extend(state.notices().iter().map(|notice| Line::raw(flat(notice))));
    lines
}

fn compact_measure(m: &Measure) -> Line<'static> {
    Line::from(vec![
        Span::raw(format!(
            "{} {}→{} {} ",
            m.short, m.baseline, m.candidate, m.change
        )),
        Span::styled(m.assessment_text(), Style::new().fg(tone(m.assessment))),
    ])
}

fn note_lines(state: &DashboardState, shown: &measures::Measures) -> Vec<Line<'static>> {
    let (usable, reasons) = pair(state).map_or((0, String::new()), |p| {
        (
            p.candidate_vs_baseline.n_pairs,
            p.reasons
                .iter()
                .map(|r| flat(r))
                .collect::<Vec<_>>()
                .join("; "),
        )
    });
    let mut first = format!(" {usable} usable pairs");
    if !reasons.is_empty() {
        first.push_str(&format!(" · {reasons}"));
    }
    let mut lines = vec![Line::styled(first, Style::new().fg(TEXT))];
    if !shown.unreported.is_empty() {
        let mut note = shown
            .unreported
            .iter()
            .map(|name| format!("{name} not reported (absent)"))
            .collect::<Vec<_>>()
            .join(" · ");
        if shown.unreported.contains(&"Cost") {
            note.push_str("; no price is invented");
        }
        lines.push(Line::styled(format!(" {note}"), Style::new().fg(MUTED)));
    }
    lines
}

fn empty_lines(state: &DashboardState) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if state.cancelled() {
        lines.push(Line::raw(
            " Cancelled before any comparison could be calculated.",
        ));
    } else if state.live() {
        lines.push(Line::raw(" Verdicts are calculated at the end of the run."));
    } else if !state.records().is_empty() {
        lines.push(Line::raw(
            " Grading evidence could not be compared; no verdict is shown.",
        ));
    } else if state.skipped().is_empty() {
        lines.push(Line::raw(
            " No comparison yet. A verdict appears once trials have finished.",
        ));
    }
    lines.extend(skipped_lines(state, 4));
    lines
}

fn skipped_lines(state: &DashboardState, limit: usize) -> Vec<Line<'static>> {
    let skipped = state.skipped();
    skipped[skipped.len().saturating_sub(limit)..]
        .iter()
        .map(|(id, reason)| {
            Line::styled(
                format!(" Skipped {}: {}", flat(id), flat(reason)),
                Style::new().fg(AMBER),
            )
        })
        .collect()
}

fn panel(title: &'static str) -> Block<'static> {
    Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(LINE))
        .title(Line::styled(title, Style::new().fg(MUTED).bold()))
}

/// Lines starting at the shared scroll offset; extreme offsets show nothing.
fn visible(text: &str, scroll: usize, count: usize) -> impl Iterator<Item = &str> {
    text.split('\n').skip(scroll).take(count)
}

fn preview(frame: &mut Frame<'_>, area: Rect, title: &'static str, text: &str, scroll: usize) {
    let block = panel(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines: Vec<Line<'_>> = if text.is_empty() {
        vec![Line::styled("waiting for preview", Style::new().fg(MUTED))]
    } else {
        visible(text, scroll, usize::from(inner.height))
            .map(Line::raw)
            .collect()
    };
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// `head` is `name: status`, with the lowercase names from `CheckStatus::name`.
fn check_glyph(head: &str) -> (&'static str, Color) {
    match head.rsplit_once(": ").map(|(_, status)| status) {
        Some("pass") => ("✓", GREEN),
        Some("fail") => ("✕", RED),
        _ => ("!", AMBER),
    }
}

fn observation_lines(state: &DashboardState) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for check in state.checks() {
        let (head, detail) = check
            .split_once(" — ")
            .map_or((check.as_str(), ""), |(h, d)| (h, d));
        let (glyph, color) = check_glyph(head);
        lines.push(Line::from(vec![
            Span::styled(format!("{glyph} "), Style::new().fg(color).bold()),
            Span::raw(flat(head)),
        ]));
        if !detail.is_empty() {
            lines.push(Line::styled(
                format!("  {}", flat(detail)),
                Style::new().fg(MUTED),
            ));
        }
    }
    if let Some(reason) = state.reason() {
        lines.push(Line::styled(
            format!("! error: {}", flat(reason)),
            Style::new().fg(AMBER),
        ));
    }
    if lines.is_empty() {
        lines.push(Line::styled("No check results yet", Style::new().fg(MUTED)));
    }
    lines.extend(skipped_lines(state, 3));
    lines
}

fn progress(state: &DashboardState) -> Gauge<'static> {
    let done = state.counts().total;
    let total = state.scheduled();
    // No schedule means no progress: never 100% or a vacuous fraction.
    let (ratio, label) = match done.saturating_mul(100).checked_div(total) {
        None if done == 0 => (0.0, "no trials scheduled yet".to_owned()),
        None => (0.0, format!("{done} finished · schedule unknown")),
        Some(percent) => (
            (done.min(total) as f64 / total as f64).clamp(0.0, 1.0),
            format!("{done} / {total} trials · {}%", percent.min(100)),
        ),
    };
    let settled = state.complete();
    Gauge::default()
        .ratio(ratio)
        .label(Span::styled(label, Style::new().fg(TEXT).bold()))
        .use_unicode(true)
        .gauge_style(
            Style::new()
                .fg(if settled { GREEN } else { AMBER })
                .bg(PANEL),
        )
}

fn running_line(state: &DashboardState) -> Line<'static> {
    if state.live() {
        let text = if state.cancelling() {
            " Cancelling; cleaning up and saving partial results".to_owned()
        } else if state.cancelled() {
            " Run cancelled".to_owned()
        } else if state.complete() {
            " Run complete".to_owned()
        } else if let Some(trial) = state.current_trial() {
            format!(" Running ({}s): {}", state.elapsed().as_secs(), flat(trial))
        } else if state.counts().total < state.scheduled() {
            " Waiting for the next trial".to_owned()
        } else if state.scheduled() == 0 {
            " Preparing run".to_owned()
        } else {
            " Saving results".to_owned()
        };
        return Line::styled(text, Style::new().fg(BLUE));
    }
    match state.current_trial() {
        Some(trial) => Line::styled(format!(" Running: {}", flat(trial)), Style::new().fg(BLUE)),
        None => Line::styled(
            if state.cancelled() {
                " Replay cancelled"
            } else if state.complete() {
                " Replay complete"
            } else if state.finalized() {
                " Replay ended early (incomplete)"
            } else if state.counts().total == 0 {
                " Waiting for the first trial"
            } else {
                " Waiting for the next trial"
            },
            Style::new().fg(MUTED),
        ),
    }
}

fn variant_line(state: &DashboardState) -> Line<'static> {
    let planned = state.scheduled().div_ceil(3);
    let text = [
        ("none", Variant::None),
        ("baseline", Variant::Baseline),
        ("candidate", Variant::Candidate),
    ]
    .map(|(name, variant)| format!("{name} {}/{planned}", state.variant_count(variant)))
    .join(" · ");
    Line::styled(format!(" {text}"), Style::new().fg(TEXT))
}

fn count_line(state: &DashboardState) -> Line<'static> {
    let c = state.counts();
    Line::styled(
        format!(
            " pass {} · fail {} · error {} · contaminated {} · skipped {}",
            c.pass,
            c.fail,
            c.error,
            c.contaminated,
            state.skipped().len()
        ),
        Style::new().fg(MUTED),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_screen_shows_task_table_and_recent_trials() {
        use crate::events::RunEvent;
        use crate::render::dashboard::DashboardInput;
        use crate::render::dashboard::state::test_record;
        use crate::trial::Outcome;

        let mut state = DashboardState::new_live();
        state
            .apply(&DashboardInput::Run(RunEvent::RunStarted {
                run_id: "20261129T000000Z-abcd".into(),
                total: 3,
            }))
            .unwrap();
        state
            .apply(&DashboardInput::Run(RunEvent::TrialFinished {
                index: 0,
                record: Box::new(test_record("product-search", Variant::None, Outcome::Pass)),
            }))
            .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("product-search"), "{text}");
        assert!(text.contains("1/1"), "{text}");
        assert!(text.contains("20261129T000000Z-abcd"), "{text}");
        assert!(text.contains("PASS"), "{text}");
        assert!(!text.contains("Verdicts are calculated"), "{text}");
    }

    #[test]
    fn final_live_screen_shows_result_and_cost() {
        use crate::events::RunEvent;
        use crate::render::dashboard::DashboardInput;
        use crate::render::dashboard::state::test_record;
        use crate::trial::Outcome;
        use crate::verdict::{Counts, Summary, Verdict};

        let mut state = DashboardState::new_live();
        state
            .apply(&DashboardInput::Run(RunEvent::RunStarted {
                run_id: "live".into(),
                total: 1,
            }))
            .unwrap();
        let record = test_record("product-search", Variant::Candidate, Outcome::Pass);
        state
            .apply(&DashboardInput::Run(RunEvent::TrialFinished {
                index: 0,
                record: Box::new(record.clone()),
            }))
            .unwrap();
        let summary = Summary {
            schema: 1,
            run_id: "live".into(),
            complete: true,
            overall: Verdict::Review,
            pairs: Vec::new(),
            counts: Counts::default(),
        };
        let mut report = crate::report::build(
            crate::report::ReportMeta {
                run_id: "live".into(),
                pack: "p".into(),
                assistants: vec!["mock".into()],
                trials: 1,
                results: "/tmp/run".into(),
                complete: true,
                cancelled: false,
            },
            &summary,
            &[record],
        );
        report.headline = vec![
            "Result: candidate 1/1 passed".into(),
            "Cost vs baseline: output +12.0%".into(),
        ];
        state
            .apply(&DashboardInput::Run(RunEvent::RunFinished {
                summary,
                complete: true,
                report: Some(Box::new(report)),
            }))
            .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Result: candidate 1/1 passed"), "{text}");
        assert!(text.contains("Cost vs baseline: output +12.0%"), "{text}");
        assert!(text.contains("All tasks"), "{text}");
        assert!(!text.contains("Interval 95%"), "{text}");
    }

    #[test]
    fn check_glyphs_follow_lowercase_status_names() {
        assert_eq!(check_glyph("functional: pass"), ("✓", GREEN));
        assert_eq!(check_glyph("domain: fail"), ("✕", RED));
        assert_eq!(check_glyph("domain: unscored"), ("!", AMBER));
    }
}
