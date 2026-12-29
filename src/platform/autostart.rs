use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, LPARAM, VARIANT_FALSE, WPARAM};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{BSTR, Error, HRESULT, Interface, PWSTR, Result};

use crate::config::Config;

pub const WM_APP_SETTINGS: u32 = WM_APP + 5;
const TASK_NAME: &str = "XiLanMonitor";

struct Apartment;

impl Apartment {
    fn start() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn connect() -> Result<ITaskService> {
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        Ok(service)
    }
}

fn current_user() -> Result<BSTR> {
    let mut name = [0u16; 512];
    let mut length = name.len() as u32;
    if !unsafe {
        GetUserNameExW(
            NameSamCompatible,
            Some(PWSTR(name.as_mut_ptr())),
            &mut length,
        )
    } {
        return Err(Error::from_thread());
    }
    Ok(BSTR::from_wide(&name[..length as usize]))
}

fn wide_path(path: &Path) -> BSTR {
    BSTR::from_wide(&path.as_os_str().encode_wide().collect::<Vec<_>>())
}

fn definition(service: &ITaskService, exe: &Path, user: &BSTR) -> Result<ITaskDefinition> {
    unsafe {
        let definition = service.NewTask(0)?;
        let principal = definition.Principal()?;
        principal.SetUserId(user)?;
        principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
        principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
        let trigger: ILogonTrigger = definition.Triggers()?.Create(TASK_TRIGGER_LOGON)?.cast()?;
        trigger.SetUserId(user)?;
        let settings = definition.Settings()?;
        settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
        settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
        settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;
        settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW)?;
        let action: IExecAction = definition.Actions()?.Create(TASK_ACTION_EXEC)?.cast()?;
        action.SetPath(&wide_path(exe))?;
        if let Some(parent) = exe.parent() {
            action.SetWorkingDirectory(&wide_path(parent))?;
        }
        Ok(definition)
    }
}

fn status(folder: &ITaskFolder, exe: &Path) -> Result<bool> {
    unsafe {
        let task = match folder.GetTask(&BSTR::from(TASK_NAME)) {
            Ok(task) => task,
            Err(error) if error.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        if task.Enabled()? == VARIANT_FALSE {
            return Ok(false);
        }
        let actions = task.Definition()?.Actions()?;
        let mut count = 0;
        actions.Count(&mut count)?;
        if count != 1 {
            return Ok(false);
        }
        let Ok(action) = actions.get_Item(1)?.cast::<IExecAction>() else {
            return Ok(false);
        };
        let mut path = BSTR::new();
        action.Path(&mut path)?;
        Ok(path.to_string().to_lowercase() == exe.to_string_lossy().to_lowercase())
    }
}

fn configure(enable: Option<bool>) -> Result<bool> {
    let exe = std::env::current_exe().map_err(Error::from)?;
    let service = connect()?;
    let name = BSTR::from(TASK_NAME);
    let folder = unsafe { service.GetFolder(&BSTR::from("\\"))? };
    unsafe {
        match enable {
            Some(true) => {
                let user = current_user()?;
                let task = definition(&service, &exe, &user)?;
                let empty = VARIANT::default();
                folder.RegisterTaskDefinition(
                    &name,
                    &task,
                    TASK_CREATE_OR_UPDATE.0,
                    &VARIANT::from(user),
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )?;
            }
            Some(false) => {
                if status(&folder, &exe)? {
                    folder.DeleteTask(&name, 0)?;
                }
            }
            None => {}
        }
    }
    status(&folder, &exe)
}

enum Job {
    Save(Config),
    Autostart(Option<bool>),
}

pub enum Notice {
    ConfigError(String),
    Autostart {
        result: Result<bool>,
        requested: Option<bool>,
    },
}

pub struct SettingsWorker {
    requests: Option<Sender<Job>>,
    notices: Receiver<Notice>,
    worker: Option<JoinHandle<()>>,
}

impl SettingsWorker {
    pub fn start(hwnd: HWND) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let (results, notices) = mpsc::channel();
        let target = hwnd.0 as usize;
        let worker = thread::Builder::new()
            .name("XiLan settings".into())
            .spawn(move || {
                let apartment = Apartment::start();
                while let Ok(job) = receiver.recv() {
                    let notice = match job {
                        Job::Save(config) => config
                            .save()
                            .err()
                            .map(|error| Notice::ConfigError(error.to_string())),
                        Job::Autostart(requested) => Some(Notice::Autostart {
                            result: match &apartment {
                                Ok(_) => configure(requested),
                                Err(error) => Err(error.clone()),
                            },
                            requested,
                        }),
                    };
                    if let Some(notice) = notice {
                        let _ = results.send(notice);
                        let _ = unsafe {
                            PostMessageW(
                                Some(HWND(target as _)),
                                WM_APP_SETTINGS,
                                WPARAM(0),
                                LPARAM(0),
                            )
                        };
                    }
                }
            })?;
        Ok(Self {
            requests: Some(sender),
            notices,
            worker: Some(worker),
        })
    }

    pub fn save(&self, config: Config) {
        if let Some(sender) = &self.requests {
            let _ = sender.send(Job::Save(config));
        }
    }

    pub fn autostart(&self, enable: Option<bool>) {
        if let Some(sender) = &self.requests {
            let _ = sender.send(Job::Autostart(enable));
        }
    }

    pub fn notices(&self) -> impl Iterator<Item = Notice> + '_ {
        self.notices.try_iter()
    }
}

impl Drop for SettingsWorker {
    fn drop(&mut self) {
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::TaskScheduler::{
        ITaskSettings, TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_HIGHEST,
    };

    #[test]
    fn builds_logon_task_definition_without_registering_it() {
        let _apartment = Apartment::start().unwrap();
        let service = connect().unwrap();
        let exe = std::env::current_exe().unwrap();
        let user = current_user().unwrap();
        let definition = definition(&service, &exe, &user).unwrap();
        unsafe {
            let mut raw_xml = BSTR::new();
            definition.XmlText(&mut raw_xml).unwrap();
            let xml = raw_xml.to_string();
            assert!(xml.contains("<LogonTrigger"));
            assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
            assert!(xml.contains("<Command>"));
            let settings: ITaskSettings = definition.Settings().unwrap();
            let mut battery = Default::default();
            settings.DisallowStartIfOnBatteries(&mut battery).unwrap();
            assert_eq!(battery, VARIANT_FALSE);
            settings.StopIfGoingOnBatteries(&mut battery).unwrap();
            assert_eq!(battery, VARIANT_FALSE);
            let mut time_limit = BSTR::new();
            settings.ExecutionTimeLimit(&mut time_limit).unwrap();
            assert_eq!(time_limit.to_string(), "PT0S");
            let principal = definition.Principal().unwrap();
            let mut level = Default::default();
            principal.RunLevel(&mut level).unwrap();
            assert_eq!(level, TASK_RUNLEVEL_HIGHEST);
            let mut logon_type = Default::default();
            principal.LogonType(&mut logon_type).unwrap();
            assert_eq!(logon_type, TASK_LOGON_INTERACTIVE_TOKEN);
        }
    }
}
