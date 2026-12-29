use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

use crate::config::DockMode;
use crate::render::Action;

pub const WM_APP_TRAY: u32 = WM_APP + 4;

pub enum Command {
    Island(Action),
    Fullscreen,
    Autostart,
    Exit,
}

struct Icon {
    handle: HICON,
    owned: bool,
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.owned {
            let _ = unsafe { DestroyIcon(self.handle) };
        }
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

pub struct Tray {
    data: NOTIFYICONDATAW,
    _icon: Icon,
}

impl Tray {
    pub fn new(hwnd: HWND, module: HINSTANCE) -> Result<Self> {
        let icon = unsafe {
            match LoadImageW(
                Some(module),
                PCWSTR(101usize as _),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE,
            ) {
                Ok(image) => Icon {
                    handle: HICON(image.0),
                    owned: true,
                },
                Err(_) => Icon {
                    handle: LoadIconW(None, IDI_APPLICATION)?,
                    owned: false,
                },
            }
        };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: icon.handle,
            ..Default::default()
        };
        data.szTip[..5].copy_from_slice(&[88, 105, 76, 97, 110]);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Ok(Self { data, _icon: icon })
    }

    pub fn install(&self) -> Result<()> {
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &self.data).ok()?;
            Shell_NotifyIconW(NIM_SETVERSION, &self.data).ok()
        }
    }

    pub fn report_error(&self, text: &str) {
        let mut notification = self.data;
        notification.uFlags = NIF_INFO;
        notification.dwInfoFlags = NIIF_ERROR | NIIF_RESPECT_QUIET_TIME;
        notification.szInfoTitle[..5].copy_from_slice(&[88, 105, 76, 97, 110]);
        for (slot, unit) in notification.szInfo[..255]
            .iter_mut()
            .zip(text.encode_utf16())
        {
            *slot = unit;
        }
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &notification) };
    }

    pub fn menu(
        &self,
        point: POINT,
        dock: DockMode,
        fullscreen: bool,
        autostart: Option<bool>,
        cleaning: bool,
    ) -> Result<Option<Command>> {
        let menu = Menu(unsafe { CreatePopupMenu()? });
        let item = |id, flags, title| unsafe { AppendMenuW(menu.0, MF_STRING | flags, id, title) };
        let separator = || unsafe { AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null()) };
        let checked = |active| if active { MF_CHECKED } else { MF_UNCHECKED };
        item(
            1,
            if cleaning { MF_GRAYED } else { MF_ENABLED },
            w!("一键清理内存"),
        )?;
        separator()?;
        item(2, checked(dock == DockMode::Top), w!("停靠顶部居中"))?;
        item(3, checked(dock == DockMode::Left), w!("吸附左侧隐藏"))?;
        item(4, checked(dock == DockMode::Right), w!("吸附右侧隐藏"))?;
        separator()?;
        item(5, checked(fullscreen), w!("全屏自动隐藏"))?;
        let boot_flags = autostart.map_or(MF_GRAYED, checked);
        item(6, boot_flags, w!("开机静默自启（管理员）"))?;
        separator()?;
        item(7, MF_ENABLED, w!("退出 XiLan"))?;
        let selected = unsafe {
            let _ = SetForegroundWindow(self.data.hWnd);
            let selected = TrackPopupMenu(
                menu.0,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                point.x,
                point.y,
                None,
                self.data.hWnd,
                None,
            )
            .0;
            let _ = PostMessageW(Some(self.data.hWnd), WM_NULL, WPARAM(0), LPARAM(0));
            selected
        };
        Ok(match selected {
            1 => Some(Command::Island(Action::Clean)),
            2 => Some(Command::Island(Action::Dock(DockMode::Top))),
            3 => Some(Command::Island(Action::Dock(DockMode::Left))),
            4 => Some(Command::Island(Action::Dock(DockMode::Right))),
            5 => Some(Command::Fullscreen),
            6 => Some(Command::Autostart),
            7 => Some(Command::Exit),
            _ => None,
        })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
    }
}
