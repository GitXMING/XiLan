use std::fmt::{self, Write};

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::cleaner::CleanupReport;
use crate::config::DockMode;
use crate::monitor::MetricsSnapshot;
use crate::state::{Feedback, ThemeMode};

use super::theme::{Palette, color};
use super::{Action, COMPACT_HEIGHT, Frame, Highlight, Rect, SIDE_WIDTH, SUMMARY_WIDTH, reveal};

const SHADOW_OFFSET: f32 = 2.0;
const SHADOW_SPREAD: f32 = 11.0;
pub(super) const SHADOW_BOTTOM: f32 = SHADOW_OFFSET + SHADOW_SPREAD;

const GIB: f64 = 1_073_741_824.0;
const MIB: f64 = 1_048_576.0;

// Keep transient formatting off the heap, including localized cleanup messages.
struct Label {
    bytes: [u8; 128],
    len: usize,
}

impl Label {
    fn new() -> Self {
        Self {
            bytes: [0; 128],
            len: 0,
        }
    }
}

impl fmt::Write for Label {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len + text.len();
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl std::ops::Deref for Label {
    type Target = str;

    fn deref(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).expect("labels contain complete UTF-8 strings")
    }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self)
    }
}

macro_rules! label {
    ($($args:tt)*) => {{
        let mut text = Label::new();
        write!(text, $($args)*).expect("bounded metric label");
        text
    }};
}

pub struct Foreground {
    factory: IDWriteFactory,
    fonts: Fonts,
    layouts: Vec<Option<TextLayout>>,
    brushes: Option<Brushes>,
}

struct TextLayout {
    text: [u16; 64],
    format: IDWriteTextFormat,
    width: f32,
    height: f32,
    layout: IDWriteTextLayout,
}

struct Fonts {
    figures: IDWriteTypography,
    label: IDWriteTextFormat,
    brand: IDWriteTextFormat,
    compact: IDWriteTextFormat,
    number: IDWriteTextFormat,
    large: IDWriteTextFormat,
    small: IDWriteTextFormat,
    detail_value: IDWriteTextFormat,
    side_label: IDWriteTextFormat,
    side_value: IDWriteTextFormat,
    side_caption: IDWriteTextFormat,
    button: IDWriteTextFormat,
    summary_label: IDWriteTextFormat,
    summary_value: IDWriteTextFormat,
}

impl Foreground {
    pub fn new() -> Result<Self> {
        let factory = unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)? };
        let sans = w!("Segoe UI");
        let cjk = w!("Microsoft YaHei UI");
        let normal = DWRITE_FONT_WEIGHT_NORMAL;
        let bold = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let create = |family: PCWSTR, size, weight, alignment| unsafe {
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
            format.SetTextAlignment(alignment)?;
            Ok::<_, windows::core::Error>(format)
        };
        let figures = unsafe { factory.CreateTypography()? };
        unsafe {
            figures.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
        }
        let left = DWRITE_TEXT_ALIGNMENT_LEADING;
        let right = DWRITE_TEXT_ALIGNMENT_TRAILING;
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let fonts = Fonts {
            figures,
            label: create(sans, 11.5, bold, left)?,
            brand: create(sans, 17.0, bold, left)?,
            compact: create(sans, 13.5, bold, left)?,
            number: create(sans, 14.5, bold, left)?,
            large: create(sans, 26.0, bold, left)?,
            small: create(sans, 11.5, normal, left)?,
            detail_value: create(sans, 11.5, bold, right)?,
            side_label: create(sans, 10.5, bold, left)?,
            side_value: create(sans, 12.0, bold, right)?,
            side_caption: create(sans, 10.5, normal, left)?,
            button: create(cjk, 11.0, normal, center)?,
            summary_label: create(sans, 10.0, bold, center)?,
            summary_value: create(sans, 13.0, bold, center)?,
        };
        // Some GPU names are wider than the whole column. Keep the numeric slot
        // independent and let DirectWrite trim names at a complete glyph.
        unsafe {
            let ellipsis = factory.CreateEllipsisTrimmingSign(&fonts.small)?;
            for format in [&fonts.small, &fonts.side_caption] {
                format.SetTrimming(
                    &DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    },
                    &ellipsis,
                )?;
            }
        }
        Ok(Self {
            factory,
            fonts,
            layouts: Vec::with_capacity(24),
            brushes: None,
        })
    }

    pub fn draw(
        &mut self,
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
        if self.brushes.as_ref().is_none_or(|b| b.theme != scene.theme) {
            self.brushes = Some(Brushes::new(context, scene.theme, palette)?);
        }
        let mut canvas = Canvas {
            context,
            brushes: self.brushes.as_ref().unwrap(),
            scale: scene.scale,
            palette,
            alpha: 1.0,
            fonts: &self.fonts,
            factory: &self.factory,
            layouts: &mut self.layouts,
            next_layout: 0,
        };
        canvas.glass(scene.frame, scene.blurred);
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
        canvas.content(scene);
        unsafe { context.PopAxisAlignedClip() };
        if let Some(hover) = scene.hover
            && hover.show_hint
        {
            canvas.hint(scene.frame, hover.action);
        }
        // Keep one layout per visible field, dropping the card's entries on collapse.
        canvas.layouts.truncate(canvas.next_layout);
        Ok(())
    }
}

pub struct Scene<'a> {
    pub frame: Frame,
    pub metrics: &'a MetricsSnapshot,
    pub theme: ThemeMode,
    pub scale: f32,
    pub hover: Option<Highlight>,
    pub blurred: bool,
}

// All draws on a composition surface share a D2D device. Reuse its brushes until
// a theme change or device rebuild, moving only their endpoints during a spring.
struct Brushes {
    theme: ThemeMode,
    solid: ID2D1SolidColorBrush,
    sheen: ID2D1LinearGradientBrush,
    rim: ID2D1LinearGradientBrush,
}

impl Brushes {
    fn new(target: &ID2D1RenderTarget, theme: ThemeMode, palette: Palette) -> Result<Self> {
        let gradient = |stops: &[D2D1_GRADIENT_STOP]| unsafe {
            let collection = target.CreateGradientStopCollection(
                stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default(),
                None,
                &collection,
            )
        };
        let stop = |position, color| D2D1_GRADIENT_STOP { position, color };
        let clear = |ink| D2D1_COLOR_F { a: 0.0, ..ink };
        let [key, light, shade, reflection] = palette.rim;
        let [gloss, bounce] = palette.sheen;
        Ok(Self {
            theme,
            solid: unsafe { target.CreateSolidColorBrush(&palette.foreground, None)? },
            sheen: gradient(&[
                stop(0.0, gloss),
                stop(
                    0.045,
                    D2D1_COLOR_F {
                        a: gloss.a * 0.62,
                        ..gloss
                    },
                ),
                stop(0.22, clear(gloss)),
                stop(0.78, clear(bounce)),
                stop(
                    0.965,
                    D2D1_COLOR_F {
                        a: bounce.a * 0.55,
                        ..bounce
                    },
                ),
                stop(1.0, bounce),
            ])?,
            rim: gradient(&[
                stop(0.02, key),
                stop(0.16, light),
                stop(0.43, shade),
                stop(0.64, shade),
                stop(0.86, light),
                stop(0.97, reflection),
            ])?,
        })
    }
}

struct Canvas<'a> {
    context: &'a ID2D1DeviceContext,
    brushes: &'a Brushes,
    scale: f32,
    palette: Palette,
    alpha: f32,
    fonts: &'a Fonts,
    factory: &'a IDWriteFactory,
    layouts: &'a mut Vec<Option<TextLayout>>,
    next_layout: usize,
}

impl Canvas<'_> {
    fn ink(&self, ink: D2D1_COLOR_F) -> &ID2D1SolidColorBrush {
        unsafe {
            self.brushes.solid.SetColor(&ink);
            self.brushes.solid.SetOpacity(self.alpha);
        }
        &self.brushes.solid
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

    fn gradient(&self, rect: Rect, brush: &ID2D1LinearGradientBrush, height: f32) {
        unsafe {
            brush.SetStartPoint(Vector2 {
                X: rect.x,
                Y: rect.y,
            });
            brush.SetEndPoint(Vector2 {
                X: rect.x,
                Y: rect.y + height,
            });
            brush.SetOpacity(self.alpha);
            self.context.FillRoundedRectangle(&rounded(rect), brush);
        }
    }

    fn text(&mut self, text: &str, format: &IDWriteTextFormat, rect: Rect, ink: D2D1_COLOR_F) {
        let mut utf16 = [0u16; 64];
        let mut length = 0;
        for character in text.encode_utf16().take(utf16.len()) {
            utf16[length] = character;
            length += 1;
        }
        let index = self.next_layout;
        self.next_layout += 1;
        if index == self.layouts.len() {
            self.layouts.push(None);
        }
        let slot = &mut self.layouts[index];
        if !slot.as_ref().is_some_and(|line| {
            line.text == utf16
                && line.format == *format
                && line.width == rect.w
                && line.height == rect.h
        }) {
            *slot = unsafe {
                self.factory
                    .CreateTextLayout(&utf16[..length], format, rect.w, rect.h)
            }
            .ok()
            .map(|layout| {
                if text.starts_with(|ch: char| ch.is_ascii_digit()) {
                    // One layout gives the figures and their smaller unit one baseline.
                    let all = DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: length as u32,
                    };
                    let _ = unsafe { layout.SetTypography(&self.fonts.figures, all) };
                    let unit = if format == &self.fonts.large {
                        16.0
                    } else if format == &self.fonts.side_value
                        || format == &self.fonts.summary_value
                    {
                        10.0
                    } else if format == &self.fonts.number || format == &self.fonts.compact {
                        11.5
                    } else {
                        0.0
                    };
                    if unit > 0.0
                        && let Some(index) = text.find(|ch: char| !ch.is_ascii_digit() && ch != '.')
                    {
                        let range = DWRITE_TEXT_RANGE {
                            startPosition: index as u32,
                            length: (length - index) as u32,
                        };
                        let _ = unsafe { layout.SetFontSize(unit, range) };
                    }
                }
                TextLayout {
                    text: utf16,
                    format: format.clone(),
                    width: rect.w,
                    height: rect.h,
                    layout,
                }
            });
        }
        if let Some(line) = &self.layouts[index] {
            unsafe {
                self.context.DrawTextLayout(
                    Vector2 {
                        X: rect.x,
                        Y: rect.y,
                    },
                    &line.layout,
                    self.ink(ink),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                )
            };
            return;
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

    fn shadow(&self, rect: Rect, side: bool) {
        // The docked panel has only 6 DIP of clearance above and below it.
        let offset = if side { 0.75 } else { SHADOW_OFFSET };
        let spread = if side { 6.0 } else { SHADOW_SPREAD };
        let shifted = Rect {
            y: rect.y + offset,
            ..rect
        };
        for (i, weight) in [0.23, 0.19, 0.16, 0.135, 0.105, 0.08, 0.055, 0.03, 0.015]
            .into_iter()
            .enumerate()
        {
            let distance = spread * (i + 1) as f32 / 9.0;
            let mut ink = self.palette.shadow;
            ink.a *= weight;
            let width = distance + offset + 1.0;
            self.stroke(outset(shifted, distance - width / 2.0), ink, width);
        }
    }

    fn glass(&self, frame: Frame, blurred: bool) {
        let rect = frame.shape;
        let side = frame.dock != DockMode::Top;
        self.shadow(rect, side);
        let tint = if !blurred {
            self.palette.opaque
        } else if side {
            self.palette.expanded
        } else {
            mix_color(self.palette.compact, self.palette.expanded, frame.details)
        };
        // Overwrite the inner part of the shadow in the same pass as the tint.
        unsafe {
            let previous = self.context.GetPrimitiveBlend();
            self.context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
            self.fill(rect, tint);
            self.context.SetPrimitiveBlend(previous);
        }
        self.gradient(rect, &self.brushes.sheen, rect.h);

        // Project the key light across the rounded outline. Its long-axis share
        // stays fixed as the capsule expands. The far corner picks up a reflection.
        let rim = &self.brushes.rim;
        let slope = (0.42 * rect.h + 0.4 * rect.radius) / rect.w;
        let length = (rect.h + slope * rect.w) / (1.0 + slope * slope);
        let width = (1.2 / self.scale).clamp(0.68, 0.9);
        unsafe {
            rim.SetStartPoint(Vector2 {
                X: rect.x,
                Y: rect.y,
            });
            rim.SetEndPoint(Vector2 {
                X: rect.x + length * slope,
                Y: rect.y + length,
            });
            self.context.DrawRoundedRectangle(
                &rounded(outset(rect, -width / 2.0)),
                rim,
                width,
                None::<&ID2D1StrokeStyle>,
            );
            // A second, softer inner edge gives the silhouette visible thickness.
            // Reuse the sheen so the reflection fades away along the long sides.
            let inner_width = (0.9 / self.scale).clamp(0.5, 0.7);
            self.context.DrawRoundedRectangle(
                &rounded(outset(rect, -1.35)),
                &self.brushes.sheen,
                inner_width,
                None::<&ID2D1StrokeStyle>,
            );
        }
    }

    fn content(&mut self, scene: &Scene<'_>) {
        let frame = scene.frame;
        let rect = frame.shape;
        let sample = scene.metrics;
        if frame.dock == DockMode::Top {
            let (compact, expanded) = top_content_opacity(frame.details);
            self.alpha = compact;
            if self.alpha > 0.02 {
                self.compact(rect, sample, frame.feedback);
            }
            self.alpha = expanded;
            if expanded > 0.02 {
                self.expanded(rect, sample, frame.feedback);
            }
        } else {
            self.alpha = 1.0 - reveal(rect.h, 35.0, 67.0);
            if self.alpha > 0.02 {
                self.bubble(rect, frame.feedback);
            }
            self.alpha = frame.summary_opacity();
            if self.alpha > 0.02 {
                self.summary(frame, sample);
            }
            self.alpha = reveal(frame.details, 0.78, 1.0);
            if self.alpha > 0.02 {
                self.side(frame, sample);
            }
        }
        for (button, action) in frame.buttons().into_iter().flatten() {
            self.alpha = frame.button_opacity(action);
            self.button(
                button,
                action,
                frame.dock,
                scene.hover.filter(|h| h.action == action),
            );
        }
    }

    fn bubble(&self, rect: Rect, feedback: Option<Feedback>) {
        let x = rect.x + rect.w / 2.0;
        let y = rect.y + rect.h / 2.0;
        match feedback {
            Some(Feedback::Running) => self.clock(x, y, 7.0),
            Some(Feedback::Finished { report, .. }) if report.success() => {
                self.line((x - 7.0, y), (x - 2.0, y + 5.0), 2.0, self.palette.success);
                self.line(
                    (x - 3.0, y + 5.0),
                    (x + 7.0, y - 5.0),
                    2.0,
                    self.palette.success,
                );
            }
            Some(Feedback::Finished { .. }) => {
                self.line((x, y - 7.0), (x, y + 2.0), 2.25, self.palette.warning);
                self.fill(
                    Rect::new(x - 1.4, y + 4.5, 2.8, 2.8, 1.4),
                    self.palette.warning,
                );
            }
            None => {
                for (i, height) in [9.0, 17.0, 12.0].into_iter().enumerate() {
                    let left = x + (i as f32 - 1.0) * 5.5;
                    self.fill(
                        Rect::new(left - 1.75, y - height / 2.0, 3.5, height, 1.75),
                        self.palette.metric[i],
                    );
                }
            }
        }
    }

    fn summary(&mut self, frame: Frame, sample: &MetricsSnapshot) {
        let x = frame.side_inner_left();
        let top = frame.shape.y;
        for (i, (label, value)) in metrics(sample).into_iter().enumerate() {
            let y = top + 7.0 + 39.0 * i as f32;
            let busy = i == 1 && matches!(frame.feedback, Some(Feedback::Running));
            if busy {
                self.clock(x + 18.0, y + 6.0, 5.0);
            }
            self.text(
                label,
                &self.fonts.summary_label,
                Rect::new(if busy { x + 7.0 } else { x }, y, SUMMARY_WIDTH, 13.0, 0.0),
                if busy {
                    self.palette.up
                } else {
                    self.palette.secondary
                },
            );
            self.text(
                &label!("{value:.0}%"),
                &self.fonts.summary_value,
                Rect::new(x, y + 11.0, SUMMARY_WIDTH, 18.0, 0.0),
                self.palette.foreground,
            );
            self.progress(
                Rect::new(x + 13.0, y + 30.0, SUMMARY_WIDTH - 26.0, 2.5, 1.25),
                value,
                i,
            );
        }
        if let Some(Feedback::Finished { report, .. }) = frame.feedback {
            self.result(Rect::new(x, top + 126.0, SUMMARY_WIDTH, 37.0, 0.0), report);
        } else {
            self.side_network(sample, x + 7.0, top + 126.0, true);
        }
        self.fill(
            Rect::new(
                x + 12.0,
                top + 171.0,
                SUMMARY_WIDTH - 24.0,
                1.0 / self.scale,
                0.0,
            ),
            self.palette.rule,
        );
    }

    fn compact(&mut self, rect: Rect, sample: &MetricsSnapshot, feedback: Option<Feedback>) {
        let x = rect.x + (rect.w - super::COMPACT_WIDTH) / 2.0;
        let y = rect.y + (rect.h - COMPACT_HEIGHT) / 2.0;
        for (index, (label, value)) in metrics(sample).into_iter().enumerate() {
            let left = x + 16.0 + 76.0 * index as f32;
            let busy = index == 1 && matches!(feedback, Some(Feedback::Running));
            if busy {
                self.clock(left + 3.0, y + COMPACT_HEIGHT / 2.0, 5.5);
            } else {
                self.fill(
                    Rect::new(left, y + 14.75, 5.5, 5.5, 2.75),
                    self.palette.metric[index],
                );
            }
            let label_x = left + if busy { 11.5 } else { 9.0 };
            self.text(
                label,
                &self.fonts.label,
                Rect::new(label_x, y + 0.6, 30.0, COMPACT_HEIGHT, 0.0),
                if busy {
                    self.palette.up
                } else {
                    self.palette.secondary
                },
            );
            let number = left + [36.5, 40.5, 37.0][index];
            self.text(
                &label!("{value:.0}%"),
                &self.fonts.compact,
                Rect::new(number, y, 36.0, COMPACT_HEIGHT, 0.0),
                self.palette.foreground,
            );
        }
        self.fill(
            Rect::new(x + 244.0, y + 10.0, 1.0 / self.scale, 15.0, 0.0),
            self.palette.rule,
        );
        if let Some(Feedback::Finished { report, .. }) = feedback {
            self.result(Rect::new(x + 249.0, y, 138.0, COMPACT_HEIGHT, 0.0), report);
        } else {
            self.network(sample, x + 260.0, y + COMPACT_HEIGHT / 2.0, true);
        }
    }

    fn expanded(&mut self, rect: Rect, sample: &MetricsSnapshot, feedback: Option<Feedback>) {
        let x = rect.x + (rect.w - 382.0) / 2.0;
        let y = rect.y;
        self.text(
            "XiLan",
            &self.fonts.brand,
            Rect::new(x, y + 8.0, 96.0, 30.0, 0.0),
            self.palette.foreground,
        );
        if let Some(feedback) = feedback {
            self.panel_status(Rect::new(x + 53.0, y + 9.0, 135.0, 30.0, 0.0), feedback);
        }
        let alpha = self.alpha;
        for (index, (label, value)) in metrics(sample).into_iter().enumerate() {
            let left = x + 134.0 * index as f32;
            self.alpha = alpha;
            self.text(
                label,
                &self.fonts.label,
                Rect::new(left, y + 43.0, 60.0, 18.0, 0.0),
                self.palette.secondary,
            );
            self.alpha = alpha * reveal(rect.h, 104.0, 130.0);
            self.text(
                &label!("{value:.0}%"),
                &self.fonts.large,
                Rect::new(left - 0.5, y + 57.0, 94.0, 36.0, 0.0),
                self.palette.foreground,
            );
            self.progress(Rect::new(left, y + 96.0, 114.0, 3.5, 1.75), value, index);
        }
        self.alpha = alpha * reveal(rect.h, 139.0, 164.0);
        if self.alpha > 0.02 {
            self.text(
                &memory_detail(sample),
                &self.fonts.small,
                Rect::new(x + 134.0, y + 104.0, 121.0, 17.0, 0.0),
                self.palette.secondary,
            );
            for (line, gpu) in sample.gpus.iter().take(2).enumerate() {
                let top = y + 104.0 + line as f32 * 15.0;
                self.text(
                    &gpu.name,
                    &self.fonts.small,
                    Rect::new(x + 268.0, top, 80.0, 17.0, 0.0),
                    self.palette.secondary,
                );
                self.text(
                    &label!("{:.0}%", gpu.usage_percent),
                    &self.fonts.detail_value,
                    Rect::new(x + 348.0, top, 34.0, 17.0, 0.0),
                    self.palette.secondary,
                );
            }
        }
        self.alpha = alpha * reveal(rect.h, 180.0, 192.0);
        if self.alpha > 0.02 {
            self.fill(
                Rect::new(x, y + 142.0, 382.0, 1.0 / self.scale, 0.0),
                self.palette.rule,
            );
            self.network(sample, x, y + 165.0, false);
        }
    }

    fn network(&mut self, sample: &MetricsSnapshot, x: f32, center: f32, compact: bool) {
        let (step, gap, format) = if compact {
            (67.0, 15.0, &self.fonts.compact)
        } else {
            (191.0, 19.0, &self.fonts.number)
        };
        for (left, bps, down) in [
            (x, sample.net_down_bps, true),
            (x + step, sample.net_up_bps, false),
        ] {
            let ink = if down {
                self.palette.down
            } else {
                self.palette.up
            };
            self.arrow(left + 5.0, center, down, ink);
            self.text(
                &speed(bps, compact),
                format,
                Rect::new(left + gap, center - 12.0, step - gap - 2.0, 24.0, 0.0),
                self.palette.foreground,
            );
        }
    }

    fn side(&mut self, frame: Frame, sample: &MetricsSnapshot) {
        let x = frame.side_inner_left() + 14.0;
        let y = frame.shape.y;
        for (index, (label, value)) in metrics(sample).into_iter().enumerate() {
            let top = y + [8.0, 37.0, 80.0][index];
            self.text(
                label,
                &self.fonts.side_label,
                Rect::new(x, top, 50.0, 17.0, 0.0),
                self.palette.secondary,
            );
            self.text(
                &label!("{value:.0}%"),
                &self.fonts.side_value,
                Rect::new(x + 98.0, top, 50.0, 17.0, 0.0),
                self.palette.foreground,
            );
            self.progress(Rect::new(x, top + 19.0, 148.0, 2.5, 1.25), value, index);
        }
        let memory = Rect::new(x, y + 60.0, 148.0, 16.0, 0.0);
        if let Some(feedback) = frame.feedback {
            self.panel_status(memory, feedback);
        } else {
            self.text(
                &memory_detail(sample),
                &self.fonts.side_caption,
                memory,
                self.palette.secondary,
            );
        }
        for (index, gpu) in sample.gpus.iter().take(2).enumerate() {
            let left = x + index as f32 * 81.0;
            self.text(
                side_name(&gpu.name),
                &self.fonts.side_caption,
                Rect::new(left, y + 103.0, 34.0, 16.0, 0.0),
                self.palette.secondary,
            );
            self.text(
                &label!("{:.0}%", gpu.usage_percent),
                &self.fonts.detail_value,
                Rect::new(left + 35.0, y + 103.0, 32.0, 16.0, 0.0),
                self.palette.secondary,
            );
        }
        self.side_network(sample, x, y + 121.0, false);
        self.fill(
            Rect::new(x, y + 169.0, 148.0, 1.0 / self.scale, 0.0),
            self.palette.rule,
        );
    }

    fn side_network(&mut self, sample: &MetricsSnapshot, x: f32, y: f32, compact: bool) {
        let width = if compact { SUMMARY_WIDTH - 14.0 } else { 148.0 };
        let start = if compact { 12.0 } else { 47.0 };
        for (dy, label, value, down) in [
            (0.0, "下载", sample.net_down_bps, true),
            (19.0, "上传", sample.net_up_bps, false),
        ] {
            let ink = if down {
                self.palette.down
            } else {
                self.palette.up
            };
            self.arrow(x + 5.0, y + dy + 9.0, down, ink);
            if !compact {
                self.text(
                    label,
                    &self.fonts.button,
                    Rect::new(x + 13.0, y + dy, 30.0, 18.0, 0.0),
                    self.palette.secondary,
                );
            }
            self.text(
                &speed(value, compact),
                &self.fonts.side_value,
                Rect::new(x + start, y + dy, width - start, 18.0, 0.0),
                self.palette.foreground,
            );
        }
    }

    fn panel_status(&mut self, rect: Rect, feedback: Feedback) {
        match feedback {
            Feedback::Running => {
                self.text("正在清理内存…", &self.fonts.button, rect, self.palette.up)
            }
            Feedback::Finished { report, .. } => self.result(rect, report),
        }
    }

    fn result(&mut self, rect: Rect, report: CleanupReport) {
        let ink = if report.success() {
            self.palette.success
        } else {
            self.palette.warning
        };
        let (title, amount) = cleanup_label(report);
        if rect.w == SUMMARY_WIDTH {
            let row = Rect { h: 18.0, ..rect };
            self.text(title, &self.fonts.button, row, ink);
            self.text(
                &amount,
                &self.fonts.button,
                Rect {
                    y: row.y + 19.0,
                    ..row
                },
                ink,
            );
        } else {
            self.text(&label!("{title} {amount}"), &self.fonts.button, rect, ink);
        }
    }

    fn clock(&self, x: f32, y: f32, radius: f32) {
        let ink = self.palette.up;
        let size = 2.0 * radius;
        let weight = (radius * 0.22).max(1.15);
        self.stroke(
            Rect::new(x - radius, y - radius, size, size, radius),
            ink,
            weight,
        );
        self.line((x, y - radius * 0.65), (x, y + 0.5), weight, ink);
        self.line((x, y), (x + radius * 0.45, y + radius * 0.3), weight, ink);
    }

    fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, ink: D2D1_COLOR_F) {
        unsafe {
            self.context.DrawLine(
                Vector2 { X: a.0, Y: a.1 },
                Vector2 { X: b.0, Y: b.1 },
                self.ink(ink),
                width,
                None::<&ID2D1StrokeStyle>,
            );
        }
    }

    fn arrow(&self, x: f32, y: f32, down: bool, ink: D2D1_COLOR_F) {
        let dir = if down { 1.0 } else { -1.0 };
        self.line((x, y - 5.0 * dir), (x, y + 4.5 * dir), 1.6, ink);
        for dx in [-4.0, 4.0] {
            self.line(
                (x + dx, y + 0.5 * dir),
                (x - 0.4 * dx.signum(), y + 4.9 * dir),
                1.6,
                ink,
            );
        }
    }

    fn hint(&mut self, frame: Frame, action: Action) {
        let Some((button, _)) = frame
            .buttons()
            .into_iter()
            .flatten()
            .find(|(_, item)| *item == action)
        else {
            return;
        };
        self.alpha = 1.0;
        let (x, y) = match (frame.dock, action) {
            (DockMode::Top, _) => (frame.shape.x + frame.shape.w - 209.0, button.y + 5.0),
            (_, Action::Minimize) => {
                let left = if frame.dock == DockMode::Left {
                    SUMMARY_WIDTH + 6.0
                } else {
                    SIDE_WIDTH - SUMMARY_WIDTH - 78.0
                };
                (left, button.y + 5.0)
            }
            _ => (
                (button.x + button.w / 2.0 - 36.0).clamp(3.0, SIDE_WIDTH - 75.0),
                button.y - 21.0,
            ),
        };
        let tip = Rect::new(x, y, 72.0, 20.0, 7.0);
        self.fill(tip, self.palette.opaque);
        self.stroke(tip, self.palette.rule, 1.0);
        self.text(
            action.hint(),
            &self.fonts.button,
            tip,
            self.palette.foreground,
        );
    }

    fn button(&self, rect: Rect, action: Action, dock: DockMode, highlight: Option<Highlight>) {
        let pressed = highlight.is_some_and(|h| h.pressed);
        let hover = highlight.is_some();
        let x = rect.x + rect.w / 2.0;
        let y = rect.y + rect.h / 2.0 + if pressed { 1.0 } else { 0.0 };
        let face = if pressed { outset(rect, -1.5) } else { rect };
        if hover {
            self.fill(
                face,
                if pressed {
                    self.palette.rule
                } else {
                    self.palette.hover
                },
            );
        }
        let ink = if hover {
            self.palette.foreground
        } else {
            self.palette.secondary
        };
        match action {
            Action::Dock(DockMode::Top) => {
                self.line((x - 7.0, y - 6.5), (x + 7.0, y - 6.5), 1.5, ink);
                self.arrow(x, y + 2.0, false, ink);
            }
            Action::Dock(edge) => {
                let dir = if edge == DockMode::Left { -1.0 } else { 1.0 };
                self.stroke(Rect::new(x - 8.0, y - 6.5, 16.0, 13.0, 2.8), ink, 1.5);
                self.line((x + dir * 4.5, y - 6.0), (x + dir * 4.5, y + 6.0), 1.5, ink);
                self.chevron(x - dir * 1.5, y, dir, 2.8, ink);
            }
            Action::Collapse => {
                let dir = if dock == DockMode::Left { -1.0 } else { 1.0 };
                self.chevron(x, y, dir, 5.5, ink);
            }
            Action::Minimize => self.fill(Rect::new(x - 6.0, y - 0.9, 12.0, 1.8, 0.9), ink),
            Action::Clean => self.eraser(x, y, ink),
            Action::Cleaning => self.clock(x, y, 7.0),
        }
    }

    fn chevron(&self, x: f32, y: f32, dir: f32, size: f32, ink: D2D1_COLOR_F) {
        let dx = dir * size / 2.0;
        for sign in [-1.0, 1.0] {
            self.line(
                (x - dx, y + sign * size),
                (x + dx, y - sign * 0.45),
                1.5,
                ink,
            );
        }
    }

    fn eraser(&self, x: f32, y: f32, ink: D2D1_COLOR_F) {
        // The chamfer is flush with the same baseline as the docking icons.
        let outline = [
            (-8.0, 2.5),
            (0.0, -5.5),
            (5.0, -0.5),
            (-2.0, 6.5),
            (-4.0, 6.5),
            (-8.0, 2.5),
        ];
        for edge in outline.windows(2) {
            let [(ax, ay), (bx, by)] = [edge[0], edge[1]];
            self.line((x + ax, y + ay), (x + bx, y + by), 1.5, ink);
            self.fill(Rect::new(x + ax - 0.75, y + ay - 0.75, 1.5, 1.5, 0.75), ink);
        }
        self.line((x - 5.0, y - 0.5), (x, y + 4.5), 1.5, ink);
        self.line((x - 2.0, y + 6.5), (x + 7.5, y + 6.5), 1.5, ink);
        self.line((x + 3.5, y - 5.5), (x + 8.5, y - 5.5), 1.4, ink);
        self.line((x + 6.0, y - 8.0), (x + 6.0, y - 3.0), 1.4, ink);
    }

    fn progress(&self, rect: Rect, value: f32, index: usize) {
        self.fill(rect, self.palette.rule);
        self.fill(
            Rect {
                w: rect.w * value.clamp(0.0, 100.0) / 100.0,
                ..rect
            },
            self.palette.metric[index],
        );
    }
}

fn metrics(sample: &MetricsSnapshot) -> [(&'static str, f32); 3] {
    [
        ("CPU", sample.cpu_percent),
        ("MEM", sample.mem_percent),
        ("GPU", sample.gpu_primary_percent),
    ]
}

fn cleanup_label(report: CleanupReport) -> (&'static str, Label) {
    if report.completed == 0 {
        return ("清理失败", label!("请重试"));
    }
    let Some(measurement) = report.measurement else {
        let title = if report.completed < crate::cleaner::CLEANUP_OPERATIONS {
            "部分完成"
        } else {
            "统计失败"
        };
        return (title, label!("释放量未知"));
    };
    let bytes = measurement.freed_bytes;
    let amount = if bytes >= GIB as u64 {
        label!("{:.1} GB", bytes as f64 / GIB)
    } else {
        label!("{:.0} MB", bytes as f64 / MIB)
    };
    let title = if report.success() {
        "已释放"
    } else {
        "部分完成"
    };
    (title, amount)
}

fn top_content_opacity(details: f32) -> (f32, f32) {
    let compact = ((0.35 - details) / 0.35).clamp(0.0, 1.0);
    (compact, reveal(details, 0.35, 0.76))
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

fn side_name(name: &str) -> &str {
    ["Radeon ", "RTX ", "GTX ", "Intel(R) "]
        .into_iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name)
}

fn memory_detail(sample: &MetricsSnapshot) -> Label {
    label!(
        "{:.1} / {:.1} GB",
        sample.mem_used_bytes as f64 / GIB,
        sample.mem_total_bytes as f64 / GIB
    )
}

fn speed(bps: u64, compact: bool) -> Label {
    if bps >= MIB as u64 {
        // Keep extreme link rates within the same four-digit slot as 1023 B/s.
        let mut rate = bps as f64 / MIB;
        let mut unit = 'M';
        for next in ['G', 'T', 'P', 'E'] {
            if rate < 1024.0 {
                break;
            }
            rate /= 1024.0;
            unit = next;
        }
        if compact && rate >= 99.95 {
            label!("{rate:.0}{unit}")
        } else if compact {
            label!("{rate:.1}{unit}")
        } else {
            label!("{rate:.1} {unit}B/s")
        }
    } else if bps >= 1024 {
        let rate = bps as f64 / 1024.0;
        if compact {
            label!("{rate:.0}K")
        } else {
            label!("{rate:.0} KB/s")
        }
    } else if compact {
        label!("{bps}B")
    } else {
        label!("{bps} B/s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_labels_preserve_units_slots_and_unicode() {
        assert_eq!(&*label!("↓{:>6}", speed(1536, true)), "↓    2K");
        assert_eq!(&*label!("↑{:>6}", speed(1_572_864, true)), "↑  1.5M");
        assert_eq!(&*speed(1023, false), "1023 B/s");
        assert_eq!(&*speed(1024, false), "1 KB/s");
        assert_eq!(&*speed(1_048_576, false), "1.0 MB/s");
        assert_eq!(&*speed(0, true), "0B");
        assert_eq!(&*speed(1_048_575, true), "1024K");
        assert_eq!(&*speed(100 * 1_048_576 - 1, true), "100M");
        assert_eq!(&*speed(1 << 30, true), "1.0G");
        assert_eq!(&*speed(u64::MAX, true), "16.0E");
        assert_eq!(&*speed(u64::MAX, false), "16.0 EB/s");
        for boundary in [10, 20, 30, 40, 50, 60] {
            let threshold = 1_u64 << boundary;
            for rate in [threshold - 1, threshold, threshold + 1] {
                assert!(speed(rate, true).len() <= 6);
                assert!(speed(rate, false).len() <= 11);
            }
        }
        assert_eq!(side_name("Radeon 610M"), "610M");
        assert_eq!(side_name("RTX 4060"), "4060");
        assert_eq!(side_name("Intel(R) 锐炬"), "锐炬");
    }

    #[test]
    fn top_text_layers_do_not_overlap_in_either_direction() {
        assert_eq!(top_content_opacity(0.0), (1.0, 0.0));
        assert_eq!(top_content_opacity(1.0), (0.0, 1.0));
        for details in 0..=100 {
            let (compact, expanded) = top_content_opacity(details as f32 / 100.0);
            assert!(compact == 0.0 || expanded == 0.0);
        }
    }

    #[test]
    fn distinguishes_missing_measurements_from_zero_and_partial_cleanup() {
        let mut report = CleanupReport::default();
        assert_eq!(cleanup_label(report).0, "清理失败");
        report.completed = crate::cleaner::CLEANUP_OPERATIONS;
        assert_eq!(cleanup_label(report).0, "统计失败");
        report.measurement = Some(Default::default());
        assert_eq!(&*cleanup_label(report).1, "0 MB");
        report.completed -= 1;
        assert_eq!(cleanup_label(report).0, "部分完成");
        report.measurement = None;
        let (title, amount) = cleanup_label(report);
        assert_eq!((title, &*amount), ("部分完成", "释放量未知"));
    }
}
