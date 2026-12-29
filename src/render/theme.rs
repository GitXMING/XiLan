use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

use crate::state::ThemeMode;

pub fn current() -> ThemeMode {
    let mut light = 0u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut light as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if result.0 == 0 && light != 0 {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

pub fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 255) as f32 / 255.0,
        g: ((rgb >> 8) & 255) as f32 / 255.0,
        b: (rgb & 255) as f32 / 255.0,
        a: alpha,
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub tint: u32,
    pub tint_alpha: f32,
    pub compact_alpha: f32,
    pub edge: D2D1_COLOR_F,
    pub hairline: D2D1_COLOR_F,
    pub panel: D2D1_COLOR_F,
    pub foreground: D2D1_COLOR_F,
    pub secondary: D2D1_COLOR_F,
    pub metric: [D2D1_COLOR_F; 3],
    pub down: D2D1_COLOR_F,
    pub up: D2D1_COLOR_F,
    pub shadow: D2D1_COLOR_F,
    pub highlight: D2D1_COLOR_F,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                tint: 0x101420,
                tint_alpha: 0.68,
                compact_alpha: 0.56,
                edge: color(0xFFFFFF, 0.22),
                hairline: color(0xFFFFFF, 0.12),
                panel: color(0xFFFFFF, 0.07),
                foreground: color(0xF8FAFC, 1.0),
                secondary: color(0xE2E8F0, 0.72),
                metric: [
                    color(0x60A5FA, 1.0),
                    color(0xFBBF24, 1.0),
                    color(0xC084FC, 1.0),
                ],
                down: color(0x34D399, 1.0),
                up: color(0x7DD3FC, 1.0),
                shadow: color(0x000000, 0.07),
                highlight: color(0xE6F5FF, 0.19),
            },
            ThemeMode::Light => Self {
                tint: 0xFFFFFF,
                tint_alpha: 0.76,
                compact_alpha: 0.62,
                edge: color(0xFFFFFF, 0.78),
                hairline: color(0x0F172A, 0.1),
                panel: color(0xFFFFFF, 0.48),
                foreground: color(0x0F172A, 1.0),
                secondary: color(0x475569, 1.0),
                metric: [
                    color(0x2563EB, 1.0),
                    color(0xD97706, 1.0),
                    color(0x7C3AED, 1.0),
                ],
                down: color(0x059669, 1.0),
                up: color(0x0284C7, 1.0),
                shadow: color(0x0F172A, 0.05),
                highlight: color(0xFFFFFF, 0.64),
            },
        }
    }
}
