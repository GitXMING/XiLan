#![windows_subsystem = "windows"]

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

fn main() {
    if let Err(error) = xilan::run() {
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(format!("XiLan 启动失败：{error}")),
                w!("XiLan"),
                MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}
