use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect};

pub fn active(island: HWND, input: HWND) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground == island || foreground == input || foreground.is_invalid() {
            return false;
        }
        let mut class = [0u16; 128];
        let length = GetClassNameW(foreground, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        if matches!(
            class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
        ) {
            return false;
        }
        if matches!(
            SHQueryUserNotificationState(),
            Ok(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_BUSY)
        ) {
            return true;
        }
        let mut window = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let hwnd_monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL);
        GetWindowRect(foreground, &mut window).is_ok()
            && !hwnd_monitor.is_invalid()
            && GetMonitorInfoW(hwnd_monitor, &mut monitor).as_bool()
            && covers_monitor(window, monitor.rcMonitor)
    }
}

fn covers_monitor(window: RECT, monitor: RECT) -> bool {
    window.left <= monitor.left
        && window.top <= monitor.top
        && window.right >= monitor.right
        && window.bottom >= monitor.bottom
}
