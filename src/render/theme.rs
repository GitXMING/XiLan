use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{PCWSTR, w};

use crate::state::ThemeMode;

fn read_dword(name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (result.0 == 0).then_some(value)
}

pub fn current() -> ThemeMode {
    read_theme(read_dword)
}

fn read_theme(mut read: impl FnMut(PCWSTR) -> Option<u32>) -> ThemeMode {
    let light = read(w!("SystemUsesLightTheme"))
        .or_else(|| read(w!("AppsUseLightTheme")))
        .unwrap_or(0);
    if light != 0 {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

pub fn transparency_enabled() -> bool {
    read_transparency(read_dword)
}

fn read_transparency(read: impl FnOnce(PCWSTR) -> Option<u32>) -> bool {
    read(w!("EnableTransparency")).unwrap_or(1) != 0
}

pub fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 255) as f32 / 255.0,
        g: ((rgb >> 8) & 255) as f32 / 255.0,
        b: (rgb & 255) as f32 / 255.0,
        a: alpha,
    }
}

fn tint(rgb: u32, top: f32, bottom: f32) -> [D2D1_COLOR_F; 2] {
    [color(rgb, top), color(rgb, bottom)]
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub compact_tint: [D2D1_COLOR_F; 2],
    pub expanded_tint: [D2D1_COLOR_F; 2],
    pub fallback_tint: [D2D1_COLOR_F; 2],
    pub specular_top: D2D1_COLOR_F,
    pub outer_border: D2D1_COLOR_F,
    pub inner_bevel: [D2D1_COLOR_F; 3],
    pub panel: D2D1_COLOR_F,
    pub panel_border: D2D1_COLOR_F,
    pub button_bg: D2D1_COLOR_F,
    pub button_hover: D2D1_COLOR_F,
    pub foreground: D2D1_COLOR_F,
    pub secondary: D2D1_COLOR_F,
    pub metric: [D2D1_COLOR_F; 3],
    pub down: D2D1_COLOR_F,
    pub up: D2D1_COLOR_F,
    pub shadow_color: D2D1_COLOR_F,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                compact_tint: tint(0x0D121E, 0.42, 0.48),
                expanded_tint: tint(0x0B101B, 0.50, 0.56),
                fallback_tint: tint(0x141926, 0.86, 0.90),
                specular_top: color(0xEAF4FF, 0.22),
                outer_border: color(0x000000, 0.42),
                inner_bevel: [
                    color(0xFFFFFF, 0.36),
                    color(0xFFFFFF, 0.10),
                    color(0x93C5FD, 0.18),
                ],
                panel: color(0xFFFFFF, 0.065),
                panel_border: color(0xFFFFFF, 0.10),
                button_bg: color(0xFFFFFF, 0.09),
                button_hover: color(0xFFFFFF, 0.18),
                foreground: color(0xF8FAFC, 1.0),
                secondary: color(0xCBD5E1, 0.82),
                metric: [
                    color(0x60A5FA, 1.0),
                    color(0xFBBF24, 1.0),
                    color(0xC084FC, 1.0),
                ],
                down: color(0x34D399, 1.0),
                up: color(0x7DD3FC, 1.0),
                shadow_color: color(0x000000, 0.36),
            },
            ThemeMode::Light => Self {
                compact_tint: tint(0xF2F6FC, 0.28, 0.34),
                expanded_tint: tint(0xF4F7FC, 0.38, 0.44),
                fallback_tint: tint(0xEDF2F8, 0.82, 0.86),
                specular_top: color(0xFFFFFF, 0.34),
                outer_border: color(0x0F172A, 0.18),
                inner_bevel: [
                    color(0xFFFFFF, 0.85),
                    color(0xFFFFFF, 0.32),
                    color(0xFFFFFF, 0.55),
                ],
                panel: color(0x0F172A, 0.055),
                panel_border: color(0x0F172A, 0.08),
                button_bg: color(0x0F172A, 0.06),
                button_hover: color(0x0F172A, 0.13),
                foreground: color(0x0F172A, 1.0),
                secondary: color(0x334155, 1.0),
                metric: [
                    color(0x2563EB, 1.0),
                    color(0xD97706, 1.0),
                    color(0x7C3AED, 1.0),
                ],
                down: color(0x059669, 1.0),
                up: color(0x0284C7, 1.0),
                shadow_color: color(0x0F172A, 0.18),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_the_system_shell_theme_and_falls_back_to_the_app_theme() {
        let theme = |system, apps| {
            read_theme(|value| unsafe {
                if value.as_wide() == w!("SystemUsesLightTheme").as_wide() {
                    system
                } else {
                    apps
                }
            })
        };
        assert_eq!(theme(Some(0), Some(1)), ThemeMode::Dark);
        assert_eq!(theme(Some(1), Some(0)), ThemeMode::Light);
        assert_eq!(theme(None, Some(1)), ThemeMode::Light);
        assert_eq!(theme(None, None), ThemeMode::Dark);
    }

    #[test]
    fn transparency_defaults_to_enabled_and_honors_zero() {
        assert!(read_transparency(|_| None));
        assert!(read_transparency(|_| Some(1)));
        assert!(!read_transparency(|_| Some(0)));
    }
}
