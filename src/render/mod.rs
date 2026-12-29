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
pub const SIDE_WIDTH: f32 = 212.0;
pub const SIDE_HEIGHT: f32 = 230.0;
pub const TAB_WIDTH: f32 = 7.0;
pub const TAB_HEIGHT: f32 = 64.0;
const PANEL_WIDTH: f32 = 176.0;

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
}

#[derive(Clone, Copy)]
pub struct Frame {
    pub shape: Rect,
    pub dock: DockMode,
    pub side_anchor: f32,
    pub details: f32,
    pub toast: f32,
    pub opacity: f32,
    pub feedback: Option<Feedback>,
}

impl Frame {
    pub fn buttons(self) -> [Option<(Rect, Action)>; 3] {
        let shape = self.shape;
        if self.dock == DockMode::Top {
            if self.details <= 0.65 || self.feedback.is_some() {
                return [None; 3];
            }
            let right = shape.x + shape.w;
            [
                Some((
                    Rect::new(right - 115.0, shape.y + 13.0, 47.0, 25.0, 12.5),
                    Action::Dock(DockMode::Left),
                )),
                Some((
                    Rect::new(right - 62.0, shape.y + 13.0, 47.0, 25.0, 12.5),
                    Action::Dock(DockMode::Right),
                )),
                Some((
                    Rect::new(right - 146.0, shape.y + 150.0, 131.0, 28.0, 14.0),
                    Action::Clean,
                )),
            ]
        } else if self.details > 0.65 && self.feedback.is_none() {
            let left = self.side_inner_left();
            [
                Some((
                    Rect::new(left + 12.0, shape.y + 181.0, 63.0, 27.0, 13.5),
                    Action::Clean,
                )),
                Some((
                    Rect::new(left + 80.0, shape.y + 181.0, 84.0, 27.0, 13.5),
                    Action::Dock(DockMode::Top),
                )),
                None,
            ]
        } else {
            [None; 3]
        }
    }

    pub fn side_inner_left(self) -> f32 {
        if self.dock == DockMode::Left {
            self.shape.x + self.shape.radius
        } else {
            self.shape.x
        }
    }

    pub fn hover_hit(self, x: f32, y: f32, side_hidden: bool) -> bool {
        let (width, height) = if self.dock == DockMode::Top {
            (TOP_WIDTH, TOP_HEIGHT)
        } else {
            (SIDE_WIDTH, SIDE_HEIGHT)
        };
        if x < 0.0 || x >= width || y < 0.0 || y >= height {
            return false;
        }
        let edge_distance = if self.dock == DockMode::Left {
            x
        } else {
            width - x
        };
        self.shape.contains(x, y)
            || (side_hidden
                && self.dock != DockMode::Top
                && edge_distance <= TAB_WIDTH + 10.0
                && (y - self.side_anchor).abs() <= TAB_HEIGHT / 2.0)
    }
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
    pub fn new(dock: DockMode, side_anchor: f32) -> Self {
        let top = dock == DockMode::Top;
        Self {
            width: Spring::new(if top { 396.0 } else { PANEL_WIDTH + 18.0 }),
            height: Spring::new(if top { 35.0 } else { TAB_HEIGHT }),
            top: Spring::new(if top {
                8.0
            } else {
                side_anchor - TAB_HEIGHT / 2.0
            }),
            radius: Spring::new(if top { 17.5 } else { 18.0 }),
            slide: Spring::new(if top { 0.0 } else { PANEL_WIDTH - TAB_WIDTH }),
            details: Spring::new(0.0),
            toast: Spring::new(0.0),
            toast_feedback: None,
            opacity: Spring::new(100.0),
        }
    }

    pub fn target(&mut self, state: &IslandState, side_anchor: f32, now: Instant) {
        self.opacity.target = if state.suppressed { 0.0 } else { 100.0 };
        self.details.target = 0.0;
        self.toast.target = 0.0;
        match state.mode() {
            IslandUiState::TopCompact => self.size(396.0, 35.0, 8.0, 17.5),
            IslandUiState::TopExpanded => {
                self.size(422.0, 192.0, 8.0, 24.0);
                self.details.target = 100.0;
            }
            IslandUiState::CleaningRunning | IslandUiState::CleaningResult { .. } => {
                self.toast_feedback = state.feedback;
                let finished = matches!(state.mode(), IslandUiState::CleaningResult { report, started_at }
                    if report.completed != 0 && now >= started_at);
                self.size(if finished { 300.0 } else { 310.0 }, 46.0, 8.0, 23.0);
                self.toast.target = 100.0;
            }
            IslandUiState::SideHidden => {
                self.size(
                    PANEL_WIDTH + 18.0,
                    TAB_HEIGHT,
                    side_anchor - TAB_HEIGHT / 2.0,
                    18.0,
                );
                self.slide.target = PANEL_WIDTH - TAB_WIDTH;
            }
            IslandUiState::SideRevealed => {
                self.size(PANEL_WIDTH + 18.0, 218.0, 6.0, 18.0);
                self.slide.target = 0.0;
                self.details.target = 100.0;
            }
        }
    }

    fn size(&mut self, width: f32, height: f32, top: f32, radius: f32) {
        self.width.target = width;
        self.height.target = height;
        self.top.target = top;
        self.radius.target = radius;
    }

    pub fn move_side_anchor(&mut self, side_anchor: f32) {
        self.top = Spring::new(side_anchor - TAB_HEIGHT / 2.0);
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

    pub fn frame(&self, state: &IslandState, side_anchor: f32) -> Frame {
        let x = match state.dock {
            DockMode::Top => (TOP_WIDTH - self.width.value) / 2.0,
            DockMode::Left => -18.0 - self.slide.value,
            DockMode::Right => SIDE_WIDTH - PANEL_WIDTH + self.slide.value,
        };
        Frame {
            shape: Rect::new(
                x,
                self.top.value,
                self.width.value,
                self.height.value,
                self.radius.value,
            ),
            dock: state.dock,
            side_anchor,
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
        hover: Option<Action>,
    ) -> Result<()> {
        self.composition.draw(frame, sample, theme, scale, hover)
    }

    pub fn resize(&mut self, width: i32, height: i32) -> Result<()> {
        self.composition.resize(width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::CleanupReport;
    use std::time::Duration;

    #[test]
    fn retains_cleanup_text_while_the_toast_fades_out() {
        let anchor = 115.0;
        let now = Instant::now();
        let mut state = IslandState::new(DockMode::Top);
        let mut motion = Motion::new(DockMode::Top, anchor);
        state.finish_cleanup(
            CleanupReport {
                freed_bytes: 640 * 1024 * 1024,
                ..Default::default()
            },
            now,
        );
        motion.target(&state, anchor, now);
        motion.step(2.0);
        let later = now + Duration::from_secs(2);
        state.update(later, false, false);
        assert!(state.feedback.is_none());

        motion.target(&state, anchor, later);
        motion.step(0.08);
        let fade = motion.frame(&state, anchor);
        assert!((0.35..1.0).contains(&fade.toast));
        assert!(
            matches!(fade.feedback, Some(Feedback::Finished { report, .. }) if report.freed_bytes == 640 * 1024 * 1024)
        );

        motion.step(2.0);
        let compact = motion.frame(&state, anchor);
        assert_eq!(compact.toast, 0.0);
        assert!(compact.feedback.is_none());
    }
}
