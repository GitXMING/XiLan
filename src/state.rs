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

impl Feedback {
    fn deadline(self) -> Option<Instant> {
        match self {
            Feedback::Running => None,
            Feedback::Finished { report, since } => {
                let millis = if report.success() { 1200 } else { 1800 };
                Some(since + Duration::from_millis(millis))
            }
        }
    }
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
        match (self.dock, self.view) {
            (DockMode::Top, View::Expanded) => IslandUiState::TopExpanded,
            (DockMode::Top, _) => IslandUiState::TopCompact,
            (_, View::Expanded) => IslandUiState::SideRevealed,
            (_, View::Bubble) => IslandUiState::SideBubble,
            _ => IslandUiState::SideSummary,
        }
    }

    pub fn dock_at(&mut self, dock: DockMode) {
        self.dock = dock;
        self.view = View::Compact;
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
        if self.dock != DockMode::Top {
            self.view = match self.view {
                View::Compact => View::Expanded,
                View::Expanded | View::Bubble => View::Compact,
            };
        }
    }

    pub fn minimize(&mut self) {
        if self.dock != DockMode::Top {
            self.view = View::Bubble;
        }
    }

    pub fn cleaning(&self) -> bool {
        matches!(self.feedback, Some(Feedback::Running))
    }

    pub fn start_cleanup(&mut self, from_panel: bool) {
        self.feedback = Some(Feedback::Running);
        if from_panel {
            self.view = View::Compact;
            self.top_rearm = self.dock == DockMode::Top;
            self.clear_timers();
        }
    }

    pub fn finish_cleanup(&mut self, report: CleanupReport, now: Instant) {
        self.feedback = Some(Feedback::Finished { report, since: now });
    }

    pub fn update(&mut self, now: Instant, hovered: bool, dragging: bool) {
        if self
            .feedback
            .and_then(Feedback::deadline)
            .is_some_and(|end| now >= end)
        {
            self.feedback = None;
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
        let feedback = self.feedback.and_then(Feedback::deadline);
        let hover = if self.view == View::Expanded {
            self.leave_since
                .map(|since| since + Duration::from_millis(260))
        } else {
            self.hover_since
                .map(|since| since + Duration::from_millis(180))
        };
        hover.into_iter().chain(feedback).min()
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

        state.reveal(at(500));
        state.start_cleanup(true);
        state.update(at(501), true, false);
        state.update(at(5000), true, false);
        assert!(state.cleaning());
        assert_eq!(state.view, View::Compact);
        state.update(at(5010), false, false);
        state.update(at(5020), true, false);
        state.update(at(5200), true, false);
        assert_eq!(state.view, View::Expanded);
        state.finish_cleanup(
            CleanupReport {
                measurement: Some(Default::default()),
                completed: 6,
                last_error: 0,
            },
            at(5300),
        );
        assert!(!state.cleaning());
        state.update(at(5310), false, false);
        assert_eq!(state.deadline(), Some(at(5570)));
        state.update(at(5570), false, false);
        assert_eq!(state.view, View::Compact);
        assert_eq!(state.deadline(), Some(at(6500)));
        state.update(at(6500), false, false);
        assert!(state.feedback.is_none());
    }

    #[test]
    fn tray_cleanup_does_not_change_view_and_failure_can_be_retried() {
        for dock in [DockMode::Top, DockMode::Left, DockMode::Right] {
            let mut state = IslandState::new(dock);
            state.minimize();
            let view = state.view;
            state.start_cleanup(false);
            assert_eq!(state.view, view);
            state.suppress(true);
            let now = Instant::now();
            state.finish_cleanup(CleanupReport::default(), now);
            assert!(!state.cleaning());
            assert_eq!(state.deadline(), Some(now + Duration::from_millis(1800)));
            state.suppress(false);
            assert_eq!(state.view, view);
            state.start_cleanup(false);
            state.update(now + Duration::from_secs(10), false, false);
            assert!(state.cleaning());
            assert_eq!(state.view, view);
        }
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
            state.click_side();
            state.start_cleanup(true);
            assert_eq!(state.view, View::Compact);
            state.click_side();
            assert_eq!(state.view, View::Expanded);
            state.click_side();
            state.minimize();
            assert_eq!(state.view, View::Bubble);
            state.finish_cleanup(CleanupReport::default(), later);
            state.update(later + Duration::from_millis(1800), false, false);
            assert!(state.feedback.is_none());
            assert!(state.deadline().is_none());
            assert_eq!(state.view, View::Bubble);
            state.dock_at(dock);
            assert_eq!(state.view, View::Compact);
        }
    }
}
