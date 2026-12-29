mod composition;
mod d2d;
mod spring;
pub mod theme;

use std::time::Instant;

use windows::Win32::Foundation::HWND;
use windows::core::Result;

use crate::config::DockMode;
use crate::monitor::MetricsSnapshot;
use crate::state::{Feedback, IslandState, IslandUiState, ThemeMode};
use composition::Composition;
use spring::Spring;

pub const TOP_WIDTH: f32 = 460.0;
pub const TOP_HEIGHT: f32 = 236.0;
const COMPACT_WIDTH: f32 = 396.0;
const COMPACT_HEIGHT: f32 = 35.0;
pub const SIDE_WIDTH: f32 = 212.0;
pub const SIDE_HEIGHT: f32 = 230.0;
const SUMMARY_WIDTH: f32 = 64.0;
const SUMMARY_HEIGHT: f32 = 210.0;
const ACTION_WIDTH: f32 = 34.0;
const ACTION_STEP: f32 = 40.0;
const TOOLBAR_WIDTH: f32 = ACTION_WIDTH + 2.0 * ACTION_STEP;
const BUBBLE_SIZE: f32 = 34.0;
const SIDE_RADIUS: f32 = 18.0;
const PANEL_WIDTH: f32 = 176.0;
const EXPANDED_HEIGHT: f32 = 192.0;
const PANEL_HEIGHT: f32 = 218.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Self {
        Self { x, y, w, h, radius }
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        if x < self.x || x >= self.x + self.w || y < self.y || y >= self.y + self.h {
            return false;
        }
        let radius = self.radius.min(self.w / 2.0).min(self.h / 2.0);
        let dx = (x - self.x - self.w / 2.0).abs() - self.w / 2.0 + radius;
        let dy = (y - self.y - self.h / 2.0).abs() - self.h / 2.0 + radius;
        dx.max(0.0).powi(2) + dy.max(0.0).powi(2) <= radius.powi(2)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Clean,
    Dock(DockMode),
    Collapse,
    Minimize,
}

impl Action {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Clean => "清理内存",
            Self::Dock(DockMode::Left) => "停靠左侧",
            Self::Dock(DockMode::Right) => "停靠右侧",
            Self::Dock(DockMode::Top) => "回到顶部",
            Self::Collapse => "收起详情",
            Self::Minimize => "收为气泡",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Highlight {
    pub action: Action,
    pub pressed: bool,
    pub show_hint: bool,
}

#[derive(Clone, Copy)]
pub struct Frame {
    pub shape: Rect,
    pub dock: DockMode,
    view: crate::state::View,
    pub details: f32,
    pub toast: f32,
    pub opacity: f32,
    pub feedback: Option<Feedback>,
}

impl Frame {
    pub fn summary_opacity(self) -> f32 {
        reveal(self.shape.h, 173.0, SUMMARY_HEIGHT) * (1.0 - reveal(self.details, 0.0, 0.4))
    }

    pub fn button_opacity(self, action: Action) -> f32 {
        match (self.dock, action) {
            (DockMode::Top, _) => reveal(self.details, 0.65, 0.92),
            (_, Action::Minimize) => self.summary_opacity(),
            _ => reveal(self.details, 0.92, 1.0),
        }
    }

    // Rendering and hit testing share the same bounds, even during a transition.
    pub fn buttons(self) -> [Option<(Rect, Action)>; 3] {
        use crate::state::View;
        if self.feedback.is_some() {
            return [None; 3];
        }
        let button = |action, x, y| {
            (self.button_opacity(action) > 0.0).then_some((
                Rect::new(x, self.shape.y + y, ACTION_WIDTH, 30.0, 9.0),
                action,
            ))
        };
        let (x, y, first, second) = match (self.dock, self.view) {
            (DockMode::Top, View::Expanded) => (
                self.shape.x + self.shape.w - 13.0 - TOOLBAR_WIDTH,
                9.0,
                Action::Dock(DockMode::Left),
                Action::Dock(DockMode::Right),
            ),
            (DockMode::Top, _) | (_, View::Bubble) => return [None; 3],
            (_, View::Compact) => {
                let x = self.side_inner_left() + (SUMMARY_WIDTH - ACTION_WIDTH) / 2.0;
                return [
                    button(Action::Minimize, x, SUMMARY_HEIGHT - 36.0),
                    None,
                    None,
                ];
            }
            (_, View::Expanded) => (
                self.side_inner_left() + (PANEL_WIDTH - TOOLBAR_WIDTH) / 2.0,
                180.0,
                Action::Collapse,
                Action::Dock(DockMode::Top),
            ),
        };
        [
            button(first, x, y),
            button(second, x + ACTION_STEP, y),
            button(Action::Clean, x + ACTION_STEP * 2.0, y),
        ]
    }

    pub fn side_inner_left(self) -> f32 {
        self.shape.x.max(0.0)
    }
}

fn reveal(value: f32, start: f32, end: f32) -> f32 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub struct Motion {
    width: Spring,
    height: Spring,
    top: Spring,
    radius: Spring,
    slide: Spring,
    details: Spring,
    toast: Spring,
    toast_feedback: Option<Feedback>,
    opacity: Spring,
}

impl Motion {
    pub fn new(dock: DockMode) -> Self {
        let top = dock == DockMode::Top;
        Self {
            width: Spring::new(if top {
                COMPACT_WIDTH
            } else {
                SUMMARY_WIDTH + SIDE_RADIUS
            }),
            height: Spring::new(if top { COMPACT_HEIGHT } else { SUMMARY_HEIGHT }),
            top: Spring::new(if top {
                8.0
            } else {
                (SIDE_HEIGHT - SUMMARY_HEIGHT) / 2.0
            }),
            radius: Spring::new(if top { 17.5 } else { SIDE_RADIUS }),
            slide: Spring::new(if top { 0.0 } else { SIDE_RADIUS }),
            details: Spring::new(0.0),
            toast: Spring::new(0.0),
            toast_feedback: None,
            opacity: Spring::new(100.0),
        }
    }

    pub fn target(&mut self, state: &IslandState, now: Instant) {
        self.opacity.target = if state.suppressed { 0.0 } else { 100.0 };
        self.details.target = 0.0;
        self.toast.target = 0.0;
        match state.mode() {
            IslandUiState::TopCompact => self.size(COMPACT_WIDTH, COMPACT_HEIGHT, 8.0, 17.5),
            IslandUiState::TopExpanded => {
                self.size(422.0, EXPANDED_HEIGHT, 8.0, 23.0);
                self.details.target = 100.0;
            }
            IslandUiState::CleaningRunning | IslandUiState::CleaningResult { .. } => {
                self.toast_feedback = state.feedback;
                let finished = matches!(state.mode(), IslandUiState::CleaningResult { report, started_at }
                    if report.completed != 0 && now >= started_at);
                self.size(if finished { 300.0 } else { 310.0 }, 46.0, 8.0, 23.0);
                self.toast.target = 100.0;
            }
            IslandUiState::SideSummary => self.side(SUMMARY_WIDTH, SUMMARY_HEIGHT),
            IslandUiState::SideRevealed => {
                self.side(PANEL_WIDTH, PANEL_HEIGHT);
                self.details.target = 100.0;
            }
            IslandUiState::SideBubble => {
                self.size(
                    BUBBLE_SIZE,
                    BUBBLE_SIZE,
                    (SIDE_HEIGHT - BUBBLE_SIZE) / 2.0,
                    BUBBLE_SIZE / 2.0,
                );
                self.slide.target = -5.0;
            }
        }
    }

    fn side(&mut self, width: f32, height: f32) {
        // Clip the two outside corners at the monitor edge, keeping the inner pair round.
        self.size(
            width + SIDE_RADIUS,
            height,
            (SIDE_HEIGHT - height) / 2.0,
            SIDE_RADIUS,
        );
        self.slide.target = SIDE_RADIUS;
    }

    fn size(&mut self, width: f32, height: f32, top: f32, radius: f32) {
        self.width.target = width;
        self.height.target = height;
        self.top.target = top;
        self.radius.target = radius;
    }

    pub fn step(&mut self, seconds: f32) {
        for spring in [
            &mut self.width,
            &mut self.height,
            &mut self.top,
            &mut self.radius,
            &mut self.slide,
            &mut self.details,
            &mut self.toast,
            &mut self.opacity,
        ] {
            spring.step(seconds);
        }
    }

    pub fn animating(&self) -> bool {
        [
            self.width,
            self.height,
            self.top,
            self.radius,
            self.slide,
            self.details,
            self.toast,
            self.opacity,
        ]
        .iter()
        .any(Spring::animating)
    }

    pub fn frame(&self, state: &IslandState) -> Frame {
        let x = match state.dock {
            DockMode::Top => (TOP_WIDTH - self.width.value) / 2.0,
            DockMode::Left => -self.slide.value,
            DockMode::Right => SIDE_WIDTH - self.width.value + self.slide.value,
        };
        Frame {
            shape: Rect::new(
                x,
                self.top.value,
                self.width.value,
                self.height.value,
                self.radius.value.min(self.height.value / 2.0),
            ),
            dock: state.dock,
            view: state.view,
            details: (self.details.value / 100.0).clamp(0.0, 1.0),
            toast: (self.toast.value / 100.0).clamp(0.0, 1.0),
            opacity: (self.opacity.value / 100.0).clamp(0.0, 1.0),
            feedback: state.feedback.or_else(|| {
                if state.dock == DockMode::Top && self.toast.value > 0.0 {
                    self.toast_feedback
                } else {
                    None
                }
            }),
        }
    }
}

pub struct Renderer {
    composition: Composition,
}

impl Renderer {
    #[cfg(test)]
    pub fn has_backdrop(&self) -> bool {
        self.composition.has_backdrop()
    }

    pub fn new(window: HWND, width: i32, height: i32, transparency_enabled: bool) -> Result<Self> {
        Ok(Self {
            composition: Composition::new(window, width, height, transparency_enabled)?,
        })
    }

    pub fn set_transparency_enabled(&mut self, enabled: bool) -> Result<()> {
        self.composition.set_transparency_enabled(enabled)
    }

    pub fn draw(
        &mut self,
        frame: Frame,
        sample: &MetricsSnapshot,
        theme: ThemeMode,
        scale: f32,
        hover: Option<Highlight>,
    ) -> Result<()> {
        self.composition.draw(frame, sample, theme, scale, hover)
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        self.composition.resize(width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::CleanupReport;
    use std::time::Duration;

    #[test]
    fn expanded_controls_share_a_baseline_and_leave_drag_gaps() {
        for dock in [DockMode::Top, DockMode::Left, DockMode::Right] {
            let mut state = IslandState::new(dock);
            let mut motion = Motion::new(dock);
            state.reveal(Instant::now());
            motion.target(&state, Instant::now());
            motion.step(1.0);
            let frame = motion.frame(&state);
            let controls = frame.buttons().map(Option::unwrap);
            assert_eq!(controls[2].1, Action::Clean);
            for pair in controls.windows(2) {
                let (a, b) = (pair[0].0, pair[1].0);
                assert_eq!((a.y, a.w, a.h, a.radius), (b.y, b.w, b.h, b.radius));
                assert!(b.x - (a.x + a.w) >= 5.0);
            }
            state.start_cleanup();
            assert!(motion.frame(&state).buttons().iter().all(Option::is_none));
        }
    }

    #[test]
    fn side_views_have_separate_action_targets_and_a_round_bubble() {
        for dock in [DockMode::Left, DockMode::Right] {
            let mut state = IslandState::new(dock);
            let mut motion = Motion::new(dock);
            let mut frame = |state: &IslandState| {
                motion.target(state, Instant::now());
                motion.step(1.0);
                motion.frame(state)
            };
            let summary = frame(&state);
            assert_eq!(summary.buttons()[0].unwrap().1, Action::Minimize);
            assert_eq!(summary.buttons().into_iter().flatten().count(), 1);
            state.click_side();
            let detail = frame(&state);
            let mut last_right = 0.0;
            for (button, _) in detail.buttons().map(Option::unwrap) {
                assert!(button.x > last_right);
                assert!(
                    detail
                        .shape
                        .contains(button.x + button.w / 2.0, button.y + button.h / 2.0)
                );
                last_right = button.x + button.w;
            }
            state.click_side();
            state.minimize();
            let bubble = frame(&state);
            assert_eq!(bubble.shape.w, BUBBLE_SIZE);
            assert_eq!(bubble.shape.radius * 2.0, bubble.shape.h);
            assert!(bubble.buttons().into_iter().all(|slot| slot.is_none()));
            state.click_side();
            assert_eq!(frame(&state).shape, summary.shape);
        }
    }

    #[test]
    fn retains_cleanup_text_while_the_toast_fades_out() {
        let now = Instant::now();
        let mut state = IslandState::new(DockMode::Top);
        let mut motion = Motion::new(DockMode::Top);
        state.finish_cleanup(
            CleanupReport {
                freed_bytes: 640 * 1024 * 1024,
                ..Default::default()
            },
            now,
        );
        motion.target(&state, now);
        motion.step(2.0);
        let later = now + Duration::from_secs(2);
        state.update(later, false, false);
        assert!(state.feedback.is_none());

        motion.target(&state, later);
        motion.step(0.08);
        let fade = motion.frame(&state);
        assert!((0.35..1.0).contains(&fade.toast));
        assert!(
            matches!(fade.feedback, Some(Feedback::Finished { report, .. }) if report.freed_bytes == 640 * 1024 * 1024)
        );

        motion.step(2.0);
        let compact = motion.frame(&state);
        assert_eq!(compact.toast, 0.0);
        assert!(compact.feedback.is_none());
    }
}
