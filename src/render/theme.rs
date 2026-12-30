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

#[derive(Clone, Copy)]
pub struct Palette {
    pub compact: D2D1_COLOR_F,
    pub expanded: D2D1_COLOR_F,
    pub opaque: D2D1_COLOR_F,
    pub sheen: [D2D1_COLOR_F; 2],
    pub rim: [D2D1_COLOR_F; 4],
    pub shadow: D2D1_COLOR_F,
    pub foreground: D2D1_COLOR_F,
    pub secondary: D2D1_COLOR_F,
    pub rule: D2D1_COLOR_F,
    pub hover: D2D1_COLOR_F,
    pub metric: [D2D1_COLOR_F; 3],
    pub down: D2D1_COLOR_F,
    pub up: D2D1_COLOR_F,
    pub success: D2D1_COLOR_F,
    pub warning: D2D1_COLOR_F,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                compact: color(0x0C1626, 0.50),
                expanded: color(0x0E1828, 0.54),
                opaque: color(0x232A37, 1.0),
                sheen: [color(0xF2F8FF, 0.18), color(0xA9D7FF, 0.07)],
                rim: [
                    color(0xFFFFFF, 0.92),
                    color(0xD8F2FF, 0.24),
                    color(0x7BA6C8, 0.12),
                    color(0xE8F6FF, 0.62),
                ],
                shadow: color(0x040811, 0.22),
                foreground: color(0xFFFFFF, 1.0),
                secondary: color(0xE9EFF9, 0.98),
                rule: color(0xE5EFFF, 0.17),
                hover: color(0xFFFFFF, 0.12),
                metric: [
                    color(0x6EB7FF, 1.0),
                    color(0xFFC36A, 1.0),
                    color(0xC3A1FF, 1.0),
                ],
                down: color(0x65E8BD, 1.0),
                up: color(0x88D2FF, 1.0),
                success: color(0x99FFDC, 1.0),
                warning: color(0xFFDA92, 1.0),
            },
            ThemeMode::Light => Self {
                compact: color(0xF5FAFF, 0.50),
                expanded: color(0xF7FBFF, 0.55),
                opaque: color(0xF1F5FA, 1.0),
                sheen: [color(0xFFFFFF, 0.42), color(0xE4F4FF, 0.18)],
                rim: [
                    color(0xFFFFFF, 1.0),
                    color(0xFFFFFF, 0.68),
                    color(0x5D7C9C, 0.30),
                    color(0xFFFFFF, 0.94),
                ],
                shadow: color(0x182942, 0.18),
                foreground: color(0x101A2D, 1.0),
                secondary: color(0x25364E, 1.0),
                rule: color(0x182B46, 0.14),
                hover: color(0x182B46, 0.09),
                metric: [
                    color(0x2474E7, 1.0),
                    color(0xDA8114, 1.0),
                    color(0x8552DB, 1.0),
                ],
                down: color(0x006748, 1.0),
                up: color(0x075CA6, 1.0),
                success: color(0x005339, 1.0),
                warning: color(0x763500, 1.0),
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
