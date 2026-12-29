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
    SideSummary,
    SideRevealed,
    SideBubble,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum View {
    Compact,
    Expanded,
    Bubble,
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
    pub view: View,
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
            view: View::Compact,
            suppressed: false,
            feedback: None,
            hover_since: None,
            leave_since: None,
            top_rearm: false,
        }
    }

    pub fn mode(&self) -> IslandUiState {
        match (self.dock, self.view, self.feedback) {
            (DockMode::Top, _, Some(Feedback::Running)) => IslandUiState::CleaningRunning,
            (DockMode::Top, _, Some(Feedback::Finished { report, since })) => {
                IslandUiState::CleaningResult {
                    report,
                    started_at: since,
                }
            }
            (DockMode::Top, View::Expanded, None) => IslandUiState::TopExpanded,
            (DockMode::Top, _, None) => IslandUiState::TopCompact,
            (_, View::Expanded, _) => IslandUiState::SideRevealed,
            (_, View::Bubble, _) => IslandUiState::SideBubble,
            _ => IslandUiState::SideSummary,
        }
    }

    pub fn dock_at(&mut self, dock: DockMode) {
        self.dock = dock;
        self.view = if dock != DockMode::Top && self.feedback.is_some() {
            View::Expanded
        } else {
            View::Compact
        };
        self.clear_timers();
        self.top_rearm = false;
    }

    pub fn suppress(&mut self, suppress: bool) {
        self.suppressed = suppress;
        self.clear_timers();
        if self.dock == DockMode::Top {
            self.view = View::Compact;
            self.top_rearm = false;
        }
    }

    pub fn reveal(&mut self, now: Instant) {
        self.view = View::Expanded;
        self.top_rearm = false;
        self.leave_since = (self.dock == DockMode::Top).then_some(now);
    }

    pub fn click_side(&mut self) {
        if self.dock != DockMode::Top && self.feedback.is_none() {
            self.view = match self.view {
                View::Compact => View::Expanded,
                View::Expanded | View::Bubble => View::Compact,
            };
        }
    }

    pub fn minimize(&mut self) {
        if self.dock != DockMode::Top && self.feedback.is_none() {
            self.view = View::Bubble;
        }
    }

    pub fn start_cleanup(&mut self) {
        self.feedback = Some(Feedback::Running);
        if self.dock != DockMode::Top {
            self.view = View::Expanded;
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
                        self.view = View::Compact;
                        self.top_rearm = hovered;
                    }
                }
                _ => return,
            }
        }
        if self.suppressed || dragging || self.dock != DockMode::Top {
            self.clear_timers();
            return;
        }
        if hovered {
            self.leave_since = None;
            if self.view == View::Expanded || self.top_rearm {
                return;
            }
            let entered = *self.hover_since.get_or_insert(now);
            if now - entered >= Duration::from_millis(180) {
                self.view = View::Expanded;
            }
        } else {
            self.top_rearm = false;
            self.hover_since = None;
            if self.view == View::Expanded {
                let left = *self.leave_since.get_or_insert(now);
                if now - left >= Duration::from_millis(260) {
                    self.view = View::Compact;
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
        if self.suppressed || self.dock != DockMode::Top {
            return None;
        }
        if self.view == View::Expanded {
            self.leave_since
                .map(|since| since + Duration::from_millis(260))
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
        assert_eq!(state.view, View::Expanded);
        state.update(at(441), false, false);
        assert_eq!(state.view, View::Compact);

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
        assert_eq!(state.view, View::Expanded);
    }

    #[test]
    fn side_changes_on_click_only_and_survives_fullscreen_and_feedback() {
        for dock in [DockMode::Left, DockMode::Right] {
            let mut state = IslandState::new(dock);
            let start = Instant::now();
            let later = start + Duration::from_secs(3);
            state.update(start, true, false);
            state.update(later, true, false);
            assert!(matches!(state.mode(), IslandUiState::SideSummary));
            state.click_side();
            state.update(later, false, false);
            state.update(later + Duration::from_secs(2), false, false);
            assert!(matches!(state.mode(), IslandUiState::SideRevealed));
            state.click_side();
            assert_eq!(state.view, View::Compact);
            state.minimize();
            state.suppress(true);
            state.suppress(false);
            state.update(later, true, false);
            assert!(matches!(state.mode(), IslandUiState::SideBubble));
            state.click_side();
            assert_eq!(state.view, View::Compact);
            state.start_cleanup();
            state.click_side();
            state.minimize();
            assert_eq!(state.view, View::Expanded);
            state.finish_cleanup(CleanupReport::default(), later);
            state.update(later + Duration::from_millis(1900), false, false);
            assert!(state.feedback.is_none());
            assert!(state.deadline().is_none());
            state.dock_at(dock);
            assert_eq!(state.view, View::Compact);
        }
    }
}
