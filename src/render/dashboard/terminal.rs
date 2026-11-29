//! Interactive terminal adapters for replay and live runs.
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;

use super::{DashboardInput, DashboardState, view};
use crate::demo::replay::{DemoReplay, ReplayCursor};
use crate::demo::{DemoError, DemoOptions};
use crate::events::RunEvent;

trait TerminalOps {
    fn raw_enabled(&self) -> io::Result<bool>;
    fn enable_raw(&mut self) -> io::Result<()>;
    fn disable_raw(&mut self) -> io::Result<()>;
    fn enter(&mut self) -> io::Result<()>;
    fn leave(&mut self) -> io::Result<()>;
    fn hide(&mut self) -> io::Result<()>;
    fn show(&mut self) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
}

struct RealOps;
impl TerminalOps for RealOps {
    fn raw_enabled(&self) -> io::Result<bool> {
        terminal::is_raw_mode_enabled()
    }
    fn enable_raw(&mut self) -> io::Result<()> {
        terminal::enable_raw_mode()
    }
    fn disable_raw(&mut self) -> io::Result<()> {
        terminal::disable_raw_mode()
    }
    fn enter(&mut self) -> io::Result<()> {
        execute!(io::stdout(), EnterAlternateScreen)
    }
    fn leave(&mut self) -> io::Result<()> {
        execute!(io::stdout(), LeaveAlternateScreen)
    }
    fn hide(&mut self) -> io::Result<()> {
        execute!(io::stdout(), Hide)
    }
    fn show(&mut self) -> io::Result<()> {
        execute!(io::stdout(), Show)
    }
    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

struct Guard<T: TerminalOps> {
    ops: T,
    raw: bool,
    alternate: bool,
    cursor: bool,
    closed: bool,
}

impl<T: TerminalOps> Guard<T> {
    fn acquire(ops: T) -> io::Result<Self> {
        let was_raw = ops.raw_enabled()?;
        let mut guard = Self {
            ops,
            raw: false,
            alternate: false,
            cursor: false,
            closed: false,
        };
        // An escape write may partly succeed before reporting an I/O error.
        // Mark attempted mutations first so Drop compensates for that too.
        if !was_raw {
            guard.raw = true;
            guard.ops.enable_raw()?;
        }
        guard.alternate = true;
        guard.ops.enter()?;
        guard.cursor = true;
        guard.ops.hide()?;
        Ok(guard)
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        let mut first = None;
        let mut collect = |result: io::Result<()>| {
            if let Err(error) = result
                && first.is_none()
            {
                first = Some(error);
            }
        };
        if self.cursor {
            collect(self.ops.show());
            self.cursor = false;
        }
        if self.alternate {
            collect(self.ops.leave());
            self.alternate = false;
        }
        if self.raw {
            collect(self.ops.disable_raw());
            self.raw = false;
        }
        collect(self.ops.flush());
        self.closed = true;
        first.map_or(Ok(()), Err)
    }
}

impl<T: TerminalOps> Drop for Guard<T> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub struct LiveDashboard {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
    _guard: Guard<RealOps>,
    state: DashboardState,
    started: Option<Instant>,
}

impl LiveDashboard {
    pub fn open() -> io::Result<Self> {
        let guard = Guard::acquire(RealOps)?;
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        Ok(Self {
            terminal,
            _guard: guard,
            state: DashboardState::new_live(),
            started: None,
        })
    }

    pub fn event(&mut self, event: RunEvent) -> Result<(), DemoError> {
        match event {
            RunEvent::TrialStarted { .. } => self.started = Some(Instant::now()),
            RunEvent::TrialFinished { .. } | RunEvent::RunFinished { .. } => self.started = None,
            _ => {}
        }
        self.state.apply(&DashboardInput::Run(event))
    }

    pub fn draw(&mut self, cancelling: bool) -> io::Result<()> {
        self.state.refresh(
            self.started.map_or(Duration::ZERO, |start| start.elapsed()),
            cancelling,
        );
        self.terminal.draw(|frame| view::draw(frame, &self.state))?;
        Ok(())
    }

    pub fn poll_interrupt(&mut self) -> io::Result<bool> {
        // Raw mode turns Ctrl+C into a key event rather than a process signal.
        if !event::poll(Duration::ZERO)? {
            return Ok(false);
        }
        Ok(matches!(event::read()?, Event::Key(key)
            if key.kind == KeyEventKind::Press
                && key.code == KeyCode::Char('c')
                && key.modifiers.contains(KeyModifiers::CONTROL)))
    }
}

fn guarded<T: TerminalOps, R>(
    ops: T,
    body: impl FnOnce() -> Result<R, DemoError>,
) -> Result<R, DemoError> {
    let mut guard = Guard::acquire(ops).map_err(DemoError::Terminal)?;
    let result = body();
    guard.restore().map_err(DemoError::Terminal)?;
    result
}

struct Playback<'a> {
    cursor: ReplayCursor<'a>,
    state: DashboardState,
    paused: bool,
    finished: bool,
    quit: bool,
    total_inputs: usize,
    interval: Duration,
    next: Duration,
}

impl<'a> Playback<'a> {
    fn new(replay: &'a DemoReplay, paused: bool, speed: f64) -> Self {
        let interval = Duration::from_secs_f64(0.25 / speed);
        Self {
            cursor: ReplayCursor::new(replay),
            state: DashboardState::new(replay.seed()),
            paused,
            finished: false,
            quit: false,
            total_inputs: replay.inputs.len(),
            interval,
            next: interval,
        }
    }
    fn step(&mut self) -> Result<(), DemoError> {
        if !self.finished && !self.quit {
            let advanced = self.cursor.advance(&mut self.state)?;
            self.finished = !advanced || self.cursor.position() == self.total_inputs;
        }
        Ok(())
    }
    fn tick(&mut self, now: Duration) -> Result<(), DemoError> {
        if !self.paused && !self.finished && !self.quit && now >= self.next {
            self.step()?;
            self.next = now.saturating_add(self.interval);
        }
        Ok(())
    }
    fn wait(&self, now: Duration) -> Duration {
        let cap = Duration::from_millis(50);
        if self.paused || self.finished {
            cap
        } else {
            self.next.saturating_sub(now).min(cap)
        }
    }
    fn key(&mut self, key: KeyEvent, now: Duration) -> Result<(), DemoError> {
        if key.kind == KeyEventKind::Release {
            return Ok(());
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('c')
                if key.code == KeyCode::Char('q')
                    || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if !self.finished {
                    self.cursor.cancel(&mut self.state)?;
                }
                self.quit = true;
            }
            KeyCode::Char(' ') if key.kind != KeyEventKind::Repeat => {
                self.paused = !self.paused;
                self.next = now.saturating_add(self.interval);
            }
            KeyCode::Right => {
                self.step()?;
                self.next = now.saturating_add(self.interval);
            }
            KeyCode::Up => self.state.scroll_by(-1),
            KeyCode::Down => self.state.scroll_by(1),
            KeyCode::Char('f') if key.kind != KeyEventKind::Repeat => {
                self.state.set_frozen(!self.state.frozen())
            }
            KeyCode::Char('[') | KeyCode::Char(']') | KeyCode::Tab => {
                let n = self.state.summary().map_or(0, |s| s.pairs.len());
                if n > 0 {
                    let selected = self.state.selected_pair();
                    self.state.select_pair(if key.code == KeyCode::Char('[') {
                        (selected + n - 1) % n
                    } else {
                        (selected + 1) % n
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn draw_playback(frame: &mut ratatui::Frame<'_>, playback: &Playback<'_>, elapsed: Duration) {
    view::draw(frame, &playback.state);
    let area = frame.area();
    if area.height < 6 {
        return;
    }
    let mode = if playback.finished {
        "FINISHED"
    } else if playback.paused {
        "PAUSED"
    } else {
        "PLAYING"
    };
    let action = if playback.paused { "play" } else { "pause" };
    let mut footer = format!("{mode} · q quit");
    if !playback.finished {
        footer.push_str(&format!(" · Space {action} · → step"));
    }
    if area.width >= view::FULL_WIDTH {
        footer.push_str(" · ↑↓ scroll · f freeze · [] pair");
        if playback.state.frozen() {
            footer.push_str(" · frozen");
        }
        if area.width >= 110 {
            let seconds = elapsed.as_secs();
            footer.push_str(&format!(
                " · replay {:02}:{:02}",
                seconds / 60,
                seconds % 60
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(footer),
        Rect::new(area.x, area.bottom() - 1, area.width, 1),
    );
}

pub fn play(replay: &DemoReplay, options: &DemoOptions) -> Result<DashboardState, DemoError> {
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    options.validate(interactive)?;
    if !interactive {
        return Err(DemoError::Usage(
            "interactive replay requires terminal input and output",
        ));
    }
    guarded(RealOps, || {
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        let mut playback = Playback::new(replay, options.paused, options.speed);
        let start = Instant::now();
        while !playback.quit {
            playback.tick(start.elapsed())?;
            terminal.draw(|frame| draw_playback(frame, &playback, start.elapsed()))?;
            // Polling is bounded; calculations happen only when advancing input,
            // never inside draw or in response to a resize/scroll/pause key.
            if event::poll(playback.wait(start.elapsed()))?
                && let Event::Key(key) = event::read()?
            {
                playback.key(key, start.elapsed())?;
            }
        }
        Ok(playback.state)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;
    use std::time::Duration;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;
    use crate::demo::fixtures::{DemoCase, load};
    use crate::demo::replay::build;

    struct FakeOps {
        calls: Rc<RefCell<Vec<&'static str>>>,
        fail: Option<&'static str>,
        already_raw: bool,
    }

    impl FakeOps {
        fn call(&mut self, name: &'static str) -> io::Result<()> {
            self.calls.borrow_mut().push(name);
            if self.fail == Some(name) {
                Err(io::Error::other("injected"))
            } else {
                Ok(())
            }
        }
    }

    impl TerminalOps for FakeOps {
        fn raw_enabled(&self) -> io::Result<bool> {
            Ok(self.already_raw)
        }
        fn enable_raw(&mut self) -> io::Result<()> {
            self.call("enable")
        }
        fn disable_raw(&mut self) -> io::Result<()> {
            self.call("disable")
        }
        fn enter(&mut self) -> io::Result<()> {
            self.call("enter")
        }
        fn leave(&mut self) -> io::Result<()> {
            self.call("leave")
        }
        fn hide(&mut self) -> io::Result<()> {
            self.call("hide")
        }
        fn show(&mut self) -> io::Result<()> {
            self.call("show")
        }
        fn flush(&mut self) -> io::Result<()> {
            self.call("flush")
        }
    }

    fn ops(fail: Option<&'static str>, raw: bool) -> (FakeOps, Rc<RefCell<Vec<&'static str>>>) {
        let calls = Rc::new(RefCell::new(Vec::new()));
        (
            FakeOps {
                calls: calls.clone(),
                fail,
                already_raw: raw,
            },
            calls,
        )
    }

    // Catches leaving raw/alternate/cursor state behind after partial setup failure.
    #[test]
    fn partial_setup_and_existing_raw_mode_restore_only_attempted_changes() {
        for (fail, expected) in [
            ("enable", vec!["enable", "disable", "flush"]),
            (
                "enter",
                vec!["enable", "enter", "leave", "disable", "flush"],
            ),
            (
                "hide",
                vec![
                    "enable", "enter", "hide", "show", "leave", "disable", "flush",
                ],
            ),
        ] {
            let (backend, calls) = ops(Some(fail), false);
            assert!(guarded(backend, || Ok(())).is_err());
            assert_eq!(*calls.borrow(), expected);
        }
        let (backend, calls) = ops(None, true);
        guarded(backend, || Ok(())).unwrap();
        assert_eq!(*calls.borrow(), ["enter", "hide", "show", "leave", "flush"]);
    }

    // Catches cleanup skipped on draw/read/broken-output errors or Rust unwinding.
    #[test]
    fn body_errors_and_unwind_restore_cursor_screen_and_echo() {
        for kind in [io::ErrorKind::BrokenPipe, io::ErrorKind::Other] {
            let (backend, calls) = ops(None, false);
            let result: Result<(), DemoError> =
                guarded(backend, || Err(io::Error::from(kind).into()));
            assert!(result.is_err());
            assert_eq!(
                *calls.borrow(),
                [
                    "enable", "enter", "hide", "show", "leave", "disable", "flush"
                ]
            );
        }
        let (backend, calls) = ops(None, false);
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<(), DemoError> = guarded(backend, || panic!("injected unwind"));
        }));
        assert!(panic.is_err());
        assert_eq!(
            *calls.borrow(),
            [
                "enable", "enter", "hide", "show", "leave", "disable", "flush"
            ]
        );
    }

    // Catches cleanup short-circuiting on its first error, or reporting success.
    #[test]
    fn restoration_error_is_reported_but_other_cleanup_still_runs() {
        let (backend, calls) = ops(Some("show"), false);
        assert!(guarded(backend, || Ok(())).is_err());
        let calls = calls.borrow();
        assert!(calls.windows(3).any(|w| w == ["show", "leave", "disable"]));
    }

    // Catches pause/timing/step acting on wall-clock sleeps or advancing more than once.
    #[test]
    fn injected_ticks_and_keys_honor_pause_step_scroll_freeze_and_quit() {
        let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
        let mut playback = Playback::new(&replay, true, 1.0);
        playback.tick(Duration::from_secs(10)).unwrap();
        assert_eq!(playback.cursor.position(), 0);
        playback
            .key(
                KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(playback.cursor.position(), 1);
        playback
            .key(
                KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        playback.tick(Duration::from_millis(249)).unwrap();
        assert_eq!(playback.cursor.position(), 1);
        playback.tick(Duration::from_millis(250)).unwrap();
        assert_eq!(playback.cursor.position(), 2);
        playback
            .key(
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert!(playback.state.frozen());
        playback
            .key(
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert!(playback.quit && playback.state.cancelled());
        assert!(!playback.state.complete());
        let position = playback.cursor.position();
        playback.tick(Duration::from_secs(100)).unwrap();
        assert_eq!(playback.cursor.position(), position);
    }

    // Catches final-hold input incorrectly turning a completed replay into cancellation.
    #[test]
    fn final_hold_and_ctrl_c_preserve_finished_results() {
        let replay = build(&load(DemoCase::UnsupportedCoverage).unwrap(), 42).unwrap();
        let mut playback = Playback::new(&replay, false, 20.0);
        for _ in 0..replay.inputs.len() {
            playback.step().unwrap();
        }
        assert!(playback.finished && !playback.quit);
        playback
            .key(
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                Duration::ZERO,
            )
            .unwrap();
        assert!(playback.quit);
        assert!(!playback.state.cancelled());
    }

    // Catches speed being ignored and advertised keys not reaching state controls.
    #[test]
    fn speed_and_display_controls_work_without_wall_clock_sleeps() {
        let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
        let mut playback = Playback::new(&replay, false, 20.0);
        assert_eq!(playback.wait(Duration::ZERO), Duration::from_micros(12_500));
        playback.tick(Duration::from_millis(12)).unwrap();
        assert_eq!(playback.cursor.position(), 0);
        playback.tick(Duration::from_millis(13)).unwrap();
        assert_eq!(playback.cursor.position(), 1);
        playback
            .state
            .apply(&super::super::DashboardInput::Preview {
                task: "one\ntwo\nthree".into(),
                response: "line\nline".into(),
            })
            .unwrap();
        playback
            .key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(playback.state.scroll(), 1);
        playback
            .key(
                KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(playback.state.scroll(), 0);
        playback
            .key(
                KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert!(playback.paused);
        assert_eq!(playback.wait(Duration::ZERO), Duration::from_millis(50));
        for variant in [
            crate::variant::Variant::Baseline,
            crate::variant::Variant::Candidate,
        ] {
            let source = replay
                .inputs
                .iter()
                .find_map(|input| match input {
                    super::super::DashboardInput::Run(crate::events::RunEvent::TrialFinished {
                        record,
                        ..
                    }) if record.variant == variant => Some((**record).clone()),
                    _ => None,
                })
                .unwrap();
            for assistant in ["first", "second"] {
                let mut record = source.clone();
                record.assistant = assistant.into();
                playback
                    .state
                    .apply(&super::super::DashboardInput::Run(
                        crate::events::RunEvent::TrialFinished {
                            index: 0,
                            record: Box::new(record),
                        },
                    ))
                    .unwrap();
            }
        }
        assert_eq!(playback.state.summary().unwrap().pairs.len(), 2);
        playback
            .key(
                KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(playback.state.selected_pair(), 1);
        playback
            .key(
                KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(playback.state.selected_pair(), 0);
        playback
            .key(
                KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE),
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(playback.state.selected_pair(), 1);
    }

    // Catches playback status covering the mock banner or hiding the exit key.
    #[test]
    fn terminal_footer_keeps_quit_and_pause_visible_in_narrow_layouts() {
        use ratatui::backend::TestBackend;
        let replay = build(&load(DemoCase::UnsupportedCoverage).unwrap(), 42).unwrap();
        let playback = Playback::new(&replay, true, 1.0);
        for (width, height) in [(1, 1), (40, 12), (80, 24), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| draw_playback(frame, &playback, Duration::ZERO))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let line = |y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            };
            assert!(line(0).starts_with('M'));
            if width >= 40 {
                assert!(line(0).contains(crate::demo::BANNER));
                let footer = line(height - 1);
                assert!(footer.contains("PAUSED"), "{footer}");
                assert!(footer.contains("q quit"), "{footer}");
                assert!(footer.contains("Space"), "{footer}");
            }
        }
    }
}
