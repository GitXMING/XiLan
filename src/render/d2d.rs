use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::cleaner::CLEANUP_OPERATIONS;
use crate::config::DockMode;
use crate::monitor::MetricsSnapshot;
use crate::state::{Feedback, ThemeMode};

use super::theme::{Palette, color};
use super::{Action, Frame, Rect, SIDE_WIDTH};

const GIB: f64 = 1_073_741_824.0;
const MIB: f64 = 1_048_576.0;

pub struct Foreground {
    label: IDWriteTextFormat,
    brand: IDWriteTextFormat,
    compact: IDWriteTextFormat,
    number: IDWriteTextFormat,
    large: IDWriteTextFormat,
    small: IDWriteTextFormat,
    button: IDWriteTextFormat,
    toast: IDWriteTextFormat,
}

impl Foreground {
    pub fn new() -> Result<Self> {
        let factory = unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)? };
        let sans = w!("Segoe UI");
        let mono = w!("Consolas");
        let normal = DWRITE_FONT_WEIGHT_NORMAL;
        let bold = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let create = |family: PCWSTR, size, weight, center| unsafe {
            let format = factory.CreateTextFormat(
                family,
                None::<&IDWriteFontCollection>,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if center {
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            Ok::<_, windows::core::Error>(format)
        };
        Ok(Self {
            label: create(sans, 12.0, normal, false)?,
            brand: create(sans, 17.0, bold, false)?,
            compact: create(mono, 13.5, bold, false)?,
            number: create(mono, 13.0, bold, false)?,
            large: create(mono, 22.0, bold, false)?,
            small: create(mono, 10.5, normal, false)?,
            button: create(sans, 12.0, bold, true)?,
            toast: create(mono, 13.0, bold, true)?,
        })
    }

    pub fn draw(
        &self,
        context: &ID2D1DeviceContext,
        offset: Vector2,
        scene: &Scene<'_>,
    ) -> Result<()> {
        let transform = Matrix3x2 {
            M11: scene.scale,
            M22: scene.scale,
            M31: offset.X,
            M32: offset.Y,
            ..Default::default()
        };
        unsafe {
            context.SetDpi(96.0, 96.0);
            context.SetTransform(&transform);
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            context.Clear(Some(&color(0, 0.0)));
        }
        let palette = Palette::for_mode(scene.theme);
        let mut canvas = Canvas {
            context,
            brush: unsafe { context.CreateSolidColorBrush(&palette.foreground, None)? },
            palette,
            alpha: 1.0,
            fonts: self,
        };
        canvas.glass(scene.frame, scene.blurred)?;
        let rect = scene.frame.shape;
        // Button and text layouts are held at fixed widths while the card springs open.
        if rect.w > 2.0 && rect.h > 7.0 {
            let clip = bounds(Rect::new(
                rect.x + 1.0,
                rect.y + 3.5,
                rect.w - 2.0,
                rect.h - 7.0,
                0.0,
            ));
            unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        } else {
            return Ok(());
        }
        let result = canvas.content(scene);
        unsafe { context.PopAxisAlignedClip() };
        result
    }
}

pub struct Scene<'a> {
    pub frame: Frame,
    pub metrics: &'a MetricsSnapshot,
    pub theme: ThemeMode,
    pub scale: f32,
    pub hover: Option<Action>,
    pub blurred: bool,
}

struct Canvas<'a> {
    context: &'a ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    palette: Palette,
    alpha: f32,
    fonts: &'a Foreground,
}

impl Canvas<'_> {
    fn ink(&self, ink: D2D1_COLOR_F) -> &ID2D1SolidColorBrush {
        unsafe {
            self.brush.SetColor(&ink);
            self.brush.SetOpacity(self.alpha);
        }
        &self.brush
    }

    fn fill(&self, rect: Rect, ink: D2D1_COLOR_F) {
        if rect.w > 0.0 && rect.h > 0.0 {
            unsafe {
                self.context
                    .FillRoundedRectangle(&rounded(rect), self.ink(ink))
            };
        }
    }

    fn stroke(&self, rect: Rect, ink: D2D1_COLOR_F, width: f32) {
        if rect.w > 0.0 && rect.h > 0.0 {
            unsafe {
                self.context.DrawRoundedRectangle(
                    &rounded(rect),
                    self.ink(ink),
                    width,
                    None::<&ID2D1StrokeStyle>,
                )
            };
        }
    }

    fn vertical_gradient(
        &self,
        rect: Rect,
        stops: &[(f32, D2D1_COLOR_F)],
    ) -> Result<ID2D1LinearGradientBrush> {
        let target: &ID2D1RenderTarget = self.context;
        let stops: Vec<_> = stops
            .iter()
            .map(|&(position, color)| D2D1_GRADIENT_STOP { position, color })
            .collect();
        let gradient = unsafe {
            let collection = target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 {
                        X: rect.x,
                        Y: rect.y,
                    },
                    endPoint: Vector2 {
                        X: rect.x,
                        Y: rect.y + rect.h,
                    },
                },
                None,
                &collection,
            )?
        };
        unsafe { gradient.SetOpacity(self.alpha) };
        Ok(gradient)
    }

    fn gradient(&self, rect: Rect, stops: &[(f32, D2D1_COLOR_F)]) -> Result<()> {
        let gradient = self.vertical_gradient(rect, stops)?;
        unsafe { self.context.FillRoundedRectangle(&rounded(rect), &gradient) };
        Ok(())
    }

    fn text(&self, text: &str, format: &IDWriteTextFormat, rect: Rect, ink: D2D1_COLOR_F) {
        let mut utf16 = [0u16; 256];
        let mut length = 0;
        for character in text.encode_utf16().take(utf16.len()) {
            utf16[length] = character;
            length += 1;
        }
        unsafe {
            self.context.DrawText(
                &utf16[..length],
                format,
                &bounds(rect),
                self.ink(ink),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    fn shadow(&self, rect: Rect) {
        // Thin, low-opacity layers approximate the falloff without another D2D surface.
        let shifted = Rect {
            y: rect.y + 3.0,
            ..rect
        };
        for (spread, weight) in [
            (9.0, 0.015),
            (8.0, 0.025),
            (7.0, 0.04),
            (6.0, 0.06),
            (5.0, 0.08),
            (4.0, 0.11),
            (3.0, 0.14),
            (2.0, 0.16),
            (1.0, 0.16),
            (0.0, 0.15),
        ] {
            let mut ink = self.palette.shadow_color;
            ink.a *= weight;
            self.fill(outset(shifted, spread), ink);
        }
        // Replace the interior with transparent pixels before drawing the glass tint.
        unsafe {
            let previous = self.context.GetPrimitiveBlend();
            self.context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
            self.fill(rect, color(0x000000, 0.0));
            self.context.SetPrimitiveBlend(previous);
        }
    }

    fn glass(&self, frame: Frame, blurred: bool) -> Result<()> {
        let rect = frame.shape;
        self.shadow(rect);
        let [top, bottom] = if !blurred {
            self.palette.fallback_tint
        } else if frame.dock == DockMode::Top {
            let [compact_top, compact_bottom] = self.palette.compact_tint;
            let [expanded_top, expanded_bottom] = self.palette.expanded_tint;
            [
                mix_color(compact_top, expanded_top, frame.details),
                mix_color(compact_bottom, expanded_bottom, frame.details),
            ]
        } else {
            self.palette.expanded_tint
        };
        self.gradient(rect, &[(0.0, top), (1.0, bottom)])?;
        let specular = self.palette.specular_top;
        let clear = D2D1_COLOR_F { a: 0.0, ..specular };
        self.gradient(rect, &[(0.0, specular), (0.18, clear), (1.0, clear)])?;

        let inner = outset(rect, -0.75);
        let [top, middle, bottom] = self.palette.inner_bevel;
        let bevel = self.vertical_gradient(inner, &[(0.0, top), (0.55, middle), (1.0, bottom)])?;
        unsafe {
            self.context.DrawRoundedRectangle(
                &rounded(inner),
                &bevel,
                1.0,
                None::<&ID2D1StrokeStyle>,
            );
        }
        self.stroke(outset(rect, 0.25), self.palette.outer_border, 0.85);
        if frame.toast > 0.0
            && matches!(frame.feedback, Some(Feedback::Finished { report, .. }) if report.completed == CLEANUP_OPERATIONS && report.last_error == 0)
        {
            let mut glow = self.palette.down;
            glow.a = 0.32 * frame.toast;
            self.stroke(rect, glow, 1.6);
        }
        Ok(())
    }

    fn content(&mut self, scene: &Scene<'_>) -> Result<()> {
        let frame = scene.frame;
        let sample = scene.metrics;
        let details_alpha;
        if frame.dock == DockMode::Top {
            let (compact, expanded, toast) = top_content_opacity(frame.details, frame.toast);
            details_alpha = expanded;
            self.alpha = compact;
            if self.alpha > 0.02 && frame.shape.w >= 390.0 {
                self.compact(frame.shape, sample);
            }
            self.alpha = details_alpha;
            if self.alpha > 0.02 {
                self.expanded(frame, sample);
            }
            self.alpha = toast;
            if self.alpha > 0.02 {
                if let Some(feedback) = frame.feedback {
                    self.feedback(frame.shape, feedback);
                }
            }
        } else {
            details_alpha = frame.details;
            self.alpha = 1.0 - details_alpha;
            if self.alpha > 0.02 {
                let x = if frame.dock == DockMode::Left {
                    1.8
                } else {
                    SIDE_WIDTH - 4.8
                };
                let glow = Rect::new(
                    x,
                    frame.shape.y + 15.0,
                    3.0,
                    (frame.shape.h - 30.0).min(49.0),
                    1.5,
                );
                self.gradient(
                    glow,
                    &[
                        (0.0, color(0x87CAFF, 0.0)),
                        (0.48, color(0x87CAFF, 0.92)),
                        (1.0, color(0xB391FF, 0.0)),
                    ],
                )?;
            }
            self.alpha = details_alpha;
            if self.alpha > 0.02 {
                self.side(frame, sample);
            }
        }
        self.alpha = details_alpha;
        for (rect, action) in frame.buttons().into_iter().flatten() {
            self.button(rect, action, scene.hover == Some(action))?;
        }
        Ok(())
    }

    fn compact(&self, rect: Rect, sample: &MetricsSnapshot) {
        const UPLOAD_OFFSET: f32 = 311.0;
        const SPEED_SLOT: f32 = 54.0;
        let x = rect.x + (rect.w - UPLOAD_OFFSET - SPEED_SLOT) / 2.0;
        let y = rect.y;
        let metrics = [
            ("CPU", sample.cpu_percent),
            ("MEM", sample.mem_percent),
            ("GPU", sample.gpu_primary_percent),
        ];
        for (index, (label, value)) in metrics.into_iter().enumerate() {
            let left = x + 80.0 * index as f32;
            self.fill(
                Rect::new(left, y + 14.5, 6.0, 6.0, 3.0),
                self.palette.metric[index],
            );
            self.text(
                &format!("{label} {:>3.0}%", value),
                &self.fonts.compact,
                Rect::new(left + 11.0, y, 70.0, 35.0, 0.0),
                self.palette.foreground,
            );
        }
        self.fill(
            Rect::new(x + 238.0, y + 10.0, 1.0, 15.0, 0.0),
            self.palette.panel_border,
        );
        self.text(
            &format!("↓{:>6}", speed(sample.net_down_bps, true)),
            &self.fonts.compact,
            Rect::new(x + 251.0, y, SPEED_SLOT, 35.0, 0.0),
            self.palette.down,
        );
        self.text(
            &format!("↑{:>6}", speed(sample.net_up_bps, true)),
            &self.fonts.compact,
            Rect::new(x + UPLOAD_OFFSET, y, SPEED_SLOT, 35.0, 0.0),
            self.palette.up,
        );
    }

    fn expanded(&self, frame: Frame, sample: &MetricsSnapshot) {
        let rect = frame.shape;
        let x = rect.x + 15.0;
        let y = rect.y;
        self.text(
            "XiLan",
            &self.fonts.brand,
            Rect::new(x + 2.0, y + 11.0, 96.0, 30.0, 0.0),
            self.palette.foreground,
        );
        let cards = [
            ("CPU", sample.cpu_percent),
            ("MEM", sample.mem_percent),
            ("GPU", sample.gpu_primary_percent),
        ];
        let card_width = (rect.w - 46.0) / 3.0;
        for (index, (label, value)) in cards.into_iter().enumerate() {
            let left = x + index as f32 * (card_width + 8.0);
            let card = Rect::new(left, y + 49.0, card_width, 90.0, 13.0);
            self.fill(card, self.palette.panel);
            self.stroke(card, self.palette.panel_border, 0.75);
            self.text(
                label,
                &self.fonts.label,
                Rect::new(left + 10.0, y + 54.0, 85.0, 17.0, 0.0),
                self.palette.secondary,
            );
            self.text(
                &format!("{value:.0}%"),
                &self.fonts.large,
                Rect::new(left + 10.0, y + 69.0, card_width - 20.0, 29.0, 0.0),
                self.palette.foreground,
            );
            self.progress(
                Rect::new(left + 10.0, y + 101.0, card_width - 20.0, 4.0, 2.0),
                value,
                index,
            );
            if index == 1 {
                self.text(
                    &memory_detail(sample),
                    &self.fonts.small,
                    Rect::new(left + 9.0, y + 110.0, card_width - 13.0, 20.0, 0.0),
                    self.palette.secondary,
                );
            } else if index == 2 {
                for (line, gpu) in sample.gpus.iter().take(2).enumerate() {
                    let name = short_name(&gpu.name, 13);
                    self.text(
                        &format!("{name:<13} {:>3.0}%", gpu.usage_percent),
                        &self.fonts.small,
                        Rect::new(
                            left + 8.0,
                            y + 107.0 + line as f32 * 12.0,
                            card_width - 12.0,
                            13.0,
                            0.0,
                        ),
                        self.palette.secondary,
                    );
                }
            }
        }
        self.text(
            &format!("↓ {}", speed(sample.net_down_bps, false)),
            &self.fonts.number,
            Rect::new(x + 2.0, y + 150.0, 104.0, 28.0, 0.0),
            self.palette.down,
        );
        self.text(
            &format!("↑ {}", speed(sample.net_up_bps, false)),
            &self.fonts.number,
            Rect::new(x + 112.0, y + 150.0, 104.0, 28.0, 0.0),
            self.palette.up,
        );
    }

    fn side(&self, frame: Frame, sample: &MetricsSnapshot) {
        let x = frame.side_inner_left() + 12.0;
        let y = frame.shape.y + 8.0;
        for (index, (label, value, offset)) in [
            ("CPU", sample.cpu_percent, 0.0),
            ("MEM", sample.mem_percent, 29.0),
            ("GPU", sample.gpu_primary_percent, 75.0),
        ]
        .into_iter()
        .enumerate()
        {
            self.text(
                label,
                &self.fonts.label,
                Rect::new(x, y + offset, 49.0, 17.0, 0.0),
                self.palette.secondary,
            );
            self.text(
                &format!("{:>3.0}%", value),
                &self.fonts.number,
                Rect::new(x + 117.0, y + offset, 43.0, 17.0, 0.0),
                self.palette.foreground,
            );
            self.progress(
                Rect::new(x, y + offset + 19.0, 150.0, 3.0, 1.5),
                value,
                index,
            );
        }
        self.text(
            &memory_detail(sample),
            &self.fonts.small,
            Rect::new(x, y + 52.0, 151.0, 14.0, 0.0),
            self.palette.secondary,
        );
        let gpus: Vec<_> = sample
            .gpus
            .iter()
            .take(2)
            .map(|gpu| format!("{} {:.0}%", short_name(&gpu.name, 8), gpu.usage_percent))
            .collect();
        self.text(
            &gpus.join(" · "),
            &self.fonts.small,
            Rect::new(x, y + 98.0, 153.0, 14.0, 0.0),
            self.palette.secondary,
        );
        for (dy, label, value, ink) in [
            (119.0, "下载", sample.net_down_bps, self.palette.down),
            (144.0, "上传", sample.net_up_bps, self.palette.up),
        ] {
            self.text(
                label,
                &self.fonts.label,
                Rect::new(x, y + dy, 37.0, 17.0, 0.0),
                self.palette.secondary,
            );
            self.text(
                &format!("{:>12}", speed(value, false)),
                &self.fonts.number,
                Rect::new(x + 58.0, y + dy, 94.0, 17.0, 0.0),
                ink,
            );
        }
        if let Some(feedback) = frame.feedback {
            self.feedback(
                Rect::new(x - 4.0, frame.shape.y + 178.0, 160.0, 28.0, 8.0),
                feedback,
            );
        }
    }

    fn feedback(&self, rect: Rect, feedback: Feedback) {
        let (text, ink) = match feedback {
            Feedback::Running => ("正在清理系统内存…".to_owned(), self.palette.foreground),
            Feedback::Finished { report, .. } if report.completed == 0 => {
                ("内存清理失败".to_owned(), self.palette.metric[1])
            }
            Feedback::Finished { report, .. } => {
                let amount = if report.freed_bytes >= GIB as u64 {
                    format!("{:.1} GB", report.freed_bytes as f64 / GIB)
                } else {
                    format!("{:.0} MB", report.freed_bytes as f64 / MIB)
                };
                if report.completed == CLEANUP_OPERATIONS && report.last_error == 0 {
                    (format!("✓ 已释放 {amount} 内存"), self.palette.down)
                } else {
                    (format!("部分完成 · {amount}"), self.palette.metric[1])
                }
            }
        };
        self.text(&text, &self.fonts.toast, rect, ink);
    }

    fn button(&self, rect: Rect, action: Action, hover: bool) -> Result<()> {
        let label = match action {
            Action::Clean => {
                let stops = if hover {
                    [(0.0, color(0x10B981, 1.0)), (1.0, color(0x047857, 1.0))]
                } else {
                    [(0.0, color(0x10B981, 1.0)), (1.0, color(0x059669, 1.0))]
                };
                self.gradient(rect, &stops)?;
                let label = if rect.w > 90.0 {
                    "✦ 一键清理内存"
                } else {
                    "✦ 清理"
                };
                self.text(label, &self.fonts.button, rect, color(0xFFFFFF, 1.0));
                return Ok(());
            }
            Action::Dock(DockMode::Top) => "↑ 回顶部",
            Action::Dock(DockMode::Left) => "贴左",
            Action::Dock(DockMode::Right) => "贴右",
        };
        self.fill(
            rect,
            if hover {
                self.palette.button_hover
            } else {
                self.palette.button_bg
            },
        );
        self.stroke(rect, self.palette.panel_border, 0.75);
        self.text(label, &self.fonts.button, rect, self.palette.foreground);
        Ok(())
    }

    fn progress(&self, rect: Rect, value: f32, index: usize) {
        self.fill(rect, self.palette.panel_border);
        self.fill(
            Rect {
                w: rect.w * value.clamp(0.0, 100.0) / 100.0,
                ..rect
            },
            self.palette.metric[index],
        );
    }
}

fn top_content_opacity(details: f32, toast: f32) -> (f32, f32, f32) {
    const TOAST_START: f32 = 0.35;
    let compact = ((0.35 - details - toast) / 0.35).clamp(0.0, 1.0);
    let expanded = ((details - 0.40) / 0.60).clamp(0.0, 1.0)
        * ((TOAST_START - toast) / TOAST_START).clamp(0.0, 1.0);
    let toast = ((toast - TOAST_START) / (1.0 - TOAST_START)).clamp(0.0, 1.0);
    (compact, expanded, toast)
}

fn outset(rect: Rect, distance: f32) -> Rect {
    Rect::new(
        rect.x - distance,
        rect.y - distance,
        rect.w + 2.0 * distance,
        rect.h + 2.0 * distance,
        rect.radius + distance,
    )
}

fn mix_color(start: D2D1_COLOR_F, end: D2D1_COLOR_F, amount: f32) -> D2D1_COLOR_F {
    let mix = |from: f32, to: f32| from + (to - from) * amount;
    D2D1_COLOR_F {
        r: mix(start.r, end.r),
        g: mix(start.g, end.g),
        b: mix(start.b, end.b),
        a: mix(start.a, end.a),
    }
}

fn bounds(rect: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    }
}

fn rounded(rect: Rect) -> D2D1_ROUNDED_RECT {
    let radius = rect.radius.max(0.0).min(rect.w / 2.0).min(rect.h / 2.0);
    D2D1_ROUNDED_RECT {
        rect: bounds(rect),
        radiusX: radius,
        radiusY: radius,
    }
}

fn short_name(name: &str, width: usize) -> String {
    let name = if width < 10 {
        name.strip_prefix("Radeon ").unwrap_or(name)
    } else {
        name
    };
    name.chars().take(width).collect()
}

fn memory_detail(sample: &MetricsSnapshot) -> String {
    format!(
        "{:.1} / {:.1} GB",
        sample.mem_used_bytes as f64 / GIB,
        sample.mem_total_bytes as f64 / GIB
    )
}

fn speed(bps: u64, compact: bool) -> String {
    if bps >= MIB as u64 {
        let rate = bps as f64 / MIB;
        if compact && rate >= 100.0 {
            format!("{rate:.0}M")
        } else if compact {
            format!("{rate:.1}M")
        } else {
            format!("{rate:.1} MB/s")
        }
    } else if bps >= 1024 {
        let rate = bps as f64 / 1024.0;
        if compact {
            format!("{rate:.0}K")
        } else {
            format!("{rate:.0} KB/s")
        }
    } else if compact {
        format!("{bps}B")
    } else {
        format!("{bps} B/s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_text_layers_do_not_overlap_in_either_direction() {
        assert_eq!(top_content_opacity(0.0, 0.0), (1.0, 0.0, 0.0));
        assert_eq!(top_content_opacity(1.0, 0.0), (0.0, 1.0, 0.0));
        assert_eq!(top_content_opacity(0.0, 1.0), (0.0, 0.0, 1.0));
        for details in 0..=100 {
            for toast in 0..=100 {
                let (compact, expanded, toast) =
                    top_content_opacity(details as f32 / 100.0, toast as f32 / 100.0);
                assert!(
                    [compact, expanded, toast]
                        .iter()
                        .filter(|&&alpha| alpha > 0.0)
                        .count()
                        <= 1
                );
            }
        }
    }
}
