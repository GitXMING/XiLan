use std::time::{Duration, Instant};

use crate::cleaner::CleanupReport;
use crate::config::DockMode;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug)]
pub enum IslandUiState {
    TopCompact,
    TopExpanded,
    CleaningRunning,
    CleaningResult {
        report: CleanupReport,
        started_at: Instant,
    },
    SideHidden,
    SideRevealed,
}

#[derive(Clone, Copy)]
pub enum Feedback {
    Running,
    Finished {
        report: CleanupReport,
        since: Instant,
    },
}

pub struct IslandState {
    pub dock: DockMode,
    pub expanded: bool,
    pub suppressed: bool,
    pub feedback: Option<Feedback>,
    hover_since: Option<Instant>,
    leave_since: Option<Instant>,
    top_rearm: bool,
}

impl IslandState {
    pub fn new(dock: DockMode) -> Self {
        Self {
            dock,
            expanded: false,
            suppressed: false,
            feedback: None,
            hover_since: None,
            leave_since: None,
            top_rearm: false,
        }
    }

    pub fn mode(&self) -> IslandUiState {
        match (self.dock, self.expanded, self.feedback) {
            (DockMode::Top, _, Some(Feedback::Running)) => IslandUiState::CleaningRunning,
            (DockMode::Top, _, Some(Feedback::Finished { report, since })) => {
                IslandUiState::CleaningResult {
                    report,
                    started_at: since,
                }
            }
            (DockMode::Top, true, None) => IslandUiState::TopExpanded,
            (DockMode::Top, false, None) => IslandUiState::TopCompact,
            (_, true, _) => IslandUiState::SideRevealed,
            _ => IslandUiState::SideHidden,
        }
    }

    pub fn dock_at(&mut self, dock: DockMode) {
        self.dock = dock;
        self.expanded = dock != DockMode::Top && self.feedback.is_some();
        self.clear_timers();
        self.top_rearm = false;
    }

    pub fn suppress(&mut self, suppress: bool) {
        if self.suppressed != suppress {
            self.suppressed = suppress;
            self.clear_timers();
            if !suppress {
                self.expanded = self.dock != DockMode::Top && self.feedback.is_some();
                self.top_rearm = false;
            }
        }
    }

    pub fn reveal(&mut self, now: Instant) {
        self.expanded = true;
        self.top_rearm = false;
        self.leave_since = Some(now);
    }

    pub fn start_cleanup(&mut self) {
        self.feedback = Some(Feedback::Running);
        if self.dock != DockMode::Top {
            self.expanded = true;
        }
        self.clear_timers();
    }

    pub fn finish_cleanup(&mut self, report: CleanupReport, now: Instant) {
        self.feedback = Some(Feedback::Finished { report, since: now });
    }

    pub fn update(&mut self, now: Instant, hovered: bool, dragging: bool) {
        if let Some(feedback) = self.feedback {
            match feedback {
                Feedback::Finished { since, .. } if now - since >= Duration::from_millis(1900) => {
                    self.feedback = None;
                    self.clear_timers();
                    if self.dock == DockMode::Top {
                        self.expanded = false;
                        self.top_rearm = hovered;
                    }
                }
                _ => return,
            }
        }
        if self.suppressed || dragging {
            self.clear_timers();
            return;
        }
        if hovered {
            self.leave_since = None;
            if self.expanded || self.top_rearm {
                return;
            }
            let entered = *self.hover_since.get_or_insert(now);
            if self.dock != DockMode::Top || now - entered >= Duration::from_millis(180) {
                self.expanded = true;
            }
        } else {
            self.top_rearm = false;
            self.hover_since = None;
            if self.expanded {
                let left = *self.leave_since.get_or_insert(now);
                let delay = if self.dock == DockMode::Top { 260 } else { 320 };
                if now - left >= Duration::from_millis(delay) {
                    self.expanded = false;
                    self.leave_since = None;
                }
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        match self.feedback {
            Some(Feedback::Finished { since, .. }) => {
                return Some(since + Duration::from_millis(1900));
            }
            Some(Feedback::Running) => return None,
            None => {}
        }
        if self.suppressed {
            return None;
        }
        if self.expanded {
            self.leave_since.map(|since| {
                since + Duration::from_millis(if self.dock == DockMode::Top { 260 } else { 320 })
            })
        } else {
            self.hover_since
                .map(|since| since + Duration::from_millis(180))
        }
    }

    fn clear_timers(&mut self) {
        self.hover_since = None;
        self.leave_since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_hover_and_cleanup_deadlines() {
        let mut state = IslandState::new(DockMode::Top);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        state.update(at(0), true, false);
        state.update(at(179), true, false);
        assert!(matches!(state.mode(), IslandUiState::TopCompact));
        state.update(at(180), true, false);
        assert!(matches!(state.mode(), IslandUiState::TopExpanded));
        state.update(at(181), false, false);
        state.update(at(440), false, false);
        assert!(state.expanded);
        state.update(at(441), false, false);
        assert!(!state.expanded);

        state.start_cleanup();
        assert!(matches!(state.mode(), IslandUiState::CleaningRunning));
        state.finish_cleanup(
            CleanupReport {
                freed_bytes: 640 * 1024 * 1024,
                completed: 6,
                last_error: 0,
            },
            at(550),
        );
        state.update(at(2449), true, false);
        assert!(matches!(state.mode(), IslandUiState::CleaningResult { .. }));
        state.update(at(2450), true, false);
        state.update(at(2700), true, false);
        assert!(matches!(state.mode(), IslandUiState::TopCompact));
        state.update(at(2701), false, false);
        state.update(at(2702), true, false);
        state.update(at(2882), true, false);
        assert!(state.expanded);
    }

    #[test]
    fn side_feedback_keeps_panel_open_and_fullscreen_restores_tab() {
        let mut state = IslandState::new(DockMode::Right);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        state.update(at(0), true, false);
        assert!(matches!(state.mode(), IslandUiState::SideRevealed));
        state.update(at(5), false, false);
        state.update(at(324), false, false);
        assert!(state.expanded);
        state.update(at(325), false, false);
        assert!(!state.expanded);

        state.start_cleanup();
        state.finish_cleanup(CleanupReport::default(), at(600));
        state.update(at(2499), false, false);
        assert!(state.expanded);
        state.update(at(2500), false, false);
        state.update(at(2820), false, false);
        assert!(!state.expanded);
        state.reveal(at(2821));
        state.suppress(true);
        state.suppress(false);
        assert!(matches!(state.mode(), IslandUiState::SideHidden));
        assert_eq!(state.dock, DockMode::Right);
    }
}
