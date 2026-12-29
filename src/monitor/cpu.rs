use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Default)]
pub struct Cpu {
    previous: Option<[u64; 3]>,
}

impl Cpu {
    pub fn sample(&mut self) -> Option<f32> {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
        let current = [idle, kernel, user]
            .map(|ft| (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime));
        let Some([old_idle, old_kernel, old_user]) = self.previous.replace(current) else {
            return Some(0.0);
        };
        let [idle, kernel, user] = current;
        let idle = idle.checked_sub(old_idle)?;
        let total = kernel.checked_sub(old_kernel)? + user.checked_sub(old_user)?;
        Some(if total == 0 {
            0.0
        } else {
            (100.0 * total.saturating_sub(idle) as f64 / total as f64) as f32
        })
    }
}
