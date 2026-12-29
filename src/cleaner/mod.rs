use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, HWND, LPARAM, NTSTATUS, STATUS_ACCESS_DENIED,
    STATUS_ACCESS_DISABLED_BY_POLICY_DEFAULT, STATUS_ACCESS_DISABLED_BY_POLICY_OTHER,
    STATUS_ACCESS_DISABLED_BY_POLICY_PATH, STATUS_ACCESS_DISABLED_BY_POLICY_PUBLISHER,
    STATUS_ACCESS_DISABLED_NO_SAFER_UI_BY_POLICY, STATUS_ELEVATION_REQUIRED,
    STATUS_NO_SUCH_PRIVILEGE, STATUS_PRIVILEGE_NOT_HELD, WPARAM,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{PCWSTR, s, w};

use crate::monitor::memory;
use crate::platform::Handle;

pub const WM_APP_CLEAN_DONE: u32 = WM_APP + 3;
pub const CLEANUP_OPERATIONS: u8 = 6;

#[derive(Clone, Copy, Debug, Default)]
pub struct CleanupReport {
    pub freed_bytes: u64,
    pub completed: u8,
    pub last_error: i32,
}

#[derive(Default)]
pub struct Cleaner {
    running: Arc<AtomicBool>,
    result: Arc<Mutex<Option<CleanupReport>>>,
}

impl Cleaner {
    pub fn start(&self, hwnd: HWND) -> std::io::Result<bool> {
        if self.running.swap(true, Ordering::AcqRel) {
            return Ok(false);
        }
        let target = hwnd.0 as usize;
        let running = Arc::clone(&self.running);
        let result = Arc::clone(&self.result);
        let worker = thread::Builder::new()
            .name("XiLan memory cleanup".into())
            .spawn(move || {
                let report = clean_memory();
                *result.lock().unwrap_or_else(|error| error.into_inner()) = Some(report);
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(target as _)),
                        WM_APP_CLEAN_DONE,
                        WPARAM(report.freed_bytes as u32 as usize),
                        LPARAM((report.freed_bytes >> 32) as isize),
                    )
                };
                running.store(false, Ordering::Release);
            });
        if let Err(error) = worker {
            self.running.store(false, Ordering::Release);
            return Err(error);
        }
        Ok(true)
    }

    pub fn take_result(&self) -> Option<CleanupReport> {
        self.result
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }
}

struct Privileges {
    token: Handle,
    previous: Vec<TOKEN_PRIVILEGES>,
}

impl Privileges {
    fn enable() -> windows::core::Result<Self> {
        let mut token = HANDLE::default();
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )?
        };
        let mut privileges = Self {
            token: Handle(token),
            previous: Vec::new(),
        };
        for name in [
            w!("SeProfileSingleProcessPrivilege"),
            w!("SeIncreaseQuotaPrivilege"),
            w!("SeDebugPrivilege"),
        ] {
            let mut luid = Default::default();
            if unsafe { LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid) }.is_err() {
                continue;
            }
            let requested = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let mut previous = TOKEN_PRIVILEGES::default();
            let mut length = 0;
            unsafe {
                let adjusted = AdjustTokenPrivileges(
                    privileges.token.0,
                    false,
                    Some(&requested),
                    size_of::<TOKEN_PRIVILEGES>() as u32,
                    Some(&mut previous),
                    Some(&mut length),
                );
                if adjusted.is_ok()
                    && GetLastError() != ERROR_NOT_ALL_ASSIGNED
                    && previous.PrivilegeCount != 0
                {
                    privileges.previous.push(previous);
                }
            }
        }
        Ok(privileges)
    }
}

impl Drop for Privileges {
    fn drop(&mut self) {
        for previous in self.previous.iter().rev() {
            let _ = unsafe {
                AdjustTokenPrivileges(self.token.0, false, Some(previous), 0, None, None)
            };
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct SystemFileCacheInformation {
    current_size: usize,
    peak_size: usize,
    page_fault_count: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    current_size_including_transition_pages: usize,
    peak_size_including_transition_pages: usize,
    transition_repurpose_count: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct MemoryCombineInformationEx {
    handle: HANDLE,
    pages_combined: usize,
    flags: u32,
}

type NtSetSystemInformation = unsafe extern "system" fn(u32, *mut c_void, u32) -> NTSTATUS;

fn invoke<T>(set: NtSetSystemInformation, information_class: u32, input: &mut T) -> NTSTATUS {
    unsafe {
        set(
            information_class,
            (input as *mut T).cast(),
            size_of::<T>() as u32,
        )
    }
}

fn clean_memory() -> CleanupReport {
    let mut report = CleanupReport::default();
    let _privileges = match Privileges::enable() {
        Ok(privileges) => privileges,
        Err(error) => {
            report.last_error = error.code().0;
            return report;
        }
    };
    let baseline = match memory::status() {
        Ok(status) => status.ullAvailPhys,
        Err(error) => {
            report.last_error = error.code().0;
            return report;
        }
    };
    let Some(procedure) = (unsafe {
        GetModuleHandleW(w!("ntdll.dll"))
            .ok()
            .and_then(|module| GetProcAddress(module, s!("NtSetSystemInformation")))
    }) else {
        report.last_error = 0xC000_007A_u32 as i32; // STATUS_PROCEDURE_NOT_FOUND
        return report;
    };
    let set = unsafe { std::mem::transmute::<_, NtSetSystemInformation>(procedure) };
    report = execute_operations(set);
    if report.completed != 0 {
        thread::sleep(Duration::from_millis(120));
        match memory::status() {
            Ok(after) => report.freed_bytes = after.ullAvailPhys.saturating_sub(baseline),
            Err(error) => report.last_error = error.code().0,
        }
    }
    report
}

fn execute_operations(set: NtSetSystemInformation) -> CleanupReport {
    let mut report = CleanupReport::default();
    let mut record = |status: NTSTATUS| {
        if status.0 >= 0 {
            report.completed += 1;
        } else {
            report.last_error = status.0;
        }
    };
    let flush_cache = |class| {
        invoke(
            set,
            class,
            &mut SystemFileCacheInformation {
                minimum_working_set: usize::MAX,
                maximum_working_set: usize::MAX,
                ..Default::default()
            },
        )
    };
    let mut combine = MemoryCombineInformationEx::default();
    record(invoke(set, 80, &mut 2u32)); // MemoryEmptyWorkingSets
    let cache_result = flush_cache(81);
    record(
        if cache_result.0 < 0 && !is_permission_failure(cache_result) {
            flush_cache(21)
        } else {
            cache_result
        },
    );
    record(invoke(set, 80, &mut 3u32)); // MemoryFlushModifiedList
    record(invoke(set, 80, &mut 4u32)); // MemoryPurgeStandbyList
    record(invoke(set, 80, &mut 5u32)); // MemoryPurgeLowPriorityStandbyList
    record(invoke(set, 130, &mut combine));
    if !combine.handle.is_invalid() {
        drop(Handle(combine.handle));
    }
    report
}

fn is_permission_failure(status: NTSTATUS) -> bool {
    matches!(
        status,
        STATUS_ACCESS_DENIED
            | STATUS_PRIVILEGE_NOT_HELD
            | STATUS_NO_SUCH_PRIVILEGE
            | STATUS_ELEVATION_REQUIRED
            | STATUS_ACCESS_DISABLED_BY_POLICY_DEFAULT
            | STATUS_ACCESS_DISABLED_BY_POLICY_PATH
            | STATUS_ACCESS_DISABLED_BY_POLICY_PUBLISHER
            | STATUS_ACCESS_DISABLED_BY_POLICY_OTHER
            | STATUS_ACCESS_DISABLED_NO_SAFER_UI_BY_POLICY
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::Foundation::{
        STATUS_BUFFER_OVERFLOW, STATUS_INVALID_INFO_CLASS, STATUS_INVALID_PARAMETER,
        STATUS_NOT_IMPLEMENTED, STATUS_NOT_SUPPORTED, STATUS_OBJECT_NAME_EXISTS, STATUS_SUCCESS,
        STATUS_UNSUCCESSFUL,
    };

    #[derive(Default)]
    struct Stub {
        extended_result: NTSTATUS,
        legacy_result: NTSTATUS,
        calls: Vec<(u32, u32, bool)>,
    }

    thread_local! {
        static STUB: RefCell<Stub> = RefCell::new(Stub::default());
    }

    unsafe extern "system" fn native_stub(class: u32, input: *mut c_void, length: u32) -> NTSTATUS {
        let (operation, valid) = match class {
            80 => (unsafe { *input.cast::<u32>() }, length == 4),
            21 | 81 => {
                let cache = unsafe { &mut *input.cast::<SystemFileCacheInformation>() };
                let valid = length as usize == size_of::<SystemFileCacheInformation>()
                    && cache.minimum_working_set == usize::MAX
                    && cache.maximum_working_set == usize::MAX;
                // A failed Class 81 call may have modified its input.
                cache.minimum_working_set = 0;
                (0, valid)
            }
            130 => (0, length as usize == size_of::<usize>() * 3),
            _ => (0, false),
        };
        STUB.with_borrow_mut(|stub| {
            stub.calls.push((class, operation, valid));
            match class {
                81 => stub.extended_result,
                21 => stub.legacy_result,
                _ => STATUS_SUCCESS,
            }
        })
    }

    fn run_stub(
        extended_result: NTSTATUS,
        legacy_result: NTSTATUS,
        uses_fallback: bool,
    ) -> CleanupReport {
        STUB.with_borrow_mut(|stub| {
            *stub = Stub {
                extended_result,
                legacy_result,
                calls: Vec::new(),
            };
        });
        let report = execute_operations(native_stub);
        let mut expected = vec![
            (80, 2, true),
            (81, 0, true),
            (80, 3, true),
            (80, 4, true),
            (80, 5, true),
            (130, 0, true),
        ];
        if uses_fallback {
            expected.insert(2, (21, 0, true));
        }
        STUB.with_borrow(|stub| assert_eq!(stub.calls, expected, "Class 81: {extended_result:?}"));
        report
    }

    #[test]
    fn retries_class_21_for_non_permission_failures() {
        for status in [
            STATUS_INVALID_PARAMETER,
            STATUS_INVALID_INFO_CLASS,
            STATUS_NOT_IMPLEMENTED,
            STATUS_NOT_SUPPORTED,
            STATUS_BUFFER_OVERFLOW,
            STATUS_UNSUCCESSFUL,
        ] {
            let report = run_stub(status, STATUS_SUCCESS, true);
            assert_eq!(report.completed, CLEANUP_OPERATIONS);
            assert_eq!(report.last_error, 0);
        }
    }

    #[test]
    fn skips_class_21_after_success() {
        for status in [STATUS_SUCCESS, STATUS_OBJECT_NAME_EXISTS] {
            let report = run_stub(status, STATUS_SUCCESS, false);
            assert_eq!(report.completed, CLEANUP_OPERATIONS);
            assert_eq!(report.last_error, 0);
        }
    }

    #[test]
    fn skips_class_21_after_permission_denial() {
        for status in [
            STATUS_ACCESS_DENIED,
            STATUS_PRIVILEGE_NOT_HELD,
            STATUS_ELEVATION_REQUIRED,
            STATUS_NO_SUCH_PRIVILEGE,
            STATUS_ACCESS_DISABLED_BY_POLICY_DEFAULT,
            STATUS_ACCESS_DISABLED_BY_POLICY_PATH,
            STATUS_ACCESS_DISABLED_BY_POLICY_PUBLISHER,
            STATUS_ACCESS_DISABLED_BY_POLICY_OTHER,
            STATUS_ACCESS_DISABLED_NO_SAFER_UI_BY_POLICY,
        ] {
            let report = run_stub(status, STATUS_SUCCESS, false);
            assert_eq!(report.completed, CLEANUP_OPERATIONS - 1);
            assert_eq!(report.last_error, status.0);
        }
    }

    #[test]
    fn reports_the_class_21_error_when_both_attempts_fail() {
        let report = run_stub(STATUS_INVALID_PARAMETER, STATUS_ACCESS_DENIED, true);
        assert_eq!(report.completed, CLEANUP_OPERATIONS - 1);
        assert_eq!(report.last_error, STATUS_ACCESS_DENIED.0);
    }
}
