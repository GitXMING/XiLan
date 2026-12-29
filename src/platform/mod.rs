mod autostart;
mod fullscreen;
mod tray;
pub mod window;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP};
use windows::core::{PCWSTR, Result, w};

pub const WINDOW_CLASS: PCWSTR = w!("XiLan.Island");
pub const WM_APP_SHOW: u32 = WM_APP + 1;

pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct Instance {
    _mutex: Handle,
    ready: Handle,
}

impl Instance {
    pub fn acquire() -> Result<Option<Self>> {
        unsafe {
            let mutex = Handle(CreateMutexW(None, false, w!("Local\\XiLanMonitor"))?);
            let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
            let ready = Handle(CreateEventW(
                None,
                true,
                false,
                w!("Local\\XiLanMonitor.Ready"),
            )?);
            if already_running {
                WaitForSingleObject(ready.0, 2500);
                if let Ok(hwnd) = FindWindowW(WINDOW_CLASS, PCWSTR::null()) {
                    let _ = PostMessageW(Some(hwnd), WM_APP_SHOW, WPARAM(0), LPARAM(0));
                }
                return Ok(None);
            }
            Ok(Some(Self {
                _mutex: mutex,
                ready,
            }))
        }
    }

    pub fn signal_ready(&self) -> Result<()> {
        unsafe { SetEvent(self.ready.0) }
    }
}
